// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

fn denied(item_id: &str) -> ItemProgressEvent {
    ItemProgressEvent::terminal(
        item_id.to_owned(),
        "applying",
        "failed",
        Some(PlanItemFailure {
            code: FailureCode::PermissionDenied,
            message: "denied".into(),
            recoverable: true,
        }),
        None,
    )
}

async fn latest_event_state(db: &Database, plan_id: &str, item_id: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT new_state FROM plan_apply_events WHERE plan_id = ? AND item_id = ? \
         ORDER BY rowid DESC LIMIT 1",
    )
    .bind(plan_id)
    .bind(item_id)
    .fetch_optional(db.pool())
    .await
    .unwrap()
}

/// Review 2119-4 #1: A and B both check the item `failed`. A queues, its
/// attempt runs and fails again, and only then does B go on. B read the
/// failure and the row together, so it holds the first failure and loses; it
/// must not pick up the new failure's id.
#[tokio::test]
async fn a_retry_reads_the_state_and_failure_in_one_snapshot() {
    let (db, bus) = setup().await;
    let plan_id = "p-r4-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(denied(&item)).await;
    callbacks.flush().await.unwrap();
    let queue = active_runs().get(plan_id).unwrap().retry_queue.clone();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryChecked);
    let (pool_a, id_a) = (db.pool().clone(), item.clone());
    let a = tokio::spawn(async move { retry_plan_item(&pool_a, "p-r4-b1", &id_a).await });
    hold.wait_held().await;
    let (pool_b, id_b) = (db.pool().clone(), item.clone());
    let b = tokio::spawn(async move { retry_plan_item(&pool_b, "p-r4-b1", &id_b).await });
    hold.wait_held().await;

    hold.release();
    a.await.unwrap().expect("A queues the attempt");
    assert_eq!(queue.drain_all(), vec![item.clone()]);
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(denied(&item)).await;
    callbacks.flush().await.unwrap();

    hold.release();
    let err = b.await.unwrap().expect_err("B observed the first failure");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert!(queue.drain_all().is_empty(), "B queued nothing");
    active_runs().remove(plan_id);
}

/// Review 2119-4 #2: one item's flush fails twice with every other slot
/// free. Its outcome is unsaved, so no new item may be claimed.
#[tokio::test]
async fn a_failed_flush_below_the_limit_blocks_new_claims() {
    let (db, bus) = setup().await;
    let plan_id = "p-r4-b2";
    applying_plan(&db, plan_id, 2).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    let first = format!("{plan_id}-item-0");
    assert_eq!(callbacks.on_item_start(&first).await, Ok(fs_executor::ItemStart::Started));
    callbacks
        .on_item_progress(ItemProgressEvent::terminal(
            first.clone(),
            "applying",
            "succeeded",
            None,
            None,
        ))
        .await;
    callbacks.faults.commits.store(2, std::sync::atomic::Ordering::SeqCst);
    assert!(callbacks.flush().await.is_err(), "both commits fail");
    assert_eq!(callbacks.buffered_len(), 0);
    assert_eq!(item_state_and_reason(&db, &first).await.0, "applying", "outcome unsaved");

    let second = format!("{plan_id}-item-1");
    assert_eq!(
        callbacks.on_item_start(&second).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "an unsaved batch blocks the claim with 31 slots free"
    );
    assert_eq!(item_state_and_reason(&db, &second).await.0, "pending", "item 2 never ran");
    active_runs().remove(plan_id);
}

