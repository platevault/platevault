// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Safe folder browsing for the folder chooser (spec 064 LIB-FR-01). It reads
//! names and kinds, never file contents, and is not indexing: nothing is
//! recorded. A link or junction is never followed: the requested path may hold
//! none, and a listed link is left out.
//!
//! A browsed path is opened one folder at a time from its root, each folder
//! through the one above it and none through a link ([`Folder`]): `openat`
//! with `O_NOFOLLOW` relative to the folder above on macOS and Linux, and on
//! Windows by path with `FILE_FLAG_OPEN_REPARSE_POINT` while every folder
//! above is held without `FILE_SHARE_DELETE`, so none of them can be renamed
//! or replaced meanwhile. The folder is then listed through the handle it was
//! opened as, and each entry is inspected relative to that handle, so a name
//! swapped for a link after it was checked is never read through.
//!
//! The side list is the operating system's mount list: `/proc/self/mountinfo`
//! on Linux, `mount` on macOS, and the drive letters and volume mount points
//! on Windows. Whether a volume is mounted and whether its top folder can be
//! read are kept apart.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::custody::rooted::{Folder, Unentered};
use crate::{
    FolderEntry, FolderEntryKind, FolderListing, FolderRoot, LibraryError, NativePath,
    NETWORK_ADDRESS_REFUSED,
};

/// The mounted volumes, in side-list order: on Unix `/` and then every other
/// mount the OS lists by path; on Windows each drive letter and then every
/// folder a volume is mounted at.
#[must_use]
pub fn browse_roots() -> Vec<FolderRoot> {
    roots_of(os_mounts())
}

/// One entry of the side list for each `(mount folder, volume present)`.
fn roots_of(mounts: Vec<(PathBuf, bool)>) -> Vec<FolderRoot> {
    let mut seen = std::collections::BTreeSet::new();
    mounts
        .into_iter()
        .filter(|(path, _)| seen.insert(path.clone()))
        .map(|(path, mounted)| root_of(&path, mounted))
        .collect()
}

fn root_of(path: &Path, mounted: bool) -> FolderRoot {
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    FolderRoot {
        id: path.to_string_lossy().into_owned(),
        name,
        mount_path: NativePath::from_path(path),
        mounted,
        denied: mounted && enter(path).is_err(),
    }
}

/// `/` and the mounts of `/proc/self/mountinfo` ([`linux_mounts`]).
#[cfg(target_os = "linux")]
fn os_mounts() -> Vec<(PathBuf, bool)> {
    let listed = std::fs::read_to_string("/proc/self/mountinfo")
        .map(|text| linux_mounts(&text))
        .unwrap_or_default();
    with_slash_first(listed)
}

/// `/` and the mounts `mount` lists ([`mac_mounts`]).
#[cfg(target_os = "macos")]
fn os_mounts() -> Vec<(PathBuf, bool)> {
    let listed = crate::inventory::run_bounded(
        std::process::Command::new("/sbin/mount"),
        std::time::Duration::from_secs(5),
    )
    .map(|listing| mac_mounts(&String::from_utf8_lossy(&listing)))
    .unwrap_or_default();
    with_slash_first(listed)
}

