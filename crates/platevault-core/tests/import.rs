// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import (spec 071 STO-IMP-FR-01..06/08, STO-IMP-AC-01..07/09/10; LIB-FR-16,
//! LIB-AC-17 import side): the templated preview with its holds, duplicates and
//! collisions, verified Copy and Move, resume after an unmounted source, and
//! indexing as files land.

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, MutexGuard};
use persistence_library::{InputQuery, SessionQuery};
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::import::ImportCheck;
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::targets::{user_target, ObjectType, UserTargetInput, ICRS_FRAME};
use platevault_core::*;
use support::digest;
use uuid::Uuid;

/// Settle checks a few tens of milliseconds apart keep the suite fast; the
/// growing-file test writes faster than that.
const CHECK: ImportCheck =
    ImportCheck { settle_interval: Duration::from_millis(40), between_checks: None };

type Hook = Box<dyn Fn(&Path) + Send + Sync>;

/// A stand-in OS Trash that moves each entry into a private bin, records the
/// moves, and runs optional hooks when support is asked and after a move.
struct FakeTrash {
    support: TrashSupport,
    bin: PathBuf,
    moved: Mutex<Vec<PathBuf>>,
    on_support: Option<Hook>,
    after_move: Option<Hook>,
}

impl FakeTrash {
    fn new(bin: &Path) -> Self {
        fs::create_dir_all(bin).unwrap();
        Self {
            support: TrashSupport::Supported,
            bin: bin.to_path_buf(),
            moved: Mutex::default(),
            on_support: None,
            after_move: None,
        }
    }

    fn moved(&self) -> Vec<PathBuf> {
        self.log().clone()
    }

    fn log(&self) -> MutexGuard<'_, Vec<PathBuf>> {
        self.moved.lock()
    }
}

impl OsTrash for FakeTrash {
    fn support(&self, entry: &Path, _size_bytes: u64) -> TrashSupport {
        if let Some(hook) = &self.on_support {
            hook(entry);
        }
        self.support.clone()
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        let count = {
            let mut moved = self.log();
            moved.push(entry.to_path_buf());
            moved.len()
        };
        fs::rename(entry, self.bin.join(count.to_string())).map_err(|e| e.to_string())?;
        if let Some(hook) = &self.after_move {
            hook(entry);
        }
        Ok(())
    }
}

fn as_dyn(trash: &Arc<FakeTrash>) -> Arc<dyn OsTrash> {
    Arc::clone(trash) as Arc<dyn OsTrash>
}

fn native(path: &Path) -> NativePath {
    NativePath::from_path(path)
}

/// `path` with each `/` read as the platform separator, as the import records
/// it (`\` on Windows).
fn rel(path: &str) -> NativePath {
    NativePath::from_path(&path.split('/').collect::<PathBuf>())
}

const CAMERA: &str = "'ZWO ASI2600MM Pro'";
const TELESCOPE: &str = "'RedCat 51'";

fn frame(path: &Path, keywords: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    support::fits(path, keywords).unwrap();
    path.to_path_buf()
}

/// A 300 s light of `object` (none: no OBJECT card) through `filter`.
fn light(path: &Path, object: Option<&str>, filter: &str, start: &str) -> PathBuf {
    let object = object.map(|object| format!("'{object}'"));
    let filter = format!("'{filter}'");
    let start = format!("'{start}'");
    let mut keywords = vec![
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", filter.as_str()),
        ("EXPTIME", "300"),
        ("GAIN", "100"),
        ("DATE-OBS", start.as_str()),
        ("INSTRUME", CAMERA),
        ("TELESCOP", TELESCOPE),
    ];
    if let Some(object) = &object {
        keywords.push(("OBJECT", object.as_str()));
    }
    frame(path, &keywords)
}

fn flat(path: &Path, filter: &str, start: &str) -> PathBuf {
    let (filter, start) = (format!("'{filter}'"), format!("'{start}'"));
    frame(
        path,
        &[
            ("IMAGETYP", "'FLAT'"),
            ("FILTER", filter.as_str()),
            ("EXPTIME", "2"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
        ],
    )
}

fn dark(path: &Path, start: &str) -> PathBuf {
    let start = format!("'{start}'");
    frame(
        path,
        &[
            ("IMAGETYP", "'DARK'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
        ],
    )
}

/// A frame with no IMAGETYP card at all.
fn untyped(path: &Path, start: &str) -> PathBuf {
    let start = format!("'{start}'");
    frame(path, &[("EXPTIME", "60"), ("DATE-OBS", start.as_str()), ("INSTRUME", CAMERA)])
}

/// Every regular file below `root`, relative and sorted.
fn files_below(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path.strip_prefix(root).unwrap().to_path_buf());
            }
        }
    }
    found.sort();
    found
}

struct Fixture {
    temp: tempfile::TempDir,
    card: PathBuf,
    captures: PathBuf,
    calibration: PathBuf,
    library: Arc<Library>,
    captures_id: Uuid,
    calibration_id: Option<Uuid>,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_calibration(true).await
    }

    async fn with_calibration(calibration: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("share").join("card");
        let captures = temp.path().join("Astro-T7").join("Captures");
        let calibration_root = temp.path().join("Astro-T7").join("Calibration");
        for folder in [&card, &captures, &calibration_root] {
            fs::create_dir_all(folder).unwrap();
        }
        let library = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
        let captures_id = library
            .register_location(
                native(&captures),
                "Astro-T7/Captures".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap()
            .id;
        let calibration_id = if calibration {
            let location = library
                .register_location(
                    native(&calibration_root),
                    "Astro-T7/Calibration".into(),
                    LocationRole::Calibration,
                )
                .await
                .unwrap();
            Some(location.id)
        } else {
            None
        };
        Self {
            temp,
            card,
            captures,
            calibration: calibration_root,
            library,
            captures_id,
            calibration_id,
        }
    }

    fn trash(&self) -> Arc<FakeTrash> {
        Arc::new(FakeTrash::new(&self.temp.path().join("bin")))
    }

    async fn preview(&self) -> ImportOperation {
        self.library
            .preview_import(ImportSourceSpec::Folder { path: native(&self.card) }, CHECK)
            .await
            .unwrap()
    }

    async fn run(
        &self,
        preview: &ImportOperation,
        mode: ImportMode,
        trash: &Arc<FakeTrash>,
    ) -> ImportOperation {
        let started = self.library.start_import(preview.id, preview.revision, mode).await.unwrap();
        assert_eq!(started.state, ImportState::Running);
        self.library.run_import(started.id, as_dyn(trash)).await.unwrap()
    }

    /// Absolute destination of an item.
    fn destination(&self, item: &ImportItem) -> PathBuf {
        let root = match item.role {
            Some(LocationRole::Captures) => &self.captures,
            Some(LocationRole::Calibration) => &self.calibration,
            other => panic!("unexpected role {other:?}"),
        };
        root.join(item.destination_path.as_ref().unwrap().relative_path().unwrap())
    }
}

fn item<'a>(operation: &'a ImportOperation, relative: &str) -> &'a ImportItem {
    operation
        .items
        .iter()
        .find(|item| item.relative_path == rel(relative))
        .unwrap_or_else(|| panic!("no item {relative}"))
}

fn destination_text(item: &ImportItem) -> String {
    item.destination_path.as_ref().map(NativePath::display).unwrap_or_default()
}

fn reason_code(item: &ImportItem) -> Option<ReasonCode> {
    item.reason.as_ref().map(|reason| reason.code)
}

#[tokio::test]
async fn preview_routes_lights_and_calibration_with_templated_paths() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("lights/NGC7000_Ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("lights/NGC7000_Ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    flat(&card.join("flats/flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    dark(&card.join("darks/dark_300_001.fits"), "2026-04-12T20:00:00");
    untyped(&card.join("untyped_001.fits"), "2026-04-12T23:00:00");
    untyped(&card.join("untyped_002.fits"), "2026-04-12T23:01:00");

    let preview = fixture.preview().await;

    assert_eq!(preview.state, ImportState::Previewed);
    assert_eq!(preview.items.len(), 6, "every source frame is listed");
    // The lights have no pointing, so their session has no Target and OBJECT
    // never names their folder (D-W129, J31 S3): `{target}` is left out with
    // its separator (STO-IMP-FR-07, ruling 2026-12-10).
    for (relative, expected) in [
        ("lights/NGC7000_Ha_001.fits", "Ha/2026-04-12/light/NGC7000_Ha_001.fits"),
        ("lights/NGC7000_Ha_002.fits", "Ha/2026-04-12/light/NGC7000_Ha_002.fits"),
    ] {
        let light = item(&preview, relative);
        assert_eq!(light.phase, ImportItemPhase::Ready, "{relative}");
        assert_eq!(light.classification, Some(NamingFrameType::Light));
        assert_eq!(light.role, Some(LocationRole::Captures));
        assert_eq!(light.destination_location_id, Some(fixture.captures_id));
        assert_eq!(destination_text(light), rel(expected).display(), "lights keep their basename");
        assert_eq!(light.fallbacks, [], "OBJECT never fills {{target}} and no fallback is written");
        assert_eq!(light.omitted, ["target"], "the row names the token it left out");
        assert_eq!(light.sha256.as_deref(), Some(digest(&card.join(relative)).as_str()));
    }
    let flat = item(&preview, "flats/flat_Ha_001.fits");
    assert_eq!(flat.phase, ImportItemPhase::Ready);
    assert_eq!(flat.classification, Some(NamingFrameType::Flat));
    assert_eq!(flat.role, Some(LocationRole::Calibration));
    assert_eq!(flat.destination_location_id, fixture.calibration_id);
    assert_eq!(destination_text(flat), rel("flats/Ha/2026-04-12/flat_Ha_001.fits").display());
    let dark = item(&preview, "darks/dark_300_001.fits");
    assert_eq!(dark.classification, Some(NamingFrameType::Dark));
    assert_eq!(dark.destination_location_id, fixture.calibration_id);
    assert_eq!(destination_text(dark), rel("darks/300/dark_300_001.fits").display());
    for relative in ["untyped_001.fits", "untyped_002.fits"] {
        let held = item(&preview, relative);
        assert_eq!(held.phase, ImportItemPhase::Unclassified, "{relative}");
        assert_eq!(held.classification, None);
        assert!(held.destination_path.is_none(), "an untyped frame has no destination");
    }

    let captures = preview
        .destinations
        .iter()
        .find(|destination| destination.location_id == fixture.captures_id)
        .unwrap();
    let light_bytes: u64 = ["lights/NGC7000_Ha_001.fits", "lights/NGC7000_Ha_002.fits"]
        .iter()
        .map(|relative| fs::metadata(card.join(relative)).unwrap().len())
        .sum();
    assert!(captures.chosen);
    assert_eq!((captures.items, captures.bytes), (2, light_bytes));
    assert!(captures.free_bytes.is_some_and(|free| free > 0), "free space is read");
    assert_eq!(captures.writability, Writability::Writable);
    let calibration = preview
        .destinations
        .iter()
        .find(|destination| Some(destination.location_id) == fixture.calibration_id)
        .unwrap();
    assert_eq!(calibration.items, 2);
    assert_eq!(calibration.writability, Writability::Writable);
    assert_eq!(preview.summary.ready, 4);
    assert_eq!(preview.summary.unclassified, 2);

    assert!(files_below(&fixture.captures).is_empty(), "the preview writes nothing");
    assert!(files_below(&fixture.calibration).is_empty(), "the preview writes nothing");
}

/// A frame the template names no folder for is held, and the row keeps the
/// names of the tokens it left out, also after a reopen (STO-IMP-FR-07).
#[tokio::test]
async fn a_destination_with_every_token_missing_is_held_naming_them() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("light_001.fits"), None, "Ha", "2026-04-12T22:00:00");
    fixture
        .library
        .save_naming_template(NamingFrameType::Light, "{target}_{binning}")
        .await
        .unwrap();
    let preview = fixture.preview().await;
    let check = |operation: &ImportOperation| {
        let held = item(operation, "light_001.fits");
        assert_eq!(held.phase, ImportItemPhase::Blocked, "{held:?}");
        assert_eq!(held.destination_path, None, "nothing to transfer to");
        assert_eq!(held.omitted, ["target", "binning"]);
        match &held.block {
            Some(ImportBlock::Naming { detail }) => {
                assert!(detail.contains("target, binning"), "{detail:?}");
            }
            other => panic!("held by the template, got {other:?}"),
        }
    };
    check(&preview);
    let reopened = Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
    check(&reopened.import_operation(preview.id).await.unwrap());
}

/// A frame whose value the template refuses is held on its own row with the
/// engine's detail; the other frames of the preview still render.
#[tokio::test]
async fn one_refused_frame_is_held_and_the_rest_of_the_preview_renders() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("good.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("bad.fits"), Some("NGC7000"), "CON", "2026-04-12T22:05:00");

    let preview = fixture.preview().await;

    assert_eq!(item(&preview, "good.fits").phase, ImportItemPhase::Ready);
    let bad = item(&preview, "bad.fits");
    assert_eq!(bad.phase, ImportItemPhase::Blocked, "{bad:?}");
    assert_eq!(bad.destination_path, None);
    assert!(matches!(bad.block, Some(ImportBlock::Naming { .. })), "{bad:?}");
}

#[tokio::test]
async fn unclassified_held_until_typed() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    untyped(&card.join("frame_a.fits"), "2026-04-12T23:00:00");
    untyped(&card.join("frame_b.fits"), "2026-04-12T23:01:00");

    let preview = fixture.preview().await;
    let (a, b) = (item(&preview, "frame_a.fits").clone(), item(&preview, "frame_b.fits").clone());
    assert_eq!((a.phase, b.phase), (ImportItemPhase::Unclassified, ImportItemPhase::Unclassified));

    let typed = fixture
        .library
        .set_import_type(preview.id, preview.revision, a.seq, Some(NamingFrameType::Flat))
        .await
        .unwrap();
    let a = item(&typed, "frame_a.fits");
    assert_eq!(a.user_type, Some(NamingFrameType::Flat));
    assert_eq!(a.phase, ImportItemPhase::Ready, "a typed frame routes and is offered");
    assert_eq!(a.destination_location_id, fixture.calibration_id);
    assert_eq!(destination_text(a), rel("flats/2026-04-12/frame_a.fits").display());
    assert_eq!(a.fallbacks, [], "the missing filter is left out, not written as a fallback");
    assert_eq!(a.omitted, ["filter"], "the stored row names the token it left out");
    assert_eq!(item(&typed, "frame_b.fits").phase, ImportItemPhase::Unclassified);
    let stale = fixture
        .library
        .set_import_type(preview.id, preview.revision, b.seq, Some(NamingFrameType::Dark))
        .await;
    assert!(
        matches!(stale, Err(LibraryError::Conflict { .. })),
        "a choice made against an older preview is refused"
    );

    let trash = fixture.trash();
    let done = fixture.run(&typed, ImportMode::Copy, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "frame_a.fits").phase, ImportItemPhase::Copied);
    assert_eq!(item(&done, "frame_b.fits").phase, ImportItemPhase::Unclassified);
    assert_eq!(done.summary.imported, 2);
    assert_eq!(done.summary.unclassified, 1, "the summary lists the held frame");
    let everywhere: Vec<PathBuf> =
        [files_below(&fixture.captures), files_below(&fixture.calibration)].concat();
    assert!(
        everywhere.iter().all(|path| !path.ends_with("frame_b.fits")),
        "an untyped frame is never imported: {everywhere:?}"
    );
    let calibration =
        fixture.library.catalog().location_assets(fixture.calibration_id.unwrap()).await.unwrap();
    assert_eq!(calibration.len(), 1, "only the typed frame reaches the catalog");
    let typed = &calibration[0];
    assert_eq!(typed.observed.image_type, None, "the header bytes are untouched");
    assert_eq!(
        typed.effective.image_type.as_deref(),
        Some("Flat"),
        "the catalog holds the frame as the type the user gave it"
    );
}

/// Appends one block to the growing frame; the import's between-checks seam.
fn grow(root: &Path) {
    let mut file = fs::OpenOptions::new().append(true).open(root.join("light_002.fits")).unwrap();
    file.write_all(&[0; 2880]).unwrap();
    file.sync_all().unwrap();
}

#[tokio::test]
async fn growing_file_waits_to_settle() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let growing = light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    // The file grows at a fixed point between the two observations, from this
    // thread, so no scheduler delay can make it look settled.
    let growing_check =
        ImportCheck { settle_interval: Duration::from_millis(20), between_checks: Some(grow) };
    let check = growing_check;

    let preview = fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(card) }, check)
        .await
        .unwrap();
    let held = item(&preview, "light_002.fits");
    assert_eq!(held.phase, ImportItemPhase::Settling, "a file still being written waits");
    assert_eq!(held.sha256, None, "nothing about a growing file is approved");
    assert_eq!(item(&preview, "light_001.fits").phase, ImportItemPhase::Ready);
    assert_eq!(preview.summary.settling, 1);

    grow(card);
    let still = fixture.library.recheck_import(preview.id, preview.revision, check).await.unwrap();
    assert_eq!(item(&still, "light_002.fits").phase, ImportItemPhase::Settling);

    let quiet = ImportCheck { between_checks: None, ..growing_check };
    let settled = fixture.library.recheck_import(still.id, still.revision, quiet).await.unwrap();
    let offered = item(&settled, "light_002.fits");
    assert_eq!(offered.phase, ImportItemPhase::Ready, "offered once unchanged across checks");
    assert_eq!(offered.sha256.as_deref(), Some(digest(&growing).as_str()));
    assert_eq!(files_below(&fixture.captures), [] as [std::path::PathBuf; 0]);
}

#[tokio::test]
async fn sha_duplicate_skipped_incl_same_import_and_import_new() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    // A frame already indexed in the library, never hashed by the catalog.
    let indexed = light(
        &fixture.captures.join("existing/NGC7000_Ha_000.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-04-11T22:00:00",
    );
    assert_eq!(
        scan_support::scan_to_end(&fixture.library, fixture.captures_id).await.state,
        ScanState::Completed
    );
    let indexed_id =
        fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap()[0].id;
    fs::copy(&indexed, card.join("copy_of_000.fits")).unwrap();
    let a = light(&card.join("a.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    fs::copy(&a, card.join("b.fits")).unwrap();
    light(&card.join("c.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let source = fixture.library.save_import_source("SD card".into(), native(card)).await.unwrap();

    let first = fixture
        .library
        .preview_import(ImportSourceSpec::Saved { id: source.id }, CHECK)
        .await
        .unwrap();
    assert_eq!(first.source_id, Some(source.id));
    assert_eq!(
        item(&first, "copy_of_000.fits").duplicate,
        Some(ImportDuplicate::IndexedFrame { asset_id: indexed_id }),
        "a file matching an indexed frame is skipped"
    );
    assert_eq!(item(&first, "copy_of_000.fits").phase, ImportItemPhase::Duplicate);
    let a_seq = item(&first, "a.fits").seq;
    assert_eq!(item(&first, "a.fits").phase, ImportItemPhase::Ready);
    assert_eq!(
        item(&first, "b.fits").duplicate,
        Some(ImportDuplicate::SameImport { seq: a_seq, source_path: native(&a) }),
        "only the first copy within an import is imported"
    );
    assert_eq!(first.summary.duplicates, 2);

    let trash = fixture.trash();
    let done = fixture.run(&first, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(done.summary.imported, 2, "a and c");
    assert_eq!(done.summary.duplicates, 2);
    let sources = fixture.library.import_sources().await.unwrap();
    assert!(sources[0].source.last_imported_at.is_some(), "the source records its import");

    // New frames, and an earlier frame copied back under a new name.
    light(&card.join("d.fits"), Some("NGC7000"), "Ha", "2026-04-13T22:00:00");
    light(&card.join("e.fits"), Some("NGC7000"), "Ha", "2026-04-13T22:05:00");
    fs::copy(&a, card.join("a_again.fits")).unwrap();
    let again = fixture
        .library
        .preview_import(ImportSourceSpec::Saved { id: source.id }, CHECK)
        .await
        .unwrap();
    for relative in ["a.fits", "b.fits", "c.fits", "a_again.fits"] {
        assert_eq!(
            item(&again, relative).duplicate,
            Some(ImportDuplicate::SameSource { operation_id: first.id }),
            "{relative} was already imported from this source"
        );
    }
    assert_eq!(item(&again, "d.fits").phase, ImportItemPhase::Ready);
    assert_eq!(item(&again, "e.fits").phase, ImportItemPhase::Ready);

    let done = fixture.run(&again, ImportMode::Copy, &trash).await;
    assert_eq!(done.summary.imported, 2, "Import new imports only the new frames");
    assert_eq!(done.summary.duplicates, 5);
    let copies_of_a = files_below(&fixture.captures)
        .iter()
        .filter(|path| digest(&fixture.captures.join(path)) == digest(&a))
        .count();
    assert_eq!(copies_of_a, 1, "no second copy is created");
}

#[tokio::test]
async fn collision_with_different_bytes_blocks_item() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let one = light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let two = light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    light(&card.join("light_003.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
    let folder = fixture.captures.join("Ha/2026-04-12/light".split('/').collect::<PathBuf>());
    fs::create_dir_all(&folder).unwrap();
    let occupant = folder.join("light_001.fits");
    fs::write(&occupant, b"a different frame that happens to share the name").unwrap();
    let occupant_digest = digest(&occupant);
    fs::copy(&two, folder.join("light_002.fits")).unwrap();

    let preview = fixture.preview().await;
    let blocked = item(&preview, "light_001.fits");
    assert_eq!(blocked.phase, ImportItemPhase::Blocked);
    assert_eq!(blocked.block, Some(ImportBlock::Collision { path: native(&occupant) }));
    let same = item(&preview, "light_002.fits");
    assert_eq!(same.phase, ImportItemPhase::Duplicate, "identical bytes are a duplicate");
    assert!(matches!(same.duplicate, Some(ImportDuplicate::AtDestination { .. })));
    assert_eq!(item(&preview, "light_003.fits").phase, ImportItemPhase::Ready);

    let left_out = fixture
        .library
        .set_import_excluded(preview.id, preview.revision, blocked.seq, true)
        .await
        .unwrap();
    assert_eq!(item(&left_out, "light_001.fits").phase, ImportItemPhase::Excluded);
    let trash = fixture.trash();
    let done = fixture.run(&left_out, ImportMode::Copy, &trash).await;
    assert_eq!(item(&done, "light_003.fits").phase, ImportItemPhase::Copied, "others proceed");
    assert_eq!(item(&done, "light_001.fits").phase, ImportItemPhase::Excluded);
    assert_eq!(digest(&occupant), occupant_digest, "PlateVault never overwrites the file");

    // A changed template routes the blocked frame somewhere free.
    fixture
        .library
        .save_naming_template(NamingFrameType::Light, "{target}/{date}/{filter}/")
        .await
        .unwrap();
    let moved_on = fixture.preview().await;
    let free = item(&moved_on, "light_001.fits");
    assert_eq!(free.phase, ImportItemPhase::Ready);
    assert_eq!(destination_text(free), rel("2026-04-12/Ha/light_001.fits").display());
    assert_eq!(digest(&one), free.sha256.clone().unwrap());
}

#[tokio::test]
async fn copy_verifies_and_leaves_source() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
        flat(&card.join("flat_001.fits"), "Ha", "2026-04-12T21:00:00"),
    ];
    let before: Vec<String> = sources.iter().map(|source| digest(source)).collect();

    let preview = fixture.preview().await;
    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(done.mode, Some(ImportMode::Copy));
    for (source, digest_before) in sources.iter().zip(&before) {
        let relative = source.file_name().unwrap().to_str().unwrap();
        let copied = item(&done, relative);
        assert_eq!(copied.phase, ImportItemPhase::Copied, "{relative}");
        assert!(copied.landed);
        assert_eq!(copied.sha256.as_ref(), Some(digest_before));
        assert_eq!(&digest(&fixture.destination(copied)), digest_before, "re-read matches");
        assert_eq!(&digest(source), digest_before, "the source is unchanged");
    }
    assert!(trash.moved().is_empty(), "Copy never asks the OS Trash for anything");
    assert_eq!(done.summary.imported, 3);
    assert_eq!(done.summary.sources_trashed, 0);
}

#[tokio::test]
async fn a_settled_copy_import_is_one_activity_row_after_reopening() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    // A standalone Copy is its own row.
    let loose = fixture.temp.path().join("loose.fits");
    fs::write(&loose, b"loose frame").unwrap();
    let drafts = vec![StorageItemDraft {
        source: fixture.library.review_storage_entry(native(&loose)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(&fixture.captures),
            relative: native(Path::new("loose/loose.fits")),
        }),
    }];
    let copy = fixture
        .library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    let copied = fixture.library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    assert_eq!(copied.items[0].outcome, Some(ItemOutcome::Copied));

    let reopened = Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
    let rows = reopened.catalog().activity_operations(None, 0, 100).await.unwrap();
    let listed: Vec<(Uuid, ActivityKind)> = rows
        .iter()
        .filter(|row| matches!(row.kind, ActivityKind::Import | ActivityKind::Transfer))
        .map(|row| (row.id, row.kind))
        .collect();
    assert_eq!(listed.len(), 2, "the Import and the standalone Copy, nothing twice: {listed:?}");
    assert!(listed.contains(&(done.id, ActivityKind::Import)));
    assert!(listed.contains(&(copy, ActivityKind::Transfer)));
    let import = rows.iter().find(|row| row.id == done.id).unwrap();
    assert_eq!(import.status, OperationStatus::Succeeded);
}

#[tokio::test]
async fn move_trashes_source_only_after_verify_and_reverify() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
        light(&card.join("light_003.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00"),
    ];
    let snapshot: Vec<String> = sources.iter().map(|source| digest(source)).collect();
    let preview = fixture.preview().await;
    let destinations: Vec<(PathBuf, PathBuf)> = sources
        .iter()
        .map(|source| {
            let relative = source.file_name().unwrap().to_str().unwrap();
            (source.clone(), fixture.destination(item(&preview, relative)))
        })
        .collect();

    // A tool rewrites light_002 in place, keeping its size and modification
    // time, after its copy verified and right before its source would move.
    let drifting = sources[1].clone();
    let verified_at_move = Arc::new(Mutex::new(Vec::new()));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    trash.on_support = Some(Box::new(move |entry| {
        if entry == drifting {
            let modified = fs::metadata(entry).unwrap().modified().unwrap();
            let mut file = fs::OpenOptions::new().write(true).open(entry).unwrap();
            file.seek(SeekFrom::Start(2880)).unwrap();
            file.write_all(&[7; 16]).unwrap();
            file.set_modified(modified).unwrap();
            file.sync_all().unwrap();
        }
    }));
    {
        let (log, destinations, snapshot) =
            (Arc::clone(&verified_at_move), destinations.clone(), snapshot.clone());
        trash.after_move = Some(Box::new(move |entry| {
            let index = destinations.iter().position(|(source, _)| source == entry).unwrap();
            let destination = &destinations[index].1;
            log.lock().push(destination.exists() && digest(destination) == snapshot[index]);
        }));
    }
    let trash = Arc::new(trash);

    let done = fixture.run(&preview, ImportMode::Move, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "light_001.fits").phase, ImportItemPhase::Moved);
    assert_eq!(item(&done, "light_003.fits").phase, ImportItemPhase::Moved);
    let kept = item(&done, "light_002.fits");
    assert_eq!(kept.phase, ImportItemPhase::SourceKept, "a drifted source is kept");
    assert_eq!(reason_code(kept), Some(ReasonCode::SourceDrift), "and the item is named");
    assert!(sources[1].exists(), "the drifted source stays in place");
    assert_ne!(digest(&sources[1]), snapshot[1]);
    assert_eq!(digest(&destinations[1].1), snapshot[1], "both versions are kept");
    assert_eq!(trash.moved(), vec![sources[0].clone(), sources[2].clone()]);
    assert_eq!(
        *verified_at_move.lock(),
        vec![true, true],
        "each source left only once its destination held the verified snapshot"
    );
    assert!(!sources[0].exists() && !sources[2].exists());
    assert_eq!(done.summary.sources_trashed, 2);
    assert_eq!(done.summary.sources_kept, 1);
    assert_eq!(done.summary.failed_verification, 1);
}

