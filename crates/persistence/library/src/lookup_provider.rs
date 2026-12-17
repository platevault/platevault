// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The saved Target lookup provider (spec 064 LIB-FR-13): one revision-checked
//! row, the default at revision 0 while none is saved.

use platevault_model::{
    ActivityChange, ActivityOperation, ActivitySubject, LibraryError, LookupSettings, Revision,
};
use serde_json::json;
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};

use super::settings_activity::{insert_settings_edit, SettingsAttempt, SETTINGS_SUBJECT};
use super::{conflict, db_revision, from_json, now, revision, to_json, Catalog, Result};

/// The identity a Conflict on the lookup provider names.
pub const LOOKUP_PROVIDER_ID: uuid::Uuid =
    uuid::Uuid::from_u128(0x7a3c_51e0_0064_5000_8000_0000_0000_0013);

impl Catalog {
    /// The lookup settings and their revision; the default at revision 0
    /// while none are saved.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or unreadable saved settings.
    pub async fn lookup_settings(&self) -> Result<(LookupSettings, Revision)> {
        let mut conn = self.reader().await?;
        read_lookup_settings(&mut conn).await
    }

    /// Save the lookup settings over revision `expected` and return the new one.
    ///
    /// # Errors
    /// `Conflict` naming [`LOOKUP_PROVIDER_ID`] at the current revision when
    /// `expected` is stale; nothing is stored then.
    pub async fn save_lookup_settings(
        &self,
        expected: Revision,
        settings: &LookupSettings,
    ) -> Result<Revision> {
        let saved = audited_write!(
            self,
            &crate::settings_audit::LOOKUP_PROVIDER,
            crate::settings_audit::lookup_snapshot,
            |conn| write_lookup_settings(conn, expected, settings).await?.1
        );
        Ok(saved)
    }

    /// [`Self::save_lookup_settings`] that also records the edit for Activity
    /// in the same transaction: `effective` gives the settings in force for a
    /// stored value at its revision, read inside the transaction as the value
    /// before. An edit that cannot be recorded is not saved; a save that
    /// leaves the value as it was records nothing. The caller announces the
    /// returned row after this commit.
    ///
    /// # Errors
    /// As [`Self::save_lookup_settings`]; `PersistenceFailure` also when the
    /// edit cannot be recorded, and then nothing is stored.
    pub async fn save_lookup_settings_recorded(
        &self,
        expected: Revision,
        settings: &LookupSettings,
        attempt: &SettingsAttempt,
        effective: impl Fn(LookupSettings, Revision) -> LookupSettings + Send,
    ) -> Result<(Revision, Option<ActivityOperation>)> {
        let subject = ActivitySubject {
            kind: SETTINGS_SUBJECT.into(),
            id: attempt.subject_id,
            label: attempt.label.clone(),
        };
        let saved = write_txn!(self, |conn| {
            let ((stored, current), next) = write_lookup_settings(conn, expected, settings).await?;
            let before = json!(effective(stored, current));
            let after = json!(settings);
            let row = if before == after {
                None
            } else {
                let change =
                    ActivityChange { before: before.to_string(), after: after.to_string() };
                Some(insert_settings_edit(conn, &attempt.action, subject, change).await?)
            };
            (next, row)
        });
        Ok(saved)
    }
}

// Store `settings` over revision `expected`, returning the stored value and
// revision it replaced and the new revision.
async fn write_lookup_settings(
    conn: &mut SqliteConnection,
    expected: Revision,
    settings: &LookupSettings,
) -> Result<((LookupSettings, Revision), Revision)> {
    let (stored, current) = read_lookup_settings(conn).await?;
    if current != expected {
        return Err(conflict(LOOKUP_PROVIDER_ID, current));
    }
    let next = current + 1;
    sqlx::query(
        "INSERT INTO lookup_provider (id, settings, revision, updated_at) \
         VALUES (1, ?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
         settings = excluded.settings, revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(to_json(settings)?)
    .bind(db_revision(next)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(((stored, current), next))
}

pub(crate) async fn read_lookup_settings(conn: &mut SqliteConnection) -> Result<(LookupSettings, Revision)> {
    let Some(row) = sqlx::query("SELECT settings, revision FROM lookup_provider WHERE id = 1")
        .fetch_optional(&mut *conn)
        .await?
    else {
        return Ok((LookupSettings::default(), 0));
    };
    let settings = from_json(&row.try_get::<String, _>("settings")?).map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded lookup provider: {error}"))
    })?;
    Ok((settings, revision(row.try_get("revision")?)?))
}
