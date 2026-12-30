// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings saves and other refusals recorded for Activity (astro_plan-bsgbt,
//! J12 S5, J13 S6, FR-130, FR-133).
//!
//! In the library catalog Activity's one durable record of these is
//! `activity_records` (refusals, failed saves and committed edits), read by
//! [`Catalog::activity_operations`]; the catalog has no `audit_log_entry`
//! table, which belongs to the legacy shell. Each outcome is one row.
//!
//! A refusal's reason is its error's stable code (`invalid_input`,
//! `conflict`, ...), which the desktop catalogues word as
//! `err_library_<code>`: the English diagnostic can echo what the user typed
//! (an unknown naming token, a refused path), so it is never stored.

use platevault_model::{
    ActivityChange, ActivityOperation, ActivityRecordInput, ActivityRecordKind, ActivityRetry,
    ActivitySubject, LibraryError, LibraryErrorCode, NamingFrameType,
};
use serde_json::Value;
use sqlx::sqlite::SqliteConnection;
use uuid::Uuid;

use super::activity_feed::RECORD_ACTOR;
use super::naming::{clear_overrides, read_overrides, write_override};
use super::undo::{Preimage, Undo};
use super::{now, Catalog, Result};

/// The subject kind every settings record carries.
pub const SETTINGS_SUBJECT: &str = "settings";

/// How one audited settings save is named in Activity ([`super::settings_audit`]).
#[derive(Clone, Copy, Debug)]
pub struct Audit {
    /// The operation the edit row records, such as `planning_site_save`.
    pub action: &'static str,
    /// Display text only, such as the pane's name.
    pub label: &'static str,
}

/// What the catalog tells of each settings edit an audited save committed.
pub type EditSink = std::sync::Arc<dyn Fn(&ActivityOperation) + Send + Sync>;

impl Catalog {
    /// Announce every settings edit an audited save commits, after its commit,
    /// to `sink`. Set once; a second call is ignored.
    pub fn on_settings_edit(&self, sink: EditSink) {
        let _ = self.edit_sink.set(sink);
    }

    pub(crate) fn announce_edit(&self, row: Option<&ActivityOperation>) {
        if let (Some(sink), Some(row)) = (self.edit_sink.get(), row) {
            sink(row);
        }
    }
}

/// One settings save, as Activity names it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsAttempt {
    /// The command that was attempted, such as `naming_save`.
    pub action: String,
    /// The settings' identity, when they have one.
    pub subject_id: Option<Uuid>,
    /// Display text only, such as the pane's name.
    pub label: String,
    /// How to repeat a refused save; `None` when its arguments hold text the
    /// user typed, which Activity does not keep.
    pub retry: Option<ActivityRetry>,
}

/// What a settings save did.
#[derive(Debug)]
pub enum SettingsOutcome<'a> {
    /// The save committed: the settings' value before and after it.
    Committed { before: Value, after: Value },
    /// The save returned this error.
    Refused(&'a LibraryError),
}

impl Catalog {
    /// Record a settings save's outcome: a committed save that changed the
    /// value is one settings edit, a committed save that left it as it was
    /// records nothing, and an error is one refusal or failed save.
    ///
    /// # Errors
    /// As [`Catalog::record_activity`]; `PersistenceFailure` when the edit
    /// cannot be written.
    pub async fn record_settings_outcome(
        &self,
        attempt: &SettingsAttempt,
        outcome: SettingsOutcome<'_>,
    ) -> Result<Option<ActivityOperation>> {
        let subject = ActivitySubject {
            kind: SETTINGS_SUBJECT.into(),
            id: attempt.subject_id,
            label: attempt.label.clone(),
        };
        match outcome {
            SettingsOutcome::Refused(error) => self
                .record_refusal(&attempt.action, subject, attempt.retry.clone(), error)
                .await
                .map(Some),
            SettingsOutcome::Committed { before, after } if before == after => Ok(None),
            SettingsOutcome::Committed { before, after } => {
                let change =
                    ActivityChange { before: before.to_string(), after: after.to_string() };
                self.record_settings_edit(&attempt.action, subject, change).await.map(Some)
            }
        }
    }

    /// Record `error` of `action` on `subject` for Activity: a save that did
    /// not commit is a failed save, any other error a refusal. The reason is
    /// the error's code, never its text.
    ///
    /// # Errors
    /// As [`Catalog::record_activity`].
    pub async fn record_refusal(
        &self,
        action: &str,
        subject: ActivitySubject,
        retry: Option<ActivityRetry>,
        error: &LibraryError,
    ) -> Result<ActivityOperation> {
        let code = error.code();
        let kind = if code == LibraryErrorCode::PersistenceFailure {
            ActivityRecordKind::FailedSave
        } else {
            ActivityRecordKind::Refusal
        };
        let input = ActivityRecordInput {
            kind,
            operation: action.into(),
            subject,
            reason: code.as_str().into(),
            retry,
        };
        self.record_activity(&input).await
    }

    async fn record_settings_edit(
        &self,
        action: &str,
        subject: ActivitySubject,
        change: ActivityChange,
    ) -> Result<ActivityOperation> {
        let row =
            write_txn!(self, |conn| insert_settings_edit(conn, action, subject, change).await?);
        Ok(row)
    }

