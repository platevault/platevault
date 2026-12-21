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
const CHECK: ImportCheck = ImportCheck {
    settle_interval: Duration::from_millis(40),
    between_checks: None,
    after_hash: None,
    before_listing: None,
    change_time: None,
    after_offline: None,
    after_step: None,
    fail_write: None,
};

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
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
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
    let growing_check = ImportCheck {
        settle_interval: Duration::from_millis(20),
        between_checks: Some(grow),
        after_hash: None,
        before_listing: None,
        change_time: None,
        after_offline: None,
        after_step: None,
        fail_write: None,
    };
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
async fn a_settled_import_starts_a_duplicate_scan() {
    // LIB-AC-43: a completed Import is followed by a duplicate scan whose
    // outcome Activity records.
    let fixture = Fixture::new().await;
    light(&fixture.card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let scan = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let rows = fixture.library.catalog().activity_operations(None, 0, 100).await.unwrap();
            if let Some(row) = rows
                .into_iter()
                .find(|row| row.kind == ActivityKind::DuplicateScan && row.status.is_terminal())
            {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("a duplicate scan settles after the Import");
    assert_eq!(scan.status, OperationStatus::Succeeded, "{scan:?}");
    assert_eq!(scan.duplicates, Some(DuplicateScanOutcome { copies: 0, bytes: 0 }));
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

/// Bring the share back, once it was dropped.
#[cfg(unix)]
fn return_card(root: &Path) {
    let away = root.with_file_name("card (unmounted)");
    if away.exists() {
        fs::rename(away, root).unwrap();
    }
}

/// #2407 r8 (R19), from the subagent's path: the share drops mid-Move and the
/// run's next step looks and finds it gone; the share is back before that
/// look's stop is recorded. The loss that look saw still reaches another
/// preview of the folder, which then holds its digests.
#[cfg(unix)]
#[tokio::test]
async fn a_loss_the_runs_journal_step_saw_is_recorded() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    for (name, at) in [("light_001", "22:00"), ("light_002", "22:05"), ("light_003", "22:10")] {
        light(
            &card.join(format!("{name}.fits")),
            Some("NGC7000"),
            "Ha",
            &format!("2026-04-12T{at}:00"),
        );
    }
    let unmounted = card.with_file_name("card (unmounted)");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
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
    let other = fixture.preview().await;
    let started =
        fixture.library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let returning = ImportCheck { after_offline: Some(return_card), ..CHECK };

    let ran =
        fixture.library.run_import_checked(started.id, as_dyn(&trash), returning).await.unwrap();

    assert!(!unmounted.exists(), "the share is back");
    assert_eq!(ran.state, ImportState::Interrupted, "stopped on the look that saw it gone");
    let shown = fixture.library.import_operation(other.id).await.unwrap();
    for relative in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        assert_eq!(
            item(&shown, relative).block,
            Some(ImportBlock::SourceMissing),
            "{relative}: the loss the run saw is recorded"
        );
    }
    let resumed = fixture.library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(resumed.state, ImportState::Settled, "{:?}", resumed.summary);
}

#[cfg(unix)]
static STEPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(unix)]
static CRASH_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Count a run's durable steps; stop the run (as a process that dies would)
/// right after step `CRASH_AT`.
#[cfg(unix)]
fn crash_after_step(_: &str) {
    let step = STEPS.fetch_add(1, Ordering::AcqRel) + 1;
    assert_ne!(step, CRASH_AT.load(Ordering::Acquire), "crash after step {step}");
}

// PR-justified: a run cut off at any step (power cut, crash) must reopen as a normal return does; nightly is too late for a step boundary that loses an import.
/// #2407 r8 review: a run stopped at any step boundary of `advance_import`
/// (k = 1..N), then the catalog opened again by a new `Library`, reads as a
/// run that returned normally does (k = 0): Interrupted, so Retry is
/// offered; every item of the sibling preview held; and Retry then moves
/// each file once. The run is the journal-loss Move: the share drops after
/// the first Trash move and is back before the run records it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_stopped_at_any_step_reopens_as_a_normal_return_does() {
    const FILES: [&str; 3] = ["light_001.fits", "light_002.fits", "light_003.fits"];
    let mut steps = None;
    let mut k = 0;
    while steps.is_none_or(|steps| k <= steps) {
        // k = 0, the run that returns normally, always runs; the sampled
        // lane stops at a spread of the other step boundaries.
        if let Some(total) = steps {
            if !support::sampled(k, total) {
                k += 1;
                continue;
            }
        }
        let fixture = Fixture::new().await;
        let card = fixture.card.clone();
        for (name, at) in FILES.iter().zip(["22:00", "22:05", "22:10"]) {
            light(&card.join(name), Some("NGC7000"), "Ha", &format!("2026-04-12T{at}:00"));
        }
        let unmounted = card.with_file_name("card (unmounted)");
        let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
        {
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
        let other = fixture.preview().await;
        let started = fixture
            .library
            .start_import(preview.id, preview.revision, ImportMode::Move)
            .await
            .unwrap();
        let check = ImportCheck {
            after_offline: Some(return_card),
            after_step: Some(crash_after_step),
            ..CHECK
        };
        STEPS.store(0, Ordering::Release);
        CRASH_AT.store(k, Ordering::Release);
        let library = Arc::clone(&fixture.library);
        let dyn_trash = as_dyn(&trash);
        let ran =
            tokio::spawn(
                async move { library.run_import_checked(started.id, dyn_trash, check).await },
            )
            .await;
        match (k, ran) {
            (0, Ok(Ok(ran))) => {
                assert_eq!(ran.state, ImportState::Interrupted);
                steps = Some(STEPS.load(Ordering::Acquire));
            }
            (0, other) => panic!("the normal run: {other:?}"),
            (_, Err(stopped)) => assert!(stopped.is_panic(), "k {k}: {stopped:?}"),
            (_, Ok(ran)) => panic!("k {k}: the run did not stop: {:?}", ran.map(|ran| ran.state)),
        }
        // The share is mounted when the app starts again.
        return_card(&card);
        let reopened =
            Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
        let shown = reopened.import_operation(started.id).await.unwrap();
        assert_eq!(shown.state, ImportState::Interrupted, "k {k}: Retry is offered");
        let sibling = reopened.import_operation(other.id).await.unwrap();
        for relative in FILES {
            assert_eq!(
                item(&sibling, relative).block,
                Some(ImportBlock::SourceMissing),
                "k {k}: {relative} held"
            );
        }
        let retry = Arc::new(FakeTrash::new(&fixture.temp.path().join("bin-retry")));
        let resumed = reopened.run_import(started.id, as_dyn(&retry)).await.unwrap();
        assert_eq!(resumed.state, ImportState::Settled, "k {k}: {:?}", resumed.summary);
        for relative in FILES {
            assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "k {k}: {relative}");
        }
        assert_eq!(trash.moved().len() + retry.moved().len(), 3, "k {k}: each source trashed once");
        let landed = files_below(&fixture.captures);
        assert_eq!(landed.len(), 3, "k {k}: one copy each: {landed:?}");
        k += 1;
    }
    assert!(steps.is_some_and(|steps| steps >= 4), "the run has its steps: {steps:?}");
}

#[cfg(unix)]
static HASHED_BEFORE_DROP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(unix)]
static HASHED_BEFORE_IDENTICAL_DROP: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// Drop the share after the second file of the pass was hashed.
#[cfg(unix)]
fn drop_share_after_second_hash(root: &Path) {
    if HASHED_BEFORE_DROP.fetch_add(1, Ordering::AcqRel) + 1 == 2 {
        fs::rename(root, root.with_file_name("card (unmounted)")).unwrap();
    }
}

/// As [`drop_share_after_second_hash`], for the test that returns the share
/// unchanged (each test counts its own pass).
#[cfg(unix)]
fn drop_identical_share_after_second_hash(root: &Path) {
    if HASHED_BEFORE_IDENTICAL_DROP.fetch_add(1, Ordering::AcqRel) + 1 == 2 {
        fs::rename(root, root.with_file_name("card (unmounted)")).unwrap();
    }
}

/// Flip the last byte and restore the modification time, so only a read of
/// the bytes can tell (as #2393's content-verify test does).
#[cfg(unix)]
fn rewrite_keeping_size_and_mtime(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    fs::write(path, &bytes).unwrap();
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified);
}

/// STO-IMP-FR-06, plan task 5: hashing a source reports each file as it is
/// kept, and a share dropped mid-hash resumes after the remount without
/// rehashing finished files: the cut-off file is read, and a finished file is
/// read again only when its change time moved (here: rewritten while away,
/// size and mtime kept).
#[cfg(unix)]
#[tokio::test]
async fn network_source_unmount_mid_hash_resumes_and_rereads_only_changed_files() {
    let reread = unmount_mid_hash(drop_share_after_second_hash, true).await;
    assert_eq!(reread, ["light_001.fits", "light_003.fits"], "the changed and the cut-off file");
}

/// The same, with the share back unchanged: only the cut-off file is read.
#[cfg(unix)]
#[tokio::test]
async fn network_source_unmount_mid_hash_resumes_without_rehashing_finished_files() {
    let reread = unmount_mid_hash(drop_identical_share_after_second_hash, false).await;
    assert_eq!(reread, ["light_003.fits"], "only the cut-off file");
}

/// Preview three files, the share dropping after the second is hashed; return
/// with the first rewritten (size and mtime kept) when `rewrite`; Check
/// again. Returns the files that Check again read, in order.
#[cfg(unix)]
async fn unmount_mid_hash(drop: fn(&Path), rewrite: bool) -> Vec<String> {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    for (name, start) in [
        ("light_001.fits", "2026-04-12T22:00:00"),
        ("light_002.fits", "2026-04-12T22:05:00"),
        ("light_003.fits", "2026-04-12T22:10:00"),
    ] {
        light(&card.join(name), Some("NGC7000"), "Ha", start);
    }
    let unmounted = card.with_file_name("card (unmounted)");
    let mut hashing = fixture.library.subscribe_import_hashing();
    let dropping = ImportCheck { after_hash: Some(drop), ..CHECK };

    let preview = fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(&card) }, dropping)
        .await
        .unwrap();

    let reported: Vec<_> = std::iter::from_fn(|| hashing.try_recv().ok()).collect();
    assert_eq!(
        reported.iter().map(|progress| (progress.hashed, progress.total)).collect::<Vec<_>>(),
        [(1, 3), (2, 3)],
        "each hashed file is reported against the pass: {reported:?}"
    );
    let total_bytes = reported[0].total_bytes;
    assert!(reported[1].hashed_bytes > reported[0].hashed_bytes, "{reported:?}");
    assert!(reported[1].hashed_bytes < total_bytes, "{reported:?}");
    for relative in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        let offline = item(&preview, relative);
        assert_eq!(offline.phase, ImportItemPhase::Blocked, "{relative}: {offline:?}");
    }
    let old_first = item(&preview, "light_001.fits").sha256.clone().unwrap();

    let offline = fixture.library.recheck_import(preview.id, preview.revision, CHECK).await;
    assert!(offline.is_err(), "a dropped source is not rechecked: {offline:?}");
    assert!(std::iter::from_fn(|| hashing.try_recv().ok()).next().is_none());

    if rewrite {
        rewrite_keeping_size_and_mtime(&unmounted.join("light_001.fits"));
    }
    fs::rename(&unmounted, &card).unwrap();
    let resumed =
        fixture.library.recheck_import(preview.id, preview.revision, CHECK).await.unwrap();

    let reread: Vec<_> = std::iter::from_fn(|| hashing.try_recv().ok()).collect();
    let count = u32::try_from(reread.len()).unwrap();
    assert_eq!(
        reread.iter().map(|progress| (progress.hashed, progress.total)).collect::<Vec<_>>(),
        (1..=count).map(|hashed| (hashed, count)).collect::<Vec<_>>(),
        "each file read after the remount is reported against the pass: {reread:?}"
    );
    let first = item(&resumed, "light_001.fits");
    assert_eq!(
        first.sha256.as_deref() == Some(old_first.as_str()),
        !rewrite,
        "the finished digest is kept exactly when the file is unchanged: {first:?}"
    );
    for relative in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        let held = item(&resumed, relative);
        assert_eq!(
            held.sha256.as_deref(),
            Some(digest(&card.join(relative)).as_str()),
            "{relative}: {held:?}"
        );
        assert!(held.block.is_none(), "{relative}: {held:?}");
    }
    reread
        .iter()
        .map(|progress| {
            progress.path.to_path_buf().unwrap().file_name().unwrap().to_string_lossy().into()
        })
        .collect()
}

/// Where a loss of the source falls against the preview (pass 1) and the
/// recheck after the remount (pass 2).
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Loss {
    /// The source never goes away: the control row.
    Never,
    /// After the 2nd file of pass 1 is hashed.
    MidPass,
    /// After the last file of pass 1 is hashed, before the pass ends.
    EndOfPass,
    /// Between the passes, seen by a recheck refused offline.
    AtRecheck,
    /// Between the passes, seen by reading the preview.
    SeenByView,
    /// Between the passes, seen by listing the saved sources.
    SeenBySourceList,
}

/// What happens to the files between the passes, while any loss lasts.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Unchanged,
    /// `light_001` rewritten with its size and mtime kept.
    RewriteKeepingStat,
    /// `light_001` and `light_002` grow by one FITS block.
    Grow,
}

/// Files hashed so far per source root, for the drop hooks below.
#[cfg(unix)]
static HASHED_PER_ROOT: Mutex<std::collections::BTreeMap<PathBuf, u32>> =
    Mutex::new(std::collections::BTreeMap::new());

#[cfg(unix)]
fn drop_share_at(root: &Path, at: u32) {
    let mut seen = HASHED_PER_ROOT.lock();
    let count = seen.entry(root.to_path_buf()).or_default();
    *count += 1;
    let hashed = *count;
    drop(seen);
    if hashed == at {
        fs::rename(root, root.with_file_name("card (unmounted)")).unwrap();
    }
}

#[cfg(unix)]
fn drop_share_at_second(root: &Path) {
    drop_share_at(root, 2);
}

#[cfg(unix)]
fn drop_share_at_third(root: &Path) {
    drop_share_at(root, 3);
}

#[cfg(unix)]
fn grow_by_a_block(path: &Path) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(&[0; 2880]).unwrap();
}

/// The progress events received so far.
#[cfg(unix)]
fn progress_of(
    hashing: &mut tokio::sync::broadcast::Receiver<ImportHashProgress>,
) -> Vec<ImportHashProgress> {
    std::iter::from_fn(|| hashing.try_recv().ok()).collect()
}

/// Every pass counts the files it hashes before the first one: `total` and
/// `total_bytes` hold, `hashed` runs 1..=total, and the bytes add up.
#[cfg(unix)]
fn assert_fixed_total(events: &[ImportHashProgress], total: u32, cell: &str) {
    let counts: Vec<_> = events.iter().map(|event| (event.hashed, event.total)).collect();
    let expected: Vec<_> = (1..=u32::try_from(events.len()).unwrap()).map(|k| (k, total)).collect();
    assert_eq!(counts, expected, "{cell}: {events:?}");
    if let Some(first) = events.first() {
        assert!(
            events.iter().all(|event| event.total_bytes == first.total_bytes),
            "{cell}: {events:?}"
        );
        assert!(events.windows(2).all(|pair| pair[0].hashed_bytes < pair[1].hashed_bytes));
        assert!(events.iter().all(|event| event.hashed_bytes <= event.total_bytes));
    }
}

#[cfg(unix)]
const MATRIX_FILES: [&str; 3] = ["light_001.fits", "light_002.fits", "light_003.fits"];

/// STO-IMP-FR-06, one cell of the loss x change matrix: any loss of the source
/// that `PlateVault` sees, at any point, holds every kept digest until a
/// Check again after the remount confirms or reads it again, and nothing kept
/// before the loss can be started on. That Check again reads exactly the files
/// that changed (their change time moved: a stat-keeping rewrite included,
/// loss or not) and those never finished; an unchanged finished file is not
/// rehashed (plan task 5, LIB-AC-20).
#[cfg(unix)]
async fn loss_cell(loss: Loss, change: Change) {
    let cell = format!("{loss:?} x {change:?}");
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let unmounted = card.with_file_name("card (unmounted)");
    let mut hashing = fixture.library.subscribe_import_hashing();
    let preview = first_pass(&fixture, loss, &mut hashing, &cell).await;
    let before: Vec<Option<String>> =
        MATRIX_FILES.iter().map(|name| item(&preview, name).sha256.clone()).collect();

    let between = matches!(loss, Loss::AtRecheck | Loss::SeenByView | Loss::SeenBySourceList);
    if between {
        fs::rename(&card, &unmounted).unwrap();
        see_loss(&fixture, &preview, loss, &cell).await;
    }
    let gone = loss != Loss::Never;
    change_files(if gone { &unmounted } else { &card }, change);
    if gone {
        fs::rename(&unmounted, &card).unwrap();
    }

    let current = fixture.library.import_operation(preview.id).await.unwrap();
    if gone {
        for (name, digest) in MATRIX_FILES.iter().zip(&before) {
            if digest.is_some() {
                let held = item(&current, name);
                assert_eq!(held.phase, ImportItemPhase::Blocked, "{cell} {name}: {held:?}");
            }
        }
    }
    if between {
        let stale =
            fixture.library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
        assert!(stale.is_err(), "{cell}: Start on the revision shown before the loss: {stale:?}");
    }
    let _ = progress_of(&mut hashing);
    let resumed =
        fixture.library.recheck_import(preview.id, current.revision, CHECK).await.unwrap();
    assert_second_pass(&progress_of(&mut hashing), &card, loss, change, &cell);
    assert_provenance(&resumed, &card, &cell);
}

/// Each digest is the file's bytes now: a stat-keeping rewrite moves the
/// change time, so it is read again whether or not a loss was seen.
#[cfg(unix)]
fn assert_provenance(resumed: &ImportOperation, card: &Path, cell: &str) {
    for name in MATRIX_FILES {
        let now = item(resumed, name);
        let bytes = support::digest(&card.join(name));
        assert_eq!(now.sha256.as_deref(), Some(bytes.as_str()), "{cell} {name}: {now:?}");
        assert!(now.block.is_none(), "{cell} {name}: {now:?}");
    }
}

/// The preview of three lights from a saved source, dropped where `loss`
/// says; its progress counts all three up front.
#[cfg(unix)]
async fn first_pass(
    fixture: &Fixture,
    loss: Loss,
    hashing: &mut tokio::sync::broadcast::Receiver<ImportHashProgress>,
    cell: &str,
) -> ImportOperation {
    let card = &fixture.card;
    for (name, start) in MATRIX_FILES.iter().zip([
        "2026-04-12T22:00:00",
        "2026-04-12T22:05:00",
        "2026-04-12T22:10:00",
    ]) {
        light(&card.join(name), Some("NGC7000"), "Ha", start);
    }
    let saved = fixture.library.save_import_source("Card".into(), native(card)).await.unwrap();
    let after_hash = match loss {
        Loss::MidPass => Some(drop_share_at_second as fn(&Path)),
        Loss::EndOfPass => Some(drop_share_at_third as fn(&Path)),
        _ => None,
    };
    let preview = fixture
        .library
        .preview_import(
            ImportSourceSpec::Saved { id: saved.id },
            ImportCheck { after_hash, ..CHECK },
        )
        .await
        .unwrap();
    let events = progress_of(hashing);
    assert_fixed_total(&events, 3, cell);
    assert_eq!(events.len(), if loss == Loss::MidPass { 2 } else { 3 }, "{cell}: {events:?}");
    preview
}

/// Observe the offline source between the passes the way `loss` names.
#[cfg(unix)]
async fn see_loss(fixture: &Fixture, preview: &ImportOperation, loss: Loss, cell: &str) {
    match loss {
        Loss::AtRecheck => {
            let refused = fixture.library.recheck_import(preview.id, preview.revision, CHECK).await;
            assert!(refused.is_err(), "{cell}: {refused:?}");
        }
        Loss::SeenByView => {
            let seen = fixture.library.import_operation(preview.id).await.unwrap();
            assert_ne!(seen.source_availability, Availability::Available, "{cell}");
        }
        _ => {
            let sources = fixture.library.import_sources().await.unwrap();
            assert_ne!(sources[0].availability, Availability::Available, "{cell}");
        }
    }
}

#[cfg(unix)]
fn change_files(root: &Path, change: Change) {
    match change {
        Change::Unchanged => {}
        Change::RewriteKeepingStat => rewrite_keeping_size_and_mtime(&root.join("light_001.fits")),
        Change::Grow => {
            grow_by_a_block(&root.join("light_001.fits"));
            grow_by_a_block(&root.join("light_002.fits"));
        }
    }
}

/// Check again after the remount reads the changed files and the one the
/// mid-pass drop cut off, and no other (R13, R14).
#[cfg(unix)]
fn assert_second_pass(
    events: &[ImportHashProgress],
    card: &Path,
    loss: Loss,
    change: Change,
    cell: &str,
) {
    let changed: &[&str] = match change {
        Change::Unchanged => &[],
        Change::RewriteKeepingStat => &["light_001.fits"],
        Change::Grow => &["light_001.fits", "light_002.fits"],
    };
    let cut_off: &[&str] = if loss == Loss::MidPass { &["light_003.fits"] } else { &[] };
    let expected: BTreeSet<NativePath> =
        changed.iter().chain(cut_off).map(|name| native(&card.join(name))).collect();
    assert_eq!(events.len(), expected.len(), "{cell}: {events:?}");
    assert_fixed_total(events, u32::try_from(expected.len()).unwrap(), cell);
    if let Some(last) = events.last() {
        assert_eq!(last.hashed_bytes, last.total_bytes, "{cell}: {events:?}");
    }
    let read: BTreeSet<NativePath> = events.iter().map(|event| event.path.clone()).collect();
    assert_eq!(read, expected, "{cell}: exactly the changed and cut-off files are read");
}

macro_rules! loss_matrix {
    ($($name:ident: $loss:ident x $change:ident,)*) => {$(
        #[cfg(unix)]
        #[tokio::test]
        async fn $name() {
            loss_cell(Loss::$loss, Change::$change).await;
        }
    )*};
}

loss_matrix! {
    loss_never_unchanged: Never x Unchanged,
    loss_never_rewrite_keeping_stat: Never x RewriteKeepingStat,
    loss_never_grow: Never x Grow,
    loss_mid_pass_unchanged: MidPass x Unchanged,
    loss_mid_pass_rewrite_keeping_stat: MidPass x RewriteKeepingStat,
    loss_mid_pass_grow: MidPass x Grow,
    loss_end_of_pass_unchanged: EndOfPass x Unchanged,
    loss_end_of_pass_rewrite_keeping_stat: EndOfPass x RewriteKeepingStat,
    loss_end_of_pass_grow: EndOfPass x Grow,
    loss_at_recheck_unchanged: AtRecheck x Unchanged,
    loss_at_recheck_rewrite_keeping_stat: AtRecheck x RewriteKeepingStat,
    loss_at_recheck_grow: AtRecheck x Grow,
    loss_seen_by_view_unchanged: SeenByView x Unchanged,
    loss_seen_by_view_rewrite_keeping_stat: SeenByView x RewriteKeepingStat,
    loss_seen_by_view_grow: SeenByView x Grow,
    loss_seen_by_source_list_unchanged: SeenBySourceList x Unchanged,
    loss_seen_by_source_list_rewrite_keeping_stat: SeenBySourceList x RewriteKeepingStat,
    loss_seen_by_source_list_grow: SeenBySourceList x Grow,
}

/// Review r1 of #2407 replayed: the share drops mid-hash, a kept file is
/// rewritten with its stats kept while it is gone, and the share returns.
#[cfg(unix)]
#[tokio::test]
async fn r1_probe_mid_hash_drop_then_rewrite_rereads() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let unmounted = card.with_file_name("card (unmounted)");
    for (name, start) in [
        ("light_001.fits", "2026-04-12T22:00:00"),
        ("light_002.fits", "2026-04-12T22:05:00"),
        ("light_003.fits", "2026-04-12T22:10:00"),
    ] {
        light(&card.join(name), Some("NGC7000"), "Ha", start);
    }
    let dropping = ImportCheck { after_hash: Some(drop_share_at_second), ..CHECK };
    let preview = fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(&card) }, dropping)
        .await
        .unwrap();
    rewrite_keeping_size_and_mtime(&unmounted.join("light_001.fits"));
    fs::rename(&unmounted, &card).unwrap();
    let current = fixture.library.import_operation(preview.id).await.unwrap();
    let resumed =
        fixture.library.recheck_import(preview.id, current.revision, CHECK).await.unwrap();
    for name in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        let now = item(&resumed, name);
        let bytes = support::digest(&card.join(name));
        assert_eq!(now.sha256.as_deref(), Some(bytes.as_str()), "{name}: {now:?}");
    }
}

/// Review r2 of #2407, finding 1, replayed: a completed preview, a recheck
/// refused offline, `light_001` rewritten with its stats kept, the remount.
#[cfg(unix)]
#[tokio::test]
async fn r2_probe_offline_recheck_then_rewrite_rereads() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let unmounted = card.with_file_name("card (unmounted)");
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let preview = fixture.preview().await;
    fs::rename(&card, &unmounted).unwrap();
    let offline = fixture.library.recheck_import(preview.id, preview.revision, CHECK).await;
    assert!(offline.is_err(), "{offline:?}");
    rewrite_keeping_size_and_mtime(&unmounted.join("light_001.fits"));
    fs::rename(&unmounted, &card).unwrap();
    let current = fixture.library.import_operation(preview.id).await.unwrap();
    let resumed =
        fixture.library.recheck_import(preview.id, current.revision, CHECK).await.unwrap();
    assert_eq!(
        item(&resumed, "light_001.fits").sha256.as_deref(),
        Some(support::digest(&card.join("light_001.fits")).as_str())
    );
}

/// Review r2 of #2407, finding 2, replayed: both files of a preview change
/// their mtime, and Check again counts both before it hashes either.
#[cfg(unix)]
#[tokio::test]
async fn r2_probe_recheck_counts_changed_files_up_front() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let files = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let preview = fixture.preview().await;
    for path in &files {
        let modified = fs::metadata(path).unwrap().modified().unwrap() + Duration::from_secs(5);
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
    }
    let mut hashing = fixture.library.subscribe_import_hashing();
    fixture.library.recheck_import(preview.id, preview.revision, CHECK).await.unwrap();
    let events = progress_of(&mut hashing);
    let counts: Vec<_> = events.iter().map(|event| (event.hashed, event.total)).collect();
    assert_eq!(counts, [(1, 2), (2, 2)], "{events:?}");
    assert_eq!(events[0].total_bytes, events[1].hashed_bytes, "{events:?}");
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
    assert_eq!(
        unknown.rig,
        Some(ImportRig { equipment_id: redcat.id, name: "RedCat".into(), version_id: None })
    );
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

    let epoch = library.catalog().import_record(rechecked.id).await.unwrap().items[0].read_epoch;
    let start = library
        .catalog()
        .start_import(
            rechecked.id,
            rechecked.revision,
            epoch.unwrap(),
            ImportMode::Move,
            &FramingMargins::default(),
            &[],
        )
        .await;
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

