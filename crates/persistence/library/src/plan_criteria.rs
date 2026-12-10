// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override planning criteria (D-W175,
//! `specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`).
//!
//! The library row is seeded when a catalog opens without one: from Home's
//! recorded criteria and the workflow settings' Moon curves where they hold
//! valid values, field by field, else from [`PlanCriteriaValues::SEED`]. A
//! Project's override row is replaced whole on every save and kept when a
//! save clears every field, so its revision never resets.

use platevault_model::{
    Band, Darkness, EffectivePlanCriteria, LibraryError, LibraryPlanCriteria, MoonAvoidanceCurve,
    MoonAvoidanceOverride, PlanCriteriaOverride, PlanCriteriaValues, ProjectPlanCriteria, Revision,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{conflict, db_revision, from_json, from_text, now, revision, to_json, to_text};
use super::{Catalog, Result, SCHEMA_VERSION};

/// The identity a Conflict on the library criteria names (contract v2).
pub const LIBRARY_CRITERIA_ID: Uuid = Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0004);

/// The one older schema version a catalog is upgraded from (D-W175): main's
/// version before the plan criteria tables. Every other version is refused.
/// Whichever schema PR lands last renumbers this and [`SCHEMA_VERSION`].
pub const UPGRADE_FROM: i64 = 29;

/// Every band, in `Band` order, with its `MoonAvoidance` key.
const BANDS: [(Band, &str); 7] = [
    (Band::L, "L"),
    (Band::R, "R"),
    (Band::G, "G"),
    (Band::B, "B"),
    (Band::Ha, "Ha"),
    (Band::Sii, "SII"),
    (Band::Oiii, "OIII"),
];

impl Catalog {
    /// The library's planning criteria at their revision.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a recorded row that
    /// is missing or not valid.
    pub async fn library_plan_criteria(&self) -> Result<LibraryPlanCriteria> {
        let mut conn = self.reader().await?;
        read_library(&mut conn).await
    }

    /// Save the library's criteria over revision `expected`.
    ///
    /// # Errors
    /// `InvalidInput` naming the field; `Conflict` naming
    /// [`LIBRARY_CRITERIA_ID`] at the current revision when `expected` is
    /// stale. Nothing is stored on failure.
    pub async fn save_library_plan_criteria(
        &self,
        expected: Revision,
        criteria: &PlanCriteriaValues,
    ) -> Result<LibraryPlanCriteria> {
        criteria.validate()?;
        let saved = write_txn!(self, |conn| {
            // The revision alone: a corrupt recorded row must not stop the
            // save that replaces it.
            let current = library_revision(conn).await?;
            if current != expected {
                return Err(conflict(LIBRARY_CRITERIA_ID, current));
            }
            write_library(conn, criteria, current + 1).await?
        });
        Ok(saved)
    }

    /// Restore the seed over revision `expected`, at the next revision.
    ///
    /// # Errors
    /// As [`Self::save_library_plan_criteria`].
    pub async fn reset_library_plan_criteria(
        &self,
        expected: Revision,
    ) -> Result<LibraryPlanCriteria> {
        self.save_library_plan_criteria(expected, &PlanCriteriaValues::SEED).await
    }

    /// A Project's override, its revision and its effective criteria, read
    /// from one snapshot.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for an
    /// unreadable catalog or recorded rows that are not valid.
    pub async fn project_plan_criteria(&self, project: Uuid) -> Result<ProjectPlanCriteria> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        require_project(&mut snapshot, project).await?;
        read_project(&mut snapshot, project).await
    }

    /// Replace a Project's override over its revision `expected` (0 when
    /// never saved). Every field of `criteria` is stored as given: a `None`
    /// field or a band left out inherits from then on.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `InvalidInput` naming the field,
    /// or `projectId` for a Project that is not Open; `Conflict` naming the
    /// Project at the override's current revision when `expected` is stale.
    /// Nothing is stored on failure.
    pub async fn save_project_plan_criteria(
        &self,
        project: Uuid,
        expected: Revision,
        criteria: &PlanCriteriaOverride,
    ) -> Result<ProjectPlanCriteria> {
        criteria.validate()?;
        let saved = write_txn!(self, |conn| {
            let lifecycle = require_project(conn, project).await?;
            if lifecycle != "open" {
                return Err(LibraryError::invalid_field(
                    "projectId",
                    format!("project {project} is {lifecycle} and takes no edit"),
                ));
            }
            let current = override_revision(conn, project).await?;
            if current != expected {
                return Err(conflict(project, current));
            }
            let moon = to_json(&criteria.moon)?;
            let darkness = criteria.darkness.map(|darkness| to_text(&darkness)).transpose()?;
            sqlx::query(
                "INSERT INTO project_plan_criteria_override (project_id, min_altitude_deg, \
                 darkness, moon, min_duration_minutes, revision, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (project_id) DO UPDATE SET \
                 min_altitude_deg = excluded.min_altitude_deg, darkness = excluded.darkness, \
                 moon = excluded.moon, min_duration_minutes = excluded.min_duration_minutes, \
                 revision = excluded.revision, updated_at = excluded.updated_at",
            )
            .bind(project.to_string())
            .bind(criteria.min_altitude_deg)
            .bind(darkness)
            .bind(moon)
            .bind(criteria.min_duration_minutes.map(i64::from))
            .bind(db_revision(current + 1)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            read_project(conn, project).await?
        });
        Ok(saved)
    }
}

