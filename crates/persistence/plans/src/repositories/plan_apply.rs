// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Repository methods for plan apply runs and events (spec 025).
//!
//! Operates on the `plan_apply_runs` and `plan_apply_events` tables from
//! migration 0015. The `plan_apply_events` table is append-only; no UPDATE
//! or DELETE is permitted (FR-003, SC-001, data-model.md invariants).
//!
//! Apply-side plan-state transitions (`applying`, `paused`, `applied`,
//! `partially_applied`, `failed`, `cancelled`) are also written here; the
//! review-side state transitions live in `plans.rs`.

use domain_core::ids::Timestamp;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};

use persistence_core::{DbError, DbResult};

/// Test fixtures live in `test_support`; re-exported so call sites keep their path.
#[cfg(any(test, feature = "test-fixture"))]
pub use crate::test_support::{latest_item_event, pause_run_with_counts};

// ── Helpers ───────────────────────────────────────────────────────────────────

mod events_queries;
pub use events_queries::*;
mod item_transitions;
pub use item_transitions::*;
mod recovery;
pub use recovery::*;

/// Force the WAL contents into the main database file and fsync it.
///
/// Tier-1 durability escalation (constitution v1.1.0 §V): the connection pool
/// runs `synchronous = NORMAL`, under which a WAL commit is durable only to the
/// WAL file, and the WAL is fsynced at checkpoint — not at every commit. So a
/// power loss between an intent commit and the next automatic checkpoint could
/// rewind the just-committed `applying`/run row while the executor has already
/// begun mutating the filesystem, violating "intent committed before the fs
/// action." Calling `wal_checkpoint(TRUNCATE)` immediately after the intent
/// commit syncs the database file, closing that window with native SQLite
/// durability rather than a userspace write-ahead journal.
///
/// A failed checkpoint (e.g. a reader holding the WAL open) is not fatal: the
/// intent is already committed to the WAL, boot reconciliation is the backstop,
/// and the next automatic checkpoint will sync it. Both callers warn and
/// proceed rather than propagating.
async fn checkpoint_intent(conn: &mut SqliteConnection) -> DbResult<()> {
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(conn).await?;
    Ok(())
}

// ── Row types ─────────────────────────────────────────────────────────────────

/// Row returned from the `plan_apply_runs` table.
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct PlanApplyRunRow {
    pub id: String,
    pub plan_id: String,
    pub approval_token: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub terminal_state: Option<String>,
    pub items_total: i64,
    pub items_applied: i64,
    pub items_failed: i64,
    pub items_skipped: i64,
    pub items_cancelled: i64,
    pub items_pending: i64,
    pub pause_reason: Option<String>,
}

/// Row returned from the `plan_apply_events` table.
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct PlanApplyEventRow {
    pub id: String,
    pub run_id: String,
    pub plan_id: String,
    pub item_id: Option<String>,
    pub prior_state: String,
    pub new_state: String,
    pub at: String,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    pub failure_recoverable: Option<i64>,
    pub rollback_attempted: Option<i64>,
    pub rollback_outcome: Option<String>,
    pub rollback_message: Option<String>,
}

/// Failure detail to store with an event.
#[derive(Clone, Debug)]
pub struct EventFailure<'a> {
    pub code: &'a str,
    pub message: &'a str,
    pub recoverable: bool,
}

/// Rollback detail to store with an event.
#[derive(Clone, Debug)]
pub struct EventRollback<'a> {
    pub attempted: bool,
    pub outcome: &'a str,
    pub message: Option<&'a str>,
}

// ── CAS transition: approved → applying ──────────────────────────────────────

