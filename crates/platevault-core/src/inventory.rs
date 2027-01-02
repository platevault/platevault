// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Read-only, progressive inventory of one registered location.
//!
//! The walker never writes, renames or follows links. It reuses the
//! `metadata_fits`/`metadata_xisf` header adapters and the `fs_pathsafe`
//! link/junction classifier. A link or junction met in the tree is never
//! entered. An entry counts only while the folder it was listed from still
//! carries the stamp it had when queued, checked before and after its header
//! is read, so a drive mounted or a folder restored over it mid-scan never
//! brings another volume's file into the location; a scan whose root stops
//! carrying its recorded stamp (a drive pulled or replaced mid-scan) does not
//! report that root's files.
//!
//! # Scope semantics
//!
//! Relative paths are lossless [`NativePath`]s; the empty path is the location
//! root. A complete scope covers its whole subtree, minus every incomplete
//! scope. Each per-entry failure, unreadable directory, skipped link, nested
//! foreign volume and unverified file is an incomplete scope and an issue, so
//! an unobserved path counts as absent only inside a complete scope and
//! outside every incomplete scope, which is the rule the catalog applies.
//! Canceled and failed observations carry no complete scope.
//!
//! # Identity
//!
//! A location root must be an absolute folder on a volume with a remount-stable
//! volume ID and folder ID; roots without a qualified folder ID (FAT, `exFAT`,
//! `ReFS`) are refused before any batch. The registered root identity is
//! verified before the walk and again before the final batch. Before every
//! batch the root's same-session continuity stamp is rechecked; a change ends
//! the scan as `Failed`, discarding the undelivered batch.

#[cfg(feature = "e2e-volumes")]
pub(crate) mod e2e_volumes;
mod identity;
// Read by the Unix file-ID path and its tests.
#[cfg(all(test, unix))]
pub(crate) use identity::inode_only::{reads_inode_only, with_inode_only_ids};

#[path = "inventory/browse.rs"]
mod browse;
pub use browse::{browse_folder, browse_roots};

#[path = "inventory/walk.rs"]
mod walk;
use walk::{Halt, Walk};

#[path = "inventory/held.rs"]
mod held;
pub(crate) use held::{HeldFile, VolumeMemo};

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use metadata_core::{MetadataExtractError, MetadataExtractor};
use metadata_fits::FitsExtractor;
use metadata_xisf::XisfExtractor;
use persistence_library::SizeAndTime;

use crate::{
    Availability, CaptureMetadata, FileIdentity, ImageFormat, LibraryError, Location, NativePath,
    ObservationFingerprint, ScanBatch, ScanFile, ScanIssue, ScanObservation, ScanOptions,
    ScanProgress, ScanState, VolumeIdentity, VolumeKind,
};

#[cfg(unix)]
pub(crate) use identity::file_id;
#[cfg(windows)]
pub(crate) use identity::file_node;
#[cfg(all(windows, feature = "test-volumes"))]
pub(crate) use identity::host_volume_serial;
#[cfg(target_os = "macos")]
pub(crate) use identity::run_bounded;
pub use identity::FolderId;
use identity::Stamp;
#[cfg(any(test, feature = "test-volumes", feature = "e2e-volumes"))]
pub(crate) use identity::{HandleVolume, Probed};
pub(crate) use identity::{OsVolumes, VolumeCache, VolumeProbe};

/// A folder observed for registration: its identity and the kind of volume it
/// is on.
#[derive(Clone, Debug)]
pub struct ObservedRoot {
    pub identity: FileIdentity,
    pub volume_kind: VolumeKind,
}

/// Observe a folder for registration: its remount-stable identity and whether
/// it is on a local, removable or network volume (LIB-FR-01).
///
/// # Errors
/// `SourceUnavailable`/`AccessDenied` when the root cannot be inspected,
/// `InvalidInput` for an SMB or URL address (refused before any file system
/// access), a relative path, `..`, a link or a junction root, and
/// `IdentityConflict` when the volume or the root folder ID cannot be
/// qualified on this host and filesystem.
pub fn observe_root(root: &Path) -> Result<ObservedRoot, LibraryError> {
    identity::observe(root, &OsVolumes).map(|observation| ObservedRoot {
        identity: observation.identity,
        volume_kind: observation.kind,
    })
}

