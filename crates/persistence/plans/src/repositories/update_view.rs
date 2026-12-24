// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::missing_errors_doc,
    clippy::type_complexity,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    dead_code
)]

//! Repository methods for `materialization_update_plan` and related tables
//! (spec 062 US3/US5 FR-055–FR-059, FR-093–FR-100).
//!
//! All functions operate on a caller-supplied `SqliteConnection` inside a
//! `BEGIN IMMEDIATE` transaction. None of these functions commit or roll back.
//!
//! ## Schema notes
//!
//! `materialization_update_plan` DB state `draft` maps to contract `open`.
//! Conflict count is derived at query time from `materialization_plan_entry
//! WHERE collision_state = 'collision'`.

use sqlx::SqliteConnection;

use persistence_core::{DbError, DbResult};

mod plan_crud;
pub use plan_crud::*;
mod snapshots;
pub use snapshots::*;

// ── Row types ─────────────────────────────────────────────────────────────────

/// Full `spec062_project` projection including both head columns.
#[derive(Debug, Clone)]
pub struct ProjectMatRow {
    pub row_id: i64,
    pub public_id: String,
    pub membership_head_revision_row_id: Option<i64>,
    pub membership_head_generation: i64,
    pub materialization_head_snapshot_row_id: Option<i64>,
    pub materialization_head_generation: i64,
}

/// A `materialization_update_plan` row.
#[derive(Debug, Clone)]
pub struct UpdatePlanRow {
    pub row_id: i64,
    pub public_id: String,
    pub project_row_id: i64,
    pub base_snapshot_row_id: Option<i64>,
    pub target_membership_revision_row_id: i64,
    /// DB value: `draft`, `approved`, `applying`, `stopped`, `applied`,
    /// `failed`, `discarded`, or `stale`. Maps to contract `open` for `draft`.
    pub state: String,
    pub content_digest: String,
    pub session_count: i64,
    pub item_count: i64,
    pub source_frame_count: i64,
    pub source_byte_count: i64,
    pub remaining_session_count: i64,
    pub next_session_row_id: Option<i64>,
    pub actor_row_id: i64,
    pub created_at: String,
}

/// One `materialization_plan_entry` row.
#[derive(Debug, Clone)]
pub struct PlanEntryRow {
    pub row_id: i64,
    pub public_id: String,
    pub plan_row_id: i64,
    pub session_row_id: i64,
    pub frame_row_id: i64,
    pub destination_root_row_id: i64,
    pub relative_path: String,
    pub approved_fingerprint: String,
    pub collision_state: String,
    pub ordinal: i64,
}

/// One pinned-session row from `materialization_update_plan_session`.
#[derive(Debug, Clone)]
pub struct PlanSessionRow {
    pub session_row_id: i64,
    pub session_public_id: String,
    pub ordinal: i64,
}

/// One overlay-mapping row from `materialization_plan_overlay_mapping`.
#[derive(Debug, Clone)]
pub struct OverlayMappingRow {
    pub predecessor_entry_row_id: i64,
    pub predecessor_entry_public_id: String,
    pub replacement_plan_entry_row_id: Option<i64>,
    pub replacement_plan_entry_public_id: Option<String>,
    pub exclusion_reason_code: Option<String>,
    pub ordinal: i64,
}

/// `spec062_destination_root` row.
#[derive(Debug, Clone)]
pub struct DestinationRootSnapshot {
    pub row_id: i64,
    pub public_id: String,
}

/// A frame row with source information for plan generation.
#[derive(Debug, Clone)]
pub struct SessionFrameRow {
    pub frame_row_id: i64,
    pub frame_public_id: String,
    pub file_row_id: i64,
    pub byte_size: i64,
}

// ── Project helpers ───────────────────────────────────────────────────────────

