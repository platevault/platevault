// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::repositories::plans as plans_repo;
use persistence_core::Database;

async fn setup_with_approved_plan(db: &Database, plan_id: &str, item_count: usize) {
    plans_repo::insert_plan(
        db.pool(),
        &plans_repo::InsertPlan {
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
        plans_repo::insert_plan_item(
            db.pool(),
            &plans_repo::InsertPlanItem {
                id: &format!("{plan_id}-item-{i}"),
                plan_id,
                item_index: i64::try_from(i + 1).unwrap(),
                name: "file.fits",
                action: "move",
                from_root_id: None,
                from_relative_path: "raw/file.fits",
                to_root_id: None,
                to_relative_path: "archive/file.fits",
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

    plans_repo::update_plan_state(db.pool(), plan_id, "ready_for_review").await.unwrap();
    plans_repo::set_approved(db.pool(), plan_id, "2026-06-01T00:00:00Z", "test-token")
        .await
        .unwrap();
}

#[tokio::test]
async fn cas_approved_to_applying_happy_path() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p1", 2).await;

    cas_approved_to_applying(db.pool(), "p1", "run-1", "test-token", 2, 2).await.unwrap();

    let plan = plans_repo::get_plan(db.pool(), "p1", false).await.unwrap();
    assert_eq!(plan.state, "applying");

    let run = get_active_run(db.pool(), "p1").await.unwrap().expect("run should exist");
    assert_eq!(run.plan_id, "p1");
    assert_eq!(run.items_total, 2);
}

/// The apply CAS is bound to the token the request was authorised with, not
/// just to `state = 'approved'`.
///
/// `apply_plan` checks the token, then loads items and resolves paths. A
/// reopen plus re-approval inside that window leaves the plan `approved`
/// again under a new token, so a state-only CAS let the older request apply
/// the edited plan under the revoked one.
#[tokio::test]
async fn cas_rejects_a_token_revoked_by_a_reopen() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-revoked", 1).await;

    // The plan is reopened, edited, and approved again under a new token.
    plans_repo::set_reopened(db.pool(), "p-revoked").await.unwrap();
    plans_repo::update_plan_state(db.pool(), "p-revoked", "ready_for_review").await.unwrap();
    plans_repo::set_approved(db.pool(), "p-revoked", "2026-06-02T00:00:00Z", "token-2")
        .await
        .unwrap();

    let err = cas_approved_to_applying(db.pool(), "p-revoked", "run-old", "test-token", 1, 1)
        .await
        .unwrap_err();
    assert!(matches!(err, DbError::ApprovalStale(_)), "got {err:?}");

    // The plan is untouched: still awaiting an apply under the live token.
    let plan = plans_repo::get_plan(db.pool(), "p-revoked", false).await.unwrap();
    assert_eq!(plan.state, "approved");
    assert!(get_active_run(db.pool(), "p-revoked").await.unwrap().is_none());

    // And the live token still works.
    cas_approved_to_applying(db.pool(), "p-revoked", "run-new", "token-2", 1, 1).await.unwrap();
}

/// A wrong state is still reported as a lost CAS, not as a stale token: the
/// two map to different contract codes, and only the state case is retryable
/// by re-reading the plan.
#[tokio::test]
async fn cas_reports_a_wrong_state_separately_from_a_stale_token() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-state", 1).await;
    plans_repo::update_plan_state(db.pool(), "p-state", "applying").await.unwrap();

    let err = cas_approved_to_applying(db.pool(), "p-state", "run-s", "test-token", 1, 1)
        .await
        .unwrap_err();
    assert!(matches!(err, DbError::CasFailed(_)), "got {err:?}");
}

/// Spec 025 T025: a rollback attempt is durably recorded on the
/// `plan_apply_events` row, not just reported in memory.
///
/// The executor only attempts a rollback on the cross-volume
/// copy-then-delete path (`crates/fs/executor/src/ops/move_op.rs`), whose
/// failure injection is private to that crate, so this asserts the audit
/// write itself: the three `rollback_*` columns round-trip the outcome that
/// `plan_apply::callbacks` passes down when `rollback_attempted` is set.
#[tokio::test]
async fn append_event_persists_rollback_attempt() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-rollback", 1).await;
    cas_approved_to_applying(db.pool(), "p-rollback", "run-rb", "test-token", 1, 1).await.unwrap();

    let failure = EventFailure {
        code: "copy_succeeded_delete_failed_rollback_failed",
        message: "delete of source failed after copy; rollback also failed",
        recoverable: false,
    };
    let rollback = EventRollback {
        attempted: true,
        outcome: "failed",
        message: Some("could not remove the copied destination file"),
    };

    append_event(
        db.pool(),
        "ev-rb-1",
        "run-rb",
        "p-rollback",
        Some("p-rollback-item-0"),
        "applying",
        "failed",
        "2026-06-01T00:00:01Z",
        Some(&failure),
        Some(&rollback),
    )
    .await
    .unwrap();

    let (attempted, outcome, message): (Option<i64>, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT rollback_attempted, rollback_outcome, rollback_message \
             FROM plan_apply_events WHERE id = ?",
        )
        .bind("ev-rb-1")
        .fetch_one(db.pool())
        .await
        .unwrap();

    assert_eq!(attempted, Some(1), "rollback_attempted must persist as true");
    assert_eq!(outcome.as_deref(), Some("failed"));
    assert_eq!(message.as_deref(), Some("could not remove the copied destination file"));
}

