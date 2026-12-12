// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Plan apply use-case orchestration (spec 025).
//!
//! Entry points:
//! - `apply_plan`        — start applying an approved plan (CAS, R-CAS-1, R-Concur-1).
//! - `cancel_plan`       — cancel an in-flight apply (US3).
//! - `pause_plan`        — (internal, called by executor callbacks on pause conditions).
//! - `resume_plan`       — resume a paused run (R-Pause-1).
//! - `skip_plan_item`    — skip a pending item within an active apply (US4).
//! - `retry_plan_item`   — retry a failed item within an active apply (US4).
//! - `get_apply_status`  — fetch current run state + counters.
//!
//! This module wires `crates/fs/executor` (pure filesystem logic) with
//! `crates/persistence/db` (state + audit records) and `crates/audit`
//! (event bus).
//!
//! Constitution §II: apply is gated by approval token; per-item FS CAS check
//! before each mutation (R-FS-1); audit event per state transition (FR-003).

#![allow(clippy::too_many_lines)]

//!
//! Extracted from `app_core` into its own crate (spec 042 / T253 O3b). Its only
//! cross-module dependency was on the now-extracted `app_core_errors` leaf and
//! nothing else in `app_core` references it. `app_core` re-exports this crate at
//! `app_core::plan_apply` so the public surface stays byte-identical.
#![allow(clippy::doc_markdown)] // spec/domain terminology not appropriate for backticks

use audit::bus::EventBus;
use audit::event_bus::{
    PlanApplyingCompleted, PlanApplyingPaused, PlanApplyingResumed, PlanApplyingStarted,
    PlanItemProgress, Source, TOPIC_PLAN_APPLYING_COMPLETED, TOPIC_PLAN_APPLYING_PAUSED,
    TOPIC_PLAN_APPLYING_RESUMED, TOPIC_PLAN_APPLYING_STARTED, TOPIC_PLAN_ITEM_PROGRESS,
};
use audit::{AuditLogEntry, Outcome, Severity};
use camino::{Utf8Path, Utf8PathBuf};
use contracts_core::plan_apply::{
    PlanApplyResponse, PlanApplyStatus, PlanCancelResponse, PlanItemRetryResponse,
    PlanItemSkipResponse, PlanResumeResponse,
};
use contracts_core::{
    error_code::ErrorCode, ContractError, ErrorSeverity, OperationEvent, OperationEventType,
    OperationHandle, OperationId, OperationName, OperationStatus,
};
use domain_core::ids::{new_id, Timestamp};
use domain_core::lifecycle::data_asset::EntityType;
use fs_executor::ops::cas_check::CasSnapshot;
use fs_executor::run::{
    execute_plan, ApplyOutcome, CancellationToken, ExecutorCallbacks, ExecutorItem,
    ExecutorItemAction, ItemProgressEvent, RetryQueue, SkipReservation, SkipSet, TerminalCounts,
};
use persistence_core::DbError;
use persistence_lifecycle::repositories::first_run as first_run_repo;
use persistence_plans::repositories::plan_apply as apply_repo;
use persistence_plans::repositories::plans as plans_repo;
use persistence_targets::repositories::inventory as inventory_repo;
use serde_json::json;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::audit_ids::deterministic_entity_id;
use crate::caches;
use crate::errors::bus_err;
use crate::path_set::PlanPathSet;
use dashmap::DashMap;

// ── Long-operation event sink (spec 042 US16, T240) ───────────────────────────

/// Operation name carried by the long-op contract for plan-apply runs.
pub const OP_NAME_PLAN_APPLY: &str = "plan.apply";

/// Live projection sink for [`OperationEvent`]s emitted by a plan-apply run.
///
/// This is the **live UI projection** of progress (spec 042 US16). It is
/// additive to — and never a replacement for — the durable DB audit trail
/// (`apply_repo::append_event`, constitution §II). The Tauri command supplies
/// a sink that forwards events over a `tauri::ipc::Channel<OperationEvent>`;
/// `app_core` itself stays transport-agnostic (no `tauri` dependency).
///
/// Sends are best-effort and infallible from the caller's perspective: if the
/// webview channel is gone, the closure swallows the error so the run still
/// completes and the audit record is still written.
pub type OperationEventSink = Arc<dyn Fn(OperationEvent) + Send + Sync>;

/// Monotonic per-run sequence + sink wrapper so every emitted event carries a
/// strictly increasing `sequence` (the UI uses it to order/dedupe).
#[derive(Clone)]
struct OpEventEmitter {
    operation_id: OperationId,
    sink: OperationEventSink,
    sequence: Arc<AtomicU64>,
}

impl OpEventEmitter {
    fn new(operation_id: OperationId, sink: OperationEventSink) -> Self {
        Self { operation_id, sink, sequence: Arc::new(AtomicU64::new(0)) }
    }