/// Ruling 3, under the r12 hold: a raw set the import's landed A frame is in
/// is held by the import while it runs, so confirming it on B from the
/// library during the transfer is a `Conflict` and changes nothing; the
/// import settles with its own answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_raw_set_confirmed_elsewhere_during_the_transfer_conflicts_and_the_import_settles() {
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
                    let refused = library.catalog().confirm_session_camera(&sessions, b.id).await;
                    assert!(
                        matches!(refused, Err(LibraryError::Conflict { .. })),
                        "{:?}",
                        refused.map(drop)
                    );
                });
            });
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert_ne!(reason_code(dark_1), Some(ReasonCode::CameraMismatch));
    assert!(dark_1.landed && destination.is_file(), "the frame is in the library");
    assert!(!raw_set_cameras(&library).await.contains(&b.id), "B was never confirmed");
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
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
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
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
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
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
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
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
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

// ── Start records the margins (LIB-FR-24, astro_plan-c3vln r4) ────────────────────

/// Save the Settings framing margins `margins`.
async fn save_margins(library: &Library, margins: FramingMargins) {
    let record = library.workflow_settings().await.unwrap();
    let settings = WorkflowSettings { framing: margins, ..record.settings };
    library.save_workflow_settings(record.revision, &settings).await.unwrap();
}

/// Light sessions in the catalog by size, and the flat state of each.
async fn catalog_flats(fixture: &Fixture) -> Vec<(usize, bool)> {
    let mut shape = Vec::new();
    for session in light_sessions(fixture).await {
        let status = fixture
            .library
            .catalog()
            .session_calibration(session.id, InventoryProbe::default())
            .await
            .unwrap();
        let declined = matches!(status.calibration.flat, PinState::Declined { .. });
        shape.push((session.asset_ids.len(), declined));
    }
    shape.sort_unstable();
    shape
}

/// The r4 review: a Settings default changed after Start neither merges the
/// sessions the import reviewed nor carries one session's No to the other,
/// and a change after settlement leaves the view as the catalog holds it.
#[tokio::test]
async fn frozen_plan_library_default_split_limits() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [3, 1]);
    let alone = preview.sessions[1].items[0];
    let chosen = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            alone,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();

    save_margins(library, FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() })
        .await;
    let view = library.import_operation(started.id).await.unwrap();
    assert_eq!(view.split_limits, limits(5.0, 5.0), "the limits Start recorded");
    assert_eq!(sizes(&view.sessions), [3, 1], "10′ after Start merges nothing");

    let trash = fixture.trash();
    let done = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(sizes(&done.sessions), [3, 1]);
    assert_eq!(
        catalog_flats(&fixture).await,
        [(1, true), (3, false)],
        "No flats on the one light only, in the sessions review showed"
    );

    save_margins(library, FramingMargins { split: limits(2.0, 3.0), ..FramingMargins::default() })
        .await;
    let settled = library.import_operation(started.id).await.unwrap();
    assert_eq!(settled.split_limits, limits(5.0, 5.0));
    assert_eq!(sizes(&settled.sessions), [3, 1], "the view keeps the catalog's sessions");
    let mut catalog: Vec<usize> =
        light_sessions(&fixture).await.iter().map(|session| session.asset_ids.len()).collect();
    catalog.sort_unstable();
    assert_eq!(catalog, [1, 3]);
}

/// Every framing margin Start recorded holds: overlap and panel range too,
/// and an import's own limits, whatever Settings say after Start.
#[tokio::test]
async fn frozen_plan_every_library_margin() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let wide = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    assert_eq!(sizes(&wide.sessions), [4]);
    let started = library.start_import(wide.id, wide.revision, ImportMode::Copy).await.unwrap();
    let shifted = FramingMargins {
        min_overlap_percent: 99.0,
        split: limits(1.0, 1.0),
        panel_overlap_percent: (1.0, 2.0),
    };
    save_margins(library, shifted).await;
    let view = library.import_operation(started.id).await.unwrap();
    assert_eq!((view.split_limits, view.split_overridden), (limits(10.0, 5.0), true));
    assert_eq!(sizes(&view.sessions), [4]);
    let split = library.preview_import_split(started.id, &limits(10.0, 5.0)).await.unwrap();
    assert_eq!(sizes(&split), [4], "the recorded overlap, not 99%");

    let trash = fixture.trash();
    let done = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(sizes(&done.sessions), [4]);
    let sessions = light_sessions(&fixture).await;
    let shape: Vec<usize> = sessions.iter().map(|session| session.asset_ids.len()).collect();
    assert_eq!(shape, [4], "the catalog holds what the view shows");
    let recorded = sessions[0].framing.as_ref().unwrap().split_limits;
    assert_eq!(recorded, limits(10.0, 5.0));
}

// ── Answers bind to the lights they were made for (astro_plan-c3vln r5) ──────

/// The flat answers of every import light, by item.
fn flat_answers(view: &ImportOperation) -> Vec<(u32, Option<ImportCalibrationChoice>)> {
    view.sessions
        .iter()
        .flat_map(|session| {
            let choice = kind_review(session, InputKind::Flat).choice;
            session.items.iter().map(move |seq| (*seq, choice))
        })
        .collect()
}

/// Move the Settings default to 10′ before Start: Start refuses the review
/// of four one-light sessions and the review shows the new split, with no
/// light carrying the answer made for one of them.
async fn widened_before_start(library: &Library, chosen: &ImportOperation) -> ImportOperation {
    save_margins(library, FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() })
        .await;
    let refused =
        library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap_err();
    let LibraryError::Conflict { current, .. } = refused else {
        panic!("Start refuses the stale review: {refused:?}")
    };
    let shown = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(shown.revision, current);
    assert_eq!(sizes(&shown.sessions), [4], "the review shows the new split");
    assert!(
        flat_answers(&shown).iter().all(|(_, choice)| choice.is_none()),
        "one light's No is not the four's"
    );
    assert!(shown.items.iter().all(|item| item.calibration_choice.is_empty()));
    shown
}

/// One row of the 4-light matrix: the Settings default splits the four
/// lights into four sessions; "No flats" on light `answered` only. With
/// `widen`, the default moves to 10′ before Start, so the reviewed sessions
/// no longer exist.
async fn bound_row(answered: usize, widen: bool) {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    save_margins(library, FramingMargins { split: limits(2.0, 3.0), ..FramingMargins::default() })
        .await;
    spread_night(&fixture.card, 14);
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [1, 1, 1, 1]);
    let light = preview.sessions[answered].items[0];
    let chosen = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            light,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let declined: Vec<u32> = flat_answers(&chosen)
        .into_iter()
        .filter(|(_, choice)| *choice == Some(ImportCalibrationChoice::No))
        .map(|(seq, _)| seq)
        .collect();
    assert_eq!(declined, [light], "row {answered}: the answer is the one light's");

    let (expected_catalog, reviewed) = if widen {
        (vec![(4, false)], widened_before_start(library, &chosen).await)
    } else {
        (vec![(1, false), (1, false), (1, false), (1, true)], chosen)
    };
    let started =
        library.start_import(reviewed.id, reviewed.revision, ImportMode::Copy).await.unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, expected_catalog, "row {answered}, widen {widen}");
    if !widen {
        for (seq, choice) in flat_answers(&done) {
            let expected = (seq == light).then_some(ImportCalibrationChoice::No);
            assert_eq!(choice, expected, "row {answered}: light {seq} keeps its own answer");
        }
    }
}

#[tokio::test]
async fn bound_answer_light_0() {
    Box::pin(bound_row(0, false)).await;
}

#[tokio::test]
async fn bound_answer_light_1() {
    Box::pin(bound_row(1, false)).await;
}

#[tokio::test]
async fn bound_answer_light_2() {
    Box::pin(bound_row(2, false)).await;
}

#[tokio::test]
async fn bound_answer_light_3() {
    Box::pin(bound_row(3, false)).await;
}

#[tokio::test]
async fn bound_answer_light_0_widened_before_start() {
    Box::pin(bound_row(0, true)).await;
}

#[tokio::test]
async fn bound_answer_light_3_widened_before_start() {
    Box::pin(bound_row(3, true)).await;
}

/// The r5 review, finding 1: reviewed at 5′ as [3,1] with No flats on the
/// one light, the default moved to 10′ before Start. Start refuses the stale
/// review; the review shows [4] with no answer, and no light declines flats.
#[tokio::test]
async fn a_default_changed_before_start_refuses_the_stale_review() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [3, 1]);
    let alone = preview.sessions[1].items[0];
    let chosen = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            alone,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    save_margins(library, FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() })
        .await;
    let stale = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(sizes(&stale.sessions), [4]);
    assert!(flat_answers(&stale).iter().all(|(_, choice)| choice.is_none()));
    let refused =
        library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { current, .. } if current > chosen.revision));
    let shown = library.import_operation(chosen.id).await.unwrap();
    let done = fixture.run(&shown, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(4, false)]);
}

/// The r5 review, finding 2: a Target saved after Start that the pointing
/// also matches leaves the started session on the Target it was filed
/// under, running and settled.
#[tokio::test]
async fn a_target_saved_after_start_keeps_the_filed_target() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let pelican = saved_target_at_the_pointing(library).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }
    let preview = fixture.preview().await;
    let filed = |view: &ImportOperation| view.sessions[0].target.as_ref().map(|target| target.id);
    assert_eq!(filed(&preview), Some(pelican.id));
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap();
    saved_target_north(library, "Zeta Near", 1.0).await;
    let running = library.import_operation(started.id).await.unwrap();
    assert_eq!(filed(&running), Some(pelican.id), "running: the filed Target");
    assert_eq!(running.sessions[0].recommended, None);
    assert!(running.items.iter().all(|item| item.target_id == Some(pelican.id)));
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(filed(&done), Some(pelican.id), "settled: the filed Target");
    assert!(done.items.iter().all(|item| item.target_id == Some(pelican.id)));
}

/// A Target saved before Start that changes what the session files under
/// refuses Start; the review shows the new Target state first.
#[tokio::test]
async fn a_target_saved_before_start_refuses_the_stale_review() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let pelican = saved_target_at_the_pointing(library).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }
    let preview = fixture.preview().await;
    assert_eq!(preview.sessions[0].target.as_ref().map(|target| target.id), Some(pelican.id));
    saved_target_north(library, "Zeta Near", 1.0).await;
    let refused =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap_err();
    let LibraryError::Conflict { current, .. } = refused else { panic!("{refused:?}") };
    let shown = library.import_operation(preview.id).await.unwrap();
    assert_eq!(shown.revision, current);
    assert_eq!(shown.sessions[0].target, None, "two matches: Unclassified");
    assert!(shown.items.iter().all(|item| item.target_id.is_none()));
    let done = fixture.run(&shown, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert!(done.items.iter().all(|item| item.target_id.is_none()));
}

/// Every review answer is the import's own input: after Start each edit is
/// refused, and the view and the catalog keep the sessions review showed.
#[tokio::test]
async fn frozen_plan_review_answers_after_start() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap();
    let (id, revision) = (started.id, started.revision);
    let seq = started.sessions[0].items[0];
    let seqs = started.sessions.iter().map(|session| session.items[0]).collect::<Vec<_>>();
    // A started job is frozen: every edit is a typed Conflict (r11).
    let refused = |result: Result<ImportOperation, LibraryError>, what: &str| {
        assert!(matches!(result, Err(LibraryError::Conflict { .. })), "{what}: {result:?}");
    };
    refused(library.set_import_type(id, revision, seq, Some(NamingFrameType::Flat)).await, "type");
    refused(library.set_import_excluded(id, revision, seq, true).await, "exclude");
    refused(library.choose_import_target(id, revision, seq, None).await, "target");
    let no = Some(ImportCalibrationChoice::No);
    refused(
        library.choose_import_calibration(id, revision, seq, InputKind::Flat, no, None).await,
        "calibration",
    );
    refused(library.choose_import_repin(id, revision, seq, Uuid::new_v4(), true).await, "repin");
    refused(library.choose_import_camera(id, revision, &[seq], Uuid::new_v4()).await, "camera");
    refused(
        library
            .choose_import_location(id, revision, LocationRole::Captures, fixture.captures_id)
            .await,
        "location",
    );
    refused(library.set_import_split_limits(id, revision, Some(limits(10.0, 5.0))).await, "limits");
    refused(library.merge_import_sessions(id, revision, &seqs).await, "merge");
    refused(library.resplit_import_session(id, revision, seq).await, "resplit");
    refused(library.recheck_import(id, revision, CHECK).await, "recheck");

    let view = library.import_operation(id).await.unwrap();
    assert_eq!((view.revision, sizes(&view.sessions)), (revision, vec![3, 1]));
    let trash = fixture.trash();
    let done = library.run_import(id, as_dyn(&trash)).await.unwrap();
    assert_eq!(sizes(&done.sessions), [3, 1]);
    let mut catalog: Vec<usize> =
        light_sessions(&fixture).await.iter().map(|session| session.asset_ids.len()).collect();
    catalog.sort_unstable();
    assert_eq!(catalog, [1, 3]);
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
async fn confirmed_redcat(fixture: &Fixture) -> Uuid {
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
    redcat.id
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

/// The user-actor writes the catalog's history holds for `session`'s flats.
async fn flat_writes(fixture: &Fixture, session: Uuid) -> i64 {
    use sqlx::Connection;
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query_scalar(
        "SELECT count(*) FROM session_calibration_history \
         WHERE session_id = ?1 AND kind = 'flat' AND actor = 'user'",
    )
    .bind(session.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap()
}

/// #2407 against #2404: one path applies a review answer (`answers.rs`), so
/// an Accept is written once, and a Retry of it and a second run write
/// nothing more; and a No whose session gained a light after Start (so it
/// is not the frozen session) never writes it and is recorded unapplied.
#[tokio::test]
async fn a_review_answer_applies_exactly_once_and_never_to_a_changed_frozen_session() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let accepted = library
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
    let done = fixture.run(&accepted, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let (session, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(&calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "{:?}",
        calibration.flat
    );
    assert_eq!(flat_writes(&fixture, session).await, 1, "the Accept is written once");
    let answers = library.catalog().import_record(done.id).await.unwrap().answers;
    assert_eq!(answers.len(), 1, "one answer: {answers:?}");
    library.retry_import_answer(done.id, answers[0].seq).await.unwrap();
    library.run_import(done.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(flat_writes(&fixture, session).await, 1, "Retry and a second run write nothing");

    // A No for a light session that is no longer the one Start froze.
    light(&fixture.card.join("ha_101.fits"), Some("NGC7000"), "Ha", "2026-04-20T22:00:00");
    let second = fixture.preview().await;
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(
            second.id,
            second.revision,
            item(&second, "ha_101.fits").seq,
            InputKind::Flat,
            no,
            None,
        )
        .await
        .unwrap();
    let started =
        library.start_import(answered.id, answered.revision, ImportMode::Copy).await.unwrap();
    let landing = fixture.destination(item(&started, "ha_101.fits"));
    light(&landing.with_file_name("late.fits"), Some("NGC7000"), "Ha", "2026-04-20T22:05:00");
    index_captures(&fixture).await;
    let ran = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    for listed in light_sessions(&fixture).await {
        let status =
            library.catalog().session_calibration(listed.id, InventoryProbe::default()).await;
        let flat = status.unwrap().calibration.flat;
        assert!(!matches!(flat, PinState::Declined { .. }), "no session is declined: {flat:?}");
    }
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, ran.id, "ha_101.fits").await, [kind]);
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

#[cfg(unix)]
static RECOVERY_STEPS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
#[cfg(unix)]
static RECOVERY_CRASH_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Record each step's name; stop (as a process that dies would) right after
/// step `RECOVERY_CRASH_AT`, counted from 1. 0 never stops.
#[cfg(unix)]
fn recovery_step(step: &str) {
    let taken = {
        let mut steps = RECOVERY_STEPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        steps.push(step.to_owned());
        steps.len()
    };
    assert_ne!(taken, RECOVERY_CRASH_AT.load(Ordering::Acquire), "crash after {step}");
}

#[cfg(unix)]
fn recorded_steps(crash_at: usize) -> ImportCheck {
    RECOVERY_STEPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    RECOVERY_CRASH_AT.store(crash_at, Ordering::Release);
    ImportCheck { after_step: Some(recovery_step), ..CHECK }
}

#[cfg(unix)]
fn steps_taken() -> Vec<String> {
    RECOVERY_STEPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// What the user sees of the accepted-flat import: its state (Interrupted
/// offers Retry), each item's phase, hold and indexing, and each session's
/// dark, flat and bias decision, with F1 named.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    state: ImportState,
    items: Vec<(String, ImportItemPhase, Option<ImportBlock>, bool, bool)>,
    sessions: Vec<[String; 3]>,
}

async fn seen(library: &Library, import: Uuid, f1: Uuid) -> Seen {
    let shown = library.import_operation(import).await.unwrap();
    let items = shown
        .items
        .iter()
        .map(|item| {
            (
                item.relative_path.to_path_buf().unwrap().display().to_string(),
                item.phase,
                item.block.clone(),
                item.landed,
                item.indexed,
            )
        })
        .collect();
    let pin = |state: &PinState| match state {
        PinState::Unresolved => "unresolved".to_owned(),
        PinState::Suggested { target, .. } => {
            format!("suggested {}", if target.input.id() == f1 { "F1" } else { "other" })
        }
        PinState::Pinned { target, origin } => {
            format!("pinned {origin:?} {}", if target.input.id() == f1 { "F1" } else { "other" })
        }
        PinState::Declined { origin } => format!("declined {origin:?}"),
    };
    let mut sessions = Vec::new();
    for summary in library.catalog().list_sessions(&SessionQuery::default()).await.unwrap() {
        let status = library
            .catalog()
            .session_calibration(summary.session.id, InventoryProbe::default())
            .await
            .unwrap();
        let calibration = status.calibration;
        sessions.push([pin(&calibration.dark), pin(&calibration.flat), pin(&calibration.bias)]);
    }
    sessions.sort();
    Seen { state: shown.state, items, sessions }
}

/// The accepted-flat Copy, stopped after the copy landed and before it was
/// indexed (after step `stop_at` of the run; 0 runs it to the end). Returns
/// the fixture, the import, F1 and the run's step names.
#[cfg(unix)]
async fn accepted_flat_copy(stop_at: usize) -> (Fixture, Uuid, Uuid, Vec<String>) {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let shown = suggested_flat(&preview.sessions[0]);
    let f1 = shown.input_id.expect("a library input");
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            preview.sessions[0].items[0],
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&shown),
        )
        .await
        .unwrap();
    let started = fixture
        .library
        .start_import(accepted.id, accepted.revision, ImportMode::Copy)
        .await
        .unwrap();
    let check = recorded_steps(stop_at);
    let library = Arc::clone(&fixture.library);
    let trash = as_dyn(&fixture.trash());
    let ran =
        tokio::spawn(async move { library.run_import_checked(started.id, trash, check).await })
            .await;
    match (stop_at, ran) {
        (0, Ok(Ok(ran))) => assert_eq!(ran.state, ImportState::Settled),
        (0, other) => panic!("the run without a stop: {other:?}"),
        (_, ran) => assert!(ran.is_err_and(|stopped| stopped.is_panic()), "stopped at {stop_at}"),
    }
    (fixture, started.id, f1, steps_taken())
}

// PR-justified: recovery cut off at any step must keep every user decision (ADR-0010 crash recovery); nightly is too late for a lost decision.
/// #2407 r9 review, and the class: recovery advances only from what is
/// recorded and never rewrites a user decision, so it is idempotent. The
/// accepted-flat Copy stops after its copy landed, before indexing. Then
/// recovery (the next `Library::open`) stops after each of its steps in
/// turn, and the catalog is opened twice more. Each arm must read, after
/// each open and after Retry, exactly as the arm whose recovery ran without
/// a stop; and after Retry, as the Copy that never stopped: Settled, F1
/// Pinned by the user (Confirmed).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recovery_stopped_at_any_step_keeps_every_user_decision() {
    // The Copy that never stops, and the step it indexes at.
    let (whole, import, f1, steps) = accepted_flat_copy(0).await;
    let never_stopped = seen(&whole.library, import, f1).await;
    assert_eq!(never_stopped.sessions[0][1], "pinned Confirmed F1", "{never_stopped:?}");
    let indexing = steps.iter().position(|step| step == "decisions").expect("indexing");
    assert!(indexing > 0, "steps: {steps:?}");

    // Control: recovery runs to the end, then two more opens.
    let (fixture, import, f1, _) = accepted_flat_copy(indexing).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let recovered = Library::open_checked(&catalog, recorded_steps(0)).await.unwrap();
    let recovery = steps_taken();
    let control = seen(&recovered, import, f1).await;
    assert_eq!(control.state, ImportState::Interrupted, "Retry is offered");
    assert_eq!(control.sessions, never_stopped.sessions, "the decision stands at once");
    for again in 0..2 {
        let reopened = Library::open(&catalog, None).await.unwrap();
        assert_eq!(seen(&reopened, import, f1).await, control, "open {again}: idempotent");
    }
    let retried = recovered.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(retried.state, ImportState::Settled);
    let control_retried = seen(&recovered, import, f1).await;
    assert_eq!(control_retried, never_stopped, "after Retry, as if it never stopped");
    assert!(recovery.len() >= 6, "recovery has its steps: {recovery:?}");
    eprintln!("run stopped after step {indexing} of {steps:?}; recovery steps {recovery:?}");

    // Each arm: recovery stops after step k.
    for k in 1..=recovery.len() {
        if !support::sampled(k, recovery.len()) {
            continue;
        }
        let (fixture, import, f1, _) = accepted_flat_copy(indexing).await;
        let catalog = fixture.temp.path().join("catalog.sqlite");
        let check = recorded_steps(k);
        let path = catalog.clone();
        let opened = tokio::spawn(async move { Library::open_checked(&path, check).await }).await;
        let step = &recovery[k - 1];
        assert!(opened.is_err_and(|stopped| stopped.is_panic()), "k {k} ({step}): stopped");
        let mut last = None;
        for again in 0..2 {
            let reopened = Library::open(&catalog, None).await.unwrap();
            assert_eq!(
                seen(&reopened, import, f1).await,
                control,
                "k {k} ({step}), open {again}: as the recovery that ran through"
            );
            last = Some(reopened);
        }
        let reopened = last.unwrap();
        let retried = reopened.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
        assert_eq!(retried.state, ImportState::Settled, "k {k} ({step})");
        assert_eq!(
            seen(&reopened, import, f1).await,
            never_stopped,
            "k {k} ({step}): after Retry, as if it never stopped"
        );
    }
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
    // The pin moved the session's calibration since the tick: Start refuses
    // the review, which shows the tick taken back.
    let stale = fixture.library.start_import(ticked.id, ticked.revision, ImportMode::Copy).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{:?}", stale.map(|v| v.revision));
    let current = fixture.library.import_operation(ticked.id).await.unwrap();
    assert!(
        current.items.iter().all(|item| item.repin_opt_ins.is_empty()),
        "the tick is taken back"
    );
    let done = fixture.run(&current, ImportMode::Copy, &trash).await;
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

/// STO-IMP-AC-11: a kind left for later never holds the import back, and its
/// session lands in "Needs calibration" with that kind, while a No beside it
/// is declined.
#[tokio::test]
async fn a_kind_left_for_later_lands_the_session_in_needs_calibration() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let later = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Later),
            None,
        )
        .await
        .unwrap();
    let chosen = fixture
        .library
        .choose_import_calibration(
            later.id,
            later.revision,
            seq,
            InputKind::Bias,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        kind_review(&chosen.sessions[0], InputKind::Flat).choice,
        Some(ImportCalibrationChoice::Later)
    );

    let trash = fixture.trash();
    let done = fixture.run(&chosen, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled, "import never waits on calibration");
    let (session_id, calibration) = session_flat(&fixture).await;
    assert_eq!(calibration.flat, PinState::Unresolved, "Later pins nothing");
    assert!(matches!(calibration.bias, PinState::Declined { .. }), "{:?}", calibration.bias);
    let queue =
        fixture.library.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
    let waiting = queue
        .iter()
        .find(|needs| needs.session_id == session_id)
        .unwrap_or_else(|| panic!("the session waits in Needs calibration: {queue:#?}"));
    assert!(
        waiting.needs.contains(&CalibrationNeed::Unsettled { kind: InputKind::Flat }),
        "the flat is what it waits for: {waiting:#?}"
    );
    assert!(
        !waiting.needs.contains(&CalibrationNeed::Unsettled { kind: InputKind::Bias }),
        "{waiting:#?}"
    );
}

/// Whether a session's kind is pinned or suggested, rather than not found.
fn offered(session: &ImportSession, kind: InputKind) -> bool {
    matches!(
        kind_review(session, kind).state,
        ImportKindState::Pinned { .. } | ImportKindState::Suggested { .. }
    )
}