/// The volume a folder is on and its kind, for a folder that need not be
/// registered and may sit on a filesystem without stable file IDs (FAT,
/// `exFAT`); nothing but the volume is qualified.
///
/// # Errors
/// The I/O error kind when the folder cannot be inspected, and
/// `IdentityConflict` when the volume cannot be qualified.
pub fn observe_volume(folder: &Path) -> Result<ObservedVolume, LibraryError> {
    let meta = fs::metadata(folder).map_err(|error| LibraryError::from_io(folder, &error))?;
    let probed = OsVolumes.probe(folder, &meta)?;
    Ok(ObservedVolume { volume: probed.volume, kind: probed.kind })
}

/// A folder's volume and what kind of volume it is.
#[derive(Clone, Debug)]
pub struct ObservedVolume {
    pub volume: VolumeIdentity,
    pub kind: VolumeKind,
}

/// Observe the remount-stable identity of a folder.
///
/// # Errors
/// As [`observe_root`].
pub fn observe_root_identity(root: &Path) -> Result<FileIdentity, LibraryError> {
    observe_root(root).map(|observed| observed.identity)
}

/// Observe a folder's identity without following a link: its qualified volume
/// and, where the volume's file IDs are stable, its folder ID. Unlike
/// [`observe_root`], a folder without a remount-stable ID (FAT, `exFAT`) is
/// accepted; its identity then names the volume only.
///
/// # Errors
/// `InvalidInput` for a link, a junction or anything but a folder, the I/O
/// error kind when the folder cannot be inspected, and `IdentityConflict`
/// when the volume identity cannot be qualified.
pub fn observe_folder_identity(root: &Path) -> Result<FileIdentity, LibraryError> {
    let meta = fs::symlink_metadata(root).map_err(|error| LibraryError::from_io(root, &error))?;
    if fs_pathsafe::is_link_or_junction_metadata(&meta) || !meta.is_dir() {
        return Err(identity::scoped(
            LibraryError::InvalidInput("not a folder; links are not followed".into()),
            root,
        ));
    }
    let volume = identity::volume_of(root, &meta, &OsVolumes)?;
    let file_id = identity::file_id(root, &meta, &volume)
        .map_err(|error| LibraryError::from_io(root, &error))?;
    Ok(FileIdentity { volume, file_id })
}

/// Re-observe a registered root and refuse it unless it is the registered
/// volume and folder. Intended inside final reconciliation transactions.
///
/// # Errors
/// As [`observe_root_identity`], plus `IdentityConflict` on any mismatch, and
/// `SourceUnavailable` for a network location whose share is not mounted.
pub fn validate_location_root(location: &Location) -> Result<FileIdentity, LibraryError> {
    validate_location_root_in(location, &OsVolumes)
}

/// As [`validate_location_root`], qualifying the volume through `volumes`:
/// a run's [`VolumeCache`] probes each root's volume once (see its invariant).
///
/// # Errors
/// As [`validate_location_root`].
pub(crate) fn validate_location_root_in(
    location: &Location,
    volumes: &impl VolumeProbe,
) -> Result<FileIdentity, LibraryError> {
    let root = location.path.to_path_buf().map_err(|error| locate(error, location))?;
    let observed = identity::observe(&root, volumes).map_err(|error| locate(error, location))?;
    identity::compare(location, &observed, &root).map_err(|error| locate(error, location))?;
    Ok(observed.identity)
}

/// Why [`check_location_root`] refused a root.
#[derive(Debug)]
pub(crate) enum RootRefusal {
    /// The root was observed and is not the registered folder on the
    /// registered volume (or the registered share is not mounted there). It
    /// stays refused until the folder at the path changes.
    Mismatch(LibraryError),
    /// The root or its volume could not be observed, as when a volume query
    /// fails or times out: it may pass when checked again.
    Unobserved(LibraryError),
}

/// [`validate_location_root`], telling a root that was observed and refused
/// from one that could not be observed.
///
/// # Errors
/// The refusal, as [`validate_location_root`] reports it.
pub(crate) fn check_location_root(location: &Location) -> Result<(), RootRefusal> {
    let root = location
        .path
        .to_path_buf()
        .map_err(|error| RootRefusal::Mismatch(locate(error, location)))?;
    let observed = identity::observe(&root, &OsVolumes)
        .map_err(|error| RootRefusal::Unobserved(locate(error, location)))?;
    identity::compare(location, &observed, &root)
        .map_err(|error| RootRefusal::Mismatch(locate(error, location)))
}

/// Observe one file's current fingerprint: no-follow size, nanosecond mtime,
/// remount-stable volume identity and qualified file ID. Reads no content.
///
/// # Errors
/// `InvalidInput` for links, junctions and non-regular files, the I/O error
/// kind when the entry cannot be inspected, and `IdentityConflict` when the
/// volume identity cannot be qualified or the entry changed while its file ID
/// was read (a file still being written).
pub fn probe_fingerprint(path: &Path) -> Result<ObservationFingerprint, LibraryError> {
    probe_fingerprint_in(path, &OsVolumes)
}

