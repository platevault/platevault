// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Handoff: the application a Project's View opens in (spec 069 PREP-FR-01,
//! PREP-FR-02, PREP-FR-10, PREP-AC-10, PREP-AC-15; RES-FR-07; D19).
//!
//! [`Library::profile_check`] says whether a profile's executable can run.
//! [`detect_applications`] finds installed applications in standard places.
//! [`Library::open_view`] re-verifies every entry of the applied View against
//! its Apply snapshot and only then hands the View to the profile's
//! application. A launch is never a success signal for processing and changes
//! no Project state, so a failed launch leaves the Project as it was.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::apply::files;
use crate::layout::{self, VIEW_FOLDER};
use crate::library::{blocking, Library};
use crate::{
    DetectedApplication, EntryPlacement, EntrySource, ExecutableStatus, LibraryError, NativePath,
    ProfileCheck, ProfileKind,
};

/// What an application is started with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewLaunch {
    pub profile_id: Uuid,
    pub executable: PathBuf,
    /// One entry per launch argument, `{view}` already replaced.
    pub args: Vec<String>,
    pub view: PathBuf,
}

/// The OS launch the shells supply; tests supply a fake.
pub trait ViewLauncher: Send + Sync {
    /// Start the application and return once it is started, not when it ends.
    ///
    /// # Errors
    /// The OS failure message.
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String>;
}

/// How many changed entries a refusal names; the rest are counted.
const NAMED: usize = 5;

fn executable_status(executable: Option<&NativePath>) -> ExecutableStatus {
    let Some(executable) = executable else { return ExecutableStatus::NotConfigured };
    let Ok(path) = executable.to_path_buf() else { return ExecutableStatus::Missing };
    match fs::metadata(&path) {
        Err(_) => ExecutableStatus::Missing,
        Ok(meta) if !meta.is_file() => ExecutableStatus::NotAFile,
        Ok(meta) if !runnable(&meta) => ExecutableStatus::NotExecutable,
        Ok(_) => ExecutableStatus::Ready,
    }
}

#[cfg(unix)]
fn runnable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

// shortcut: Windows has no execute bit; a file there is taken as runnable and
// a failed start surfaces at launch. Upgrade when Open needs a pre-flight.
#[cfg(not(unix))]
fn runnable(_meta: &fs::Metadata) -> bool {
    true
}

/// The id a manifest entry's original is found by in the catalog's sources.
fn source_id(source: &EntrySource) -> Uuid {
    match source {
        EntrySource::Light { asset_id, .. } | EntrySource::CalibrationFrame { asset_id, .. } => {
            *asset_id
        }
        EntrySource::Master { master_id, .. } => *master_id,
    }
}

impl Library {
    /// Whether profile `id`'s executable can be started (PREP-AC-10).
    ///
    /// # Errors
    /// `NotFound` for an unknown profile.
    pub async fn profile_check(&self, id: Uuid) -> Result<ProfileCheck, LibraryError> {
        let profile = self.catalog().profile(id).await?;
        let executable = profile.executable;
        let status = blocking(move || Ok(executable_status(executable.as_ref()))).await?;
        Ok(ProfileCheck { profile_id: id, executable: status })
    }

    /// The launch Open would make, once it has proven what the application
    /// will read: each symlink is still the one Apply wrote and its original
    /// still holds its snapshot, each copy still holds the bytes it was
    /// proven to hold, by digest (PREP-FR-10, PREP-AC-15, D19).
    ///
    /// # Errors
    /// `NotFound` without an applied View; `InvalidInput` on field `profile`
    /// with no application chosen; `SourceUnavailable` for an executable that
    /// can't run; `IdentityConflict` naming the entries that changed or whose
    /// original is offline, with nothing launched.
    pub async fn verify_view_launch(&self, project_id: Uuid) -> Result<ViewLaunch, LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        let Some(installed) = inputs.installed.clone() else {
            return Err(LibraryError::NotFound("the Project has no applied View".into())
                .concerning(project_id));
        };
        let Some(profile) = inputs.profile.clone() else {
            return Err(LibraryError::invalid_field("profile", "no application is chosen")
                .concerning(project_id));
        };
        let status = executable_status(profile.executable.as_ref());
        let Some(executable) =
            profile.executable.as_ref().filter(|_| status == ExecutableStatus::Ready)
        else {
            return Err(LibraryError::SourceUnavailable(format!(
                "{} can't be started: its executable is {}",
                profile.name,
                match status {
                    ExecutableStatus::NotConfigured => "not chosen",
                    ExecutableStatus::Missing => "missing",
                    ExecutableStatus::NotAFile => "not a file",
                    ExecutableStatus::NotExecutable => "not executable",
                    ExecutableStatus::Ready => "ready",
                }
            ))
            .concerning(profile.id));
        };
        let executable = executable.to_path_buf()?;
        let view = layout::project_folder(
            &inputs
                .parent
                .as_ref()
                .ok_or_else(|| {
                    LibraryError::InvalidInput("no processing location is chosen".into())
                })?
                .to_path_buf()?,
            &inputs.name,
        )?
        .join(VIEW_FOLDER);

