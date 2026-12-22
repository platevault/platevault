// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── search ───────────────────────────────────────────────────────────────────

/// Row from the target search query: id, resolved label, and the best
/// matching alias (if the match came via an alias rather than the primary
/// designation).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TargetSearchRow {
    pub id: String,
    pub label: String,
    pub alias_match: Option<String>,
}

/// Search `canonical_target` by primary designation or alias, `like_pattern`
/// already wrapped in `%...%`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn search_targets_by_like(
    pool: &SqlitePool,
    like_pattern: &str,
) -> DbResult<Vec<TargetSearchRow>> {
    let rows = sqlx::query_as::<_, TargetSearchRow>(
        // spec 036 reconciliation: query the gen-3 canonical_target / target_alias
        // tables (the legacy spec-013 targets / target_aliases were retired).
        "SELECT t.id, COALESCE(t.display_alias, t.primary_designation) AS label,
                (SELECT ta.alias FROM target_alias ta
                 WHERE ta.target_id = t.id
                   AND ta.normalized LIKE ? ESCAPE '\\'
                 LIMIT 1) AS alias_match
         FROM canonical_target t
         WHERE LOWER(t.primary_designation) LIKE ? ESCAPE '\\'
            OR EXISTS (
                SELECT 1 FROM target_alias ta2
                WHERE ta2.target_id = t.id
                  AND ta2.normalized LIKE ? ESCAPE '\\'
            )
         ORDER BY t.primary_designation ASC
         LIMIT 10",
    )
    .bind(like_pattern)
    .bind(like_pattern)
    .bind(like_pattern)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// A generic `(id, label)` row shared by the recent-target, session-search,
/// recent-session, and recent-project queries.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IdLabelRow {
    pub id: String,
    pub label: String,
}

