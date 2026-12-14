// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `inbox_items` rows: item CRUD, single-type sub-items, and the
//! source-group membership columns (spec 005, spec 041 T066).

use domain_core::ids::Timestamp;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};

use persistence_core::{DbError, DbResult};

/// Flat row from the `inbox_items` table.
#[derive(Clone, Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct InboxItemRow {
    pub id: String,
    pub root_id: String,
    pub relative_path: String,
    /// FK to `inbox_source_groups`; NULL for legacy `plan_open` rows (migration 0048).
    pub source_group_id: Option<String>,
    /// Deterministic canonical group key (R-11). Empty string for legacy rows.
    pub group_key: String,
    /// Human-readable display label `"(root) · <type> · <dims>"` (R-12).
    pub group_label: Option<String>,
    /// Spec 058 FR-028: the authoritative needs-review verdict of the
    /// mandatory-attribute gate. Distinct from `group_key`, which carries
    /// classification identity only.
    pub needs_review: i64,
    /// Authoritative frame type for this sub-item; NULL until classified (migration 0048).
    pub frame_type: Option<String>,
    pub file_count: i64,
    pub discovered_at: String,
    pub last_scanned_at: String,
    pub content_signature: Option<String>,
    pub state: String,
    pub lane: String,
    /// File format (`"fits"` | `"xisf"` | `"video"` | `"mixed"`).  Spec 040 FR-006.
    pub format: Option<String>,
    /// Non-zero when this row represents a single detected calibration master file.
    pub is_master_item: i64,
    pub master_frame_type: Option<String>,
    pub master_filter: Option<String>,
    pub master_exposure_s: Option<f64>,
}

/// Data required to insert a new inbox item.
#[derive(Clone, Debug)]
pub struct InsertInboxItem<'a> {
    pub id: &'a str,
    pub root_id: &'a str,
    pub relative_path: &'a str,
    pub file_count: i64,
    pub content_signature: Option<&'a str>,
    pub lane: &'a str,
}

/// Insert a new inbox item in `pending_classification` state.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on constraint or connection failure.
pub async fn insert_inbox_item(pool: &SqlitePool, item: &InsertInboxItem<'_>) -> DbResult<()> {
    let now = Timestamp::now_iso();
    sqlx::query(
        "INSERT INTO inbox_items
            (id, root_id, relative_path, file_count, discovered_at, last_scanned_at,
             content_signature, state, lane)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'pending_classification', ?)",
    )
    .bind(item.id)
    .bind(item.root_id)
    .bind(item.relative_path)
    .bind(item.file_count)
    .bind(&now)
    .bind(&now)
    .bind(item.content_signature)
    .bind(item.lane)
    .execute(pool)
    .await?;
    Ok(())
}

/// Fetch an inbox item by ID. Returns `DbError::NotFound` if absent.
///
/// # Errors
/// Returns [`DbError::NotFound`] or `persistence_core::DbError::Database`.
pub async fn get_inbox_item(pool: &SqlitePool, id: &str) -> DbResult<InboxItemRow> {
    get_inbox_item_conn(pool.acquire().await?.as_mut(), id).await
}