        let originals: Vec<_> = installed
            .entries
            .iter()
            .filter(|entry| entry.placement == EntryPlacement::Symlink)
            .map(|entry| {
                let id = source_id(&entry.source);
                let root = inputs
                    .sources
                    .get(&id)
                    .and_then(|source| inputs.locations.get(&source.location_id))
                    .and_then(|location| location.path.to_path_buf().ok());
                let path =
                    inputs.sources.get(&id).and_then(|source| source.path.to_path_buf().ok());
                (id, root, path, entry.clone())
            })
            .collect();
        let entries = installed.entries.clone();
        let check_view = view.clone();
        let drift = blocking(move || Ok(drift(&check_view, &entries, &originals))).await?;
        if !drift.is_empty() {
            let named = drift.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
            let more = drift.len().saturating_sub(NAMED);
            let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
            return Err(LibraryError::IdentityConflict(format!(
                "{} entries changed since Apply: {named}{tail}",
                drift.len()
            ))
            .concerning(project_id));
        }
        Ok(ViewLaunch {
            profile_id: profile.id,
            executable,
            args: profile.launch_args(&view.to_string_lossy()),
            view,
        })
    }

    /// Verify the applied View, then hand it to the profile's application.
    /// Success means the application started; it is never a statement about
    /// processing (RES-FR-07), and no Project state changes either way.
    ///
    /// # Errors
    /// As [`Self::verify_view_launch`]; `SourceUnavailable` when the OS
    /// refuses the launch.
    pub async fn open_view(
        &self,
        project_id: Uuid,
        launcher: &dyn ViewLauncher,
    ) -> Result<(), LibraryError> {
        let launch = self.verify_view_launch(project_id).await?;
        launcher.launch(&launch).map_err(|error| {
            LibraryError::SourceUnavailable(format!(
                "{} did not start: {error}",
                launch.executable.display()
            ))
            .concerning(launch.profile_id)
        })
    }

    /// The Project's `View/` folder, for Reveal View.
    ///
    /// # Errors
    /// `NotFound` when the Project has no View on disk.
    pub async fn view_folder(&self, project_id: Uuid) -> Result<NativePath, LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        let parent = inputs
            .parent
            .as_ref()
            .ok_or_else(|| LibraryError::NotFound("no processing location is chosen".into()))?;
        let view = layout::project_folder(&parent.to_path_buf()?, &inputs.name)?.join(VIEW_FOLDER);
        if !view.is_dir() {
            return Err(LibraryError::NotFound("the Project has no View on disk".into())
                .concerning(project_id));
        }
        Ok(NativePath::from_path(&view))
    }
}

/// The entries the application would read that no longer match their Apply
/// snapshot, by View-relative path.
fn drift(
    view: &Path,
    entries: &[crate::ManifestEntry],
    originals: &[(Uuid, Option<PathBuf>, Option<PathBuf>, crate::ManifestEntry)],
) -> Vec<String> {
    let mut changed = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in entries {
        let Ok(relative) = entry.path.relative_path() else { continue };
        let path = view.join(&relative);
        let holds = match entry.placement {
            EntryPlacement::Symlink => {
                entry.written.as_ref().is_some_and(|written| files::holds_link(&path, written))
            }
            EntryPlacement::Copy | EntryPlacement::Clone => files::holds_placed_copy(&path, entry),
        };
        if !holds {
            changed.push(relative.display().to_string());
        }
    }
    for (id, root, path, entry) in originals {
        if !seen.insert(*id) {
            continue;
        }
        let proven = match (root, path) {
            (Some(root), Some(path)) => {
                files::snapshot(root, path, &entry.source_fingerprint, Some(&entry.source_sha256))
                    .is_ok()
            }
            _ => false,
        };
        if !proven {
            let relative = entry.path.relative_path().map(|p| p.display().to_string());
            changed.push(relative.unwrap_or_default());
        }
    }
    changed
}