/// Review 2119-4 #4: the failure event insert is rejected while the outcome
/// flushes. The failed state must not commit without the event a Retry needs.
#[tokio::test]
async fn a_failed_state_never_commits_without_its_failure_event() {
    let (db, bus) = setup().await;
    let plan_id = "p-r4-b4";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(denied(&item)).await;
    sqlx::query(
        "CREATE TRIGGER r4_b4_reject_failure_event BEFORE INSERT ON plan_apply_events \
         WHEN NEW.new_state = 'failed' AND NEW.plan_id = 'p-r4-b4' \
         BEGIN SELECT RAISE(ABORT, 'injected failure event insert'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    assert!(callbacks.flush().await.is_err(), "the flush cannot save the failure");
    sqlx::query("DROP TRIGGER r4_b4_reject_failure_event").execute(db.pool()).await.unwrap();
    assert_eq!(
        item_state_and_reason(&db, &item).await.0,
        "applying",
        "the row stays claimed for recovery, never `failed` without its event"
    );
    assert_ne!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("failed"));
    active_runs().remove(plan_id);
}

/// Review 2119-4 #5: Retry, then Skip, with no drain between. Skip wins
/// against the queued attempt that has not started, by its own event. A
/// failed row with no queued retry stays unskippable.
#[tokio::test]
async fn skip_wins_against_a_queued_retry_that_has_not_started() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r4-b5";
    applying_plan(&db, plan_id, 2).await;
    let queued = format!("{plan_id}-item-0");
    let failed = format!("{plan_id}-item-1");
    fail_with_event(&db, plan_id, &queued).await;
    fail_with_event(&db, plan_id, &failed).await;
    retry_plan_item(db.pool(), plan_id, &queued).await.expect("the Retry is queued");

    let skipped = skip_plan_item(db.pool(), plan_id, &queued).await.expect("Skip wins");
    assert_eq!(skipped.new_state, "skipped");
    assert_eq!(item_state_and_reason(&db, &queued).await.0, "skipped");
    assert_eq!(latest_event_state(&db, plan_id, &queued).await.as_deref(), Some("skipped"));
    // Review 2119-5: the Skip's own transaction owns the move; it reserves
    // nothing and drops the queued entry, so the drain never runs it.
    assert!(!run_skip_set(plan_id).take_or_start(&queued), "Skip reserves no queued retry");
    assert!(!run_retry_queue(plan_id).take(&queued), "the queued entry is dropped");
    let err = retry_plan_item(db.pool(), plan_id, &queued).await.expect_err("nothing to retry");
    assert_eq!(err.code, ErrorCode::ItemNotFailed);

    let err = skip_plan_item(db.pool(), plan_id, &failed).await.expect_err("not queued");
    assert_eq!(err.code, ErrorCode::ItemNotPending);
    assert_eq!(item_state_and_reason(&db, &failed).await.0, "failed");
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-5: Skip of a queued retry ──────────────────────────────

fn run_retry_queue(plan_id: &str) -> RetryQueue {
    active_runs().get(plan_id).unwrap().retry_queue.clone()
}

/// Fail an item the way a flush does: the row, its counters and its
/// `applying -> failed` event.
async fn fail_with_event(db: &Database, plan_id: &str, item_id: &str) {
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE plans SET items_failed = items_failed + 1, \
         items_pending = items_pending - 1 WHERE id = ?",
    )
    .bind(plan_id)
    .execute(db.pool())
    .await
    .unwrap();
    append_failure_event(db, plan_id, item_id).await;
}

