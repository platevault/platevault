// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! New-capture discovery over real temp folders, the real OS watcher and a
//! real catalog (bead astro-plan-ef440).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};
use fs_inventory::artifact_watcher::{ArtifactEventKind, ArtifactFileEvent, TreeWatch};
use persistence_library::{ArchiveDraft, TrashedFrame};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    CaptureWatch, Gate, NewCaptureCount, Observed, OsProbe, RootProbe, Settings, Watched,
    WatchedRoot, SHUTDOWN_GRACE,
};
use crate::inventory::{self, Entry, Listing, RootRefusal, RootStamp};
use crate::library::{fixtures, Library};
use crate::scan_support::scan_to_end;
use crate::{
    ArchiveMoveOutcome, EntryEvidence, EntryKind, ItemReason, LibraryError, Location, LocationRole,
    NativePath, ObservationFingerprint, PathSensitivity, ReasonCode, ScanState, StorageItemDraft,
    TransferDestination,
};

/// Ticks short enough for tests; the OS watcher, walks and shutdown grace are
/// real.
const FAST: Settings = Settings {
    debounce: Duration::from_millis(50),
    sweep: Duration::from_millis(200),
    capacity: 1024,
    grace: SHUTDOWN_GRACE,
    removal_wait: Duration::from_millis(200),
};

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    library: Arc<Library>,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_path_buf();
    let library = Library::open(&base.join("catalog.sqlite"), None).await.unwrap();
    Fixture { _dir: dir, base, library }
}

async fn captures(library: &Arc<Library>, root: &Path) -> Location {
    fs::create_dir_all(root).unwrap();
    library
        .register_location(NativePath::from_path(root), "Captures".into(), LocationRole::Captures)
        .await
        .unwrap()
}

fn frame(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fixtures::fits(path, &[("IMAGETYP", "'Light Frame'"), ("FILTER", "'Ha'"), ("EXPTIME", "300")])
        .unwrap();
}

fn watch(library: &Arc<Library>) -> CaptureWatch {
    CaptureWatch::start_with(library, FAST, Arc::new(OsProbe))
}

fn new_files(counts: &[NewCaptureCount], id: Uuid) -> Option<u64> {
    counts.iter().find(|count| count.location_id == id).map(|count| count.new_files)
}

/// The counts once `done` accepts them.
async fn until(
    watch: &CaptureWatch,
    done: impl Fn(&[NewCaptureCount]) -> bool,
) -> Vec<NewCaptureCount> {
    until_wanting(watch, "a matching state", done).await
}

/// [`until`], naming what it waits for in the failure message.
async fn until_wanting(
    watch: &CaptureWatch,
    wanted: &str,
    done: impl Fn(&[NewCaptureCount]) -> bool,
) -> Vec<NewCaptureCount> {
    let mut counts = watch.subscribe();
    let reached = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            {
                let now = counts.borrow_and_update();
                if done(&now) {
                    return now.clone();
                }
            }
            counts.changed().await.expect("discovery keeps running");
        }
    })
    .await;
    reached.unwrap_or_else(|_| panic!("counts never reached {wanted}; last {:?}", watch.counts()))
}

async fn count_is(watch: &CaptureWatch, id: Uuid, expected: u64) -> Vec<NewCaptureCount> {
    until_wanting(watch, &format!("{expected} new files"), |counts| {
        new_files(counts, id) == Some(expected)
    })
    .await
}

/// Wait until the location's count is `new_files` and live: a walk that
/// reconciles the count after a restart of its watcher has ended.
async fn live_count_is(watch: &CaptureWatch, id: Uuid, new_files: u64) {
    let live = [NewCaptureCount { location_id: id, new_files, live: true }];
    until_wanting(watch, &format!("{new_files} live"), |counts| counts == live).await;
}

/// Wait until `holds`, checking every few milliseconds.
async fn eventually(what: &str, holds: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never: {what}"));
}

fn walks(watch: &CaptureWatch) -> usize {
    watch.observed().walks.load(Ordering::SeqCst)
}

fn watchers(watch: &CaptureWatch) -> usize {
    watch.observed().watchers.load(Ordering::SeqCst)
}

/// Wait until discovery holds `held` OS watchers.
async fn watchers_are(watch: &CaptureWatch, held: usize) {
    eventually(&format!("{held} watchers held"), || watchers(watch) == held).await;
}

fn sweeps(observed: &Observed) -> &AtomicUsize {
    &observed.sweeps
}

fn drains(observed: &Observed) -> &AtomicUsize {
    &observed.drains
}

