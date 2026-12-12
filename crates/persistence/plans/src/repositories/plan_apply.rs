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
/// A paused plan has no executor, so an item it still reads `applying` has no
/// owner: its move may or may not have reached the disk. The same transaction
/// marks each such item interrupted (`failed`), never leaves it for the resumed
/// run to cancel, sets the counters to the item rows (astro_plan-x21gg I5, I7;
/// unconditionally, so counts an older build left stale are corrected, review
/// C-3) and reads the item rows the resumed run starts from. Any failure rolls
/// the whole transaction back, so the plan stays `paused` (review C-1). The
/// intent checkpoint after the commit is best-effort and never fails the call.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::CasFailed`] if plan is not in `paused` state.
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn resume_run(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    at: &str,
) -> DbResult<ResumeOutcome> {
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

    let interrupted = interrupt_applying_items(&mut tx, plan_id, run_id, at).await?;
    recompute_counters(&mut tx, plan_id, run_id).await?;
    let items: Vec<crate::repositories::plans::PlanItemRow> =
        sqlx::query_as("SELECT * FROM plan_items WHERE plan_id = ? ORDER BY item_index ASC")
            .bind(plan_id)
            .fetch_all(&mut *tx)
            .await?;

    tx.commit().await?;

    // Tier-1: resume re-enters `applying` and the executor re-runs remaining
    // items, so the same intent-durability guarantee as apply-start applies.
    // Best-effort (see `cas_approved_to_applying`): the plan already reads
    // `applying`, so an error here must not stop the executor starting.
    checkpoint_after_resume(pool, plan_id, run_id).await;

    Ok(ResumeOutcome { interrupted, items })
}

async fn checkpoint_after_resume(pool: &SqlitePool, plan_id: &str, run_id: &str) {
    let checkpoint = match pool.acquire().await {
        Ok(mut conn) => checkpoint_intent(&mut conn).await,
        Err(error) => Err(DbError::from(error)),
    };
    if let Err(error) = checkpoint {
        tracing::warn!(
            plan_id,
            run_id,
            %error,
            "resume intent checkpoint failed; intent remains durable in the WAL"
        );
    }
}

/// What [`resume_run`] committed.
#[derive(Debug)]
pub struct ResumeOutcome {
    /// Items that read `applying` with no owner, now marked interrupted.
    pub interrupted: Vec<String>,
    /// The plan's item rows as the resume transaction left them.
    pub items: Vec<crate::repositories::plans::PlanItemRow>,
}

// ── Per-item state transitions ────────────────────────────────────────────────

/// Most items of one plan that may read `applying` at once (astro_plan-x21gg
/// §3.2): after a crash at most this many items need review.
pub const CLAIM_LIMIT: i64 = 32;

macro_rules! slot_free {
    () => {
        "(SELECT COUNT(*) FROM plan_items WHERE plan_id = ?2 AND item_state = 'applying') < ?3"
    };
}
macro_rules! latest_event_is {
    ($q:literal) => {
        concat!(
            "(SELECT id FROM plan_apply_events WHERE plan_id = ?2 AND item_id = ?1 \
             ORDER BY rowid DESC LIMIT 1) = ",
            $q
        )
    };
}
macro_rules! retry_queued {
    () => {
        "(SELECT new_state FROM plan_apply_events WHERE plan_id = ?2 AND item_id = ?1 \
         ORDER BY rowid DESC LIMIT 1) = 'retry_queued'"
    };
}

/// Journal that the executor is about to run an item: set it `applying`
/// before any filesystem step. Boot recovery treats an item left `applying` as
/// interrupted, so an item whose outcome never reached the database is held
/// for review instead of run again by resume.
///
/// The row moves from `pending` (the forward pass), or from `failed` when its
/// latest event is a queued retry ([`queue_retry`]); the retry case also
/// moves one count from `items_failed` back to `items_pending`, since the item
/// needs an outcome again. Other counters are unchanged: the outcome flush
/// moves them, and recovery counts `applying` as pending.
///
/// The one claim invariant lives here: the write commits only while fewer than
/// [`CLAIM_LIMIT`] items of the plan read `applying`, so claimed minus settled
/// never exceeds it, whatever failed to flush ([`ItemStart::WindowFull`]).
///
/// A row that cannot move is not touched. When a late Skip has already marked
/// it `skipped` the answer is [`ItemStart::Skipped`]: the item must not run.
/// Any other zero-row result is [`ItemStart::Missed`].
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure; the
/// caller must then not run the item.
pub async fn item_start_applying(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
) -> DbResult<ItemStart> {
    let mut tx = pool.begin().await?;
    let forward = sqlx::query(concat!(
        "UPDATE plan_items SET item_state = 'applying' \
         WHERE id = ?1 AND plan_id = ?2 AND item_state = 'pending' AND ",
        slot_free!()
    ))
    .bind(item_id)
    .bind(plan_id)
    .bind(CLAIM_LIMIT)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let retry = if forward == 1 {
        0
    } else {
        sqlx::query(concat!(
            "UPDATE plan_items SET item_state = 'applying', item_stale = 0, \
             failure_reason = NULL \
             WHERE id = ?1 AND plan_id = ?2 AND item_state = 'failed' AND ",
            retry_queued!(),
            " AND ",
            slot_free!()
        ))
        .bind(item_id)
        .bind(plan_id)
        .bind(CLAIM_LIMIT)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    };
    if retry == 1 {
        // The item needs an outcome again: it counts as pending until its
        // flush (I5), so the flush's pending decrement is right for a retry
        // too (astro_plan-x21gg hazard 8).
        sqlx::query(
            "UPDATE plans SET items_failed = MAX(0, items_failed - 1), \
             items_pending = items_pending + 1 WHERE id = ?",
        )
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;
    }
    if forward == 1 || retry == 1 {
        tx.commit().await?;
        return Ok(ItemStart::Started);
    }
    let state: Option<String> =
        sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ? AND plan_id = ?")
            .bind(item_id)
            .bind(plan_id)
            .fetch_optional(&mut *tx)
            .await?;
    let claimable: bool = sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM plan_items WHERE id = ?1 AND plan_id = ?2 \
           AND (item_state = 'pending' OR (item_state = 'failed' AND ",
        retry_queued!(),
        ")))"
    ))
    .bind(item_id)
    .bind(plan_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(match state.as_deref() {
        Some("skipped") => ItemStart::Skipped,
        _ if claimable => ItemStart::WindowFull,
        other => ItemStart::Missed(other.unwrap_or("missing").to_owned()),
    })
}

/// Result of [`item_start_applying`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemStart {
    /// The row moved to `applying`; the item may touch the disk.
    Started,
    /// A Skip committed first: the row reads `skipped`; the item must not run.
    Skipped,
    /// The row could move, but [`CLAIM_LIMIT`] items already read `applying`.
    WindowFull,
    /// No row moved for another reason (the state found, or `missing`); the
    /// item must not run and the run should pause.
    Missed(String),
    /// A queued retry the drain no longer owns: the row is not `failed`, or
    /// its latest event is not the `retry_queued` event the entry was pushed
    /// under. Nothing moved and nothing is written; the entry is dropped.
    Dropped,
}

/// Claim a queued retry for the drain, as a compare-and-set on the queued
/// event it was pushed under (astro_plan-x21gg review 2119-6 #2): the row moves
/// `failed -> applying` only while it reads `failed` and `queued_event` is
/// still its latest event, under the same claim limit as any item, and the
/// item leaves `items_failed`. The in-memory queue is advisory: a late push of
/// a retry that a Skip already took, or of an attempt that already ran, finds
/// the compare-and-set missed and is [`ItemStart::Dropped`], with no write.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure; the
/// caller must then not run the item.
pub async fn retry_start_applying(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
    queued_event: &str,
) -> DbResult<ItemStart> {
    let mut tx = pool.begin().await?;
    let moved = sqlx::query(concat!(
        "UPDATE plan_items SET item_state = 'applying', item_stale = 0, \
         failure_reason = NULL \
         WHERE id = ?1 AND plan_id = ?2 AND item_state = 'failed' AND ",
        latest_event_is!("?4"),
        " AND ",
        slot_free!()
    ))
    .bind(item_id)
    .bind(plan_id)
    .bind(CLAIM_LIMIT)
    .bind(queued_event)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if moved == 1 {
        // The item needs an outcome again: it counts as pending until its
        // flush (I5), so the flush's pending decrement is right for a retry
        // too (astro_plan-x21gg hazard 8).
        sqlx::query(
            "UPDATE plans SET items_failed = MAX(0, items_failed - 1), \
             items_pending = items_pending + 1 WHERE id = ?",
        )
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(ItemStart::Started);
    }
    let owned: bool = sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM plan_items WHERE id = ?1 AND plan_id = ?2 \
           AND item_state = 'failed' AND ",
        latest_event_is!("?3"),
        ")"
    ))
    .bind(item_id)
    .bind(plan_id)
    .bind(queued_event)
    .fetch_one(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(if owned { ItemStart::WindowFull } else { ItemStart::Dropped })
}