async fn skip_events(db: &Database, item_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ? AND new_state = 'skipped'",
    )
    .bind(item_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

/// Review 2119-5 #1: a Skip held after it read the queued retry, while the
/// drain reaches the item. Skip reserves nothing, so the drain claims the
/// retry; the Skip is then refused, and no skip event lands on the row.
#[tokio::test]
async fn a_skip_that_loses_to_the_drain_claim_is_refused_and_writes_nothing() {
    let (db, bus) = setup().await;
    let plan_id = "p-r5-b1";
    applying_plan(&db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    let before = plan_counters(&db, plan_id).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-r5-b1", &id).await });
    hold.wait_held().await;

    // The drain: it takes the queued id and marks the attempt started.
    assert!(run_retry_queue(plan_id).take(&item));
    assert!(!run_skip_set(plan_id).take_or_start(&item), "no reservation holds the retry back");
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    hold.release();

    let err = skip.await.unwrap().expect_err("the drain claimed the retry first");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying");
    assert_eq!(skip_events(&db, &item).await, 0, "no skip event on the claimed row");
    let after = plan_counters(&db, plan_id).await;
    assert_eq!((after.2, after.3), (before.2, before.3), "skipped and pending unchanged");
    active_runs().remove(plan_id);
}

/// Review 2119-5 #1 and #3: Skip commits first, then the drain reaches the
/// item. The row and its latest event read `skipped`, one count moves from
/// failed to skipped, the untouched item keeps its pending count, and the
/// drain neither finds the id nor may start it.
#[tokio::test]
async fn skipping_a_queued_retry_moves_one_count_from_failed_to_skipped() {
    let (db, bus) = setup().await;
    let plan_id = "p-r5-b3";
    applying_plan(&db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    let untouched = format!("{plan_id}-item-1");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    assert_eq!(plan_counters(&db, plan_id).await, (0, 1, 0, 1));

    skip_plan_item(db.pool(), plan_id, &item).await.expect("Skip wins the unstarted retry");
    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 1, 1), "failed -> skipped, once");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "skipped");
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("skipped"));

    // The drain: the id is gone, and a drain that took it earlier finds the
    // row skipped at its start journal.
    assert!(!run_retry_queue(plan_id).take(&item), "the queued entry is dropped");
    assert!(!run_skip_set(plan_id).take_or_start(&item), "no reservation to flush");
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Skipped));
    callbacks.flush().await.unwrap();
    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 1, 1));
    assert_eq!(item_state_and_reason(&db, &untouched).await.0, "pending");
    assert_eq!(skip_events(&db, &item).await, 1);
    active_runs().remove(plan_id);
}

/// Review 2119-5 #2: a `failed` row whose latest event is a skip, or that has
/// no event, is no failure to retry.
#[tokio::test]
async fn retry_refuses_a_failed_row_whose_latest_event_is_no_failure() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r5-b2";
    applying_plan(&db, plan_id, 2).await;
    let skipped = format!("{plan_id}-item-0");
    let bare = format!("{plan_id}-item-1");
    fail_with_event(&db, plan_id, &skipped).await;
    apply_repo::append_event(
        db.pool(),
        &domain_core::ids::new_id(),
        &format!("run-{plan_id}"),
        plan_id,
        Some(&skipped),
        "applying",
        "skipped",
        "2026-12-12T00:00:01Z",
        None,
        None,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(&bare)
        .execute(db.pool())
        .await
        .unwrap();

    for item in [&skipped, &bare] {
        let err = retry_plan_item(db.pool(), plan_id, item).await.expect_err("no failure");
        assert_eq!(err.code, ErrorCode::PlanInvalidState, "{item}");
        assert!(!run_retry_queue(plan_id).take(item), "{item}: nothing queued");
        assert_ne!(latest_event_state(&db, plan_id, item).await.as_deref(), Some("retry_queued"));
    }
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-6: bind Skip, drain and close to the queued event ─────

/// Review 2119-6 #1: a Skip held after it read retry A. The drain claims A,
/// A fails, and Retry queues B. The Skip must be refused: the event it read is
/// gone. B stays queued and no count moves to skipped.
#[tokio::test]
async fn a_delayed_skip_of_retry_a_never_cancels_retry_b() {
    let (db, bus) = setup().await;
    let plan_id = "p-r6-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("retry A is queued");

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-r6-b1", &id).await });
    hold.wait_held().await;

    // The drain claims A, and A fails again.
    let drained = run_retry_queue(plan_id).drain_queued();
    assert_eq!(drained.len(), 1, "A is queued");
    let a_event = drained[0].1.clone().expect("A carries its queued event");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(
        callbacks.on_retry_start(&item, Some(&a_event)).await,
        Ok(fs_executor::ItemStart::Started)
    );
    callbacks
        .on_item_progress(ItemProgressEvent::terminal(
            item.clone(),
            "applying",
            "failed",
            Some(PlanItemFailure {
                code: FailureCode::PermissionDenied,
                message: "denied".into(),
                recoverable: true,
            }),
            None,
        ))
        .await;
    callbacks.flush().await.unwrap();
    // Retry queues B.
    retry_plan_item(db.pool(), plan_id, &item).await.expect("retry B is queued");
    let before = plan_counters(&db, plan_id).await;
    hold.release();

    let err = skip.await.unwrap().expect_err("the Skip read A, which the drain claimed");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "failed");
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("retry_queued"));
    assert_eq!(plan_counters(&db, plan_id).await, before, "no count moves to skipped");
    assert_eq!(skip_events(&db, &item).await, 0);
    assert!(run_retry_queue(plan_id).take(&item), "B stays queued");
    active_runs().remove(plan_id);
}