#[tokio::test]
async fn no_trash_volume_reports_copied_source_kept() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    trash.support = TrashSupport::Unsupported {
        reason: TrashUnsupported::DeletesImmediately,
        detail: "the smbfs network volume has no Trash: macOS deletes items there immediately"
            .into(),
    };
    let trash = Arc::new(trash);

    let preview = fixture.preview().await;
    let done = fixture.run(&preview, ImportMode::Move, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    for source in &sources {
        let relative = source.file_name().unwrap().to_str().unwrap();
        let kept = item(&done, relative);
        assert_eq!(kept.phase, ImportItemPhase::SourceKept, "copied, source kept");
        assert_eq!(reason_code(kept), Some(ReasonCode::TrashUnsupported));
        assert!(kept.landed);
        assert_eq!(digest(&fixture.destination(kept)), digest(source));
        assert!(source.exists(), "nothing is permanently deleted");
    }
    assert_eq!(trash.moved(), [] as [std::path::PathBuf; 0]);
    assert_eq!(done.summary.sources_kept, 2);
    assert_eq!(done.summary.sources_trashed, 0);
    assert_eq!(done.summary.imported, 2);
}

#[cfg(unix)]
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

#[cfg(unix)]
#[tokio::test]
async fn network_source_unmount_resumes() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
        light(&card.join("light_003.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00"),
    ];
    let unmounted = fixture.temp.path().join("share").join("card (unmounted)");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        // The share drops right after the first source reached the OS Trash.
        let (card, unmounted) = (card.clone(), unmounted.clone());
        let dropped = AtomicBool::new(false);
        trash.after_move = Some(Box::new(move |_| {
            if !dropped.swap(true, Ordering::AcqRel) {
                fs::rename(&card, &unmounted).unwrap();
            }
        }));
    }
    let trash = Arc::new(trash);
    let preview = fixture.preview().await;

    let interrupted = fixture.run(&preview, ImportMode::Move, &trash).await;

    assert_eq!(interrupted.state, ImportState::Interrupted);
    assert_eq!(interrupted.source_availability, Availability::Offline);
    let first = item(&interrupted, "light_001.fits");
    assert_eq!(first.phase, ImportItemPhase::Moved, "a verified item keeps its state");
    let first_destination = fixture.destination(first);
    let first_inode = inode(&first_destination);
    for relative in ["light_002.fits", "light_003.fits"] {
        assert_eq!(item(&interrupted, relative).phase, ImportItemPhase::Pending, "{relative}");
    }
    assert_eq!(trash.moved(), vec![sources[0].clone()], "no unverified source is trashed");
    assert_eq!(interrupted.summary.pending, 2);

    fs::rename(&unmounted, &card).unwrap();
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    assert_eq!(resumed.source_availability, Availability::Available);
    for relative in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "{relative}");
    }
    assert_eq!(inode(&first_destination), first_inode, "a verified item is not copied again");
    assert_eq!(trash.moved(), sources.to_vec());
    let landed = files_below(&fixture.captures);
    assert_eq!(landed.len(), 3, "one copy each and no partial copy left behind: {landed:?}");
}

#[tokio::test]
async fn imported_lights_appear_in_sessions_without_inbox() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("NGC7000_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("NGC7000_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    light(&card.join("mystery_001.fits"), None, "OIII", "2026-04-12T23:00:00");
    light(&card.join("mystery_002.fits"), None, "OIII", "2026-04-12T23:05:00");
    flat(&card.join("flat_001.fits"), "Ha", "2026-04-12T21:00:00");
    dark(&card.join("dark_001.fits"), "2026-04-12T20:00:00");

    let preview = fixture.preview().await;
    let mystery = item(&preview, "mystery_001.fits");
    assert_eq!(destination_text(mystery), rel("OIII/2026-04-12/light/mystery_001.fits").display());
    assert_eq!(mystery.fallbacks, [], "the missing Target is left out, not a fallback");
    assert_eq!(mystery.omitted, ["target"]);

    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert!(done.items.iter().all(|item| item.indexed), "indexed as landed: {:?}", done.items);
    let sessions = fixture.library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2, "the lights appear in Sessions with no confirm step");
    assert_eq!(sessions.iter().map(|summary| summary.asset_count).sum::<u64>(), 4);
    assert!(sessions.iter().all(|summary| summary.location_ids == vec![fixture.captures_id]));
    let calibration =
        fixture.library.catalog().location_assets(fixture.calibration_id.unwrap()).await.unwrap();
    assert_eq!(calibration.len(), 2, "calibration frames land in the Calibration library");
    let mut mystery_session = None;
    for summary in &sessions {
        let detail = fixture.library.catalog().session(summary.session.id).await.unwrap();
        assert!(
            detail.assets.iter().all(|asset| calibration.iter().all(|frame| frame.id != asset.id)),
            "no calibration frame appears in Sessions"
        );
        if detail.assets.iter().all(|asset| asset.effective.object.is_none()) {
            mystery_session = Some(summary.session.id);
        }
    }
    let mystery_session = mystery_session.expect("a session holds the lights with no OBJECT");
    let associations = fixture.library.catalog().associations(mystery_session).await.unwrap();
    assert!(
        !associations.iter().any(|association| association.kind == AssociationKind::Target
            && association.state == AssociationState::Confirmed),
        "import confirms no Target: the session needs one"
    );
}

#[tokio::test]
async fn missing_calibration_role_blocks_only_calibration_items() {
    let fixture = Fixture::with_calibration(false).await;
    let card = &fixture.card;
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    flat(&card.join("flat_001.fits"), "Ha", "2026-04-12T21:00:00");
    dark(&card.join("dark_001.fits"), "2026-04-12T20:00:00");

    let preview = fixture.preview().await;
    for relative in ["flat_001.fits", "dark_001.fits"] {
        let held = item(&preview, relative);
        assert_eq!(held.phase, ImportItemPhase::Blocked, "{relative}");
        assert_eq!(held.block, Some(ImportBlock::MissingRole { role: LocationRole::Calibration }));
    }
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&preview, relative).phase, ImportItemPhase::Ready, "{relative}");
    }

    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(done.summary.imported, 2, "the lights import");
    assert_eq!(done.summary.blocked, 2, "only the calibration items are held");
    assert_eq!(item(&done, "flat_001.fits").phase, ImportItemPhase::Blocked);
}

#[tokio::test]
async fn unknown_filter_prompt_holds_nothing_back() {
    let fixture = Fixture::new().await;
    // An indexed session from this camera and telescope, confirmed to RedCat.
    light(
        &fixture.captures.join("earlier/NGC7000_OIII_000.fits"),
        Some("NGC7000"),
        "OIII",
        "2026-04-01T22:00:00",
    );
    assert_eq!(
        scan_support::scan_to_end(&fixture.library, fixture.captures_id).await.state,
        ScanState::Completed
    );
    let redcat = fixture
        .library
        .catalog()
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "RedCat".into(),
                camera: Some("ZWO ASI2600MM Pro".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: Some(ColorKind::Mono),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let oiii = RigFilter {
        id: Uuid::new_v4(),
        name: "OIII".into(),
        match_values: vec!["OIII".into()],
        bands: vec![Band::Oiii],
    };
    let listed = fixture.library.save_rig_filters(redcat.id, &[oiii], 0).await.unwrap();
    let sessions = fixture.library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = &sessions[0].session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    fixture.library.catalog().confirm_equipment(&[expected], redcat.id).await.unwrap();
    let card = &fixture.card;
    light(&card.join("Ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("OIII_001.fits"), Some("NGC7000"), "OIII", "2026-04-12T23:00:00");

    let preview = fixture.preview().await;

    let unknown = item(&preview, "Ha_001.fits");
    assert_eq!(unknown.rig, Some(ImportRig { equipment_id: redcat.id, name: "RedCat".into() }));
    assert_eq!(
        unknown.unknown_filter,
        Some(UnknownFilter {
            equipment_id: redcat.id,
            rig_name: "RedCat".into(),
            value: "Ha".into(),
        }),
        "the preview offers Add Ha to RedCat"
    );
    assert_eq!(unknown.phase, ImportItemPhase::Ready, "the prompt holds nothing back");
    let known = item(&preview, "OIII_001.fits");
    assert_eq!(known.unknown_filter, None);
    assert_eq!(known.phase, ImportItemPhase::Ready);
    assert_eq!(
        fixture.library.rig(redcat.id).await.unwrap().filters,
        listed.filters,
        "previewing changes no rig"
    );
}

#[tokio::test]
async fn untyped_master_names_held_unclassified() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    untyped(&card.join("masterDark_300s.fits"), "2026-04-12T23:00:00");
    frame(
        &card.join("darks/stack_001.fits"),
        &[
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-04-12T23:05:00'"),
            ("INSTRUME", CAMERA),
        ],
    );

    let preview = fixture.preview().await;

    for relative in ["masterDark_300s.fits", "darks/stack_001.fits"] {
        let held = item(&preview, relative);
        assert_eq!(
            (held.classification, held.phase),
            (None, ImportItemPhase::Unclassified),
            "{relative}: a name never stands in for a frame-type header"
        );
        assert_eq!(held.destination_location_id, None, "{relative}");
    }
}

/// Put a different, empty folder at `folder`'s path: the path still resolves
/// to a folder, but not the one recorded. Returns where the original went.
fn replace_folder(folder: &Path) -> PathBuf {
    let original = folder.with_extension("original");
    fs::rename(folder, &original).unwrap();
    fs::create_dir(folder).unwrap();
    original
}

fn restore_folder(folder: &Path, original: &Path) {
    fs::remove_dir_all(folder).unwrap();
    fs::rename(original, folder).unwrap();
}

#[tokio::test]
async fn replaced_destination_folder_interrupts_with_nothing_written() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let preview = fixture.preview().await;
    let started =
        fixture.library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let original = replace_folder(&fixture.captures);
    let trash = fixture.trash();

    let outcome = fixture.library.run_import(started.id, as_dyn(&trash)).await;

    assert!(trash.moved().is_empty(), "no source is trashed");
    let written = files_below(&fixture.captures);
    assert!(written.is_empty(), "nothing is written into the other folder: {written:?}");
    let interrupted = outcome.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted);
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&interrupted, relative).phase, ImportItemPhase::Pending, "{relative}");
    }
    assert!(sources.iter().all(|source| source.exists()), "every source stays in place");

    restore_folder(&fixture.captures, &original);
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "{relative}");
    }
    assert_eq!(files_below(&fixture.captures).len(), 2);
}

#[tokio::test]
async fn replaced_source_folder_interrupts_until_it_returns() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let preview = fixture.preview().await;
    let started =
        fixture.library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let original = replace_folder(card);
    let trash = fixture.trash();

    let outcome = fixture.library.run_import(started.id, as_dyn(&trash)).await;

    assert!(trash.moved().is_empty(), "no source is trashed");
    assert!(files_below(&fixture.captures).is_empty(), "nothing is copied");
    let interrupted = outcome.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted);
    assert_ne!(
        interrupted.source_availability,
        Availability::Available,
        "another folder at the source path is not the previewed source"
    );
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&interrupted, relative).phase, ImportItemPhase::Pending, "{relative}");
    }

    restore_folder(card, &original);
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    assert_eq!(resumed.source_availability, Availability::Available);
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "{relative}");
    }
    assert_eq!(trash.moved(), sources.to_vec());
}

#[tokio::test]
async fn destination_offline_before_indexing_interrupts_until_indexed() {
    let fixture = Fixture::new().await;
    untyped(&fixture.card.join("frame_a.fits"), "2026-04-12T23:00:00");
    let unmounted = fixture.calibration.with_extension("unmounted");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        // The Calibration volume drops right after the last source reached the
        // OS Trash, before its landed copy is indexed.
        let (calibration, unmounted) = (fixture.calibration.clone(), unmounted.clone());
        trash.after_move = Some(Box::new(move |_| fs::rename(&calibration, &unmounted).unwrap()));
    }
    let trash = Arc::new(trash);
    let preview = fixture.preview().await;
    let seq = item(&preview, "frame_a.fits").seq;
    let typed = fixture
        .library
        .set_import_type(preview.id, preview.revision, seq, Some(NamingFrameType::Flat))
        .await
        .unwrap();

    let interrupted = fixture.run(&typed, ImportMode::Move, &trash).await;

    assert_eq!(interrupted.state, ImportState::Interrupted, "the landed copy is not indexed yet");
    let moved = item(&interrupted, "frame_a.fits");
    assert_eq!(moved.phase, ImportItemPhase::Moved, "a verified item keeps its state");
    assert!(!moved.indexed);

    fs::rename(&unmounted, &fixture.calibration).unwrap();
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    assert!(item(&resumed, "frame_a.fits").indexed, "Retry indexes the landed copy");
    let calibration =
        fixture.library.catalog().location_assets(fixture.calibration_id.unwrap()).await.unwrap();
    assert_eq!(calibration.len(), 1);
    assert_eq!(
        calibration[0].effective.image_type.as_deref(),
        Some("Flat"),
        "the type the user set is recorded"
    );
}

// ── Import review: sessions split by framing (LIB-FR-04/24, LIB-AC-31) ───────

/// A pointed light `minute` after 19:00 UTC on `day` October (14 unless
/// set), its centre `offset` arcminutes north of the first framing, with the
/// fixture's 4×4 pixels at 3.76 µm behind 250 mm.
#[derive(Clone, Copy)]
struct Pointed {
    day: u32,
    minute: u32,
    offset: f64,
    rotatang: f64,
    sky_angle: f64,
    exposure: u32,
    object: &'static str,
}

impl Pointed {
    const fn at(minute: u32) -> Self {
        Self {
            day: 14,
            minute,
            offset: 0.0,
            rotatang: 12.4,
            sky_angle: 12.4,
            exposure: 300,
            object: "NGC7000",
        }
    }

    const fn day(self, day: u32) -> Self {
        Self { day, ..self }
    }

    const fn offset(self, offset: f64) -> Self {
        Self { offset, ..self }
    }

    const fn rotatang(self, rotatang: f64) -> Self {
        Self { rotatang, ..self }
    }

    const fn sky_angle(self, sky_angle: f64) -> Self {
        Self { sky_angle, ..self }
    }

    const fn exposure(self, exposure: u32) -> Self {
        Self { exposure, ..self }
    }

    const fn object(self, object: &'static str) -> Self {
        Self { object, ..self }
    }

    fn write(self, path: &Path) {
        let (day, minute) = (self.day, self.minute);
        let cards = [
            ("IMAGETYP", "'LIGHT'".to_owned()),
            ("FILTER", "'Ha'".into()),
            ("EXPTIME", self.exposure.to_string()),
            ("GAIN", "100".into()),
            (
                "DATE-OBS",
                format!("'2026-10-{day:02}T{:02}:{:02}:00'", 19 + minute / 60, minute % 60),
            ),
            ("INSTRUME", CAMERA.into()),
            ("TELESCOP", TELESCOPE.into()),
            ("OBJECT", format!("'{}'", self.object)),
            ("FOCALLEN", "250".into()),
            ("XPIXSZ", "3.76".into()),
            ("RA", format!("{POINTING_RA:.7}")),
            ("DEC", format!("{:.9}", POINTING_DEC + self.offset / 60.0)),
            ("ROTATANG", format!("{:.1}", self.rotatang)),
            ("OBJCTROT", format!("{:.1}", self.sky_angle)),
        ];
        let cards: Vec<(&str, &str)> =
            cards.iter().map(|(key, value)| (*key, value.as_str())).collect();
        frame(path, &cards);
    }
}

/// Where the first framing of every pointed fixture points.
const POINTING_RA: f64 = 314.68;
const POINTING_DEC: f64 = 44.31;

/// LIB-AC-31's night on the card, scaled down to keep the import suite fast
/// (the grouping tests use its full 25/15/20): 5 lights before a meridian flip,
/// 3 after it at the same framing, and 4 pointing 8′ away, beyond the 5′
/// default centre limit.
fn flip_night(card: &Path) {
    for index in 0..12_u32 {
        let shot = match index {
            0..5 => Pointed::at(index).offset(0.3),
            5..8 => Pointed::at(index + 5).offset(-0.2).sky_angle(192.4),
            _ => Pointed::at(index + 10).offset(8.0),
        };
        shot.write(&card.join(format!("lights/NGC7000_Ha_{index:03}.fits")));
    }
}

fn session_sizes(operation: &ImportOperation) -> Vec<(Option<u32>, usize, bool)> {
    operation
        .sessions
        .iter()
        .map(|session| (session.framing, session.items.len(), session.merged))
        .collect()
}

#[tokio::test]
async fn review_shows_the_framing_split_and_merges_and_resplits_before_anything_is_written() {
    let fixture = Fixture::new().await;
    flip_night(&fixture.card);
    for index in 0..2_u32 {
        let path = fixture.card.join(format!("short/NGC7000_Ha_120s_{index}.fits"));
        Pointed::at(130 + index).exposure(120).write(&path);
    }
    let library = &fixture.library;

    let preview = fixture.preview().await;

    let long: Vec<&ImportSession> =
        preview.sessions.iter().filter(|s| s.exposure_seconds == Some(300.0)).collect();
    let (first, second) = (long[0], long[1]);
    assert_eq!(long.len(), 2, "the flip does not split; the shifted framing does");
    assert_eq!((first.framing, first.items.len()), (Some(1), 8));
    assert_eq!((second.framing, second.items.len()), (Some(2), 4), "\"· framing 2\"");
    assert_eq!(first.key, second.key);
    assert_eq!(first.filter.as_deref(), Some("Ha"));
    assert_eq!(first.object.as_deref(), Some("NGC7000"));
    assert_eq!(first.night.map(|night| night.to_string()).as_deref(), Some("2026-10-14"));
    let short = preview.sessions.iter().find(|s| s.exposure_seconds == Some(120.0)).unwrap();
    assert_eq!(short.items.len(), 2, "exposure still splits");

    let refused = library
        .merge_import_sessions(preview.id, preview.revision, &[first.items[0], short.items[0]])
        .await;
    assert!(
        matches!(refused, Err(LibraryError::InvalidInput(_))),
        "sessions of two exposures never merge: {refused:?}"
    );
    let merged = library
        .merge_import_sessions(preview.id, preview.revision, &[first.items[0], second.items[2]])
        .await
        .unwrap();
    let merged_long: Vec<_> =
        merged.sessions.iter().filter(|s| s.exposure_seconds == Some(300.0)).collect();
    assert_eq!(merged_long.len(), 1, "the review shows one session");
    assert_eq!((merged_long[0].items.len(), merged_long[0].merged), (12, true));
    assert!(merged.revision > preview.revision);
    let stale = library.resplit_import_session(preview.id, preview.revision, first.items[0]).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");

    let resplit =
        library.resplit_import_session(merged.id, merged.revision, second.items[0]).await.unwrap();
    assert_eq!(session_sizes(&resplit), session_sizes(&preview), "the two sessions return");
    let nothing =
        library.resplit_import_session(resplit.id, resplit.revision, first.items[0]).await;
    assert!(matches!(nothing, Err(LibraryError::InvalidInput(_))), "{nothing:?}");

    assert!(files_below(&fixture.captures).is_empty(), "nothing is written before Start");
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert!(sessions.is_empty(), "no session exists before the import is confirmed");
}

