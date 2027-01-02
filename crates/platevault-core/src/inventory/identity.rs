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
            #[cfg(feature = "e2e-volumes")]
            if let Some(named) = super::e2e_volumes::probe(path) {
                return named;
            }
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
            // A volume the e2e table names has no native id to key a cache on:
            // the harness ejects it by renaming its folder, so every lookup probes.
            #[cfg(feature = "e2e-volumes")]
            if super::e2e_volumes::probe(path).is_some() {
                return None;
            }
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
            #[cfg(feature = "e2e-volumes")]
            if let Some(named) = super::e2e_volumes::probe(path) {
                return named.map(|probed| (probed, None));
            }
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
        #[cfg(feature = "e2e-volumes")]
        if let Some(named) = super::e2e_volumes::probe(path) {
            return named.map(|probed| probed.volume).map_err(|error| error.to_string());
        }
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
pub fn file_node(path: &Path) -> std::io::Result<(u64, u64, u64)> {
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
            LibraryError::NoStableFolderId {
                detail: format!(
                    "the {} filesystem has no remount-stable folder ID; a replacement folder \
                     at this path could not be told apart, so it cannot be a location root",
                    volume.filesystem
                ),
            },
            root,
        ));
    }
    Ok(RootObservation { identity: FileIdentity { volume, file_id }, stamp: stamp(&meta), kind })
}

/// Qualified remount-stable identity of the volume holding an entry.
pub(super) fn volume_of(
    path: &Path,
    meta: &Metadata,
    volumes: &(impl VolumeProbe + ?Sized),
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

#[cfg(any(target_os = "macos", test))]
mod mac;
#[cfg(all(target_os = "macos", not(feature = "test-volumes")))]
pub(super) use self::mac::held_mac_volume;
#[cfg(any(target_os = "macos", test))]
#[allow(clippy::wildcard_imports)]
use self::mac::*;

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(target_os = "linux", test))]
#[allow(clippy::wildcard_imports)]
use self::linux::*;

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

/// The serial of the volume holding `path`, in the form a qualified Windows
/// volume records as its stable id. `None` when neither `path` nor an ancestor can be opened.
///
/// The fake volume probe names a Windows path by this, because `file_id`
/// refuses an entry whose handle reports another serial than the volume it is
/// given, and a made-up id would fail every registration.
#[cfg(all(windows, feature = "test-volumes"))]
pub(crate) fn host_volume_serial(path: &Path) -> Option<String> {
    // A path not created yet (a copy's destination) reads as its nearest
    // existing ancestor, which is on the same volume.
    path.ancestors()
        .find_map(|entry| windows_handle::information(entry).ok())
        .map(|info| windows_handle::serial(&info))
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
mod tests;