/// Review 2119-6 #2: Retry commits its event, Skip commits, then Retry
/// pushes the id late. The late entry must never run, and closing the run
/// must not write a `failed` event on the skipped row.
#[tokio::test]
async fn a_late_retry_push_after_skip_never_runs_or_writes() {
    let (db, bus) = setup().await;
    let plan_id = "p-r6-b2";
    applying_plan(&db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r6-b2", &id).await });
    hold.wait_held().await;
    skip_plan_item(db.pool(), plan_id, &item).await.expect("Skip wins the unstarted retry");
    hold.release();
    let _ = retry.await.unwrap();
    let skipped = plan_counters(&db, plan_id).await;
    assert_eq!(skipped, (0, 0, 1, 1));

    // The drain takes the late entry: its claim misses, so nothing runs.
    let queue = run_retry_queue(plan_id);
    let drained = queue.drain_queued();
    assert_eq!(drained.len(), 1, "the late push landed in memory");
    let (id, queued) = &drained[0];
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert_eq!(
        callbacks.on_retry_start(id, queued.as_deref()).await,
        Ok(fs_executor::ItemStart::Dropped),
        "a skipped row's retry is dropped, never started"
    );
    callbacks.flush().await.unwrap();

    // Close the run over the late entry too.
    queue.orphan_queued(drained);
    queue.close();
    let run_id = active_runs().get(plan_id).unwrap().run_id.clone();
    super::apply::restore_unexecuted_retries(db.pool(), plan_id, &run_id, &queue).await;

    assert_eq!(item_state_and_reason(&db, &item).await.0, "skipped");
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("skipped"));
    assert_eq!(plan_counters(&db, plan_id).await, skipped);
    active_runs().remove(plan_id);
}

/// Review 2119-6 #2, close path alone: the old id-only queue entry of a
/// skipped row is closed without any event.
#[tokio::test]
async fn closing_a_run_never_writes_failed_on_a_skipped_row() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r6-b2c";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    skip_plan_item(db.pool(), plan_id, &item).await.expect("Skip wins");
    let queue = RetryQueue::new();
    assert!(queue.push(&item));
    queue.close();
    super::apply::restore_unexecuted_retries(db.pool(), plan_id, &format!("run-{plan_id}"), &queue)
        .await;
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("skipped"));
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-7: a late push of retry A must not replace retry B ────

fn failure_progress(item: &str) -> ItemProgressEvent {
    ItemProgressEvent::terminal(
        item.to_owned(),
        "applying",
        "failed",
        Some(PlanItemFailure {
            code: FailureCode::PermissionDenied,
            message: "denied".into(),
            recoverable: true,
        }),
        None,
    )
}

