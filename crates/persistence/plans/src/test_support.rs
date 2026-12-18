// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Test-only helpers for persistence_plans.
//!
//! Available under `cfg(test)` within this crate and via the `test-fixture`
//! feature for external consumers (e.g. `app_core` dev-dependencies).
//! Production code writes snapshots through
//! [`crate::repositories::plans::set_approved_with_snapshots`].

use persistence_core::DbResult;
use sqlx::SqlitePool;

/// Overwrite one item's FS snapshot fields (R-FS-1), so a test can seed or
/// tamper with the approval-time snapshot.
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn update_item_fs_snapshot(
    pool: &SqlitePool,
    item_id: &str,
    approved_mtime: Option<&str>,
    approved_size_bytes: Option<i64>,
) -> DbResult<()> {
    sqlx::query("UPDATE plan_items SET approved_mtime = ?, approved_size_bytes = ? WHERE id = ?")
        .bind(approved_mtime)
        .bind(approved_size_bytes)
        .bind(item_id)
        .execute(pool)
        .await?;

    Ok(())
}

/// Test fixture: put a plan and run into `paused` with explicit counts,
/// whatever the plan's state. Production code pauses through [`crate::repositories::plan_apply::pause_run`].
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn pause_run_with_counts(
    pool: &SqlitePool,
    plan_id: &str,
    run_id: &str,
    pause_reason: &str,
    items_applied: i64,
    items_failed: i64,
    items_skipped: i64,
    items_cancelled: i64,
    items_pending: i64,
) -> DbResult<()> {
    let mut tx = pool.begin().await?;

    sqlx::query("UPDATE plans SET state = 'paused' WHERE id = ?")
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE plan_apply_runs SET \
           terminal_state = 'paused', pause_reason = ?, \
           items_applied = ?, items_failed = ?, items_skipped = ?, \
           items_cancelled = ?, items_pending = ? \
         WHERE id = ?",
    )
    .bind(pause_reason)
    .bind(items_applied)
    .bind(items_failed)
    .bind(items_skipped)
    .bind(items_cancelled)
    .bind(items_pending)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// The id of the item's latest `plan_apply_events` row: the failure a Retry
/// observed when the row reads `failed` (`None`: no event yet). Pass it to
/// [`crate::repositories::plan_apply::queue_retry`].
///
/// # Errors
///
/// Returns [`persistence_core::DbError::Database`] on connection failure.
pub async fn latest_item_event(
    pool: &SqlitePool,
    plan_id: &str,
    item_id: &str,
) -> DbResult<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM plan_apply_events WHERE plan_id = ? AND item_id = ? \
         ORDER BY rowid DESC LIMIT 1",
    )
    .bind(plan_id)
    .bind(item_id)
    .fetch_optional(pool)
    .await?)
}
