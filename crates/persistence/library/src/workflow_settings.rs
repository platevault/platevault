// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The F4 workflow settings (D-W114): intake reads the framing margins here
//! when it splits sessions (LIB-FR-04), so the margins in force at intake set
//! the split, Project grouping compares framings with the same margins
//! (PRJ-FR-31), calibration matching reads the flat and dark thresholds
//! here inside its own transaction. The calibration settings
//! (CAL-FR-15, J36 S8) are stored with them. The Moon-avoidance curves are
//! the library's planning criteria (D-W175): a recorded row's
//! `moonAvoidance` key is ignored on read and dropped by the next save. With
//! no recorded row every value
//! is the owner-approved default at revision 0. Saving them is one
//! revision-checked write; nothing already split, grouped or pinned changes
//! by itself.

use platevault_model::{
    ActivityChange, ActivityOperation, ActivitySubject, LibraryError, Location, Revision,
    WorkflowSettings,
};
use serde_json::Value;
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::settings_activity::{insert_settings_edit, SettingsAttempt, SETTINGS_SUBJECT};
use super::undo::{Preimage, Undo};
use super::{
    conflict, db_revision, from_json, load_location, location_from_row, now, revision, Catalog,
    Result,
};

/// The settings row's id: there is one at most.
const SETTINGS_ROW: i64 = 1;

/// The identity a Conflict on the workflow settings names.
pub const WORKFLOW_SETTINGS_ID: uuid::Uuid =
    uuid::Uuid::from_u128(0x7a3c_51e0_0114_5000_8000_0000_0000_0001);

fn to_value(settings: &WorkflowSettings) -> Result<Value> {
    serde_json::to_value(settings).map_err(|error| {
        LibraryError::PersistenceFailure(format!("encode workflow settings: {error}"))
    })
}

impl Catalog {
    /// The workflow settings and their revision; the defaults at revision 0
    /// when none are recorded.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or recorded settings
    /// that are not valid.
    pub async fn workflow_settings(&self) -> Result<(WorkflowSettings, Revision)> {
        let mut conn = self.reader().await?;
        read_workflow_settings(&mut conn).await
    }

    /// The saved Default archive location and every location, both read
    /// from one snapshot so a Default change and a retirement that commit
    /// between the reads cannot mix (J28 S1a).
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn archive_destinations(&self) -> Result<(Option<Uuid>, Vec<Location>)> {
        let mut conn = self.reader().await?;
        read_archive_destinations(&mut conn, || async {}).await
    }

    /// Save the workflow settings over revision `expected` (0 while none
    /// are recorded) and return the new revision.
    ///
    /// # Errors
    /// `InvalidInput` for settings that are not valid; `Conflict` naming
    /// [`WORKFLOW_SETTINGS_ID`] at the current revision when `expected` is
    /// stale.
    pub async fn save_workflow_settings(
        &self,
        expected: Revision,
        settings: &WorkflowSettings,
    ) -> Result<Revision> {
        settings.validate()?;
        let saved = audited_write!(
            self,
            &crate::settings_audit::WORKFLOW,
            crate::settings_audit::workflow_snapshot,
            |conn| { write_workflow_settings(conn, expected, settings).await?.1 }
        );
        Ok(saved)
    }

    /// Make `location` the Default archive over settings revision `expected`,
    /// or clear it with `None`, recording the edit (`archive_default_set`) in
    /// the same transaction. The settings are read inside it, so a save that
    /// raced this one is never overwritten.
    ///
    /// # Errors
    /// As [`Self::save_workflow_settings`]; `InvalidInput` for a location
    /// that is not an active archive location.
    pub async fn set_default_archive(
        &self,
        location: Option<Uuid>,
        expected: Revision,
    ) -> Result<(WorkflowSettings, Revision)> {
        let saved = audited_write!(
            self,
            &crate::settings_audit::ARCHIVE_DEFAULT,
            crate::settings_audit::archive_default_snapshot,
            |conn| {
                let (mut settings, _) = read_workflow_settings(conn).await?;
                settings.storage.default_archive = location;
                settings.validate()?;
                let (_, next) = write_workflow_settings(conn, expected, &settings).await?;
                (settings, next)
            }
        );
        Ok(saved)
    }