/// Wait until `ticks` more ticks of the kind `counter` counts started and
/// ended after this call, their counts published. Ticks of every kind run
/// one after another, so a tick has ended, and its counts are published,
/// once the next one started.
async fn after(watch: &CaptureWatch, counter: fn(&Observed) -> &AtomicUsize, ticks: usize) {
    let counter = counter(watch.observed());
    let mark = counter.load(Ordering::SeqCst);
    eventually(&format!("{ticks} more ticks"), || counter.load(Ordering::SeqCst) > mark + ticks)
        .await;
}

/// Wait until a call waits at `gate`.
async fn holding(gate: &Gate) {
    eventually("a call waits at the gate", || gate.held()).await;
}

/// Opens a gate when dropped, so a failing test never leaves a thread
/// waiting at it.
struct Opens<'a>(&'a Gate);

impl Drop for Opens<'_> {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// The OS probe, counting how often discovery touches the root; its root
/// `stat`s and its listings wait at their gates. The next watchers it starts
/// can fail or leave a folder unwatched, at once; the healthy ones after
/// them wait at their gate.
#[derive(Default)]
struct Probe {
    stats: AtomicUsize,
    validations: AtomicUsize,
    stat_gate: Gate,
    list_gate: Gate,
    watch_gate: Gate,
    /// Watchers started, or failed to.
    watches: AtomicUsize,
    /// How many of the next watchers fail to start, as when Linux has no
    /// inotify instance left.
    failing: AtomicUsize,
    /// How many of the next watchers start with a folder a walk lists (the
    /// root) refused.
    partial: AtomicUsize,
    /// A folder, with a frame, that the next watcher start creates after it
    /// listed the tree and before it registered it: neither listed nor
    /// reported, as one created in that window on a slow tree is.
    late: Mutex<Option<PathBuf>>,
    /// A folder every watcher start reports refused, as Windows refuses
    /// `System Volume Information`.
    refused: Mutex<Option<PathBuf>>,
    /// How many of the next validations cannot observe the root, as when a
    /// volume query fails once.
    unobserved: AtomicUsize,
    /// Whether the watchers it starts deliver no event while they watch, as
    /// when a folder becomes readable without one.
    deaf: AtomicBool,
    /// Events the test sends, delivered by the next watcher it starts in
    /// place of the OS's.
    feed: Mutex<Option<tokio::sync::mpsc::Receiver<ArtifactFileEvent>>>,
    /// How many paths that live events named were read below a root.
    entries: AtomicUsize,
    /// Run once just before the lookup of a path a live event named reads
    /// the metadata of the given path; its error is that read's error, as a
    /// share's brief I/O error is.
    before_stat: Mutex<Option<StatHook>>,
    /// Canonical paths resolved, or failed to.
    canonicals: AtomicUsize,
    /// How many of the next canonical paths cannot be resolved, as when a
    /// linked folder above the root briefly cannot be read.
    uncanonical: AtomicUsize,
}

/// A path, and what to do just before its metadata is read.
type StatHook = (PathBuf, Box<dyn FnOnce() -> std::io::Result<()> + Send>);

/// Take one from `counter` unless it is zero.
fn take_one(counter: &AtomicUsize) -> bool {
    counter.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1)).is_ok()
}

/// Discovery of `library` through `probe`.
fn probed(library: &Arc<Library>, probe: &Arc<Probe>) -> CaptureWatch {
    CaptureWatch::start_with(library, FAST, Arc::clone(probe) as Arc<dyn RootProbe>)
}

impl RootProbe for Probe {
    fn stamp(&self, root: &Path) -> Option<RootStamp> {
        self.stats.fetch_add(1, Ordering::SeqCst);
        self.stat_gate.pass();
        OsProbe.stamp(root)
    }

    fn validate(&self, location: &Location) -> Result<(), RootRefusal> {
        self.validations.fetch_add(1, Ordering::SeqCst);
        if take_one(&self.unobserved) {
            let error = LibraryError::IdentityConflict("volume query timed out".into());
            return Err(RootRefusal::Unobserved(error));
        }
        OsProbe.validate(location)
    }

    fn watch(&self, root: &Utf8Path, capacity: usize) -> Result<TreeWatch, String> {
        self.watches.fetch_add(1, Ordering::SeqCst);
        if take_one(&self.failing) {
            return Err("inotify_init: too many open files".into());
        }
        let mut started = if take_one(&self.partial) {
            let mut started = OsProbe.watch(root, capacity)?;
            started.refused.push(root.as_std_path().to_path_buf());
            started
        } else {
            self.watch_gate.pass();
            let late = self.late.lock().unwrap().take();
            if let Some(late) = late {
                frame(&late.join("Ha_late.fits"));
                let mut started = OsProbe.watch(root, capacity)?;
                started.folders.retain(|listed| *listed != late);
                started
            } else {
                OsProbe.watch(root, capacity)?
            }
        };
        let refused = self.refused.lock().unwrap().clone();
        started.refused.extend(refused);
        if self.deaf.load(Ordering::SeqCst) {
            // The watcher still holds its folders; its events go nowhere.
            started.events = tokio::sync::mpsc::channel(1).1;
        }
        if let Some(fed) = self.feed.lock().unwrap().take() {
            started.events = fed;
        }
        Ok(started)
    }