/// As [`probe_fingerprint`], qualifying the volume through `volumes`: below
/// a root a run's [`VolumeCache`] already probed, its probe is reused.
///
/// # Errors
/// As [`probe_fingerprint`].
pub(crate) fn probe_fingerprint_in(
    path: &Path,
    volumes: &(impl VolumeProbe + ?Sized),
) -> Result<ObservationFingerprint, LibraryError> {
    let meta = fs::symlink_metadata(path).map_err(|error| LibraryError::from_io(path, &error))?;
    if fs_pathsafe::is_link_or_junction_metadata(&meta) || !meta.is_file() {
        return Err(identity::scoped(
            LibraryError::InvalidInput("not a regular file; links are not followed".into()),
            path,
        ));
    }
    let volume = identity::volume_of(path, &meta, volumes)?;
    let file_id = identity::file_id(path, &meta, &volume)
        .map_err(|error| identity::file_id_error(path, &error))?;
    let modified_ns = meta.modified().ok().and_then(nanos_since_epoch).ok_or_else(|| {
        identity::scoped(
            LibraryError::SourceUnavailable("modification time unavailable".into()),
            path,
        )
    })?;
    Ok(fingerprint(file_id, &meta, &volume, modified_ns))
}

/// Probe `root`'s volume through `volumes` so a run's [`VolumeCache`] holds
/// it before the files below the root are read: the cache keeps only probes
/// taken for a folder. A root that cannot be probed is left to the file
/// reads, which refuse it as they would have.
pub(crate) fn warm_root(root: &Path, volumes: &(impl VolumeProbe + ?Sized)) {
    if let Ok(meta) = fs::symlink_metadata(root) {
        if meta.is_dir() {
            let _ = volumes.probe(root, &meta);
        }
    }
}

/// An original's fingerprint, proven readable, from one no-follow handle
/// ([`HeldFile`]): the file is opened once without following a link, its
/// fingerprint is taken through that handle, and one read through it proves
/// the user can read it: the fingerprint and the readability are those of the
/// one file held. Apply's copy step re-verifies the file against the same
/// recorded fingerprint (`apply::files::snapshot`). `recorded` is the volume
/// the file was recorded on, as [`HeldFile::volume`] takes it. The volume is
/// read through `memo`, so a run over many files asks the operating system
/// once per volume.
///
/// # Errors
/// The open's or read's I/O error (`NotFound` when it is absent), as
/// [`probe_fingerprint`] for what the handle holds.
pub(crate) fn probe_readable_fingerprint_in(
    path: &Path,
    recorded: Option<&VolumeIdentity>,
    memo: &VolumeMemo,
) -> Result<ObservationFingerprint, LibraryError> {
    let held = HeldFile::open(path)?;
    #[cfg(test)]
    run_after_open_hook();
    let observed = held.fingerprint_in(recorded, memo)?;
    held.check_readable()?;
    Ok(observed)
}

#[cfg(test)]
thread_local! {
    /// Test-only: what [`probe_readable_fingerprint_in`] runs on this thread
    /// right after it opens the file. An editor saves by renaming a new file
    /// over the old one, and the interval between the open and the
    /// fingerprint is too short to hit with a real editor.
    static AFTER_OPEN_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_after_open_hook() {
    if let Some(hook) = AFTER_OPEN_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

/// A location root's same-session continuity evidence, taken when new-capture
/// discovery starts watching it: the same folder on the same mounted volume
/// keeps it, while an unmounted, remounted or replaced root does not.
///
/// Besides the root's [`Stamp`], which the walker compares its folders
/// against, it holds the root's [`FolderId`]. On Windows the stamp holds only
/// the creation time, which a replacement folder can share (NTFS can carry
/// it over to a folder created under a name that was just renamed away), so
/// the folder ID tells the two apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RootStamp {
    stamp: Stamp,
    folder: Option<FolderId>,
}

impl RootStamp {
    /// The root's folder ID; `None` on a platform that reports none.
    pub(crate) const fn folder(self) -> Option<FolderId> {
        self.folder
    }
}

/// The stamp of the real folder at `root`, or `None` when it is absent,
/// unreadable, a link, a junction or not a folder. One no-follow `stat`, and
/// on Windows a query of a handle on the folder itself for its folder ID.
pub(crate) fn root_stamp(root: &Path) -> Option<RootStamp> {
    let meta = fs::symlink_metadata(root).ok()?;
    if !meta.is_dir() || fs_pathsafe::is_link_or_junction_metadata(&meta) {
        return None;
    }
    let folder = identity::folder_id(root, &meta).ok()?;
    Some(RootStamp { stamp: identity::stamp(&meta), folder })
}

/// What an entry below a location root is to the walker, decided from its
/// no-follow metadata alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// A supported frame: the next scan reads its header.
    Frame,
    /// A real folder on the root's volume: the walker enters it.
    Folder,
    /// Absent, or nothing the walker reads: a link, a junction, an unsupported
    /// file, a nested foreign volume, or anything below one of those.
    Other,
    /// Not observed: its metadata, or that of a folder above it, could not be
    /// read for another reason than its absence (a share's brief I/O error,
    /// a folder without search permission), or the root no longer carried its
    /// stamp once it was looked up. What it is stays unknown.
    Unobserved,
}

