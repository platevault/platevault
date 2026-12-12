// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Target lookup provider IPC (spec 064 LIB-FR-13): read and save whether
//! online lookup is on and which provider an explicit lookup asks, under a
//! revision. Registered only by the isolated rebuilt shell
//! ([`crate::library_shell`]).

use std::sync::Arc;

use persistence_library::{SettingsAttempt, LOOKUP_PROVIDER_ID};
use platevault_core::library::Library;
use platevault_core::{ActivityRetry, LookupSettings, LookupSettingsRecord, Revision};
use serde_json::json;
use tauri::State;

use super::library::{fail, Reply};
use super::settings_activity::{record_error, ActivityEvents};

/// The lookup settings at their revision; online off with CDS Sesame at
/// revision 0 while none are saved.
///
/// # Errors
/// `PersistenceFailure` when the catalog or its saved setting can't be read.
#[tauri::command]
#[specta::specta]
pub async fn lookup_provider_get(library: State<'_, Arc<Library>>) -> Reply<LookupSettingsRecord> {
    library.lookup_settings().await.map_err(fail(Some(LOOKUP_PROVIDER_ID)))
}

/// Save the lookup settings over `expected_revision`.
///
/// # Errors
/// `Conflict` for a stale revision and a retryable `PersistenceFailure` when
/// the save did not commit; nothing is stored on either.
#[tauri::command]
#[specta::specta]
pub async fn lookup_provider_save(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
    settings: LookupSettings,
    expected_revision: Revision,
) -> Reply<LookupSettingsRecord> {
    let attempt = SettingsAttempt {
        action: "lookup_provider_save".into(),
        subject_id: Some(LOOKUP_PROVIDER_ID),
        label: "Target lookup".into(),
        retry: Some(ActivityRetry {
            command: "lookup_provider_save".into(),
            payload: json!({ "settings": settings, "expectedRevision": expected_revision })
                .to_string(),
        }),
    };
    match library.save_lookup_settings_recorded(expected_revision, &settings, &attempt).await {
        Ok((saved, row)) => {
            // Announced after the commit that holds the row.
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(saved)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(Some(LOOKUP_PROVIDER_ID))(error))
        }
    }
}
