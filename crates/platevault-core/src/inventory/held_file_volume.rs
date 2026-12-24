// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Linux, macOS and Windows each qualify the volume from the handle
/// (`fstat` device and `fstatfs`, `fstatfs`, the handle's volume
/// information), and agree with what the path names.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn the_volume_read_from_the_handle_is_the_one_the_path_names() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ha_001.fits");
    fs::write(&path, vec![1_u8; 100]).unwrap();

    let from_handle = HeldFile::open(&path).unwrap().volume(None).unwrap();

    assert_eq!(from_handle, probe_fingerprint(&path).unwrap().identity.volume);
}

/// The name a held file was opened by cannot supply its volume: once the
/// name is gone, or the name given for it is on another drive or file
/// system, the volume and the fingerprint are still those of the file the
/// handle holds.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn the_volume_does_not_come_from_the_name_the_file_was_opened_by() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ha_001.fits");
    fs::write(&path, vec![1_u8; 100]).unwrap();
    let before = probe_fingerprint(&path).unwrap();

    let held = HeldFile::open(&path).unwrap();
    fs::rename(&path, dir.path().join("moved.fits")).unwrap();
    assert!(fs::symlink_metadata(&path).is_err(), "the name names nothing now");

    assert_eq!(held.volume(None).unwrap(), before.identity.volume);
    assert_eq!(held.fingerprint(None).unwrap().identity, before.identity);
    held.check_readable().unwrap();
}
