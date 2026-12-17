// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override planning criteria IPC (D-W175,
//! `specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md` v4.1,
//! Commands, New).
//!
//! Registered only by the rebuilt shell ([`crate::library_shell`]). Every save
//! names the expected revision, validates every field before anything is
//! stored, and returns the committed record. A library Conflict names
//! [`LIBRARY_CRITERIA_ID`]; a Project override Conflict names the Project.
//! Arguments and replies take their v4.1 wire shape from [`wire`].

pub(crate) mod wire;

use std::sync::Arc;

use persistence_library::LIBRARY_CRITERIA_ID;
use platevault_core::library::Library;
use platevault_core::Revision;
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};
use wire::{ts, Raw, Wired};

type LibraryReply = Reply<Wired<wire::LibraryCriteria, ts::LibraryCriteria>>;
type ProjectReply = Reply<Wired<wire::ProjectCriteria, ts::ProjectCriteria>>;

/// The library's planning criteria at their revision. A catalog always holds
/// them: they are seeded at revision 1.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn planning_library_criteria(library: State<'_, Arc<Library>>) -> LibraryReply {
    let read = library.catalog().library_plan_criteria().await;
    read.map(Wired::new).map_err(fail(Some(LIBRARY_CRITERIA_ID)))
}

/// Save the library's criteria over `expected_revision`.
///
/// # Errors
/// `InvalidInput` naming the field; `Conflict` for a stale revision. Nothing
/// is stored on either.
#[tauri::command]
#[specta::specta]
pub async fn planning_save_library_criteria(
    library: State<'_, Arc<Library>>,
    criteria: Raw<wire::Values, ts::Values>,
    expected_revision: Revision,
) -> LibraryReply {
    let criteria = criteria.decode("criteria").map_err(fail(Some(LIBRARY_CRITERIA_ID)))?.into();
    library
        .catalog()
        .save_library_plan_criteria(expected_revision, &criteria)
        .await
        .map(Wired::new)
        .map_err(fail(Some(LIBRARY_CRITERIA_ID)))
}

/// Restore the seed (30°, astronomical, the spec 047 Moon curves, 60 min)
/// over `expected_revision`, at the next revision.
///
/// # Errors
/// `Conflict` for a stale revision; nothing is stored.
#[tauri::command]
#[specta::specta]
pub async fn planning_reset_library_criteria(
    library: State<'_, Arc<Library>>,
    expected_revision: Revision,
) -> LibraryReply {
    library
        .catalog()
        .reset_library_plan_criteria(expected_revision)
        .await
        .map(Wired::new)
        .map_err(fail(Some(LIBRARY_CRITERIA_ID)))
}

/// A Project's override, its own revision (0 until the first save) and its
/// effective criteria with each field's source.
///
/// # Errors
/// `NotFound` for an unknown Project; `PersistenceFailure`.
#[tauri::command]
#[specta::specta]
pub async fn project_plan_criteria(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> ProjectReply {
    let read = library.catalog().project_plan_criteria(project_id).await;
    read.map(Wired::new).map_err(fail(Some(project_id)))
}

/// Replace a Project's whole override over its `expected_revision`
/// (contract v4.1, Override save). The save is a full replace, not a patch:
/// `minAltitudeDeg`, `darkness` or `minDurationMinutes` sent as `null` or
/// left out inherits the library value from then on, so a stored value is
/// kept only by sending it again; a band left out of `moon` inherits too.
/// `moon` itself is required. The override is decoded before anything is
/// replaced, so an unknown band or field is refused and the stored override
/// stays.
///
/// # Errors
/// `NotFound` for an unknown Project; `InvalidInput` naming the field
/// (`moon.Ha.widthDays`, `moon.Oiii` for an unknown band, `moon` when it is
/// missing), or `projectId` for a Closed or Archived Project;
/// `Conflict` for a stale override revision. Nothing is stored on failure.
#[tauri::command]
#[specta::specta]
pub async fn project_save_plan_criteria(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    r#override: Raw<wire::Override, ts::Override>,
    expected_revision: Revision,
) -> ProjectReply {
    let r#override = r#override.decode("override").map_err(fail(Some(project_id)))?.into();
    library
        .catalog()
        .save_project_plan_criteria(project_id, expected_revision, &r#override)
        .await
        .map(Wired::new)
        .map_err(fail(Some(project_id)))
}