/// A non-rollback event leaves all three `rollback_*` columns NULL, so a
/// reader can distinguish "no rollback was needed" from "rollback failed".
#[tokio::test]
async fn append_event_without_rollback_leaves_columns_null() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-norb", 1).await;
    cas_approved_to_applying(db.pool(), "p-norb", "run-norb", "test-token", 1, 1).await.unwrap();

    append_event(
        db.pool(),
        "ev-norb-1",
        "run-norb",
        "p-norb",
        Some("p-norb-item-0"),
        "applying",
        "applied",
        "2026-06-01T00:00:01Z",
        None,
        None,
    )
    .await
    .unwrap();

    let (attempted, outcome, message): (Option<i64>, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT rollback_attempted, rollback_outcome, rollback_message \
             FROM plan_apply_events WHERE id = ?",
        )
        .bind("ev-norb-1")
        .fetch_one(db.pool())
        .await
        .unwrap();

    assert_eq!(attempted, None);
    assert_eq!(outcome, None);
    assert_eq!(message, None);
}

#[tokio::test]
async fn cas_fails_if_not_approved() {
    let db = persistence_core::test_support::setup_db().await;
    plans_repo::insert_plan(
        db.pool(),
        &plans_repo::InsertPlan {
            id: "p2",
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

    let err =
        cas_approved_to_applying(db.pool(), "p2", "run-x", "test-token", 0, 0).await.unwrap_err();
    assert!(matches!(err, DbError::CasFailed(_)), "expected CasFailed, got {err:?}");
}

/// I3: a flush onto a row that is already terminal changes no row. PR-A
/// let an outcome overwrite a late `skipped`; the start claim makes that
/// skip impossible, so the row is kept (astro_plan-x21gg PR-B).
#[tokio::test]
async fn stale_flush_after_terminal_changes_no_row() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-ls", 2).await;
    cas_approved_to_applying(db.pool(), "p-ls", "run-ls", "test-token", 2, 2).await.unwrap();
    assert_eq!(
        skip_pending_item(db.pool(), "p-ls", "p-ls-item-0", || true).await.unwrap(),
        SkipWrite::Skipped
    );
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = 'p-ls-item-1'")
        .execute(db.pool())
        .await
        .unwrap();

    let mut conn = db.pool().acquire().await.unwrap();
    batch_flush_item_states(
        &mut conn,
        "p-ls",
        &[
            BatchItemState {
                item_id: "p-ls-item-0",
                new_state: "succeeded",
                failure_reason: None,
                is_stale: false,
            },
            BatchItemState {
                item_id: "p-ls-item-1",
                new_state: "succeeded",
                failure_reason: None,
                is_stale: false,
            },
        ],
        2,
        0,
        0,
    )
    .await
    .unwrap();
    drop(conn);

    let items = plans_repo::list_plan_items(db.pool(), "p-ls").await.unwrap();
    assert_eq!(items[0].item_state, "skipped", "a terminal skip is never overwritten");
    assert_eq!(items[1].item_state, "failed", "a terminal failure is never overwritten");
}

async fn set_state(db: &Database, item_id: &str, state: &str) {
    sqlx::query("UPDATE plan_items SET item_state = ? WHERE id = ?")
        .bind(state)
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();
}

async fn applying(db: &Database, plan_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_items WHERE plan_id = ? AND item_state = 'applying'",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

/// Record a failure event for `item_id` and mark it failed.
async fn fail_item(db: &Database, plan_id: &str, run_id: &str, item_id: &str, id: &str) {
    set_state(db, item_id, "failed").await;
    append_event(
        db.pool(),
        id,
        run_id,
        plan_id,
        Some(item_id),
        "applying",
        "failed",
        "2026-12-11T00:00:00Z",
        None,
        None,
    )
    .await
    .unwrap();
}

/// B5: no start, forward or retry, takes the applying count past the
/// limit, however many outcomes are still unsaved.
#[tokio::test]
async fn start_journal_never_exceeds_the_claim_limit() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-cl", 40).await;
    cas_approved_to_applying(db.pool(), "p-cl", "run-cl", "test-token", 40, 40).await.unwrap();
    fail_item(&db, "p-cl", "run-cl", "p-cl-item-39", "ev-f1").await;
    assert!(queue_retry(db.pool(), "run-cl", "p-cl", "p-cl-item-39", Some("ev-f1"), "t")
        .await
        .unwrap()
        .is_some());

    for i in 0..32 {
        let id = format!("p-cl-item-{i}");
        assert_eq!(item_start_applying(db.pool(), "p-cl", &id).await.unwrap(), ItemStart::Started);
    }
    assert_eq!(applying(&db, "p-cl").await, CLAIM_LIMIT);
    assert_eq!(
        item_start_applying(db.pool(), "p-cl", "p-cl-item-32").await.unwrap(),
        ItemStart::WindowFull
    );
    assert_eq!(
        item_start_applying(db.pool(), "p-cl", "p-cl-item-39").await.unwrap(),
        ItemStart::WindowFull,
        "a queued retry waits for a slot too"
    );
    assert_eq!(applying(&db, "p-cl").await, CLAIM_LIMIT);

    // One outcome settles: one slot frees, and the retry takes it.
    set_state(&db, "p-cl-item-0", "succeeded").await;
    assert_eq!(
        item_start_applying(db.pool(), "p-cl", "p-cl-item-39").await.unwrap(),
        ItemStart::Started
    );
    assert_eq!(applying(&db, "p-cl").await, CLAIM_LIMIT);
}

/// B4: two Retry calls that observed one failure queue one attempt; a
/// caller holding an older failure loses to a newer one, which a fresh
/// Retry may queue.
#[tokio::test]
async fn retry_is_a_cas_on_the_observed_failure() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-rq", 1).await;
    cas_approved_to_applying(db.pool(), "p-rq", "run-rq", "test-token", 1, 1).await.unwrap();
    let item = "p-rq-item-0";
    fail_item(&db, "p-rq", "run-rq", item, "ev-f1").await;

    let a = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
    let b = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
    assert!(queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&a), "t").await.unwrap().is_some());
    assert!(
        queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&b), "t").await.unwrap().is_none(),
        "the second Retry of the same failure must lose"
    );
    let after = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
    assert!(
        queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&after), "t").await.unwrap().is_none(),
        "a queued retry is not a failure to retry"
    );

    // A's attempt runs and fails again.
    assert_eq!(item_start_applying(db.pool(), "p-rq", item).await.unwrap(), ItemStart::Started);
    fail_item(&db, "p-rq", "run-rq", item, "ev-f2").await;
    assert!(
        queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&b), "t").await.unwrap().is_none(),
        "a Retry of the old failure must lose to the new one"
    );
    let fresh = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
    assert!(queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&fresh), "t")
        .await
        .unwrap()
        .is_some());
    let queued: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ? AND new_state = 'retry_queued'",
    )
    .bind(item)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(queued, 2, "one attempt per observed failure");
}

