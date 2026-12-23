// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

async fn count_items_in(db: &Database, plan_id: &str, state: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM plan_items WHERE plan_id = ? AND item_state = ?")
        .bind(plan_id)
        .bind(state)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

/// B1: two overlapping Skips of an unstarted item. The second is refused, the
/// first succeeds, and its reservation still stops the executor: a Skip that
/// reports success never lets the item run.
#[tokio::test]
async fn two_overlapping_skips_leave_one_reservation_that_stops_the_item() {
    let (db, bus) = setup().await;
    let plan_id = "p-b1-two-skips";
    applying_plan(&db, plan_id, 2).await;
    let skip_set = run_skip_set(plan_id);
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    let first = format!("{plan_id}-item-0");
    let second = format!("{plan_id}-item-1");
    assert!(!skip_set.take_or_start(&first));
    assert_eq!(callbacks.on_item_start(&first).await, Ok(fs_executor::ItemStart::Started));

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), second.clone());
    let a = tokio::spawn(async move { skip_plan_item(&pool, "p-b1-two-skips", &id).await });
    hold.wait_held().await;

    // The second Skip is refused at its reservation, before the hold.
    let b =
        tokio::time::timeout(Duration::from_secs(5), skip_plan_item(db.pool(), plan_id, &second))
            .await
            .expect("the second Skip must be refused at once, not wait behind the first");
    assert_eq!(
        b.expect_err("the second Skip must not also succeed").code,
        ErrorCode::PlanInvalidState
    );
    hold.release();
    let a = a.await.unwrap().expect("the first Skip owns the reservation and commits");
    assert_eq!(a.new_state, "skipped");
    assert_eq!(item_state_and_reason(&db, &second).await.0, "skipped");
    assert!(skip_set.take_or_start(&second), "the executor still finds the reservation");
    active_runs().remove(plan_id);
}

/// B2: the executor consumed the reservation, but the Skip's own write
/// failed. Skip must not report success: nothing durable records the skip,
/// and a crash before the flush would leave the row eligible to run.
#[tokio::test]
async fn a_skip_whose_write_fails_is_not_success_even_if_the_executor_consumed_it() {
    let (db, _bus) = setup().await;
    let plan_id = "p-b2-failed-write";
    applying_plan(&db, plan_id, 1).await;
    let skip_set = run_skip_set(plan_id);
    let item = format!("{plan_id}-item-0");

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-b2-failed-write", &id).await });
    hold.wait_held().await;
    assert!(skip_set.take_or_start(&item), "the executor consumes the reservation");
    test_fail::fail(plan_id, test_fail::Point::SkipWrite, 1);
    hold.release();

    let result = skip.await.unwrap();
    assert!(result.is_err(), "no committed skip row, so no success: {result:?}");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "pending", "nothing was written");
    active_runs().remove(plan_id);
}

/// B3: a Skip reserved in one run and delayed across pause and resume must
/// not mark the item skipped after the resumed run claimed it.
#[tokio::test]
async fn a_skip_delayed_across_pause_and_resume_is_refused() {
    let (db, bus) = setup().await;
    let plan_id = "p-b3-stale-skip";
    applying_plan(&db, plan_id, 1).await;
    let old_set = run_skip_set(plan_id);
    let item = format!("{plan_id}-item-0");

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-b3-stale-skip", &id).await });
    hold.wait_held().await;

    // The old run stops (pause) and a resume starts a new one, which claims
    // the item and starts it.
    old_set.close();
    active_runs().remove(plan_id);
    register_fake_active_run(plan_id);
    let new_set = run_skip_set(plan_id);
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert!(!new_set.take_or_start(&item), "the new run has no skip for it");
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    hold.release();

    let err = skip.await.unwrap().expect_err("the old run's Skip is stale");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying", "the new claim stands");
    active_runs().remove(plan_id);
}

