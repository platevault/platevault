// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The folder chooser's safe browsing (spec 064 LIB-FR-01): roots, entry
//! kinds, denied folders, and refusal of links and network addresses.

use platevault_core::inventory::{browse_folder, browse_roots};
use platevault_core::{FolderEntryKind, LibraryError, LibraryErrorCode, NativePath};

fn listed(dir: &std::path::Path) -> platevault_core::FolderListing {
    browse_folder(&NativePath::from_path(dir)).unwrap()
}

/// A temporary folder named by its resolved path: on macOS the temporary
/// directory sits below `/var`, a link, which browsing refuses to pass.
struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Windows keeps its own form: no link sits above it there.
        let path = if cfg!(windows) {
            dir.path().to_path_buf()
        } else {
            std::fs::canonicalize(dir.path()).unwrap()
        };
        Self { _dir: dir, path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[test]
fn roots_include_a_mounted_root_with_its_path() {
    let roots = browse_roots();
    assert_ne!(roots.len(), 0);
    assert!(roots.iter().any(|root| root.mounted));
    assert!(roots.iter().all(|root| root.mount_path.to_path_buf().unwrap().is_absolute()));
    assert!(roots.iter().any(|root| root.mounted && !root.denied));
}

#[test]
fn entries_are_classified_folders_first_then_files() {
    let dir = Fixture::new();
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
    let dir = Fixture::new();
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

/// An entry whose kind cannot be read (the folder can be listed but not
/// searched) makes the listing denied, never complete and empty.
#[cfg(unix)]
#[test]
fn a_permission_failure_on_an_entry_makes_the_listing_denied() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Fixture::new();
    let names_only = dir.path().join("names-only");
    std::fs::create_dir(&names_only).unwrap();
    std::fs::write(names_only.join("light.fits"), b"x").unwrap();
    std::fs::set_permissions(&names_only, std::fs::Permissions::from_mode(0o444)).unwrap();
    let searchable = std::fs::symlink_metadata(names_only.join("light.fits")).is_ok();
    let listing = browse_folder(&NativePath::from_path(&names_only));
    let parent = browse_folder(&NativePath::from_path(dir.path()));
    std::fs::set_permissions(&names_only, std::fs::Permissions::from_mode(0o700)).unwrap();
    if searchable {
        return; // running as root: permissions do not deny
    }
    let listing = listing.unwrap();
    assert!(listing.denied, "{listing:?}");
    assert_eq!(listing.entries.len(), 0);
    let parent = parent.unwrap();
    let row = parent.entries.iter().find(|entry| entry.name == "names-only").expect("listed");
    assert!(row.denied, "its row says what its listing says: {row:?}");
}

/// A folder that may be passed but not listed (mode `0111`, as shared
/// folders often are) denies its own listing only: a readable folder below it
/// lists in full.
#[cfg(unix)]
#[test]
fn a_folder_below_one_that_may_be_passed_but_not_listed_is_listed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Fixture::new();
    let pass_only = dir.path().join("shared");
    let readable = pass_only.join("night");
    std::fs::create_dir_all(readable.join("flats")).unwrap();
    std::fs::write(readable.join("light.fits"), b"x").unwrap();
    std::fs::set_permissions(&pass_only, std::fs::Permissions::from_mode(0o111)).unwrap();
    let root_can_read = std::fs::read_dir(&pass_only).is_ok();
    let below = browse_folder(&NativePath::from_path(&readable));
    let above = browse_folder(&NativePath::from_path(&pass_only));
    std::fs::set_permissions(&pass_only, std::fs::Permissions::from_mode(0o700)).unwrap();
    if root_can_read {
        return; // running as root: permissions do not deny
    }
    let below = below.unwrap();
    assert!(!below.denied, "{below:?}");
    let got: Vec<_> = below.entries.iter().map(|e| (e.name.as_str(), e.denied)).collect();
    assert_eq!(got, vec![("flats", false), ("light.fits", false)]);
    assert!(above.unwrap().denied, "the pass-only folder's own listing is denied");
}

#[cfg(unix)]
#[test]
fn links_are_not_listed_and_not_followed() {
    let dir = Fixture::new();
    let outside = Fixture::new();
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
    let dir = Fixture::new();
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
