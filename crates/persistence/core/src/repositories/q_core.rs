// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Free-fn repository queries backing `app_core::frame_inventory`,
//! `app_core::search`, and `app_core::sessions` (db-boundary-zero drain).
//!
//! Grouped by the app-layer module each function set backs. Business logic
//! (DTO mapping, filtering, presence-state derivation) stays in `app_core`;
//! this module only executes SQL and returns typed rows.

use sqlx::SqlitePool;

use crate::DbResult;

// ── frame_inventory ─────────────────────────────────────────────────────────

mod batch;
pub use batch::*;
mod search_sessions;
pub use search_sessions::*;

/// `frame_ids` JSON string for an `acquisition_session`, if it exists.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn get_acquisition_session_frame_ids(
    pool: &SqlitePool,
    session_id: &str,
) -> DbResult<Option<String>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT frame_ids FROM acquisition_session WHERE id = ?")
            .bind(session_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(f,)| f))
}

/// `(frame_ids, kind)` for a `calibration_session`, if it exists.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn get_calibration_session_frame_ids_and_kind(
    pool: &SqlitePool,
    session_id: &str,
) -> DbResult<Option<(String, String)>> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT frame_ids, kind FROM calibration_session WHERE id = ?")
            .bind(session_id)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

/// A `file_record` row (spec 048 per-frame inventory).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FileRecordRow {
    pub id: String,
    pub root_id: String,
    pub relative_path: String,
    pub size_bytes: i64,
    pub state: String,
}

/// `file_record` rows matching a set of ids. Empty `ids` short-circuits
/// without querying.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn file_records_by_ids(
    pool: &SqlitePool,
    ids: &[String],
) -> DbResult<Vec<FileRecordRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut builder = sqlx::QueryBuilder::new(
        "SELECT id, root_id, relative_path, size_bytes, state FROM file_record WHERE id IN (",
    );
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id);
    }
    separated.push_unseparated(")");
    let rows = builder.build_query_as::<FileRecordRow>().fetch_all(pool).await?;
    Ok(rows)
}

/// `file_record` rows for a given root.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn file_records_by_root(
    pool: &SqlitePool,
    root_id: &str,
) -> DbResult<Vec<FileRecordRow>> {
    let rows = sqlx::query_as::<_, FileRecordRow>(
        "SELECT id, root_id, relative_path, size_bytes, state FROM file_record WHERE root_id = ?",
    )
    .bind(root_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Id of the `acquisition_session` whose `frame_ids` JSON array contains
/// `frame_id` as an exact member.
///
/// `json_each` compares decoded array elements, so an id containing `%`, `_`,
/// or `"` matches itself and nothing else.
///
/// `frame_ids` carries no `json_valid` CHECK and `json_each` raises on a
/// malformed value, which fails the whole query rather than the one row. The
/// `CASE` substitutes an empty array so a corrupt row is skipped instead.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn find_acquisition_session_id_by_frame(
    pool: &SqlitePool,
    frame_id: &str,
) -> DbResult<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM acquisition_session \
         WHERE EXISTS (SELECT 1 FROM json_each( \
                           CASE WHEN json_valid(acquisition_session.frame_ids) \
                                THEN acquisition_session.frame_ids ELSE '[]' END) je \
                       WHERE je.value = ?) \
         LIMIT 1",
    )
    .bind(frame_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id,)| id))
}

/// `(session id, kind)` of the `calibration_session` whose `frame_ids` JSON
/// array contains `frame_id` as an exact member.
///
/// Guards `json_each` against a malformed `frame_ids` value for the reason
/// given on [`find_acquisition_session_id_by_frame`].
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn find_calibration_session_by_frame(
    pool: &SqlitePool,
    frame_id: &str,
) -> DbResult<Option<(String, String)>> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, kind FROM calibration_session \
         WHERE EXISTS (SELECT 1 FROM json_each( \
                           CASE WHEN json_valid(calibration_session.frame_ids) \
                                THEN calibration_session.frame_ids ELSE '[]' END) je \
                       WHERE je.value = ?) \
         LIMIT 1",
    )
    .bind(frame_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// One stored JSON column whose value is not valid JSON.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct MalformedJsonColumnRow {
    pub table_name: String,
    pub column_name: String,
    pub row_id: String,
}

/// The `column_name` value carried by a session frame-attribution row, so
/// callers can separate an unreadable Tier-1 attribution record from a merely
/// unreadable equipment alias list.
pub const FRAME_IDS_COLUMN: &str = "frame_ids";