/// One entry by the walker's rules, from its no-follow metadata. The scan
/// ([`Walk::visit`]) and new-capture discovery ([`entry_of`]) both decide by
/// it, so discovery counts exactly the files the next scan reads.
enum Kind {
    /// A link or junction: never followed.
    Link,
    /// A real folder on the root's volume, entered; its stamp.
    Folder(Stamp),
    /// A real folder on another volume: never entered.
    ForeignVolume,
    /// Anything else, with its format: `Unsupported` unless it is a regular
    /// file with a supported extension.
    File(ImageFormat),
}

fn kind(meta: &Metadata, relative: &Path, root: &Stamp) -> Kind {
    if fs_pathsafe::is_link_or_junction_metadata(meta) {
        Kind::Link
    } else if meta.is_dir() {
        let stamp = identity::stamp(meta);
        if stamp.same_device(root) {
            Kind::Folder(stamp)
        } else {
            Kind::ForeignVolume
        }
    } else if meta.is_file() {
        Kind::File(format_of(relative))
    } else {
        Kind::File(ImageFormat::Unsupported)
    }
}

/// What one entry is to discovery, by the walker's rules ([`Kind`]).
fn entry_of(kind: &Kind) -> Entry {
    match kind {
        Kind::Folder(_) => Entry::Folder,
        Kind::File(ImageFormat::Fits | ImageFormat::Xisf) => Entry::Frame,
        Kind::Link | Kind::ForeignVolume | Kind::File(ImageFormat::Unsupported) => Entry::Other,
    }
}

/// What `relative` (a path below `root`, whose stamp is `stamp`) is by the
/// walker's rules: every folder from the root down must be a real folder on
/// the root's volume. See [`entry_at_with`].
pub(crate) fn entry_at(root: &Path, stamp: RootStamp, relative: &Path) -> Entry {
    entry_at_with(root, stamp, relative, |path| fs::symlink_metadata(path))
}

/// [`entry_at`], reading each entry's no-follow metadata on the way down
/// through `stat`.
///
/// An entry, or a folder above it, that is not there is [`Entry::Other`]; one
/// whose metadata could not be read for another reason is
/// [`Entry::Unobserved`]. The root is checked again once the lookup ended:
/// when it no longer carries `stamp` (its folder ID included, as
/// [`root_stamp`] reads it), as when the drive was pulled or replaced
/// meanwhile, the result is not the tree's and is [`Entry::Unobserved`].
pub(crate) fn entry_at_with(
    root: &Path,
    stamp: RootStamp,
    relative: &Path,
    mut stat: impl FnMut(&Path) -> std::io::Result<Metadata>,
) -> Entry {
    let depth = relative.components().count();
    if depth == 0 || relative.components().any(|part| !matches!(part, Component::Normal(_))) {
        return Entry::Other;
    }
    let mut path = root.to_path_buf();
    let found = 'lookup: {
        for (step, part) in relative.components().enumerate() {
            path.push(part);
            let meta = match stat(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    break 'lookup Entry::Other;
                }
                Err(_) => break 'lookup Entry::Unobserved,
            };
            let kind = kind(&meta, relative, &stamp.stamp);
            if step + 1 == depth {
                break 'lookup entry_of(&kind);
            }
            if !matches!(kind, Kind::Folder(_)) {
                break 'lookup Entry::Other;
            }
        }
        Entry::Other
    };
    if root_stamp(root) == Some(stamp) {
        found
    } else {
        Entry::Unobserved
    }
}