/// B4: two Retries both read `failed`. The first is queued and drained; the
/// second, which observed the same failure, must not queue another attempt.
#[tokio::test]
async fn a_second_retry_after_a_drain_is_refused_and_not_queued() {
    let (db, _bus) = setup().await;
    let plan_id = "p-b4-two-retries";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(&item)
        .execute(db.pool())
        .await
        .unwrap();
    append_failure_event(&db, plan_id, &item).await;
    let queue = active_runs().get(plan_id).unwrap().retry_queue.clone();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryRead);
    let (pool_a, id_a) = (db.pool().clone(), item.clone());
    let a = tokio::spawn(async move { retry_plan_item(&pool_a, "p-b4-two-retries", &id_a).await });
    hold.wait_held().await;
    let (pool_b, id_b) = (db.pool().clone(), item.clone());
    let b = tokio::spawn(async move { retry_plan_item(&pool_b, "p-b4-two-retries", &id_b).await });
    hold.wait_held().await;

    // Both read `failed`. The semaphore wakes them in order: A first.
    hold.release();
    a.await.unwrap().expect("the first Retry takes the item");
    assert_eq!(queue.drain_all(), vec![item.clone()], "one attempt queued, then drained");

    hold.release();
    let err = b.await.unwrap().expect_err("the second Retry observed a handled failure");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert!(queue.drain_all().is_empty(), "the losing Retry queued nothing");
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-3: one claim limit, one start path ────────────────────

/// Review 2119-3 #1 (B5): outcome writes are denied for the first 32 items,
/// then restored. No 33rd item may start while 32 outcomes are unsaved: the
/// start journal finds the limit full, the flush it tries cannot save them,
/// and the start is refused, before and after writes come back. At most 32
/// rows ever read `applying` (the reviewer saw 64).
#[tokio::test]
async fn a_failed_flush_never_lets_a_33rd_item_start() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b5-flush";
    applying_plan(&db, plan_id, 40).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    callbacks.faults.commits.store(u32::MAX, std::sync::atomic::Ordering::SeqCst);
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
        callbacks
            .on_item_progress(ItemProgressEvent::terminal(id, "applying", "succeeded", None, None))
            .await;
    }
    let item_33 = format!("{plan_id}-item-32");
    assert_eq!(
        callbacks.on_item_start(&item_33).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "the flush fails, so no slot frees while the 32 outcomes are unsaved"
    );
    // Writes come back. The failed flush left the run diverged, so the
    // timed flush that follows still frees no slot.
    callbacks.faults.commits.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        callbacks.on_item_start(&item_33).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "a failed flush never lets the next window start"
    );
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32, "never 64");
    assert_eq!(item_state_and_reason(&db, &item_33).await.0, "pending", "item 33 never ran");
    active_runs().remove(plan_id);
}

/// B5 (99820a6e, ported): a timed flush whose write fails keeps its batch and
/// writes it again. No new item is claimed until the batch commits, so 32
/// unsaved outcomes is the ceiling even across a failed write.
#[tokio::test]
async fn a_failed_timed_flush_blocks_the_next_claim_window() {
    let (db, bus) = setup().await;
    let plan_id = "p-b5-failed-flush";
    applying_plan(&db, plan_id, 64).await;
    // The run `applying_plan` opened: item events now commit with the state.
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
        callbacks
            .on_item_progress(ItemProgressEvent::terminal(id, "pending", "succeeded", None, None))
            .await;
    }
    let next = format!("{plan_id}-item-32");
    test_fail::fail(plan_id, test_fail::Point::BatchFlush, 1);
    assert_eq!(
        callbacks.on_item_start(&next).await,
        Ok(fs_executor::ItemStart::Started),
        "the first write fails, the kept batch is written again, then the item is claimed"
    );
    assert_eq!(callbacks.buffered_len(), 0, "the kept batch committed");
    assert_eq!(count_items_in(&db, plan_id, "succeeded").await, 32, "the batch is durable");
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 1, "only the new claim");
    active_runs().remove(plan_id);
}

