// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The F4 workflow settings (D-W114): intake reads the framing margins here
//! when it splits sessions (LIB-FR-04), so the margins in force at intake set
//! the split, Project grouping compares framings with the same margins
//! (PRJ-FR-31), calibration matching reads the flat and dark thresholds
//! here inside its own transaction, and the Targets list grades each band
//! under its Moon-avoidance curve (PLAN-FR-02). The calibration settings
//! (CAL-FR-15, J36 S8) are stored with them. With no recorded row every value
//! is the owner-approved default at revision 0. Saving them is one
//! revision-checked write; nothing already split, grouped or pinned changes
//! by itself.

use platevault_model::{LibraryError, Location, Revision, WorkflowSettings};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{
    conflict, db_revision, from_json, load_location, location_from_row, now, revision, to_json,
    Catalog, Result,
};

/// The settings row's id: there is one at most.
const SETTINGS_ROW: i64 = 1;

/// The identity a Conflict on the workflow settings names.
pub const WORKFLOW_SETTINGS_ID: uuid::Uuid =
    uuid::Uuid::from_u128(0x7a3c_51e0_0114_5000_8000_0000_0000_0001);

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
        let saved = write_txn!(self, |conn| {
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
            .bind(to_json(settings)?)
            .bind(db_revision(next)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            // Until the Settings writer retires, an accepted Moon edit also
            // lands in the library criteria, so the two never diverge.
            crate::plan_criteria::sync_workflow_moon(
                conn,
                &before.moon_avoidance,
                &settings.moon_avoidance,
            )
            .await?;
            next
        });
        Ok(saved)
    }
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
    let settings: WorkflowSettings = from_json(&row.try_get::<String, _>("settings")?)?;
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
    sqlx::query(
        "INSERT INTO workflow_settings (id, settings, revision, updated_at) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (id) DO UPDATE SET \
         settings = excluded.settings, revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(SETTINGS_ROW)
    .bind(to_json(&settings)?)
    .bind(db_revision(current + 1)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