/// An item's row state and its latest `plan_apply_events` row, read in one
/// statement so the two cannot come apart (astro_plan-x21gg review 2119-4 #1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemSnapshot {
    /// `plan_items.item_state`.
    pub state: String,
    /// Id of the latest event: the failure a Retry observes (`None`: none yet).
    pub event_id: Option<String>,
    /// `new_state` of that event; `retry_queued` marks a queued retry.
    pub event_state: Option<String>,
}

impl ItemSnapshot {
    /// The row reads `failed` and its latest event is a queued retry that the
    /// executor has not claimed yet.
    #[must_use]
    pub fn retry_queued(&self) -> bool {
        self.state == "failed" && self.event_state.as_deref() == Some("retry_queued")
    }
}

/// Read [`ItemSnapshot`] for one item; `None` when the plan has no such item.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn item_snapshot(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
) -> DbResult<Option<ItemSnapshot>> {
    let row: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT i.item_state, e.id, e.new_state FROM plan_items i \
         LEFT JOIN plan_apply_events e ON e.rowid = \
           (SELECT rowid FROM plan_apply_events WHERE plan_id = ?2 AND item_id = ?1 \
            ORDER BY rowid DESC LIMIT 1) \
         WHERE i.id = ?1 AND i.plan_id = ?2",
    )
    .bind(item_id)
    .bind(plan_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(state, event_id, event_state)| ItemSnapshot { state, event_id, event_state }))
}

/// Ids of the plan's queued retries the executor never claimed: rows that
/// read `failed` whose latest event is `retry_queued`, each with that event's
/// id, which the drain's claim must match. The in-memory retry
/// queue is only a cache of these; resume re-queues them, so a retry queued
/// when the app stopped still runs (astro_plan-x21gg review 2119-4 #3).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn list_queued_retries(
    pool: &SqlitePool,
    plan_id: &str,
) -> DbResult<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT i.id, e.id FROM plan_items i JOIN plan_apply_events e ON e.rowid = \
           (SELECT rowid FROM plan_apply_events WHERE plan_id = ?1 AND item_id = i.id \
            ORDER BY rowid DESC LIMIT 1) \
         WHERE i.plan_id = ?1 AND i.item_state = 'failed' AND e.new_state = 'retry_queued' \
         ORDER BY i.item_index ASC",
    )
    .bind(plan_id)
    .fetch_all(pool)
    .await?)
}

/// Record a Retry of a `failed` item as a `failed -> retry_queued` event, as
/// a compare-and-set on the failure the caller observed: the write commits only
/// while the row reads `failed` and `observed` is still its latest event, and
/// that event is an actual failure outcome (`failed`, `refused` or `stale`,
/// the events a flush writes for a `failed` row). A queued retry, a skip or
/// any other event is not a failure to retry, and a `None` observation never
/// matches (astro_plan-x21gg review 2119-5 #2).
/// Returns the new `retry_queued` event's id, which the drain's claim
/// ([`retry_start_applying`]) and a Skip ([`skip_queued_retry`]) must match;
/// `None`, writing nothing, otherwise. So two Retry calls for one
/// failure queue at most one attempt, and a fresh failure can be retried again
/// (astro_plan-x21gg B4).
///
/// The row stays `failed`: the executor claims it when it runs the retry
/// ([`item_start_applying`]), under the same claim limit as any item (B5).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn queue_retry(
    pool: &SqlitePool,
    run_id: &str,
    plan_id: &str,
    item_id: &str,
    observed: Option<&str>,
    at: &str,
) -> DbResult<Option<String>> {
    let event_id = domain_core::ids::new_id();
    let rows = sqlx::query(
        "INSERT INTO plan_apply_events (id, run_id, plan_id, item_id, prior_state, new_state, at) \
         SELECT ?1, ?2, ?3, ?4, 'failed', 'retry_queued', ?5 \
         WHERE EXISTS (SELECT 1 FROM plan_items \
                       WHERE id = ?4 AND plan_id = ?3 AND item_state = 'failed') \
           AND ?6 IS NOT NULL \
           AND (SELECT CASE WHEN new_state IN ('failed', 'refused', 'stale') THEN id END \
                FROM plan_apply_events WHERE plan_id = ?3 AND item_id = ?4 \
                ORDER BY rowid DESC LIMIT 1) = ?6",
    )
    .bind(&event_id)
    .bind(run_id)
    .bind(plan_id)
    .bind(item_id)
    .bind(at)
    .bind(observed)
    .execute(pool)
    .await?
    .rows_affected();
    Ok((rows == 1).then_some(event_id))
}

/// Close a queued retry that never ran: append `retry_queued -> failed` with
/// `failure` only while the row reads `failed` and its latest event is that
/// queued retry (`queued_event`, or any `retry_queued` event when the entry
/// carries none). Returns `false`, writing nothing, otherwise: closing a run
/// never writes a `failed` event on a row a Skip or an attempt already took
/// (astro_plan-x21gg review 2119-6 #2).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn close_queued_retry(
    pool: &SqlitePool,
    run_id: &str,
    plan_id: &str,
    item_id: &str,
    queued_event: Option<&str>,
    at: &str,
    failure: &EventFailure<'_>,
) -> DbResult<bool> {
    let rows = sqlx::query(
        "INSERT INTO plan_apply_events (id, run_id, plan_id, item_id, prior_state, new_state, at, \
          failure_code, failure_message, failure_recoverable) \
         SELECT ?3, ?4, ?2, ?1, 'retry_queued', 'failed', ?5, ?6, ?7, ?8 \
         WHERE EXISTS (SELECT 1 FROM plan_items \
                       WHERE id = ?1 AND plan_id = ?2 AND item_state = 'failed') \
           AND (SELECT CASE WHEN new_state = 'retry_queued' THEN id END \
                FROM plan_apply_events WHERE plan_id = ?2 AND item_id = ?1 \
                ORDER BY rowid DESC LIMIT 1) = COALESCE(?9, \
               (SELECT id FROM plan_apply_events WHERE plan_id = ?2 AND item_id = ?1 \
                ORDER BY rowid DESC LIMIT 1))",
    )
    .bind(item_id)
    .bind(plan_id)
    .bind(domain_core::ids::new_id())
    .bind(run_id)
    .bind(at)
    .bind(failure.code)
    .bind(failure.message)
    .bind(i64::from(failure.recoverable))
    .bind(queued_event)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(rows == 1)
}

/// Cancel every queued retry of a plan, for a Cancel: a queued retry is
/// pending work (review 2119-10). One transaction appends `retry_queued ->
/// cancelled` as a compare-and-set on each live `retry_queued` event, moves
/// the row `failed -> cancelled`, and moves one count from `items_failed` to
/// `items_cancelled` per item. It then checks that the plan has no
/// `retry_queued` left and commits only if so.
///
/// Returns the cancelled item ids, for their audit rows.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure, and
/// [`persistence_core::DbError::CasFailed`] when a queued retry is still
/// live after the settlement; nothing is written then.
pub async fn cancel_queued_retries(
    pool: &SqlitePool,
    run_id: &str,
    plan_id: &str,
    at: &str,
) -> DbResult<Vec<String>> {
    const QUEUED: &str =
        "SELECT i.id, e.id FROM plan_items i JOIN plan_apply_events e ON e.rowid = \
           (SELECT rowid FROM plan_apply_events WHERE plan_id = ?1 AND item_id = i.id \
            ORDER BY rowid DESC LIMIT 1) \
         WHERE i.plan_id = ?1 AND i.item_state = 'failed' AND e.new_state = 'retry_queued' \
         ORDER BY i.item_index ASC";
    #[cfg(any(test, feature = "test-fixture"))]
    if test_fail::take(plan_id, test_fail::Point::CancelQueuedRetries) {
        return Err(sqlx::Error::PoolTimedOut.into());
    }
    let mut tx = pool.begin().await?;
    let queued: Vec<(String, String)> =
        sqlx::query_as(QUEUED).bind(plan_id).fetch_all(&mut *tx).await?;
    let mut cancelled = Vec::with_capacity(queued.len());
    for (item_id, queued_event) in queued {
        let event = sqlx::query(concat!(
            "INSERT INTO plan_apply_events (id, run_id, plan_id, item_id, prior_state, new_state, at) \
             SELECT ?3, ?4, ?2, ?1, 'retry_queued', 'cancelled', ?5 \
             WHERE EXISTS (SELECT 1 FROM plan_items \
                           WHERE id = ?1 AND plan_id = ?2 AND item_state = 'failed') AND ",
            latest_event_is!("?6")
        ))
        .bind(&item_id)
        .bind(plan_id)
        .bind(domain_core::ids::new_id())
        .bind(run_id)
        .bind(at)
        .bind(&queued_event)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if event != 1 {
            continue;
        }
        let moved = sqlx::query(
            "UPDATE plan_items SET item_state = 'cancelled' \
             WHERE id = ? AND plan_id = ? AND item_state = 'failed'",
        )
        .bind(&item_id)
        .bind(plan_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if moved == 1 {
            cancelled.push(item_id);
        }
    }
    if !cancelled.is_empty() {
        let n = i64::try_from(cancelled.len()).unwrap_or(i64::MAX);
        sqlx::query(
            "UPDATE plans SET items_failed = MAX(0, items_failed - ?1), \
             items_cancelled = items_cancelled + ?1 WHERE id = ?2",
        )
        .bind(n)
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;
    }
    let left: Vec<(String, String)> =
        sqlx::query_as(QUEUED).bind(plan_id).fetch_all(&mut *tx).await?;
    if !left.is_empty() {
        tx.rollback().await?;
        return Err(persistence_core::DbError::CasFailed(format!(
            "plan {plan_id} still has {} queued retries after cancelling them",
            left.len()
        )));
    }
    tx.commit().await?;
    Ok(cancelled)
}

/// List the IDs of all `pending` items for a plan.
///
/// Used to emit per-item audit rows before batch-cancelling (FR-005, T021).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn list_pending_items(pool: &SqlitePool, plan_id: &str) -> DbResult<Vec<String>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM plan_items WHERE plan_id = ? AND item_state = 'pending' ORDER BY item_index ASC",
    )
    .bind(plan_id)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

