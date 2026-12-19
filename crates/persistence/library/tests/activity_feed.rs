// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One ordered Activity feed over every durable operation kind, and durable
//! refusals and failed saves (astro-plan-frbco, astro-plan-wre19.24).
//!
//! Outcome matrix: measurement run (running, completed clean, completed with
//! failures, canceled, interrupted, failed); import (running, interrupted,
//! settled clean, settled with a failed item, settled with only failed items);
//! transfer (running, settled clean, settled with a blocked item); refusal and
//! failed save (recorded, survives restart, retry kept); master adoption
//! (running, completed, failed with its error, interrupted). A previewed Import and
//! a merely reviewed transfer are not operations yet and do not appear.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{
    ActivityKind, ActivityOperation, ActivityRecordInput, ActivityRecordKind, ActivityRetry,
    ActivitySubject, OperationStatus,
};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use support::Fixture;
use uuid::Uuid;

async fn raw(fx: &Fixture) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&fx.db)).await.unwrap()
}

async fn measurement_run(
    conn: &mut SqliteConnection,
    sequence: i64,
    state: &str,
    failed: i64,
    unavailable: i64,
    at: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    let finished = (state != "running").then_some(at);
    sqlx::query(
        "INSERT INTO measurement_runs (id, sequence, method_name, method_version, state, \
         revision, requested, already_cached, measured, failed, unavailable, started_at, \
         finished_at) VALUES (?1, ?2, 'm', 1, ?3, 1, 5, 0, 1, ?4, ?5, ?6, ?7)",
    )
    .bind(id.to_string())
    .bind(sequence)
    .bind(state)
    .bind(failed)
    .bind(unavailable)
    .bind(at)
    .bind(finished)
    .execute(conn)
    .await
    .unwrap();
    id
}