    /// [`Self::save_workflow_settings`] that also records the edit for
    /// Activity in the same transaction, with the settings stored before it
    /// read inside it. An edit that cannot be recorded is not saved; a save
    /// that leaves the settings as they were records nothing. The caller
    /// announces the returned row after this commit.
    ///
    /// # Errors
    /// As [`Self::save_workflow_settings`]; `PersistenceFailure` also when
    /// the edit cannot be recorded, and then nothing is stored.
    pub async fn save_workflow_settings_recorded(
        &self,
        expected: Revision,
        settings: &WorkflowSettings,
        attempt: &SettingsAttempt,
    ) -> Result<(Revision, Option<ActivityOperation>)> {
        let (next, row, _) =
            self.save_workflow_settings_undoable(expected, settings, attempt).await?;
        Ok((next, row))
    }

    /// [`Self::save_workflow_settings_recorded`] that also returns its Undo
    /// (063 FR-029): the settings it replaced, read in its transaction, and
    /// the revision it left; `None` when it changed nothing.
    ///
    /// # Errors
    /// As [`Self::save_workflow_settings_recorded`].
    pub async fn save_workflow_settings_undoable(
        &self,
        expected: Revision,
        settings: &WorkflowSettings,
        attempt: &SettingsAttempt,
    ) -> Result<(Revision, Option<ActivityOperation>, Option<Undo>)> {
        settings.validate()?;
        let subject = ActivitySubject {
            kind: SETTINGS_SUBJECT.into(),
            id: attempt.subject_id,
            label: attempt.label.clone(),
        };
        let saved = write_txn!(self, |conn| {
            let stored = stored_workflow_settings(conn).await?;
            let (before, next) = write_workflow_settings(conn, expected, settings).await?;
            let undo = (&before != settings).then(|| Undo {
                preimage: Preimage::Workflow {
                    settings: Box::new(before.clone()),
                    stored,
                    archive: false,
                },
                after: next,
            });
            let (before, after) = (to_value(&before)?, to_value(settings)?);
            let row = if before == after {
                None
            } else {
                let change =
                    ActivityChange { before: before.to_string(), after: after.to_string() };
                Some(insert_settings_edit(conn, &attempt.action, subject, change).await?)
            };
            (next, row, undo)
        });
        Ok(saved)
    }

    /// [`Self::set_default_archive`] that also returns its Undo (063 FR-029).
    ///
    /// # Errors
    /// As [`Self::set_default_archive`].
    pub async fn set_default_archive_undoable(
        &self,
        location: Option<Uuid>,
        expected: Revision,
    ) -> Result<Option<Undo>> {
        let undo = audited_write!(
            self,
            &crate::settings_audit::ARCHIVE_DEFAULT,
            crate::settings_audit::archive_default_snapshot,
            |conn| {
                let stored = stored_workflow_settings(conn).await?;
                let (mut settings, _) = read_workflow_settings(conn).await?;
                let before = settings.clone();
                settings.storage.default_archive = location;
                settings.validate()?;
                let (_, next) = write_workflow_settings(conn, expected, &settings).await?;
                (before != settings).then_some(Undo {
                    preimage: Preimage::Workflow {
                        settings: Box::new(before),
                        stored,
                        archive: true,
                    },
                    after: next,
                })
            }
        );
        Ok(undo)
    }

