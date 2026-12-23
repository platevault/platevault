// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use super::{unsupported, windows_volume, RecycleBin, SystemTrash};
use crate::{TrashSupport, TrashUnsupported};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, REG_QWORD};
use winreg::types::FromRegValue;
use winreg::RegKey;

const DRIVE_FIXED: u32 = 3;
const RECYCLE_BIN_POLICY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const RECYCLE_BIN_VOLUME: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume";

pub(super) fn support(trash: &SystemTrash, entry: &Path, size_bytes: u64) -> TrashSupport {
    let Some(folder) = entry.parent() else {
        return unsupported(TrashUnsupported::Unqualified, "the entry has no folder");
    };
    let answer = {
        let mut bins = match trash.bins.lock() {
            Ok(bins) => bins,
            Err(poisoned) => poisoned.into_inner(),
        };
        bins.entry(folder.to_path_buf()).or_insert_with(|| query(folder)).clone()
    };
    match answer {
        // The volume checks rule out drives that delete immediately, but
        // nothing yet proves the Shell recycled an item rather than deleted
        // it (astro-plan-g33dq), so even a qualifying drive stays unqualified.
        Ok(bin) => match windows_volume(&bin, size_bytes) {
            TrashSupport::Supported => unsupported(
                TrashUnsupported::Unqualified,
                "the Recycle Bin is not qualified yet: PlateVault cannot prove an item \
                 was recycled rather than deleted",
            ),
            refusal => refusal,
        },
        Err(why) => unsupported(TrashUnsupported::Unqualified, why),
    }
}

pub(super) fn move_entry(
    _trash: &SystemTrash,
    entry: &Path,
    _reviewed: &dyn Fn(&Path) -> bool,
) -> Result<(), super::MoveRefused> {
    // No fallback: an unqualified Recycle Bin is never asked to move anything.
    Err(format!("{} stays in place: the Recycle Bin is not qualified yet", entry.display()).into())
}

pub(super) fn query(folder: &Path) -> Result<RecycleBin, String> {
    let path = std::path::absolute(folder)
        .map_err(|error| format!("could not resolve Recycle Bin path: {error}"))?;
    // The old query treated non-drive, non-UNC paths as remote.
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Ok(RecycleBin { drive_type: Some(4), ..RecycleBin::default() });
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => {
            let root = unc_root(&path).expect("UNC prefix has a share root");
            let drive_type = fs_volume_windows::drive_type(&root)
                .map_err(|error| format!("Recycle Bin drive type query {error}"))?;
            return Ok(RecycleBin { drive_type: Some(drive_type), ..RecycleBin::default() });
        }
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
        _ => return Ok(RecycleBin { drive_type: Some(4), ..RecycleBin::default() }),
    }

    let volume = fs_volume_windows::volume(&path)
        .map_err(|error| format!("Recycle Bin volume query {error}"))?;
    let mut bin = RecycleBin { drive_type: Some(volume.drive_type), ..RecycleBin::default() };

    // Only a fixed drive can be supported. A drive without a local volume
    // name follows the old Win32_LogicalDisk fallback: it supplied a drive
    // type, but no capacity or per-volume Recycle Bin settings.
    if volume.drive_type != DRIVE_FIXED || volume.name.is_none() {
        return Ok(bin);
    }

    bin.capacity = Some(
        fs_volume_windows::capacity(&volume.root)
            .map_err(|error| format!("Recycle Bin capacity query {error}"))?,
    );

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    if let Some(guid) = volume.name.as_deref().and_then(volume_guid) {
        let key_path = format!(r"{RECYCLE_BIN_VOLUME}\{guid}");
        if let Some(key) = optional_subkey(&current_user, &key_path)
            .map_err(|error| format!("Recycle Bin volume policy query {error}"))?
        {
            bin.nuke_on_delete = optional_dword(&key, "NukeOnDelete")
                .map_err(|error| format!("Recycle Bin NukeOnDelete query {error}"))?;
            bin.max_capacity_mb = optional_integer(&key, "MaxCapacity")
                .map_err(|error| format!("Recycle Bin MaxCapacity query {error}"))?;
        }
    }

    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let root = RegKey::predef(hive);
        let Some(key) = optional_subkey(&root, RECYCLE_BIN_POLICY)
            .map_err(|error| format!("Recycle Bin policy query {error}"))?
        else {
            continue;
        };
        if optional_dword(&key, "NoRecycleFiles")
            .map_err(|error| format!("Recycle Bin NoRecycleFiles query {error}"))?
            == Some(1)
        {
            bin.no_recycle_files = Some(1);
            break;
        }
    }

    Ok(bin)
}

pub(super) fn unc_root(path: &Path) -> Option<PathBuf> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (server, share) = match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => (server, share),
        _ => return None,
    };
    let mut root = std::ffi::OsString::from(r"\\");
    root.push(server);
    root.push("\\");
    root.push(share);
    root.push("\\");
    Some(PathBuf::from(root))
}

pub(super) fn volume_guid(name: &std::ffi::OsStr) -> Option<String> {
    let name = name.to_string_lossy();
    let guid = name.strip_prefix(r"\\?\Volume")?.strip_suffix('\\')?;
    (guid.starts_with('{') && guid.ends_with('}')).then(|| guid.to_owned())
}

fn optional_subkey(root: &RegKey, path: &str) -> io::Result<Option<RegKey>> {
    match root.open_subkey(path) {
        Ok(key) => Ok(Some(key)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn optional_dword(key: &RegKey, name: &str) -> io::Result<Option<u32>> {
    match key.get_value(name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn optional_integer(key: &RegKey, name: &str) -> io::Result<Option<u64>> {
    let value = match key.get_raw_value(name) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match value.vtype {
        REG_DWORD => u32::from_reg_value(&value).map(u64::from).map(Some),
        REG_QWORD => u64::from_reg_value(&value).map(Some),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported registry value type {:?}", value.vtype),
        )),
    }
}
