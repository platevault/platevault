// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Group revision and fence helpers.

#[allow(clippy::wildcard_imports)]
use super::*;

/// The revision of a source group's children: one text that changes with
/// every child write (id, key, signature, count, state and scan time).
pub(super) async fn group_revision_conn(
    conn: &mut SqliteConnection,
    source_group_id: &str,
) -> persistence_core::DbResult<String> {
    let rows = repo::list_inbox_sub_items_conn(conn, source_group_id).await?;
    Ok(revision_of(rows.iter()))
}

/// The revision text of `children`: one text that changes with every child
/// write (id, key, signature, count, state and scan time), in id order.
pub(super) fn revision_of<'a>(
    children: impl Iterator<Item = &'a persistence_inbox::repositories::inbox::InboxItemRow>,
) -> String {
    let mut rows: Vec<_> = children.collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows.iter()
        .map(|r| {
            format!(
                "{}|{}|{}|{}|{}|{}",
                r.id,
                r.group_key,
                r.content_signature.as_deref().unwrap_or(""),
                r.file_count,
                r.state,
                r.last_scanned_at
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// [`group_revision_conn`] on a connection of its own, read before a scan.
pub(crate) async fn group_revision(
    pool: &SqlitePool,
    source_group_id: &str,
) -> Result<String, ContractError> {
    let mut conn =
        pool.acquire().await.map_err(|e| db_internal_ctx(e, "classify: acquire connection"))?;
    group_revision_conn(&mut conn, source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: read group revision"))
}

/// The write transaction's fence for a rescan of `source_group_id`, from
/// one read of the group's items and their plan links. Refuse with
/// `ClassificationStale` when the children changed since `before` was read
/// (another classify wrote the group during this scan), then with
/// `InboxHasOpenPlan` when a plan links any item of the group: a rescan could
/// regroup a file into or out of that item, so the whole group waits until
/// the plan is done. Call it in the write transaction, before any write.
///
/// Returns the children (group key not `''`) as read, ordered by group key,
/// so the caller does not read them again before its first write.
pub(crate) async fn fence_group(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    before: &str,
    key: &str,
) -> Result<Vec<persistence_inbox::repositories::inbox::InboxItemRow>, ContractError> {
    Ok(fence_group_items(conn, source_group_id, before, key).await?.children)
}

/// The items of a source group as [`fence_group_items`] read them.
pub(super) struct GroupItems {
    /// The keyed children, ordered by group key.
    pub(super) children: Vec<persistence_inbox::repositories::inbox::InboxItemRow>,
    /// The folder's own legacy rows (group key `''`, not a master).
    pub(super) legacy: Vec<persistence_inbox::repositories::inbox::InboxItemRow>,
    /// The stored text of every master item under the group's folder, for
    /// [`drop_stored_masters`].
    pub(super) masters: Vec<String>,
}

impl GroupItems {
    /// The rows whose saved frame types decide the next split: the
    /// children, or the legacy rows of a group not split yet.
    pub(super) fn manual_sources(&self) -> &[persistence_inbox::repositories::inbox::InboxItemRow] {
        if self.children.is_empty() {
            &self.legacy
        } else {
            &self.children
        }
    }
}

/// [`fence_group`], also returning the group's legacy rows.
pub(super) async fn fence_group_items(
    conn: &mut SqliteConnection,
    source_group_id: &str,
    before: &str,
    key: &str,
) -> Result<GroupItems, ContractError> {
    let read = repo::list_group_items_with_plan_links_conn(conn, source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "classify: re-read group revision"))?;
    let mut masters = read.folder_masters;
    let items = read.items;
    let linked = items.iter().filter(|(_, l)| *l).map(|(r, _)| r.id.clone()).min();
    let (children, legacy): (Vec<_>, Vec<_>) =
        items.into_iter().map(|(r, _)| r).partition(|r| !r.group_key.is_empty());
    if revision_of(children.iter()) != before {
        return Err(stale_classification(key));
    }
    if let Some(id) = linked {
        return Err(has_open_plan(&id));
    }
    let (master_rows, legacy): (Vec<_>, Vec<_>) =
        legacy.into_iter().partition(|r| r.is_master_item != 0);
    masters.extend(master_rows.into_iter().map(|r| r.relative_path));
    Ok(GroupItems { children, legacy, masters })
}

/// The refusal for a rescan that would change a child an open plan uses.
pub(super) fn has_open_plan(id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::InboxHasOpenPlan,
        format!("Inbox item {id} has an open plan; its source group cannot be rescanned"),
        ErrorSeverity::Blocking,
        false,
    )
}

/// The refusal for a classify whose folder or item changed while it ran.
pub(super) fn stale_classification(id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::ClassificationStale,
        format!("Files changed while classifying {id}; classify it again"),
        ErrorSeverity::Blocking,
        true,
    )
}