/// Record a user's skip of one `pending` item, as a compare-and-set on
/// `pending`. A queued retry is skipped by [`skip_queued_retry`] instead.
/// `still_current` runs inside the transaction after the UPDATE and
/// before the commit; on `false` nothing is written. The caller passes its run
/// generation's check there, so a Skip held across a pause and resume cannot
/// mark a row the new run claimed (astro_plan-x21gg R3). A Skip that loses to
/// the executor's start journal ([`item_start_applying`]) finds the row
/// `applying` and changes nothing.
///
/// Plan counters move with the row in the same transaction: one item off
/// `items_pending`, one onto `items_skipped` (astro_plan-x21gg I5). The live
/// executor's skip branch later flushes a `skipped` outcome for the same item;
/// `batch_flush_item_states` counts only rows it changes, so that flush adds
/// nothing (astro-plan-ajy4v).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn skip_pending_item(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
    still_current: impl FnOnce() -> bool + Send,
) -> DbResult<SkipWrite> {
    #[cfg(any(test, feature = "test-fixture"))]
    if test_fail::take(plan_id, test_fail::Point::SkipWrite) {
        return Err(sqlx::Error::PoolTimedOut.into());
    }
    let mut tx = pool.begin().await?;
    let rows = sqlx::query(
        "UPDATE plan_items SET item_state = 'skipped' \
         WHERE id = ? AND plan_id = ? AND item_state = 'pending'",
    )
    .bind(item_id)
    .bind(plan_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if rows != 1 {
        tx.rollback().await?;
        return Ok(SkipWrite::NotEligible);
    }
    sqlx::query(
        "UPDATE plans SET items_pending = MAX(0, items_pending - 1), \
         items_skipped = items_skipped + 1 WHERE id = ?",
    )
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;
    // The UPDATE holds the write lock, so no other writer (a pause, a resume,
    // a new run's claim) can commit until this tx ends: the check below and
    // the commit see the same run.
    if !still_current() {
        tx.rollback().await?;
        return Ok(SkipWrite::Stale);
    }
    tx.commit().await?;
    Ok(SkipWrite::Skipped)
}

/// Skip a queued retry the executor has not claimed, in one transaction that
/// owns the whole `failed -> skipped` move (astro_plan-x21gg review 2119-5):
/// append `retry_queued -> skipped` only while the row reads `failed` and its
/// latest event is the exact queued retry the caller read (`queued_event`,
/// review 2119-6 #1), mark the row `skipped`, and move one
/// count from `items_failed` to `items_skipped`; `items_pending` is
/// unchanged, since the item was never pending. Once the executor has
/// claimed the retry ([`item_start_applying`]) the row reads `applying`, the
/// compare-and-set misses, and the answer is [`SkipWrite::NotEligible`]. So
/// does a Skip whose retry the drain claimed and a later Retry replaced: that
/// newer retry stays queued.
/// `still_current` is checked as in [`skip_pending_item`].
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn skip_queued_retry(
    pool: &SqlitePool,
    run_id: &str,
    plan_id: &str,
    item_id: &str,
    queued_event: &str,
    still_current: impl FnOnce() -> bool + Send,
) -> DbResult<SkipWrite> {
    #[cfg(any(test, feature = "test-fixture"))]
    if test_fail::take(plan_id, test_fail::Point::SkipWrite) {
        return Err(sqlx::Error::PoolTimedOut.into());
    }
    let mut tx = pool.begin().await?;
    let queued = sqlx::query(concat!(
        "INSERT INTO plan_apply_events (id, run_id, plan_id, item_id, prior_state, new_state, at) \
         SELECT ?3, ?4, ?2, ?1, 'retry_queued', 'skipped', ?5 \
         WHERE EXISTS (SELECT 1 FROM plan_items \
                       WHERE id = ?1 AND plan_id = ?2 AND item_state = 'failed') AND ",
        retry_queued!(),
        " AND ",
        latest_event_is!("?6")
    ))
    .bind(item_id)
    .bind(plan_id)
    .bind(domain_core::ids::new_id())
    .bind(run_id)
    .bind(domain_core::ids::Timestamp::now_iso())
    .bind(queued_event)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let moved = if queued == 1 {
        sqlx::query(
            "UPDATE plan_items SET item_state = 'skipped' \
             WHERE id = ? AND plan_id = ? AND item_state = 'failed'",
        )
        .bind(item_id)
        .bind(plan_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        0
    };
    if moved != 1 {
        tx.rollback().await?;
        return Ok(SkipWrite::NotEligible);
    }
    sqlx::query(
        "UPDATE plans SET items_failed = MAX(0, items_failed - 1), \
         items_skipped = items_skipped + 1 WHERE id = ?",
    )
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;
    if !still_current() {
        tx.rollback().await?;
        return Ok(SkipWrite::Stale);
    }
    tx.commit().await?;
    Ok(SkipWrite::Skipped)
}

/// What [`skip_pending_item`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipWrite {
    /// The `skipped` row is committed.
    Skipped,
    /// The row was no longer `pending`; nothing changed.
    NotEligible,
    /// The caller's run ended before the commit; nothing changed.
    Stale,
}

/// Batch-transition all `pending` items to `cancelled`; update plan counters.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn batch_cancel_pending_items(pool: &SqlitePool, plan_id: &str) -> DbResult<i64> {
    let mut tx = pool.begin().await?;

    let rows = sqlx::query(
        "UPDATE plan_items SET item_state = 'cancelled' \
         WHERE plan_id = ? AND item_state = 'pending'",
    )
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;

    let cancelled_count = i64::try_from(rows.rows_affected()).unwrap_or(i64::MAX);

    if cancelled_count > 0 {
        sqlx::query(
            "UPDATE plans SET \
             items_cancelled = items_cancelled + ?, \
             items_pending = 0 \
             WHERE id = ?",
        )
        .bind(cancelled_count)
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(cancelled_count)
}

/// Cancel any items left in `applying` when a run ends `Cancelled`.
///
/// Under normal forward-loop execution no item is ever `applying` when
/// `fs_executor::run::execute_plan` returns `Cancelled` — cancellation is
/// checked strictly *between* items, so an item picked up for real always
/// runs to a terminal state first. The one exception is a mid-run retry
/// (`retry_plan_item`): it flips the DB row `failed -> applying` and queues
/// the id *eagerly*, independent of whether the executor's retry-drain loop
/// ever actually re-executes it before observing cancellation. Such an item
/// is invisible to [`batch_cancel_pending_items`] (which only targets
/// `pending`) and would otherwise stay `applying` forever with no terminal
/// audit record (review fix for issues #742/#575 follow-up). Returns the
/// cancelled item ids so the caller can emit a per-item audit row for each.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn cancel_orphaned_applying_items(
    pool: &SqlitePool,
    plan_id: &str,
) -> DbResult<Vec<String>> {
    let mut tx = pool.begin().await?;

    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM plan_items WHERE plan_id = ? AND item_state = 'applying' \
         ORDER BY item_index ASC",
    )
    .bind(plan_id)
    .fetch_all(&mut *tx)
    .await?;

    if !ids.is_empty() {
        sqlx::query(
            "UPDATE plan_items SET item_state = 'cancelled' \
             WHERE plan_id = ? AND item_state = 'applying'",
        )
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;

        let cancelled_count = i64::try_from(ids.len()).unwrap_or(i64::MAX);
        sqlx::query("UPDATE plans SET items_cancelled = items_cancelled + ? WHERE id = ?")
            .bind(cancelled_count)
            .bind(plan_id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(ids)
}

// ── Audit event writes ────────────────────────────────────────────────────────

/// Append an audit event row (append-only; no UPDATE/DELETE allowed).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
#[allow(clippy::too_many_arguments)]
pub async fn append_event(
    pool: &SqlitePool,
    event_id: &str,
    run_id: &str,
    plan_id: &str,
    item_id: Option<&str>,
    prior_state: &str,
    new_state: &str,
    at: &str,
    failure: Option<&EventFailure<'_>>,
    rollback: Option<&EventRollback<'_>>,
) -> DbResult<()> {
    let (fc, fm, fr) = failure.map_or((None, None, None), |f| {
        (Some(f.code), Some(f.message), Some(i64::from(f.recoverable)))
    });

    let (ra, ro, rm) = rollback
        .map_or((None, None, None), |r| (Some(i64::from(r.attempted)), Some(r.outcome), r.message));

    sqlx::query(
        "INSERT INTO plan_apply_events \
         (id, run_id, plan_id, item_id, prior_state, new_state, at, \
          failure_code, failure_message, failure_recoverable, \
          rollback_attempted, rollback_outcome, rollback_message) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(event_id)
    .bind(run_id)
    .bind(plan_id)
    .bind(item_id)
    .bind(prior_state)
    .bind(new_state)
    .bind(at)
    .bind(fc)
    .bind(fm)
    .bind(fr)
    .bind(ra)
    .bind(ro)
    .bind(rm)
    .execute(pool)
    .await?;

    Ok(())
}

// ── Queries ───────────────────────────────────────────────────────────────────

/// Fetch the most recent active (paused or applying) run for a plan.
///
/// Returns `None` if no run is in-progress.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn get_active_run(pool: &SqlitePool, plan_id: &str) -> DbResult<Option<PlanApplyRunRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM plan_apply_runs \
         WHERE plan_id = ? AND (terminal_state IS NULL OR terminal_state = 'paused') \
         ORDER BY started_at DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(pool)
    .await?)
}