/// B5 (99820a6e, ported): while the batch cannot be written, no new item is
/// claimed at all.
#[tokio::test]
async fn a_persistently_failing_flush_claims_no_second_window() {
    let (db, bus) = setup().await;
    let plan_id = "p-b5-no-second-window";
    applying_plan(&db, plan_id, 64).await;
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    callbacks.hold_auto_flush();
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
        callbacks
            .on_item_progress(ItemProgressEvent::terminal(id, "pending", "succeeded", None, None))
            .await;
    }
    test_fail::fail(plan_id, test_fail::Point::BatchFlush, 10);
    let next = format!("{plan_id}-item-32");
    assert_eq!(callbacks.on_item_start(&next).await, Ok(fs_executor::ItemStart::WindowFull));
    assert_eq!(
        callbacks.on_item_start(&next).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "a second try finds the batch still unwritten"
    );
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32, "no new claim");
    assert_eq!(item_state_and_reason(&db, &next).await.0, "pending");
    active_runs().remove(plan_id);
}

/// Review 2119-3 #2 (B5): a Retry queued while the executor holds all 32
/// slots does not raise the count. The row stays `failed` until the executor
/// claims the retry, and that claim waits for a slot like any item.
#[tokio::test]
async fn queuing_a_retry_with_a_full_limit_claims_no_slot() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b5-retry";
    applying_plan(&db, plan_id, 40).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    // Item 39 failed earlier in the run.
    let failed = format!("{plan_id}-item-39");
    callbacks.hold_auto_flush();
    assert_eq!(callbacks.on_item_start(&failed).await, Ok(fs_executor::ItemStart::Started));
    callbacks
        .on_item_progress(ItemProgressEvent::terminal(
            failed.clone(),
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
    // The executor parks inside a full limit: 32 unsaved outcomes.
    callbacks.faults.commits.store(u32::MAX, std::sync::atomic::Ordering::SeqCst);
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
    }

    retry_plan_item(db.pool(), plan_id, &failed).await.expect("the Retry is accepted");
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32, "queuing claimed no slot");
    assert_eq!(item_state_and_reason(&db, &failed).await.0, "failed");
    assert_eq!(
        callbacks.on_item_start(&failed).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "the retry's own claim waits for a slot"
    );
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32);
    active_runs().remove(plan_id);
}

/// Review 2119-3 #3 (B4): A and B both read one failure. A queues, its
/// attempt runs and fails again; B, still holding the first failure, must
/// lose. A fresh Retry of the new failure wins.
#[tokio::test]
async fn a_delayed_retry_of_an_old_failure_loses_to_the_new_failure() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b4";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    let fail_once = || {
        ItemProgressEvent::terminal(
            item.clone(),
            "applying",
            "failed",
            Some(PlanItemFailure {
                code: FailureCode::PermissionDenied,
                message: "denied".into(),
                recoverable: true,
            }),
            None,
        )
    };
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(fail_once()).await;
    callbacks.flush().await.unwrap();
    let queue = active_runs().get(plan_id).unwrap().retry_queue.clone();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryRead);
    let (pool_a, id_a) = (db.pool().clone(), item.clone());
    let a = tokio::spawn(async move { retry_plan_item(&pool_a, "p-r3-b4", &id_a).await });
    hold.wait_held().await;
    let (pool_b, id_b) = (db.pool().clone(), item.clone());
    let b = tokio::spawn(async move { retry_plan_item(&pool_b, "p-r3-b4", &id_b).await });
    hold.wait_held().await;

    hold.release();
    a.await.unwrap().expect("A queues the attempt");
    assert_eq!(queue.drain_all(), vec![item.clone()]);
    // The executor runs A's attempt; it fails again.
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(fail_once()).await;
    callbacks.flush().await.unwrap();

    hold.release();
    let err = b.await.unwrap().expect_err("B observed the old failure");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert!(queue.drain_all().is_empty(), "B queued nothing");
    drop(hold);
    retry_plan_item(db.pool(), plan_id, &item).await.expect("a Retry of the new failure wins");
    assert_eq!(queue.drain_all(), vec![item.clone()]);
    active_runs().remove(plan_id);
}

