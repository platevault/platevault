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
//! or replaced meanwhile. The folders above are opened only to pass through
//! (`O_PATH` on Linux, `O_SEARCH` on macOS when reading is denied,
//! `FILE_TRAVERSE` on Windows), so one a person may pass but not list
//! denies nothing below it. The folder is then listed through the handle it
//! was opened as, and each entry is inspected relative to that handle, so a
//! name swapped for a link after it was checked is never read through.
//!
//! The side list is the operating system's mount list: `/proc/self/mountinfo`
//! on Linux, `mount` on macOS, and the drive letters and volume mount points
//! on Windows. Whether a volume is mounted and whether its top folder can be
//! read are kept apart. A Windows volume mounted in a folder is shown by that
//! folder but browsed from its own `\\?\Volume{GUID}\` root: the mount folder
//! is a reparse point, and no reparse point is followed.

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

/// One entry of the side list: the folder a person knows the volume by, the
/// folder it is browsed from, and whether a volume is there.
struct Mount {
    /// Shown and identified by: the mount folder or drive root.
    shown: PathBuf,
    /// Browsed from: the same folder, except a Windows volume mounted in a
    /// folder, which is browsed from its own `\\?\Volume{GUID}\` root, since
    /// the mount folder is a reparse point and is never followed.
    at: PathBuf,
    presence: Presence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    /// A volume answers; whether its top folder can be read is checked.
    Mounted,
    /// No media: a drive letter with no volume (an empty card-reader slot).
    Empty,
    /// Listed by the OS, but the volume itself refused to answer for want of
    /// permission. Only a Windows drive letter's volume query tells this.
    #[cfg_attr(not(windows), allow(dead_code))]
    Denied,
}

impl Mount {
    #[cfg(not(windows))]
    fn at(path: PathBuf) -> Self {
        Self { shown: path.clone(), at: path, presence: Presence::Mounted }
    }
}

/// One side-list entry for each mount folder, first listing kept. A mount
/// whose top is no folder (a file bind-mounted over a file) is left out: it
/// cannot be browsed, whatever its permissions.
fn roots_of(mounts: Vec<Mount>) -> Vec<FolderRoot> {
    let mut seen = std::collections::BTreeSet::new();
    mounts
        .into_iter()
        .filter(|mount| seen.insert(mount.shown.clone()))
        .filter_map(|mount| root_of(&mount))
        .collect()
}

fn root_of(mount: &Mount) -> Option<FolderRoot> {
    let shown = &mount.shown;
    let name = shown.file_name().map_or_else(
        || shown.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let denied = match mount.presence {
        Presence::Empty => false,
        Presence::Denied => true,
        Presence::Mounted => match enter(&mount.at) {
            Ok(chain) => chain.last().is_none_or(|top| !matches!(searchable(top), Ok(true))),
            Err(Refused::NotAFolder(_)) => return None,
            Err(_) => true,
        },
    };
    Some(FolderRoot {
        id: root_id(&NativePath::from_path(shown)),
        name,
        mount_path: NativePath::from_path(&mount.at),
        mounted: mount.presence != Presence::Empty,
        denied,
    })
}

/// A root's id: the hex of its shown folder's native bytes, so two folders
/// whose display text is the same never share one.
fn root_id(shown: &NativePath) -> String {
    match shown {
        NativePath::UnixBytes(bytes) => hex::encode(bytes),
        NativePath::WindowsUtf16(units) => {
            hex::encode(units.iter().flat_map(|unit| unit.to_le_bytes()).collect::<Vec<u8>>())
        }
    }
}

/// `/` and the mounts of `/proc/self/mountinfo` ([`linux_mounts`]).
#[cfg(target_os = "linux")]
fn os_mounts() -> Vec<Mount> {
    let listed =
        std::fs::read("/proc/self/mountinfo").map(|text| linux_mounts(&text)).unwrap_or_default();
    with_slash_first(listed)
}

/// `/` and the mounts `mount` lists ([`mac_mounts`]).
#[cfg(target_os = "macos")]
fn os_mounts() -> Vec<Mount> {
    let listed = crate::inventory::run_bounded(
        std::process::Command::new("/sbin/mount"),
        std::time::Duration::from_secs(5),
    )
    .map(|listing| mac_mounts(&String::from_utf8_lossy(&listing)))
    .unwrap_or_default();
    with_slash_first(listed)
}

/// Each drive letter, then every other folder a volume is mounted at, that
/// one browsed from the volume's own root. The no-disk dialog of an empty
/// card-reader slot is suppressed.
#[cfg(windows)]
fn os_mounts() -> Vec<Mount> {
    fs_volume_windows::without_error_dialogs(|| {
        let drives = fs_volume_windows::logical_drives();
        let mut mounts: Vec<Mount> = drives
            .iter()
            .map(|drive| Mount {
                shown: drive.clone(),
                at: drive.clone(),
                presence: drive_presence(fs_volume_windows::volume(drive).map(|_| ())),
            })
            .collect();
        let mut folders: Vec<(PathBuf, PathBuf)> = fs_volume_windows::volume_mount_points()
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, point)| !drives.contains(point))
            .collect();
        folders.sort_by(|a, b| a.1.cmp(&b.1));
        mounts.extend(folders.into_iter().map(|(volume, point)| Mount {
            shown: point,
            at: volume,
            presence: Presence::Mounted,
        }));
        mounts
    })
}