    /// Build the [`OperationHandle`] for this run at the given status.
    fn handle(&self, status: OperationStatus) -> OperationHandle {
        OperationHandle::new(
            self.operation_id.clone(),
            OperationName(OP_NAME_PLAN_APPLY.to_owned()),
            status,
        )
    }

    /// Emit one event with the next sequence number.
    fn emit(&self, event_type: OperationEventType, payload: serde_json::Value) {
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst);
        let event = OperationEvent::new(self.operation_id.clone(), event_type, sequence, payload);
        (self.sink)(event);
    }
}

// ── Active runs registry ──────────────────────────────────────────────────────

/// Global registry of in-flight plan apply runs.
/// Keyed by `plan_id`; each entry holds the shared control objects.
///
/// Backed by a `DashMap` (concurrent map with internal sharded locking) so the
/// registry can be accessed from sync contexts without holding a `.await` lock.
/// Entries are inserted at apply start and removed by an [`ActiveRunGuard`] RAII
/// guard owned by the executor's background task. Because removal happens in the
/// guard's `Drop`, it runs on every scope exit — completion, cancel, pause, *or*
/// an unwind if `execute_plan` panics (FR-017) — guaranteeing no leaked entries.
static ACTIVE_RUNS: std::sync::OnceLock<Arc<DashMap<String, ActiveRun>>> =
    std::sync::OnceLock::new();

fn active_runs() -> Arc<DashMap<String, ActiveRun>> {
    ACTIVE_RUNS.get_or_init(|| Arc::new(DashMap::new())).clone()
}

/// Each plan's close barrier, kept while any queue segment or Retry of the
/// plan still holds it (review 2119-9). The barrier belongs to the plan: a
/// resumed segment's queue closes through the same barrier as the paused one,
/// so a Retry still holding the paused segment's barrier holds off the
/// resumed segment's final close too.
static CLOSE_BARRIERS: std::sync::Mutex<
    Option<std::collections::HashMap<String, std::sync::Weak<tokio::sync::RwLock<()>>>>,
> = std::sync::Mutex::new(None);

/// The close barrier of `plan_id`, shared with every queue segment and Retry
/// of the plan that still holds it.
fn plan_close_barrier(plan_id: &str) -> fs_executor::run::CloseBarrier {
    let mut guard = CLOSE_BARRIERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let barriers = guard.get_or_insert_with(std::collections::HashMap::new);
    // A dead entry means nothing of the plan holds its barrier any more.
    barriers.retain(|_, barrier| barrier.strong_count() > 0);
    let barrier = barriers.get(plan_id).and_then(std::sync::Weak::upgrade).unwrap_or_else(|| {
        let barrier = fs_executor::run::CloseBarrier::default();
        barriers.insert(plan_id.to_owned(), Arc::downgrade(&barrier));
        barrier
    });
    drop(guard);
    barrier
}

/// A new queue segment for `plan_id`, closing through the plan's barrier.
fn plan_retry_queue(plan_id: &str) -> RetryQueue {
    RetryQueue::with_barrier(plan_close_barrier(plan_id))
}

struct ActiveRun {
    cancel_token: CancellationToken,
    skip_set: SkipSet,
    retry_queue: RetryQueue,
    /// The apply run's id, or [`RECOVERY_RUN_ID`] for boot recovery's entry.
    run_id: String,
    /// The (source ∪ destination ∪ archive) path prefixes this run claims,
    /// compared against pending applies by the FR-017 overlap check
    /// (R-Concur-1).
    path_set: PlanPathSet,
}

/// The `run_id` of the owner entry boot recovery holds while it recovers a
/// plan (`reconcile::recover_crashed_plans`). No executor reads that entry's
/// skip set or retry queue, so Skip and Retry refuse while it is held.
const RECOVERY_RUN_ID: &str = "boot-recovery";

/// The `run_id` of the owner entry a paused plan's cancel holds while it
/// writes (`lifecycle::cancel_plan`). Like boot recovery's entry it is no
/// executor, so resume, Skip and Retry refuse while it is held
/// (astro_plan-x21gg hazard 2).
const CANCEL_RUN_ID: &str = "paused-cancel";

impl ActiveRun {
    /// Whether this entry is boot recovery's, not a live executor's.
    fn is_recovery(&self) -> bool {
        self.run_id == RECOVERY_RUN_ID
    }

    /// The refusal Skip and Retry return while this entry is held by an
    /// operation that is no executor (boot recovery or a paused cancel), or
    /// `None` for a live executor's entry.
    fn holder_refusal(&self, plan_id: &str) -> Option<ContractError> {
        if self.is_recovery() {
            Some(recovery_holds_plan(plan_id))
        } else if self.run_id == CANCEL_RUN_ID {
            Some(cancel_holds_plan(plan_id))
        } else {
            None
        }
    }
}

/// The refusal an operation gets while a paused plan's cancel holds the plan.
/// Nothing was written.
fn cancel_holds_plan(plan_id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::PlanInvalidState,
        format!("plan {plan_id} is being cancelled; nothing was changed"),
        ErrorSeverity::Blocking,
        false,
    )
}

