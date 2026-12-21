// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Read-only, remount-stable volume and root identity probes.
//!
//! Device numbers and mount paths are session-local, so they never become
//! stable identity; they only provide same-session continuity [`Stamp`]s and
//! nested-volume boundaries. Each platform asks the operating system for the
//! volume UUID or serial through a read-only query, bounded where it runs a
//! system tool. Anything that cannot be qualified fails closed with
//! `IdentityConflict`.
//!
//! A root folder is qualified only by a remount-stable file ID that no other
//! live entry on the volume can hold: APFS/HFS+ object IDs, ext*/XFS/btrfs/
//! F2FS inode numbers and NTFS file reference numbers (which embed a reuse
//! sequence). FAT, `exFAT` and `ReFS` (whose 128-bit IDs have no safe query here)
//! cannot qualify a folder, so their roots are refused. An ext*/XFS inode
//! number can be reused once the original entry is deleted (ext4 hands it to
//! the next entry created), so a Linux file ID also carries the entry's
//! kernel file handle, whose inode generation tells the two apart
//! ([`FileIdentity::unix_file_id`]). Where the filesystem encodes no handles
//! that residual remains and is not claimed as collision proof; an ID read
//! without a handle never matches one recorded with one, or the reverse
//! ([`file_ids_match`]), so a handle read the kernel refuses fails closed.
//!
//! A network share the OS already mounted is identified by the server and
//! share it was mounted from. Its folders qualify only through server file IDs:
//! NFS and AFP keep them, an SMB server must report them, and `WebDAV` never
//! does. Every probe also reports whether the volume is local, removable or a
//! network share (LIB-FR-01, LIB-FR-19).
// Under `test-volumes` `OsVolumes` answers from the fake, so the real probe's
// helpers have no non-test caller. Only a test build carries that feature.
#![cfg_attr(feature = "test-volumes", allow(dead_code))]

use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use crate::{
    file_ids_match, FileIdentity, LibraryError, Location, NativePath, PathSensitivity,
    VolumeIdentity, VolumeKind, NETWORK_ADDRESS_REFUSED,
};

/// Root identity plus its same-session continuity stamp.
pub(super) struct RootObservation {
    pub(super) identity: FileIdentity,
    pub(super) stamp: Stamp,
    /// The kind of volume the root is on.
    pub(super) kind: VolumeKind,
}

/// A qualified volume and the kind of volume it is.
#[derive(Clone, Debug)]
pub struct Probed {
    pub volume: VolumeIdentity,
    pub kind: VolumeKind,
}

/// The operating system's volume queries: the seam [`VolumeCache`] reuses
/// probes over, and that tests replace.
pub trait VolumeProbe: Send + Sync {
    /// Qualify the volume holding `path`, whose no-follow metadata is `meta`.
    ///
    /// # Errors
    /// `IdentityConflict` when the volume cannot be qualified.
    fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError>;

    /// The stable id of the volume holding `path`, whose no-follow metadata
    /// is `meta`, as the platform reports it natively for that entry, in the
    /// encoding [`Self::probe`] records, and the mount instance it was read
    /// on; `None` where the platform has no such native read.
    fn handle_volume(&self, path: &Path, meta: &Metadata) -> Option<HandleVolume>;

    /// Probe `path`, whose no-follow metadata is `meta`, and name the key
    /// this very probe may be reused under: a [`Self::handle_volume`] answer
    /// that cannot name another mount while the key lives. `None` keeps the
    /// probe out of a cache.
    ///
    /// The default reads the handle just before the probe and keeps it only
    /// when the probe answers the id it reported, which is sound where the
    /// probe has to agree with that read (the Windows serial).
    ///
    /// # Errors
    /// As [`Self::probe`].
    fn probe_keyed(
        &self,
        path: &Path,
        meta: &Metadata,
    ) -> Result<(Probed, Option<CacheKey>), LibraryError> {
        let handle = self.handle_volume(path, meta);
        let probed = self.probe(path, meta)?;
        let key = handle.filter(|handle| probed.volume.stable_id.as_deref() == Some(&*handle.id));
        Ok((probed, key.map(CacheKey::new)))
    }
}

/// The key a cached probe answers under.
pub struct CacheKey {
    handle: HandleVolume,
}

impl CacheKey {
    /// The key for `handle`.
    #[must_use]
    pub fn new(handle: HandleVolume) -> Self {
        Self { handle }
    }
}

/// A volume id read natively for one entry, and the mount instance it was
/// read on. A cached probe answers only an entry reporting both again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandleVolume {
    /// The stable volume id, in the encoding [`VolumeProbe::probe`] records.
    pub id: String,
    /// An opaque token for the mount instance the entry is on. Windows reads
    /// the serial from the entry's own handle and leaves it empty; Linux
    /// names the never-reused mount id `statx` reports for the entry (see
    /// `linux_handle`).
    pub mount: String,
}

/// This host's volume probe, run afresh on every call. It always reads the
/// operating system; [`OsVolumes`] is the entry production code names.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealVolumes;

/// The volume probe every production caller names. It is [`RealVolumes`],
/// except under the `test-volumes` feature, where it answers from
/// `testing::volumes::FakeVolumes`, so a test needs no `/dev/disk/by-uuid`
/// and no disk-backed temporary folder. The feature is on no release edge.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsVolumes;

impl VolumeProbe for OsVolumes {
    fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
        #[cfg(feature = "test-volumes")]
        {
            crate::testing::volumes::FakeVolumes.probe(path, meta)
        }
        #[cfg(not(feature = "test-volumes"))]
        {
            RealVolumes.probe(path, meta)
        }
    }

    fn handle_volume(&self, path: &Path, meta: &Metadata) -> Option<HandleVolume> {
        #[cfg(feature = "test-volumes")]
        {
            crate::testing::volumes::FakeVolumes.handle_volume(path, meta)
        }
        #[cfg(not(feature = "test-volumes"))]
        {
            RealVolumes.handle_volume(path, meta)
        }
    }

    fn probe_keyed(
        &self,
        path: &Path,
        meta: &Metadata,
    ) -> Result<(Probed, Option<CacheKey>), LibraryError> {
        #[cfg(feature = "test-volumes")]
        {
            crate::testing::volumes::FakeVolumes.probe_keyed(path, meta)
        }
        #[cfg(not(feature = "test-volumes"))]
        {
            RealVolumes.probe_keyed(path, meta)
        }
    }
}

/// The volume of the held file at `path`, whose metadata is `meta` and whose
/// `fstatfs` names the file system `magic`: [`held_linux_volume`], except under
/// `test-volumes`, where the fake answers as it does for a scan of `path` and
/// ignores `magic`.
///
/// # Errors
/// Why the volume is unqualified.
#[cfg(target_os = "linux")]
pub(super) fn held_volume(
    path: &Path,
    meta: &Metadata,
    magic: u64,
) -> Result<VolumeIdentity, String> {
    #[cfg(feature = "test-volumes")]
    {
        let _ = magic;
        crate::testing::volumes::FakeVolumes
            .probe(path, meta)
            .map(|probed| probed.volume)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(feature = "test-volumes"))]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        held_linux_volume(meta.dev(), magic)
    }
}

impl VolumeProbe for RealVolumes {
    fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
        let probed = probe_volume(path, meta)?;
        probed.volume.validate().map_err(|error| scoped(error, path))?;
        Ok(probed)
    }

    /// Windows reads the serial `GetFileInformationByHandle` reports, which
    /// the volume probe has to agree with. Linux reads the filesystem UUID
    /// udev maps to the device in `meta` (the caller's own observation, never
    /// a second stat) in `/dev/disk/by-uuid`, the read the probe records, and
    /// the never-reused mount id `statx` reports for the same entry (`None`
    /// when `path` is no longer that entry, or the kernel reports only a
    /// mount id it may hand to a later mount: every lookup then probes). A
    /// device number alone is reused by the next
    /// disk in the slot, its UUID is not. macOS reads the UUID
    /// `getattrlist` reports for the entry's volume (`mac_handle`,
    /// astro-plan-ocyuc.8).
    fn handle_volume(&self, path: &Path, meta: &Metadata) -> Option<HandleVolume> {
        #[cfg(windows)]
        {
            let _ = meta;
            windows_handle::information(path).ok().map(|info| HandleVolume {
                id: windows_handle::serial(&info),
                mount: String::new(),
            })
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let seen = linux_mount_seen(rustix::fs::CWD, path, meta)?;
            let id = host_uuid_of(meta.dev()).ok().flatten()?;
            linux_handle(seen, id)
        }
        #[cfg(target_os = "macos")]
        {
            mac_handle(path, meta)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = (path, meta);
            None
        }
    }

    /// Linux opens the folder `O_PATH` and reads its mount id on that
    /// descriptor, held open for the probe, so the key names the mount the
    /// probe then reads (by the device, which that mount holds while the
    /// descriptor is open). The key takes the probe's own UUID and is kept
    /// only when the mount id is never reused and the probe read every input
    /// it answered from (`linux_key`).
    #[cfg(target_os = "linux")]
    fn probe_keyed(
        &self,
        path: &Path,
        meta: &Metadata,
    ) -> Result<(Probed, Option<CacheKey>), LibraryError> {
        use rustix::fs::{Mode, OFlags};
        let held = rustix::fs::open(
            path,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok();
        let seen = held.as_ref().and_then(|held| linux_mount_seen(held, "", meta));
        let (probed, complete) = linux_probe(path, meta)?;
        drop(held);
        probed.volume.validate().map_err(|error| scoped(error, path))?;
        let key = linux_key(seen, &probed, complete).map(CacheKey::new);
        Ok((probed, key))
    }
}

/// The volume probes of one run of reads, reused per location root.
///
/// Invariant: a probe is reused only for an entry at or below the folder it
/// was probed for, and only while that entry natively reports the key the
/// probe itself was kept under ([`VolumeProbe::probe_keyed`]): the probed
/// stable volume id on the same mount instance
/// ([`VolumeProbe::handle_volume`]). A swapped, reformatted or remounted
/// volume reports another id or another mount, so it misses, is probed
/// afresh, and the caller's comparison with the registered identity refuses
/// it before a read or write is trusted. A key comes from the probe's own
/// observation, so a volume swapped during the probe is never recorded under
/// the old key. Where no native id exists (a macOS volume with no UUID, a
/// Linux volume with no UUID link, or a Linux mount id that could name
/// another mount later) every
/// lookup probes: Unix device numbers are session-local, so they cannot stand
/// in for the volume UUID. A filesystem UUID names a filesystem, not a
/// physical disk: two clones share it, which is why a Linux hit also needs
/// the same mount instance.
///
/// Windows reads the serial the volume probe already has to agree with, so a
/// reused probe differs from a fresh one only for a volume that changes its
/// filesystem or drive type while keeping its serial. A miss probes while it
/// holds the cache, so the concurrent readers of one run share one probe.
pub struct VolumeCache {
    source: Box<dyn VolumeProbe>,
    roots: Mutex<Vec<(PathBuf, CacheKey, Probed)>>,
}

impl Default for VolumeCache {
    fn default() -> Self {
        Self::over(OsVolumes)
    }
}

impl VolumeCache {
    /// An empty cache over `source`.
    #[must_use]
    pub fn over(source: impl VolumeProbe + 'static) -> Self {
        Self { source: Box::new(source), roots: Mutex::new(Vec::new()) }
    }
}

impl VolumeProbe for VolumeCache {
    fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
        let Some(handle) = self.source.handle_volume(path, meta) else {
            return self.source.probe(path, meta);
        };
        let mut roots = self.roots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, _, probed)) =
            roots.iter().find(|(root, key, _)| path.starts_with(root) && key.handle == handle)
        {
            return Ok(probed.clone());
        }
        // The miss probes under the lock, so concurrent readers wait for it.
        let (probed, key) = self.source.probe_keyed(path, meta)?;
        if let Some(key) = key.filter(|_| meta.is_dir()) {
            roots.push((path.to_path_buf(), key, probed.clone()));
        }
        drop(roots);
        Ok(probed)
    }

    fn handle_volume(&self, path: &Path, meta: &Metadata) -> Option<HandleVolume> {
        self.source.handle_volume(path, meta)
    }
}

/// Same-session continuity evidence for one directory entry.
///
/// Unix compares device and inode numbers; other platforms compare the
/// creation time because stable Rust exposes no file index there. A stamp is
/// never persisted or used as remount identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    device: Option<u64>,
    file: Option<u64>,
    created: Option<SystemTime>,
}

impl Stamp {
    /// Whether two entries live on the same mounted volume. Platforms without
    /// device numbers surface mounted folders as reparse points instead, which
    /// the walker never follows.
    pub(super) fn same_device(&self, other: &Self) -> bool {
        self.device == other.device
    }
}

pub(super) fn stamp(meta: &Metadata) -> Stamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Stamp { device: Some(meta.dev()), file: Some(meta.ino()), created: None }
    }
    #[cfg(not(unix))]
    {
        Stamp { device: None, file: None, created: meta.created().ok() }
    }
}

/// A folder's identity on its mounted volume: the device and inode numbers on
/// Unix, and on Windows the volume serial number and the 64-bit file index
/// (`nFileIndexHigh << 32 | nFileIndexLow`) that `GetFileInformationByHandle`
/// reports for a handle on the folder itself, which `Metadata` does not
/// expose there. Same-session continuity evidence like [`Stamp`], never
/// persisted.
///
/// `platevault_eject_windows::FolderId`, computed in that crate's
/// `window::folder_id`, names a Windows folder the same way, and the desktop
/// shell copies this one into it (`apps/desktop/src-tauri/src/eject.rs`) to
/// bind a removal notice handle to the watched root. The two must agree, or
/// every root's handle is refused: change both together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderId {
    pub volume: u64,
    pub index: u64,
}