    fn list(
        &self,
        root: &Path,
        stamp: RootStamp,
        canceled: &AtomicBool,
    ) -> Result<Listing, LibraryError> {
        self.list_gate.pass();
        OsProbe.list(root, stamp, canceled)
    }

    fn entry(&self, root: &Path, stamp: RootStamp, relative: &Path) -> Entry {
        self.entries.fetch_add(1, Ordering::SeqCst);
        inventory::entry_at_with(root, stamp, relative, |path| {
            let hook = {
                let mut hook = self.before_stat.lock().unwrap();
                hook.take_if(|(at, _)| *at == path)
            };
            if let Some((_, run)) = hook {
                run()?;
            }
            fs::symlink_metadata(path)
        })
    }

    fn canonical(&self, root: &Path) -> std::io::Result<PathBuf> {
        self.canonicals.fetch_add(1, Ordering::SeqCst);
        if take_one(&self.uncanonical) {
            return Err(std::io::Error::other("a linked folder above the root did not answer"));
        }
        OsProbe.canonical(root)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_copied_into_an_online_location_are_counted_without_a_rescan() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    for name in ["Ha_001.fits", "Ha_002.fits", "Ha_003.xisf"] {
        if name.ends_with("xisf") {
            fixtures::xisf(&root.join(name), &[("IMAGETYP", "Light Frame")]).unwrap();
        } else {
            frame(&root.join(name));
        }
    }
    fs::write(root.join("notes.txt"), b"not a frame").unwrap();

    let counts = count_is(&watch, location.id, 3).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 3, live: true }]);
    assert_eq!(walks(&watch), 1, "live events, no rescan");
    let indexed = fx.library.catalog().location_recorded_paths(location.id).await.unwrap();
    assert!(indexed.is_empty(), "discovery writes nothing to the catalog");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_added_while_the_app_was_closed_are_counted_at_the_next_start() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("2026-10-12/Ha_001.fits"));
    let first = watch(&fx.library);
    count_is(&first, location.id, 1).await;
    first.shutdown().await;

    frame(&root.join("2026-10-13/Ha_001.fits"));
    frame(&root.join("2026-10-13/Ha_002.fits"));

    let next = watch(&fx.library);
    count_is(&next, location.id, 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_seen_by_the_walk_and_the_watcher_counts_once() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    frame(&root.join("M\u{e9}ridien.fits"));

    let watch = watch(&fx.library);
    // Rewritten while the start-up walk may still run: both see it.
    frame(&root.join("Ha_001.fits"));
    count_is(&watch, location.id, 2).await;

    // Written again, and renamed in case only, after the walk. The frame
    // written after them counts once their events were applied, and the
    // new spelling is the one counted.
    frame(&root.join("Ha_001.fits"));
    fs::rename(root.join("Ha_001.fits"), root.join("ha_001.fits")).unwrap();
    frame(&root.join("Ha_002.fits"));
    count_is(&watch, location.id, 3).await;
    fs::remove_file(root.join("ha_001.fits")).unwrap();
    count_is(&watch, location.id, 2).await;

    // The decomposed spelling is the same file exactly where the indexer's
    // name comparison says so: there, removing the composed spelling removes
    // the only file both name.
    let volume = &location.identity.volume;
    let composed = NativePath::from_path(Path::new("M\u{e9}ridien.fits"));
    let decomposed = NativePath::from_path(Path::new("Me\u{301}ridien.fits"));
    let expected = if composed.same_on(&decomposed, volume) { 2 } else { 3 };
    frame(&root.join("Me\u{301}ridien.fits"));
    count_is(&watch, location.id, expected).await;
    fs::remove_file(root.join("M\u{e9}ridien.fits")).unwrap();
    count_is(&watch, location.id, expected - 1).await;
    assert_eq!(walks(&watch), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_removed_or_renamed_before_import_leaves_the_count() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;
    for name in ["a.fits", "b.fits", "c.fits"] {
        frame(&root.join(name));
    }
    count_is(&watch, location.id, 3).await;

    fs::remove_file(root.join("a.fits")).unwrap();
    count_is(&watch, location.id, 2).await;
    // A rename is a removal plus an addition. The frame written after it
    // counts once both were applied, and the new name is the one counted.
    fs::rename(root.join("b.fits"), root.join("b-renamed.fits")).unwrap();
    frame(&root.join("d.fits"));
    count_is(&watch, location.id, 3).await;
    fs::remove_file(root.join("b-renamed.fits")).unwrap();
    count_is(&watch, location.id, 2).await;
    fs::rename(root.join("c.fits"), root.join("c.fits.bak")).unwrap();
    count_is(&watch, location.id, 1).await;

    // A frame moved in from outside the root is a live event, not a rescan.
    let walked = walks(&watch);
    frame(&fx.base.join("outside/e.fits"));
    fs::rename(fx.base.join("outside/e.fits"), root.join("e.fits")).unwrap();
    count_is(&watch, location.id, 2).await;
    assert_eq!(walks(&watch), walked, "a file moved in is counted live");

    // A night folder moved in brings frames no live event names: the watcher
    // asks for a rescan (as for an OS watcher error), which walks again.
    let staged = fx.base.join("staged night");
    frame(&staged.join("f.fits"));
    frame(&staged.join("g.fits"));
    fs::rename(&staged, root.join("2026-10-14")).unwrap();
    count_is(&watch, location.id, 4).await;
    assert!(walks(&watch) > walked, "the new folder walked again");
    // Removing the folder removes what it held.
    fs::remove_dir_all(root.join("2026-10-14")).unwrap();
    count_is(&watch, location.id, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn indexed_files_leave_the_count() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    frame(&root.join("Ha_002.fits"));
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 2).await;

    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    count_is(&watch, location.id, 0).await;
    frame(&root.join("Ha_003.fits"));
    count_is(&watch, location.id, 1).await;
}

/// The frames whose records [`vacate_and_refill`] vacates: two the OS Trash
/// takes, recorded Trashed, and two that leave the drive, recorded Missing.
const TRASHED: [&str; 2] = ["Ha_001.fits", "Ha_002.fits"];
const MISSING: [&str; 2] = ["Ha_003.fits", "Ha_004.fits"];

/// A frame other than the one [`frame`] writes, written now.
fn other_frame(path: &Path) {
    fixtures::fits(
        path,
        &[("IMAGETYP", "'Light Frame'"), ("FILTER", "'OIII'"), ("EXPTIME", "120")],
    )
    .unwrap();
}

/// Move a file, which keeps its size and modification time, as the OS Trash
/// does, and as putting it back does.
fn move_file(from: &Path, to: &Path) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::rename(from, to).unwrap();
}