async fn import(conn: &mut SqliteConnection, state: &str, phases: &[&str], at: &str) -> Uuid {
    let id = Uuid::new_v4();
    let keeps = phases.iter().any(|phase| matches!(*phase, "moved" | "source_kept"));
    let mode = (state != "previewed").then_some(if keeps { "move" } else { "copy" });
    let settled = (state == "settled").then_some(at);
    sqlx::query(
        "INSERT INTO import_operations (id, source_path, source_identity, mode, state, choices, \
         revision, created_at, updated_at, settled_at) VALUES (?1, x'2f73', 'x', ?2, ?3, '{}', \
         1, ?4, ?4, ?5)",
    )
    .bind(id.to_string())
    .bind(mode)
    .bind(state)
    .bind(at)
    .bind(settled)
    .execute(&mut *conn)
    .await
    .unwrap();
    for (seq, phase) in phases.iter().enumerate() {
        sqlx::query(
            "INSERT INTO import_items (op_id, seq, source_path, phase, reason, detail) \
             VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
        )
        .bind(id.to_string())
        .bind(i64::try_from(seq).unwrap())
        .bind(format!("f{seq}").into_bytes())
        .bind(phase)
        .bind((*phase == "failed").then_some("disk full"))
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    id
}

async fn transfer(
    conn: &mut SqliteConnection,
    state: &str,
    outcomes: &[Option<&str>],
    at: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    // The storage validator allows `moved` and `source_kept` on a Move only.
    let kind = if outcomes.iter().any(|o| matches!(*o, Some("moved" | "source_kept"))) {
        "move"
    } else {
        "copy"
    };
    sqlx::query(
        "INSERT INTO storage_operations (id, kind, state, revision, created_at, updated_at) \
         VALUES (?1, ?2, ?3, 1, ?4, ?4)",
    )
    .bind(id.to_string())
    .bind(kind)
    .bind(state)
    .bind(at)
    .execute(&mut *conn)
    .await
    .unwrap();
    for (seq, outcome) in outcomes.iter().enumerate() {
        let phase = if outcome.is_some() { "settled" } else { "pending" };
        sqlx::query(
            "INSERT INTO storage_items (op_id, seq, path, identity, relied_on, phase, outcome, \
             reason, revision, updated_at) VALUES (?1, ?2, ?3, '{}', '[]', ?4, ?5, ?6, 1, ?7)",
        )
        .bind(id.to_string())
        .bind(i64::try_from(seq).unwrap())
        .bind(format!("t{seq}").into_bytes())
        .bind(phase)
        .bind(outcome)
        .bind((*outcome == Some("blocked")).then_some("destination exists"))
        .bind(at)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    id
}

// An adoption operation row. Its review, master and location are not needed to
// read the feed, so the foreign keys are off for the insert.
async fn adoption(conn: &mut SqliteConnection, state: &str, error: Option<&str>, at: &str) -> Uuid {
    let id = Uuid::new_v4();
    let finished = (state != "running").then_some(at);
    let master = (state == "completed").then(|| Uuid::new_v4().to_string());
    sqlx::query("PRAGMA foreign_keys = OFF").execute(&mut *conn).await.unwrap();
    sqlx::query(
        "INSERT INTO adoption_operations (id, review_id, state, phase, error, started_at, \
         finished_at, master_id) VALUES (?1, ?2, ?3, 'intent', ?4, ?5, ?6, ?7)",
    )
    .bind(id.to_string())
    .bind(Uuid::new_v4().to_string())
    .bind(state)
    .bind(error)
    .bind(at)
    .bind(finished)
    .bind(master)
    .execute(conn)
    .await
    .unwrap();
    id
}

fn row(rows: &[ActivityOperation], id: Uuid) -> &ActivityOperation {
    rows.iter().find(|row| row.id == id).unwrap_or_else(|| panic!("{id} is not in the feed"))
}

async fn feed(catalog: &Catalog) -> Vec<ActivityOperation> {
    catalog.activity_operations(None, 0, 100).await.unwrap()
}

#[tokio::test]
async fn measurement_run_rows_read_as_their_outcome() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let running = measurement_run(&mut conn, 1, "running", 0, 0, "2026-12-01T10:00:00Z").await;
    let clean = measurement_run(&mut conn, 2, "completed", 0, 0, "2026-12-01T10:01:00Z").await;
    let partial = measurement_run(&mut conn, 3, "completed", 1, 0, "2026-12-01T10:02:00Z").await;
    let unavailable =
        measurement_run(&mut conn, 4, "completed", 0, 2, "2026-12-01T10:03:00Z").await;
    let canceled = measurement_run(&mut conn, 5, "canceled", 0, 0, "2026-12-01T10:04:00Z").await;
    let interrupted =
        measurement_run(&mut conn, 6, "interrupted", 0, 0, "2026-12-01T10:05:00Z").await;
    let failed = measurement_run(&mut conn, 7, "failed", 0, 0, "2026-12-01T10:06:00Z").await;
    let rows = feed(&catalog).await;
    for (id, status) in [
        (running, OperationStatus::Running),
        (clean, OperationStatus::Succeeded),
        (partial, OperationStatus::Partial),
        (unavailable, OperationStatus::Partial),
        (canceled, OperationStatus::Canceled),
        (interrupted, OperationStatus::Interrupted),
        (failed, OperationStatus::Failed),
    ] {
        let found = row(&rows, id);
        assert_eq!(found.kind, ActivityKind::MeasurementRun);
        assert_eq!(found.status, status, "{id}");
        assert_eq!(found.settled_at.is_some(), status.is_terminal(), "{id}");
    }
    assert_eq!(row(&rows, partial).reasons, vec!["1 failed, 0 unavailable".to_string()]);
    assert_eq!(row(&rows, clean).reasons.len(), 0);
}

#[tokio::test]
async fn adoption_rows_read_as_their_outcome() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let running = adoption(&mut conn, "running", None, "2026-12-01T10:00:00Z").await;
    let done = adoption(&mut conn, "completed", None, "2026-12-01T10:01:00Z").await;
    let failed = adoption(&mut conn, "failed", Some("copy failed"), "2026-12-01T10:02:00Z").await;
    let interrupted = adoption(&mut conn, "interrupted", None, "2026-12-01T10:03:00Z").await;
    let rows = feed(&catalog).await;
    for (id, status) in [
        (running, OperationStatus::Running),
        (done, OperationStatus::Succeeded),
        (failed, OperationStatus::Failed),
        (interrupted, OperationStatus::Interrupted),
    ] {
        let found = row(&rows, id);
        assert_eq!(found.kind, ActivityKind::Adoption);
        assert_eq!(found.status, status, "{id}");
        assert_eq!(found.settled_at.is_some(), status.is_terminal(), "{id}");
        assert_eq!(rows.iter().filter(|r| r.id == id).count(), 1, "{id} is listed once");
    }
    assert_eq!(row(&rows, failed).reasons, vec!["copy failed".to_string()]);
    assert_eq!(row(&rows, done).reasons.len(), 0);
}

#[tokio::test]
async fn adoptions_order_by_instant_with_other_kinds_and_page_exactly() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let oldest = measurement_run(&mut conn, 1, "completed", 0, 0, "2026-12-01T10:00:00Z").await;
    // Fractional seconds: "…:05Z" is after "…:05.5Z" by instant, not by text.
    let middle = adoption(&mut conn, "completed", None, "2026-12-01T10:00:05.5Z").await;
    let after = import(&mut conn, "settled", &["copied"], "2026-12-01T10:00:05Z").await;
    let newest = adoption(&mut conn, "failed", Some("x"), "2026-12-01T10:01:00Z").await;
    let want = vec![newest, middle, after, oldest];
    let all = feed(&catalog).await;
    assert_eq!(all.iter().map(|r| r.id).collect::<Vec<_>>(), want);
    let mut paged = Vec::new();
    for offset in 0..4 {
        let page = catalog.activity_operations(None, offset, 1).await.unwrap();
        paged.extend(page.iter().map(|r| r.id));
    }
    assert_eq!(paged, want);
    let by_location = catalog.activity_operations(Some(Uuid::new_v4()), 0, 10).await.unwrap();
    assert!(by_location.is_empty(), "a location filter lists scans only");
}