/// STO-IMP-AC-11: the alias chosen for darks and bias of a shared model
/// drives what each new light session is offered. Two nights of lights sit on
/// a rig whose camera changed between them (A, then B), so a dark of A is
/// no match for the second night and a dark of B none for the first.
#[tokio::test]
async fn the_chosen_alias_decides_which_darks_and_bias_each_night_is_offered() {
    let fixture = Fixture::new().await;
    let rig_id = confirmed_redcat(&fixture).await;
    let (a, b) = two_cameras(&fixture.library).await;
    for (from, camera) in
        [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
    {
        let version = RigVersion {
            id: Uuid::new_v4(),
            rig_id,
            valid_from: from,
            optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
            rotator: RotatorPresence::Absent,
        };
        fixture.library.catalog().add_rig_version(&version).await.unwrap();
    }
    let card = &fixture.card;
    let full = |path: &str, kind: &str, exposure: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("EXPTIME", exposure),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
        ];
        if kind == "'LIGHT'" {
            keywords.extend([
                ("FILTER", "'Ha'"),
                ("OBJECT", "'NGC7000'"),
                ("TELESCOP", TELESCOPE),
                ("FOCALLEN", "250"),
                ("ROTATANG", "0.0"),
            ]);
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/first.fits", "LIGHT", "300", "2026-04-12T22:00:00");
    full("lights/second.fits", "LIGHT", "300", "2026-04-14T22:00:00");
    full("darks/dark_1.fits", "DARK", "300", "2026-04-13T12:00:00");
    full("bias/bias_1.fits", "BIAS", "0", "2026-04-13T12:05:00");

    let preview = fixture.preview().await;
    assert!(item(&preview, "lights/first.fits").rig.is_some(), "routing confirms RedCat");
    let calibration = seqs(&preview, &["darks/dark_1.fits", "bias/bias_1.fits"]);
    assert!(item(&preview, "darks/dark_1.fits").camera.is_some(), "the shared model asks");
    assert!(item(&preview, "bias/bias_1.fits").camera.is_some(), "bias asks too");

    let chosen = fixture
        .library
        .choose_import_camera(preview.id, preview.revision, &calibration, a.id)
        .await
        .unwrap();
    let (first, second) =
        (session_of(&chosen, "lights/first.fits"), session_of(&chosen, "lights/second.fits"));
    for kind in [InputKind::Dark, InputKind::Bias] {
        assert!(
            offered(first, kind),
            "A's {kind:?} suit the night A shot: {:?}",
            first.calibration
        );
        assert!(
            !offered(second, kind),
            "A's {kind:?} are another camera's for the night B shot: {:?}",
            second.calibration
        );
    }

    let chosen = fixture
        .library
        .choose_import_camera(chosen.id, chosen.revision, &calibration, b.id)
        .await
        .unwrap();
    let (first, second) =
        (session_of(&chosen, "lights/first.fits"), session_of(&chosen, "lights/second.fits"));
    for kind in [InputKind::Dark, InputKind::Bias] {
        assert!(!offered(first, kind), "B's {kind:?} are no match for the night A shot");
        assert!(offered(second, kind), "B's {kind:?} suit the night B shot");
    }
}

/// The two-night alias fixture: `RedCat` on camera A from 2026-01-01 and B
/// from 2026-04-13, a light on 04-12 and on 04-14, a dark and a bias of
/// their shared model. Returns the rig, A and B.
async fn alias_nights(fixture: &Fixture) -> (Uuid, Camera, Camera) {
    let rig_id = confirmed_redcat(fixture).await;
    let (a, b) = two_cameras(&fixture.library).await;
    for (from, camera) in
        [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
    {
        add_version(fixture, rig_id, from, camera).await;
    }
    let card = &fixture.card;
    let full = |path: &str, kind: &str, exposure: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("EXPTIME", exposure),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
        ];
        if kind == "'LIGHT'" {
            keywords.extend([
                ("FILTER", "'Ha'"),
                ("OBJECT", "'NGC7000'"),
                ("TELESCOP", TELESCOPE),
                ("FOCALLEN", "250"),
                ("ROTATANG", "0.0"),
            ]);
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/first.fits", "LIGHT", "300", "2026-04-12T22:00:00");
    full("lights/second.fits", "LIGHT", "300", "2026-04-14T22:00:00");
    full("darks/dark_1.fits", "DARK", "300", "2026-04-13T12:00:00");
    full("bias/bias_1.fits", "BIAS", "0", "2026-04-13T12:05:00");
    (rig_id, a, b)
}

async fn add_version(fixture: &Fixture, rig_id: Uuid, from: time::Date, camera: &Camera) {
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id,
        valid_from: from,
        optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    fixture.library.catalog().add_rig_version(&version).await.unwrap();
}

/// The r5 review, input inventory: a rig version added after Start for the
/// night B shot, on camera A, leaves B's dark and bias offered to that
/// night, running and settled: each light reads the version Start froze.
#[tokio::test]
async fn a_rig_version_added_after_start_keeps_the_frozen_version() {
    let fixture = Fixture::new().await;
    let (rig_id, a, b) = alias_nights(&fixture).await;
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let calibration = seqs(&preview, &["darks/dark_1.fits", "bias/bias_1.fits"]);
    let chosen = library
        .choose_import_camera(preview.id, preview.revision, &calibration, b.id)
        .await
        .unwrap();
    let frozen = item(&chosen, "lights/second.fits").rig.clone().unwrap().version_id;
    assert!(frozen.is_some(), "routing resolves the night's version");
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();
    add_version(&fixture, rig_id, time::macros::date!(2026 - 04 - 14), &a).await;

    let running = library.import_operation(started.id).await.unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    for (view, when) in [(&running, "running"), (&done, "settled")] {
        let second = session_of(view, "lights/second.fits");
        for kind in [InputKind::Dark, InputKind::Bias] {
            assert!(offered(second, kind), "{when}: B's {kind:?} still suit night B");
        }
        assert_eq!(item(view, "lights/second.fits").rig.clone().unwrap().version_id, frozen);
    }
}

/// A rig version added before Start that changes a light's version refuses
/// Start; the review shows the light on the new version first.
#[tokio::test]
async fn a_rig_version_added_before_start_refuses_the_stale_review() {
    let fixture = Fixture::new().await;
    let (rig_id, a, b) = alias_nights(&fixture).await;
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let calibration = seqs(&preview, &["darks/dark_1.fits", "bias/bias_1.fits"]);
    let chosen = library
        .choose_import_camera(preview.id, preview.revision, &calibration, b.id)
        .await
        .unwrap();
    let reviewed = item(&chosen, "lights/second.fits").rig.clone().unwrap().version_id;
    add_version(&fixture, rig_id, time::macros::date!(2026 - 04 - 14), &a).await;
    let refused =
        library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap_err();
    let LibraryError::Conflict { current, .. } = refused else { panic!("{refused:?}") };
    let shown = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(shown.revision, current);
    let now = item(&shown, "lights/second.fits").rig.clone().unwrap().version_id;
    assert_ne!(now, reviewed, "the review shows the new version");
    let second = session_of(&shown, "lights/second.fits");
    assert!(!offered(second, InputKind::Dark), "night B now reads camera A");
}

/// The import items of the raw set a session's kind is offered, if any.
fn offered_items(session: &ImportSession, kind: InputKind) -> Option<Vec<u32>> {
    match &kind_review(session, kind).state {
        ImportKindState::Pinned { input } | ImportKindState::Suggested { input, .. } => {
            Some(input.items.clone())
        }
        _ => None,
    }
}

/// STO-IMP-AC-11: two same-night darks of one model, answered for different
/// cameras, are two incoming sets. Each night's light is offered only the
/// dark of its own camera, by item id.
#[tokio::test]
async fn same_night_darks_on_different_cameras_are_offered_to_their_own_night() {
    let fixture = Fixture::new().await;
    let rig_id = confirmed_redcat(&fixture).await;
    let (a, b) = two_cameras(&fixture.library).await;
    for (from, camera) in
        [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
    {
        let version = RigVersion {
            id: Uuid::new_v4(),
            rig_id,
            valid_from: from,
            optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
            rotator: RotatorPresence::Absent,
        };
        fixture.library.catalog().add_rig_version(&version).await.unwrap();
    }
    let card = &fixture.card;
    let full = |path: &str, kind: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("EXPTIME", "300"),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
        ];
        if kind == "'LIGHT'" {
            keywords.extend([
                ("FILTER", "'Ha'"),
                ("OBJECT", "'NGC7000'"),
                ("TELESCOP", TELESCOPE),
                ("FOCALLEN", "250"),
                ("ROTATANG", "0.0"),
            ]);
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/first.fits", "LIGHT", "2026-04-12T22:00:00");
    full("lights/second.fits", "LIGHT", "2026-04-14T22:00:00");
    full("darks/dark_a.fits", "DARK", "2026-04-13T12:00:00");
    full("darks/dark_b.fits", "DARK", "2026-04-13T12:10:00");

    let preview = fixture.preview().await;
    let (dark_a, dark_b) =
        (item(&preview, "darks/dark_a.fits").seq, item(&preview, "darks/dark_b.fits").seq);
    let chosen = fixture
        .library
        .choose_import_camera(preview.id, preview.revision, &[dark_a], a.id)
        .await
        .unwrap();
    let chosen = fixture
        .library
        .choose_import_camera(chosen.id, chosen.revision, &[dark_b], b.id)
        .await
        .unwrap();
    let (first, second) =
        (session_of(&chosen, "lights/first.fits"), session_of(&chosen, "lights/second.fits"));
    assert_eq!(offered_items(first, InputKind::Dark), Some(vec![dark_a]), "night A: A's dark");
    assert_eq!(offered_items(second, InputKind::Dark), Some(vec![dark_b]), "night B: B's dark");
}

/// STO-IMP-FR-03: a flat from another folder joins the same import, and a No
/// answered for flats before it stays recorded.
#[tokio::test]
async fn flats_from_another_folder_join_the_same_import() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    assert_eq!(kind_review(&preview.sessions[0], InputKind::Flat).state, ImportKindState::NotFound);
    let seq = preview.sessions[0].items[0];
    let no_flats = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();

    let elsewhere = fixture.temp.path().join("flats-elsewhere");
    flat(&elsewhere.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let stale = fixture
        .library
        .add_import_folder(no_flats.id, preview.revision, native(&elsewhere), CHECK)
        .await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let inside = fixture
        .library
        .add_import_folder(no_flats.id, no_flats.revision, native(&fixture.card), CHECK)
        .await;
    assert!(matches!(inside, Err(LibraryError::InvalidInput(_))), "{inside:?}");
    let added = fixture
        .library
        .add_import_folder(no_flats.id, no_flats.revision, native(&elsewhere), CHECK)
        .await
        .unwrap();
    assert_eq!(added.id, preview.id, "the same import");
    assert!(added.revision > no_flats.revision);
    let flat_seq = item(&added, "flat_Ha_001.fits").seq;
    assert_eq!(item(&added, "flat_Ha_001.fits").phase, ImportItemPhase::Ready);
    match &kind_review(&added.sessions[0], InputKind::Flat).state {
        ImportKindState::Pinned { input } | ImportKindState::Suggested { input, .. } => {
            assert_eq!(input.items, [flat_seq], "the added flat is the matching input");
        }
        other => panic!("the added flat matches: {other:?}"),
    }
    assert_eq!(
        kind_review(&added.sessions[0], InputKind::Flat).choice,
        Some(ImportCalibrationChoice::No),
        "the No for flats is still recorded"
    );

    let rechecked = fixture.library.recheck_import(added.id, added.revision, CHECK).await.unwrap();
    assert_eq!(item(&rechecked, "flat_Ha_001.fits").phase, ImportItemPhase::Ready);
    assert_eq!(item(&rechecked, "flat_Ha_001.fits").block, None, "a recheck keeps it");

    let trash = fixture.trash();
    let done = fixture.run(&rechecked, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let landed = item(&done, "flat_Ha_001.fits");
    assert!(landed.landed && landed.indexed, "{landed:?}");
    assert!(fixture.destination(landed).is_file());
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "{:?}", calibration.flat);
}

/// STO-IMP-FR-06: a folder added to the import that goes offline after Start
/// interrupts the import with its items pending, like the source; they land
/// on Retry once it is back.
#[cfg(unix)]
#[tokio::test]
async fn an_added_folder_going_offline_interrupts_the_import_until_it_returns() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let elsewhere = fixture.temp.path().join("flats-elsewhere");
    flat(&elsewhere.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let added = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&elsewhere), CHECK)
        .await
        .unwrap();

    let started =
        fixture.library.start_import(added.id, added.revision, ImportMode::Copy).await.unwrap();
    let gone = fixture.temp.path().join("flats-unmounted");
    fs::rename(&elsewhere, &gone).unwrap();
    let trash = fixture.trash();
    let interrupted = fixture.library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted);
    let waiting = item(&interrupted, "flat_Ha_001.fits");
    assert_eq!(waiting.phase, ImportItemPhase::Pending, "{waiting:?}");

    fs::rename(&gone, &elsewhere).unwrap();
    let done = fixture.library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let landed = item(&done, "flat_Ha_001.fits");
    assert!(landed.landed && landed.indexed, "{landed:?}");
}

/// An alias of the source or of an added folder (a path through `..`) is
/// already part of the import, and is refused.
#[tokio::test]
async fn an_alias_of_an_included_folder_is_not_added_again() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let elsewhere = fixture.temp.path().join("flats-elsewhere");
    flat(&elsewhere.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let spare = fixture.temp.path().join("spare");
    fs::create_dir_all(&spare).unwrap();
    let alias = spare.join("..").join("share").join("card");
    let refused = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&alias), CHECK)
        .await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
    let added = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&elsewhere), CHECK)
        .await
        .unwrap();
    let again = spare.join("..").join("flats-elsewhere");
    let refused =
        fixture.library.add_import_folder(added.id, added.revision, native(&again), CHECK).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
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

/// Import masters shows what a master will do to the library's sessions
/// (LIB-AC-41, J23 S7d): the waiting session under Used for, and a session set
/// to No under the unticked Also use for, each with the generation a repin
/// checks.
#[tokio::test]
async fn a_picked_master_flat_lists_the_sessions_it_will_fill_and_the_one_set_to_no() {
    use platevault_core::calibration_import::MasterImportPick;

    let fixture = Fixture::new().await;
    let trash = fixture.trash();
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &trash).await;
    let (session_id, calibration) = session_flat(&fixture).await;

    let picked = fixture.temp.path().join("masters").join("MasterFlat_Ha.fits");
    frame(
        &picked,
        &[
            ("IMAGETYP", "'FLAT'"),
            ("STACKCNT", "20"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "2"),
            ("DATE-OBS", "'2026-04-12T21:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let pick = MasterImportPick { path: native(&picked), camera_id: None };
    let rows =
        fixture.library.calibration_import_masters_preview(vec![pick.clone()]).await.unwrap();
    let [row] = rows.as_slice() else { panic!("one row") };
    let listed: Vec<(Uuid, u64)> = row
        .receiving
        .used_for
        .iter()
        .chain(&row.receiving.suggested_for)
        .map(|receiver| (receiver.session_id, receiver.generation))
        .collect();
    assert_eq!(listed, [(session_id, calibration.generation)], "Used for: the waiting session");
    assert!(row.receiving.also_use_for.is_empty() && row.receiving.better_for.is_empty());

    fixture
        .library
        .catalog()
        .decline_calibration(&[(session_id, calibration.generation)], InputKind::Flat)
        .await
        .unwrap();
    let rows = fixture.library.calibration_import_masters_preview(vec![pick]).await.unwrap();
    let receiving = &rows[0].receiving;
    assert!(receiving.used_for.is_empty() && receiving.suggested_for.is_empty());
    assert_eq!(
        receiving.also_use_for.iter().map(|receiver| receiver.session_id).collect::<Vec<_>>(),
        [session_id],
        "Also use for these sessions"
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

/// A change the frozen-plan matrix makes, and when: before Start (in the
/// preview) or after it.
#[derive(Clone, Copy, Debug)]
enum Mutation {
    /// B's model edited so the dark's header names only A.
    CameraModel,
    /// B renamed.
    CameraAlias,
    /// A flat arrives in the added folder, which is selected again.
    Reselect { started: bool },
    /// A flat arrives in the added folder; its parent folder is added.
    ParentFolder { started: bool },
    /// The added folder goes offline, then comes back.
    OfflineOnline,
    /// A flat arrives in the added folder after Start.
    LateFlat,
}

/// The file names of the frames an import landed and indexed.
fn imported_names(done: &ImportOperation) -> BTreeSet<String> {
    done.items
        .iter()
        .filter(|item| item.landed && item.indexed)
        .filter_map(|item| {
            item.source_path.to_path_buf().ok()?.file_name()?.to_str().map(str::to_owned)
        })
        .collect()
}

/// STO-IMP-FR-03, STO-IMP-FR-06, LIB-AC-28: Start freezes the plan. Each
/// dark keeps the camera Start recorded, so the import view offers it to
/// that camera's night whatever the cameras read later, as the run indexes
/// it; the approved members are the only frames imported; each added folder
/// is held to the identity it was approved with. In the preview, selecting
/// an added folder again, or adding its parent, brings in a flat that
/// arrived in it since. Each row: the change, the frames imported, and the
/// state the first run leaves.
const FROZEN_PLAN: [(Mutation, &[&str], ImportState); 8] = {
    use Mutation::*;
    const BASE: &[&str] = &["dark_b.fits", "first.fits", "flat_Ha_001.fits", "second.fits"];
    const LATE: &[&str] =
        &["dark_b.fits", "first.fits", "flat_Ha_001.fits", "flat_Ha_002.fits", "second.fits"];
    [
        (CameraModel, BASE, ImportState::Settled),
        (CameraAlias, BASE, ImportState::Settled),
        (Reselect { started: false }, LATE, ImportState::Settled),
        (Reselect { started: true }, BASE, ImportState::Settled),
        (ParentFolder { started: false }, LATE, ImportState::Settled),
        (ParentFolder { started: true }, BASE, ImportState::Settled),
        (OfflineOnline, BASE, ImportState::Interrupted),
        (LateFlat, BASE, ImportState::Settled),
    ]
};

macro_rules! frozen_plan_rows {
    ($($name:ident: $row:expr,)*) => {$(
        #[tokio::test]
        async fn $name() {
            frozen_plan_row($row).await;
        }
    )*};
}

frozen_plan_rows! {
    frozen_plan_camera_model_edit: 0,
    frozen_plan_camera_alias_edit: 1,
    frozen_plan_reselect_before_start: 2,
    frozen_plan_reselect_after_start: 3,
    frozen_plan_parent_folder_before_start: 4,
    frozen_plan_parent_folder_after_start: 5,
    frozen_plan_added_folder_offline_then_online: 6,
    frozen_plan_late_flat_after_start: 7,
}

/// One row's import: a rig of camera A, then B from 2026-04-13; lights on
/// 04-12 (A) and 04-14 (B); a dark of 04-13 answered B; an added folder
/// `elsewhere/flats` holding one flat.
struct FrozenPlan {
    fixture: Fixture,
    b: Camera,
    dark_b: u32,
    parent: PathBuf,
    added: PathBuf,
    gone: PathBuf,
}

impl FrozenPlan {
    /// The preview, with the dark answered B and the flats folder added.
    async fn new() -> (Self, ImportOperation) {
        let fixture = Fixture::new().await;
        let library = &fixture.library;
        let rig_id = confirmed_redcat(&fixture).await;
        let (a, b) = two_cameras(library).await;
        for (from, camera) in
            [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
        {
            let version = RigVersion {
                id: Uuid::new_v4(),
                rig_id,
                valid_from: from,
                optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
                rotator: RotatorPresence::Absent,
            };
            library.catalog().add_rig_version(&version).await.unwrap();
        }
        let full = |path: &Path, kind: &str, start: &str| {
            let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
            let mut keywords = vec![
                ("IMAGETYP", kind.as_str()),
                ("EXPTIME", "300"),
                ("GAIN", "100"),
                ("DATE-OBS", start.as_str()),
                ("INSTRUME", CAMERA),
                ("XBINNING", "1"),
                ("YBINNING", "1"),
            ];
            if kind == "'LIGHT'" {
                keywords.extend([
                    ("FILTER", "'Ha'"),
                    ("OBJECT", "'NGC7000'"),
                    ("TELESCOP", TELESCOPE),
                    ("FOCALLEN", "250"),
                    ("ROTATANG", "0.0"),
                ]);
            }
            frame(path, &keywords);
        };
        full(&fixture.card.join("lights/first.fits"), "LIGHT", "2026-04-12T22:00:00");
        full(&fixture.card.join("lights/second.fits"), "LIGHT", "2026-04-14T22:00:00");
        full(&fixture.card.join("darks/dark_b.fits"), "DARK", "2026-04-13T12:00:00");
        let parent = fixture.temp.path().join("elsewhere");
        let added = parent.join("flats");
        flat(&added.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");

        let preview = fixture.preview().await;
        let dark_b = item(&preview, "darks/dark_b.fits").seq;
        let chosen = library
            .choose_import_camera(preview.id, preview.revision, &[dark_b], b.id)
            .await
            .unwrap();
        let shown = library
            .add_import_folder(chosen.id, chosen.revision, native(&added), CHECK)
            .await
            .unwrap();
        let gone = fixture.temp.path().join("unmounted");
        (Self { fixture, b, dark_b, parent, added, gone }, shown)
    }

    /// A flat arriving in the added folder.
    fn late_flat(&self) {
        flat(&self.added.join("flat_Ha_002.fits"), "Ha", "2026-04-12T21:10:00");
    }

    /// Apply a before-Start `mutation` to `shown`.
    async fn before_start(&self, mutation: Mutation, shown: ImportOperation) -> ImportOperation {
        let folder = match mutation {
            Mutation::Reselect { started: false } => &self.added,
            Mutation::ParentFolder { started: false } => &self.parent,
            _ => return shown,
        };
        self.late_flat();
        self.fixture
            .library
            .add_import_folder(shown.id, shown.revision, native(folder), CHECK)
            .await
            .unwrap()
    }

    /// Apply an after-Start `mutation` to `started`.
    async fn after_start(&self, mutation: Mutation, started: &ImportOperation) {
        let library = &self.fixture.library;
        let folder = match mutation {
            Mutation::CameraModel => {
                let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..self.b.clone() };
                library.catalog().save_cameras(&[edited]).await.unwrap();
                return;
            }
            Mutation::CameraAlias => {
                let renamed = Camera { alias: Some("2600 Renamed".into()), ..self.b.clone() };
                library.catalog().save_cameras(&[renamed]).await.unwrap();
                return;
            }
            Mutation::OfflineOnline => {
                fs::rename(&self.added, &self.gone).unwrap();
                return;
            }
            Mutation::LateFlat => {
                self.late_flat();
                return;
            }
            Mutation::Reselect { started: true } => &self.added,
            Mutation::ParentFolder { started: true } => &self.parent,
            Mutation::Reselect { started: false } | Mutation::ParentFolder { started: false } => {
                return;
            }
        };
        self.late_flat();
        let refused =
            library.add_import_folder(started.id, started.revision, native(folder), CHECK).await;
        assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{mutation:?}: {refused:?}");
    }
}

async fn frozen_plan_row(row: usize) {
    let (mutation, imported, first_run) = FROZEN_PLAN[row];
    let (plan, shown) = FrozenPlan::new().await;
    let (library, b, dark_b) = (&plan.fixture.library, &plan.b, plan.dark_b);
    let shown = plan.before_start(mutation, shown).await;
    let started = library.start_import(shown.id, shown.revision, ImportMode::Copy).await.unwrap();
    plan.after_start(mutation, &started).await;
    let view = library.import_operation(started.id).await.unwrap();
    let (first, second) =
        (session_of(&view, "lights/first.fits"), session_of(&view, "lights/second.fits"));
    assert_eq!(offered_items(first, InputKind::Dark), None, "{mutation:?}: night A");
    assert_eq!(
        offered_items(second, InputKind::Dark),
        Some(vec![dark_b]),
        "{mutation:?}: night B keeps B's dark"
    );
    assert_eq!(
        item(&view, "darks/dark_b.fits").camera.as_ref().and_then(|q| q.chosen),
        Some(b.id),
        "{mutation:?}: the camera Start recorded"
    );

    let trash = plan.fixture.trash();
    let ran = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(ran.state, first_run, "{mutation:?}");
    let done = if ran.state == ImportState::Interrupted {
        let waiting = item(&ran, "flat_Ha_001.fits");
        assert_eq!(waiting.phase, ImportItemPhase::Pending, "{mutation:?}: retryable");
        fs::rename(&plan.gone, &plan.added).unwrap();
        library.run_import(started.id, as_dyn(&trash)).await.unwrap()
    } else {
        ran
    };
    assert_eq!(done.state, ImportState::Settled, "{mutation:?}");
    let expected: BTreeSet<String> = imported.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(imported_names(&done), expected, "{mutation:?}: the frames imported");
    let sets = raw_set_sessions(library).await;
    assert!(
        sets.iter().any(|(_, camera)| *camera == Some(b.id)),
        "{mutation:?}: the dark's raw set reads B: {sets:?}"
    );
}

/// STO-IMP-FR-03: another folder now at an added folder's path is not the
/// folder the import approved, and selecting it again is refused.
#[tokio::test]
async fn a_replaced_added_folder_is_not_listed_again() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let added = fixture.temp.path().join("flats-elsewhere");
    flat(&added.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let shown = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&added), CHECK)
        .await
        .unwrap();
    fs::rename(&added, fixture.temp.path().join("flats-old")).unwrap();
    flat(&added.join("flat_Ha_002.fits"), "Ha", "2026-04-12T21:10:00");
    let refused =
        fixture.library.add_import_folder(shown.id, shown.revision, native(&added), CHECK).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
}

// ── Review answers against the reference model (astro_plan-c3vln r7) ───────────

/// The r6 review, finding 1: "No flats" on an M31 Ha light, which is then
/// replaced at its path by an M42 OIII light of another night. Recheck shows
/// the replacement unanswered, and the catalog records no decline.
#[tokio::test]
async fn a_light_replaced_at_its_path_is_asked_again() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let path = fixture.card.join("lights/one.fits");
    light(&path, Some("M31"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    assert_eq!(kind_review(&answered.sessions[0], InputKind::Flat).choice, no);
    let before = answered.items[0].sha256.clone();

    light(&path, Some("M42"), "OIII", "2026-04-14T22:00:00");
    let rechecked = library.recheck_import(answered.id, answered.revision, CHECK).await.unwrap();
    assert_ne!(rechecked.items[0].sha256, before, "another file at the path");
    assert_eq!(rechecked.sessions[0].items, [seq], "the same item");
    assert_eq!(kind_review(&rechecked.sessions[0], InputKind::Flat).choice, None);
    assert!(rechecked.items[0].calibration_choice.is_empty(), "the answer is taken back");

    let done = fixture.run(&rechecked, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(kind_review(&done.sessions[0], InputKind::Flat).choice, None);
    assert_eq!(catalog_flats(&fixture).await, [(1, false)], "no decline in the catalog");
}

/// The r7 review, finding 1: Accept on a suggested incoming flat, which is
/// then replaced at its path by another exposure of the same night. Recheck
/// takes the Accept back, and the catalog never confirms bytes the user did
/// not review.
#[tokio::test]
async fn an_accepted_incoming_flat_replaced_at_its_path_is_asked_again() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let flat_path = card.join("flats/ha_flat_001.fits");
    flat(&flat_path, "Ha", "2026-04-09T21:00:00");
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let input = suggested_flat(&preview.sessions[0]);
    assert_eq!(input.input_id, None, "the premise: the import's own flat is suggested");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&input),
        )
        .await
        .unwrap();
    assert_eq!(kind_review(&accepted.sessions[0], InputKind::Flat).choice, accept);

    frame(
        &flat_path,
        &[
            ("IMAGETYP", "'FLAT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "3"),
            ("DATE-OBS", "'2026-04-09T21:05:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let rechecked = fixture.library.recheck_import(accepted.id, accepted.revision, CHECK).await;
    let rechecked = rechecked.unwrap();
    assert_eq!(kind_review(&rechecked.sessions[0], InputKind::Flat).choice, None);
    assert!(
        rechecked.items.iter().all(|item| item.calibration_choice.is_empty()),
        "the Accept is taken back"
    );

    let done = fixture.run(&rechecked, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        !matches!(calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the replaced flat was never reviewed: {:?}",
        calibration.flat
    );
}

/// The r7 review, finding 3: a light left out, then replaced at its path.
/// The replacement is held, never imported unasked, until the user answers
/// for it.
#[tokio::test]
async fn a_light_left_out_and_replaced_is_held_until_answered() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let path = fixture.card.join("lights/one.fits");
    light(&path, Some("M31"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.items[0].seq;
    let left = library.set_import_excluded(preview.id, preview.revision, seq, true).await.unwrap();
    assert_eq!(left.items[0].phase, ImportItemPhase::Excluded);

    light(&path, Some("M42"), "OIII", "2026-04-14T22:00:00");
    let rechecked = library.recheck_import(left.id, left.revision, CHECK).await.unwrap();
    assert_eq!(rechecked.items[0].phase, ImportItemPhase::Blocked);
    assert_eq!(rechecked.items[0].block, Some(ImportBlock::ChangedSinceLeftOut));
    assert!(rechecked.sessions.is_empty(), "the replacement joins no session");

    let again = library.set_import_excluded(left.id, rechecked.revision, seq, true).await.unwrap();
    assert_eq!(again.items[0].phase, ImportItemPhase::Excluded, "left out as it is now");
    let taken = library.set_import_excluded(left.id, again.revision, seq, false).await.unwrap();
    assert_eq!(taken.items[0].phase, ImportItemPhase::Ready, "taken in as it is now");
}

/// Copy `path` to a new file beside it and rename the copy over it: the
/// same bytes on another file.
fn relink(path: &Path) {
    let copy = path.with_extension("relink");
    fs::copy(path, &copy).unwrap();
    fs::rename(&copy, path).unwrap();
}

/// The r8 review, finding 1: "No flats" answered from a read whose sessions
/// the Settings then put back as the last revision recorded them. The
/// answer was for the three lights the user saw, and reaches no fourth.
#[tokio::test]
async fn an_answer_from_a_read_reaches_only_the_lights_it_showed() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let wide = FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() };
    save_margins(library, wide).await;
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [4], "the premise: one four-light session");

    save_margins(library, FramingMargins::default()).await;
    let read = library.import_operation(preview.id).await.unwrap();
    let mut shown = sizes(&read.sessions);
    shown.sort_unstable();
    assert_eq!(shown, [1, 3], "the read shows the sessions of now");
    save_margins(library, wide).await;

    let three = read.sessions.iter().find(|session| session.items.len() == 3).unwrap();
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(
            read.id,
            read.revision,
            three.items[0],
            InputKind::Flat,
            no,
            None,
        )
        .await;
    let answered = answered.map(|view| view.revision);
    assert!(matches!(answered, Err(LibraryError::Conflict { .. })), "{answered:?}");

    let current = library.import_operation(preview.id).await.unwrap();
    assert_eq!(sizes(&current.sessions), [4]);
    let done = fixture.run(&current, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(4, false)], "no flats declined for four");
}

/// The r8 review, finding 2: a Target chosen from a review shown before
/// another matching Target was saved is refused; the review shows both.
#[tokio::test]
async fn a_target_chosen_from_a_review_before_another_target_was_saved_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let near = saved_target_north(library, "Zeta Near", 1.0).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    saved_target_north(library, "Alpha Far", 4.0).await;

    let chosen =
        library.choose_import_target(preview.id, preview.revision, seq, Some(near.id)).await;
    let chosen = chosen.map(|view| view.revision);
    assert!(matches!(chosen, Err(LibraryError::Conflict { .. })), "{chosen:?}");
    let current = library.import_operation(preview.id).await.unwrap();
    assert!(current.revision > preview.revision);
    assert!(current.items.iter().all(|item| item.target_choice.is_none()), "nothing recorded");
    let chosen = library.choose_import_target(current.id, current.revision, seq, Some(near.id));
    let chosen = chosen.await.unwrap();
    assert_eq!(chosen.sessions[0].target.as_ref().map(|target| target.id), Some(near.id));
}

/// The r8 review, finding 3: a light left out, then the same bytes renamed
/// over it from another file. The new file is held until answered.
#[cfg(unix)]
#[tokio::test]
async fn a_light_left_out_and_relinked_with_the_same_bytes_is_held() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let path = fixture.card.join("lights/one.fits");
    light(&path, Some("M31"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.items[0].seq;
    let left = library.set_import_excluded(preview.id, preview.revision, seq, true).await.unwrap();
    assert_eq!(left.items[0].phase, ImportItemPhase::Excluded);

    relink(&path);
    let rechecked = library.recheck_import(left.id, left.revision, CHECK).await.unwrap();
    assert_eq!(rechecked.items[0].sha256, left.items[0].sha256, "the premise: same bytes");
    assert_eq!(rechecked.items[0].phase, ImportItemPhase::Blocked);
    assert_eq!(rechecked.items[0].block, Some(ImportBlock::ChangedSinceLeftOut));
    let again = library.set_import_excluded(left.id, rechecked.revision, seq, true).await.unwrap();
    assert_eq!(again.items[0].phase, ImportItemPhase::Excluded, "left out as it is now");
}

/// The r9 probe: an "Also use for" tick from a review shown before the
/// library session it is offered to gained a light is refused; the tick
/// would reach a light the review never showed.
#[tokio::test]
async fn a_repin_tick_from_a_review_before_its_session_gained_a_light_conflicts() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let library = &fixture.library;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    let done = fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();

    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let set = &second.receiving[0];
    let offered: Vec<Uuid> = set.also_use_for.iter().map(|receiver| receiver.session_id).collect();
    assert_eq!(offered, [session_id], "the premise: the session is offered");

    let landed = fixture.destination(item(&done, "ha_001.fits"));
    light(&landed.with_file_name("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the premise: one session");
    assert_eq!((sessions[0].id, sessions[0].asset_ids.len()), (session_id, 2), "it gained one");

    let ticked = library
        .choose_import_repin(second.id, second.revision, set.items[0], session_id, true)
        .await
        .map(|view| view.revision);
    assert!(matches!(ticked, Err(LibraryError::Conflict { .. })), "{ticked:?}");
    let current = library.import_operation(second.id).await.unwrap();
    assert!(current.items.iter().all(|item| item.repin_opt_ins.is_empty()), "nothing recorded");
}

/// The r9 review's repro: Settings change between the preview's one read
/// of its inputs and its response (a catalog trigger switches 10′ to 5′ when
/// the preview row is inserted). The response shows what its revision
/// recorded, four lights, never the 3+1 of the new Settings; "No flats"
/// answered from it after 10′ is restored reaches the four it showed.
#[tokio::test]
async fn a_preview_response_shows_what_its_revision_recorded() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let wide = FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() };
    save_margins(library, FramingMargins::default()).await;
    let db = fixture.temp.path().join("catalog.sqlite");
    let mut conn =
        sqlx::SqliteConnection::connect(&format!("sqlite://{}", db.display())).await.unwrap();
    let narrow: String = sqlx::query_scalar("SELECT settings FROM workflow_settings")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    save_margins(library, wide).await;
    let quoted = narrow.replace('\'', "''");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER switch_margins AFTER INSERT ON import_operations BEGIN \
         UPDATE workflow_settings SET settings = '{quoted}'; END"
    )))
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [4], "the response is the revision's view");
    save_margins(library, wide).await;
    let no = Some(ImportCalibrationChoice::No);
    let seq = preview.sessions[0].items[0];
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let done = fixture.run(&answered, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(4, true)], "declined for the four it showed");
}

