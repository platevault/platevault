use super::{
    active_runs, append_plan_transition, apply_repo, audit_item_cancelled,
    check_overlap_and_register, compute_plan_path_set, db_err, item_row_to_executor_item,
    log_item_cancelled, plans_repo, resolve_root_path, spawn_executor_run, ActiveRun,
    CancellationToken, CasSnapshot, ContractError, ErrorCode, ErrorSeverity, EventBus,
    ExecutorItem, HashMap, PlanApplyStatus, PlanApplyingResumed, PlanCancelResponse,
    PlanItemRetryResponse, PlanItemSkipResponse, PlanResumeResponse, SkipReservation, SkipSet,
    Source, SpawnExecutorParams, SqlitePool, Timestamp, Utf8Path, Utf8PathBuf,
    TOPIC_PLAN_APPLYING_RESUMED,
};

// ── startup sweep ────────────────────────────────────────────────────────────

/// At boot, recover every plan left in state `applying`: pause it with
/// `pause_reason = 'crash'` and mark its `applying` items interrupted, holding
/// the plan's owner entry in `active_runs` while it writes
/// (`reconcile::recover_crashed_plans`, astro_plan-x21gg). `resume_plan` is
/// then available. Nothing is read from the disk.
///
/// Called once from the desktop app's `boot()` function. A plan that already
/// has an owner is skipped, so a resume or cancel that races the boot task
/// never shares the plan with it.
///
/// Returns the plan ids that were recovered.
///
/// # Errors
///
/// Returns `persistence_core::DbError::Database` on connection failure (non-fatal at boot —
/// caller should log and continue).
pub async fn sweep_crashed_applying_plans(
    pool: &SqlitePool,
) -> Result<Vec<String>, persistence_core::DbError> {
    super::reconcile::recover_crashed_plans(pool).await
}

/// List plans interrupted by an unclean shutdown (still `applying`, or `paused`
/// with a `crash` reason), for the recovery prompt. Order-independent with
/// respect to the async boot sweep.
///
/// # Errors
///
/// Returns [`persistence_core::DbError`] on connection failure.
pub async fn list_crash_interrupted_plans(
    pool: &SqlitePool,
) -> Result<Vec<String>, persistence_core::DbError> {
    apply_repo::list_crash_interrupted_plans(pool).await
}

// ── cancel_plan ───────────────────────────────────────────────────────────────

/// The owner entry a paused plan's cancel holds while it writes. Like boot
/// recovery's it claims no paths and no executor reads its skip set or retry
/// queue: Skip and Retry see [`CANCEL_RUN_ID`](super::CANCEL_RUN_ID) and
/// refuse, and the queue is closed as a second line.
fn cancel_owner() -> ActiveRun {
    let retry_queue = super::RetryQueue::new();
    retry_queue.close();
    ActiveRun {
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue,
        run_id: super::CANCEL_RUN_ID.to_owned(),
        path_set: super::PlanPathSet::new(),
    }
}

/// The refusal a paused plan's cancel gets while another operation (a resume,
/// boot recovery, another cancel) holds the plan. Nothing was written.
fn resume_holds_plan(plan_id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::PlanInvalidState,
        format!(
            "plan {plan_id} is being resumed or recovered; nothing was changed. \
             Wait for it to finish, then cancel again"
        ),
        ErrorSeverity::Blocking,
        true,
    )
}