async fn light_sessions(fixture: &Fixture) -> Vec<Session> {
    let mut sessions: Vec<Session> = fixture
        .library
        .catalog()
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.session)
        .collect();
    sessions.sort_by_key(|session| session.framing.as_ref().map(|framing| framing.ordinal));
    sessions
}

#[tokio::test]
async fn intake_creates_the_sessions_review_showed() {
    let fixture = Fixture::new().await;
    flip_night(&fixture.card);
    let preview = fixture.preview().await;

    let done = fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;

    assert_eq!(done.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    let shape: Vec<(Option<u32>, usize)> = sessions
        .iter()
        .map(|session| (session.framing.as_ref().map(|f| f.ordinal), session.asset_ids.len()))
        .collect();
    assert_eq!(shape, [(Some(1), 8), (Some(2), 4)], "one session per framing (LIB-AC-31)");
}

#[tokio::test]
async fn a_merge_made_in_review_sets_the_session_intake_creates() {
    let fixture = Fixture::new().await;
    flip_night(&fixture.card);
    let preview = fixture.preview().await;
    let seqs: Vec<u32> = preview.sessions.iter().map(|session| session.items[0]).collect();
    let merged =
        fixture.library.merge_import_sessions(preview.id, preview.revision, &seqs).await.unwrap();

    let done = fixture.run(&merged, ImportMode::Copy, &fixture.trash()).await;

    assert_eq!(done.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the merged session, not the split");
    assert_eq!(sessions[0].asset_ids.len(), 12);
    let framing = sessions[0].framing.as_ref().unwrap();
    assert!(framing.label.is_some(), "the merge is recorded on the frames");
    let assets = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
    assert!(assets.iter().all(|asset| asset.effective.framing_label == framing.label));
    assert!(assets.iter().all(|asset| asset.observed.framing_label.is_none()));
}

// ── Import review: each session's Target (D-W129, J31 S3/S5a/S9) ────────────

/// A saved user Target at the fixtures' first framing, so pointing matches it.
async fn saved_target_at_the_pointing(library: &Library) -> TargetCandidate {
    saved_target_north(library, "Pelican West", 0.0).await
}

/// A saved user Target `arcsec` north of the fixtures' first framing; the
/// fixture's 12″ field holds it within 6″.
async fn saved_target_north(library: &Library, designation: &str, arcsec: f64) -> TargetCandidate {
    let candidate = user_target(&UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::Other,
        coordinates: Some(SkyCoordinates {
            ra_deg: POINTING_RA,
            dec_deg: POINTING_DEC + arcsec / 3600.0,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap().candidate
}

#[tokio::test]
async fn several_pointing_matches_keep_unclassified_and_recommend_the_nearest() {
    let fixture = Fixture::new().await;
    // Designation order is the reverse of distance, so only the ranking
    // by field-centre separation recommends "Zeta Near".
    let near = saved_target_north(&fixture.library, "Zeta Near", 1.0).await;
    saved_target_north(&fixture.library, "Alpha Far", 4.0).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }

    let preview = fixture.preview().await;

    let [session] = preview.sessions.as_slice() else { panic!("{:?}", preview.sessions) };
    assert_eq!(session.target, None, "Unclassified stays preselected");
    assert!(!session.target_chosen);
    let recommended = session.recommended.as_ref().expect("the nearer Target is recommended");
    assert_eq!((recommended.id, recommended.designation.as_str()), (near.id, "Zeta Near"));
    for light in &preview.items {
        // Nothing files under a recommended Target: `{target}` is left out.
        let name = Path::new(&light.relative_path.display()).file_name().unwrap().to_owned();
        let expected = rel(&format!("Ha/2026-10-14/light/{}", name.to_string_lossy()));
        assert_eq!(destination_text(light), expected.display());
        assert_eq!(light.target_id, None);
    }

    let chosen = fixture
        .library
        .choose_import_target(preview.id, preview.revision, session.items[0], Some(recommended.id))
        .await
        .unwrap();
    assert_eq!(chosen.sessions[0].target.as_ref().map(|target| target.id), Some(near.id));
    assert!(chosen.items.iter().all(|light| destination_text(light).starts_with("Zeta Near")));
}

/// The Target confirmed on the library session holding `asset_count` frames.
async fn confirmed_targets(fixture: &Fixture) -> Vec<(usize, Option<Uuid>)> {
    let mut confirmed = Vec::new();
    for session in light_sessions(fixture).await {
        let associations = fixture.library.catalog().associations(session.id).await.unwrap();
        let target = associations
            .iter()
            .find(|association| {
                association.kind == AssociationKind::Target
                    && association.state == AssociationState::Confirmed
            })
            .and_then(|association| association.subject_id);
        confirmed.push((session.asset_ids.len(), target));
    }
    confirmed
}

#[tokio::test]
async fn a_pointed_session_is_prefilled_with_the_target_its_pointing_matches() {
    let fixture = Fixture::new().await;
    let target = saved_target_at_the_pointing(&fixture.library).await;
    for minute in 0..3_u32 {
        let path = fixture.card.join(format!("lights/M31_Ha_{minute}.fits"));
        Pointed::at(minute).object("M31").write(&path);
    }

    let preview = fixture.preview().await;

    let [session] = preview.sessions.as_slice() else { panic!("{:?}", preview.sessions) };
    let prefilled = session.target.as_ref().expect("the pointing matches the saved Target");
    assert_eq!((prefilled.id, prefilled.designation.as_str()), (target.id, "Pelican West"));
    assert!(!session.target_chosen, "prefilled, not chosen");
    assert_eq!(session.object.as_deref(), Some("M31"), "OBJECT is shown, only as a hint");
    for light in &preview.items {
        assert!(
            destination_text(light).starts_with(&rel("Pelican West/Ha/2026-10-14/light").display()),
            "{{target}} is the Target, never OBJECT: {}",
            destination_text(light)
        );
        assert_eq!(light.fallbacks, []);
    }

    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(confirmed_targets(&fixture).await, [(3, Some(target.id))], "filed under it");
}

#[tokio::test]
async fn a_session_with_no_pointing_or_no_match_imports_under_unclassified() {
    let fixture = Fixture::new().await;
    // No Target lies in these lights' field, and OBJECT names a seed Target.
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("pointed_{minute}.fits")));
    }
    light(&fixture.card.join("plain_1.fits"), Some("NGC7000"), "OIII", "2026-10-14T23:00:00");
    light(&fixture.card.join("plain_2.fits"), Some("NGC7000"), "OIII", "2026-10-14T23:05:00");

    let preview = fixture.preview().await;

    assert_eq!(preview.sessions.len(), 2);
    for session in &preview.sessions {
        assert_eq!(session.target, None, "Unclassified is preselected: {session:?}");
        assert!(!session.target_chosen, "and no Target is chosen");
        assert_eq!(session.object.as_deref(), Some("NGC7000"), "OBJECT stays a hint");
    }
    for light in &preview.items {
        // OBJECT names no folder: `{target}` is left out.
        let name = Path::new(&light.relative_path.display()).file_name().unwrap().to_owned();
        let name = name.to_string_lossy();
        let filter = if name.starts_with("plain") { "OIII" } else { "Ha" };
        let expected = rel(&format!("{filter}/2026-10-14/light/{name}"));
        assert_eq!(destination_text(light), expected.display());
        assert_eq!(light.fallbacks, [], "the missing Target is left out, not a fallback");
    }
    assert_eq!(preview.summary.ready, 4, "Import is available with no Target chosen");

    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let confirmed = confirmed_targets(&fixture).await;
    assert_eq!(confirmed.len(), 2);
    assert!(confirmed.iter().all(|(_, target)| target.is_none()), "{confirmed:?}");
}

#[tokio::test]
async fn choosing_a_target_files_that_session_under_it() {
    let fixture = Fixture::new().await;
    let target = saved_target_at_the_pointing(&fixture.library).await;
    // One session without pointing, one prefilled from its pointing.
    light(&fixture.card.join("plain_1.fits"), Some("NGC7000"), "Ha", "2026-10-14T23:00:00");
    light(&fixture.card.join("plain_2.fits"), Some("NGC7000"), "Ha", "2026-10-14T23:05:00");
    Pointed::at(0).exposure(120).write(&fixture.card.join("pointed_1.fits"));
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let plain = item(&preview, "plain_1.fits").seq;
    let pointed = item(&preview, "pointed_1.fits").seq;

    let stale = library.choose_import_target(preview.id, 0, plain, Some(target.id)).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let unknown = library
        .choose_import_target(preview.id, preview.revision, plain, Some(Uuid::new_v4()))
        .await;
    assert!(matches!(unknown, Err(LibraryError::NotFound(_))), "{unknown:?}");
    let chosen = library
        .choose_import_target(preview.id, preview.revision, plain, Some(target.id))
        .await
        .unwrap();
    let chosen =
        library.choose_import_target(chosen.id, chosen.revision, pointed, None).await.unwrap();

    let session_of = |seq: u32| {
        chosen.sessions.iter().find(|session| session.items.contains(&seq)).unwrap().clone()
    };
    let (plain_session, pointed_session) = (session_of(plain), session_of(pointed));
    assert_eq!(plain_session.target.as_ref().map(|t| t.id), Some(target.id));
    assert!(plain_session.target_chosen);
    assert_eq!(pointed_session.target, None, "the user picked Unclassified over the prefill");
    assert!(pointed_session.target_chosen);
    assert_eq!(
        destination_text(item(&chosen, "plain_2.fits")),
        rel("Pelican West/Ha/2026-10-14/light/plain_2.fits").display(),
        "the whole session moves under the chosen Target at once"
    );
    assert_eq!(
        destination_text(item(&chosen, "pointed_1.fits")),
        rel("Ha/2026-10-14/light/pointed_1.fits").display(),
        "an Unclassified session leaves `{{target}}` out"
    );

    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let mut confirmed = confirmed_targets(&fixture).await;
    confirmed.sort_by_key(|(count, _)| *count);
    assert_eq!(confirmed, [(1, None), (2, Some(target.id))]);
}

fn camera(model: &str, alias: Option<&str>) -> Camera {
    Camera {
        id: Uuid::new_v4(),
        model: model.into(),
        alias: alias.map(str::to_owned),
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    }
}

/// LIB-AC-28: with two cameras of the darks' model, import review asks which
/// one they were taken with; the alias chosen is confirmed on the session the
/// darks form, so matching needs no unique model.
#[tokio::test]
async fn darks_of_a_model_two_cameras_share_ask_which_and_the_choice_links_their_session() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let model = "ZWO ASI2600MM Pro";
    let cameras = library
        .catalog()
        .save_cameras(&[camera(model, Some("2600 A")), camera(model, Some("2600 B"))])
        .await
        .unwrap();
    let first = cameras.iter().find(|c| c.alias.as_deref() == Some("2600 A")).unwrap().clone();
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    light(&fixture.card.join("light_1.fits"), Some("NGC7000"), "Ha", "2026-10-14T23:00:00");
    let preview = fixture.preview().await;

    let question = item(&preview, "darks/dark_1.fits").camera.clone().expect("asks which camera");
    assert_eq!(question.model, model);
    let mut names: Vec<_> = question.choices.iter().map(|c| c.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["2600 A", "2600 B"]);
    assert_eq!(question.chosen, None, "nothing is preselected");
    assert_eq!(item(&preview, "light_1.fits").camera, None, "a light is never asked");

    let darks = [item(&preview, "darks/dark_1.fits").seq, item(&preview, "darks/dark_2.fits").seq];
    let light_seq = [item(&preview, "light_1.fits").seq];
    let other =
        library.choose_import_camera(preview.id, preview.revision, &darks, Uuid::new_v4()).await;
    assert!(matches!(other, Err(LibraryError::InvalidInput(_))), "{other:?}");
    let unasked =
        library.choose_import_camera(preview.id, preview.revision, &light_seq, first.id).await;
    assert!(matches!(unasked, Err(LibraryError::InvalidInput(_))), "{unasked:?}");
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &darks, first.id).await.unwrap();
    for name in ["darks/dark_1.fits", "darks/dark_2.fits"] {
        assert_eq!(item(&chosen, name).camera.as_ref().unwrap().chosen, Some(first.id), "{name}");
    }
    let reread = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(item(&reread, "darks/dark_1.fits").camera.as_ref().unwrap().chosen, Some(first.id));

    let done = fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let raw_sets: Vec<Uuid> = library
        .calibration_inputs(&InputQuery::default())
        .await
        .unwrap()
        .iter()
        .filter_map(|input| match input.input.input() {
            Some(InputRef::RawSet { session_id, .. }) => Some(session_id),
            _ => None,
        })
        .collect();
    assert_eq!(raw_sets.len(), 1, "the two darks form one raw set");
    let mut cameras = Vec::new();
    for session_id in raw_sets {
        if let Some(camera) = library.catalog().session_camera(session_id).await.unwrap() {
            cameras.push(camera.id);
        }
    }
    assert_eq!(
        cameras,
        [first.id],
        "the darks' raw set is confirmed on the chosen alias: {:?}",
        done.summary
    );
}

/// With one camera of the darks' model, they match by model: nothing asks.
#[tokio::test]
async fn darks_of_a_model_one_camera_has_are_not_asked() {
    let fixture = Fixture::new().await;
    fixture.library.catalog().save_cameras(&[camera("ZWO ASI2600MM Pro", None)]).await.unwrap();
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    assert_eq!(item(&preview, "darks/dark_1.fits").camera, None);
}

/// Two cameras of the fixture's model, "2600 A" and "2600 B".
async fn two_cameras(library: &Library) -> (Camera, Camera) {
    let model = "ZWO ASI2600MM Pro";
    let saved = library
        .catalog()
        .save_cameras(&[camera(model, Some("2600 A")), camera(model, Some("2600 B"))])
        .await
        .unwrap();
    let named = |alias: &str| saved.iter().find(|c| c.alias.as_deref() == Some(alias)).cloned();
    (named("2600 A").unwrap(), named("2600 B").unwrap())
}

fn seqs(operation: &ImportOperation, relatives: &[&str]) -> Vec<u32> {
    relatives.iter().map(|relative| item(operation, relative).seq).collect()
}

fn refused_camera(result: &Result<ImportOperation, LibraryError>, file: &str) {
    match result {
        Err(LibraryError::InvalidField { field, message }) => {
            assert_eq!(field.as_str(), "cameraChoice", "{message}");
            assert!(message.contains(file), "names {file}: {message}");
        }
        other => panic!("Start must refuse naming {file}: {other:?}"),
    }
}

/// The cameras the current dark raw sets are confirmed on.
async fn raw_set_cameras(library: &Library) -> Vec<Uuid> {
    let mut cameras = Vec::new();
    for input in library.calibration_inputs(&InputQuery::default()).await.unwrap() {
        if let Some(InputRef::RawSet { session_id, .. }) = input.input.input() {
            if let Some(camera) = library.catalog().session_camera(session_id).await.unwrap() {
                cameras.push(camera.id);
            }
        }
    }
    cameras
}

/// B2: darks of one session given different cameras, or only some of them
/// answered, refuse Start naming the files; nothing is approved.
#[tokio::test]
async fn darks_of_one_session_with_disagreeing_or_partial_cameras_refuse_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let two = seqs(&preview, &["darks/dark_2.fits"]);

    let partial =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let start = library.start_import(partial.id, partial.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_2.fits");

    let split =
        library.choose_import_camera(partial.id, partial.revision, &two, b.id).await.unwrap();
    let start = library.start_import(split.id, split.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_1.fits");
    refused_camera(&start, "dark_2.fits");
    let unchanged = library.import_operation(split.id).await.unwrap();
    assert_eq!(unchanged.state, ImportState::Previewed, "nothing started");

    let agreed = library.choose_import_camera(split.id, split.revision, &two, a.id).await.unwrap();
    fixture.run(&agreed, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// B2: a later import into a raw set confirmed on a camera keeps that link:
/// another camera, or no answer, refuses Start; the same camera imports.
#[tokio::test]
async fn a_later_import_into_a_confirmed_raw_set_never_relabels_it() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let first = fixture.preview().await;
    let one = seqs(&first, &["darks/dark_1.fits"]);
    let first = library.choose_import_camera(first.id, first.revision, &one, a.id).await.unwrap();
    fixture.run(&first, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);

    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let later = fixture.preview().await;
    let two = seqs(&later, &["darks/dark_2.fits"]);
    let unanswered = library.start_import(later.id, later.revision, ImportMode::Copy).await;
    refused_camera(&unanswered, "dark_2.fits");
    let other = library.choose_import_camera(later.id, later.revision, &two, b.id).await.unwrap();
    let start = library.start_import(other.id, other.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_2.fits");
    assert_eq!(raw_set_cameras(library).await, [a.id], "the earlier link stays");

    let same = library.choose_import_camera(other.id, other.revision, &two, a.id).await.unwrap();
    fixture.run(&same, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// B3: a dark replaced at the same path after review is asked again; the
/// unchanged one keeps its answer across the recheck.
#[tokio::test]
async fn recheck_clears_the_camera_of_a_replaced_file_only() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let preview = fixture.preview().await;
    let both = seqs(&preview, &["darks/dark_1.fits", "darks/dark_2.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &both, a.id).await.unwrap();

    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:20:00");
    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let replaced = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("asked again");
    assert_eq!(replaced.chosen, None, "the replacement file has no answer yet");
    let kept = item(&rechecked, "darks/dark_2.fits").camera.clone().unwrap();
    assert_eq!(kept.chosen, Some(a.id), "the unchanged file keeps its answer");
}

/// B4: a camera a started import chose for its darks is not deleted, so the
/// import never strands after its files moved.
#[tokio::test]
async fn a_camera_a_started_import_chose_is_not_deleted() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    refused_for_import(&error, chosen.id);
    assert!(library.catalog().camera(a.id).await.is_ok());
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// Round 4 (B): a preview holds no camera. A camera deleted after it was
/// chosen refuses Start, naming the file, with nothing moved, and the file
/// asks again.
#[tokio::test]
async fn a_camera_deleted_after_its_choice_refuses_start_and_moves_nothing() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();

    let start = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await;
    refused_camera(&start, "dark_1.fits");
    let shown = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");
    let calibration = fixture.calibration_id.unwrap();
    assert_eq!(library.catalog().location_assets(calibration).await.unwrap().len(), 0);
    let asked = item(&shown, "darks/dark_1.fits").camera.clone().expect("asked again");
    assert_eq!(asked.chosen, None);
    assert!(asked.choices.iter().all(|option| option.camera_id == b.id), "{asked:?}");
}

/// Round 5 (B): after the chosen camera is deleted, Recheck still asks the
/// file, offering what is left with none chosen, and Start still refuses:
/// the source stays. Choosing the camera that is left permits Start.
#[tokio::test]
async fn a_recheck_after_deleting_the_chosen_camera_asks_again_and_start_refuses() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    refused_camera(
        &library.start_import(chosen.id, chosen.revision, ImportMode::Move).await,
        "dark_1.fits",
    );

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let asked = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("still asked");
    assert_eq!(asked.chosen, None, "a deleted answer is no answer");
    let offered: Vec<Uuid> = asked.choices.iter().map(|option| option.camera_id).collect();
    assert_eq!(offered, vec![b.id]);
    refused_camera(
        &library.start_import(rechecked.id, rechecked.revision, ImportMode::Move).await,
        "dark_1.fits",
    );
    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");

    let again = seqs(&rechecked, &["darks/dark_1.fits"]);
    let answered =
        library.choose_import_camera(rechecked.id, rechecked.revision, &again, b.id).await.unwrap();
    let started = library.start_import(answered.id, answered.revision, ImportMode::Move).await;
    assert_eq!(started.unwrap().state, ImportState::Running);
}

/// Round 5 (B): the catalog's Start refuses a Ready file whose saved answer
/// names a deleted camera, whatever its question shows, so no path can
/// start it: nothing is approved and the source stays.
#[tokio::test]
async fn the_catalog_start_refuses_a_saved_answer_whose_camera_was_deleted() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();

    let start =
        library.catalog().start_import(rechecked.id, rechecked.revision, ImportMode::Move).await;
    match start {
        Err(LibraryError::InvalidField { field, message }) => {
            assert_eq!(field.as_str(), "cameraChoice", "{message}");
            assert!(message.contains("dark_1.fits"), "{message}");
        }
        other => panic!("the catalog's Start must refuse: {other:?}"),
    }
    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");
}

/// Round 6 (1): a chosen camera whose model was edited away no longer
/// answers. Recheck asks again offering only the camera of the model left,
/// with none chosen, and Move refuses with nothing moved: the dark is never
/// linked to a camera the user did not choose.
#[tokio::test]
async fn an_answer_whose_camera_model_was_edited_away_asks_again_and_start_refuses() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    library.catalog().save_cameras(&[edited]).await.unwrap();

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let asked = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("asked again");
    assert_eq!(asked.chosen, None, "an answer no longer of the model is no answer");
    let offered: Vec<Uuid> = asked.choices.iter().map(|option| option.camera_id).collect();
    assert_eq!(offered, vec![b.id]);
    refused_camera(
        &library.start_import(rechecked.id, rechecked.revision, ImportMode::Move).await,
        "dark_1.fits",
    );
    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");
    assert!(raw_set_cameras(library).await.is_empty(), "nothing links to B");
}

/// Round 7 (1): Start records the camera it checked. Choose A, edit A's
/// model, Recheck (the saved question loses its answer), restore A's model:
/// with no second Recheck the view shows A chosen, and Copy confirms the raw
/// set on A, never on the answerless question Recheck saved.
#[tokio::test]
async fn start_records_the_camera_it_checked_not_an_earlier_recheck() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    let edited = library.catalog().save_cameras(&[edited]).await.unwrap();
    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    assert_eq!(item(&rechecked, "darks/dark_1.fits").camera.as_ref().unwrap().chosen, None);
    let restored = Camera { model: a.model.clone(), ..edited[0].clone() };
    library.catalog().save_cameras(&[restored]).await.unwrap();

    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(item(&shown, "darks/dark_1.fits").camera.as_ref().unwrap().chosen, Some(a.id));
    fixture.run(&shown, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id], "the raw set is on the camera Start saw");
}

