// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// The root is renamed away and a new folder, given the old one's
/// creation time, takes its name: only the folder ID differs.
#[test]
fn a_root_replaced_by_a_folder_created_at_the_same_time_has_another_stamp() {
    use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
    /// `FILE_WRITE_ATTRIBUTES`, which setting a time needs.
    const WRITE_ATTRIBUTES: u32 = 0x0100;
    /// `FILE_FLAG_BACKUP_SEMANTICS`, which opening a folder needs.
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Captures");
    fs::create_dir(&root).unwrap();
    let watched = root_stamp(&root).unwrap();
    let created = fs::symlink_metadata(&root).unwrap().created().unwrap();

    fs::rename(&root, dir.path().join("moved")).unwrap();
    fs::create_dir(&root).unwrap();
    let replacement = fs::OpenOptions::new()
        .access_mode(WRITE_ATTRIBUTES)
        .custom_flags(BACKUP_SEMANTICS)
        .open(&root)
        .unwrap();
    replacement.set_times(fs::FileTimes::new().set_created(created)).unwrap();
    drop(replacement);

    let now = fs::symlink_metadata(&root).unwrap();
    assert_eq!(now.created().unwrap(), created, "the replacement has the root's creation time");
    assert_eq!(identity::stamp(&now), watched.stamp, "its stamp alone matches the root's");
    assert_ne!(root_stamp(&root), Some(watched), "the replacement passed as the root");
}
