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
use sqlx::Connection;
use uuid::Uuid;

use super::activity_feed::RECORD_ACTOR;
use super::naming::{read_overrides, write_override};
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
    ) -> Result<Option<ActivityOperation>> {
        let subject = ActivitySubject {
            kind: SETTINGS_SUBJECT.into(),
            id: attempt.subject_id,
            label: attempt.label.clone(),
        };
        let row = write_txn!(self, |conn| {
            let before = read_overrides(conn).await?;
            match change {
                NamingChange::Set(frame_type, template) => {
                    write_override(conn, frame_type, template).await?;
                }
                NamingChange::SetIf { frame_type, stored, expected } => {
                    let current = before
                        .iter()
                        .find(|(held, _)| *held == frame_type)
                        .map(|(_, template)| template.as_str());
                    // Read inside the transaction: a save that landed since the caller read is not overwritten.
                    if current != expected {
                        return Err(LibraryError::Conflict {
                            id: Uuid::nil(),
                            current: 0,
                            successors: Vec::new(),
                        });
                    }
                    write_override(conn, frame_type, stored).await?;
                }
                NamingChange::ClearAll => {
                    sqlx::query("DELETE FROM naming_templates").execute(&mut *conn).await?;
                }
            }
            let after = read_overrides(conn).await?;
            let (before, after) = (render(&before), render(&after));
            if before == after {
                None
            } else {
                let change =
                    ActivityChange { before: before.to_string(), after: after.to_string() };
                Some(insert_settings_edit(conn, &attempt.action, subject, change).await?)
            }
        });
        Ok(row)
    }
}

/// A change to the naming overrides.
#[derive(Clone, Copy, Debug)]
pub enum NamingChange<'a> {
    /// Store a frame type's override, or delete it with `None`.
    Set(NamingFrameType, Option<&'a str>),
    /// [`Self::Set`], only while the frame type's stored override is still
    /// `expected` (`None`: no override). Otherwise `Conflict`, and nothing is written.
    SetIf { frame_type: NamingFrameType, stored: Option<&'a str>, expected: Option<&'a str> },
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

/// Bring an `activity_records` made before `settings_edit` or `actor` existed
/// to this shape, keeping its rows and their order, and carry every committed
/// edit a `settings_edits` table still holds into it as a `settings_edit` row,
/// then drop that table. Idempotent and without a schema version: it acts
/// only when the table's stored DDL lacks the new kind or the actor column, or
/// `settings_edits` exists, so a current catalog is untouched. Runs on open,
/// in the schema transaction, before the schema script.
pub async fn activity_records_upgrade(conn: &mut SqliteConnection) -> Result<()> {
    let ddl: Option<String> =
        sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE name = 'activity_records'")
            .fetch_optional(&mut *conn)
            .await?;
    if ddl.is_some_and(|ddl| !ddl.contains("settings_edit") || !ddl.contains("actor")) {
        rebuild_activity_records(conn).await?;
    }
    carry_settings_edits(conn).await
}

// Every column the old table had is copied as it was; a row from before
// `actor` existed is the user's, as every writer then was a command the user
// ran. A count mismatch fails the open, so the transaction keeps the old table.
async fn rebuild_activity_records(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("ALTER TABLE activity_records RENAME TO activity_records_old")
        .execute(&mut *conn)
        .await?;
    sqlx::raw_sql(include_str!("activity.sql")).execute(&mut *conn).await?;
    let old: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('activity_records_old')")
            .fetch_all(&mut *conn)
            .await?;
    let has = |column: &str| old.iter().any(|name| name == column);
    // The table had one of three shapes: refusals only, then settings edits
    // with their values, then the actor.
    let copy = if has("actor") {
        "INSERT INTO activity_records (sequence, id, kind, action, subject_kind, subject_id, \
         subject_label, reason, retry_command, retry_payload, recorded_at, before_value, \
         after_value, actor) SELECT sequence, id, kind, action, subject_kind, subject_id, \
         subject_label, reason, retry_command, retry_payload, recorded_at, before_value, \
         after_value, actor FROM activity_records_old ORDER BY sequence"
    } else if has("before_value") {
        "INSERT INTO activity_records (sequence, id, kind, action, subject_kind, subject_id, \
         subject_label, reason, retry_command, retry_payload, recorded_at, before_value, \
         after_value, actor) SELECT sequence, id, kind, action, subject_kind, subject_id, \
         subject_label, reason, retry_command, retry_payload, recorded_at, before_value, \
         after_value, ?1 FROM activity_records_old ORDER BY sequence"
    } else {
        "INSERT INTO activity_records (sequence, id, kind, action, subject_kind, subject_id, \
         subject_label, reason, retry_command, retry_payload, recorded_at, actor) \
         SELECT sequence, id, kind, action, subject_kind, subject_id, subject_label, reason, \
         retry_command, retry_payload, recorded_at, ?1 FROM activity_records_old \
         ORDER BY sequence"
    };
    let source: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM activity_records_old")
        .fetch_one(&mut *conn)
        .await?;
    let copied =
        sqlx::query(copy).bind(RECORD_ACTOR.as_str()).execute(&mut *conn).await?.rows_affected();
    if i64::try_from(copied).ok() != Some(source) {
        return Err(LibraryError::PersistenceFailure(format!(
            "activity_records upgrade copied {copied} of {source} rows"
        )));
    }
    sqlx::query("DROP TABLE activity_records_old").execute(&mut *conn).await?;
    Ok(())
}

// Committed edits once lived in their own `settings_edits` table; each
// becomes one row of the one Activity record, as `insert_settings_edit`
// writes it. The old tables kept ids unique each, not across both, so an
// edit whose id a refusal already holds takes a fresh one. The side table is
// dropped only once every one of its rows is carried.
async fn carry_settings_edits(conn: &mut SqliteConnection) -> Result<()> {
    let side_table: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'settings_edits'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if side_table == 0 {
        return Ok(());
    }
    sqlx::raw_sql(include_str!("activity.sql")).execute(&mut *conn).await?;
    let source: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM settings_edits").fetch_one(&mut *conn).await?;
    let taken: Vec<i64> = sqlx::query_scalar(
        "SELECT sequence FROM settings_edits \
         WHERE id IN (SELECT id FROM activity_records) ORDER BY sequence",
    )
    .fetch_all(&mut *conn)
    .await?;
    for sequence in taken {
        let fresh = Uuid::new_v4().to_string();
        sqlx::query("UPDATE settings_edits SET id = ?1 WHERE sequence = ?2")
            .bind(fresh)
            .bind(sequence)
            .execute(&mut *conn)
            .await?;
    }
    let carried = sqlx::query(
        "INSERT INTO activity_records (id, kind, action, subject_kind, subject_id, \
         subject_label, reason, recorded_at, before_value, after_value, actor) \
         SELECT id, 'settings_edit', action, ?1, subject_id, subject_label, 'edited', \
         recorded_at, before_value, after_value, ?2 FROM settings_edits ORDER BY sequence",
    )
    .bind(SETTINGS_SUBJECT)
    .bind(RECORD_ACTOR.as_str())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if i64::try_from(carried).ok() != Some(source) {
        return Err(LibraryError::PersistenceFailure(format!(
            "settings_edits upgrade carried {carried} of {source} rows; table kept"
        )));
    }
    sqlx::query("DROP TABLE settings_edits").execute(&mut *conn).await?;
    Ok(())
}