/// The [`FolderId`] of the folder at `path`, whose no-follow metadata is
/// `meta`. Windows opens the folder itself, never a reparse target, and
/// refuses one that turned into a link or junction; elsewhere `meta` holds
/// it. `None` on a platform with neither.
///
/// # Errors
/// The Windows handle could not be opened or queried.
// Only the Windows branch can fail; the shared signature keeps callers uniform.
#[cfg_attr(not(windows), allow(clippy::unnecessary_wraps))]
pub(super) fn folder_id(path: &Path, meta: &Metadata) -> std::io::Result<Option<FolderId>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok(Some(FolderId { volume: meta.dev(), index: meta.ino() }))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        let info = windows_handle::information(path)?;
        Ok(Some(FolderId { volume: info.volume_serial_number(), index: info.file_index() }))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        Ok(None)
    }
}

/// Remount-stable file ID of an entry, recorded only where the volume
/// qualifies its file IDs as stable.
///
/// Unix uses the decimal inode number and, on Linux where the filesystem
/// encodes one, the entry's own kernel file handle, read without following a
/// link ([`FileIdentity::unix_file_id`]); the handle tells an entry apart
/// from one made under its reused inode number. Both are read by path: an
/// entry swapped in between gives an ID that matches neither. Windows opens
/// the entry itself (never a reparse target) and uses the 64-bit file index
/// as 16 hex digits after checking the handle's volume serial against the
/// qualified volume and its length against `meta`; a file that grew in
/// between fails with the `CHANGED_WHILE_READ` kind.
pub fn file_id(
    path: &Path,
    meta: &Metadata,
    volume: &VolumeIdentity,
) -> std::io::Result<Option<String>> {
    if !volume.file_ids_stable {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        #[cfg(test)]
        if inode_only::reads_inode_only() {
            return Ok(Some(FileIdentity::unix_file_id(1, None)));
        }
        let handle = fs_file_handle_linux::of_path(path)?;
        Ok(Some(FileIdentity::unix_file_id(meta.ino(), handle.as_deref())))
    }
    #[cfg(windows)]
    {
        let info = windows_handle::information(path)?;
        if Some(windows_handle::serial(&info)) != volume.stable_id {
            return Err(std::io::Error::other("entry is not on the qualified volume"));
        }
        unchanged_length(meta, info.file_size())?;
        Ok(Some(format!("{:016X}", info.file_index())))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

/// [`file_id`] of the entry `held` keeps open: the inode from `meta`, which
/// the caller read through `held`, and the kernel file handle read through
/// `held` itself, never by a path (macOS and the other Unixes encode none).
#[cfg(unix)]
pub fn held_file_id(
    held: &std::fs::File,
    meta: &Metadata,
    volume: &VolumeIdentity,
) -> std::io::Result<Option<String>> {
    use std::os::unix::fs::MetadataExt;
    if !volume.file_ids_stable {
        return Ok(None);
    }
    #[cfg(test)]
    if inode_only::reads_inode_only() {
        return Ok(Some(FileIdentity::unix_file_id(1, None)));
    }
    let handle = fs_file_handle_linux::of_file(held)?;
    Ok(Some(FileIdentity::unix_file_id(meta.ino(), handle.as_deref())))
}

/// [`file_id`] of the entry `held` keeps open on Windows: the file index of
/// the handle itself, after checking its volume serial against the qualified
/// volume and its length against `meta`, read through `held`.
#[cfg(windows)]
pub fn held_file_id(
    held: &std::fs::File,
    meta: &Metadata,
    volume: &VolumeIdentity,
) -> std::io::Result<Option<String>> {
    if !volume.file_ids_stable {
        return Ok(None);
    }
    let info = windows_handle::held_information(held)?;
    if Some(windows_handle::serial(&info)) != volume.stable_id {
        return Err(std::io::Error::other("entry is not on the qualified volume"));
    }
    unchanged_length(meta, info.file_size())?;
    Ok(Some(format!("{:016X}", info.file_index())))
}

/// The error kind of a file-ID read whose entry changed between its metadata
/// and its handle. No Windows file error decodes to it; a Unix handle read a
/// signal interrupts reports it too, and is observed again the same way.
const CHANGED_WHILE_READ: std::io::ErrorKind = std::io::ErrorKind::Interrupted;

/// Refuse a handle that reports another length than the metadata it was
/// opened after: the file changed in between, typically because it is still
/// being written.
#[cfg(any(windows, test))]
fn unchanged_length(meta: &Metadata, handle_len: u64) -> std::io::Result<()> {
    if meta.is_dir() || handle_len == meta.len() {
        return Ok(());
    }
    Err(std::io::Error::new(CHANGED_WHILE_READ, "entry changed while its file ID was read"))
}

/// The file at `path` on Windows, whatever its names: its volume serial,
/// file index and link count, from one handle on the entry itself.
///
/// # Errors
/// The handle could not be opened or queried, or the entry is a reparse
/// point: the node is then unknown.
#[cfg(windows)]
pub(crate) fn file_node(path: &Path) -> std::io::Result<(u64, u64, u64)> {
    windows_handle::information(path)
        .map(|info| (info.volume_serial_number(), info.file_index(), info.number_of_links()))
}

/// A failed file-ID read as a probe reports it. A link or junction is invalid
/// input. An entry that changed while it was read is an identity conflict, so
/// its reader observes it again rather than refusing it as unreadable: a
/// capture still being written keeps settling. Anything else keeps its I/O
/// error kind.
pub(super) fn file_id_error(path: &Path, error: &std::io::Error) -> LibraryError {
    match error.kind() {
        std::io::ErrorKind::InvalidInput => {
            scoped(LibraryError::InvalidInput(error.to_string()), path)
        }
        CHANGED_WHILE_READ => scoped(LibraryError::IdentityConflict(error.to_string()), path),
        _ => LibraryError::from_io(path, error),
    }
}

pub(super) fn scoped(error: LibraryError, path: &Path) -> LibraryError {
    LibraryError::Context {
        error: Box::new(error),
        scope: Some(NativePath::from_path(path)),
        identity: None,
    }
}

pub(super) fn unqualified(root: &Path, why: &str) -> LibraryError {
    scoped(LibraryError::IdentityConflict(format!("volume identity is unqualified: {why}")), root)
}

/// Observe the identity of a location root without following a link.
///
/// The root must be absolute without `..`, so its meaning never depends on
/// the working directory, and a folder rather than an SMB or URL address:
/// `PlateVault` mounts nothing, so it never touches such an address. Linked
/// ancestors (such as macOS `/var`) are allowed: the recorded volume and folder
/// ID bind the folder they resolved to, so a retargeted ancestor fails the
/// comparison instead of being trusted. `volumes` qualifies the volume:
/// [`OsVolumes`] probes it afresh, a run's [`VolumeCache`] reuses its probe.
pub(super) fn observe(
    root: &Path,
    volumes: &impl VolumeProbe,
) -> Result<RootObservation, LibraryError> {
    if NativePath::from_path(root).is_network_address() {
        return Err(scoped(LibraryError::InvalidInput(NETWORK_ADDRESS_REFUSED.into()), root));
    }
    if !root.is_absolute()
        || root.components().any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(scoped(
            LibraryError::InvalidInput("location root must be an absolute path without ..".into()),
            root,
        ));
    }
    let meta = fs::symlink_metadata(root).map_err(|error| {
        let error = match error.kind() {
            std::io::ErrorKind::NotFound => LibraryError::SourceUnavailable(
                "location root is not present; its volume may be offline".into(),
            ),
            std::io::ErrorKind::PermissionDenied => LibraryError::AccessDenied(error.to_string()),
            _ => LibraryError::SourceUnavailable(error.to_string()),
        };
        scoped(error, root)
    })?;
    if fs_pathsafe::is_link_or_junction_metadata(&meta) {
        return Err(scoped(
            LibraryError::InvalidInput(
                "location root is a link or junction; links are not followed".into(),
            ),
            root,
        ));
    }
    if !meta.is_dir() {
        return Err(scoped(
            LibraryError::IdentityConflict("location root is not a directory".into()),
            root,
        ));
    }
    let Probed { volume, kind } = volumes.probe(root, &meta)?;
    let file_id = file_id(root, &meta, &volume)
        .map_err(|error| unqualified(root, &format!("root folder ID {error}")))?;
    if file_id.is_none() {
        return Err(scoped(
            LibraryError::IdentityConflict(format!(
                "the {} filesystem has no remount-stable folder ID; a replacement folder \
                 at this path could not be told apart, so it cannot be a location root",
                volume.filesystem
            )),
            root,
        ));
    }
    Ok(RootObservation { identity: FileIdentity { volume, file_id }, stamp: stamp(&meta), kind })
}

/// Qualified remount-stable identity of the volume holding an entry.
pub(super) fn volume_of(
    path: &Path,
    meta: &Metadata,
    volumes: &impl VolumeProbe,
) -> Result<VolumeIdentity, LibraryError> {
    volumes.probe(path, meta).map(|probed| probed.volume)
}

/// Refuse an observed root that is not the registered volume and folder.
///
/// A network location whose folder now resolves onto a volume that is not a
/// network share reads Offline instead (`SourceUnavailable`): its share is not
/// mounted, and a folder left at the mount point says nothing about the share's
/// files (LIB-FR-19).
pub(super) fn compare(
    location: &Location,
    observed: &RootObservation,
    root: &Path,
) -> Result<(), LibraryError> {
    let recorded = &location.identity;
    recorded.volume.validate().map_err(|_| {
        scoped(
            LibraryError::IdentityConflict("registered volume identity is unqualified".into()),
            root,
        )
    })?;
    let refusal = if recorded.volume != observed.identity.volume {
        format!(
            "location volume {} {} is not the registered volume {} {}",
            observed.identity.volume.filesystem,
            observed.identity.volume.stable_id.as_deref().unwrap_or("?"),
            recorded.volume.filesystem,
            recorded.volume.stable_id.as_deref().unwrap_or("?"),
        )
    } else if !recorded.volume.file_ids_stable
        || recorded.file_id.is_none()
        || !file_ids_match(recorded.file_id.as_deref(), observed.identity.file_id.as_deref())
    {
        "location root folder is not the registered folder".into()
    } else {
        return Ok(());
    };
    if share_unmounted(location.volume_kind, observed.kind) {
        return Err(scoped(LibraryError::SourceUnavailable(SHARE_UNMOUNTED.into()), root));
    }
    Err(scoped(LibraryError::IdentityConflict(refusal), root))
}

pub(super) const SHARE_UNMOUNTED: &str =
    "the network share of this location is not mounted; its folder is not on a network volume";

/// A network location observed on a volume that is not a network share: the
/// share is unmounted, so the location reads Offline, never Missing.
pub(super) fn share_unmounted(registered: VolumeKind, observed: VolumeKind) -> bool {
    registered == VolumeKind::Network && observed != VolumeKind::Network
}

// ── macOS: statfs, then diskutil VolumeUUID or the mounted share ─────────────

#[cfg(any(target_os = "macos", test))]
const MNT_LOCAL: u32 = 0x0000_1000;

#[cfg(target_os = "macos")]
fn probe_volume(root: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
    use std::os::unix::fs::MetadataExt;
    use std::process::Command;
    let stat =
        rustix::fs::statfs(root).map_err(|error| unqualified(root, &format!("statfs {error}")))?;
    let holds_root = |mount: &Path| {
        fs::symlink_metadata(mount)
            .map(|mounted| mounted.dev() == meta.dev())
            .map_err(|error| format!("mount point {error}"))
    };
    // smbutil is asked about the mount point; a held file never asks it
    // (`held_mac_share`).
    let share = |fstype: &str, source: &str, mount_point: &Path| {
        let smb_server_file_ids = || {
            let mut statshares = Command::new("/usr/bin/smbutil");
            statshares.args(["statshares", "-f", "json", "-m"]).arg(mount_point);
            run_bounded(statshares, MAC_TIMEOUT)
                .map_err(|why| format!("smbutil {why}"))
                .and_then(|listing| smb_file_ids(&String::from_utf8_lossy(&listing)))
        };
        mac_share(fstype, source, smb_server_file_ids)?
            .ok_or_else(|| format!("the {fstype} network volume has no remount-stable identity"))
    };
    mac_volume(&stat, holds_root, share).map_err(|why| unqualified(root, &why))
}

/// How long a macOS volume query may run.
#[cfg(target_os = "macos")]
const MAC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The NUL-terminated text of a `statfs` name field.
#[cfg(target_os = "macos")]
fn mac_text(field: &[std::ffi::c_char]) -> Vec<u8> {
    field.iter().map(|byte| byte.to_ne_bytes()[0]).take_while(|byte| *byte != 0).collect()
}

/// The volume of the file `stat` (`fstatfs` on its own descriptor) was read
/// for. Disk info is asked about the device the statistics name, and must
/// report the mount point they name, and the file system they name. No entry
/// or mount path is looked up: a network mount is answered from the
/// statistics alone and `recorded`, the identity the file was recorded on
/// ([`held_mac_share`]), so the answer is about the file held, whatever its
/// name names by now.
///
/// # Errors
/// Why the volume is unqualified, or is not the recorded share.
#[cfg(target_os = "macos")]
pub(super) fn held_mac_volume(
    stat: &rustix::fs::StatFs,
    recorded: Option<&VolumeIdentity>,
) -> Result<VolumeIdentity, String> {
    use std::os::unix::ffi::OsStrExt;
    let own = mac_text(&stat.f_mntonname);
    let tied = |mount: &Path| Ok(mount.as_os_str().as_bytes() == own.as_slice());
    let share = |fstype: &str, source: &str, _: &Path| held_mac_share(fstype, source, recorded);
    let probed = mac_volume(stat, tied, share)?;
    let fstype = String::from_utf8_lossy(&mac_text(&stat.f_fstypename)).to_ascii_lowercase();
    if probed.volume.filesystem != fstype {
        return Err(format!(
            "disk info names a {} volume, the held file is on {fstype}",
            probed.volume.filesystem
        ));
    }
    Ok(probed.volume)
}

/// The share a held file's statistics name (`fstype`, and `source`, the
/// `f_mntfromname`), with its file-ID policy. Nothing is asked about the
/// mount: a non-SMB share answers as a scan does. `fstatfs` carries no
/// file-ID flag, so an SMB share takes the policy `recorded` holds, only when
/// `recorded` is this very share (file system and address, normalized as
/// [`share_address`] does); with no record it keeps no stable file IDs. The
/// recorded identity has no `f_fsid`, so the address is what is compared.
///
/// # Errors
/// The mount has no remount-stable identity, or the SMB share is not the
/// recorded one: a remount never lends another share's answer.
#[cfg(any(target_os = "macos", test))]
fn held_mac_share(
    fstype: &str,
    source: &str,
    recorded: Option<&VolumeIdentity>,
) -> Result<VolumeIdentity, String> {
    let observed = mac_share(fstype, source, || Ok(false))?
        .ok_or_else(|| format!("the {fstype} network volume has no remount-stable identity"))?;
    if fstype != "smbfs" {
        return Ok(observed);
    }
    let Some(recorded) = recorded else { return Ok(observed) };
    if recorded.filesystem != observed.filesystem || recorded.stable_id != observed.stable_id {
        return Err(format!(
            "the held file is on {}, not the recorded share {}",
            observed.stable_id.as_deref().unwrap_or("?"),
            recorded.stable_id.as_deref().unwrap_or("?"),
        ));
    }
    Ok(VolumeIdentity { file_ids_stable: recorded.file_ids_stable, ..observed })
}

/// [`probe_volume`] from `stat`, the file system statistics of the entry.
/// `tied` answers whether a mount point (the one the statistics name, then
/// the one disk info reports) is the entry's own mount: a root compares its
/// device with the mount point's, a held file the name `fstatfs` reported.
/// `share` answers a network mount from its file system, its source and its
/// mount point.
#[cfg(target_os = "macos")]
fn mac_volume(
    stat: &rustix::fs::StatFs,
    tied: impl Fn(&Path) -> Result<bool, String>,
    share: impl FnOnce(&str, &str, &Path) -> Result<VolumeIdentity, String>,
) -> Result<Probed, String> {
    use std::os::unix::ffi::OsStrExt;
    use std::process::Command;

    let fstype = String::from_utf8_lossy(&mac_text(&stat.f_fstypename)).to_ascii_lowercase();
    let source = String::from_utf8_lossy(&mac_text(&stat.f_mntfromname)).into_owned();
    let mount_point = mac_text(&stat.f_mntonname);
    let mount_point = Path::new(std::ffi::OsStr::from_bytes(&mount_point));
    if !tied(mount_point)? {
        return Err("the mount does not hold the root's volume".into());
    }

    if stat.f_flags & MNT_LOCAL == 0 {
        let volume = share(&fstype, &source, mount_point)?;
        return Ok(Probed { volume, kind: VolumeKind::Network });
    }
    if !source.starts_with("/dev/") {
        return Err("the volume is not backed by a local disk device".into());
    }

    let mut diskutil = Command::new("/usr/sbin/diskutil");
    diskutil.args(["info", "-plist"]).arg(&source);
    let plist = run_bounded(diskutil, MAC_TIMEOUT).map_err(|why| format!("diskutil {why}"))?;
    let info = plist_values(&String::from_utf8_lossy(&plist));
    let field =
        |name: &str| info.get(name).map(|value| value.trim()).filter(|value| !value.is_empty());

    // The answer must describe the volume the root lives on, not merely a
    // volume that once had this device node.
    let mount = field("MountPoint").ok_or("disk info names no mount point")?;
    if !tied(Path::new(mount))? {
        return Err("disk info does not describe the root's volume".into());
    }

    let filesystem = field("FilesystemType").map(str::to_ascii_lowercase).unwrap_or_default();
    let personality = format!(
        "{} {}",
        field("FilesystemName").unwrap_or_default(),
        field("FilesystemUserVisibleName").unwrap_or_default()
    )
    .to_ascii_lowercase();
    let case_sensitive = personality.contains("case-sensitive");
    let (file_ids_stable, case, normalization) = match filesystem.as_str() {
        "apfs" | "hfs" => (
            true,
            if case_sensitive { PathSensitivity::Sensitive } else { PathSensitivity::Insensitive },
            PathSensitivity::Insensitive,
        ),
        "msdos" | "exfat" => (false, PathSensitivity::Insensitive, PathSensitivity::Unknown),
        _ => (false, PathSensitivity::Unknown, PathSensitivity::Unknown),
    };
    Ok(Probed {
        volume: VolumeIdentity {
            filesystem,
            stable_id: field("VolumeUUID").map(str::to_ascii_uppercase),
            file_ids_stable,
            case,
            normalization,
        },
        kind: mac_disk_kind(&info),
    })
}

/// The lookup handle for the entry at `path`, whose no-follow metadata is
/// `meta`: the volume UUID `getattrlist` reports for it, which a swapped disk
/// does not keep, on the device number it was read on, which a clone with the
/// same UUID is unlikely to be given as well. `None` when the volume reports
/// no UUID or `path` is no longer the entry `meta` describes, so every lookup
/// probes. The probe's `diskutil` `VolumeUUID` is the same text; a key is kept
/// only when the two agree (`VolumeProbe::probe_keyed`).
// shortcut: macOS has no never-reused mount id, so the device number stands
// in; a clone with the same UUID that is handed the same device number would
// share a key. Upgrade if macOS gains a unique mount id.
#[cfg(target_os = "macos")]
fn mac_handle(path: &Path, meta: &Metadata) -> Option<HandleVolume> {
    use std::os::unix::fs::MetadataExt;
    let id = fs_volume_macos::volume_uuid(path).ok()?;
    let now = fs::symlink_metadata(path).ok()?;
    (now.dev() == meta.dev() && now.ino() == meta.ino())
        .then(|| HandleVolume { id, mount: format!("dev {}", meta.dev()) })
}

/// A share macOS mounted, identified by the server and share it came from.
/// NFS and AFP keep server file IDs; an SMB server qualifies its folders only
/// when it reports file IDs, and `WebDAV` never does. Path case is unknown.
/// `Err` when the SMB server's file-ID support could not be learned: the
/// answer is unknown, never a definite "no" (LIB-FR-19).
#[cfg(any(target_os = "macos", test))]
fn mac_share(
    fstype: &str,
    source: &str,
    smb_server_file_ids: impl FnOnce() -> Result<bool, String>,
) -> Result<Option<VolumeIdentity>, String> {
    let (scheme, file_ids_stable) = match fstype {
        "smbfs" => ("smb", smb_server_file_ids()?),
        "afpfs" => ("afp", true),
        "nfs" => ("nfs", true),
        "webdav" => ("webdav", false),
        _ => return Ok(None),
    };
    Ok(share_address(scheme, source).map(|stable_id| VolumeIdentity {
        stable_id: Some(stable_id),
        filesystem: fstype.to_owned(),
        file_ids_stable,
        case: PathSensitivity::Unknown,
        normalization: PathSensitivity::Unknown,
    }))
}

/// Whether `smbutil statshares -f json -m <mount>` reports that the server
/// keeps file IDs. Apple's `statshares.c` prints a JSON array with one object
/// per share, so one mount lists exactly one; the share name is a string value
/// and can never be read as an attribute. macOS 13 and later (`SMBClient` 382+)
/// always write `USER_ID` as a number and `FILE_IDS_SUPPORTED` as a JSON
/// boolean. macOS 12 (`SMBClient` 286/287) writes `USER_ID` as a decimal string,
/// each capability as the string `"TRUE"`, omits it when unset, and writes no
/// boolean at all. The era comes from the whole object first, then the value
/// must have that era's type: macOS 12 `"TRUE"` is yes and absent is no; macOS
/// 13+ requires a boolean. Anything else is an error, never a "no": output that
/// is not one JSON array, no share (the share could not be read), more than one
/// share, an object without its `share_name` and `SMB_VERSION`, an unknown or
/// mixed era, or a value of the wrong type for its era.
#[cfg(any(target_os = "macos", test))]
fn smb_file_ids(listing: &str) -> Result<bool, String> {
    use serde_json::Value;

    const KEY: &str = "FILE_IDS_SUPPORTED";
    let parsed: Value = serde_json::from_str(listing)
        .map_err(|error| format!("smbutil statshares printed no JSON share list: {error}"))?;
    let share = match parsed.as_array().map(Vec::as_slice) {
        Some([share]) => share,
        Some([]) => return Err("smbutil statshares listed no share".into()),
        Some(_) => return Err("smbutil statshares listed more than one share".into()),
        None => return Err("smbutil statshares printed no share list".into()),
    };
    let Some(share) = share.as_object() else {
        return Err("smbutil statshares listed a share that is not an object".into());
    };
    if !share.get("share_name").is_some_and(Value::is_string)
        || !share.get("SMB_VERSION").is_some_and(Value::is_string)
    {
        return Err("smbutil statshares listed a share without its name and SMB version".into());
    }
    // One rule: classify the era from the whole object, then require that era's
    // value type. macOS 12 (`SMBClient` 286/287) writes `USER_ID` as a decimal
    // string and every capability as the string "TRUE", never a boolean. macOS
    // 13+ writes `USER_ID` as a number and the capability as a boolean. Any
    // other shape, including a string `USER_ID` beside a boolean, is unknown.
    let monterey = match share.get("USER_ID") {
        Some(Value::String(_)) if !share.values().any(Value::is_boolean) => true,
        Some(Value::Number(_)) => false,
        _ => return Err("smbutil statshares listed a share of no known macOS format".into()),
    };
    match (monterey, share.get(KEY)) {
        (true, Some(Value::String(value))) if value == "TRUE" => Ok(true),
        (true, None) => Ok(false),
        (false, Some(Value::Bool(supported))) => Ok(*supported),
        _ => Err(format!("smbutil statshares {KEY} is not valid for its macOS format")),
    }
}

/// An external, ejectable or removable-media disk reads removable. A mounted
/// disk image (`BusProtocol` `Disk Image`) reads local whatever else it
/// reports: it is a file on another volume, never a USB or SD device to
/// import from (071 STO-IMP-FR-10). Locations treat local and removable
/// volumes alike; only a network share differs.
#[cfg(any(target_os = "macos", test))]
fn mac_disk_kind(info: &std::collections::BTreeMap<String, String>) -> VolumeKind {
    let is = |key: &str, value: &str| info.get(key).is_some_and(|found| found == value);
    if is("BusProtocol", "Disk Image") {
        VolumeKind::Local
    } else if is("RemovableMediaOrExternalDevice", "true")
        || is("RemovableMedia", "true")
        || is("Ejectable", "true")
        || is("Internal", "false")
    {
        VolumeKind::Removable
    } else {
        VolumeKind::Local
    }
}

/// Top-level `<key>`/`<string>` pairs of an XML property list, and its
/// booleans as `"true"`/`"false"`.
#[cfg(any(target_os = "macos", test))]
fn plist_values(xml: &str) -> std::collections::BTreeMap<String, String> {
    fn unescape(text: &str) -> String {
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    }

    let mut values = std::collections::BTreeMap::new();
    let mut depth = 0_usize;
    let mut key: Option<String> = None;
    let mut rest = xml;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[..close];
        rest = &rest[close + 1..];
        let empty = tag.ends_with('/');
        let name = tag.trim_end_matches('/').split_whitespace().next().unwrap_or_default();
        match name {
            "dict" | "array" => {
                key = None;
                if !empty {
                    depth += 1;
                }
            }
            "/dict" | "/array" => depth = depth.saturating_sub(1),
            "key" | "string" if depth == 1 => {
                let text = if empty {
                    ""
                } else {
                    let end = format!("</{name}>");
                    let Some(length) = rest.find(&end) else { break };
                    let text = &rest[..length];
                    rest = &rest[length + end.len()..];
                    text
                };
                if name == "key" {
                    key = Some(unescape(text));
                } else if let Some(key) = key.take() {
                    values.insert(key, unescape(text));
                }
            }
            "true" | "false" if depth == 1 && empty => {
                if let Some(key) = key.take() {
                    values.insert(key, name.to_owned());
                }
            }
            _ if depth == 1 && !name.starts_with('/') => key = None,
            _ => {}
        }
    }
    values
}