/// Review 2119-7: Retry A is held after its commit, before its push. The queue
/// is rebuilt from the database, the drain claims A, A fails, and Retry B is
/// queued. A's late push must not replace B: the drain drops A and starts B.
#[tokio::test]
async fn a_late_push_of_retry_a_never_replaces_retry_b() {
    let (db, bus) = setup().await;
    let plan_id = "p-r7-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry_a = tokio::spawn(async move { retry_plan_item(&pool, "p-r7-b1", &id).await });
    hold.wait_held().await;
    hold.disarm();

    // Rebuild the queue from the database, as resume does.
    let queue = run_retry_queue(plan_id);
    for (id, queued) in apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap() {
        assert!(queue.push_queued(&id, &queued));
    }
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    let drained = queue.drain_queued();
    assert_eq!(drained.len(), 1, "A is rebuilt from the database");
    assert_eq!(
        callbacks.on_retry_start(&drained[0].0, drained[0].1.as_deref()).await,
        Ok(fs_executor::ItemStart::Started),
        "the drain claims A"
    );
    callbacks.on_item_progress(failure_progress(&item)).await;
    callbacks.flush().await.unwrap();
    retry_plan_item(db.pool(), plan_id, &item).await.expect("retry B is queued");

    hold.release();
    retry_a.await.unwrap().expect("retry A was accepted");

    let mut started = 0;
    for (id, queued) in queue.drain_queued() {
        if callbacks.on_retry_start(&id, queued.as_deref()).await
            == Ok(fs_executor::ItemStart::Started)
        {
            started += 1;
        }
    }
    assert_eq!(started, 1, "B starts once; A's late push dropped nothing");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying");
    assert!(queue.close_if_empty());
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-8: one close barrier per run ──────────────────────────

/// Review 2119-8 #1: Retry's push is refused (the run closed its queue), but
/// the record shows its event already claimed. Retry reports acceptance, not
/// `RunNotFound`.
#[tokio::test]
async fn a_refused_push_of_a_retry_already_claimed_is_accepted() {
    let (db, bus) = setup().await;
    let plan_id = "p-r8-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r8-b1", &id).await });
    hold.wait_held().await;

    // The run claims the committed event from the record and stops.
    let queued = apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap();
    assert_eq!(queued.len(), 1);
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(
        callbacks.on_retry_start(&queued[0].0, Some(&queued[0].1)).await,
        Ok(fs_executor::ItemStart::Started)
    );
    callbacks.flush().await.unwrap();
    run_retry_queue(plan_id).close();

    hold.release();
    let response = retry.await.unwrap().expect("the claimed retry was accepted");
    assert_eq!(response.new_state, "applying");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying");
    active_runs().remove(plan_id);
}

/// Review 2119-8 #2: a queued-retry read that fails is an error, never an
/// empty queue.
#[tokio::test]
async fn an_unreadable_queued_retry_record_is_an_error() {
    let (db, bus) = setup().await;
    let plan_id = "p-r8-b2";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(callbacks.queued_retries().await.unwrap().len(), 1);
    active_runs().remove(plan_id);
    db.pool().close().await;
    assert!(callbacks.queued_retries().await.is_err(), "a failed read is not empty");
}

/// Review 2119-8 #3: the run closes while Retry waits before its commit.
/// Retry then refuses before writing anything: the item keeps the failure
/// it had.
#[tokio::test]
async fn a_retry_after_the_close_refuses_before_committing() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r8-b3";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    let before = apply_repo::latest_item_event(db.pool(), plan_id, &item).await.unwrap();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryRead);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r8-b3", &id).await });
    hold.wait_held().await;

    let queue = run_retry_queue(plan_id);
    let close = queue.hold_close().await;
    assert!(queue.close_if_empty());
    drop(close);

    hold.release();
    let err = retry.await.unwrap().expect_err("a closed run refuses the Retry");
    assert_eq!(err.code, ErrorCode::RunNotFound);
    assert_eq!(
        apply_repo::latest_item_event(db.pool(), plan_id, &item).await.unwrap(),
        before,
        "nothing was committed"
    );
    assert_eq!(item_state_and_reason(&db, &item).await.0, "failed");
    active_runs().remove(plan_id);
}

