// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// FR-017: the claimed path set resolves item paths against the root map
/// the same way the executor does, and claims absolute archive paths
/// verbatim.
#[test]
fn compute_plan_path_set_resolves_roots_and_archive() {
    let row = plans_repo::PlanItemRow {
        id: "item-ps".to_owned(),
        plan_id: "plan-ps".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "archive".to_owned(),
        from_root_id: Some("root-001".to_owned()),
        from_relative_path: "raw/./file.fits".to_owned(),
        to_root_id: None,
        to_relative_path: "sorted/file.fits".to_owned(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: Some("/vault/archive/file.fits".to_owned()),
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    };

    let mut root_map = HashMap::new();
    root_map.insert("root-001".to_owned(), Utf8PathBuf::from("/mnt/library"));

    let set = compute_plan_path_set(std::slice::from_ref(&row), &root_map);
    assert_eq!(set.len(), 3);

    // Source: rooted + lexically normalized. Destination: falls back to
    // the source root (over-claiming, the safe direction). Archive:
    // absolute, claimed verbatim.
    let source: PlanPathSet =
        [Utf8PathBuf::from("/mnt/library/raw/file.fits")].into_iter().collect();
    let dest: PlanPathSet =
        [Utf8PathBuf::from("/mnt/library/sorted/file.fits")].into_iter().collect();
    let archive: PlanPathSet = [Utf8PathBuf::from("/vault/archive")].into_iter().collect();
    assert!(set.overlaps(&source), "source path must be claimed under its root");
    assert!(set.overlaps(&dest), "destination must fall back to the source root");
    assert!(set.overlaps(&archive), "absolute archive path must be claimed verbatim");

    let disjoint: PlanPathSet = [Utf8PathBuf::from("/elsewhere")].into_iter().collect();
    assert!(!set.overlaps(&disjoint));
}

/// Group-commit correctness: applying N items via the buffered
/// `PlanApplyCallbacks` produces exactly N `plan_apply_events` rows + 1
/// plan-level started row, and the `plans` counter ends at `items_applied = N`.
///
/// This also functions as a commit-reduction acceptance check: the design
/// replaces ~5N individual autocommit writes with ceil(N/100) flush txs +
/// plan-level bookends. For N=200 the former path issues ~1000 commits; the
/// buffered path issues at most ceil(200/100)+2 = 4 commits.
///
/// Commit count is not directly measurable in a unit test (SQLite
/// statement-count APIs are not exposed by sqlx), but row-count + counter
/// correctness proves the flush logic is correct without relying on timing.
#[tokio::test]
async fn group_commit_produces_correct_row_count_and_counters() {
    const N: usize = 200;

    let (db, bus) = setup().await;
    let plan_id = "gc-correctness";
    let run_id = "gc-run-1";
    insert_approved_plan_with_items(&db, plan_id, N).await;
    let n = i64::try_from(N).unwrap();
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", n, n)
        .await
        .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );

    // Emit N succeeded events — mix in a few failures to test delta accounting.
    let mut expected_applied = 0i64;
    let mut expected_failed = 0i64;
    for i in 0..N {
        let item_id = format!("{plan_id}-item-{i}");
        // Fail every 10th item so we exercise both counter paths.
        let (new_state, failure) = if i % 10 == 9 {
            expected_failed += 1;
            ("failed", Some(PlanItemFailure::with_code(FailureCode::SourceMissing, "test")))
        } else {
            expected_applied += 1;
            ("succeeded", None)
        };

        callbacks
            .on_item_progress(ItemProgressEvent {
                item_id,
                prior_state: "pending".to_owned(),
                new_state: new_state.to_owned(),
                at: domain_core::ids::Timestamp::now_iso(),
                failure,
                rollback_attempted: false,
                rollback_outcome: RollbackOutcome::NotApplicable,
                rollback_message: None,
                audit_reason: None,
            })
            .await;
    }

    // Final mandatory flush (mirrors what spawn_executor_run does before
    // complete_run).
    callbacks.flush().await.expect("the flush commits");

    // Verify plan_apply_events has exactly N item rows.
    let event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ? AND item_id IS NOT NULL",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(event_count, n, "must have one plan_apply_events row per item");

    // Verify plans counters.
    let plan =
        persistence_plans::repositories::plans::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.items_applied, expected_applied, "items_applied counter");
    assert_eq!(plan.items_failed, expected_failed, "items_failed counter");

    // Verify audit_log_entry has N rows for this plan's items (one per item,
    // written in the flush batch; entity_type = 'filesystem_plan').
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log_entry WHERE entity_type = 'filesystem_plan'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(
        audit_count >= expected_applied + expected_failed,
        "must have at least one audit row per item; got {audit_count}, want >= {}",
        expected_applied + expected_failed
    );
}

