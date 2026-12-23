// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Inbox plan use-cases (spec 041, US1).
//!
//! Entry points:
//! - `get_inbox_plan`       — fetch the plan linked to an inbox item as `InboxPlanView`.
//! - `apply_inbox_plan`     — apply the plan the caller has already approved; on
//!   success marks the inbox item `resolved`.
//! - `apply_all_inbox_plans`— apply every `plan_open` item's plan; per-plan results.
//! - `cancel_inbox_plan`    — discard the linked plan; item returns to `classified`.
//!
//! FR-003 / FR-003a / FR-005 / FR-006 / FR-007.
//!
//! The apply path reuses the existing `crates/app/core/src/plan_apply.rs` executor
//! (CAS, staleness detection, audit records). Staleness surfaces as `plan.stale`
//! (FR-007) rather than a silent partial move.

use audit::bus::EventBus;
use contracts_core::error_code::ErrorCode;
use contracts_core::inbox::{
    InboxApplyAllResponse, InboxOpenPlan, InboxOpenPlansResponse, InboxPlanAction,
    InboxPlanApplyResult, InboxPlanCancelResponse, InboxPlanView,
};
use contracts_core::plan_apply::PlanApplyResponse;
use contracts_core::{ContractError, ErrorSeverity};
use persistence_inbox::repositories::inbox as inbox_repo;
use persistence_plans::repositories::plans as plans_repo;
use sqlx::SqlitePool;

// ── Error helpers ─────────────────────────────────────────────────────────────

fn db_err_not_found(msg: impl Into<String>) -> ContractError {
    ContractError::new(ErrorCode::InboxItemNotFound, msg, ErrorSeverity::Blocking, false)
}

fn db_err_internal(e: impl std::fmt::Display) -> ContractError {
    ContractError::new(ErrorCode::InternalDatabase, e.to_string(), ErrorSeverity::Fatal, true)
}

/// Serialise an `ErrorCode` to its dotted wire string for response `error` fields.
fn error_code_str(code: ErrorCode) -> String {
    serde_json::to_string(&code)
        .map_or_else(|_| "internal.error".to_owned(), |s| s.trim_matches('"').to_owned())
}

fn no_plan_err(inbox_item_id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::InboxItemNoPlan,
        format!("no linked plan found for inbox item {inbox_item_id}"),
        ErrorSeverity::Blocking,
        false,
    )
}

/// Refusal for an inbox apply whose plan carries no approval (Constitution II).
fn approval_required_err(plan_id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::PlanApprovalRequired,
        format!("plan {plan_id} is not approved; approve it before applying"),
        ErrorSeverity::Blocking,
        false,
    )
}

/// Map persisted plan-item rows to the contract `InboxPlanAction` shape.
///
/// Shared by `get_inbox_plan` (single-item view) and `list_open_inbox_plans`
/// (aggregate surface) so the action projection stays in one place.
fn map_plan_actions(item_rows: Vec<plans_repo::PlanItemRow>) -> Vec<InboxPlanAction> {
    item_rows
        .into_iter()
        .map(|r| {
            let dest_preview = if r.to_relative_path.is_empty() {
                r.from_relative_path.clone()
            } else {
                r.to_relative_path.clone()
            };
            InboxPlanAction {
                index: u32::try_from(r.item_index).unwrap_or(0) + 1,
                action: r.action,
                from_path: r.from_relative_path,
                to_path: r.to_relative_path,
                destination_preview: dest_preview,
                requires_destructive_confirm: r.requires_destructive_confirm.unwrap_or(0) != 0,
                // `category` carries the per-file frame type for inbox confirm plans
                // (stored at plan creation; `None` for legacy rows and other plan types).
                frame_type: r.category,
            }
        })
        .collect()
}

// ── get_inbox_plan ────────────────────────────────────────────────────────────