    /// Undo (063 FR-029): write `before` back over revision `after`, in one
    /// audited transaction, as the document it was stored as (`stored`, kept
    /// byte for byte); returns the revision it leaves. A save since moved
    /// the revision, so it is refused as `Conflict` and nothing is written.
    ///
    /// # Errors
    /// `Conflict` for a moved revision; `InvalidInput` when `before` names a
    /// Default archive that is no longer an archive destination.
    pub async fn restore_workflow_settings(
        &self,
        before: &WorkflowSettings,
        stored: Option<&str>,
        after: Revision,
        archive: bool,
    ) -> Result<Revision> {
        let next = if archive {
            audited_write!(
                self,
                &crate::settings_audit::ARCHIVE_DEFAULT,
                crate::settings_audit::archive_default_snapshot,
                |conn| { restore_stored(conn, after, before, stored).await? }
            )
        } else {
            audited_write!(
                self,
                &crate::settings_audit::WORKFLOW,
                crate::settings_audit::workflow_snapshot,
                |conn| { restore_stored(conn, after, before, stored).await? }
            )
        };
        Ok(next)
    }
}

// The Undo's write: the checks of any save, then the document exactly as it was stored.
async fn restore_stored(
    conn: &mut SqliteConnection,
    after: Revision,
    before: &WorkflowSettings,
    stored: Option<&str>,
) -> Result<Revision> {
    // The raw before-image goes back as stored, after the checks any save of
    // it makes. "No row" is written as the absent marker, the defaults with
    // [`ABSENT_KEY`], which every reader reads as the defaults, so the
    // revision keeps counting up and no older save can match it again
    // (063 FR-029).
    let (_, current) = read_workflow_settings(conn).await?;
    if current != after {
        return Err(conflict(WORKFLOW_SETTINGS_ID, current));
    }
    if let Some(id) = before.storage.default_archive {
        require_archive_destination(conn, id).await?;
    }
    let next = current + 1;
    sqlx::query(
        "UPDATE workflow_settings SET settings = ?1, revision = ?2, updated_at = ?3 WHERE id = ?4",
    )
    .bind(match stored {
        Some(stored) => stored.to_owned(),
        None => absent_document()?,
    })
    .bind(db_revision(next)?)
    .bind(now()?)
    .bind(SETTINGS_ROW)
    .execute(&mut *conn)
    .await?;
    Ok(next)
}

/// The marker key of a row whose settings were never saved: an Undo back to
/// "no row" keeps the row, so its revision keeps counting up. A save drops it.
pub const ABSENT_KEY: &str = "noDocument";

/// The absent marker: the default settings with [`ABSENT_KEY`], a document
/// every build's reader accepts as the defaults.
///
/// # Errors
/// `PersistenceFailure` when the defaults cannot be encoded.
pub fn absent_document() -> Result<String> {
    let mut document = to_value(&WorkflowSettings::default())?;
    if let Value::Object(map) = &mut document {
        map.insert(ABSENT_KEY.to_owned(), Value::Bool(true));
    }
    Ok(document.to_string())
}

/// A stored settings document as the settings it holds: the absent marker
/// ([`ABSENT_KEY`]) and `null`, which an unreleased build wrote for "no
/// row", read as this build's defaults.
pub fn decode_document(text: &str) -> Result<WorkflowSettings> {
    if text == "null" {
        return Ok(WorkflowSettings::default());
    }
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) {
        if map.get(ABSENT_KEY) == Some(&Value::Bool(true)) {
            return Ok(WorkflowSettings::default());
        }
    }
    from_json(text)
}

// Store `settings` over revision `expected`, returning the settings it
// replaced and the new revision. `settings` are already validated.
async fn write_workflow_settings(
    conn: &mut SqliteConnection,
    expected: Revision,
    settings: &WorkflowSettings,
) -> Result<(WorkflowSettings, Revision)> {
    let (before, current) = read_workflow_settings(conn).await?;
    if current != expected {
        return Err(conflict(WORKFLOW_SETTINGS_ID, current));
    }
    // STO-IMP-FR-09: keywords being saved meet the WBPP rules; the
    // recorded ones a save keeps are not refused for an older rule.
    if settings.keywords != before.keywords {
        settings.keywords.validate().map_err(|error| error.within_field("keywords"))?;
    }
    if let Some(id) = settings.storage.default_archive {
        require_archive_destination(conn, id).await?;
    }
    let next = current + 1;
    sqlx::query(
        "INSERT INTO workflow_settings (id, settings, revision, updated_at) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (id) DO UPDATE SET \
         settings = excluded.settings, revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(SETTINGS_ROW)
    .bind(merged(stored_workflow_settings(conn).await?.as_deref(), settings)?)
    .bind(db_revision(next)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok((before, next))
}

/// The stored settings document as recorded (`None`: no row yet), in the caller's transaction.
async fn stored_workflow_settings(conn: &mut SqliteConnection) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = ?1")
        .bind(SETTINGS_ROW)
        .fetch_optional(&mut *conn)
        .await?)
}