/// Atomically transition a plan from `approved` to `applying` (CAS, R-CAS-1).
/// Creates the `plan_apply_runs` row in the same SQLite transaction.
///
/// Returns the run id on success.
///
/// # Errors
///
/// `approval_token` is part of the CAS predicate, not just the run row. The
/// caller checks the token before loading items and resolving paths; predicating
/// only on state left a window where the plan was reopened, edited and
/// re-approved in between, and the old request then applied the edited plan
/// under a token the reopen had already revoked (constitution II: the applied
/// actions would not be the reviewed ones).
///
/// # Errors
///
/// - `DbError::CasFailed` if the plan state was not `approved` at transition
///   time (concurrent apply race or invalid state).
/// - `DbError::ApprovalStale` if the plan is `approved` under a different token
///   than the one this request holds.
/// - `DbError::NotFound` if the plan does not exist.
/// - `DbError::Database` on connection failure.
pub async fn cas_approved_to_applying(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    approval_token: &str,
    items_total: i64,
    items_pending: i64,
) -> DbResult<()> {
    let now = Timestamp::now_iso();

    // Use a transaction so the CAS + run row insertion are atomic.
    let mut tx = pool.begin().await?;

    // Attempt atomic CAS: update only while the plan is still 'approved' under
    // the token this request was authorised with.
    let rows = sqlx::query(
        "UPDATE plans SET state = 'applying' \
         WHERE id = ? AND state = 'approved' AND approval_token = ?",
    )
    .bind(plan_id)
    .bind(approval_token)
    .execute(&mut *tx)
    .await?;

    if rows.rows_affected() == 0 {
        // Not found, not approved, or approved under another token. Check which.
        let row: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT state, approval_token FROM plans WHERE id = ?")
                .bind(plan_id)
                .fetch_optional(&mut *tx)
                .await?;
        return match row {
            None => Err(DbError::NotFound(format!("plan {plan_id}"))),
            Some((state, _)) if state != "approved" => Err(DbError::CasFailed(format!(
                "plan {plan_id} expected state 'approved', found '{state}'"
            ))),
            Some(_) => Err(DbError::ApprovalStale(format!(
                "plan {plan_id} was re-approved after this apply was authorised"
            ))),
        };
    }

    // Create the mandatory PlanApplyRun row (R-Run-1).
    sqlx::query(
        "INSERT INTO plan_apply_runs \
         (id, plan_id, approval_token, started_at, items_total, items_pending) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(run_id)
    .bind(plan_id)
    .bind(approval_token)
    .bind(&now)
    .bind(items_total)
    .bind(items_pending)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    // Tier-1: sync the just-committed intent before the executor touches the
    // filesystem (see `checkpoint_intent`). Best-effort: a failed checkpoint
    // leaves the intent durable in the WAL, and boot reconciliation is the
    // backstop, so the error is logged and not propagated.
    let mut conn = pool.acquire().await?;
    if let Err(error) = checkpoint_intent(&mut conn).await {
        tracing::warn!(
            plan_id,
            %error,
            "apply-start intent checkpoint failed; intent remains durable in the WAL"
        );
    }

    Ok(())
}

// ── Run state updates ─────────────────────────────────────────────────────────

/// Counters committed on a plan row: `(applied, failed, skipped, cancelled)`.
pub type CommittedCounts = (i64, i64, i64, i64);

/// Transition plan to a terminal state and finalise the run row with the
/// plan's committed counters, in one transaction.
///
/// Every counter change before a terminal write is a SQL delta, so the plan
/// row already holds the counts. Writing counts read earlier would undo a
/// delta another caller committed in between (review 2119-11). Returns the
/// counts it recorded.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn complete_run_committed(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    terminal_state: &str,
) -> DbResult<CommittedCounts> {
    let now = Timestamp::now_iso();
    let mut tx = pool.begin().await?;

    sqlx::query("UPDATE plans SET state = ?, items_pending = 0 WHERE id = ?")
        .bind(terminal_state)
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;

    let counts: CommittedCounts = sqlx::query_as(
        "SELECT items_applied, items_failed, items_skipped, items_cancelled \
         FROM plans WHERE id = ?",
    )
    .bind(plan_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE plan_apply_runs SET \
           ended_at = ?, terminal_state = ?, \
           items_applied = ?, items_failed = ?, items_skipped = ?, \
           items_cancelled = ?, items_pending = 0 \
         WHERE id = ?",
    )
    .bind(&now)
    .bind(terminal_state)
    .bind(counts.0)
    .bind(counts.1)
    .bind(counts.2)
    .bind(counts.3)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(counts)
}

/// Transition plan to terminal state and finalise the run row.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn complete_run(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    terminal_state: &str,
    items_applied: i64,
    items_failed: i64,
    items_skipped: i64,
    items_cancelled: i64,
) -> DbResult<()> {
    let now = Timestamp::now_iso();
    let items_pending = 0i64;

    let mut tx = pool.begin().await?;

    sqlx::query(
        "UPDATE plans SET \
           state = ?, \
           items_applied = ?, items_failed = ?, items_skipped = ?, \
           items_cancelled = ?, items_pending = ? \
         WHERE id = ?",
    )
    .bind(terminal_state)
    .bind(items_applied)
    .bind(items_failed)
    .bind(items_skipped)
    .bind(items_cancelled)
    .bind(items_pending)
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE plan_apply_runs SET \
           ended_at = ?, terminal_state = ?, \
           items_applied = ?, items_failed = ?, items_skipped = ?, \
           items_cancelled = ?, items_pending = 0 \
         WHERE id = ?",
    )
    .bind(&now)
    .bind(terminal_state)
    .bind(items_applied)
    .bind(items_failed)
    .bind(items_skipped)
    .bind(items_cancelled)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// What [`pause_run`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauseOutcome {
    /// The plan moved `applying -> paused`. Carries the committed counters the
    /// run row now records and the count of items still `pending`.
    Paused { counts: CommittedCounts, items_pending: i64 },
    /// The plan was no longer `applying` (for example a Cancel committed
    /// first). Nothing was written; carries the state that won.
    NotApplying(String),
}