    /// Change the naming overrides and record the edit in one writer
    /// transaction: `frame_type` set to `template` (`None` deletes it), or
    /// every override deleted when `frame_type` is `None`. `render` gives the
    /// value Activity names from the overrides in force. The overrides are
    /// read inside the transaction, so each of two racing saves records its
    /// own before and after; an edit that cannot be recorded is not saved. A
    /// save that leaves the value as it was records nothing.
    ///
    /// The caller announces the returned row after this commit.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write or the record cannot commit;
    /// nothing is stored then.
    pub async fn save_naming_recorded(
        &self,
        change: NamingChange<'_>,
        attempt: &SettingsAttempt,
        render: impl Fn(&[(NamingFrameType, String)]) -> Value + Send,
    ) -> Result<(Option<ActivityOperation>, Option<Undo>)> {
        let subject = ActivitySubject {
            kind: SETTINGS_SUBJECT.into(),
            id: attempt.subject_id,
            label: attempt.label.clone(),
        };
        let saved = write_txn!(self, |conn| {
            let before = read_overrides(conn).await?;
            let stored_before = |frame_type: NamingFrameType| {
                before.iter().find(|(held, _)| *held == frame_type).map(|(_, t)| t.clone())
            };
            let undo = match change {
                NamingChange::Set(frame_type, template) => {
                    let replaced = stored_before(frame_type);
                    let after = write_override(conn, frame_type, template).await?;
                    // Undo only for a change: a save of the value already stored offers none.
                    (replaced.as_deref() != template).then_some(Undo {
                        preimage: Preimage::Naming { frame_type, stored: replaced },
                        after,
                    })
                }
                NamingChange::ClearAll => {
                    clear_overrides(conn).await?;
                    None
                }
            };
            let after = read_overrides(conn).await?;
            let (before, after) = (render(&before), render(&after));
            let row = if before == after {
                None
            } else {
                let change =
                    ActivityChange { before: before.to_string(), after: after.to_string() };
                Some(insert_settings_edit(conn, &attempt.action, subject, change).await?)
            };
            (row, undo)
        });
        Ok(saved)
    }
}

/// A change to the naming overrides.
#[derive(Clone, Copy, Debug)]
pub enum NamingChange<'a> {
    /// Store a frame type's override, or delete it with `None`.
    Set(NamingFrameType, Option<&'a str>),
    /// Delete every override.
    ClearAll,
}

pub async fn insert_settings_edit(
    conn: &mut SqliteConnection,
    action: &str,
    subject: ActivitySubject,
    change: ActivityChange,
) -> Result<ActivityOperation> {
    let id = Uuid::new_v4();
    let recorded_at = now()?;
    sqlx::query(
        "INSERT INTO activity_records (id, kind, action, subject_kind, subject_id, \
         subject_label, reason, recorded_at, before_value, after_value, actor) \
         VALUES (?1, 'settings_edit', ?2, ?3, ?4, ?5, 'edited', ?6, ?7, ?8, ?9)",
    )
    .bind(id.to_string())
    .bind(action)
    .bind(&subject.kind)
    .bind(subject.id.map(|id| id.to_string()))
    .bind(&subject.label)
    .bind(&recorded_at)
    .bind(&change.before)
    .bind(&change.after)
    .bind(RECORD_ACTOR.as_str())
    .execute(&mut *conn)
    .await?;
    Ok(ActivityOperation::from_settings_edit(
        id,
        action.into(),
        subject,
        change,
        RECORD_ACTOR,
        recorded_at,
    ))
}

/// Write the row of a record a user decision created (FR-130), in the
/// decision's own transaction. The caller announces it after the commit
/// ([`Catalog::announce_edit`]).
///
/// # Errors
/// `PersistenceFailure` when the row cannot be written.
pub async fn insert_created(
    conn: &mut SqliteConnection,
    action: &str,
    subject: ActivitySubject,
) -> Result<ActivityOperation> {
    insert_created_by(conn, action, subject, RECORD_ACTOR).await
}

/// [`insert_created`] for a record the system made without a user decision.
///
/// # Errors
/// `PersistenceFailure` when the row cannot be written.
pub async fn insert_created_by(
    conn: &mut SqliteConnection,
    action: &str,
    subject: ActivitySubject,
    actor: platevault_model::ActivityActor,
) -> Result<ActivityOperation> {
    let id = Uuid::new_v4();
    let recorded_at = now()?;
    sqlx::query(
        "INSERT INTO activity_records (id, kind, action, subject_kind, subject_id, \
         subject_label, reason, recorded_at, actor) \
         VALUES (?1, 'created', ?2, ?3, ?4, ?5, 'created', ?6, ?7)",
    )
    .bind(id.to_string())
    .bind(action)
    .bind(&subject.kind)
    .bind(subject.id.map(|id| id.to_string()))
    .bind(&subject.label)
    .bind(&recorded_at)
    .bind(actor.as_str())
    .execute(&mut *conn)
    .await?;
    Ok(ActivityOperation::from_created(id, action.into(), subject, actor, recorded_at))
}