/// Round 7 (2): a dark of one matching camera is never asked, but it may not
/// join a session confirmed on another camera. Import a dark on A, edit A's
/// model so only B matches, then a dark of the same capture key: Start
/// refuses it rather than filing B's frame under A.
#[tokio::test]
async fn a_dark_of_one_matching_camera_never_joins_a_session_confirmed_on_another() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let first = fixture.preview().await;
    let one = seqs(&first, &["darks/dark_1.fits"]);
    let first = library.choose_import_camera(first.id, first.revision, &one, a.id).await.unwrap();
    fixture.run(&first, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    library.catalog().save_cameras(&[edited]).await.unwrap();

    let source = dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let later = fixture.preview().await;
    assert_eq!(item(&later, "darks/dark_2.fits").camera, None, "one matching camera: not asked");
    refused_camera(
        &library.start_import(later.id, later.revision, ImportMode::Copy).await,
        "dark_2.fits",
    );
    assert!(source.exists(), "the source stays");
    assert_eq!(raw_set_cameras(library).await, [a.id], "the earlier link stays");
}

/// The current dark raw sets and the camera each is linked to.
async fn raw_set_sessions(library: &Library) -> Vec<(Uuid, Option<Uuid>)> {
    let mut sessions = Vec::new();
    for input in library.calibration_inputs(&InputQuery::default()).await.unwrap() {
        if let Some(InputRef::RawSet { session_id, .. }) = input.input.input() {
            let camera = library.catalog().session_camera(session_id).await.unwrap();
            sessions.push((session_id, camera.map(|camera| camera.id)));
        }
    }
    sessions
}

/// Round 8: an import never changes an existing raw set's camera, however
/// it was linked. Scan a dark while only camera A matches (linked by model),
/// edit A's model and add B with the original model, then Copy a dark of
/// the same capture key: it is not asked, Start refuses naming both
/// cameras, the source stays and the raw set still reads A.
#[tokio::test]
async fn a_copy_never_moves_a_raw_set_linked_by_model_to_another_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let model = "ZWO ASI2600MM Pro";
    let a = library.catalog().save_cameras(&[camera(model, Some("2600 A"))]).await.unwrap();
    let a = a[0].clone();
    dark(&fixture.calibration.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let calibration = fixture.calibration_id.unwrap();
    assert_eq!(scan_support::scan_to_end(library, calibration).await.state, ScanState::Completed);
    let before = raw_set_sessions(library).await;
    assert_eq!(before.len(), 1);
    let (session_id, camera_id) = before[0];
    assert_eq!(camera_id, Some(a.id), "the scanned dark is linked to A by model");

    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    library.catalog().save_cameras(&[edited, camera(model, Some("2600 B"))]).await.unwrap();
    let held = library.catalog().session_camera(session_id).await.unwrap().map(|c| c.id);
    assert_eq!(held, Some(a.id), "a camera edit reassigns nothing");

    let source = dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let later = fixture.preview().await;
    assert_eq!(item(&later, "darks/dark_2.fits").camera, None, "one matching camera: not asked");
    let start = library.start_import(later.id, later.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_2.fits");
    let Err(LibraryError::InvalidField { message, .. }) = &start else { unreachable!() };
    assert!(message.contains("2600 A") && message.contains("2600 B"), "{message}");
    assert!(source.exists(), "the source stays");
    let held = library.catalog().session_camera(session_id).await.unwrap().map(|c| c.id);
    assert_eq!(held, Some(a.id), "the raw set still reads A");
}

/// Round 6 (2): with every camera of the model deleted, Recheck still asks
/// the answered dark, with no choice left, and Start refuses it.
#[tokio::test]
async fn an_answer_with_no_camera_of_its_model_left_stays_asked_and_start_refuses() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let asked = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("still asked");
    assert_eq!(asked.chosen, None);
    assert!(asked.choices.is_empty(), "no matching camera: {asked:?}");
    refused_camera(
        &library.start_import(rechecked.id, rechecked.revision, ImportMode::Move).await,
        "dark_1.fits",
    );
    assert!(source.exists(), "the source stays");
}

/// Round 6 (3): a frame retyped as a flat needs no camera, so the stale
/// answer it kept from its dark days neither asks nor blocks Start.
#[tokio::test]
async fn a_frame_retyped_as_a_flat_ignores_its_stale_camera_answer() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let flat = library
        .set_import_type(chosen.id, chosen.revision, one[0], Some(NamingFrameType::Flat))
        .await
        .unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();

    let rechecked = library.recheck_import(flat.id, flat.revision, CHECK).await.unwrap();
    let shown = item(&rechecked, "darks/dark_1.fits");
    assert_eq!(shown.phase, ImportItemPhase::Ready, "{shown:?}");
    assert_eq!(shown.camera, None, "a flat is never asked");
    let started =
        library.start_import(rechecked.id, rechecked.revision, ImportMode::Copy).await.unwrap();
    assert_eq!(started.state, ImportState::Running);
}

/// Round 4 (B): neither an abandoned preview nor an excluded file of a
/// started import holds the camera chosen for it.
#[tokio::test]
async fn abandoned_and_excluded_choices_never_block_deleting_a_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    light(&fixture.card.join("other/light_1.fits"), Some("NGC7000"), "Ha", "2026-10-15T23:00:00");
    let abandoned = fixture.preview().await;
    let one = seqs(&abandoned, &["darks/dark_1.fits"]);
    library.choose_import_camera(abandoned.id, abandoned.revision, &one, b.id).await.unwrap();

    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let excluded =
        library.set_import_excluded(chosen.id, chosen.revision, one[0], true).await.unwrap();
    let started =
        library.start_import(excluded.id, excluded.revision, ImportMode::Copy).await.unwrap();
    assert_eq!(started.state, ImportState::Running);

    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// B1 (LIB-AC-28): a master dark imported as camera A is adopted linked to
/// A, the answer its raw frames' sessions get, not left to its shared model.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_master_imported_as_one_camera_is_adopted_on_that_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    assert!(item(&preview, "masters/master_dark_300s.fits").camera.is_some(), "asks");
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let asset = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: calibration,
                relative_path: rel("adopted/master_dark_300s.fits"),
            },
        )
        .await
        .unwrap();
    let adopted = library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");

    // The adopted master names A: A is in use by it, B by nothing.
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("1 calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// Round 3 (1): two imports started before either runs, of one raw set:
/// the first confirms A; the second's B never replaces it.
#[tokio::test]
async fn a_second_import_never_replaces_a_confirmed_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let only = |preview: &ImportOperation, kept: &str, dropped: &str, camera: Uuid| {
        let preview = preview.clone();
        let kept = seqs(&preview, &[kept]);
        let dropped = seqs(&preview, &[dropped])[0];
        async move {
            let excluded = library
                .set_import_excluded(preview.id, preview.revision, dropped, true)
                .await
                .unwrap();
            library
                .choose_import_camera(excluded.id, excluded.revision, &kept, camera)
                .await
                .unwrap()
        }
    };
    let first = fixture.preview().await;
    let first = only(&first, "darks/dark_1.fits", "darks/dark_2.fits", a.id).await;
    let second = fixture.preview().await;
    let second = only(&second, "darks/dark_2.fits", "darks/dark_1.fits", b.id).await;
    let first = library.start_import(first.id, first.revision, ImportMode::Copy).await.unwrap();
    let second = library.start_import(second.id, second.revision, ImportMode::Copy).await.unwrap();

    library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let relabel = library.run_import(second.id, as_dyn(&fixture.trash())).await;
    assert_eq!(raw_set_cameras(library).await, [a.id], "B never replaces A: {relabel:?}");
}

/// Review 8 (1): Copy on A and Move on B of one raw set, both started before
/// either runs. Copy indexes its dark, so the raw set reads A; Move then
/// refuses B before any file moves: its source stays, no destination appears, and it settles.
#[tokio::test]
async fn a_move_started_beside_a_copy_of_another_camera_refuses_before_moving() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let only = |preview: &ImportOperation, kept: &str, dropped: &str, camera: Uuid| {
        let preview = preview.clone();
        let kept = seqs(&preview, &[kept]);
        let dropped = seqs(&preview, &[dropped])[0];
        async move {
            let excluded = library
                .set_import_excluded(preview.id, preview.revision, dropped, true)
                .await
                .unwrap();
            library
                .choose_import_camera(excluded.id, excluded.revision, &kept, camera)
                .await
                .unwrap()
        }
    };
    let first = fixture.preview().await;
    let first = only(&first, "darks/dark_1.fits", "darks/dark_2.fits", a.id).await;
    let second = fixture.preview().await;
    let second = only(&second, "darks/dark_2.fits", "darks/dark_1.fits", b.id).await;
    let first = library.start_import(first.id, first.revision, ImportMode::Copy).await.unwrap();
    let second = library.start_import(second.id, second.revision, ImportMode::Move).await.unwrap();
    let source = fixture.card.join("darks/dark_2.fits");
    let destination = fixture.destination(item(&second, "darks/dark_2.fits"));

    library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let refused = library.run_import(second.id, as_dyn(&fixture.trash())).await.unwrap();

    assert_eq!(refused.state, ImportState::Settled, "never left Running");
    let dark_2 = item(&refused, "darks/dark_2.fits");
    assert_eq!(dark_2.phase, ImportItemPhase::Failed);
    assert_eq!(dark_2.reason.as_ref().map(|reason| reason.code), Some(ReasonCode::CameraMismatch));
    assert!(source.is_file(), "the source stays");
    assert!(!destination.exists(), "no destination appears");
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// Review 8 (2): a camera model edited after Start never refiles a dark.
/// Move was started on A; A's model then stops matching the header, which
/// only B still names. The new raw set is linked to A, as Start saved.
#[tokio::test]
async fn a_camera_model_edited_after_start_keeps_the_raw_set_on_the_saved_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    library
        .catalog()
        .save_cameras(&[Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() }])
        .await
        .unwrap();

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert_eq!(raw_set_cameras(library).await, [a.id], "filed under the camera Start saved");
}

/// Scan a dark of the fixture's capture key into Calibration: both cameras
/// match its model, so it forms a raw set with no camera.
async fn scan_unlinked_dark(fixture: &Fixture) {
    dark(&fixture.calibration.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
    let calibration = fixture.calibration_id.unwrap();
    let scanned = scan_support::scan_to_end(&fixture.library, calibration).await;
    assert_eq!(scanned.state, ScanState::Completed);
    let sets = raw_set_sessions(&fixture.library).await;
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].1, None, "two cameras of the model: no camera");
}

/// Review 9 (1), review 11 (1): a raw set scanned after Start with no
/// camera is never given the import's camera: with the source gone nothing
/// lands, and the set still needs an answer.
#[tokio::test]
async fn a_raw_set_scanned_after_start_never_takes_the_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    scan_unlinked_dark(&fixture).await;
    fs::remove_file(&source).unwrap();

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Failed);
    assert_eq!(raw_set_sessions(library).await[0].1, None, "A never reaches the scanned dark");
    let _ = a;
}

/// Review 9 (1): a raw set linked to B after Start refuses the item at the
/// check right before its transfer: the source stays, no destination
/// appears, the set still reads B and the import settles.
#[tokio::test]
async fn a_raw_set_linked_to_another_camera_after_start_refuses_before_moving() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    scan_unlinked_dark(&fixture).await;
    let assets: BTreeSet<Uuid> = library
        .catalog()
        .location_assets(fixture.calibration_id.unwrap())
        .await
        .unwrap()
        .into_iter()
        .map(|asset| asset.id)
        .collect();
    let sessions = library.catalog().sessions_holding(&assets).await.unwrap();
    library.catalog().confirm_session_camera(&sessions, b.id).await.unwrap();

    let refused = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(refused.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&refused, "darks/dark_1.fits");
    assert_eq!(dark_1.phase, ImportItemPhase::Failed);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::CameraMismatch));
    assert!(source.is_file(), "the source stays");
    assert!(!destination.exists(), "no destination appears");
    assert_eq!(raw_set_cameras(library).await, [b.id]);
}

/// Review 9 (2): an import's camera reaches only the files it transfers. A
/// dark scanned after Move started on A, while its own source is gone, keeps
/// no camera: nothing landed, so A never reaches it.
#[tokio::test]
async fn an_unrelated_scan_never_inherits_an_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    fs::remove_file(&source).unwrap();
    scan_unlinked_dark(&fixture).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Failed);
    assert_eq!(done.summary.imported, 0);
    assert_eq!(raw_set_sessions(library).await[0].1, None, "the scanned set keeps no camera");
}

/// Ruling 3: a raw set confirmed on B while Move transfers its A frame
/// leaves the frame in the library, Failed with `CameraMismatch`; the
/// import settles and the set still reads B.
#[tokio::test(flavor = "multi_thread")]
async fn a_raw_set_confirmed_elsewhere_during_the_transfer_fails_the_item_and_settles() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, calibration, root) =
            (Arc::clone(&library), fixture.calibration_id.unwrap(), fixture.calibration.clone());
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    dark(&root.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
                    scan_support::scan_to_end(&library, calibration).await;
                    let assets: BTreeSet<Uuid> = library
                        .catalog()
                        .location_assets(calibration)
                        .await
                        .unwrap()
                        .into_iter()
                        .map(|asset| asset.id)
                        .collect();
                    let sessions = library.catalog().sessions_holding(&assets).await.unwrap();
                    library.catalog().confirm_session_camera(&sessions, b.id).await.unwrap();
                });
            });
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert_eq!(dark_1.phase, ImportItemPhase::Failed);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::CameraMismatch));
    assert!(dark_1.landed && destination.is_file(), "the frame is in the library");
    assert_eq!(raw_set_cameras(&library).await, [b.id]);
}

/// Ruling 3: any other error after Start settles the import too. With the
/// Calibration location retired after Start, the dark still moves but its
/// indexing fails: Run returns the error and the import settles instead of
/// staying Running.
#[tokio::test]
async fn an_error_after_start_settles_the_import_instead_of_running() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let calibration = fixture.calibration_id.unwrap();
    let review = library.review_retire_location(calibration).await.unwrap();
    library.retire_location(review.id, calibration, review.expected_revision).await.unwrap();

    let failed = library.run_import(started.id, as_dyn(&fixture.trash())).await;
    assert!(failed.is_err(), "{failed:?}");
    let after = library.import_operation(started.id).await.unwrap();
    assert_eq!(after.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&after, "darks/dark_1.fits");
    assert!(dark_1.landed && !dark_1.indexed, "the transfer landed, indexing did not");
    assert_eq!(dark_1.phase, ImportItemPhase::Uncertain);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::Interrupted));
    assert!(!source.exists());
    assert_eq!((after.summary.imported, after.summary.uncertain), (1, 1));
    assert!(after.summary.falls_short(), "{:?}", after.summary);
    let clean = listed(library, &[ImportListState::Settled]).await;
    assert_eq!(clean, Vec::<Uuid>::new(), "never clean Settled");
    let short = listed(library, &[ImportListState::Failed, ImportListState::Partial]).await;
    assert_eq!(short, [started.id]);
}

/// Review 10 (1): a raw set formed after Start by a dark from elsewhere
/// and the dark Move transfers holds both: the import's camera is never
/// applied to the dark it did not transfer, so the set stays unlinked.
#[tokio::test]
async fn a_mixed_raw_set_formed_after_start_keeps_no_camera_after_a_move() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    scan_unlinked_dark(&fixture).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert!(!source.exists());
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    let detail = library.catalog().session(sets[0].0).await.unwrap();
    assert_eq!(detail.assets.len(), 2, "the scanned dark and the moved one");
    assert_eq!(sets[0].1, None, "A is never applied to the dark it did not transfer");
}

/// Review 11 (1): a dark copied with no camera answer and a dark moved on A
/// form one raw set. The import never writes A onto it: one member has no
/// import camera, so the set reads no camera and needs an answer.
#[tokio::test]
async fn a_dark_copied_without_a_camera_keeps_a_later_import_camera_off_its_set() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let first = fixture.preview().await;
    let dropped = seqs(&first, &["darks/dark_2.fits"])[0];
    let first = library.set_import_excluded(first.id, first.revision, dropped, true).await.unwrap();
    let first = library.start_import(first.id, first.revision, ImportMode::Copy).await.unwrap();
    let (a, _b) = two_cameras(library).await;
    let second = fixture.preview().await;
    let dropped = seqs(&second, &["darks/dark_1.fits"])[0];
    let second =
        library.set_import_excluded(second.id, second.revision, dropped, true).await.unwrap();
    let kept = seqs(&second, &["darks/dark_2.fits"]);
    let second =
        library.choose_import_camera(second.id, second.revision, &kept, a.id).await.unwrap();
    let second = library.start_import(second.id, second.revision, ImportMode::Move).await.unwrap();

    let copied = library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&copied, "darks/dark_1.fits").phase, ImportItemPhase::Copied);
    let moved = library.run_import(second.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&moved, "darks/dark_2.fits").phase, ImportItemPhase::Moved);
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(library.catalog().session(sets[0].0).await.unwrap().assets.len(), 2);
    assert_eq!(sets[0].1, None, "A never labels the dark Copy brought");
}

/// Review 11 (2): a raw set formed by one import alone reads the camera
/// Start saved; a scan that later adds a member under the same session
/// leaves it with no camera, since the new member has no import answer.
#[tokio::test]
async fn a_raw_set_that_grows_after_an_import_reads_no_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert_eq!(raw_set_cameras(library).await, [a.id], "the import alone formed it");

    dark(&fixture.calibration.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
    scan_support::scan_to_end(library, fixture.calibration_id.unwrap()).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(library.catalog().session(sets[0].0).await.unwrap().assets.len(), 2);
    assert_eq!(sets[0].1, None, "A never labels the scanned dark");
}

/// Review 11 (3): a foreign dark hidden from the set while Move indexes
/// still counts, and so does it once it is back: the set never reads A.
#[tokio::test]
async fn a_hidden_foreign_dark_still_keeps_the_import_camera_off_its_set() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    scan_unlinked_dark(&fixture).await;
    let foreign = fixture.calibration.join("darks/dark_0.fits");
    let kept = fixture.temp.path().join("dark_0.kept");
    fs::rename(&foreign, &kept).unwrap();
    let calibration = fixture.calibration_id.unwrap();
    scan_support::scan_to_end(library, calibration).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert_eq!(raw_set_sessions(library).await[0].1, None, "the hidden dark still counts");
    fs::rename(&kept, &foreign).unwrap();
    scan_support::scan_to_end(library, calibration).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0].1, None, "back in the set, it still keeps A off");
}

/// Ruling 7: a landed copy that is gone when indexing scans its
/// destination is never counted clean: it stays Uncertain with the typed
/// reason `DestinationChanged`, and the import falls short.
#[tokio::test]
async fn a_landed_copy_gone_before_indexing_records_a_typed_reason() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let destination = destination.clone();
        trash.after_move = Some(Box::new(move |_| {
            let _ = fs::remove_file(&destination);
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert!(dark_1.landed && !dark_1.indexed, "{dark_1:?}");
    assert_eq!(dark_1.phase, ImportItemPhase::Uncertain);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::DestinationChanged));
    assert!(done.summary.falls_short(), "{:?}", done.summary);
}

/// Review 10 (3): confirming the camera a session already holds is
/// idempotent, even with a stale revision; only another camera conflicts.
#[tokio::test]
async fn confirming_the_held_camera_again_with_a_stale_revision_succeeds() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    scan_unlinked_dark(&fixture).await;
    let assets: BTreeSet<Uuid> = library
        .catalog()
        .location_assets(fixture.calibration_id.unwrap())
        .await
        .unwrap()
        .into_iter()
        .map(|asset| asset.id)
        .collect();
    let stale = library.catalog().sessions_holding(&assets).await.unwrap();
    let fresh = library.catalog().confirm_session_camera(&stale, a.id).await.unwrap();

    let again = library.catalog().confirm_session_camera(&stale, a.id).await.unwrap();
    let revisions = |sessions: &[ExpectedSession]| -> Vec<(Uuid, u64, u64)> {
        sessions.iter().map(|s| (s.session_id, s.grouping_revision, s.decision_revision)).collect()
    };
    assert_eq!(revisions(&again), revisions(&fresh), "the same camera, the current revisions");
    let other = library.catalog().confirm_session_camera(&stale, b.id).await;
    assert!(matches!(other, Err(LibraryError::Conflict { .. })), "{other:?}");
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// Round 3 (2): a redundant type override keys the frame as indexing
/// does, so two masters of one session given A and B refuse Start.
#[tokio::test]
async fn a_redundant_type_override_does_not_split_a_session_at_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    for (name, start) in
        [("md_1.fits", "'2026-10-14T12:00:00'"), ("md_2.fits", "'2026-10-14T12:10:00'")]
    {
        frame(
            &fixture.card.join("masters").join(name),
            &[
                ("IMAGETYP", "'Dark'"),
                ("NCOMBINE", "20"),
                ("EXPTIME", "300"),
                ("DATE-OBS", start),
                ("INSTRUME", CAMERA),
            ],
        );
    }
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["masters/md_1.fits"]);
    let two = seqs(&preview, &["masters/md_2.fits"]);
    assert_eq!(
        item(&preview, "masters/md_1.fits").classification,
        Some(NamingFrameType::MasterDark)
    );
    let typed = library
        .set_import_type(preview.id, preview.revision, one[0], Some(NamingFrameType::MasterDark))
        .await
        .unwrap();
    let chose = library.choose_import_camera(typed.id, typed.revision, &one, a.id).await.unwrap();
    let split = library.choose_import_camera(chose.id, chose.revision, &two, b.id).await.unwrap();
    let start = library.start_import(split.id, split.revision, ImportMode::Copy).await;
    refused_camera(&start, "md_1.fits");
    refused_camera(&start, "md_2.fits");
}

/// Round 3 (4): an unchanged file keeps its answer and its question across
/// a recheck when only the chosen camera of the model is left; a camera
/// added afterwards does not lose it.
#[tokio::test]
async fn recheck_keeps_the_question_of_an_answered_unchanged_file() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let kept = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("still asked");
    assert_eq!(kept.chosen, Some(a.id));
    library.catalog().save_cameras(&[camera("ZWO ASI2600MM Pro", Some("2600 C"))]).await.unwrap();
    fixture.run(&rechecked, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// The error inside any path or identity scope.
fn unscoped(error: &LibraryError) -> &LibraryError {
    match error {
        LibraryError::Context { error, .. } => unscoped(error),
        other => other,
    }
}

/// Round 3 (3), reversed by the conductor's 18:30Z ruling (astro_plan-00yon
/// r6): digest-identical bytes are the same data, so the camera A an import
/// of these bytes chose is the proof for an external copy of them. The copy
/// is adopted on A, and B holds nothing (LIB-FR-26).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_of_an_imported_master_is_adopted_on_its_recorded_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    fs::create_dir_all(fixture.calibration.join("elsewhere")).unwrap();
    fs::copy(&original, fixture.calibration.join("elsewhere/copy.fits")).unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        library,
        calibration,
        |path| path.contains("elsewhere/"),
        "adopted/copy.fits",
    ))
    .await
    .expect("the copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(library, &a, &b).await;
}