/// Where [`vacate`] moves [`TRASHED`] and [`MISSING`]: a stand-in OS Trash,
/// and another drive.
fn bin(fx: &Fixture) -> PathBuf {
    fx.base.join("Trash")
}

fn aside(fx: &Fixture) -> PathBuf {
    fx.base.join("aside")
}

/// Vacate the records of [`MISSING`] and the files of [`TRASHED`], frames
/// indexed at `root`, the root of `location`: the first leave the drive and
/// a scan records them Missing, and the others go to the OS Trash
/// ([`bin`]). Returns the [`TRASHED`] frames as custody records them once
/// the OS Trash took them.
async fn vacate(fx: &Fixture, location: &Location, root: &Path) -> Vec<TrashedFrame> {
    for name in MISSING {
        move_file(&root.join(name), &aside(fx).join(name));
    }
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let assets = fx.library.catalog().location_assets(location.id).await.unwrap();
    let mut trashed = Vec::new();
    for name in TRASHED {
        let relative = NativePath::from_path(Path::new(name));
        let asset = assets.iter().find(|asset| asset.relative_path == relative).unwrap();
        let sha256 = hex::encode(Sha256::digest(fs::read(root.join(name)).unwrap()));
        move_file(&root.join(name), &bin(fx).join(name));
        trashed.push(TrashedFrame { asset_id: asset.id, sha256 });
    }
    trashed
}

/// A frame at the path of a Missing or Trashed record is new unless it is
/// the record's file put back, with the size and modification time the
/// record last observed (bead astro-plan-0rfuw): the start-up walk counts
/// the other frame at one path of each, not the originals put back at the
/// others, and a scan, which returns all four records, leaves none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_start_up_walk_counts_a_frame_at_a_vacated_path_unless_its_file_was_put_back() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    for name in TRASHED.iter().chain(&MISSING) {
        frame(&root.join(name));
    }
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let trashed = vacate(&fx, &location, &root).await;
    fx.library.record_trashed(Uuid::new_v4(), &trashed).await.unwrap();
    other_frame(&root.join(TRASHED[0]));
    other_frame(&root.join(MISSING[0]));
    move_file(&bin(&fx).join(TRASHED[1]), &root.join(TRASHED[1]));
    move_file(&aside(&fx).join(MISSING[1]), &root.join(MISSING[1]));

    let watch = watch(&fx.library);
    count_is(&watch, location.id, 2).await;
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    count_is(&watch, location.id, 0).await;
}