/// Connection-level variant of [`get_inbox_item`], for a read inside the
/// caller's transaction.
///
/// # Errors
/// Returns [`DbError::NotFound`] or `persistence_core::DbError::Database`.
pub async fn get_inbox_item_conn(conn: &mut SqliteConnection, id: &str) -> DbResult<InboxItemRow> {
    sqlx::query_as::<_, InboxItemRow>("SELECT * FROM inbox_items WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| DbError::NotFound(format!("InboxItem not found: {id}")))
}

/// Update `state` and `last_scanned_at` for an inbox item.
///
/// # Errors
/// Returns [`DbError::NotFound`] if no row was updated, or `persistence_core::DbError::Database`.
pub async fn update_inbox_item_state(pool: &SqlitePool, id: &str, state: &str) -> DbResult<()> {
    update_inbox_item_state_conn(pool.acquire().await?.as_mut(), id, state).await
}

/// Connection-level variant of [`update_inbox_item_state`].
///
/// # Errors
/// Returns [`DbError::NotFound`] if no row was updated, or `persistence_core::DbError::Database`.
pub async fn update_inbox_item_state_conn(
    conn: &mut SqliteConnection,
    id: &str,
    state: &str,
) -> DbResult<()> {
    let now = Timestamp::now_iso();
    let rows = sqlx::query("UPDATE inbox_items SET state = ?, last_scanned_at = ? WHERE id = ?")
        .bind(state)
        .bind(&now)
        .bind(id)
        .execute(&mut *conn)
        .await?
        .rows_affected();

    if rows == 0 {
        return Err(DbError::NotFound(format!("InboxItem not found: {id}")));
    }
    Ok(())
}

/// Connection-level variant of `update_inbox_item_scan`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn update_inbox_item_scan_conn(
    conn: &mut SqliteConnection,
    id: &str,
    content_signature: &str,
    file_count: i64,
) -> DbResult<()> {
    let now = Timestamp::now_iso();
    sqlx::query(
        "UPDATE inbox_items
         SET content_signature = ?, file_count = ?, last_scanned_at = ?
         WHERE id = ?",
    )
    .bind(content_signature)
    .bind(file_count)
    .bind(&now)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ── Sub-item CRUD (spec 041 T066) ─────────────────────────────────────────────

/// Data required to upsert one single-type `inbox_items` sub-item row.
///
/// Identity = `(root_id, relative_path, group_key)` — the UNIQUE constraint
/// from migration 0048. On conflict the mutable fields are updated so rescans
/// of unchanged content converge to the same row (FR-042 determinism).
#[derive(Clone, Debug)]
pub struct UpsertInboxSubItem<'a> {
    pub id: &'a str,
    pub root_id: &'a str,
    /// Relative path of the *source folder* (same as the source group's path).
    pub relative_path: &'a str,
    pub source_group_id: &'a str,
    /// Deterministic canonical group key (R-11).
    pub group_key: &'a str,
    /// Human-readable label `"(root) · <type> · <dims>"` (R-12).
    pub group_label: &'a str,
    /// Authoritative frame type for this group (CHECK constraint values only).
    pub frame_type: Option<&'a str>,
    /// Per-sub-group content signature (R-11): folder_signature over the sorted
    /// per-file signatures of only the files belonging to this group.
    pub content_signature: &'a str,
    /// Number of files in this group.
    pub file_count: i64,
    pub lane: &'a str,
    /// Whether this item still needs user review (spec 058 FR-028).
    ///
    /// Distinct from `group_key`, which after spec 058 carries classification
    /// identity and nothing else. An item is needs-review when its files could
    /// not be classified from their headers — it is NOT a kind of group key,
    /// and it is not a uniqueness discriminator.
    pub needs_review: bool,
}

/// Upsert one single-type `inbox_items` sub-item row (spec 041 T066, R-9/R-11).
///
/// The identity `(root_id, relative_path, group_key)` is stable across rescans
/// when file content is unchanged (FR-042). On conflict the signature, label,
/// file_count, and state are refreshed.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on constraint or connection failure.
pub async fn upsert_inbox_sub_item(
    pool: &SqlitePool,
    item: &UpsertInboxSubItem<'_>,
) -> DbResult<String> {
    upsert_inbox_sub_item_conn(pool.acquire().await?.as_mut(), item).await
}

/// Connection-level variant of [`upsert_inbox_sub_item`].
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on constraint or connection failure.
pub async fn upsert_inbox_sub_item_conn(
    conn: &mut SqliteConnection,
    item: &UpsertInboxSubItem<'_>,
) -> DbResult<String> {
    let now = Timestamp::now_iso();
    // spec 058 FR-007/SC-003: a row carrying no authoritative frame type must
    // not claim to be classified. `pending_classification` is the only other
    // value the `state` CHECK permits for an unresolved queue row
    // ('unclassified' is not in the constraint).
    let state = if item.frame_type.is_some() { "classified" } else { "pending_classification" };
    // `RETURNING id` yields the id of the row that actually persists: the new
    // `item.id` on INSERT, but the PRE-EXISTING row's id on ON CONFLICT DO
    // UPDATE. Callers MUST seed evidence/metadata/classification against this
    // returned id, never the caller-supplied `item.id` — on a conflicting
    // re-materialization the two diverge and seeding the discarded fresh id
    // FK-fails (inbox_classification_evidence/inbox_classifications reference
    // inbox_items(id) ON DELETE CASCADE), silently orphaning the real row's
    // cache rows and stranding it evidence-less (issue #854).
    let (persisted_id,): (String,) = sqlx::query_as(
        "INSERT INTO inbox_items
            (id, root_id, relative_path, source_group_id, group_key, group_label,
             frame_type, file_count, discovered_at, last_scanned_at,
             content_signature, state, lane, needs_review)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(root_id, relative_path, group_key) DO UPDATE SET
             group_label        = excluded.group_label,
             frame_type         = excluded.frame_type,
             file_count         = excluded.file_count,
             last_scanned_at    = excluded.last_scanned_at,
             content_signature  = excluded.content_signature,
             state              = excluded.state,
             needs_review       = excluded.needs_review
         RETURNING id",
    )
    .bind(item.id)
    .bind(item.root_id)
    .bind(item.relative_path)
    .bind(item.source_group_id)
    .bind(item.group_key)
    .bind(item.group_label)
    .bind(item.frame_type)
    .bind(item.file_count)
    .bind(&now)
    .bind(&now)
    .bind(item.content_signature)
    .bind(state)
    .bind(item.lane)
    .bind(i64::from(item.needs_review))
    .fetch_one(&mut *conn)
    .await?;
    Ok(persisted_id)
}

