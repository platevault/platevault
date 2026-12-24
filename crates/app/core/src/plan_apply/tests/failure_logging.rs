// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Records the fields of every `ERROR` event emitted while it is the default
/// subscriber, each field rendered as text.
struct ErrorFieldCapture(Arc<std::sync::Mutex<Vec<HashMap<String, String>>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ErrorFieldCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Fields<'a>(&'a mut HashMap<String, String>);
        impl tracing::field::Visit for Fields<'_> {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                self.0.insert(field.name().to_owned(), value.to_owned());
            }
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.insert(field.name().to_owned(), format!("{value:?}"));
            }
        }

        if *event.metadata().level() != tracing::Level::ERROR {
            return;
        }
        let mut fields = HashMap::new();
        event.record(&mut Fields(&mut fields));
        self.0.lock().unwrap().push(fields);
    }
}

/// The `(prior_state, new_state)` of every captured error that names this plan
/// and run, in emission order.
fn logged_transitions(
    errors: &std::sync::Mutex<Vec<HashMap<String, String>>>,
    plan_id: &str,
    run_id: &str,
) -> Vec<(String, String)> {
    errors
        .lock()
        .unwrap()
        .iter()
        .filter(|f| {
            f.get("plan_id").map(String::as_str) == Some(plan_id)
                && f.get("run_id").map(String::as_str) == Some(run_id)
        })
        .filter_map(|f| Some((f.get("prior_state")?.clone(), f.get("new_state")?.clone())))
        .collect()
}

/// Reject every plan-level `plan_apply_events` insert, leaving item rows alone.
async fn reject_plan_level_audit_rows(db: &Database) {
    sqlx::query(
        "CREATE TRIGGER reject_plan_level_rows BEFORE INSERT ON plan_apply_events \
         WHEN NEW.item_id IS NULL BEGIN SELECT RAISE(ABORT, 'audit writer unavailable'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();
}

/// astro-plan-fjhq6: a plan-level audit row that cannot be written is logged
/// with its plan, run and transition, and the apply still reaches its terminal
/// state. The row is Tier 2 and may lag or be lost (constitution §II, §V), but
/// not without trace.
#[tokio::test]
async fn a_lost_plan_level_audit_row_is_logged_and_the_apply_still_finishes() {
    use tracing_subscriber::layer::SubscriberExt as _;

    let (db, bus) = setup().await;
    let plan_id = "p-audit-lost";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    reject_plan_level_audit_rows(&db).await;

    // The current-thread test runtime runs the spawned executor on this
    // thread, so the thread-local subscriber sees its events too.
    let errors = Arc::new(std::sync::Mutex::new(Vec::new()));
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(ErrorFieldCapture(errors.clone())),
    );

    let (sink, mut received) = channel_sink();
    let resp = apply_plan(db.pool(), &bus, plan_id, "test-token", Some(sink))
        .await
        .expect("a lost audit row must not fail the apply");
    recv_until_terminal(&mut received).await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_ne!(plan.state, "applying", "the run reached its terminal state");
    assert_eq!(
        logged_transitions(&errors, plan_id, &resp.run_id),
        vec![("approved".to_owned(), "applying".to_owned()), ("applying".to_owned(), plan.state)],
    );
}

/// astro-plan-fjhq6 on the paused-cancel path: the user's cancel stands when its
/// `paused -> cancelled` row cannot be written, and the loss is logged.
#[tokio::test]
async fn a_paused_cancel_whose_audit_row_is_lost_is_logged_and_still_cancels() {
    use tracing_subscriber::layer::SubscriberExt as _;

    let (db, bus) = setup().await;
    let plan_id = "p-cancel-audit-lost";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-cancel-lost", "test-token", 1, 1)
        .await
        .unwrap();
    apply_repo::pause_run_with_counts(
        db.pool(),
        plan_id,
        "run-cancel-lost",
        "disk.full",
        0,
        0,
        0,
        0,
        1,
    )
    .await
    .unwrap();
    reject_plan_level_audit_rows(&db).await;

    let errors = Arc::new(std::sync::Mutex::new(Vec::new()));
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(ErrorFieldCapture(errors.clone())),
    );

    cancel_plan(db.pool(), &bus, plan_id)
        .await
        .expect("a lost audit row must not refuse the cancel");

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled");
    assert_eq!(
        logged_transitions(&errors, plan_id, "run-cancel-lost"),
        vec![("paused".to_owned(), "cancelled".to_owned())],
    );
}

