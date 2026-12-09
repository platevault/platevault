// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Safe folder browsing for the folder chooser (spec 064 LIB-FR-01). It reads
//! names and kinds, never file contents, and is not indexing: nothing is
//! recorded. A link or junction is never followed: the requested path may hold
//! none, and a listed link is left out.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::{
    FolderEntry, FolderEntryKind, FolderListing, FolderRoot, LibraryError, NativePath,
    NETWORK_ADDRESS_REFUSED,
};

/// The mounted volumes, in side-list order. Unix: `/` and the folders under the
/// usual mount parents; Windows: each present drive letter. A shortcut: a
/// network share the OS mounted shows only where it appears under those.
#[must_use]
pub fn browse_roots() -> Vec<FolderRoot> {
    let mut paths: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    for letter in 'A'..='Z' {
        let drive = PathBuf::from(format!("{letter}:\\"));
        if drive.is_dir() {
            paths.push(drive);
        }
    }
    #[cfg(not(windows))]
    {
        paths.push(PathBuf::from("/"));
        let user = std::env::var("USER").unwrap_or_default();
        let parents = [
            PathBuf::from("/Volumes"),
            PathBuf::from("/mnt"),
            PathBuf::from("/media"),
            PathBuf::from("/media").join(&user),
            PathBuf::from("/run/media").join(&user),
        ];
        for parent in parents {
            paths.extend(real_subfolders(&parent));
        }
    }
    paths.dedup();
    paths.into_iter().map(|path| root_of(&path)).collect()
}

#[cfg(not(windows))]
fn real_subfolders(parent: &Path) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = read
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            fs::symlink_metadata(path).is_ok_and(|meta| {
                meta.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&meta)
            })
        })
        .collect();
    found.sort();
    found
}

fn root_of(path: &Path) -> FolderRoot {
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    FolderRoot {
        id: path.to_string_lossy().into_owned(),
        name,
        mount_path: NativePath::from_path(path),
        mounted: fs::read_dir(path).is_ok(),
    }
}

/// The direct entries of the folder at `path`: folders first, then by name.
/// Links and junctions are left out; a folder whose contents cannot be read is
/// listed with `denied`. When `path` itself cannot be read the listing is
/// `denied` and empty.
///
/// # Errors
/// `InvalidInput` for a path that is not an absolute local path without `..`,
/// a network address, or one that passes through a link or junction;
/// `NotFound` for a missing path or one that is not a folder;
/// `SourceUnavailable` for any other read failure.
pub fn browse_folder(path: &NativePath) -> Result<FolderListing, LibraryError> {
    if path.is_network_address() {
        return Err(LibraryError::InvalidInput(NETWORK_ADDRESS_REFUSED.into()));
    }
    let folder = path.to_path_buf()?;
    if !folder.is_absolute() || folder.components().any(|part| matches!(part, Component::ParentDir))
    {
        return Err(LibraryError::InvalidInput(
            "a browsed folder is an absolute path without ..".into(),
        ));
    }
    refuse_links(&folder)?;
    let meta =
        fs::symlink_metadata(&folder).map_err(|error| LibraryError::from_io(&folder, &error))?;
    if !meta.is_dir() {
        return Err(LibraryError::NotFound(format!("{} is not a folder", folder.display())));
    }
    let read = match fs::read_dir(&folder) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Ok(FolderListing { denied: true, entries: Vec::new() });
        }
        Err(error) => return Err(LibraryError::from_io(&folder, &error)),
    };
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if fs_pathsafe::is_link_or_junction_metadata(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let (kind, denied) = if meta.is_dir() {
            let app = entry_path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("app"));
            (
                if app { FolderEntryKind::App } else { FolderEntryKind::Folder },
                fs::read_dir(&entry_path).is_err(),
            )
        } else {
            (FolderEntryKind::File, false)
        };
        entries.push(FolderEntry { path: NativePath::from_path(&entry_path), name, kind, denied });
    }
    entries.sort_by(|a, b| {
        (a.kind == FolderEntryKind::File)
            .cmp(&(b.kind == FolderEntryKind::File))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(FolderListing { denied: false, entries })
}

/// Refuse a path any of whose existing parts is a link or junction.
fn refuse_links(path: &Path) -> Result<(), LibraryError> {
    let mut walked = PathBuf::new();
    for part in path.components() {
        walked.push(part);
        if let Ok(meta) = fs::symlink_metadata(&walked) {
            if fs_pathsafe::is_link_or_junction_metadata(&meta) {
                return Err(LibraryError::InvalidInput(format!(
                    "{} is a link; browsing never follows links",
                    walked.display()
                )));
            }
        }
    }
    Ok(())
}
