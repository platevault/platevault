// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override Moon penalty settings (spec 063
//! FR-044b), and the import of a Moon curve as a band's override.
//!
//! No library row reads the registry defaults at revision 0; the first save
//! writes revision 1. A Project's override row is replaced whole and kept when
//! a save clears every field, so its revision never resets.

use platevault_model::{
    Band, EffectiveMoonSettings, ImportedMoonCurve, LibraryError, LibraryMoonSettings,
    MoonAvoidanceCurve, MoonCurveFormat, MoonPenaltyOverride, MoonPenaltySettings,
    ProjectMoonSettings, Revision,
};
use sqlx::sqlite::SqliteConnection;
use uuid::Uuid;

use super::plan_criteria::{
    library_revision as criteria_revision, read_library, require_project, write_library,
    LIBRARY_CRITERIA_ID,
};
use super::{conflict, db_revision, from_json, now, revision, to_json};
use super::{Catalog, Result};

/// The identity a Conflict on the library Moon settings names.
pub const LIBRARY_MOON_SETTINGS_ID: Uuid =
    Uuid::from_u128(0x7a3c_51e0_0072_5000_8000_0000_0000_0005);

impl Catalog {
    /// The library's Moon settings at their revision.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a recorded row that
    /// is not valid.
    pub async fn library_moon_settings(&self) -> Result<LibraryMoonSettings> {
        let mut conn = self.reader().await?;
        read_library_moon(&mut conn).await
    }

    /// Save the library's Moon settings over revision `expected` (0 before a
    /// first save).
    ///
    /// # Errors
    /// `InvalidInput` naming the field; `Conflict` naming
    /// [`LIBRARY_MOON_SETTINGS_ID`] at the current revision when `expected` is
    /// stale. Nothing is stored on failure.
    pub async fn save_library_moon_settings(
        &self,
        expected: Revision,
        settings: &MoonPenaltySettings,
    ) -> Result<LibraryMoonSettings> {
        settings.validate()?;
        let saved = audited_write!(
            self,
            &crate::settings_audit::PLAN_CRITERIA,
            crate::settings_audit::plan_criteria_snapshot,
            |conn| {
                let current = moon_revision(conn).await?;
                if current != expected {
                    return Err(conflict(LIBRARY_MOON_SETTINGS_ID, current));
                }
                write_library_moon(conn, settings, current + 1).await?
            }
        );
        Ok(saved)
    }

    /// Restore the registry defaults over revision `expected`, at the next
    /// revision. Every curve override goes off with them.
    ///
    /// # Errors
    /// As [`Self::save_library_moon_settings`].
    pub async fn reset_library_moon_settings(
        &self,
        expected: Revision,
    ) -> Result<LibraryMoonSettings> {
        self.save_library_moon_settings(expected, &MoonPenaltySettings::registry_default()).await
    }

    /// A Project's Moon override, its revision and its effective settings.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure`.
    pub async fn project_moon_settings(&self, project: Uuid) -> Result<ProjectMoonSettings> {
        let mut conn = self.reader().await?;
        require_project(&mut conn, project).await?;
        read_project_moon(&mut conn, project).await
    }