/// The size and modification time of the frame at `relative` (a path below
/// `root`, whose stamp is `stamp`), from the no-follow metadata the lookup of
/// [`entry_at`] reads there: `None` unless that lookup finds a frame whose
/// modification time can be read.
pub(crate) fn frame_file(root: &Path, stamp: RootStamp, relative: &Path) -> Option<SizeAndTime> {
    // Each step overwrites it; a lookup that finds a frame ends at its entry.
    let mut last = None;
    let entry = entry_at_with(root, stamp, relative, |path| {
        let meta = fs::symlink_metadata(path)?;
        last = size_and_time(&meta);
        Ok(meta)
    });
    last.filter(|_| entry == Entry::Frame)
}

/// What [`frame_paths`] found below a location root, as relative paths.
#[derive(Debug, Default)]
pub(crate) struct Listing {
    /// Every supported frame.
    pub(crate) frames: Vec<ListedFrame>,
    /// Every folder entered below the root, listed or not.
    pub(crate) folders: Vec<PathBuf>,
    /// The folders below the root that could not be listed, or only in part
    /// (an entry that could not be read or `stat`ed): what they hold is
    /// missing from `frames`, or may be.
    pub(crate) unlisted: Vec<PathBuf>,
}

/// A supported frame [`frame_paths`] found: its relative path, and its size
/// and modification time from the no-follow metadata the walker read there
/// (`None` when the time could not be read).
#[derive(Debug)]
pub(crate) struct ListedFrame {
    pub(crate) path: NativePath,
    pub(crate) file: Option<SizeAndTime>,
}

/// Every supported frame below `root`, listed by the walker's rules (no
/// link, junction or nested foreign volume is entered) without reading a
/// header: the files the next scan of the location reads. A folder below
/// the root that cannot be listed, or only in part, is skipped or kept with
/// what it listed, as a scan would name it incomplete, and named in
/// [`Listing::unlisted`]. Cancellation ends the listing with what it found;
/// a listing canceled before it starts touches nothing.
///
/// As the scan's walker does, each folder is listed only while it is still
/// the folder found when it was queued: one replaced meanwhile (a drive
/// mounted over it, a folder restored in its place) is not listed, and a
/// listing taken while it was replaced is dropped.
///
/// The root's stamp is checked before and after the listing, as a scan
/// checks it before its final batch: a drive pulled mid-walk leaves its
/// remaining folders unreadable, and that partial listing is not the root's.
///
/// # Errors
/// `SourceUnavailable` when `root` no longer carries `stamp`, and the I/O
/// error kind when the root itself cannot be listed.
pub(crate) fn frame_paths(
    root: &Path,
    stamp: RootStamp,
    canceled: &AtomicBool,
) -> Result<Listing, LibraryError> {
    if canceled.load(Ordering::Acquire) {
        return Ok(Listing::default());
    }
    still_root(root, stamp)?;
    let mut listed = Listing::default();
    let mut pending = vec![Rc::new(Folder {
        relative: PathBuf::new(),
        path: root.to_path_buf(),
        stamp: stamp.stamp,
        excluded: Cell::new(false),
    })];
    while let Some(folder) = pending.pop() {
        if canceled.load(Ordering::Acquire) {
            return Ok(listed);
        }
        match list_folder(&folder, &stamp.stamp) {
            Ok(Some(FolderListing { frames, folders, complete })) => {
                listed.frames.extend(frames);
                listed.folders.extend(folders.iter().map(|child| child.relative.clone()));
                pending.extend(folders);
                if !complete {
                    listed.unlisted.push(folder.relative.clone());
                }
            }
            // Replaced since it was queued (a drive mounted over it, a folder
            // restored in its place): what is there now is not what was
            // queued, and an event names its path.
            Ok(None) => {}
            Err(error) if folder.relative.as_os_str().is_empty() => {
                return Err(LibraryError::from_io(root, &error));
            }
            Err(_) => listed.unlisted.push(folder.relative.clone()),
        }
    }
    still_root(root, stamp)?;
    Ok(listed)
}

/// The supported frames and the real folders one folder holds, as relative
/// paths.
struct FolderListing {
    frames: Vec<ListedFrame>,
    folders: Vec<Rc<Folder>>,
    /// Whether every entry was read and `stat`ed.
    complete: bool,
}

