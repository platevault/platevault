// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project inputs IPC: the Sessions step and its groups (spec 065 PRJ-FR-07,
//! PRJ-FR-08, PRJ-FR-27, PRJ-FR-29, PRJ-FR-31; 066 VSEL-FR-02, VSEL-FR-10,
//! VSEL-FR-15).
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `project inputs` block. Every write names the expected Project
//! revision and returns the Project's desired state after its transaction
//! commits. No command touches a file or the View: each change reads as
//! pending until Apply. Adding sessions, making, splitting, renaming or
//! marking a group and the View step's settings run the core rules
//! (placement, distinct group folders, an absolute processing location);
//! removing or moving sessions, removing an empty group and frame choices are
//! the catalog's own edits. Group names arrive as text and the core builds the
//! validated [`platevault_core::GroupName`]; keyword names deserialize through
//! their validating constructor. Failures follow the library
//! [`platevault_core::ErrorResponse`] conventions, naming the Project.

use std::sync::Arc;

use platevault_core::layout::{group_name_keys, GroupNameKeys};
use platevault_core::library::Library;
use platevault_core::projects::{ProjectInputs, SessionToAdd};
use platevault_core::{
    FrameChoice, HoldingProject, PendingChange, ProjectDesired, ProjectViewSettings, Revision,
};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// The Sessions step: what the Project holds, the keywords in effect, each
/// group's folder and panel-map outline, the pending changes and the
/// suggestions. Read-only.
///
/// # Errors
/// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt record.
#[tauri::command]
#[specta::specta]
pub async fn project_inputs(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Reply<ProjectInputs> {
    library.project_inputs(project_id).await.map_err(fail(Some(project_id)))
}

/// The Projects that hold session `session_id`, closed ones included, by name:
/// the session page's links. One read; no per-Project inputs.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn project_holding_session(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
) -> Reply<Vec<HoldingProject>> {
    library.catalog().projects_holding_session(session_id).await.map_err(fail(Some(session_id)))
}

/// Add whole Ready sessions, each at the admission basis the user saw, into
/// `group_id` when given, else into the framing group of its rig and optics.
///
/// # Errors
/// `InvalidInput` naming every admission blocker, or for a session with no
/// confirmed rig; `Conflict` for a stale revision; `NotFound` for an unknown
/// Project, session or group.
#[tauri::command]
#[specta::specta]
pub async fn project_add_sessions(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    sessions: Vec<SessionToAdd>,
    group_id: Option<Uuid>,
) -> Reply<ProjectDesired> {
    library
        .add_project_sessions(project_id, expected_revision, &sessions, group_id)
        .await
        .map_err(fail(Some(project_id)))
}

/// Remove whole sessions with their captures; an emptied framing group goes
/// unless it carries goals. Subjects and rigs stay.
///
/// # Errors
/// `Conflict` for a stale revision; `NotFound` for an unknown Project or a
/// session it doesn't hold; `InvalidInput` for a Project that isn't open.
#[tauri::command]
#[specta::specta]
pub async fn project_remove_sessions(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    sessions: Vec<Uuid>,
) -> Reply<ProjectDesired> {
    library
        .catalog()
        .remove_project_sessions(project_id, expected_revision, &sessions)
        .await
        .map_err(fail(Some(project_id)))
}

/// Move held sessions into `group_id` of their own rig; the move survives
/// recomputation.
///
/// # Errors
/// `Conflict` for a stale revision; `NotFound` for an unknown Project, group
/// or held session; `InvalidInput` for a Project that isn't open or a group of
/// another rig.
#[tauri::command]
#[specta::specta]
pub async fn project_move_sessions(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    sessions: Vec<Uuid>,
    group_id: Uuid,
) -> Reply<ProjectDesired> {
    library
        .catalog()
        .move_project_sessions(project_id, expected_revision, &sessions, group_id)
        .await
        .map_err(fail(Some(project_id)))
}