/// Review 2119-3 #4 (B6): a durably skipped item is never held for review.
/// With one start path there are no unreleased claims to audit: a crash
/// interrupts only the item that started, and the skipped item stays skipped.
#[tokio::test]
async fn a_skipped_item_is_not_held_for_review_after_a_crash() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b6";
    applying_plan(&db, plan_id, 3).await;
    let skip_set = run_skip_set(plan_id);
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    let (started, skipped) = (format!("{plan_id}-item-0"), format!("{plan_id}-item-1"));
    assert!(!skip_set.take_or_start(&started));
    assert_eq!(callbacks.on_item_start(&started).await, Ok(fs_executor::ItemStart::Started));
    skip_plan_item(db.pool(), plan_id, &skipped).await.expect("the Skip commits");
    assert_eq!(callbacks.on_item_start(&skipped).await, Ok(fs_executor::ItemStart::Skipped));
    active_runs().remove(plan_id);

    // Crash: boot recovery takes the plan.
    assert!(apply_repo::recover_crashed_plan(db.pool(), plan_id, "2026-12-11T00:00:00Z")
        .await
        .unwrap());
    assert_eq!(item_state_and_reason(&db, &skipped).await.0, "skipped");
    assert_ne!(item_state_and_reason(&db, &started).await.0, "applying");
    let held: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ? AND item_id = ? \
         AND failure_code = ?",
    )
    .bind(plan_id)
    .bind(&skipped)
    .bind(apply_repo::INTERRUPTED_CODE)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(held, 0, "the skipped item is not marked for review");
    let needs_review: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log_entry WHERE reason_code = 'needs_review'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(needs_review, 0, "no review record counts the skip as released work");
}