/// Review 2119-5 #2: only a failure outcome is a failure to retry.
/// `refused` and `stale` rows stay eligible; a skip event or no event at
/// all never matches.
#[tokio::test]
async fn retry_matches_only_a_failure_outcome() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-rf", 4).await;
    cas_approved_to_applying(db.pool(), "p-rf", "run-rf", "test-token", 4, 4).await.unwrap();
    for (i, outcome) in [(0, "refused"), (1, "stale"), (2, "skipped")] {
        let item = format!("p-rf-item-{i}");
        set_state(&db, &item, "failed").await;
        let id = format!("ev-{i}");
        append_event(
            db.pool(),
            &id,
            "run-rf",
            "p-rf",
            Some(&item),
            "applying",
            outcome,
            "t",
            None,
            None,
        )
        .await
        .unwrap();
        let queued = queue_retry(db.pool(), "run-rf", "p-rf", &item, Some(&id), "t")
            .await
            .unwrap()
            .is_some();
        assert_eq!(queued, outcome != "skipped", "{outcome}");
    }
    set_state(&db, "p-rf-item-3", "failed").await;
    assert!(
        queue_retry(db.pool(), "run-rf", "p-rf", "p-rf-item-3", None, "t").await.unwrap().is_none(),
        "no event: nothing observed, nothing to retry"
    );
}