// ── Linux: /dev/disk/by-uuid + /proc/self/mountinfo ─────────────────────────

#[cfg(target_os = "linux")]
fn probe_volume(root: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
    linux_probe(root, meta).map(|(probed, _)| probed)
}

/// The volume probe, and whether it read every input it answered from: a
/// share, or a sysfs node or `removable` flag that could not be read (whose
/// kind then comes from the device path alone), is not complete, so no cache
/// keeps it.
#[cfg(target_os = "linux")]
fn linux_probe(root: &Path, meta: &Metadata) -> Result<(Probed, bool), LibraryError> {
    use std::os::unix::fs::MetadataExt;

    let device = meta.dev();
    let (volume, share) = linux_volume(device).map_err(|why| unqualified(root, &why))?;
    if share {
        return Ok((Probed { volume, kind: VolumeKind::Network }, false));
    }
    let (kind, complete) = linux_block_kind(Path::new("/sys"), &linux_device_name(device));
    Ok((Probed { volume, kind }, complete))
}

/// The volume of the device `device` (`st_dev`), and whether it is a share:
/// its mount table entry and its udev UUID, both keyed by the device number.
#[cfg(target_os = "linux")]
fn linux_volume(device: u64) -> Result<(VolumeIdentity, bool), String> {
    let wanted = linux_device_name(device);
    let mountinfo =
        fs::read_to_string("/proc/self/mountinfo").map_err(|error| format!("mountinfo {error}"))?;
    let mount = mountinfo
        .lines()
        .find_map(|line| mount_entry(line, &wanted))
        .ok_or("no mount entry describes the root's device")?;
    if let Some(volume) = linux_share(&mount) {
        return Ok((volume, true));
    }
    let filesystem = mount.filesystem;

    let stable_id = host_uuid_of(device).map_err(|error| format!("{LINUX_BY_UUID} {error}"))?;

    let (file_ids_stable, case, normalization) = match filesystem.as_str() {
        "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "f2fs" => {
            (true, PathSensitivity::Sensitive, PathSensitivity::Sensitive)
        }
        "vfat" | "exfat" => (false, PathSensitivity::Insensitive, PathSensitivity::Unknown),
        _ => (false, PathSensitivity::Unknown, PathSensitivity::Unknown),
    };
    Ok((VolumeIdentity { filesystem, stable_id, file_ids_stable, case, normalization }, false))
}