/// The applications this machine is known to install in standard places.
/// A candidate is one name, kind and path; only those whose file exists and
/// can run are returned.
const CANDIDATES: &[(&str, ProfileKind, &str)] = &[
    ("PixInsight", ProfileKind::Wbpp, "/opt/PixInsight/bin/PixInsight"),
    ("PixInsight", ProfileKind::Wbpp, "/Applications/PixInsight.app/Contents/MacOS/PixInsight"),
    ("PixInsight", ProfileKind::Wbpp, r"C:\Program Files\PixInsight\bin\PixInsight.exe"),
    ("Siril", ProfileKind::Siril, "/usr/bin/siril"),
    ("Siril", ProfileKind::Siril, "/usr/local/bin/siril"),
    ("Siril", ProfileKind::Siril, "/snap/bin/siril"),
    ("Siril", ProfileKind::Siril, "/Applications/Siril.app/Contents/MacOS/siril"),
    ("Siril", ProfileKind::Siril, r"C:\Program Files\SiriL\bin\siril.exe"),
    (
        "SETI Astro Suite Pro",
        ProfileKind::Seti,
        "/Applications/SetiAstroSuitePro.app/Contents/MacOS/SetiAstroSuitePro",
    ),
    (
        "SETI Astro Suite Pro",
        ProfileKind::Seti,
        r"C:\Program Files\SetiAstroSuitePro\SetiAstroSuitePro.exe",
    ),
];

/// Installed applications from the standard places (PREP-FR-01), one per
/// name. shortcut: fixed paths only, no Windows registry or macOS bundle
/// search; upgrade when a user reports an install outside them.
#[must_use]
pub fn detect_applications() -> Vec<DetectedApplication> {
    detect_in(CANDIDATES)
}

fn detect_in(candidates: &[(&str, ProfileKind, &str)]) -> Vec<DetectedApplication> {
    let mut found: Vec<DetectedApplication> = Vec::new();
    for (name, kind, path) in candidates {
        let path = Path::new(path);
        let present = fs::metadata(path).is_ok_and(|meta| meta.is_file() && runnable(&meta));
        if present && !found.iter().any(|app| app.name == *name) {
            found.push(DetectedApplication {
                name: (*name).to_owned(),
                kind: *kind,
                executable: NativePath::from_path(path),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn an_executable_is_ready_only_when_a_runnable_file() {
        let dir = tempfile::tempdir().unwrap();
        let native = |path: &Path| Some(NativePath::from_path(path));
        let ready = script(dir.path(), "siril", 0o755);
        let plain = script(dir.path(), "notes", 0o644);
        assert_eq!(executable_status(None), ExecutableStatus::NotConfigured);
        assert_eq!(executable_status(native(&ready).as_ref()), ExecutableStatus::Ready);
        assert_eq!(executable_status(native(&plain).as_ref()), ExecutableStatus::NotExecutable);
        assert_eq!(executable_status(native(dir.path()).as_ref()), ExecutableStatus::NotAFile);
        assert_eq!(
            executable_status(native(&dir.path().join("gone")).as_ref()),
            ExecutableStatus::Missing
        );
    }

    #[cfg(unix)]
    #[test]
    fn detection_lists_each_present_runnable_application_once() {
        let dir = tempfile::tempdir().unwrap();
        let first = script(dir.path(), "siril-a", 0o755);
        let second = script(dir.path(), "siril-b", 0o755);
        let plain = script(dir.path(), "pi", 0o644);
        let (first, second, plain) = (
            first.to_str().unwrap().to_owned(),
            second.to_str().unwrap().to_owned(),
            plain.to_str().unwrap().to_owned(),
        );
        let found = detect_in(&[
            ("PixInsight", ProfileKind::Wbpp, &plain),
            ("Siril", ProfileKind::Siril, &first),
            ("Siril", ProfileKind::Siril, &second),
            ("SETI", ProfileKind::Seti, "/nowhere/seti"),
        ]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].executable, NativePath::from_path(Path::new(&first)));
    }
}