/// Round 4 (A): adoption keys the answer by the source asset, which a
/// verified remap keeps: the master adopted after the remap names A, and B
/// holds nothing.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_remapped_master_is_adopted_on_its_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let moved = fixture.temp.path().join("calibration-moved");
    copy_tree(&fixture.calibration, &moved);
    let location = library.catalog().location(calibration).await.unwrap();
    let remap = library
        .review_remap(calibration, location.decision_revision, NativePath::from_path(&moved))
        .await
        .unwrap();
    assert!(remap.blocked.is_empty(), "{remap:#?}");
    library.apply_remap(remap.id, remap.expected_revision).await.unwrap();

    let asset = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master keeps its asset");
    fs::create_dir_all(moved.join("adopted")).unwrap();
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: calibration,
                relative_path: rel("adopted/master_dark_300s.fits"),
            },
        )
        .await
        .unwrap();
    let adopted = library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("1 calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon: a master adopted while the Move that imports it is in
/// flight (landed and indexed by a scan, its import item not yet indexed) is
/// refused with a typed reason; it is never registered without the camera its
/// bytes were imported with. Once the Move settles it is adopted on that camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_master_adopted_during_its_move_is_refused_or_keeps_its_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let calibration = fixture.calibration_id.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    // While the Move runs, the landed copy is scanned and adoption is tried.
    let attempt: Arc<Mutex<Option<Result<AdoptionOperation, LibraryError>>>> = Arc::default();
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, attempt) = (Arc::clone(&library), Arc::clone(&attempt));
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    *attempt.lock() =
                        Some(Box::pin(adopt_master_file(&library, calibration)).await);
                });
            });
        }));
    }
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);

    let attempted = attempt.lock().take().expect("the hook tried to adopt");
    if let Err(error) = attempted {
        assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");
    } else {
        // Registered under the Move: it must hold the imported camera.
        let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
        assert!(error.to_string().contains("calibration master(s)"), "{error}");
        panic!("adoption under an in-flight Move must be refused");
    }

    // The Move settled: the same adoption now registers on the imported camera.
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon round 4 (r3 finding 1): a hard link to the copy an
/// Import Move landed, made under another name while the item is not
/// indexed. One inode under two paths is one file: adopting the link is
/// refused while the Import runs, and once it settles the link adopts on A,
/// never with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_hard_link_to_a_landing_import_waits_then_keeps_its_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let calibration = fixture.calibration_id.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    fs::create_dir_all(fixture.calibration.join("alias")).unwrap();

    let attempt: Arc<Mutex<Option<Option<Result<AdoptionOperation, LibraryError>>>>> =
        Arc::default();
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, attempt) = (Arc::clone(&library), Arc::clone(&attempt));
        let root = fixture.calibration.clone();
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            let landed = find_named(&root, "master_dark_300s.fits").expect("the copy landed");
            fs::hard_link(&landed, root.join("alias/linked.fits")).unwrap();
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    *attempt.lock() = Some(
                        Box::pin(adopt_file_where(
                            &library,
                            calibration,
                            |path| path.contains("alias/"),
                            "adopted/linked_early.fits",
                        ))
                        .await,
                    );
                });
            });
        }));
    }
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);

    let attempted = attempt.lock().take().expect("the hook ran").expect("the link is indexed");
    let error = attempted.expect_err("adopting a link to an unindexed landing must refuse");
    assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");

    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("alias/"),
        "adopted/linked.fits",
    ))
    .await
    .expect("the link is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

/// The first file named `name` below `root`, outside `alias/` and `adopted/`.
#[cfg(unix)]
fn find_named(root: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        if path.ends_with("alias") || path.ends_with("adopted") {
            continue;
        }
        if path.is_dir() {
            if let Some(found) = find_named(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|file| file == name) {
            return Some(path);
        }
    }
    None
}

/// Scan the Calibration location, then review and adopt the master imported
/// as `master_dark_300s.fits` into `adopted/`.
#[cfg(unix)]
async fn adopt_master_file(
    library: &Arc<Library>,
    calibration: Uuid,
) -> Result<AdoptionOperation, LibraryError> {
    scan_support::scan_to_end(library, calibration).await;
    let asset = library
        .catalog()
        .location_assets(calibration)
        .await?
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: calibration,
                relative_path: rel("adopted/master_dark_300s.fits"),
            },
        )
        .await?;
    library.calibration_adopt(review.id, review.revision).await
}

/// Scan the Calibration location and adopt the indexed file whose path
/// satisfies `pick` into `into`; `None` while no such file is indexed.
#[cfg(unix)]
async fn adopt_file_where(
    library: &Arc<Library>,
    calibration: Uuid,
    pick: impl Fn(&str) -> bool,
    into: &str,
) -> Option<Result<AdoptionOperation, LibraryError>> {
    scan_support::scan_to_end(library, calibration).await;
    let assets = library.catalog().location_assets(calibration).await.unwrap();
    let asset = assets.into_iter().find(|asset| pick(&asset.relative_path.display()))?;
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination { location_id: calibration, relative_path: rel(into) },
        )
        .await;
    Some(match review {
        Ok(review) => library.calibration_adopt(review.id, review.revision).await,
        Err(error) => Err(error),
    })
}

/// astro_plan-00yon round 2: an independent custody Move of an indexed master
/// on camera A. At every step before it settles, adopting the destination or
/// the original is refused with a typed reason; once it settles the destination
/// adopts on A, never on B and never with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_master_adopted_during_a_custody_move_is_refused_then_keeps_its_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    let drafts = vec![StorageItemDraft {
        source: library.review_storage_entry(native(&original)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(&fixture.calibration),
            relative: native(Path::new("moved/master_dark_300s.fits")),
        }),
    }];
    let moving = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Move, &drafts)
        .await
        .unwrap()
        .id;
    let trash = fixture.trash();
    let mut phases = BTreeSet::new();
    let mut refusals = 0;
    loop {
        let operation = library.step_storage_operation(moving, as_dyn(&trash)).await.unwrap();
        if operation.state == StorageOperationState::Settled {
            break;
        }
        phases.insert(format!("{:?}", operation.items[0].phase));
        for (moved, into) in
            [(true, "adopted/from_moved.fits"), (false, "adopted/from_original.fits")]
        {
            if !moved && !original.exists() {
                continue;
            }
            let attempt = Box::pin(adopt_file_where(
                &library,
                calibration,
                |path| {
                    path.ends_with("master_dark_300s.fits")
                        && !path.contains("adopted/")
                        && path.contains("moved/") == moved
                },
                into,
            ))
            .await;
            match attempt {
                None => {}
                Some(Ok(done)) => panic!("adopted under an open Move: {done:#?}"),
                Some(Err(error)) => {
                    assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");
                    refusals += 1;
                }
            }
        }
    }
    assert!(phases.contains("DestinationVerified"), "the Move was observed: {phases:?}");
    assert!(refusals > 0, "at least one adoption was tried and refused");

    // Settled: the Move's copy adopts on the camera its bytes were imported with.
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("moved/"),
        "adopted/from_moved.fits",
    ))
    .await
    .expect("the moved master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon: a copy of a copy of an imported master adopts on the
/// camera its bytes were imported with, through two settled storage Copies.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_of_a_copy_of_an_imported_master_keeps_the_imported_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let mut from = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    let trash = fixture.trash();
    for hop in ["hop1", "hop2"] {
        let relative = format!("{hop}/master_dark_300s.fits");
        let drafts = vec![StorageItemDraft {
            source: library.review_storage_entry(native(&from)).await.unwrap(),
            relied_on: Vec::new(),
            destination: Some(TransferDestination {
                root: native(&fixture.calibration),
                relative: native(Path::new(&relative)),
            }),
        }];
        let copy = library
            .catalog()
            .record_storage_operation(StorageOperationKind::Copy, &drafts)
            .await
            .unwrap()
            .id;
        let done = library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
        assert_eq!(done.items[0].outcome, Some(ItemOutcome::Copied));
        from = fixture.calibration.join(&relative);
    }
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop2/"),
        "adopted/from_hop2.fits",
    ))
    .await
    .expect("the second copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// Import `masters/master_dark_300s.fits` on camera A by Copy and return both
/// cameras, the Calibration location and the imported file.
#[cfg(unix)]
async fn imported_master_on_a(fixture: &Fixture) -> (Camera, Camera, Uuid, PathBuf) {
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    (a, b, calibration, original)
}

/// A storage item copying or moving `from` to `relative` below `root`.
#[cfg(unix)]
async fn transfer_draft(
    library: &Library,
    from: &Path,
    root: &Path,
    relative: &str,
) -> Vec<StorageItemDraft> {
    vec![StorageItemDraft {
        source: library.review_storage_entry(native(from)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(root),
            relative: native(Path::new(relative)),
        }),
    }]
}

/// Rename the Calibration folder and reselect the location there.
#[cfg(unix)]
async fn reselect_location_at(library: &Library, id: Uuid, from: &Path, to: &Path) {
    fs::rename(from, to).unwrap();
    let current = library.catalog().location(id).await.unwrap();
    library.reselect_location(id, current.decision_revision, native(to)).await.unwrap();
}

/// The master is registered on camera A, and B holds nothing.
#[cfg(unix)]
async fn assert_adopted_on(library: &Library, a: &Camera, b: &Camera) {
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon round 3: reselecting the Calibration root while a custody
/// Move is at `stop` renames every path its item recorded. Adoption is still
/// refused by the file's identity, never registered with no camera; once the
/// Move settles it adopts on A.
#[cfg(unix)]
async fn a_root_reselected_during_a_move_still_refuses(stop: ItemPhase) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = imported_master_on_a(&fixture).await;
    let drafts = transfer_draft(&library, &original, &fixture.calibration, "moved/m.fits").await;
    let moving = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Move, &drafts)
        .await
        .unwrap()
        .id;
    let trash = fixture.trash();
    let mut phase = ItemPhase::Pending;
    while phase != stop {
        let operation = library.step_storage_operation(moving, as_dyn(&trash)).await.unwrap();
        assert_ne!(operation.state, StorageOperationState::Settled);
        phase = operation.items[0].phase;
    }

    let moved = fixture.temp.path().join("Astro-T7").join("Calibration-moved");
    reselect_location_at(&library, calibration, &fixture.calibration, &moved).await;
    fs::create_dir_all(moved.join("adopted")).unwrap();
    let refused = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("moved/") && !path.contains("adopted/"),
        "adopted/from_moved.fits",
    ))
    .await
    .expect("the moved file is indexed")
    .expect_err("adopting under an open Move after a reselect must refuse");
    assert_eq!(refused.code(), LibraryErrorCode::SourceUnavailable, "{refused}");
    // Back at its recorded path the Move finishes, and the copy adopts on A.
    reselect_location_at(&library, calibration, &moved, &fixture.calibration).await;
    let done = library.run_storage_operation(moving, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, StorageOperationState::Settled);
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("moved/") && !path.contains("adopted/"),
        "adopted/from_moved.fits",
    ))
    .await
    .expect("the moved file is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_root_reselected_while_a_move_is_installed_still_refuses_adoption() {
    Box::pin(a_root_reselected_during_a_move_still_refuses(ItemPhase::Installed)).await;
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_root_reselected_while_a_move_is_verified_still_refuses_adoption() {
    Box::pin(a_root_reselected_during_a_move_still_refuses(ItemPhase::DestinationVerified)).await;
}

/// astro_plan-00yon round 3: a reselect between two settled Copies leaves the
/// second copy's lineage intact; it adopts on camera A, never with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_root_reselected_between_two_copies_keeps_the_imported_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = imported_master_on_a(&fixture).await;
    let trash = fixture.trash();
    let first = transfer_draft(&library, &original, &fixture.calibration, "hop1/m.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &first)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();

    let moved = fixture.temp.path().join("Astro-T7").join("Calibration-moved");
    reselect_location_at(&library, calibration, &fixture.calibration, &moved).await;
    let second = transfer_draft(&library, &moved.join("hop1/m.fits"), &moved, "hop2/m.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &second)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();

    fs::create_dir_all(moved.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop2/"),
        "adopted/from_hop2.fits",
    ))
    .await
    .expect("the second copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

/// astro_plan-00yon round 3, reversed by the conductor's 19:56Z ruling (r7,
/// Astra r6 finding 2): a file at a path that differs only in case from a
/// managed copy holds the same bytes, so it has the same digest and the same
/// camera. No path comparison decides a camera: both copies adopt on A.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_case_distinct_path_with_the_same_bytes_adopts_on_the_same_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = imported_master_on_a(&fixture).await;
    let trash = fixture.trash();
    let drafts = transfer_draft(&library, &original, &fixture.calibration, "hop2/m.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    fs::create_dir_all(fixture.calibration.join("HOP2")).unwrap();
    fs::copy(&original, fixture.calibration.join("HOP2/m.fits")).unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    let upper = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("HOP2/"),
        "adopted/from_upper.fits",
    ))
    .await
    .expect("the upper-case copy is indexed")
    .unwrap();
    assert_eq!(upper.state, AdoptionState::Completed, "{upper:#?}");
    assert_eq!(stored_camera(&fixture, upper.master_id.unwrap()).await, Some(a.id));

    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop2/"),
        "adopted/from_lower.fits",
    ))
    .await
    .expect("the managed copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

/// astro_plan-00yon round 3, reversed by the 18:30Z and 19:56Z rulings: a
/// Copy that was only reviewed wrote nothing and decides nothing. Y holds
/// the bytes A's import landed, so it adopts on A by their digest.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_reviewed_only_copy_decides_nothing_and_the_digest_names_a() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = imported_master_on_a(&fixture).await;
    let trash = fixture.trash();
    fs::create_dir_all(fixture.calibration.join("ext")).unwrap();
    let external = fixture.calibration.join("ext/x.fits");
    fs::copy(&original, &external).unwrap();
    let reviewed = transfer_draft(&library, &original, &fixture.calibration, "ext/x.fits").await;
    library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &reviewed)
        .await
        .unwrap();
    let second = transfer_draft(&library, &external, &fixture.calibration, "hop/y.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &second)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop/"),
        "adopted/from_y.fits",
    ))
    .await
    .expect("the copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

// ── Import review: the centre and rotation limits (CF2, owner 2026-10-20) ────

/// Lights 0′, 3′ and 7′ from the first framing, and one at the first
/// framing turned 4°.
fn spread_night(card: &Path, day: u32) {
    let shots = [
        Pointed::at(0),
        Pointed::at(1).offset(3.0),
        Pointed::at(2).offset(7.0),
        Pointed::at(3).rotatang(16.4),
    ];
    for (index, shot) in shots.iter().enumerate() {
        shot.day(day).write(&card.join(format!("spread_{day}_{index}.fits")));
    }
}

fn sizes(sessions: &[ImportSession]) -> Vec<usize> {
    sessions.iter().map(|session| session.items.len()).collect()
}

const fn limits(centre_arcmin: f64, rotation_deg: f64) -> SplitLimits {
    SplitLimits { max_centre_offset_arcmin: centre_arcmin, max_rotation_deg: rotation_deg }
}

#[tokio::test]
async fn a_split_preview_recalculates_for_each_limit_without_writing_anything() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    assert_eq!(preview.split_limits, limits(5.0, 5.0), "the Settings default");
    assert_eq!(sizes(&preview.sessions), [3, 1], "5′: the 7′ light is a second framing");

    let split = |centre, rotation| async move {
        sizes(&library.preview_import_split(preview.id, &limits(centre, rotation)).await.unwrap())
    };
    assert_eq!(split(2.0, 5.0).await, [2, 1, 1], "2′: 3′ away is another framing");
    assert_eq!(split(5.0, 5.0).await, [3, 1]);
    assert_eq!(split(10.0, 5.0).await, [4], "10′ holds all four");
    assert_eq!(split(5.0, 3.0).await, [2, 1, 1], "3°: the light turned 4° splits");
    assert_eq!(split(2.0, 3.0).await, [1, 1, 1, 1], "both limits move together");
    let invalid = library.preview_import_split(preview.id, &limits(0.0, 5.0)).await.unwrap_err();
    assert_eq!(
        invalid.field().map(FieldPath::as_str),
        Some("maxCentreOffsetArcmin"),
        "{invalid:?}"
    );

    let unchanged = library.import_operation(preview.id).await.unwrap();
    assert_eq!(unchanged.revision, preview.revision, "a split preview saves nothing");
    assert_eq!(unchanged.sessions, preview.sessions);
    assert!(!unchanged.split_overridden);
    assert!(files_below(&fixture.captures).is_empty(), "and writes nothing");
}

#[tokio::test]
async fn the_import_override_changes_only_that_import() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let other = fixture.temp.path().join("share").join("card-2");
    spread_night(&other, 15);
    let library = &fixture.library;
    let preview = fixture.preview().await;

    let stale = library.set_import_split_limits(preview.id, 0, Some(limits(10.0, 5.0))).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let wide = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    assert!(wide.revision > preview.revision);
    assert_eq!((wide.split_limits, wide.split_overridden), (limits(10.0, 5.0), true));
    assert_eq!(sizes(&wide.sessions), [4]);
    assert_eq!(library.framing_margins().await.unwrap().split, limits(5.0, 5.0), "Settings keep");
    let second = library
        .preview_import(ImportSourceSpec::Folder { path: native(&other) }, CHECK)
        .await
        .unwrap();
    assert_eq!(second.split_limits, limits(5.0, 5.0), "another import keeps the default");
    assert_eq!(sizes(&second.sessions), [3, 1]);

    fixture.run(&wide, ImportMode::Copy, &fixture.trash()).await;
    fixture.run(&second, ImportMode::Copy, &fixture.trash()).await;
    let mut shape: Vec<(String, usize)> = Vec::new();
    for session in light_sessions(&fixture).await {
        let detail = library.catalog().session(session.id).await.unwrap();
        let night = detail.assets[0].effective.date_obs.clone().unwrap_or_default();
        shape.push((night[..10].to_owned(), session.asset_ids.len()));
    }
    shape.sort();
    assert_eq!(
        shape,
        [("2026-10-14".into(), 4), ("2026-10-15".into(), 1), ("2026-10-15".into(), 3)],
        "intake splits each import with its own limits"
    );
}

// ── Imports rejoining sessions already in the catalog (D-W107) ──────────────

/// Use Settings' Undo (063 FR-029): the limits it dropped, as recorded at the
/// revision it checked, come back while the import is still at the revision it
/// left; a later write, a used token or a restart refuse it and change nothing.
#[tokio::test]
async fn use_settings_undo_restores_the_dropped_limits_only_at_the_revision_it_left() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let own = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let token = library.use_settings_split(preview.id, own.revision).await.unwrap().unwrap();
    let dropped = library.import_operation(preview.id).await.unwrap();
    assert!(!dropped.split_overridden);
    assert_eq!(token.after_version, dropped.revision);
    // Clean Undo, then double Undo.
    library.undo(&token).await.unwrap();
    let back = library.import_operation(preview.id).await.unwrap();
    assert_eq!((back.split_limits, back.split_overridden), (limits(10.0, 5.0), true));
    assert!(matches!(library.undo(&token).await, Err(LibraryError::Conflict { .. })));
    // Nothing to drop: no Undo.
    let token = library.use_settings_split(preview.id, back.revision).await.unwrap().unwrap();
    let none = library.import_operation(preview.id).await.unwrap();
    assert!(library.use_settings_split(preview.id, none.revision).await.unwrap().is_none());
    // Stale: the import was written since (the refused write above moved nothing, the empty one did).
    assert!(matches!(library.undo(&token).await, Err(LibraryError::Conflict { .. })));
    let still = library.import_operation(preview.id).await.unwrap();
    assert!(!still.split_overridden, "the later write stands");
}