/// Every row whose JSON column is not valid JSON, across the four columns the
/// `CASE WHEN json_valid(...)` guards read: `acquisition_session.frame_ids`,
/// `calibration_session.frame_ids`, `cameras.aliases`, `telescopes.aliases`.
///
/// Those guards substitute an empty array, so a corrupt row reads as zero
/// frames or zero aliases rather than failing its query. This is the only
/// query that can tell the two apart, and callers whose result would otherwise
/// be silently degraded must consult it.
///
/// `json_valid(NULL)` is `NULL`, so a NULL column is never reported malformed
/// (all four columns are `NOT NULL` today).
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn list_malformed_json_columns(
    pool: &SqlitePool,
) -> DbResult<Vec<MalformedJsonColumnRow>> {
    let rows = sqlx::query_as::<_, MalformedJsonColumnRow>(
        "SELECT 'acquisition_session' AS table_name, 'frame_ids' AS column_name, id AS row_id \
           FROM acquisition_session WHERE NOT json_valid(frame_ids) \
         UNION ALL \
         SELECT 'calibration_session', 'frame_ids', id \
           FROM calibration_session WHERE NOT json_valid(frame_ids) \
         UNION ALL \
         SELECT 'cameras', 'aliases', id FROM cameras WHERE NOT json_valid(aliases) \
         UNION ALL \
         SELECT 'telescopes', 'aliases', id FROM telescopes WHERE NOT json_valid(aliases) \
         ORDER BY table_name ASC, row_id ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Mark a `file_record` row `missing`. Preserves the original call site's
/// `last_seen_at = last_seen_at` no-op assignment (leaves the column
/// untouched while still forming a valid `UPDATE`).
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn mark_file_record_missing(pool: &SqlitePool, id: &str) -> DbResult<()> {
    sqlx::query(
        "UPDATE file_record SET state = 'missing', last_seen_at = last_seen_at WHERE id = ?",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// `file_record.content_hash` for a frame id. Assumes the row exists (the
/// caller already resolved it via [`file_records_by_ids`]); errors if it
/// does not.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn get_file_record_content_hash(pool: &SqlitePool, id: &str) -> DbResult<Option<String>> {
    let hash: Option<String> =
        sqlx::query_scalar("SELECT content_hash FROM file_record WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
    Ok(hash)
}

/// Re-home a `file_record` after a confirmed relink: update its path,
/// content hash, and last-seen timestamp, and flip its state back to
/// `classified` (spec 048 T025).
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn relink_file_record(
    pool: &SqlitePool,
    id: &str,
    relative_path: &str,
    content_hash: &str,
    last_seen_at: &str,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE file_record \
         SET relative_path = ?, content_hash = ?, state = 'classified', last_seen_at = ? \
         WHERE id = ?",
    )
    .bind(relative_path)
    .bind(content_hash)
    .bind(last_seen_at)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::setup_db;

    #[tokio::test]
    async fn frame_ids_absent_session_returns_none() {
        let db = setup_db().await;
        assert!(get_acquisition_session_frame_ids(db.pool(), "no-such").await.unwrap().is_none());
        assert!(get_calibration_session_frame_ids_and_kind(db.pool(), "no-such")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn file_records_by_ids_empty_short_circuits() {
        let db = setup_db().await;
        let rows = file_records_by_ids(db.pool(), &[]).await.unwrap();
        assert!(rows.is_empty());
    }

    #[tokio::test]
    async fn active_frame_summary_empty_ids_short_circuits() {
        let db = setup_db().await;
        let (count, total) = active_frame_summary(db.pool(), &[]).await.unwrap();
        assert_eq!((count, total), (0, 0));
    }

    #[tokio::test]
    #[allow(clippy::float_cmp)] // 0.0 is exactly representable; no accumulated arithmetic
    async fn active_frame_exposure_seconds_empty_ids_short_circuits() {
        let db = setup_db().await;
        assert_eq!(active_frame_exposure_seconds(db.pool(), &[]).await.unwrap(), 0.0);
    }

    /// Seed a `library_root` + `file_record` + `inbox_items` + `inbox_file_metadata`
    /// row so a frame's real per-file exposure is reachable via the
    /// `(root_id, relative_path)` join `active_frame_exposure_seconds` uses.
    async fn insert_frame_with_exposure(
        pool: &sqlx::SqlitePool,
        frame_id: &str,
        root_id: &str,
        relative_path: &str,
        state: &str,
        exposure_s: f64,
    ) {
        sqlx::query(
            "INSERT OR IGNORE INTO library_root (id, label, current_path, kind, state, created_at) \
             VALUES (?, ?, '/tmp', 'local', 'active', datetime('now'))",
        )
        .bind(root_id)
        .bind(root_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO file_record \
                (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at) \
             VALUES (?, ?, ?, 100, 't0', ?, 't0', 't0')",
        )
        .bind(frame_id)
        .bind(root_id)
        .bind(relative_path)
        .bind(state)
        .execute(pool)
        .await
        .unwrap();
        let item_id = format!("item-{frame_id}");
        sqlx::query(
            "INSERT INTO inbox_items (id, root_id, relative_path, discovered_at, last_scanned_at) \
             VALUES (?, ?, ?, 't0', 't0')",
        )
        .bind(&item_id)
        .bind(root_id)
        .bind(relative_path)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO inbox_file_metadata (id, inbox_item_id, relative_file_path, exposure_s) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(format!("meta-{frame_id}"))
        .bind(&item_id)
        .bind(relative_path)
        .bind(exposure_s)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    #[allow(clippy::float_cmp)] // seeded SUM of exact literal inputs; no rounding involved
    async fn active_frame_exposure_seconds_sums_real_per_frame_values() {
        let db = setup_db().await;
        insert_frame_with_exposure(db.pool(), "f-a", "root-x", "a.fits", "classified", 180.0).await;
        insert_frame_with_exposure(db.pool(), "f-b", "root-x", "b.fits", "classified", 180.0).await;

        let total = active_frame_exposure_seconds(db.pool(), &["f-a".to_owned(), "f-b".to_owned()])
            .await
            .unwrap();
        assert_eq!(total, 360.0, "real per-frame exposures must sum, never stay 0");
    }

    #[tokio::test]
    #[allow(clippy::float_cmp)] // seeded SUM of exact literal inputs; no rounding involved
    async fn active_frame_exposure_seconds_excludes_missing_frames() {
        let db = setup_db().await;
        insert_frame_with_exposure(db.pool(), "f-present", "root-y", "p.fits", "classified", 300.0)
            .await;
        insert_frame_with_exposure(db.pool(), "f-gone", "root-y", "g.fits", "missing", 9999.0)
            .await;

        let total = active_frame_exposure_seconds(
            db.pool(),
            &["f-present".to_owned(), "f-gone".to_owned()],
        )
        .await
        .unwrap();
        assert_eq!(total, 300.0, "a missing frame's exposure drops out, mirroring INV-5");
    }

    #[tokio::test]
    #[allow(clippy::float_cmp)] // 0.0 is exactly representable; no accumulated arithmetic
    async fn active_frame_exposure_seconds_defaults_to_zero_without_metadata() {
        let db = setup_db().await;
        sqlx::query(
            "INSERT INTO library_root (id, label, current_path, kind, state, created_at) \
             VALUES ('root-z', 'root-z', '/tmp', 'local', 'active', datetime('now'))",
        )
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO file_record \
                (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at) \
             VALUES ('f-nometa', 'root-z', 'n.fits', 100, 't0', 'classified', 't0', 't0')",
        )
        .execute(db.pool())
        .await
        .unwrap();

        let total =
            active_frame_exposure_seconds(db.pool(), &["f-nometa".to_owned()]).await.unwrap();
        assert_eq!(total, 0.0, "a frame with no reachable inbox_file_metadata degrades to 0");
    }

    /// Regression for the `GROUP BY fr.id` fan-out guard: two `inbox_items`
    /// rows in the SAME root (e.g. a stale/superseded duplicate from
    /// reclassify — see the doc comment on `active_frame_exposure_seconds`)
    /// each carry an `inbox_file_metadata` row matching the frame's exact
    /// `relative_path`. Joining `inbox_items` on `root_id` alone (no filter on
    /// its own `relative_path`) produces one row per (file_record, inbox_item)
    /// pair; without the inner `GROUP BY fr.id` + `MAX`, `SUM` would add both
    /// matches and double-count to 200.0 instead of the real 100.0.
    #[tokio::test]
    #[allow(clippy::float_cmp)] // exact literal input, no rounding involved
    async fn active_frame_exposure_seconds_collapses_duplicate_inbox_item_fan_out() {
        let db = setup_db().await;
        sqlx::query(
            "INSERT INTO library_root (id, label, current_path, kind, state, created_at) \
             VALUES ('root-dup', 'root-dup', '/tmp', 'local', 'active', datetime('now'))",
        )
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO file_record \
                (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at) \
             VALUES ('f-dup', 'root-dup', 'shared.fits', 100, 't0', 'classified', 't0', 't0')",
        )
        .execute(db.pool())
        .await
        .unwrap();
        // Two DISTINCT inbox_items rows in the same root (different group_key),
        // each with its own inbox_file_metadata row for the identical
        // relative_file_path the frame carries.
        for item_id in ["item-dup-a", "item-dup-b"] {
            sqlx::query(
                "INSERT INTO inbox_items (id, root_id, relative_path, group_key, discovered_at, last_scanned_at) \
                 VALUES (?, 'root-dup', 'shared.fits', ?, 't0', 't0')",
            )
            .bind(item_id)
            .bind(item_id)
            .execute(db.pool())
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO inbox_file_metadata (id, inbox_item_id, relative_file_path, exposure_s) \
                 VALUES (?, ?, 'shared.fits', 100.0)",
            )
            .bind(format!("meta-{item_id}"))
            .bind(item_id)
            .execute(db.pool())
            .await
            .unwrap();
        }

        let total = active_frame_exposure_seconds(db.pool(), &["f-dup".to_owned()]).await.unwrap();
        assert_eq!(
            total, 100.0,
            "a duplicate inbox_items row in the same root must not double-count exposure"
        );
    }

    #[tokio::test]
    async fn mark_file_record_missing_updates_state() {
        let db = setup_db().await;
        sqlx::query(
            "INSERT INTO library_root (id, label, current_path, kind, state, created_at) \
             VALUES ('root-1', 'root-1', '/tmp', 'local', 'active', datetime('now'))",
        )
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO file_record \
                (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at) \
             VALUES ('f-1', 'root-1', 'a.fits', 100, 't0', 'classified', 't0', 't0')",
        )
        .execute(db.pool())
        .await
        .unwrap();

        mark_file_record_missing(db.pool(), "f-1").await.unwrap();

        let rows = file_records_by_root(db.pool(), "root-1").await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, "missing");
    }

    #[tokio::test]
    async fn search_and_recent_targets_roundtrip() {
        let db = setup_db().await;
        sqlx::query(
            "INSERT INTO canonical_target
                (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at) \
             VALUES ('t-1', NULL, 'NGC 7000', 'nebula', 10.0, 20.0, 'seed', '2026-01-01T00:00:00Z')",
        )
        .execute(db.pool())
        .await
        .unwrap();

        let found = search_targets_by_like(db.pool(), "%ngc%").await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "t-1");

        let recent = recent_targets(db.pool()).await.unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].label, "NGC 7000");
    }

    #[tokio::test]
    async fn list_and_get_session_joined_roundtrip() {
        let db = setup_db().await;
        sqlx::query(
            "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at) \
             VALUES ('s-1', '{}', '[]', '2026-01-01T00:00:00Z')",
        )
        .execute(db.pool())
        .await
        .unwrap();

        let all = list_sessions_joined(db.pool()).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, "s-1");

        let one = get_session_joined(db.pool(), "s-1").await.unwrap();
        assert!(one.is_some());
        assert!(get_session_joined(db.pool(), "missing").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn project_ids_for_session_empty_when_unlinked() {
        let db = setup_db().await;
        let ids = project_ids_for_session(db.pool(), "no-such").await.unwrap();
        assert_eq!(ids, [] as [String; 0]);
    }

    async fn insert_acquisition_session(pool: &SqlitePool, id: &str, frame_ids: &str) {
        sqlx::query(
            "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at) \
             VALUES (?, ?, ?, '2026-01-01T00:00:00Z')",
        )
        .bind(id)
        .bind(id)
        .bind(frame_ids)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn insert_calibration_session(pool: &SqlitePool, id: &str, frame_ids: &str) {
        sqlx::query(
            "INSERT INTO calibration_session (id, session_key, frame_ids, kind, created_at) \
             VALUES (?, ?, ?, 'dark', '2026-01-01T00:00:00Z')",
        )
        .bind(id)
        .bind(id)
        .bind(frame_ids)
        .execute(pool)
        .await
        .unwrap();
    }

    /// `_` is a single-character `LIKE` wildcard, so a pattern built from
    /// `f_1` also matched a session holding only `fx1`.
    #[tokio::test]
    async fn acquisition_lookup_rejects_underscore_wildcard_collision() {
        let db = setup_db().await;
        insert_acquisition_session(db.pool(), "s-other", r#"["fx1"]"#).await;

        let found = find_acquisition_session_id_by_frame(db.pool(), "f_1").await.unwrap();
        assert_eq!(found, None);
    }

    /// `%` matches any run of characters, so a pattern built from `f%` matched
    /// every session.
    #[tokio::test]
    async fn acquisition_lookup_rejects_percent_wildcard_collision() {
        let db = setup_db().await;
        insert_acquisition_session(db.pool(), "s-other", r#"["frame-9"]"#).await;

        let found = find_acquisition_session_id_by_frame(db.pool(), "f%").await.unwrap();
        assert_eq!(found, None);
    }

    /// An id that is a substring of a genuine member is not a member.
    #[tokio::test]
    async fn acquisition_lookup_rejects_prefix_collision() {
        let db = setup_db().await;
        insert_acquisition_session(db.pool(), "s-other", r#"["frame-1-extra"]"#).await;

        assert_eq!(find_acquisition_session_id_by_frame(db.pool(), "frame-1").await.unwrap(), None);
    }

    #[tokio::test]
    async fn acquisition_lookup_finds_exact_member_with_metacharacters() {
        let db = setup_db().await;
        insert_acquisition_session(db.pool(), "s-1", r#"["a_b","c%d"]"#).await;

        assert_eq!(
            find_acquisition_session_id_by_frame(db.pool(), "a_b").await.unwrap().as_deref(),
            Some("s-1")
        );
        assert_eq!(
            find_acquisition_session_id_by_frame(db.pool(), "c%d").await.unwrap().as_deref(),
            Some("s-1")
        );
    }

    #[tokio::test]
    async fn calibration_lookup_rejects_wildcard_and_prefix_collisions() {
        let db = setup_db().await;
        insert_calibration_session(db.pool(), "c-other", r#"["fx1","frame-1-extra"]"#).await;

        assert_eq!(find_calibration_session_by_frame(db.pool(), "f_1").await.unwrap(), None);
        assert_eq!(find_calibration_session_by_frame(db.pool(), "f%").await.unwrap(), None);
        assert_eq!(find_calibration_session_by_frame(db.pool(), "frame-1").await.unwrap(), None);
    }

    #[tokio::test]
    async fn calibration_lookup_finds_exact_member_with_metacharacters() {
        let db = setup_db().await;
        insert_calibration_session(db.pool(), "c-1", r#"["a_b"]"#).await;

        let found = find_calibration_session_by_frame(db.pool(), "a_b").await.unwrap();
        assert_eq!(found, Some(("c-1".to_owned(), "dark".to_owned())));
    }

    /// `frame_ids` has no `json_valid` CHECK. An unguarded `json_each` raises
    /// on a malformed row and fails the whole query, losing the sessions that
    /// are intact.
    #[tokio::test]
    async fn acquisition_lookup_skips_malformed_frame_ids() {
        let db = setup_db().await;
        insert_acquisition_session(db.pool(), "s-bad", "oops").await;
        insert_acquisition_session(db.pool(), "s-empty", "").await;
        insert_acquisition_session(db.pool(), "s-good", r#"["f1"]"#).await;

        let found = find_acquisition_session_id_by_frame(db.pool(), "f1")
            .await
            .expect("a corrupt row must not fail the lookup");
        assert_eq!(found.as_deref(), Some("s-good"));
    }

    #[tokio::test]
    async fn calibration_lookup_skips_malformed_frame_ids() {
        let db = setup_db().await;
        insert_calibration_session(db.pool(), "c-bad", "oops").await;
        insert_calibration_session(db.pool(), "c-empty", "").await;
        insert_calibration_session(db.pool(), "c-good", r#"["f1"]"#).await;

        let found = find_calibration_session_by_frame(db.pool(), "f1")
            .await
            .expect("a corrupt row must not fail the lookup");
        assert_eq!(found, Some(("c-good".to_owned(), "dark".to_owned())));
    }

    /// A repeated id in the array must not yield the session twice.
    #[tokio::test]
    async fn acquisition_lookup_returns_one_session_for_a_repeated_id() {
        let db = setup_db().await;
        insert_acquisition_session(db.pool(), "s-1", r#"["f1","f1"]"#).await;

        let found = find_acquisition_session_id_by_frame(db.pool(), "f1").await.unwrap();
        assert_eq!(found.as_deref(), Some("s-1"));
    }
}