// ── r10: every decision is made against the preview the user saw ──────────────
//
// The matrix: each of the 7 decision kinds, made at the revision a preview
// returned with N lights in light 0's session, while the Settings now give M.
// N ≠ M conflicts and records nothing; at the revision read after it the
// answer is taken and reaches the M lights that read showed. N = M is taken
// at once. Copy settles either way, and the catalog holds only what was
// answered at a revision whose view matched.

#[derive(Clone, Copy, Debug)]
enum Kind {
    FrameType,
    LeaveOut,
    Merge,
    Camera,
    Target,
    Calibration,
    Repin,
}

const KINDS: [Kind; 7] = [
    Kind::FrameType,
    Kind::LeaveOut,
    Kind::Merge,
    Kind::Camera,
    Kind::Target,
    Kind::Calibration,
    Kind::Repin,
];

/// The two margins a kind is reviewed at: light 0's session has a different
/// number of lights at each (`spread_night`: 4 at 10′, 3 at 5′, 1 at 2′).
/// Merge needs two sessions at both, so it uses 5′ and 2′.
const fn kind_margins(kind: Kind) -> [SplitLimits; 2] {
    match kind {
        Kind::Merge => [limits(5.0, 5.0), limits(2.0, 3.0)],
        _ => [limits(10.0, 5.0), limits(5.0, 5.0)],
    }
}

/// Whether some item of `view` holds the decision of `kind`.
fn kind_held(view: &ImportOperation, kind: Kind) -> bool {
    view.items.iter().any(|item| match kind {
        Kind::FrameType => item.user_type.is_some(),
        Kind::LeaveOut => item.excluded,
        Kind::Merge => item.framing_label.is_some(),
        Kind::Camera => item.camera_choice.is_some(),
        Kind::Target => item.target_choice.is_some(),
        Kind::Calibration => !item.calibration_choice.is_empty(),
        Kind::Repin => !item.repin_opt_ins.is_empty(),
    })
}