/// List `folder` while it is still the real folder recorded: `None` when it
/// changed before or during the listing. An entry that cannot be read or
/// `stat`ed, unless it was removed meanwhile, leaves the listing incomplete.
///
/// # Errors
/// The folder could not be listed.
fn list_folder(folder: &Folder, root: &Stamp) -> std::io::Result<Option<FolderListing>> {
    if !still_folder(&folder.path, &folder.stamp) {
        return Ok(None);
    }
    let mut listing = FolderListing { frames: Vec::new(), folders: Vec::new(), complete: true };
    for entry in fs::read_dir(&folder.path)? {
        let Ok(entry) = entry else {
            // The read stopped part-way.
            listing.complete = false;
            break;
        };
        let relative = folder.relative.join(entry.file_name());
        let path = folder.path.join(entry.file_name());
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => {
                listing.complete &= error.kind() == std::io::ErrorKind::NotFound;
                continue;
            }
        };
        match kind(&meta, &relative, root) {
            Kind::Folder(stamp) => {
                listing.folders.push(Rc::new(Folder {
                    relative,
                    path,
                    stamp,
                    excluded: Cell::new(false),
                }));
            }
            Kind::File(ImageFormat::Fits | ImageFormat::Xisf) => {
                let file = size_and_time(&meta);
                listing.frames.push(ListedFrame { path: NativePath::from_path(&relative), file });
            }
            Kind::Link | Kind::ForeignVolume | Kind::File(ImageFormat::Unsupported) => {}
        }
    }
    // A listing read from a folder replaced mid-read names entries that are
    // not the queued folder's.
    Ok(still_folder(&folder.path, &folder.stamp).then_some(listing))
}

/// `read` applied to `relative`, a folder below `root` (whose stamp is
/// `stamp`; empty for the root itself), while the root still carries
/// `stamp` and every folder from the root down to it is a real folder on
/// the root's volume, checked without following links before the read and
/// after it. A folder, or one above it, that is a link or junction is not
/// read, and a read whose root or folder changed while it ran is discarded.
/// `None` when a check failed.
fn read_real_folder<T>(
    root: &Path,
    stamp: RootStamp,
    relative: &Path,
    read: impl FnOnce(&Path) -> T,
) -> Option<T> {
    let in_tree = || {
        root_stamp(root) == Some(stamp)
            && (relative.as_os_str().is_empty() || entry_at(root, stamp, relative) == Entry::Folder)
    };
    if !in_tree() {
        return None;
    }
    let outcome = read(&root.join(relative));
    in_tree().then_some(outcome)
}

/// Whether `relative`, a folder below `root` (whose stamp is `stamp`), opens
/// for listing, by [`read_real_folder`]'s checks: what a link swapped in
/// reaches does not count.
pub(crate) fn opens(root: &Path, stamp: RootStamp, relative: &Path) -> bool {
    read_real_folder(root, stamp, relative, |folder| fs::read_dir(folder).is_ok()) == Some(true)
}

/// Whether `relative`, a folder below `root` (whose stamp is `stamp`), can
/// now be listed in full: it opens, and every entry is read and `stat`ed (or
/// was removed meanwhile). [`read_real_folder`] checks it, so a listing read
/// through a link, or after the root changed, is discarded.
pub(crate) fn lists_fully(root: &Path, stamp: RootStamp, relative: &Path) -> bool {
    let listed = read_real_folder(root, stamp, relative, |folder| {
        fs::read_dir(folder).is_ok_and(|entries| {
            entries.into_iter().all(|entry| {
                entry.is_ok_and(|entry| match fs::symlink_metadata(entry.path()) {
                    Ok(_) => true,
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                })
            })
        })
    });
    listed == Some(true)
}

/// `SourceUnavailable` unless `root` still carries `stamp`.
fn still_root(root: &Path, stamp: RootStamp) -> Result<(), LibraryError> {
    if root_stamp(root) == Some(stamp) {
        return Ok(());
    }
    Err(identity::scoped(
        LibraryError::SourceUnavailable("the location root is no longer the watched folder".into()),
        root,
    ))
}

