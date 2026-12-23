// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! New captures (bead astro-plan-ef440): supported frames that arrived in a
//! Captures location and that the catalog does not hold yet, counted per
//! location until an index adds them (a scan of the location, or Import
//! indexing what it landed).
//!
//! [`CaptureWatch`] finds them two ways while the app runs:
//! - a walk of each online Captures location when watching it starts (at app
//!   start, when a location is added, reselected or remapped, and when it
//!   comes back online), which finds the files that arrived while the app was
//!   closed;
//! - a live folder watcher per online location
//!   ([`fs_inventory::artifact_watcher::start_tree_watcher`]).
//!
//! Discovery writes nothing and reads no header. The walk lists entries by
//! the indexer's own rules ([`inventory::frame_paths`]: no link, junction or
//! nested foreign volume, the adapters' supported extensions) and a live
//! event re-checks only the path it names ([`inventory::entry_at`]), without
//! following a link, checking the root again once it was looked up. A path
//! whose metadata, or that of a folder above it, cannot be read for another
//! reason than its absence (a share's brief I/O error), or whose root changed
//! during the lookup, keeps what was counted there, and the location is
//! walked again. The
//! catalog is read for the paths it already holds in the location. New
//! files are keyed by each path's identity on the location's volume
//! ([`NativePath::identity_on`], the name
//! comparison the indexer uses), so a file that both the walk and the watcher
//! see, or that they see under two spellings the volume treats as one, counts
//! once. A removed file leaves the set, so a rename is a removal plus an
//! addition. A supported file the index then refuses (an unreadable header)
//! stays counted: it is still not in the library, and the scan names why.
//! The path of a Missing or Trashed record holds no file the catalog holds
//! (bead astro-plan-0rfuw): a frame there is counted unless it still has the
//! size and modification time the record last observed, as the original put
//! back (from the OS Trash, or onto the drive again) has, which a scan
//! returns to its record. Those are read off the runtime from the no-follow
//! metadata of the frames the walk lists or a live event finds there. A
//! different file with that same size and modification time is taken for
//! the original until a scan reads it: discovery reads no file's contents,
//! and a new capture that matches both, to the nanosecond, is unlikely. The
//! path an archive's record left reads the same way until the move settles,
//! so the original waiting there to be retired is not counted.
//!
//! Lifecycle:
//! - An Active Captures location is watched while its root is online: the
//!   registered folder on the registered volume. A change through the
//!   [`Library`] (register, reselect, remap, retire) is applied at once, and
//!   an offline location reselected at the same root is checked at once;
//!   anything else the catalog lists differently, a removal included, at the
//!   next sweep.
//! - Every sweep each root is checked once without following links, and so
//!   is the root of each location whose live events a debounce tick checks,
//!   before any path they name is read. The check is one no-follow `stat`;
//!   on Windows it also opens a handle on the root folder itself, never a
//!   reparse target, and reads its folder ID. A watched root that is gone or
//!   no longer the same folder (replaced by a link or by another folder,
//!   which on Windows only its folder ID tells apart) is dropped at once,
//!   releasing its OS watch, and nothing below it is read through it. An
//!   absent root costs that one check per sweep; a present one is checked
//!   against its registered identity. A root refused because it is not the
//!   registered folder is checked again only after that check's result
//!   changes, and one whose identity could not be observed (a volume query
//!   that failed) at the next sweep.
//! - An OS watcher error or lost-events notice, a full event channel, a new
//!   folder (which the watcher does not cover yet), a folder whose access
//!   changed, a folder reported removed while a folder is still at its path,
//!   or a path that is not UTF-8 restarts that location's watcher and walks
//!   it again. So does a walk that enters a folder the watcher did not find
//!   as it started (created between its listing and its registration), and
//!   every sweep while the watcher did not start or the OS refused a folder
//!   the walk can list.
//! - A folder no walk can list holds nothing the count holds, as a scan
//!   leaves it out. One the OS refuses to watch too (`System Volume
//!   Information` at the root of an NTFS drive, `lost+found` on ext4) leaves
//!   the watcher live. Every sweep checks whether such a folder can be listed
//!   now, and walks the location again once one can, since a folder that
//!   becomes readable raises no event that brings its files in.
//! - A volume mounted inside a location is neither walked nor watched, and a
//!   walk never enters a link or junction, nor does a sweep's check of a
//!   folder no walk could list in full, or of one the OS refused to watch,
//!   read through one. On macOS, where `FSEvents` reports an unmount
//!   of such a volume as a removal of its mount point, the folder below it
//!   is then walked and watched. Linux raises no inotify event in the folder
//!   above a mount point when its volume is unmounted, and Windows likely
//!   reports only a `Modify(Any)` on a folder that still opens, which asks
//!   for no rescan: there the folder below is found only by the next walk of
//!   the location (a rescan for another reason, or the next start).
//! - A finished scan of a location, and a change of the paths the catalog
//!   records there outside a scan ([`Library::subscribe_recorded_paths`]:
//!   frames recorded Trashed, or a record an archive moved out or in),
//!   re-read the paths the catalog holds there, so the files a scan indexed,
//!   and the copies an archive wrote, leave the count. A path whose file the
//!   catalog held and that it no longer holds since (its record Missing,
//!   Trashed or moved away) is looked up again: a frame written in place of
//!   a trashed or archived one before its record changed was judged held.
//! - Windows ejects a volume only once no process holds a handle on it, and
//!   discovery's watcher holds one per folder. [`CaptureWatch::subscribe_roots`]
//!   names every root discovery may hold such a handle through: from the
//!   moment it starts watching it until its location stops following it,
//!   and after that until the walk it canceled there stopped listing and the
//!   watchers it let go of there closed. So the removal of a retired or
//!   remapped location's old volume can still be waited for, and a remapped
//!   location's old root is named beside its new one meanwhile. The desktop
//!   shell forwards the eject notices for the volume of each one that is not
//!   a network share, with that root: [`CaptureWatch::release`] when the
//!   removal is requested (the location's watcher there is closed, its walk
//!   in flight canceled, and both, with every watcher still closing and walk
//!   still listing on that volume, awaited; nothing touches the root until
//!   the next notice), [`CaptureWatch::reattach`] when the removal was
//!   refused, and [`CaptureWatch::gone`] once the volume is removed, which
//!   takes the location offline without waiting for a sweep. A release of a
//!   root its location followed before (it moved, went offline or moved on
//!   from a removal since) lets go of the root it follows now as well, which
//!   may be on that volume, and holds the location as if the removal had
//!   been requested first; so does one that arrives while the location is
//!   offline and that root is still named, so a reselection or remap does
//!   not start it until the removal is decided. Any other notice about a
//!   root its location no longer follows leaves the location alone. A
//!   location reselected or remapped while the removal of its root's volume
//!   is pending touches neither root and keeps the old one named, so the
//!   shell keeps its registration and the removal's notices still arrive;
//!   its new root, which may be on that volume, is watched once the removal
//!   was refused or completed, or after a bounded wait when no notice
//!   comes. A release returns once discovery is asked to stop, so app exit
//!   never waits on one. A watcher close or walk still in flight a sweep
//!   after discovery let go of it is logged once, with its root. macOS and
//!   Linux need none of this.
//!
//! [`CaptureWatch::shutdown`], or dropping the [`CaptureWatch`], stops every
//! watcher. Shutdown waits a short grace at most. A `stat` of a network mount
//! whose server went away can block, so discovery makes every file-system
//! call on a blocking thread, never on a runtime worker: a worker it held
//! would stall the runtime's timers, the grace's among them. Every watcher it
//! stops, while it runs and once it stopped or was canceled, is stopped there
//! too, since stopping one can wait on such a `stat`. A discovery still
//! waiting on such a call when the grace runs out is canceled; app exit is
//! never held.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use fs_inventory::artifact_watcher::{
    start_tree_watcher, ArtifactEventKind, ArtifactFileEvent, TreeWatch, WatcherGuard,
};
use persistence_library::{RecordedPath, SizeAndTime};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{interval, interval_at, Instant, MissedTickBehavior};
use uuid::Uuid;