/// Set up the frames `kind` needs beside the spread night: two cameras of
/// the lights' model and a dark (Camera), or a library session with flats
/// declined and an incoming flat offered to it (Repin). The library session
/// Repin ticks, if any.
async fn kind_fixture(fixture: &Fixture, kind: Kind) -> (Option<Uuid>, Option<(Camera, Camera)>) {
    let card = &fixture.card;
    match kind {
        Kind::Camera => {
            let cameras = two_cameras(&fixture.library).await;
            dark(&card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
            spread_night(card, 14);
            (None, Some(cameras))
        }
        Kind::Repin => {
            light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
            let first = fixture.preview().await;
            fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
            let (session_id, calibration) = session_flat(fixture).await;
            let declined = [(session_id, calibration.generation)];
            fixture
                .library
                .catalog()
                .decline_calibration(&declined, InputKind::Flat)
                .await
                .unwrap();
            flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
            spread_night(card, 14);
            (Some(session_id), None)
        }
        _ => {
            spread_night(card, 14);
            (None, None)
        }
    }
}

/// Make the decision of `kind` at `view`'s revision.
async fn kind_edit(
    library: &Library,
    view: &ImportOperation,
    card: &Path,
    kind: Kind,
    receiver: Option<Uuid>,
    cameras: Option<&(Camera, Camera)>,
) -> Result<ImportOperation, LibraryError> {
    let (id, revision) = (view.id, view.revision);
    let light0 = seq_of(view, card, 0);
    match kind {
        Kind::FrameType => {
            library.set_import_type(id, revision, light0, Some(NamingFrameType::Light)).await
        }
        Kind::LeaveOut => library.set_import_excluded(id, revision, light0, true).await,
        Kind::Merge => {
            let light2 = seq_of(view, card, 2);
            library.merge_import_sessions(id, revision, &[light0, light2]).await
        }
        Kind::Camera => {
            let asked: Vec<u32> = view
                .items
                .iter()
                .filter(|item| item.camera.is_some())
                .map(|item| item.seq)
                .collect();
            library.choose_import_camera(id, revision, &asked, cameras.unwrap().0.id).await
        }
        Kind::Target => library.choose_import_target(id, revision, light0, None).await,
        Kind::Calibration => {
            let no = Some(ImportCalibrationChoice::No);
            library.choose_import_calibration(id, revision, light0, InputKind::Flat, no, None).await
        }
        Kind::Repin => {
            let set = &view.receiving[0];
            library.choose_import_repin(id, revision, set.items[0], receiver.unwrap(), true).await
        }
    }
}

/// The light count of the session holding `seq`.
fn size_of(view: &ImportOperation, seq: u32) -> Option<usize> {
    view.sessions.iter().find(|session| session.items.contains(&seq)).map(|s| s.items.len())
}

/// The lights of each catalog session with flats declined.
async fn declined_flats(fixture: &Fixture) -> Vec<usize> {
    let shape = catalog_flats(fixture).await;
    shape.into_iter().filter(|(_, declined)| *declined).map(|(lights, _)| lights).collect()
}

/// An edit at `preview`'s revision, made while the view had moved: refused
/// with `Conflict`, recording nothing; the read after it shows another
/// session for light 0 at a new revision.
async fn refused_then_read(
    library: &Library,
    preview: &ImportOperation,
    edited: Result<ImportOperation, LibraryError>,
    kind: Kind,
    light0: u32,
    cell: &str,
) -> ImportOperation {
    let refused = edited.map(|view| view.revision);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{cell}: {refused:?}");
    let current = library.import_operation(preview.id).await.unwrap();
    assert!(current.revision > preview.revision, "{cell}: a new revision");
    assert!(!kind_held(&current, kind), "{cell}: nothing recorded");
    assert_ne!(size_of(&current, light0), size_of(preview, light0), "{cell}: N ≠ M");
    current
}

/// One cell of the matrix: `kind` answered at a preview shown with
/// `shown`'s margins while the Settings now give `now`'s.
async fn matrix_cell(kind: Kind, shown: usize, now: usize) {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    let (receiver, cameras) = kind_fixture(&fixture, kind).await;
    let margins = kind_margins(kind);
    let at = |index: usize| FramingMargins { split: margins[index], ..FramingMargins::default() };
    save_margins(library, at(shown)).await;
    let preview = fixture.preview().await;
    let light0 = seq_of(&preview, card, 0);
    save_margins(library, at(now)).await;
    let cell = format!("{kind:?} shown {:?} now {:?}", margins[shown], margins[now]);
    let edit = |view| kind_edit(library, view, card, kind, receiver, cameras.as_ref());

    let edited = edit(&preview).await;
    let answered = if shown == now {
        edited.unwrap_or_else(|error| panic!("{cell}: {error:?}"))
    } else {
        let current = refused_then_read(library, &preview, edited, kind, light0, &cell).await;
        edit(&current).await.unwrap_or_else(|error| panic!("{cell}: retry {error:?}"))
    };
    assert!(kind_held(&answered, kind), "{cell}: the answer is recorded");
    let reviewed = size_of(&answered, light0);
    let done = fixture.run(&answered, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled, "{cell}");
    if let Kind::Calibration = kind {
        // "No flats" reaches exactly the lights the answered view showed.
        assert_eq!(declined_flats(&fixture).await, [reviewed.unwrap()], "{cell}: as shown");
    }
}

// PR-justified: each decision kind must refuse a stale view (Conflict) and accept a current one, the contract of the review gate; nightly is too late for a stale decision applied.
/// The four cells of `kind`, one after another: the seven kind tests run
/// side by side, so at most seven matrix fixtures are open at once.
async fn matrix_kind(kind: Kind) {
    // Sampled lane: the view unchanged (taken at once) and moved (Conflict,
    // then taken at the read's revision). The other two cells are these at
    // the other margin; they run when PV_EXHAUSTIVE is set.
    let cells: &[(usize, usize)] =
        if support::exhaustive() { &[(0, 0), (0, 1), (1, 0), (1, 1)] } else { &[(0, 0), (0, 1)] };
    for &(shown, now) in cells {
        Box::pin(matrix_cell(kind, shown, now)).await;
    }
}

// One test per kind, so the harness runs the 28 cells side by side.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_frame_type() {
    matrix_kind(Kind::FrameType).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_leave_out() {
    matrix_kind(Kind::LeaveOut).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_merge() {
    matrix_kind(Kind::Merge).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_camera() {
    matrix_kind(Kind::Camera).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_target() {
    matrix_kind(Kind::Target).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_calibration() {
    matrix_kind(Kind::Calibration).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_repin() {
    matrix_kind(Kind::Repin).await;
}

/// The matrix kind of each decision kind the model has: a kind added to
/// the model fails to compile here until the matrix covers it.
const fn matrix_kind_of(kind: &ImportDecisionKind) -> Kind {
    match kind {
        ImportDecisionKind::FrameType => Kind::FrameType,
        ImportDecisionKind::LeaveOut => Kind::LeaveOut,
        ImportDecisionKind::Merge => Kind::Merge,
        ImportDecisionKind::Camera => Kind::Camera,
        ImportDecisionKind::Target => Kind::Target,
        ImportDecisionKind::Calibration { .. } => Kind::Calibration,
        ImportDecisionKind::Repin { .. } => Kind::Repin,
    }
}

// ── r11 matrix: each kind before Start, during the job, after it ends ──────────
//
// Fresh is the job's current revision, stale an earlier one. Before Start a
// fresh edit is taken and a stale one conflicts. Once started, the job is
// frozen: every edit conflicts, fresh or stale, and records nothing, during
// the job and after it ends (a later change needs a new preview).

fn refused(result: Result<ImportOperation, LibraryError>, cell: &str) {
    let result = result.map(|view| view.revision);
    assert!(matches!(result, Err(LibraryError::Conflict { .. })), "{cell}: {result:?}");
}

async fn phase_cells(kind: Kind) {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    let (receiver, cameras) = kind_fixture(&fixture, kind).await;
    let margins = FramingMargins { split: kind_margins(kind)[0], ..FramingMargins::default() };
    save_margins(library, margins).await;
    let edit = |view| kind_edit(library, view, card, kind, receiver, cameras.as_ref());
    let preview = fixture.preview().await;
    let answered =
        edit(&preview).await.unwrap_or_else(|error| panic!("{kind:?} before, fresh: {error:?}"));
    assert!(kind_held(&answered, kind), "{kind:?} before, fresh: recorded");
    refused(edit(&preview).await, &format!("{kind:?} before, stale"));

    let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
    let started = started.unwrap_or_else(|error| panic!("{kind:?} start: {error:?}"));
    let at = |revision| ImportOperation { revision, ..answered.clone() };
    let fresh = at(started.revision);
    refused(edit(&fresh).await, &format!("{kind:?} during, fresh"));
    refused(edit(&answered).await, &format!("{kind:?} during, stale"));
    let record = library.catalog().import_record(started.id).await.unwrap();
    assert_eq!(record.revision, started.revision, "{kind:?} during: nothing recorded");

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "{kind:?}");
    let fresh = at(done.revision);
    refused(edit(&fresh).await, &format!("{kind:?} after, fresh"));
    refused(edit(&answered).await, &format!("{kind:?} after, stale"));
    let record = library.catalog().import_record(done.id).await.unwrap();
    assert_eq!(record.revision, done.revision, "{kind:?} after: nothing recorded");
}

#[tokio::test]
async fn phases_frame_type() {
    Box::pin(phase_cells(Kind::FrameType)).await;
}

#[tokio::test]
async fn phases_leave_out() {
    Box::pin(phase_cells(Kind::LeaveOut)).await;
}

#[tokio::test]
async fn phases_merge() {
    Box::pin(phase_cells(Kind::Merge)).await;
}

#[tokio::test]
async fn phases_camera() {
    Box::pin(phase_cells(Kind::Camera)).await;
}

#[tokio::test]
async fn phases_target() {
    Box::pin(phase_cells(Kind::Target)).await;
}

#[tokio::test]
async fn phases_calibration() {
    Box::pin(phase_cells(Kind::Calibration)).await;
}

#[tokio::test]
async fn phases_repin() {
    Box::pin(phase_cells(Kind::Repin)).await;
}

#[test]
fn the_matrix_covers_every_decision_kind() {
    let covered = [
        ImportDecisionKind::FrameType,
        ImportDecisionKind::LeaveOut,
        ImportDecisionKind::Merge,
        ImportDecisionKind::Camera,
        ImportDecisionKind::Target,
        ImportDecisionKind::Calibration { input: InputKind::Flat },
        ImportDecisionKind::Repin { session_id: Uuid::nil() },
    ];
    let kinds: Vec<String> =
        covered.iter().map(|kind| format!("{:?}", matrix_kind_of(kind))).collect();
    let all: Vec<String> = KINDS.iter().map(|kind| format!("{kind:?}")).collect();
    assert_eq!(kinds, all);
}
//
// The model (slot-c3vln-r7.md) is written from the specs alone: a session
// answer binds to the session's lights as reviewed (each light and the
// revision of its content), a Target choice also to the saved Targets it was
// made with. An import revision (an answer, a Recheck, Start's Conflict)
// takes back every answer that no longer binds; a Settings or Target change
// outside the import is read at the next view and refused at Start. The
// sequences below run the code and the model side by side.

/// One review event of the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// "No flats" on the session holding light `i`.
    NoFlats(usize),
    /// Unclassified chosen for the session holding light `i`.
    Unclassified(usize),
    /// Light `i` replaced at its path by other bytes (another OBJECT), then
    /// Recheck.
    Replace(usize),
    /// The Settings margins: 2′/3° (`true`, four sessions) or 10′ (`false`,
    /// one).
    Margins(bool),
    /// A Target saved far from the pointing: it matches no light.
    SaveTarget,
    /// Light 3 deleted, then Recheck.
    Remove,
    /// A fifth light at light 0's framing, then Recheck.
    Add,
    /// Leave out light `i`.
    LeaveOut(usize),
    /// The Settings margins changed as `Margins`, with no read: the review
    /// still shows the last read (displayed, not persisted).
    MarginsUnread(bool),
    /// A Target saved far from the pointing, with no read: the saved-Target
    /// generation moves under the review.
    SaveTargetUnread,
    /// Light `i`'s bytes copied to a new file renamed over it (the same
    /// bytes on a new inode), then Recheck.
    Relink(usize),
}

const EDIT_STEPS: [Step; 16] = [
    Step::NoFlats(0),
    Step::NoFlats(3),
    Step::Unclassified(0),
    Step::Replace(0),
    Step::Replace(2),
    Step::Margins(true),
    Step::Margins(false),
    Step::SaveTarget,
    Step::Remove,
    Step::Add,
    Step::LeaveOut(2),
    Step::LeaveOut(3),
    Step::MarginsUnread(true),
    Step::MarginsUnread(false),
    Step::SaveTargetUnread,
    Step::Relink(2),
];

const OBJECTS: [&str; 5] = ["NGC7000", "M42", "M31", "M33", "M45"];

/// A session answer as the model records it.
#[derive(Clone, Debug, PartialEq)]
struct Answer {
    target: bool,
    /// The session's lights, each with its content revision.
    lights: Vec<(usize, u32)>,
    /// The saved-Target generation a Target choice was made at.
    generation: u32,
}

#[derive(Clone, Debug)]
struct Model {
    /// Each light's content revision; `None` while it is not in the source.
    /// Light 4 is the added one, at light 0's framing.
    revisions: [Option<u32>; 5],
    /// `None` is the 5′ default; `Some(true)` 2′/3°, `Some(false)` 10′.
    margins: Option<bool>,
    /// The margins of the import's last revision: the sessions its review
    /// showed.
    shown_margins: Option<bool>,
    /// The saved-Target generation the import's last revision showed.
    shown_generation: u32,
    /// Each light left out, with the content revision it was left out at:
    /// held out either way, never imported unasked.
    left_out: [Option<u32>; 5],
    generation: u32,
    answers: Vec<Answer>,
}

impl Model {
    const fn new() -> Self {
        Self {
            revisions: [Some(0), Some(0), Some(0), Some(0), None],
            margins: None,
            shown_margins: None,
            shown_generation: 0,
            left_out: [None; 5],
            generation: 0,
            answers: Vec::new(),
        }
    }

    /// The sessions the lights form: by framing, `spread_night` gives
    /// [0][1][2][3] at 2′/3°, [0 1 3][2] at 5′ and [0 1 2 3] at 10′. A light
    /// left out is in none.
    fn sessions(&self) -> Vec<Vec<usize>> {
        self.sessions_at(self.margins)
    }

    fn sessions_at(&self, margins: Option<bool>) -> Vec<Vec<usize>> {
        let groups: &[&[usize]] = match margins {
            Some(true) => &[&[0], &[1], &[2], &[3]],
            None => &[&[0, 1, 3], &[2]],
            Some(false) => &[&[0, 1, 2, 3]],
        };
        let framing = |light: usize| if light == 4 { 0 } else { light };
        groups
            .iter()
            .map(|group| {
                (0..5)
                    .filter(|light| {
                        self.revisions[*light].is_some()
                            && self.left_out[*light].is_none()
                            && group.contains(&framing(*light))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|session| !session.is_empty())
            .collect()
    }

    fn key(&self, session: &[usize]) -> Vec<(usize, u32)> {
        session.iter().map(|light| (*light, self.revisions[*light].unwrap())).collect()
    }

    fn session_of(&self, light: usize) -> Vec<usize> {
        self.sessions().into_iter().find(|session| session.contains(&light)).unwrap()
    }

    fn binds(&self, answer: &Answer) -> bool {
        self.sessions().iter().any(|session| self.key(session) == answer.lights)
            && (!answer.target || answer.generation == self.generation)
    }

    fn answered(&self, session: &[usize], target: bool) -> bool {
        let key = self.key(session);
        self.answers
            .iter()
            .any(|answer| answer.target == target && answer.lights == key && self.binds(answer))
    }

    /// An import revision: answers that no longer bind are taken back, and
    /// the review shows the sessions of now.
    fn revise(&mut self) {
        let answers = std::mem::take(&mut self.answers);
        self.answers = answers.into_iter().filter(|answer| self.binds(answer)).collect();
        self.shown_margins = self.margins;
        self.shown_generation = self.generation;
    }

    /// A read of the review: one that would show other subjects than the
    /// last revision records them first, as a revision.
    fn read(&mut self) {
        if self.view_moved() {
            self.revise();
        }
    }

    /// Whether a light's session is no longer the one the last revision
    /// showed: an edit against it is refused with Conflict, recording
    /// nothing, and the import is saved as it is now.
    fn view_moved(&self) -> bool {
        self.sessions_at(self.shown_margins) != self.sessions()
            || self.shown_generation != self.generation
    }

    fn answer(&mut self, light: usize, target: bool) {
        if self.view_moved() {
            self.revise();
            return;
        }
        // A light no longer in the source, or left out, is in no session:
        // nothing to answer.
        if self.revisions[light].is_none() || self.left_out[light].is_some() {
            return;
        }
        let lights = self.key(&self.session_of(light));
        self.answers.retain(|answer| !(answer.target == target && answer.lights == lights));
        self.answers.push(Answer { target, lights, generation: self.generation });
        self.revise();
    }

    fn leave_out(&mut self, light: usize) {
        if self.view_moved() {
            self.revise();
            return;
        }
        if let Some(revision) = self.revisions[light] {
            self.left_out[light] = Some(revision);
        }
        self.revise();
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::NoFlats(light) => self.answer(light, false),
            Step::Unclassified(light) => self.answer(light, true),
            // Other bytes, or the same bytes in another file: another
            // subject either way.
            Step::Replace(light) | Step::Relink(light) => {
                if let Some(revision) = &mut self.revisions[light] {
                    *revision += 1;
                }
                self.revise();
            }
            Step::Margins(narrow) => {
                self.margins = Some(narrow);
                self.read();
            }
            Step::SaveTarget => {
                self.generation += 1;
                self.read();
            }
            Step::MarginsUnread(narrow) => self.margins = Some(narrow),
            Step::SaveTargetUnread => self.generation += 1,
            Step::Remove => {
                self.revisions[3] = None;
                self.revise();
            }
            Step::Add => {
                self.revisions[4].get_or_insert(0);
                self.revise();
            }
            Step::LeaveOut(light) => self.leave_out(light),
        }
    }

    /// Start refuses while any answer the review holds no longer binds, or
    /// the review shows sessions that are no longer the lights'.
    fn start_conflicts(&self) -> bool {
        self.view_moved() || self.answers.iter().any(|answer| !self.binds(answer))
    }

    /// What the review shows: each session's lights, whether it holds "No
    /// flats", whether a Target was chosen.
    fn shown(&self) -> Vec<(Vec<usize>, bool, bool)> {
        let mut shown: Vec<_> = self
            .sessions()
            .into_iter()
            .map(|session| {
                let flats = self.answered(&session, false);
                let target = self.answered(&session, true);
                (session, flats, target)
            })
            .collect();
        shown.sort();
        shown
    }

    /// The catalog after the import: each session's size and whether its
    /// flats were declined.
    fn catalog(&self) -> Vec<(usize, bool)> {
        let mut catalog: Vec<_> = self
            .sessions()
            .into_iter()
            .map(|session| (session.len(), self.answered(&session, false)))
            .collect();
        catalog.sort_unstable();
        catalog
    }
}

fn spread_path(card: &Path, light: usize) -> PathBuf {
    card.join(format!("spread_14_{light}.fits"))
}

/// The review as the code shows it, in the model's terms.
fn code_shown(view: &ImportOperation) -> Vec<(Vec<usize>, bool, bool)> {
    let light_of = |seq: u32| {
        let item = view.items.iter().find(|item| item.seq == seq).unwrap();
        let name = item.relative_path.display();
        let index = name.trim_end_matches(".fits").rsplit('_').next().unwrap();
        index.parse::<usize>().unwrap()
    };
    let mut shown: Vec<_> = view
        .sessions
        .iter()
        .map(|session| {
            let mut lights: Vec<usize> = session.items.iter().map(|seq| light_of(*seq)).collect();
            lights.sort_unstable();
            let flats =
                kind_review(session, InputKind::Flat).choice == Some(ImportCalibrationChoice::No);
            (lights, flats, session.target_chosen)
        })
        .collect();
    shown.sort();
    shown
}

fn seq_of(view: &ImportOperation, card: &Path, light: usize) -> u32 {
    let path = native(&spread_path(card, light));
    view.items.iter().find(|item| item.source_path == path).unwrap().seq
}

async fn recheck(library: &Library, view: &ImportOperation) -> ImportOperation {
    library.recheck_import(view.id, view.revision, CHECK).await.unwrap()
}

/// Answer the session holding `light` in the code: "No flats", or
/// Unclassified with `target`. A light no longer in the source is in no
/// session, and the answer is refused; an answer against a review whose
/// sessions `moved` is refused with Conflict and records nothing.
async fn answer_step(
    library: &Library,
    view: &ImportOperation,
    card: &Path,
    light: usize,
    target: bool,
    absent: bool,
    moved: bool,
) -> ImportOperation {
    let seq = seq_of(view, card, light);
    let answered = if target {
        library.choose_import_target(view.id, view.revision, seq, None).await
    } else {
        let no = Some(ImportCalibrationChoice::No);
        library
            .choose_import_calibration(view.id, view.revision, seq, InputKind::Flat, no, None)
            .await
    };
    settled_edit(library, view, answered, light, absent, moved).await
}

/// The review after an edit: refused with Conflict exactly when the
/// review's sessions `moved`, with `InvalidInput` only for an `absent` light.
async fn settled_edit(
    library: &Library,
    view: &ImportOperation,
    edited: Result<ImportOperation, LibraryError>,
    light: usize,
    absent: bool,
    moved: bool,
) -> ImportOperation {
    match edited {
        Ok(answered) => {
            assert!(!moved, "light {light}: an edit against moved sessions was taken");
            answered
        }
        Err(LibraryError::Conflict { current, .. }) if moved => {
            let shown = library.import_operation(view.id).await.unwrap();
            assert_eq!(shown.revision, current);
            assert!(shown.revision > view.revision, "light {light}: a new revision");
            shown
        }
        Err(LibraryError::InvalidInput(_)) if absent => {
            library.import_operation(view.id).await.unwrap()
        }
        Err(error) => panic!("light {light}: {error:?}"),
    }
}

/// Apply `step` in the code, as `model` stands before it.
async fn code_step(
    library: &Library,
    view: &ImportOperation,
    card: &Path,
    model: &Model,
    step: Step,
) -> ImportOperation {
    match step {
        Step::NoFlats(light) | Step::Unclassified(light) => {
            let target = matches!(step, Step::Unclassified(_));
            // A light left out is in no session, as one no longer in the
            // source.
            let absent = model.revisions[light].is_none() || model.left_out[light].is_some();
            answer_step(library, view, card, light, target, absent, model.view_moved()).await
        }
        Step::LeaveOut(light) => {
            let seq = seq_of(view, card, light);
            let edited = library.set_import_excluded(view.id, view.revision, seq, true).await;
            settled_edit(library, view, edited, light, false, model.view_moved()).await
        }
        Step::Replace(light) => {
            let revision = model.revisions[light].map_or(0, |revision| revision + 1);
            let object = OBJECTS[usize::try_from(revision).unwrap()];
            let shot = if light == 0 { Pointed::at(0) } else { Pointed::at(2).offset(7.0) };
            shot.day(14).object(object).write(&spread_path(card, light));
            recheck(library, view).await
        }
        Step::Margins(narrow) => {
            let split = if narrow { limits(2.0, 3.0) } else { limits(10.0, 5.0) };
            save_margins(library, FramingMargins { split, ..FramingMargins::default() }).await;
            library.import_operation(view.id).await.unwrap()
        }
        Step::SaveTarget => {
            let name = format!("Far Away {}", model.generation);
            saved_target_north(library, &name, 36_000.0).await;
            library.import_operation(view.id).await.unwrap()
        }
        Step::Remove => {
            let _ = fs::remove_file(spread_path(card, 3));
            recheck(library, view).await
        }
        Step::Add => {
            Pointed::at(5).write(&spread_path(card, 4));
            recheck(library, view).await
        }
        Step::MarginsUnread(narrow) => {
            let split = if narrow { limits(2.0, 3.0) } else { limits(10.0, 5.0) };
            save_margins(library, FramingMargins { split, ..FramingMargins::default() }).await;
            view.clone()
        }
        Step::SaveTargetUnread => {
            let name = format!("Far Away {}", model.generation);
            saved_target_north(library, &name, 36_000.0).await;
            view.clone()
        }
        Step::Relink(light) => {
            relink(&spread_path(card, light));
            recheck(library, view).await
        }
    }
}

/// Start the import in the code; Start refuses exactly when the model holds
/// an answer that no longer binds, and then succeeds on the review it saved.
async fn start_step(
    library: &Library,
    view: &ImportOperation,
    model: &mut Model,
    steps: &[Step],
) -> ImportOperation {
    match library.start_import(view.id, view.revision, ImportMode::Copy).await {
        Ok(started) => {
            assert!(!model.start_conflicts(), "{steps:?}: Start took a stale review");
            started
        }
        Err(LibraryError::Conflict { current, .. }) => {
            assert!(model.start_conflicts(), "{steps:?}: Start refused a current review");
            model.revise();
            let shown = library.import_operation(view.id).await.unwrap();
            assert_eq!(shown.revision, current);
            assert_eq!(code_shown(&shown), model.shown(), "{steps:?}: after the Conflict");
            library.start_import(shown.id, shown.revision, ImportMode::Copy).await.unwrap()
        }
        Err(error) => panic!("{steps:?}: {error:?}"),
    }
}

/// Run `steps` on a 4-light import and on the model, comparing the review
/// after each step, Start, and the catalog after the run.
async fn check_sequence(steps: Vec<Step>) {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let mut model = Model::new();
    let mut view = fixture.preview().await;
    assert_eq!(code_shown(&view), model.shown(), "{steps:?}: preview");
    for (index, step) in steps.iter().enumerate() {
        view = code_step(library, &view, &fixture.card, &model, *step).await;
        model.apply(*step);
        // An unread step leaves the review as the last read showed it.
        if !matches!(step, Step::MarginsUnread(_) | Step::SaveTargetUnread) {
            assert_eq!(code_shown(&view), model.shown(), "{steps:?}: after step {index}");
        }
    }
    let started = start_step(library, &view, &mut model, &steps).await;
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "{steps:?}");
    assert_eq!(catalog_flats(&fixture).await, model.catalog(), "{steps:?}: catalog");
}

/// Every sequence of `depth` steps.
fn sequences(depth: u32) -> Vec<Vec<Step>> {
    (0..EDIT_STEPS.len().pow(depth))
        .map(|mut index| {
            (0..depth)
                .map(|_| {
                    let step = EDIT_STEPS[index % EDIT_STEPS.len()];
                    index /= EDIT_STEPS.len();
                    step
                })
                .collect()
        })
        .collect()
}

/// Every `stride`-th sequence of depth 3 and 4, from `offset`.
fn sampled(stride: usize, offset: usize) -> Vec<Vec<Step>> {
    sequences(3).into_iter().chain(sequences(4)).skip(offset).step_by(stride).collect()
}

async fn check_all(sequences: Vec<Vec<Step>>) -> usize {
    let count = sequences.len();
    let mut running = tokio::task::JoinSet::new();
    for steps in sequences {
        if running.len() >= 8 {
            running.join_next().await.unwrap().unwrap();
        }
        running.spawn(check_sequence(steps));
    }
    while let Some(done) = running.join_next().await {
        done.unwrap();
    }
    count
}

/// The review cases each r1-r6 finding turned on, and the r6 one exactly: a
/// light replaced at its path after "No flats" is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn model_named_sequences() {
    let named = vec![
        vec![Step::NoFlats(0), Step::Replace(0)],
        vec![Step::NoFlats(3), Step::Replace(0)],
        vec![Step::Margins(true), Step::NoFlats(0), Step::Replace(2)],
        vec![Step::NoFlats(0), Step::Margins(false)],
        vec![Step::Margins(true), Step::NoFlats(3), Step::Margins(false), Step::Margins(true)],
        vec![Step::Unclassified(0), Step::SaveTarget],
        vec![Step::NoFlats(0), Step::Add],
        vec![Step::NoFlats(3), Step::Remove],
        vec![Step::NoFlats(0), Step::Margins(false), Step::Replace(2)],
        // r7 finding 2: "No flats" from the 3-light review after Settings
        // widened it to 4 lights, before and after a read.
        vec![Step::MarginsUnread(false), Step::NoFlats(0)],
        vec![Step::Margins(false), Step::NoFlats(0)],
        // r7 finding 3: a light left out, then replaced at its path.
        vec![Step::LeaveOut(2), Step::Replace(2)],
        vec![Step::NoFlats(0), Step::LeaveOut(3), Step::Margins(false)],
        vec![Step::Margins(true), Step::NoFlats(3), Step::LeaveOut(2), Step::Replace(2)],
        // r8 finding 1: a read shows 2′ sessions, the Settings go back to
        // the 10′ the last revision recorded, and "No flats" answers the
        // read: it reaches none of the lights it did not show.
        vec![
            Step::Margins(false),
            Step::NoFlats(3),
            Step::Margins(true),
            Step::MarginsUnread(false),
            Step::NoFlats(0),
        ],
        // r8 finding 2: a Target choice from a review the saved Targets
        // moved under.
        vec![Step::SaveTargetUnread, Step::Unclassified(0)],
        vec![Step::Unclassified(0), Step::SaveTargetUnread],
        // r8 finding 3: the same bytes renamed over a light from another
        // file.
        vec![Step::LeaveOut(2), Step::Relink(2)],
        vec![Step::Margins(false), Step::NoFlats(0), Step::Relink(2)],
    ];
    check_all(named).await;
}

// PR-justified: the import model must agree with the catalog on a fixed sample of depth 3 and 4 sequences; nightly is too late for a diverging transition.
/// A fixed sample of the depth-3 and depth-4 sequences.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn model_sampled_sequences() {
    // 30 of the 69,632 sequences of depth 3 and 4 under PV_EXHAUSTIVE, 8 otherwise.
    let (stride, count) = if support::exhaustive() { (2399, 30) } else { (8999, 8) };
    assert_eq!(check_all(sampled(stride, 11)).await, count);
}

/// Every depth-3 sequence and every 21st of depth 4. Long: `cargo test --
/// --ignored model_every_sequence`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "long: about 5,800 sequences"]
async fn model_every_sequence() {
    let mut all = sequences(3);
    all.extend(sequences(4).into_iter().step_by(21));
    check_all(all).await;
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
    let (_a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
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
    let (a, b, calibration, _) = Box::pin(imported_master_on_a(&fixture)).await;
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

// ── r11: Start freezes the job ───────────────────────────────────────────────────────
//
// The r10 review's repros: a light indexed into the session after Start, and
// before the worker ran, is a light the review never showed. A frozen
// decision reaches only the session with exactly the reviewed members; the
// other session is left as it is and the decision is recorded unapplied.

/// The decisions execution recorded as not applied on the item at `relative`.
async fn unapplied(fixture: &Fixture, id: Uuid, relative: &str) -> Vec<ImportDecisionKind> {
    let record = fixture.library.catalog().import_record(id).await.unwrap();
    let path = rel(relative);
    let found = record.items.iter().find(|record| record.item.relative_path == path).unwrap();
    found.unapplied.clone()
}

/// Index a light of the same session next to where `relative` of `started`
/// lands, before the import's worker runs.
async fn light_joins_after_start(fixture: &Fixture, started: &ImportOperation, relative: &str) {
    let landing = fixture.destination(item(started, relative));
    light(&landing.with_file_name("late.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    index_captures(fixture).await;
    assert_eq!(light_sessions(fixture).await.len(), 1, "the premise: the late light is indexed");
}

#[tokio::test]
async fn a_no_flats_never_reaches_a_light_indexed_after_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started =
        library.start_import(answered.id, answered.revision, ImportMode::Copy).await.unwrap();
    light_joins_after_start(&fixture, &started, "ha_001.fits").await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(2, false)], "the two-light session is untouched");
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

#[tokio::test]
async fn a_target_never_reaches_a_light_indexed_after_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let target = saved_target_north(library, "Zeta Near", 1.0).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let chosen = library
        .choose_import_target(preview.id, preview.revision, seq, Some(target.id))
        .await
        .unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();
    light_joins_after_start(&fixture, &started, "ha_001.fits").await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let confirmed = confirmed_targets(&fixture).await;
    assert!(confirmed.iter().all(|(_, id)| *id != Some(target.id)), "{confirmed:?}");
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [ImportDecisionKind::Target]);
}

/// A library session with flats declined, and a preview of a flat that
/// offers it, ticked: the import started and the session held by it.
async fn repin_started(fixture: &Fixture) -> (Uuid, ImportOperation, ImportOperation) {
    let library = &fixture.library;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    let done = fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(fixture).await;
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked =
        library.choose_import_repin(second.id, second.revision, lead, session_id, true).await;
    let ticked = ticked.unwrap();
    let started = library.start_import(ticked.id, ticked.revision, ImportMode::Move).await.unwrap();
    (session_id, done, started)
}

#[tokio::test]
async fn a_repin_never_reaches_a_receiver_that_gained_a_light_after_start() {
    let fixture = Fixture::new().await;
    let (session_id, first, started) = Box::pin(repin_started(&fixture)).await;
    let landed = fixture.destination(item(&first, "ha_001.fits"));
    light(&landed.with_file_name("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    assert_eq!((sessions[0].id, sessions[0].asset_ids.len()), (session_id, 2), "it gained one");

    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "{:?}", calibration.flat);
    let kind = ImportDecisionKind::Repin { session_id };
    assert_eq!(unapplied(&fixture, done.id, "flat_Ha_001.fits").await, [kind]);
}

#[tokio::test]
async fn a_repin_reaches_its_frozen_receiver() {
    let fixture = Fixture::new().await;
    let (_, _, started) = Box::pin(repin_started(&fixture)).await;
    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Pinned { .. }), "{:?}", calibration.flat);
    assert_eq!(unapplied(&fixture, done.id, "flat_Ha_001.fits").await, []);
}

#[tokio::test]
async fn a_library_write_on_a_session_a_started_job_holds_conflicts_until_it_ends() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let (_, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    for kind in [InputKind::Flat, InputKind::Dark] {
        let refused = library.catalog().decline_calibration(&at, kind).await.map(drop);
        assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    }
    let (_, unchanged) = session_flat(&fixture).await;
    assert_eq!(unchanged.generation, calibration.generation, "nothing changed");

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, after) = session_flat(&fixture).await;
    let declined = library
        .catalog()
        .decline_calibration(&[(session_id, after.generation)], InputKind::Dark)
        .await;
    assert!(declined.is_ok(), "writes work again once the job ended: {declined:?}");
}

#[tokio::test]
async fn a_stale_repin_is_a_conflict() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let seen = fixture.preview().await;
    let lead = seen.receiving[0].items[0];
    // Another editor leaves the flat out after this one saw its offer.
    library.set_import_excluded(seen.id, seen.revision, lead, true).await.unwrap();
    let ticked = library.choose_import_repin(seen.id, seen.revision, lead, session_id, true).await;
    let ticked = ticked.map(|view| view.revision);
    assert!(matches!(ticked, Err(LibraryError::Conflict { .. })), "{ticked:?}");
}

// The r11 red team's findings, each failing on d6d45969c.

/// Hide or Move to Trash of an input a held session is pinned to is the
/// user's write: Conflict while the job runs, the pin kept.
#[tokio::test]
async fn releasing_an_input_of_a_session_a_started_job_holds_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    dark(&fixture.captures.join("darks/D1_001.fits"), "2026-04-12T23:00:00");
    index_captures(&fixture).await;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let input = match calibration.dark.clone() {
        PinState::Suggested { target, .. } => {
            library
                .catalog()
                .confirm_calibration(
                    session_id,
                    InputKind::Dark,
                    calibration.generation,
                    InventoryProbe::default(),
                )
                .await
                .unwrap();
            target.input
        }
        PinState::Pinned { target, .. } => target.input,
        other => panic!("premise: the dark is suggested or pinned: {other:?}"),
    };
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.dark, PinState::Pinned { .. }), "premise: dark pinned");
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked =
        library.choose_import_repin(second.id, second.revision, lead, session_id, true).await;
    let ticked = ticked.unwrap();
    library.start_import(ticked.id, ticked.revision, ImportMode::Move).await.unwrap();

    let released = library.catalog().release_calibration_input(&input).await;
    assert!(matches!(released, Err(LibraryError::Conflict { .. })), "{released:?}");
    let (_, after) = session_flat(&fixture).await;
    assert!(matches!(after.dark, PinState::Pinned { .. }), "the pin stays: {:?}", after.dark);
}

/// An Accept whose suggestion moved after Start is not applied, and the
/// job records it so.
#[tokio::test]
async fn an_accept_execution_could_not_apply_is_recorded_unapplied() {
    let fixture = Fixture::new().await;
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
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(input),
        )
        .await
        .unwrap();
    let started = fixture
        .library
        .start_import(accepted.id, accepted.revision, ImportMode::Copy)
        .await
        .unwrap();
    // Better flats reach the library after Start.
    flat(&fixture.captures.join("flats/F2_001.fits"), "Ha", "2026-04-10T21:00:00");
    index_captures(&fixture).await;
    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Suggested { .. }), "{:?}", calibration.flat);
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

/// An edit of a started job is Conflict before any of its arguments is
/// checked.
#[tokio::test]
async fn an_edit_of_a_started_job_is_a_conflict_before_its_arguments() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap();
    let accept = Some(ImportCalibrationChoice::Accept);
    let edit = library
        .choose_import_calibration(started.id, preview.revision, seq, InputKind::Flat, accept, None)
        .await
        .map(|view| view.revision);
    assert!(matches!(edit, Err(LibraryError::Conflict { .. })), "calibration: {edit:?}");
    let camera = library
        .choose_import_camera(started.id, preview.revision, &[], Uuid::nil())
        .await
        .map(|view| view.revision);
    assert!(matches!(camera, Err(LibraryError::Conflict { .. })), "camera: {camera:?}");
    let limits = Some(limits(-1.0, 0.0));
    let split = library
        .set_import_split_limits(started.id, started.revision, limits)
        .await
        .map(|view| view.revision);
    assert!(matches!(split, Err(LibraryError::Conflict { .. })), "split: {split:?}");
}

// The r11 red team's second pass: each failed on b24ad8089.

/// A review session of two lights whose second copy is gone at indexing:
/// the library session holds one light, not the two the review showed, so
/// the No flats must not reach it and is recorded unapplied.
#[tokio::test]
async fn a_decision_never_reaches_a_subset_of_the_reviewed_lights() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&fixture.card.join("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let preview = fixture.preview().await;
    assert_eq!(preview.sessions.len(), 1, "premise: one review session of two lights");
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started =
        library.start_import(answered.id, answered.revision, ImportMode::Move).await.unwrap();
    let gone = fixture.destination(item(&started, "ha_002.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    trash.after_move = Some(Box::new(move |_| {
        let _ = fs::remove_file(&gone);
    }));
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert!(!item(&done, "ha_002.fits").indexed, "premise: the second copy is not indexed");
    assert_eq!(catalog_flats(&fixture).await, [(1, false)], "the one-light session is untouched");
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

/// A metadata correction of a light in a session a started job holds is the
/// user's write: it regroups the session (its successors start their
/// calibration afresh), so it must be Conflict while the job runs.
#[tokio::test]
async fn a_correction_of_a_held_sessions_light_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, _started) = Box::pin(repin_started(&fixture)).await;
    let (_, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    let refused = library.catalog().decline_calibration(&at, InputKind::Dark).await.map(drop);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "premise: held {refused:?}");
    let detail = library.catalog().session(session_id).await.unwrap();
    let asset = &detail.assets[0];
    let expected = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    let correction = CorrectionInput {
        asset_id: asset.id,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    };
    let preview = library.preview_correction(std::slice::from_ref(&expected), &[correction]).await;
    let confirmed = match preview {
        Ok(preview) => library.confirm_correction(preview.id, &[expected]).await.map(drop),
        Err(error) => Err(error),
    };
    let sessions = light_sessions(&fixture).await;
    let ids: Vec<Uuid> = sessions.iter().map(|session| session.id).collect();
    assert!(
        matches!(confirmed, Err(LibraryError::Conflict { .. })),
        "a held session was regrouped while the job runs: {confirmed:?} sessions={ids:?} held={session_id}"
    );
}

/// Adding a rig version is the user's write: a held session confirmed to
/// the rig records the version, and the camera's "Don't use darks" must not
/// write No darks on it while the job runs.
#[tokio::test]
async fn a_rig_version_never_declines_darks_of_a_held_session() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let redcat = library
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
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = &sessions[0].session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    library.catalog().confirm_equipment(&[expected], redcat.id).await.unwrap();
    let (session_id, calibration) = session_flat(&fixture).await;
    assert!(!matches!(calibration.dark, PinState::Declined { .. }), "premise: darks waiting");
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked = library
        .choose_import_repin(second.id, second.revision, lead, session_id, true)
        .await
        .unwrap();
    library.start_import(ticked.id, ticked.revision, ImportMode::Move).await.unwrap();
    let (_, held) = session_flat(&fixture).await;

    let mut no_darks = camera("ZWO ASI2600MM Pro", Some("main"));
    no_darks.no_darks = true;
    let saved = library.catalog().save_cameras(&[no_darks]).await.unwrap();
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id: redcat.id,
        valid_from: time::macros::date!(2026 - 01 - 01),
        optics: OpticsSignature::new(Some(saved[0].id), None, Some(250.0), None).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    let added = library.catalog().add_rig_version(&version).await.map(drop);
    let (_, after) = session_flat(&fixture).await;
    assert_eq!(
        (after.generation, &after.dark),
        (held.generation, &held.dark),
        "a held session's darks changed while the job runs: add_rig_version={added:?}"
    );
}

// ── r12: holds in storage ──────────────────────────────────────────────────────────
//
// The r11 review's five repros, then each write its audit lists, refused by
// the hold triggers while a job holds the session.

async fn raw_catalog(fixture: &Fixture) -> sqlx::SqliteConnection {
    use sqlx::Connection;
    let db = fixture.temp.path().join("catalog.sqlite");
    sqlx::SqliteConnection::connect(&format!("sqlite://{}", db.display())).await.unwrap()
}

async fn expected_session(fixture: &Fixture, session_id: Uuid) -> ExpectedSession {
    let sessions = light_sessions(fixture).await;
    let session = sessions.iter().find(|session| session.id == session_id).unwrap();
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

/// Repro 1: a second same-session flat indexed at the destination after
/// Start joins the raw set; the repin pins only the files the review showed.
#[tokio::test]
async fn a_repin_never_pins_a_raw_set_holding_a_flat_the_review_never_showed() {
    let fixture = Fixture::new().await;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let landing = fixture.destination(item(&started, "flat_Ha_001.fits"));
    flat(&landing.with_file_name("flat_Ha_002.fits"), "Ha", "2026-04-12T21:00:05");
    scan_support::scan_to_end(&fixture.library, fixture.calibration_id.unwrap()).await;

    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "{:?}", calibration.flat);
    let kind = ImportDecisionKind::Repin { session_id };
    assert_eq!(unapplied(&fixture, done.id, "flat_Ha_001.fits").await, [kind]);
}