/// Walk a registered location and report its observations progressively.
///
/// `progress` receives each batch of files and issues with cumulative
/// counters; sessions can be persisted and browsed before the walk ends.
///
/// # Errors
/// Root, identity and scope failures before the walk, an unlistable scan
/// scope, and any error returned by `progress` (which stops the scan). Once
/// walking, cancellation returns `Canceled` and a lost root returns `Failed`
/// observations instead.
pub fn scan(
    location: &Location,
    options: &ScanOptions,
    mut progress: impl FnMut(ScanBatch) -> Result<(), LibraryError>,
    canceled: &AtomicBool,
) -> Result<ScanObservation, LibraryError> {
    let root = location.path.to_path_buf().map_err(|error| locate(error, location))?;
    let scope =
        scope_path(options.relative_scope.as_ref()).map_err(|error| locate(error, location))?;
    let anchor = identity::observe(&root, &OsVolumes)
        .and_then(|observed| identity::compare(location, &observed, &root).map(|()| observed))
        .map_err(|error| locate(error, location))?;
    let scope_folder =
        enter_scope(&root, &scope, &anchor.stamp).map_err(|error| locate(error, location))?;

    let mut walk = Walk {
        location,
        root: &root,
        root_stamp: anchor.stamp,
        volume: &anchor.identity.volume,
        batch_size: options.batch_size.max(1),
        canceled,
        progress: &mut progress,
        pending: ScanBatch::default(),
        totals: ScanProgress::default(),
        files: Vec::new(),
        issues: Vec::new(),
        incomplete: Vec::new(),
    };
    let halt = walk.run(&scope_folder).err();
    let Walk { totals, files, mut issues, mut incomplete, .. } = walk;
    let scope = NativePath::from_path(&scope);

    let state = match halt {
        None => {
            let state =
                if incomplete.is_empty() { ScanState::Completed } else { ScanState::Partial };
            return Ok(ScanObservation {
                location_id: location.id,
                root_identity: anchor.identity,
                files,
                issues,
                complete_scopes: vec![scope],
                incomplete_scopes: incomplete,
                progress: totals,
                state,
            });
        }
        Some(Halt::Callback(error) | Halt::Failed(error)) => return Err(error),
        Some(Halt::Canceled) => ScanState::Canceled,
        Some(Halt::RootLost(issue)) => {
            issues.push(issue);
            ScanState::Failed
        }
    };
    incomplete.push(scope);
    Ok(ScanObservation {
        location_id: location.id,
        root_identity: anchor.identity,
        files,
        issues,
        complete_scopes: Vec::new(),
        incomplete_scopes: incomplete,
        progress: totals,
        state,
    })
}

/// Attach the location identity (and root scope when none) to an error.
fn locate(error: LibraryError, location: &Location) -> LibraryError {
    match error {
        LibraryError::Context { error, scope, identity: None } => {
            LibraryError::Context { error, scope, identity: Some(location.id) }
        }
        error @ LibraryError::Context { .. } => error,
        error => LibraryError::Context {
            error: Box::new(error),
            scope: Some(location.path.clone()),
            identity: Some(location.id),
        },
    }
}

/// Normalized relative scan scope; `.` components are dropped.
fn scope_path(scope: Option<&NativePath>) -> Result<PathBuf, LibraryError> {
    let Some(scope) = scope else {
        return Ok(PathBuf::new());
    };
    Ok(scope
        .relative_path()?
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .collect())
}

/// Descend to the scan scope without following links or leaving the volume.
fn enter_scope(root: &Path, scope: &Path, root_stamp: &Stamp) -> Result<Rc<Folder>, LibraryError> {
    let mut folder = Rc::new(Folder {
        relative: PathBuf::new(),
        path: root.to_path_buf(),
        stamp: *root_stamp,
        excluded: Cell::new(false),
    });
    for part in scope.components() {
        let path = folder.path.join(part);
        let meta =
            fs::symlink_metadata(&path).map_err(|error| LibraryError::from_io(&path, &error))?;
        let refusal = if fs_pathsafe::is_link_or_junction_metadata(&meta) {
            Some(LibraryError::InvalidInput("scan scope passes through a link or junction".into()))
        } else if !meta.is_dir() {
            Some(LibraryError::InvalidInput("scan scope is not a directory".into()))
        } else if !identity::stamp(&meta).same_device(root_stamp) {
            Some(LibraryError::IdentityConflict("scan scope is on a different volume".into()))
        } else {
            None
        };
        if let Some(error) = refusal {
            return Err(identity::scoped(error, &path));
        }
        folder = Rc::new(Folder {
            relative: folder.relative.join(part),
            path,
            stamp: identity::stamp(&meta),
            excluded: Cell::new(false),
        });
    }
    Ok(folder)
}

/// A folder the walk entered or listed, with the stamp it had then.
///
/// Entries are reached by path, which resolves the folder again. An entry
/// counts only while the folder still holds its recorded stamp, so a drive
/// mounted over it, or a folder restored in its place, after it was listed
/// never lends the listed names another folder's files.
struct Folder {
    relative: PathBuf,
    path: PathBuf,
    stamp: Stamp,
    /// Already recorded as an incomplete scope; its subtree is uncertain.
    excluded: Cell<bool>,
}

/// Whether the entry at `path` is still the real folder recorded with
/// `stamp`: not a link or junction, a folder, and the same stamp. One
/// no-follow `stat`.
fn still_folder(path: &Path, stamp: &Stamp) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        !fs_pathsafe::is_link_or_junction_metadata(&meta)
            && meta.is_dir()
            && identity::stamp(&meta) == *stamp
    })
}