/// B6 (4db9ac49, ported): items 1..=31 already failed in an earlier pass;
/// item 0 pauses the run (stale source). Only item 0 was claimed, so no row
/// stays `applying`, 32 read `failed` and 8 `pending`. Resume runs exactly
/// those 8, each once, and the 32 stay failed.
#[tokio::test]
async fn an_executor_pause_over_unreleased_claims_is_a_recovery_pause() {
    let (db, bus) = setup().await;
    let plan_id = "p-b6-executor";
    let run_id = "run-b6-executor";
    insert_approved_plan_with_items(&db, plan_id, 40).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 40, 40)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8Path::from_path(dir.path()).unwrap().to_path_buf();
    let src = root.join("file.fits");
    std::fs::write(&src, b"data").unwrap();
    // Only rows still `pending` become executor items, as `apply_plan` builds them.
    let items: Vec<ExecutorItem> = std::iter::once(0)
        .chain(32..40)
        .map(|i| ExecutorItem {
            id: format!("{plan_id}-item-{i}"),
            plan_id: plan_id.to_owned(),
            action: ExecutorItemAction::Move,
            source_path: Some(src.clone()),
            destination_path: Some(root.join(format!("dest-{i}.fits"))),
            library_root: None,
            destination_root: None,
            // No approved snapshot: the source reads stale and pauses the run.
            cas_snapshot: CasSnapshot { approved_mtime: None, approved_size_bytes: None },
            is_protected: false,
            requires_destructive_confirm: false,
            destructive_confirmed: false,
            current_state: "pending".to_owned(),
        })
        .collect();
    sqlx::query(
        "UPDATE plan_items SET item_state = 'failed', failure_reason = 'earlier' \
         WHERE plan_id = ? AND item_index BETWEEN 2 AND 32",
    )
    .bind(plan_id)
    .execute(db.pool())
    .await
    .unwrap();
    spawn_executor_run(apply::SpawnExecutorParams {
        pool: db.pool().clone(),
        bus: bus.clone(),
        plan_id: plan_id.to_owned(),
        run_id: run_id.to_owned(),
        executor_items: items,
        plan_origin: "cleanup".to_owned(),
        plan_project_id: None,
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue: RetryQueue::new(),
        run_guard: unshared_claim(plan_id),
        op_emitter: None,
    });

    for _ in 0..400 {
        let state = repo::get_plan(db.pool(), plan_id, false).await.unwrap().state;
        if state != "applying" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let (state, reason): (String, Option<String>) = sqlx::query_as(
        "SELECT p.state, r.pause_reason FROM plans p JOIN plan_apply_runs r ON r.plan_id = p.id \
         WHERE p.id = ?",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!((state.as_str(), reason.as_deref()), ("paused", Some("item.stale")));
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 0, "no claim is left applying");
    assert_eq!(count_items_in(&db, plan_id, "failed").await, 32, "31 earlier and the stale item");
    assert_eq!(count_items_in(&db, plan_id, "pending").await, 8, "the rest is left for resume");

    // Resume must run exactly those eight. Point their rows at real sources
    // under the temp dir (the executor items above carried absolute paths;
    // resume rebuilds them from the rows), then stamp their snapshots.
    let pending_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM plan_items WHERE plan_id = ? AND item_state = 'pending' ORDER BY item_index",
    )
    .bind(plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(pending_ids.len(), 8);
    for (n, id) in pending_ids.iter().enumerate() {
        let from = root.join(format!("resume-src-{n}.fits"));
        std::fs::write(&from, b"data").unwrap();
        sqlx::query(
            "UPDATE plan_items SET from_relative_path = ?, to_relative_path = ? WHERE id = ?",
        )
        .bind(from.as_str())
        .bind(root.join(format!("resume-dest-{n}.fits")).as_str())
        .bind(id)
        .execute(db.pool())
        .await
        .unwrap();
    }
    stamp_snapshots(&db, plan_id).await;
    let run = apply_repo::get_active_run(db.pool(), plan_id).await.unwrap().unwrap();
    resume_plan(db.pool(), &bus, plan_id, &run.id).await.expect("resume");
    for _ in 0..400 {
        let state = repo::get_plan(db.pool(), plan_id, false).await.unwrap().state;
        if state != "applying" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(count_items_in(&db, plan_id, "pending").await, 0, "resume ran the pending rows");
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 0);
    assert_eq!(count_items_in(&db, plan_id, "succeeded").await, 8, "all eight succeeded");
    assert_eq!(count_items_in(&db, plan_id, "failed").await, 32, "the failed rows stay failed");
    for (n, id) in pending_ids.iter().enumerate() {
        let (state, reason) = item_state_and_reason(&db, id).await;
        assert_eq!((state.as_str(), reason), ("succeeded", None), "{id}");
        assert!(root.join(format!("resume-dest-{n}.fits")).exists(), "{id} moved");
        assert!(!root.join(format!("resume-src-{n}.fits")).exists(), "{id} source gone");
        let events = item_events(&db, id).await;
        assert_eq!(events.len(), 1, "{id}: one terminal event, {events:?}");
        assert_eq!(events[0].1, "succeeded");
    }
}

// ── G-RUNSTATE-TRUTH: a reported lifecycle state is a written one ────────────