/// Fetch the plan item whose CAS mismatch most recently triggered a pause
/// (`item_state = 'failed'`, `item_stale = 1`).
///
/// The executor halts immediately on the first item that trips a pause
/// condition (R-Pause-1), so the highest `item_index` among stale items is
/// the one that caused the *current* pause. `resume_plan` re-probes this
/// item's source path before allowing `paused -> applying` (spec 025
/// T048/T049/T050).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn get_last_stale_item(
    pool: &SqlitePool,
    plan_id: &str,
) -> DbResult<Option<crate::repositories::plans::PlanItemRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM plan_items WHERE plan_id = ? AND item_stale = 1 \
         ORDER BY item_index DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(pool)
    .await?)
}

/// Fetch the plan item whose failure reason most recently began with
/// `code_prefix` (e.g. `"volume.unavailable"`, `"disk.full"`).
///
/// Same "highest `item_index` among matching failures = the item that
/// caused the current pause" reasoning as [`get_last_stale_item`].
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn get_last_item_with_failure_prefix(
    pool: &SqlitePool,
    plan_id: &str,
    code_prefix: &str,
) -> DbResult<Option<crate::repositories::plans::PlanItemRow>> {
    let pattern = format!("{code_prefix}%");
    Ok(sqlx::query_as(
        "SELECT * FROM plan_items WHERE plan_id = ? AND item_state = 'failed' \
         AND failure_reason LIKE ? ORDER BY item_index DESC LIMIT 1",
    )
    .bind(plan_id)
    .bind(pattern)
    .fetch_optional(pool)
    .await?)
}

// ── Batch item flush (group-commit writer) ────────────────────────────────────

/// One item's terminal state to persist in a flush batch.
#[derive(Clone, Debug)]
pub struct BatchItemState<'a> {
    pub item_id: &'a str,
    /// Terminal state: `succeeded`, `failed`, `skipped`, or `refused`
    /// (refused persists as `failed`).
    pub new_state: &'a str,
    /// Failure reason text, if any.
    pub failure_reason: Option<&'a str>,
    /// Whether this is a CAS stale failure (sets `item_stale = 1`).
    /// Required so `get_last_stale_item` (used by `revalidate_pause_condition`)
    /// can find the triggering item after a flush-batched stale transition.
    pub is_stale: bool,
}

