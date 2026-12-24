// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// `fs::symlink_metadata`, failing for `failed` as a share's brief I/O
/// error does.
fn failing_at(failed: &Path) -> impl FnMut(&Path) -> std::io::Result<Metadata> + '_ {
    move |path| {
        if path == failed {
            Err(std::io::Error::other("the share did not answer"))
        } else {
            fs::symlink_metadata(path)
        }
    }
}

#[test]
fn an_unreadable_entry_is_unobserved_not_absent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Captures");
    fs::create_dir_all(root.join("night")).unwrap();
    fs::write(root.join("night/Ha_001.fits"), b"").unwrap();
    let stamp = root_stamp(&root).unwrap();
    let frame = Path::new("night/Ha_001.fits");
    assert_eq!(entry_at(&root, stamp, frame), Entry::Frame);

    let above = root.join("night");
    let unread = entry_at_with(&root, stamp, frame, failing_at(&above));
    assert_eq!(unread, Entry::Unobserved, "a folder above it could not be read");
    let itself = root.join(frame);
    let unread = entry_at_with(&root, stamp, frame, failing_at(&itself));
    assert_eq!(unread, Entry::Unobserved, "it could not be read");
    assert_eq!(entry_at(&root, stamp, Path::new("night/Ha_002.fits")), Entry::Other);
    assert_eq!(entry_at(&root, stamp, Path::new("gone/Ha_001.fits")), Entry::Other);
}

/// The drive holding the root is pulled and another one mounted there
/// while a path is looked up: what was read is not the registered tree's.
#[test]
fn a_root_replaced_during_a_lookup_leaves_the_entry_unobserved() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Captures");
    fs::create_dir_all(root.join("night")).unwrap();
    fs::write(root.join("night/Ha_001.fits"), b"").unwrap();
    let stamp = root_stamp(&root).unwrap();
    let frame = Path::new("night/Ha_001.fits");

    assert_eq!(entry_at(&root, stamp, frame), Entry::Frame, "found while nothing changed");

    let mut replaced = false;
    let entry = entry_at_with(&root, stamp, frame, |path| {
        if !replaced {
            replaced = true;
            fs::rename(&root, dir.path().join("pulled")).unwrap();
            fs::create_dir_all(root.join("night")).unwrap();
            fs::write(root.join("night/Ha_001.fits"), b"").unwrap();
        }
        Ok(fs::symlink_metadata(path).unwrap())
    });
    assert!(replaced);
    assert_eq!(entry, Entry::Unobserved);
}