/// Most-recently-resolved `canonical_target` rows.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn recent_targets(pool: &SqlitePool) -> DbResult<Vec<IdLabelRow>> {
    let rows = sqlx::query_as::<_, IdLabelRow>(
        "SELECT id, COALESCE(display_alias, primary_designation) AS label FROM canonical_target \
         ORDER BY resolved_at DESC LIMIT 5",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Search `acquisition_session` by `session_key`, `like_pattern` already
/// wrapped in `%...%`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn search_sessions_by_like(
    pool: &SqlitePool,
    like_pattern: &str,
) -> DbResult<Vec<IdLabelRow>> {
    let rows = sqlx::query_as::<_, IdLabelRow>(
        "SELECT id, session_key AS label
         FROM acquisition_session
         WHERE LOWER(session_key) LIKE ? ESCAPE '\\'
         ORDER BY created_at DESC
         LIMIT 10",
    )
    .bind(like_pattern)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Most-recently-created `acquisition_session` rows.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn recent_sessions(pool: &SqlitePool) -> DbResult<Vec<IdLabelRow>> {
    let rows = sqlx::query_as::<_, IdLabelRow>(
        "SELECT id, session_key AS label
         FROM acquisition_session
         ORDER BY created_at DESC
         LIMIT 5",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Row from the project search query.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProjectSearchRow {
    pub id: String,
    pub name: String,
    pub lifecycle: String,
}

/// Search `projects` by `name`, `like_pattern` already wrapped in `%...%`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn search_projects_by_like(
    pool: &SqlitePool,
    like_pattern: &str,
) -> DbResult<Vec<ProjectSearchRow>> {
    let rows = sqlx::query_as::<_, ProjectSearchRow>(
        "SELECT id, name, lifecycle
         FROM projects
         WHERE LOWER(name) LIKE ? ESCAPE '\\'
         ORDER BY name ASC
         LIMIT 10",
    )
    .bind(like_pattern)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Most-recently-created `projects` rows.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn recent_projects(pool: &SqlitePool) -> DbResult<Vec<IdLabelRow>> {
    let rows = sqlx::query_as::<_, IdLabelRow>(
        "SELECT id, name AS label FROM projects ORDER BY created_at DESC LIMIT 5",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

// ── sessions ─────────────────────────────────────────────────────────────────

/// `acquisition_session` row joined with its canonical target (spec 035
/// US4/T044). Shared by `sessions.list` and `sessions.get`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SessionJoinRow {
    pub id: String,
    pub session_key: String,
    pub target_id: Option<String>,
    pub frame_ids: String,
    pub created_at: String,
    pub canonical_target_id: Option<String>,
    pub canonical_target_name: Option<String>,
}

/// All `acquisition_session` rows, newest first.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn list_sessions_joined(pool: &SqlitePool) -> DbResult<Vec<SessionJoinRow>> {
    list_sessions_joined_paginated(pool, None, None).await
}

/// Paginated variant of [`list_sessions_joined`].
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn list_sessions_joined_paginated(
    pool: &SqlitePool,
    limit: Option<u32>,
    offset: Option<u32>,
) -> DbResult<Vec<SessionJoinRow>> {
    let sql = match (limit, offset) {
        (Some(l), Some(o)) => format!(
            "SELECT s.id, s.session_key, s.target_id, s.frame_ids, s.created_at, \
                    s.canonical_target_id, ct.primary_designation AS canonical_target_name \
             FROM acquisition_session s \
             LEFT JOIN canonical_target ct ON ct.id = s.canonical_target_id \
             ORDER BY s.created_at DESC LIMIT {l} OFFSET {o}"
        ),
        (Some(l), None) => format!(
            "SELECT s.id, s.session_key, s.target_id, s.frame_ids, s.created_at, \
                    s.canonical_target_id, ct.primary_designation AS canonical_target_name \
             FROM acquisition_session s \
             LEFT JOIN canonical_target ct ON ct.id = s.canonical_target_id \
             ORDER BY s.created_at DESC LIMIT {l}"
        ),
        _ => "SELECT s.id, s.session_key, s.target_id, s.frame_ids, s.created_at, \
                    s.canonical_target_id, ct.primary_designation AS canonical_target_name \
             FROM acquisition_session s \
             LEFT JOIN canonical_target ct ON ct.id = s.canonical_target_id \
             ORDER BY s.created_at DESC"
            .to_owned(),
    };
    // AssertSqlSafe: limit/offset are u32 literals formatted directly — no user strings.
    let rows =
        sqlx::query_as::<_, SessionJoinRow>(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await?;
    Ok(rows)
}

/// A single `acquisition_session` row by id.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn get_session_joined(pool: &SqlitePool, id: &str) -> DbResult<Option<SessionJoinRow>> {
    let row = sqlx::query_as::<_, SessionJoinRow>(
        "SELECT s.id, s.session_key, s.target_id, s.frame_ids, s.created_at,
                s.canonical_target_id, ct.primary_designation AS canonical_target_name
         FROM acquisition_session s
         LEFT JOIN canonical_target ct ON ct.id = s.canonical_target_id
         WHERE s.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Canonical precedence for a session's linked target id (legacy `target_id`
/// wins over spec-035's `canonical_target_id` when both happen to be set).
///
/// Reviewer seq=277: `q_targets_mgmt::session_counts_by_target` and
/// `app_core::sessions::{list_sessions, get_session}` MUST agree on this
/// order — a session can end up with both columns set (`backfill_session_
/// targets` only gates on `canonical_target_id IS NULL`, not on `target_id`),
/// and disagreeing precedence would attribute the same session to two
/// different targets depending which code path reads it. Both call sites use
/// this single function so they can't re-drift.
#[must_use]
pub fn resolve_session_target_id(
    target_id: Option<String>,
    canonical_target_id: Option<String>,
) -> Option<String> {
    target_id.or(canonical_target_id)
}

/// Row from `acquisition_fingerprint` supplementary metadata dimensions.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FingerprintRow {
    pub gain: Option<f64>,
    pub filter_name: Option<String>,
    pub binning: Option<String>,
    pub optic_train: Option<String>,
    pub observing_night_date: Option<String>,
}

/// `acquisition_fingerprint` row for a session, if present.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn get_fingerprint(
    pool: &SqlitePool,
    session_id: &str,
) -> DbResult<Option<FingerprintRow>> {
    let row = sqlx::query_as::<_, FingerprintRow>(
        "SELECT gain, filter_name, binning, optic_train, observing_night_date
         FROM acquisition_fingerprint
         WHERE id = ?",
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Active (non-`missing`) `(count, total_size_bytes)` for a set of
/// `file_record` ids (spec 048 US1, INV-5). Empty `ids` short-circuits to
/// `(0, 0)` without querying.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn active_frame_summary(pool: &SqlitePool, ids: &[String]) -> DbResult<(i64, i64)> {
    if ids.is_empty() {
        return Ok((0, 0));
    }
    let mut builder = sqlx::QueryBuilder::new(
        "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM file_record \
         WHERE state != 'missing' AND id IN (",
    );
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id);
    }
    separated.push_unseparated(")");
    let (count, total): (i64, i64) = builder.build_query_as().fetch_one(pool).await?;
    Ok((count, total))
}

/// Sum of real per-frame `exposure_s` for the active (non-`missing`)
/// `file_record` ids of a session (#775). Empty `ids` short-circuits to `0.0`.
///
/// `file_record` carries no exposure column; the real value lives on
/// `inbox_file_metadata`, keyed by `(inbox_item_id, relative_file_path)` where
/// `relative_file_path` is the file's full path relative to its scan root
/// (confirmed: `app_inbox::confirm` joins it directly onto the root's
/// absolute path). So a frame's exposure is found by matching
/// `file_record.relative_path` against an `inbox_file_metadata` row reachable
/// from an `inbox_items` row sharing `file_record.root_id`. The inner query
/// groups by `fr.id` (picking the one real value with `MAX`, nulls ignored)
/// before summing, so a root with multiple inbox groups can never fan out a
/// single frame into multiple summed rows.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn active_frame_exposure_seconds(pool: &SqlitePool, ids: &[String]) -> DbResult<f64> {
    if ids.is_empty() {
        return Ok(0.0);
    }
    let mut builder = sqlx::QueryBuilder::new(
        "SELECT COALESCE(SUM(per_frame.exposure_s), 0.0) FROM ( \
             SELECT fr.id, MAX(ifm.exposure_s) AS exposure_s \
             FROM file_record fr \
             LEFT JOIN inbox_items ii ON ii.root_id = fr.root_id \
             LEFT JOIN inbox_file_metadata ifm \
                 ON ifm.inbox_item_id = ii.id AND ifm.relative_file_path = fr.relative_path \
             WHERE fr.state != 'missing' AND fr.id IN (",
    );
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id);
    }
    separated.push_unseparated(") GROUP BY fr.id) AS per_frame");
    let (total,): (f64,) = builder.build_query_as().fetch_one(pool).await?;
    Ok(total)
}