/// `pause_run`'s last argument is `items_pending`. It received the settled sum
/// (succeeded + failed + skipped + cancelled), so a pause recorded the count of
/// items that had finished as the count still to run.
#[tokio::test]
async fn a_pause_records_the_items_still_to_run_not_the_settled_ones() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-pause-count", 3).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-pause-count",
        "run-pause-count",
        "test-token",
        3,
        3,
    )
    .await
    .unwrap();
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-pause-count",
            &[apply_repo::BatchItemState {
                item_id: "p-pause-count-item-0",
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
    }

    terminal::handle_paused(
        db.pool(),
        &bus,
        "p-pause-count",
        "run-pause-count",
        "item.stale",
        None,
        unshared_claim("p-pause-count"),
    )
    .await;

    let pending: i64 = sqlx::query_scalar("SELECT items_pending FROM plan_apply_runs WHERE id = ?")
        .bind("run-pause-count")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 2, "1 of 3 items settled, so 2 remain pending");

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-pause-count")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "paused");
}

/// A pause whose write fails leaves the plan `applying` for boot recovery, so
/// the long-op stream carries the failure rather than a pause the row denies.
#[tokio::test]
async fn a_pause_that_cannot_be_written_is_not_reported_as_paused() {
    use std::sync::Mutex;

    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-pause-fail", 1).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-pause-fail",
        "run-pause-fail",
        "test-token",
        1,
        1,
    )
    .await
    .unwrap();
    sqlx::query("DROP TABLE plan_apply_runs").execute(db.pool()).await.unwrap();

    let captured: Arc<Mutex<Vec<OperationEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_store = captured.clone();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        sink_store.lock().unwrap().push(event);
    });
    let emitter = OpEventEmitter::new(OperationId("run-pause-fail".to_owned()), sink);

    terminal::handle_paused(
        db.pool(),
        &bus,
        "p-pause-fail",
        "run-pause-fail",
        "disk.full",
        Some(&emitter),
        unshared_claim("p-pause-fail"),
    )
    .await;

    let events = captured.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "exactly one long-op event for a failed pause");
    assert_eq!(events[0].event_type, OperationEventType::Failed);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-pause-fail")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "applying", "the plan is left for the boot sweep to classify");
}

/// Cancelling a paused plan whose item write fails is refused. The plan stays
/// `paused` with its items `pending` instead of reporting a cancellation the
/// items contradict.
#[tokio::test]
async fn a_paused_cancel_whose_item_write_fails_is_refused() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-cancel-refuse", 2).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-cancel-refuse",
        "run-cancel-refuse",
        "test-token",
        2,
        2,
    )
    .await
    .unwrap();
    apply_repo::pause_run_with_counts(
        db.pool(),
        "p-cancel-refuse",
        "run-cancel-refuse",
        "disk.full",
        0,
        0,
        0,
        0,
        2,
    )
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER block_item_cancel BEFORE UPDATE OF item_state ON plan_items \
         WHEN NEW.item_state = 'cancelled' BEGIN SELECT RAISE(ABORT, 'write refused'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = cancel_plan(db.pool(), &bus, "p-cancel-refuse").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InternalDatabase);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-cancel-refuse")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "paused", "a refused cancel leaves the plan cancellable again");

    let pending = apply_repo::list_pending_items(db.pool(), "p-cancel-refuse").await.unwrap();
    assert_eq!(pending.len(), 2, "both items are still pending");
}

/// The user's skip is committed before the item stops being eligible to run, so
/// a pause or crash cannot put a deliberately skipped item back on the forward
/// pass (`resume_plan` re-reads `pending`/`failed` rows only).
#[tokio::test]
async fn a_skip_is_persisted_before_the_item_is_bypassed() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-skip-persist", 2).await;
    plans_repo::update_plan_state(db.pool(), "p-skip-persist", "applying").await.unwrap();
    register_fake_active_run("p-skip-persist");

    let resp = skip_plan_item(db.pool(), "p-skip-persist", "p-skip-persist-item-0").await.unwrap();
    assert_eq!(resp.new_state, "skipped");

    let state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind("p-skip-persist-item-0")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "skipped", "the reported state is the stored state");

    let pending = apply_repo::list_pending_items(db.pool(), "p-skip-persist").await.unwrap();
    assert_eq!(pending, vec!["p-skip-persist-item-1".to_owned()]);

    active_runs().remove("p-skip-persist");
}