/// The volume of the file whose own metadata names `device` and whose
/// `fstatfs` names the file system `magic` (`f_type`): the mount table entry
/// of that device must name a file system of that kind, so a table entry
/// that no longer describes the held file is refused.
///
/// # Errors
/// Why the volume is unqualified.
#[cfg(target_os = "linux")]
pub(super) fn held_linux_volume(device: u64, magic: u64) -> Result<VolumeIdentity, String> {
    let (volume, _) = linux_volume(device)?;
    let expected: Option<u64> = match volume.filesystem.as_str() {
        "ext2" | "ext3" | "ext4" => Some(0xEF53),
        "xfs" => Some(0x5846_5342),
        "btrfs" => Some(0x9123_683E),
        "f2fs" => Some(0xF2F5_2010),
        "vfat" => Some(0x4D44),
        "exfat" => Some(0x2011_BAB0),
        _ => None,
    };
    if expected.is_some_and(|expected| expected != magic) {
        return Err(format!(
            "the mount table names {} for the held file's device, its handle another file system",
            volume.filesystem
        ));
    }
    Ok(volume)
}

#[cfg(target_os = "linux")]
const LINUX_BY_UUID: &str = "/dev/disk/by-uuid";

/// `device` as `major:minor`, the spelling mountinfo and sysfs use.
#[cfg(target_os = "linux")]
fn linux_device_name(device: u64) -> String {
    let major = ((device >> 32) & 0xffff_f000) | ((device >> 8) & 0x0000_0fff);
    let minor = ((device >> 12) & 0xffff_ff00) | (device & 0x0000_00ff);
    format!("{major}:{minor}")
}

/// The kind block device `wanted` (`major:minor`) makes the volume, read in
/// the sysfs tree at `sys`, and whether every input was read: a USB disk or a
/// disk the kernel flags removable is removable; partitions inherit the flag.
/// A USB path is removable even when neither `removable` flag can be read;
/// a node that cannot be resolved reports local. Either gap is incomplete.
#[cfg(target_os = "linux")]
fn linux_block_kind(sys: &Path, wanted: &str) -> (VolumeKind, bool) {
    let Ok(node) = fs::canonicalize(sys.join("dev/block").join(wanted)) else {
        return (VolumeKind::Local, false);
    };
    let flag = |dir: &Path| fs::read_to_string(dir.join("removable")).ok();
    let removable = flag(&node).or_else(|| node.parent().and_then(flag));
    let complete = removable.is_some();
    (sysfs_kind(&node.to_string_lossy(), removable.as_deref()), complete)
}

/// `STATX_MNT_ID_UNIQUE` (Linux 6.8): a 64-bit mount id the kernel never
/// hands to another mount. rustix 1.1 does not name it.
#[cfg(target_os = "linux")]
const STATX_MNT_ID_UNIQUE: u32 = 0x4000;

/// The mount id `statx` reported for one entry, and whether it is the
/// never-reused one.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MountSeen {
    id: u64,
    unique: bool,
}

#[cfg(target_os = "linux")]
impl MountSeen {
    /// The mount a `statx` reply names, from its returned mask.
    fn from_statx(mask: u32, id: u64) -> Option<Self> {
        if mask & STATX_MNT_ID_UNIQUE != 0 {
            Some(Self { id, unique: true })
        } else if mask & rustix::fs::StatxFlags::MNT_ID.bits() != 0 {
            Some(Self { id, unique: false })
        } else {
            None
        }
    }

    fn token(self) -> String {
        let kind = if self.unique { "unique" } else { "reusable" };
        format!("mount {kind} {}", self.id)
    }
}

/// The mount of the entry at `path` under `dir` (an empty `path` reads `dir`
/// itself), read without following a link; `None` when it is no longer the
/// entry `meta` describes or reports no mount id.
#[cfg(target_os = "linux")]
fn linux_mount_seen(
    dir: impl rustix::fd::AsFd,
    path: impl AsRef<Path>,
    meta: &Metadata,
) -> Option<MountSeen> {
    use rustix::fs::{AtFlags, StatxFlags};
    use std::os::unix::fs::MetadataExt;
    let flags = AtFlags::SYMLINK_NOFOLLOW | AtFlags::EMPTY_PATH;
    let mask = StatxFlags::BASIC_STATS
        | StatxFlags::MNT_ID
        | StatxFlags::from_bits_retain(STATX_MNT_ID_UNIQUE);
    let seen = linux_statx(dir, path.as_ref(), flags, mask).ok()?;
    let device = rustix::fs::makedev(seen.stx_dev_major, seen.stx_dev_minor);
    (device == meta.dev() && seen.stx_ino == meta.ino()).then_some(())?;
    MountSeen::from_statx(seen.stx_mask, seen.stx_mnt_id)
}

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    /// Test seam: this thread's `statx` fails with `ENOSYS`, as on a kernel
    /// before 4.11 or under a seccomp filter that refuses it.
    static STATX_ENOSYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `statx`, which the test seam [`STATX_ENOSYS`] can make fail.
#[cfg(target_os = "linux")]
fn linux_statx(
    dir: impl rustix::fd::AsFd,
    path: &Path,
    flags: rustix::fs::AtFlags,
    mask: rustix::fs::StatxFlags,
) -> rustix::io::Result<rustix::fs::Statx> {
    #[cfg(test)]
    if STATX_ENOSYS.with(std::cell::Cell::get) {
        return Err(rustix::io::Errno::NOSYS);
    }
    rustix::fs::statx(dir, path, flags, mask)
}

/// The lookup handle for the entry whose mount `statx` reported as `seen`,
/// on the volume with UUID `id`: only a never-reused mount id names one
/// mount for good. A reusable id could name a later mount at the same root,
/// so such an entry gets no handle and every lookup probes it afresh.
#[cfg(target_os = "linux")]
fn linux_handle(seen: MountSeen, id: String) -> Option<HandleVolume> {
    seen.unique.then(|| HandleVolume { id, mount: seen.token() })
}

/// The key a Linux probe may be cached under: `seen` is the mount read on
/// the probe's `O_PATH` descriptor before the probe, the id is the probe's
/// own UUID. `None` (probe afresh) when no never-reused mount id was read,
/// the probe found no UUID, or it was not `complete`.
#[cfg(target_os = "linux")]
fn linux_key(seen: Option<MountSeen>, probed: &Probed, complete: bool) -> Option<HandleVolume> {
    let seen = seen.filter(|_| complete)?;
    linux_handle(seen, probed.volume.stable_id.clone()?)
}

/// [`linux_uuid_of`] over the host's `/dev/disk/by-uuid`.
#[cfg(target_os = "linux")]
fn host_uuid_of(device: u64) -> std::io::Result<Option<String>> {
    linux_uuid_of(Path::new(LINUX_BY_UUID), device)
}

/// The lowercased filesystem UUID that `by_uuid` (udev's `/dev/disk/by-uuid`)
/// links to the block device `device`; `None` when no link names it.
///
/// # Errors
/// `by_uuid` could not be listed.
#[cfg(target_os = "linux")]
fn linux_uuid_of(by_uuid: &Path, device: u64) -> std::io::Result<Option<String>> {
    use std::os::unix::fs::MetadataExt;
    Ok(fs::read_dir(by_uuid)?.flatten().find_map(|link| {
        fs::metadata(link.path())
            .is_ok_and(|node| node.rdev() == device)
            .then(|| link.file_name().to_str().map(str::to_ascii_lowercase))
            .flatten()
    }))
}

/// One `/proc/self/mountinfo` entry: file system type, source and super options.
#[cfg(any(target_os = "linux", test))]
struct MountEntry {
    filesystem: String,
    source: String,
    options: String,
}

/// The entry of the mount with `device` (`major:minor`), if this line is it.
#[cfg(any(target_os = "linux", test))]
fn mount_entry(line: &str, device: &str) -> Option<MountEntry> {
    let fields: Vec<&str> = line.split(' ').collect();
    if fields.get(2) != Some(&device) {
        return None;
    }
    let separator = fields.iter().position(|field| *field == "-")?;
    let field = |offset: usize| fields.get(separator + offset).copied().unwrap_or_default();
    Some(MountEntry {
        filesystem: field(1).to_ascii_lowercase(),
        source: field(2).to_owned(),
        options: field(3).to_owned(),
    })
}

/// A mounted NFS or SMB share, identified by the server and share it was
/// mounted from. Server inode numbers qualify NFS folders; SMB folders qualify
/// only with `serverino`, the server's file IDs, instead of client-made ones.
#[cfg(any(target_os = "linux", test))]
fn linux_share(mount: &MountEntry) -> Option<VolumeIdentity> {
    let (scheme, file_ids_stable) = match mount.filesystem.as_str() {
        "nfs" | "nfs4" => ("nfs", true),
        "cifs" | "smb3" | "smbfs" => {
            ("smb", mount.options.split(',').any(|option| option == "serverino"))
        }
        _ => return None,
    };
    Some(VolumeIdentity {
        stable_id: Some(share_address(scheme, &mount.source)?),
        filesystem: mount.filesystem.clone(),
        file_ids_stable,
        case: PathSensitivity::Unknown,
        normalization: PathSensitivity::Unknown,
    })
}

#[cfg(any(target_os = "linux", test))]
fn sysfs_kind(node: &str, removable: Option<&str>) -> VolumeKind {
    if node.contains("/usb") || removable.is_some_and(|flag| flag.trim() == "1") {
        VolumeKind::Removable
    } else {
        VolumeKind::Local
    }
}

/// The server and share a network volume was mounted from, without the user it
/// was mounted as, so it stays the same across remounts. SMB and AFP names are
/// case-insensitive; NFS export paths keep their case.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn share_address(scheme: &str, source: &str) -> Option<String> {
    let source = source.trim().replace('\\', "/");
    let authority_path = |rest: &str| match rest.split_once('/') {
        Some((authority, path)) => (authority.to_owned(), format!("/{path}")),
        None => (rest.to_owned(), String::new()),
    };
    let (authority, path) = if let Some((_, rest)) = source.split_once("://") {
        authority_path(rest)
    } else if let Some(rest) = source.strip_prefix("//") {
        authority_path(rest)
    } else {
        let (host, path) = source.split_once(":/")?;
        (host.to_owned(), format!("/{path}"))
    };
    let host = authority.rsplit_once('@').map_or(authority.as_str(), |(_, host)| host);
    if host.is_empty() {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = if matches!(scheme, "smb" | "afp") { path.to_lowercase() } else { path.to_owned() };
    Some(format!("{scheme}://{}{path}", host.to_ascii_lowercase()))
}

// ── Windows: the volume root's Win32 information, checked against the handle ─

/// Win32 drive type: 2 removable, 3 fixed, 4 remote (a mapped share),
/// 5 optical, 6 RAM disk; `None` for 0 (unknown) and 1 (no root).
#[cfg(any(windows, test))]
const fn windows_kind(drive_type: u32) -> Option<VolumeKind> {
    match drive_type {
        2 | 5 => Some(VolumeKind::Removable),
        3 | 6 => Some(VolumeKind::Local),
        4 => Some(VolumeKind::Network),
        _ => None,
    }
}