/// Pause a run (R-Pause-1) as a compare-and-set: the plan moves to `paused`
/// only while it is still `applying`. A terminal state is final, so a pause
/// that lost the race to Cancel writes nothing (review 2119-12).
///
/// The run row records the plan's committed counters and the item rows still
/// `pending`, both read in the same transaction. Every counter change is a SQL
/// delta on the plan row, so a count read earlier would undo a delta committed
/// in between (see [`complete_run_committed`]).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::NotFound`] if the plan does not exist.
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn pause_run(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    pause_reason: &str,
) -> DbResult<PauseOutcome> {
    let mut tx = pool.begin().await?;

    let rows = sqlx::query("UPDATE plans SET state = 'paused' WHERE id = ? AND state = 'applying'")
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;
    if rows.rows_affected() == 0 {
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
            .bind(plan_id)
            .fetch_optional(&mut *tx)
            .await?;
        return match state {
            None => Err(DbError::NotFound(format!("plan {plan_id}"))),
            Some(s) => Ok(PauseOutcome::NotApplying(s)),
        };
    }

    let counts: CommittedCounts = sqlx::query_as(
        "SELECT items_applied, items_failed, items_skipped, items_cancelled \
         FROM plans WHERE id = ?",
    )
    .bind(plan_id)
    .fetch_one(&mut *tx)
    .await?;
    // Counted from the item rows, not `plans.items_pending`, which lags a skip
    // the run never reached (astro-plan-ajy4v).
    let items_pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_items WHERE plan_id = ? AND item_state = 'pending'",
    )
    .bind(plan_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE plan_apply_runs SET \
           terminal_state = 'paused', pause_reason = ?, \
           items_applied = ?, items_failed = ?, items_skipped = ?, \
           items_cancelled = ?, items_pending = ? \
         WHERE id = ?",
    )
    .bind(pause_reason)
    .bind(counts.0)
    .bind(counts.1)
    .bind(counts.2)
    .bind(counts.3)
    .bind(items_pending)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(PauseOutcome::Paused { counts, items_pending })
}

/// Resume a paused run: transition plan → applying, clear pause state.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::CasFailed`] if plan is not in `paused` state.
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn resume_run(pool: &SqlitePool, plan_id: &str, run_id: &str) -> DbResult<()> {
    let mut tx = pool.begin().await?;

    let rows = sqlx::query("UPDATE plans SET state = 'applying' WHERE id = ? AND state = 'paused'")
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;

    if rows.rows_affected() == 0 {
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
            .bind(plan_id)
            .fetch_optional(&mut *tx)
            .await?;
        return match state {
            None => Err(DbError::NotFound(format!("plan {plan_id}"))),
            Some(s) => Err(DbError::CasFailed(format!(
                "plan {plan_id} expected state 'paused', found '{s}'"
            ))),
        };
    }

    sqlx::query(
        "UPDATE plan_apply_runs SET terminal_state = NULL, pause_reason = NULL WHERE id = ?",
    )
    .bind(run_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    // Tier-1: resume re-enters `applying` and the executor re-runs remaining
    // items, so the same intent-durability guarantee as apply-start applies.
    // Best-effort (see `cas_approved_to_applying`).
    let mut conn = pool.acquire().await?;
    if let Err(error) = checkpoint_intent(&mut conn).await {
        tracing::warn!(
            plan_id,
            run_id,
            %error,
            "resume intent checkpoint failed; intent remains durable in the WAL"
        );
    }

    Ok(())
}

// ── Tests ──────────────────────────────────────────────────────────────────────

/// Test-only failure injection for writes whose failure a test cannot cause
/// from outside (astro_plan-x21gg B2, B6). Keyed by plan id, so parallel tests
/// do not see each other's failures.
#[cfg(any(test, feature = "test-fixture"))]
pub mod test_fail {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};

    /// Where a failure is injected.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Point {
        /// [`super::skip_pending_item`], before its transaction.
        SkipWrite,
        /// [`super::batch_flush_item_states`], before any write.
        BatchFlush,
        /// [`super::cancel_queued_retries`], before its transaction.
        CancelQueuedRetries,
    }

    static FAILS: Mutex<Option<HashMap<(String, Point), u32>>> = Mutex::new(None);

    /// Make the next `times` calls at `point` for `plan_id` fail.
    pub fn fail(plan_id: &str, point: Point, times: u32) {
        FAILS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .insert((plan_id.to_owned(), point), times);
    }

    pub(super) fn take(plan_id: &str, point: Point) -> bool {
        FAILS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .and_then(|m| m.get_mut(&(plan_id.to_owned(), point)))
            .is_some_and(|left| {
                let fail = *left > 0;
                *left = left.saturating_sub(1);
                fail
            })
    }
}

#[cfg(test)]
mod tests;