use crate::inventory::{self, Entry, FolderId, Listing, RootRefusal, RootStamp};
use crate::library::{blocking, Library};
use crate::{
    LibraryError, Location, LocationLifecycle, LocationRole, NativePath, PathIdentity,
    ScanOperation, ScanState, VolumeKind,
};

/// How long live events gather before the paths they name are checked, once
/// each: a capture still being written raises many events for one file.
const DEBOUNCE: Duration = Duration::from_millis(500);
/// How often every Captures root's reachability is checked.
const SWEEP: Duration = Duration::from_secs(30);
/// Live events one location queues between checks; more overflow into a
/// rescan of the location.
const EVENT_CAPACITY: usize = 1024;
/// How long [`CaptureWatch::shutdown`] waits for discovery to stop.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// How long a location reselected or remapped while the removal of its
/// root's volume is pending waits for that removal's outcome, which may never
/// arrive, before its new root is watched.
const REMOVAL_WAIT: Duration = Duration::from_secs(30);

/// The new files of one online Captures location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCaptureCount {
    pub location_id: Uuid,
    /// Supported frames below the location that the catalog does not hold.
    pub new_files: u64,
    /// Whether a live folder watcher covers every folder and keeps the count
    /// current. `false` while it did not start or the OS refused a folder
    /// that a walk can list, and every sweep starts it again, while a walk
    /// reconciles the count (as one does after every restart of the
    /// watcher, which missed what changed while it was down), or while the
    /// location's volume is being removed ([`CaptureWatch::release`]). The
    /// count then rests on the last walk (and on the events of the folders
    /// that are watched).
    pub live: bool,
}

