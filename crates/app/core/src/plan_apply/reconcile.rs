// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Boot recovery of plan applies the app did not finish (astro_plan-x21gg).
//!
//! Runs once at startup, before any command can reach a plan. For each plan
//! left `applying` it takes the plan's owner entry in `active_runs` (the same
//! one an executor, a resume or a cancel holds), then in one transaction pauses
//! the plan with `pause_reason = 'crash'`, marks every `applying` item `failed`
//! with the `plan_apply.interrupted` code, writes one event per such item and
//! recomputes the counters from the item rows
//! (`apply_repo::recover_crashed_plan`).
//!
//! Recovery reads no path and infers no outcome from the disk. A presence probe
//! cannot tell a finished move from an unrelated file at the destination, a
//! finished delete from an offline volume or an unreadable directory, or a
//! written manifest from another project's marker (review 6 of #2091). So:
//!
//! - a `pending` item never started and stays `pending`; resume runs it, and
//!   the executor's own gates decide it;
//! - an `applying` item may or may not have reached the disk; it is `failed`
//!   and recoverable. A failed item cannot be skipped, so the user resumes the
//!   plan and retries it, or retries the plan's failed items once it has
//!   finished; either way the executor's gates judge it again.
//!
//! Only the executor writes `succeeded`.

use domain_core::ids::Timestamp;
use sqlx::SqlitePool;

use super::{
    apply_repo, check_overlap_and_register, ActiveRun, CancellationToken, PlanPathSet, RetryQueue,
    SkipSet, RECOVERY_RUN_ID,
};

/// What boot recovery did, for the startup log and the unclean-shutdown
/// recovery prompt (kyo7.48).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Always 0: recovery infers no outcome from the disk, so it heals nothing.
    /// Kept so the boot log reads the same fields.
    pub healed: usize,
    /// Items that never started and stay `pending` for resume.
    pub left_for_resume: usize,
    /// Ids of plans holding at least one item recovery marked interrupted, or
    /// a divergence marker from a run that could not save an outcome. Each
    /// needs the user to inspect the affected files before acting.
    pub ambiguous_plan_ids: Vec<String>,
}

impl ReconcileReport {
    /// Whether any item needs the user to resume and retry it.
    #[must_use]
    pub fn needs_user_review(&self) -> bool {
        !self.ambiguous_plan_ids.is_empty()
    }
}

/// Recover every plan left `applying`, one plan at a time, and return the ids
/// of the plans this call recovered.
///
/// A plan that already has an owner in `active_runs` is skipped and logged:
/// something live holds it, and recovery must not write under it. A plan that
/// left `applying` before its transaction is skipped too. Calling this again
/// recovers nothing.
///
/// # Errors
///
/// Returns [`persistence_core::DbError`] when the plan list cannot be read. A
/// failure on one plan is logged and does not stop the others.
pub(super) async fn recover_crashed_plans(
    pool: &SqlitePool,
) -> Result<Vec<String>, persistence_core::DbError> {
    let mut recovered = Vec::new();
    for plan_id in apply_repo::list_applying_plan_ids(pool).await? {
        if recover_one(pool, &plan_id).await {
            recovered.push(plan_id);
        }
    }
    Ok(recovered)
}

/// The owner entry boot recovery holds for a plan. It claims no paths, so it
/// never refuses another plan as overlapping. No executor reads its skip set
/// or retry queue: Skip and Retry see [`RECOVERY_RUN_ID`] and refuse before
/// they write anything. The queue is closed as a second line.
fn recovery_owner() -> ActiveRun {
    let retry_queue = RetryQueue::new();
    retry_queue.close();
    ActiveRun {
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue,
        run_id: RECOVERY_RUN_ID.to_owned(),
        path_set: PlanPathSet::new(),
    }
}

/// Recover one plan under its owner entry. Returns whether this call
/// recovered it; every other outcome is logged.
async fn recover_one(pool: &SqlitePool, plan_id: &str) -> bool {
    let guard = match check_overlap_and_register(plan_id, recovery_owner()) {
        Ok(guard) => guard,
        Err(error) => {
            tracing::warn!(
                plan_id,
                reason = %error.message,
                "boot recovery skipped a plan that already has an owner"
            );
            return false;
        }
    };
    #[cfg(test)]
    test_hook::hold(plan_id, test_hook::Stage::BeforeWrite).await;
    let at = Timestamp::now_iso();
    let recovered = match apply_repo::recover_crashed_plan(pool, plan_id, &at).await {
        Ok(recovered) => recovered,
        Err(error) => {
            tracing::error!(
                plan_id, %error,
                "boot recovery failed for a plan; it stays 'applying' and the next boot retries"
            );
            false
        }
    };
    #[cfg(test)]
    test_hook::hold(plan_id, test_hook::Stage::AfterCommit).await;
    drop(guard);
    recovered
}

