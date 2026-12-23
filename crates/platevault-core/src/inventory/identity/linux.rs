// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Linux: /dev/disk/by-uuid + /proc/self/mountinfo ─────────────────────────

#[cfg(target_os = "linux")]
pub(super) fn probe_volume(root: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
    linux_probe(root, meta).map(|(probed, _)| probed)
}

/// The volume probe, and whether it read every input it answered from: a
/// share, or a sysfs node or `removable` flag that could not be read (whose
/// kind then comes from the device path alone), is not complete, so no cache
/// keeps it.
#[cfg(target_os = "linux")]
pub(super) fn linux_probe(root: &Path, meta: &Metadata) -> Result<(Probed, bool), LibraryError> {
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
pub(super) fn linux_volume(device: u64) -> Result<(VolumeIdentity, bool), String> {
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
pub(super) const LINUX_BY_UUID: &str = "/dev/disk/by-uuid";

/// `device` as `major:minor`, the spelling mountinfo and sysfs use.
#[cfg(target_os = "linux")]
pub(super) fn linux_device_name(device: u64) -> String {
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
pub(super) fn linux_block_kind(sys: &Path, wanted: &str) -> (VolumeKind, bool) {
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
pub(super) const STATX_MNT_ID_UNIQUE: u32 = 0x4000;

/// The mount id `statx` reported for one entry, and whether it is the
/// never-reused one.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MountSeen {
    pub(super) id: u64,
    pub(super) unique: bool,
}

#[cfg(target_os = "linux")]
impl MountSeen {
    /// The mount a `statx` reply names, from its returned mask.
    pub(super) fn from_statx(mask: u32, id: u64) -> Option<Self> {
        if mask & STATX_MNT_ID_UNIQUE != 0 {
            Some(Self { id, unique: true })
        } else if mask & rustix::fs::StatxFlags::MNT_ID.bits() != 0 {
            Some(Self { id, unique: false })
        } else {
            None
        }
    }

    pub(super) fn token(self) -> String {
        let kind = if self.unique { "unique" } else { "reusable" };
        format!("mount {kind} {}", self.id)
    }
}

/// The mount of the entry at `path` under `dir` (an empty `path` reads `dir`
/// itself), read without following a link; `None` when it is no longer the
/// entry `meta` describes or reports no mount id.
#[cfg(target_os = "linux")]
pub(super) fn linux_mount_seen(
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
    pub(super) static STATX_ENOSYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `statx`, which the test seam [`STATX_ENOSYS`] can make fail.
#[cfg(target_os = "linux")]
pub(super) fn linux_statx(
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
pub(super) fn linux_handle(seen: MountSeen, id: String) -> Option<HandleVolume> {
    seen.unique.then(|| HandleVolume { id, mount: seen.token() })
}

/// The key a Linux probe may be cached under: `seen` is the mount read on
/// the probe's `O_PATH` descriptor before the probe, the id is the probe's
/// own UUID. `None` (probe afresh) when no never-reused mount id was read,
/// the probe found no UUID, or it was not `complete`.
#[cfg(target_os = "linux")]
pub(super) fn linux_key(
    seen: Option<MountSeen>,
    probed: &Probed,
    complete: bool,
) -> Option<HandleVolume> {
    let seen = seen.filter(|_| complete)?;
    linux_handle(seen, probed.volume.stable_id.clone()?)
}

/// [`linux_uuid_of`] over the host's `/dev/disk/by-uuid`.
#[cfg(target_os = "linux")]
pub(super) fn host_uuid_of(device: u64) -> std::io::Result<Option<String>> {
    linux_uuid_of(Path::new(LINUX_BY_UUID), device)
}

/// The lowercased filesystem UUID that `by_uuid` (udev's `/dev/disk/by-uuid`)
/// links to the block device `device`; `None` when no link names it.
///
/// # Errors
/// `by_uuid` could not be listed.
#[cfg(target_os = "linux")]
pub(super) fn linux_uuid_of(by_uuid: &Path, device: u64) -> std::io::Result<Option<String>> {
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
pub(super) struct MountEntry {
    pub(super) filesystem: String,
    pub(super) source: String,
    pub(super) options: String,
}

/// The entry of the mount with `device` (`major:minor`), if this line is it.
#[cfg(any(target_os = "linux", test))]
pub(super) fn mount_entry(line: &str, device: &str) -> Option<MountEntry> {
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
pub(super) fn linux_share(mount: &MountEntry) -> Option<VolumeIdentity> {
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
pub(super) fn sysfs_kind(node: &str, removable: Option<&str>) -> VolumeKind {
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
pub(super) fn share_address(scheme: &str, source: &str) -> Option<String> {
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
