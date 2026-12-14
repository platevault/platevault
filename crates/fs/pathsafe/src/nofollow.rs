// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A folder opened as itself, never through a link or junction, whose files
//! are opened relative to that folder (spec 024 FR-005).
//!
//! On Unix the folder is opened with `O_DIRECTORY | O_NOFOLLOW` and each
//! file with `openat(O_NOFOLLOW)` through the folder's handle, so the bytes
//! read belong to a file in the folder that was checked, whatever its path
//! names meanwhile.
//!
//! Windows has no `openat` in std. The folder is opened as itself with
//! `FILE_FLAG_OPEN_REPARSE_POINT` and held without `FILE_SHARE_DELETE`, so it
//! cannot be renamed or replaced while held; each file is opened by its path
//! below it, as itself. Only the folder's last component is opened without
//! following a link: its ancestors are trusted by the caller.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Error, ErrorKind};
use std::path::{Component, Path};

/// A folder opened as itself; see the module docs.
#[derive(Debug)]
pub struct NoFollowDir {
    handle: File,
    #[cfg(windows)]
    path: std::path::PathBuf,
}

fn refused(why: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, why.to_owned())
}

impl NoFollowDir {
    /// Open `path` itself as a folder.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidInput`] when `path` is a link, a junction or no
    /// folder; any other open error as it is.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let handle = open_dir(path)?;
        let meta = handle.metadata()?;
        if crate::is_link_or_junction_metadata(&meta) || !meta.is_dir() {
            return Err(refused("the folder is a link or not a folder"));
        }
        Ok(Self {
            handle,
            #[cfg(windows)]
            path: path.to_path_buf(),
        })
    }

    /// Open the regular file `name` directly in this folder for reading,
    /// never through a link.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidInput`] when `name` is not one plain file name, or
    /// names a link, a junction or anything but a regular file.
    pub fn open_file(&self, name: &OsStr) -> std::io::Result<File> {
        let mut parts = Path::new(name).components();
        if !matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) {
            return Err(refused("not a single file name"));
        }
        let file = self.open_child(name)?;
        let meta = file.metadata()?;
        if crate::is_link_or_junction_metadata(&meta) || !meta.is_file() {
            return Err(refused("a link or not a regular file"));
        }
        Ok(file)
    }

    #[cfg(unix)]
    fn open_child(&self, name: &OsStr) -> std::io::Result<File> {
        use rustix::fs::{openat, Mode, OFlags};
        use rustix::io::Errno;
        // Non-blocking, so a FIFO in the folder cannot hang the open; a
        // regular file reads as it would otherwise.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        match openat(&self.handle, name, flags, Mode::empty()) {
            Ok(fd) => Ok(File::from(fd)),
            Err(Errno::LOOP) => Err(refused("a link; links are not followed")),
            Err(errno) => Err(Error::from(errno)),
        }
    }

    #[cfg(windows)]
    fn open_child(&self, name: &OsStr) -> std::io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        let _held = &self.handle;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join(name))
    }

    #[cfg(not(any(unix, windows)))]
    fn open_child(&self, _name: &OsStr) -> std::io::Result<File> {
        Err(Error::new(ErrorKind::Unsupported, "no link-free open on this platform"))
    }
}

#[cfg(unix)]
fn open_dir(path: &Path) -> std::io::Result<File> {
    use rustix::fs::{openat, Mode, OFlags, CWD};
    use rustix::io::Errno;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match openat(CWD, path, flags, Mode::empty()) {
        Ok(fd) => Ok(File::from(fd)),
        Err(Errno::LOOP | Errno::NOTDIR) => Err(refused("the folder is a link or not a folder")),
        Err(errno) => Err(Error::from(errno)),
    }
}

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[cfg(windows)]
fn open_dir(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_TRAVERSE: u32 = 0x0020;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const FILE_SHARE_READ: u32 = 0x0001;
    const FILE_SHARE_WRITE: u32 = 0x0002;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_dir(_path: &Path) -> std::io::Result<File> {
    Err(Error::new(ErrorKind::Unsupported, "no link-free open on this platform"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_swapped_folder_never_yields_the_new_target_s_bytes() {
        let base = tempfile::tempdir().unwrap();
        let notes = base.path().join("notes");
        let outside = base.path().join("outside");
        std::fs::create_dir(&notes).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(notes.join("m.md"), "inside").unwrap();
        std::fs::write(outside.join("m.md"), "outside").unwrap();

        let dir = NoFollowDir::open(&notes).unwrap();
        std::fs::rename(&notes, base.path().join("notes-old")).unwrap();
        std::os::unix::fs::symlink(&outside, &notes).unwrap();
        let mut text = String::new();
        dir.open_file(OsStr::new("m.md")).unwrap().read_to_string(&mut text).unwrap();

        assert_eq!(text, "inside");
        assert_eq!(NoFollowDir::open(&notes).unwrap_err().kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn links_and_non_files_are_refused() {
        let base = tempfile::tempdir().unwrap();
        std::fs::write(base.path().join("real"), "x").unwrap();
        std::os::unix::fs::symlink(base.path().join("real"), base.path().join("link")).unwrap();
        std::fs::create_dir(base.path().join("sub")).unwrap();
        let dir = NoFollowDir::open(base.path()).unwrap();

        for name in ["link", "sub", "../real", "sub/x"] {
            assert_eq!(
                dir.open_file(OsStr::new(name)).unwrap_err().kind(),
                ErrorKind::InvalidInput,
                "{name}"
            );
        }
        assert!(dir.open_file(OsStr::new("real")).is_ok());
    }
}