/// The pause record counts the item rows still `pending`, so a skip the run
/// never reached cannot inflate it through the lagging plan counter
/// (astro-plan-ajy4v).
#[tokio::test]
async fn a_pause_after_a_skip_counts_the_rows_not_the_lagging_plan_counter() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-pause-skip", 3).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-pause-skip",
        "run-pause-skip",
        "test-token",
        3,
        3,
    )
    .await
    .unwrap();
    register_fake_active_run("p-pause-skip");
    skip_plan_item(db.pool(), "p-pause-skip", "p-pause-skip-item-0").await.unwrap();

    let counter: i64 = sqlx::query_scalar("SELECT items_pending FROM plans WHERE id = ?")
        .bind("p-pause-skip")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(counter, 3, "the plan counter still carries the skipped item");

    terminal::handle_paused(
        db.pool(),
        &bus,
        "p-pause-skip",
        "run-pause-skip",
        "disk.full",
        None,
        unshared_claim("p-pause-skip"),
    )
    .await;

    let pending: i64 = sqlx::query_scalar("SELECT items_pending FROM plan_apply_runs WHERE id = ?")
        .bind("run-pause-skip")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 2, "the skipped item is not part of the work still to run");

    active_runs().remove("p-pause-skip");
}

// ── astro-plan-krqge: prepared lifecycle closure ─────────────────────────────

/// Review 2119-12: a terminal plan state is final. A pause that reaches its
/// write after Cancel has committed must change nothing: the plan and run stay
/// `cancelled` and the run keeps Cancel's counts.
#[tokio::test]
async fn a_late_pause_after_cancel_leaves_the_plan_cancelled() {
    let (db, bus) = setup().await;
    let plan_id = "p-late-pause";
    let run_id = "run-late-pause";
    insert_approved_plan_with_items(&db, plan_id, 3).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 3, 3)
        .await
        .unwrap();
    apply_repo::pause_run_with_counts(db.pool(), plan_id, run_id, "item.stale", 0, 0, 0, 0, 3)
        .await
        .unwrap();

    cancel_plan(db.pool(), &bus, plan_id).await.expect("cancel succeeds");

    // The resumed executor's pause lands after Cancel committed.
    terminal::handle_paused(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "item.stale",
        None,
        unshared_claim(plan_id),
    )
    .await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled", "a terminal plan state is final");
    let run: (Option<String>, i64, i64) = sqlx::query_as(
        "SELECT terminal_state, items_cancelled, items_pending FROM plan_apply_runs WHERE id = ?",
    )
    .bind(run_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(run, (Some("cancelled".to_owned()), plan.items_cancelled, 0));
    assert_eq!(plan.items_cancelled, 3);
}

// ── astro-plan-krqge: prepared lifecycle closure ─────────────────────────────

async fn insert_ready_project(db: &Database, project_id: &str) {
    use persistence_plans::repositories::projects as projects_repo;

    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: project_id,
            name: "JV Archive Prepared",
            tool: "PixInsight",
            lifecycle: "ready",
            path: "projects/JV_Archive_Prepared",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();
}

