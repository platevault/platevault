// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The folder chooser's safe browsing (spec 064 LIB-FR-01): roots, entry
//! kinds, denied folders, and refusal of links and network addresses.

use platevault_core::inventory::{browse_folder, browse_roots};
use platevault_core::{FolderEntryKind, LibraryError, LibraryErrorCode, NativePath};

fn listed(dir: &std::path::Path) -> platevault_core::FolderListing {
    browse_folder(&NativePath::from_path(dir)).unwrap()
}

#[test]
fn roots_include_a_mounted_root_with_its_path() {
    let roots = browse_roots();
    assert_ne!(roots.len(), 0);
    assert!(roots.iter().any(|root| root.mounted));
    assert!(roots.iter().all(|root| root.mount_path.to_path_buf().unwrap().is_absolute()));
}

#[test]
fn entries_are_classified_folders_first_then_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("b_folder")).unwrap();
    std::fs::create_dir(dir.path().join("Tool.app")).unwrap();
    std::fs::write(dir.path().join("a.fits"), b"x").unwrap();
    let listing = listed(dir.path());
    assert!(!listing.denied);
    let got: Vec<_> = listing.entries.iter().map(|e| (e.name.as_str(), e.kind, e.denied)).collect();
    assert_eq!(
        got,
        vec![
            ("b_folder", FolderEntryKind::Folder, false),
            ("Tool.app", FolderEntryKind::App, false),
            ("a.fits", FolderEntryKind::File, false),
        ]
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_is_listed_denied_and_an_unreadable_listing_is_denied() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&locked).is_ok() {
        return; // running as root: permissions do not deny
    }
    let listing = listed(dir.path());
    assert_eq!(listing.entries.len(), 1);
    assert!(listing.entries[0].denied);
    assert!(listed(&locked).denied);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
#[test]
fn links_are_not_listed_and_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), b"x").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
    assert_eq!(listed(dir.path()).entries.len(), 0);
    let through = NativePath::from_path(&dir.path().join("escape"));
    assert!(matches!(browse_folder(&through), Err(LibraryError::InvalidInput(_))));
    let below = NativePath::from_path(&dir.path().join("escape").join("x"));
    assert!(matches!(browse_folder(&below), Err(LibraryError::InvalidInput(_))));
}

#[test]
fn network_relative_dotdot_and_non_folder_paths_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    for text in ["smb://server/share", "//server/share"] {
        let path = NativePath::UnixBytes(text.as_bytes().to_vec());
        assert!(matches!(browse_folder(&path), Err(LibraryError::InvalidInput(_))), "{text}");
    }
    let relative = NativePath::UnixBytes(b"relative/dir".to_vec());
    assert!(matches!(browse_folder(&relative), Err(LibraryError::InvalidInput(_))));
    let dotdot = NativePath::from_path(&dir.path().join(".."));
    assert!(matches!(browse_folder(&dotdot), Err(LibraryError::InvalidInput(_))));
    let missing = NativePath::from_path(&dir.path().join("nope"));
    assert_eq!(browse_folder(&missing).unwrap_err().code(), LibraryErrorCode::NotFound);
    std::fs::write(dir.path().join("f"), b"x").unwrap();
    let file = NativePath::from_path(&dir.path().join("f"));
    assert_eq!(browse_folder(&file).unwrap_err().code(), LibraryErrorCode::NotFound);
}
