// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `approve_plan` (US3).

use audit::bus::EventBus;
use audit::event_bus::{PlanApproved, Source, TOPIC_PLAN_APPROVED};
use camino::Utf8PathBuf;
use contracts_core::lifecycle::PlanState;
use contracts_core::plans::PlanApproveResponse;
use contracts_core::{error_code::ErrorCode, ContractError, ErrorSeverity};
use domain_core::ids::Timestamp;
use fs_executor::ops::cas_check::snapshot_from_metadata;
use persistence_plans::repositories::plans as repo;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::errors::bus_err;

use super::{build_root_map, db_err, parse_plan_state};

// ── approve_plan ──────────────────────────────────────────────────────────────

/// Approve a plan (US3, T025, T026).
///
/// Preconditions:
/// - Plan must be in `ready_for_review` state.
/// - Plan must have at least one item (`plan.items.empty`).
///
/// On success:
/// - Transitions plan to `approved`.
/// - Snapshots per-item FS metadata (`approvedMtime`, `approvedSizeBytes`) — R-FS-1.
/// - Issues an `approvalToken` (HMAC placeholder — real signing is added with spec 025).
/// - Emits a `plan.approved` audit event.
///
/// # Errors
///
/// Returns `ContractError` with code:
/// - `plan.not_found` — no matching plan.
/// - `plan.invalid_state` — plan is not in `ready_for_review`.
/// - `plan.items.empty` — plan has no items.
pub async fn approve_plan(
    pool: &SqlitePool,
    bus: &EventBus,
    plan_id: &str,
    actor: &str,
) -> Result<PlanApproveResponse, ContractError> {
    let row = repo::get_plan(pool, plan_id, false).await.map_err(db_err)?;

    // State precondition: must be ready_for_review.
    let state = parse_plan_state(&row.state)?;
    if state != PlanState::ReadyForReview {
        return Err(ContractError::new(
            ErrorCode::PlanInvalidState,
            format!(
                "plan must be ready_for_review before approval; current state is {:?}",
                row.state
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // Non-empty items invariant.
    if row.items_total == 0 {
        return Err(ContractError::new(
            ErrorCode::PlanItemsEmpty,
            "cannot approve a plan with no items".to_owned(),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // astro-plan-2k9bh: resolve the item roots BEFORE the plan is marked
    // approved. A failed lookup refuses approval.
    let snapshots = compute_item_snapshots(pool, plan_id).await?;

    let approved_at = Timestamp::now_iso();

    // Approval token: HMAC placeholder. Spec 025 will consume and verify this.
    // For now: a stable UUID derived from plan_id + approved_at.
    let approval_token = format!("tok-{}-{}", plan_id, Uuid::new_v4());

    // astro_plan-h1bjk: approval and snapshots commit together. A failed
    // snapshot write fails the approval and leaves the plan `ready_for_review`.
    repo::set_approved_with_snapshots(pool, plan_id, &approved_at, &approval_token, &snapshots)
        .await
        .map_err(db_err)?;

    // Emit audit event (T026, A7).
    bus.publish(
        TOPIC_PLAN_APPROVED,
        Source::User,
        PlanApproved {
            plan_id: plan_id.to_owned(),
            prior_state: row.state.clone(),
            actor: actor.to_owned(),
            approved_at: approved_at.clone(),
        },
    )
    .await
    .map_err(bus_err)?;

    Ok(PlanApproveResponse {
        plan_id: plan_id.to_owned(),
        new_state: "approved".to_owned(),
        approval_token,
        approved_at,
    })
}

/// Per-item FS snapshots (R-FS-1) for a plan, taken from disk now.
///
/// Returns one entry for EVERY item. A stat failure (source gone, or a
/// destination-only item) yields `None` fields; apply refuses that item as
/// stale. An entry per item lets approval overwrite a snapshot left by an
/// earlier approval (astro_plan-h1bjk).
///
/// # Errors
///
/// Returns `ContractError` when the plan's items or their roots cannot be read.
#[doc(hidden)]
pub async fn compute_item_snapshots(
    pool: &SqlitePool,
    plan_id: &str,
) -> Result<Vec<repo::ItemSnapshot>, ContractError> {
    let item_rows = repo::list_plan_items(pool, plan_id).await.map_err(db_err)?;
    let item_refs: Vec<&repo::PlanItemRow> = item_rows.iter().collect();
    let root_map = build_root_map(pool, &item_refs).await?;
    Ok(item_rows
        .iter()
        .map(|item| {
            let snapshot = if item.from_relative_path.is_empty() {
                None
            } else {
                let abs_path = match item.from_root_id.as_deref().and_then(|rid| root_map.get(rid))
                {
                    Some(root) => root.join(&item.from_relative_path),
                    None => Utf8PathBuf::from(&item.from_relative_path),
                };
                snapshot_from_metadata(&abs_path)
            };
            let (approved_mtime, approved_size_bytes) =
                snapshot.map_or((None, None), |s| (s.approved_mtime, s.approved_size_bytes));
            repo::ItemSnapshot { item_id: item.id.clone(), approved_mtime, approved_size_bytes }
        })
        .collect())
}
