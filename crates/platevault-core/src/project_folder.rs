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

use crate::library::blocking;
use crate::{
    normalise_parent, DefaultUnavailable, HostOs, LibraryError, NativePath, ProjectFolderDefault,
    ProjectFolderRefusal, WINDOWS_SYSTEM_ENV, WRITE_CHECK_PREFIX,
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
/// report on their own. A path that exists but is a file is refused even where
/// the OS reports it as not found (Windows, `ERROR_PATH_NOT_FOUND`).
#[must_use]
pub fn write_refusal(parent: &Path) -> Option<ProjectFolderRefusal> {
    match tempfile::Builder::new().prefix(WRITE_CHECK_PREFIX).tempfile_in(parent) {
        Ok(_removed_on_drop) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !parent.exists() => None,
        Err(_) => Some(ProjectFolderRefusal::NotWritable),
    }
}

/// The path the guard judges. An existing folder is canonicalised (links,
/// `..`, the macOS `/Volumes` alias, Windows short names; `dunce` keeps the
/// `\\?\` prefix off). A folder that does not exist yet is judged by its
/// text, with `..` and the Windows prefixes resolved.
///
/// # Errors
/// `UnresolvablePath` for a missing folder whose text cannot be normalised.
pub fn resolve_parent(parent: &NativePath) -> Result<NativePath, ProjectFolderRefusal> {
    let existing = parent.to_path_buf().ok().and_then(|path| dunce::canonicalize(path).ok());
    if let Some(path) = existing {
        return Ok(NativePath::from_path(&path));
    }
    normalise_parent(parent)
        .map_err(|reason| ProjectFolderRefusal::UnresolvablePath { cause: reason })
}

/// The whole guard on this host, for a parent that overlaps `overlap` (or no
/// location). It runs on the resolved path ([`resolve_parent`]) and reads the
/// disk.
#[must_use]
pub fn here(parent: &NativePath, overlap: Option<&str>) -> Option<ProjectFolderRefusal> {
    let resolved = match resolve_parent(parent) {
        Ok(resolved) => resolved,
        Err(refusal) => return Some(refusal),
    };
    parent_refusal(&resolved, overlap, &SystemFolders::current())
        .or_else(|| resolved.to_path_buf().ok().and_then(|path| write_refusal(&path)))
}

impl crate::library::Library {
    /// Refuse a Project parent that overlaps a registered location, is a
    /// system folder or cannot be written (PREP-FR-22). The overlap and the
    /// system folders are judged on the resolved path ([`resolve_parent`]).
    ///
    /// # Errors
    /// `InvalidField` naming `parent` with the refusal's diagnostic, or the
    /// catalog's read failure.
    pub async fn check_project_parent(&self, parent: &NativePath) -> Result<(), LibraryError> {
        match self.project_parent_refusal(parent).await? {
            Some(refusal) => Err(LibraryError::invalid_field("parent", refusal.describe())),
            None => Ok(()),
        }
    }

    /// The guard's verdict on `parent` as a tagged reason, for the field the
    /// user is picking in. The same judgement as [`Self::check_project_parent`],
    /// which stays the authority when the parent is saved and at Apply.
    ///
    /// # Errors
    /// The catalog's read failure.
    pub async fn project_parent_refusal(
        &self,
        parent: &NativePath,
    ) -> Result<Option<ProjectFolderRefusal>, LibraryError> {
        let chosen = parent.clone();
        let resolved = match blocking(move || Ok(resolve_parent(&chosen))).await? {
            Ok(resolved) => resolved,
            Err(refusal) => return Ok(Some(refusal)),
        };
        let overlap = self.catalog().overlapping_location(&resolved).await?;
        let named = overlap.map(|location| location.name);
        blocking(move || Ok(here(&resolved, named.as_deref()))).await
    }
}

impl crate::library::Library {
    /// The parent last saved for a Project, as the Location step's pre-fill
    /// (PREP-FR-22, PREP-AC-41): `Available` while the folder exists and
    /// passes the guard; `Unavailable` when it is gone or no longer passes,
    /// and then nothing is pre-filled and no other folder is put in its
    /// place.
    ///
    /// # Errors
    /// The catalog's read failure.
    pub async fn project_folder_default(&self) -> Result<ProjectFolderDefault, LibraryError> {
        let Some(parent) = self.catalog().project_folder_default().await? else {
            return Ok(ProjectFolderDefault::NotSet);
        };
        let overlap = self.catalog().overlapping_location(&parent).await?;
        let overlap = overlap.map(|location| location.name);
        let checked = parent.clone();
        let cause = blocking(move || Ok(default_unavailable(&checked, overlap.as_deref()))).await?;
        Ok(match cause {
            Some(cause) => ProjectFolderDefault::Unavailable { parent, cause },
            None => ProjectFolderDefault::Available { parent },
        })
    }
}

/// Why `parent` cannot be the default now, if it cannot.
fn default_unavailable(parent: &NativePath, overlap: Option<&str>) -> Option<DefaultUnavailable> {
    let is_folder = parent.to_path_buf().is_ok_and(|path| path.is_dir());
    if !is_folder {
        return Some(DefaultUnavailable::Missing);
    }
    here(parent, overlap).map(|refusal| DefaultUnavailable::Refused { refusal })
}

#[cfg(test)]
mod tests;
