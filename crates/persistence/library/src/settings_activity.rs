// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Refused and failed settings saves, recorded for Activity (astro_plan-bsgbt,
//! J12 S5). A settings command hands its save's result here: an error becomes
//! one `activity_records` row naming the settings, the error as its reason and
//! the command that repeats it; a save that committed records nothing.
//!
//! shortcut: a committed edit is not recorded, because `activity_records`
//! only admits refusals and failed saves; recording edits needs a new kind
//! (a schema change), tracked on the bead.

use platevault_model::{
    ActivityOperation, ActivityRecordInput, ActivityRecordKind, ActivityRetry, ActivitySubject,
    LibraryError,
};
use uuid::Uuid;

use super::{Catalog, Result};

/// The subject kind every settings record carries.
pub const SETTINGS_SUBJECT: &str = "settings";

/// One settings save, as Activity names it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsAttempt {
    /// The command that was attempted, such as `naming_save`.
    pub action: String,
    /// The settings' identity, when they have one.
    pub subject_id: Option<Uuid>,
    /// Display text only, such as the pane's name.
    pub label: String,
    pub retry: Option<ActivityRetry>,
}

impl Catalog {
    /// Record `result` of a settings save when it is an error: a save that
    /// did not commit is a failed save, any other error a refusal. Returns the
    /// Activity row, or `None` for a save that committed.
    ///
    /// # Errors
    /// As [`Catalog::record_activity`].
    pub async fn record_settings_outcome<T>(
        &self,
        attempt: &SettingsAttempt,
        result: &std::result::Result<T, LibraryError>,
    ) -> Result<Option<ActivityOperation>> {
        let Err(error) = result else { return Ok(None) };
        let kind = match error {
            LibraryError::PersistenceFailure(_) => ActivityRecordKind::FailedSave,
            _ => ActivityRecordKind::Refusal,
        };
        let input = ActivityRecordInput {
            kind,
            operation: attempt.action.clone(),
            subject: ActivitySubject {
                kind: SETTINGS_SUBJECT.into(),
                id: attempt.subject_id,
                label: attempt.label.clone(),
            },
            reason: error.to_string(),
            retry: attempt.retry.clone(),
        };
        self.record_activity(&input).await.map(Some)
    }
}
