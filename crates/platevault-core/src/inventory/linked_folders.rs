// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::os::unix::fs::symlink;

use super::*;

/// A folder replaced after it was queued (a drive mounted over it, a
/// folder restored in its place) is not listed: its names are not the
/// queued folder's.
#[test]
fn a_queued_folder_that_was_replaced_is_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Captures");
    fs::create_dir_all(root.join("night")).unwrap();
    fs::write(root.join("night/Ha_001.fits"), b"").unwrap();
    let stamp = |path: &Path| identity::stamp(&fs::symlink_metadata(path).unwrap());
    let night = Folder {
        relative: PathBuf::from("night"),
        path: root.join("night"),
        stamp: stamp(&root.join("night")),
        excluded: Cell::new(false),
    };
    let listed = list_folder(&night, &stamp(&root)).unwrap().unwrap();
    assert_eq!(listed.frames.len(), 1);

    fs::rename(root.join("night"), dir.path().join("restored")).unwrap();
    fs::create_dir(root.join("night")).unwrap();
    fs::write(root.join("night/Ha_901.fits"), b"").unwrap();
    fs::write(root.join("night/Ha_902.fits"), b"").unwrap();
    assert!(list_folder(&night, &stamp(&root)).unwrap().is_none(), "listed the replacement");
}

#[test]
fn a_folder_that_became_a_link_is_never_probed_through_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Captures");
    fs::create_dir_all(root.join("night/Ha")).unwrap();
    let stamp = root_stamp(&root).unwrap();
    assert!(lists_fully(&root, stamp, Path::new("night/Ha")));
    assert!(opens(&root, stamp, Path::new("night/Ha")));

    let moved = dir.path().join("moved");
    fs::rename(root.join("night"), &moved).unwrap();
    symlink(&moved, root.join("night")).unwrap();
    for folder in ["night/Ha", "night"] {
        let folder = Path::new(folder);
        assert!(!lists_fully(&root, stamp, folder), "{folder:?} listed through a link");
        assert!(!opens(&root, stamp, folder), "{folder:?} opened through a link");
    }
}

/// The root itself replaced by a link to its moved original: nothing
/// below it is probed through the link, the root included.
#[test]
fn nothing_is_probed_through_a_root_that_became_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Captures");
    fs::create_dir_all(root.join("night")).unwrap();
    let stamp = root_stamp(&root).unwrap();
    assert!(opens(&root, stamp, Path::new("")), "the root itself opens");

    let moved = dir.path().join("moved");
    fs::rename(&root, &moved).unwrap();
    symlink(&moved, &root).unwrap();
    for folder in ["night", ""] {
        let folder = Path::new(folder);
        assert!(!lists_fully(&root, stamp, folder), "{folder:?} listed through the root link");
        assert!(!opens(&root, stamp, folder), "{folder:?} opened through the root link");
    }
}
