// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Project folder guard (spec 069 PREP-FR-22, PREP-AC-42, PREP-AC-43).
//!
//! A Project's parent is refused when it overlaps a registered location
//! (inside, equal, or a parent of one), is a system folder, or cannot be
//! written. The overlap rule is the catalog's own (`roots_overlap`); the
//! system folders are `HostOs`'s lists. The same check runs when the Project's
//! settings are saved and again at Apply.

use std::path::Path;

use crate::{
    HostOs, LibraryError, NativePath, ProjectFolderRefusal, WINDOWS_SYSTEM_ENV, WRITE_CHECK_PREFIX,
};

/// The system folders of one operating system and the user's home folder.
#[derive(Clone, Debug)]
pub struct SystemFolders {
    os: HostOs,
    home: Option<NativePath>,
    /// Operating-system folders: the folder and everything in it is refused.
    folders: Vec<NativePath>,
}

impl SystemFolders {
    #[must_use]
    pub const fn new(os: HostOs, home: Option<NativePath>, folders: Vec<NativePath>) -> Self {
        Self { os, home, folders }
    }

    /// This host's: the fixed lists on macOS and Linux, the folders the
    /// environment names on Windows.
    #[must_use]
    pub fn current() -> Self {
        let os = HostOs::CURRENT;
        let mut folders: Vec<NativePath> =
            os.system_folders().iter().map(|folder| native(folder)).collect();
        if os == HostOs::Windows {
            folders.extend(
                WINDOWS_SYSTEM_ENV
                    .iter()
                    .filter_map(std::env::var_os)
                    .map(|value| NativePath::from_path(Path::new(&value))),
            );
        }
        let home = std::env::home_dir().map(|home| NativePath::from_path(&home));
        Self { os, home, folders }
    }

    /// The refusal for a system folder: exact for a root and for the home
    /// folder itself (a folder inside the home folder is accepted), and
    /// equal-or-inside for an operating-system folder.
    #[must_use]
    pub fn refusal(&self, parent: &NativePath) -> Option<ProjectFolderRefusal> {
        let parts = self.components(parent);
        if parts.is_empty() || (self.os == HostOs::Windows && is_drive(&parts)) {
            return Some(ProjectFolderRefusal::VolumeRoot);
        }
        if self.home.as_ref().is_some_and(|home| self.components(home) == parts) {
            return Some(ProjectFolderRefusal::HomeFolder);
        }
        let inside = self.folders.iter().any(|folder| {
            let folder = self.components(folder);
            parts.len() >= folder.len() && parts[..folder.len()] == folder[..]
        });
        inside.then_some(ProjectFolderRefusal::SystemFolder)
    }

    /// The path's components, folded to the system's case rule.
    fn components(&self, path: &NativePath) -> Vec<String> {
        let text = path.display();
        let windows = self.os == HostOs::Windows;
        text.split(|char| char == '/' || (windows && char == '\\'))
            .filter(|part| !part.is_empty() && *part != ".")
            .map(|part| if self.os.case_insensitive() { part.to_lowercase() } else { part.into() })
            .collect()
    }
}

fn native(text: &str) -> NativePath {
    NativePath::UnixBytes(text.as_bytes().to_vec())
}

/// A lone drive component such as `c:`.
fn is_drive(parts: &[String]) -> bool {
    matches!(parts, [only] if only.len() == 2 && only.ends_with(':'))
}

/// The first reason `parent` is refused, from what is known without touching
/// the disk: the overlapped location's name (`overlap`), then the system
/// folders.
#[must_use]
pub fn parent_refusal(
    parent: &NativePath,
    overlap: Option<&str>,
    folders: &SystemFolders,
) -> Option<ProjectFolderRefusal> {
    if let Some(location) = overlap {
        return Some(ProjectFolderRefusal::OverlapsLocation { location: location.into() });
    }
    folders.refusal(parent)
}

/// `NotWritable` when a file cannot be made in `parent`, which a read-only
/// volume and a folder without write permission both refuse. A missing
/// folder is no refusal here: it is unavailable, which Apply and the picker
/// report on their own.
#[must_use]
pub fn write_refusal(parent: &Path) -> Option<ProjectFolderRefusal> {
    match tempfile::Builder::new().prefix(WRITE_CHECK_PREFIX).tempfile_in(parent) {
        Ok(_removed_on_drop) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(ProjectFolderRefusal::NotWritable),
    }
}

/// The whole guard on this host, for a parent that overlaps `overlap` (or no
/// location).
#[must_use]
pub fn here(parent: &NativePath, overlap: Option<&str>) -> Option<ProjectFolderRefusal> {
    parent_refusal(parent, overlap, &SystemFolders::current())
        .or_else(|| parent.to_path_buf().ok().and_then(|path| write_refusal(&path)))
}

impl crate::library::Library {
    /// Refuse a Project parent that overlaps a registered location, is a
    /// system folder or cannot be written (PREP-FR-22).
    ///
    /// # Errors
    /// `InvalidField` naming `parent` with the refusal's diagnostic, or the
    /// catalog's read failure.
    pub async fn check_project_parent(&self, parent: &NativePath) -> Result<(), LibraryError> {
        let overlap = self.catalog().overlapping_location(parent).await?;
        match here(parent, overlap.as_ref().map(|location| location.name.as_str())) {
            Some(refusal) => Err(LibraryError::invalid_field("parent", refusal.describe())),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