/// Review 2119-6: the drain, a Skip and a run's close all match the exact
/// queued event. A stale event is dropped with no write; the current one
/// is claimed, skipped or closed once.
#[tokio::test]
async fn queued_retry_writes_match_the_exact_queued_event() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p-qe", 1).await;
    cas_approved_to_applying(db.pool(), "p-qe", "run-qe", "test-token", 1, 1).await.unwrap();
    let item = "p-qe-item-0";
    let events = || async {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ?")
            .bind(item)
            .fetch_one(db.pool())
            .await
            .unwrap();
        n
    };
    fail_item(&db, "p-qe", "run-qe", item, "ev-f1").await;
    let a =
        queue_retry(db.pool(), "run-qe", "p-qe", item, Some("ev-f1"), "t").await.unwrap().unwrap();
    // A is claimed and fails; B is queued.
    assert_eq!(
        retry_start_applying(db.pool(), "p-qe", item, &a).await.unwrap(),
        ItemStart::Started
    );
    fail_item(&db, "p-qe", "run-qe", item, "ev-f2").await;
    let b =
        queue_retry(db.pool(), "run-qe", "p-qe", item, Some("ev-f2"), "t").await.unwrap().unwrap();
    let before = events().await;

    // Everything bound to A misses and writes nothing.
    assert_eq!(
        retry_start_applying(db.pool(), "p-qe", item, &a).await.unwrap(),
        ItemStart::Dropped
    );
    assert_eq!(
        skip_queued_retry(db.pool(), "run-qe", "p-qe", item, &a, || true).await.unwrap(),
        SkipWrite::NotEligible
    );
    let failure = EventFailure { code: "c", message: "m", recoverable: true };
    assert!(!close_queued_retry(db.pool(), "run-qe", "p-qe", item, Some(&a), "t", &failure)
        .await
        .unwrap());
    assert_eq!(events().await, before);

    // B is skipped; then nothing bound to B, or to no event, writes.
    assert_eq!(
        skip_queued_retry(db.pool(), "run-qe", "p-qe", item, &b, || true).await.unwrap(),
        SkipWrite::Skipped
    );
    let skipped = events().await;
    assert_eq!(
        retry_start_applying(db.pool(), "p-qe", item, &b).await.unwrap(),
        ItemStart::Dropped
    );
    for queued in [Some(b.as_str()), None] {
        assert!(!close_queued_retry(db.pool(), "run-qe", "p-qe", item, queued, "t", &failure)
            .await
            .unwrap());
    }
    assert_eq!(events().await, skipped, "no failed event on the skipped row");
}

#[tokio::test]
async fn item_state_transitions() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p3", 1).await;
    cas_approved_to_applying(db.pool(), "p3", "run-3", "test-token", 1, 1).await.unwrap();

    // Batch path: pending → succeeded in one flush (no applying intermediate).
    let mut conn = db.pool().acquire().await.unwrap();
    batch_flush_item_states(
        &mut conn,
        "p3",
        &[BatchItemState {
            item_id: "p3-item-0",
            new_state: "succeeded",
            failure_reason: None,
            is_stale: false,
        }],
        1,
        0,
        0,
    )
    .await
    .unwrap();

    let items = plans_repo::list_plan_items(db.pool(), "p3").await.unwrap();
    assert_eq!(items[0].item_state, "succeeded");

    let plan = plans_repo::get_plan(db.pool(), "p3", false).await.unwrap();
    assert_eq!(plan.items_applied, 1);
}

