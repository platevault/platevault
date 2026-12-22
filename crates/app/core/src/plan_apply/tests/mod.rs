// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use audit::EventBus;
use fs_executor::failure::{FailureCode, PlanItemFailure};
use fs_executor::RollbackOutcome;
use persistence_core::Database;
use persistence_lifecycle::repositories::audit::{
    count_audit_entries, list_audit_entries, AuditLogFilter,
};
use persistence_plans::repositories::plans as repo;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use uuid::Uuid;

/// Stamp the approval-time CAS snapshot these tests skip by calling
/// `set_approved` directly (the executor refuses items without one,
/// astro_plan-h1bjk). A source that is already gone gets placeholder values,
/// so apply reports `SourceMissing`.
async fn stamp_snapshots(db: &Database, plan_id: &str) {
    for item in repo::list_plan_items(db.pool(), plan_id).await.unwrap() {
        let snap = fs_executor::ops::cas_check::snapshot_from_metadata(camino::Utf8Path::new(
            &item.from_relative_path,
        ));
        let (mtime, size) = match snap {
            Some(s) => (s.approved_mtime, s.approved_size_bytes),
            None => (Some("2026-01-01T00:00:00Z".to_owned()), Some(1)),
        };
        persistence_plans::test_support::update_item_fs_snapshot(
            db.pool(),
            &item.id,
            mtime.as_deref(),
            size,
        )
        .await
        .unwrap();
    }
}

async fn setup() -> (Database, EventBus) {
    let db = persistence_core::test_support::setup_db().await;
    let bus = EventBus::with_pool(db.pool().clone());
    (db, bus)
}

async fn insert_approved_plan_with_items(db: &Database, plan_id: &str, item_count: usize) {
    insert_approved_plan_with_items_at(db, plan_id, plan_id, item_count).await;
}