/// A skip whose write fails is refused with the item left `pending`, rather
/// than answered `skipped` from an in-memory set the next resume discards.
#[tokio::test]
async fn a_skip_that_cannot_be_written_is_refused() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-skip-refuse", 1).await;
    plans_repo::update_plan_state(db.pool(), "p-skip-refuse", "applying").await.unwrap();
    register_fake_active_run("p-skip-refuse");
    sqlx::query(
        "CREATE TRIGGER block_item_skip BEFORE UPDATE OF item_state ON plan_items \
         WHEN NEW.item_state = 'skipped' BEGIN SELECT RAISE(ABORT, 'write refused'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = skip_plan_item(db.pool(), "p-skip-refuse", "p-skip-refuse-item-0").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InternalDatabase);

    let state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind("p-skip-refuse-item-0")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "pending", "a refused skip leaves the item eligible to run");

    active_runs().remove("p-skip-refuse");
}

/// A cancelled run whose terminal write fails is not announced as cancelled:
/// finding .5.17 on the live-executor branch, where `handle_cancelled` performs
/// the write (review FIX 1).
#[tokio::test]
async fn a_cancelled_run_whose_terminal_write_fails_is_not_reported_as_cancelled() {
    use std::sync::Mutex;

    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-cancel-write", 1).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-cancel-write",
        "run-cancel-write",
        "test-token",
        1,
        1,
    )
    .await
    .unwrap();
    sqlx::query("DROP TABLE plan_apply_runs").execute(db.pool()).await.unwrap();

    let captured: Arc<Mutex<Vec<OperationEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_store = captured.clone();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        sink_store.lock().unwrap().push(event);
    });
    let emitter = OpEventEmitter::new(OperationId("run-cancel-write".to_owned()), sink);

    terminal::handle_cancelled(
        db.pool(),
        &bus,
        "p-cancel-write",
        "run-cancel-write",
        Some(&emitter),
        unshared_claim("p-cancel-write"),
    )
    .await;

    let events = captured.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "exactly one long-op event for a failed terminal write");
    assert_eq!(events[0].event_type, OperationEventType::Failed);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-cancel-write")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "applying", "the plan is left for the boot sweep to classify");
}

/// The same gate on the completed path: a terminal state the plan row denies is
/// reported as a failure, not as the terminal the run computed.
#[tokio::test]
async fn a_completed_run_whose_terminal_write_fails_is_not_reported_as_terminal() {
    use std::sync::Mutex;

    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-complete-write", 1).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-complete-write",
        "run-complete-write",
        "test-token",
        1,
        1,
    )
    .await
    .unwrap();
    // The item is flushed succeeded so the computed terminal is `applied`. An
    // all-zero counter set computes `failed`, which the emitter reports as a
    // Failed event of its own accord.
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-complete-write",
            &[apply_repo::BatchItemState {
                item_id: "p-complete-write-item-0",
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
    }
    sqlx::query("DROP TABLE plan_apply_runs").execute(db.pool()).await.unwrap();

    let captured: Arc<Mutex<Vec<OperationEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_store = captured.clone();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        sink_store.lock().unwrap().push(event);
    });
    let emitter = OpEventEmitter::new(OperationId("run-complete-write".to_owned()), sink);

    terminal::handle_completed(
        db.pool(),
        &bus,
        "p-complete-write",
        "run-complete-write",
        "cleanup",
        None,
        Some(&emitter),
        TerminalCounts { succeeded: 1, ..TerminalCounts::default() },
        unshared_claim("p-complete-write"),
    )
    .await;

    let events = captured.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "exactly one long-op event for a failed terminal write");
    assert_eq!(events[0].event_type, OperationEventType::Failed);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-complete-write")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "applying");
}