/// Repro 2: a second job for a receiver another started job holds is a
/// Conflict at Start; only one holder per receiver.
#[tokio::test]
async fn a_second_job_for_a_held_receiver_conflicts_at_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, first) = Box::pin(repin_started(&fixture)).await;
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked = library
        .choose_import_repin(second.id, second.revision, lead, session_id, true)
        .await
        .unwrap();
    let started = library.start_import(ticked.id, ticked.revision, ImportMode::Copy).await;
    let started = started.map(|view| view.state);
    assert!(matches!(started, Err(LibraryError::Conflict { .. })), "{started:?}");
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "nothing changed");
    let done = library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
}

/// Repro 3: camera confirmation on a held session is refused and advances
/// nothing.
#[tokio::test]
async fn a_camera_confirmation_on_a_held_session_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, _started) = Box::pin(repin_started(&fixture)).await;
    let saved =
        library.catalog().save_cameras(&[camera("ZWO ASI2600MM Pro", Some("main"))]).await.unwrap();
    let expected = expected_session(&fixture, session_id).await;
    let confirmed = library
        .catalog()
        .confirm_session_camera(std::slice::from_ref(&expected), saved[0].id)
        .await;
    let confirmed = confirmed.map(drop);
    assert!(matches!(confirmed, Err(LibraryError::Conflict { .. })), "{confirmed:?}");
    let after = expected_session(&fixture, session_id).await;
    assert_eq!(after.decision_revision, expected.decision_revision, "nothing advanced");
}

/// Repro 4: the hold is visible in the transaction that makes the import's
/// session visible, before indexing records its asset: a user decision on
/// it then is a Conflict.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_held_from_the_scan_that_makes_it_visible() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let started = library.start_import(preview.id, preview.revision, ImportMode::Move).await;
    let started = started.unwrap();
    let refused = Arc::new(Mutex::new(None));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, captures, refused) =
            (Arc::clone(&library), fixture.captures_id, Arc::clone(&refused));
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    scan_support::scan_to_end(&library, captures).await;
                    let sessions =
                        library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
                    let session = &sessions[0].session;
                    let status = library
                        .catalog()
                        .session_calibration(session.id, InventoryProbe::default())
                        .await
                        .unwrap();
                    let at = [(session.id, status.calibration.generation)];
                    let declined = library.catalog().decline_calibration(&at, InputKind::Flat);
                    *refused.lock() = Some(declined.await.map(drop));
                });
            });
        }));
    }
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let refused = refused.lock().take().expect("the hook ran");
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    let (session_id, calibration) = session_flat(&fixture).await;
    assert!(!matches!(calibration.flat, PinState::Declined { .. }), "nothing changed");
    let at = [(session_id, calibration.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Flat).await;
    assert!(declined.is_ok(), "released once the job settled: {declined:?}");
}

/// Repro 5: a crash after the indexed checkpoint, before No flats was
/// applied. Reopening turns the ownerless Running job Interrupted, still
/// holding its session; Retry replays the pending No on the indexed item.
#[tokio::test]
async fn a_crash_after_the_indexed_checkpoint_recovers_and_retry_replays_the_decision() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let done = fixture.run(&answered, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let (session_id, applied) = session_flat(&fixture).await;
    assert!(matches!(applied.flat, PinState::Declined { .. }), "premise: applied once");

    // The state a crash right after the checkpoint leaves: indexed, the No
    // not applied nor settled, the job Running and holding its session.
    let mut conn = raw_catalog(&fixture).await;
    let id = done.id.to_string();
    let session = session_id.to_string();
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = 'unresolved', input_session_id = NULL, \
         input_master_id = NULL, input_revision = NULL, pin = '{\"state\":\"unresolved\"}' \
         WHERE session_id = ?1 AND kind = 'flat'",
    )
    .bind(&session)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("UPDATE import_items SET detail = json_set(detail, '$.decided', json('false')) WHERE op_id = ?1")
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    // The answer log has no outcome for the No yet (#2407): the open below
    // recreates the append-only trigger.
    sqlx::query("DROP TRIGGER import_answer_outcomes_never_removed")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM import_answer_outcomes WHERE answer_seq IN \
         (SELECT seq FROM import_answers WHERE op_id = ?1)",
    )
    .bind(&id)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("UPDATE import_operations SET state = 'running', settled_at = NULL WHERE id = ?1")
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_holds (session_id, op_id) VALUES (?1, ?2)")
        .bind(&session)
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let db = fixture.temp.path().join("catalog.sqlite");
    persistence_library::Catalog::open(&db).await.unwrap().close().await.unwrap();
    let reopened = library.import_operation(done.id).await.unwrap();
    assert_eq!(reopened.state, ImportState::Interrupted, "no owner is alive: Retry is offered");
    let (_, crashed) = session_flat(&fixture).await;
    assert!(matches!(crashed.flat, PinState::Unresolved), "premise: {:?}", crashed.flat);
    let at = [(session_id, crashed.generation)];
    let refused = library.catalog().decline_calibration(&at, InputKind::Dark).await.map(drop);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "still held: {refused:?}");

    let retried = library.run_import(done.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(retried.state, ImportState::Settled);
    let (_, replayed) = session_flat(&fixture).await;
    assert!(matches!(replayed.flat, PinState::Declined { .. }), "{:?}", replayed.flat);
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, []);
    let at = [(session_id, replayed.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Dark).await;
    assert!(declined.is_ok(), "released once settled: {declined:?}");
}

/// The audit: every table holding a decision a frozen job applies refuses a
/// write on a held session (insert, update, delete) from any transaction
/// but the holding job's worker's; that one passes. Calibration defaults,
/// suggestions, withdrawal and reconciliation write `session_calibration_kinds`;
/// Target and rig confirmation, association suggestions, assessment and
/// invalidation write `associations`; camera confirmation `session_cameras`;
/// rig versions `session_rig_versions`.
#[tokio::test]
async fn every_decision_table_refuses_a_write_on_a_held_session() {
    let fixture = Fixture::new().await;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let session = session_id.to_string();
    let mut conn = raw_catalog(&fixture).await;
    let writes = [
        "UPDATE session_calibration_kinds SET decided_at = decided_at WHERE session_id = ?1",
        "DELETE FROM session_calibration_kinds WHERE session_id = ?1",
        "INSERT INTO session_calibration_kinds (session_id, kind, state, pin, decided_at) \
         VALUES (?1, 'flat', 'unresolved', '{\"state\":\"unresolved\"}', 'x')",
        "INSERT INTO associations (session_id, kind, state, evidence, provenance, \
         observation_basis, decision_revision, updated_at) \
         VALUES (?1, 'target', 'suggested', '[]', '{}', '{}', 1, 'x')",
        "INSERT INTO associations (session_id, kind, state, evidence, provenance, \
         observation_basis, decision_revision, updated_at) \
         VALUES (?1, 'equipment', 'suggested', '[]', '{}', '{}', 1, 'x')",
        "INSERT INTO session_cameras (session_id, camera_id, basis, recorded_at) \
         VALUES (?1, 'c', 'confirmed', 'x')",
        "INSERT INTO session_rig_versions (session_id, rig_version_id, recorded_at) \
         VALUES (?1, 'v', 'x')",
    ];
    for write in writes {
        let refused = sqlx::query(write).bind(&session).execute(&mut conn).await;
        let message = refused.map(drop).map_err(|error| error.to_string());
        assert!(
            message.as_ref().is_err_and(|text| text.contains(SESSION_HELD)),
            "{write}: {message:?}"
        );
    }
    // The holding job's worker passes the hold (and rolls back here).
    let mut txn = sqlx::Connection::begin(&mut conn).await.unwrap();
    sqlx::query("INSERT INTO session_hold_owner (id, op_id) VALUES (1, ?1)")
        .bind(started.id.to_string())
        .execute(&mut *txn)
        .await
        .unwrap();
    let owned = sqlx::query(writes[0]).bind(&session).execute(&mut *txn).await;
    assert!(owned.is_ok(), "{owned:?}");
    txn.rollback().await.unwrap();
    // Another job's worker does not.
    let mut txn = sqlx::Connection::begin(&mut conn).await.unwrap();
    sqlx::query("INSERT INTO session_hold_owner (id, op_id) VALUES (1, ?1)")
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *txn)
        .await
        .unwrap();
    let other = sqlx::query(writes[0]).bind(&session).execute(&mut *txn).await;
    assert!(other.is_err(), "another job's worker is refused");
    txn.rollback().await.unwrap();
}

/// The audit through the library's own writes: Target and rig confirmation
/// are Conflict on a held session, and matching leaves it pending until the
/// job settles.
#[tokio::test]
async fn associations_and_matching_obey_the_hold() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let target = saved_target_north(library, "Zeta Near", 1.0).await;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let expected = expected_session(&fixture, session_id).await;
    let associated =
        library.catalog().associate_target(std::slice::from_ref(&expected), target.id).await;
    let associated = associated.map(drop);
    assert!(matches!(associated, Err(LibraryError::Conflict { .. })), "{associated:?}");

    let mut conn = raw_catalog(&fixture).await;
    sqlx::query("UPDATE session_calibration SET matching_pending = 1 WHERE session_id = ?1")
        .bind(session_id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    library.match_pending_calibration().await.unwrap();
    assert_eq!(matching_pending(&mut conn, session_id).await, 1, "a held session is not matched");
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    library.match_pending_calibration().await.unwrap();
    assert_eq!(matching_pending(&mut conn, session_id).await, 0, "matched once released");
}

async fn matching_pending(conn: &mut sqlx::SqliteConnection, session_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT matching_pending FROM session_calibration WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_one(conn)
        .await
        .unwrap()
}

// ── redteam r12 ──────────────────────────────────────────────────────────────

/// A Library scan of a location holding a session an import holds: the
/// post-scan Target assessment writes `associations` for the held session
/// outside any owner, the trigger aborts, and `scan_location` returns before
/// `match_calibration_after_commit`: an unrelated new session in that
/// location is never matched.
#[tokio::test]
async fn redteam_a_scan_beside_a_held_session_still_matches_new_sessions() {
    let fixture = Fixture::new().await;
    let (held, _, _started) = Box::pin(repin_started(&fixture)).await;
    light(&fixture.captures.join("other_001.fits"), Some("M31"), "L", "2026-05-20T22:00:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    let other = sessions.iter().find(|s| s.id != held).expect("the new session").id;
    let mut conn = raw_catalog(&fixture).await;
    assert_eq!(matching_pending(&mut conn, other).await, 0, "the unheld session is matched");
}

/// Control: the same scan once the job settled matches the new session.
#[tokio::test]
async fn redteam_control_a_scan_without_a_hold_matches_new_sessions() {
    let fixture = Fixture::new().await;
    let (held, _, started) = Box::pin(repin_started(&fixture)).await;
    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    light(&fixture.captures.join("other_001.fits"), Some("M31"), "L", "2026-05-20T22:00:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    let other = sessions.iter().find(|s| s.id != held).expect("the new session").id;
    let mut conn = raw_catalog(&fixture).await;
    assert_eq!(matching_pending(&mut conn, other).await, 0, "the unheld session is matched");
}

/// An Interrupted job whose source never returns holds its receiver for
/// good: it can't be dismissed, and nothing else releases the hold.
#[tokio::test]
async fn redteam_an_interrupted_job_whose_source_is_gone_can_release_its_holds() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let _gone = replace_folder(&fixture.card);
    let interrupted = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted, "premise");
    let again = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(again.state, ImportState::Interrupted, "premise: Retry can't finish it");
    let dismissed = library.import_dismiss(started.id).await;
    assert!(dismissed.is_err(), "Dismiss still refuses an interrupted import");
    let blocked = {
        let (_, calibration) = session_flat(&fixture).await;
        let at = [(session_id, calibration.generation)];
        library.catalog().decline_calibration(&at, InputKind::Dark).await
    };
    assert!(blocked.is_err(), "premise: the interrupted job still holds the session");
    let abandoned = library.import_abandon(started.id).await;
    assert!(abandoned.is_ok(), "the user can give the job up: {abandoned:?}");
    let settled = library.import_operation(started.id).await.unwrap();
    assert_eq!(settled.state, ImportState::Settled, "abandon settles the job");
    let again = library.import_abandon(started.id).await;
    assert!(again.is_err(), "a settled import can't be abandoned: {again:?}");
    let (_, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Dark).await;
    assert!(declined.is_ok(), "released: {declined:?}");
}

async fn target_rows(fixture: &Fixture) -> Vec<(AssociationState, Option<Uuid>)> {
    let mut rows = Vec::new();
    for session in light_sessions(fixture).await {
        for a in fixture.library.catalog().associations(session.id).await.unwrap() {
            if a.kind == AssociationKind::Target {
                rows.push((a.state, a.subject_id));
            }
        }
    }
    rows
}

/// The import's own index scan assesses Targets for the whole destination
/// location; its own landed session is held, so the assessment aborts.
/// Compare with a plain scan of the same light (control below).
#[tokio::test]
async fn redteam_an_imported_session_gets_its_target_suggestion() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let _target = saved_target_north(library, "Zeta Near", 1.0).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let done = fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let rows = target_rows(&fixture).await;
    assert_eq!(rows, [(AssociationState::Unresolved, None)], "assessed like a scan: {rows:?}");
}

#[tokio::test]
async fn redteam_control_a_rescan_after_settle_assesses_the_imported_session() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let done = fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    index_captures(&fixture).await;
    let rows = target_rows(&fixture).await;
    assert_eq!(rows, [(AssociationState::Unresolved, None)], "{rows:?}");
}

#[tokio::test]
async fn redteam_control_a_scanned_session_gets_its_target_suggestion() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let _target = saved_target_north(library, "Zeta Near", 1.0).await;
    light(&fixture.captures.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    index_captures(&fixture).await;
    let rows = target_rows(&fixture).await;
    assert_eq!(rows, [(AssociationState::Unresolved, None)], "{rows:?}");
}

// ── r13: a hold belongs to a job ───────────────────────────────────────────────────
//
// The r12 review's three repros, each red on d53290ec4.

/// A trash whose `nth` move takes `volume` offline right after it.
fn trash_dropping(fixture: &Fixture, bin: &str, volume: &Path, nth: usize) -> Arc<FakeTrash> {
    let mut trash = FakeTrash::new(&fixture.temp.path().join(bin));
    let (volume, unmounted) = (volume.to_path_buf(), volume.with_extension("unmounted"));
    let moves = std::sync::atomic::AtomicUsize::new(0);
    trash.after_move = Some(Box::new(move |_| {
        if moves.fetch_add(1, Ordering::SeqCst) + 1 == nth {
            fs::rename(&volume, &unmounted).unwrap();
        }
    }));
    Arc::new(trash)
}

/// Repro 1: two jobs whose lights land in one library session each hold it.
/// Settling one leaves the other's hold: a user decision is a Conflict until
/// the last holder settles.
#[tokio::test]
async fn a_session_two_jobs_landed_in_stays_held_until_the_last_settles() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let second_card = fixture.temp.path().join("share").join("card2");
    fs::create_dir_all(&second_card).unwrap();
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&second_card.join("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let a = fixture.preview().await;
    let b = preview_of(&fixture, &second_card).await;
    let a = library.start_import(a.id, a.revision, ImportMode::Move).await.unwrap();
    let b = library.start_import(b.id, b.revision, ImportMode::Move).await.unwrap();
    // B lands, then its destination drops before indexing: Interrupted.
    let b_trash = trash_dropping(&fixture, "bin-b", &fixture.captures, 1);
    let b = library.run_import(b.id, as_dyn(&b_trash)).await.unwrap();
    assert_eq!(b.state, ImportState::Interrupted, "premise: B landed, not indexed");
    fs::rename(fixture.captures.with_extension("unmounted"), &fixture.captures).unwrap();

    // A's scan indexes both landed lights into one session, and A settles.
    let a = library.run_import(a.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(a.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    assert_eq!((sessions.len(), sessions[0].asset_ids.len()), (1, 2), "premise: one session");
    let (session_id, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    let refused = library.catalog().decline_calibration(&at, InputKind::Flat).await.map(drop);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "B still holds: {refused:?}");

    let b = library.run_import(b.id, as_dyn(&b_trash)).await.unwrap();
    assert_eq!(b.state, ImportState::Settled);
    let (_, after) = session_flat(&fixture).await;
    let at = [(session_id, after.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Flat).await;
    assert!(declined.is_ok(), "released once the last holder settled: {declined:?}");
}

/// Repro 2: an ordinary Accept of a library raw set that gained a flat after
/// Start is not confirmed: the set holds files the review never showed. The
/// drift is recorded unapplied.
#[tokio::test]
async fn an_accept_never_confirms_a_raw_set_that_gained_a_flat_after_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let shown = suggested_flat(&preview.sessions[0]);
    let f1 = shown.input_id.expect("premise: a library raw set");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&shown),
        )
        .await
        .unwrap();
    let started =
        library.start_import(accepted.id, accepted.revision, ImportMode::Copy).await.unwrap();
    // A second flat of the same night joins F1 after Start.
    flat(&fixture.captures.join("flats/F1_002.fits"), "Ha", "2026-04-09T21:00:05");
    index_captures(&fixture).await;
    let set = library.catalog().session(f1).await.unwrap();
    assert_eq!(set.assets.len(), 2, "premise: F1 gained the flat and kept its id");

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        !matches!(calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "F1 now holds a flat the review never showed: {:?}",
        calibration.flat
    );
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

/// Repro 3: the incoming flat is indexed on the first pass while the lights'
/// destination is offline; Retry still confirms the Accept of the raw set it
/// formed, because the job's frozen decisions resolve from all its items.
#[tokio::test]
async fn retry_applies_an_accept_of_a_raw_set_indexed_on_an_earlier_pass() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.card.join("flat_Ha_001.fits"), "Ha", "2026-04-09T21:00:00");
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let session = preview.sessions.iter().find(|s| !s.calibration.is_empty()).unwrap();
    let seq = session.items[0];
    let shown = suggested_flat(session);
    assert!(shown.input_id.is_none(), "premise: the import's own raw set");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&shown),
        )
        .await
        .unwrap();
    let started =
        library.start_import(accepted.id, accepted.revision, ImportMode::Move).await.unwrap();
    let trash = trash_dropping(&fixture, "bin-r3", &fixture.captures, 2);
    let interrupted = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted, "premise: the light waits");
    assert!(item(&interrupted, "flat_Ha_001.fits").indexed, "premise: the flat is indexed");
    assert!(!item(&interrupted, "ha_001.fits").indexed, "premise: the light is not");
    fs::rename(fixture.captures.with_extension("unmounted"), &fixture.captures).unwrap();

    let done = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(calibration.flat, PinState::Pinned { .. }),
        "the accepted raw set is pinned: {:?}",
        calibration.flat
    );
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, []);
}

/// Red team r13 F1: a flat joins the accepted library raw set between the
/// Accept and Start. Start is a Conflict: the set moved since review.
#[tokio::test]
async fn start_conflicts_when_an_accepted_raw_set_gained_a_flat_after_review() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let shown = suggested_flat(&preview.sessions[0]);
    let f1 = shown.input_id.expect("premise: a library raw set");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&shown),
        )
        .await
        .unwrap();
    flat(&fixture.captures.join("flats/F1_002.fits"), "Ha", "2026-04-09T21:00:05");
    index_captures(&fixture).await;
    assert_eq!(library.catalog().session(f1).await.unwrap().assets.len(), 2, "premise");

    let started = library.start_import(accepted.id, accepted.revision, ImportMode::Copy).await;
    let started = started.map(|view| view.state);
    assert!(matches!(started, Err(LibraryError::Conflict { .. })), "{started:?}");
    assert!(light_sessions(&fixture).await.is_empty(), "nothing was imported");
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
    let (_a, _b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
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
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(fixture)).await;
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

// PR-justified: a master's digest alone decides its camera whatever the records and path spelling; nightly is too late for a wrong camera adoption.
/// r7 matrix (the 19:56Z ruling): (same or changed bytes) x (same path,
/// case-only path, new path) x (Chosen, Conflict, None). Only the digest
/// decides: the same bytes adopt on A, refuse on a conflict, or adopt with
/// no camera; changed bytes have a digest no record chose for, wherever
/// they sit, so they adopt with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn the_digest_alone_decides_the_camera_in_every_cell() {
    let places = [Place::Same, Place::CaseOnly, Place::New];
    for (at, records) in [Records::Chosen, Records::Conflict, Records::None].into_iter().enumerate()
    {
        for (place_at, place) in places.into_iter().enumerate() {
            for changed in [false, true] {
                // Sampled lane: each (records, changed) pair under one place,
                // the place rotating, 6 of the 18 cells.
                if !support::exhaustive() && (at + usize::from(changed)) % 3 != place_at {
                    continue;
                }
                let cell = format!("{records:?} {place:?} changed={changed}");
                Box::pin(master_matrix_cell(records, place, changed, &cell)).await;
            }
        }
    }
}

#[cfg(unix)]
async fn master_matrix_cell(records: Records, place: Place, changed: bool, cell: &str) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    let original = Box::pin(matrix_import(&fixture, records, a.id)).await;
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

// ── #2407 r10 review findings (self-contained, so they also run on r10) ──

#[cfg(unix)]
thread_local! {
    static REGRESSION_STEPS: std::cell::RefCell<(Vec<String>, usize)> =
        const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// Record each step; stop right after step `stop` of the plan (1-based).
#[cfg(unix)]
fn regression_step(step: &str) {
    let halt = REGRESSION_STEPS.with(|plan| {
        let mut plan = plan.borrow_mut();
        plan.0.push(step.to_owned());
        plan.0.len() == plan.1
    });
    assert!(!halt, "crash after {step}");
}

#[cfg(unix)]
fn regression_check(stop: usize) -> ImportCheck {
    REGRESSION_STEPS.with(|plan| *plan.borrow_mut() = (Vec::new(), stop));
    ImportCheck { after_step: Some(regression_step), ..CHECK }
}

#[cfg(unix)]
fn regression_steps() -> Vec<String> {
    REGRESSION_STEPS.with(|plan| plan.borrow().0.clone())
}

/// A started Copy whose review accepted a suggested flat for its light:
/// F1 in the library (`library`), or a flat the import brings in. Returns
/// the fixture and the import.
#[cfg(unix)]
async fn started_with_accepted_flat(library: bool) -> (Fixture, Uuid) {
    let fixture = Fixture::new().await;
    if library {
        flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
        index_captures(&fixture).await;
    } else {
        flat(&fixture.card.join("flat_Ha_001.fits"), "Ha", "2026-04-09T21:00:00");
    }
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let session = preview
        .sessions
        .iter()
        .find(|session| item(&preview, "ha_001.fits").seq == session.items[0])
        .expect("the light session");
    let shown = suggested_flat(session);
    assert_eq!(shown.input_id.is_some(), library, "the premise: {shown:?}");
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            session.items[0],
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&shown),
        )
        .await
        .unwrap();
    let started = fixture
        .library
        .start_import(accepted.id, accepted.revision, ImportMode::Copy)
        .await
        .unwrap();
    (fixture, started.id)
}

/// The flat decision of the session holding the import's light.
#[cfg(unix)]
async fn light_flat(library: &Library) -> PinState {
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let summary = sessions.first().expect("a light session");
    let status = library
        .catalog()
        .session_calibration(summary.session.id, InventoryProbe::default())
        .await
        .unwrap();
    status.calibration.flat
}

/// Run `import` on `library` with `check` until the hook stops it.
#[cfg(unix)]
async fn stopped_run(fixture: &Fixture, import: Uuid, check: ImportCheck) {
    let library = Arc::clone(&fixture.library);
    let trash = as_dyn(&fixture.trash());
    let ran =
        tokio::spawn(async move { library.run_import_checked(import, trash, check).await }).await;
    assert!(ran.is_err_and(|stopped| stopped.is_panic()), "the run stopped");
}

/// The step the run indexes at, read from a run that never stops.
#[cfg(unix)]
async fn indexing_step(library: bool) -> usize {
    let (fixture, import) = started_with_accepted_flat(library).await;
    let ran = fixture
        .library
        .run_import_checked(import, as_dyn(&fixture.trash()), regression_check(0))
        .await
        .unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    assert!(
        matches!(light_flat(&fixture.library).await, PinState::Pinned { .. }),
        "the control confirms the flat"
    );
    regression_steps().iter().position(|step| step == "decisions").expect("indexing")
}

/// r10 review finding 1: a flat the import itself brings, accepted in
/// review, keeps its confirmation when recovery stops right after indexing
/// was recorded, through two more opens and two Retries.
#[cfg(unix)]
#[tokio::test]
async fn an_accepted_imported_flat_survives_recovery_stopped_after_indexing() {
    let indexing = indexing_step(false).await;
    let (fixture, import) = started_with_accepted_flat(false).await;
    stopped_run(&fixture, import, regression_check(indexing)).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    // A recovery that runs through, to find the step after indexing.
    let (probe, probe_import) = started_with_accepted_flat(false).await;
    stopped_run(&probe, probe_import, regression_check(indexing)).await;
    Library::open_checked(&probe.temp.path().join("catalog.sqlite"), regression_check(0))
        .await
        .unwrap();
    let recovery = regression_steps();
    let after_indexed = 1 + recovery.iter().position(|step| step == "indexed").expect("indexed");
    let path = catalog.clone();
    let check = regression_check(after_indexed);
    let opened = tokio::spawn(async move { Library::open_checked(&path, check).await }).await;
    assert!(opened.is_err_and(|stopped| stopped.is_panic()), "recovery stopped");
    let mut reopened = Library::open(&catalog, None).await.unwrap();
    reopened = {
        drop(reopened);
        Library::open(&catalog, None).await.unwrap()
    };
    for _ in 0..2 {
        reopened.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    }
    let flat = light_flat(&reopened).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the accepted imported flat stays confirmed: {flat:?}"
    );
}

/// r10 review finding 2: a confirmation the catalog refuses to write during
/// recovery is not treated as applied; Retry applies it once the catalog
/// takes writes again.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_confirmation_write_leaves_the_answer_to_retry() {
    let indexing = indexing_step(true).await;
    let (fixture, import) = started_with_accepted_flat(true).await;
    stopped_run(&fixture, import, regression_check(indexing)).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_pinned_insert BEFORE INSERT ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_pinned_update BEFORE UPDATE ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    let recovered = Library::open(&catalog, None).await.unwrap();
    assert!(
        !matches!(light_flat(&recovered).await, PinState::Pinned { .. }),
        "the premise: the confirmation write was refused"
    );
    sqlx::raw_sql("DROP TRIGGER refuse_pinned_insert; DROP TRIGGER refuse_pinned_update;")
        .execute(&raw)
        .await
        .unwrap();
    raw.close().await;
    // The refusal is a settled outcome: the import settles, and Retry of
    // the answer applies it (r12 ruling 3).
    for _ in 0..2 {
        let state = recovered.import_operation(import).await.unwrap().state;
        if state == ImportState::Interrupted {
            recovered.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
        }
    }
    let settled = recovered.import_operation(import).await.unwrap();
    assert_eq!(settled.state, ImportState::Settled);
    let refusal = item(&settled, "ha_001.fits").answer_refusals.clone();
    assert_eq!(refusal.len(), 1, "{refusal:?}");
    recovered.retry_import_answer(import, refusal[0].answer_seq).await.unwrap();
    let flat = light_flat(&recovered).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the refused confirmation applies on its Retry: {flat:?}"
    );
}