/// As [`the_start_up_walk_counts_a_frame_at_a_vacated_path_unless_its_file_was_put_back`],
/// with every change made while discovery runs, which live events count.
/// A frame written in place of a trashed one before custody recorded the
/// trash is judged again once it did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_event_counts_a_frame_at_a_vacated_path_unless_its_file_was_put_back() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    for name in TRASHED.iter().chain(&MISSING) {
        frame(&root.join(name));
    }
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 4).await;
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    count_is(&watch, location.id, 0).await;

    let trashed = vacate(&fx, &location, &root).await;
    // Written before the trash is recorded: its path still holds a file the
    // catalog holds. The frame at the Missing path, written after it, counts.
    other_frame(&root.join(TRASHED[0]));
    move_file(&aside(&fx).join(MISSING[1]), &root.join(MISSING[1]));
    other_frame(&root.join(MISSING[0]));
    count_is(&watch, location.id, 1).await;

    fx.library.record_trashed(Uuid::new_v4(), &trashed).await.unwrap();
    count_is(&watch, location.id, 2).await;
    move_file(&bin(&fx).join(TRASHED[1]), &root.join(TRASHED[1]));
    // Every event the changes raised was applied: the count stays.
    after(&watch, drains, 3).await;
    assert_eq!(new_files(&watch.counts(), location.id), Some(2));
    assert_eq!(walks(&watch), 1, "live events, no rescan");
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    count_is(&watch, location.id, 0).await;
}

/// A record an archive moved to another location leaves its path, though
/// it was never Missing or Trashed. A frame written there before the move,
/// judged held, is looked up again once the move is announced
/// ([`Library::recorded_paths_changed`]) and counts; the archive's copy,
/// counted while its record had not moved yet, leaves the other count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_moved_away_is_counted_where_it_left_and_not_where_it_went() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let archive_root = fx.base.join("Archive");
    let archive = captures(&fx.library, &archive_root).await;
    let name = TRASHED[0];
    frame(&root.join(name));
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;
    count_is(&watch, archive.id, 0).await;

    // Before the record moves: the copy lands in the archive, the original
    // goes to the OS Trash and another frame takes its path, judged held.
    // The frame written last, at a new path, counts once the events before
    // it were applied.
    fs::copy(root.join(name), archive_root.join(name)).unwrap();
    move_file(&root.join(name), &bin(&fx).join(name));
    other_frame(&root.join(name));
    other_frame(&root.join(MISSING[0]));
    count_is(&watch, location.id, 1).await;
    count_is(&watch, archive.id, 1).await;

    // The record moves to the copy, as `move_asset_record` does.
    let mut catalog = raw_catalog(&fx).await;
    sqlx::query("UPDATE assets SET location_id = ?1 WHERE location_id = ?2")
        .bind(archive.id.to_string())
        .bind(location.id.to_string())
        .execute(&mut catalog)
        .await
        .unwrap();
    fx.library.recorded_paths_changed(location.id);
    fx.library.recorded_paths_changed(archive.id);
    count_is(&watch, location.id, 2).await;
    count_is(&watch, archive.id, 0).await;
    assert_eq!(walks(&watch), 2, "the start-up walks only: no rescan");
}

/// Journal Sessions > Archive of the frame at `name` in `location` to the
/// same path in `archive`, and move its record to the copy there, as the
/// archive does once the copy verified. The move stays unsettled: its
/// original waits at its path to be retired. Returns the storage operation.
async fn archive_in_flight(
    fx: &Fixture,
    location: &Location,
    archive: &Location,
    name: &str,
) -> Uuid {
    let catalog = fx.library.catalog();
    let relative = NativePath::from_path(Path::new(name));
    let assets = catalog.location_assets(location.id).await.unwrap();
    let asset = assets.into_iter().find(|asset| asset.relative_path == relative).unwrap();
    let session: String = sqlx::query_scalar("SELECT session_id FROM assets WHERE id = ?1")
        .bind(asset.id.to_string())
        .fetch_one(&mut raw_catalog(fx).await)
        .await
        .unwrap();
    let original = location.path.to_path_buf().unwrap().join(name);
    let sha256 = hex::encode(Sha256::digest(fs::read(&original).unwrap()));
    let draft = ArchiveDraft {
        session_id: Uuid::parse_str(&session).unwrap(),
        asset: asset.clone(),
        to_location_id: archive.id,
        to_path: relative.clone(),
        links: Vec::new(),
        draft: StorageItemDraft {
            source: EntryEvidence {
                path: NativePath::from_path(&original),
                root: None,
                kind: EntryKind::File,
                fingerprint: ObservationFingerprint {
                    content_sha256: None,
                    ..asset.fingerprint.clone()
                },
                sha256: Some(sha256.clone()),
            },
            relied_on: Vec::new(),
            destination: Some(TransferDestination { root: archive.path.clone(), relative }),
        },
    };
    let storage =
        catalog.begin_sessions_archive(&[draft], crate::ArchiveOriginals::Trash).await.unwrap();
    let copy = ObservationFingerprint { content_sha256: Some(sha256), ..asset.fingerprint };
    catalog.record_archive_repoint(storage, 0, &copy).await.unwrap();
    storage
}