/// Fetch full `spec062_project` row.
pub async fn get_project(conn: &mut SqliteConnection, public_id: &str) -> DbResult<ProjectMatRow> {
    let row: Option<(i64, String, Option<i64>, i64, Option<i64>, i64)> = sqlx::query_as(
        "SELECT row_id, public_id,
                membership_head_revision_row_id, membership_head_generation,
                materialization_head_snapshot_row_id, materialization_head_generation
         FROM spec062_project WHERE public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?;

    row.map(|(row_id, public_id, mem_rev, mem_gen, mat_snap, mat_gen)| ProjectMatRow {
        row_id,
        public_id,
        membership_head_revision_row_id: mem_rev,
        membership_head_generation: mem_gen,
        materialization_head_snapshot_row_id: mat_snap,
        materialization_head_generation: mat_gen,
    })
    .ok_or_else(|| DbError::NotFound(format!("spec062_project {public_id}")))
}

/// Count sessions in the membership revision not present in the base snapshot.
pub async fn count_unmaterialized_sessions(
    conn: &mut SqliteConnection,
    membership_revision_row_id: i64,
    base_snapshot_row_id: Option<i64>,
) -> DbResult<i64> {
    let count: (i64,) = match base_snapshot_row_id {
        None => {
            sqlx::query_as(
                "SELECT COUNT(*) FROM project_membership_revision_session
             WHERE revision_row_id = ?",
            )
            .bind(membership_revision_row_id)
            .fetch_one(&mut *conn)
            .await?
        }
        Some(snap) => {
            sqlx::query_as(
                "SELECT COUNT(*) FROM project_membership_revision_session pmrs
             WHERE pmrs.revision_row_id = ?
               AND pmrs.session_row_id NOT IN (
                   SELECT session_row_id
                   FROM project_materialization_snapshot_session
                   WHERE snapshot_row_id = ?
               )",
            )
            .bind(membership_revision_row_id)
            .bind(snap)
            .fetch_one(&mut *conn)
            .await?
        }
    };
    Ok(count.0)
}

/// List unmaterialized sessions (row_id, public_id, created_at) ordered by row_id.
pub async fn list_unmaterialized_sessions(
    conn: &mut SqliteConnection,
    membership_revision_row_id: i64,
    base_snapshot_row_id: Option<i64>,
    from_row_id: Option<i64>,
    limit: i64,
) -> DbResult<Vec<(i64, String, String)>> {
    let rows: Vec<(i64, String, String)> = match (base_snapshot_row_id, from_row_id) {
        (None, None) => {
            sqlx::query_as(
                "SELECT s.row_id, s.public_id, s.created_at
             FROM project_membership_revision_session pmrs
             INNER JOIN session s ON s.row_id = pmrs.session_row_id
             WHERE pmrs.revision_row_id = ?
             ORDER BY s.row_id ASC LIMIT ?",
            )
            .bind(membership_revision_row_id)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?
        }
        (None, Some(from)) => {
            sqlx::query_as(
                "SELECT s.row_id, s.public_id, s.created_at
             FROM project_membership_revision_session pmrs
             INNER JOIN session s ON s.row_id = pmrs.session_row_id
             WHERE pmrs.revision_row_id = ? AND s.row_id >= ?
             ORDER BY s.row_id ASC LIMIT ?",
            )
            .bind(membership_revision_row_id)
            .bind(from)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?
        }
        (Some(snap), None) => {
            sqlx::query_as(
                "SELECT s.row_id, s.public_id, s.created_at
             FROM project_membership_revision_session pmrs
             INNER JOIN session s ON s.row_id = pmrs.session_row_id
             WHERE pmrs.revision_row_id = ?
               AND s.row_id NOT IN (
                   SELECT session_row_id
                   FROM project_materialization_snapshot_session
                   WHERE snapshot_row_id = ?
               )
             ORDER BY s.row_id ASC LIMIT ?",
            )
            .bind(membership_revision_row_id)
            .bind(snap)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?
        }
        (Some(snap), Some(from)) => {
            sqlx::query_as(
                "SELECT s.row_id, s.public_id, s.created_at
             FROM project_membership_revision_session pmrs
             INNER JOIN session s ON s.row_id = pmrs.session_row_id
             WHERE pmrs.revision_row_id = ? AND s.row_id >= ?
               AND s.row_id NOT IN (
                   SELECT session_row_id
                   FROM project_materialization_snapshot_session
                   WHERE snapshot_row_id = ?
               )
             ORDER BY s.row_id ASC LIMIT ?",
            )
            .bind(membership_revision_row_id)
            .bind(from)
            .bind(snap)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?
        }
    };
    Ok(rows)
}

/// Fetch frame rows for a session, ordered by ordinal.
pub async fn list_session_frames_for_plan(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<Vec<SessionFrameRow>> {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT fr.row_id, fr.public_id, fr.file_row_id, fr.byte_size
         FROM session_frame sf
         INNER JOIN frame_record fr ON fr.row_id = sf.frame_row_id
         WHERE sf.session_row_id = ?
         ORDER BY sf.ordinal ASC",
    )
    .bind(session_row_id)
    .fetch_all(&mut *conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|(row_id, pub_id, file_row_id, byte_size)| SessionFrameRow {
            frame_row_id: row_id,
            frame_public_id: pub_id,
            file_row_id,
            byte_size,
        })
        .collect())
}

/// Fetch `spec062_destination_root` for a project (first by row_id).
pub async fn get_destination_root(
    conn: &mut SqliteConnection,
    project_row_id: i64,
) -> DbResult<DestinationRootSnapshot> {
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT row_id, public_id FROM spec062_destination_root
         WHERE project_row_id = ? ORDER BY row_id ASC LIMIT 1",
    )
    .bind(project_row_id)
    .fetch_optional(&mut *conn)
    .await?;

    row.map(|(row_id, public_id)| DestinationRootSnapshot { row_id, public_id })
        .ok_or_else(|| DbError::NotFound(format!("destination_root project={project_row_id}")))
}

/// Return true if a `materialized_entry` already occupies the destination path.
pub async fn destination_path_exists(
    conn: &mut SqliteConnection,
    project_row_id: i64,
    destination_root_row_id: i64,
    relative_path: &str,
) -> DbResult<bool> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT row_id FROM materialized_entry
         WHERE project_row_id = ? AND destination_root_row_id = ? AND relative_path = ?",
    )
    .bind(project_row_id)
    .bind(destination_root_row_id)
    .bind(relative_path)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.is_some())
}