/// Every item of `source_group_id` (the children and any `''`-key row), each
/// with whether a plan links it, read through the caller's transaction in
/// one statement. Ordered by group key, then id. A rescan's fence reads the
/// children's revision and the plan links from this one read.
///
/// The same statement also returns the stored text of every master item the
/// scan wrote under the group's folder (any depth) that is not an item of the
/// group: a classify leaves a master-named file out of the children only
/// when the scan gave it a row of its own (astro_plan-cdth7).
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn list_group_items_with_plan_links_conn(
    conn: &mut SqliteConnection,
    source_group_id: &str,
) -> DbResult<GroupItemsRead> {
    use sqlx::{FromRow, Row};
    let rows = sqlx::query(
        "SELECT i.*,
                EXISTS (SELECT 1 FROM inbox_plan_links l WHERE l.inbox_item_id = i.id)
                    AS plan_linked,
                1 AS in_group
         FROM inbox_items i
         WHERE i.source_group_id = ?1
         UNION ALL
         SELECT i.*, 0, 0
         FROM inbox_items i JOIN inbox_source_groups g ON g.id = ?1
         WHERE i.root_id = g.root_id AND i.is_master_item = 1
           AND (i.source_group_id IS NULL OR i.source_group_id <> ?1)
           AND (g.relative_path = ''
                OR substr(i.relative_path, 1, length(g.relative_path) + 1)
                   = g.relative_path || '/')
         ORDER BY group_key, id",
    )
    .bind(source_group_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut read = GroupItemsRead::default();
    for r in &rows {
        let row = InboxItemRow::from_row(r)?;
        if r.try_get::<bool, _>("in_group")? {
            read.items.push((row, r.try_get::<bool, _>("plan_linked")?));
        } else {
            read.folder_masters.push(row.relative_path);
        }
    }
    Ok(read)
}

/// What [`list_group_items_with_plan_links_conn`] reads.
#[derive(Debug, Default)]
pub struct GroupItemsRead {
    /// Every item of the group, with whether a plan links it.
    pub items: Vec<(InboxItemRow, bool)>,
    /// The stored text of the master items under the group's folder that
    /// are not items of the group.
    pub folder_masters: Vec<String>,
}

/// The stored text of every master item of `root_id` under the folder
/// `relative_path` (any depth; `''` is the root): for an item without a
/// source group, the masters [`list_group_items_with_plan_links_conn`] reads
/// for a group.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn list_folder_master_paths_conn(
    conn: &mut SqliteConnection,
    root_id: &str,
    relative_path: &str,
) -> DbResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT relative_path FROM inbox_items
         WHERE root_id = ?1 AND is_master_item = 1
           AND (?2 = '' OR substr(relative_path, 1, length(?2) + 1) = ?2 || '/')",
    )
    .bind(root_id)
    .bind(relative_path)
    .fetch_all(&mut *conn)
    .await?)
}