/// A root discovery follows, or still holds handles through: through a
/// watcher or a walk, it may hold handles on that root's volume until the
/// location leaves and every watcher it closed there and walk it canceled
/// there returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedRoot {
    pub location_id: Uuid,
    pub root: PathBuf,
    pub volume_kind: VolumeKind,
    /// The root folder's ID when discovery started watching it, which the
    /// folder at `root` keeps while it is the same folder; `None` on a
    /// platform that reports none. A handle held for the root (the Windows
    /// removal notices) is bound to the folder with this ID, never to
    /// another one that took its path.
    pub folder: Option<FolderId>,
}

/// Discovery of new captures in every online Captures location of a
/// [`Library`]; see the [module documentation](self).
pub struct CaptureWatch {
    stop: watch::Sender<bool>,
    counts: watch::Receiver<Vec<NewCaptureCount>>,
    roots: watch::Receiver<Vec<WatchedRoot>>,
    notices: mpsc::UnboundedSender<Notice>,
    task: Mutex<Option<JoinHandle<()>>>,
    grace: Duration,
    #[cfg(test)]
    observed: Arc<Observed>,
}

impl CaptureWatch {
    /// Start discovery: walk and watch every online Captures location of
    /// `library`. Call it inside a Tokio runtime, which runs the discovery.
    #[must_use]
    pub fn start(library: &Arc<Library>) -> Self {
        Self::start_with(library, Settings::default(), Arc::new(OsProbe))
    }

    pub(crate) fn start_with(
        library: &Arc<Library>,
        settings: Settings,
        probe: Arc<dyn RootProbe>,
    ) -> Self {
        let (stop, stopped) = watch::channel(false);
        let (publish, counts) = watch::channel(Vec::new());
        let (publish_roots, roots) = watch::channel(Vec::new());
        let (walked, walks) = mpsc::unbounded_channel();
        let (notices, inbox) = mpsc::unbounded_channel();
        #[cfg(test)]
        let observed = Arc::new(Observed::default());
        // Subscribed before the first reconciliation, so no change between
        // the two is missed.
        let indexing = Indexing {
            scans: library.subscribe_scan_progress(),
            recorded: library.subscribe_recorded_paths(),
        };
        let changes = library.subscribe_location_changes();
        let run = Run {
            library: Arc::clone(library),
            probe,
            settings,
            locations: HashMap::new(),
            offline: HashMap::new(),
            walked,
            publish,
            publish_roots,
            draining: Draining::default(),
            left: Departures::default(),
            next_walk: 0,
            #[cfg(test)]
            observed: Arc::clone(&observed),
        };
        let task = tokio::spawn(run.until_stopped(stopped, walks, indexing, changes, inbox));
        Self {
            stop,
            counts,
            roots,
            notices,
            task: Mutex::new(Some(task)),
            grace: settings.grace,
            #[cfg(test)]
            observed,
        }
    }