/// A clean `prepared_view_generation` apply closes the requires-plan gate on
/// `ready → prepared`: `apply_transition` refuses that edge unconditionally, so
/// without this closure the project can never leave `ready` and stays unlinked.
#[tokio::test]
async fn completed_view_generation_apply_prepares_the_project() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let plan_id = "p-krqge-prepared";
    let run_id = "run-krqge-prepared";
    let project_id = Uuid::new_v4().to_string();
    insert_ready_project(&db, &project_id).await;
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 1, 1)
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE plan_id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();
    // The terminal state is derived from the plan row's cumulative counters
    // (`cumulative_counts`), not from item states.
    sqlx::query("UPDATE plans SET items_applied = 1, items_failed = 0 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    terminal::handle_completed(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "prepared_view_generation",
        Some(&project_id),
        None,
        TerminalCounts { succeeded: 1, failed: 0, skipped: 0, cancelled: 0 },
        unshared_claim(plan_id),
    )
    .await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(
        project.lifecycle, "prepared",
        "applying the source-view plan must drive the project to prepared"
    );

    let entries = list_audit_entries(
        db.pool(),
        &AuditLogFilter { entity_id: Some(project_id.clone()), ..AuditLogFilter::default() },
    )
    .await
    .unwrap();
    assert!(
        entries.iter().any(|e| e.trigger == "sourceview.plan.applied"),
        "the lifecycle closure must leave a durable audit record: {entries:?}"
    );
}

/// A `partially_applied` terminal leaves the lifecycle alone — only a clean
/// apply materialises every planned link (mirrors the archive closure, which
/// runs on `applied` only).
#[tokio::test]
async fn partially_applied_view_generation_leaves_lifecycle_ready() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let plan_id = "p-krqge-partial";
    let run_id = "run-krqge-partial";
    let project_id = Uuid::new_v4().to_string();
    insert_ready_project(&db, &project_id).await;
    insert_approved_plan_with_items(&db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 2, 2)
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE id = ?")
        .bind(format!("{plan_id}-item-0"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(format!("{plan_id}-item-1"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plans SET items_applied = 1, items_failed = 1 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    terminal::handle_completed(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "prepared_view_generation",
        Some(&project_id),
        None,
        TerminalCounts { succeeded: 1, failed: 1, skipped: 0, cancelled: 0 },
        unshared_claim(plan_id),
    )
    .await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(
        project.lifecycle, "ready",
        "a partial apply must not claim the project is prepared"
    );
}

// ── FR-007: rollback audit rows survive flush DB failures ────────────────────

/// Callbacks for a one-item applying plan, with that item's failed rollback
/// buffered and not yet flushed.
async fn buffered_failed_rollback(
    db: &Database,
    bus: EventBus,
    plan_id: &str,
) -> PlanApplyCallbacks {
    let run_id = format!("run-{plan_id}");
    insert_approved_plan_with_items(db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", 1, 1)
        .await
        .unwrap();
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), run_id, None);
    callbacks.hold_auto_flush();
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-0"),
            prior_state: "applying".to_owned(),
            new_state: "failed".to_owned(),
            at: Timestamp::now_iso(),
            failure: Some(PlanItemFailure::with_code(
                FailureCode::CopySucceededDeleteFailedRollbackFailed,
                "source delete failed; rollback delete failed",
            )),
            rollback_attempted: true,
            rollback_outcome: RollbackOutcome::Failed,
            rollback_message: Some("rollback delete failed".to_owned()),
            audit_reason: None,
        })
        .await;
    callbacks
}