/// Review 2119-8 #3: a Retry between its commit and its push holds the close
/// barrier, so the close waits and then finds the pushed entry.
#[tokio::test]
async fn the_close_waits_for_a_retry_between_commit_and_push() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r8-b3b";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r8-b3b", &id).await });
    hold.wait_held().await;

    let queue = run_retry_queue(plan_id);
    let close = {
        let queue = queue.clone();
        tokio::spawn(async move {
            let _barrier = queue.hold_close().await;
            queue.close_if_empty()
        })
    };
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert!(!close.is_finished(), "the close waits for the Retry");

    hold.release();
    retry.await.unwrap().expect("the Retry is accepted");
    assert!(!close.await.unwrap(), "the close finds the pushed entry");
    assert_eq!(queue.drain_queued().len(), 1);
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-9: the close barrier belongs to the plan ──────────────

/// Review 2119-9: two queue segments of one plan close through one barrier,
/// so a Retry holding the paused segment's barrier holds off the resumed
/// segment's close.
#[tokio::test]
async fn two_segments_of_a_plan_share_one_close_barrier() {
    let paused = plan_retry_queue("p-r9-shared");
    let open = paused.hold_open().await;
    let resumed = plan_retry_queue("p-r9-shared");
    let other = plan_retry_queue("p-r9-other");
    assert!(
        tokio::time::timeout(Duration::from_millis(50), resumed.hold_close()).await.is_err(),
        "the resumed segment's close waits for the paused segment's Retry"
    );
    drop(other.hold_close().await);
    drop(open);
    drop(resumed.hold_close().await);
}