    /// Every counted location's new files, by location id. A location appears
    /// once its first walk finished and the catalog's paths there were read,
    /// and leaves when it stops being watched.
    #[must_use]
    pub fn counts(&self) -> Vec<NewCaptureCount> {
        self.counts.borrow().clone()
    }

    /// The counts now and after each change; the receiver closes when
    /// discovery stops.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Vec<NewCaptureCount>> {
        self.counts.clone()
    }

    /// The roots discovery may hold handles through, by location id and
    /// path, now and after each change. A root appears before its watcher
    /// starts and stays while its volume is being removed
    /// ([`release`](Self::release)) and after its location stops following
    /// it (retired, removed, remapped or offline), until the watchers
    /// discovery closed there and the walks it canceled there returned; it
    /// leaves by the next debounce tick after they did. A remapped
    /// location's old root is named beside its new one meanwhile. The
    /// receiver closes when discovery stops.
    #[must_use]
    pub fn subscribe_roots(&self) -> watch::Receiver<Vec<WatchedRoot>> {
        self.roots.clone()
    }

    /// The volume holding `root`, a root of `location` that
    /// [`subscribe_roots`](Self::subscribe_roots) names, is about to be
    /// removed (the desktop shell forwards Windows' query to remove it):
    /// close the location's watcher there and cancel its walk, and return
    /// once discovery holds no handle on the volume, a watcher still closing
    /// or a walk still listing that it let go of before included, whichever
    /// location it served, so the removal can go ahead.
    ///
    /// Until [`reattach`](Self::reattach) or [`gone`](Self::gone), the
    /// location keeps the count it had, with `live: false`, and nothing
    /// touches its root, a sweep included. A reselect or remap meanwhile
    /// takes it out of the counts and touches the new root only after that
    /// notice, or after a bounded wait when none comes. A location that
    /// moved away from `root` (reselected or remapped) before this notice
    /// arrived is held the same way: its watcher and walk at the root it
    /// moved to, which may be on the volume, are let go of too, so the
    /// outcome does not depend on which of the two discovery took first.
    /// When `root` was no longer named by then, it is not named again, which
    /// would register a fresh handle on the volume: the root it moved to
    /// stays named instead, and the outcome is taken for either root.
    /// Discovery handles one thing at a time, so this also waits out a
    /// file-system call it is making. It returns at once when
    /// discovery stopped, and as soon as it is asked to stop
    /// ([`shutdown`](Self::shutdown)), so app exit never waits on a removal
    /// whose walk or watcher close hangs.
    pub async fn release(&self, location: Uuid, root: &Path) {
        let (released, done) = oneshot::channel();
        let notice = Notice::Release { location, root: root.to_path_buf(), released };
        if self.notices.send(notice).is_err() {
            // Closed: discovery stopped, which released everything.
            return;
        }
        let mut stop = self.stop.subscribe();
        tokio::select! {
            _ = done => {}
            () = stopped(&mut stop) => {}
        }
    }

    /// The removal [`release`](Self::release) made way for did not happen:
    /// watch `location` again at `root`, if it still follows it there, and
    /// walk it for what arrived meanwhile. `root` may also be the root
    /// named in place of the location's own while the removal was pending.
    pub fn reattach(&self, location: Uuid, root: &Path) {
        let _ = self.notices.send(Notice::Reattach { location, root: root.to_path_buf() });
    }

    /// The volume holding `root` was removed: stop counting `location` now,
    /// if it follows `root` or names it in place of its own, rather than at
    /// the next sweep, which starts it again once its root is back.
    pub fn gone(&self, location: Uuid, root: &Path) {
        let _ = self.notices.send(Notice::Gone { location, root: root.to_path_buf() });
    }

    /// Stop discovery and return once every watcher is closed, or once the
    /// shutdown grace ran out while discovery waited on a file-system call or
    /// a watcher's close: it is then canceled, and the watchers it still held
    /// close off the runtime.
    pub async fn shutdown(&self) {
        let _ = self.stop.send(true);
        let task = self.task.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(mut task) = task else {
            return;
        };
        if tokio::time::timeout(self.grace, &mut task).await.is_err() {
            tracing::warn!("new captures: a file-system call held discovery at shutdown");
            task.abort();
        }
    }
}

