// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Matching-settings writes (spec 062 `matching_settings.update`).
//!
//! Every function runs on the caller's connection, inside the caller's
//! transaction. Values are taken in the stored integer units: ppm, micro
//! degrees and milli degrees Celsius.

use persistence_core::DbResult;
use sqlx::SqliteConnection;

/// One settings revision row to insert, in stored units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSettingsRevision<'a> {
    pub public_id: &'a str,
    pub revision_number: i64,
    /// `[same coverage, same centre, same rotation, sibling coverage,
    /// sibling centre, sibling rotation, overlap min, overlap max,
    /// thermal moderate, thermal severe, flat normal, flat red, flat age]`.
    pub values: [i64; 13],
    pub canonical_digest: &'a str,
    pub actor_row_id: i64,
    pub command_row_id: i64,
    pub created_sequence: i64,
    pub created_at: &'a str,
    /// `(camera_row_id, kind, fresh_age_days, red_age_days)`.
    pub camera_policies: Vec<(i64, &'a str, i64, i64)>,
}

/// One `audit_log_entry` row for a settings update attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsAudit<'a> {
    pub audit_id: &'a str,
    pub entity_id: &'a str,
    pub from_state: &'a str,
    pub to_state: Option<&'a str>,
    pub trigger: &'a str,
    /// `applied` or `refused`.
    pub outcome: &'a str,
    pub command_id: &'a str,
    pub at: &'a str,
    pub payload: &'a str,
    pub reason_code: &'a str,
}

/// Whether any settings revision has been accepted yet.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn settings_head_exists(conn: &mut SqliteConnection) -> DbResult<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM matching_settings_head")
        .fetch_one(&mut *conn)
        .await?;
    Ok(n > 0)
}

/// A prior command with the same public ID.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct PriorCommand {
    /// `canonical_payload_digest`.
    pub digest: String,
    /// `applied`, `refused`, ...
    pub state: String,
    /// The recorded response, or the recorded refusal error, as JSON.
    pub response: Option<String>,
}

/// The prior command with this public ID, if any.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn find_command(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<PriorCommand>> {
    Ok(sqlx::query_as(
        "SELECT canonical_payload_digest AS digest, state, response_json AS response
         FROM command_execution WHERE public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Insert an executing command row; returns its row ID.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn insert_executing_command(
    conn: &mut SqliteConnection,
    public_id: &str,
    actor_row_id: i64,
    operation: &str,
    payload_digest: &str,
    at: &str,
) -> DbResult<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO command_execution
             (public_id, actor_row_id, operation, canonical_payload_digest, state,
              created_at, started_at, finished_at)
         VALUES (?, ?, ?, ?, 'executing', ?, ?, NULL) RETURNING row_id",
    )
    .bind(public_id)
    .bind(actor_row_id)
    .bind(operation)
    .bind(payload_digest)
    .bind(at)
    .bind(at)
    .fetch_one(&mut *conn)
    .await?)
}