/// Persist a batch of item terminal-state transitions in one transaction
/// connection.
///
/// Issues one UPDATE per item in `states`, then one aggregated plans-counter
/// UPDATE. Callers open the transaction, call this, write audit and event rows
/// on the same connection, and commit — achieving one fsync per flush window.
///
/// `delta_applied`, `delta_failed`, `delta_skipped` are the net counter
/// changes for this batch.
///
/// A row that is already terminal is left as it is (I3). A skip cannot land
/// on an item the executor has started: the start is journaled in the DB
/// ([`item_start_applying`]) and in memory, where the Skip command's
/// reservation races it atomically (`SkipSet::try_skip`), so an executor
/// outcome never has a skip to override (astro_plan-x21gg).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn batch_flush_item_states(
    conn: &mut SqliteConnection,
    plan_id: &str,
    states: &[BatchItemState<'_>],
    mut delta_applied: i64,
    mut delta_failed: i64,
    mut delta_skipped: i64,
) -> DbResult<()> {
    if states.is_empty() {
        return Ok(());
    }
    #[cfg(any(test, feature = "test-fixture"))]
    if test_fail::take(plan_id, test_fail::Point::BatchFlush) {
        return Err(sqlx::Error::PoolTimedOut.into());
    }

    for item in states {
        // A terminal row is never overwritten (astro_plan-x21gg I3): boot
        // recovery may have marked an item interrupted, and a late flush must
        // not turn that into an outcome the executor did not record under the
        // current owner. A row left unchanged takes its outcome off the
        // caller's deltas.
        // 'refused' and 'stale' have no distinct item_state CHECK values —
        // both persist as 'failed'; item_stale=1 distinguishes stale items.
        let db_state =
            if matches!(item.new_state, "refused" | "stale") { "failed" } else { item.new_state };
        // item_stale=1 is load-bearing: get_last_stale_item (used by
        // revalidate_pause_condition for "item.stale" pauses) queries
        // WHERE item_stale=1; omitting this flag makes stale-paused plans
        // skip source re-validation on resume.
        let stale_flag = i64::from(item.is_stale);
        let changed = sqlx::query(
            "UPDATE plan_items SET item_state = ?, failure_reason = ?, item_stale = ? \
             WHERE id = ? AND item_state IN ('pending', 'applying')",
        )
        .bind(db_state)
        .bind(item.failure_reason)
        .bind(stale_flag)
        .bind(item.item_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        // The executor's own `skipped` outcome lands on the row the Skip
        // command already wrote and counted, which is expected. Anything else
        // is a stale flush onto a terminal row. Either way the row did not
        // move, so its outcome is not counted: the counters follow the rows
        // (astro_plan-x21gg I5).
        if changed == 0 {
            if db_state == "skipped" {
                delta_skipped = (delta_skipped - 1).max(0);
                continue;
            }
            tracing::warn!(
                item_id = item.item_id,
                new_state = db_state,
                "flush found the item already terminal; row left unchanged"
            );
            let delta =
                if db_state == "succeeded" { &mut delta_applied } else { &mut delta_failed };
            *delta = (*delta - 1).max(0);
        }
    }

    // One aggregated counter statement for the whole batch. Every changed row
    // left `pending` or `applying`, both counted in `items_pending` (a retry's
    // claim adds it back, [`item_start_applying`]), so each takes one off.
    let delta_pending = delta_applied + delta_failed + delta_skipped;
    sqlx::query(
        "UPDATE plans SET \
           items_applied = items_applied + ?, \
           items_failed  = items_failed  + ?, \
           items_skipped = items_skipped + ?, \
           items_pending = MAX(0, items_pending - ?) \
         WHERE id = ?",
    )
    .bind(delta_applied)
    .bind(delta_failed)
    .bind(delta_skipped)
    .bind(delta_pending)
    .bind(plan_id)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

/// Append a `plan_apply_events` row on an existing connection (for use inside
/// a group-commit transaction).
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
#[allow(clippy::too_many_arguments)]
pub async fn append_event_conn(
    conn: &mut SqliteConnection,
    event_id: &str,
    run_id: &str,
    plan_id: &str,
    item_id: Option<&str>,
    prior_state: &str,
    new_state: &str,
    at: &str,
    failure: Option<&EventFailure<'_>>,
    rollback: Option<&EventRollback<'_>>,
) -> DbResult<()> {
    let (fc, fm, fr) = failure.map_or((None, None, None), |f| {
        (Some(f.code), Some(f.message), Some(i64::from(f.recoverable)))
    });

    let (ra, ro, rm) = rollback
        .map_or((None, None, None), |r| (Some(i64::from(r.attempted)), Some(r.outcome), r.message));

    sqlx::query(
        "INSERT INTO plan_apply_events \
         (id, run_id, plan_id, item_id, prior_state, new_state, at, \
          failure_code, failure_message, failure_recoverable, \
          rollback_attempted, rollback_outcome, rollback_message) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(event_id)
    .bind(run_id)
    .bind(plan_id)
    .bind(item_id)
    .bind(prior_state)
    .bind(new_state)
    .bind(at)
    .bind(fc)
    .bind(fm)
    .bind(fr)
    .bind(ra)
    .bind(ro)
    .bind(rm)
    .execute(conn)
    .await?;

    Ok(())
}

// ── Boot crash recovery ───────────────────────────────────────────────────────

/// `failure_reason` prefix and event failure code of an item that was
/// `applying` when the app stopped (astro_plan-x21gg). Such an item may or may
/// not have reached the filesystem, so recovery records neither outcome: it is
/// `failed` and recoverable. The stored reason tells the user only what is
/// true and safe after a restart: the outcome is unknown, so inspect the
/// affected files before taking further action. It promises no Resume or
/// Retry action, because the desktop overlay cannot offer them for a paused
/// plan after a restart (follow-up bead). The backend still supports both
/// paths, and the executor judges any retried item with its own gates.
pub const INTERRUPTED_CODE: &str = "plan_apply.interrupted";

/// Stored `failure_reason` and event message of an interrupted item. It names
/// no action the desktop UI cannot offer.
pub const INTERRUPTED_REASON: &str =
    "plan_apply.interrupted: the app stopped while this item was in progress, so it may or \
     may not have been applied; inspect the affected files before taking any further action";

/// Ids of the plans left `applying`: the candidates for boot recovery.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn list_applying_plan_ids(pool: &SqlitePool) -> DbResult<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT id FROM plans WHERE state = 'applying' ORDER BY id ASC")
        .fetch_all(pool)
        .await?)
}

/// Recover one crashed plan in one transaction: pause it with
/// `pause_reason = 'crash'`, mark every `applying` item `failed` with the
/// [`INTERRUPTED_CODE`] reason and one event each, and recompute the plan and
/// run counters from the item rows.
///
/// Reads no path and writes no `succeeded`: an outcome is never inferred from
/// the filesystem. `pending` items never started and stay `pending` for
/// resume. The caller must own the plan (its `active_runs` entry) for the call.
///
/// Returns `false`, writing nothing, when the plan is no longer `applying`, so
/// a second call is a no-op. After the commit it checkpoints the WAL, as
/// `resume_run` does.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure; the
/// transaction is then rolled back whole.
pub async fn recover_crashed_plan(pool: &SqlitePool, plan_id: &str, at: &str) -> DbResult<bool> {
    let mut tx = pool.begin().await?;

    let paused =
        sqlx::query("UPDATE plans SET state = 'paused' WHERE id = ? AND state = 'applying'")
            .bind(plan_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if paused == 0 {
        return Ok(false);
    }

    // The open run links the item events. A plan with no run row still
    // records its events; the run linkage is then empty, as before.
    let run_id: String = sqlx::query_scalar(
        "SELECT id FROM plan_apply_runs WHERE plan_id = ? \
         AND (terminal_state IS NULL OR terminal_state = 'applying') \
         ORDER BY started_at DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or_default();
    sqlx::query(
        "UPDATE plan_apply_runs SET terminal_state = 'paused', pause_reason = 'crash' \
         WHERE plan_id = ? AND (terminal_state IS NULL OR terminal_state = 'applying')",
    )
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;

    interrupt_applying_items(&mut tx, plan_id, &run_id, at).await?;
    recompute_counters(&mut tx, plan_id, &run_id).await?;
    tx.commit().await?;

    checkpoint_after_recovery(pool, plan_id).await;
    Ok(true)
}

/// Make a committed recovery durable before any command reaches the plan.
/// Best-effort, as for resume: the transaction is in the WAL either way, so a
/// failure here must not report the committed recovery as failed.
async fn checkpoint_after_recovery(pool: &SqlitePool, plan_id: &str) {
    let mut conn = match pool.acquire().await {
        Ok(conn) => conn,
        Err(error) => {
            tracing::warn!(
                %error,
                plan_id,
                "boot recovery checkpoint skipped; the recovery remains durable in the WAL"
            );
            return;
        }
    };
    if let Err(error) = checkpoint_intent(&mut conn).await {
        tracing::warn!(
            %error,
            plan_id,
            "boot recovery checkpoint failed; the recovery remains durable in the WAL"
        );
    }
}

/// Settle the item rows of a paused plan's cancel in one transaction: every
/// `pending` item is `cancelled`, every item still `applying` is marked
/// interrupted (`failed`) with one event each, and the plan's and run's
/// counters are set to the item rows. A paused plan has no executor, so an
/// `applying` item has no owner: its move may or may not have reached the
/// disk, and it is never recorded `cancelled` (astro_plan-x21gg I7). No reader
/// sees, and no failure leaves, a count the rows do not hold (I5).
///
/// Returns `(cancelled, interrupted)` item ids, in item order.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure; the
/// transaction is then rolled back whole.
pub async fn cancel_paused_items(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    at: &str,
) -> DbResult<(Vec<String>, Vec<String>)> {
    let mut tx = pool.begin().await?;
    let cancelled: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM plan_items WHERE plan_id = ? AND item_state = 'pending' \
         ORDER BY item_index ASC",
    )
    .bind(plan_id)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE plan_items SET item_state = 'cancelled' \
         WHERE plan_id = ? AND item_state = 'pending'",
    )
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;
    #[cfg(any(test, feature = "test-fixture"))]
    if test_fail::take(plan_id, test_fail::Point::PausedCancelInterrupt) {
        return Err(sqlx::Error::PoolTimedOut.into());
    }
    let interrupted = interrupt_applying_items(&mut tx, plan_id, run_id, at).await?;
    recompute_counters(&mut tx, plan_id, run_id).await?;
    tx.commit().await?;
    Ok((cancelled, interrupted))
}

/// Mark every `applying` item of `plan_id` interrupted, with one event each.
async fn interrupt_applying_items(
    conn: &mut SqliteConnection,
    plan_id: &str,
    run_id: &str,
    at: &str,
) -> DbResult<Vec<String>> {
    let interrupted: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM plan_items WHERE plan_id = ? AND item_state = 'applying' \
         ORDER BY item_index ASC",
    )
    .bind(plan_id)
    .fetch_all(&mut *conn)
    .await?;
    let failure =
        EventFailure { code: INTERRUPTED_CODE, message: INTERRUPTED_REASON, recoverable: true };
    for item_id in &interrupted {
        sqlx::query(
            "UPDATE plan_items SET item_state = 'failed', failure_reason = ?, item_stale = 0 \
             WHERE id = ? AND item_state = 'applying'",
        )
        .bind(INTERRUPTED_REASON)
        .bind(item_id)
        .execute(&mut *conn)
        .await?;
        append_event_conn(
            conn,
            &domain_core::ids::new_id(),
            run_id,
            plan_id,
            Some(item_id),
            "applying",
            "failed",
            at,
            Some(&failure),
            None,
        )
        .await?;
    }

    Ok(interrupted)
}

/// Set the plan's counters, and its run's, to the counts of its item rows.
/// `items_pending` counts `pending` and `applying` items: both still need an
/// outcome.
async fn recompute_counters(
    conn: &mut SqliteConnection,
    plan_id: &str,
    run_id: &str,
) -> DbResult<()> {
    macro_rules! counts_from_items {
        () => {
            "items_applied = (SELECT COUNT(*) FROM plan_items \
                 WHERE plan_id = ?1 AND item_state = 'succeeded'), \
             items_failed = (SELECT COUNT(*) FROM plan_items \
                 WHERE plan_id = ?1 AND item_state = 'failed'), \
             items_skipped = (SELECT COUNT(*) FROM plan_items \
                 WHERE plan_id = ?1 AND item_state = 'skipped'), \
             items_cancelled = (SELECT COUNT(*) FROM plan_items \
                 WHERE plan_id = ?1 AND item_state = 'cancelled'), \
             items_pending = (SELECT COUNT(*) FROM plan_items \
                 WHERE plan_id = ?1 AND item_state IN ('pending', 'applying'))"
        };
    }
    sqlx::query(concat!("UPDATE plans SET ", counts_from_items!(), " WHERE id = ?1"))
        .bind(plan_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(concat!("UPDATE plan_apply_runs SET ", counts_from_items!(), " WHERE id = ?2"))
        .bind(plan_id)
        .bind(run_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Per plan, the items boot recovery left `pending` and the items it marked
/// interrupted: `(plan_id, pending, interrupted)`, for the recovery report.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn count_recovered_items(
    pool: &SqlitePool,
    plan_ids: &[String],
) -> DbResult<Vec<(String, i64, i64)>> {
    if plan_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(
        "SELECT plan_id, \
                SUM(item_state = 'pending'), \
                SUM(item_state = 'failed' AND failure_reason LIKE ?) \
         FROM plan_items WHERE plan_id IN (SELECT value FROM json_each(?)) \
         GROUP BY plan_id ORDER BY plan_id ASC",
    )
    .bind(format!("{INTERRUPTED_CODE}%"))
    .bind(serde_json::to_string(plan_ids).unwrap_or_default())
    .fetch_all(pool)
    .await?)
}

/// Of `plan_ids`, the plans with a `plan_item.persist_divergence` audit
/// marker: a run that could not save an outcome it observed (GF-15). Their
/// saved item states may not match the disk, so they need the user's review.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn plans_with_divergence(
    pool: &SqlitePool,
    plan_ids: &[String],
) -> DbResult<Vec<String>> {
    if plan_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT json_extract(payload, '$.planId') FROM audit_log_entry \
         WHERE trigger = 'plan_item.persist_divergence' \
           AND json_extract(payload, '$.planId') IN (SELECT value FROM json_each(?)) \
         ORDER BY 1 ASC",
    )
    .bind(serde_json::to_string(plan_ids).unwrap_or_default())
    .fetch_all(pool)
    .await?)
}