/// r4 finding 2: a failed read must never leave Use Settings or its Undo
/// reported as failed over a committed write. Nothing reads after the commit
/// (`revise_record`); a read that fails before it refuses with nothing written,
/// and the Undo's token then stays good.
#[tokio::test]
async fn use_settings_and_its_undo_never_fail_after_they_commit() {
    use sqlx::{Connection, Executor};
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let own = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
    raw.execute("ALTER TABLE cameras RENAME TO cameras_away").await.unwrap();
    let revision = || async {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        let row: i64 = sqlx::query_scalar("SELECT revision FROM import_operations WHERE id = ?1")
            .bind(preview.id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
        u64::try_from(row).unwrap()
    };
    let forward = library.use_settings_split(preview.id, own.revision).await;
    // This fixture's routing reads cameras before the write, so the forward
    // write is refused before it commits and must leave the revision as it was.
    assert!(forward.is_err(), "{forward:?}");
    assert_eq!(revision().await, own.revision, "a refused write moved nothing");
    raw.execute("ALTER TABLE cameras_away RENAME TO cameras").await.unwrap();
    let token = library.use_settings_split(preview.id, own.revision).await.unwrap().unwrap();
    let moved = revision().await;
    assert_eq!(token.after_version, moved);
    // The Undo fails before it commits (it writes the item rows back): nothing
    // committed, so the token stays good.
    raw.execute("ALTER TABLE import_items RENAME TO import_items_away").await.unwrap();
    let failed = library.undo(&token).await;
    assert!(matches!(failed, Err(LibraryError::PersistenceFailure(_))), "{failed:?}");
    assert_eq!(revision().await, moved, "a failed Undo moved nothing");
    raw.execute("ALTER TABLE import_items_away RENAME TO import_items").await.unwrap();
    library.undo(&token).await.unwrap();
    assert_eq!(revision().await, moved + 1);
    let back = library.import_operation(preview.id).await.unwrap();
    assert_eq!((back.split_limits, back.split_overridden), (limits(10.0, 5.0), true));
}

/// r6 findings 1 and 2: every Undo writes the raw before-image of the column
/// it changed, and an edit leaves a column it doesn't change byte for byte;
/// choices merge by role, never by position.
#[tokio::test]
#[allow(clippy::too_many_lines)] // one fixture walked through the four r6 cases in order
async fn split_undo_restores_the_raw_column_and_choices_merge_by_role() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let column = |name: &'static str| {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(format!(
                "SELECT {name} FROM import_operations WHERE id = ?1"
            )))
            .bind(preview.id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap()
        }
    };
    let set = |name: &'static str, text: String| {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE import_operations SET {name} = ?2 WHERE id = ?1"
            )))
            .bind(preview.id.to_string())
            .bind(text)
            .execute(&mut conn)
            .await
            .unwrap();
        }
    };
    let choices = || async {
        serde_json::from_str::<Vec<serde_json::Value>>(&column("choices").await.unwrap()).unwrap()
    };
    let by_role = |all: &[serde_json::Value], role: &str| {
        all.iter().find(|choice| choice["role"] == role).cloned().unwrap()
    };

    // Adding a role keeps the metadata on the role already chosen.
    let calibration = fixture.calibration_id.unwrap();
    let op = library
        .choose_import_location(
            preview.id,
            preview.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    let mut all = choices().await;
    all[0]["future"] = serde_json::json!({"arr": [1, 2]});
    set("choices", serde_json::Value::from(all).to_string()).await;
    let op = library
        .choose_import_location(preview.id, op.revision, LocationRole::Calibration, calibration)
        .await
        .unwrap();
    let all = choices().await;
    assert_eq!(by_role(&all, "captures")["future"]["arr"], serde_json::json!([1, 2]), "{all:?}");

    // Choosing Captures again moves it from first to last (Astra's r6
    // probe): its metadata stays on Captures, none moves to Calibration.
    let op = library
        .choose_import_location(
            preview.id,
            op.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    let all = choices().await;
    assert_eq!(all.last().unwrap()["role"], "captures", "{all:?}");
    assert_eq!(by_role(&all, "captures")["future"]["arr"], serde_json::json!([1, 2]), "{all:?}");
    assert!(by_role(&all, "calibration").get("future").is_none(), "{all:?}");

    // Own limits with a newer build's member; an edit of something else
    // leaves the column, and the source identity, byte for byte.
    let own = library
        .set_import_split_limits(preview.id, op.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let mut split: serde_json::Value =
        serde_json::from_str(&column("split_override").await.unwrap()).unwrap();
    split["future"] = serde_json::json!({"arr": [1, 2]});
    let raw = split.to_string();
    set("split_override", raw.clone()).await;
    // An item row a newer build extended: the edit below leaves it byte for
    // byte, and Use Settings' Undo writes every row back exactly (break-it F1).
    let items = || {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query_as::<_, (i64, Option<String>, String, Option<String>, Option<Vec<u8>>)>(
                "SELECT seq, destination_location_id, detail, reason, destination_path \
                 FROM import_items WHERE op_id = ?1 ORDER BY seq",
            )
            .bind(preview.id.to_string())
            .fetch_all(&mut conn)
            .await
            .unwrap()
        }
    };
    {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query(
            "UPDATE import_items SET detail = json_set(detail, '$.future', json('{\"arr\":[1,2]}')) \
             WHERE op_id = ?1",
        )
        .bind(preview.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = items().await;
    assert!(!rows.is_empty() && rows.iter().all(|row| row.2.contains("future")), "{rows:?}");
    let identity = column("source_identity").await;
    let own = library
        .choose_import_location(
            preview.id,
            own.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    assert_eq!(column("split_override").await.as_deref(), Some(raw.as_str()));
    assert_eq!(column("source_identity").await, identity);
    assert_eq!(items().await, rows, "an edit that changes no item leaves each row byte for byte");

    // Use Settings clears it; its Undo puts the stored column and rows back exactly.
    let token = library.use_settings_split(preview.id, own.revision).await.unwrap().unwrap();
    assert_eq!(column("split_override").await, None);
    library.undo(&token).await.unwrap();
    assert_eq!(column("split_override").await.as_deref(), Some(raw.as_str()));
    assert_eq!(items().await, rows);
    let back = library.import_operation(preview.id).await.unwrap();
    assert_eq!((back.split_limits, back.split_overridden), (limits(10.0, 5.0), true));
}

/// r5 findings 2 and the late-fault test: Use Settings and its Undo keep
/// every stored key of the inputs they don't own (the source identity and the
/// choices), checked on the raw row after each; and neither touches any
/// catalog after its write commits.
#[tokio::test]
async fn use_settings_and_its_undo_keep_unknown_input_and_end_at_the_commit() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let own = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query(
        "UPDATE import_operations SET \
         source_identity = json_set(source_identity, '$.futureField', 'unchanged'), \
         choices = CASE WHEN json_array_length(choices) > 0 \
           THEN json_set(choices, '$[0].futureChoice', 1) ELSE choices END \
         WHERE id = ?1",
    )
    .bind(preview.id.to_string())
    .execute(&mut raw)
    .await
    .unwrap();
    let stored = || async {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        let (identity, choices): (String, String) =
            sqlx::query_as("SELECT source_identity, choices FROM import_operations WHERE id = ?1")
                .bind(preview.id.to_string())
                .fetch_one(&mut conn)
                .await
                .unwrap();
        (
            serde_json::from_str::<serde_json::Value>(&identity).unwrap(),
            serde_json::from_str::<serde_json::Value>(&choices).unwrap(),
        )
    };
    let (identity, choices) = stored().await;
    let has_choice = choices.as_array().is_some_and(|all| !all.is_empty());
    let kept = |identity: &serde_json::Value, choices: &serde_json::Value| {
        assert_eq!(identity["futureField"], "unchanged", "{identity}");
        if has_choice {
            assert_eq!(choices[0]["futureChoice"], 1, "{choices}");
        }
    };
    kept(&identity, &choices);

    let (token, late) = Box::pin(persistence_library::Catalog::fence_after_commit_for_test(
        Box::pin(library.use_settings_split(preview.id, own.revision)),
    ))
    .await;
    let token = token.unwrap().unwrap();
    assert_eq!(late, 0, "Use Settings touched the catalog after its commit");
    let (identity, choices) = stored().await;
    kept(&identity, &choices);

    let (undone, late) = Box::pin(persistence_library::Catalog::fence_after_commit_for_test(
        Box::pin(library.undo(&token)),
    ))
    .await;
    undone.unwrap();
    assert_eq!(late, 0, "Undo touched the catalog after its commit");
    let (identity, choices) = stored().await;
    kept(&identity, &choices);
}

/// A second import source with `shots` named `{prefix}_{index}.fits`.
fn card_with(fixture: &Fixture, name: &str, shots: &[Pointed]) -> PathBuf {
    let card = fixture.temp.path().join("share").join(name);
    for (index, shot) in shots.iter().enumerate() {
        shot.write(&card.join(format!("lights/{name}_{index:03}.fits")));
    }
    card
}

async fn preview_of(fixture: &Fixture, card: &Path) -> ImportOperation {
    fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(card) }, CHECK)
        .await
        .unwrap()
}

/// CF2 and the owner's answer of 2026-10-20: an import's own limits split
/// only its own lights. A light within an indexed session's limits of its
/// anchor rejoins that session, whatever the import's limits, and no label
/// the user never set is recorded.
#[tokio::test]
async fn a_later_import_with_its_own_limits_rejoins_a_standing_session() {
    let fixture = Fixture::new().await;
    let first = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1), Pointed::at(2)]);
    let preview = preview_of(&fixture, &first).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let standing = light_sessions(&fixture).await;
    assert_eq!(standing.len(), 1);

    let shots = [
        Pointed::at(10).offset(3.0),
        Pointed::at(11).offset(3.0),
        Pointed::at(20).offset(8.0),
        Pointed::at(21).offset(9.5),
        Pointed::at(22).offset(11.0),
    ];
    let second = card_with(&fixture, "late", &shots);
    let preview = preview_of(&fixture, &second).await;
    let narrow = fixture
        .library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(2.0, 3.0)))
        .await
        .unwrap();
    assert_eq!(sizes(&narrow.sessions), [2, 2, 1], "its own lights split within 2′");
    fixture.run(&narrow, ImportMode::Copy, &fixture.trash()).await;

    let sessions = light_sessions(&fixture).await;
    let shape: Vec<(Uuid, usize)> =
        sessions.iter().map(|session| (session.id, session.asset_ids.len())).collect();
    assert_eq!(sessions.len(), 3, "{shape:?}");
    assert_eq!(sessions[0].id, standing[0].id, "the indexed session keeps its id");
    assert_eq!(sessions[0].asset_ids.len(), 5, "3′ rejoins it within its own 5′");
    assert_eq!((sessions[1].asset_ids.len(), sessions[2].asset_ids.len()), (2, 1));
    let recorded = |session: &Session| session.framing.as_ref().unwrap().split_limits;
    assert_eq!(recorded(&sessions[0]), limits(5.0, 5.0), "it keeps the limits of its intake");
    assert_eq!(recorded(&sessions[1]), limits(2.0, 3.0), "the import's sessions record its own");
    let assets = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
    assert!(
        assets.iter().all(|asset| asset.effective.framing_label.is_none()),
        "no framing label the user never set"
    );
}

/// D-W129: an import files its lights under their Target, but never over a
/// different Target the user already confirmed on the session they rejoin.
#[tokio::test]
async fn an_import_keeps_the_target_confirmed_on_the_session_its_lights_rejoin() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let pelican = saved_target_at_the_pointing(library).await;
    let first = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1)]);
    let preview = preview_of(&fixture, &first).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(confirmed_targets(&fixture).await, [(2, Some(pelican.id))]);

    let chosen = saved_target_north(library, "Zeta Near", 1.0).await;
    let session = light_sessions(&fixture).await.remove(0);
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    library.catalog().associate_target(&[expected], chosen.id).await.unwrap();

    let second = card_with(&fixture, "late", &[Pointed::at(10), Pointed::at(11)]);
    let preview = preview_of(&fixture, &second).await;
    let seq = preview.sessions[0].items[0];
    let filed = library
        .choose_import_target(preview.id, preview.revision, seq, Some(pelican.id))
        .await
        .unwrap();
    fixture.run(&filed, ImportMode::Copy, &fixture.trash()).await;

    assert_eq!(
        confirmed_targets(&fixture).await,
        [(4, Some(chosen.id))],
        "the lights rejoin the session and its confirmed Target stands"
    );
}

// ── Home's import list and Location free space (PRJ-FR-17 sections 1 and 4) ─

/// A started, not yet run, Copy import of a new card with a light per minute.
async fn started(fixture: &Fixture, name: &str, minutes: &[u32]) -> ImportOperation {
    let shots: Vec<Pointed> = minutes.iter().map(|&minute| Pointed::at(minute)).collect();
    let preview = preview_of(fixture, &card_with(fixture, name, &shots)).await;
    fixture.library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap()
}

/// Record the first `failed` approved items as Failed and the rest as
/// copied, then settle: the durable rows a run that lost some items leaves.
async fn settle_with_failures(fixture: &Fixture, import: &ImportOperation, failed: usize) {
    let catalog = fixture.library.catalog();
    let record = catalog.import_record(import.id).await.unwrap();
    let outcomes: Vec<ImportItemRecord> = record
        .items
        .into_iter()
        .filter(|record| record.item.phase == ImportItemPhase::Pending)
        .enumerate()
        .map(|(index, mut record)| {
            if index < failed {
                record.item.phase = ImportItemPhase::Failed;
            } else {
                record.item.phase = ImportItemPhase::Copied;
                record.item.landed = true;
            }
            record
        })
        .collect();
    catalog.record_import_progress(import.id, &outcomes).await.unwrap();
    catalog.set_import_state(import.id, ImportState::Settled).await.unwrap();
}

#[tokio::test]
async fn the_import_list_reads_each_started_state_from_durable_status_and_filters_by_state() {
    use ImportListState::{Failed, Interrupted, Partial, Running, Settled};
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let running = started(&fixture, "running", &[0]).await;
    let interrupted = started(&fixture, "interrupted", &[10]).await;
    library.catalog().set_import_state(interrupted.id, ImportState::Interrupted).await.unwrap();
    let failed = started(&fixture, "failed", &[20, 21]).await;
    settle_with_failures(&fixture, &failed, 2).await;
    let partial = started(&fixture, "partial", &[30, 31]).await;
    settle_with_failures(&fixture, &partial, 1).await;
    let clean = preview_of(&fixture, &card_with(&fixture, "settled", &[Pointed::at(40)])).await;
    let settled = fixture.run(&clean, ImportMode::Copy, &fixture.trash()).await;
    let previewed =
        preview_of(&fixture, &card_with(&fixture, "previewed", &[Pointed::at(50)])).await;

    let expected = [
        (running.id, Running),
        (interrupted.id, Interrupted),
        (failed.id, Failed),
        (partial.id, Partial),
        (settled.id, Settled),
    ];
    let every =
        library.import_list(&[Running, Interrupted, Failed, Partial, Settled]).await.unwrap();
    let mut listed: Vec<(Uuid, ImportListState)> =
        every.iter().map(|entry| (entry.id, entry.state)).collect();
    listed.sort_by_key(|(id, _)| *id);
    let mut wanted = expected.to_vec();
    wanted.sort_by_key(|(id, _)| *id);
    assert_eq!(listed, wanted, "every started import once, a preview never");
    assert!(every.iter().all(|entry| entry.id != previewed.id));
    assert!(
        every.windows(2).all(|pair| pair[0].updated_at >= pair[1].updated_at),
        "most recently updated first"
    );
    let row = every.iter().find(|entry| entry.id == partial.id).unwrap();
    let record = library.catalog().import_record(partial.id).await.unwrap();
    assert_eq!(row.source_path, record.source_path);
    assert_eq!(row.updated_at, record.updated_at);
    assert_eq!((row.summary.imported, row.summary.failed), (1, 1));

    for (id, state) in expected {
        let only: Vec<(Uuid, ImportListState)> = library
            .import_list(&[state])
            .await
            .unwrap()
            .iter()
            .map(|entry| (entry.id, entry.state))
            .collect();
        assert_eq!(only, [(id, state)], "{state:?} only");
    }
    assert_eq!(library.import_list(&[]).await.unwrap(), []);
}

/// The ids `import_list` reads in `states`, sorted.
async fn listed(library: &Library, states: &[ImportListState]) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> =
        library.import_list(states).await.unwrap().iter().map(|entry| entry.id).collect();
    ids.sort();
    ids
}

/// Home's Dismiss (owner's answer, 2026-11-02): a settled import that failed
/// or partly completed leaves the import list once dismissed, also after a
/// reopen, while its own page still reads it. A preview, a running, an
/// interrupted or a cleanly settled import is refused with nothing recorded.
#[tokio::test]
async fn a_dismissed_failed_or_partial_import_leaves_the_import_list_across_a_reopen() {
    use ImportListState::{Failed, Interrupted, Partial, Running, Settled};
    let every = [Running, Interrupted, Failed, Partial, Settled];
    let fixture = Fixture::new().await;
    let failed = started(&fixture, "failed", &[20, 21]).await;
    settle_with_failures(&fixture, &failed, 2).await;
    let partial = started(&fixture, "partial", &[30, 31]).await;
    settle_with_failures(&fixture, &partial, 1).await;
    let running = started(&fixture, "running", &[0]).await;
    let interrupted = started(&fixture, "interrupted", &[10]).await;
    let clean = preview_of(&fixture, &card_with(&fixture, "settled", &[Pointed::at(40)])).await;
    let settled = fixture.run(&clean, ImportMode::Copy, &fixture.trash()).await;
    let previewed =
        preview_of(&fixture, &card_with(&fixture, "previewed", &[Pointed::at(50)])).await;
    let Fixture { temp, library, .. } = fixture;
    library.catalog().set_import_state(interrupted.id, ImportState::Interrupted).await.unwrap();

    for id in [previewed.id, running.id, interrupted.id, settled.id] {
        let error = library.import_dismiss(id).await.unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{id}: {error:?}");
    }
    let unknown = library.import_dismiss(Uuid::new_v4()).await.unwrap_err();
    assert_eq!(unknown.code(), LibraryErrorCode::NotFound, "{unknown:?}");
    assert!(library.catalog().issue_dismissals().await.unwrap().is_empty(), "nothing recorded");

    library.import_dismiss(failed.id).await.unwrap();
    library.import_dismiss(partial.id).await.unwrap();
    library.import_dismiss(partial.id).await.unwrap();
    let mut kept = vec![running.id, interrupted.id, settled.id];
    kept.sort();
    assert_eq!(listed(&library, &every).await, kept, "the dismissed imports leave the list");
    assert_eq!(listed(&library, &[Failed, Partial]).await, Vec::<Uuid>::new());
    assert_eq!(
        library.import_operation(failed.id).await.unwrap().state,
        ImportState::Settled,
        "its own page still reads it"
    );
    assert!(library.issues().await.unwrap().dismissed.is_empty(), "no current issue is hidden");
    drop(library);

    let reopened = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
    assert_eq!(listed(&reopened, &every).await, kept, "kept across a reopen");
}

/// Before Home read `import_list` it took stopped imports from the issues
/// not dismissed, so a dismissed interrupted-import issue (D-W158) hid the
/// row; the list keeps that. Retry forgets the dismissal, so interrupting
/// the import again lists it again.
#[tokio::test]
async fn a_dismissed_interrupted_import_issue_leaves_the_import_list_until_retry() {
    use ImportListState::{Interrupted, Running};
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let catalog = library.catalog();
    let import = started(&fixture, "interrupted", &[10]).await;
    catalog.set_import_state(import.id, ImportState::Interrupted).await.unwrap();
    assert_eq!(listed(library, &[Interrupted]).await, [import.id]);

    let view = library.issues().await.unwrap();
    let issue = view
        .issues
        .iter()
        .find(|issue| {
            issue.kind == IssueKind::WorkInterrupted
                && issue.owner == IssueOwner::Operation { id: import.id }
        })
        .unwrap_or_else(|| panic!("the interrupted import's issue: {view:#?}"));
    library.dismiss_issue(&issue.fingerprint).await.unwrap();
    assert_eq!(
        listed(library, &[Interrupted]).await,
        Vec::<Uuid>::new(),
        "its dismissed issue hides it"
    );

    catalog.set_import_state(import.id, ImportState::Running).await.unwrap();
    assert_eq!(listed(library, &[Running]).await, [import.id], "a running import has no issue");
    catalog.set_import_state(import.id, ImportState::Interrupted).await.unwrap();
    assert_eq!(listed(library, &[Interrupted]).await, [import.id], "Retry forgot the dismissal");
}

/// One rule for falling short: a Move import that kept a source whose kept
/// copy is unproven reads Partial in the import list, through the catalog's
/// prefilter too, as its run page reads it partial (`failed_verification`).
/// A source kept for another reason (no OS Trash) falls short of nothing.
#[tokio::test]
async fn a_settled_import_that_kept_an_unproven_source_reads_partial() {
    use ImportListState::{Failed, Partial, Settled};
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let catalog = library.catalog();
    let mut imports = Vec::new();
    for (name, code) in
        [("unproven", ReasonCode::KeptCopyUnproven), ("no-trash", ReasonCode::TrashUnsupported)]
    {
        let shots = [Pointed::at(60), Pointed::at(61)];
        let preview = preview_of(&fixture, &card_with(&fixture, name, &shots)).await;
        let import =
            library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
        let record = catalog.import_record(import.id).await.unwrap();
        let outcomes: Vec<ImportItemRecord> = record
            .items
            .into_iter()
            .filter(|record| record.item.phase == ImportItemPhase::Pending)
            .enumerate()
            .map(|(index, mut record)| {
                record.item.landed = true;
                if index == 0 {
                    record.item.phase = ImportItemPhase::SourceKept;
                    record.item.reason = Some(ItemReason::new(code, "kept"));
                } else {
                    record.item.phase = ImportItemPhase::Moved;
                }
                record
            })
            .collect();
        assert_eq!(outcomes.len(), 2, "{name}");
        catalog.record_import_progress(import.id, &outcomes).await.unwrap();
        catalog.set_import_state(import.id, ImportState::Settled).await.unwrap();
        imports.push(import.id);
    }
    let [unproven, no_trash] = imports[..] else { unreachable!() };

    let summary = library.import_operation(unproven).await.unwrap().summary;
    assert_eq!(
        (summary.imported, summary.failed, summary.uncertain, summary.failed_verification),
        (2, 0, 0, 1),
        "the run page reads it partial"
    );
    assert_eq!(listed(library, &[Partial]).await, [unproven], "the prefilter reads it");
    assert_eq!(listed(library, &[Failed]).await, Vec::<Uuid>::new());
    assert_eq!(listed(library, &[Settled]).await, [no_trash]);
    library.import_dismiss(unproven).await.unwrap();
    assert_eq!(listed(library, &[Partial]).await, Vec::<Uuid>::new());
}

#[tokio::test]
async fn a_location_reports_its_free_space_until_it_cannot_be_probed_then_unknown() {
    let fixture = Fixture::new().await;
    let captures = |locations: Vec<Location>| {
        let location =
            locations.into_iter().find(|location| location.id == fixture.captures_id).unwrap();
        (location.free_bytes, location.used_bytes, location.low_space)
    };
    let (free, used, low) = captures(fixture.library.list_locations().await.unwrap());
    assert!(
        free.is_some() && used.is_some_and(|used| used > 0) && low.is_some(),
        "an online location is probed: {free:?} {used:?} {low:?}"
    );

    let moved = fixture.temp.path().join("Captures elsewhere");
    fs::rename(&fixture.captures, &moved).unwrap();
    assert_eq!(
        captures(fixture.library.list_locations().await.unwrap()),
        (None, None, None),
        "a root that fails validation is unknown, never zero"
    );
    fs::rename(&moved, &fixture.captures).unwrap();

    fixture
        .library
        .catalog()
        .mark_location_unavailable(fixture.captures_id, Availability::Offline, "ejected")
        .await
        .unwrap();
    assert_eq!(
        captures(fixture.library.list_locations().await.unwrap()),
        (None, None, None),
        "an offline location is unknown, never zero"
    );
}

/// PRJ-FR-17 item 4 (owner's answer, 2026-11-02): a Location is low on space
/// under the share Settings › Locations saves, 10% of its volume's capacity
/// by default; the share survives a reopen, and one outside 1 to 50 is
/// refused naming `storage.lowSpacePercent` with nothing stored. Wiring
/// only: the test volume's free share is not this test's to move, so the
/// boundary itself is the `library.rs` unit test's.
#[tokio::test]
async fn a_location_is_low_under_the_saved_share_of_its_volume_which_defaults_to_10() {
    let Fixture { temp, library, captures_id, .. } = Fixture::new().await;
    let probed = |locations: Vec<Location>| {
        let location = locations.into_iter().find(|location| location.id == captures_id).unwrap();
        location.low_space.is_some() && location.used_bytes.is_some()
    };
    let record = library.workflow_settings().await.unwrap();
    assert_eq!(
        (record.settings.storage, record.revision),
        (StorageSettings { low_space_percent: 10, default_archive: None }, 0),
        "10% by default, with nothing saved"
    );
    assert!(probed(library.list_locations().await.unwrap()), "probed under the default share");

    let save = |percent: u32, expected: Revision| {
        let library = Arc::clone(&library);
        async move {
            let settings = WorkflowSettings {
                storage: StorageSettings { low_space_percent: percent, default_archive: None },
                ..WorkflowSettings::default()
            };
            library.save_workflow_settings(expected, &settings).await
        }
    };
    let mut revision = 0;
    for percent in [1, 50] {
        revision = save(percent, revision).await.unwrap().revision;
        assert!(probed(library.list_locations().await.unwrap()), "probed under {percent}%");
    }
    let at_50 = StorageSettings { low_space_percent: 50, default_archive: None };

    for refused in [0, 51] {
        let error = save(refused, revision).await.unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{refused}: {error:?}");
        assert_eq!(
            error.field().map(FieldPath::as_str),
            Some("storage.lowSpacePercent"),
            "{refused}"
        );
    }
    drop(library);

    let reopened = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
    let record = reopened.workflow_settings().await.unwrap();
    assert_eq!(
        (record.settings.storage, record.revision),
        (at_50, revision),
        "kept across a reopen; no refusal stored"
    );
    assert!(probed(reopened.list_locations().await.unwrap()), "probed after a reopen");
}

// ── Calibration in import review (LIB-FR-24, LIB-FR-25, LIB-FR-29) ──────────

fn kind_review(session: &ImportSession, kind: InputKind) -> &ImportKindReview {
    session.calibration.iter().find(|review| review.kind == kind).expect("each kind is shown")
}

async fn session_flat(fixture: &Fixture) -> (Uuid, SessionCalibration) {
    let sessions = light_sessions(fixture).await;
    assert_eq!(sessions.len(), 1, "one light session");
    let status = fixture
        .library
        .catalog()
        .session_calibration(sessions[0].id, InventoryProbe::default())
        .await
        .unwrap();
    (sessions[0].id, status.calibration)
}