/// An archive moves a frame's record to the verified copy before it retires
/// the original, which waits at its path meanwhile. Discovery holds it there
/// by the size and time the move started from, whether a recount or a
/// start-up walk reads the location in that gap; only a new frame counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_its_archive_has_not_retired_yet_stays_held() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let archive_root = fx.base.join("Archive");
    let archive = captures(&fx.library, &archive_root).await;
    let name = TRASHED[0];
    frame(&root.join(name));
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let counting = watch(&fx.library);
    count_is(&counting, location.id, 0).await;

    fs::copy(root.join(name), archive_root.join(name)).unwrap();
    archive_in_flight(&fx, &location, &archive, name).await;
    // A new frame, counted once the events before it were applied.
    other_frame(&root.join(MISSING[0]));
    count_is(&counting, location.id, 1).await;
    let recounts = || counting.observed().recounts.load(Ordering::SeqCst);
    let before = recounts();
    fx.library.recorded_paths_changed(location.id);
    eventually("the source was recounted", || recounts() > before).await;
    after(&counting, drains, 1).await;
    let recounted = new_files(&counting.counts(), location.id);
    counting.shutdown().await;

    // A start-up walk in the same gap, as after a stop.
    let walking = watch(&fx.library);
    let walked = until(&walking, |counts| new_files(counts, location.id).is_some()).await;
    assert_eq!(
        (recounted, new_files(&walked, location.id)),
        (Some(1), Some(1)),
        "(recount, walk): the original waiting at its path is held, the new frame counts"
    );
}

/// Once an archive move settles, the source no longer records the path its
/// record left. An original the archive kept beside its copy (source
/// retained, as on a volume with no OS Trash) is then a file the library
/// doesn't hold there and counts once the settle is announced, with no walk;
/// an original the archive retired leaves nothing new to count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_settled_archive_counts_the_original_it_kept_and_not_one_it_retired() {
    for retired in [false, true] {
        let fx = fixture().await;
        let root = fx.base.join("Captures");
        let location = captures(&fx.library, &root).await;
        let archive_root = fx.base.join("Archive");
        let archive = captures(&fx.library, &archive_root).await;
        let name = TRASHED[0];
        frame(&root.join(name));
        assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
        let watch = watch(&fx.library);
        count_is(&watch, location.id, 0).await;

        fs::copy(root.join(name), archive_root.join(name)).unwrap();
        let storage = archive_in_flight(&fx, &location, &archive, name).await;
        // A new frame, counted once the events before it were applied.
        other_frame(&root.join(MISSING[0]));
        count_is(&watch, location.id, 1).await;
        let recounts = || watch.observed().recounts.load(Ordering::SeqCst);
        let before = recounts();
        fx.library.recorded_paths_changed(location.id);
        eventually("the source was recounted", || recounts() > before).await;
        after(&watch, drains, 1).await;
        assert_eq!(new_files(&watch.counts(), location.id), Some(1), "held while in flight");

        let (outcome, reason) = if retired {
            move_file(&root.join(name), &bin(&fx).join(name));
            (ArchiveMoveOutcome::Archived, None)
        } else {
            let kept = ItemReason::new(ReasonCode::TrashUnsupported, "the volume has no Trash");
            (ArchiveMoveOutcome::SourceRetained, Some(kept))
        };
        let catalog = fx.library.catalog();
        catalog
            .settle_archive_move(storage, 0, outcome, reason.as_ref(), None, None)
            .await
            .unwrap();
        let before = recounts();
        fx.library.recorded_paths_changed(location.id);
        if retired {
            eventually("the source was recounted", || recounts() > before).await;
            after(&watch, drains, 1).await;
            assert_eq!(new_files(&watch.counts(), location.id), Some(1), "the original is gone");
        } else {
            count_is(&watch, location.id, 2).await;
        }
        assert_eq!(walks(&watch), 2, "the start-up walks only: no rescan");
        watch.shutdown().await;
    }
}

