// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use persistence_core::test_support::setup_db;

#[tokio::test]
async fn list_roots_with_sessions_returns_empty_initially() {
    let db = setup_db().await;
    let roots = list_roots_with_sessions(db.pool()).await.unwrap();
    assert!(roots.is_empty(), "expected no roots with sessions on a fresh db");
}

#[tokio::test]
async fn list_sessions_for_root_returns_empty_on_unknown_root() {
    let db = setup_db().await;
    let filters = InventoryFilters::default();
    let (sessions, has_more) =
        list_sessions_for_root(db.pool(), "00000000-0000-0000-0000-000000000000", &filters)
            .await
            .unwrap();
    assert!(sessions.is_empty());
    assert!(!has_more);
}

#[tokio::test]
async fn project_links_empty_for_empty_session_ids() {
    let db = setup_db().await;
    let links = list_project_links_for_sessions(db.pool(), &[]).await.unwrap();
    assert!(links.is_empty());
}

#[tokio::test]
async fn project_links_for_sessions_returns_matching_rows_filtered_by_id_set() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO projects (id, name, tool, path, created_at, updated_at) VALUES \
            ('proj-a', 'Andromeda Widefield', 'PixInsight', 'proj-a', \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'), \
            ('proj-b', 'Bubble Nebula', 'PixInsight', 'proj-b', \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO project_sources (id, project_id, inventory_session_id, linked_at) VALUES \
            ('ps-1', 'proj-a', 'acq-link-1', '2026-01-02T00:00:00Z'), \
            ('ps-2', 'proj-b', 'acq-link-2', '2026-01-02T00:00:00Z'), \
            ('ps-3', 'proj-a', 'acq-link-3', '2026-01-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    // acq-link-3 is deliberately excluded from the query set, and
    // missing-id has no project_sources row at all — both must be
    // absent from the result, proving the join is filtered by the
    // caller-supplied id set rather than returning every linked row.
    let ids = vec!["acq-link-1".to_owned(), "acq-link-2".to_owned(), "missing-id".to_owned()];
    let links = list_project_links_for_sessions(db.pool(), &ids).await.unwrap();

    assert_eq!(links.len(), 2, "acq-link-3 and missing-id must not appear");
    // Query orders by p.name ASC: "Andromeda Widefield" < "Bubble Nebula".
    assert_eq!(links[0].project_id, "proj-a");
    assert_eq!(links[0].project_name, "Andromeda Widefield");
    assert_eq!(links[0].session_id, "acq-link-1");
    assert_eq!(links[1].project_id, "proj-b");
    assert_eq!(links[1].project_name, "Bubble Nebula");
    assert_eq!(links[1].session_id, "acq-link-2");
}

#[tokio::test]
async fn get_library_root_state_returns_none_for_unknown() {
    let db = setup_db().await;
    let result =
        get_library_root_state(db.pool(), "00000000-0000-0000-0000-000000000000").await.unwrap();
    assert!(result.is_none());
}

// ── get_session_context_by_ids (spec P9) ──────────────────────────────────

#[tokio::test]
async fn session_context_empty_ids_returns_empty_without_querying() {
    let db = setup_db().await;
    let rows = get_session_context_by_ids(db.pool(), &[]).await.unwrap();
    assert!(rows.is_empty());
}