/// [`insert_approved_plan_with_items`] with the item paths under `path_prefix`
/// instead of the plan id, so a test can give two plans the same paths.
async fn insert_approved_plan_with_items_at(
    db: &Database,
    plan_id: &str,
    path_prefix: &str,
    item_count: usize,
) {
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: plan_id,
            title: "Test",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();

    for i in 0..item_count {
        repo::insert_plan_item(
            db.pool(),
            &repo::InsertPlanItem {
                id: &format!("{plan_id}-item-{i}"),
                plan_id,
                item_index: i64::try_from(i + 1).unwrap(),
                name: "file.fits",
                action: "move",
                from_root_id: None,
                // Plan-scoped paths by default: tests share the process-global
                // ACTIVE_RUNS registry and run in parallel, so identical
                // relative paths across tests would trip the FR-017
                // overlap guard non-deterministically.
                from_relative_path: &format!("{path_prefix}/raw/file-{i}.fits"),
                to_root_id: None,
                to_relative_path: &format!("{path_prefix}/archive/file-{i}.fits"),
                reason: "test",
                protection: "normal",
                linked_entity: None,
                provenance_json: None,
                archive_path: None,
                source_id: None,
                category: None,
            },
        )
        .await
        .unwrap();
    }

    repo::update_plan_state(db.pool(), plan_id, "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), plan_id, "2026-06-01T00:00:00Z", "test-token").await.unwrap();
}

/// Wait (up to 10 s) for a background apply to leave `applying`.
async fn wait_until_not_applying(db: &Database, plan_id: &str) {
    for _ in 0..400 {
        if repo::get_plan(db.pool(), plan_id, false).await.unwrap().state != "applying" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A long-op sink that forwards every event to the returned receiver.
fn channel_sink() -> (OperationEventSink, UnboundedReceiver<OperationEvent>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        // A send fails only once the test has dropped the receiver, when no
        // one is left to read the event.
        let _ = tx.send(event);
    });
    (sink, rx)
}

/// Receive a run's long-op events up to and including its terminal
/// `Completed`/`Failed` event, which `terminal::handle_completed` emits after
/// its state, audit and bus writes. Panics if that event does not arrive
/// within 10 s.
async fn recv_until_terminal(
    events: &mut UnboundedReceiver<OperationEvent>,
) -> Vec<OperationEvent> {
    let received = async {
        let mut received = Vec::new();
        while let Some(event) = events.recv().await {
            let terminal = matches!(
                event.event_type,
                OperationEventType::Completed | OperationEventType::Failed
            );
            received.push(event);
            if terminal {
                return received;
            }
        }
        panic!("the long-op sink was dropped before the run's terminal event");
    };
    tokio::time::timeout(Duration::from_secs(10), received)
        .await
        .expect("the run emitted no terminal long-op event within 10 s")
}

/// [`register_fake_active_run`] for a run whose row exists as `run_id`, so
/// what it writes (a queued retry's event) satisfies the run foreign key.
fn register_fake_active_run_as(plan_id: &str, run_id: &str) {
    active_runs().insert(
        plan_id.to_owned(),
        ActiveRun {
            cancel_token: CancellationToken::new(),
            skip_set: SkipSet::new(),
            retry_queue: RetryQueue::new(),
            run_id: run_id.to_owned(),
            path_set: crate::path_set::PlanPathSet::new(),
        },
    );
}

/// Register a minimal `ActiveRun` directly in the process-global
/// registry, bypassing `apply_plan`/`resume_plan`'s executor spawn.
/// `retry_plan_item` requires a live entry before it will mutate any DB
/// state (review fix — see its doc comment); tests that exercise the
/// success path without driving a real executor need one of these.
/// Callers own removing it (or rely on process exit — the registry is a
/// `static`, so a leaked test entry cannot affect other plan ids).
fn register_fake_active_run(plan_id: &str) {
    register_fake_active_run_as(plan_id, "fake-run");
}

/// Build an [`ActiveRun`] with no control wiring of consequence — the guard
/// test only cares about presence/absence of the entry by key.
fn dummy_active_run() -> ActiveRun {
    ActiveRun {
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue: RetryQueue::new(),
        run_id: "run-guard-test".to_owned(),
        path_set: PlanPathSet::new(),
    }
}

/// A run's path claim for a terminal handler called directly, registered in a
/// registry of its own so it cannot overlap a concurrently running test's runs.
fn unshared_claim(plan_id: &str) -> ActiveRunGuard {
    let registry = Arc::new(DashMap::new());
    registry.insert(plan_id.to_owned(), dummy_active_run());
    ActiveRunGuard { registry, plan_id: plan_id.to_owned() }
}

/// An applying plan with `n` pending items and a fake run registered.
async fn applying_plan(db: &Database, plan_id: &str, n: usize) {
    insert_approved_plan_with_items(db, plan_id, n).await;
    let count = i64::try_from(n).unwrap();
    let run_id = format!("run-{plan_id}");
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", count, count)
        .await
        .unwrap();
    register_fake_active_run_as(plan_id, &run_id);
}

fn run_skip_set(plan_id: &str) -> SkipSet {
    active_runs().get(plan_id).unwrap().skip_set.clone()
}

use super::reconcile::test_hook::{HoldOwner, Stage as HoldStage};

use persistence_plans::repositories::plan_apply::test_fail;

async fn item_events(db: &Database, item_id: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT prior_state, new_state FROM plan_apply_events WHERE item_id = ? ORDER BY at, id",
    )
    .bind(item_id)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

async fn item_state_and_reason(db: &Database, item_id: &str) -> (String, Option<String>) {
    sqlx::query_as("SELECT item_state, failure_reason FROM plan_items WHERE id = ?")
        .bind(item_id)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

/// `(items_applied, items_failed, items_skipped, items_pending)` of a plan.
async fn plan_counters(db: &Database, plan_id: &str) -> (i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT items_applied, items_failed, items_skipped, items_pending FROM plans WHERE id = ?",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

/// The `applying -> failed` event a flush writes with a failed row: the
/// failure a Retry observes.
async fn append_failure_event(db: &Database, plan_id: &str, item_id: &str) {
    let run_id: String = sqlx::query_scalar(
        "SELECT id FROM plan_apply_runs WHERE plan_id = ? ORDER BY rowid DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    apply_repo::append_event(
        db.pool(),
        &domain_core::ids::new_id(),
        &run_id,
        plan_id,
        Some(item_id),
        "applying",
        "failed",
        "2026-12-12T00:00:00Z",
        None,
        None,
    )
    .await
    .unwrap();
}

mod apply_finalize;
mod archive_confirm;
mod claims_races;
mod failure_logging;
mod recovery_commit;
mod retry_queue;
