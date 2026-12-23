// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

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
pub(super) async fn checkpoint_after_recovery(pool: &SqlitePool, plan_id: &str) {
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

/// Mark every `applying` item of `plan_id` interrupted, with one event each.
pub(super) async fn interrupt_applying_items(
    conn: &mut SqliteConnection,
    plan_id: &str,
    run_id: &str,
    at: &str,
) -> DbResult<()> {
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

    Ok(())
}

/// Set the plan's counters, and its run's, to the counts of its item rows.
/// `items_pending` counts `pending` and `applying` items: both still need an
/// outcome.
pub(super) async fn recompute_counters(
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