/// The volume holding `root`, qualified as the `Win32_Volume` and
/// `Win32_LogicalDisk` query it replaces did (astro-plan-f2di3):
///
/// - Only a drive path names a volume. A share (`\\server\share`,
///   `\\?\UNC\…`), a device path or a volume GUID path is refused.
/// - A mapped network drive, whose letter `GetDriveTypeW` answers as
///   `DRIVE_REMOTE`, is a Network volume with the file system and serial its
///   server reports for the share.
/// - Any other drive qualifies only where its volume root is on the same
///   letter, is named `\\?\Volume{GUID}\` (a local volume's mount point) and
///   is removable, fixed, optical or a RAM disk. A SUBST drive is no volume
///   mount point, and a drive Windows cannot type is not trusted, so both are
///   refused.
///
/// In every case the volume serial must be the one the no-follow handle on
/// the entry reports.
#[cfg(windows)]
fn probe_volume(root: &Path, _meta: &Metadata) -> Result<Probed, LibraryError> {
    use std::path::{Component, Prefix};

    /// `GetDriveTypeW` for a mapped share.
    const DRIVE_REMOTE: u32 = 4;

    let path = std::path::absolute(root)
        .map_err(|error| unqualified(root, &format!("absolute path {error}")))?;
    let letter_of = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(letter.to_ascii_uppercase())
            }
            _ => None,
        },
        _ => None,
    };
    let letter = letter_of(&path)
        .ok_or_else(|| unqualified(root, "the path is not on a drive of this host"))?;
    let drive = PathBuf::from(format!(r"{}:\", char::from(letter)));
    let drive_type = fs_volume_windows::drive_type(&drive)
        .map_err(|error| unqualified(root, &format!("drive type {error}")))?;
    let volume = fs_volume_windows::volume(&path)
        .map_err(|error| unqualified(root, &format!("volume query {error}")))?;
    let kind = if drive_type == DRIVE_REMOTE {
        VolumeKind::Network
    } else {
        match windows_kind(volume.drive_type) {
            Some(kind @ (VolumeKind::Local | VolumeKind::Removable))
                if volume.name.is_some() && letter_of(&volume.root) == Some(letter) =>
            {
                kind
            }
            _ => {
                return Err(unqualified(
                    root,
                    &format!(
                        "{} is not a local volume's drive (a SUBST drive, or one Windows \
                         cannot type)",
                        drive.display()
                    ),
                ))
            }
        }
    };

    // The volume root's answer must describe the volume the entry itself is
    // on: the no-follow handle's serial has to agree with it. A mapped network
    // drive reports the serial its server gives the share.
    let entry_serial = windows_handle::information(root)
        .map(|info| info.volume_serial_number())
        .map_err(|error| unqualified(root, &format!("volume handle {error}")))?;
    if u64::from(volume.serial) != entry_serial {
        return Err(unqualified(
            root,
            &format!("the volume at {} does not hold the entry", volume.root.display()),
        ));
    }
    Ok(Probed { volume: windows_identity(&volume.filesystem, entry_serial), kind })
}

/// The volume identity of a Windows volume from its file system name and
/// serial. A root reads both from its volume's mount point; a held entry
/// reads both through its own handle (`GetVolumeInformationByHandleW`).
#[cfg(windows)]
pub(super) fn windows_identity(filesystem: &str, serial: u64) -> VolumeIdentity {
    let filesystem = filesystem.trim().to_ascii_lowercase();

    // Windows stores names without Unicode normalization and compares case
    // insensitively on these filesystems. Only NTFS file reference numbers
    // (64-bit, with a reuse sequence) qualify as stable file IDs; ReFS uses
    // 128-bit IDs and FAT/exFAT derive IDs from directory-entry positions.
    let (case, normalization) = match filesystem.as_str() {
        "ntfs" | "refs" | "fat" | "fat32" | "exfat" => {
            (PathSensitivity::Insensitive, PathSensitivity::Sensitive)
        }
        _ => (PathSensitivity::Unknown, PathSensitivity::Unknown),
    };
    VolumeIdentity {
        file_ids_stable: filesystem == "ntfs",
        filesystem,
        stable_id: Some(format!("{serial:08X}")),
        case,
        normalization,
    }
}

/// No-follow handle queries through the safe `winapi-util` wrapper.
#[cfg(windows)]
mod windows_handle {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u64 = 0x0400;

    /// `GetFileInformationByHandle` for the entry itself, never a reparse
    /// target, opened without read or write access.
    pub(super) fn information(path: &Path) -> std::io::Result<winapi_util::file::Information> {
        let handle = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let info = winapi_util::file::information(&handle)?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "entry is a reparse point; links and junctions are not followed",
            ));
        }
        Ok(info)
    }

    /// `GetFileInformationByHandle` through a handle already open on the
    /// entry itself, refusing a reparse point.
    pub(super) fn held_information(
        handle: &std::fs::File,
    ) -> std::io::Result<winapi_util::file::Information> {
        let info = winapi_util::file::information(handle)?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "entry is a reparse point; links and junctions are not followed",
            ));
        }
        Ok(info)
    }

    /// Volume serial as eight upper-case hex digits.
    pub(super) fn serial(info: &winapi_util::file::Information) -> String {
        format!("{:08X}", info.volume_serial_number())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn probe_volume(root: &Path, _meta: &Metadata) -> Result<Probed, LibraryError> {
    Err(unqualified(root, "no stable volume identity probe exists for this platform"))
}

/// Run a read-only system query with a deadline; stdout only, capped at 1 MiB.
#[cfg(target_os = "macos")]
pub fn run_bounded(
    mut command: std::process::Command,
    timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + timeout;
    let late = || format!("did not answer within {} s", timeout.as_secs());
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().map_err(|error| format!("could not start: {error}"))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("produced no output pipe".into());
    };
    let (read, output) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = read.send(stdout.take(1 << 20).read_to_end(&mut bytes).map(|_| bytes));
    });
    // The deadline bounds the query until its output closes, without
    // polling: each query run here (`mount`, `diskutil`, `smbutil`) closes
    // its output as it exits.
    let output = match output.recv_timeout(timeout) {
        Ok(output) => output,
        Err(why) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(match why {
                RecvTimeoutError::Timeout => late(),
                RecvTimeoutError::Disconnected => "output reader panicked".to_owned(),
            });
        }
    };
    // Its exit then normally comes at once; whatever is left of the deadline
    // still bounds one that closed its output and kept running.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(late());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        }
    };
    let output = output.map_err(|error| format!("output unreadable: {error}"))?;
    if !status.success() {
        return Err(format!("exited with {status}"));
    }
    Ok(output)
}

