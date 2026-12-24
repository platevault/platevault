// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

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
