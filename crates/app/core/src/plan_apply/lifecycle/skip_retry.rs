// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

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
            (run.is_recovery(), (run.skip_set.clone(), run.retry_queue.clone(), run.run_id.clone()))
        });
        drop(registry);
        handle
    };
    if matches!(skip_set, Some((true, _))) {
        return Err(recovery_holds_plan(plan_id));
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
        super::super::reconcile::test_hook::hold(
            plan_id,
            super::super::reconcile::test_hook::Stage::SkipReserved,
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
    super::super::reconcile::test_hook::hold(
        plan_id,
        super::super::reconcile::test_hook::Stage::SkipReserved,
    )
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
pub(super) fn skip_lost(item_id: &str, why: &str) -> ContractError {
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
    super::super::reconcile::test_hook::hold(
        plan_id,
        super::super::reconcile::test_hook::Stage::RetryChecked,
    )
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
        .map(|run| (run.is_recovery(), run.run_id.clone(), run.retry_queue.clone()));
    if matches!(owner, Some((true, _, _))) {
        return Err(recovery_holds_plan(plan_id));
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
    super::super::reconcile::test_hook::hold(
        plan_id,
        super::super::reconcile::test_hook::Stage::RetryRead,
    )
    .await;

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
    super::super::reconcile::test_hook::hold(
        plan_id,
        super::super::reconcile::test_hook::Stage::RetryOpen,
    )
    .await;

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
        super::super::reconcile::test_hook::hold(
            plan_id,
            super::super::reconcile::test_hook::Stage::RetryQueued,
        )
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
        let closed = super::super::apply::restore_unexecuted_retry(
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