/// Every audit trigger for this plan, in insertion order.
async fn audit_triggers_in_order(db: &Database, plan_id: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT trigger FROM audit_log_entry \
         WHERE json_extract(payload, '$.planId') = ? ORDER BY rowid",
    )
    .bind(plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

async fn item_state(db: &Database, plan_id: &str) -> String {
    sqlx::query_scalar("SELECT item_state FROM plan_items WHERE plan_id = ?")
        .bind(plan_id)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn commit_retry_writes_the_item_failure_then_its_rollback() {
    let (db, bus) = setup().await;
    let plan_id = "p-flush-commit-retry";
    let callbacks = buffered_failed_rollback(&db, bus, plan_id).await;
    callbacks.faults.commits.store(1, std::sync::atomic::Ordering::SeqCst);

    callbacks.flush().await.expect("the flush commits");

    assert_eq!(
        audit_triggers_in_order(&db, plan_id).await,
        ["plan_item.failed", "plan_item.rollback"],
        "the retry replays both audit rows, item first"
    );
    assert_eq!(item_state(&db, plan_id).await, "failed");
}

#[tokio::test]
async fn a_failed_rollback_audit_insert_aborts_and_the_retry_writes_both_rows() {
    let (db, bus) = setup().await;
    let plan_id = "p-flush-audit-retry";
    let callbacks = buffered_failed_rollback(&db, bus, plan_id).await;
    callbacks.faults.rollback_audit_inserts.store(1, std::sync::atomic::Ordering::SeqCst);

    callbacks.flush().await.expect("the flush commits");

    assert_eq!(
        audit_triggers_in_order(&db, plan_id).await,
        ["plan_item.failed", "plan_item.rollback"],
        "a lost rollback row must not commit; the retry writes the whole trail"
    );
    assert_eq!(item_state(&db, plan_id).await, "failed");
}

#[tokio::test]
async fn a_rollback_audit_insert_that_fails_twice_commits_nothing_and_records_divergence() {
    let (db, bus) = setup().await;
    let plan_id = "p-flush-audit-twice";
    let callbacks = buffered_failed_rollback(&db, bus, plan_id).await;
    callbacks.faults.rollback_audit_inserts.store(2, std::sync::atomic::Ordering::SeqCst);

    assert!(callbacks.flush().await.is_err(), "a double failure reports divergence");

    assert_eq!(
        audit_triggers_in_order(&db, plan_id).await,
        ["plan_item.persist_divergence"],
        "no partial trail commits; the item is marked for review"
    );
    assert_ne!(item_state(&db, plan_id).await, "failed", "the item state must not commit");
}

// ── GF-15: a flush that fails twice never finalizes the plan ─────────────────

/// A two-item applying `prepared_view_generation` plan: item 0 succeeded and
/// is flushed; item 1's failed rollback is buffered. Returns the callbacks.
async fn one_saved_success_then_failed_rollback(
    db: &Database,
    bus: EventBus,
    plan_id: &str,
    project_id: &str,
) -> PlanApplyCallbacks {
    let run_id = format!("run-{plan_id}");
    insert_ready_project(db, project_id).await;
    insert_approved_plan_with_items(db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", 2, 2)
        .await
        .unwrap();
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), run_id, None);
    callbacks.hold_auto_flush();
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-0"),
            prior_state: "applying".to_owned(),
            new_state: "succeeded".to_owned(),
            at: Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;
    callbacks.flush().await.expect("the first flush commits");
    // A flush restarts the 250 ms auto-flush window; hold it again so a slow
    // test run cannot flush item 1 before the test arms its fault.
    callbacks.hold_auto_flush();
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-1"),
            prior_state: "applying".to_owned(),
            new_state: "failed".to_owned(),
            at: Timestamp::now_iso(),
            failure: Some(PlanItemFailure::with_code(
                FailureCode::CopySucceededDeleteFailedRollbackFailed,
                "source delete failed; rollback delete failed",
            )),
            rollback_attempted: true,
            rollback_outcome: RollbackOutcome::Failed,
            rollback_message: Some("rollback delete failed".to_owned()),
            audit_reason: None,
        })
        .await;
    callbacks.faults.rollback_audit_inserts.store(2, std::sync::atomic::Ordering::SeqCst);
    callbacks
}

async fn assert_left_for_recovery(db: &Database, plan_id: &str, project_id: &str) {
    use persistence_plans::repositories::projects as projects_repo;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "applying", "a diverged run must not publish a terminal state");
    assert!(
        apply_repo::list_applying_plan_ids(db.pool()).await.unwrap().contains(&plan_id.to_owned()),
        "boot recovery must find the plan"
    );
    let project = projects_repo::get_project(db.pool(), project_id).await.unwrap();
    assert_eq!(project.lifecycle, "ready", "clean-run finalizers must not run");
}