/// Index the frames written below the captures root.
async fn index_captures(fixture: &Fixture) {
    assert_eq!(
        scan_support::scan_to_end(&fixture.library, fixture.captures_id).await.state,
        ScanState::Completed
    );
}

/// An indexed session from this camera and telescope, confirmed to the
/// `RedCat` rig, so import routing confirms that rig for its lights.
async fn confirmed_redcat(fixture: &Fixture) {
    light(
        &fixture.captures.join("earlier/NGC7000_OIII_000.fits"),
        Some("NGC7000"),
        "OIII",
        "2026-04-01T22:00:00",
    );
    index_captures(fixture).await;
    let redcat = fixture
        .library
        .catalog()
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "RedCat".into(),
                camera: Some("ZWO ASI2600MM Pro".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: Some(ColorKind::Mono),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let sessions = fixture.library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = &sessions[0].session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    fixture.library.catalog().confirm_equipment(&[expected], redcat.id).await.unwrap();
}

/// The light session of `preview` holding the light at `path`.
fn session_of<'a>(preview: &'a ImportOperation, path: &str) -> &'a ImportSession {
    let seq = item(preview, path).seq;
    preview.sessions.iter().find(|session| session.items.contains(&seq)).expect("in a session")
}

#[tokio::test]
async fn review_checks_flats_against_the_lights_confirmed_rig() {
    let fixture = Fixture::new().await;
    confirmed_redcat(&fixture).await;
    let card = &fixture.card;
    // Every header flat matching reads, so only the rig can leave it unknown.
    let full = |path: &str, kind: &str, exposure: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("FILTER", "'Ha'"),
            ("EXPTIME", exposure),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("TELESCOP", TELESCOPE),
            ("FOCALLEN", "250"),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
            ("ROTATANG", "0.0"),
        ];
        if kind == "'LIGHT'" {
            keywords.push(("OBJECT", "'NGC7000'"));
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/a_001.fits", "LIGHT", "300", "2026-04-12T22:00:00");
    full("lights/b_001.fits", "LIGHT", "300", "2026-04-15T22:00:00");
    full("flats/flat_Ha_001.fits", "FLAT", "2", "2026-04-12T21:00:00");

    let preview = fixture.preview().await;
    let flat_seq = item(&preview, "flats/flat_Ha_001.fits").seq;
    assert!(item(&preview, "lights/a_001.fits").rig.is_some(), "routing confirms RedCat");
    match &kind_review(session_of(&preview, "lights/a_001.fits"), InputKind::Flat).state {
        ImportKindState::Pinned { input } => assert_eq!(input.items, [flat_seq]),
        other => panic!("same-night flats on the confirmed rig pin: {other:?}"),
    }
    match &kind_review(session_of(&preview, "lights/b_001.fits"), InputKind::Flat).state {
        ImportKindState::Suggested { input, .. } => assert_eq!(input.items, [flat_seq]),
        other => panic!("flats three nights earlier are suggested: {other:?}"),
    }
}

#[tokio::test]
async fn moving_a_split_slider_keeps_each_sessions_calibration() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("lights/ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    flat(&card.join("flats/flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let split = fixture.library.preview_import_split(preview.id, &limits(5.0, 5.0)).await.unwrap();
    let [session] = split.as_slice() else { panic!("one light session") };
    assert_eq!(session.calibration, preview.sessions[0].calibration);
    assert!(!session.calibration.is_empty(), "each kind is shown");
}

#[tokio::test]
async fn start_accepts_only_the_suggestion_review_showed() {
    let fixture = Fixture::new().await;
    // Library flats three nights before the lights: suggested, not pinned.
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let ImportKindState::Suggested { input, .. } =
        &kind_review(&preview.sessions[0], InputKind::Flat).state
    else {
        panic!("F1 is suggested: {:?}", preview.sessions[0].calibration)
    };
    let f1 = input.input_id.expect("a library input");
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(input),
        )
        .await
        .unwrap();

    // Better flats reach the library after review: a night closer.
    flat(&fixture.captures.join("flats/F2_001.fits"), "Ha", "2026-04-10T21:00:00");
    index_captures(&fixture).await;
    let trash = fixture.trash();
    let done = fixture.run(&accepted, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    match &calibration.flat {
        PinState::Suggested { target, .. } => {
            assert_ne!(target.input.id(), f1, "the premise: F2 replaced F1 as the suggestion");
        }
        other => panic!("F2 was never reviewed, so it stays a suggestion: {other:?}"),
    }
}

#[tokio::test]
async fn accept_refuses_a_suggestion_that_changed_after_review() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let f1 = suggested_flat(&preview.sessions[0]);

    // Better flats reach the library between review and Accept.
    flat(&fixture.captures.join("flats/F2_001.fits"), "Ha", "2026-04-10T21:00:00");
    index_captures(&fixture).await;
    let accept = |revision, shown| {
        fixture.library.choose_import_calibration(
            preview.id,
            revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            shown,
        )
    };
    let stale = accept(preview.revision, Some(&f1)).await;
    assert!(
        matches!(stale, Err(LibraryError::Conflict { .. })),
        "F1 is no longer shown: {stale:?}"
    );

    // Review reads the preview again and shows F2; accepting it pins F2.
    let again = fixture.library.import_operation(preview.id).await.unwrap();
    let f2 = suggested_flat(&again.sessions[0]);
    assert_ne!(f2, f1, "the premise: F2 replaced F1 as the suggestion");
    let accepted = accept(again.revision, Some(&f2)).await.unwrap();
    let trash = fixture.trash();
    fixture.run(&accepted, ImportMode::Copy, &trash).await;
    let (_, calibration) = session_flat(&fixture).await;
    match &calibration.flat {
        PinState::Pinned { target, origin: PinOrigin::Confirmed } => {
            assert_eq!(Some(target.input.id()), f2.input_id, "the shown F2 is confirmed");
        }
        other => panic!("the shown F2 is confirmed: {other:?}"),
    }
}

/// The flat input `session` suggests in review.
fn suggested_flat(session: &ImportSession) -> ImportCalibrationInput {
    match &kind_review(session, InputKind::Flat).state {
        ImportKindState::Suggested { input, .. } => input.clone(),
        other => panic!("a flat is suggested: {other:?}"),
    }
}

#[tokio::test]
async fn start_confirms_the_reviewed_suggestion() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            preview.sessions[0].items[0],
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&suggested_flat(&preview.sessions[0])),
        )
        .await
        .unwrap();
    let trash = fixture.trash();
    fixture.run(&accepted, ImportMode::Copy, &trash).await;
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(&calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the reviewed F1 is confirmed: {:?}",
        calibration.flat
    );
}

#[tokio::test]
async fn a_pin_changed_after_review_survives_start() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let trash = fixture.trash();
    // F3, library flats three nights after the lights.
    flat(&fixture.captures.join("flats/F3_001.fits"), "Ha", "2026-04-15T21:00:00");
    index_captures(&fixture).await;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &trash).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let PinState::Suggested { target, .. } = &calibration.flat else {
        panic!("F3 is suggested: {:?}", calibration.flat)
    };
    let f3 = target.input;
    fixture
        .library
        .catalog()
        .decline_calibration(&[(session_id, calibration.generation)], InputKind::Flat)
        .await
        .unwrap();

    // F2, same-night flats, offered as "Also use for" and ticked in review.
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let set = &second.receiving[0];
    assert_eq!(
        set.also_use_for.iter().map(|receiver| receiver.session_id).collect::<Vec<_>>(),
        [session_id]
    );
    let ticked = fixture
        .library
        .choose_import_repin(second.id, second.revision, set.items[0], session_id, true)
        .await
        .unwrap();

    // Then the user pins F3 by hand before starting.
    let (_, calibration) = session_flat(&fixture).await;
    fixture
        .library
        .reassign_calibration(session_id, InputKind::Flat, f3, calibration.generation, None)
        .await
        .unwrap();
    let done = fixture.run(&ticked, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    match &calibration.flat {
        PinState::Pinned { target, .. } => {
            assert_eq!(target.input.id(), f3.id(), "the later pin of F3 survives Start");
        }
        other => panic!("F3 stays pinned: {other:?}"),
    }
}

#[tokio::test]
async fn review_shows_each_new_sessions_calibration_before_anything_is_written() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("lights/ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("lights/ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    flat(&card.join("flats/flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");

    let preview = fixture.preview().await;
    let [session] = preview.sessions.as_slice() else { panic!("one light session") };
    let flat_seq = item(&preview, "flats/flat_Ha_001.fits").seq;
    match &kind_review(session, InputKind::Flat).state {
        ImportKindState::Pinned { input } | ImportKindState::Suggested { input, .. } => {
            assert_eq!(input.input_id, None, "the import's own flats");
            assert_eq!(input.items, [flat_seq]);
        }
        other => panic!("the import's flats match: {other:?}"),
    }
    assert_eq!(kind_review(session, InputKind::Bias).state, ImportKindState::NotFound);
    assert_eq!(kind_review(session, InputKind::Bias).choice, None);
    assert!(
        preview.receiving.iter().all(|set| set.used_for.is_empty()),
        "no library session waits yet"
    );
    assert!(files_below(&fixture.captures).is_empty(), "the preview writes nothing");
}

#[tokio::test]
async fn a_no_chosen_in_review_is_recorded_on_the_imported_session() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let stale = fixture
        .library
        .choose_import_calibration(
            preview.id,
            0,
            seq,
            InputKind::Bias,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let chosen = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Bias,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let bias = kind_review(&chosen.sessions[0], InputKind::Bias);
    assert_eq!(bias.choice, Some(ImportCalibrationChoice::No));

    let trash = fixture.trash();
    let done = fixture.run(&chosen, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(calibration.bias, PinState::Declined { .. }),
        "No bias, as chosen: {:?}",
        calibration.bias
    );
    assert_eq!(calibration.flat, PinState::Unresolved, "an unanswered kind waits");
}

#[tokio::test]
async fn later_flats_list_the_sessions_they_fill_and_offer_a_no_session_unticked() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let trash = fixture.trash();
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &trash).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    assert_eq!(calibration.flat, PinState::Unresolved);

    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let [set] = second.receiving.as_slice() else { panic!("one incoming flat set") };
    assert_eq!(set.kind, InputKind::Flat);
    let listed: Vec<Uuid> =
        set.used_for.iter().chain(&set.suggested_for).map(|receiver| receiver.session_id).collect();
    assert_eq!(listed, [session_id], "Used for: the waiting session");
    assert!(set.also_use_for.is_empty() && set.better_for.is_empty());

    // Set the session to No flats: the same flats are then only an opt-in.
    fixture
        .library
        .catalog()
        .decline_calibration(&[(session_id, calibration.generation)], InputKind::Flat)
        .await
        .unwrap();
    let declined = fixture.library.recheck_import(second.id, second.revision, CHECK).await.unwrap();
    let [set] = declined.receiving.as_slice() else { panic!("one incoming flat set") };
    assert!(set.used_for.is_empty() && set.suggested_for.is_empty());
    assert_eq!(
        set.also_use_for.iter().map(|receiver| receiver.session_id).collect::<Vec<_>>(),
        [session_id],
        "Also use for these sessions"
    );
    assert!(set.opted_in.is_empty(), "unticked");

    let ticked = fixture
        .library
        .choose_import_repin(declined.id, declined.revision, set.items[0], session_id, true)
        .await
        .unwrap();
    assert_eq!(ticked.receiving[0].opted_in, [session_id]);
    let refused = fixture
        .library
        .choose_import_repin(ticked.id, ticked.revision, set.items[0], Uuid::new_v4(), true)
        .await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");

    let done = fixture.run(&ticked, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(&calibration.flat, PinState::Pinned { origin: PinOrigin::Reassigned, .. }),
        "the ticked session takes the new flats: {:?}",
        calibration.flat
    );
}

/// Choose camera A for the one dark on the card and Start it in `mode`.
async fn dark_started_on(fixture: &Fixture, camera: &Camera, mode: ImportMode) -> ImportOperation {
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, camera.id).await.unwrap();
    library.start_import(chosen.id, chosen.revision, mode).await.unwrap()
}

/// Edit A's model so the header's model names only B; A comes back saved.
async fn retire_model(library: &Library, a: &Camera) -> Camera {
    let saved = library
        .catalog()
        .save_cameras(&[Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() }])
        .await
        .unwrap();
    saved[0].clone()
}

/// Review 12 (1): matching that runs while an import's dark is landed but
/// not indexed never pins it by its header. A Copy started on A, A's model
/// edited so the header names B, a light of B waiting: the light is never
/// pinned to the dark, which reads A once indexed.
#[tokio::test]
async fn a_dark_matched_before_its_import_indexes_is_never_pinned_by_its_header() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("darks/dark_1.fits"),
        &[
            ("IMAGETYP", "'DARK'"),
            ("EXPTIME", "300"),
            ("GAIN", "100"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    retire_model(library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(library, fixture.captures_id).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Copied);
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0].1, Some(a.id), "the dark reads A");
    let mut checked = 0;
    for light in light_sessions(&fixture).await {
        let status = library
            .catalog()
            .session_calibration(light.id, InventoryProbe::default())
            .await
            .unwrap();
        let (PinState::Pinned { target, .. } | PinState::Suggested { target, .. }) =
            &status.calibration.dark
        else {
            continue;
        };
        if !matches!(target.input, InputRef::RawSet { session_id, .. } if session_id == sets[0].0) {
            continue;
        }
        assert!(
            !matches!(status.calibration.dark, PinState::Pinned { .. }),
            "B's light is never pinned to A's dark: {status:?}"
        );
        let camera = target
            .evaluation
            .criteria
            .iter()
            .find(|criterion| criterion.criterion == CriterionId::Camera)
            .expect("a camera check");
        assert_ne!(camera.input_value, Some(b.id.to_string()), "the dark side reads A, never B");
        checked += 1;
    }
    assert_eq!(checked, 1, "the light was matched against the dark");
}

/// Review 12 (2): a landed copy rewritten in place before indexing keeps
/// its identity but not its bytes: it is not the item's frame, so it ends
/// Uncertain with `DestinationChanged` and never reads A.
#[tokio::test]
async fn a_landed_copy_rewritten_before_indexing_never_takes_the_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Move).await;
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let destination = destination.clone();
        trash.after_move = Some(Box::new(move |_| {
            let mut file = fs::OpenOptions::new().write(true).open(&destination).unwrap();
            file.seek(SeekFrom::End(-1)).unwrap();
            file.write_all(b"!").unwrap();
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert!(dark_1.landed && !dark_1.indexed, "{dark_1:?}");
    assert_eq!(dark_1.phase, ImportItemPhase::Uncertain);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::DestinationChanged));
    assert_eq!(raw_set_sessions(library).await[0].1, None, "the changed bytes never read A");
}

/// Review 12 (3): a copy replaced after indexing by other bytes at the
/// same path loses the import's camera: both cameras match its header, so
/// the set needs an answer.
#[tokio::test]
async fn a_copy_replaced_after_indexing_loses_the_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let destination = fixture.destination(item(&done, "darks/dark_1.fits"));
    let old = digest(&destination);
    fs::remove_file(&destination).unwrap();
    dark(&destination, "2026-10-14T12:00:30");
    assert_ne!(digest(&destination), old, "other bytes");

    scan_support::scan_to_end(library, fixture.calibration_id.unwrap()).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0].1, None, "the replacement never reads A");
}

/// Review 12 (4): a set holding a dark Copy brought on A and a scanned dark
/// with no import answer needs an answer: it never falls back to the link
/// by model, which after A's model edit names B.
#[tokio::test]
async fn a_mixed_raw_set_never_falls_back_to_a_link_by_model() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    retire_model(library, &a).await;
    library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);

    dark(&fixture.calibration.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
    scan_support::scan_to_end(library, fixture.calibration_id.unwrap()).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(library.catalog().session(sets[0].0).await.unwrap().assets.len(), 2);
    assert_eq!(sets[0].1, None, "partial import answers need an answer, never B");
}

fn refused_for_import(error: &LibraryError, import_id: Uuid) {
    match error {
        LibraryError::Context { error, identity, .. } => {
            assert_eq!(*identity, Some(import_id), "names the import: {error}");
            assert!(matches!(**error, LibraryError::InvalidInput(_)), "{error}");
        }
        other => panic!("delete must refuse naming the import: {other:?}"),
    }
}

/// Review 12 (5): a camera an indexed import chose is not deleted: its dark
/// would read B. The set still reads A.
#[tokio::test]
async fn a_camera_an_indexed_import_chose_is_not_deleted() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    let a = retire_model(library, &a).await;
    library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    refused_for_import(&error, started.id);
    assert_eq!(raw_set_cameras(library).await, [a.id], "still A");
}

/// Review 12 (6): a camera an imported master was chosen on is not deleted
/// before the master is adopted: adoption and matching keep A.
#[tokio::test]
async fn a_camera_an_imported_master_chose_is_not_deleted_before_adoption() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let done = fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    assert!(item(&done, "masters/master_dark_300s.fits").indexed);

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    refused_for_import(&error, chosen.id);
    assert!(library.catalog().camera(a.id).await.is_ok());
}

/// p7qxg: an ordinary scan keeps the camera an import chose for a frame even
/// after the file was rewritten with its size, mtime and file id restored; a
/// content-verify scan reads the new bytes, so the answer no longer holds.
#[cfg(unix)]
#[tokio::test]
async fn a_content_verify_scan_drops_the_import_camera_of_a_stat_preserving_rewrite() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let done = fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let landed = fixture.destination(item(&done, "darks/dark_1.fits"));
    assert_eq!(raw_set_cameras(library).await, [a.id], "the import's answer holds");

    let modified = fs::metadata(&landed).unwrap().modified().unwrap();
    let mut bytes = fs::read(&landed).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    fs::write(&landed, &bytes).unwrap();
    fs::OpenOptions::new().write(true).open(&landed).unwrap().set_modified(modified).unwrap();
    let calibration = fixture.calibration_id.unwrap();

    scan_support::scan_to_end(library, calibration).await;
    assert_eq!(raw_set_cameras(library).await, [a.id], "stats alone keep the stale answer");
    scan_support::verify_to_end(library, calibration).await;
    assert_eq!(raw_set_cameras(library).await, Vec::<Uuid>::new(), "the rewritten bytes lose it");
}

/// r7 F1 and F2 (PR #2428 r8): every item write is a patch over the stored
/// row. Use Settings and its Undo keep a column this build doesn't name on
/// every item, and a Copy import's progress keeps a `detail` member it
/// doesn't know, byte for byte.
#[tokio::test]
async fn item_writes_keep_extra_columns_and_unknown_detail() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    // A newer build's column, added before any statement reads the table.
    {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query("ALTER TABLE import_items ADD COLUMN future TEXT")
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let preview = fixture.preview().await;
    let op = library
        .choose_import_location(
            preview.id,
            preview.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    let op = library
        .set_import_split_limits(preview.id, op.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query(
            "UPDATE import_items SET future = '{\"v\": 1.2300e2}', \
             detail = substr(detail, 1, length(detail) - 1) || ',\"future\":  1.70e1}' \
             WHERE op_id = ?1",
        )
        .bind(preview.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = || {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query_as::<_, (Option<String>, String)>(
                "SELECT future, detail FROM import_items WHERE op_id = ?1 ORDER BY seq",
            )
            .bind(preview.id.to_string())
            .fetch_all(&mut conn)
            .await
            .unwrap()
        }
    };
    let kept = |rows: &[(Option<String>, String)]| {
        !rows.is_empty()
            && rows.iter().all(|(future, detail)| {
                future.as_deref() == Some("{\"v\": 1.2300e2}")
                    && detail.contains(",\"future\":  1.70e1}")
            })
    };
    let seeded = rows().await;
    assert!(kept(&seeded), "{seeded:?}");

    let token = library.use_settings_split(preview.id, op.revision).await.unwrap().unwrap();
    let after = rows().await;
    assert!(kept(&after), "Use Settings kept every extra column: {after:?}");
    library.undo(&token).await.unwrap();
    assert_eq!(rows().await, seeded, "its Undo wrote every row back exactly");

    let op = library.import_operation(preview.id).await.unwrap();
    let trash = fixture.trash();
    let done = fixture.run(&op, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let settled = rows().await;
    assert!(kept(&settled), "Copy progress kept the unknown detail: {settled:?}");
}

/// Red-team r5 M1 (CAL-FR-06): an Import only previewed and a Copy only
/// reviewed handled nothing, so a scanned master no import ever wrote is
/// still adopted, with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_previewed_import_or_reviewed_copy_leaves_a_scanned_master_adoptable() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    two_cameras(&library).await;
    let keywords = [
        ("IMAGETYP", "'Master Dark'"),
        ("NCOMBINE", "20"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-10-14T12:00:00'"),
        ("INSTRUME", CAMERA),
    ];
    let scanned = fixture.calibration.join("found/master_dark_300s.fits");
    frame(&scanned, &keywords);
    fs::create_dir_all(fixture.card.join("masters")).unwrap();
    let card = fixture.card.join("masters/master_dark_300s.fits");
    fs::copy(&scanned, &card).unwrap();
    fixture.preview().await;
    // Of the same bytes at another file: a reviewed Copy of F itself would
    // wait (state model row 2).
    let reviewed = transfer_draft(&library, &card, &fixture.calibration, "ext/x.fits").await;
    library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &reviewed)
        .await
        .unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        fixture.calibration_id.unwrap(),
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
}

/// A master dark no import wrote, at `found/master_dark_300s.fits` in the
/// Calibration location.
#[cfg(unix)]
fn scanned_master(fixture: &Fixture) -> PathBuf {
    let scanned = fixture.calibration.join("found/master_dark_300s.fits");
    frame(
        &scanned,
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    scanned
}

/// astro_plan-00yon r5 finding 1, under the conductor's 18:15Z rule (c): no
/// record of these bytes chose a camera, so a copy of a master adopted with
/// no camera is adopted with no camera too, and matches by its header model
/// only (LIB-FR-26). The first adoption's row is a handling record that
/// chose none.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_of_a_master_adopted_with_no_camera_is_adopted_with_none() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    scanned_master(&fixture);
    let calibration = fixture.calibration_id.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let first = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("found/"),
        "adopted/one.fits",
    ))
    .await
    .expect("the master is indexed")
    .unwrap();
    assert_eq!(first.state, AdoptionState::Completed, "{first:#?}");
    fs::create_dir_all(fixture.calibration.join("elsewhere")).unwrap();
    fs::copy(
        fixture.calibration.join("adopted/one.fits"),
        fixture.calibration.join("elsewhere/two.fits"),
    )
    .unwrap();
    let second = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("elsewhere/"),
        "adopted/two.fits",
    ))
    .await
    .expect("the copy is indexed")
    .unwrap();
    assert_eq!(second.state, AdoptionState::Completed, "{second:#?}");
    library.catalog().delete_camera(a.id, a.revision).await.expect("A holds no master");
    library.catalog().delete_camera(b.id, b.revision).await.expect("B holds no master");
}

/// Opus red team r6 B1 (CAL-FR-04/13): Import masters asks no camera where
/// the rigs hold no camera of the header model (and never for a master
/// flat), so no record chose one, and the imported master is adopted with
/// no camera instead of refused for good.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_imported_master_with_no_camera_question_is_adopted_with_none() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", "'QHY 268M'"),
        ],
    );
    let preview = fixture.preview().await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        fixture.calibration_id.unwrap(),
        |path| path.ends_with("master_dark_300s.fits") && !path.contains("adopted/"),
        "adopted/qhy.fits",
    ))
    .await
    .expect("the imported master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    library.catalog().delete_camera(a.id, a.revision).await.expect("A holds no master");
    library.catalog().delete_camera(b.id, b.revision).await.expect("B holds no master");
}

