// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Handoff profile IPC (spec 069 PREP-FR-01/02): the application a Project's
//! View opens in, with its launch arguments and capability evidence.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `profiles` block. Every write names the expected revision and
//! returns the committed profile only after its transaction commits. Failures
//! follow the library [`platevault_core::ErrorResponse`] conventions, naming
//! the profile.

use std::sync::Arc;

use contracts_core::native::RevealSelection;
use platevault_core::handoff::{detect_applications, ViewLaunch, ViewLauncher};
use platevault_core::library::Library;
use platevault_core::{
    ApplyStatus, DetectedApplication, NativePath, Profile, ProfileCheck, ProfileInput, Revision,
    ViewStatus,
};
use tauri::AppHandle;
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};
use super::library_dialogs::reveal;
use super::native::TauriRevealOpener;

/// Every handoff profile by name, the detected applications among them
/// (PREP-FR-01): the list is complete whichever page reads it first.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read or written.
#[tauri::command]
#[specta::specta]
pub async fn prepare_profiles(library: State<'_, Arc<Library>>) -> Reply<Vec<Profile>> {
    let detected = detect_applications();
    library.profiles_after_detection(&detected).await.map_err(fail(None))
}

/// Record a profile with its executable, launch arguments and capability
/// evidence (D04).
///
/// # Errors
/// `InvalidInput` for a blank name, an unknown placeholder or a claim
/// without its evidence.
#[tauri::command]
#[specta::specta]
pub async fn prepare_profile_create(
    library: State<'_, Arc<Library>>,
    input: ProfileInput,
) -> Reply<Profile> {
    library.catalog().create_profile(&input).await.map_err(fail(None))
}

/// Replace a profile at `expected_revision`.
///
/// # Errors
/// As `prepare_profile_create`; `Conflict` for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn prepare_profile_update(
    library: State<'_, Arc<Library>>,
    profile_id: Uuid,
    expected_revision: Revision,
    input: ProfileInput,
) -> Reply<Profile> {
    library
        .catalog()
        .update_profile(profile_id, expected_revision, &input)
        .await
        .map_err(fail(Some(profile_id)))
}

/// Delete a profile no Project names (PREP-FR-02).
///
/// # Errors
/// `NotFound`; `Conflict` for a stale revision; `InvalidInput` on `profile`
/// while a Project's View still opens in it.
#[tauri::command]
#[specta::specta]
pub async fn prepare_profile_delete(
    library: State<'_, Arc<Library>>,
    profile_id: Uuid,
    expected_revision: Revision,
) -> Reply<()> {
    library
        .catalog()
        .delete_profile(profile_id, expected_revision)
        .await
        .map_err(fail(Some(profile_id)))
}

/// Whether a profile's executable can be started (PREP-AC-10).
///
/// # Errors
/// `NotFound` for an unknown profile.
#[tauri::command]
#[specta::specta]
pub async fn prepare_profile_check(
    library: State<'_, Arc<Library>>,
    profile_id: Uuid,
) -> Reply<ProfileCheck> {
    library.profile_check(profile_id).await.map_err(fail(Some(profile_id)))
}

/// Applications installed in the standard places (PREP-FR-01), each recorded
/// as a profile with no launch arguments unless a profile already covers it.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be written.
#[tauri::command]
#[specta::specta]
pub async fn prepare_profile_detect(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<DetectedApplication>> {
    let detected = detect_applications();
    library.catalog().record_detected_applications(&detected).await.map_err(fail(None))?;
    Ok(detected)
}

/// The desktop launch: the held executable with its arguments, detached, so
/// the application outlives `PlateVault` and its exit means nothing here.
pub(crate) struct ProcessLauncher;

impl ViewLauncher for ProcessLauncher {
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String> {
        std::fs::create_dir_all(&launch.working).map_err(|error| error.to_string())?;
        let mut child = launch
            .executable
            .command()
            .map_err(|error| error.to_string())?
            .args(&launch.args)
            .current_dir(&launch.working)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        // Reap it when it ends, off the Open request: an exited child left
        // unwaited is a zombie until PlateVault exits.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// Re-verify the applied View, then open it in the Project's application
/// (PREP-FR-10). Success means the application started; nothing about the
/// Project changes either way (RES-FR-07).
///
/// # Errors
/// `NotFound` without an applied View; `InvalidInput` on `profile` with no
/// application chosen; `SourceUnavailable` for an executable that can't
/// start; `IdentityConflict` naming the entries that changed since Apply.
#[tauri::command]
#[specta::specta]
pub async fn project_view_open(library: State<'_, Arc<Library>>, project_id: Uuid) -> Reply<()> {
    library.open_view(project_id, &ProcessLauncher).await.map_err(fail(Some(project_id)))
}

/// Whether the Project's applied View is verified, or unverified after a
/// refused Open until its bytes return or a new Apply replaces it
/// (PREP-FR-10).
///
/// # Errors
/// `NotFound` without an applied View.
#[tauri::command]
#[specta::specta]
pub async fn project_view_status(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Reply<ViewStatus> {
    library.view_status(project_id).await.map_err(fail(Some(project_id)))
}

/// The Project's latest Apply, read without its operation id so Apply details
/// survives Close and a reload; `None` when it was never applied (PREP-FR-10).
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn project_apply_latest(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Reply<Option<ApplyStatus>> {
    library.latest_apply_status(project_id).await.map_err(fail(Some(project_id)))
}

/// Show the Project's `View/` in the file manager (PREP-FR-10).
///
/// # Errors
/// `NotFound` when the Project has no View on disk; `SourceUnavailable` when
/// the file manager could not show it.
#[tauri::command]
#[specta::specta]
pub async fn project_view_reveal(
    app: AppHandle,
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Reply<RevealSelection> {
    let view: NativePath = library.view_folder(project_id).await.map_err(fail(Some(project_id)))?;
    let opener = TauriRevealOpener(app);
    tauri::async_runtime::spawn_blocking(move || reveal(&opener, &view))
        .await
        .map_err(|error| {
            platevault_core::LibraryError::SourceUnavailable(format!(
                "the reveal was interrupted: {error}"
            ))
        })
        .and_then(|revealed| revealed)
        .map_err(fail(Some(project_id)))
}