/// Connection-level variant of `delete_sub_item_if_unlinked`. Returns
/// whether the row was deleted: a plan-linked row is kept.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn delete_sub_item_if_unlinked_conn(
    conn: &mut SqliteConnection,
    id: &str,
) -> DbResult<bool> {
    let done = sqlx::query(
        "DELETE FROM inbox_items
         WHERE id = ?
           AND id NOT IN (SELECT inbox_item_id FROM inbox_plan_links)",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Delete the master item stored for the file `relative_path` under
/// `root_id` while it is unconfirmed: still `pending_classification` or
/// `classified`, with no plan linking it. Its classification, evidence,
/// breakdown and file metadata go with it through their `ON DELETE CASCADE`
/// keys. Then delete the source groups at that path that no item refers to
/// any more — the group `set_overrides` creates for a master that had none,
/// with its file overrides.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn delete_unconfirmed_master_rows_conn(
    conn: &mut SqliteConnection,
    root_id: &str,
    relative_path: &str,
) -> DbResult<()> {
    delete_unconfirmed_master_item_conn(conn, root_id, relative_path).await?;
    super::source_groups::delete_unreferenced_groups_at_conn(conn, root_id, relative_path).await
}

/// Delete the unconfirmed master item stored for `relative_path` under
/// `root_id`, as [`delete_unconfirmed_master_rows_conn`] does, where that
/// path now names a folder the scan stores (bd astro-plan-3pvvc: an earlier
/// scan stored the file `a\b.fits` as `a/b.fits`, and a folder `a/b.fits` is
/// there).
///
/// The source groups at that path belong to the folder: the group the scan
/// writes for it, which takes over the master's `sg-auto-*` group when the
/// master had one, since a group is unique per root and path, and which may
/// hold the folder's file overrides. They are kept, even when no item refers
/// to them yet; only the master's own overrides, keyed at exactly that path,
/// are deleted, and only when the master item is.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn delete_unconfirmed_master_item_at_folder_conn(
    conn: &mut SqliteConnection,
    root_id: &str,
    relative_path: &str,
) -> DbResult<()> {
    if !delete_unconfirmed_master_item_conn(conn, root_id, relative_path).await? {
        return Ok(());
    }
    sqlx::query(
        "DELETE FROM inbox_file_overrides
         WHERE relative_file_path = ?2
           AND source_group_id IN (
               SELECT id FROM inbox_source_groups WHERE root_id = ?1 AND relative_path = ?2)",
    )
    .bind(root_id)
    .bind(relative_path)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Delete the unconfirmed master item at `relative_path`; returns whether one
/// was deleted.
async fn delete_unconfirmed_master_item_conn(
    conn: &mut SqliteConnection,
    root_id: &str,
    relative_path: &str,
) -> DbResult<bool> {
    let deleted = sqlx::query(
        "DELETE FROM inbox_items
         WHERE root_id = ? AND relative_path = ? AND is_master_item = 1
           AND state IN ('pending_classification', 'classified')
           AND id NOT IN (SELECT inbox_item_id FROM inbox_plan_links)",
    )
    .bind(root_id)
    .bind(relative_path)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(deleted > 0)
}

/// Delete the master item `inbox_item_id` when the database shows it is a row
/// an earlier scan stored under the old backslash text, and that its path now
/// names a frame that is not a master. Returns whether it was deleted.
///
/// All of these must hold:
/// - it is an unconfirmed master item: `pending_classification` or
///   `classified`, with no plan linking it;
/// - another master row of the same root has this row's path with some `/`
///   written as `\`: the row a later scan stored under the file's own text;
/// - it has evidence, and every evidence row is a frame classify classified
///   (`unclassified = 0`) that is not a master. Classify writes an
///   unclassified row when it finds no frame type for a file: it could not
///   read the header, the header has no `IMAGETYP`, or its `IMAGETYP` is not
///   in the normalization table. None of these proves the file is not a
///   master. This is wider than the scan's rule, which keeps an old row only
///   for a file whose header it could not read: the evidence does not record
///   which of the three it was, so a readable file with no known `IMAGETYP`
///   keeps the row here too. The row then stays, and confirm's own guards
///   decide: with no frame type its classification is `unclassified`, which
///   confirm refuses, unless a frame-type override gives it one (the user's
///   own statement of what the file is).
///
/// Its children and the source groups left at its path go as in
/// [`delete_unconfirmed_master_rows_conn`].
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn delete_stale_old_text_master_conn(
    conn: &mut SqliteConnection,
    inbox_item_id: &str,
) -> DbResult<bool> {
    let deleted: Option<(String, String)> = sqlx::query_as(
        "DELETE FROM inbox_items
         WHERE id = ?1 AND is_master_item = 1
           AND state IN ('pending_classification', 'classified')
           AND id NOT IN (SELECT inbox_item_id FROM inbox_plan_links)
           AND EXISTS (
               SELECT 1 FROM inbox_items newer
               WHERE newer.root_id = inbox_items.root_id
                 AND newer.is_master_item = 1
                 AND newer.relative_path <> inbox_items.relative_path
                 AND replace(newer.relative_path, '\\', '/') = inbox_items.relative_path)
           AND EXISTS (
               SELECT 1 FROM inbox_classification_evidence ev WHERE ev.inbox_item_id = ?1)
           AND NOT EXISTS (
               SELECT 1 FROM inbox_classification_evidence ev
               WHERE ev.inbox_item_id = ?1 AND (ev.is_master <> 0 OR ev.unclassified <> 0))
         RETURNING root_id, relative_path",
    )
    .bind(inbox_item_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((root_id, relative_path)) = deleted else { return Ok(false) };
    super::source_groups::delete_unreferenced_groups_at_conn(conn, &root_id, &relative_path)
        .await?;
    Ok(true)
}

/// List all single-type sub-items belonging to a source group, ordered by
/// `group_key` for deterministic display (spec 041 T066).
///
/// Excludes placeholder rows (`group_key = ''`) — the transient
/// `pending_classification` placeholder is replaced by the real sub-items once
/// classify runs. Plan-open items retain a non-empty `group_key` so they are
/// included correctly.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn list_inbox_sub_items(
    pool: &SqlitePool,
    source_group_id: &str,
) -> DbResult<Vec<InboxItemRow>> {
    list_inbox_sub_items_conn(pool.acquire().await?.as_mut(), source_group_id).await
}

/// Connection-level variant of [`list_inbox_sub_items`].
///
/// Used by `materialize_sub_items_tx` to read existing sub-items within the
/// same transaction so the orphan-cleanup step sees the current write state.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn list_inbox_sub_items_conn(
    conn: &mut SqliteConnection,
    source_group_id: &str,
) -> DbResult<Vec<InboxItemRow>> {
    let rows = sqlx::query_as::<_, InboxItemRow>(
        "SELECT * FROM inbox_items
         WHERE source_group_id = ?
           AND group_key != ''
         ORDER BY group_key",
    )
    .bind(source_group_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

// ── Classification CRUD ───────────────────────────────────────────────────────

/// Fetch the `source_group_id` for a given `inbox_item_id`.
///
/// Returns `None` when the item does not exist or has no source group (legacy
/// pre-T065 items).
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn get_source_group_id_for_item(
    pool: &SqlitePool,
    inbox_item_id: &str,
) -> DbResult<Option<String>> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT source_group_id FROM inbox_items WHERE id = ?")
            .bind(inbox_item_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(sg,)| sg))
}