    /// Replace a Project's Moon override over its revision `expected` (0 when
    /// never saved). An unset field inherits from then on.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `InvalidInput` naming the field
    /// (checked on the settings the override gives over the library's), or
    /// `projectId` for a Project that is not Open; `Conflict` naming the
    /// Project when `expected` is stale. Nothing is stored on failure.
    pub async fn save_project_moon_settings(
        &self,
        project: Uuid,
        expected: Revision,
        settings: &MoonPenaltyOverride,
    ) -> Result<ProjectMoonSettings> {
        let saved = write_txn!(self, |conn| {
            let lifecycle = require_project(conn, project).await?;
            if lifecycle != "open" {
                return Err(LibraryError::invalid_field(
                    "projectId",
                    format!("project {project} is {lifecycle} and takes no edit"),
                ));
            }
            let library = read_library_moon(conn).await?;
            EffectiveMoonSettings::merge(&library, project, settings, 0).values.validate()?;
            let current = override_revision(conn, project).await?;
            if current != expected {
                return Err(conflict(project, current));
            }
            sqlx::query(
                "INSERT INTO project_moon_settings_override (project_id, settings, revision, \
                 updated_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (project_id) DO UPDATE SET \
                 settings = excluded.settings, revision = excluded.revision, \
                 updated_at = excluded.updated_at",
            )
            .bind(project.to_string())
            .bind(to_json(settings)?)
            .bind(db_revision(current + 1)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            read_project_moon(conn, project).await?
        });
        Ok(saved)
    }

    /// Keep an imported `(distance, width)` as `band`'s curve in the library
    /// criteria and turn that band's curve override on, in one transaction.
    /// Nothing else changes: no other band, no other setting.
    ///
    /// # Errors
    /// `InvalidInput` naming `curve.distanceDeg` or `curve.widthDays`;
    /// `Conflict` naming [`LIBRARY_CRITERIA_ID`] or [`LIBRARY_MOON_SETTINGS_ID`]
    /// at the current revision when either expected revision is stale.
    /// Nothing is stored on failure.
    pub async fn import_moon_curve(
        &self,
        band: Band,
        curve: MoonAvoidanceCurve,
        format: MoonCurveFormat,
        expected_criteria_revision: Revision,
        expected_moon_revision: Revision,
    ) -> Result<ImportedMoonCurve> {
        format.validate(band, &curve)?;
        let saved = audited_write!(
            self,
            &crate::settings_audit::PLAN_CRITERIA,
            crate::settings_audit::plan_criteria_snapshot,
            |conn| {
                let current = criteria_revision(conn).await?;
                if current != expected_criteria_revision {
                    return Err(conflict(LIBRARY_CRITERIA_ID, current));
                }
                let current_moon = moon_revision(conn).await?;
                if current_moon != expected_moon_revision {
                    return Err(conflict(LIBRARY_MOON_SETTINGS_ID, current_moon));
                }
                let mut criteria = read_library(conn).await?.criteria;
                criteria.moon.set(band, curve);
                let mut settings = read_library_moon(conn).await?.settings;
                settings.curve_override.insert(band);
                ImportedMoonCurve {
                    criteria: write_library(conn, &criteria, current + 1).await?,
                    moon_settings: write_library_moon(conn, &settings, current_moon + 1).await?,
                }
            }
        );
        Ok(saved)
    }
}

async fn moon_revision(conn: &mut SqliteConnection) -> Result<Revision> {
    let value: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM library_moon_settings WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    value.map_or(Ok(0), revision)
}

async fn override_revision(conn: &mut SqliteConnection, project: Uuid) -> Result<Revision> {
    let value: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM project_moon_settings_override WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    value.map_or(Ok(0), revision)
}

async fn write_library_moon(
    conn: &mut SqliteConnection,
    settings: &MoonPenaltySettings,
    revision: Revision,
) -> Result<LibraryMoonSettings> {
    sqlx::query(
        "INSERT INTO library_moon_settings (id, settings, revision, updated_at) \
         VALUES (1, ?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET settings = excluded.settings, \
         revision = excluded.revision, updated_at = excluded.updated_at",
    )
    .bind(to_json(settings)?)
    .bind(db_revision(revision)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(LibraryMoonSettings { settings: settings.clone(), revision })
}

/// The library row, or the registry defaults at revision 0 when none is
/// recorded.
pub async fn read_library_moon(conn: &mut SqliteConnection) -> Result<LibraryMoonSettings> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT settings, revision FROM library_moon_settings WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    let Some((text, stored)) = row else {
        return Ok(LibraryMoonSettings {
            settings: MoonPenaltySettings::registry_default(),
            revision: 0,
        });
    };
    let settings: MoonPenaltySettings = from_json(&text)?;
    settings.validate().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded library Moon settings: {error}"))
    })?;
    Ok(LibraryMoonSettings { settings, revision: revision(stored)? })
}

/// A Project's override row (none reads as empty) and the settings it plans
/// under.
pub async fn read_project_moon(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<ProjectMoonSettings> {
    let library = read_library_moon(conn).await?;
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT settings, revision FROM project_moon_settings_override WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let (stored, override_revision) = match row {
        Some((text, stored)) => (from_json::<MoonPenaltyOverride>(&text)?, revision(stored)?),
        None => (MoonPenaltyOverride::default(), 0),
    };
    Ok(ProjectMoonSettings {
        project_id: project,
        effective: EffectiveMoonSettings::merge(&library, project, &stored, override_revision),
        r#override: stored,
        revision: override_revision,
    })
}