fn root_issue(error: &LibraryError) -> ScanIssue {
    let inner = match error {
        LibraryError::Context { error, .. } => error.as_ref(),
        error => error,
    };
    let availability = match inner {
        LibraryError::SourceUnavailable(_) | LibraryError::NotFound(_) => Availability::Offline,
        LibraryError::AccessDenied(_) => Availability::Unreadable,
        _ => Availability::IdentityConflict,
    };
    ScanIssue {
        relative_path: NativePath::from_path(Path::new("")),
        reason: format!("location root failed final revalidation: {inner}"),
        availability,
    }
}

fn io_availability(error: &std::io::Error) -> Availability {
    match error.kind() {
        std::io::ErrorKind::NotFound => Availability::Offline,
        _ => Availability::Unreadable,
    }
}

/// Why a directory below the scan scope could not serve as listing evidence.
struct ListingFailure {
    reason: String,
    availability: Availability,
    error: LibraryError,
    keep_names: bool,
}

impl ListingFailure {
    fn changed() -> Self {
        let reason = "directory changed during the scan";
        Self {
            reason: reason.into(),
            availability: Availability::Unreadable,
            error: LibraryError::SourceUnavailable(reason.into()),
            keep_names: false,
        }
    }

    fn io(what: &str, error: &std::io::Error, keep_names: bool) -> Self {
        let message = error.to_string();
        Self {
            reason: format!("directory {what}: {message}"),
            availability: io_availability(error),
            error: match error.kind() {
                std::io::ErrorKind::PermissionDenied => LibraryError::AccessDenied(message),
                std::io::ErrorKind::NotFound => LibraryError::NotFound(message),
                _ => LibraryError::SourceUnavailable(message),
            },
            keep_names,
        }
    }
}

/// Ordinary observations carry no content digest; the catalog hashes lazily
/// for explicitly reviewed decisions and custody work.
fn fingerprint(
    file_id: Option<String>,
    meta: &Metadata,
    volume: &VolumeIdentity,
    modified_ns: i128,
) -> ObservationFingerprint {
    ObservationFingerprint {
        identity: FileIdentity { volume: volume.clone(), file_id },
        size_bytes: meta.len(),
        modified_ns,
        content_sha256: None,
    }
}

/// Supported header format, decided by the adapters' own extension rules.
fn format_of(path: &Path) -> ImageFormat {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return ImageFormat::Unsupported;
    };
    let extension = extension.to_ascii_lowercase();
    if FitsExtractor.supports_extension(&extension) {
        ImageFormat::Fits
    } else if XisfExtractor.supports_extension(&extension) {
        ImageFormat::Xisf
    } else {
        ImageFormat::Unsupported
    }
}

/// Signed nanoseconds since the Unix epoch, losslessly.
fn nanos_since_epoch(time: SystemTime) -> Option<i128> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).ok(),
        Err(before) => i128::try_from(before.duration().as_nanos()).ok().map(|nanos| -nanos),
    }
}

/// A file's size and modification time, as a scan records them in its
/// fingerprint; `None` when the time cannot be read.
fn size_and_time(meta: &Metadata) -> Option<SizeAndTime> {
    let modified_ns = meta.modified().ok().and_then(nanos_since_epoch)?;
    Some(SizeAndTime { size_bytes: meta.len(), modified_ns })
}

/// A folder a walk could not list in full is probed again at a sweep, and a
/// folder the watcher refused is checked for whether it opens: once it, or a
/// folder above it, is a link, neither reads through the link.
#[cfg(all(test, unix))]
#[path = "inventory/linked_folders.rs"]
mod linked_folders;

/// The public probe fingerprints the file it opened, not whatever the path
/// names afterwards.
#[cfg(test)]
#[path = "inventory/save_by_rename_probe.rs"]
mod save_by_rename_probe;

/// A held file's volume and fingerprint come from its handle, not its name.
#[cfg(test)]
#[path = "inventory/held_file_volume.rs"]
mod held_file_volume;

/// [`entry_at`] tells a path that is not there from one whose metadata, or
/// that of a folder above it, could not be read.
#[cfg(test)]
#[path = "inventory/entry_lookups.rs"]
mod entry_lookups;

/// A root's continuity stamp tells apart two folders whose [`Stamp`] matches,
/// as on Windows a folder created at the same time as the root it replaced
/// does, by their folder IDs.
#[cfg(all(test, windows))]
#[path = "inventory/root_stamps.rs"]
mod root_stamps;