/// Upgrade an [`UPGRADE_FROM`] catalog in the schema transaction, after the
/// current DDL created the new tables: seed the library row from Home's
/// criteria, keep Home's row as `home_criteria_retired` (read by nothing),
/// and record [`SCHEMA_VERSION`]. Reminder subscriptions are not touched.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
pub async fn upgrade(conn: &mut SqliteConnection) -> Result<()> {
    seed_library(conn).await?;
    sqlx::query("ALTER TABLE home_criteria RENAME TO home_criteria_retired")
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE catalog_meta SET value = ?1 WHERE key = 'schema_version'")
        .bind(SCHEMA_VERSION)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Give `observing_sites` its obstruction floor (contract v3): the degrees
/// above the horizon a Target must clear to count as visible or rising, 0 by
/// default and in `[0, 90)`. Added here rather than in `planning.sql`, which
/// other open PRs change; idempotent, so it runs on every open in the schema
/// transaction and an upgraded catalog gets it too.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
pub async fn ensure_site_floor(conn: &mut SqliteConnection) -> Result<()> {
    let present: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('observing_sites') WHERE name = 'obstruction_floor_deg'",
    )
    .fetch_optional(&mut *conn)
    .await?;
    if present.is_none() {
        sqlx::query(
            "ALTER TABLE observing_sites ADD COLUMN obstruction_floor_deg REAL NOT NULL DEFAULT 0 \
             CHECK (obstruction_floor_deg >= 0 AND obstruction_floor_deg < 90)",
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Seed the library row when the catalog has none, in the schema
/// transaction, field by field: Home's recorded criteria give each scalar
/// field that is valid on its own, and the workflow settings'
/// `moonAvoidance` gives each band whose curve is valid; every other field
/// and band takes the seed. The per-user `plannerMoonAvoidance` is not read.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
pub async fn seed_library(conn: &mut SqliteConnection) -> Result<()> {
    let present: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM library_plan_criteria WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    if present.is_some() {
        return Ok(());
    }
    let mut seed = PlanCriteriaValues::SEED;
    if let Some(home) = stored_json(conn, "SELECT criteria FROM home_criteria WHERE id = 1").await?
    {
        carry_home_fields(&mut seed, &home);
    }
    if let Some(moon) = stored_json(conn, "SELECT settings FROM workflow_settings WHERE id = 1")
        .await?
        .and_then(|settings| settings.get("moonAvoidance").cloned())
    {
        for (band, key) in BANDS {
            let curve = moon
                .get(key)
                .and_then(|curve| serde_json::from_value::<MoonAvoidanceCurve>(curve.clone()).ok())
                .filter(|curve| curve.validate_band(key).is_ok());
            if let Some(curve) = curve {
                seed.moon.set(band, curve);
            }
        }
    }
    write_library(conn, &seed, 1).await?;
    Ok(())
}

/// Each of Home's scalar criteria that is valid on its own replaces the
/// seed's; its flat Moon criterion has no per-band meaning and is dropped.
fn carry_home_fields(seed: &mut PlanCriteriaValues, home: &serde_json::Value) {
    let mut probe = *seed;
    if let Some(altitude) = home.get("minAltitudeDeg").and_then(serde_json::Value::as_f64) {
        probe.min_altitude_deg = altitude;
        if probe.validate().is_ok() {
            seed.min_altitude_deg = altitude;
        }
        probe = *seed;
    }
    if let Some(darkness) = home
        .get("darkness")
        .and_then(|value| serde_json::from_value::<Darkness>(value.clone()).ok())
    {
        seed.darkness = darkness;
    }
    if let Some(minutes) = home
        .get("minDurationMinutes")
        .and_then(serde_json::Value::as_u64)
        .and_then(|minutes| u32::try_from(minutes).ok())
    {
        probe.min_duration_minutes = minutes;
        if probe.validate().is_ok() {
            seed.min_duration_minutes = minutes;
        }
    }
}

/// A stored JSON text column, `None` when the row is absent or the text is
/// not JSON.
async fn stored_json(
    conn: &mut SqliteConnection,
    sql: &'static str,
) -> Result<Option<serde_json::Value>> {
    let text: Option<String> = sqlx::query_scalar(sql).fetch_optional(&mut *conn).await?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

async fn write_library(
    conn: &mut SqliteConnection,
    criteria: &PlanCriteriaValues,
    revision: Revision,
) -> Result<LibraryPlanCriteria> {
    sqlx::query(
        "INSERT INTO library_plan_criteria (id, min_altitude_deg, darkness, moon, \
         min_duration_minutes, revision, updated_at) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (id) DO UPDATE SET min_altitude_deg = excluded.min_altitude_deg, \
         darkness = excluded.darkness, moon = excluded.moon, \
         min_duration_minutes = excluded.min_duration_minutes, revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(criteria.min_altitude_deg)
    .bind(to_text(&criteria.darkness)?)
    .bind(to_json(&criteria.moon)?)
    .bind(i64::from(criteria.min_duration_minutes))
    .bind(db_revision(revision)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(LibraryPlanCriteria { criteria: *criteria, revision })
}

async fn library_revision(conn: &mut SqliteConnection) -> Result<Revision> {
    let value: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM library_plan_criteria WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    value.map_or(Ok(0), revision)
}

/// The library row in the caller's transaction.
///
/// # Errors
/// `PersistenceFailure` for a missing row or recorded values that are not
/// valid.
pub async fn read_library(conn: &mut SqliteConnection) -> Result<LibraryPlanCriteria> {
    let row = sqlx::query("SELECT * FROM library_plan_criteria WHERE id = 1")
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| {
            LibraryError::PersistenceFailure("the library planning criteria row is missing".into())
        })?;
    let criteria = PlanCriteriaValues {
        min_altitude_deg: row.try_get("min_altitude_deg")?,
        darkness: from_text(&row.try_get::<String, _>("darkness")?)?,
        moon: from_json(&row.try_get::<String, _>("moon")?)?,
        min_duration_minutes: minutes(row.try_get("min_duration_minutes")?)?,
    };
    criteria.validate().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded library planning criteria: {error}"))
    })?;
    Ok(LibraryPlanCriteria { criteria, revision: revision(row.try_get("revision")?)? })
}

async fn override_revision(conn: &mut SqliteConnection, project: Uuid) -> Result<Revision> {
    let value: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM project_plan_criteria_override WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    value.map_or(Ok(0), revision)
}

/// A Project's override and its effective criteria in the caller's
/// transaction; a Project with no row reads no override at revision 0.
///
/// # Errors
/// `PersistenceFailure` for recorded rows that are not valid.
pub async fn read_project(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<ProjectPlanCriteria> {
    let library = read_library(conn).await?;
    let row = sqlx::query("SELECT * FROM project_plan_criteria_override WHERE project_id = ?1")
        .bind(project.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    let (stored, override_revision) = match row {
        Some(row) => override_row(&row)?,
        None => (PlanCriteriaOverride::default(), 0),
    };
    Ok(ProjectPlanCriteria {
        project_id: project,
        r#override: stored,
        revision: override_revision,
        effective: EffectivePlanCriteria::merge(&library, project, &stored, override_revision),
    })
}

fn override_row(row: &SqliteRow) -> Result<(PlanCriteriaOverride, Revision)> {
    let darkness: Option<String> = row.try_get("darkness")?;
    let moon: String = row.try_get("moon")?;
    let stored = PlanCriteriaOverride {
        min_altitude_deg: row.try_get("min_altitude_deg")?,
        darkness: darkness.as_deref().map(from_text).transpose()?,
        moon: from_json::<MoonAvoidanceOverride>(&moon)?,
        min_duration_minutes: row
            .try_get::<Option<i64>, _>("min_duration_minutes")?
            .map(minutes)
            .transpose()?,
    };
    stored.validate().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded Project planning criteria: {error}"))
    })?;
    Ok((stored, revision(row.try_get("revision")?)?))
}

/// The Project's lifecycle text; `NotFound` when there is no such Project.
async fn require_project(conn: &mut SqliteConnection, project: Uuid) -> Result<String> {
    let lifecycle: Option<String> =
        sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
            .bind(project.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    lifecycle.ok_or_else(|| LibraryError::NotFound(format!("project {project}")))
}

fn minutes(value: i64) -> Result<u32> {
    u32::try_from(value).map_err(|_| {
        LibraryError::PersistenceFailure(format!("recorded minimum duration {value} is not valid"))
    })
}