/// A test switch for Unix file IDs that can't tell a reused number apart
/// (astro_plan-z7hm8).
#[cfg(test)]
pub mod inode_only {
    thread_local! {
        /// Whether this thread's Unix file IDs read as one inode number
        /// without a kernel file handle: every entry then looks alike, as a
        /// reused number does on a volume that encodes no handle.
        static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether [`with_inode_only_ids`] is on for this thread.
    pub fn reads_inode_only() -> bool {
        ON.get()
    }

    /// Run `run` with this thread's Unix file IDs read as one inode number
    /// without a kernel file handle.
    pub fn with_inode_only_ids<T>(run: impl FnOnce() -> T) -> T {
        ON.set(true);
        let out = run();
        ON.set(false);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_shares_are_identified_by_server_and_share_without_the_user() {
        let smb = mac_share("smbfs", "//Astro@NAS.local/Captures", || Ok(true)).unwrap().unwrap();
        assert_eq!(smb.stable_id.as_deref(), Some("smb://nas.local/captures"));
        assert!(smb.file_ids_stable);
        assert_eq!(smb.case, PathSensitivity::Unknown);
        let other_user =
            mac_share("smbfs", "//guest;WORK@nas.local/CAPTURES/", || Ok(true)).unwrap().unwrap();
        assert_eq!(
            other_user.stable_id, smb.stable_id,
            "a remount as another user is the same share"
        );
        assert!(
            !mac_share("smbfs", "//nas/Captures", || Ok(false)).unwrap().unwrap().file_ids_stable
        );
        let nfs = mac_share("nfs", "NAS:/export/Astro", || unreachable!()).unwrap().unwrap();
        assert_eq!(nfs.stable_id.as_deref(), Some("nfs://nas/export/Astro"));
        assert!(nfs.file_ids_stable);
        let dav =
            mac_share("webdav", "https://user@nas.local/dav/", || unreachable!()).unwrap().unwrap();
        assert_eq!(dav.stable_id.as_deref(), Some("webdav://nas.local/dav"));
        assert!(!dav.file_ids_stable, "WebDAV folder IDs are made per mount");
        assert!(mac_share("autofs", "map auto_home", || Ok(true)).unwrap().is_none());
        assert_eq!(share_address("smb", "//@/x"), None);
    }

    #[test]
    fn a_failed_smbutil_probe_is_an_error_not_a_no() {
        let failed = mac_share("smbfs", "//nas/Captures", || Err("smbutil exited 1".into()));
        assert_eq!(failed.unwrap_err(), "smbutil exited 1");
    }

    /// One share as macOS 13+ `smbutil statshares -f json` prints it: every
    /// capability a JSON boolean (`SMBClient` 382+ `display_json`).
    fn modern_share(name: &str, file_ids: Option<serde_json::Value>) -> serde_json::Value {
        let mut share = serde_json::json!({
            "share_name": name,
            "SERVER_NAME": "nas.local",
            "USER_ID": 501,
            "SMB_NEGOTIATE": ["SMBV_NEG_SMB3_ENABLED"],
            "SMB_VERSION": "SMB_3.1.1",
            "SMB_SHARE_TYPE": "DISK",
            "SIGNING_SUPPORTED": true,
            "OS_X_SERVER": false,
            "SESSION_RECONNECT_TIME": "0:0",
        });
        if let Some(value) = file_ids {
            share["FILE_IDS_SUPPORTED"] = value;
        }
        share
    }

    /// One share as macOS 12 prints it: a set capability is the string
    /// `"TRUE"`, an unset one is left out (`SMBClient` 286/287).
    fn macos12_share(name: &str, file_ids: bool) -> serde_json::Value {
        let mut share = serde_json::json!({
            "share_name": name,
            "SERVER_NAME": "nas.local",
            "USER_ID": "501",
            "SMB_NEGOTIATE": ["AUTO_NEGOTIATE"],
            "SMB_VERSION": "SMB_3.0.2",
            "SMB_SHARE_TYPE": "DISK",
            "SIGNING_SUPPORTED": "TRUE",
        });
        if file_ids {
            share["FILE_IDS_SUPPORTED"] = "TRUE".into();
        }
        share
    }

    fn listing(shares: &[serde_json::Value]) -> String {
        serde_json::to_string_pretty(shares).unwrap()
    }

    #[test]
    fn smb_servers_qualify_folders_only_when_they_report_file_ids() {
        // Apple's exact layout: NSJSONSerialization pretty-printed, sorted.
        let apple = "[\n  {\n    \"FILE_IDS_SUPPORTED\" : true,\n    \"SERVER_NAME\" : \"nas.local\",\n    \
                     \"SMB_VERSION\" : \"SMB_3.1.1\",\n    \"USER_ID\" : 501,\n    \
                     \"share_name\" : \"Captures\"\n  }\n]";
        assert_eq!(smb_file_ids(apple), Ok(true));
        assert_eq!(smb_file_ids(&apple.replace("true", "false")), Ok(false));
        let yes = listing(&[modern_share("Captures", Some(true.into()))]);
        assert_eq!(smb_file_ids(&yes), Ok(true));
        let no = listing(&[modern_share("Captures", Some(false.into()))]);
        assert_eq!(smb_file_ids(&no), Ok(false));
        assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", true)])), Ok(true));
        assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", false)])), Ok(false));
    }

    #[test]
    fn no_share_name_is_read_as_the_capability() {
        for name in [" Captures", "FILE_IDS_SUPPORTED", " FILE_IDS_SUPPORTED", "TRUE", "\n  x "] {
            for supported in [true, false] {
                let modern = listing(&[modern_share(name, Some(supported.into()))]);
                assert_eq!(smb_file_ids(&modern), Ok(supported), "{name:?}");
                let macos12 = listing(&[macos12_share(name, supported)]);
                assert_eq!(smb_file_ids(&macos12), Ok(supported), "{name:?}");
            }
        }
        let mut server = modern_share("Captures", Some(false.into()));
        server["SERVER_NAME"] = "FILE_IDS_SUPPORTED".into();
        assert_eq!(smb_file_ids(&listing(&[server])), Ok(false));
    }

    #[test]
    fn an_unexpected_listing_is_an_error_not_a_no() {
        let share = modern_share("Captures", Some(false.into()));
        let mut nameless = share.clone();
        nameless.as_object_mut().unwrap().remove("share_name");
        let bare = serde_json::json!([{ "share_name": "Captures" }]);
        let mut mixed = macos12_share("Captures", true);
        mixed["OS_X_SERVER"] = false.into();
        let text_table = format!(
            "\n{0}\n{1:30}{2:30}VALUE\n{0}\nCaptures\n{3:30}{4:30}FALSE\n\n{5}\n",
            "=".repeat(98),
            "SHARE",
            "ATTRIBUTE TYPE",
            "",
            "FILE_IDS_SUPPORTED",
            "-".repeat(98)
        );
        let full = listing(std::slice::from_ref(&share));
        let errors = [
            String::new(),
            "[\n\n]".into(),
            listing(&[share.clone(), share.clone()]),
            listing(&[modern_share("Captures", None)]),
            listing(&[nameless]),
            bare.to_string(),
            listing(&[mixed]),
            listing(&[modern_share("Captures", Some("TRUE".into()))]),
            listing(&[modern_share("Captures", Some(serde_json::Value::Null))]),
            listing(&[modern_share("Captures", Some(1.into()))]),
            text_table,
            full[..full.len() - 1].to_owned(),
            format!("{full}\nCaptures"),
            share.to_string(),
        ];
        for (index, listing) in errors.iter().enumerate() {
            assert!(smb_file_ids(listing).is_err(), "fixture {index}: {listing}");
        }
        let mut padded = macos12_share("Captures", false);
        padded["FILE_IDS_SUPPORTED"] = " TRUE ".into();
        assert!(smb_file_ids(&listing(&[padded])).is_err(), "Apple never pads the value");
    }

    #[test]
    fn a_missing_key_is_a_no_only_in_a_complete_macos12_listing() {
        let incomplete_modern =
            r#"[{"share_name":"Captures","SMB_VERSION":"SMB_3.1.1","USER_ID":501}]"#;
        let without_user = r#"[{"share_name":"Captures","SMB_VERSION":"SMB_3.1.1"}]"#;
        let mut mixed = macos12_share("Captures", false);
        mixed["OS_X_SERVER"] = false.into();
        let mut user_number = macos12_share("Captures", false);
        user_number["USER_ID"] = 501.into();
        let mut no_user = macos12_share("Captures", false);
        no_user.as_object_mut().unwrap().remove("USER_ID");
        let mut legacy_true_no_user = macos12_share("Captures", true);
        legacy_true_no_user.as_object_mut().unwrap().remove("USER_ID");
        for (name, text) in [
            ("modern without the key", listing(&[modern_share("Captures", None)])),
            ("partial modern", incomplete_modern.to_owned()),
            ("no USER_ID", without_user.to_owned()),
            ("mixed", listing(&[mixed])),
            ("numeric USER_ID, no booleans", listing(&[user_number])),
            ("legacy object without USER_ID", listing(&[no_user])),
            ("legacy TRUE without USER_ID", listing(&[legacy_true_no_user])),
        ] {
            assert!(smb_file_ids(&text).is_err(), "{name}: {text}");
        }
        assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", false)])), Ok(false));
        assert_eq!(smb_file_ids(&listing(&[macos12_share("Captures", true)])), Ok(true));
        for supported in [true, false] {
            let modern = listing(&[modern_share("Captures", Some(supported.into()))]);
            assert_eq!(smb_file_ids(&modern), Ok(supported));
        }
    }

    #[test]
    fn the_era_decides_which_file_id_value_is_valid() {
        use serde_json::{json, Value};
        // (value form, macOS 12 result, macOS 13+ result); None is absent.
        let forms = [
            ("bool true", Some(json!(true)), Err(()), Ok(true)),
            ("bool false", Some(json!(false)), Err(()), Ok(false)),
            ("\"TRUE\"", Some(json!("TRUE")), Ok(true), Err(())),
            ("other string", Some(json!("FALSE")), Err(()), Err(())),
            ("absent", None, Ok(false), Err(())),
            ("null", Some(Value::Null), Err(()), Err(())),
            ("number", Some(json!(1)), Err(()), Err(())),
            ("padded string", Some(json!(" TRUE ")), Err(()), Err(())),
        ];
        for (form, value, monterey, modern) in forms {
            for (era, user_id, want) in
                [("macOS 12", json!("501"), monterey), ("macOS 13+", json!(501), modern)]
            {
                let mut share = json!({
                    "share_name": "Captures",
                    "SMB_VERSION": "SMB_3.1.1",
                    "USER_ID": user_id,
                });
                if let Some(value) = value.clone() {
                    share["FILE_IDS_SUPPORTED"] = value;
                }
                let got = smb_file_ids(&listing(&[share])).map_err(|_| ());
                assert_eq!(got, want, "{era} with {form}");
            }
        }
        // No era at all, or a USER_ID of another type, is never a yes or a no.
        for user_id in [None, Some(json!(null)), Some(json!(true)), Some(json!([501]))] {
            for value in [None, Some(json!(true)), Some(json!(false)), Some(json!("TRUE"))] {
                let mut share = json!({"share_name": "Captures", "SMB_VERSION": "SMB_3.1.1"});
                if let Some(user_id) = user_id.clone() {
                    share["USER_ID"] = user_id;
                }
                if let Some(value) = value {
                    share["FILE_IDS_SUPPORTED"] = value;
                }
                assert!(smb_file_ids(&listing(&[share.clone()])).is_err(), "{share}");
            }
        }
    }

    #[test]
    fn a_boolean_never_skips_the_era_check() {
        // r4: a string USER_ID beside a boolean mixes both formats, and a
        // boolean with no USER_ID has no era.
        let mut mixed = macos12_share("Captures", false);
        mixed["FILE_IDS_SUPPORTED"] = true.into();
        assert!(smb_file_ids(&listing(&[mixed])).is_err());
        let partial =
            r#"[{"share_name":"Captures","SMB_VERSION":"SMB_3.1.1","FILE_IDS_SUPPORTED":false}]"#;
        assert!(smb_file_ids(partial).is_err());
    }

    /// What a scan recorded for `source`, as `probe_volume` records it.
    fn scanned(source: &str, ids: bool) -> VolumeIdentity {
        mac_share("smbfs", source, || Ok(ids)).unwrap().unwrap()
    }

    #[test]
    fn a_held_smb_file_carries_the_recorded_file_id_answer_for_its_own_share() {
        for ids in [true, false] {
            let recorded = scanned("//astro@NAS.local/Captures", ids);
            // The held fd's f_mntfromname, remounted as another user.
            let held = held_mac_share("smbfs", "//guest;WORK@nas.local/CAPTURES/", Some(&recorded))
                .unwrap();
            assert_eq!(held, recorded, "apply reads what the scan recorded");
        }
        // No record: nothing is asked, so no stable file IDs.
        let unrecorded = held_mac_share("smbfs", "//nas.local/Captures", None).unwrap();
        assert!(!unrecorded.file_ids_stable);
    }

    #[test]
    fn a_held_smb_file_on_another_share_is_refused() {
        let recorded = scanned("//astro@nas.local/Captures", true);
        for other in ["//astro@nas.local/Darks", "//astro@other.local/Captures"] {
            let refused = held_mac_share("smbfs", other, Some(&recorded)).unwrap_err();
            assert!(
                refused.contains("not the recorded share smb://nas.local/captures"),
                "{refused}"
            );
        }
        // A recorded NFS volume never lends its answer to an SMB mount.
        let nfs = mac_share("nfs", "nas.local:/Captures", || unreachable!()).unwrap().unwrap();
        assert!(held_mac_share("smbfs", "//nas.local/Captures", Some(&nfs)).is_err());
    }

    #[test]
    fn a_held_file_on_a_non_smb_share_answers_as_a_scan_does() {
        let unrelated = scanned("//nas.local/Captures", true);
        for (fstype, source) in [
            ("nfs", "NAS:/export/Astro"),
            ("afpfs", "//nas.local/Astro"),
            ("webdav", "https://nas.local/dav/"),
        ] {
            let scan = mac_share(fstype, source, || unreachable!()).unwrap().unwrap();
            for recorded in [None, Some(&unrelated), Some(&scan)] {
                assert_eq!(held_mac_share(fstype, source, recorded).unwrap(), scan, "{fstype}");
            }
        }
        assert!(held_mac_share("autofs", "map auto_home", None).is_err());
    }

    #[test]
    fn macos_disk_info_classifies_removable_and_internal_disks() {
        let plist = "<plist><dict><key>Internal</key><true/><key>RemovableMedia</key><false/>\
                     <key>VolumeUUID</key><string>ABC</string><key>Nested</key><dict>\
                     <key>Internal</key><false/></dict></dict></plist>";
        let info = plist_values(plist);
        assert_eq!(info.get("Internal").map(String::as_str), Some("true"));
        assert_eq!(info.get("VolumeUUID").map(String::as_str), Some("ABC"));
        assert_eq!(mac_disk_kind(&info), VolumeKind::Local);
        let external = plist_values(&plist.replacen("<true/>", "<false/>", 1));
        assert_eq!(mac_disk_kind(&external), VolumeKind::Removable);
        let card = plist_values(
            &plist.replace("<key>RemovableMedia</key><false/>", "<key>RemovableMedia</key><true/>"),
        );
        assert_eq!(mac_disk_kind(&card), VolumeKind::Removable);
        let image = plist_values(&plist.replacen("<true/>", "<false/>", 1).replace(
            "<key>VolumeUUID</key>",
            "<key>BusProtocol</key><string>Disk Image</string>\
             <key>Ejectable</key><true/><key>VolumeUUID</key>",
        ));
        assert_eq!(image.get("BusProtocol").map(String::as_str), Some("Disk Image"));
        assert_eq!(mac_disk_kind(&image), VolumeKind::Local, "a mounted disk image");
        assert_eq!(MNT_LOCAL, 0x1000);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bounded_query_returns_its_output_or_is_killed_at_its_deadline() {
        use std::process::Command;
        use std::time::{Duration, Instant};

        let mut echo = Command::new("/bin/echo");
        echo.arg("mounted");
        assert_eq!(run_bounded(echo, Duration::from_secs(5)).unwrap(), b"mounted\n");
        assert!(run_bounded(Command::new("/usr/bin/false"), Duration::from_secs(5)).is_err());

        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("30");
        let started = Instant::now();
        let refused = run_bounded(sleep, Duration::from_millis(200)).unwrap_err();
        assert!(refused.starts_with("did not answer"), "{refused}");
        assert!(started.elapsed() < Duration::from_secs(5));

        // Output closed, process still running: the rest of the deadline
        // bounds the exit wait.
        let mut lingering = Command::new("/bin/sh");
        lingering.args(["-c", "exec >&-; exec sleep 30"]);
        let started = Instant::now();
        let refused = run_bounded(lingering, Duration::from_millis(300)).unwrap_err();
        assert!(refused.starts_with("did not answer"), "{refused}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn linux_mountinfo_names_network_shares_and_removable_disks() {
        let nfs = "36 25 0:52 / /mnt/nas rw,relatime shared:1 - nfs4 nas:/export/astro rw,vers=4.2";
        let entry = mount_entry(nfs, "0:52").unwrap();
        assert!(mount_entry(nfs, "0:53").is_none());
        let share = linux_share(&entry).unwrap();
        assert_eq!(share.stable_id.as_deref(), Some("nfs://nas/export/astro"));
        assert!(share.file_ids_stable);
        let cifs = "40 25 0:60 / /mnt/smb rw - cifs //NAS/Astro rw,vers=3.1.1,serverino,mapposix";
        let share = linux_share(&mount_entry(cifs, "0:60").unwrap()).unwrap();
        assert_eq!(share.stable_id.as_deref(), Some("smb://nas/astro"));
        assert!(share.file_ids_stable);
        let client_ids = cifs.replace("serverino", "noserverino");
        assert!(!linux_share(&mount_entry(&client_ids, "0:60").unwrap()).unwrap().file_ids_stable);
        let ext4 = "29 1 8:1 / / rw,relatime - ext4 /dev/sda1 rw,errors=remount-ro";
        assert!(linux_share(&mount_entry(ext4, "8:1").unwrap()).is_none());

        let usb = "/sys/devices/pci0000:00/0000:00:14.0/usb2/2-1/2-1:1.0/host0/block/sdb/sdb1";
        assert_eq!(sysfs_kind(usb, Some("0\n")), VolumeKind::Removable);
        assert_eq!(
            sysfs_kind("/sys/devices/virtual/block/mmcblk0/mmcblk0p1", Some("1\n")),
            VolumeKind::Removable
        );
        assert_eq!(
            sysfs_kind("/sys/devices/pci0000:00/nvme/nvme0n1/nvme0n1p2", Some("0\n")),
            VolumeKind::Local
        );
        assert_eq!(sysfs_kind("/sys/devices/pci0000:00/nvme0n1", None), VolumeKind::Local);
    }

    #[test]
    fn windows_drive_types_name_removable_and_mapped_network_drives() {
        assert_eq!(windows_kind(3), Some(VolumeKind::Local));
        assert_eq!(windows_kind(6), Some(VolumeKind::Local), "RAM disk");
        assert_eq!(windows_kind(2), Some(VolumeKind::Removable));
        assert_eq!(windows_kind(5), Some(VolumeKind::Removable));
        assert_eq!(windows_kind(4), Some(VolumeKind::Network));
        assert_eq!(windows_kind(0), None, "DRIVE_UNKNOWN");
        assert_eq!(windows_kind(1), None, "DRIVE_NO_ROOT_DIR");
    }

    /// astro-plan-f2di3: the Win32 probe qualifies a folder on a host drive,
    /// in its plain and its `\\?\` spelling alike, and refuses the same folder
    /// reached through a share however that is spelled, as the CIM query did.
    #[cfg(windows)]
    #[test]
    fn the_windows_probe_qualifies_a_drive_folder_and_refuses_its_share() {
        let dir = tempfile::tempdir().unwrap();
        let meta = fs::symlink_metadata(dir.path()).unwrap();
        let probed = probe_volume(dir.path(), &meta).unwrap();
        assert_eq!(probed.volume.filesystem, "ntfs", "{probed:?}");
        assert!(probed.volume.file_ids_stable);
        assert_eq!(probed.kind, VolumeKind::Local);
        assert_eq!(
            probed.volume.stable_id,
            RealVolumes.handle_volume(dir.path(), &meta).map(|handle| handle.id)
        );
        let verbatim = fs::canonicalize(dir.path()).unwrap();
        assert_eq!(probe_volume(&verbatim, &meta).unwrap().volume, probed.volume);

        let text = dir.path().to_str().unwrap();
        let (drive, rest) = (&text[..1], &text[2..]);
        for share in
            [format!(r"\\localhost\{drive}${rest}"), format!(r"\\?\UNC\localhost\{drive}${rest}")]
        {
            let refused = probe_volume(Path::new(&share), &meta).unwrap_err();
            assert_eq!(refused.code().as_str(), "identity_conflict", "{share}: {refused}");
        }
    }

    /// A drive letter mapped for one test, unmapped on drop.
    #[cfg(windows)]
    struct MappedDrive {
        name: String,
        unmap: fn(&str),
    }

    #[cfg(windows)]
    impl Drop for MappedDrive {
        fn drop(&mut self) {
            (self.unmap)(&self.name);
        }
    }

    /// Map the first free letter of `letters` with `map`; `None` where the
    /// runner maps none. Each test gets its own letters, as nextest runs them
    /// at once and a mapping is shared by the logon session.
    #[cfg(windows)]
    fn map_drive(
        letters: &str,
        map: impl Fn(&str) -> bool,
        unmap: fn(&str),
    ) -> Option<MappedDrive> {
        letters
            .chars()
            .map(|letter| format!("{letter}:"))
            .find(|name| {
                fs_volume_windows::drive_type(Path::new(&format!(r"{name}\")))
                    .is_ok_and(|kind| kind == 1)
                    && map(name)
            })
            .map(|name| MappedDrive { name, unmap })
    }

    /// A drive test the runner cannot set up skips off CI; on CI it fails, so
    /// a green run proves it ran.
    #[cfg(windows)]
    fn skip_off_ci(why: &str) {
        assert!(std::env::var_os("CI").is_none(), "Windows CI must run this test, but {why}");
        eprintln!("skipped: {why}");
    }

    #[cfg(windows)]
    fn quietly(program: &str, args: &[&str]) -> bool {
        std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// astro-plan-f2di3: a SUBST drive names a folder of another volume, not
    /// a volume, so its root and the folders below it are refused, as the
    /// `Win32_Volume` query found no volume for them. Below the root
    /// `GetVolumePathNameW` already fails (`ERROR_DIRECTORY_NOT_SUBDIRECTORY`
    /// on windows-latest); otherwise the `\\?\Volume{GUID}\` rule refuses it.
    #[cfg(windows)]
    #[test]
    fn the_windows_probe_refuses_a_subst_drive() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Captures")).unwrap();
        let target = dir.path().to_str().unwrap();
        let Some(drive) = map_drive(
            "PQRS",
            |name| quietly("subst", &[name, target]),
            |name| {
                let _ = quietly("subst", &[name, "/D"]);
            },
        ) else {
            skip_off_ci("the runner could not create a SUBST drive");
            return;
        };
        let meta = fs::symlink_metadata(dir.path()).unwrap();
        for root in [format!(r"{}\", drive.name), format!(r"{}\Captures", drive.name)] {
            let refused = probe_volume(Path::new(&root), &meta).unwrap_err();
            assert_eq!(refused.code().as_str(), "identity_conflict", "{root}: {refused}");
        }
        assert!(probe_volume(&dir.path().join("Captures"), &meta).is_ok(), "its target qualifies");
    }

    /// astro-plan-f2di3: a mapped network drive qualifies as a Network volume
    /// with the serial its server reports, which the entry's handle reports
    /// too, as the `Win32_LogicalDisk` fallback of the CIM query did.
    #[cfg(windows)]
    #[test]
    fn the_windows_probe_qualifies_a_mapped_drive_as_a_network_volume() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().to_str().unwrap();
        let share = format!(r"\\localhost\{}$", &text[..1]);
        let Some(drive) = map_drive(
            "WXYZ",
            |name| quietly("net", &["use", name, &share]),
            |name| {
                let _ = quietly("net", &["use", name, "/delete", "/y"]);
            },
        ) else {
            skip_off_ci(&format!("the runner could not map {share}"));
            return;
        };
        let root = PathBuf::from(format!("{}{}", drive.name, &text[2..]));
        let meta = fs::symlink_metadata(&root).unwrap();
        let probed = probe_volume(&root, &meta).unwrap();
        assert_eq!(probed.kind, VolumeKind::Network, "{probed:?}");
        assert_eq!(
            probed.volume.stable_id,
            RealVolumes.handle_volume(&root, &meta).map(|handle| handle.id),
            "{probed:?}"
        );
    }

    #[test]
    fn a_file_growing_while_its_id_is_read_is_observed_again_not_unreadable() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("light_002.fits");
        fs::write(&path, [0_u8; 2880]).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        assert!(unchanged_length(&meta, meta.len()).is_ok());
        let folder_meta = fs::symlink_metadata(folder.path()).unwrap();
        assert!(unchanged_length(&folder_meta, folder_meta.len() + 1).is_ok(), "folders differ");

        let kind = |error: &std::io::Error| file_id_error(&path, error).code().as_str();
        let grew = unchanged_length(&meta, meta.len() + 2880).unwrap_err();
        assert_eq!(kind(&grew), "identity_conflict", "a file still being written settles again");
        let elsewhere = std::io::Error::other("entry is not on the qualified volume");
        assert_eq!(kind(&elsewhere), "source_unavailable");
        let link =
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "entry is a reparse point");
        assert_eq!(kind(&link), "invalid_input");
    }

    fn observation(stable_id: &str, kind: VolumeKind) -> RootObservation {
        let meta = fs::symlink_metadata(std::env::temp_dir()).unwrap();
        RootObservation {
            identity: FileIdentity {
                volume: VolumeIdentity {
                    filesystem: "smbfs".into(),
                    stable_id: Some(stable_id.into()),
                    file_ids_stable: true,
                    case: PathSensitivity::Unknown,
                    normalization: PathSensitivity::Unknown,
                },
                file_id: Some("7".into()),
            },
            stamp: stamp(&meta),
            kind,
        }
    }

    #[test]
    fn an_unmounted_share_reads_offline_and_another_share_conflicts() {
        let registered = observation("smb://nas/astro", VolumeKind::Network);
        let location = Location {
            id: uuid::Uuid::new_v4(),
            name: "NAS".into(),
            path: NativePath::from_path(Path::new("/mnt/nas")),
            role: crate::LocationRole::Captures,
            identity: registered.identity.clone(),
            decision_revision: 1,
            availability: crate::Availability::Available,
            free_bytes: None,
            used_bytes: None,
            low_space: None,
            last_observed_at: None,
            lifecycle: crate::LocationLifecycle::Active,
            volume_kind: VolumeKind::Network,
        };
        let root = Path::new("/mnt/nas");
        assert!(compare(&location, &registered, root).is_ok());
        let kind = |error: LibraryError| error.code().as_str();

        // The mount point folder left on the local disk: the share is unmounted.
        let mut left_behind = observation("LOCAL-UUID", VolumeKind::Local);
        left_behind.identity.volume.filesystem = "apfs".into();
        assert_eq!(kind(compare(&location, &left_behind, root).unwrap_err()), "source_unavailable");
        // Another share mounted there, or another folder on the share, is a conflict.
        let other = observation("smb://nas/other", VolumeKind::Network);
        assert_eq!(kind(compare(&location, &other, root).unwrap_err()), "identity_conflict");
        let mut replaced = observation("smb://nas/astro", VolumeKind::Network);
        replaced.identity.file_id = Some("8".into());
        assert_eq!(kind(compare(&location, &replaced, root).unwrap_err()), "identity_conflict");
        // A local location never reads a changed volume as merely offline.
        let local = Location { volume_kind: VolumeKind::Removable, ..location };
        assert_eq!(kind(compare(&local, &left_behind, root).unwrap_err()), "identity_conflict");
        assert!(!share_unmounted(VolumeKind::Local, VolumeKind::Local));
    }

    #[test]
    fn share_addresses_are_refused_before_the_filesystem_is_touched() {
        for address in ["smb://nas/astro", "//nas/astro", "afp://nas/astro"] {
            let refused = observe(Path::new(address), &RealVolumes).err().unwrap();
            assert_eq!(refused.code().as_str(), "invalid_input", "{address}");
            assert!(refused.to_string().contains("mounts no share"), "{address}: {refused}");
        }
    }

    /// What a fake volume's handles report and what its probe answers.
    struct Mounted {
        handle: Option<&'static str>,
        mount: &'static str,
        answer: &'static str,
        kind: VolumeKind,
        probes: usize,
    }

    impl Mounted {
        fn new(handle: Option<&'static str>, answer: &'static str) -> Self {
            Self { handle, mount: "m1", answer, kind: VolumeKind::Local, probes: 0 }
        }
    }

    struct FakeVolumes(std::sync::Arc<Mutex<Mounted>>);

    impl VolumeProbe for FakeVolumes {
        fn probe(&self, _path: &Path, _meta: &Metadata) -> Result<Probed, LibraryError> {
            let mut mounted = self.0.lock().unwrap();
            mounted.probes += 1;
            Ok(Probed {
                volume: VolumeIdentity {
                    filesystem: "apfs".into(),
                    stable_id: Some(mounted.answer.into()),
                    file_ids_stable: true,
                    case: PathSensitivity::Unknown,
                    normalization: PathSensitivity::Unknown,
                },
                kind: mounted.kind,
            })
        }

        fn handle_volume(&self, _path: &Path, _meta: &Metadata) -> Option<HandleVolume> {
            let mounted = self.0.lock().unwrap();
            let mount = mounted.mount.to_owned();
            mounted.handle.map(|id| HandleVolume { id: id.to_owned(), mount })
        }
    }

    #[test]
    fn a_root_probe_is_reused_below_it_only_while_its_handles_report_the_probed_id() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("captures");
        let elsewhere = folder.path().join("elsewhere");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&elsewhere).unwrap();
        let frame = root.join("light_001.fits");
        fs::write(&frame, [0_u8; 2880]).unwrap();
        let meta = |path: &Path| fs::symlink_metadata(path).unwrap();
        let state = std::sync::Arc::new(Mutex::new(Mounted::new(Some("A"), "A")));
        let cache = VolumeCache::over(FakeVolumes(std::sync::Arc::clone(&state)));
        let set = |handle, answer| {
            let mut mounted = state.lock().unwrap();
            (mounted.handle, mounted.answer) = (handle, answer);
        };
        let probes = || state.lock().unwrap().probes;
        let volume = |path: &Path| volume_of(path, &meta(path), &cache).unwrap().stable_id;

        for _ in 0..3 {
            assert_eq!(volume(&root).as_deref(), Some("A"));
            assert_eq!(volume(&frame).as_deref(), Some("A"));
        }
        assert_eq!(probes(), 1, "the root and every frame below it share one probe");
        assert_eq!(volume(&elsewhere).as_deref(), Some("A"));
        assert_eq!(probes(), 2, "a folder outside the probed root is probed itself");

        set(Some("B"), "B");
        assert_eq!(volume(&frame).as_deref(), Some("B"), "a swapped volume is probed again");
        assert_eq!(volume(&root).as_deref(), Some("B"));
        assert_eq!(volume(&frame).as_deref(), Some("B"));
        assert_eq!(probes(), 4, "a frame probed alone is not kept; its root is");

        set(Some("C"), "D");
        assert_eq!(volume(&root).as_deref(), Some("D"));
        assert_eq!(volume(&root).as_deref(), Some("D"));
        assert_eq!(probes(), 6, "a probe answering another id than the handle is not kept");

        set(None, "A");
        assert_eq!(volume(&root).as_deref(), Some("A"));
        assert_eq!(volume(&root).as_deref(), Some("A"));
        assert_eq!(probes(), 8, "without a native volume id every lookup probes");
    }

    /// A filesystem UUID names a filesystem, not a disk: a clone mounted in
    /// place of the cached disk reports the same UUID on another mount
    /// instance, and is probed afresh rather than answered from the cache.
    #[test]
    fn an_equal_uuid_on_another_mount_instance_is_probed_afresh() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let meta = fs::symlink_metadata(root).unwrap();
        let state = std::sync::Arc::new(Mutex::new(Mounted::new(Some("A"), "A")));
        let cache = VolumeCache::over(FakeVolumes(std::sync::Arc::clone(&state)));
        let kind = || cache.probe(root, &meta).unwrap().kind;

        assert_eq!(kind(), VolumeKind::Local);
        assert_eq!(kind(), VolumeKind::Local);
        assert_eq!(state.lock().unwrap().probes, 1);
        {
            let mut mounted = state.lock().unwrap();
            (mounted.mount, mounted.kind) = ("m2", VolumeKind::Removable);
        }
        assert_eq!(kind(), VolumeKind::Removable, "the clone's own kind, not the cached one");
        assert_eq!(state.lock().unwrap().probes, 2);
        assert_eq!(kind(), VolumeKind::Removable);
        assert_eq!(state.lock().unwrap().probes, 2, "the clone's probe is kept for its mount");
    }

    /// A Linux volume as its native reads see it (the mount `statx` reports,
    /// the UUID) and what its probe answers, with the real handle and key
    /// rules (`linux_handle`, `linux_key`) between them.
    #[cfg(target_os = "linux")]
    struct LinuxMount {
        seen: Option<MountSeen>,
        uuid: Option<&'static str>,
        filesystem: &'static str,
        kind: VolumeKind,
        /// `false`: some sysfs input could not be read (`linux_block_kind`).
        complete: bool,
        /// A change the probe observes after the key was read.
        during_probe: Option<fn(&mut Self)>,
        probes: usize,
    }

    #[cfg(target_os = "linux")]
    impl LinuxMount {
        fn on(seen: MountSeen, filesystem: &'static str) -> Self {
            Self {
                seen: Some(seen),
                uuid: Some("same-uuid"),
                filesystem,
                kind: VolumeKind::Local,
                complete: true,
                during_probe: None,
                probes: 0,
            }
        }
    }

    #[cfg(target_os = "linux")]
    struct FakeLinux(std::sync::Arc<Mutex<LinuxMount>>);

    #[cfg(target_os = "linux")]
    impl VolumeProbe for FakeLinux {
        fn probe(&self, path: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
            self.probe_keyed(path, meta).map(|(probed, _)| probed)
        }

        fn handle_volume(&self, _path: &Path, _meta: &Metadata) -> Option<HandleVolume> {
            let mounted = self.0.lock().unwrap();
            linux_handle(mounted.seen?, mounted.uuid?.to_owned())
        }

        fn probe_keyed(
            &self,
            _path: &Path,
            _meta: &Metadata,
        ) -> Result<(Probed, Option<CacheKey>), LibraryError> {
            let mut mounted = self.0.lock().unwrap();
            let seen = mounted.seen;
            if let Some(change) = mounted.during_probe.take() {
                change(&mut mounted);
            }
            mounted.probes += 1;
            let probed = Probed {
                volume: VolumeIdentity {
                    filesystem: mounted.filesystem.into(),
                    stable_id: mounted.uuid.map(Into::into),
                    file_ids_stable: true,
                    case: PathSensitivity::Sensitive,
                    normalization: PathSensitivity::Sensitive,
                },
                kind: mounted.kind,
            };
            let key = linux_key(seen, &probed, mounted.complete).map(CacheKey::new);
            drop(mounted);
            Ok((probed, key))
        }
    }

    /// Review 3 of astro-plan-ocyuc.8: an ext4 mount is unmounted and an
    /// XFS filesystem with the same UUID on the same device is mounted at
    /// the same path, and the kernel hands it the same reusable mount id
    /// (30 to 30). Review 4: a reader that read the old mount's reusable id
    /// could still meet the new mount's entry. So only a never-reused mount
    /// id is cached; a reusable one is probed afresh on every lookup and
    /// never enters the cache.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_reused_mount_id_never_answers_from_the_old_mount() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let meta = fs::symlink_metadata(root).unwrap();
        let run = |old: MountSeen, new: MountSeen| {
            let state = std::sync::Arc::new(Mutex::new(LinuxMount::on(old, "ext4")));
            let cache = VolumeCache::over(FakeLinux(std::sync::Arc::clone(&state)));
            let filesystem = || cache.probe(root, &meta).unwrap().volume.filesystem;
            assert_eq!(filesystem(), "ext4");
            assert_eq!(filesystem(), "ext4");
            let warm = state.lock().unwrap().probes;
            {
                let mut mounted = state.lock().unwrap();
                (mounted.seen, mounted.filesystem) = (Some(new), "xfs");
            }
            let now = filesystem();
            let kept = cache.roots.lock().unwrap().len();
            (warm, now, kept)
        };
        let reusable = |id| MountSeen { id, unique: false };
        let unique = |id| MountSeen { id, unique: true };

        let (warm, now, kept) = run(reusable(30), reusable(30));
        assert_eq!((warm, now.as_str(), kept), (2, "xfs", 0), "30 to 30: no hit, nothing kept");
        let (warm, now, kept) = run(reusable(30), reusable(47));
        assert_eq!((warm, now.as_str(), kept), (2, "xfs", 0), "a changed reusable id");
        let (warm, now, kept) = run(unique((1 << 32) + 30), unique((1 << 32) + 31));
        assert_eq!((warm, now.as_str(), kept), (1, "xfs", 2), "a unique id names the new mount");
    }

    /// Review 3 of astro-plan-ocyuc.8: sysfs cannot be read during one miss,
    /// so that probe reports a removable disk as local. Its answer is not
    /// kept, and the next lookup probes the disk afresh as removable.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_probe_that_could_not_read_sysfs_is_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let meta = fs::symlink_metadata(root).unwrap();
        let mut mounted = LinuxMount::on(MountSeen { id: 1 << 40, unique: true }, "ext4");
        mounted.kind = VolumeKind::Removable;
        mounted.during_probe =
            Some(|mounted| (mounted.kind, mounted.complete) = (VolumeKind::Local, false));
        let state = std::sync::Arc::new(Mutex::new(mounted));
        let cache = VolumeCache::over(FakeLinux(std::sync::Arc::clone(&state)));
        let kind = || cache.probe(root, &meta).unwrap().kind;

        assert_eq!(kind(), VolumeKind::Local, "the fresh probe's own fallback");
        {
            let mut mounted = state.lock().unwrap();
            (mounted.kind, mounted.complete) = (VolumeKind::Removable, true);
        }
        assert_eq!(kind(), VolumeKind::Removable, "probed afresh, not answered from the cache");
        assert_eq!(kind(), VolumeKind::Removable);
        assert_eq!(state.lock().unwrap().probes, 2, "the complete probe is kept");
    }

