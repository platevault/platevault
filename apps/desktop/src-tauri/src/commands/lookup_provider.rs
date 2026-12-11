// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Target lookup provider IPC (spec 064 LIB-FR-13): read and save whether
//! online lookup is on and which provider an explicit lookup asks, under a
//! revision. Registered only by the isolated rebuilt shell
//! ([`crate::library_shell`]).

use std::sync::Arc;

use persistence_library::LOOKUP_PROVIDER_ID;
use platevault_core::library::Library;
use platevault_core::{LookupSettings, LookupSettingsRecord, Revision};
use serde_json::json;
use tauri::State;

use super::library::{fail, Reply};
use super::settings_activity::{record_settings, ActivityEvents, Settings};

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
    let before = library.lookup_settings().await.ok().map(|saved| json!(saved.settings));
    let result = library.save_lookup_settings(expected_revision, &settings).await;
    let attempt = Settings {
        action: "lookup_provider_save",
        subject_id: Some(LOOKUP_PROVIDER_ID),
        label: "Target lookup",
        retry_args: Some(json!({ "settings": settings, "expectedRevision": expected_revision })),
    };
    record_settings(&library, &events, attempt, before, &result, |saved| json!(saved.settings))
        .await;
    result.map_err(fail(Some(LOOKUP_PROVIDER_ID)))
}