impl Drop for CaptureWatch {
    /// Cancel discovery; the watchers its task holds close off the runtime.
    fn drop(&mut self) {
        let task = self.task.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(task) = task {
            task.abort();
        }
    }
}

/// Timing and capacity of discovery.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings {
    pub(crate) debounce: Duration,
    pub(crate) sweep: Duration,
    pub(crate) capacity: usize,
    pub(crate) grace: Duration,
    pub(crate) removal_wait: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            debounce: DEBOUNCE,
            sweep: SWEEP,
            capacity: EVENT_CAPACITY,
            grace: SHUTDOWN_GRACE,
            removal_wait: REMOVAL_WAIT,
        }
    }
}

/// How discovery observes a location root. Every method is blocking.
pub(crate) trait RootProbe: Send + Sync + 'static {
    /// The root's continuity stamp, or `None` when it is absent or not a
    /// real folder: one no-follow `stat`, and on Windows a query of a handle
    /// on the root folder itself (never a reparse target) for its folder ID.
    fn stamp(&self, root: &Path) -> Option<RootStamp>;

    /// Whether the root is the registered folder on the registered volume,
    /// which is qualified through a bounded OS query.
    ///
    /// # Errors
    /// The identity check's refusal, as for a scan, telling a mismatch from a
    /// root that could not be observed.
    fn validate(&self, location: &Location) -> Result<(), RootRefusal>;

    /// Start an OS watcher over every real folder below the root.
    ///
    /// # Errors
    /// Why the watcher did not start.
    fn watch(&self, root: &Utf8Path, capacity: usize) -> Result<TreeWatch, String>;

    /// List the frames and folders below the root by the indexer's rules
    /// ([`inventory::frame_paths`]).
    ///
    /// # Errors
    /// As [`inventory::frame_paths`].
    fn list(
        &self,
        root: &Path,
        stamp: RootStamp,
        canceled: &AtomicBool,
    ) -> Result<Listing, LibraryError>;

    /// What a path a live event named below the root is, by the indexer's
    /// rules ([`inventory::entry_at`]).
    fn entry(&self, root: &Path, stamp: RootStamp, relative: &Path) -> Entry;

    /// The root's canonical path, every link above it resolved: on macOS
    /// `FSEvents` names the paths below a root reached through a linked
    /// folder by it.
    ///
    /// # Errors
    /// The path could not be resolved.
    fn canonical(&self, root: &Path) -> std::io::Result<PathBuf>;
}

struct OsProbe;

impl RootProbe for OsProbe {
    fn stamp(&self, root: &Path) -> Option<RootStamp> {
        inventory::root_stamp(root)
    }

    fn validate(&self, location: &Location) -> Result<(), RootRefusal> {
        inventory::check_location_root(location)
    }

    fn watch(&self, root: &Utf8Path, capacity: usize) -> Result<TreeWatch, String> {
        start_tree_watcher(&[root.to_path_buf()], capacity)
    }

    fn list(
        &self,
        root: &Path,
        stamp: RootStamp,
        canceled: &AtomicBool,
    ) -> Result<Listing, LibraryError> {
        inventory::frame_paths(root, stamp, canceled)
    }

    fn entry(&self, root: &Path, stamp: RootStamp, relative: &Path) -> Entry {
        inventory::entry_at(root, stamp, relative)
    }