/// Mark a command applied with its recorded response.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn finish_command_applied(
    conn: &mut SqliteConnection,
    row_id: i64,
    at: &str,
    response_json: &str,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE command_execution SET state = 'applied', finished_at = ?, response_json = ?
         WHERE row_id = ?",
    )
    .bind(at)
    .bind(response_json)
    .bind(row_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Mark a command refused with its error code and the refusal as JSON, so
/// a replay returns the same refusal.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn finish_command_refused(
    conn: &mut SqliteConnection,
    row_id: i64,
    at: &str,
    error_code: &str,
    error_json: &str,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE command_execution
         SET state = 'refused', finished_at = ?, error_code = ?, response_json = ?
         WHERE row_id = ?",
    )
    .bind(at)
    .bind(error_code)
    .bind(error_json)
    .bind(row_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The row ID of the camera with this public ID, if it exists.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn camera_row_id(conn: &mut SqliteConnection, public_id: &str) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM camera WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// Insert one settings revision and its camera overrides; returns its row.
/// The predecessor is the current head.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn insert_settings_revision(
    conn: &mut SqliteConnection,
    rev: &NewSettingsRevision<'_>,
) -> DbResult<i64> {
    let mut query = sqlx::query_scalar(
        "INSERT INTO matching_settings_revision (
             public_id, revision_number, predecessor_revision_row_id,
             same_session_coverage_min_ppm, same_session_centre_max_ppm,
             same_session_rotation_max_udeg, sibling_coverage_min_ppm, sibling_centre_max_ppm,
             sibling_rotation_max_udeg, mosaic_overlap_min_ppm, mosaic_overlap_max_ppm,
             dark_thermal_moderate_millic, dark_thermal_severe_millic,
             flat_orientation_normal_udeg, flat_orientation_red_udeg, flat_red_age_days,
             canonical_digest, actor_row_id, command_row_id, created_sequence, created_at)
         VALUES (?, ?, (SELECT head_revision_row_id FROM matching_settings_head WHERE singleton = 1),
                 ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING row_id",
    )
    .bind(rev.public_id)
    .bind(rev.revision_number);
    for value in rev.values {
        query = query.bind(value);
    }
    let row_id: i64 = query
        .bind(rev.canonical_digest)
        .bind(rev.actor_row_id)
        .bind(rev.command_row_id)
        .bind(rev.created_sequence)
        .bind(rev.created_at)
        .fetch_one(&mut *conn)
        .await?;
    for &(camera_row_id, kind, fresh, red) in &rev.camera_policies {
        sqlx::query(
            "INSERT INTO matching_settings_camera_policy
                 (settings_revision_row_id, camera_row_id, kind, fresh_age_days, red_age_days)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(row_id)
        .bind(camera_row_id)
        .bind(kind)
        .bind(fresh)
        .bind(red)
        .execute(&mut *conn)
        .await?;
    }
    Ok(row_id)
}

/// Point the head at `revision_row`, by compare-and-set on the base
/// revision number (`0` creates the head). Returns whether it moved.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn move_settings_head(
    conn: &mut SqliteConnection,
    base_revision_number: i64,
    revision_row: i64,
) -> DbResult<bool> {
    let moved = if base_revision_number == 0 {
        sqlx::query(
            "INSERT INTO matching_settings_head (singleton, head_revision_row_id, head_generation)
             VALUES (1, ?, 0) ON CONFLICT (singleton) DO NOTHING",
        )
        .bind(revision_row)
        .execute(&mut *conn)
        .await?
    } else {
        sqlx::query(
            "UPDATE matching_settings_head
             SET head_revision_row_id = ?, head_generation = head_generation + 1
             WHERE singleton = 1 AND head_revision_row_id =
                 (SELECT row_id FROM matching_settings_revision WHERE revision_number = ?)",
        )
        .bind(revision_row)
        .bind(base_revision_number)
        .execute(&mut *conn)
        .await?
    };
    Ok(moved.rows_affected() == 1)
}

/// Record one settings update attempt in `audit_log_entry`.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn insert_settings_audit(
    conn: &mut SqliteConnection,
    audit: &SettingsAudit<'_>,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO audit_log_entry (audit_id, entity_type, entity_id, from_state, to_state,
             trigger, actor, outcome, severity, request_id, at, payload, reason_code)
         VALUES (?, 'matching_settings', ?, ?, ?, ?, 'user', ?, 'workflow', ?, ?, ?, ?)",
    )
    .bind(audit.audit_id)
    .bind(audit.entity_id)
    .bind(audit.from_state)
    .bind(audit.to_state)
    .bind(audit.trigger)
    .bind(audit.outcome)
    .bind(audit.command_id)
    .bind(audit.at)
    .bind(audit.payload)
    .bind(audit.reason_code)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Enable foreign-key enforcement on a connection before its transaction.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on SQL errors.
pub async fn enable_foreign_keys(conn: &mut SqliteConnection) -> DbResult<()> {
    sqlx::query("PRAGMA foreign_keys = ON").execute(&mut *conn).await?;
    Ok(())
}
