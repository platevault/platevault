// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! An entry opened once without following a link, and every fact read about
//! it afterwards (astro_plan-pu85p): its metadata, its readability, its file
//! ID and its volume's identity (file system kind, stable ID and whether its
//! file IDs are stable) each come from that one handle:
//!
//! - Linux: `fstat` and `fstatfs` on the descriptor; the mount table and the
//!   udev UUID are read for the device `fstat` names.
//! - macOS: `fstat` and `fstatfs` on the descriptor; disk info is asked about
//!   the device `fstatfs` names and must report its mount point and file
//!   system. An SMB share's file-ID policy is the recorded one, taken only
//!   when `fstatfs` names the recorded share; nothing is asked about the
//!   mount.
//! - Windows: `GetFileInformationByHandle` and
//!   `GetVolumeInformationByHandleW` on the handle.
//!
//! The name the entry was opened by is kept only to name it in errors; after
//! [`HeldFile::open`] nothing here looks a path up. `tests/held_handle_guard.rs`
//! fails the build when this file reaches anything outside its allowlist.

use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};

use super::{fingerprint as fingerprint_of, identity, nanos_since_epoch};
use crate::{LibraryError, ObservationFingerprint, VolumeIdentity};

/// An entry held open by a no-follow handle, with its metadata read through
/// that handle.
#[derive(Debug)]
pub struct HeldFile {
    handle: fs::File,
    meta: Metadata,
    /// Names the entry in errors; never looked up.
    shown: PathBuf,
}

impl HeldFile {
    /// `path` opened for reading without following a link, and its metadata
    /// read through the handle. This is the only lookup of `path`.
    ///
    /// # Errors
    /// The open's or the metadata read's I/O error (`NotFound` when absent).
    pub fn open(path: &Path) -> Result<Self, LibraryError> {
        let handle = open_no_follow(path).map_err(|error| LibraryError::from_io(path, &error))?;
        let meta = handle.metadata().map_err(|error| LibraryError::from_io(path, &error))?;
        Ok(Self { handle, meta, shown: path.to_path_buf() })
    }

    /// An entry another holder opened without following a link, with `meta`
    /// read through `handle`; `name` only names it.
    #[cfg(any(target_os = "linux", test))]
    pub fn adopt(name: &Path, handle: fs::File, meta: Metadata) -> Self {
        Self { handle, meta, shown: name.to_path_buf() }
    }

    /// One read through the handle, proving the file it holds can be read.
    ///
    /// # Errors
    /// The read's I/O error.
    pub fn check_readable(&self) -> Result<(), LibraryError> {
        std::io::Read::read(&mut &self.handle, &mut [0_u8; 1])
            .map(drop)
            .map_err(|error| LibraryError::from_io(&self.shown, &error))
    }

    /// The qualified identity of the volume the held file is on: its file
    /// system kind, stable ID and stable-file-ID policy, all read through the
    /// handle. `recorded` is the volume the file was recorded on, where there
    /// is one: a macOS SMB share, whose handle reports no file-ID policy,
    /// takes that record's when the handle names the same share.
    ///
    /// # Errors
    /// `IdentityConflict` when the volume cannot be qualified from the handle,
    /// or a macOS SMB share is not the recorded one.
    pub fn volume(
        &self,
        recorded: Option<&VolumeIdentity>,
    ) -> Result<VolumeIdentity, LibraryError> {
        let volume =
            self.handle_volume(recorded).map_err(|why| identity::unqualified(&self.shown, &why))?;
        volume.validate().map_err(|error| identity::scoped(error, &self.shown))?;
        Ok(volume)
    }

    #[cfg(target_os = "linux")]
    fn handle_volume(&self, recorded: Option<&VolumeIdentity>) -> Result<VolumeIdentity, String> {
        use std::os::unix::fs::MetadataExt;
        let _ = recorded;
        let stat = rustix::fs::fstatfs(&self.handle).map_err(|error| format!("fstatfs {error}"))?;
        // `f_type` is a 32-bit magic number kept in a signed word.
        #[allow(clippy::cast_sign_loss)]
        let magic = stat.f_type as u64 & 0xFFFF_FFFF;
        identity::held_linux_volume(self.meta.dev(), magic)
    }