#[tokio::test]
async fn batch_cancel_pending_items_test() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p4", 3).await;
    cas_approved_to_applying(db.pool(), "p4", "run-4", "test-token", 3, 3).await.unwrap();

    // Apply first item via batch path.
    let mut conn = db.pool().acquire().await.unwrap();
    batch_flush_item_states(
        &mut conn,
        "p4",
        &[BatchItemState {
            item_id: "p4-item-0",
            new_state: "succeeded",
            failure_reason: None,
            is_stale: false,
        }],
        1,
        0,
        0,
    )
    .await
    .unwrap();

    // Cancel remaining 2.
    let cancelled = batch_cancel_pending_items(db.pool(), "p4").await.unwrap();
    assert_eq!(cancelled, 2);

    let plan = plans_repo::get_plan(db.pool(), "p4", false).await.unwrap();
    assert_eq!(plan.items_cancelled, 2);
    assert_eq!(plan.items_pending, 0);
}

#[tokio::test]
async fn recover_crashed_plan_pauses_and_interrupts_applying_items() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "pc1", 3).await;
    cas_approved_to_applying(db.pool(), "pc1", "run-c1", "test-token", 3, 3).await.unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = 'pc1-item-0'")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(list_applying_plan_ids(db.pool()).await.unwrap(), vec!["pc1".to_owned()]);

    assert!(recover_crashed_plan(db.pool(), "pc1", "2026-12-11T00:00:00Z").await.unwrap());

    let plan = plans_repo::get_plan(db.pool(), "pc1", false).await.unwrap();
    assert_eq!(plan.state, "paused", "crash-applying plan must become paused");
    assert_eq!((plan.items_failed, plan.items_pending, plan.items_applied), (1, 2, 0));
    let run = get_active_run(db.pool(), "pc1").await.unwrap().expect("run should exist");
    assert_eq!(run.terminal_state, Some("paused".to_owned()));
    assert_eq!(run.pause_reason, Some("crash".to_owned()));
    assert_eq!((run.items_failed, run.items_pending), (1, 2));

    let (state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT item_state, failure_reason FROM plan_items WHERE id = 'pc1-item-0'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(state, "failed");
    assert!(reason.unwrap().starts_with(INTERRUPTED_CODE));
    let events: Vec<(String, String, String, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT item_id, prior_state, new_state, failure_code, failure_recoverable \
         FROM plan_apply_events WHERE plan_id = 'pc1'",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(
        events,
        vec![(
            "pc1-item-0".to_owned(),
            "applying".to_owned(),
            "failed".to_owned(),
            Some(INTERRUPTED_CODE.to_owned()),
            Some(1)
        )]
    );
    assert_eq!(
        count_recovered_items(db.pool(), &["pc1".to_owned()]).await.unwrap(),
        vec![("pc1".to_owned(), 2, 1)]
    );

    // A second call finds the plan paused and writes nothing.
    assert!(!recover_crashed_plan(db.pool(), "pc1", "2026-12-11T00:00:01Z").await.unwrap());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn recovery_ignores_already_paused_and_terminal_plans() {
    let db = persistence_core::test_support::setup_db().await;
    // A plan in 'paused' state should not be affected.
    setup_with_approved_plan(&db, "pp1", 1).await;
    cas_approved_to_applying(db.pool(), "pp1", "run-pp1", "test-token", 1, 1).await.unwrap();
    pause_run_with_counts(db.pool(), "pp1", "run-pp1", "item.stale", 0, 1, 0, 0, 0).await.unwrap();

    assert_eq!(list_applying_plan_ids(db.pool()).await.unwrap(), Vec::<String>::new());
    assert!(!recover_crashed_plan(db.pool(), "pp1", "2026-12-11T00:00:00Z").await.unwrap());

    let plan = plans_repo::get_plan(db.pool(), "pp1", false).await.unwrap();
    assert_eq!(plan.state, "paused");
    // pause_reason stays 'item.stale', not overwritten to 'crash'.
    let run = get_active_run(db.pool(), "pp1").await.unwrap().expect("run should exist");
    assert_eq!(run.pause_reason, Some("item.stale".to_owned()));
}

#[tokio::test]
async fn complete_run_updates_plan_and_run() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "p6", 2).await;
    cas_approved_to_applying(db.pool(), "p6", "run-6", "test-token", 2, 2).await.unwrap();

    complete_run(db.pool(), "p6", "run-6", "applied", 2, 0, 0, 0).await.unwrap();

    let plan = plans_repo::get_plan(db.pool(), "p6", false).await.unwrap();
    assert_eq!(plan.state, "applied");
    assert_eq!(plan.items_applied, 2);

    let terminal: Option<String> =
        sqlx::query_scalar("SELECT terminal_state FROM plan_apply_runs WHERE id = 'run-6'")
            .fetch_optional(db.pool())
            .await
            .unwrap();
    assert_eq!(terminal.as_deref(), Some("applied"));
}

