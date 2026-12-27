// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Add sessions… picker IPC (spec 066 VSEL-FR-03, VSEL-FR-04).
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! next to the project inputs commands. `project_session_picker` is read-only:
//! adding a session is `project_add_sessions`, and adding sessions whose rig
//! is only suggested is `project_confirm_and_add_sessions`.

use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{ConfirmAndAdded, ProjectPicker, Revision};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// The Ready sessions the Project could take, its suggestions first, each
/// with its match reason, blockers, field of view and provenance, separation,
/// overlap and the group an add would put it in. Read-only.
///
/// # Errors
/// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt record.
#[tauri::command]
#[specta::specta]
pub async fn project_session_picker(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Reply<ProjectPicker> {
    library.project_session_picker(project_id).await.map_err(fail(Some(project_id)))
}

/// Confirm the suggested rig of each session, then add them to the Project:
/// the picker's `confirmable` sessions in one step (rc.4 F-26).
///
/// # Errors
/// `Conflict` for a stale Project revision; `InvalidInput` for a session that
/// is no longer one step from the Project, or naming an admission blocker;
/// `NotFound` for an unknown Project or session.
#[tauri::command]
#[specta::specta]
pub async fn project_confirm_and_add_sessions(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    expected_revision: Revision,
    sessions: Vec<Uuid>,
) -> Reply<ConfirmAndAdded> {
    library
        .confirm_and_add_project_sessions(project_id, expected_revision, &sessions)
        .await
        .map_err(fail(Some(project_id)))
}
