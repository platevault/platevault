// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Matching-settings revision reads (spec 062 `matching_settings.get` and
//! `.validate`). Values are returned in the stored integer units: ppm, micro
//! degrees and milli degrees Celsius; the use case converts them.

use persistence_core::{DbError, DbResult};
use sqlx::SqliteConnection;

/// One stored settings revision in raw database units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsRevisionView {
    pub row_id: i64,
    pub revision_number: i64,
    pub same_session_coverage_min_ppm: i64,
    pub same_session_centre_max_ppm: i64,
    pub same_session_rotation_max_udeg: i64,
    pub sibling_coverage_min_ppm: i64,
    pub sibling_centre_max_ppm: i64,
    pub sibling_rotation_max_udeg: i64,
    pub mosaic_overlap_min_ppm: i64,
    pub mosaic_overlap_max_ppm: i64,
    pub dark_thermal_moderate_millic: i64,
    pub dark_thermal_severe_millic: i64,
    pub flat_orientation_normal_udeg: i64,
    pub flat_orientation_red_udeg: i64,
    pub flat_red_age_days: i64,
    pub actor_public_id: String,
    pub created_at: String,
    /// Per-camera calibration-age overrides in `(camera, kind)` order.
    pub camera_policies: Vec<CameraPolicyView>,
}

/// One per-camera dark or bias age override.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraPolicyView {
    pub camera_public_id: String,
    pub kind: String,
    pub fresh_age_days: i64,
    pub red_age_days: i64,
}

#[derive(sqlx::FromRow)]
struct RevisionRow {
    row_id: i64,
    revision_number: i64,
    same_session_coverage_min_ppm: i64,
    same_session_centre_max_ppm: i64,
    same_session_rotation_max_udeg: i64,
    sibling_coverage_min_ppm: i64,
    sibling_centre_max_ppm: i64,
    sibling_rotation_max_udeg: i64,
    mosaic_overlap_min_ppm: i64,
    mosaic_overlap_max_ppm: i64,
    dark_thermal_moderate_millic: i64,
    dark_thermal_severe_millic: i64,
    flat_orientation_normal_udeg: i64,
    flat_orientation_red_udeg: i64,
    flat_red_age_days: i64,
    actor_public_id: String,
    created_at: String,
}

/// The settings revision with `revision_number`, or the accepted head when
/// `revision_number` is `None`.
///
/// # Errors
///
/// `DbError::NotFound` when that revision does not exist, or when no head
/// exists yet.
pub async fn fetch_settings_revision(
    conn: &mut SqliteConnection,
    revision_number: Option<i64>,
) -> DbResult<SettingsRevisionView> {
    let row: Option<RevisionRow> = sqlx::query_as(
        "SELECT r.row_id, r.revision_number,
                r.same_session_coverage_min_ppm, r.same_session_centre_max_ppm,
                r.same_session_rotation_max_udeg, r.sibling_coverage_min_ppm,
                r.sibling_centre_max_ppm, r.sibling_rotation_max_udeg,
                r.mosaic_overlap_min_ppm, r.mosaic_overlap_max_ppm,
                r.dark_thermal_moderate_millic, r.dark_thermal_severe_millic,
                r.flat_orientation_normal_udeg, r.flat_orientation_red_udeg,
                r.flat_red_age_days, a.public_id AS actor_public_id, r.created_at
         FROM matching_settings_revision r
         JOIN spec062_actor a ON a.row_id = r.actor_row_id
         WHERE (?1 IS NOT NULL AND r.revision_number = ?1)
            OR (?1 IS NULL AND r.row_id =
                (SELECT head_revision_row_id FROM matching_settings_head WHERE singleton = 1))",
    )
    .bind(revision_number)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(r) = row else {
        return Err(DbError::NotFound(format!(
            "matching_settings_revision revision_number={revision_number:?}"
        )));
    };
    let policies: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT c.public_id, p.kind, p.fresh_age_days, p.red_age_days
         FROM matching_settings_camera_policy p
         JOIN camera c ON c.row_id = p.camera_row_id
         WHERE p.settings_revision_row_id = ?
         ORDER BY c.public_id, p.kind",
    )
    .bind(r.row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(SettingsRevisionView {
        row_id: r.row_id,
        revision_number: r.revision_number,
        same_session_coverage_min_ppm: r.same_session_coverage_min_ppm,
        same_session_centre_max_ppm: r.same_session_centre_max_ppm,
        same_session_rotation_max_udeg: r.same_session_rotation_max_udeg,
        sibling_coverage_min_ppm: r.sibling_coverage_min_ppm,
        sibling_centre_max_ppm: r.sibling_centre_max_ppm,
        sibling_rotation_max_udeg: r.sibling_rotation_max_udeg,
        mosaic_overlap_min_ppm: r.mosaic_overlap_min_ppm,
        mosaic_overlap_max_ppm: r.mosaic_overlap_max_ppm,
        dark_thermal_moderate_millic: r.dark_thermal_moderate_millic,
        dark_thermal_severe_millic: r.dark_thermal_severe_millic,
        flat_orientation_normal_udeg: r.flat_orientation_normal_udeg,
        flat_orientation_red_udeg: r.flat_orientation_red_udeg,
        flat_red_age_days: r.flat_red_age_days,
        actor_public_id: r.actor_public_id,
        created_at: r.created_at,
        camera_policies: policies
            .into_iter()
            .map(|(camera_public_id, kind, fresh_age_days, red_age_days)| CameraPolicyView {
                camera_public_id,
                kind,
                fresh_age_days,
                red_age_days,
            })
            .collect(),
    })
}