/// Top-level keys no save writes again: the next save drops them (the
/// Moon curves moved to the library's planning criteria, D-W175; the
/// absent marker, [`ABSENT_KEY`]).
const RETIRED: &[&str] = &["moonAvoidance", ABSENT_KEY];

/// `settings` as the document to store over `stored`: the one pass-through
/// writer ([`crate::patch_stored`]), dropping the [`RETIRED`] keys (063 FR-029).
fn merged(stored: Option<&str>, settings: &WorkflowSettings) -> Result<String> {
    crate::patch_stored(stored, settings, RETIRED)
}

/// [`Catalog::workflow_settings`] in the caller's transaction.
///
/// # Errors
/// As [`Catalog::workflow_settings`].
pub async fn read_workflow_settings(
    conn: &mut SqliteConnection,
) -> Result<(WorkflowSettings, Revision)> {
    let Some(row) = sqlx::query("SELECT settings, revision FROM workflow_settings WHERE id = ?1")
        .bind(SETTINGS_ROW)
        .fetch_optional(&mut *conn)
        .await?
    else {
        return Ok((WorkflowSettings::default(), 0));
    };
    let settings = decode_document(&row.try_get::<String, _>("settings")?)?;
    settings.validate().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded workflow settings: {error}"))
    })?;
    Ok((settings, revision(row.try_get("revision")?)?))
}

// The Default and the locations for [`Catalog::archive_destinations`].
// `between` runs after the settings are read; production passes a no-op.
pub async fn read_archive_destinations<F, Fut>(
    conn: &mut SqliteConnection,
    between: F,
) -> Result<(Option<Uuid>, Vec<Location>)>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let (settings, _) = read_workflow_settings(&mut snapshot).await?;
    between().await;
    let rows = sqlx::query("SELECT * FROM locations ORDER BY created_at, id")
        .fetch_all(&mut *snapshot)
        .await?;
    let locations = rows.iter().map(location_from_row).collect::<Result<Vec<_>>>()?;
    snapshot.commit().await?;
    Ok((settings.storage.default_archive, locations))
}

// The saved Default must be an archive destination when it is written: the
// same rule as the picker and both reviews ([`Location::is_archive_destination`]).
async fn require_archive_destination(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    let location = load_location(conn, id).await?;
    if !location.is_archive_destination() {
        return Err(LibraryError::InvalidInput(format!(
            "location '{}' is not an active archive location",
            location.name
        )));
    }
    Ok(())
}

/// Clear the Default archive when `location` is it, moving the settings
/// revision, in the caller's write transaction (a retirement).
///
/// # Errors
/// `PersistenceFailure` for unreadable settings.
pub async fn clear_default_archive(conn: &mut SqliteConnection, location: Uuid) -> Result<()> {
    let (mut settings, current) = read_workflow_settings(conn).await?;
    if settings.storage.default_archive != Some(location) {
        return Ok(());
    }
    settings.storage.default_archive = None;
    let stored = stored_workflow_settings(conn).await?;
    sqlx::query(
        "INSERT INTO workflow_settings (id, settings, revision, updated_at) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (id) DO UPDATE SET \
         settings = excluded.settings, revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(SETTINGS_ROW)
    .bind(merged(stored.as_deref(), &settings)?)
    .bind(db_revision(current + 1)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