/// The conductor's 18:15Z rule (b), kept by the 18:30Z ruling: records of
/// digest-identical bytes that chose different cameras refuse with a typed
/// conflict. The import chose A; an earlier master row of the same bytes
/// names B.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn records_of_the_same_bytes_on_two_cameras_refuse_with_a_conflict() {
    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::{Connection, SqliteConnection};

    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (_a, b, calibration, original) = imported_master_on_a(&fixture).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    let master_id = adopted.master_id.expect("registered");
    let database = fixture.temp.path().join("catalog.sqlite");
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    let moved = sqlx::query("UPDATE adopted_masters SET camera_id = ?1 WHERE id = ?2")
        .bind(b.id.to_string())
        .bind(master_id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    conn.close().await.unwrap();
    fs::create_dir_all(fixture.calibration.join("elsewhere")).unwrap();
    fs::copy(&original, fixture.calibration.join("elsewhere/copy.fits")).unwrap();
    let error = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("elsewhere/"),
        "adopted/copy.fits",
    ))
    .await
    .expect("the copy is indexed")
    .expect_err("records on A and B conflict");
    assert!(matches!(unscoped(&error), LibraryError::IdentityConflict(_)), "{error:?}");
    assert!(!fixture.calibration.join("adopted/copy.fits").exists());
}

/// astro_plan-00yon r5 finding 2: an Import Move that failed before it read
/// its source wrote nothing, so it is no handling record. Its scanned twin,
/// identical bytes no import wrote, is still adopted (CAL-FR-06).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_move_that_failed_before_writing_leaves_a_scanned_twin_adoptable() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, _b) = two_cameras(&library).await;
    let scanned = scanned_master(&fixture);
    fs::create_dir_all(fixture.card.join("masters")).unwrap();
    let card = fixture.card.join("masters/master_dark_300s.fits");
    fs::copy(&scanned, &card).unwrap();
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    fs::remove_file(&card).unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "masters/master_dark_300s.fits").phase, ImportItemPhase::Failed);
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        fixture.calibration_id.unwrap(),
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the twin is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
}

/// astro_plan-00yon r6: a managed Copy stopped between installing its copy
/// and recording the verified destination is still running on these bytes,
/// so adoption waits. Once it settles, no record of the bytes chose a camera
/// (a Copy records none), so they are adopted with no camera (18:15Z (c)).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_stopped_before_it_verified_waits_then_adopts_with_none() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    two_cameras(&library).await;
    let scanned = scanned_master(&fixture);
    let calibration = fixture.calibration_id.unwrap();
    let drafts = transfer_draft(&library, &scanned, &fixture.calibration, "hop/y.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    let trash = fixture.trash();
    let mut phase = ItemPhase::Pending;
    while phase != ItemPhase::Installed {
        let operation = library.step_storage_operation(copy, as_dyn(&trash)).await.unwrap();
        assert_ne!(operation.state, StorageOperationState::Settled);
        phase = operation.items[0].phase;
    }
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let waiting = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the master is indexed")
    .expect_err("a copy of these bytes is still running");
    assert_eq!(waiting.code(), LibraryErrorCode::SourceUnavailable, "{waiting}");
    let done = library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.items[0].outcome, Some(ItemOutcome::Copied), "{done:#?}");
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
}

/// LIB-FR-26 with astro_plan-00yon round 5: a master stored with no camera
/// by earlier data, whose bytes an import chose A for, is never matched by
/// its header model. After A's model changes so the header names only B, a
/// light of B is never matched to it on B.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_master_with_no_camera_whose_bytes_were_imported_on_a_never_matches_b() {
    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::{Connection, SqliteConnection};

    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, _) = imported_master_on_a(&fixture).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    let master_id = adopted.master_id.expect("registered");
    // Earlier data: the same master stored with no camera.
    let database = fixture.temp.path().join("catalog.sqlite");
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    let cleared = sqlx::query(
        "UPDATE adopted_masters SET camera_id = NULL, camera_basis = NULL WHERE id = ?1",
    )
    .bind(master_id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(cleared.rows_affected(), 1);
    conn.close().await.unwrap();
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let mut checked = 0;
    for light in light_sessions(&fixture).await {
        let status = library
            .catalog()
            .session_calibration(light.id, InventoryProbe::default())
            .await
            .unwrap();
        let (PinState::Pinned { target, .. } | PinState::Suggested { target, .. }) =
            &status.calibration.dark
        else {
            continue;
        };
        if !matches!(target.input, InputRef::Master { master_id: id, .. } if id == master_id) {
            continue;
        }
        assert!(
            !matches!(status.calibration.dark, PinState::Pinned { .. }),
            "B's light is never pinned to A's master: {status:?}"
        );
        let camera = target
            .evaluation
            .criteria
            .iter()
            .find(|criterion| criterion.criterion == CriterionId::Camera)
            .expect("a camera check");
        assert_ne!(camera.input_value, Some(b.id.to_string()), "the master never reads B");
        checked += 1;
    }
    // r7: the import's choice names the master A by its digest, so a light of
    // B may not be matched against it at all.
    assert!(checked <= 1, "the light was matched at most once");
}

/// The catalog of `fixture`, opened beside the library for raw reads and
/// for injecting what earlier data could hold.
#[cfg(unix)]
async fn raw_catalog(fixture: &Fixture) -> sqlx::SqliteConnection {
    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::Connection;
    let database = fixture.temp.path().join("catalog.sqlite");
    sqlx::SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap()
}

/// The camera the master row `master_id` stores.
#[cfg(unix)]
async fn stored_camera(fixture: &Fixture, master_id: Uuid) -> Option<Uuid> {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let camera: Option<String> =
        sqlx::query_scalar("SELECT camera_id FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    camera.map(|camera| camera.parse().unwrap())
}

/// A second import item of the bytes `sha256` that chose `camera`: what a
/// second import of identical bytes on another camera records.
#[cfg(unix)]
async fn second_choice(fixture: &Fixture, sha256: &str, camera: Uuid) {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let added = sqlx::query(
        "INSERT INTO import_items (op_id, seq, source_path, sha256, classification, \
         user_type, destination_location_id, destination_path, phase, reason, detail, \
         storage_op_id, storage_seq) \
         SELECT op_id, seq + 1000, CAST(source_path || x'2e62' AS BLOB), sha256, \
         classification, user_type, \
         destination_location_id, destination_path, phase, reason, \
         json_set(detail, '$.camera.chosen', ?1), storage_op_id, storage_seq \
         FROM import_items WHERE sha256 = ?2",
    )
    .bind(camera.to_string())
    .bind(sha256)
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(added.rows_affected(), 1, "one import item of these bytes");
    conn.close().await.unwrap();
}

/// Astra r6 finding 1 (r7, the 19:56Z ruling): a master imported on A is
/// rewritten in place with another observation. The inode stays, the digest
/// changes, and no record chose a camera for the new bytes: it is adopted
/// with no camera, never on A.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn bytes_rewritten_in_place_inherit_no_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (_a, _b, calibration, original) = imported_master_on_a(&fixture).await;
    let before = digest(&original);
    rewrite(&original);
    assert_ne!(digest(&original), before, "the bytes changed");
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.ends_with("master_dark_300s.fits") && !path.contains("adopted/"),
        "adopted/rewritten.fits",
    ))
    .await
    .expect("the rewritten master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_eq!(stored_camera(&fixture, adopted.master_id.unwrap()).await, None);
}

/// Write another valid master dark observation over `path`, in place.
#[cfg(unix)]
fn rewrite(path: &Path) {
    frame(
        path,
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "30"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-11-02T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
}

/// Astra r6 finding 3 and r7 (r8, conductor 22:49Z): the records of a digest
/// chose A and B. After A's model changes so its header names only B, a
/// light of B is matched: the master is never suggested, pinned or offered
/// for Reassign, even though its row stores a camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_digest_in_conflict_is_never_offered() {
    // Astra's probe stored B on the master row; a second import choosing B is
    // the same conflict reached another way.
    for on_master_row in [true, false] {
        Box::pin(conflict_never_offered(on_master_row)).await;
    }
}

#[cfg(unix)]
async fn conflict_never_offered(on_master_row: bool) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, master_id) =
        Box::pin(adopted_master_in_conflict(&fixture, on_master_row, false)).await;
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let lights = light_sessions(&fixture).await;
    assert!(!lights.is_empty());
    for light in lights {
        assert_eq!(dark_target(&fixture, light.id).await, None, "row={on_master_row} b={b:?}");
        assert_not_offered(&fixture, light.id, master_id).await;
    }
}

/// r8: a suggestion made before the records of its master's bytes came to
/// disagree is refused on confirm with the typed `CameraConflict`. The stored
/// suggestion stays for the user to resolve later, and every read the views
/// use shows the kind unresolved, so none offers its Confirm (Astra r8).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn confirm_refuses_a_master_whose_digest_conflicts() {
    for on_master_row in [true, false] {
        Box::pin(confirm_refuses_conflict(on_master_row)).await;
    }
}

#[cfg(unix)]
async fn confirm_refuses_conflict(on_master_row: bool) {
    let fixture = Fixture::new().await;
    let (_a, _b, master_id) =
        Box::pin(adopted_master_in_conflict(&fixture, on_master_row, true)).await;
    let catalog = fixture.library.catalog();
    let mut refused = 0;
    for light in light_sessions(&fixture).await {
        if !stored_dark_suggestion(&fixture, light.id, master_id).await {
            continue;
        }
        let status =
            catalog.session_calibration(light.id, InventoryProbe::default()).await.unwrap();
        assert_eq!(status.calibration.dark, PinState::Unresolved, "row={on_master_row}");
        let admission = catalog.session_admission(light.id).await.unwrap();
        assert_eq!(admission.calibration.dark, PinState::Unresolved, "row={on_master_row}");
        let error = catalog
            .confirm_calibration(
                light.id,
                InputKind::Dark,
                status.calibration.generation,
                InventoryProbe::default(),
            )
            .await
            .expect_err("a conflicted master is never pinned");
        let LibraryError::MasterRefused { refusal, .. } = unscoped(&error) else {
            panic!("row={on_master_row}: {error:?}");
        };
        assert_eq!(refusal.reason, MasterRefusalReason::CameraConflict);
        assert_eq!(refusal.master, master_id);
        assert!(stored_dark_suggestion(&fixture, light.id, master_id).await, "the row is kept");
        let after = catalog.session_admission(light.id).await.unwrap();
        assert_eq!(after.calibration.dark, PinState::Unresolved, "{after:?}");
        assert_not_offered(&fixture, light.id, master_id).await;
        refused += 1;
    }
    assert_eq!(refused, 1, "row={on_master_row}: the suggestion was made before the conflict");
}

/// Whether the stored dark row of `light` is a suggestion of `master_id`.
#[cfg(unix)]
async fn stored_dark_suggestion(fixture: &Fixture, light: Uuid, master_id: Uuid) -> bool {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM session_calibration_kinds WHERE session_id = ?1 AND kind = 'dark' \
         AND state = 'suggested' AND instr(pin, ?2) > 0",
    )
    .bind(light.to_string())
    .bind(master_id.to_string())
    .fetch_optional(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    found.is_some()
}

/// A master imported and adopted on A, whose bytes' records then name B too:
/// on the master row, or by a second import. With `light_first`, a light is
/// matched while the master still reads A, before the conflict.
#[cfg(unix)]
async fn adopted_master_in_conflict(
    fixture: &Fixture,
    on_master_row: bool,
    light_first: bool,
) -> (Camera, Camera, Uuid) {
    use sqlx::Connection;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = imported_master_on_a(fixture).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    let master_id = adopted.master_id.expect("registered");
    assert_eq!(stored_camera(fixture, master_id).await, Some(a.id));
    if light_first {
        light(
            &fixture.captures.join("lights/light_1.fits"),
            Some("NGC7000"),
            "Ha",
            "2026-10-14T22:00:00",
        );
        scan_support::scan_to_end(&library, fixture.captures_id).await;
    }
    if on_master_row {
        let mut conn = raw_catalog(fixture).await;
        sqlx::query("UPDATE adopted_masters SET camera_id = ?1 WHERE id = ?2")
            .bind(b.id.to_string())
            .bind(master_id.to_string())
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
    } else {
        second_choice(fixture, &digest(&original), b.id).await;
    }
    (a, b, master_id)
}

/// The master a light's dark kind is suggested or pinned to, if any.
#[cfg(unix)]
async fn dark_target(fixture: &Fixture, light: Uuid) -> Option<Uuid> {
    let status =
        fixture.library.catalog().session_calibration(light, InventoryProbe::default()).await;
    match &status.unwrap().calibration.dark {
        PinState::Pinned { target, .. } | PinState::Suggested { target, .. } => {
            match target.input {
                InputRef::Master { master_id, .. } => Some(master_id),
                InputRef::RawSet { .. } => None,
            }
        }
        _ => None,
    }
}

/// Reassign offers no dark of `master_id` to `light`.
#[cfg(unix)]
async fn assert_not_offered(fixture: &Fixture, light: Uuid, master_id: Uuid) {
    let offers = fixture.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    assert!(
        offers.iter().all(
            |offer| !matches!(offer.target.input, InputRef::Master { master_id: id, .. } if id == master_id)
        ),
        "{offers:?}"
    );
}

/// Whether Reassign offers `light` a dark of `master_id`.
#[cfg(unix)]
async fn is_offered(fixture: &Fixture, light: Uuid, master_id: Uuid) -> bool {
    let offers = fixture.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    offers.iter().any(
        |offer| matches!(offer.target.input, InputRef::Master { master_id: id, .. } if id == master_id),
    )
}

/// The cameras the listing names for the conflict of `master_id`, by id.
#[cfg(unix)]
async fn listed_conflict(fixture: &Fixture, master_id: Uuid) -> BTreeSet<Uuid> {
    let inputs = fixture.library.calibration_inputs(&InputQuery::default()).await.unwrap();
    let row = inputs
        .iter()
        .find(|input| matches!(input.input, CandidateRef::Master { master_id: id, .. } if id == master_id))
        .expect("the master is listed");
    assert!(row.camera_conflict.iter().all(|choice| !choice.name.is_empty()), "{row:?}");
    row.camera_conflict.iter().map(|choice| choice.camera_id).collect()
}

/// A third import item of the bytes `sha256` that chose `camera`: a record
/// made after a decision, beside the two `second_choice` leaves.
#[cfg(unix)]
async fn later_choice(fixture: &Fixture, sha256: &str, camera: Uuid) {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let added = sqlx::query(
        "INSERT INTO import_items (op_id, seq, source_path, sha256, classification, \
         user_type, destination_location_id, destination_path, phase, reason, detail, \
         storage_op_id, storage_seq) \
         SELECT op_id, seq + 2000, CAST(source_path || x'2e63' AS BLOB), sha256, \
         classification, user_type, \
         destination_location_id, destination_path, phase, reason, \
         json_set(detail, '$.camera.chosen', ?1), storage_op_id, storage_seq \
         FROM import_items WHERE sha256 = ?2 AND seq < 1000",
    )
    .bind(camera.to_string())
    .bind(sha256)
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(added.rows_affected(), 1, "one first import item of these bytes");
    conn.close().await.unwrap();
}

/// The user names one of the cameras of a conflict: the decision is a new
/// row, the listing stops showing the conflict and the master is offered to
/// the light of that camera. The wrong camera, an unknown master and a
/// master with no conflict are refused with typed reasons, and no row is
/// edited.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn naming_a_camera_resolves_the_conflict() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, master_id) = Box::pin(adopted_master_in_conflict(&fixture, false, false)).await;
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let light = light_sessions(&fixture).await.remove(0).id;
    assert_eq!(listed_conflict(&fixture, master_id).await, BTreeSet::from([a.id, b.id]));
    assert!(!is_offered(&fixture, light, master_id).await, "a conflicted master is left out");

    let outside = library.resolve_master_camera(master_id, Uuid::new_v4()).await.unwrap_err();
    let LibraryError::MasterRefused { refusal, .. } = unscoped(&outside) else {
        panic!("{outside:?}");
    };
    assert_eq!(refusal.reason, MasterRefusalReason::CameraOutsideConflict);
    let unknown = library.resolve_master_camera(Uuid::new_v4(), b.id).await.unwrap_err();
    assert!(matches!(unscoped(&unknown), LibraryError::NotFound(_)), "{unknown:?}");
    assert_eq!(decisions(&fixture).await, 0, "a refusal records nothing");
    assert!(!is_offered(&fixture, light, master_id).await);

    library.resolve_master_camera(master_id, b.id).await.unwrap();
    assert_eq!(decisions(&fixture).await, 1);
    assert!(listed_conflict(&fixture, master_id).await.is_empty());
    assert!(is_offered(&fixture, light, master_id).await, "the master is matchable again");
    assert_eq!(stored_camera(&fixture, master_id).await, Some(a.id), "no record was edited");

    let again = library.resolve_master_camera(master_id, b.id).await.unwrap_err();
    let LibraryError::MasterRefused { refusal, .. } = unscoped(&again) else {
        panic!("{again:?}");
    };
    assert_eq!(refusal.reason, MasterRefusalReason::NoCameraConflict);
    assert_eq!(decisions(&fixture).await, 1);

    let mut conn = raw_catalog(&fixture).await;
    let edited = sqlx::query("UPDATE master_camera_decisions SET camera_id = camera_id")
        .execute(&mut conn)
        .await;
    assert!(edited.is_err(), "decisions are append-only");
    let removed = sqlx::query("DELETE FROM master_camera_decisions").execute(&mut conn).await;
    assert!(removed.is_err(), "decisions are append-only");
}

/// A record made after the decision that chooses another camera is a new
/// disagreement: the conflict shows again, the master is left out again, and
/// a second decision, appended beside the first, lifts it.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_record_after_the_decision_conflicts_again() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, master_id) = Box::pin(adopted_master_in_conflict(&fixture, false, false)).await;
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let light = light_sessions(&fixture).await.remove(0).id;
    let sha = stored_digest(&fixture, master_id).await;
    library.resolve_master_camera(master_id, b.id).await.unwrap();
    assert!(is_offered(&fixture, light, master_id).await);

    later_choice(&fixture, &sha, a.id).await;
    assert_eq!(listed_conflict(&fixture, master_id).await, BTreeSet::from([a.id, b.id]));
    assert!(!is_offered(&fixture, light, master_id).await, "left out again");

    library.resolve_master_camera(master_id, b.id).await.unwrap();
    assert_eq!(decisions(&fixture).await, 2, "the first decision stays");
    assert!(listed_conflict(&fixture, master_id).await.is_empty());
    assert!(is_offered(&fixture, light, master_id).await);
}

/// How many decisions the catalog holds.
#[cfg(unix)]
async fn decisions(fixture: &Fixture) -> i64 {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let count = sqlx::query_scalar("SELECT COUNT(*) FROM master_camera_decisions")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    count
}

/// The digest of the bytes of `master_id`.
#[cfg(unix)]
async fn stored_digest(fixture: &Fixture, master_id: Uuid) -> String {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let sha = sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
        .bind(master_id.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    sha
}

/// Who chose a camera for the imported bytes.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Records {
    /// The import chose A.
    Chosen,
    /// The import chose A and a second import of the same bytes chose B.
    Conflict,
    /// The import asked no camera (no rig camera of the header model).
    None,
}

/// Where the file under review sits, relative to the imported copy.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Place {
    Same,
    CaseOnly,
    New,
}

/// r7 matrix (the 19:56Z ruling): (same or changed bytes) x (same path,
/// case-only path, new path) x (Chosen, Conflict, None). Only the digest
/// decides: the same bytes adopt on A, refuse on a conflict, or adopt with
/// no camera; changed bytes have a digest no record chose for, wherever
/// they sit, so they adopt with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn the_digest_alone_decides_the_camera_in_every_cell() {
    for records in [Records::Chosen, Records::Conflict, Records::None] {
        for place in [Place::Same, Place::CaseOnly, Place::New] {
            for changed in [false, true] {
                let cell = format!("{records:?} {place:?} changed={changed}");
                Box::pin(matrix_cell(records, place, changed, &cell)).await;
            }
        }
    }
}

#[cfg(unix)]
async fn matrix_cell(records: Records, place: Place, changed: bool, cell: &str) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    let original = matrix_import(&fixture, records, a.id).await;
    if matches!(records, Records::Conflict) {
        second_choice(&fixture, &digest(&original), b.id).await;
    }
    let target = match place {
        Place::Same => original.clone(),
        Place::CaseOnly => original.with_file_name("MASTER_DARK_300S.fits"),
        Place::New => fixture.calibration.join("elsewhere/copy.fits"),
    };
    place_copy(&original, &target, changed);
    let pick = target.strip_prefix(&fixture.calibration).unwrap().display().to_string();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let calibration = fixture.calibration_id.unwrap();
    let adopted =
        Box::pin(adopt_file_where(&library, calibration, |path| path == pick, "adopted/cell.fits"))
            .await
            .unwrap_or_else(|| panic!("{cell}: the file is indexed"));
    if matches!(records, Records::Conflict) && !changed {
        let error = adopted.expect_err(cell);
        assert!(matches!(unscoped(&error), LibraryError::IdentityConflict(_)), "{cell}: {error:?}");
        assert!(!fixture.calibration.join("adopted/cell.fits").exists(), "{cell}");
        return;
    }
    let adopted = adopted.unwrap_or_else(|error| panic!("{cell}: {error:?}"));
    assert_eq!(adopted.state, AdoptionState::Completed, "{cell}: {adopted:#?}");
    let expected = matches!(records, Records::Chosen).then_some(a.id).filter(|_| !changed);
    assert_eq!(stored_camera(&fixture, adopted.master_id.unwrap()).await, expected, "{cell}");
}

/// Copy `original` to `target` (unless they are one file), then rewrite it
/// with other bytes when `changed`.
#[cfg(unix)]
fn place_copy(original: &Path, target: &Path, changed: bool) {
    if original != target {
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(original, target).unwrap();
    }
    if changed {
        rewrite(target);
    }
}

/// Import one master dark: on camera `a` for Chosen and Conflict, of a model
/// no rig camera has (no camera question) for None. Returns the landed copy.
#[cfg(unix)]
async fn matrix_import(fixture: &Fixture, records: Records, a: Uuid) -> PathBuf {
    let model = match records {
        Records::None => "'QHY 268M'",
        Records::Chosen | Records::Conflict => CAMERA,
    };
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", model),
        ],
    );
    let preview = fixture.preview().await;
    let ready = match records {
        Records::None => preview,
        Records::Chosen | Records::Conflict => {
            let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
            fixture
                .library
                .choose_import_camera(preview.id, preview.revision, &master, a)
                .await
                .unwrap()
        }
    };
    fixture.run(&ready, ImportMode::Copy, &fixture.trash()).await;
    let imported = fixture
        .library
        .catalog()
        .location_assets(fixture.calibration_id.unwrap())
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    fixture.calibration.join(imported.relative_path.relative_path().unwrap())
}
