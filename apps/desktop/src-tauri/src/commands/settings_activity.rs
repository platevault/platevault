// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Records settings saves and refused Closes for Activity (astro_plan-bsgbt,
//! J10 S3, J12 S5) and announces each recorded row live as
//! [`ACTIVITY_RECORDED_EVENT`] (FR-131). The durable row comes first; the
//! event carries the row Activity will list. Recording never changes the
//! command's reply: a row that cannot be written is logged by its code only,
//! so the log never repeats what the user typed.
//!
//! A committed edit is recorded in the save's own transaction by the save
//! itself (naming, Target lookup); this module records refusals and failed
//! saves, which have no transaction of their own to share.

use std::sync::Arc;

use persistence_library::{SettingsAttempt, SettingsOutcome};
use platevault_core::library::Library;
use platevault_core::{ActivityOperation, ActivitySubject, LibraryError};
use tauri::{AppHandle, Emitter, Runtime};

/// The event every new Activity row is announced as; its payload is the row.
pub const ACTIVITY_RECORDED_EVENT: &str = "activity_recorded";

type Notify = Arc<dyn Fn(&ActivityOperation) + Send + Sync>;

/// Where the shell announces each Activity row it records.
pub struct ActivityEvents(Notify);

impl ActivityEvents {
    /// Rows `app` emits as [`ACTIVITY_RECORDED_EVENT`]; a row it can't
    /// deliver is logged, and the command's reply stands.
    #[must_use]
    pub fn emitting<R: Runtime>(app: AppHandle<R>) -> Self {
        Self(Arc::new(move |row| {
            if let Err(error) = app.emit(ACTIVITY_RECORDED_EVENT, row) {
                tracing::error!(row = %row.id, %error, "activity recorded event not delivered");
            }
        }))
    }

    /// The announcer the catalog calls after each audited settings save
    /// commits (`Catalog::on_settings_edit`).
    #[must_use]
    pub fn sink(&self) -> Notify {
        Arc::clone(&self.0)
    }

    /// Announce `row`.
    pub fn announce(&self, row: &ActivityOperation) {
        (self.0)(row);
    }
}

/// Record `error` of `action` on `subject` for Activity, with no retry.
pub(crate) async fn record_refusal(
    library: &Library,
    events: &ActivityEvents,
    action: &str,
    subject: ActivitySubject,
    error: &LibraryError,
) {
    match library.catalog().record_refusal(action, subject, None, error).await {
        Ok(row) => events.announce(&row),
        Err(record_error) => warn_unrecorded(action, &record_error),
    }
}

fn warn_unrecorded(action: &str, error: &LibraryError) {
    tracing::warn!(action, code = error.code().as_str(), "could not record Activity");
}

/// Record `error`, a refused or failed save of `attempt`, and announce the row.
pub(crate) async fn record_error(
    library: &Library,
    events: &ActivityEvents,
    attempt: &SettingsAttempt,
    error: &LibraryError,
) {
    match library.catalog().record_settings_outcome(attempt, SettingsOutcome::Refused(error)).await
    {
        Ok(Some(row)) => events.announce(&row),
        Ok(None) => {}
        Err(record_error) => warn_unrecorded(&attempt.action, &record_error),
    }
}
