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

/// A run reads the volume of its files once per volume, not once per file:
/// on macOS each read is a `diskutil` subprocess (astro_plan-rgtan).
#[cfg(unix)]
#[test]
fn a_memo_reads_the_volume_once_for_many_files() {
    use super::held::HANDLE_READS;
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..5)
        .map(|n| {
            let path = dir.path().join(format!("Ha_00{n}.fits"));
            fs::write(&path, vec![1_u8; 100]).unwrap();
            path
        })
        .collect();
    let reads = || HANDLE_READS.with(std::cell::Cell::get);

    let before = reads();
    let memo = VolumeMemo::default();
    let first = probe_readable_fingerprint_in(&paths[0], None, &memo).unwrap();
    for path in &paths {
        let now = probe_readable_fingerprint_in(path, None, &memo).unwrap();
        assert_eq!(now.identity.volume, first.identity.volume);
    }
    assert_eq!(reads() - before, 1, "one read for five files on one volume");

    let before = reads();
    for path in &paths {
        probe_readable_fingerprint_in(path, None, &VolumeMemo::default()).unwrap();
    }
    assert_eq!(reads() - before, 5, "without a memo every file reads its volume");
}