#[tokio::test]
async fn session_context_batches_multiple_ids_in_one_call() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO canonical_target
            (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at, display_alias)
         VALUES ('t-1', NULL, 'M 31', 'galaxy', 10.68, 41.27, 'seed', '2026-01-01T00:00:00Z', 'Andromeda')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at, canonical_target_id) \
         VALUES ('acq-1', 'M31/L/2026-03-01', '[\"f1\",\"f2\",\"f3\"]', '2026-03-01T00:00:00Z', 't-1')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO acquisition_fingerprint (id, filter_name, observing_night_date) \
         VALUES ('acq-1', 'Ha', '2026-03-01')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    // A second session with no fingerprint and no canonical target link —
    // context fields resolve to None, but frame_count is still derived.
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at) \
         VALUES ('acq-2', 'unknown/L/2026-03-02', '[\"f4\"]', '2026-03-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let ids = vec!["acq-1".to_owned(), "acq-2".to_owned(), "missing-id".to_owned()];
    let mut rows = get_session_context_by_ids(db.pool(), &ids).await.unwrap();
    rows.sort_by(|a, b| a.id.cmp(&b.id));

    // Unknown session ids are simply absent — no error, no phantom row.
    assert_eq!(rows.len(), 2, "missing-id must not produce a row");

    assert_eq!(rows[0].id, "acq-1");
    assert_eq!(rows[0].target_name.as_deref(), Some("Andromeda"), "display_alias wins");
    assert_eq!(rows[0].filter.as_deref(), Some("Ha"));
    assert_eq!(rows[0].acquisition_night.as_deref(), Some("2026-03-01"));
    assert_eq!(rows[0].frame_count, 3);

    assert_eq!(rows[1].id, "acq-2");
    assert_eq!(rows[1].target_name, None);
    assert_eq!(rows[1].filter, None);
    assert_eq!(rows[1].acquisition_night, None);
    assert_eq!(rows[1].frame_count, 1);
}

#[tokio::test]
async fn session_context_falls_back_to_primary_designation_without_display_alias() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO canonical_target
            (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at)
         VALUES ('t-2', NULL, 'NGC 7000', 'nebula', 20.0, 30.0, 'seed', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at, canonical_target_id) \
         VALUES ('acq-3', 'NGC7000/L/2026-04-01', '[]', '2026-04-01T00:00:00Z', 't-2')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let rows = get_session_context_by_ids(db.pool(), &["acq-3".to_owned()]).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].target_name.as_deref(), Some("NGC 7000"));
    assert_eq!(rows[0].frame_count, 0);
}

// ── set_session_notes (#773) ──────────────────────────────────────────────