/// The DISTINCT per-sub `exposure_s` values across a session's active
/// (non-`missing`) frames (#1218), ascending. Frames with no reachable
/// metadata row contribute nothing rather than a `NULL` entry.
///
/// Exposure is NOT part of `session_key` (`crates/sessions/src/key.rs`), so a
/// session can legitimately hold more than one per-sub exposure; callers need
/// the distinct set, not the [`active_frame_exposure_seconds`] sum, to decide
/// whether a single per-sub value exists.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn active_frame_exposures(pool: &SqlitePool, ids: &[String]) -> DbResult<Vec<f64>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut builder = sqlx::QueryBuilder::new(
        // Same per-frame join as `active_frame_exposure_seconds` (one row per
        // frame via MAX+GROUP BY, so a root with several inbox groups cannot
        // fan a frame out), then collapsed to the distinct values.
        "SELECT DISTINCT per_frame.exposure_s FROM ( \
             SELECT fr.id, MAX(ifm.exposure_s) AS exposure_s \
             FROM file_record fr \
             LEFT JOIN inbox_items ii ON ii.root_id = fr.root_id \
             LEFT JOIN inbox_file_metadata ifm \
                 ON ifm.inbox_item_id = ii.id AND ifm.relative_file_path = fr.relative_path \
             WHERE fr.state != 'missing' AND fr.id IN (",
    );
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id);
    }
    separated.push_unseparated(
        ") GROUP BY fr.id) AS per_frame \
         WHERE per_frame.exposure_s IS NOT NULL ORDER BY per_frame.exposure_s",
    );
    let rows: Vec<(f64,)> = builder.build_query_as().fetch_all(pool).await?;
    Ok(rows.into_iter().map(|(v,)| v).collect())
}

/// `project_id`s linked to a session via `project_sources`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn project_ids_for_session(pool: &SqlitePool, session_id: &str) -> DbResult<Vec<String>> {
    let ids = sqlx::query_scalar::<_, String>(
        "SELECT project_id FROM project_sources WHERE inventory_session_id = ?",
    )
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

/// A `calibration_assignment` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CalibrationAssignmentRow {
    pub master_id: String,
    pub calibration_type: String,
    pub confidence: f64,
    pub mismatched_dimensions: String,
    /// #718 (spec 007 SC-003): persisted so a reopened session detail can
    /// still distinguish an override assignment from a normal match.
    pub was_override: bool,
}

/// Calibration matches assigned to a session.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn calibration_matches_for_session(
    pool: &SqlitePool,
    session_id: &str,
) -> DbResult<Vec<CalibrationAssignmentRow>> {
    let rows = sqlx::query_as::<_, CalibrationAssignmentRow>(
        "SELECT master_id, calibration_type, confidence, mismatched_dimensions, was_override
         FROM calibration_assignment
         WHERE session_id = ?",
    )
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// A session's `audit_log_entry` history row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AuditHistoryRow {
    pub at: String,
    pub trigger: String,
    pub actor: String,
}

/// Audit history for a session (`entity_type = 'acquisition_session'`),
/// oldest first.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn session_history(
    pool: &SqlitePool,
    session_id: &str,
) -> DbResult<Vec<AuditHistoryRow>> {
    let rows = sqlx::query_as::<_, AuditHistoryRow>(
        "SELECT at, trigger, actor
         FROM audit_log_entry
         WHERE entity_type = 'acquisition_session' AND entity_id = ?
         ORDER BY at ASC, audit_id ASC",
    )
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}