/// Discard one of the Project's own pending changes back to the basis of
/// its installed View, as `project_inputs` listed it at `expected_revision`.
///
/// # Errors
/// `Conflict` for a stale revision; `NotFound` for an unknown Project;
/// `InvalidInput` for a Library or calibration change, a change no longer
/// pending, or a restore the Project can't take (a name now taken, a group
/// with sessions or goals, a session that can no longer join).
#[tauri::command]
#[specta::specta]
pub async fn project_discard_change(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    change: PendingChange,
) -> Reply<ProjectDesired> {
    library
        .catalog()
        .discard_project_change(project_id, expected_revision, &change)
        .await
        .map_err(fail(Some(project_id)))
}

/// Create a group named `name` on `rig_id` and move `sessions` into it.
///
/// # Errors
/// `InvalidInput` for a blank name or one sharing another group's folder;
/// otherwise as `project_move_sessions`.
#[tauri::command]
#[specta::specta]
pub async fn project_create_group(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    rig_id: Uuid,
    name: String,
    sessions: Vec<Uuid>,
) -> Reply<ProjectDesired> {
    library
        .create_project_group(project_id, expected_revision, rig_id, &name, &sessions)
        .await
        .map_err(fail(Some(project_id)))
}

/// Split `sessions` off group `group_id` into a new group of the same rig,
/// optics and framing, named `name` or by default "<Rig> · 2".
///
/// # Errors
/// `InvalidInput` for no session, a session of another group or a name
/// sharing another group's folder; `NotFound` for an unknown group.
#[tauri::command]
#[specta::specta]
pub async fn project_split_group(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    group_id: Uuid,
    sessions: Vec<Uuid>,
    name: Option<String>,
) -> Reply<ProjectDesired> {
    library
        .split_project_group(project_id, expected_revision, group_id, &sessions, name.as_deref())
        .await
        .map_err(fail(Some(project_id)))
}

/// Rename a group; its folder changes at the next Apply.
///
/// # Errors
/// `InvalidInput` for a blank name or one sharing another group's folder;
/// `Conflict` for a stale revision; `NotFound` for an unknown group.
#[tauri::command]
#[specta::specta]
pub async fn project_rename_group(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    group_id: Uuid,
    name: String,
) -> Reply<ProjectDesired> {
    library
        .rename_project_group(project_id, expected_revision, group_id, &name)
        .await
        .map_err(fail(Some(project_id)))
}

/// The keys each candidate group name is compared by (PRJ-FR-27), in the
/// order given: `None` for a name the Library would refuse (blank, a control
/// character, no folder name left, a Windows device name). A client that offers
/// a default name skips the `None` ones and the ones whose keys a group already
/// holds, so it never ports the normaliser.
///
/// # Errors
/// This read has no runtime failure; a refused name is `None`.
#[tauri::command]
#[specta::specta]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // Tauri decodes the arguments by value
pub fn project_group_name_keys(names: Vec<String>) -> Vec<Option<GroupNameKeys>> {
    names.iter().map(|name| group_name_keys(name).ok()).collect()
}

/// Mark a group a mosaic panel, or not. Marking names it `name`, or by
/// default "Panel N" from its sessions' capture name; unmarking keeps the
/// name unless one is given.
///
/// # Errors
/// `InvalidInput` for a blank name or one sharing another group's folder;
/// `NotFound` for an unknown group; `Conflict` for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn project_set_group_panel(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    group_id: Uuid,
    panel: bool,
    name: Option<String>,
) -> Reply<ProjectDesired> {
    library
        .set_project_group_panel(project_id, expected_revision, group_id, panel, name.as_deref())
        .await
        .map_err(fail(Some(project_id)))
}

/// The user's choice for held frames: exclude them from this Project, include
/// them although the Library has them Unusable, or follow the Library again.
/// Files and library quality stay.
///
/// # Errors
/// `Conflict` for a stale revision; `NotFound` for an unknown Project or a
/// capture it doesn't hold; `InvalidInput` for a Project that isn't open or
/// no capture.
#[tauri::command]
#[specta::specta]
pub async fn project_set_frames(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    capture_keys: Vec<Uuid>,
    choice: FrameChoice,
) -> Reply<ProjectDesired> {
    library
        .catalog()
        .set_project_frames(project_id, expected_revision, &capture_keys, choice)
        .await
        .map_err(fail(Some(project_id)))
}