/// The refusal Skip and Retry return while boot recovery holds the plan: the
/// same code a resume gets for a held plan. Nothing was written.
fn recovery_holds_plan(plan_id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::PlanInvalidState,
        format!(
            "boot recovery is still recovering plan {plan_id}; nothing was changed. \
             Wait for it to finish, then resume the plan"
        ),
        ErrorSeverity::Blocking,
        true,
    )
}

/// RAII guard that removes a plan's [`ActiveRun`] entry from the registry on
/// **any** scope exit — normal return, early break, *or* unwind from a panic
/// inside `execute_plan` (spec 042 US12/FR-017, acceptance scenario 2).
///
/// A plain sequential `registry.remove(&plan_id)` after `execute_plan(...)`
/// returns is skipped if `execute_plan` panics, because the unwind jumps past
/// it. The leaked entry then defeats the no-double-apply guard
/// (`check_overlap_and_register`) for that plan id forever. Holding this guard for the
/// duration of `execute_plan` makes removal run during the unwind instead.
///
/// The guard is constructed at the same point the entry is inserted and owned
/// by the spawned task, so its `Drop` is the single removal site for the
/// non-panic outcomes too (Completed / Cancelled / Paused) — removal happens
/// exactly once, regardless of how the task scope exits.
///
/// For those outcomes the task hands the guard to the outcome's `terminal`
/// handler. `handle_completed` and `handle_cancelled` drop it immediately
/// before the write that takes the plan out of `applying`, so their finalizers
/// and item cancels (a project manifest write, view rows) still run under the
/// claim. `handle_paused` drops it on entry: a paused run has no work left to
/// protect, and a skip accepted while it reads the pending items would skew the
/// pause record. Either way a plan that reads finished or paused claims
/// nothing: a plan over the same paths is not refused as overlapping, and a
/// resume or cancel of a paused plan finds no run left to signal
/// (astro-plan-4bk7e).
struct ActiveRunGuard {
    registry: Arc<DashMap<String, ActiveRun>>,
    plan_id: String,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        self.registry.remove(&self.plan_id);
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn db_err(e: DbError) -> ContractError {
    match e {
        DbError::NotFound(msg) => {
            ContractError::new(ErrorCode::PlanNotFound, msg, ErrorSeverity::Blocking, false)
        }
        DbError::CasFailed(msg) => {
            ContractError::new(ErrorCode::PlanInvalidState, msg, ErrorSeverity::Blocking, false)
        }
        // Raised when the plan was reopened and re-approved between the
        // pre-flight token check and the apply CAS. Same contract code as the
        // pre-flight mismatch, so one cause has one failure.
        DbError::ApprovalStale(msg) => {
            ContractError::new(ErrorCode::PlanApprovalStale, msg, ErrorSeverity::Blocking, false)
        }
        other => crate::errors::db_err(other),
    }
}

/// Append the plan-level `prior_state -> new_state` row to `plan_apply_events`.
///
/// The row is Tier 2 (constitution §II, §V): it may lag the plan state it
/// records, and losing it does not undo the transition, so a failed write never
/// fails the caller. It is logged with the plan, run and transition instead,
/// leaving the gap in the audit trail visible (astro-plan-fjhq6).
async fn append_plan_transition(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    prior_state: &str,
    new_state: &str,
    at: &str,
) {
    if let Err(error) = apply_repo::append_event(
        pool,
        &new_id(),
        run_id,
        plan_id,
        None,
        prior_state,
        new_state,
        at,
        None,
        None,
    )
    .await
    {
        tracing::error!(
            plan_id, run_id, prior_state, new_state, %error,
            "plan-level audit row was not written; the transition stands without it"
        );
    }
}

mod apply;
mod callbacks;
mod finalizers;
mod lifecycle;
mod paths;
mod reconcile;
mod terminal;

#[cfg(test)]
mod tests;

pub use apply::apply_plan;
pub use lifecycle::{
    cancel_plan, confirm_plan_destructive_items, get_apply_status, list_crash_interrupted_plans,
    resume_plan, retry_plan_item, skip_plan_item, sweep_crashed_applying_plans,
};
pub(crate) use paths::resolve_root_path;
pub use reconcile::{reconcile_crashed_plans, ReconcileReport};

use apply::{spawn_executor_run, SpawnExecutorParams};
use callbacks::{audit_item_cancelled, log_item_cancelled, PlanApplyCallbacks};
use finalizers::{
    finalize_archive_lifecycle, finalize_calibration_master_archive,
    finalize_calibration_master_restore, finalize_prepared_lifecycle,
    finalize_project_create_manifest, finalize_restore_lifecycle, finalize_view_generation,
    finalize_view_regeneration, finalize_view_removal,
};
use paths::{
    check_overlap_and_register, compute_plan_path_set, item_row_to_executor_item,
    materialization_from_provenance, verify_approval_token,
};