// ── #2407 r11: answers are records; every fault leaves them to Retry ──

#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The process stops right after the step.
    Crash,
    /// The step's write fails, with nothing written.
    FailedWrite,
}

#[cfg(unix)]
#[derive(Default)]
struct Plan {
    steps: Vec<String>,
    writes: Vec<String>,
    crash_after: usize,
    fail_write: usize,
}

#[cfg(unix)]
thread_local! {
    static PLAN: std::cell::RefCell<Plan> = std::cell::RefCell::new(Plan::default());
}

#[cfg(unix)]
fn planned_step(step: &str) {
    let halt = PLAN.with(|plan| {
        let mut plan = plan.borrow_mut();
        plan.steps.push(step.to_owned());
        plan.steps.len() == plan.crash_after
    });
    assert!(!halt, "crash after {step}");
}

#[cfg(unix)]
fn planned_write(step: &str) -> bool {
    PLAN.with(|plan| {
        let mut plan = plan.borrow_mut();
        plan.writes.push(step.to_owned());
        plan.writes.len() == plan.fail_write
    })
}

/// A check that faults as `fault` says (step or write `k`, 1-based), and
/// records the steps and writes it saw.
#[cfg(unix)]
fn planned(fault: Option<(Fault, usize)>) -> ImportCheck {
    PLAN.with(|plan| {
        *plan.borrow_mut() = match fault {
            None => Plan::default(),
            Some((Fault::Crash, k)) => Plan { crash_after: k, ..Plan::default() },
            Some((Fault::FailedWrite, k)) => Plan { fail_write: k, ..Plan::default() },
        };
    });
    ImportCheck { after_step: Some(planned_step), fail_write: Some(planned_write), ..CHECK }
}

#[cfg(unix)]
fn plan_seen() -> (Vec<String>, Vec<String>) {
    PLAN.with(|plan| {
        let plan = plan.borrow();
        (plan.steps.clone(), plan.writes.clone())
    })
}

/// What the user sees of an import, and what `derive` reads of its answers.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    seen: Seen,
    reasons: Vec<Option<ReasonCode>>,
    answers: Vec<(u64, bool, Vec<String>)>,
}

#[cfg(unix)]
async fn outcome(library: &Library, import: Uuid, f1: Uuid) -> Outcome {
    use platevault_core::import::AnswerState;
    let shown = library.import_operation(import).await.unwrap();
    let reasons = shown.items.iter().map(|item| item.reason.as_ref().map(|r| r.code)).collect();
    let answers = library
        .import_answer_statuses(import)
        .await
        .unwrap()
        .into_iter()
        .map(|status| {
            let states = status
                .sessions
                .iter()
                .map(|session| match session.state {
                    AnswerState::Applied => "applied".to_owned(),
                    AnswerState::Superseded => "superseded".to_owned(),
                    AnswerState::Waiting => "waiting".to_owned(),
                    AnswerState::Refused => "refused".to_owned(),
                    AnswerState::Due => format!("due {:?}", session.kind),
                })
                .collect();
            (status.seq, status.waiting, states)
        })
        .collect();
    Outcome { seen: seen(library, import, f1).await, reasons, answers }
}

/// The accepted-flat Copy of `library` (see [`started_with_accepted_flat`])
/// and the id F1 reads as: the library flat's, else none.
#[cfg(unix)]
async fn accepted_flat(library: bool) -> (Fixture, Uuid, Uuid) {
    let (fixture, import) = started_with_accepted_flat(library).await;
    let f1 = if library {
        let inputs = fixture.library.import_operation(import).await.unwrap();
        inputs
            .items
            .iter()
            .flat_map(|item| &item.calibration_choice)
            .find_map(|choice| choice.reviewed.as_ref()?.input_id)
            .expect("the reviewed library flat")
    } else {
        Uuid::nil()
    };
    (fixture, import, f1)
}

/// Run `import` with `check` in a task, as a process the check can stop.
#[cfg(unix)]
async fn run_faulted(
    fixture: &Fixture,
    import: Uuid,
    check: ImportCheck,
) -> Result<Result<ImportOperation, LibraryError>, tokio::task::JoinError> {
    let library = Arc::clone(&fixture.library);
    let trash = as_dyn(&fixture.trash());
    tokio::spawn(async move { library.run_import_checked(import, trash, check).await }).await
}

/// Open the catalog, then Retry twice; returns what the user then sees.
#[cfg(unix)]
async fn reopen_and_retry_twice(fixture: &Fixture, import: Uuid, label: &str) -> Arc<Library> {
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let reopened = Library::open(&catalog, None).await.unwrap();
    let state = reopened.import_operation(import).await.unwrap().state;
    assert!(
        matches!(state, ImportState::Interrupted | ImportState::Settled),
        "{label}: Retry is offered or nothing is left: {state:?}"
    );
    for retry in 0..2 {
        let ran = reopened.run_import(import, as_dyn(&fixture.trash())).await;
        assert!(ran.is_ok(), "{label}: Retry {retry}: {ran:?}");
    }
    reopened
}

/// The Copy run with no fault: what every arm must end as.
#[cfg(unix)]
async fn no_fault(library: bool) -> (Outcome, Vec<String>, Vec<String>) {
    let (fixture, import, f1) = accepted_flat(library).await;
    let ran = fixture
        .library
        .run_import_checked(import, as_dyn(&fixture.trash()), planned(None))
        .await
        .unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    let (steps, writes) = plan_seen();
    let control = outcome(&fixture.library, import, f1).await;
    assert!(
        control.seen.sessions.iter().any(|kinds| kinds[1].starts_with("pinned Confirmed")),
        "the control confirms the accepted flat: {control:?}"
    );
    assert_eq!(control.answers, [(1, false, vec!["applied".to_owned()])], "{control:?}");
    (control, steps, writes)
}

// PR-justified: an accepted flat survives a fault at any run step; nightly is too late for a lost user answer.
/// #2407 r11: a crash after, or a failed write at, every step of the run
/// (transfer, indexing, applying the answer), then an open and two Retries,
/// ends as the run with no fault did: the same statuses, decisions and
/// derived answers.
#[cfg(unix)]
async fn every_run_fault_ends_as_no_fault(library: bool) {
    let (control, steps, writes) = no_fault(library).await;
    assert!(steps.iter().any(|step| step == "answer"), "the run applies the answer: {steps:?}");
    for (fault, names) in [(Fault::Crash, &steps), (Fault::FailedWrite, &writes)] {
        for (k, name) in names.iter().enumerate().map(|(at, name)| (at + 1, name)) {
            if !support::sampled(k, names.len()) {
                continue;
            }
            let label = format!("{fault:?} at run step {k} ({name})");
            let (fixture, import, f1) = accepted_flat(library).await;
            let ran = run_faulted(&fixture, import, planned(Some((fault, k)))).await;
            match fault {
                Fault::Crash => {
                    assert!(ran.is_err_and(|stopped| stopped.is_panic()), "{label}: stopped");
                }
                Fault::FailedWrite => assert!(ran.is_ok(), "{label}: no panic"),
            }
            let reopened = reopen_and_retry_twice(&fixture, import, &label).await;
            assert_eq!(outcome(&reopened, import, f1).await, control, "{label}");
        }
    }
}

// PR-justified: an accepted flat survives a fault at any recovery step; nightly is too late for a lost user answer.
/// #2407 r11: the run stops before indexing; then a crash after, or a
/// failed write at, every step of the recovery the next open runs, then two
/// more opens and two Retries, ends as the run with no fault did.
#[cfg(unix)]
async fn every_recovery_fault_ends_as_no_fault(library: bool) {
    let (control, steps, _) = no_fault(library).await;
    let indexing = steps.iter().position(|step| step == "decisions").expect("indexing");
    let stopped = || async move {
        let (fixture, import, f1) = accepted_flat(library).await;
        let ran = run_faulted(&fixture, import, planned(Some((Fault::Crash, indexing)))).await;
        assert!(ran.is_err_and(|stopped| stopped.is_panic()), "stopped before indexing");
        (fixture, import, f1)
    };
    let (fixture, _, _) = stopped().await;
    Library::open_checked(&fixture.temp.path().join("catalog.sqlite"), planned(None))
        .await
        .unwrap();
    let (recovery, recovery_writes) = plan_seen();
    assert!(recovery.iter().any(|step| step == "answer"), "recovery applies: {recovery:?}");
    for (fault, names) in [(Fault::Crash, &recovery), (Fault::FailedWrite, &recovery_writes)] {
        for (k, name) in names.iter().enumerate().map(|(at, name)| (at + 1, name)) {
            if !support::sampled(k, names.len()) {
                continue;
            }
            let label = format!("{fault:?} at recovery step {k} ({name})");
            let (fixture, import, f1) = stopped().await;
            let catalog = fixture.temp.path().join("catalog.sqlite");
            let check = planned(Some((fault, k)));
            let opened =
                tokio::spawn(async move { Library::open_checked(&catalog, check).await }).await;
            match fault {
                Fault::Crash => {
                    assert!(opened.is_err_and(|stopped| stopped.is_panic()), "{label}: stopped");
                }
                Fault::FailedWrite => assert!(opened.is_ok_and(|opened| opened.is_ok()), "{label}"),
            }
            // A second recovery, then the open Retry runs from.
            Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
            let reopened = reopen_and_retry_twice(&fixture, import, &label).await;
            assert_eq!(outcome(&reopened, import, f1).await, control, "{label}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn every_run_fault_keeps_an_accepted_library_flat() {
    Box::pin(every_run_fault_ends_as_no_fault(true)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn every_run_fault_keeps_an_accepted_imported_flat() {
    Box::pin(every_run_fault_ends_as_no_fault(false)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn every_recovery_fault_keeps_an_accepted_library_flat() {
    Box::pin(every_recovery_fault_ends_as_no_fault(true)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn every_recovery_fault_keeps_an_accepted_imported_flat() {
    Box::pin(every_recovery_fault_ends_as_no_fault(false)).await;
}

/// An answer the catalog cannot write is refused with its error; the
/// earlier answer and the preview stay as they were (LIB-FR-24).
#[cfg(unix)]
#[tokio::test]
async fn a_failed_answer_write_keeps_the_earlier_answer() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let shown = suggested_flat(&preview.sessions[0]);
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&shown),
        )
        .await
        .unwrap();
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_answers BEFORE INSERT ON import_answers \
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    let refused = fixture
        .library
        .choose_import_calibration(
            preview.id,
            accepted.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await;
    assert!(refused.is_err(), "the failed write is the answer: {refused:?}");
    let now = fixture.library.import_operation(preview.id).await.unwrap();
    assert_eq!(now.revision, accepted.revision, "nothing else changed");
    assert_eq!(
        item(&now, "ha_001.fits").calibration_choice,
        item(&accepted, "ha_001.fits").calibration_choice,
        "the earlier Accept stands"
    );
    for change in ["UPDATE import_answers SET items = '[]'", "DELETE FROM import_answers"] {
        assert!(sqlx::query(change).execute(&raw).await.is_err(), "{change}: append-only");
    }
    sqlx::raw_sql("DROP TRIGGER refuse_answers;").execute(&raw).await.unwrap();
    raw.close().await;
    let declined = fixture
        .library
        .choose_import_calibration(
            preview.id,
            accepted.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let answers = fixture.library.catalog().import_record(preview.id).await.unwrap().answers;
    assert_eq!(answers.iter().map(|answer| answer.seq).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(
        item(&declined, "ha_001.fits").calibration_choice[0].choice,
        ImportCalibrationChoice::No,
        "a change is a new record"
    );
    let settings = fixture.library.catalog().writer_settings().await.unwrap();
    assert_eq!(settings.synchronous, 2, "an answer commits with the catalog writer, at FULL");
}

/// An answer a catalog written before the answers table kept in an item's
/// detail is copied in once, at open, and reads as before.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_kept_in_item_detail_is_copied_in_once() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let legacy = ImportKindChoice {
        kind: InputKind::Flat,
        choice: ImportCalibrationChoice::Accept,
        reviewed: Some(suggested_flat(&preview.sessions[0])),
    };
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::query(
        "UPDATE import_items SET detail = json_set(detail, '$.calibrationChoice', json(?1)) \
         WHERE op_id = ?2 AND seq = ?3",
    )
    .bind(serde_json::to_string(&[&legacy]).unwrap())
    .bind(preview.id.to_string())
    .bind(i64::from(seq))
    .execute(&raw)
    .await
    .unwrap();
    raw.close().await;
    for open in 0..2 {
        let reopened = Library::open(&catalog, None).await.unwrap();
        let record = reopened.catalog().import_record(preview.id).await.unwrap();
        assert_eq!(record.answers.len(), 1, "open {open}: copied in once");
        let item = record.items.iter().find(|item| item.item.seq == seq).unwrap();
        assert_eq!(item.item.calibration_choice, std::slice::from_ref(&legacy), "open {open}");
    }
}

// ── #2407 r11 review findings (on f983cb0fb's APIs, so they run there too) ──

/// A standing light session, then a Move of two lights a 1′ review limit
/// splits but the standing session's 5′ rejoins: No flats on the first,
/// Later on the second. With `pause`, the share drops once the first source
/// is in the Trash, comes back, and the import is retried. Returns the flat
/// decision of the one session the four frames form.
#[cfg(unix)]
async fn no_then_later_rejoining_one_session(pause: bool) -> PinState {
    let fixture = Fixture::new().await;
    let first = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1)]);
    let preview = preview_of(&fixture, &first).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let card = card_with(&fixture, "late", &[Pointed::at(10), Pointed::at(11).offset(2.0)]);
    let preview = preview_of(&fixture, &card).await;
    let narrow = fixture
        .library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(1.0, 3.0)))
        .await
        .unwrap();
    assert_eq!(sizes(&narrow.sessions), [1, 1], "review splits them");
    let library = &fixture.library;
    let (first_seq, second_seq) = (narrow.sessions[0].items[0], narrow.sessions[1].items[0]);
    let (first_seq, second_seq) = (first_seq.min(second_seq), first_seq.max(second_seq));
    let no = library
        .choose_import_calibration(
            narrow.id,
            narrow.revision,
            first_seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let later = library
        .choose_import_calibration(
            no.id,
            no.revision,
            second_seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Later),
            None,
        )
        .await
        .unwrap();
    let away = card.with_file_name("late (unmounted)");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    if pause {
        let (card, away) = (card.clone(), away.clone());
        let dropped = AtomicBool::new(false);
        trash.after_move = Some(Box::new(move |_| {
            if !dropped.swap(true, Ordering::AcqRel) {
                fs::rename(&card, &away).unwrap();
            }
        }));
    }
    let trash = Arc::new(trash);
    let ran = fixture.run(&later, ImportMode::Move, &trash).await;
    if pause {
        assert_eq!(ran.state, ImportState::Interrupted, "the share dropped");
        fs::rename(&away, &card).unwrap();
        let retried = library.run_import(ran.id, as_dyn(&trash)).await.unwrap();
        assert_eq!(retried.state, ImportState::Settled);
    } else {
        assert_eq!(ran.state, ImportState::Settled);
    }
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the four frames form one session");
    assert_eq!(sessions[0].asset_ids.len(), 4);
    light_flat(library).await
}

/// r11 review finding 1: the latest answer decides, so a pause between the
/// two lights leaves the session as the Move with no pause does.
#[cfg(unix)]
#[tokio::test]
async fn a_pause_between_a_no_and_a_later_answer_changes_nothing() {
    let whole = Box::pin(no_then_later_rejoining_one_session(false)).await;
    assert_eq!(whole, PinState::Unresolved, "Later, the latest answer, decides");
    let paused = Box::pin(no_then_later_rejoining_one_session(true)).await;
    assert_eq!(paused, whole, "the pause changes nothing");
}

/// r11 review finding 2: a catalog an r10 process left stopped right after
/// indexing an accepted flat, its answer still pending in the item detail
/// (r10 kept no answers table), keeps that Accept: upgrade copies it in
/// once and recovery applies it.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_an_r10_run_left_pending_after_indexing_is_kept() {
    // The step after indexing was recorded, from a run that never stops.
    let (fixture, import) = started_with_accepted_flat(true).await;
    let ran = fixture
        .library
        .run_import_checked(import, as_dyn(&fixture.trash()), regression_check(0))
        .await
        .unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    let indexed = 1 + regression_steps().iter().position(|step| step == "indexed").unwrap();

    let (fixture, import) = started_with_accepted_flat(true).await;
    let shown = fixture.library.import_operation(import).await.unwrap();
    let light = item(&shown, "ha_001.fits");
    let (seq, choice) = (light.seq, light.calibration_choice.clone());
    assert_eq!(choice.len(), 1, "the Accept");
    stopped_run(&fixture, import, regression_check(indexed)).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    // The catalog as r10 left it: no answers table; the answer in the
    // item's detail, marked pending.
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "DROP TRIGGER IF EXISTS import_answer_outcomes_never_changed; \
         DROP TRIGGER IF EXISTS import_answer_outcomes_never_removed; \
         DROP TRIGGER IF EXISTS import_answers_applied_never_changed; \
         DROP TRIGGER IF EXISTS import_answers_applied_never_removed; \
         DROP TRIGGER IF EXISTS import_answers_never_changed; \
         DROP TRIGGER IF EXISTS import_answers_never_removed; \
         DROP TABLE IF EXISTS import_answer_outcomes; \
         DROP TABLE IF EXISTS import_answers_applied; \
         DROP TABLE import_answers;",
    )
    .execute(&raw)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE import_items SET detail = json_set(detail, '$.calibrationChoice', json(?1), \
         '$.answersPending', json('true')) WHERE op_id = ?2 AND seq = ?3",
    )
    .bind(serde_json::to_string(&choice).unwrap())
    .bind(import.to_string())
    .bind(i64::from(seq))
    .execute(&raw)
    .await
    .unwrap();
    let (state, indexed): (String, bool) = sqlx::query_as(
        "SELECT o.state, json_extract(i.detail, '$.indexed') FROM import_operations o \
         JOIN import_items i ON i.op_id = o.id WHERE o.id = ?1 AND i.seq = ?2",
    )
    .bind(import.to_string())
    .bind(i64::from(seq))
    .fetch_one(&raw)
    .await
    .unwrap();
    assert_eq!((state.as_str(), indexed), ("running", true), "the r10 boundary");
    raw.close().await;

    let upgraded = Library::open(&catalog, None).await.unwrap();
    for _ in 0..2 {
        upgraded.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    }
    let settled = upgraded.import_operation(import).await.unwrap();
    assert_eq!(settled.state, ImportState::Settled);
    let flat = light_flat(&upgraded).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the pending Accept stands: {flat:?}"
    );
    drop(upgraded);
    for open in 0..2 {
        let reopened = Library::open(&catalog, None).await.unwrap();
        let record = reopened.catalog().import_record(import).await.unwrap();
        assert_eq!(record.answers.len(), 1, "open {open}: copied in once");
    }
}

/// Refuse every pinned calibration write in the catalog, as a write the
/// catalog refuses for what it is.
#[cfg(unix)]
async fn refuse_pins(catalog: &Path) -> sqlx::SqlitePool {
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_pinned_insert BEFORE INSERT ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_pinned_update BEFORE UPDATE ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    raw
}

/// r11 review finding 1, across imports: two started imports bring lights
/// that rejoin one standing session, No in the older answer and Later in the
/// newer. Whichever runs first, the latest answer decides.
#[cfg(unix)]
async fn two_started_imports_answering_one_session(newer_first: bool) -> PinState {
    let fixture = Fixture::new().await;
    let dusk = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1)]);
    let preview = preview_of(&fixture, &dusk).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let library = &fixture.library;
    let mut started = Vec::new();
    for (name, minute, choice) in
        [("older", 10, ImportCalibrationChoice::No), ("newer", 12, ImportCalibrationChoice::Later)]
    {
        let card = card_with(&fixture, name, &[Pointed::at(minute)]);
        let preview = preview_of(&fixture, &card).await;
        let answered = library
            .choose_import_calibration(
                preview.id,
                preview.revision,
                preview.sessions[0].items[0],
                InputKind::Flat,
                Some(choice),
                None,
            )
            .await
            .unwrap();
        let run = library.start_import(answered.id, answered.revision, ImportMode::Copy);
        started.push(run.await.unwrap().id);
    }
    if newer_first {
        started.reverse();
    }
    for import in started {
        let ran = library.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
        assert_eq!(ran.state, ImportState::Settled, "a deferred answer holds nothing");
    }
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the four frames form one session");
    light_flat(library).await
}

#[cfg(unix)]
#[tokio::test]
async fn the_order_two_started_imports_run_in_changes_nothing() {
    let older_first = Box::pin(two_started_imports_answering_one_session(false)).await;
    assert_eq!(older_first, PinState::Unresolved, "Later, the latest answer, decides");
    assert_eq!(Box::pin(two_started_imports_answering_one_session(true)).await, older_first);
}

/// r11 review finding 3: a calibration write the catalog keeps refusing is
/// a settled outcome: every file indexed, the import settles (LIB-FR-24,
/// "Import never waits for calibration"), through any Retry.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_calibration_write_never_holds_the_import() {
    let (fixture, import) = started_with_accepted_flat(true).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_pins(&catalog).await;
    let ran = fixture.library.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    assert!(ran.items.iter().all(|item| item.indexed || item.excluded), "every file is in");
    let mut state = ran.state;
    for _ in 0..3 {
        if state != ImportState::Interrupted {
            break;
        }
        state = fixture.library.run_import(import, as_dyn(&fixture.trash())).await.unwrap().state;
    }
    assert_eq!(state, ImportState::Settled, "the refusal does not hold the import");
    assert!(
        !matches!(light_flat(&fixture.library).await, PinState::Pinned { .. }),
        "the premise: the write was refused"
    );
    raw.close().await;
}

/// r12 ruling 3: the refusal shows on its answer, recorded once; Retry of
/// that answer alone, once the catalog takes the write, applies it.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_answer_shows_on_it_and_its_retry_applies_it() {
    let (fixture, import) = started_with_accepted_flat(true).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_pins(&catalog).await;
    let ran = fixture.library.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    let refusals = item(&ran, "ha_001.fits").answer_refusals.clone();
    assert_eq!(refusals.len(), 1, "the refusal shows on its answer: {refusals:?}");
    assert!(refusals[0].reason.contains("refused"), "{refusals:?}");
    assert_eq!(refusals[0].kind, Some(InputKind::Flat));
    assert_eq!(refusals[0].code, LibraryErrorCode::PersistenceFailure, "typed: {refusals:?}");
    // Refused again: still one refusal, still settled.
    let again = fixture.library.retry_import_answer(import, refusals[0].answer_seq).await.unwrap();
    assert_eq!(item(&again, "ha_001.fits").answer_refusals, refusals);
    assert_eq!(again.state, ImportState::Settled);
    sqlx::raw_sql("DROP TRIGGER refuse_pinned_insert; DROP TRIGGER refuse_pinned_update;")
        .execute(&raw)
        .await
        .unwrap();
    raw.close().await;
    let retried =
        fixture.library.retry_import_answer(import, refusals[0].answer_seq).await.unwrap();
    assert!(item(&retried, "ha_001.fits").answer_refusals.is_empty(), "applied now");
    let flat = light_flat(&fixture.library).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the Retry applies the answer: {flat:?}"
    );
    let statuses = fixture.library.import_answer_statuses(import).await.unwrap();
    assert!(statuses.iter().all(|status| !status.outstanding()));
}

/// The refusal row shows a Retry: only on the answer still the target.
#[cfg(unix)]
fn offers_retry(refusal: &ImportAnswerRefusal) -> bool {
    refusal.retry
}

// ── #2407 r13: one convergence rule. Every schedule ends at the target ──

/// The answers a schedule pairs, older first.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Pair {
    NoLater,
    NoAccept,
    LaterAccept,
}

#[cfg(unix)]
impl Pair {
    const fn choices(self) -> [ImportCalibrationChoice; 2] {
        match self {
            Self::NoLater => [ImportCalibrationChoice::No, ImportCalibrationChoice::Later],
            Self::NoAccept => [ImportCalibrationChoice::No, ImportCalibrationChoice::Accept],
            Self::LaterAccept => [ImportCalibrationChoice::Later, ImportCalibrationChoice::Accept],
        }
    }
}

/// One step of a schedule. The catalog refuses every decision written to a
/// session's kind (a pin or a No) until `Lift`.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RaceStep {
    StartA,
    StartB,
    RunA,
    RunB,
    Lift,
    Retry,
}

/// Every order of the six steps in which each import starts before it runs.
#[cfg(unix)]
fn schedules() -> Vec<Vec<RaceStep>> {
    fn extend(prefix: &mut Vec<RaceStep>, left: &mut Vec<RaceStep>, out: &mut Vec<Vec<RaceStep>>) {
        if left.is_empty() {
            out.push(prefix.clone());
            return;
        }
        for at in 0..left.len() {
            let step = left[at];
            let blocked = (step == RaceStep::RunA && !prefix.contains(&RaceStep::StartA))
                || (step == RaceStep::RunB && !prefix.contains(&RaceStep::StartB));
            if blocked {
                continue;
            }
            left.remove(at);
            prefix.push(step);
            extend(prefix, left, out);
            prefix.pop();
            left.insert(at, step);
        }
    }
    let mut out = Vec::new();
    let mut left = vec![
        RaceStep::StartA,
        RaceStep::StartB,
        RaceStep::RunA,
        RaceStep::RunB,
        RaceStep::Lift,
        RaceStep::Retry,
    ];
    extend(&mut Vec::new(), &mut left, &mut out);
    out
}

/// What a calibration answer, as the target, leaves the flat at, with
/// library flat F1 suggested to the session.
#[cfg(unix)]
fn implied(choice: ImportCalibrationChoice, flat: &PinState) -> bool {
    match choice {
        ImportCalibrationChoice::No => {
            matches!(flat, PinState::Declined { origin: DeclineOrigin::User })
        }
        ImportCalibrationChoice::Later => matches!(flat, PinState::Suggested { .. }),
        ImportCalibrationChoice::Accept => matches!(
            flat,
            PinState::Pinned { origin: PinOrigin::Confirmed | PinOrigin::Reassigned, .. }
        ),
    }
}