/// Cancel an in-flight plan apply (US3, T032).
///
/// Signals the cancellation token; the executor finishes the current item
/// and stops. Remaining pending items are transitioned to `cancelled` by
/// the executor's background task after it observes the cancel signal.
///
/// When the plan is `paused` (no live executor), transitions DB state
/// directly and emits per-item audit rows matching the executor's Cancelled
/// path (GF-5). A cancel is a Tier-1 user decision, so every write in that
/// branch gates the response: a failed item cancel, orphan sweep, or plan
/// transition is returned as an error with the plan left `paused` and its items
/// left `pending`. Each of those writes is idempotent, so the user can cancel
/// again. Nothing is in flight on this branch, which is what makes refusing
/// safe: the live-executor branch below signals the cancellation token and the
/// executor performs the writes (`terminal::handle_cancelled`).
///
/// # Errors
///
/// - `plan.not_found` — plan not found.
/// - `plan.not_in_apply` — plan is not in applying or paused state.
/// - `plan.invalid_state` — another operation (a resume, boot recovery,
///   another cancel) holds the plan; nothing was changed.
/// - `internal.database` — a paused plan's cancel could not be persisted.
#[expect(
    clippy::cognitive_complexity,
    reason = "plan cancel state machine over plan and run status combinations"
)]
pub async fn cancel_plan(
    pool: &SqlitePool,
    bus: &EventBus,
    plan_id: &str,
) -> Result<PlanCancelResponse, ContractError> {
    let plan_row = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;

    if !matches!(plan_row.state.as_str(), "applying" | "paused") {
        return Err(ContractError::new(
            ErrorCode::PlanNotInApply,
            format!(
                "plan {} is not in applying or paused state; current state is '{}'",
                plan_id, plan_row.state
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // An entry that is no executor (boot recovery, another paused cancel)
    // must not see its token cancelled: refuse with nothing written. A paused
    // plan with an executor entry is being resumed: its executor has not
    // started, so refuse rather than race its claim (astro_plan-x21gg
    // hazard 2). Otherwise signal the running executor (if one is live).
    let has_active_run = {
        let registry = active_runs();
        let entry = registry.get(plan_id);
        let refusal = entry.as_ref().and_then(|run| {
            run.holder_refusal(plan_id)
                .or_else(|| (plan_row.state == "paused").then(|| resume_holds_plan(plan_id)))
        });
        if let Some(refusal) = refusal {
            drop(entry);
            return Err(refusal);
        }
        if let Some(ref run) = entry {
            run.cancel_token.cancel();
        }
        let found = entry.is_some();
        drop(entry);
        found
    };

    // A plan that reads `applying` with no owner entry is between owners: a
    // pause has released its executor's entry and not yet committed `paused`
    // (or a run is ending). Nothing would see a cancel signal, and a success
    // here would let the pause land and a resume run work the caller was told
    // was cancelled (astro_plan-x21gg review C-4). Read the plan again: a
    // pause that committed meanwhile is cancelled below; otherwise refuse with
    // nothing written, so the caller can try again once the state settles.
    let mut plan_state = plan_row.state.clone();
    if !has_active_run && plan_state == "applying" {
        #[cfg(test)]
        super::reconcile::test_hook::hold(
            plan_id,
            super::reconcile::test_hook::Stage::CancelReread,
        )
        .await;
        plan_state = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?.state;
        if plan_state == "applying" {
            return Err(ContractError::new(
                ErrorCode::PlanInvalidState,
                format!("plan {plan_id} is changing state; nothing was cancelled. Cancel again"),
                ErrorSeverity::Blocking,
                true,
            ));
        }
        // The run finished meanwhile: nothing is left to cancel (review C-4).
        if plan_state != "paused" {
            return Err(ContractError::new(
                ErrorCode::PlanNotInApply,
                format!("plan {plan_id} already finished; current state is '{plan_state}'"),
                ErrorSeverity::Blocking,
                false,
            ));
        }
    }

    // GF-5: A paused plan has no live ActiveRun (`terminal::handle_paused`
    // dropped the run's guard before writing the pause). Without a running
    // executor, nothing will ever observe the cancel token — transition DB
    // state directly and emit per-item audit rows matching the executor's
    // Cancelled path.
    if !has_active_run && plan_state == "paused" {
        // Own the plan for the whole cancel, as boot recovery does: a resume,
        // Skip or Retry that starts meanwhile is refused, and this cancel is
        // refused if one got the plan first (astro_plan-x21gg I1, §3.5).
        let _owner = check_overlap_and_register(plan_id, cancel_owner())
            .map_err(|_| resume_holds_plan(plan_id))?;
        #[cfg(test)]
        super::reconcile::test_hook::hold(plan_id, super::reconcile::test_hook::Stage::CancelHeld)
            .await;
        // A resume may have taken and released the plan before the entry
        // above: act only on a plan that still reads paused.
        let state = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?.state;
        if state != "paused" {
            return Err(ContractError::new(
                ErrorCode::PlanNotInApply,
                format!("plan {plan_id} is no longer paused; current state is '{state}'"),
                ErrorSeverity::Blocking,
                false,
            ));
        }
        let at = Timestamp::now_iso();
        let run_id = apply_repo::get_active_run(pool, plan_id)
            .await
            .ok()
            .flatten()
            .map_or_else(|| "unknown".to_owned(), |r| r.id);

        // A queued retry is pending work: Cancel cancels it too, under the
        // plan's close barrier so no Retry lands between the scan and the
        // write. The settlement checks that none is left; if it fails, the
        // plan stays paused and the error is returned (review 2119-10).
        let settled = {
            let _barrier = super::plan_close_barrier(plan_id).write_owned().await;
            apply_repo::cancel_queued_retries(pool, &run_id, plan_id, &at).await.map_err(db_err)?
        };
        for item_id in &settled {
            log_item_cancelled(bus, &run_id, plan_id, item_id, "retry_queued", &at).await;
        }
        // Every `pending` item is cancelled and every item still `applying`
        // (no owner: its move may have reached the disk) is marked
        // interrupted for review, never cancelled, with the counters set from
        // the item rows, in one transaction (astro_plan-x21gg hazard 2, I5,
        // I7, review C-2). The audit rows follow the commit, with prior state
        // `pending` as on the executor's Cancelled path.
        let (cancelled_ids, interrupted) =
            apply_repo::cancel_paused_items(pool, plan_id, &run_id, &at).await.map_err(db_err)?;
        for item_id in &cancelled_ids {
            audit_item_cancelled(pool, bus, &run_id, plan_id, item_id, "pending", &at).await;
        }
        if !interrupted.is_empty() {
            tracing::warn!(
                plan_id,
                count = interrupted.len(),
                "paused-cancel: items with no recorded outcome marked interrupted"
            );
        }

        let cancelled_total = i64::try_from(cancelled_ids.len()).unwrap_or(i64::MAX);
        let settled_total = i64::try_from(settled.len()).unwrap_or(i64::MAX);

        // Transition plan state to cancelled (TIER-1 durability write). Every
        // write above moved the plan's counters as a delta, so the terminal
        // write records the committed counts rather than the snapshot read
        // before the barrier (review 2119-11).
        let (items_applied, ..) =
            apply_repo::complete_run_committed(pool, plan_id, &run_id, "cancelled")
                .await
                .map_err(db_err)?;

        // The plan-level row follows the state it records (Tier 2, §II, §V).
        append_plan_transition(pool, plan_id, &run_id, "paused", "cancelled", &at).await;

        return Ok(PlanCancelResponse {
            plan_id: plan_id.to_owned(),
            cancelled_at: at,
            items_applied,
            items_cancelled: cancelled_total + settled_total,
        });
    }

    let cancelled_at = Timestamp::now_iso();

    Ok(PlanCancelResponse {
        plan_id: plan_id.to_owned(),
        cancelled_at,
        items_applied: plan_row.items_applied,
        items_cancelled: plan_row.items_pending,
    })
}

// ── resume_plan ───────────────────────────────────────────────────────────────

/// Resolve the path to probe when re-validating a `volume.unavailable`/
/// `disk.full` pause for `item` (spec 025 T049/T050).
///
/// `prefer_source` picks which root is tried first: `volume.unavailable`
/// passes `true` (a disconnected drive is far more often the *source* of a
/// move than its destination — probing the destination first let a still-
/// disconnected source pass re-validation whenever the destination happened
/// to be reachable, so resume proceeded and the executor immediately
/// re-paused instead of cleanly refusing); `disk.full` passes `false` (free
/// space is a destination-capacity question). Either way both roots are
/// tried as a fallback if the preferred one isn't resolvable — both are
/// registered roots, which are real, already-existing directories, so no
/// ancestor-walk is needed. Archive destinations are pre-computed absolute
/// paths that may point at a not-yet-created subdirectory (spec 017), so
/// that branch walks up to the nearest existing ancestor before probing.
pub(super) async fn resolve_item_probe_path(
    pool: &SqlitePool,
    item: &plans_repo::PlanItemRow,
    prefer_source: bool,
) -> Result<Option<Utf8PathBuf>, persistence_core::DbError> {
    let (first, second) = if prefer_source {
        (item.from_root_id.as_deref(), item.to_root_id.as_deref())
    } else {
        (item.to_root_id.as_deref(), item.from_root_id.as_deref())
    };

    // astro-plan-2k9bh: only a genuine miss moves on to the next candidate;
    // a lookup error is returned, so resume never skips the probe.
    for root_id in [first, second].into_iter().flatten() {
        if let Some(root) = resolve_root_path(pool, root_id).await? {
            return Ok(Some(Utf8PathBuf::from(root)));
        }
    }

    if let Some(archive) = item.archive_path.as_deref().filter(|a| !a.is_empty()) {
        let p = Utf8PathBuf::from(archive);
        if p.is_absolute() {
            return Ok(Some(nearest_existing_ancestor(&p)));
        }
    }
    Ok(None)
}

/// Walk up from `path` to the nearest ancestor that exists on disk.
/// Returns `path` unchanged if no ancestor (including the filesystem root)
/// exists — the subsequent probe will then fail informatively rather than
/// silently mis-reporting on a bogus path.
pub(super) fn nearest_existing_ancestor(path: &Utf8Path) -> Utf8PathBuf {
    let mut candidate = path.to_path_buf();
    while !candidate.exists() {
        match candidate.parent() {
            Some(parent) if parent != candidate => candidate = parent.to_path_buf(),
            _ => break,
        }
    }
    candidate
}

/// Refuse resume when a remaining (`pending`) item that reads a source file
/// has no complete approval-time snapshot (astro_plan-h1bjk). The executor
/// would pause on that item anyway, but only after moving the items before
/// it. Destination-only items (empty source path) take no source CAS check.
///
/// # Errors
///
/// Returns `ContractError` with `item.still.stale` naming the first such item.
fn refuse_missing_snapshots(
    plan_id: &str,
    item_rows: &[plans_repo::PlanItemRow],
) -> Result<(), ContractError> {
    let missing = item_rows.iter().find(|r| {
        r.item_state == "pending"
            && !r.from_relative_path.is_empty()
            && (r.approved_mtime.is_none() || r.approved_size_bytes.is_none())
    });
    match missing {
        None => Ok(()),
        Some(item) => Err(ContractError::new(
            ErrorCode::ItemStillStale,
            format!(
                "item {} in plan {plan_id} has no approval-time snapshot; cancel the apply, \
                 then rebuild and approve the plan again",
                item.id
            ),
            ErrorSeverity::Blocking,
            false,
        )),
    }
}

/// Re-validate the pause condition recorded on a paused run before allowing
/// `resume_plan` to transition it back to `applying` (contract
/// `plan.resume.json`, R-Pause-1/R-Env-1, spec 025 T048-T050).
///
/// `pause_reason` is the code stored on the run row by whichever executor
/// pause path last fired (`item.stale`, `volume.unavailable`, `disk.full`).
/// Each maps to the plan item that triggered it (the executor halts
/// immediately on the first pausing item, so the highest `item_index` among
/// matching items is always the current cause) and re-runs the same check
/// that originally paused the run against that item's current on-disk
/// state.
///
/// Returns `Ok(())` when the condition is resolved, when no matching item
/// can be found (nothing left to re-validate against), or when
/// `pause_reason` is `None`/unrecognized (permissive — v1 only classifies
/// these three R-Pause-1 conditions).
///
/// # Errors
///
/// Returns `ContractError` with `item.still.stale`, `volume.still.unavailable`,
/// or `disk.still.full` when the corresponding condition still holds.
pub(super) async fn revalidate_pause_condition(
    pool: &SqlitePool,
    plan_id: &str,
    pause_reason: Option<&str>,
) -> Result<(), ContractError> {
    let Some(reason) = pause_reason else { return Ok(()) };

    match reason {
        "item.stale" => {
            let Some(item) =
                apply_repo::get_last_stale_item(pool, plan_id).await.map_err(db_err)?
            else {
                return Ok(());
            };
            // astro_plan-h1bjk: a missing snapshot is stale whatever the
            // root, so check it before any root lookup can skip the item.
            if item.approved_mtime.is_none() || item.approved_size_bytes.is_none() {
                return Err(ContractError::new(
                    ErrorCode::ItemStillStale,
                    format!(
                        "item {} in plan {plan_id} has no approval-time snapshot; cancel the \
                         apply, then rebuild and approve the plan again",
                        item.id
                    ),
                    ErrorSeverity::Blocking,
                    false,
                ));
            }
            let Some(root_id) = item.from_root_id.as_deref() else { return Ok(()) };
            // astro-plan-2k9bh: a lookup error refuses resume; only a genuine
            // miss skips the check.
            let Some(root) = resolve_root_path(pool, root_id).await.map_err(db_err)? else {
                return Ok(());
            };
            let abs = Utf8PathBuf::from(root).join(&item.from_relative_path);
            let snapshot = CasSnapshot {
                approved_mtime: item.approved_mtime.clone(),
                approved_size_bytes: item.approved_size_bytes,
            };
            fs_executor::ops::check_cas(&abs, &snapshot).map_err(|failure| {
                ContractError::new(
                    ErrorCode::ItemStillStale,
                    format!("item {} in plan {plan_id} is still stale: {failure}", item.id),
                    ErrorSeverity::Blocking,
                    false,
                )
            })
        }
        "volume.unavailable" => {
            let Some(item) =
                apply_repo::get_last_item_with_failure_prefix(pool, plan_id, "volume.unavailable")
                    .await
                    .map_err(db_err)?
            else {
                return Ok(());
            };
            let Some(probe_path) =
                resolve_item_probe_path(pool, &item, true).await.map_err(db_err)?
            else {
                return Ok(());
            };
            fs_executor::ops::recheck_volume_available(&probe_path).map_err(|failure| {
                ContractError::new(
                    ErrorCode::VolumeStillUnavailable,
                    format!("plan {plan_id}'s volume is still unavailable: {failure}"),
                    ErrorSeverity::Blocking,
                    false,
                )
            })
        }
        "disk.full" => {
            let Some(item) =
                apply_repo::get_last_item_with_failure_prefix(pool, plan_id, "disk.full")
                    .await
                    .map_err(db_err)?
            else {
                return Ok(());
            };
            let Some(probe_path) =
                resolve_item_probe_path(pool, &item, false).await.map_err(db_err)?
            else {
                return Ok(());
            };
            let required_bytes = u64::try_from(item.approved_size_bytes.unwrap_or(0)).unwrap_or(0);
            fs_executor::ops::recheck_disk_space(&probe_path, required_bytes).map_err(|failure| {
                ContractError::new(
                    ErrorCode::DiskStillFull,
                    format!("plan {plan_id}'s destination volume is still full: {failure}"),
                    ErrorSeverity::Blocking,
                    false,
                )
            })
        }
        // v1 only classifies the three R-Pause-1 conditions above; any other
        // recorded reason (or none) has nothing to re-validate against.
        _ => Ok(()),
    }
}

/// Resume a paused plan apply run (R-Pause-1, T052).
///
/// Re-validates the pause condition recorded on the run
/// (`revalidate_pause_condition`) before transitioning back to
/// `applying`. If the condition is still present, resume is refused with
/// the matching `*.still.*` code and the plan stays `paused` — it is never
/// silently flipped to `applying` for a run that would immediately stall
/// again (constitution §II, issue #575).
///
/// On success, re-registers an `ActiveRun` (R-Concur-1) and re-spawns the
/// executor (via `spawn_executor_run`) over the plan's remaining
/// `pending` items. Items already `failed` when the run paused — including
/// the one that triggered the pause — stay terminal for this run; per-item
/// retry is a separate affordance (`retry_plan_item`), not part of resume.
///
/// # Errors
///
/// - `plan.not_found` — plan not found.
/// - `run.not_paused` — plan is not in paused state.
/// - `run.not_found` — no active run recorded, or `run_id` does not match it.
/// - `item.still.stale` / `volume.still.unavailable` / `disk.still.full` —
///   the pause condition has not been resolved.
/// - `plan.conflict.overlap` — another active run now claims an overlapping
///   path (FR-017, R-Concur-1) — rare, since the plan's own claim lapsed
///   while paused.
pub async fn resume_plan(
    pool: &SqlitePool,
    bus: &EventBus,
    plan_id: &str,
    run_id: &str,
) -> Result<PlanResumeResponse, ContractError> {
    let plan_row = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;

    if plan_row.state != "paused" {
        return Err(ContractError::new(
            ErrorCode::RunNotPaused,
            format!("plan {} is not paused; current state is '{}'", plan_id, plan_row.state),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // Re-validate run id is the active run.
    let active_run_row = apply_repo::get_active_run(pool, plan_id).await.map_err(db_err)?;
    let active_run_row = active_run_row.ok_or_else(|| {
        ContractError::new(
            ErrorCode::RunNotFound,
            format!("no active run found for plan {plan_id}"),
            ErrorSeverity::Blocking,
            false,
        )
    })?;

    if active_run_row.id != run_id {
        return Err(ContractError::new(
            ErrorCode::RunNotFound,
            format!("run {run_id} is not the active run for plan {plan_id}"),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // R-Pause-1 / R-Env-1: refuse resume while the pause condition persists.
    revalidate_pause_condition(pool, plan_id, active_run_row.pause_reason.as_deref()).await?;

    // Load the plan's remaining pending items and rebuild the executor's
    // root map (mirrors apply_plan's item preparation, T023a).
    let item_rows = plans_repo::list_plan_items(pool, plan_id).await.map_err(db_err)?;

    // astro_plan-h1bjk: the pause check above re-validates only the item that
    // paused the run. Refuse resume while any other remaining item lacks its
    // snapshot, before the run state changes, so no earlier item moves first.
    refuse_missing_snapshots(plan_id, &item_rows)?;

    let mut root_map: HashMap<String, Utf8PathBuf> = HashMap::new();
    for row in &item_rows {
        for rid in [row.from_root_id.as_ref(), row.to_root_id.as_ref()].into_iter().flatten() {
            if root_map.contains_key(rid) {
                continue;
            }
            if let Some(path) = resolve_root_path(pool, rid).await.map_err(db_err)? {
                root_map.insert(rid.clone(), Utf8PathBuf::from(path));
            }
        }
    }

    // Re-register the ActiveRun (R-Concur-1). A paused run has no registry
    // entry — `terminal::handle_paused` dropped the original run's
    // ActiveRunGuard on entry, before writing the pause — so resume must
    // reclaim the plan's full claimed path set (all items, not just the
    // remaining pending ones: the plan still owns its whole footprint for the
    // run's duration) before the executor can run again. Cancel/skip/retry
    // state does not carry over a pause boundary; a fresh set is correct here.
    //
    // The pre-pause run's queue is already closed by `execute_plan`, so a
    // `retry_plan_item` call landing between here and the executor's start
    // finds either no entry or a closed one, and is refused with the item left
    // `failed` — never accepted onto a queue this registration is about to
    // replace, which dropped it silently and let the completion sweep record it
    // as `cancelled` (astro-plan-ts1z window b).
    let path_set = compute_plan_path_set(&item_rows, &root_map);
    let cancel_token = CancellationToken::new();
    let skip_set = SkipSet::new();
    let retry_queue = super::plan_retry_queue(plan_id);
    // The queue is a cache of the persisted queued retries: re-queue the ones
    // the paused (or crashed) run never claimed, so none is lost with the old
    // run's memory (astro_plan-x21gg review 2119-4 #3).
    for (item, queued) in apply_repo::list_queued_retries(pool, plan_id).await.map_err(db_err)? {
        // A fresh queue is open, so the push cannot be refused.
        let _ = retry_queue.push_queued(&item, &queued);
    }
    let run_guard = check_overlap_and_register(
        plan_id,
        ActiveRun {
            cancel_token: cancel_token.clone(),
            skip_set: skip_set.clone(),
            retry_queue: retry_queue.clone(),
            run_id: run_id.to_owned(),
            path_set,
        },
    )?;

    #[cfg(test)]
    super::reconcile::test_hook::hold(
        plan_id,
        super::reconcile::test_hook::Stage::ResumeRegistered,
    )
    .await;

    let resumed_at = Timestamp::now_iso();

    // An item the paused plan still reads `applying` has no owner. Resolve it
    // under this owner, before any work starts: `resume_run` marks it
    // interrupted (`failed`) in the transaction that leaves `paused`, so the
    // resumed run never records it `cancelled` (astro_plan-x21gg review C-1).
    // The executor's item set is read after that commit, so an interrupted
    // item can still be retried.
    let item_rows = leave_pause(pool, plan_id, run_id, &resumed_at).await?;
    // `pending` items are the genuine remaining work; `failed` items are
    // included too (not for re-execution — `execute_plan`'s forward loop
    // treats "failed" as an already-terminal state and skips it as a no-op)
    // so that `id -> ExecutorItem` lookup is complete for the resumed run.
    // Without this, `retry_plan_item` can flip a pre-pause-failed item's DB
    // row `failed -> applying` and queue it, but the executor's retry-drain
    // (`item_by_id` in `fs_executor::run::execute_plan`) has no entry for
    // it — the item is then permanently stuck `applying` with no terminal
    // audit record (review fix, resume+retry item-set mismatch).
    // succeeded/skipped/cancelled items are still excluded: they are truly
    // terminal and never eligible for retry.
    let plan_destination_root: Option<Utf8PathBuf> =
        plan_row.destination_root.as_deref().map(Utf8PathBuf::from);
    let executor_items: Vec<ExecutorItem> = item_rows
        .iter()
        .filter(|r| matches!(r.item_state.as_str(), "pending" | "failed"))
        .map(|r| {
            item_row_to_executor_item(
                r,
                &root_map,
                &plan_row.destructive_destination,
                plan_destination_root.as_deref(),
            )
        })
        .collect();

    // The plan reads `applying` now: a notification failure must not leave it
    // there with no executor (astro_plan-x21gg review C-1).
    publish_resumed(bus, plan_id, run_id, &resumed_at).await;

    append_plan_transition(pool, plan_id, run_id, "paused", "applying", &resumed_at).await;

    // Restart the executor over the remaining pending items (issue #575).
    // No live progress-channel caller for resume today (the contract has no
    // `event_sink` parameter) — `op_emitter: None` matches `apply_plan`'s
    // `event_sink: None` mode; the durable audit trail above is unaffected.
    spawn_executor_run(SpawnExecutorParams {
        pool: pool.clone(),
        bus: bus.clone(),
        plan_id: plan_id.to_owned(),
        run_id: run_id.to_owned(),
        executor_items,
        plan_origin: plan_row.origin,
        plan_project_id: plan_row.origin_path,
        cancel_token,
        skip_set,
        retry_queue,
        run_guard,
        op_emitter: None,
    });

    Ok(PlanResumeResponse { plan_id: plan_id.to_owned(), run_id: run_id.to_owned(), resumed_at })
}

/// Publish that a plan resumed. Best-effort: the plan already reads `applying`.
async fn publish_resumed(bus: &EventBus, plan_id: &str, run_id: &str, at: &str) {
    let event = PlanApplyingResumed {
        plan_id: plan_id.to_owned(),
        run_id: run_id.to_owned(),
        at: at.to_owned(),
    };
    if let Err(error) = bus.publish(TOPIC_PLAN_APPLYING_RESUMED, Source::User, event).await {
        tracing::warn!(plan_id, %error, "resume: resumed event not published");
    }
}

/// Move a resumed plan `paused -> applying` and return its item rows as that
/// transaction left them. The same transaction marks every item still
/// `applying` interrupted and recounts from the rows (`resume_run`); a failure
/// anywhere in it leaves the plan `paused` (astro_plan-x21gg review C-1).
async fn leave_pause(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    at: &str,
) -> Result<Vec<plans_repo::PlanItemRow>, ContractError> {
    let interrupted = apply_repo::resume_run(pool, plan_id, run_id, at).await.map_err(db_err)?;
    if !interrupted.interrupted.is_empty() {
        tracing::warn!(
            plan_id,
            count = interrupted.interrupted.len(),
            "resume: items with no recorded outcome marked interrupted"
        );
    }
    Ok(interrupted.items)
}

// ── skip_plan_item ────────────────────────────────────────────────────────────

/// Skip a pending item within an active apply (US4, T039).
///
/// The item must be `pending` and the plan must be `applying`. The item row is
/// transitioned to `skipped` and the id is registered in the in-memory SkipSet,
/// which is what stops the live executor before it starts that item.
///
/// # Errors
///
/// - `plan.not_found` — plan not found.
/// - `plan.not_in_apply` — plan is not applying.
/// - `item.not_found` — item not found.
/// - `item.not_pending` — item is not in pending state, including a race where
///   the executor reached it between the check and the write.
/// - `internal.database` — the skip could not be persisted, so the item is left
///   `pending` and eligible to run.
pub async fn skip_plan_item(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
) -> Result<PlanItemSkipResponse, ContractError> {
    let plan_row = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;

    if plan_row.state != "applying" {
        return Err(ContractError::new(
            ErrorCode::PlanNotInApply,
            format!(
                "plan {} is not in applying state; current state is '{}'",
                plan_id, plan_row.state
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // Find the item.
    let item = apply_repo::item_snapshot(pool, plan_id, item_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| {
            ContractError::new(
                ErrorCode::ItemNotFound,
                format!("item {item_id} not found in plan {plan_id}"),
                ErrorSeverity::Blocking,
                false,
            )
        })?;

    // `applying` is a start claim the executor may not have reached yet; the
    // SkipSet reservation below decides (astro_plan-x21gg). A `failed` row is
    // skippable only while its latest event is a queued retry that has not
    // started; the write below re-checks that (review 2119-4 #5).
    if !(matches!(item.state.as_str(), "pending" | "applying") || item.retry_queued()) {
        return Err(ContractError::new(
            ErrorCode::ItemNotPending,
            format!("item {} is not pending; current state is '{}'", item_id, item.state),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // GF-29: Require a live ActiveRun before injecting the skip — mirrors
    // retry_plan_item's guard. Without this, a skip against a plan whose run
    // already finished fabricates new_state=skipped with nothing to execute it.
    // The SkipSet handle is cloned out so no registry guard is held across the
    // write below.
    //
    // Boot recovery's entry is no executor: nothing would consume the skip, so
    // refuse while it holds the plan, before the write below (x21gg).
    let skip_set = {
        let registry = active_runs();
        let handle = registry.get(plan_id).map(|run| {
            (
                run.holder_refusal(plan_id),
                (run.skip_set.clone(), run.retry_queue.clone(), run.run_id.clone()),
            )
        });
        drop(registry);
        handle
    };
    if let Some((Some(refusal), _)) = skip_set {
        return Err(refusal);
    }
    let (skip_set, retry_queue, run_id) = skip_set.map(|(_, run)| run).ok_or_else(|| {
        ContractError::new(
            ErrorCode::RunNotFound,
            format!("no active run found for plan {plan_id}; the run may have already finished"),
            ErrorSeverity::Blocking,
            false,
        )
    })?;

    // A queued retry is skipped by one transaction that owns its whole
    // `failed -> skipped` move, never by the SkipSet and the executor's
    // outcome flush (review 2119-5). Once it commits, the in-memory entry is
    // dropped so the drain never runs it; a drain that took the id already
    // finds the row `skipped` at its start journal and does not run it either.
    // A drain that claimed the retry first leaves the row `applying`, and the
    // Skip is refused. The write matches the exact queued event read above,
    // so a Skip held across the drain's claim, a failure and a newer Retry is
    // refused too, and that newer retry stays queued (review 2119-6 #1).
    if let (true, Some(queued_event)) = (item.retry_queued(), item.event_id.as_deref()) {
        #[cfg(test)]
        super::reconcile::test_hook::hold(
            plan_id,
            super::reconcile::test_hook::Stage::SkipReserved,
        )
        .await;
        match apply_repo::skip_queued_retry(pool, &run_id, plan_id, item_id, queued_event, || {
            skip_set.is_open()
        })
        .await
        {
            Ok(apply_repo::SkipWrite::Skipped) => {
                let _ = retry_queue.take(item_id);
            }
            Ok(apply_repo::SkipWrite::NotEligible) => {
                return Err(skip_lost(
                    item_id,
                    "the queued retry it read has already started or been replaced",
                ));
            }
            Ok(apply_repo::SkipWrite::Stale) => {
                return Err(skip_lost(item_id, "the run stopped before the skip was recorded"));
            }
            Err(e) => return Err(db_err(e)),
        }
        return Ok(PlanItemSkipResponse {
            item_id: item_id.to_owned(),
            new_state: "skipped".to_owned(),
        });
    }

    // Reserve the skip in memory first, atomically with the executor's start
    // check: once the executor has reached the item, the reservation is
    // refused and its outcome stands. A skip can then never land on an item
    // that ran (astro_plan-x21gg PR-B). A reservation has one owner: a second
    // Skip of the same item is refused, never told it succeeded, and never
    // withdraws the first caller's reservation (R1).
    match skip_set.try_skip(item_id) {
        SkipReservation::Reserved => {}
        SkipReservation::Started => {
            return Err(ContractError::new(
                ErrorCode::ItemNotPending,
                format!("item {item_id} has already started; it was not skipped"),
                ErrorSeverity::Blocking,
                false,
            ));
        }
        SkipReservation::AlreadyReserved => {
            return Err(skip_lost(item_id, "another Skip of this item is already in progress"));
        }
        SkipReservation::Closed => {
            return Err(skip_lost(item_id, "the run stopped before the skip was recorded"));
        }
    }

    #[cfg(test)]
    super::reconcile::test_hook::hold(plan_id, super::reconcile::test_hook::Stage::SkipReserved)
        .await;

    // Then commit the skip. The SkipSet is process memory that `resume_plan`
    // rebuilds empty, so only a committed `skipped` row keeps a pause or a
    // crash from putting the item back on the forward pass. Success is
    // reported only once this call's own row commits: the executor consuming
    // the reservation is no proof, its event may still be buffered (R2).
    // The commit is bound to this run: once the set is closed, a resume may
    // have claimed the row for a new run, so the write is refused (R3).
    let write = apply_repo::skip_pending_item(pool, plan_id, item_id, || skip_set.is_open()).await;
    if !matches!(write, Ok(apply_repo::SkipWrite::Skipped)) {
        // Our own reservation only. `false` means the executor consumed it and
        // skips the item in this run, but nothing durable says so.
        let _ = skip_set.withdraw(item_id);
    }
    match write {
        Ok(apply_repo::SkipWrite::Skipped) => {}
        Ok(apply_repo::SkipWrite::NotEligible) => {
            return Err(skip_lost(item_id, "the item is no longer pending"));
        }
        Ok(apply_repo::SkipWrite::Stale) => {
            return Err(skip_lost(item_id, "the run stopped before the skip was recorded"));
        }
        Err(e) => return Err(db_err(e)),
    }

    Ok(PlanItemSkipResponse { item_id: item_id.to_owned(), new_state: "skipped".to_owned() })
}

/// A Skip that lost its race: typed refusal, the item was not skipped.
fn skip_lost(item_id: &str, why: &str) -> ContractError {
    ContractError::new(
        ErrorCode::PlanInvalidState,
        format!("item {item_id} was not skipped: {why}"),
        ErrorSeverity::Blocking,
        true,
    )
}

// ── retry_plan_item ───────────────────────────────────────────────────────────

/// Retry a failed item within an active apply (US4, T040).
///
/// The item must be `failed` and the plan must be `applying`.
/// The item state is reset to `pending` in the database; the executor
/// will re-execute it on the next pass via the retry queue.
///
/// # Errors
///
/// - `plan.not_found` — plan not found.
/// - `plan.not_in_apply` — plan is not applying.
/// - `item.not_found` — item not found.
/// - `item.not_failed` — item is not in failed state.
/// - `run.not_found` — the plan is `applying` in the DB but no `ActiveRun` is
///   registered (the executor task already finished and dropped its
///   registry entry — a narrow race between the run's completion and this
///   call). Rejecting here, before any DB write, avoids flipping the item to
///   `applying` with nothing left to ever re-execute or terminalize it
///   (review fix: an item stuck `applying` forever with no terminal audit
///   record).
pub async fn retry_plan_item(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
) -> Result<PlanItemRetryResponse, ContractError> {
    let plan_row = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;

    if plan_row.state != "applying" {
        return Err(ContractError::new(
            ErrorCode::PlanNotInApply,
            format!("plan {plan_id} is not in applying state (use plan.retry for terminal plans)"),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // The row state and the failure this caller observed, in one read: the
    // Retry below is a compare-and-set on that failure, so two Retry calls
    // for one failure queue one attempt, and a call that waited across a
    // later failure cannot pick up the new one (B4, review 2119-4 #1).
    let item = apply_repo::item_snapshot(pool, plan_id, item_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| {
            ContractError::new(
                ErrorCode::ItemNotFound,
                format!("item {item_id} not found in plan {plan_id}"),
                ErrorSeverity::Blocking,
                false,
            )
        })?;

    if item.state != "failed" {
        return Err(ContractError::new(
            ErrorCode::ItemNotFailed,
            format!(
                "item {} is not failed; current state is '{}'. \
                 For plan-level retry use plan.retry on a terminal plan.",
                item_id, item.state
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    }
    let observed = item.event_id;

    #[cfg(test)]
    super::reconcile::test_hook::hold(plan_id, super::reconcile::test_hook::Stage::RetryChecked)
        .await;

    // Require a live ActiveRun for this plan BEFORE mutating any DB state
    // (see doc comment above). This does not fully eliminate the race (the
    // run could still finish between this check and the DB write below),
    // but it closes the common case: retrying against a plan whose run has
    // already reached a terminal state.
    // Boot recovery's entry is no executor: refuse while it holds the plan,
    // before the write below clears the item's failure reason (x21gg).
    let owner = active_runs()
        .get(plan_id)
        .map(|run| (run.holder_refusal(plan_id), run.run_id.clone(), run.retry_queue.clone()));
    if let Some((Some(refusal), _, _)) = owner {
        return Err(refusal);
    }
    let Some((_, run_id, run_queue)) = owner else {
        return Err(ContractError::new(
            ErrorCode::RunNotFound,
            format!(
                "no active run found for plan {plan_id}; the run may have already finished. \
                 For plan-level retry use plan.retry on a terminal plan."
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    };

    #[cfg(test)]
    super::reconcile::test_hook::hold(plan_id, super::reconcile::test_hook::Stage::RetryRead).await;

    // Hold the run's close barrier across the commit and the push below, so
    // both land before the run's final close or neither does. A run that has
    // already closed is refused here, before anything is written (review
    // 2119-8 #3).
    let _open = run_queue.hold_open().await;
    if run_queue.is_closed() {
        return Err(ContractError::new(
            ErrorCode::RunNotFound,
            format!(
                "the run for plan {plan_id} has stopped accepting retries. The item was not \
                 retried and is still failed; retry it again, or use plan.retry on the \
                 terminal plan."
            ),
            ErrorSeverity::Blocking,
            true,
        ));
    }

    #[cfg(test)]
    super::reconcile::test_hook::hold(plan_id, super::reconcile::test_hook::Stage::RetryOpen).await;

    // Record the Retry as a compare-and-set on the observed failure: only the
    // caller whose write lands may enqueue the attempt. The row stays
    // `failed`; the executor claims it when it runs the retry, under the same
    // claim limit as every item (astro_plan-x21gg B4, B5).
    let at = domain_core::ids::Timestamp::now_iso();
    let Some(queued_event) =
        apply_repo::queue_retry(pool, &run_id, plan_id, item_id, observed.as_deref(), &at)
            .await
            .map_err(db_err)?
    else {
        return Err(ContractError::new(
            ErrorCode::PlanInvalidState,
            format!(
                "item {item_id} is no longer the failure you saw; another retry already took it"
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    };

    // Enqueue for re-execution, and REFUSE unless the queue accepts it.
    //
    // Two ways to lose here, both reported rather than swallowed:
    //
    // - No registry entry: the run finished (or `resume_plan` has not yet
    //   registered the resumed one) between the check above and this point.
    // - The entry's queue is closed: `execute_plan` closed it jointly with its
    //   final drain, so this run will never read the id again.
    //
    // Previously both were swallowed -- `if let Some(run)` simply did nothing --
    // leaving the item `applying` in the DB with nothing that will ever execute
    // it. Run completion then sweeps orphaned `applying` items to `cancelled`
    // (`terminal.rs`), so the user's retry became a silent cancellation: file
    // unmoved, audit trail reading `cancelled`, indistinguishable from a
    // cancellation they asked for. That is a Tier-1 custody failure under
    // constitution II -- an approved action recorded terminal that never ran.
    //
    // The row is still `failed`; the queued retry is closed so it stays
    // retryable and honest about not having run.
    let enqueued = {
        #[cfg(test)]
        super::reconcile::test_hook::hold(plan_id, super::reconcile::test_hook::Stage::RetryQueued)
            .await;
        let registry = active_runs();
        // A new attempt: the item may be skipped again until the executor
        // reaches it (R4, starts are tracked per attempt).
        let queued = registry.get(plan_id).is_some_and(|run| {
            run.skip_set.rearm(item_id);
            // Bound to its event: a push that lands after a Skip took this
            // retry is dropped by the drain's claim (review 2119-6 #2).
            run.retry_queue.push_queued(item_id, &queued_event)
        });
        drop(registry);
        queued
    };

    if !enqueued {
        // Close the queued retry, so the item's failure can be retried again.
        // If the record shows the event already taken (claimed and run, or
        // skipped), the refused push proves nothing about it: the retry was
        // accepted (review 2119-8 #1).
        let closed = super::apply::restore_unexecuted_retry(
            pool,
            plan_id,
            &run_id,
            item_id,
            Some(&queued_event),
        )
        .await;
        if closed == Some(false) {
            return Ok(PlanItemRetryResponse {
                item_id: item_id.to_owned(),
                new_state: "applying".to_owned(),
            });
        }
        return Err(ContractError::new(
            ErrorCode::RunNotFound,
            format!(
                "the run for plan {plan_id} stopped accepting retries while the retry of item \
                 {item_id} was being accepted, so nothing re-executed it. The item was not \
                 retried and is still failed; retry it again, or use plan.retry on the \
                 terminal plan."
            ),
            ErrorSeverity::Blocking,
            true,
        ));
    }

    // `applying` names the accepted attempt; the row reads it once the
    // executor claims the retry.
    Ok(PlanItemRetryResponse { item_id: item_id.to_owned(), new_state: "applying".to_owned() })
}

// ── confirm_plan_destructive_items ────────────────────────────────────────────

/// Confirm every destructive item in a plan, persisting
/// `plan_items.destructive_confirmed = 1` (FR-003, D9, issue #741).
///
/// "Destructive" covers a `delete` action and an `archive` action whose plan
/// carries `destructive_destination = 'trash'`: the latter is rerouted to the
/// OS trash at apply time, so the stored action alone understates it.
///
/// This is the write half of the executor's destructive-confirm gate
/// (`fs_executor::run::execute_plan`'s `destructive_unconfirmed` refusal,
/// `item_row_to_executor_item`'s `requires_destructive_confirm` derivation):
/// before this function existed, `destructive_confirmed` had no writer
/// anywhere in the codebase, so every delete/trash item was permanently
/// refused at apply time regardless of what the plan's `destructiveDestination`
/// UI showed.
///
/// Plan-level (not per-item): the caller confirms a whole plan's destructive
/// items in one call, matching the existing panel-wide destructive-destination
/// control rather than requiring a per-item id round-trip the frontend DTOs
/// (`InboxPlanAction`, `PlanItemDetail`) don't carry.
///
/// Intentionally permissive on plan state: confirming while a run is
/// `applying`/`paused` cannot retroactively affect an already-snapshotted
/// forward pass, but a `paused` run's remaining `pending` items ARE re-read
/// fresh from the DB on `resume_plan`, so confirming while paused is a
/// legitimate way to unblock a stalled run before resuming.
///
/// Returns the number of items whose `destructive_confirmed` flag flipped
/// (idempotent — already-confirmed items are not re-counted).
///
/// # Errors
///
/// - `plan.not_found` — plan not found.
pub async fn confirm_plan_destructive_items(
    pool: &SqlitePool,
    plan_id: &str,
) -> Result<i64, ContractError> {
    // Existence check only — see docstring for why plan state is not gated.
    plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;

    let confirmed =
        plans_repo::confirm_plan_destructive_items(pool, plan_id).await.map_err(db_err)?;
    i64::try_from(confirmed).map_err(|e| {
        ContractError::new(
            ErrorCode::InternalDatabase,
            format!("confirmed item count overflowed i64: {e}"),
            ErrorSeverity::Fatal,
            true,
        )
    })
}

// ── get_apply_status ──────────────────────────────────────────────────────────

/// Fetch the current apply status for a plan.
///
/// # Errors
///
/// Returns `ContractError` on not-found or database failure.
pub async fn get_apply_status(
    pool: &SqlitePool,
    plan_id: &str,
) -> Result<PlanApplyStatus, ContractError> {
    let plan_row = plans_repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;
    let active_run = apply_repo::get_active_run(pool, plan_id).await.map_err(db_err)?;

    let (run_id, pause_reason) = active_run.map_or((None, None), |r| (Some(r.id), r.pause_reason));

    Ok(PlanApplyStatus {
        plan_id: plan_id.to_owned(),
        run_id,
        plan_state: plan_row.state,
        items_total: plan_row.items_total,
        items_applied: plan_row.items_applied,
        items_failed: plan_row.items_failed,
        items_skipped: plan_row.items_skipped,
        items_cancelled: plan_row.items_cancelled,
        items_pending: plan_row.items_pending,
        pause_reason,
    })
}