#[tokio::test]
async fn a_double_flush_failure_leaves_the_plan_applying_for_recovery() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-diverged";
    let project_id = Uuid::new_v4().to_string();
    let callbacks = one_saved_success_then_failed_rollback(&db, bus, plan_id, &project_id).await;

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Completed(TerminalCounts {
            succeeded: 1,
            failed: 1,
            skipped: 0,
            cancelled: 0,
        }),
        &RetryQueue::new(),
        "prepared_view_generation",
        Some(&project_id),
        unshared_claim(plan_id),
    )
    .await;

    assert_left_for_recovery(&db, plan_id, &project_id).await;
    assert!(
        audit_triggers_in_order(&db, plan_id)
            .await
            .contains(&"plan_item.persist_divergence".to_owned()),
        "the divergence marker is saved"
    );

    // The unsaved item never journaled a start here, so only the marker
    // tells the boot sweep the plan needs review.
    let recovered = sweep_crashed_applying_plans(db.pool()).await.unwrap();
    assert!(recovered.contains(&plan_id.to_owned()), "boot recovery claims the plan");
    let report = reconcile_crashed_plans(db.pool(), &recovered).await.unwrap();
    assert!(report.needs_user_review(), "a divergence marker needs review: {report:?}");
    assert!(report.ambiguous_plan_ids.contains(&plan_id.to_owned()));
}

#[tokio::test]
async fn a_lost_divergence_marker_still_leaves_the_plan_applying() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-marker-lost";
    let project_id = Uuid::new_v4().to_string();
    let callbacks = one_saved_success_then_failed_rollback(&db, bus, plan_id, &project_id).await;
    callbacks.faults.divergence_inserts.store(1, std::sync::atomic::Ordering::SeqCst);

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Completed(TerminalCounts {
            succeeded: 1,
            failed: 1,
            skipped: 0,
            cancelled: 0,
        }),
        &RetryQueue::new(),
        "prepared_view_generation",
        Some(&project_id),
        unshared_claim(plan_id),
    )
    .await;

    assert_left_for_recovery(&db, plan_id, &project_id).await;
    assert!(
        !audit_triggers_in_order(&db, plan_id)
            .await
            .contains(&"plan_item.persist_divergence".to_owned()),
        "the injected marker failure took effect"
    );
}

#[tokio::test]
async fn a_divergence_in_an_auto_flush_is_returned_by_the_final_flush() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-sticky";
    let project_id = Uuid::new_v4().to_string();
    let callbacks = one_saved_success_then_failed_rollback(&db, bus, plan_id, &project_id).await;

    assert!(callbacks.flush().await.is_err(), "the failing flush reports divergence");
    assert_eq!(callbacks.buffered_len(), 0);
    assert!(callbacks.flush().await.is_err(), "a later, empty flush still reports it");
}

// ── GF-15: an item whose outcome was lost is not run again by resume ─────────

/// What the original move's rollback left on disk before its outcome was lost.
#[derive(Clone, Copy, Debug)]
enum RollbackLeft {
    /// The rollback removed the copy: only the source remains.
    SourceOnly,
    /// The rollback failed: source and copy both remain.
    Both,
}

/// The run: a journaled move whose rollback left `left` on disk, and whose
/// outcome flush fails twice. Returns `(plan_id, run_id, item_id, src, dst)`.
async fn lose_a_rollback_outcome(
    db: &Database,
    bus: &EventBus,
    dir: &std::path::Path,
    left: RollbackLeft,
) -> (String, String, String, std::path::PathBuf, std::path::PathBuf) {
    let plan_id = Uuid::new_v4().to_string();
    let prefix = dir.join(&plan_id);
    insert_approved_plan_with_items_at(db, &plan_id, prefix.to_str().unwrap(), 1).await;
    let item_id = format!("{plan_id}-item-0");
    let src = prefix.join("raw/file-0.fits");
    let dst = prefix.join("archive/file-0.fits");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"source").unwrap();
    stamp_snapshots(db, &plan_id).await;
    let run_id = new_id();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "test-token", 1, 1)
        .await
        .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus.clone(),
        plan_id.clone(),
        run_id.clone(),
        None,
    );
    callbacks.hold_auto_flush();
    callbacks.on_item_start(&item_id).await.expect("the start journal commits");
    // The move copied, failed to delete the source, and rolled back.
    let (code, rollback_outcome) = match left {
        RollbackLeft::SourceOnly => {
            (FailureCode::CopySucceededDeleteFailed, RollbackOutcome::Succeeded)
        }
        RollbackLeft::Both => {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::write(&dst, b"copy").unwrap();
            (FailureCode::CopySucceededDeleteFailedRollbackFailed, RollbackOutcome::Failed)
        }
    };
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: item_id.clone(),
            prior_state: "applying".to_owned(),
            new_state: "failed".to_owned(),
            at: Timestamp::now_iso(),
            failure: Some(PlanItemFailure::with_code(code, "source delete failed")),
            rollback_attempted: true,
            rollback_outcome,
            rollback_message: Some("rollback".to_owned()),
            audit_reason: None,
        })
        .await;
    callbacks.faults.rollback_audit_inserts.store(2, std::sync::atomic::Ordering::SeqCst);
    apply::finish_run(
        &callbacks,
        ApplyOutcome::Completed(TerminalCounts {
            succeeded: 0,
            failed: 1,
            skipped: 0,
            cancelled: 0,
        }),
        &RetryQueue::new(),
        "cleanup",
        None,
        unshared_claim(&plan_id),
    )
    .await;
    (plan_id, run_id, item_id, src, dst)
}