/// List the plan ids interrupted by an unclean shutdown, for the recovery
/// prompt. A plan qualifies when it is still `applying` (boot recovery has not
/// yet reached it) or already `paused` with `pause_reason = 'crash'` (it has).
/// This is order-independent with respect to the async boot recovery, so the
/// recovery command returns the same set whether it is queried before or after
/// recovery completes.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn list_crash_interrupted_plans(pool: &SqlitePool) -> DbResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT p.id FROM plans p \
         WHERE p.state = 'applying' \
            OR (p.state = 'paused' AND EXISTS ( \
                 SELECT 1 FROM plan_apply_runs r \
                 WHERE r.plan_id = p.id AND r.pause_reason = 'crash')) \
         ORDER BY p.id ASC",
    )
    .fetch_all(pool)
    .await?)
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
        /// [`super::cancel_paused_items`], after its `pending` rows are
        /// cancelled and before its `applying` rows are marked interrupted.
        PausedCancelInterrupt,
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
mod tests {
    use super::*;
    use crate::repositories::plans as plans_repo;
    use persistence_core::Database;

    async fn setup_with_approved_plan(db: &Database, plan_id: &str, item_count: usize) {
        plans_repo::insert_plan(
            db.pool(),
            &plans_repo::InsertPlan {
                id: plan_id,
                title: "Test",
                origin: "cleanup",
                origin_path: None,
                plan_type: "cleanup",
                destructive_destination: "archive",
                parent_plan_id: None,
                total_bytes_required: 0,
            },
        )
        .await
        .unwrap();

        for i in 0..item_count {
            plans_repo::insert_plan_item(
                db.pool(),
                &plans_repo::InsertPlanItem {
                    id: &format!("{plan_id}-item-{i}"),
                    plan_id,
                    item_index: i64::try_from(i + 1).unwrap(),
                    name: "file.fits",
                    action: "move",
                    from_root_id: None,
                    from_relative_path: "raw/file.fits",
                    to_root_id: None,
                    to_relative_path: "archive/file.fits",
                    reason: "test",
                    protection: "normal",
                    linked_entity: None,
                    provenance_json: None,
                    archive_path: None,
                    source_id: None,
                    category: None,
                },
            )
            .await
            .unwrap();
        }

        plans_repo::update_plan_state(db.pool(), plan_id, "ready_for_review").await.unwrap();
        plans_repo::set_approved(db.pool(), plan_id, "2026-06-01T00:00:00Z", "test-token")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn cas_approved_to_applying_happy_path() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p1", 2).await;

        cas_approved_to_applying(db.pool(), "p1", "run-1", "test-token", 2, 2).await.unwrap();

        let plan = plans_repo::get_plan(db.pool(), "p1", false).await.unwrap();
        assert_eq!(plan.state, "applying");

        let run = get_active_run(db.pool(), "p1").await.unwrap().expect("run should exist");
        assert_eq!(run.plan_id, "p1");
        assert_eq!(run.items_total, 2);
    }

    /// The apply CAS is bound to the token the request was authorised with, not
    /// just to `state = 'approved'`.
    ///
    /// `apply_plan` checks the token, then loads items and resolves paths. A
    /// reopen plus re-approval inside that window leaves the plan `approved`
    /// again under a new token, so a state-only CAS let the older request apply
    /// the edited plan under the revoked one.
    #[tokio::test]
    async fn cas_rejects_a_token_revoked_by_a_reopen() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-revoked", 1).await;

        // The plan is reopened, edited, and approved again under a new token.
        plans_repo::set_reopened(db.pool(), "p-revoked").await.unwrap();
        plans_repo::update_plan_state(db.pool(), "p-revoked", "ready_for_review").await.unwrap();
        plans_repo::set_approved(db.pool(), "p-revoked", "2026-06-02T00:00:00Z", "token-2")
            .await
            .unwrap();

        let err = cas_approved_to_applying(db.pool(), "p-revoked", "run-old", "test-token", 1, 1)
            .await
            .unwrap_err();
        assert!(matches!(err, DbError::ApprovalStale(_)), "got {err:?}");

        // The plan is untouched: still awaiting an apply under the live token.
        let plan = plans_repo::get_plan(db.pool(), "p-revoked", false).await.unwrap();
        assert_eq!(plan.state, "approved");
        assert!(get_active_run(db.pool(), "p-revoked").await.unwrap().is_none());