    #[cfg(target_os = "macos")]
    fn handle_volume(&self, recorded: Option<&VolumeIdentity>) -> Result<VolumeIdentity, String> {
        let stat = rustix::fs::fstatfs(&self.handle).map_err(|error| format!("fstatfs {error}"))?;
        identity::held_mac_volume(&stat, recorded)
    }

    #[cfg(windows)]
    fn handle_volume(&self, recorded: Option<&VolumeIdentity>) -> Result<VolumeIdentity, String> {
        let _ = recorded;
        let volume = fs_volume_windows::handle_volume(&self.handle)
            .map_err(|error| format!("volume handle {error}"))?;
        Ok(identity::windows_identity(&volume.filesystem, u64::from(volume.serial)))
    }

    /// shortcut: no handle-based volume read on other platforms; none ships,
    /// upgrade when one does.
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    #[allow(clippy::unused_self)]
    fn handle_volume(&self, recorded: Option<&VolumeIdentity>) -> Result<VolumeIdentity, String> {
        let _ = recorded;
        Err("no handle-based volume probe exists for this platform".into())
    }

    /// The held file's ID on `volume` (the one [`Self::volume`] read), read
    /// through the handle: the inode and kernel file handle, or the Windows
    /// file index after its serial is checked against `volume`.
    ///
    /// # Errors
    /// The handle read's I/O error.
    pub fn file_id(&self, volume: &VolumeIdentity) -> std::io::Result<Option<String>> {
        #[cfg(any(unix, windows))]
        {
            identity::held_file_id(&self.handle, &self.meta, volume)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = volume;
            Err(std::io::ErrorKind::Unsupported.into())
        }
    }

    /// The fingerprint of the regular file held: its size and modification
    /// time from the handle's metadata, its volume (as [`Self::volume`] with
    /// `recorded`) and file ID read through the handle.
    ///
    /// # Errors
    /// `InvalidInput` for a link, junction or anything but a regular file; as
    /// [`Self::volume`]; the file ID read's error.
    pub fn fingerprint(
        &self,
        recorded: Option<&VolumeIdentity>,
    ) -> Result<ObservationFingerprint, LibraryError> {
        if fs_pathsafe::is_link_or_junction_metadata(&self.meta) || !self.meta.is_file() {
            return Err(identity::scoped(
                LibraryError::InvalidInput("not a regular file; links are not followed".into()),
                &self.shown,
            ));
        }
        let volume = self.volume(recorded)?;
        let file_id =
            self.file_id(&volume).map_err(|error| identity::file_id_error(&self.shown, &error))?;
        let modified_ns =
            self.meta.modified().ok().and_then(nanos_since_epoch).ok_or_else(|| {
                identity::scoped(
                    LibraryError::SourceUnavailable("modification time unavailable".into()),
                    &self.shown,
                )
            })?;
        Ok(fingerprint_of(file_id, &self.meta, &volume, modified_ns))
    }
}

/// `path` opened for reading without following a link, and without waiting
/// on a pipe.
#[cfg(unix)]
fn open_no_follow(path: &Path) -> std::io::Result<fs::File> {
    use rustix::fs::{open, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    Ok(fs::File::from(open(path, flags, Mode::empty())?))
}

/// `path` opened for reading as the entry itself: a reparse point is opened,
/// not followed, and [`HeldFile::fingerprint`] refuses it.
#[cfg(windows)]
fn open_no_follow(path: &Path) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// shortcut: no no-follow open on other platforms; none ships, upgrade when
/// one does.
#[cfg(not(any(unix, windows)))]
fn open_no_follow(_path: &Path) -> std::io::Result<fs::File> {
    Err(std::io::ErrorKind::Unsupported.into())
}
