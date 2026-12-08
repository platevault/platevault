// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One ordered Activity feed over every durable operation kind, and durable
//! refusals and failed saves (astro-plan-frbco, astro-plan-wre19.24).
//!
//! Outcome matrix: measurement run (running, completed clean, completed with
//! failures, canceled, interrupted, failed); import (running, interrupted,
//! settled clean, settled with a failed item, settled with only failed items);
//! transfer (running, settled clean, settled with a blocked item); refusal and
//! failed save (recorded, survives restart, retry kept). A previewed Import and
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
    let mode = (state != "previewed").then_some("copy");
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
    sqlx::query(
        "INSERT INTO storage_operations (id, kind, state, revision, created_at, updated_at) \
         VALUES (?1, 'copy', ?2, 1, ?3, ?3)",
    )
    .bind(id.to_string())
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
    let clean = transfer(&mut conn, "settled", &[Some("copied"), Some("moved")], at).await;
    let blocked = transfer(&mut conn, "settled", &[Some("copied"), Some("blocked")], at).await;
    let none_landed = transfer(&mut conn, "settled", &[Some("blocked")], at).await;
    // An Import's transfer is listed by its Import, never twice.
    let owned = transfer(&mut conn, "settled", &[Some("copied")], at).await;
    let imported = import(&mut conn, "settled", &["copied"], at).await;
    sqlx::query("UPDATE import_items SET storage_op_id = ?1, storage_seq = 0 WHERE op_id = ?2")
        .bind(owned.to_string())
        .bind(imported.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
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