        // And the live token still works.
        cas_approved_to_applying(db.pool(), "p-revoked", "run-new", "token-2", 1, 1).await.unwrap();
    }

    /// A wrong state is still reported as a lost CAS, not as a stale token: the
    /// two map to different contract codes, and only the state case is retryable
    /// by re-reading the plan.
    #[tokio::test]
    async fn cas_reports_a_wrong_state_separately_from_a_stale_token() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-state", 1).await;
        plans_repo::update_plan_state(db.pool(), "p-state", "applying").await.unwrap();

        let err = cas_approved_to_applying(db.pool(), "p-state", "run-s", "test-token", 1, 1)
            .await
            .unwrap_err();
        assert!(matches!(err, DbError::CasFailed(_)), "got {err:?}");
    }

    /// Spec 025 T025: a rollback attempt is durably recorded on the
    /// `plan_apply_events` row, not just reported in memory.
    ///
    /// The executor only attempts a rollback on the cross-volume
    /// copy-then-delete path (`crates/fs/executor/src/ops/move_op.rs`), whose
    /// failure injection is private to that crate, so this asserts the audit
    /// write itself: the three `rollback_*` columns round-trip the outcome that
    /// `plan_apply::callbacks` passes down when `rollback_attempted` is set.
    #[tokio::test]
    async fn append_event_persists_rollback_attempt() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-rollback", 1).await;
        cas_approved_to_applying(db.pool(), "p-rollback", "run-rb", "test-token", 1, 1)
            .await
            .unwrap();

        let failure = EventFailure {
            code: "copy_succeeded_delete_failed_rollback_failed",
            message: "delete of source failed after copy; rollback also failed",
            recoverable: false,
        };
        let rollback = EventRollback {
            attempted: true,
            outcome: "failed",
            message: Some("could not remove the copied destination file"),
        };

        append_event(
            db.pool(),
            "ev-rb-1",
            "run-rb",
            "p-rollback",
            Some("p-rollback-item-0"),
            "applying",
            "failed",
            "2026-06-01T00:00:01Z",
            Some(&failure),
            Some(&rollback),
        )
        .await
        .unwrap();

        let (attempted, outcome, message): (Option<i64>, Option<String>, Option<String>) =
            sqlx::query_as(
                "SELECT rollback_attempted, rollback_outcome, rollback_message \
                 FROM plan_apply_events WHERE id = ?",
            )
            .bind("ev-rb-1")
            .fetch_one(db.pool())
            .await
            .unwrap();

        assert_eq!(attempted, Some(1), "rollback_attempted must persist as true");
        assert_eq!(outcome.as_deref(), Some("failed"));
        assert_eq!(message.as_deref(), Some("could not remove the copied destination file"));
    }

    /// A non-rollback event leaves all three `rollback_*` columns NULL, so a
    /// reader can distinguish "no rollback was needed" from "rollback failed".
    #[tokio::test]
    async fn append_event_without_rollback_leaves_columns_null() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-norb", 1).await;
        cas_approved_to_applying(db.pool(), "p-norb", "run-norb", "test-token", 1, 1)
            .await
            .unwrap();

        append_event(
            db.pool(),
            "ev-norb-1",
            "run-norb",
            "p-norb",
            Some("p-norb-item-0"),
            "applying",
            "applied",
            "2026-06-01T00:00:01Z",
            None,
            None,
        )
        .await
        .unwrap();

        let (attempted, outcome, message): (Option<i64>, Option<String>, Option<String>) =
            sqlx::query_as(
                "SELECT rollback_attempted, rollback_outcome, rollback_message \
                 FROM plan_apply_events WHERE id = ?",
            )
            .bind("ev-norb-1")
            .fetch_one(db.pool())
            .await
            .unwrap();

        assert_eq!(attempted, None);
        assert_eq!(outcome, None);
        assert_eq!(message, None);
    }

    #[tokio::test]
    async fn cas_fails_if_not_approved() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        plans_repo::insert_plan(
            db.pool(),
            &plans_repo::InsertPlan {
                id: "p2",
                title: "Test",
                origin: "cleanup",
                origin_path: None,
                plan_type: "cleanup",
                destructive_destination: "archive",
                parent_plan_id: None,
                total_bytes_required: 0,
            },
        )
        .await
        .unwrap();

        let err = cas_approved_to_applying(db.pool(), "p2", "run-x", "test-token", 0, 0)
            .await
            .unwrap_err();
        assert!(matches!(err, DbError::CasFailed(_)), "expected CasFailed, got {err:?}");
    }

    /// I3: a flush onto a row that is already terminal changes no row. PR-A
    /// let an outcome overwrite a late `skipped`; the start claim makes that
    /// skip impossible, so the row is kept (astro_plan-x21gg PR-B).
    #[tokio::test]
    async fn stale_flush_after_terminal_changes_no_row() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-ls", 2).await;
        cas_approved_to_applying(db.pool(), "p-ls", "run-ls", "test-token", 2, 2).await.unwrap();
        assert_eq!(
            skip_pending_item(db.pool(), "p-ls", "p-ls-item-0", || true).await.unwrap(),
            SkipWrite::Skipped
        );
        sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = 'p-ls-item-1'")
            .execute(db.pool())
            .await
            .unwrap();

        let mut conn = db.pool().acquire().await.unwrap();
        batch_flush_item_states(
            &mut conn,
            "p-ls",
            &[
                BatchItemState {
                    item_id: "p-ls-item-0",
                    new_state: "succeeded",
                    failure_reason: None,
                    is_stale: false,
                },
                BatchItemState {
                    item_id: "p-ls-item-1",
                    new_state: "succeeded",
                    failure_reason: None,
                    is_stale: false,
                },
            ],
            2,
            0,
            0,
        )
        .await
        .unwrap();
        drop(conn);

        let items = plans_repo::list_plan_items(db.pool(), "p-ls").await.unwrap();
        assert_eq!(items[0].item_state, "skipped", "a terminal skip is never overwritten");
        assert_eq!(items[1].item_state, "failed", "a terminal failure is never overwritten");
    }

    async fn set_state(db: &Database, item_id: &str, state: &str) {
        sqlx::query("UPDATE plan_items SET item_state = ? WHERE id = ?")
            .bind(state)
            .bind(item_id)
            .execute(db.pool())
            .await
            .unwrap();
    }

    async fn applying(db: &Database, plan_id: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM plan_items WHERE plan_id = ? AND item_state = 'applying'",
        )
        .bind(plan_id)
        .fetch_one(db.pool())
        .await
        .unwrap()
    }

    /// Record a failure event for `item_id` and mark it failed.
    async fn fail_item(db: &Database, plan_id: &str, run_id: &str, item_id: &str, id: &str) {
        set_state(db, item_id, "failed").await;
        append_event(
            db.pool(),
            id,
            run_id,
            plan_id,
            Some(item_id),
            "applying",
            "failed",
            "2026-12-11T00:00:00Z",
            None,
            None,
        )
        .await
        .unwrap();
    }

    /// B5: no start, forward or retry, takes the applying count past the
    /// limit, however many outcomes are still unsaved.
    #[tokio::test]
    async fn start_journal_never_exceeds_the_claim_limit() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-cl", 40).await;
        cas_approved_to_applying(db.pool(), "p-cl", "run-cl", "test-token", 40, 40).await.unwrap();
        fail_item(&db, "p-cl", "run-cl", "p-cl-item-39", "ev-f1").await;
        assert!(queue_retry(db.pool(), "run-cl", "p-cl", "p-cl-item-39", Some("ev-f1"), "t")
            .await
            .unwrap()
            .is_some());

        for i in 0..32 {
            let id = format!("p-cl-item-{i}");
            assert_eq!(
                item_start_applying(db.pool(), "p-cl", &id).await.unwrap(),
                ItemStart::Started
            );
        }
        assert_eq!(applying(&db, "p-cl").await, CLAIM_LIMIT);
        assert_eq!(
            item_start_applying(db.pool(), "p-cl", "p-cl-item-32").await.unwrap(),
            ItemStart::WindowFull
        );
        assert_eq!(
            item_start_applying(db.pool(), "p-cl", "p-cl-item-39").await.unwrap(),
            ItemStart::WindowFull,
            "a queued retry waits for a slot too"
        );
        assert_eq!(applying(&db, "p-cl").await, CLAIM_LIMIT);

        // One outcome settles: one slot frees, and the retry takes it.
        set_state(&db, "p-cl-item-0", "succeeded").await;
        assert_eq!(
            item_start_applying(db.pool(), "p-cl", "p-cl-item-39").await.unwrap(),
            ItemStart::Started
        );
        assert_eq!(applying(&db, "p-cl").await, CLAIM_LIMIT);
    }

    /// B4: two Retry calls that observed one failure queue one attempt; a
    /// caller holding an older failure loses to a newer one, which a fresh
    /// Retry may queue.
    #[tokio::test]
    async fn retry_is_a_cas_on_the_observed_failure() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-rq", 1).await;
        cas_approved_to_applying(db.pool(), "p-rq", "run-rq", "test-token", 1, 1).await.unwrap();
        let item = "p-rq-item-0";
        fail_item(&db, "p-rq", "run-rq", item, "ev-f1").await;

        let a = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
        let b = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
        assert!(queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&a), "t")
            .await
            .unwrap()
            .is_some());
        assert!(
            queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&b), "t").await.unwrap().is_none(),
            "the second Retry of the same failure must lose"
        );
        let after = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
        assert!(
            queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&after), "t")
                .await
                .unwrap()
                .is_none(),
            "a queued retry is not a failure to retry"
        );

        // A's attempt runs and fails again.
        assert_eq!(item_start_applying(db.pool(), "p-rq", item).await.unwrap(), ItemStart::Started);
        fail_item(&db, "p-rq", "run-rq", item, "ev-f2").await;
        assert!(
            queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&b), "t").await.unwrap().is_none(),
            "a Retry of the old failure must lose to the new one"
        );
        let fresh = latest_item_event(db.pool(), "p-rq", item).await.unwrap().unwrap();
        assert!(queue_retry(db.pool(), "run-rq", "p-rq", item, Some(&fresh), "t")
            .await
            .unwrap()
            .is_some());
        let queued: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ? AND new_state = 'retry_queued'",
        )
        .bind(item)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(queued, 2, "one attempt per observed failure");
    }

    /// Review 2119-5 #2: only a failure outcome is a failure to retry.
    /// `refused` and `stale` rows stay eligible; a skip event or no event at
    /// all never matches.
    #[tokio::test]
    async fn retry_matches_only_a_failure_outcome() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-rf", 4).await;
        cas_approved_to_applying(db.pool(), "p-rf", "run-rf", "test-token", 4, 4).await.unwrap();
        for (i, outcome) in [(0, "refused"), (1, "stale"), (2, "skipped")] {
            let item = format!("p-rf-item-{i}");
            set_state(&db, &item, "failed").await;
            let id = format!("ev-{i}");
            append_event(
                db.pool(),
                &id,
                "run-rf",
                "p-rf",
                Some(&item),
                "applying",
                outcome,
                "t",
                None,
                None,
            )
            .await
            .unwrap();
            let queued = queue_retry(db.pool(), "run-rf", "p-rf", &item, Some(&id), "t")
                .await
                .unwrap()
                .is_some();
            assert_eq!(queued, outcome != "skipped", "{outcome}");
        }
        set_state(&db, "p-rf-item-3", "failed").await;
        assert!(
            queue_retry(db.pool(), "run-rf", "p-rf", "p-rf-item-3", None, "t")
                .await
                .unwrap()
                .is_none(),
            "no event: nothing observed, nothing to retry"
        );
    }

    /// Review 2119-6: the drain, a Skip and a run's close all match the exact
    /// queued event. A stale event is dropped with no write; the current one
    /// is claimed, skipped or closed once.
    #[tokio::test]
    async fn queued_retry_writes_match_the_exact_queued_event() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p-qe", 1).await;
        cas_approved_to_applying(db.pool(), "p-qe", "run-qe", "test-token", 1, 1).await.unwrap();
        let item = "p-qe-item-0";
        let events = || async {
            let n: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ?")
                    .bind(item)
                    .fetch_one(db.pool())
                    .await
                    .unwrap();
            n
        };
        fail_item(&db, "p-qe", "run-qe", item, "ev-f1").await;
        let a = queue_retry(db.pool(), "run-qe", "p-qe", item, Some("ev-f1"), "t")
            .await
            .unwrap()
            .unwrap();
        // A is claimed and fails; B is queued.
        assert_eq!(
            retry_start_applying(db.pool(), "p-qe", item, &a).await.unwrap(),
            ItemStart::Started
        );
        fail_item(&db, "p-qe", "run-qe", item, "ev-f2").await;
        let b = queue_retry(db.pool(), "run-qe", "p-qe", item, Some("ev-f2"), "t")
            .await
            .unwrap()
            .unwrap();
        let before = events().await;

        // Everything bound to A misses and writes nothing.
        assert_eq!(
            retry_start_applying(db.pool(), "p-qe", item, &a).await.unwrap(),
            ItemStart::Dropped
        );
        assert_eq!(
            skip_queued_retry(db.pool(), "run-qe", "p-qe", item, &a, || true).await.unwrap(),
            SkipWrite::NotEligible
        );
        let failure = EventFailure { code: "c", message: "m", recoverable: true };
        assert!(!close_queued_retry(db.pool(), "run-qe", "p-qe", item, Some(&a), "t", &failure)
            .await
            .unwrap());
        assert_eq!(events().await, before);

        // B is skipped; then nothing bound to B, or to no event, writes.
        assert_eq!(
            skip_queued_retry(db.pool(), "run-qe", "p-qe", item, &b, || true).await.unwrap(),
            SkipWrite::Skipped
        );
        let skipped = events().await;
        assert_eq!(
            retry_start_applying(db.pool(), "p-qe", item, &b).await.unwrap(),
            ItemStart::Dropped
        );
        for queued in [Some(b.as_str()), None] {
            assert!(!close_queued_retry(db.pool(), "run-qe", "p-qe", item, queued, "t", &failure)
                .await
                .unwrap());
        }
        assert_eq!(events().await, skipped, "no failed event on the skipped row");
    }

    #[tokio::test]
    async fn item_state_transitions() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p3", 1).await;
        cas_approved_to_applying(db.pool(), "p3", "run-3", "test-token", 1, 1).await.unwrap();

        // Batch path: pending → succeeded in one flush (no applying intermediate).
        let mut conn = db.pool().acquire().await.unwrap();
        batch_flush_item_states(
            &mut conn,
            "p3",
            &[BatchItemState {
                item_id: "p3-item-0",
                new_state: "succeeded",
                failure_reason: None,
                is_stale: false,
            }],
            1,
            0,
            0,
        )
        .await
        .unwrap();

        let items = plans_repo::list_plan_items(db.pool(), "p3").await.unwrap();
        assert_eq!(items[0].item_state, "succeeded");

        let plan = plans_repo::get_plan(db.pool(), "p3", false).await.unwrap();
        assert_eq!(plan.items_applied, 1);
    }

    #[tokio::test]
    async fn batch_cancel_pending_items_test() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p4", 3).await;
        cas_approved_to_applying(db.pool(), "p4", "run-4", "test-token", 3, 3).await.unwrap();

        // Apply first item via batch path.
        let mut conn = db.pool().acquire().await.unwrap();
        batch_flush_item_states(
            &mut conn,
            "p4",
            &[BatchItemState {
                item_id: "p4-item-0",
                new_state: "succeeded",
                failure_reason: None,
                is_stale: false,
            }],
            1,
            0,
            0,
        )
        .await
        .unwrap();

        // Cancel remaining 2.
        let cancelled = batch_cancel_pending_items(db.pool(), "p4").await.unwrap();
        assert_eq!(cancelled, 2);

        let plan = plans_repo::get_plan(db.pool(), "p4", false).await.unwrap();
        assert_eq!(plan.items_cancelled, 2);
        assert_eq!(plan.items_pending, 0);
    }

    #[tokio::test]
    async fn recover_crashed_plan_pauses_and_interrupts_applying_items() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "pc1", 3).await;
        cas_approved_to_applying(db.pool(), "pc1", "run-c1", "test-token", 3, 3).await.unwrap();
        sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = 'pc1-item-0'")
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(list_applying_plan_ids(db.pool()).await.unwrap(), vec!["pc1".to_owned()]);

        assert!(recover_crashed_plan(db.pool(), "pc1", "2026-12-11T00:00:00Z").await.unwrap());

        let plan = plans_repo::get_plan(db.pool(), "pc1", false).await.unwrap();
        assert_eq!(plan.state, "paused", "crash-applying plan must become paused");
        assert_eq!((plan.items_failed, plan.items_pending, plan.items_applied), (1, 2, 0));
        let run = get_active_run(db.pool(), "pc1").await.unwrap().expect("run should exist");
        assert_eq!(run.terminal_state, Some("paused".to_owned()));
        assert_eq!(run.pause_reason, Some("crash".to_owned()));
        assert_eq!((run.items_failed, run.items_pending), (1, 2));

        let (state, reason): (String, Option<String>) = sqlx::query_as(
            "SELECT item_state, failure_reason FROM plan_items WHERE id = 'pc1-item-0'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(state, "failed");
        assert!(reason.unwrap().starts_with(INTERRUPTED_CODE));
        let events: Vec<(String, String, String, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT item_id, prior_state, new_state, failure_code, failure_recoverable \
             FROM plan_apply_events WHERE plan_id = 'pc1'",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(
            events,
            vec![(
                "pc1-item-0".to_owned(),
                "applying".to_owned(),
                "failed".to_owned(),
                Some(INTERRUPTED_CODE.to_owned()),
                Some(1)
            )]
        );
        assert_eq!(
            count_recovered_items(db.pool(), &["pc1".to_owned()]).await.unwrap(),
            vec![("pc1".to_owned(), 2, 1)]
        );

        // A second call finds the plan paused and writes nothing.
        assert!(!recover_crashed_plan(db.pool(), "pc1", "2026-12-11T00:00:01Z").await.unwrap());
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn recovery_ignores_already_paused_and_terminal_plans() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        // A plan in 'paused' state should not be affected.
        setup_with_approved_plan(&db, "pp1", 1).await;
        cas_approved_to_applying(db.pool(), "pp1", "run-pp1", "test-token", 1, 1).await.unwrap();
        pause_run_with_counts(db.pool(), "pp1", "run-pp1", "item.stale", 0, 1, 0, 0, 0)
            .await
            .unwrap();

        assert_eq!(list_applying_plan_ids(db.pool()).await.unwrap(), Vec::<String>::new());
        assert!(!recover_crashed_plan(db.pool(), "pp1", "2026-12-11T00:00:00Z").await.unwrap());

        let plan = plans_repo::get_plan(db.pool(), "pp1", false).await.unwrap();
        assert_eq!(plan.state, "paused");
        // pause_reason stays 'item.stale', not overwritten to 'crash'.
        let run = get_active_run(db.pool(), "pp1").await.unwrap().expect("run should exist");
        assert_eq!(run.pause_reason, Some("item.stale".to_owned()));
    }

    #[tokio::test]
    async fn complete_run_updates_plan_and_run() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "p6", 2).await;
        cas_approved_to_applying(db.pool(), "p6", "run-6", "test-token", 2, 2).await.unwrap();

        complete_run(db.pool(), "p6", "run-6", "applied", 2, 0, 0, 0).await.unwrap();

        let plan = plans_repo::get_plan(db.pool(), "p6", false).await.unwrap();
        assert_eq!(plan.state, "applied");
        assert_eq!(plan.items_applied, 2);

        let terminal: Option<String> =
            sqlx::query_scalar("SELECT terminal_state FROM plan_apply_runs WHERE id = 'run-6'")
                .fetch_optional(db.pool())
                .await
                .unwrap();
        assert_eq!(terminal.as_deref(), Some("applied"));
    }

    /// batch_flush_item_states must set item_stale=1 for stale items so
    /// get_last_stale_item can find them (required by revalidate_pause_condition).
    #[tokio::test]
    async fn batch_flush_sets_item_stale_flag() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();
        setup_with_approved_plan(&db, "ps1", 2).await;
        cas_approved_to_applying(db.pool(), "ps1", "run-ps1", "test-token", 2, 2).await.unwrap();

        let mut conn = db.pool().acquire().await.unwrap();
        batch_flush_item_states(
            &mut conn,
            "ps1",
            &[
                BatchItemState {
                    item_id: "ps1-item-0",
                    new_state: "stale",
                    failure_reason: Some("item.stale: source changed"),
                    is_stale: true,
                },
                BatchItemState {
                    item_id: "ps1-item-1",
                    new_state: "failed",
                    failure_reason: Some("other error"),
                    is_stale: false,
                },
            ],
            0,
            2,
            0,
        )
        .await
        .unwrap();

        let stale_flag: i64 =
            sqlx::query_scalar("SELECT item_stale FROM plan_items WHERE id = 'ps1-item-0'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(stale_flag, 1, "stale item must have item_stale=1");

        let non_stale_flag: i64 =
            sqlx::query_scalar("SELECT item_stale FROM plan_items WHERE id = 'ps1-item-1'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(non_stale_flag, 0, "non-stale item must keep item_stale=0");

        // Verify get_last_stale_item finds the stale item.
        let found = get_last_stale_item(db.pool(), "ps1").await.unwrap();
        assert!(found.is_some(), "get_last_stale_item must find the stale item");
        assert_eq!(found.unwrap().id, "ps1-item-0");
    }

    #[tokio::test]
    async fn list_crash_interrupted_is_order_independent_with_sweep() {
        let db = Database::in_memory().await.unwrap();
        db.migrate().await.unwrap();

        // pc: crashed mid-apply. pn: paused for a non-crash reason.
        setup_with_approved_plan(&db, "pc", 1).await;
        setup_with_approved_plan(&db, "pn", 1).await;
        cas_approved_to_applying(db.pool(), "pc", "run-pc", "test-token", 1, 1).await.unwrap();
        cas_approved_to_applying(db.pool(), "pn", "run-pn", "test-token", 1, 1).await.unwrap();
        pause_run_with_counts(db.pool(), "pn", "run-pn", "item.stale", 0, 1, 0, 0, 0)
            .await
            .unwrap();

        // Before the sweep: pc is still 'applying'.
        let before = list_crash_interrupted_plans(db.pool()).await.unwrap();
        assert_eq!(
            before,
            vec!["pc".to_owned()],
            "applying plan is interrupted; non-crash pause is not"
        );

        // After recovery: pc is 'paused' with reason 'crash' — still returned.
        recover_crashed_plan(db.pool(), "pc", "2026-12-11T00:00:00Z").await.unwrap();
        let after = list_crash_interrupted_plans(db.pool()).await.unwrap();
        assert_eq!(
            after,
            vec!["pc".to_owned()],
            "crash-paused plan stays in the set after the sweep"
        );
    }
}
