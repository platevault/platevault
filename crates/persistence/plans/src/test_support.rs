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