#[tokio::test]
async fn set_session_notes_updates_acquisition_session() {
    let db = setup_db().await;
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at) \
         VALUES ('acq-notes', 'k', '[]', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let updated = set_session_notes(db.pool(), "acq-notes", Some("Great seeing.")).await.unwrap();
    assert!(updated);

    let (notes,): (Option<String>,) =
        sqlx::query_as("SELECT notes FROM acquisition_session WHERE id = 'acq-notes'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(notes.as_deref(), Some("Great seeing."));
}

#[tokio::test]
async fn set_session_notes_updates_calibration_session() {
    let db = setup_db().await;
    sqlx::query(
        "INSERT INTO calibration_session (id, session_key, frame_ids, kind, created_at) \
         VALUES ('cal-notes', 'k', '[]', 'dark', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let updated =
        set_session_notes(db.pool(), "cal-notes", Some("Fresh bias batch.")).await.unwrap();
    assert!(updated);

    let (notes,): (Option<String>,) =
        sqlx::query_as("SELECT notes FROM calibration_session WHERE id = 'cal-notes'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(notes.as_deref(), Some("Fresh bias batch."));
}

#[tokio::test]
async fn set_session_notes_clears_with_none() {
    let db = setup_db().await;
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at, notes) \
         VALUES ('acq-clear', 'k', '[]', '2026-01-01T00:00:00Z', 'old note')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    set_session_notes(db.pool(), "acq-clear", None).await.unwrap();

    let (notes,): (Option<String>,) =
        sqlx::query_as("SELECT notes FROM acquisition_session WHERE id = 'acq-clear'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert!(notes.is_none());
}

#[tokio::test]
async fn set_session_notes_unknown_id_updates_nothing() {
    let db = setup_db().await;
    let updated = set_session_notes(db.pool(), "no-such-session", Some("x")).await.unwrap();
    assert!(!updated);
}

// ── list_calibration_matches_for_sessions (#772) ──────────────────────────

#[tokio::test]
async fn calibration_matches_empty_for_empty_ids() {
    let db = setup_db().await;
    let rows = list_calibration_matches_for_sessions(db.pool(), &[]).await.unwrap();
    assert!(rows.is_empty());
}

#[tokio::test]
async fn calibration_matches_batches_multiple_sessions() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, frame_ids, created_at) \
         VALUES ('acq-cal-1', 'k1', '[]', '2026-01-01T00:00:00Z'), \
                ('acq-cal-2', 'k2', '[]', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO calibration_assignment \
            (id, session_id, calibration_type, master_id, confidence, mismatched_dimensions, assigned_at) \
         VALUES ('ca-1', 'acq-cal-1', 'dark', 'master-dark-1', 0.95, '[]', '2026-01-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let ids = vec!["acq-cal-1".to_owned(), "acq-cal-2".to_owned(), "missing".to_owned()];
    let rows = list_calibration_matches_for_sessions(db.pool(), &ids).await.unwrap();

    assert_eq!(rows.len(), 1, "only acq-cal-1 has an assignment");
    assert_eq!(rows[0].session_id, "acq-cal-1");
    assert_eq!(rows[0].master_id, "master-dark-1");
    assert_eq!(rows[0].calibration_type, "dark");
    assert!((rows[0].confidence - 0.95).abs() < f64::EPSILON);
}

// ── list_sessions_for_root — frame_count / first_frame_id aggregation ────

/// Verifies that the `frame_count` subquery and `json_extract('$[0]')`
/// return the same values a Rust parse of the raw `frame_ids` column would
/// produce when no `file_record` row exists for the ids. This is the parity
/// assertion called for by the task brief.
#[tokio::test]
async fn list_sessions_frame_count_and_first_frame_id_match_raw_array() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO library_root (id, label, kind, current_path, state, created_at) \
         VALUES ('root-fc', 'Lib', 'local', '/lib', 'active', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    // Three frames: frame_count must be 3, first_frame_id must be "f1".
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-fc', 'k', 'root-fc', '[\"f1\",\"f2\",\"f3\"]', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    // Empty array: frame_count 0, first_frame_id None.
    sqlx::query(
        "INSERT INTO calibration_session \
            (id, session_key, root_id, frame_ids, kind, created_at) \
         VALUES ('cal-fc', 'k', 'root-fc', '[]', 'dark', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let filters = InventoryFilters::default();
    let (rows, has_more) = list_sessions_for_root(db.pool(), "root-fc", &filters).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(!has_more, "unbounded fetch must not signal has_more");

    // Rows are ordered DESC by created_at — both share the same timestamp
    // so order is deterministic within type (acq before cal in UNION).
    let acq = rows.iter().find(|r| r.id == "acq-fc").expect("acq-fc missing");
    assert_eq!(acq.frame_count, 3, "json_array_length should count 3 elements");
    assert_eq!(
        acq.first_frame_id.as_deref(),
        Some("f1"),
        "json_extract should return first element"
    );

    let cal = rows.iter().find(|r| r.id == "cal-fc").expect("cal-fc missing");
    assert_eq!(cal.frame_count, 0, "empty array → 0");
    assert!(cal.first_frame_id.is_none(), "empty array → None");
}

/// A frame marked `missing` stops counting toward `frame_count` while its
/// session attribution is retained (astro-plan-2uwa) — the projection is
/// what makes retained membership safe to leave in place.
#[tokio::test]
async fn list_sessions_frame_count_excludes_missing_frames() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO library_root (id, label, kind, current_path, state, created_at) \
         VALUES ('root-fm', 'Lib', 'local', '/lib', 'active', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    for (id, state) in [("fm-1", "classified"), ("fm-2", "missing")] {
        sqlx::query(
            "INSERT INTO file_record \
                (id, root_id, relative_path, size_bytes, mtime, state, \
                 first_seen_at, last_seen_at) \
             VALUES (?, 'root-fm', ?, 100, 't0', ?, 't0', 't0')",
        )
        .bind(id)
        .bind(format!("{id}.fits"))
        .bind(state)
        .execute(db.pool())
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-fm', 'k', 'root-fm', '[\"fm-1\",\"fm-2\"]', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let filters = InventoryFilters::default();
    let (rows, _) = list_sessions_for_root(db.pool(), "root-fm", &filters).await.unwrap();
    let acq = rows.iter().find(|r| r.id == "acq-fm").expect("acq-fm missing");

    assert_eq!(acq.frame_count, 1, "the missing frame must not count as active");
}

/// Verifies offset/limit pagination bounds results per source root.
#[tokio::test]
async fn list_sessions_limit_and_offset_bound_results() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO library_root (id, label, kind, current_path, state, created_at) \
         VALUES ('root-pg', 'Lib', 'local', '/lib', 'active', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    // Insert 4 sessions with distinct timestamps so order is stable.
    for i in 0..4u32 {
        sqlx::query(
            "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
             VALUES (?, 'k', 'root-pg', '[]', ?)",
        )
        .bind(format!("acq-pg-{i}"))
        .bind(format!("2026-01-0{d}T00:00:00Z", d = i + 1))
        .execute(db.pool())
        .await
        .unwrap();
    }

    // No cap: all 4, has_more false.
    let (all, hm) =
        list_sessions_for_root(db.pool(), "root-pg", &InventoryFilters::default()).await.unwrap();
    assert_eq!(all.len(), 4);
    assert!(!hm, "unbounded fetch must not signal has_more");

    // limit=2 with 4 rows → has_more true, returns 2.
    let (limited, hm) = list_sessions_for_root(
        db.pool(),
        "root-pg",
        &InventoryFilters { limit: Some(2), ..Default::default() },
    )
    .await
    .unwrap();
    assert_eq!(limited.len(), 2);
    assert!(hm, "4 rows with limit=2 must signal has_more");

    // limit=4 exactly fits → has_more false.
    let (exact, hm) = list_sessions_for_root(
        db.pool(),
        "root-pg",
        &InventoryFilters { limit: Some(4), ..Default::default() },
    )
    .await
    .unwrap();
    assert_eq!(exact.len(), 4);
    assert!(!hm, "limit equal to row count must not signal has_more");

    // offset=3, no limit: last 1 row, has_more false.
    let (paged, hm) = list_sessions_for_root(
        db.pool(),
        "root-pg",
        &InventoryFilters { offset: Some(3), ..Default::default() },
    )
    .await
    .unwrap();
    assert_eq!(paged.len(), 1);
    assert!(!hm);

    // offset past end: empty, has_more false.
    let (past, hm) = list_sessions_for_root(
        db.pool(),
        "root-pg",
        &InventoryFilters { offset: Some(10), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(past.is_empty());
    assert!(!hm);
}

/// Case A: both acquisition and calibration types overflow their limit.
/// The old single-pop was wrong here: it only removed one sentinel so
/// the other leaked into the payload.
#[tokio::test]
async fn list_sessions_has_more_both_types_overflow() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO library_root (id, label, kind, current_path, state, created_at) \
         VALUES ('root-ab', 'Lib', 'local', '/lib', 'active', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    // 2 acquisition sessions
    for i in 0..2u32 {
        sqlx::query(
            "INSERT INTO acquisition_session \
             (id, session_key, root_id, frame_ids, created_at) VALUES (?, 'k', 'root-ab', '[]', ?)",
        )
        .bind(format!("acq-ab-{i}"))
        .bind(format!("2026-01-0{d}T00:00:00Z", d = i + 1))
        .execute(db.pool())
        .await
        .unwrap();
    }
    // 2 calibration sessions
    for i in 0..2u32 {
        sqlx::query(
            "INSERT INTO calibration_session \
             (id, session_key, root_id, frame_ids, kind, created_at) VALUES (?, 'k', 'root-ab', '[]', 'dark', ?)",
        )
        .bind(format!("cal-ab-{i}"))
        .bind(format!("2026-01-0{d}T00:00:00Z", d = i + 1))
        .execute(db.pool())
        .await
        .unwrap();
    }

    // limit=1: both types overflow → has_more, exactly 2 payload rows (1 acq + 1 cal),
    // no sentinel in the payload.
    let (rows, hm) = list_sessions_for_root(
        db.pool(),
        "root-ab",
        &InventoryFilters { limit: Some(1), ..Default::default() },
    )
    .await
    .unwrap();

    assert!(hm, "both types have more rows beyond limit=1");
    // ORDER BY created_at DESC → index-0 is newest (acq-ab-1, cal-ab-1).
    // index-1 (acq-ab-0, cal-ab-0) is the sentinel row; it must be absent.
    assert_eq!(rows.len(), 2, "expected 1 acq + 1 cal payload row, got {}", rows.len());
    assert!(rows.iter().any(|r| r.id == "acq-ab-1"), "newest acq row must be in payload");
    assert!(rows.iter().any(|r| r.id == "cal-ab-1"), "newest cal row must be in payload");
    assert!(
        rows.iter().all(|r| r.id != "acq-ab-0" && r.id != "cal-ab-0"),
        "sentinel rows acq-ab-0/cal-ab-0 must not appear in payload: {:?}",
        rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>()
    );
}

/// Case B: only the acquisition type overflows; calibration fits exactly.
/// The old single-pop dropped the last real cal row and leaked the acq sentinel.
#[tokio::test]
async fn list_sessions_has_more_only_first_type_overflows() {
    let db = setup_db().await;

    sqlx::query(
        "INSERT INTO library_root (id, label, kind, current_path, state, created_at) \
         VALUES ('root-ob', 'Lib', 'local', '/lib', 'active', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    // 3 acquisition sessions (will overflow limit=2)
    for i in 0..3u32 {
        sqlx::query(
            "INSERT INTO acquisition_session \
             (id, session_key, root_id, frame_ids, created_at) VALUES (?, 'k', 'root-ob', '[]', ?)",
        )
        .bind(format!("acq-ob-{i}"))
        .bind(format!("2026-01-0{d}T00:00:00Z", d = i + 1))
        .execute(db.pool())
        .await
        .unwrap();
    }
    // 1 calibration session (fits within limit=2 — no overflow)
    sqlx::query(
        "INSERT INTO calibration_session \
         (id, session_key, root_id, frame_ids, kind, created_at) \
         VALUES ('cal-ob-0', 'k', 'root-ob', '[]', 'dark', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    // limit=2: acq has 3 rows → overflows (has_more); cal has 1 → fits.
    let (rows, hm) = list_sessions_for_root(
        db.pool(),
        "root-ob",
        &InventoryFilters { limit: Some(2), ..Default::default() },
    )
    .await
    .unwrap();

    assert!(hm, "acquisition type overflows so has_more must be true");
    // ORDER BY created_at DESC → acq-ob-2 is newest (payload), acq-ob-0 is oldest (sentinel).
    // With limit=2: SQL fetches 3 rows; sentinel=acq-ob-0 is popped; payload=acq-ob-2,acq-ob-1.
    assert_eq!(rows.len(), 3, "expected 2 acq + 1 cal payload rows, got {}", rows.len());
    assert!(
        rows.iter().all(|r| r.id != "acq-ob-0"),
        "acq-ob-0 is the sentinel row and must not appear in payload"
    );
    assert!(
        rows.iter().any(|r| r.id == "cal-ob-0"),
        "real cal row must be present (old bug: pop() dropped it)"
    );
}

// ── malformed `frame_ids` tolerance ───────────────────────────────────────
//
// `frame_ids` is `TEXT NOT NULL DEFAULT '[]'` with no `json_valid` CHECK, so
// a corrupt value is storable. An unguarded SQLite JSON function over it
// raises "malformed JSON", which fails the whole SELECT rather than the one
// bad row. Each test below keeps `file_record` populated and asserts the
// intact row's projected values, so the query planner cannot prune the
// `json_each` join away and leave the assertion vacuous.

const MALFORMED: &str = "oops";

async fn insert_root(pool: &SqlitePool, root_id: &str) {
    sqlx::query(
        "INSERT INTO library_root (id, label, kind, current_path, state, created_at) \
         VALUES (?, 'Lib', 'local', ?, 'active', '2026-01-01T00:00:00Z')",
    )
    .bind(root_id)
    .bind(format!("/lib/{root_id}"))
    .execute(pool)
    .await
    .expect("insert library_root");
}

async fn insert_file_record(pool: &SqlitePool, id: &str, root_id: &str, relative_path: &str) {
    sqlx::query(
        "INSERT INTO file_record \
            (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at) \
         VALUES (?, ?, ?, 100, 't0', 'classified', 't0', 't0')",
    )
    .bind(id)
    .bind(root_id)
    .bind(relative_path)
    .execute(pool)
    .await
    .expect("insert file_record");
}

#[tokio::test]
async fn list_sessions_for_root_acquisition_tolerates_malformed_frame_ids() {
    let db = setup_db().await;
    insert_root(db.pool(), "root-amj").await;
    insert_file_record(db.pool(), "amj-1", "root-amj", "amj-1.fits").await;

    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-amj-ok', 'k', 'root-amj', '[\"amj-1\"]', '2026-01-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-amj-bad', 'k', 'root-amj', ?, '2026-01-01T00:00:00Z')",
    )
    .bind(MALFORMED)
    .execute(db.pool())
    .await
    .unwrap();

    let (rows, _) = list_sessions_for_root(db.pool(), "root-amj", &InventoryFilters::default())
        .await
        .expect("malformed frame_ids must not fail the acquisition projection");

    assert_eq!(rows.len(), 2, "the corrupt row is projected, not dropped");

    let ok = rows.iter().find(|r| r.id == "acq-amj-ok").expect("intact row missing");
    assert_eq!(ok.frame_count, 1, "intact row still counts its live frame");
    assert_eq!(ok.first_frame_id.as_deref(), Some("amj-1"));

    let bad = rows.iter().find(|r| r.id == "acq-amj-bad").expect("corrupt row missing");
    assert_eq!(bad.frame_count, 0, "corrupt frame_ids reads as an empty array");
    assert!(bad.first_frame_id.is_none());
}

#[tokio::test]
async fn list_sessions_for_root_calibration_tolerates_malformed_frame_ids() {
    let db = setup_db().await;
    insert_root(db.pool(), "root-cmj").await;
    insert_file_record(db.pool(), "cmj-1", "root-cmj", "cmj-1.fits").await;

    // No acquisition session under this root, so the acquisition branch of
    // `list_sessions_for_root` never evaluates its own JSON expressions —
    // a failure here can only come from the calibration branch.
    sqlx::query(
        "INSERT INTO calibration_session \
            (id, session_key, root_id, frame_ids, kind, created_at) \
         VALUES ('cal-cmj-ok', 'k', 'root-cmj', '[\"cmj-1\"]', 'dark', '2026-01-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO calibration_session \
            (id, session_key, root_id, frame_ids, kind, created_at) \
         VALUES ('cal-cmj-bad', 'k', 'root-cmj', ?, 'flat', '2026-01-01T00:00:00Z')",
    )
    .bind(MALFORMED)
    .execute(db.pool())
    .await
    .unwrap();

    let (rows, _) = list_sessions_for_root(db.pool(), "root-cmj", &InventoryFilters::default())
        .await
        .expect("malformed frame_ids must not fail the calibration projection");

    assert_eq!(rows.len(), 2, "the corrupt row is projected, not dropped");

    let ok = rows.iter().find(|r| r.id == "cal-cmj-ok").expect("intact row missing");
    assert_eq!(ok.frame_count, 1, "intact row still counts its live frame");
    assert_eq!(ok.first_frame_id.as_deref(), Some("cmj-1"));
    assert_eq!(ok.frame_type, "dark");

    let bad = rows.iter().find(|r| r.id == "cal-cmj-bad").expect("corrupt row missing");
    assert_eq!(bad.frame_count, 0, "corrupt frame_ids reads as an empty array");
    assert!(bad.first_frame_id.is_none());
}

#[tokio::test]
async fn session_context_tolerates_malformed_frame_ids() {
    let db = setup_db().await;
    insert_root(db.pool(), "root-smj").await;
    insert_file_record(db.pool(), "smj-1", "root-smj", "smj-1.fits").await;
    insert_file_record(db.pool(), "smj-2", "root-smj", "smj-2.fits").await;

    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-smj-ok', 'k', 'root-smj', '[\"smj-1\",\"smj-2\"]', '2026-01-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-smj-bad', 'k', 'root-smj', ?, '2026-01-01T00:00:00Z')",
    )
    .bind(MALFORMED)
    .execute(db.pool())
    .await
    .unwrap();

    let ids = vec!["acq-smj-ok".to_owned(), "acq-smj-bad".to_owned()];
    let mut rows = get_session_context_by_ids(db.pool(), &ids)
        .await
        .expect("malformed frame_ids must not fail the context batch");
    rows.sort_by(|a, b| a.id.cmp(&b.id));

    assert_eq!(rows.len(), 2, "the corrupt row is returned, not dropped");
    assert_eq!(rows[0].id, "acq-smj-bad");
    assert_eq!(rows[0].frame_count, 0, "corrupt frame_ids reads as an empty array");
    assert_eq!(rows[1].id, "acq-smj-ok");
    assert_eq!(rows[1].frame_count, 2, "intact row still counts both live frames");
}

#[tokio::test]
async fn session_cameras_tolerate_malformed_frame_ids() {
    let db = setup_db().await;
    insert_root(db.pool(), "root-kmj").await;
    insert_file_record(db.pool(), "kmj-1", "root-kmj", "M31/Ha/kmj-1.fits").await;
    insert_file_record(db.pool(), "kmj-2", "root-kmj", "M31/Ha/kmj-2.fits").await;

    sqlx::query(
        "INSERT INTO inbox_items \
            (id, root_id, relative_path, file_count, discovered_at, last_scanned_at, state) \
         VALUES ('ii-kmj', 'root-kmj', 'M31/Ha', 2, \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'resolved')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    for id in ["kmj-1", "kmj-2"] {
        sqlx::query(
            "INSERT INTO inbox_file_metadata \
                (id, inbox_item_id, relative_file_path, instrume) \
             VALUES (?, 'ii-kmj', ?, 'ASI2600MM Pro')",
        )
        .bind(format!("ifm-{id}"))
        .bind(format!("M31/Ha/{id}.fits"))
        .execute(db.pool())
        .await
        .unwrap();
    }

    // Intact rows go in the acquisition branch of the UNION and the corrupt
    // row in the calibration branch, so both branches are evaluated.
    sqlx::query(
        "INSERT INTO acquisition_session (id, session_key, root_id, frame_ids, created_at) \
         VALUES ('acq-kmj-ok', 'k', 'root-kmj', '[\"kmj-1\",\"kmj-2\"]', '2026-01-02T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO calibration_session \
            (id, session_key, root_id, frame_ids, kind, created_at) \
         VALUES ('cal-kmj-bad', 'k', 'root-kmj', ?, 'dark', '2026-01-01T00:00:00Z')",
    )
    .bind(MALFORMED)
    .execute(db.pool())
    .await
    .unwrap();

    let ids = vec!["acq-kmj-ok".to_owned(), "cal-kmj-bad".to_owned()];
    let rows = list_session_cameras(db.pool(), &ids)
        .await
        .expect("malformed frame_ids must not fail the camera rollup");

    // `json_each` is INNER-joined here, so the corrupt session contributes
    // no frames and therefore no camera row at all.
    assert_eq!(rows.len(), 1, "only the intact session resolves a camera: {rows:?}");
    assert_eq!(rows[0].session_id, "acq-kmj-ok");
    assert_eq!(rows[0].camera, "ASI2600MM Pro");
    assert_eq!(rows[0].frame_count, 2, "both live frames vote for the camera");
}