/// Review 2119-9 probe: Retry holds the barrier before its database write.
/// Another item's start journal fails and the run pauses; resume starts the
/// next segment, whose final scan closes it. No close may pass the held
/// Retry: the resumed segment does not close until the Retry settles, and
/// the plan ends with no live `retry_queued`.
#[tokio::test]
async fn a_paused_segments_retry_cannot_commit_across_the_resumed_close() {
    let (db, bus) = setup().await;
    let plan_id = "p-r9-pause";
    let run_id = format!("run-{plan_id}");
    applying_plan(&db, plan_id, 2).await;
    // The run's queue closes through the plan's barrier, as `apply_plan` builds it.
    active_runs().get_mut(plan_id).unwrap().retry_queue = plan_retry_queue(plan_id);
    let failed = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &failed).await;
    let before = apply_repo::latest_item_event(db.pool(), plan_id, &failed).await.unwrap();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryOpen);
    let (pool, id) = (db.pool().clone(), failed.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r9-pause", &id).await });
    hold.wait_held().await;

    // Segment one: item 1's start journal fails, so the run pauses.
    let old_queue = run_retry_queue(plan_id);
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8Path::from_path(dir.path()).unwrap().to_path_buf();
    let items = vec![ExecutorItem {
        id: format!("{plan_id}-item-1"),
        plan_id: plan_id.to_owned(),
        action: ExecutorItemAction::Move,
        source_path: Some(root.join("src.fits")),
        destination_path: Some(root.join("dest.fits")),
        library_root: None,
        destination_root: None,
        cas_snapshot: CasSnapshot { approved_mtime: None, approved_size_bytes: None },
        is_protected: false,
        requires_destructive_confirm: false,
        destructive_confirmed: false,
        current_state: "pending".to_owned(),
    }];
    let pause = {
        let (pool, bus, run_id, queue) =
            (db.pool().clone(), bus.clone(), run_id.clone(), old_queue.clone());
        tokio::spawn(async move {
            let callbacks = PlanApplyCallbacks::new(pool, bus, plan_id.to_owned(), run_id, None);
            callbacks.faults.item_starts.store(1, std::sync::atomic::Ordering::SeqCst);
            execute_plan(items, &callbacks, &CancellationToken::new(), &SkipSet::new(), &queue)
                .await
        })
    };

    // Resume: once the pause settles its orphans, a new segment registers,
    // re-queues the record's queued retries and runs its final scan and close.
    let resumed = {
        let (pool, bus, run_id) = (db.pool().clone(), bus.clone(), run_id.clone());
        tokio::spawn(async move {
            let outcome = pause.await.unwrap();
            assert!(matches!(outcome, ApplyOutcome::Paused { .. }), "got {outcome:?}");
            super::apply::restore_unexecuted_retries(&pool, plan_id, &run_id, &old_queue).await;
            let queue = plan_retry_queue(plan_id);
            for (item, queued) in apply_repo::list_queued_retries(&pool, plan_id).await.unwrap() {
                let _ = queue.push_queued(&item, &queued);
            }
            active_runs().get_mut(plan_id).unwrap().retry_queue = queue.clone();
            let callbacks = PlanApplyCallbacks::new(pool, bus, plan_id.to_owned(), run_id, None);
            let outcome = execute_plan(
                Vec::new(),
                &callbacks,
                &CancellationToken::new(),
                &SkipSet::new(),
                &queue,
            )
            .await;
            // The run is terminal: its registry entry goes.
            active_runs().remove(plan_id);
            outcome
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!resumed.is_finished(), "no segment closes past the held Retry");

    hold.release();
    let outcome = tokio::time::timeout(Duration::from_secs(10), resumed)
        .await
        .expect("the resumed segment closes once the Retry settles")
        .unwrap();
    assert!(matches!(outcome, ApplyOutcome::Completed(_)), "got {outcome:?}");
    match retry.await.unwrap() {
        // Accepted into the paused segment, whose halt closed it unexecuted.
        Ok(response) => assert_eq!(response.new_state, "applying"),
        // Refused: then nothing was written.
        Err(_) => assert_eq!(
            apply_repo::latest_item_event(db.pool(), plan_id, &failed).await.unwrap(),
            before
        ),
    }
    assert!(
        apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap().is_empty(),
        "the plan ends with no live retry_queued"
    );
    assert_eq!(item_state_and_reason(&db, &failed).await.0, "failed");
}

/// A live run with one failed item whose Retry is queued only in the record,
/// then cancelled: what `finish_run` gets after the executor halts.
async fn live_cancel_with_a_queued_retry(db: &Database, plan_id: &str) -> String {
    applying_plan(db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    sqlx::query("UPDATE plans SET items_failed = 1 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();
    active_runs().remove(plan_id);
    item
}

/// Review 2119-10: a live Cancel cancels a retry the record still holds, so
/// the plan reads `cancelled` with no queued retry left.
#[tokio::test]
async fn a_live_cancel_cancels_the_queued_retry() {
    let (db, bus) = setup().await;
    let plan_id = "p-r10-live";
    let item = live_cancel_with_a_queued_retry(&db, plan_id).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Cancelled(TerminalCounts::default()),
        &RetryQueue::new(),
        "manual",
        None,
        unshared_claim(plan_id),
    )
    .await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled");
    assert!(
        apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap().is_empty(),
        "no queued retry is left"
    );
    assert_eq!(item_state_and_reason(&db, &item).await.0, "cancelled");
    assert_eq!(plan.items_failed, 0);
}

/// Review 2119-10 probe: a live Cancel whose queued-retry settlement fails
/// leaves the plan recoverable: it pauses, and the retry stays queued.
#[tokio::test]
async fn a_live_cancel_whose_settlement_fails_pauses() {
    let (db, bus) = setup().await;
    let plan_id = "p-r10-fail";
    let item = live_cancel_with_a_queued_retry(&db, plan_id).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    test_fail::fail(plan_id, test_fail::Point::CancelQueuedRetries, 1);

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Cancelled(TerminalCounts::default()),
        &RetryQueue::new(),
        "manual",
        None,
        unshared_claim(plan_id),
    )
    .await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "paused", "never cancelled over a queued retry");
    assert_eq!(apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap().len(), 1);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "failed");
}
