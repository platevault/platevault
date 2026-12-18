// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings > Naming IPC (spec 071 STO-IMP-FR-07): read, save and restore the
//! per-frame-type naming templates and preview an unsaved one.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`]).
//! Every template is validated by [`Library`] before it is previewed or saved;
//! a refusal is an `invalid_input` [`platevault_core::ErrorResponse`], which
//! the editor words from the catalogue. No command touches an image file.

use std::sync::Arc;

use persistence_library::SettingsAttempt;
use platevault_core::library::Library;
use platevault_core::{
    ActivityRetry, NamingFrameType, NamingMetadata, NamingResolution, NamingTemplate,
};
use tauri::State;

use super::library::{fail, Reply};
use super::settings_activity::{record_error, ActivityEvents};

/// Every frame type's effective template beside its default.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn naming_get(library: State<'_, Arc<Library>>) -> Reply<Vec<NamingTemplate>> {
    library.naming_templates().await.map_err(fail(None))
}

/// Validate and save a frame type's template; saving the default stores nothing.
///
/// # Errors
/// `InvalidInput` for an empty or overlong template, an unknown token, path
/// traversal or a reserved name; nothing is stored.
#[tauri::command]
#[specta::specta]
pub async fn naming_save(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
    frame_type: NamingFrameType,
    template: String,
) -> Reply<NamingTemplate> {
    // No retry: the template is text the user typed, which Activity does not keep.
    let attempt = attempt("naming_save", None);
    match library.save_naming_template_recorded(frame_type, &template, &attempt).await {
        Ok((saved, row)) => {
            // Announced after the commit that holds the row.
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(saved)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(None)(error))
        }
    }
}

/// [`naming_save`], only while the frame type's stored override is still
/// `expected` (`None`: no override): the check and the write are one
/// transaction, so an Undo never overwrites a template saved since.
///
/// # Errors
/// As [`naming_save`]; `Conflict` when the stored override is not `expected`.
#[tauri::command]
#[specta::specta]
pub async fn naming_save_if(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
    frame_type: NamingFrameType,
    template: String,
    expected: Option<String>,
) -> Reply<NamingTemplate> {
    // Activity words it as the naming save it is.
    let attempt = attempt("naming_save", None);
    match library
        .save_naming_template_if_recorded(frame_type, &template, expected.as_deref(), &attempt)
        .await
    {
        Ok((saved, row)) => {
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(saved)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(None)(error))
        }
    }
}

/// Delete every override and return the per-type defaults.
///
/// # Errors
/// `PersistenceFailure` when the write cannot commit.
#[tauri::command]
#[specta::specta]
pub async fn naming_restore_defaults(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
) -> Reply<Vec<NamingTemplate>> {
    let attempt = attempt("naming_restore_defaults", Some(serde_json::json!({})));
    match library.restore_naming_defaults_recorded(&attempt).await {
        Ok((all, row)) => {
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(all)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(None)(error))
        }
    }
}

fn attempt(action: &str, retry_args: Option<serde_json::Value>) -> SettingsAttempt {
    SettingsAttempt {
        action: action.into(),
        subject_id: None,
        label: "Naming".into(),
        retry: retry_args
            .map(|args| ActivityRetry { command: action.into(), payload: args.to_string() }),
    }
}

/// Live preview of an unsaved template against `sample`, or the frame type's
/// built-in sample, naming every token left out for having no value. Stores
/// nothing.
///
/// # Errors
/// `InvalidInput`, as for [`naming_save`].
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri deserializes arguments by value
pub fn naming_preview(
    frame_type: NamingFrameType,
    template: String,
    sample: Option<NamingMetadata>,
) -> Reply<NamingResolution> {
    Library::preview_naming(frame_type, &template, sample).map_err(fail(None))
}