/// What a drive letter's volume query says about it. The letter is listed by
/// the OS, so only a drive without media is not mounted; a volume that
/// refuses for want of permission is mounted and denied, and any other
/// failure leaves the top folder's own check to decide.
#[cfg(windows)]
fn drive_presence(volume: io::Result<()>) -> Presence {
    const ERROR_NOT_READY: i32 = 21;
    const ERROR_NO_MEDIA_IN_DRIVE: i32 = 1112;
    match volume {
        Ok(()) => Presence::Mounted,
        Err(error) => match error.raw_os_error() {
            Some(ERROR_NOT_READY | ERROR_NO_MEDIA_IN_DRIVE) => Presence::Empty,
            _ if is_denied(&error) => Presence::Denied,
            _ => Presence::Mounted,
        },
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn os_mounts() -> Vec<Mount> {
    with_slash_first(Vec::new())
}

#[cfg(not(windows))]
fn with_slash_first(mut listed: Vec<PathBuf>) -> Vec<Mount> {
    listed.retain(|path| path != Path::new("/"));
    listed.sort();
    std::iter::once(PathBuf::from("/")).chain(listed).map(Mount::at).collect()
}

/// The mount points of a `mountinfo` listing a person browses: a disk device
/// (not a loop device, as snaps are), a ZFS dataset or a network share, outside the kernel's
/// own trees. It is read as bytes: a mount point need not be UTF-8, and one
/// that is not costs no other entry.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn linux_mounts(mountinfo: &[u8]) -> Vec<PathBuf> {
    const NETWORK: [&[u8]; 7] =
        [b"nfs", b"nfs4", b"cifs", b"smb3", b"smbfs", b"fuse.sshfs", b"afs"];
    mountinfo
        .split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let fields: Vec<&[u8]> = line.split(|&byte| byte == b' ').collect();
            let separator = fields.iter().position(|field| *field == b"-")?;
            let kind = *fields.get(separator + 1)?;
            let source = *fields.get(separator + 2)?;
            let disk = source.starts_with(b"/dev/") && !source.starts_with(b"/dev/loop");
            // A ZFS mount names its dataset (`tank/captures`), not a device.
            if !disk && kind != b"zfs" && !NETWORK.contains(&kind) {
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
/// The folders above `path` are opened only to pass through them, so one a
/// person may pass but not list (mode `0111`) does not deny `path`; `path`
/// itself is opened to be listed.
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
    let opened = if names.is_empty() { Folder::open(&root) } else { Folder::open_to_pass(&root) };
    let mut chain = vec![opened.map_err(|error| refused(None, &root, error))?];
    let last = names.len().saturating_sub(1);
    for (index, name) in names.into_iter().enumerate() {
        let above = chain.last().unwrap_or_else(|| unreachable!("the chain holds the root"));
        let next = if index == last { above.child(name) } else { above.pass_child(name) };
        let next =
            next.map_err(|error| refused(Some((above, name)), &above.path().join(name), error))?;
        chain.push(next);
    }
    Ok(chain)
}

/// What a refused open of `at` means. A part that is no folder is told
/// apart from a link by its own attributes, read without following it and
/// relative to the held folder above it ([`Folder::entry_is_link`]), only to
/// word the refusal: nothing is read through it. The root has no folder
/// above it and is read by its path, which has no part to follow.
fn refused(above: Option<(&Folder, &OsStr)>, at: &Path, error: Unentered) -> Refused {
    match error {
        Unentered::Io(error) if is_denied(&error) => Refused::Denied,
        Unentered::Io(error) => Refused::Io(at.to_path_buf(), error),
        Unentered::NotAFolder => {
            let link = match above {
                Some((folder, name)) => folder.entry_is_link(name),
                None => std::fs::symlink_metadata(at)
                    .is_ok_and(|meta| fs_pathsafe::is_link_or_junction_metadata(&meta)),
            };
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
        Ok(child) => Ok(Some(!searchable(&child)?)),
        Err(Unentered::NotAFolder) => Ok(None),
        Err(Unentered::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(Unentered::Io(error)) if is_denied(&error) => Ok(Some(true)),
        Err(Unentered::Io(error)) => Err(error),
    }
}

/// Whether the opened `folder` may be both read and searched, asked of its
/// held handle. Opening a folder needs read permission only, but listing the
/// kinds of its entries needs search permission too: a `0444` folder opens
/// yet lists as denied.
#[cfg(unix)]
fn searchable(folder: &Folder) -> io::Result<bool> {
    use rustix::fs::{accessat, Access, AtFlags};
    use rustix::io::Errno;
    match accessat(folder.handle(), ".", Access::READ_OK | Access::EXEC_OK, AtFlags::EACCESS) {
        Ok(()) => Ok(true),
        Err(Errno::ACCESS | Errno::PERM) => Ok(false),
        Err(errno) => Err(errno.into()),
    }
}

/// Opening a folder for listing already proves it can be listed here.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn searchable(_folder: &Folder) -> io::Result<bool> {
    Ok(true)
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

    #[cfg(unix)]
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
            linux_mounts(mountinfo.as_bytes()),
            vec![PathBuf::from("/"), PathBuf::from("/data/astro"), PathBuf::from("/mnt/share one")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_mount_point_that_is_not_utf8_costs_no_other_mount() {
        use std::os::unix::ffi::OsStrExt as _;
        let mut mountinfo = b"25 22 8:17 / /data/astro rw - ext4 /dev/sdb1 rw\n".to_vec();
        mountinfo.extend_from_slice(b"26 22 8:33 / /mnt/caf\xe9 rw - vfat /dev/sdc1 rw\n");
        assert_eq!(
            linux_mounts(&mountinfo),
            vec![PathBuf::from("/data/astro"), PathBuf::from(OsStr::from_bytes(b"/mnt/caf\xe9"))]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_zfs_dataset_mount_is_a_root_beside_a_disk() {
        let mountinfo = "\
25 22 8:17 / /media/card rw - vfat /dev/sdb1 rw
26 22 0:50 / /data/captures rw - zfs tank/captures rw,xattr
27 22 0:51 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw
28 22 0:52 / /var/lib/docker/overlay2/x/merged rw - overlay overlay rw
";
        assert_eq!(
            linux_mounts(mountinfo.as_bytes()),
            vec![PathBuf::from("/media/card"), PathBuf::from("/data/captures")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn root_ids_tell_apart_folders_whose_display_text_is_the_same() {
        use std::os::unix::ffi::OsStrExt as _;
        let latin1 = PathBuf::from(OsStr::from_bytes(b"/mnt/caf\xe9"));
        let replaced = PathBuf::from("/mnt/caf\u{fffd}");
        let roots = roots_of(vec![Mount::at(latin1), Mount::at(replaced)]);
        assert_eq!(roots.len(), 2);
        assert_ne!(roots[0].id, roots[1].id);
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
        let roots = roots_of(vec![mounted(&mount), mounted(&mount)]);
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].mount_path, NativePath::from_path(&mount));
        assert!(roots[0].mounted && !roots[0].denied);
    }

    #[test]
    fn an_absent_volume_is_not_mounted_and_not_denied() {
        let roots = roots_of(vec![Mount {
            presence: Presence::Empty,
            ..mounted(Path::new("/no/such/volume"))
        }]);
        assert!(!roots[0].mounted && !roots[0].denied);
    }

    /// A volume mounted in a folder is shown by that folder and browsed from
    /// the volume's own root: the folder is a reparse point on Windows.
    #[test]
    fn a_folder_mount_is_shown_by_its_folder_and_browsed_from_its_volume() {
        let dir = tempfile::tempdir().unwrap();
        let volume = std::fs::canonicalize(dir.path()).unwrap();
        let folder = volume.join("no-such-mount-folder").join("Captures");
        let roots = roots_of(vec![Mount {
            shown: folder.clone(),
            at: volume.clone(),
            presence: Presence::Mounted,
        }]);
        assert_eq!(roots[0].id, root_id(&NativePath::from_path(&folder)));
        assert_eq!(roots[0].name, "Captures");
        assert_eq!(roots[0].mount_path, NativePath::from_path(&volume));
        assert!(roots[0].mounted && !roots[0].denied, "checked at the volume, not the folder");
    }

    #[test]
    fn a_volume_that_refuses_its_query_is_mounted_and_denied() {
        let dir = tempfile::tempdir().unwrap();
        let readable = std::fs::canonicalize(dir.path()).unwrap();
        let roots = roots_of(vec![Mount { presence: Presence::Denied, ..mounted(&readable) }]);
        assert!(roots[0].mounted && roots[0].denied);
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_without_media_is_empty_and_one_that_refuses_is_denied() {
        let error = io::Error::from_raw_os_error;
        assert_eq!(drive_presence(Ok(())), Presence::Mounted);
        assert_eq!(drive_presence(Err(error(21))), Presence::Empty, "ERROR_NOT_READY");
        assert_eq!(drive_presence(Err(error(1112))), Presence::Empty, "ERROR_NO_MEDIA_IN_DRIVE");
        assert_eq!(drive_presence(Err(error(5))), Presence::Denied, "ERROR_ACCESS_DENIED");
        assert_eq!(drive_presence(Err(error(31))), Presence::Mounted, "left to the folder check");
    }

    /// Browsing a volume from its `\\?\Volume{GUID}\` root, as a volume
    /// mounted only in a folder is browsed: the system volume stands in.
    #[cfg(windows)]
    #[test]
    fn a_volume_is_browsed_from_its_own_root_without_a_drive_letter() {
        let temp = tempfile::tempdir().unwrap();
        let drive = fs_volume_windows::volume(temp.path()).unwrap().root;
        let points = fs_volume_windows::volume_mount_points().unwrap();
        let (volume, _) = points.iter().find(|(_, point)| *point == drive).expect("listed");
        let roots = roots_of(vec![Mount {
            shown: PathBuf::from(r"C:\Mounts\Captures\"),
            at: volume.clone(),
            presence: Presence::Mounted,
        }]);
        assert!(roots[0].mounted && !roots[0].denied, "{volume:?}");
        assert_eq!(roots[0].name, "Captures");
        let listing = browse_folder(&roots[0].mount_path).unwrap();
        assert!(!listing.denied && !listing.entries.is_empty(), "{volume:?}");
    }

    /// A refusal is worded from the held folder above the refused entry, not
    /// by looking its path up again: the path now names other entries.
    #[cfg(unix)]
    #[test]
    fn a_refusal_is_worded_from_the_held_folder_not_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let parent = base.join("night");
        std::fs::create_dir(&parent).unwrap();
        std::os::unix::fs::symlink(&base, parent.join("flats")).unwrap();
        let held =
            Folder::open(&base).unwrap_or_else(|_| panic!("open")).child(OsStr::new("night"));
        let held = held.unwrap_or_else(|_| panic!("child"));
        std::fs::rename(&parent, base.join("away")).unwrap();
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(parent.join("flats"), b"x").unwrap();
        let at = parent.join("flats");
        let refusal = refused(Some((&held, OsStr::new("flats"))), &at, Unentered::NotAFolder);
        assert!(matches!(refusal, Refused::Link(_)), "the held folder's entry is the link");
    }

    /// A file bind-mounted over a file is listed as a disk mount, but it is
    /// no folder: only the directory mount beside it is a root.
    #[cfg(unix)]
    #[test]
    fn a_mount_whose_top_is_a_file_is_no_root() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let file = base.join("resolv.conf");
        let folder = base.join("captures");
        std::fs::write(&file, b"x").unwrap();
        std::fs::create_dir(&folder).unwrap();
        let roots = roots_of(vec![mounted(&file), mounted(&folder)]);
        let paths: Vec<_> = roots.iter().map(|root| root.mount_path.clone()).collect();
        assert_eq!(paths, vec![NativePath::from_path(&folder)]);
        assert!(roots[0].mounted && !roots[0].denied);
    }

    /// A folder that may be read but not searched (mode `0444`) opens, yet
    /// lists as denied: its root says denied too, and stays listed.
    #[cfg(unix)]
    #[test]
    fn a_root_that_can_be_read_but_not_searched_is_mounted_and_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let names_only = std::fs::canonicalize(dir.path()).unwrap().join("names-only");
        std::fs::create_dir(&names_only).unwrap();
        std::fs::write(names_only.join("light.fits"), b"x").unwrap();
        std::fs::set_permissions(&names_only, std::fs::Permissions::from_mode(0o444)).unwrap();
        let searchable = std::fs::symlink_metadata(names_only.join("light.fits")).is_ok();
        let roots = roots_of(vec![mounted(&names_only)]);
        std::fs::set_permissions(&names_only, std::fs::Permissions::from_mode(0o700)).unwrap();
        if searchable {
            return; // running as root: permissions do not deny
        }
        assert_eq!(roots.len(), 1, "{roots:?}");
        assert_eq!(roots[0].mount_path, NativePath::from_path(&names_only));
        assert!(roots[0].mounted && roots[0].denied, "{roots:?}");
    }

    fn mounted(path: &Path) -> Mount {
        Mount { shown: path.to_path_buf(), at: path.to_path_buf(), presence: Presence::Mounted }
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
        let roots = roots_of(vec![mounted(&mount)]);
        std::fs::set_permissions(&mount, std::fs::Permissions::from_mode(0o700)).unwrap();
        if root_can_read {
            return; // running as root: permissions do not deny
        }
        assert!(roots[0].mounted, "a mount is mounted whether or not it can be read");
        assert!(roots[0].denied);
    }
}