#[tokio::test]
async fn import_rows_read_as_their_outcome_and_a_preview_is_not_listed() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T11:00:00Z";
    let previewed = import(&mut conn, "previewed", &["ready"], at).await;
    let running = import(&mut conn, "running", &["pending"], at).await;
    let interrupted = import(&mut conn, "interrupted", &["pending", "copied"], at).await;
    let clean = import(&mut conn, "settled", &["copied", "excluded", "duplicate"], at).await;
    let partial = import(&mut conn, "settled", &["copied", "failed"], at).await;
    let all_failed = import(&mut conn, "settled", &["failed", "uncertain"], at).await;
    let rows = feed(&catalog).await;
    assert!(rows.iter().all(|row| row.id != previewed), "a preview is not an operation");
    for (id, status) in [
        (running, OperationStatus::Running),
        (interrupted, OperationStatus::Interrupted),
        (clean, OperationStatus::Succeeded),
        (partial, OperationStatus::Partial),
        (all_failed, OperationStatus::Failed),
    ] {
        let found = row(&rows, id);
        assert_eq!(found.kind, ActivityKind::Import);
        assert_eq!(found.status, status, "{id}");
    }
    assert_eq!(row(&rows, partial).reasons, vec!["1 of 2 items did not land".to_string()]);
}

#[tokio::test]
async fn transfer_rows_read_as_their_outcome_and_exclude_imports_and_unreviewed() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T12:00:00Z";
    let reviewed = transfer(&mut conn, "reviewed", &[None], at).await;
    let running = transfer(&mut conn, "running", &[Some("copied"), None], at).await;
    let clean = transfer(&mut conn, "settled", &[Some("moved"), Some("moved")], at).await;
    let blocked = transfer(&mut conn, "settled", &[Some("copied"), Some("blocked")], at).await;
    let none_landed = transfer(&mut conn, "settled", &[Some("blocked")], at).await;
    // An Import's transfer is listed by its Import, never twice, also once
    // settling has cleared the item's pointer to it.
    let owned = transfer(&mut conn, "settled", &[Some("copied")], at).await;
    let imported = import(&mut conn, "settled", &["copied"], at).await;
    for pointer in [Some(owned.to_string()), None] {
        sqlx::query(
            "UPDATE import_items SET storage_op_id = ?1, storage_seq = ?2 WHERE op_id = ?3",
        )
        .bind(pointer.as_deref())
        .bind(pointer.as_ref().map(|_| 0_i64))
        .bind(imported.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = feed(&catalog).await;
    assert!(rows.iter().all(|row| row.id != reviewed && row.id != owned));
    assert!(rows.iter().any(|row| row.id == imported));
    for (id, status) in [
        (running, OperationStatus::Running),
        (clean, OperationStatus::Succeeded),
        (blocked, OperationStatus::Partial),
        (none_landed, OperationStatus::Failed),
    ] {
        let found = row(&rows, id);
        assert_eq!(found.kind, ActivityKind::Transfer);
        assert_eq!(found.status, status, "{id}");
    }
    assert_eq!(row(&rows, blocked).reasons, vec!["1 of 2 items did not land".to_string()]);
}

// J13 S3: a Project's archive is a storage move that `archive_moves` ties to the
// Project, so its row names that Project as the subject. A move with no
// Project (Sessions > Archive) stays a plain transfer with no subject.
#[tokio::test]
async fn a_project_archive_move_reads_as_a_project_archive_naming_its_project() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T12:00:00Z";
    let archive = transfer(&mut conn, "settled", &[Some("moved")], at).await;
    let plain = transfer(&mut conn, "settled", &[Some("moved")], "2026-12-01T11:00:00Z").await;
    let project = Uuid::new_v4();
    sqlx::query("PRAGMA foreign_keys = OFF").execute(&mut conn).await.unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at) \
         VALUES (?1, 'NGC 7000', 1, ?2, ?2)",
    )
    .bind(project.to_string())
    .bind(at)
    .execute(&mut conn)
    .await
    .unwrap();
    for (op, project_id, project_op) in [
        (archive, Some(project.to_string()), Some(Uuid::new_v4().to_string())),
        (plain, None, None),
    ] {
        sqlx::query(
            "INSERT INTO archive_moves (storage_operation_id, seq, project_id, \
             project_operation_id, session_id, asset_id, from_location_id, from_path, \
             from_fingerprint, to_location_id, to_path, size_bytes, links) \
             VALUES (?1, 0, ?2, ?3, 's', 'a', 'l1', x'01', 'f', 'l2', x'02', 1, '[]')",
        )
        .bind(op.to_string())
        .bind(project_id)
        .bind(project_op)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = feed(&catalog).await;
    let found = row(&rows, archive);
    assert_eq!(found.kind, ActivityKind::ProjectArchive);
    let subject = found.subject.as_ref().expect("an archive names its Project");
    assert_eq!(
        (subject.kind.as_str(), subject.id, subject.label.as_str()),
        ("project", Some(project), "NGC 7000")
    );
    assert_eq!(row(&rows, plain).kind, ActivityKind::Transfer);
    assert!(row(&rows, plain).subject.is_none());
}

