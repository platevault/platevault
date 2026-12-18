// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library workflow settings IPC (D-W114): read and save the settings
//! document whole under its revision. It holds the framing margins,
//! calibration matching thresholds, group keywords and default View mode
//! (LIB-FR-04, PRJ-FR-31, CAL-FR-20/21, PREP-FR-04), the calibration
//! settings (CAL-FR-15, J36 S8). The Moon-avoidance curves are the
//! library's planning criteria (D-W175, `planning_save_library_criteria`);
//! a save naming `moonAvoidance` is refused.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`]).
//! A refused save returns its [`platevault_core::ErrorResponse`] naming
//! [`WORKFLOW_SETTINGS_ID`], and the last saved settings stay in effect.

use std::sync::Arc;

use persistence_library::{SettingsAttempt, WORKFLOW_SETTINGS_ID};
use platevault_core::library::Library;
use platevault_core::{LibraryError, Revision, WorkflowSettings, WorkflowSettingsRecord};
use tauri::State;

use super::library::{fail, Reply};
use super::plan_criteria::wire::Raw;
use super::settings_activity::{record_error, ActivityEvents};

/// The key the document no longer carries (plan criteria contract v4,
/// Migration): the library's planning criteria hold the Moon curves.
const RETIRED_MOON: &str = "moonAvoidance";

/// The workflow settings at their revision; the defaults at revision 0
/// while none are saved.
///
/// # Errors
/// `PersistenceFailure` when the catalog or its recorded settings can't be
/// read.
#[tauri::command]
#[specta::specta]
pub async fn workflow_settings_get(
    library: State<'_, Arc<Library>>,
) -> Reply<WorkflowSettingsRecord> {
    library.workflow_settings().await.map_err(fail(Some(WORKFLOW_SETTINGS_ID)))
}

/// Save the whole settings document over `expected_revision`.
///
/// # Errors
/// `InvalidInput` for an invalid setting or a document carrying
/// `moonAvoidance`, `Conflict` for a stale revision and a retryable
/// `PersistenceFailure` when the save did not commit; nothing is stored on
/// any of them.
#[tauri::command]
#[specta::specta]
pub async fn workflow_settings_save(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
    settings: Raw<WorkflowSettings, WorkflowSettings>,
    expected_revision: Revision,
) -> Reply<WorkflowSettingsRecord> {
    // No retry: the document holds group keywords the user typed, which
    // Activity does not keep.
    let attempt = SettingsAttempt {
        action: "workflow_settings_save".into(),
        subject_id: Some(WORKFLOW_SETTINGS_ID),
        label: "Workflow settings".into(),
        retry: None,
    };
    let saved = match decode(settings) {
        Ok(decoded) => {
            library.save_workflow_settings_recorded(expected_revision, &decoded, &attempt).await
        }
        Err(error) => Err(error),
    };
    match saved {
        Ok((record, row)) => {
            // Announced after the commit that holds the row.
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(record)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(Some(WORKFLOW_SETTINGS_ID))(error))
        }
    }
}

/// [`workflow_settings_save`] that answers its Undo (063 FR-029): the
/// settings it replaced go back while they are still at the revision this
/// save left; `None` when it changed nothing.
///
/// # Errors
/// As [`workflow_settings_save`].
#[tauri::command]
#[specta::specta]
pub async fn workflow_settings_save_undoable(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
    settings: Raw<WorkflowSettings, WorkflowSettings>,
    expected_revision: Revision,
) -> Reply<Option<platevault_core::UndoToken>> {
    let attempt = SettingsAttempt {
        action: "workflow_settings_save".into(),
        subject_id: Some(WORKFLOW_SETTINGS_ID),
        label: "Workflow settings".into(),
        retry: None,
    };
    let saved = match decode(settings) {
        Ok(decoded) => {
            library.save_workflow_settings_undoable(expected_revision, &decoded, &attempt).await
        }
        Err(error) => Err(error),
    };
    match saved {
        Ok((undo, row)) => {
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(undo)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(Some(WORKFLOW_SETTINGS_ID))(error))
        }
    }
}

fn decode(
    settings: Raw<WorkflowSettings, WorkflowSettings>,
) -> Result<WorkflowSettings, LibraryError> {
    if settings.has_key(RETIRED_MOON) {
        return Err(LibraryError::invalid_field(
            RETIRED_MOON,
            "the Moon curves are the library planning criteria",
        ));
    }
    settings.decode("settings")
}