/// Remove an empty group.
///
/// # Errors
/// `InvalidInput` for a Project that isn't open, or a group that still holds
/// sessions or goals; `Conflict` for a stale revision; `NotFound` for an
/// unknown Project or group.
#[tauri::command]
#[specta::specta]
pub async fn project_remove_group(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    group_id: Uuid,
) -> Reply<ProjectDesired> {
    library
        .catalog()
        .remove_project_group(project_id, expected_revision, group_id)
        .await
        .map_err(fail(Some(project_id)))
}

/// The Project folder default for the picker's pre-fill (PREP-FR-22).
/// Read-only.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn project_folder_default(
    library: State<'_, Arc<Library>>,
) -> Reply<platevault_core::ProjectFolderDefault> {
    library.project_folder_default().await.map_err(fail(None))
}

/// Why the guard refuses `parent` as a Project folder, or `null` when it
/// passes (PREP-FR-22). Advisory for the field; saving and Apply run the
/// same guard again and stay the authority.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn project_folder_check(
    library: State<'_, Arc<Library>>,
    parent: platevault_core::NativePath,
) -> Reply<Option<platevault_core::ProjectFolderRefusal>> {
    library.project_parent_refusal(&parent).await.map_err(fail(None))
}

/// The Link or Copy preselection and its one-word chip for `parent`
/// (PREP-FR-23). The guard runs first, so a refused folder is never probed.
/// `project_id` is `null` at New Project; `profile_id` names the application
/// (a Siril Project follows the symlink test only, PREP-FR-17).
///
/// # Errors
/// `InvalidField` naming `parent` when the guard refuses it; `NotFound` for an
/// unknown Project or profile; the OS error when `parent` cannot hold a file.
#[tauri::command]
#[specta::specta]
pub async fn project_folder_link_recommendation(
    library: State<'_, Arc<Library>>,
    project_id: Option<Uuid>,
    parent: platevault_core::NativePath,
    profile_id: Option<Uuid>,
) -> Reply<platevault_core::LinkRecommendation> {
    let siril = match profile_id {
        Some(id) => {
            library.catalog().profile(id).await.map_err(fail(project_id))?.kind
                == platevault_core::ProfileKind::Siril
        }
        None => false,
    };
    library.project_link_recommendation(project_id, &parent, siril).await.map_err(fail(project_id))
}

/// What a symlink, a junction and a hard link could do in the Project folder
/// `parent`, as reported only (PREP-AC-48): no View is built with a junction or
/// a hard link. The guard runs first, so a refused folder is never probed.
///
/// # Errors
/// `InvalidField` naming `parent` when the guard refuses it; the OS error when
/// `parent` cannot hold a file.
#[tauri::command]
#[specta::specta]
pub async fn project_folder_link_report(
    library: State<'_, Arc<Library>>,
    parent: platevault_core::NativePath,
) -> Reply<platevault_core::LinkProbe> {
    library.project_link_report(&parent).await.map_err(fail(None))
}

/// The View step's settings: the input mode, this Project's keyword names
/// (`null` uses the Settings defaults), the application the View is handed
/// to and the processing location. A mode switch reaches the View only
/// through Apply.
///
/// # Errors
/// `Conflict` for a stale revision; `NotFound` for an unknown Project or
/// application profile; `InvalidInput` for a Project that isn't open or a
/// relative processing location, which is not stored.
#[tauri::command]
#[specta::specta]
pub async fn project_set_view_settings(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    settings: ProjectViewSettings,
) -> Reply<ProjectDesired> {
    library
        .set_project_view_settings(project_id, expected_revision, &settings)
        .await
        .map_err(fail(Some(project_id)))
}

#[cfg(test)]
mod tests {
    use super::project_group_name_keys;

    #[test]
    fn group_name_keys_answer_each_name_in_order_and_refuse_the_unusable() {
        let keys = project_group_name_keys(vec![
            "Caf\u{e9} \u{b7} Framing 2".to_owned(),
            "Cafe\u{301} \u{b7} Framing 2".to_owned(),
            "CON".to_owned(),
            "   ".to_owned(),
        ]);
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0], keys[1], "NFC and NFD of one name share keys");
        assert_eq!(keys[0].as_ref().unwrap().folder_key, "cafe-framing-2");
        assert!(keys[2].is_none(), "a Windows device name is refused");
        assert!(keys[3].is_none(), "a blank name is refused");
    }
}