#[tokio::test]
async fn the_running_read_lists_every_running_transfer_however_old_and_nothing_else() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let old = transfer(&mut conn, "running", &[None], "2026-01-01T00:00:00Z").await;
    for _ in 0..30 {
        transfer(&mut conn, "settled", &[Some("copied")], "2026-12-01T12:00:00Z").await;
    }
    let rows = catalog.running_activity_operations().await.unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![old]);
    assert_eq!(rows[0].status, OperationStatus::Running);
}

#[tokio::test]
async fn the_running_read_uses_the_open_index_not_a_scan_of_settled_history() {
    let fx = Fixture::new();
    let _catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    transfer(&mut conn, "running", &[None], "2026-12-01T00:00:00Z").await;
    for _ in 0..200 {
        transfer(&mut conn, "settled", &[Some("copied")], "2026-12-01T12:00:00Z").await;
    }
    let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        persistence_library::RUNNING_IDS_SQL
    )))
    .fetch_all(&mut conn)
    .await
    .unwrap()
    .iter()
    .map(|row| sqlx::Row::get::<String, _>(row, "detail"))
    .collect();
    assert!(
        plan.iter().any(|line| line.contains("storage_operations_open")),
        "plan did not use the open index: {plan:?}"
    );
    assert!(plan.iter().all(|line| line != "SCAN o"), "full table scan: {plan:?}");
}

#[tokio::test]
async fn feed_is_one_ordered_page_across_kinds() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    // Fractional seconds sort by instant, not by text: "…:05Z" is after "…:05.5Z".
    let first = measurement_run(&mut conn, 1, "completed", 0, 0, "2026-12-01T10:00:05.5Z").await;
    let second = import(&mut conn, "settled", &["copied"], "2026-12-01T10:00:05Z").await;
    let third = transfer(&mut conn, "settled", &[Some("copied")], "2026-12-01T10:00:04Z").await;
    let newest = measurement_run(&mut conn, 2, "completed", 0, 0, "2026-12-01T10:01:00Z").await;
    let all = feed(&catalog).await;
    let ids: Vec<Uuid> = all.iter().map(|row| row.id).collect();
    assert_eq!(ids, vec![newest, first, second, third]);
    let page = catalog.activity_operations(None, 1, 2).await.unwrap();
    assert_eq!(page.iter().map(|row| row.id).collect::<Vec<_>>(), vec![first, second]);
    let tail = catalog.activity_operations(None, 3, 5).await.unwrap();
    assert_eq!(tail.iter().map(|row| row.id).collect::<Vec<_>>(), vec![third]);
}

fn failed_save() -> ActivityRecordInput {
    ActivityRecordInput {
        kind: ActivityRecordKind::FailedSave,
        operation: "project_save".into(),
        subject: ActivitySubject {
            kind: "project".into(),
            id: Some(Uuid::new_v4()),
            label: "M31 mosaic".into(),
        },
        reason: "the catalog was busy".into(),
        retry: Some(ActivityRetry {
            command: "project_save".into(),
            payload: r#"{"name":"M31 mosaic"}"#.into(),
        }),
    }
}

#[tokio::test]
async fn refusals_and_failed_saves_are_durable_and_listed_with_identity_and_retry() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let save = failed_save();
    let refusal = ActivityRecordInput {
        kind: ActivityRecordKind::Refusal,
        operation: "project_archive".into(),
        reason: "an operation is already running".into(),
        retry: None,
        ..failed_save()
    };
    let saved = catalog.record_activity(&save).await.unwrap();
    let refused = catalog.record_activity(&refusal).await.unwrap();
    assert_eq!(saved.kind, ActivityKind::FailedSave);
    assert_eq!(refused.kind, ActivityKind::Refusal);
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let rows = feed(&reopened).await;
    let found = row(&rows, saved.id);
    assert_eq!(found.status, OperationStatus::Failed);
    assert_eq!(found.settled_at, Some(found.started_at.clone()));
    assert_eq!(found.action.as_deref(), Some("project_save"));
    assert_eq!(found.subject.as_ref(), Some(&save.subject));
    assert_eq!(found.retry.as_ref(), save.retry.as_ref());
    assert_eq!(found.reasons, vec!["the catalog was busy".to_string()]);
    let found = row(&rows, refused.id);
    assert_eq!(found.status, OperationStatus::Failed);
    assert_eq!(found.retry, None);
    assert_eq!(found.reasons, vec!["an operation is already running".to_string()]);
    assert_eq!(rows[0].id, refused.id, "newest first");
}

#[tokio::test]
async fn a_record_with_a_blank_reason_or_operation_is_refused_and_nothing_is_stored() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    for bad in [
        ActivityRecordInput { reason: "  ".into(), ..failed_save() },
        ActivityRecordInput { operation: String::new(), ..failed_save() },
    ] {
        assert!(catalog.record_activity(&bad).await.is_err());
    }
    assert_eq!(feed(&catalog).await.len(), 0);
}

