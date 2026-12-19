// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Archive destinations IPC (spec 071 STO-FR-06, J28 S1/S1a): the locations
//! an archive can go to with the Default marked, and the choice of Default.
//! Both archive reviews (Wrap up and Sessions) take the destination they are
//! handed, so the Archive step preselects the Default from here and the user
//! may pick another per archive.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`]).
//! Changing the Default moves no file and starts no transfer. A refused change
//! returns the library [`platevault_core::ErrorResponse`] naming the location,
//! or the settings for a stale revision, and the saved Default stays.

use std::sync::Arc;

use persistence_library::WORKFLOW_SETTINGS_ID;
use platevault_core::library::Library;
use platevault_core::{ArchiveDestination, Revision, WorkflowSettingsRecord};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// Every location an archive can go to, the Default marked. Read-only.
///
/// # Errors
/// `PersistenceFailure` when the catalog can't be read.
#[tauri::command]
#[specta::specta]
pub async fn archive_destinations(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<ArchiveDestination>> {
    library.archive_destinations().await.map_err(fail(None))
}

/// Make `location` the Default archive destination over the workflow
/// settings' `expected_revision`, or clear it with `None`. Returns the
/// settings at their new revision.
///
/// # Errors
/// `NotFound` for an unknown location; `InvalidInput` for a retired one or
/// one that is not a Captures location; `Conflict` naming the settings for a
/// stale revision.
#[tauri::command]
#[specta::specta]
pub async fn archive_default_set(
    library: State<'_, Arc<Library>>,
    location: Option<Uuid>,
    expected_revision: Revision,
) -> Reply<WorkflowSettingsRecord> {
    library
        .set_default_archive(location, expected_revision)
        .await
        .map_err(fail(Some(location.unwrap_or(WORKFLOW_SETTINGS_ID))))
}

/// Make default (063 FR-029): make `location` the Default archive over the
/// settings' `expected_revision` and answer the Undo that puts the earlier
/// settings back while they are still at the revision this write left.
///
/// # Errors
/// As [`archive_default_set`].
#[tauri::command]
#[specta::specta]
pub async fn archive_default_make(
    library: State<'_, Arc<Library>>,
    location: Uuid,
    expected_revision: Revision,
) -> Reply<Option<platevault_core::UndoToken>> {
    library.make_default_archive(location, expected_revision).await.map_err(fail(Some(location)))
}