/// Report what boot recovery left for each of `plan_ids`: the items still
/// `pending` and the plans with interrupted items. Reads the database only.
///
/// # Errors
///
/// Returns [`persistence_core::DbError`] on connection failure.
pub async fn reconcile_crashed_plans(
    pool: &SqlitePool,
    plan_ids: &[String],
) -> Result<ReconcileReport, persistence_core::DbError> {
    let mut report = ReconcileReport::default();
    for (plan_id, pending, interrupted) in apply_repo::count_recovered_items(pool, plan_ids).await?
    {
        report.left_for_resume += usize::try_from(pending).unwrap_or(0);
        if interrupted > 0 {
            report.ambiguous_plan_ids.push(plan_id);
        }
    }
    // A run that lost an outcome it observed left a divergence marker (GF-15):
    // its saved states may not match the disk, even with no item interrupted.
    for plan_id in apply_repo::plans_with_divergence(pool, plan_ids).await? {
        if !report.ambiguous_plan_ids.contains(&plan_id) {
            report.ambiguous_plan_ids.push(plan_id);
        }
    }
    Ok(report)
}

/// Lets a unit test hold boot recovery while it holds a plan's owner entry:
/// before it writes the recovery, or after the commit and before it drops the
/// entry. Tests use it to show the entry refuses resume, Skip and Retry.
#[cfg(test)]
pub(super) mod test_hook {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use tokio::sync::Semaphore;

    struct Hold {
        held: Semaphore,
        release: Semaphore,
    }

    /// Where in `recover_one` a hold stops recovery.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    pub(in crate::plan_apply) enum Stage {
        /// Owner entry held, recovery not yet written: the plan reads `applying`.
        BeforeWrite,
        /// Recovery committed, owner entry not yet dropped.
        AfterCommit,
        /// `cancel_plan` on a paused plan: owner entry held, nothing written.
        CancelHeld,
        /// `resume_plan`: owner entry registered, plan not yet `applying`.
        ResumeRegistered,
        /// `handle_paused`: the executor's owner entry dropped, `paused` not
        /// yet written: the plan reads `applying` with no owner.
        PauseReleased,
        /// `cancel_plan` on an ownerless `applying` plan: before the reread.
        CancelReread,
        /// `skip_plan_item`: reservation made, skip row not yet written.
        SkipReserved,
        /// `retry_plan_item`: item state checked `failed`, nothing else read.
        RetryChecked,
        /// `retry_plan_item`: item read `failed`, retry UPDATE not yet run.
        RetryRead,
        /// `retry_plan_item`: the close barrier held and the queue seen open,
        /// the retry UPDATE not yet run.
        RetryOpen,
        /// `retry_plan_item`: the `retry_queued` event committed, the id not
        /// yet pushed to the in-memory queue.
        RetryQueued,
    }

    type Key = (String, Stage);

    static HOLDS: Mutex<Option<HashMap<Key, Arc<Hold>>>> = Mutex::new(None);

    fn lookup(key: &Key) -> Option<Arc<Hold>> {
        HOLDS.lock().unwrap_or_else(PoisonError::into_inner).as_ref()?.get(key).cloned()
    }

    pub(in crate::plan_apply) async fn hold(plan_id: &str, stage: Stage) {
        let Some(hold) = lookup(&(plan_id.to_owned(), stage)) else { return };
        hold.held.add_permits(1);
        let released = hold.release.acquire().await;
        if let Ok(permit) = released {
            permit.forget();
        }
    }

    /// Holds recovery of one plan until released or dropped.
    pub(in crate::plan_apply) struct HoldOwner {
        key: Key,
        hold: Arc<Hold>,
    }

    impl HoldOwner {
        /// Holds recovery after its commit, before it drops the owner entry.
        pub(in crate::plan_apply) fn install(plan_id: &str) -> Self {
            Self::install_at(plan_id, Stage::AfterCommit)
        }

        pub(in crate::plan_apply) fn install_at(plan_id: &str, stage: Stage) -> Self {
            let hold = Arc::new(Hold { held: Semaphore::new(0), release: Semaphore::new(0) });
            let key = (plan_id.to_owned(), stage);
            HOLDS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .insert(key.clone(), hold.clone());
            Self { key, hold }
        }

        pub(in crate::plan_apply) async fn wait_held(&self) {
            let permit =
                tokio::time::timeout(std::time::Duration::from_secs(30), self.hold.held.acquire())
                    .await
                    .expect("recovery never reached the hold")
                    .expect("hold semaphore closed");
            permit.forget();
        }

        pub(in crate::plan_apply) fn release(&self) {
            self.hold.release.add_permits(1);
        }

        /// Stop holding new arrivals; a caller already held stays held until
        /// `release`.
        pub(in crate::plan_apply) fn disarm(&self) {
            if let Some(map) = HOLDS.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                map.remove(&self.key);
            }
        }
    }

    impl Drop for HoldOwner {
        fn drop(&mut self) {
            if let Some(map) = HOLDS.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                map.remove(&self.key);
            }
            self.hold.release.close();
        }
    }
}