#[tokio::test]
async fn a_location_filter_lists_scans_only() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    measurement_run(&mut conn, 1, "completed", 0, 0, "2026-12-01T10:00:00Z").await;
    catalog.record_activity(&failed_save()).await.unwrap();
    let rows = catalog.activity_operations(Some(Uuid::new_v4()), 0, 10).await.unwrap();
    assert_eq!(rows.len(), 0);
}

// Matrix for the paging, depth and outcome fixes: page order (fractional and
// tied stamps, one source), depth (offset past 1,000 scans), counts (copy
// verified/source kept vs. verification failed, import and transfer) and the
// write contract (subject identity, retry shape).

async fn pages_of_one(catalog: &Catalog, count: u32) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for offset in 0..count {
        let page = catalog.activity_operations(None, offset, 1).await.unwrap();
        assert_eq!(page.len(), 1, "page {offset}");
        ids.push(page[0].id);
    }
    ids
}

#[tokio::test]
async fn one_row_pages_follow_instant_order_with_fractional_stamps() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let whole = measurement_run(&mut conn, 1, "completed", 0, 0, "2026-12-01T10:00:05Z").await;
    let half = measurement_run(&mut conn, 2, "completed", 0, 0, "2026-12-01T10:00:05.5Z").await;
    assert_eq!(pages_of_one(&catalog, 2).await, vec![half, whole]);
}

#[tokio::test]
async fn one_row_pages_over_tied_stamps_repeat_and_skip_nothing() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T10:00:05Z";
    let mut expected = Vec::new();
    for sequence in 1..=4 {
        expected.push(measurement_run(&mut conn, sequence, "completed", 0, 0, at).await);
    }
    let mut seen = pages_of_one(&catalog, 4).await;
    let whole: Vec<Uuid> = feed(&catalog).await.iter().map(|row| row.id).collect();
    assert_eq!(seen, whole, "pages of one read the same order as one page");
    seen.sort();
    expected.sort();
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn history_past_one_thousand_scans_is_still_reachable() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    sqlx::query(
        "INSERT INTO locations (id, name, path_key, role, identity, volume_filesystem, \
         volume_stable_id, decision_revision, availability, volume_kind, created_at) \
         VALUES ('11111111-1111-4111-8111-111111111111', 'l', x'002f', 'captures', '{}', 'f', 's', \
         1, 'available', 'local', '2026-12-01T00:00:00Z')",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1001) \
         INSERT INTO scan_operations (id, location_id, scope_key, state, root_identity, \
         location_revision, progress, complete_scopes, incomplete_scopes, identity_verified, \
         sequence, started_at, finished_at) \
         SELECT printf('00000000-0000-4000-8000-%012d', i), \
         '11111111-1111-4111-8111-111111111111', x'002f', 'completed', '{\"volume\":{\"filesystem\":\"f\",\"stableId\":\"s\",\"fileIdsStable\":true,\"case\":\"sensitive\",\"normalization\":\"sensitive\"},\"fileId\":null}', 1, \
         '{\"discovered\":0,\"metadataRead\":0,\"unsupported\":0,\"unreadable\":0,\"completeDirectories\":0}', '[]', '[]', 1, \
         i, '2026-12-01T10:00:00Z', '2026-12-01T10:00:01Z' FROM n",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let last = catalog.activity_operations(None, 1000, 1).await.unwrap();
    assert_eq!(last.len(), 1, "the oldest of 1,001 scans");
    let by_location = catalog
        .activity_operations(
            Some(Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap()),
            1000,
            1,
        )
        .await
        .unwrap();
    assert_eq!(by_location.len(), 1);
}