/// Each drive letter, mounted when a volume answers for it, then every other
/// folder a volume is mounted at. The no-disk dialog of an empty card-reader
/// slot is suppressed.
#[cfg(windows)]
fn os_mounts() -> Vec<(PathBuf, bool)> {
    fs_volume_windows::without_error_dialogs(|| {
        let drives = fs_volume_windows::logical_drives();
        let mut mounts: Vec<(PathBuf, bool)> = drives
            .iter()
            .map(|drive| (drive.clone(), fs_volume_windows::volume(drive).is_ok()))
            .collect();
        let mut folders: Vec<PathBuf> = fs_volume_windows::volume_mount_points()
            .unwrap_or_default()
            .into_iter()
            .filter(|point| !drives.contains(point))
            .collect();
        folders.sort();
        mounts.extend(folders.into_iter().map(|folder| (folder, true)));
        mounts
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn os_mounts() -> Vec<(PathBuf, bool)> {
    with_slash_first(Vec::new())
}

#[cfg(not(windows))]
fn with_slash_first(mut listed: Vec<PathBuf>) -> Vec<(PathBuf, bool)> {
    listed.retain(|path| path != Path::new("/"));
    listed.sort();
    std::iter::once(PathBuf::from("/")).chain(listed).map(|path| (path, true)).collect()
}

/// The mount points of a `mountinfo` listing a person browses: a disk device
/// (not a loop device, as snaps are) or a network share, outside the kernel's
/// own trees.
#[cfg(any(target_os = "linux", test))]
fn linux_mounts(mountinfo: &str) -> Vec<PathBuf> {
    const NETWORK: [&str; 7] = ["nfs", "nfs4", "cifs", "smb3", "smbfs", "fuse.sshfs", "afs"];
    mountinfo
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let separator = fields.iter().position(|field| *field == "-")?;
            let kind = *fields.get(separator + 1)?;
            let source = *fields.get(separator + 2)?;
            let disk = source.starts_with("/dev/") && !source.starts_with("/dev/loop");
            if !disk && !NETWORK.contains(&kind) {
                return None;
            }
            let point = crate::import::devices::unescape_mount_point(fields.get(4)?);
            let system =
                ["/proc", "/sys", "/dev", "/snap"].iter().any(|tree| point.starts_with(tree));
            (!system).then_some(point)
        })
        .collect()
}

/// The mount points of a macOS `mount` listing, whose lines read
/// `/dev/disk4s1 on /Volumes/Card-1 (msdos, local, nodev, …)`, that Finder
/// shows: a `nobrowse` mount (a system or helper volume) and `devfs` and
/// `autofs` are left out.
#[cfg(any(target_os = "macos", test))]
fn mac_mounts(listing: &str) -> Vec<PathBuf> {
    listing
        .lines()
        .filter_map(|line| {
            let (source, rest) = line.split_once(" on ")?;
            let (point, options) = rest.rsplit_once(" (")?;
            let options: Vec<&str> = options.trim_end_matches(')').split(", ").collect();
            let hidden = options.contains(&"nobrowse")
                || options.first().is_some_and(|kind| ["devfs", "autofs"].contains(kind))
                || source == "map";
            (!hidden).then(|| PathBuf::from(point))
        })
        .collect()
}

/// The direct entries of the folder at `path`: folders first, then by name.
/// Links and junctions are left out, as is an entry that vanishes while it is
/// read; a folder whose contents cannot be read is listed with `denied`. When
/// `path`, a folder above it, or an entry's kind cannot be read for want of
/// permission, the listing is `denied` and empty: it is never reported
/// complete when it is not.
///
/// # Errors
/// `InvalidInput` for a path that is not an absolute local path without `..`,
/// a network address, or one that passes through a link or junction;
/// `NotFound` for a missing path or one that is not a folder;
/// `SourceUnavailable` for any other read failure.
pub fn browse_folder(path: &NativePath) -> Result<FolderListing, LibraryError> {
    let denied = || Ok(FolderListing { denied: true, entries: Vec::new() });
    if path.is_network_address() {
        return Err(LibraryError::InvalidInput(NETWORK_ADDRESS_REFUSED.into()));
    }
    let folder = path.to_path_buf()?;
    if !folder.is_absolute() || folder.components().any(|part| matches!(part, Component::ParentDir))
    {
        return Err(LibraryError::InvalidInput(
            "a browsed folder is an absolute path without ..".into(),
        ));
    }
    let chain = match enter(&folder) {
        Ok(chain) => chain,
        Err(Refused::Denied) => return denied(),
        Err(Refused::Link(at)) => {
            return Err(LibraryError::InvalidInput(format!(
                "{} is a link; browsing never follows links",
                at.display()
            )));
        }
        Err(Refused::NotAFolder(at)) => {
            return Err(LibraryError::NotFound(format!("{} is not a folder", at.display())));
        }
        Err(Refused::Io(at, error)) => return Err(LibraryError::from_io(&at, &error)),
    };
    let here = chain.last().unwrap_or_else(|| unreachable!("the chain holds the root"));
    let Some(children) = list(here).map_err(|error| LibraryError::from_io(here.path(), &error))?
    else {
        return denied();
    };
    let mut entries = Vec::new();
    for child in children {
        let entry_path = here.path().join(&child.name);
        let (kind, entry_denied) = match child.kind {
            Kind::Link => continue,
            Kind::File => (FolderEntryKind::File, false),
            Kind::Folder => {
                let Some(entry_denied) = probe_child(here, &child.name)
                    .map_err(|error| LibraryError::from_io(&entry_path, &error))?
                else {
                    continue;
                };
                let app = Path::new(&child.name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("app"));
                (if app { FolderEntryKind::App } else { FolderEntryKind::Folder }, entry_denied)
            }
        };
        entries.push(FolderEntry {
            path: NativePath::from_path(&entry_path),
            name: child.name.to_string_lossy().into_owned(),
            kind,
            denied: entry_denied,
        });
    }
    entries.sort_by(|a, b| {
        (a.kind == FolderEntryKind::File)
            .cmp(&(b.kind == FolderEntryKind::File))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(FolderListing { denied: false, entries })
}

/// Why a path could not be entered.
enum Refused {
    /// The path, or a folder above it, cannot be read for want of permission.
    Denied,
    /// This part of the path is a link or junction.
    Link(PathBuf),
    /// This part of the path is no folder.
    NotAFolder(PathBuf),
    Io(PathBuf, io::Error),
}

/// Every folder from the root of `path` down to `path` itself, each opened
/// through the one above it and none through a link; the folders above stay
/// open (and on Windows cannot be renamed or replaced) while the chain lives.
fn enter(path: &Path) -> Result<Vec<Folder>, Refused> {
    let mut root = PathBuf::new();
    let mut names: Vec<&OsStr> = Vec::new();
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => root.push(part),
            Component::Normal(name) => names.push(name),
            Component::CurDir | Component::ParentDir => {}
        }
    }
    let mut chain = vec![Folder::open(&root).map_err(|error| refused(&root, error))?];
    for name in names {
        let above = chain.last().unwrap_or_else(|| unreachable!("the chain holds the root"));
        let next = above.child(name).map_err(|error| refused(&above.path().join(name), error))?;
        chain.push(next);
    }
    Ok(chain)
}

/// What a refused open of `at` means. A part that is no folder is told
/// apart from a link by its own attributes, read without following it, only
/// to word the refusal: nothing is read through it.
fn refused(at: &Path, error: Unentered) -> Refused {
    match error {
        Unentered::Io(error) if is_denied(&error) => Refused::Denied,
        Unentered::Io(error) => Refused::Io(at.to_path_buf(), error),
        Unentered::NotAFolder => {
            let link = std::fs::symlink_metadata(at)
                .is_ok_and(|meta| fs_pathsafe::is_link_or_junction_metadata(&meta));
            if link {
                Refused::Link(at.to_path_buf())
            } else {
                Refused::NotAFolder(at.to_path_buf())
            }
        }
    }
}

fn is_denied(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// Whether the subfolder `name` of `folder` cannot be read (`Some(true)`),
/// can be (`Some(false)`), or is no longer a folder or gone (`None`, left
/// out). It is opened through `folder`'s handle, never through a link.
fn probe_child(folder: &Folder, name: &OsStr) -> io::Result<Option<bool>> {
    match folder.child(name) {
        Ok(_) => Ok(Some(false)),
        Err(Unentered::NotAFolder) => Ok(None),
        Err(Unentered::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(Unentered::Io(error)) if is_denied(&error) => Ok(Some(true)),
        Err(Unentered::Io(error)) => Err(error),
    }
}

enum Kind {
    Folder,
    File,
    Link,
}

struct Child {
    name: OsString,
    kind: Kind,
}

/// The entries of `folder` with their kinds, read through its handle and
/// never through a link; `None` when permission to read the listing or an
/// entry's kind is denied. An entry gone since it was listed is left out.
///
/// # Errors
/// Any other read failure.
#[cfg(unix)]
fn list(folder: &Folder) -> io::Result<Option<Vec<Child>>> {
    use std::os::unix::ffi::OsStrExt as _;

    use rustix::fs::{statat, AtFlags, Dir, FileType};
    use rustix::io::Errno;
    let denied = |errno: Errno| matches!(errno, Errno::ACCESS | Errno::PERM);
    let dir = match Dir::read_from(folder.handle()) {
        Ok(dir) => dir,
        Err(errno) if denied(errno) => return Ok(None),
        Err(errno) => return Err(errno.into()),
    };
    let mut children = Vec::new();
    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(errno) if denied(errno) => return Ok(None),
            Err(errno) => return Err(errno.into()),
        };
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let kind = match statat(folder.handle(), name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => FileType::from_raw_mode(stat.st_mode),
            Err(Errno::NOENT) => continue,
            Err(errno) if denied(errno) => return Ok(None),
            Err(errno) => return Err(errno.into()),
        };
        let kind = match kind {
            FileType::Directory => Kind::Folder,
            FileType::Symlink => Kind::Link,
            _ => Kind::File,
        };
        children.push(Child { name: name.to_os_string(), kind });
    }
    Ok(Some(children))
}

/// The entries of `folder` with their kinds, listed by its path while its
/// handle and those above it keep it from being renamed or replaced. Each
/// kind comes from the listing itself, which follows no reparse point.
///
/// # Errors
/// Any other read failure.
#[cfg(not(unix))]
fn list(folder: &Folder) -> io::Result<Option<Vec<Child>>> {
    let read = match std::fs::read_dir(folder.path()) {
        Ok(read) => read,
        Err(error) if is_denied(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut children = Vec::new();
    for entry in read {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if is_denied(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) if is_denied(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let kind = if fs_pathsafe::is_link_or_junction_metadata(&meta) {
            Kind::Link
        } else if meta.is_dir() {
            Kind::Folder
        } else {
            Kind::File
        };
        children.push(Child { name: entry.file_name(), kind });
    }
    Ok(Some(children))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_roots_are_the_listed_mounts_wherever_they_are() {
        // `/mnt` holds an ordinary folder on the host, but only mounts are
        // listed; `/data/astro` is a mount outside the usual mount parents.
        let mountinfo = "\
22 1 259:1 / / rw - xfs /dev/nvme0n1p1 rw
23 22 0:5 / /proc rw - proc proc rw
24 22 0:6 / /dev rw - devtmpfs udev rw
25 22 8:17 / /data/astro rw - ext4 /dev/sdb1 rw
26 22 7:0 / /snap/core/1 ro - squashfs /dev/loop0 ro
27 22 0:40 / /mnt/share\\040one rw - cifs //nas/share rw
28 22 0:41 / /run/user/1000 rw - tmpfs tmpfs rw
";
        assert_eq!(
            linux_mounts(mountinfo),
            vec![PathBuf::from("/"), PathBuf::from("/data/astro"), PathBuf::from("/mnt/share one")]
        );
    }

    #[test]
    fn mac_roots_are_the_browsable_mounts_wherever_they_are() {
        let listing = "\
/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)
devfs on /dev (devfs, local, nobrowse)
/dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled, nobrowse)
map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)
/dev/disk4s1 on /Volumes/Card 1 (msdos, local, nodev, nosuid, noowners)
//me@nas/astro on /Users/me/astro (smbfs, nodev, nosuid, mounted by me)
";
        assert_eq!(
            mac_mounts(listing),
            vec![
                PathBuf::from("/"),
                PathBuf::from("/Volumes/Card 1"),
                PathBuf::from("/Users/me/astro"),
            ]
        );
    }

    #[test]
    fn a_root_lists_only_its_mount_folder_and_never_a_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let mount = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(mount.join("ordinary")).unwrap();
        let roots = roots_of(vec![(mount.clone(), true), (mount.clone(), true)]);
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].mount_path, NativePath::from_path(&mount));
        assert!(roots[0].mounted && !roots[0].denied);
    }

    #[test]
    fn an_absent_volume_is_not_mounted_and_not_denied() {
        let roots = roots_of(vec![(PathBuf::from("/no/such/volume"), false)]);
        assert!(!roots[0].mounted && !roots[0].denied);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_link_after_it_is_entered_is_never_read_through() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let target = base.join("target");
        let outside = base.join("outside");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("mine.fits"), b"x").unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret"), b"x").unwrap();
        let chain = enter(&target).unwrap_or_else(|_| panic!("enter"));
        std::fs::rename(&target, base.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &target).unwrap();
        let children = list(chain.last().unwrap()).unwrap().unwrap();
        let names: Vec<_> = children.iter().map(|child| child.name.clone()).collect();
        assert_eq!(names, vec![OsString::from("mine.fits")]);
        assert!(matches!(enter(&target), Err(Refused::Link(_))));
    }

    #[cfg(unix)]
    #[test]
    fn a_mounted_root_without_read_access_is_mounted_and_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mount = std::fs::canonicalize(dir.path()).unwrap().join("locked");
        std::fs::create_dir(&mount).unwrap();
        std::fs::set_permissions(&mount, std::fs::Permissions::from_mode(0o000)).unwrap();
        let root_can_read = std::fs::read_dir(&mount).is_ok();
        let roots = roots_of(vec![(mount.clone(), true)]);
        std::fs::set_permissions(&mount, std::fs::Permissions::from_mode(0o700)).unwrap();
        if root_can_read {
            return; // running as root: permissions do not deny
        }
        assert!(roots[0].mounted, "a mount is mounted whether or not it can be read");
        assert!(roots[0].denied);
    }
}