/// `inbox.plan` — fetch the plan linked to an inbox item (FR-003/FR-004).
///
/// Reads via `inbox_plan_links` then loads the plan header + items.
/// The `state` field reflects the current DB plan state.
///
/// # Errors
///
/// - `inbox.item.not_found` — item not found.
/// - `inbox.item.no_plan`   — no linked plan.
/// - `plan.not_found`       — plan row missing (shouldn't happen in practice).
/// - `internal.database`    — DB failure.
pub async fn get_inbox_plan(
    pool: &SqlitePool,
    inbox_item_id: &str,
) -> Result<InboxPlanView, ContractError> {
    // Verify the inbox item exists.
    inbox_repo::get_inbox_item(pool, inbox_item_id).await.map_err(|e| match e {
        persistence_core::DbError::NotFound(_) => {
            db_err_not_found(format!("inbox item {inbox_item_id} not found"))
        }
        other => db_err_internal(other),
    })?;

    // Look up the plan link.
    let link = inbox_repo::get_plan_link(pool, inbox_item_id)
        .await
        .map_err(db_err_internal)?
        .ok_or_else(|| no_plan_err(inbox_item_id))?;

    let plan_id = link.plan_id;

    // Load plan header.
    let plan_row = plans_repo::get_plan(pool, &plan_id, false).await.map_err(|e| match e {
        persistence_core::DbError::NotFound(_) => ContractError::new(
            ErrorCode::PlanNotFound,
            format!("plan {plan_id} not found"),
            ErrorSeverity::Blocking,
            false,
        ),
        other => db_err_internal(other),
    })?;

    // Load plan items.
    let item_rows = plans_repo::list_plan_items(pool, &plan_id).await.map_err(db_err_internal)?;

    let actions = map_plan_actions(item_rows);

    // FR-007: surface staleness so the UI can disable Apply and prompt
    // re-classify/re-confirm.  A plan is stale when its DB state is `stale`
    // (the executor's CAS check transitioned it there on a prior apply attempt).
    let stale = plan_row.state == "stale";

    Ok(InboxPlanView { plan_id, state: plan_row.state, stale, actions })
}

// ── apply_inbox_plan ──────────────────────────────────────────────────────────

/// `inbox.plan.apply` — apply the already-approved plan linked to this inbox item.
///
/// Pipeline:
/// 1. Resolve the linked plan.
/// 2. Read the approval the caller recorded via `plans.approve`; refuse when absent.
/// 3. Call the existing `apply_plan` executor (CAS, staleness, audit).
/// 4. The plan listener already handles `resolved` transition when the plan
///    reaches `applied` state — we don't set it here to avoid double-write.
///
/// Constitution II: this path must never approve on the user's behalf. It once
/// called `approve_plan(actor = "inbox.apply")` itself, which both attributed
/// the approval to the code rather than the person and made the approval-token
/// gate in `apply_plan` unable to fail for every inbox apply
/// (`astro-plan-tykek`). The mkdir-only auto-apply path
/// (`crate::plans::auto_apply`) remains the one documented exception, and it
/// does not route through here.
///
/// Staleness (FR-007): the executor's CAS check fires per-item and transitions
/// stale items to `stale` state, which surfaces as `plan.stale` error code.
///
/// # Errors
///
/// - `inbox.item.not_found`     — item not found.
/// - `inbox.item.no_plan`       — no linked plan.
/// - `plan.approval_required`   — the plan carries no approval.
/// - `plan.invalid_state`       — plan cannot be applied from its current state.
/// - `plan.stale`               — one or more source files changed since planning.
/// - `internal.database`        — DB failure.
pub async fn apply_inbox_plan(
    pool: &SqlitePool,
    bus: &EventBus,
    inbox_item_id: &str,
) -> Result<PlanApplyResponse, ContractError> {
    // Verify the inbox item exists.
    inbox_repo::get_inbox_item(pool, inbox_item_id).await.map_err(|e| match e {
        persistence_core::DbError::NotFound(_) => {
            db_err_not_found(format!("inbox item {inbox_item_id} not found"))
        }
        other => db_err_internal(other),
    })?;

    // Resolve the linked plan.
    let link = inbox_repo::get_plan_link(pool, inbox_item_id)
        .await
        .map_err(db_err_internal)?
        .ok_or_else(|| no_plan_err(inbox_item_id))?;

    let plan_id = link.plan_id;

    // Read the approval the caller recorded; never mint one here.
    let plan_row = plans_repo::get_plan(pool, &plan_id, false).await.map_err(db_err_internal)?;
    let approval_token = plan_row
        .approval_token
        .filter(|t| !t.is_empty())
        .ok_or_else(|| approval_required_err(&plan_id))?;

    // Run the executor (CAS, audit, staleness).
    // The plan listener will catch `plan.applying.completed` and transition the
    // inbox item to `resolved` automatically.
    let resp = crate::plan_apply::apply_plan(pool, bus, &plan_id, &approval_token, None).await?;

    Ok(resp)
}