async fn set_reason(conn: &mut SqliteConnection, import_item: bool, id: Uuid, code: &str) {
    let sql = if import_item {
        "UPDATE import_items SET reason = ?1 WHERE op_id = ?2 AND phase = 'source_kept'"
    } else {
        "UPDATE storage_items SET reason = ?1 WHERE op_id = ?2 AND outcome = 'source_kept'"
    };
    sqlx::query(sql)
        .bind(format!(r#"{{"code":"{code}"}}"#))
        .bind(id.to_string())
        .execute(conn)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_verified_copy_with_the_source_kept_is_not_a_failure() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T13:00:00Z";
    let no_trash = import(&mut conn, "settled", &["source_kept"], at).await;
    set_reason(&mut conn, true, no_trash, "trash_unsupported").await;
    let moved = transfer(&mut conn, "settled", &[Some("source_kept")], at).await;
    set_reason(&mut conn, false, moved, "trash_unsupported").await;
    let rows = feed(&catalog).await;
    for id in [no_trash, moved] {
        assert_eq!(row(&rows, id).status, OperationStatus::Succeeded);
        assert_eq!(row(&rows, id).reasons.len(), 0);
    }
}

// A kept source whose copy failed verification counts once, as unverified:
// never as both landed and not landed.
#[tokio::test]
async fn an_unverified_kept_copy_counts_once_and_says_why() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T13:00:00Z";
    let single_import = import(&mut conn, "settled", &["source_kept"], at).await;
    set_reason(&mut conn, true, single_import, "kept_copy_unproven").await;
    let single_transfer = transfer(&mut conn, "settled", &[Some("source_kept")], at).await;
    set_reason(&mut conn, false, single_transfer, "kept_copy_unproven").await;
    let mixed_import = import(&mut conn, "settled", &["moved", "source_kept", "failed"], at).await;
    set_reason(&mut conn, true, mixed_import, "kept_copy_unproven").await;
    let mixed_transfer =
        transfer(&mut conn, "settled", &[Some("moved"), Some("source_kept"), Some("blocked")], at)
            .await;
    set_reason(&mut conn, false, mixed_transfer, "kept_copy_unproven").await;
    let rows = feed(&catalog).await;
    for id in [single_import, single_transfer] {
        let found = row(&rows, id);
        assert_eq!(found.status, OperationStatus::Partial);
        assert_eq!(found.reasons, vec!["1 of 1 items could not be verified".to_string()]);
    }
    for id in [mixed_import, mixed_transfer] {
        let found = row(&rows, id);
        assert_eq!(found.status, OperationStatus::Partial);
        assert_eq!(
            found.reasons,
            vec![
                "1 of 3 items did not land".to_string(),
                "1 of 3 items could not be verified".to_string(),
            ]
        );
    }
}

#[tokio::test]
async fn a_record_without_a_subject_identity_or_with_a_broken_retry_is_refused() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let no_identity = ActivityRecordInput {
        subject: ActivitySubject { kind: "project".into(), id: None, label: " ".into() },
        ..failed_save()
    };
    let blank_command = ActivityRecordInput {
        retry: Some(ActivityRetry { command: " ".into(), payload: "{}".into() }),
        ..failed_save()
    };
    let bad_payload = ActivityRecordInput {
        retry: Some(ActivityRetry { command: "project_save".into(), payload: "not json".into() }),
        ..failed_save()
    };
    for bad in [no_identity, blank_command, bad_payload] {
        assert!(catalog.record_activity(&bad).await.is_err(), "{bad:?}");
    }
    assert_eq!(feed(&catalog).await.len(), 0);
    let id_only = ActivityRecordInput {
        subject: ActivitySubject {
            kind: "project".into(),
            id: Some(Uuid::new_v4()),
            label: String::new(),
        },
        retry: None,
        ..failed_save()
    };
    catalog.record_activity(&id_only).await.unwrap();
}

