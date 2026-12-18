// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override planning criteria (D-W175,
//! `specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`).
//!
//! The library row is seeded when a catalog is created, and when a version
//! 30 catalog is upgraded ([`upgrade_from_30`]): from Home's recorded
//! criteria and the workflow settings' Moon curves where they hold valid
//! values, field by field, else from [`PlanCriteriaValues::SEED`]. A
//! Project's override row is replaced whole on every save and kept when a
//! save clears every field, so its revision never resets.

use platevault_model::{
    Band, Darkness, EffectivePlanCriteria, LibraryError, LibraryPlanCriteria, MoonAvoidance,
    MoonAvoidanceCurve, MoonAvoidanceOverride, PlanCriteriaOverride, PlanCriteriaValues,
    ProjectPlanCriteria, Revision,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{conflict, db_revision, from_json, from_text, now, revision, to_json, to_text};
use super::{Catalog, Result};

/// The identity a Conflict on the library criteria names (contract v2).
pub const LIBRARY_CRITERIA_ID: Uuid = Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0004);

/// The oldest schema version a catalog is upgraded from (D-W175): main's
/// version before the plan criteria tables, 30 since the equipment records
/// took it. Older and unknown versions are refused (D-W115), version 29
/// included: it has no step to 30.
pub const UPGRADE_FROM: i64 = 30;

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

    /// The library criteria's revision alone, 0 before any is recorded. It
    /// reads whether or not the recorded values are valid, so a repairing
    /// save can be checked against it.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a revision that is
    /// not valid.
    pub async fn library_plan_criteria_revision(&self) -> Result<Revision> {
        let mut conn = self.reader().await?;
        library_revision(&mut conn).await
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
        let saved = audited_write!(
            self,
            &crate::settings_audit::PLAN_CRITERIA,
            crate::settings_audit::plan_criteria_snapshot,
            |conn| {
                // The revision alone: a corrupt recorded row must not stop the
                // save that replaces it.
                let current = library_revision(conn).await?;
                if current != expected {
                    return Err(conflict(LIBRARY_CRITERIA_ID, current));
                }
                write_library(conn, criteria, current + 1).await?
            }
        );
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

    /// The criteria a planning read plans under, as [`effective_in`] reads
    /// them from one snapshot.
    ///
    /// # Errors
    /// As [`effective_in`].
    pub async fn effective_plan_criteria(
        &self,
        project: Option<Uuid>,
        request: Option<&PlanCriteriaValues>,
    ) -> Result<EffectivePlanCriteria> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        effective_in(&mut snapshot, project, request).await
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

/// Upgrade a version 30 catalog to version 31 in the schema transaction,
/// before the current DDL runs: create the criteria tables, give
/// `observing_sites` its obstruction floor (0 for every existing site), seed
/// the library row from Home's criteria, and keep Home's row as
/// `home_criteria_retired`, read by nothing. Reminder subscriptions are not
/// touched. The caller records the new version.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
pub async fn upgrade_from_30(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::raw_sql(include_str!("plan_criteria.sql")).execute(&mut *conn).await?;
    sqlx::query(
        "ALTER TABLE observing_sites ADD COLUMN obstruction_floor_deg REAL NOT NULL DEFAULT 0 \
         CHECK (obstruction_floor_deg >= 0 AND obstruction_floor_deg < 90)",
    )
    .execute(&mut *conn)
    .await?;
    let home = stored_json(conn, "SELECT criteria FROM home_criteria WHERE id = 1").await?;
    seed_library(conn, home.as_ref()).await?;
    sqlx::query("ALTER TABLE home_criteria RENAME TO home_criteria_retired")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Seed the library row when the catalog has none, in the schema
/// transaction, field by field: `home`, Home's recorded criteria, gives each
/// scalar field that is valid on its own, and the workflow settings'
/// `moonAvoidance` gives each band whose curve is valid; every other field
/// and band takes the seed. The per-user `plannerMoonAvoidance` is not read.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
pub async fn seed_library(
    conn: &mut SqliteConnection,
    home: Option<&serde_json::Value>,
) -> Result<()> {
    let present: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM library_plan_criteria WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    if present.is_some() {
        return Ok(());
    }
    let mut seed = PlanCriteriaValues::SEED;
    if let Some(home) = home {
        carry_home_fields(&mut seed, home);
    }
    if let Some(moon) = stored_json(conn, "SELECT settings FROM workflow_settings WHERE id = 1")
        .await?
        .and_then(|settings| settings.get("moonAvoidance").cloned())
    {
        seed.moon = repair_moon(&moon);
    }
    write_library(conn, &seed, 1).await?;
    Ok(())
}

/// Moon curves read from a stored document: each band whose curve parses
/// and is in range keeps it, any other band takes the seed's.
fn repair_moon(moon: &serde_json::Value) -> MoonAvoidance {
    let mut repaired = PlanCriteriaValues::SEED.moon;
    for (band, key) in BANDS {
        let curve = moon
            .get(key)
            .and_then(|curve| serde_json::from_value::<MoonAvoidanceCurve>(curve.clone()).ok())
            .filter(|curve| curve.validate_band(key).is_ok());
        if let Some(curve) = curve {
            repaired.set(band, curve);
        }
    }
    repaired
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

pub async fn write_library(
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

pub async fn library_revision(conn: &mut SqliteConnection) -> Result<Revision> {
    let value: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM library_plan_criteria WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    value.map_or(Ok(0), revision)
}

/// The library row in the caller's transaction.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog, a missing row or recorded
/// values that are not valid.
pub async fn read_library(conn: &mut SqliteConnection) -> Result<LibraryPlanCriteria> {
    match library_row(conn).await? {
        LibraryRow::Valid(library) => Ok(library),
        LibraryRow::Invalid { error, .. } => Err(error),
        LibraryRow::Missing => Err(LibraryError::PersistenceFailure(
            "the library planning criteria row is missing".into(),
        )),
    }
}

/// The library row as read by one query.
pub enum LibraryRow {
    /// No row is recorded.
    Missing,
    /// The row's revision is valid and its values are not: the repairable case.
    Invalid {
        /// The row's valid revision: what a repairing save is checked against.
        revision: Revision,
        /// Why the values are not valid, as a `PersistenceFailure`.
        error: LibraryError,
    },
    /// The row and its values are valid.
    Valid(LibraryPlanCriteria),
}

/// The library row, fetched once by its named columns: a query failure, such
/// as a missing column, or a revision that is not valid is an error; recorded
/// values that are not valid are [`LibraryRow::Invalid`].
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog, a schema without a
/// required column, or a revision that is not valid.
pub async fn library_row(conn: &mut SqliteConnection) -> Result<LibraryRow> {
    let Some(row) = sqlx::query(
        "SELECT revision, min_altitude_deg, darkness, moon, min_duration_minutes \
         FROM library_plan_criteria WHERE id = 1",
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(LibraryRow::Missing);
    };
    let revision = revision(row.try_get("revision")?)?;
    Ok(match library_values(&row) {
        Ok(criteria) => LibraryRow::Valid(LibraryPlanCriteria { criteria, revision }),
        Err(error) => LibraryRow::Invalid { revision, error },
    })
}

fn library_values(row: &SqliteRow) -> Result<PlanCriteriaValues> {
    let criteria = PlanCriteriaValues {
        min_altitude_deg: row.try_get("min_altitude_deg")?,
        darkness: from_text(&row.try_get::<String, _>("darkness")?)?,
        moon: from_json(&row.try_get::<String, _>("moon")?)?,
        min_duration_minutes: minutes(row.try_get("min_duration_minutes")?)?,
    };
    criteria.validate().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded library planning criteria: {error}"))
    })?;
    Ok(criteria)
}

pub async fn override_revision(conn: &mut SqliteConnection, project: Uuid) -> Result<Revision> {
    let value: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM project_plan_criteria_override WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    value.map_or(Ok(0), revision)
}

/// The criteria a planning read plans under, in the caller's transaction:
/// the Project's effective values when `project` is set, else the library's,
/// then the caller's `request` values for this read only, each changed field
/// with source `request`.
///
/// # Errors
/// `InvalidInput` naming `criteria.<field>` for invalid request values;
/// `NotFound` for an unknown Project; `PersistenceFailure` for recorded rows
/// that are not valid.
pub async fn effective_in(
    conn: &mut SqliteConnection,
    project: Option<Uuid>,
    request: Option<&PlanCriteriaValues>,
) -> Result<EffectivePlanCriteria> {
    if let Some(request) = request {
        request.validate().map_err(|error| error.within_field("criteria"))?;
    }
    let base = match project {
        Some(project) => {
            require_project(conn, project).await?;
            read_project(conn, project).await?.effective
        }
        None => EffectivePlanCriteria::library(&read_library(conn).await?),
    };
    Ok(request.map_or(base, |request| base.with_request(request)))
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
    read_project_over(conn, project, &library).await
}

/// [`read_project`] for a Project read that is not itself a planning read: a
/// library row whose values are not valid reads as the seed at the row's
/// revision, so the Project still opens and the library's repair stays
/// reachable. Planning reads keep failing on such a row.
///
/// # Errors
/// `PersistenceFailure` for a missing library row, an unreadable catalog or
/// an override that is not valid.
pub async fn read_project_for_display(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<ProjectPlanCriteria> {
    let library = match library_row(conn).await? {
        LibraryRow::Valid(library) => library,
        LibraryRow::Invalid { revision, .. } => {
            LibraryPlanCriteria { criteria: PlanCriteriaValues::SEED, revision }
        }
        LibraryRow::Missing => read_library(conn).await?,
    };
    read_project_over(conn, project, &library).await
}

async fn read_project_over(
    conn: &mut SqliteConnection,
    project: Uuid,
    library: &LibraryPlanCriteria,
) -> Result<ProjectPlanCriteria> {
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
        effective: EffectivePlanCriteria::merge(library, project, &stored, override_revision),
    })
}

fn override_row(row: &SqliteRow) -> Result<(PlanCriteriaOverride, Revision)> {
    let darkness: Option<String> = row.try_get("darkness")?;
    let moon: String = row.try_get("moon")?;
    let stored = PlanCriteriaOverride {
        min_altitude_deg: row.try_get("min_altitude_deg")?,
        darkness: darkness.as_deref().map(from_text).transpose()?,
        moon: stored_override_moon(&moon)?,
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

/// A stored Project Moon override: a band left out inherits, but a band set
/// to null or a key that names no band is not a valid record (contract v3
/// tells absent from null), so it is refused rather than read as
/// inheritance.
fn stored_override_moon(text: &str) -> Result<MoonAvoidanceOverride> {
    let map: serde_json::Map<String, serde_json::Value> = from_json(text)?;
    for (key, value) in &map {
        if !BANDS.iter().any(|(_, name)| name == key) {
            return Err(LibraryError::PersistenceFailure(format!(
                "recorded Project Moon override names unknown band {key:?}"
            )));
        }
        if value.is_null() {
            return Err(LibraryError::PersistenceFailure(format!(
                "recorded Project Moon override sets band {key} to null"
            )));
        }
    }
    from_json(text)
}

/// The Project's lifecycle text; `NotFound` when there is no such Project.
pub async fn require_project(conn: &mut SqliteConnection, project: Uuid) -> Result<String> {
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
