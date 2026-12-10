// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Crash recovery of filesystem-mutation intents (constitution v1.1.0 §V).
//!
//! Runs after [`super::sweep_crashed_applying_plans`] has flipped crashed
//! `applying` plans to `paused`, at boot and before a crash resume. One caller
//! recovers each crash: it first claims the crash-paused run
//! ([`apply_repo::claim_crash_recovery`]); every other caller stops
//! (astro-plan-2k9bh). The winner probes each non-terminal item exactly as the
//! executor would run it ([`fs_executor::reconcile_item`]) and records:
//!
//! - **Completed** — the exact expected result is on disk; heal the record to
//!   `succeeded`.
//! - **NotStarted** — no effect on disk; the item is (or is reset to)
//!   `pending`, and the executor runs it on resume.
//! - **Ambiguous** — anything else; mark it `failed` with "interrupted:
//!   needs review". That is terminal and not a success: the executor neither
//!   replays nor cancels it, and its files stay as they are.
//! - **Unreadable** — a probe failed (such as permission denied); record
//!   nothing and leave the crash unrecovered, so resume refuses and a later
//!   boot or resume checks again.
//!
//! The claim is then released: recovered, so resume runs what is left, or
//! unrecovered after an error or an unreadable item. No new write-ahead
//! journal is introduced: the intent is the existing plan `applying` state +
//! `plan_apply_runs` row, and the outcome is the existing per-item
//! `plan_items.item_state`.

use camino::Utf8PathBuf;
use domain_core::ids::{new_id, Timestamp};
use sqlx::SqlitePool;

use super::{apply_repo, item_row_to_executor_item, plans_repo, try_build_root_map};
use fs_executor::{reconcile_item, ReconcileVerdict};

/// Outcome of crash recovery, consumed by the unclean-shutdown recovery
/// prompt (kyo7.48).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Items healed to `succeeded` because the filesystem showed the mutation
    /// completed.
    pub healed: usize,
    /// Items left or reset `pending` for the executor to run on resume.
    pub left_for_resume: usize,
    /// Items whose filesystem state could not be read. Nothing was recorded
    /// for them and the crash stays unrecovered.
    pub unreadable: usize,
    /// Ids of plans holding at least one item that needs an explicit user
    /// review: its filesystem state was neither proven done nor not started.
    pub ambiguous_plan_ids: Vec<String>,
}

impl ReconcileReport {
    /// Whether any item requires the user's explicit resume/repair decision.
    #[must_use]
    pub fn needs_user_review(&self) -> bool {
        !self.ambiguous_plan_ids.is_empty()
    }

    fn absorb(&mut self, other: Self) {
        self.healed += other.healed;
        self.left_for_resume += other.left_for_resume;
        self.unreadable += other.unreadable;
        self.ambiguous_plan_ids.extend(other.ambiguous_plan_ids);
    }
}

/// `failure_reason` of an item recovery could not prove done or not started.
pub(super) const NEEDS_REVIEW: &str = "interrupted: needs review";

/// Recover the crashes of `plan_ids` (from [`super::sweep_crashed_applying_plans`])
/// and of every plan still paused by an unrecovered crash, so a boot whose
/// recovery failed is retried on the next boot (astro-plan-2k9bh). A plan whose
/// crash another caller already claimed is left to that caller.
///
/// # Errors
///
/// Returns [`persistence_core::DbError`] on connection failure, including a
/// failed root lookup; that plan's claim is released unrecovered first. A
/// root with no row is not fatal: its items need review.
pub async fn reconcile_crashed_plans(
    pool: &SqlitePool,
    plan_ids: &[String],
) -> Result<ReconcileReport, persistence_core::DbError> {
    let mut ids: std::collections::BTreeSet<String> = plan_ids.iter().cloned().collect();
    ids.extend(apply_repo::list_crash_paused_plans(pool).await?);
    let mut report = ReconcileReport::default();
    for plan_id in &ids {
        let Some(run) = apply_repo::get_active_run(pool, plan_id).await? else { continue };
        if let Some(plan_report) = recover_crash(pool, plan_id, &run.id).await? {
            report.absorb(plan_report);
        }
    }
    Ok(report)
}

