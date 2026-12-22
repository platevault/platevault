// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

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
    delta_applied: i64,
    delta_failed: i64,
    delta_skipped: i64,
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
        // current owner. The counter
        // deltas below are still the caller's; PR-C keys them on the rows this
        // loop changed.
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
        // command already wrote, which is expected. Anything else is a stale
        // flush onto a terminal row.
        if changed == 0 && db_state != "skipped" {
            tracing::warn!(
                item_id = item.item_id,
                new_state = db_state,
                "flush found the item already terminal; row left unchanged"
            );
        }
    }

    // One aggregated counter statement for the whole batch.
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