/// A move ran and rolled back, its outcome flush failed twice, the app
/// restarted and the user pressed Resume. The item must come back interrupted
/// and needing review, and Resume must not touch its files without an
/// explicit retry (review 3 of #2176).
async fn lost_rollback_outcome_survives_boot_and_resume(left: RollbackLeft) {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let (plan_id, run_id, item_id, src, dst) =
        lose_a_rollback_outcome(&db, &bus, dir.path(), left).await;
    let dst_before = std::fs::read(&dst).ok();

    // Next boot.
    let recovered = sweep_crashed_applying_plans(db.pool()).await.unwrap();
    assert!(recovered.contains(&plan_id), "{left:?}: boot recovery claims the plan");
    let report = reconcile_crashed_plans(db.pool(), &recovered).await.unwrap();
    assert!(report.needs_user_review(), "{left:?}: the item needs review: {report:?}");
    assert_eq!(report.left_for_resume, 0, "{left:?}: nothing is left for ordinary resume");
    let (state, reason) = item_state_and_reason(&db, &item_id).await;
    assert_eq!(state, "failed", "{left:?}");
    assert!(
        reason.as_deref().is_some_and(|r| r.starts_with(apply_repo::INTERRUPTED_CODE)),
        "{left:?}: the item is interrupted, got {reason:?}"
    );

    // Ordinary Resume, no item retry.
    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect("resume after recovery");
    wait_until_not_applying(&db, &plan_id).await;
    assert_eq!(
        item_events(&db, &item_id).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "{left:?}: the one event is recovery's; resume did not run the item"
    );
    assert_eq!(item_state_and_reason(&db, &item_id).await, (state, reason), "{left:?}");
    assert_eq!(std::fs::read(&src).unwrap(), b"source", "{left:?}: the source is untouched");
    assert_eq!(std::fs::read(&dst).ok(), dst_before, "{left:?}: the destination is untouched");
}

#[tokio::test]
async fn a_lost_outcome_after_the_rollback_removed_the_copy_is_not_moved_on_resume() {
    lost_rollback_outcome_survives_boot_and_resume(RollbackLeft::SourceOnly).await;
}

#[tokio::test]
async fn a_lost_outcome_after_a_failed_rollback_is_not_retried_on_resume() {
    lost_rollback_outcome_survives_boot_and_resume(RollbackLeft::Both).await;
}

/// The executor runs no item whose start journal failed: the row stays
/// `pending` and the callbacks report the failure.
#[tokio::test]
async fn a_failed_item_start_journal_is_reported_and_leaves_the_item_pending() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-start-unsaved";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-unsaved", "test-token", 1, 1)
        .await
        .unwrap();
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        "run-unsaved".to_owned(),
        None,
    );
    callbacks.faults.item_starts.store(1, std::sync::atomic::Ordering::SeqCst);
    let item_id = format!("{plan_id}-item-0");

    assert!(callbacks.on_item_start(&item_id).await.is_err());
    assert_eq!(item_state(&db, plan_id).await, "pending");
    callbacks.on_item_start(&item_id).await.expect("the next journal commits");
    assert_eq!(item_state(&db, plan_id).await, "applying");
}

// ── x21gg review 2119-4: Retry is one persisted compare-and-set ─────────────