/// Claim, recover and release the crash that paused `run_id`. Returns `None`
/// when another caller holds or held the claim: only the winner proceeds.
/// A report with unreadable items leaves the crash unrecovered.
///
/// # Errors
///
/// As [`reconcile_crashed_plans`]. On an error the claim is released back to
/// unrecovered, so the next boot or resume recovers again.
pub(super) async fn recover_crash(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
) -> Result<Option<ReconcileReport>, persistence_core::DbError> {
    if !apply_repo::claim_crash_recovery(pool, plan_id, run_id).await? {
        return Ok(None);
    }
    let result = recover_claimed(pool, plan_id, run_id).await;
    let recovered = result.as_ref().is_ok_and(|report| report.unreadable == 0);
    apply_repo::release_crash_recovery(pool, run_id, recovered).await?;
    result.map(Some)
}

/// Recover `plan_id`'s non-terminal items under a held claim.
async fn recover_claimed(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
) -> Result<ReconcileReport, persistence_core::DbError> {
    let plan_row = plans_repo::get_plan(pool, plan_id, false).await?;
    let items: Vec<_> = plans_repo::list_plan_items(pool, plan_id)
        .await?
        .into_iter()
        .filter(|r| matches!(r.item_state.as_str(), "pending" | "applying"))
        .collect();
    let mut report = ReconcileReport::default();
    if items.is_empty() {
        return Ok(report);
    }

    // Resolve each referenced root once. A lookup ERROR is returned before any
    // item is recorded (astro-plan-2k9bh): an unread root must never make an
    // item fail or succeed.
    let root_ids: Vec<&str> = items
        .iter()
        .flat_map(|i| [i.from_root_id.as_deref(), i.to_root_id.as_deref()])
        .flatten()
        .collect();
    let root_map = try_build_root_map(pool, &root_ids).await?;
    let plan_destination_root = plan_row.destination_root.as_deref().map(Utf8PathBuf::from);

    for row in &items {
        // The executor's own item: same roots, containment and effective
        // action (an archive routed to system trash is a removal).
        let item = item_row_to_executor_item(
            row,
            &root_map,
            &plan_row.destructive_destination,
            plan_destination_root.as_deref(),
        );
        let verdict = reconcile_item(&item);
        let (new_state, failure_reason) = match verdict {
            ReconcileVerdict::Completed => ("succeeded", None),
            ReconcileVerdict::NotStarted if row.item_state == "pending" => {
                report.left_for_resume += 1;
                continue;
            }
            ReconcileVerdict::NotStarted => ("pending", None),
            ReconcileVerdict::Unreadable => {
                report.unreadable += 1;
                continue;
            }
            ReconcileVerdict::Ambiguous => ("failed", Some(NEEDS_REVIEW)),
        };
        let recorded = apply_repo::record_recovery_outcome(
            pool,
            &apply_repo::RecoveryOutcome {
                plan_id,
                run_id,
                item_id: &row.id,
                prior_state: &row.item_state,
                new_state,
                failure_reason,
                at: &Timestamp::now_iso(),
                event_id: &new_id(),
            },
        )
        .await?;
        // Count only what this call wrote.
        if !recorded {
            continue;
        }
        match verdict {
            ReconcileVerdict::Completed => report.healed += 1,
            ReconcileVerdict::NotStarted => report.left_for_resume += 1,
            ReconcileVerdict::Unreadable | ReconcileVerdict::Ambiguous => {}
        }
        if new_state == "failed" && report.ambiguous_plan_ids.is_empty() {
            report.ambiguous_plan_ids.push(plan_id.to_owned());
        }
    }
    Ok(report)
}