    /// Review 4 of astro-plan-ocyuc.8: a USB disk whose `removable` flags
    /// cannot be read is still removable, so Import lists it, and its probe
    /// is not kept.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_usb_disk_with_no_readable_removable_flag_is_removable_and_not_kept() {
        use std::os::unix::fs::symlink;
        let sys = tempfile::tempdir().unwrap();
        let disk = |path: &str, wanted: &str| {
            let node = sys.path().join(path);
            fs::create_dir_all(&node).unwrap();
            fs::create_dir_all(sys.path().join("dev/block")).unwrap();
            symlink(&node, sys.path().join("dev/block").join(wanted)).unwrap();
            node
        };
        let usb = disk("devices/pci0000:00/usb2/2-1/2-1:1.0/host0/block/sda/sda1", "8:1");
        let nvme = disk("devices/pci0000:00/nvme/nvme0n1/nvme0n1p2", "259:2");
        let kind = |wanted| linux_block_kind(sys.path(), wanted);

        assert_eq!(kind("8:1"), (VolumeKind::Removable, false), "USB, neither flag readable");
        assert_eq!(kind("259:2"), (VolumeKind::Local, false), "not USB, neither flag readable");
        assert_eq!(kind("8:9"), (VolumeKind::Local, false), "no sysfs node");
        fs::write(usb.parent().unwrap().join("removable"), "0\n").unwrap();
        assert_eq!(kind("8:1"), (VolumeKind::Removable, true), "the partition inherits the flag");
        fs::write(nvme.join("removable"), "1\n").unwrap();
        assert_eq!(kind("259:2"), (VolumeKind::Removable, true));

        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let meta = fs::symlink_metadata(root).unwrap();
        let mut mounted = LinuxMount::on(MountSeen { id: 1 << 40, unique: true }, "exfat");
        (mounted.kind, mounted.complete) = (VolumeKind::Removable, false);
        let state = std::sync::Arc::new(Mutex::new(mounted));
        let cache = VolumeCache::over(FakeLinux(std::sync::Arc::clone(&state)));
        assert_eq!(cache.probe(root, &meta).unwrap().kind, VolumeKind::Removable);
        assert_eq!(cache.probe(root, &meta).unwrap().kind, VolumeKind::Removable);
        assert_eq!(state.lock().unwrap().probes, 2, "probed afresh each time");
        assert!(cache.roots.lock().unwrap().is_empty(), "nothing kept");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_key_needs_a_complete_probe_with_a_uuid_on_a_mount_that_cannot_be_reused() {
        let unique = MountSeen::from_statx(STATX_MNT_ID_UNIQUE | 0x7ff, 9);
        assert_eq!(unique, Some(MountSeen { id: 9, unique: true }));
        let reusable = MountSeen::from_statx(rustix::fs::StatxFlags::MNT_ID.bits() | 0x7ff, 30);
        assert_eq!(reusable, Some(MountSeen { id: 30, unique: false }));
        assert_eq!(MountSeen::from_statx(0x7ff, 30), None, "a kernel before 5.8");

        let probed = |uuid: Option<&str>| Probed {
            volume: VolumeIdentity {
                filesystem: "ext4".into(),
                stable_id: uuid.map(Into::into),
                file_ids_stable: true,
                case: PathSensitivity::Sensitive,
                normalization: PathSensitivity::Sensitive,
            },
            kind: VolumeKind::Local,
        };
        let with_uuid = probed(Some("u"));
        let handle = linux_key(unique, &with_uuid, true).unwrap();
        assert_eq!((handle.id.as_str(), handle.mount.as_str()), ("u", "mount unique 9"));
        assert!(linux_key(reusable, &with_uuid, true).is_none(), "a reusable id");
        assert!(linux_handle(reusable.unwrap(), "u".into()).is_none(), "no lookup handle either");
        assert!(linux_key(unique, &with_uuid, false).is_none(), "incomplete");
        assert!(linux_key(unique, &probed(None), true).is_none(), "no UUID");
        assert!(linux_key(None, &with_uuid, true).is_none(), "no mount read");
    }