// ── apply_all_inbox_plans ─────────────────────────────────────────────────────

/// `inbox.plan.apply_all` — apply all `plan_open` inbox items' plans (FR-003a).
///
/// Iterates items in `plan_open` state across roots, applies each plan
/// sequentially. Returns per-plan results. Each action is individually audited
/// by the executor. A plan the caller has not approved is reported as a per-plan
/// `plan.approval_required` error, not applied.
///
/// # Errors
///
/// Returns a `ContractError` only on list-query failure (hard error). Per-plan
/// failures are captured in `results` with their error codes.
pub async fn apply_all_inbox_plans(
    pool: &SqlitePool,
    bus: &EventBus,
) -> Result<InboxApplyAllResponse, ContractError> {
    // Fetch all plan_open items.
    let all_items =
        inbox_repo::list_unacknowledged_across_roots(pool, 500).await.map_err(db_err_internal)?;

    let plan_open_items: Vec<_> =
        all_items.into_iter().filter(|r| r.state == "plan_open").collect();

    let mut results = Vec::new();
    for item in plan_open_items {
        let item_id = item.id.clone();
        match apply_inbox_plan(pool, bus, &item_id).await {
            Ok(resp) => results.push(InboxPlanApplyResult {
                inbox_item_id: item_id,
                plan_id: resp.plan_id,
                state: resp.new_state,
                error: None,
            }),
            Err(e) => results.push(InboxPlanApplyResult {
                inbox_item_id: item_id,
                plan_id: String::new(),
                state: "error".to_owned(),
                error: Some(error_code_str(e.code)),
            }),
        }
    }

    Ok(InboxApplyAllResponse { results })
}

// ── list_open_inbox_plans ─────────────────────────────────────────────────────

/// `inbox.plan.list_open` — return every open plan across all roots (spec 041, US2).
///
/// Fetches all `plan_open` inbox items, loads each item's linked plan header +
/// items, and projects them into the aggregate surface shape so the UI can show
/// every active planned action at once without selecting items one by one.
///
/// Items whose plan link is missing are skipped defensively (an item should not
/// be in `plan_open` without a link, but we never hard-fail the whole surface
/// over a single inconsistent row).
///
/// # Errors
/// Returns `internal.database` if the list query or a plan load fails.
pub async fn list_open_inbox_plans(
    pool: &SqlitePool,
) -> Result<InboxOpenPlansResponse, ContractError> {
    let all_items =
        inbox_repo::list_unacknowledged_across_roots(pool, 500).await.map_err(db_err_internal)?;

    let plan_open_items: Vec<_> =
        all_items.into_iter().filter(|r| r.state == "plan_open").collect();

    let mut plans = Vec::new();
    let mut total_actions: u32 = 0;

    for item in plan_open_items {
        // Resolve the plan link; skip defensively when absent.
        let Some(link) =
            inbox_repo::get_plan_link(pool, &item.id).await.map_err(db_err_internal)?
        else {
            continue;
        };
        let plan_id = link.plan_id;

        // Load the plan header; skip defensively when the row is missing.
        let plan_row = match plans_repo::get_plan(pool, &plan_id, false).await {
            Ok(row) => row,
            Err(persistence_core::DbError::NotFound(_)) => continue,
            Err(other) => return Err(db_err_internal(other)),
        };

        let item_rows =
            plans_repo::list_plan_items(pool, &plan_id).await.map_err(db_err_internal)?;
        let actions = map_plan_actions(item_rows);

        total_actions = total_actions.saturating_add(u32::try_from(actions.len()).unwrap_or(0));

        plans.push(InboxOpenPlan {
            inbox_item_id: item.id,
            item_name: item.relative_path,
            plan_id,
            state: plan_row.state.clone(),
            stale: plan_row.state == "stale",
            actions,
        });
    }

    Ok(InboxOpenPlansResponse { plans, total_actions })
}

// ── apply_selected_inbox_plans ────────────────────────────────────────────────