/// A frame at a Missing record's path that kept the record's modification
/// time but not its size (the original grown by one FITS block, its time put
/// back) is not the original: the start-up walk counts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_at_a_vacated_path_with_its_time_but_not_its_size_counts() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let path = root.join(MISSING[0]);
    frame(&path);
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);

    bytes.extend([0_u8; 2880]);
    fs::write(&path, &bytes).unwrap();
    fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 1).await;
}

/// A trash run recorded frame by frame reads the location's catalog paths
/// at most once per debounce tick, not once per frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_run_of_many_frames_is_recounted_once_per_tick() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    for n in 1..=10 {
        frame(&root.join(format!("Ha_{n:03}.fits")));
    }
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    // Count every debounce tick during the run rather than assuming it fits
    // between two ticks on every runner.
    let slow = Settings { debounce: Duration::from_secs(2), ..FAST };
    let watch = CaptureWatch::start_with(&fx.library, slow, Arc::new(OsProbe));
    count_is(&watch, location.id, 0).await;
    let recounts = || watch.observed().recounts.load(Ordering::SeqCst);
    let assets = fx.library.catalog().location_assets(location.id).await.unwrap();
    let frames: Vec<_> = assets
        .iter()
        .map(|asset| {
            let path = root.join(asset.relative_path.to_path_buf().unwrap());
            let sha256 = hex::encode(Sha256::digest(fs::read(path).unwrap()));
            TrashedFrame { asset_id: asset.id, sha256 }
        })
        .collect();
    let before = recounts();
    let ticks_before = drains(watch.observed()).load(Ordering::SeqCst);
    for frame in frames {
        fx.library.record_trashed(Uuid::new_v4(), &[frame]).await.unwrap();
    }
    eventually("the trash run was recounted", || recounts() > before).await;
    after(&watch, drains, 1).await;
    let recounted = recounts() - before;
    let elapsed_ticks = drains(watch.observed()).load(Ordering::SeqCst) - ticks_before;
    assert!(
        recounted <= elapsed_ticks,
        "{recounted} recounts for {elapsed_ticks} debounce ticks and {} trashed frames",
        assets.len()
    );
    assert_eq!(new_files(&watch.counts(), location.id), Some(0), "the originals are held");
}

/// A raw connection to the fixture's catalog, for failures no library
/// command causes.
async fn raw_catalog(fx: &Fixture) -> sqlx::SqliteConnection {
    use sqlx::Connection as _;
    let url = format!("sqlite://{}", fx.base.join("catalog.sqlite").display());
    sqlx::SqliteConnection::connect(&url).await.unwrap()
}

