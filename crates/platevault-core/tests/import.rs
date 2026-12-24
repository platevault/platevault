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
#[cfg(unix)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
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
    item.destination_path.as_ref().map_or_default(NativePath::display)
}

fn reason_code(item: &ImportItem) -> Option<ReasonCode> {
    item.reason.as_ref().map(|reason| reason.code)
}

/// Appends one block to the growing frame; the import's between-checks seam.
fn grow(root: &Path) {
    let mut file = fs::OpenOptions::new().append(true).open(root.join("light_002.fits")).unwrap();
    file.write_all(&[0; 2880]).unwrap();
    file.sync_all().unwrap();
}

#[cfg(unix)]
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

/// Bring the share back, once it was dropped.
#[cfg(unix)]
fn return_card(root: &Path) {
    let away = root.with_file_name("card (unmounted)");
    if away.exists() {
        fs::rename(away, root).unwrap();
    }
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

/// The error inside any path or identity scope.
#[cfg(unix)]
fn unscoped(error: &LibraryError) -> &LibraryError {
    match error {
        LibraryError::Context { error, .. } => unscoped(error),
        other => other,
    }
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

include!("import/helpers_01.rs");

include!("import/helpers_02.rs");

include!("import/helpers_03.rs");

include!("import/helpers_04.rs");

#[path = "import/part_01.rs"]
mod part_01;

#[path = "import/part_02.rs"]
mod part_02;

#[path = "import/part_03.rs"]
mod part_03;

#[path = "import/part_04.rs"]
mod part_04;

#[path = "import/part_05.rs"]
mod part_05;

#[path = "import/part_06.rs"]
mod part_06;

#[path = "import/part_07.rs"]
mod part_07;