/// Find the inbox items belonging to a source group, ordered by id (R-12).
///
/// Used by `inbox.target_recommendations` when the caller passes a
/// `sourceGroupId` instead of an `inboxItemId`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on connection failure.
pub async fn list_item_ids_for_source_group(
    pool: &SqlitePool,
    source_group_id: &str,
) -> DbResult<Vec<String>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM inbox_items WHERE source_group_id = ? ORDER BY id")
            .bind(source_group_id)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

// ── Stats aggregates (spec 041 US6) ──────────────────────────────────────────

/// Return an item to its pre-plan unconfirmed state (spec 058 FR-007/SC-003).
///
/// The state is derived in SQL from the row's own `frame_type` rather than
/// passed in, because every caller that hard-coded `'classified'` here was
/// asserting a frame type the row may not have: an item with a NULL
/// `frame_type` returns to `pending_classification`. Deriving it in the same
/// statement also rules out a read-then-write race with a concurrent classify.
///
/// # Errors
/// Returns [`DbError::NotFound`] if no row was updated, or `persistence_core::DbError::Database`.
pub async fn reset_inbox_item_to_unconfirmed(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let now = Timestamp::now_iso();
    let rows = sqlx::query(
        "UPDATE inbox_items
            SET state = CASE WHEN frame_type IS NULL THEN 'pending_classification'
                             ELSE 'classified' END,
                last_scanned_at = ?
          WHERE id = ?",
    )
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected();

    if rows == 0 {
        return Err(DbError::NotFound(format!("InboxItem not found: {id}")));
    }
    Ok(())
}