    fn canonical(&self, root: &Path) -> std::io::Result<PathBuf> {
        std::fs::canonicalize(root)
    }
}

/// What tests read about the running discovery.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Observed {
    /// OS watchers held now.
    pub(crate) watchers: std::sync::atomic::AtomicUsize,
    /// Walks started so far.
    pub(crate) walks: std::sync::atomic::AtomicUsize,
    /// Debounce ticks whose events started draining so far.
    pub(crate) drains: std::sync::atomic::AtomicUsize,
    /// Sweeps started so far, the reconciliation at start included.
    pub(crate) sweeps: std::sync::atomic::AtomicUsize,
    /// Watcher closes and walk listings logged as still in flight a sweep
    /// after discovery let go of them.
    pub(crate) stuck: std::sync::atomic::AtomicUsize,
    /// Recounts started: reads of a location's catalog paths outside a walk.
    pub(crate) recounts: std::sync::atomic::AtomicUsize,
    /// Releasing a watcher waits here while it is closed, as stopping an
    /// `FSEvents` watcher waits on its callback's `stat` of a dead share.
    pub(crate) releases: Gate,
}

#[cfg(test)]
impl CaptureWatch {
    pub(crate) fn observed(&self) -> &Observed {
        &self.observed
    }
}

/// A gate a blocking call waits at while it is closed, as a call on a
/// network mount whose server went away waits.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Gate {
    closed: Mutex<bool>,
    changed: std::sync::Condvar,
    held: AtomicBool,
}

#[cfg(test)]
impl Gate {
    pub(crate) fn close(&self) {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }

    pub(crate) fn open(&self) {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.changed.notify_all();
    }

    /// Wait while the gate is closed.
    pub(crate) fn pass(&self) {
        let closed = self.closed.lock().unwrap_or_else(PoisonError::into_inner);
        let waits = |closed: &mut bool| {
            if *closed {
                self.held.store(true, Ordering::SeqCst);
            }
            *closed
        };
        drop(self.changed.wait_while(closed, waits).unwrap_or_else(PoisonError::into_inner));
    }

    /// Whether a call waited at the gate.
    pub(crate) fn held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }
}

/// One live OS watcher and the events it queued.
struct Live {
    events: mpsc::Receiver<ArtifactFileEvent>,
    guard: WatcherGuard,
    /// The folders it found below the root as it started, relative to the
    /// root. It lists them before it registers them, so a folder created in
    /// between is missing and unwatched.
    folders: HashSet<PathBuf>,
    /// Whether every folder it found is watched or one no walk can list: the
    /// folders the OS refused deliver no event, and only those a walk lists
    /// hold files the count holds.
    complete: bool,
    /// The folders the OS refused that no walk could list as it started,
    /// relative to the root. A sweep restarts the watcher once one of them
    /// can be listed.
    unlisted: Vec<PathBuf>,
    #[cfg(test)]
    _held: Held,
}

impl Live {
    /// Stop watching, and return once the OS released the watched folders.
    /// Blocking, as [`WatcherGuard::close`].
    fn close(self) {
        let Self { guard, .. } = self;
        guard.close();
    }
}

/// Counts a held watcher in [`Observed::watchers`] until it is dropped.
#[cfg(test)]
struct Held(Arc<Observed>);