/// Flush-on-timeout: items accumulated for longer than 250 ms trigger a flush
/// at the next item boundary even when the 100-item count threshold is not met.
#[tokio::test]
async fn group_commit_flush_on_timeout() {
    let (db, bus) = setup().await;
    let plan_id = "gc-timeout";
    let run_id = "gc-timeout-run";
    insert_approved_plan_with_items(&db, plan_id, 5).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 5, 5)
        .await
        .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );

    // Emit one item — well below the 100-item threshold.
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-0"),
            prior_state: "pending".to_owned(),
            new_state: "succeeded".to_owned(),
            at: domain_core::ids::Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;

    // Before the 250 ms window expires the row must not be in the DB yet.
    let count_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ?")
            .bind(plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(count_before, 0, "row must be buffered, not yet flushed");

    // Advance past the 250 ms window.
    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

    // A second item triggers the boundary check — the 250 ms elapsed flag
    // causes the buffer to flush (the second item is then also flushed).
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-1"),
            prior_state: "pending".to_owned(),
            new_state: "succeeded".to_owned(),
            at: domain_core::ids::Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;

    let count_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ?")
            .bind(plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(count_after, 2, "both items must be flushed after the 250 ms window expires");
}

/// Crash-window recovery: items from a lost flush window (simulated by
/// executing the fs op but not flushing) re-execute on resume and land as
/// `source.missing` terminal failures (CAS gate refuses them), never
/// double-applying the mutation.
///
/// This validates the crash-safety claim in the batching design: fs ops for
/// items in the lost window already ran; re-execution hits the
/// `check_cas`/destination-exists gates and produces a reviewable failure
/// rather than a silent duplicate mutation.
#[tokio::test]
async fn crash_window_recovery_produces_source_missing_not_double_apply() {
    use std::fs;
    use tempfile::TempDir;

    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("light.fits");
    let dst = tmp.path().join("archive").join("light.fits");
    fs::write(&src, "fits-data").unwrap();

    let (db, bus) = setup().await;
    // Register a root so item_row_to_executor_item resolves the path.
    let root_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, kind, path, scan_depth, created_at, created_via, organization_state) \
         VALUES (?, 'light_frames', ?, 'recursive', '2026-01-01T00:00:00Z', 'first_run', 'organized')",
    )
    .bind(&root_id)
    .bind(tmp.path().to_str().unwrap())
    .execute(db.pool())
    .await
    .unwrap();

    // Insert a plan item that moves src → archive/light.fits.
    let plan_id = "crash-recovery";
    let run_id = "crash-recovery-run";
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: plan_id,
            title: "Crash recovery test",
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
    repo::insert_plan_item(
        db.pool(),
        &repo::InsertPlanItem {
            id: &format!("{plan_id}-item-0"),
            plan_id,
            item_index: 1,
            name: "light.fits",
            action: "move",
            from_root_id: Some(&root_id),
            from_relative_path: "light.fits",
            to_root_id: Some(&root_id),
            to_relative_path: "archive/light.fits",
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
    repo::update_plan_state(db.pool(), plan_id, "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), plan_id, "2026-06-01T00:00:00Z", "test-token").await.unwrap();
    stamp_snapshots(&db, plan_id).await;

    // Simulate the crash-window scenario: the fs op ran (rename succeeded)
    // but the flush tx never committed — move the file manually to represent
    // a mutation that happened in a lost flush window.
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::rename(&src, &dst).unwrap();
    assert!(!src.exists(), "source must be gone after simulated move");
    assert!(dst.exists(), "destination must exist after simulated move");

    // Apply the plan — the executor runs the move on a missing source. The
    // check_cas gate returns SourceMissing → terminal failed, no double-apply.
    let resp = apply_plan(db.pool(), &bus, plan_id, "test-token", None).await.unwrap();
    let _ = run_id; // not used after removing the manual CAS
    assert_eq!(resp.new_state, "applying");

    // Wait for the background executor to complete.
    for _ in 0..50 {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
            .bind(plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
        if state != "applying" {
            break;
        }
    }

    // The plan must be terminal (failed or partially_applied, not applying).
    let final_state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind(plan_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(
        matches!(final_state.as_str(), "failed" | "partially_applied"),
        "plan must be terminal after re-apply of already-moved item; got {final_state}"
    );

    // The item must be in a failed state (not succeeded — it didn't move again).
    let item_state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind(format!("{plan_id}-item-0"))
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        item_state, "failed",
        "re-applied item must be failed (source.missing), not succeeded"
    );

    // The destination must not have been touched a second time.
    assert!(dst.exists(), "destination file must still exist — no double-apply");
}

// ── GF-5: cancel_plan on paused plan transitions DB directly ─────────────────

/// GF-5 regression: cancel_plan on a plan in state "paused" with NO live
/// ActiveRun must transition the DB to "cancelled" directly, not silently
/// no-op. The old code only signalled the cancel token (which has no receiver
/// when the executor's ActiveRunGuard has already dropped).
#[tokio::test]
async fn gf5_cancel_paused_plan_transitions_db_directly() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf5-cancel-paused";
    insert_approved_plan_with_items(&db, plan_id, 3).await;

    // Simulate a plan that reached "paused": CAS to applying (creates run
    // row), then pause_run (sets terminal_state=paused on that run).
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-gf5", "test-token", 3, 3)
        .await
        .unwrap();
    apply_repo::pause_run_with_counts(db.pool(), plan_id, "run-gf5", "item.stale", 0, 0, 0, 0, 3)
        .await
        .unwrap();

    // Crucially, do NOT register an ActiveRun in the process-global registry.
    // This mirrors the real state: executor's ActiveRunGuard dropped on pause.

    let response = cancel_plan(db.pool(), &bus, plan_id).await.unwrap();
    assert_eq!(response.plan_id, plan_id);
    assert_eq!(response.items_cancelled, 3);

    // The plan must now be in state "cancelled" in the DB.
    let row = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(row.state, "cancelled", "paused plan must transition to cancelled in DB");
}

/// astro-plan-1fhmq: cancelling a paused plan records its plan-level
/// `paused -> cancelled` transition once, on the paused run, as every other
/// plan transition is recorded.
#[tokio::test]
async fn cancelling_a_paused_plan_appends_one_paused_to_cancelled_row() {
    let (db, bus) = setup().await;
    let plan_id = "p-cancel-audit";
    insert_approved_plan_with_items(&db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        plan_id,
        "run-cancel-audit",
        "test-token",
        2,
        2,
    )
    .await
    .unwrap();
    apply_repo::pause_run_with_counts(
        db.pool(),
        plan_id,
        "run-cancel-audit",
        "disk.full",
        0,
        0,
        0,
        0,
        2,
    )
    .await
    .unwrap();

    cancel_plan(db.pool(), &bus, plan_id).await.unwrap();

    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT run_id FROM plan_apply_events \
         WHERE plan_id = ? AND item_id IS NULL AND prior_state = 'paused' AND new_state = 'cancelled'",
    )
    .bind(plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(rows, vec![("run-cancel-audit".to_owned(),)]);
}

// ── GF-29: skip_plan_item rejects when no active run ─────────────────────────

/// GF-29 regression: skip_plan_item on a plan that is "applying" in DB but
/// has NO live ActiveRun registered must return run.not_found, not fabricate
/// a success response with new_state=skipped.
#[tokio::test]
async fn gf29_skip_plan_item_rejects_when_no_active_run() {
    let (db, _bus) = setup().await;
    let plan_id = "p-gf29-skip-no-run";
    insert_approved_plan_with_items(&db, plan_id, 1).await;

    // Set plan to "applying" in DB without registering an ActiveRun.
    sqlx::query("UPDATE plans SET state = 'applying' WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    let err = skip_plan_item(db.pool(), plan_id, &format!("{plan_id}-item-0")).await.unwrap_err();
    assert_eq!(
        err.code,
        ErrorCode::RunNotFound,
        "skip with no ActiveRun must return run.not_found, not fabricate success"
    );
}

// ── GFD-2 regression: orphaned-applying sweep on Completed path ───────────────

/// GFD-2 regression (PR #1527 symmetric): handle_completed must sweep items
/// stuck in `applying` — items whose retry DB flip landed but whose
/// re-execution never started before run completion. Without the sweep, those
/// items are permanently stuck in `applying` with no terminal audit record.
///
/// Mirrors the Cancelled-path sweep; both now call
/// `cancel_orphaned_applying_items` before `cumulative_counts` so swept items
/// are included in the terminal counters.
#[tokio::test]
async fn gfd2_completed_path_sweeps_orphaned_applying_items() {
    let (db, bus) = setup().await;
    let plan_id = "p-gfd2-completed";
    let run_id = "run-gfd2-completed";

    insert_approved_plan_with_items(&db, plan_id, 2).await;

    // Drive plan to applying + create a run (the token matches insert_approved helper).
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 2, 2)
        .await
        .unwrap();

    // item-0 succeeded, item-1 stuck in `applying` (the GFD-2 race window:
    // retry flip landed but executor never picked it up before completion).
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE id = ?")
        .bind(format!("{plan_id}-item-0"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = ?")
        .bind(format!("{plan_id}-item-1"))
        .execute(db.pool())
        .await
        .unwrap();

    // Call handle_completed — it should sweep item-1 and emit a durable audit row.
    super::terminal::handle_completed(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "cleanup",
        None,
        None,
        TerminalCounts { succeeded: 1, failed: 0, skipped: 0, cancelled: 0 },
        unshared_claim(plan_id),
    )
    .await;

    // item-1 must now be `cancelled` (swept by GFD-2 path).
    let item_state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind(format!("{plan_id}-item-1"))
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        item_state, "cancelled",
        "orphaned applying item must be swept to cancelled on Completed path"
    );

    // A durable audit row for the sweep must exist.
    let entries = list_audit_entries(
        db.pool(),
        &AuditLogFilter { entity_type: Some("filesystem_plan".to_owned()), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(
        entries.iter().any(|e| e.trigger == "plan_item.cancelled"),
        "GFD-2 sweep on Completed path must emit a durable audit row for the swept item"
    );
}

// ── x21gg hazard 1: boot recovery owns the plan it recovers ─────────────────

/// A crashed plan with one `applying` item (index 1) and one `pending` move
/// (index 2) whose source exists under `dir`.
async fn seed_crashed_plan(
    db: &Database,
    plan_id: &str,
    dir: &std::path::Path,
) -> (String, String) {
    seed_crashed_plan_with(db, plan_id, dir, 2).await
}

/// [`seed_crashed_plan`] with `items` moves; every item after the first is
/// `pending`.
async fn seed_crashed_plan_with(
    db: &Database,
    plan_id: &str,
    dir: &std::path::Path,
    items: usize,
) -> (String, String) {
    insert_approved_plan_with_items_at(db, plan_id, dir.join(plan_id).to_str().unwrap(), items)
        .await;
    for item in repo::list_plan_items(db.pool(), plan_id).await.unwrap() {
        let p = std::path::Path::new(&item.from_relative_path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    }
    stamp_snapshots(db, plan_id).await;
    let run_id = new_id();
    let n = i64::try_from(items).unwrap();
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", n, n)
        .await
        .unwrap();
    let claimed = format!("{plan_id}-item-0");
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = ?")
        .bind(&claimed)
        .execute(db.pool())
        .await
        .unwrap();
    (run_id, claimed)
}

/// A plan some live run already owns is not recovered: boot recovery skips
/// it and writes nothing to it.
#[tokio::test]
async fn recovery_skips_a_plan_with_a_live_owner() {
    let (db, _bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (_run_id, claimed) = seed_crashed_plan(&db, &plan_id, dir.path()).await;
    let _owner = check_overlap_and_register(&plan_id, dummy_active_run()).unwrap();

    let recovered = sweep_crashed_applying_plans(db.pool()).await.unwrap();

    assert!(!recovered.contains(&plan_id), "an owned plan is not recovered: {recovered:?}");
    let plan = repo::get_plan(db.pool(), &plan_id, false).await.unwrap();
    assert_eq!(plan.state, "applying", "the owner's plan is left as it is");
    let items = repo::list_plan_items(db.pool(), &plan_id).await.unwrap();
    let item = items.iter().find(|i| i.id == claimed).unwrap();
    assert_eq!(item.item_state, "applying");
    assert_eq!(item_events(&db, &claimed).await, Vec::<(String, String)>::new());
}

/// Boot recovery holds the plan's owner entry while it writes. A resume that
/// lands in that window is refused, and after it each item has exactly one
/// terminal event.
#[tokio::test]
async fn recovery_holds_owner_resume_during_recovery_is_refused() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, claimed) = seed_crashed_plan(&db, &plan_id, dir.path()).await;
    let pending = format!("{plan_id}-item-1");

    let hold = super::reconcile::test_hook::HoldOwner::install(&plan_id);
    let pool = db.pool().clone();
    let recovery = tokio::spawn(async move { sweep_crashed_applying_plans(&pool).await });
    hold.wait_held().await;

    let err = resume_plan(db.pool(), &bus, &plan_id, &run_id)
        .await
        .expect_err("resume must not run while recovery owns the plan");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");

    hold.release();
    let recovered = recovery.await.unwrap().unwrap();
    assert!(recovered.contains(&plan_id));

    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect("resume after recovery");
    for _ in 0..400 {
        let state = repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state;
        if state != "applying" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        item_events(&db, &claimed).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "the interrupted item has one event, from recovery only"
    );
    let pending_events = item_events(&db, &pending).await;
    assert_eq!(pending_events.len(), 1, "one event for the pending item: {pending_events:?}");
    assert_eq!(
        pending_events[0].1, "succeeded",
        "the pending item's one event comes from the resumed executor"
    );
}

/// While boot recovery holds a plan it has not yet written (the plan still
/// reads `applying`), Skip and Retry refuse with the held-plan error and
/// write nothing: no row, reason, event or counter changes. Nothing would
/// consume a skip or a retry handed to recovery's entry.
#[tokio::test]
async fn skip_and_retry_are_refused_while_recovery_holds_the_plan() {
    let (db, _bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (_run_id, claimed) = seed_crashed_plan_with(&db, &plan_id, dir.path(), 3).await;
    let pending = format!("{plan_id}-item-1");
    let failed = format!("{plan_id}-item-2");
    sqlx::query(
        "UPDATE plan_items SET item_state = 'failed', failure_reason = 'permission.denied: x' \
         WHERE id = ?",
    )
    .bind(&failed)
    .execute(db.pool())
    .await
    .unwrap();
    let counters_before = plan_counters(&db, &plan_id).await;

    let hold = super::reconcile::test_hook::HoldOwner::install_at(
        &plan_id,
        super::reconcile::test_hook::Stage::BeforeWrite,
    );
    let pool = db.pool().clone();
    let recovery = tokio::spawn(async move { sweep_crashed_applying_plans(&pool).await });
    hold.wait_held().await;
    assert_eq!(
        repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state,
        "applying",
        "the window: recovery owns the plan and has not paused it"
    );

    let err = skip_plan_item(db.pool(), &plan_id, &pending)
        .await
        .expect_err("a skip must not be handed to recovery's entry");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");
    let err = retry_plan_item(db.pool(), &plan_id, &failed)
        .await
        .expect_err("a retry must not be handed to recovery's entry");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");

    assert_eq!(item_state_and_reason(&db, &pending).await, ("pending".to_owned(), None));
    assert_eq!(
        item_state_and_reason(&db, &failed).await,
        ("failed".to_owned(), Some("permission.denied: x".to_owned())),
        "a refused retry keeps the reason the user needs"
    );
    assert_eq!(item_events(&db, &pending).await, Vec::<(String, String)>::new());
    assert_eq!(item_events(&db, &failed).await, Vec::<(String, String)>::new());
    assert_eq!(plan_counters(&db, &plan_id).await, counters_before);

    hold.release();
    let recovered = recovery.await.unwrap().unwrap();
    assert!(recovered.contains(&plan_id));
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "pending");
    assert_eq!(
        item_state_and_reason(&db, &failed).await,
        ("failed".to_owned(), Some("permission.denied: x".to_owned()))
    );
    assert_eq!(
        item_events(&db, &claimed).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "recovery wrote its one event for the interrupted item"
    );
    let (_, failed_count, skipped, pending_count) = plan_counters(&db, &plan_id).await;
    assert_eq!((failed_count, skipped, pending_count), (2, 0, 1), "recount from the rows");
}

/// A Skip that commits after the executor's in-memory Skip check but before
/// its start journal must win: the item never touches the disk. A trigger
/// forces that order on the real apply path: when the start journal tries
/// `pending -> applying`, it first commits the Skip's `skipped` row and drops
/// the journal's write. The source stays, no destination appears, the row
/// reads `skipped`, the item has one skip event, and the counters agree.
#[tokio::test]
async fn a_skip_committed_before_the_start_journal_keeps_the_item_off_the_disk() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let prefix = dir.path().join(&plan_id);
    insert_approved_plan_with_items_at(&db, &plan_id, prefix.to_str().unwrap(), 1).await;
    let item_id = format!("{plan_id}-item-0");
    let src = prefix.join("raw/file-0.fits");
    let dst = prefix.join("archive/file-0.fits");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"source").unwrap();
    stamp_snapshots(&db, &plan_id).await;
    sqlx::query(
        "CREATE TRIGGER skip_wins_the_start BEFORE UPDATE OF item_state ON plan_items \
         WHEN OLD.item_state = 'pending' AND NEW.item_state = 'applying' \
         BEGIN \
           UPDATE plan_items SET item_state = 'skipped' WHERE id = NEW.id; \
           SELECT RAISE(IGNORE); \
         END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    apply_plan(db.pool(), &bus, &plan_id, "test-token", None).await.unwrap();
    wait_until_not_applying(&db, &plan_id).await;

    assert_eq!(std::fs::read(&src).unwrap(), b"source", "the source is untouched");
    assert!(!dst.exists(), "no destination was written");
    assert_eq!(item_state_and_reason(&db, &item_id).await, ("skipped".to_owned(), None));
    assert_eq!(
        item_events(&db, &item_id).await,
        vec![("pending".to_owned(), "skipped".to_owned())],
        "one event: the skip"
    );
    assert_eq!(plan_counters(&db, &plan_id).await, (0, 0, 1, 0));
}

/// Skip loses to an item the executor already claimed, even when the item
/// ends in a refusal before any disk work (astro_plan-sg106). Two unconfirmed
/// archive-to-trash items; the run parks at the second item, after the first
/// one's refusal, and Skip is called on the first. Skip must be refused, and
/// the saved state, event and counters must agree with that answer.
#[tokio::test]
async fn skip_is_refused_for_an_item_claimed_before_its_destructive_refusal() {
    let _fake_trash = fs_executor::ops::trash_op::fake::FakeTrashGuard::new();
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: &plan_id,
            title: "Test",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "trash",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    let mut items = Vec::new();
    for i in 0..2 {
        let file = dir.path().join(format!("file-{i}.fits"));
        std::fs::write(&file, b"data").unwrap();
        let item_id = format!("{plan_id}-item-{i}");
        let name = format!("file-{i}.fits");
        repo::insert_plan_item(
            db.pool(),
            &repo::InsertPlanItem {
                id: &item_id,
                plan_id: &plan_id,
                item_index: i + 1,
                name: &name,
                action: "archive",
                from_root_id: None,
                from_relative_path: file.to_str().unwrap(),
                to_root_id: None,
                to_relative_path: "",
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
        items.push((item_id, file));
    }
    repo::update_plan_state(db.pool(), &plan_id, "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), &plan_id, "2026-06-01T00:00:00Z", "test-token").await.unwrap();

    let gate = fs_executor::run::pacing::ItemGate::install(&plan_id);
    apply_plan(db.pool(), &bus, &plan_id, "test-token", None).await.unwrap();
    gate.wait_for_arrival().await; // at the first item
    gate.release(1);
    gate.wait_for_arrival().await; // at the second: the first is refused

    let first = &items[0].0;
    let skip = skip_plan_item(db.pool(), &plan_id, first).await;
    drop(gate);
    wait_until_not_applying(&db, &plan_id).await;

    let err = skip.expect_err("the executor claimed the item first; Skip must lose");
    assert_eq!(err.code, ErrorCode::ItemNotPending, "{err:?}");
    assert_eq!(item_state_and_reason(&db, first).await.0, "failed");
    assert_eq!(
        item_events(&db, first).await,
        vec![("applying".to_owned(), "refused".to_owned())],
        "one event: the refusal, from the claimed state"
    );
    assert_eq!(plan_counters(&db, &plan_id).await, (0, 2, 0, 0));
    for (_, file) in &items {
        assert_eq!(std::fs::read(file).unwrap(), b"data", "no source was touched");
    }
}

/// A start journal that moves no row for any reason but a committed Skip is
/// an error, so the executor does not run the item and pauses.
#[tokio::test]
async fn a_start_journal_that_moves_no_row_is_an_error() {
    let (db, bus) = setup().await;
    let plan_id = "p-start-missed";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-missed", "test-token", 1, 1)
        .await
        .unwrap();
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        "run-missed".to_owned(),
        None,
    );
    let item_id = format!("{plan_id}-item-0");
    sqlx::query("UPDATE plan_items SET item_state = 'cancelled' WHERE id = ?")
        .bind(&item_id)
        .execute(db.pool())
        .await
        .unwrap();
    let err = callbacks.on_item_start(&item_id).await.expect_err("no row moved");
    assert!(err.contains("cancelled"), "{err}");
    assert_eq!(
        callbacks.on_item_start("no-such-item").await.expect_err("no row"),
        "item start not journaled: row reads 'missing', not 'pending'"
    );
    assert_eq!(item_state_and_reason(&db, &item_id).await.0, "cancelled");
}

// ── x21gg review 2119-1: claim and skip races ────────────────────────────────