/// batch_flush_item_states must set item_stale=1 for stale items so
/// get_last_stale_item can find them (required by revalidate_pause_condition).
#[tokio::test]
async fn batch_flush_sets_item_stale_flag() {
    let db = persistence_core::test_support::setup_db().await;
    setup_with_approved_plan(&db, "ps1", 2).await;
    cas_approved_to_applying(db.pool(), "ps1", "run-ps1", "test-token", 2, 2).await.unwrap();

    let mut conn = db.pool().acquire().await.unwrap();
    batch_flush_item_states(
        &mut conn,
        "ps1",
        &[
            BatchItemState {
                item_id: "ps1-item-0",
                new_state: "stale",
                failure_reason: Some("item.stale: source changed"),
                is_stale: true,
            },
            BatchItemState {
                item_id: "ps1-item-1",
                new_state: "failed",
                failure_reason: Some("other error"),
                is_stale: false,
            },
        ],
        0,
        2,
        0,
    )
    .await
    .unwrap();

    let stale_flag: i64 =
        sqlx::query_scalar("SELECT item_stale FROM plan_items WHERE id = 'ps1-item-0'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(stale_flag, 1, "stale item must have item_stale=1");

    let non_stale_flag: i64 =
        sqlx::query_scalar("SELECT item_stale FROM plan_items WHERE id = 'ps1-item-1'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(non_stale_flag, 0, "non-stale item must keep item_stale=0");

    // Verify get_last_stale_item finds the stale item.
    let found = get_last_stale_item(db.pool(), "ps1").await.unwrap();
    assert!(found.is_some(), "get_last_stale_item must find the stale item");
    assert_eq!(found.unwrap().id, "ps1-item-0");
}

#[tokio::test]
async fn list_crash_interrupted_is_order_independent_with_sweep() {
    let db = persistence_core::test_support::setup_db().await;

    // pc: crashed mid-apply. pn: paused for a non-crash reason.
    setup_with_approved_plan(&db, "pc", 1).await;
    setup_with_approved_plan(&db, "pn", 1).await;
    cas_approved_to_applying(db.pool(), "pc", "run-pc", "test-token", 1, 1).await.unwrap();
    cas_approved_to_applying(db.pool(), "pn", "run-pn", "test-token", 1, 1).await.unwrap();
    pause_run_with_counts(db.pool(), "pn", "run-pn", "item.stale", 0, 1, 0, 0, 0).await.unwrap();

    // Before the sweep: pc is still 'applying'.
    let before = list_crash_interrupted_plans(db.pool()).await.unwrap();
    assert_eq!(
        before,
        vec!["pc".to_owned()],
        "applying plan is interrupted; non-crash pause is not"
    );

    // After recovery: pc is 'paused' with reason 'crash' — still returned.
    recover_crashed_plan(db.pool(), "pc", "2026-12-11T00:00:00Z").await.unwrap();
    let after = list_crash_interrupted_plans(db.pool()).await.unwrap();
    assert_eq!(after, vec!["pc".to_owned()], "crash-paused plan stays in the set after the sweep");
}