/// `inbox.plan.apply_selected` — apply a caller-chosen subset of inbox plans
/// (spec 041, US2).
///
/// Selection is plan-level (per inbox item / ingestion group), not per
/// individual action. Iterates only the provided ids; ids that are not in
/// `plan_open` state are reported as a per-item error (`plan.invalid_state`)
/// rather than hard-failing the whole call, mirroring `apply_all_inbox_plans`'
/// partial-failure semantics. An id whose plan carries no approval is reported
/// as `plan.approval_required`, not applied.
///
/// # Errors
/// Returns `internal.database` only if the membership query fails; per-plan
/// errors are captured inside `InboxApplyAllResponse.results`.
pub async fn apply_selected_inbox_plans(
    pool: &SqlitePool,
    bus: &EventBus,
    inbox_item_ids: &[String],
) -> Result<InboxApplyAllResponse, ContractError> {
    // Build the set of currently-`plan_open` item ids so we can validate each
    // requested id without a per-id round trip.
    let all_items =
        inbox_repo::list_unacknowledged_across_roots(pool, 500).await.map_err(db_err_internal)?;
    let plan_open_ids: std::collections::HashSet<String> =
        all_items.into_iter().filter(|r| r.state == "plan_open").map(|r| r.id).collect();

    let mut results = Vec::new();
    for item_id in inbox_item_ids {
        if !plan_open_ids.contains(item_id) {
            results.push(InboxPlanApplyResult {
                inbox_item_id: item_id.clone(),
                plan_id: String::new(),
                state: "error".to_owned(),
                error: Some("plan.invalid_state".to_owned()),
            });
            continue;
        }
        match apply_inbox_plan(pool, bus, item_id).await {
            Ok(resp) => results.push(InboxPlanApplyResult {
                inbox_item_id: item_id.clone(),
                plan_id: resp.plan_id,
                state: resp.new_state,
                error: None,
            }),
            Err(e) => results.push(InboxPlanApplyResult {
                inbox_item_id: item_id.clone(),
                plan_id: String::new(),
                state: "error".to_owned(),
                error: Some(error_code_str(e.code)),
            }),
        }
    }

    Ok(InboxApplyAllResponse { results })
}

// ── cancel_inbox_plan ─────────────────────────────────────────────────────────

/// `inbox.plan.cancel` — discard the linked plan and return the item to `classified`.
///
/// Calls `discard_plan` (emits `plan.discarded` audit event). The plan listener
/// catches the event and transitions the item back to `classified`. If the
/// listener is not yet caught up, we also explicitly reset the state here to
/// ensure immediate consistency (FR-006).
///
/// # Errors
///
/// - `inbox.item.not_found` — item not found.
/// - `inbox.item.no_plan`   — no linked plan.
/// - `plan.not_found`       — plan row missing.
/// - `plan.in_progress`     — plan is currently applying (cannot cancel via this path).
/// - `internal.database`    — DB failure.
pub async fn cancel_inbox_plan(
    pool: &SqlitePool,
    bus: &EventBus,
    inbox_item_id: &str,
) -> Result<InboxPlanCancelResponse, ContractError> {
    // Verify the inbox item exists.
    inbox_repo::get_inbox_item(pool, inbox_item_id).await.map_err(|e| match e {
        persistence_core::DbError::NotFound(_) => {
            db_err_not_found(format!("inbox item {inbox_item_id} not found"))
        }
        other => db_err_internal(other),
    })?;

    // Resolve the linked plan.
    let link = inbox_repo::get_plan_link(pool, inbox_item_id)
        .await
        .map_err(db_err_internal)?
        .ok_or_else(|| no_plan_err(inbox_item_id))?;

    let plan_id = link.plan_id.clone();

    // Discard the plan (emits plan.discarded; the plan listener will handle
    // the inbox item state transition, but we also do it eagerly below).
    crate::plans::discard_plan(pool, bus, &plan_id).await?;

    // Eagerly reset the inbox item and remove the link so the list shows it as
    // unconfirmed immediately (the listener catches up async). The target state
    // is derived from the row's own frame type, not asserted — see
    // `reset_inbox_item_to_unconfirmed` (spec 058 SC-003).
    inbox_repo::reset_inbox_item_to_unconfirmed(pool, inbox_item_id)
        .await
        .map_err(db_err_internal)?;
    inbox_repo::delete_plan_link(pool, inbox_item_id).await.map_err(db_err_internal)?;

    Ok(InboxPlanCancelResponse {
        inbox_item_id: inbox_item_id.to_owned(),
        plan_id,
        state: "discarded".to_owned(),
    })
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