/// Refuse every decision on a session's kind: a pin or a No.
#[cfg(unix)]
async fn refuse_decisions(catalog: &Path) -> sqlx::SqlitePool {
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_decided_insert BEFORE INSERT ON session_calibration_kinds \
         WHEN NEW.state IN ('pinned', 'declined') BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_decided_update BEFORE UPDATE ON session_calibration_kinds \
         WHEN NEW.state IN ('pinned', 'declined') BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    raw
}

#[cfg(unix)]
async fn lift_refusal(raw: &sqlx::SqlitePool) {
    sqlx::raw_sql("DROP TRIGGER refuse_decided_insert; DROP TRIGGER refuse_decided_update;")
        .execute(raw)
        .await
        .unwrap();
}

/// Retry each refusal shown with a Retry, on either import.
#[cfg(unix)]
async fn retry_shown(library: &Library, imports: &[Uuid]) {
    for import in imports {
        let shown = library.import_operation(*import).await.unwrap();
        let seqs: BTreeSet<u64> = shown
            .items
            .iter()
            .flat_map(|item| &item.answer_refusals)
            .filter(|refusal| offers_retry(refusal))
            .map(|refusal| refusal.answer_seq)
            .collect();
        for seq in seqs {
            library.retry_import_answer(*import, seq).await.unwrap();
        }
    }
}

/// Library flat F1, then A's and B's previews each with one light of one
/// night, answered in that order (A the older seq), neither started. Also
/// returns F1 as an input.
#[cfg(unix)]
async fn answer_both(pair: Pair) -> (Fixture, Vec<ImportOperation>, Option<InputRef>) {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let library = Arc::clone(&fixture.library);
    let mut answered = Vec::new();
    let mut f1 = None;
    for (name, start, choice) in [
        ("a", "2026-04-12T22:00:00", pair.choices()[0]),
        ("b", "2026-04-12T22:10:00", pair.choices()[1]),
    ] {
        let card = fixture.temp.path().join("share").join(name);
        light(&card.join(format!("ha_{name}.fits")), Some("NGC7000"), "Ha", start);
        let preview = preview_of(&fixture, &card).await;
        let session = &preview.sessions[0];
        let shown = suggested_flat(session);
        if let Some(id) = shown.input_id {
            f1 = library.catalog().current_input(id).await.unwrap();
        }
        let shown = (choice == ImportCalibrationChoice::Accept).then_some(shown);
        let answer = library
            .choose_import_calibration(
                preview.id,
                preview.revision,
                session.items[0],
                InputKind::Flat,
                Some(choice),
                shown.as_ref(),
            )
            .await
            .unwrap();
        answered.push(answer);
    }
    (fixture, answered, f1)
}

/// Start or run A or B; any other step is the caller's.
#[cfg(unix)]
async fn take_step(
    fixture: &Fixture,
    answered: &[ImportOperation],
    ids: &mut [Uuid; 2],
    step: RaceStep,
) -> Result<(), String> {
    let library = &fixture.library;
    match step {
        RaceStep::StartA | RaceStep::StartB => {
            let at = usize::from(step == RaceStep::StartB);
            let preview = &answered[at];
            let started =
                library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
            ids[at] = started.map_err(|error| format!("{step:?}: {error}"))?.id;
        }
        RaceStep::RunA | RaceStep::RunB => {
            let at = usize::from(step == RaceStep::RunB);
            let ran = library.run_import(ids[at], as_dyn(&fixture.trash())).await;
            let state = ran.map_err(|error| format!("{step:?}: {error}"))?.state;
            if state != ImportState::Settled {
                return Err(format!("{step:?} left the import {state:?}"));
            }
        }
        RaceStep::Lift | RaceStep::Retry => {}
    }
    Ok(())
}

/// Two imports each bring one light of one night, so both form one
/// session; library flat F1 is suggested to it. A answers first (the older
/// seq), B second, both before either starts. Runs `schedule`, then checks
/// the flat against B's answer, the target: at its end (unless B's write is
/// still refused) and once a closing lift and Retry are done.
#[cfg(unix)]
async fn run_schedule(pair: Pair, schedule: Vec<RaceStep>) -> Result<(), String> {
    let (fixture, answered, _) = Box::pin(answer_both(pair)).await;
    let library = Arc::clone(&fixture.library);
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_decisions(&catalog).await;
    let mut lifted = false;
    let mut ids = [answered[0].id, answered[1].id];
    for step in &schedule {
        match step {
            RaceStep::Lift => {
                lift_refusal(&raw).await;
                lifted = true;
            }
            RaceStep::Retry => retry_shown(&library, &ids).await,
            _ => Box::pin(take_step(&fixture, &answered, &mut ids, *step)).await?,
        }
    }
    let sessions = light_sessions(&fixture).await;
    if sessions.len() != 1 || sessions[0].asset_ids.len() != 2 {
        return Err(format!("the premise: one session of both lights: {}", sessions.len()));
    }
    let target = pair.choices()[1];
    let flat_now = light_flat(&library).await;
    let shown = library.import_operation(ids[1]).await.unwrap();
    let held = shown.items.iter().flat_map(|item| &item.answer_refusals).any(offers_retry);
    if !held && !implied(target, &flat_now) {
        return Err(format!("{target:?} is the target, the flat reads {flat_now:?}"));
    }
    // A Later leaves the kind as it was, so only a No or an Accept older
    // than the refused target can be seen to decide in its place.
    let older = pair.choices()[0];
    let decides = older != ImportCalibrationChoice::Later;
    if held && decides && implied(older, &flat_now) && !implied(target, &flat_now) {
        return Err(format!("the older answer decided while the target is refused: {flat_now:?}"));
    }
    if !lifted {
        lift_refusal(&raw).await;
    }
    raw.close().await;
    retry_shown(&library, &ids).await;
    let flat_now = light_flat(&library).await;
    if !implied(target, &flat_now) {
        return Err(format!("closed: {target:?} is the target, the flat reads {flat_now:?}"));
    }
    // Only the target's refusal can ever be retried.
    for import in &ids[..1] {
        let shown = library.import_operation(*import).await.unwrap();
        if shown.items.iter().flat_map(|item| &item.answer_refusals).any(offers_retry) {
            return Err("the older answer offers a Retry".to_owned());
        }
    }
    Ok(())
}

// PR-justified: two overlapping imports must end at the newer answer in every order, ordinary concurrency under ADR-0010; nightly is too late for a stale answer applied.
/// #2407 r13 proof: every order of start A, start B, run A, run B, lift the
/// refusal and Retry, for (No, Later), (No, Accept) and (Later, Accept),
/// ends at the newer answer, the target.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn every_schedule_of_two_answers_ends_at_the_newer_one() {
    let mut runs = tokio::task::JoinSet::new();
    let gate = Arc::new(tokio::sync::Semaphore::new(8));
    let mut count = 0;
    for (pair_at, pair) in
        [Pair::NoLater, Pair::NoAccept, Pair::LaterAccept].into_iter().enumerate()
    {
        for (at, schedule) in schedules().into_iter().enumerate() {
            // Sampled lane: every 45th schedule under one pair each, 12 of
            // the 540 runs. The full product runs when PV_EXHAUSTIVE is set.
            if !support::exhaustive() && at % 45 != pair_at * 15 {
                continue;
            }
            count += 1;
            let gate = Arc::clone(&gate);
            runs.spawn(async move {
                let _permit = gate.acquire_owned().await.unwrap();
                let shown = format!("{pair:?} {schedule:?}");
                (shown, Box::pin(run_schedule(pair, schedule)).await)
            });
        }
    }
    // The six steps have 180 orders. The sampled lane runs 4 under each pair.
    let expected = if support::exhaustive() { 3 * 180 } else { 12 };
    assert_eq!(count, expected, "every schedule of the six steps");
    let mut failed = Vec::new();
    while let Some(done) = runs.join_next().await {
        let (shown, result) = done.unwrap();
        if let Err(why) = result {
            failed.push(format!("{shown}: {why}"));
        }
    }
    failed.sort();
    assert!(failed.is_empty(), "{} of {count} schedules:\n{}", failed.len(), failed.join("\n"));
}

// ── Astra's r12 probes (review-2407-r12.md), as schedules ──

/// r12 finding 1: an older No never overrides a newer refused Accept.
#[cfg(unix)]
#[tokio::test]
async fn astra_r12_an_older_no_never_overrides_a_newer_refused_accept() {
    use RaceStep::{Lift, Retry, RunA, RunB, StartA, StartB};
    let ran = Box::pin(run_schedule(Pair::NoAccept, vec![StartA, StartB, RunB, RunA, Lift, Retry]));
    ran.await.unwrap();
}

/// r12 finding 2: once both finish, the later answer decides, whenever
/// either import started.
#[cfg(unix)]
#[tokio::test]
async fn astra_r12_start_timing_never_decides_no_versus_later() {
    use RaceStep::{Lift, Retry, RunA, RunB, StartA, StartB};
    for schedule in [
        vec![Lift, StartA, StartB, RunA, RunB, Retry],
        vec![Lift, StartA, RunA, StartB, RunB, Retry],
    ] {
        Box::pin(run_schedule(Pair::NoLater, schedule)).await.unwrap();
    }
}

/// r12 finding 3: a refusal a later answer outranks offers no Retry.
#[cfg(unix)]
#[tokio::test]
async fn astra_r12_an_outranked_refusal_offers_no_retry() {
    use RaceStep::{Lift, Retry, RunA, RunB, StartA, StartB};
    let ran = Box::pin(run_schedule(Pair::NoLater, vec![StartA, RunA, StartB, RunB, Lift, Retry]));
    ran.await.unwrap();
}

// ── #2407 r13: a user's decision is in the one sequence space ──

/// The decision the user makes on the flat in a decided schedule, and what
/// the flat reads once it is the target.
#[cfg(unix)]
async fn user_decides(library: &Library, pair: Pair, f1: Option<InputRef>) -> Result<(), String> {
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = sessions.first().ok_or("a light session")?.session.id;
    let status =
        library.catalog().session_calibration(session, InventoryProbe::default()).await.unwrap();
    let generation = status.calibration.generation;
    let done = match (pair, f1) {
        (Pair::NoLater, Some(input)) => library
            .reassign_calibration(session, InputKind::Flat, input, generation, None)
            .await
            .map(drop),
        _ => library
            .catalog()
            .decline_calibration(&[(session, generation)], InputKind::Flat)
            .await
            .map(drop),
    };
    done.map_err(|error| format!("Decide: {error}"))
}

#[cfg(unix)]
fn user_implied(pair: Pair, flat: &PinState) -> bool {
    match pair {
        Pair::NoLater => matches!(flat, PinState::Pinned { origin: PinOrigin::Reassigned, .. }),
        Pair::NoAccept | Pair::LaterAccept => {
            matches!(flat, PinState::Declined { origin: DeclineOrigin::User })
        }
    }
}

/// Two answered imports and the user's own decision on the session, made
/// once either import has run: the decision is the newest entry, so every
/// order of the steps ends at it.
#[cfg(unix)]
async fn run_decided(pair: Pair, schedule: Vec<RaceStep>) -> Result<(), String> {
    let (fixture, answered, f1) = Box::pin(answer_both(pair)).await;
    let library = Arc::clone(&fixture.library);
    let mut ids = [answered[0].id, answered[1].id];
    for step in &schedule {
        match step {
            // `Retry` stands for the user's decision here.
            RaceStep::Retry => user_decides(&library, pair, f1).await?,
            _ => Box::pin(take_step(&fixture, &answered, &mut ids, *step)).await?,
        }
    }
    let flat_now = light_flat(&library).await;
    if !user_implied(pair, &flat_now) {
        return Err(format!("the user's decision is the target, the flat reads {flat_now:?}"));
    }
    Ok(())
}

// PR-justified: a user decision made between or after two started imports must end every schedule (named orders kept in the sample); nightly is too late for an overwritten decision.
/// #2407 r13 proof, rule 2: a user's decision newer than both answers ends
/// every order of start A, start B, run A, run B and the decision (made once
/// a run has formed the session), for each pair of answers.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_newer_user_decision_ends_every_schedule() {
    use RaceStep::{Retry, RunA, RunB, StartA, StartB};
    let orders: Vec<Vec<RaceStep>> = schedules()
        .into_iter()
        .filter(|order| order[0] == RaceStep::Lift)
        .map(|order| order.into_iter().filter(|step| *step != RaceStep::Lift).collect::<Vec<_>>())
        .filter(|order| {
            let decided = order.iter().position(|step| *step == RaceStep::Retry).unwrap();
            order[..decided].iter().any(|step| matches!(step, RaceStep::RunA | RaceStep::RunB))
        })
        .collect();
    let named = [
        vec![StartA, StartB, RunA, Retry, RunB],
        vec![StartA, StartB, RunB, Retry, RunA],
        vec![StartA, StartB, RunA, RunB, Retry],
    ];
    for order in &named {
        assert!(orders.contains(order), "{order:?} is one of the orders");
    }
    let mut runs = tokio::task::JoinSet::new();
    // Each run holds a catalog and its files open: a few at a time.
    let gate = Arc::new(tokio::sync::Semaphore::new(4));
    let mut count = 0;
    for pair in [Pair::NoLater, Pair::NoAccept, Pair::LaterAccept] {
        for (at, order) in orders.iter().enumerate() {
            // Sampled lane: both imports started, the user's decision between
            // the two runs (in each order of the runs), the decision after both
            // runs, and every 6th order, each under every pair.
            if !support::exhaustive() && at % 6 != 0 && !named.contains(order) {
                continue;
            }
            count += 1;
            let order = order.clone();
            let gate = Arc::clone(&gate);
            runs.spawn(async move {
                let _permit = gate.acquire_owned().await.unwrap();
                let shown = format!("{pair:?} {order:?}");
                (shown, Box::pin(run_decided(pair, order)).await)
            });
        }
    }
    let mut failed = Vec::new();
    while let Some(done) = runs.join_next().await {
        let (shown, result) = done.unwrap();
        if let Err(why) = result {
            failed.push(format!("{shown}: {why}"));
        }
    }
    failed.sort();
    assert!(failed.is_empty(), "{} of {count} schedules:\n{}", failed.len(), failed.join("\n"));
}

/// #2407 r13 proof, rule 2 the other way: an answer given after the user's
/// decision outranks it, whatever it asks.
#[cfg(unix)]
#[tokio::test]
async fn a_newer_answer_outranks_an_older_user_decision() {
    for choice in [
        ImportCalibrationChoice::No,
        ImportCalibrationChoice::Later,
        ImportCalibrationChoice::Accept,
    ] {
        let fixture = Fixture::new().await;
        flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
        index_captures(&fixture).await;
        let library = Arc::clone(&fixture.library);
        let trash = fixture.trash();
        // A first import forms the session; the user then reassigns its
        // flat (for a later No) or declines it (for a Later or an Accept).
        let card = fixture.temp.path().join("share").join("a");
        light(&card.join("ha_a.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
        let preview = preview_of(&fixture, &card).await;
        let f1 = suggested_flat(&preview.sessions[0]).input_id.unwrap();
        let f1 = library.catalog().current_input(f1).await.unwrap();
        let started = library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
        library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
        let pair =
            if choice == ImportCalibrationChoice::No { Pair::NoLater } else { Pair::NoAccept };
        user_decides(&library, pair, f1).await.unwrap();
        // Then an answer in a second import's review, given after it.
        let card = fixture.temp.path().join("share").join("b");
        light(&card.join("ha_b.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
        let preview = preview_of(&fixture, &card).await;
        let session = &preview.sessions[0];
        let shown = (choice == ImportCalibrationChoice::Accept).then(|| suggested_flat(session));
        let answered = library
            .choose_import_calibration(
                preview.id,
                preview.revision,
                session.items[0],
                InputKind::Flat,
                Some(choice),
                shown.as_ref(),
            )
            .await
            .unwrap();
        let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
        let ran = library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
        assert_eq!(ran.state, ImportState::Settled, "{choice:?}");
        let flat_now = light_flat(&library).await;
        let ends = match choice {
            ImportCalibrationChoice::No => {
                matches!(flat_now, PinState::Declined { origin: DeclineOrigin::User })
            }
            ImportCalibrationChoice::Later => !matches!(
                flat_now,
                PinState::Declined { .. } | PinState::Pinned { origin: PinOrigin::Reassigned, .. }
            ),
            ImportCalibrationChoice::Accept => matches!(flat_now, PinState::Pinned { .. }),
        };
        assert!(ends, "{choice:?} after the user's decision: the flat reads {flat_now:?}");
    }
}

/// #2407 r2 merge with #2404, the guard's one loosening: an answer reaches a
/// library session its lights rejoined only while this import holds it. The
/// second import's No on the session its light rejoined, replayed once the
/// import no longer holds it, is refused and left unapplied on its item;
/// the session's flat is not written.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_on_a_rejoined_session_this_import_does_not_hold_is_refused() {
    use platevault_core::import::AnswerState;
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let trash = fixture.trash();
    // A first import forms the session, with no answer.
    let card = fixture.temp.path().join("share").join("a");
    light(&card.join("ha_a.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = preview_of(&fixture, &card).await;
    let started = library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
    library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
    // A second import's light rejoins it, with No flats.
    let card = fixture.temp.path().join("share").join("b");
    light(&card.join("ha_b.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
    let preview = preview_of(&fixture, &card).await;
    let no = Some(ImportCalibrationChoice::No);
    let seq = preview.sessions[0].items[0];
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
    let done = library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (session_id, applied) = session_flat(&fixture).await;
    assert!(
        matches!(applied.flat, PinState::Declined { .. }),
        "premise: held while it ran, the No reached the rejoined session: {:?}",
        applied.flat
    );

    // The No not applied yet, the import Interrupted and holding nothing.
    let mut conn = raw_catalog(&fixture).await;
    let id = done.id.to_string();
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = 'unresolved', input_session_id = NULL, \
         input_master_id = NULL, input_revision = NULL, pin = '{\"state\":\"unresolved\"}' \
         WHERE session_id = ?1 AND kind = 'flat'",
    )
    .bind(session_id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("DROP TRIGGER import_answer_outcomes_never_removed")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM import_answer_outcomes WHERE answer_seq IN \
         (SELECT seq FROM import_answers WHERE op_id = ?1)",
    )
    .bind(&id)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("DELETE FROM session_holds WHERE op_id = ?1")
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE import_operations SET state = 'interrupted', settled_at = NULL WHERE id = ?1",
    )
    .bind(&id)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let reopened = Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
    let (_, now) = session_flat(&fixture).await;
    assert!(matches!(now.flat, PinState::Unresolved), "not written: {:?}", now.flat);
    let statuses = reopened.import_answer_statuses(done.id).await.unwrap();
    let states: Vec<AnswerState> =
        statuses.iter().flat_map(|status| status.sessions.iter().map(|s| s.state)).collect();
    assert_eq!(states, [AnswerState::Refused], "{statuses:?}");
    assert_eq!(
        unapplied(&fixture, done.id, "ha_b.fits").await,
        [ImportDecisionKind::Calibration { input: InputKind::Flat }]
    );
}

/// #2407 r2 merge with #2404, ruling C: the user's Retry of a settled
/// import's refused answer reaches the session its light rejoined, but never
/// while another job holds it. B's Accept is refused, both imports settle,
/// the refusal lifts; with another job holding the session the Retry is
/// refused again and the flat is not written; once that hold is gone the
/// same Retry applies.
#[cfg(unix)]
#[tokio::test]
async fn a_retry_on_a_rejoined_session_another_job_holds_is_refused() {
    use RaceStep::{RunA, RunB, StartA, StartB};
    let (fixture, answered, _) = Box::pin(answer_both(Pair::NoAccept)).await;
    let library = Arc::clone(&fixture.library);
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_decisions(&catalog).await;
    let mut ids = [answered[0].id, answered[1].id];
    for step in [StartA, RunA, StartB, RunB] {
        Box::pin(take_step(&fixture, &answered, &mut ids, step)).await.unwrap();
    }
    lift_refusal(&raw).await;
    let refused = |library: Arc<Library>, id: Uuid| async move {
        let shown = library.import_operation(id).await.unwrap();
        shown.items.iter().flat_map(|item| &item.answer_refusals).any(offers_retry)
    };
    assert!(refused(Arc::clone(&library), ids[1]).await, "premise: B's Accept is refused");
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "premise: B's light rejoined A's session");
    let session = sessions[0].id.to_string();

    // Another job holds the session.
    sqlx::query("INSERT INTO session_holds (session_id, op_id) VALUES (?1, ?2)")
        .bind(&session)
        .bind(ids[0].to_string())
        .execute(&raw)
        .await
        .unwrap();
    retry_shown(&library, &ids[1..]).await;
    let flat_now = light_flat(&library).await;
    assert!(!matches!(flat_now, PinState::Pinned { .. }), "not written: {flat_now:?}");
    assert!(refused(Arc::clone(&library), ids[1]).await, "still refused, Retry offered");

    // Control: the hold gone, the same Retry applies.
    sqlx::query("DELETE FROM session_holds WHERE session_id = ?1")
        .bind(&session)
        .execute(&raw)
        .await
        .unwrap();
    raw.close().await;
    retry_shown(&library, &ids[1..]).await;
    let flat_now = light_flat(&library).await;
    assert!(matches!(flat_now, PinState::Pinned { .. }), "applied: {flat_now:?}");
}

/// #2407 r2 merge with #2404, ruling G: an answer reaches a session its
/// lights rejoined only when every other member is a frame another import
/// indexed. A session a scan formed is refused, fail closed: the import's No
/// leaves its flat as it was and is recorded unapplied on the item.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_on_a_rejoined_scan_formed_session_is_refused() {
    use platevault_core::import::AnswerState;
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.captures.join("ha_scan.fits"), Some("NGC7000"), "Ha", "2026-04-12T21:50:00");
    index_captures(&fixture).await;
    assert_eq!(light_sessions(&fixture).await.len(), 1, "premise: a scan formed the session");
    let card = fixture.temp.path().join("share").join("b");
    light(&card.join("ha_b.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
    let preview = preview_of(&fixture, &card).await;
    let no = Some(ImportCalibrationChoice::No);
    let seq = preview.sessions[0].items[0];
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
    let done = library.run_import(started.unwrap().id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "premise: the light rejoined the scan's session");
    let (_, now) = session_flat(&fixture).await;
    assert!(!matches!(now.flat, PinState::Declined { .. }), "not written: {:?}", now.flat);
    let statuses = library.import_answer_statuses(done.id).await.unwrap();
    let states: Vec<AnswerState> =
        statuses.iter().flat_map(|status| status.sessions.iter().map(|s| s.state)).collect();
    assert_eq!(states, [AnswerState::Refused], "{statuses:?}");
    assert_eq!(
        unapplied(&fixture, done.id, "ha_b.fits").await,
        [ImportDecisionKind::Calibration { input: InputKind::Flat }]
    );
}

/// A solver that answers one fixed angle and counts its calls.
struct FixedAngle {
    angle: f64,
    calls: std::sync::atomic::AtomicUsize,
}

impl platevault_core::solver::Solver for FixedAngle {
    fn solve(
        &self,
        request: &platevault_core::solver::SolveRequest,
    ) -> Result<platevault_core::solver::SolveSolution, platevault_core::solver::SolveError> {
        use platevault_core::solver::{Parity, SolveSolution};
        self.calls.fetch_add(1, Ordering::Relaxed);
        request.validate()?;
        Ok(SolveSolution {
            ra_deg: 0.0,
            dec_deg: 0.0,
            pixel_scale_arcsec_per_px: 1.0,
            rotation_deg: self.angle,
            parity: Parity::Normal,
            field_size_deg: None,
            solver_id: "fixed".into(),
            match_count: Some(30),
            confidence: Some(1.0),
        })
    }
}

/// Import solves a light that has no sky angle, keeps the header angle of one
/// that has it, and never solves a calibration frame (astro_plan-z463y).
#[tokio::test]
async fn import_solves_only_lights_without_a_sky_angle() {
    let fixture = Fixture::new().await;
    let solver =
        Arc::new(FixedAngle { angle: 200.0, calls: std::sync::atomic::AtomicUsize::default() });
    fixture.library.set_plate_solver(Some(solver.clone()));
    let optics = [("RA", "83.8"), ("DEC", "-5.4"), ("FOCALLEN", "500"), ("XPIXSZ", "3.76")];
    let with = |name: &str, extra: &[(&str, &str)]| {
        let mut keywords = vec![
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-04-12T22:00:00'"),
            ("INSTRUME", CAMERA),
            ("OBJECT", "'M42'"),
        ];
        keywords.extend_from_slice(&optics);
        keywords.extend_from_slice(extra);
        frame(&fixture.card.join(name), &keywords);
    };
    with("unsolved.fits", &[]);
    with("header.fits", &[("OBJCTROT", "42")]);
    dark(&fixture.card.join("dark.fits"), "2026-04-12T21:00:00");

    let preview = fixture.preview().await;
    let trash = fixture.trash();
    fixture.run(&preview, ImportMode::Copy, &trash).await;

    // The solve runs after the import returns; wait for the angle to land.
    let mut angles = Vec::new();
    for _ in 0..100 {
        let lights = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
        angles = lights.iter().map(|asset| asset.effective.sky_rotation_deg).collect();
        angles.sort_by(|a: &Option<f64>, b| a.partial_cmp(b).unwrap());
        if angles == [Some(42.0), Some(200.0)] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(angles, [Some(42.0), Some(200.0)], "header angle kept, missing one solved");
    assert_eq!(solver.calls.load(Ordering::Relaxed), 1, "one light needed a solve");
}

/// The setting turns the automatic solve off; the frame stays unknown.
#[tokio::test]
async fn import_does_not_solve_when_the_setting_is_off() {
    let fixture = Fixture::new().await;
    let solver =
        Arc::new(FixedAngle { angle: 200.0, calls: std::sync::atomic::AtomicUsize::default() });
    fixture.library.set_plate_solver(Some(solver.clone()));
    let record = fixture.library.workflow_settings().await.unwrap();
    let mut settings = record.settings;
    settings.plate_solve.auto = false;
    fixture.library.save_workflow_settings(record.revision, &settings).await.unwrap();
    let keywords = [
        ("IMAGETYP", "'LIGHT'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-04-12T22:00:00'"),
        ("INSTRUME", CAMERA),
        ("OBJECT", "'M42'"),
        ("RA", "83.8"),
        ("DEC", "-5.4"),
        ("FOCALLEN", "500"),
        ("XPIXSZ", "3.76"),
    ];
    frame(&fixture.card.join("unsolved.fits"), &keywords);

    let preview = fixture.preview().await;
    let trash = fixture.trash();
    fixture.run(&preview, ImportMode::Copy, &trash).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let lights = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].effective.sky_rotation_deg, None);
    assert_eq!(solver.calls.load(Ordering::Relaxed), 0);
}
