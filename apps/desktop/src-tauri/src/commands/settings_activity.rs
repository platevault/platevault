// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Records settings saves and refused Closes for Activity (astro_plan-bsgbt,
//! J10 S3, J12 S5) and announces each recorded row live as
//! [`ACTIVITY_RECORDED_EVENT`] (FR-131). The durable row comes first; the
//! event carries the row Activity will list. Recording never changes the
//! command's reply: a row that cannot be written is logged by its code only,
//! so the log never repeats what the user typed.
//!
//! shortcut: only the naming saves record their edit in the save's own
//! transaction; other settings read `before` in a transaction of its own, so
//! two windows racing on them can name a stale `before`.

use std::sync::Arc;

use persistence_library::{SettingsAttempt, SettingsOutcome};
use platevault_core::library::Library;
use platevault_core::{ActivityOperation, ActivityRetry, ActivitySubject, LibraryError};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Runtime};
use uuid::Uuid;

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

    /// Announce `row`.
    pub fn announce(&self, row: &ActivityOperation) {
        (self.0)(row);
    }
}

/// One settings save, named for Activity: the command, the settings it
/// saves and how to repeat it when refused (`None` when its arguments hold
/// text the user typed).
pub(crate) struct Settings<'a> {
    pub action: &'a str,
    pub subject_id: Option<Uuid>,
    pub label: &'a str,
    pub retry_args: Option<Value>,
}

/// Record `result` of a settings save whose value was `before`: `value`
/// gives the value a committed save left, compared with `before` so an
/// unchanged save records nothing.
pub(crate) async fn record_settings<T>(
    library: &Library,
    events: &ActivityEvents,
    settings: Settings<'_>,
    before: Option<Value>,
    result: &Result<T, LibraryError>,
    value: impl FnOnce(&T) -> Value,
) {
    let attempt = SettingsAttempt {
        action: settings.action.into(),
        subject_id: settings.subject_id,
        label: settings.label.into(),
        retry: settings.retry_args.map(|args| ActivityRetry {
            command: settings.action.into(),
            payload: args.to_string(),
        }),
    };
    let outcome = match (result, before) {
        (Ok(saved), Some(before)) => SettingsOutcome::Committed { before, after: value(saved) },
        // The value before could not be read: no edit can be named.
        (Ok(_), None) => return,
        (Err(error), _) => SettingsOutcome::Refused(error),
    };
    match library.catalog().record_settings_outcome(&attempt, outcome).await {
        Ok(Some(row)) => events.announce(&row),
        Ok(None) => {}
        Err(error) => warn_unrecorded(settings.action, &error),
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
