// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use super::{mac_support, unsupported, SystemTrash};
use crate::{TrashSupport, TrashUnsupported};

pub(super) fn support(_trash: &SystemTrash, entry: &Path, _size_bytes: u64) -> TrashSupport {
    let Some(folder) = entry.parent() else {
        return unsupported(TrashUnsupported::Unqualified, "the entry has no folder");
    };
    match rustix::fs::statfs(folder) {
        Ok(stat) => {
            let filesystem: Vec<u8> = stat
                .f_fstypename
                .iter()
                .map(|byte| byte.to_ne_bytes()[0])
                .take_while(|byte| *byte != 0)
                .collect();
            mac_support(stat.f_flags, &String::from_utf8_lossy(&filesystem))
        }
        Err(error) => unsupported(
            TrashUnsupported::Unqualified,
            format!("the volume of {} cannot be inspected: {error}", folder.display()),
        ),
    }
}

pub(super) fn move_entry(
    _trash: &SystemTrash,
    entry: &Path,
    _reviewed: &dyn Fn(&Path) -> bool,
) -> Result<(), super::MoveRefused> {
    Err(super::mac_move_refusal(entry))
}