    /// The mount read is bound to the caller's entry: another entry's
    /// metadata (here `/proc/self`, on another device) reads no mount, so
    /// a path that moved to another device since is probed afresh. A kernel
    /// with no mount id reads none for either.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_mount_read_refuses_the_metadata_of_another_entry() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let own = fs::symlink_metadata(root).unwrap();
        let other = fs::symlink_metadata("/proc/self").unwrap();
        let _ = linux_mount_seen(rustix::fs::CWD, root, &own);
        assert_eq!(linux_mount_seen(rustix::fs::CWD, root, &other), None);
        assert_eq!(RealVolumes.handle_volume(root, &other), None);
    }

    /// The live key names the mount the lookup reads afterwards, and exists
    /// only on a never-reused mount id. A kernel with no such id, or a volume
    /// with no UUID, gets neither a key nor a lookup handle.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_live_linux_key_matches_the_lookup_on_a_mount_that_cannot_be_reused() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let meta = fs::symlink_metadata(root).unwrap();
        let handle = RealVolumes.handle_volume(root, &meta);
        if let Some(handle) = &handle {
            assert!(handle.mount.starts_with("mount unique "), "{handle:?}");
        }
        if let Ok((_, Some(key))) = RealVolumes.probe_keyed(root, &meta) {
            assert_eq!(handle.as_ref(), Some(&key.handle));
        }
    }

    /// This host's temp folder, whatever volume it is on: a local UUID, a
    /// volume with none (tmpfs), a network share (whose share address the
    /// native read never reports; `linux_mountinfo_names_network_shares…`
    /// covers share ids) or a volume the probe refuses. A local volume gets a
    /// handle naming its UUID only on a never-reused mount id; without one
    /// (no `statx`, or a reusable id) it gets none and the cache probes it
    /// afresh, keeping nothing.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_linux_handle_agrees_with_the_probe_on_the_temp_folder() {
        handle_agrees_with_probe(None);
    }

    /// macOS: the `getattrlist` volume UUID is the `diskutil` `VolumeUUID` the
    /// probe records, so the handle names the probed id and the cache reuses
    /// one probe for the folder and an entry below it (astro-plan-ocyuc.8).
    /// A local volume whose two reads differ gets no key and is probed afresh,
    /// which this test reports instead of hiding. Needs a Mac: not run on CI
    /// Linux.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_macos_handle_agrees_with_the_probe_on_the_temp_folder() {
        let folder = tempfile::tempdir().unwrap();
        let frame = folder.path().join("light_001.fits");
        fs::write(&frame, [0_u8; 2880]).unwrap();
        let meta = fs::symlink_metadata(folder.path()).unwrap();
        let probed = RealVolumes.probe(folder.path(), &meta).expect("the temp volume qualifies");
        let handle = RealVolumes.handle_volume(folder.path(), &meta);
        if probed.kind == VolumeKind::Network {
            assert_eq!(handle, None, "a share has no native id: {probed:?}");
            return;
        }
        let handle = handle.expect("a local volume reports a UUID");
        assert_eq!(Some(handle.id), probed.volume.stable_id, "{probed:?}");
        let cache = VolumeCache::over(RealVolumes);
        let frame_meta = fs::symlink_metadata(&frame).unwrap();
        cache.probe(folder.path(), &meta).unwrap();
        cache.probe(&frame, &frame_meta).unwrap();
        assert_eq!(cache.roots.lock().unwrap().len(), 1, "one probe serves the folder and a frame");
    }

    /// The real probe of this host's temp folder, on any OS: it qualifies the
    /// volume (and the identity passes `validate`) or refuses with
    /// `IdentityConflict`, and never panics.
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_probe_qualifies_or_refuses_the_temp_folder() {
        let folder = tempfile::tempdir().unwrap();
        let meta = fs::symlink_metadata(folder.path()).unwrap();
        match RealVolumes.probe(folder.path(), &meta) {
            Ok(probed) => probed.volume.validate().expect("a qualified volume validates"),
            Err(refused) => {
                assert!(format!("{refused:?}").contains("IdentityConflict"), "{refused:?}");
            }
        }
    }

    /// `/proc/self/mountinfo` has an entry for the temp folder's device and
    /// the probe's file system type is that entry's.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_linux_mountinfo_describes_the_temp_folder_device() {
        use std::os::unix::fs::MetadataExt;
        let folder = tempfile::tempdir().unwrap();
        let meta = fs::symlink_metadata(folder.path()).unwrap();
        let wanted = linux_device_name(meta.dev());
        let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap();
        let entry = mountinfo
            .lines()
            .find_map(|line| mount_entry(line, &wanted))
            .unwrap_or_else(|| panic!("no mountinfo entry for device {wanted}"));
        assert_ne!(entry.filesystem, "");
        if let Ok(probed) = RealVolumes.probe(folder.path(), &meta) {
            if probed.kind != VolumeKind::Network {
                assert_eq!(probed.volume.filesystem, entry.filesystem);
            }
        }
    }

    /// The probe's volume id is the `/dev/disk/by-uuid` link of the temp
    /// folder's device, or none when this host has no such link (tmpfs,
    /// overlay, a missing by-uuid directory in a container).
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_linux_volume_id_is_the_by_uuid_link_of_the_temp_device() {
        use std::os::unix::fs::MetadataExt;
        let folder = tempfile::tempdir().unwrap();
        let meta = fs::symlink_metadata(folder.path()).unwrap();
        let Ok(probed) = RealVolumes.probe(folder.path(), &meta) else {
            return;
        };
        if probed.kind == VolumeKind::Network {
            return;
        }
        let by_uuid = linux_uuid_of(Path::new(LINUX_BY_UUID), meta.dev()).ok().flatten();
        assert_eq!(probed.volume.stable_id, by_uuid);
    }

    /// The probe's kind is the one `/sys` gives the temp folder's device.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_linux_kind_is_the_sysfs_kind_of_the_temp_device() {
        use std::os::unix::fs::MetadataExt;
        let folder = tempfile::tempdir().unwrap();
        let meta = fs::symlink_metadata(folder.path()).unwrap();
        let Ok(probed) = RealVolumes.probe(folder.path(), &meta) else {
            return;
        };
        if probed.kind != VolumeKind::Network {
            let (kind, _) = linux_block_kind(Path::new("/sys"), &linux_device_name(meta.dev()));
            assert_eq!(probed.kind, kind);
        }
    }

    /// Review 5 of astro-plan-ocyuc.8: with `statx` failing `ENOSYS` (the
    /// `STATX_ENOSYS` seam), a local UUID is still probed but has no handle.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "real volume probe: platform-tests and release-candidate"]
    fn real_volume_linux_handle_agrees_with_the_probe_when_statx_is_missing() {
        STATX_ENOSYS.with(|missing| missing.set(true));
        handle_agrees_with_probe(Some(false));
    }

    /// `unique` is whether the folder must read a never-reused mount id;
    /// `None` takes whatever this kernel reports.
    #[cfg(target_os = "linux")]
    fn handle_agrees_with_probe(unique: Option<bool>) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        let meta = fs::symlink_metadata(path).unwrap();
        let seen_unique =
            linux_mount_seen(rustix::fs::CWD, path, &meta).is_some_and(|seen| seen.unique);
        if let Some(unique) = unique {
            assert_eq!(seen_unique, unique, "the statx seam took effect");
        }
        let handle = RealVolumes.handle_volume(path, &meta).map(|handle| handle.id);
        match RealVolumes.probe(path, &meta) {
            Ok(probed) if probed.kind == VolumeKind::Network => {
                assert_eq!(handle, None, "a share has no native id: {probed:?}");
            }
            Ok(probed) if seen_unique => {
                assert_eq!(handle, probed.volume.stable_id, "{probed:?}");
            }
            Ok(probed) => {
                assert_eq!(handle, None, "no unique mount id, no handle: {probed:?}");
                let cache = VolumeCache::over(RealVolumes);
                let uncached = cache.probe(path, &meta).unwrap();
                assert_eq!(
                    (&uncached.volume, uncached.kind),
                    (&probed.volume, probed.kind),
                    "the cache answers with a fresh probe"
                );
                assert_eq!(cache.roots.lock().unwrap().len(), 0, "and keeps nothing");
            }
            Err(refused) => {
                let cached = VolumeCache::over(RealVolumes).probe(path, &meta);
                assert!(cached.is_err(), "the cache refuses what the probe refuses: {refused}");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_volume_id_follows_the_uuid_mapped_to_the_device_number() {
        use std::os::unix::fs::{symlink, MetadataExt};

        let by_uuid = tempfile::tempdir().unwrap();
        let device = fs::metadata("/dev/zero").unwrap().rdev();
        let map = |uuid: &str, node: &str| {
            for link in fs::read_dir(by_uuid.path()).unwrap() {
                fs::remove_file(link.unwrap().path()).unwrap();
            }
            symlink("/dev/null", by_uuid.path().join("1111-AAAA")).unwrap();
            symlink(node, by_uuid.path().join(uuid)).unwrap();
        };
        let id = || linux_uuid_of(by_uuid.path(), device).unwrap();

        map("580A229B-OLD", "/dev/zero");
        assert_eq!(id().as_deref(), Some("580a229b-old"));
        // Another disk in the same slot keeps the device number, not the UUID.
        map("77ee-new", "/dev/zero");
        assert_eq!(id().as_deref(), Some("77ee-new"), "a swapped disk reports its own id");
        map("77ee-new", "/dev/full");
        assert_eq!(id(), None, "a device with no UUID link has no native id");
    }
}