/// Make the catalog's indexed paths unreadable, or readable again.
async fn hide_assets(connection: &mut sqlx::SqliteConnection, hidden: bool) {
    let rename = if hidden {
        "ALTER TABLE assets RENAME TO assets_hidden"
    } else {
        "ALTER TABLE assets_hidden RENAME TO assets"
    };
    sqlx::query(rename).execute(connection).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_catalog_keeps_the_location_online_and_is_read_again() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let mut catalog = raw_catalog(&fx).await;

    // The start-up walk lists the root, but what the catalog holds there is
    // unknown: the location keeps its watcher and is not walked again.
    hide_assets(&mut catalog, true).await;
    let watch = watch(&fx.library);
    eventually("the start-up walk ran", || walks(&watch) == 1).await;
    after(&watch, sweeps, 2).await;
    assert_eq!(watch.counts(), Vec::<NewCaptureCount>::new(), "not counted before the catalog");
    assert_eq!((watchers(&watch), walks(&watch)), (1, 1));
    // Read again at the next tick once it answers: the frame is indexed.
    hide_assets(&mut catalog, false).await;
    count_is(&watch, location.id, 0).await;

    // A later walk keeps counting from what the catalog held before.
    hide_assets(&mut catalog, true).await;
    frame(&root.join("2026-10-15/Ha_002.fits"));
    live_count_is(&watch, location.id, 1).await;
    assert_eq!(walks(&watch), 2);
    // The new folder restarted the watcher; the old one closes off the
    // runtime.
    watchers_are(&watch, 1).await;
    hide_assets(&mut catalog, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scan_that_ends_while_a_walk_lists_is_counted_after_it() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    frame(&root.join("Ha_002.fits"));
    let probe = Arc::new(Probe::default());
    probe.list_gate.close();
    let watch = probed(&fx.library, &probe);

    // The start-up walk read the catalog, empty then, and now lists.
    holding(&probe.list_gate).await;
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    probe.list_gate.open();

    let counts = count_is(&watch, location.id, 0).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);
    assert_eq!(walks(&watch), 1, "the catalog is read again, not the folder");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overflowing_event_channel_triggers_a_rescan() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch =
        CaptureWatch::start_with(&fx.library, Settings { capacity: 1, ..FAST }, Arc::new(OsProbe));
    count_is(&watch, location.id, 0).await;

    for index in 0..40 {
        frame(&root.join(format!("Ha_{index:03}.fits")));
    }

    count_is(&watch, location.id, 40).await;
    assert!(walks(&watch) >= 2, "the overflow walked again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_created_while_the_watcher_starts_is_watched_after_the_walk() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    *probe.late.lock().unwrap() = Some(root.join("2026-10-15"));
    let watch = probed(&fx.library, &probe);

    // The start-up walk enters a folder the watcher did not list, so the
    // watcher starts again over it and the walk is redone.
    eventually("the watcher restarted", || probe.watches.load(Ordering::SeqCst) >= 2).await;
    live_count_is(&watch, location.id, 1).await;
    frame(&root.join("2026-10-15/Ha_002.fits"));
    count_is(&watch, location.id, 2).await;
    // On macOS `FSEvents` may also report the folder's creation, made just
    // before the first watcher started, to the second one, which restarts
    // once more. inotify and `ReadDirectoryChangesW` report nothing from
    // before a watch was registered, so elsewhere a third start is a bug.
    after(&watch, sweeps, 1).await;
    let settled = (probe.watches.load(Ordering::SeqCst), walks(&watch));
    let fsevents_replay = cfg!(target_os = "macos") && settled == (3, 3);
    assert!(settled == (2, 2) || fsevents_replay, "restarted {settled:?}");
    after(&watch, sweeps, 2).await;
    assert_eq!((probe.watches.load(Ordering::SeqCst), walks(&watch)), settled, "settled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watcher_that_did_not_start_is_retried_at_the_next_sweep() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    probe.failing.store(1, Ordering::SeqCst);
    probe.watch_gate.close();
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 0).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: false }]);
    assert_eq!(watchers(&watch), 0);
    // A sweep starts the watcher again, and it waits at the gate: what
    // arrives meanwhile is not counted live, but by the walk that follows.
    holding(&probe.watch_gate).await;
    frame(&root.join("Ha_001.fits"));
    probe.watch_gate.open();
    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
    assert_eq!((probe.watches.load(Ordering::SeqCst), walks(&watch)), (2, 2));

    // Live now, and started once only.
    frame(&root.join("Ha_002.fits"));
    count_is(&watch, location.id, 2).await;
    after(&watch, sweeps, 2).await;
    assert_eq!((probe.watches.load(Ordering::SeqCst), walks(&watch)), (2, 2));
    assert_eq!(watchers(&watch), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watcher_that_left_a_folder_unwatched_is_not_live_and_is_retried() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    probe.partial.store(1, Ordering::SeqCst);
    probe.watch_gate.close();
    let watch = probed(&fx.library, &probe);

    let counts = until(&watch, |counts| !counts.is_empty()).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: false }]);
    // A sweep starts it again over every folder.
    holding(&probe.watch_gate).await;
    assert!(watch.counts().iter().all(|count| !count.live));
    probe.watch_gate.open();
    let counts = until(&watch, |counts| counts.iter().all(|count| count.live)).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);
    assert_eq!(probe.watches.load(Ordering::SeqCst), 2);
    watchers_are(&watch, 1).await;
}

/// Restores a folder's permissions when dropped, so a failing test still
/// leaves its temp tree removable.
#[cfg(unix)]
struct Unlock<'a>(&'a Path);

#[cfg(unix)]
impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
    }
}

/// `lost+found` at the root of an ext4 drive, or `System Volume Information`
/// at the root of an NTFS one: the OS refuses to watch it at every start, and
/// no walk can list it either.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_refused_for_good_that_no_walk_lists_leaves_the_watcher_live() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let locked = root.join("lost+found");
    frame(&locked.join("Ha_001.fits"));
    let _unlock = Unlock(&locked);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(fs::read_dir(&locked).is_err(), "needs a user file permissions bind, not root");
    let probe = Arc::new(Probe::default());
    *probe.refused.lock().unwrap() = Some(locked.clone());
    let watch = probed(&fx.library, &probe);

    // Nothing below it is counted, so the watcher misses nothing the count
    // holds: live, and neither restarted nor walked again at each sweep.
    let counts = until(&watch, |counts| !counts.is_empty()).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);
    after(&watch, sweeps, 3).await;
    assert_eq!((probe.watches.load(Ordering::SeqCst), walks(&watch)), (1, 1));

    // Once it can be listed, the next sweep watches and walks it.
    *probe.refused.lock().unwrap() = None;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
    assert_eq!(probe.watches.load(Ordering::SeqCst), 2);
}

mod removal;
mod watching;
#[allow(clippy::wildcard_imports)]
use self::watching::*;
