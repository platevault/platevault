// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Records a refused or failed settings save for Activity (astro_plan-bsgbt,
//! J12 S5), with the command and arguments that repeat it. Recording never
//! changes the command's reply: a record that cannot be written is logged.

use persistence_library::SettingsAttempt;
use platevault_core::library::Library;
use platevault_core::{ActivityRetry, LibraryError};
use uuid::Uuid;

/// Record `result` of the settings command `action` when it is an error;
/// `args` are the command's arguments as the caller sent them.
pub(crate) async fn record_settings<T>(
    library: &Library,
    action: &str,
    subject_id: Option<Uuid>,
    label: &str,
    args: serde_json::Value,
    result: &Result<T, LibraryError>,
) {
    if result.is_ok() {
        return;
    }
    let attempt = SettingsAttempt {
        action: action.into(),
        subject_id,
        label: label.into(),
        retry: Some(ActivityRetry { command: action.into(), payload: args.to_string() }),
    };
    if let Err(error) = library.catalog().record_settings_outcome(&attempt, result).await {
        tracing::warn!(action, "could not record the settings outcome for Activity: {error}");
    }
}
