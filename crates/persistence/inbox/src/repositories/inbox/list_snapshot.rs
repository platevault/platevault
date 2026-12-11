// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The `inbox.list` page read: items, their grouping keys and the
//! unclassified source groups, all from one read transaction.

use std::collections::HashMap;
use std::future::Future;

use sqlx::SqlitePool;

use persistence_core::DbResult;

use super::projections::{
    grouping_keys_for_items_conn, list_unacknowledged_across_roots_conn, InboxItemGroupingKeys,
    InboxListRow,
};
use super::source_groups::{list_unclassified_source_groups_conn, InboxSourceGroupListRow};

/// Everything `inbox.list` shows, read from one snapshot.
#[derive(Debug)]
pub struct InboxListSnapshot {
    /// Unacknowledged items, capped at the caller's limit.
    pub rows: Vec<InboxListRow>,
    /// Grouping keys for `rows`, keyed by item id.
    pub grouping: HashMap<String, InboxItemGroupingKeys>,
    /// Source groups that classification has not split yet.
    pub source_groups: Vec<InboxSourceGroupListRow>,
}

/// The reads of [`read_inbox_list_snapshot`], in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InboxListRead {
    Items,
    Grouping,
}

/// Read the `inbox.list` page in one read transaction, so a scan or
/// classification committed between the reads cannot pair a source group with
/// the wrong items, or drop a folder from both lists.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn read_inbox_list_snapshot(
    pool: &SqlitePool,
    limit: i64,
) -> DbResult<InboxListSnapshot> {
    read_inbox_list_snapshot_with(pool, limit, |_| async {}).await
}

/// [`read_inbox_list_snapshot`] with a hook after each read but the last, so a
/// test can commit a writer between the reads.
pub(crate) async fn read_inbox_list_snapshot_with<F, Fut>(
    pool: &SqlitePool,
    limit: i64,
    mut after_read: F,
) -> DbResult<InboxListSnapshot>
where
    F: FnMut(InboxListRead) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tx = pool.begin().await?;
    let rows = list_unacknowledged_across_roots_conn(&mut tx, limit).await?;
    after_read(InboxListRead::Items).await;
    let item_ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let grouping = grouping_keys_for_items_conn(&mut tx, &item_ids).await?;
    after_read(InboxListRead::Grouping).await;
    let source_groups = list_unclassified_source_groups_conn(&mut tx, limit).await?;
    // End the read transaction after the last query; the caller only maps rows.
    tx.commit().await?;
    Ok(InboxListSnapshot { rows, grouping, source_groups })
}
