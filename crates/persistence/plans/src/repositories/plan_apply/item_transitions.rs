// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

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
/// takes the item off `items_failed`. Other counters are unchanged: the outcome
/// flush moves them, and recovery counts `applying` as pending.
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
        sqlx::query(
            "UPDATE plans SET items_failed = items_failed - 1 WHERE id = ? AND items_failed > 0",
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
        sqlx::query(
            "UPDATE plans SET items_failed = items_failed - 1 WHERE id = ? AND items_failed > 0",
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
/// Plan counters are deliberately untouched, and they can lag this row. The
/// live executor's skip branch emits the item's terminal progress event, and
/// `batch_flush_item_states` applies the `items_skipped` / `items_pending` delta
/// then, at most once, since that flush is not gated on the prior item state.
/// A run that pauses or ends before reaching the item never emits that event,
/// and `resume_plan` rebuilds its item set from `pending` and `failed` rows
/// only, so the delta is never applied for such a skip: `plans.items_skipped`
/// understates and `plans.items_pending` overstates by one item each time
/// (astro-plan-ajy4v). A caller that needs the count of items still to run must
/// derive it from the item rows, as `terminal::handle_paused` does.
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
