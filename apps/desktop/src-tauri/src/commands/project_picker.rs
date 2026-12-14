// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Add sessions… picker IPC (spec 066 VSEL-FR-03, VSEL-FR-04).
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! next to the project inputs commands. Read-only: adding a session is
//! `project_add_sessions`.

use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::ProjectPicker;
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