#[cfg(test)]
impl Drop for Held {
    fn drop(&mut self) {
        self.0.releases.pass();
        self.0.watchers.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A walk in flight.
struct Walk {
    id: u64,
    canceled: Arc<AtomicBool>,
    /// Paths live events named while it ran, checked again after it.
    touched: HashSet<PathBuf>,
    /// Its listing, which may hold handles on the root's volume until it
    /// returned.
    listing: Call,
}

impl Drop for Walk {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

/// What a walk found: the paths the catalog records in the location, and
/// what it listed on disk. Either can fail on its own.
struct Walked {
    location: Uuid,
    walk: u64,
    known: Result<Vec<RecordedPath>, LibraryError>,
    listing: Result<Listing, LibraryError>,
}

/// What the desktop shell reports about the removable volume holding a root
/// of a location; see [`CaptureWatch::release`].
enum Notice {
    /// The volume is about to be removed: once nothing holds a handle on it,
    /// `released` is sent.
    Release { location: Uuid, root: PathBuf, released: oneshot::Sender<()> },
    /// The removal did not happen.
    Reattach { location: Uuid, root: PathBuf },
    /// The volume was removed.
    Gone { location: Uuid, root: PathBuf },
}

/// A path below a root a live event named, relative to the root: what is
/// there now and, for a frame at the path of a Missing or Trashed record,
/// its size and time.
type Found = (PathBuf, Entry, Option<SizeAndTime>);

/// An Active Captures location that is not online.
struct Offline {
    location: Location,
    /// The root's stamp when its identity was last refused; an unchanged
    /// stamp is not checked again.
    refused: Option<RootStamp>,
}

/// Whether two records of a location name the same root.
fn same_root(a: &Location, b: &Location) -> bool {
    a.path == b.path && a.identity == b.identity
}

/// Close an OS watcher on a blocking thread, never on a runtime worker:
/// closing one can wait on the file system. `FSEvents` joins its thread,
/// whose callback `stat`s the paths it reports, on a share that may be gone,
/// and Windows waits for its thread to close every folder handle. Outside a
/// runtime it closes here. The close still in flight, if any, is returned.
fn close_off_runtime(live: Live) -> Option<Call> {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let (returns, close) = Call::start();
        drop(runtime.spawn_blocking(move || {
            live.close();
            drop(returns);
        }));
        Some(close)
    } else {
        live.close();
        None
    }
}

/// A blocking file-system call that may hold handles on a root's volume
/// until it returns: a watcher's close or a walk's listing. Every clone sees
/// it return.
#[derive(Clone)]
struct Call(watch::Receiver<()>);

impl Call {
    /// A call, and the guard it drops once it returned.
    fn start() -> (watch::Sender<()>, Self) {
        let (returns, call) = watch::channel(());
        (returns, Self(call))
    }

    /// Whether it returned. Nothing is ever sent: the channel only closes,
    /// once the guard is dropped.
    fn returned(&self) -> bool {
        self.0.has_changed().is_err()
    }

    /// Resolves once it returned.
    async fn wait(mut self) {
        while self.0.changed().await.is_ok() {}
    }
}

/// The calls discovery let go of that may still hold handles on a root's
/// volume: watchers it closed and walks it canceled, each with the root it
/// ran on. That root stays named ([`CaptureWatch::subscribe_roots`]) until
/// they returned, so a removal of its volume can still be followed and
/// waited for ([`Run::release`]) once its location no longer follows it.
#[derive(Default)]
struct Draining {
    /// Watcher closes, which shutdown waits for as well.
    closing: Vec<LetGo>,
    /// Listings of canceled walks, which stop at their next folder.
    listing: Vec<LetGo>,
}

/// A call discovery let go of, and the root it ran on.
struct LetGo {
    root: WatchedRoot,
    call: Call,
    /// When discovery let go of it.
    since: Instant,
    /// Whether it was reported still in flight ([`Draining::prune`]).
    reported: bool,
}

impl LetGo {
    fn now(root: WatchedRoot, call: Call) -> Self {
        Self { root, call, since: Instant::now(), reported: false }
    }
}

impl Draining {
    /// Close `watched`'s watcher off the runtime ([`close_off_runtime`]) and
    /// cancel its walk, keeping each until it returned.
    fn let_go(&mut self, watched: &mut Watched) {
        if let Some(close) = watched.live.take().and_then(close_off_runtime) {
            self.closing.push(LetGo::now(watched.named(), close));
        }
        // Dropping the walk cancels it.
        if let Some(walk) = watched.walk.take() {
            self.listing.push(LetGo::now(watched.named(), walk.listing.clone()));
        }
    }

    /// Forget the calls that returned, and pass each one still in flight
    /// `after` it was let go to `stuck` once, with what it is: one that
    /// never returns keeps its root named, and a release of its volume
    /// waiting, until discovery stops.
    fn prune(&mut self, after: Duration, mut stuck: impl FnMut(&'static str, &LetGo)) {
        self.closing.retain(|let_go| !let_go.call.returned());
        self.listing.retain(|let_go| !let_go.call.returned());
        let calls = self.closing.iter_mut().map(|let_go| ("watcher close", let_go));
        for (what, let_go) in calls.chain(self.listing.iter_mut().map(|let_go| ("walk", let_go))) {
            if !let_go.reported && let_go.since.elapsed() >= after {
                let_go.reported = true;
                stuck(what, let_go);
            }
        }
    }

    /// The roots calls still run on, once per call.
    fn roots(&self) -> impl Iterator<Item = &WatchedRoot> {
        self.closing.iter().chain(&self.listing).map(|let_go| &let_go.root)
    }

    /// The calls in flight on a root that `accepts` accepts.
    fn on(&self, accepts: impl Fn(&WatchedRoot) -> bool) -> Vec<Call> {
        let calls = self.closing.iter().chain(&self.listing);
        calls.filter(|let_go| accepts(&let_go.root)).map(|let_go| let_go.call.clone()).collect()
    }

    /// Take every watcher close in flight.
    fn closes(&mut self) -> Vec<Call> {
        self.closing.drain(..).map(|let_go| let_go.call).collect()
    }
}

/// The catalog changes after which discovery reads a location's paths
/// again: a scan that ended, and a change of its recorded paths outside a
/// scan ([`Library::subscribe_recorded_paths`]).
struct Indexing {
    scans: broadcast::Receiver<ScanOperation>,
    recorded: broadcast::Receiver<Uuid>,
}

/// Whose paths to read again.
#[derive(Clone, Copy)]
enum Reread {
    Location(Uuid),
    /// Changes were missed.
    Every,
}

impl Indexing {
    /// The next change; `None` once changes can no longer be followed. A
    /// running scan's progress changes nothing. Cancel-safe: a change taken
    /// is returned.
    async fn next(&mut self) -> Option<Reread> {
        loop {
            let changed = tokio::select! {
                scan = self.scans.recv() => scan.map(|scan| {
                    (scan.state != ScanState::Running).then_some(scan.location_id)
                }),
                recorded = self.recorded.recv() => recorded.map(Some),
            };
            match changed {
                Ok(Some(location)) => return Some(Reread::Location(location)),
                Ok(None) => {}
                Err(RecvError::Lagged(_)) => return Some(Reread::Every),
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

/// Resolves once a stop was requested or the handle was dropped.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    // An error means the sender is gone, which is a stop as well.
    let _ = stop.wait_for(|stop| *stop).await;
}

struct Run {
    library: Arc<Library>,
    probe: Arc<dyn RootProbe>,
    settings: Settings,
    locations: HashMap<Uuid, Watched>,
    offline: HashMap<Uuid, Offline>,
    walked: mpsc::UnboundedSender<Walked>,
    publish: watch::Sender<Vec<NewCaptureCount>>,
    publish_roots: watch::Sender<Vec<WatchedRoot>>,
    /// The watchers discovery closed and the walks it canceled, until they
    /// returned.
    draining: Draining,
    /// Where each listed location was followed before.
    left: Departures,
    next_walk: u64,
    #[cfg(test)]
    observed: Arc<Observed>,
}

impl Drop for Run {
    /// Discovery stopped or was canceled: the watchers it still holds close
    /// off the runtime too, so neither a stop nor app exit waits on one.
    fn drop(&mut self) {
        for watched in self.locations.values_mut() {
            if let Some(live) = watched.live.take() {
                drop(close_off_runtime(live));
            }
        }
    }
}

/// Replace `current` with `next` unless they are equal; whether it changed.
fn replace_changed<T: PartialEq>(current: &mut T, next: T) -> bool {
    if *current == next {
        false
    } else {
        *current = next;
        true
    }
}

mod run;
mod watched;
#[allow(clippy::wildcard_imports)]
use self::watched::*;

#[cfg(test)]
mod tests;