/// A Move item that reached `destination_verified`, as the journal records it,
/// then settled with `outcome` and a JSON reason `code`.
async fn verified_move_item(
    conn: &mut SqliteConnection,
    op: Uuid,
    seq: i64,
    outcome: &str,
    code: &str,
) {
    sqlx::query(
        "INSERT INTO storage_items (op_id, seq, path, identity, relied_on, phase, revision, \
         updated_at) VALUES (?1, ?2, ?3, '{}', '[]', 'pending', 1, '2026-12-01T12:00:00Z')",
    )
    .bind(op.to_string())
    .bind(seq)
    .bind(format!("v{seq}").into_bytes())
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE storage_items SET phase = 'destination_verified' WHERE op_id = ?1 AND seq = ?2",
    )
    .bind(op.to_string())
    .bind(seq)
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE storage_items SET phase = 'settled', outcome = ?3, reason = ?4, revision = 2 \
         WHERE op_id = ?1 AND seq = ?2",
    )
    .bind(op.to_string())
    .bind(seq)
    .bind(outcome)
    .bind(format!(r#"{{"code":"{code}","detail":"x"}}"#))
    .execute(&mut *conn)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_move_whose_copy_verified_reports_its_failed_or_uncertain_source_step() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T12:00:00Z";
    let refused = transfer(&mut conn, "settled", &[Some("moved")], at).await;
    sqlx::query("UPDATE storage_operations SET kind = 'move' WHERE id = ?1")
        .bind(refused.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    verified_move_item(&mut conn, refused, 1, "blocked", "trash_failed").await;
    verified_move_item(&mut conn, refused, 2, "uncertain", "trash_failed").await;
    let only_refused = transfer(&mut conn, "settled", &[Some("moved")], at).await;
    sqlx::query("DELETE FROM storage_items WHERE op_id = ?1")
        .bind(only_refused.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    verified_move_item(&mut conn, only_refused, 0, "blocked", "trash_failed").await;
    // Control: a Move blocked before its copy verified did not land.
    let before_copy = transfer(&mut conn, "settled", &[Some("blocked")], at).await;

    let rows = feed(&catalog).await;
    let mixed = row(&rows, refused);
    assert_eq!(mixed.status, OperationStatus::Partial);
    assert_eq!(
        mixed.reasons,
        vec![
            "1 of 3 items were copied and verified, but their source could not be moved to the \
             Trash"
                .to_string(),
            "1 of 3 items were copied and verified, but whether their source was moved to the \
             Trash is unknown"
                .to_string(),
        ]
    );
    let alone = row(&rows, only_refused);
    assert_eq!(alone.status, OperationStatus::Partial, "the copy landed: not Failed");
    assert_eq!(
        alone.reasons,
        vec!["1 of 1 items were copied and verified, but their source could not be moved to the \
             Trash"
            .to_string()]
    );
    let control = row(&rows, before_copy);
    assert_eq!(control.status, OperationStatus::Failed);
    assert_eq!(control.reasons, vec!["1 of 1 items did not land".to_string()]);
}

#[tokio::test]
async fn a_move_already_past_its_verified_copy_when_the_catalog_upgrades_keeps_it() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx).await;
    // The catalog as it was before `storage_verified_copies` existed.
    sqlx::raw_sql(
        "DROP TRIGGER storage_verified_copies_on_phase; DROP TABLE storage_verified_copies;",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let at = "2026-12-01T12:00:00Z";
    let open_item = |op: Uuid, seq: i64, phase: &'static str| {
        sqlx::query(
            "INSERT INTO storage_items (op_id, seq, path, identity, relied_on, phase, revision, \
             updated_at) VALUES (?1, ?2, ?3, '{}', '[]', ?4, 1, ?5)",
        )
        .bind(op.to_string())
        .bind(seq)
        .bind(format!("u{seq}").into_bytes())
        .bind(phase)
        .bind(at)
    };
    let moving = transfer(&mut conn, "running", &[], at).await;
    let trashing = transfer(&mut conn, "running", &[], at).await;
    for (op, kind) in [(moving, "move"), (trashing, "trash")] {
        sqlx::query("UPDATE storage_operations SET kind = ?2 WHERE id = ?1")
            .bind(op.to_string())
            .bind(kind)
            .execute(&mut conn)
            .await
            .unwrap();
    }
    open_item(moving, 0, "destination_verified").execute(&mut conn).await.unwrap();
    open_item(moving, 1, "retiring").execute(&mut conn).await.unwrap();
    // Control: a Move item whose copy had not started did not land.
    open_item(moving, 2, "pending").execute(&mut conn).await.unwrap();
    open_item(trashing, 0, "retiring").execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    // Recovery then settles each item.
    for (op, seq, outcome) in [
        (moving, 0, "blocked"),
        (moving, 1, "uncertain"),
        (moving, 2, "blocked"),
        (trashing, 0, "uncertain"),
    ] {
        sqlx::query(
            "UPDATE storage_items SET phase = 'settled', outcome = ?3, reason = ?4, revision = 2 \
             WHERE op_id = ?1 AND seq = ?2",
        )
        .bind(op.to_string())
        .bind(seq)
        .bind(outcome)
        .bind(r#"{"code":"trash_failed","detail":"x"}"#)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE storage_operations SET state = 'settled' WHERE id = ?1")
        .bind(moving.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    let recorded: Vec<(String, i64)> =
        sqlx::query_as("SELECT op_id, seq FROM storage_verified_copies ORDER BY seq")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert_eq!(
        recorded,
        vec![(moving.to_string(), 0), (moving.to_string(), 1)],
        "only the Move items past their verified copy; never plain Trash"
    );

    let rows = feed(&catalog).await;
    let upgraded = row(&rows, moving);
    assert_eq!(upgraded.status, OperationStatus::Partial);
    assert_eq!(
        upgraded.reasons,
        vec![
            "1 of 3 items did not land".to_string(),
            "1 of 3 items were copied and verified, but their source could not be moved to the \
             Trash"
                .to_string(),
            "1 of 3 items were copied and verified, but whether their source was moved to the \
             Trash is unknown"
                .to_string(),
        ]
    );
}

#[tokio::test]
async fn an_import_whose_copy_landed_reports_its_source_step_not_a_lost_copy() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx).await;
    let at = "2026-12-01T12:00:00Z";
    let id =
        import(&mut conn, "settled", &["moved", "source_kept", "uncertain", "uncertain"], at).await;
    // Item 1: the OS Trash refused after the copy landed. Item 2: the source
    // removal's outcome is unknown after the copy landed. Item 3: control, an
    // uncertain copy.
    for (seq, reason, detail) in [
        (1, Some(r#"{"code":"trash_failed","detail":"x"}"#), r#"{"landed":true}"#),
        (2, Some(r#"{"code":"trash_failed","detail":"x"}"#), r#"{"landed":true}"#),
        (3, None, r#"{"landed":false}"#),
    ] {
        sqlx::query(
            "UPDATE import_items SET reason = ?3, detail = ?4 WHERE op_id = ?1 AND seq = ?2",
        )
        .bind(id.to_string())
        .bind(seq)
        .bind(reason)
        .bind(detail)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = feed(&catalog).await;
    let found = row(&rows, id);
    assert_eq!(found.status, OperationStatus::Partial);
    assert_eq!(
        found.reasons,
        vec![
            "1 of 4 items did not land".to_string(),
            "1 of 4 items were copied and verified, but their source could not be moved to the \
             Trash"
                .to_string(),
            "1 of 4 items were copied and verified, but whether their source was moved to the \
             Trash is unknown"
                .to_string(),
        ]
    );
}

/// One settled, one-item Move as the journal leaves it: the item's last phase
/// is overwritten by `settled`, so only its outcome and reason remain.
async fn settled_move(conn: &mut SqliteConnection, outcome: &str, code: &str) -> Uuid {
    let op = transfer(conn, "settled", &[], "2026-12-01T12:00:00Z").await;
    sqlx::query("UPDATE storage_operations SET kind = 'move' WHERE id = ?1")
        .bind(op.to_string())
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO storage_items (op_id, seq, path, identity, relied_on, phase, outcome, \
         reason, revision, updated_at) VALUES (?1, 0, ?2, '{}', '[]', 'settled', ?3, ?4, 2, \
         '2026-12-01T12:00:00Z')",
    )
    .bind(op.to_string())
    .bind(format!("s-{op}").into_bytes())
    .bind(outcome)
    .bind(format!(r#"{{"code":"{code}","detail":"x"}}"#))
    .execute(&mut *conn)
    .await
    .unwrap();
    op
}

#[tokio::test]
async fn a_move_settled_before_the_catalog_upgrades_keeps_what_its_reason_proves() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx).await;
    // The catalog as it was before either copy table existed.
    sqlx::raw_sql(
        "DROP TRIGGER storage_verified_copies_on_phase; DROP TABLE storage_verified_copies; \
         DROP TABLE IF EXISTS storage_undecided_copies;",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let before_copy = settled_move(&mut conn, "blocked", "write_failed").await;
    let refused = settled_move(&mut conn, "blocked", "trash_failed").await;
    let interrupted = settled_move(&mut conn, "uncertain", "interrupted").await;
    // No proof either way: a verification failure comes before and after the copy.
    let unproven = settled_move(&mut conn, "blocked", "destination_mismatch").await;
    // Nor here: the copy reads the source, and so does the check before Trash.
    let unreadable = settled_move(&mut conn, "blocked", "source_unavailable").await;
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let rows = feed(&catalog).await;
    let expect = |id: Uuid, status: OperationStatus, reason: &str| {
        let got = row(&rows, id);
        assert_eq!(got.status, status, "{id}");
        assert_eq!(got.reasons, vec![reason.to_string()], "{id}");
    };
    expect(before_copy, OperationStatus::Failed, "1 of 1 items did not land");
    expect(
        refused,
        OperationStatus::Partial,
        "1 of 1 items were copied and verified, but their source could not be moved to the Trash",
    );
    expect(
        interrupted,
        OperationStatus::Partial,
        "1 of 1 items were copied and verified, but whether their source was moved to the Trash \
         is unknown",
    );
    expect(unproven, OperationStatus::Partial, "1 of 1 items could not be verified");
    expect(unreadable, OperationStatus::Partial, "1 of 1 items could not be verified");

    // Control: once the tables exist, a Move blocked by the copy's own check
    // never reached `destination_verified`, and did not land.
    let mut conn = raw(&fx).await;
    let later = settled_move(&mut conn, "blocked", "destination_mismatch").await;
    conn.close().await.unwrap();
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let rows = feed(&catalog).await;
    let got = row(&rows, later);
    assert_eq!(got.status, OperationStatus::Failed);
    assert_eq!(got.reasons, vec!["1 of 1 items did not land".to_string()]);
}

#[tokio::test]
async fn a_project_feed_filters_before_it_pages() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let project = Uuid::new_v4();
    let own = catalog
        .record_activity(&ActivityRecordInput {
            subject: ActivitySubject {
                kind: "project".into(),
                id: Some(project),
                label: "M31 mosaic".into(),
            },
            ..failed_save()
        })
        .await
        .unwrap();
    // 200 newer rows that name another Project, the page size the UI reads.
    for _ in 0..200 {
        catalog.record_activity(&failed_save()).await.unwrap();
    }
    let mut conn = raw(&fx).await;
    sqlx::query("UPDATE activity_records SET recorded_at = '2026-01-01T00:00:00Z' WHERE id = ?1")
        .bind(own.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let newest = catalog.activity_operations(None, 0, 200).await.unwrap();
    assert!(
        newest.iter().all(|row| row.id != own.id),
        "the newest 200 rows hide the Project's one"
    );
    let scoped = catalog.activity_project_operations(project, 0, 200).await.unwrap();
    assert_eq!(scoped.iter().map(|row| row.id).collect::<Vec<_>>(), vec![own.id]);
    let other = catalog.activity_project_operations(Uuid::new_v4(), 0, 200).await.unwrap();
    assert_eq!(other.len(), 0);
    let beyond = catalog.activity_project_operations(project, 1, 200).await.unwrap();
    assert!(beyond.is_empty(), "the offset counts the Project's own rows only");
}
