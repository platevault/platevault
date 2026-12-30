// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── macOS: statfs, then diskutil VolumeUUID or the mounted share ─────────────

#[cfg(any(target_os = "macos", test))]
pub(super) const MNT_LOCAL: u32 = 0x0000_1000;

#[cfg(target_os = "macos")]
pub(super) fn probe_volume(root: &Path, meta: &Metadata) -> Result<Probed, LibraryError> {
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
pub(super) const MAC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The NUL-terminated text of a `statfs` name field.
#[cfg(target_os = "macos")]
pub(super) fn mac_text(field: &[std::ffi::c_char]) -> Vec<u8> {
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
pub fn held_mac_volume(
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
pub(super) fn held_mac_share(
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
pub(super) fn mac_volume(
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

    let filesystem = field("FilesystemType").map_or_default(str::to_ascii_lowercase);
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
///
/// A network mount reports no UUID, so it is keyed on the share address its
/// `f_mntfromname` names ([`mac_network_handle`]), read from `statfs` alone:
/// no `smbutil` per file.
pub(super) fn mac_handle(path: &Path, meta: &Metadata) -> Option<HandleVolume> {
    use std::os::unix::fs::MetadataExt;
    let handle = match fs_volume_macos::volume_uuid(path) {
        Ok(id) => Some(HandleVolume { id, mount: format!("dev {}", meta.dev()) }),
        Err(_) => {
            let stat = rustix::fs::statfs(path).ok()?;
            let text = |field| String::from_utf8_lossy(&mac_text(field)).into_owned();
            mac_network_handle(
                stat.f_flags,
                &text(&stat.f_fstypename),
                &text(&stat.f_mntfromname),
                &text(&stat.f_mntonname),
                meta.dev(),
                stat.f_fsid.val,
            )
        }
    }?;
    let now = fs::symlink_metadata(path).ok()?;
    (now.dev() == meta.dev() && now.ino() == meta.ino()).then_some(handle)
}

/// The lookup handle of a network mount: `id` is the address `mac_share`
/// records as the probe's stable id (scheme and normalized share), so
/// `probe_keyed` keeps a key only when the probe agrees. `mount` binds the
/// key to this mount instance (mount point, device number, `f_fsid`), so a
/// different share, or the same address remounted elsewhere, misses and
/// probes afresh. The same address served by another server mid-run still
/// hits, and its files are refused by the per-file ID and size/mtime
/// comparison. `None` for a local mount or a file system `mac_share` does not
/// qualify.
#[cfg(any(target_os = "macos", test))]
pub(super) fn mac_network_handle(
    flags: u32,
    fstype: &str,
    source: &str,
    mount_point: &str,
    dev: impl std::fmt::Display,
    fsid: [i32; 2],
) -> Option<HandleVolume> {
    if flags & MNT_LOCAL != 0 {
        return None;
    }
    let fstype = fstype.to_ascii_lowercase();
    // The file-ID policy is no part of the handle, so the closure never runs a tool.
    let share = mac_share(&fstype, source, || Ok(false)).ok()??;
    Some(HandleVolume {
        id: share.stable_id?,
        mount: format!("net dev {dev} fsid {:x}:{:x} on {mount_point}", fsid[0], fsid[1]),
    })
}

/// A share macOS mounted, identified by the server and share it came from.
/// NFS and AFP keep server file IDs; an SMB server qualifies its folders only
/// when it reports file IDs, and `WebDAV` never does. Path case is unknown.
/// `Err` when the SMB server's file-ID support could not be learned: the
/// answer is unknown, never a definite "no" (LIB-FR-19).
#[cfg(any(target_os = "macos", test))]
pub(super) fn mac_share(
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
pub(super) fn smb_file_ids(listing: &str) -> Result<bool, String> {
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
pub(super) fn mac_disk_kind(info: &std::collections::BTreeMap<String, String>) -> VolumeKind {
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
pub(super) fn plist_values(xml: &str) -> std::collections::BTreeMap<String, String> {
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
