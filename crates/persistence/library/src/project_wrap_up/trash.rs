// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Trash ────────────────────────────────────────────────────────────────────

/// One frame of the Project the Trash step reads: a held light capture
/// (D16) or a raw calibration frame its sessions' pins use, with every
/// byte-identical live copy in an active location, Missing ones included.
#[derive(Clone, Debug)]
pub struct WrapUpFrame {
    /// A light's capture key, or the calibration frame's asset id.
    pub key: Uuid,
    pub light: bool,
    /// The capture's applicable library quality.
    pub quality: ApplicableQuality,
    pub copies: Vec<Asset>,
}

/// What the Trash step reads, in one catalog snapshot.
#[derive(Clone, Debug)]
pub struct TrashBasis {
    pub project_id: Uuid,
    pub name: String,
    pub desired_revision: Revision,
    pub parent: Option<NativePath>,
    pub frames: Vec<WrapUpFrame>,
    /// Every registered location, earliest registered first.
    pub locations: Vec<Location>,
    /// The copies another open Project's View places, with its names.
    pub in_open_views: BTreeMap<Uuid, Vec<String>>,
    /// Each copy's first observation id: the copy catalogued first wins a
    /// tie for the kept copy (D-W116).
    pub first_observed: BTreeMap<Uuid, i64>,
}

/// What the library's clean-ups read (STO-FR-18), in one catalog snapshot:
/// every logical capture with its live copies, for no one Project.
#[derive(Clone, Debug)]
pub struct CleanupBasis {
    pub frames: Vec<WrapUpFrame>,
    /// Every registered location, earliest registered first.
    pub locations: Vec<Location>,
    /// The copies an open Project's View places, with its names.
    pub in_open_views: BTreeMap<Uuid, Vec<String>>,
    pub first_observed: BTreeMap<Uuid, i64>,
    /// The copies a session's settled calibration pin holds.
    pub pinned: BTreeSet<Uuid>,
}

/// One journaled library clean-up item and whether the catalog took its
/// outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibraryCleanupItem {
    pub seq: u32,
    pub group: TrashGroup,
    pub item_id: Uuid,
    pub asset_id: Uuid,
    pub recorded: bool,
    /// Why the catalog refused to record the moved reviewed copy Trashed.
    pub unrecorded: Option<ItemReason>,
}

/// What one call to reconcile a library clean-up item settled.
#[derive(Clone, Debug)]
pub enum CleanupRecord {
    /// This call recorded the moved copy Trashed.
    Recorded(Box<TrashedAsset>),
    /// The item was already recorded, by this or another driver.
    AlreadyRecorded,
    /// The catalog refused to record the copy, for this reason.
    Unrecorded(ItemReason),
}

/// The outcome a library clean-up item already holds, read inside the
/// caller's transaction.
pub(super) async fn stored_cleanup_outcome(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    seq: u32,
) -> Result<CleanupRecord> {
    let row = sqlx::query(
        "SELECT recorded_at, unrecorded_reason FROM library_cleanup_items \
         WHERE storage_operation_id = ?1 AND seq = ?2",
    )
    .bind(storage_operation_id.to_string())
    .bind(i64::from(seq))
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| {
        LibraryError::NotFound(format!("library clean-up {storage_operation_id} item {seq}"))
    })?;
    if row.try_get::<Option<String>, _>("recorded_at")?.is_some() {
        return Ok(CleanupRecord::AlreadyRecorded);
    }
    match row.try_get::<Option<String>, _>("unrecorded_reason")? {
        Some(reason) => Ok(CleanupRecord::Unrecorded(from_json(&reason)?)),
        None => Err(corrupt("library clean-up item neither claimed nor settled")),
    }
}

/// One item a Trash step journals.
#[derive(Clone, Debug)]
pub struct TrashItemDraft {
    pub group: TrashGroup,
    /// The frame's capture key or the duplicate copy's asset id.
    pub item_id: Option<Uuid>,
    /// The library copy it moves.
    pub asset_id: Option<Uuid>,
    pub draft: StorageItemDraft,
}

/// A journaled Trash item and whether the catalog took its outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WrapUpTrashItem {
    pub seq: u32,
    pub group: TrashGroup,
    pub item_id: Option<Uuid>,
    pub asset_id: Option<Uuid>,
    pub recorded: bool,
}

/// A Trash step's journal: its Project operation and storage operation.
#[derive(Clone, Debug)]
pub struct WrapUpTrash {
    pub operation: ProjectOperation,
    pub storage_operation_id: Uuid,
    pub items: Vec<WrapUpTrashItem>,
}

impl Catalog {
    /// What the Trash step of Project `project_id` reads.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn trash_basis(&self, project_id: Uuid) -> Result<TrashBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = read_trash_basis(&mut snapshot, project_id).await?;
        snapshot.rollback().await?;
        Ok(basis)
    }

    /// Reserve the Project for its Trash step and journal the ticked rows'
    /// items, before any file effect, in one transaction.
    ///
    /// # Errors
    /// As [`Catalog::record_wrap_up_step`]; `InvalidInput` for no item.
    pub async fn begin_trash(
        &self,
        project_id: Uuid,
        expected: Revision,
        items: &[TrashItemDraft],
    ) -> Result<WrapUpTrash> {
        let storage_operation_id = write_txn!(self, |conn| {
            require_step(conn, project_id, WrapUpStep::Trash, expected).await?;
            let operation = project_operations::reserve_operation(
                conn,
                project_id,
                ProjectOperationKind::Trash,
            )
            .await?;
            let drafts: Vec<StorageItemDraft> =
                items.iter().map(|item| item.draft.clone()).collect();
            let storage =
                storage::insert_operation(conn, StorageOperationKind::Trash, &drafts).await?;
            for (seq, item) in items.iter().enumerate() {
                sqlx::query(
                    "INSERT INTO wrap_up_trash_items (storage_operation_id, seq, project_id, \
                     operation_id, trash_group, item_id, asset_id) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .bind(storage.to_string())
                .bind(i64::try_from(seq).map_err(|_| invalid("too many items to move"))?)
                .bind(project_id.to_string())
                .bind(operation.id.to_string())
                .bind(to_text(&item.group)?)
                .bind(item.item_id.map(|id| id.to_string()))
                .bind(item.asset_id.map(|id| id.to_string()))
                .execute(&mut *conn)
                .await?;
            }
            storage
        });
        self.wrap_up_trash(storage_operation_id).await
    }

    /// A Trash step's journal by its storage operation.
    ///
    /// # Errors
    /// `NotFound` for an operation no Trash step recorded.
    pub async fn wrap_up_trash(&self, storage_operation_id: Uuid) -> Result<WrapUpTrash> {
        let mut conn = self.reader().await?;
        read_trash_snapshot(&mut conn, storage_operation_id, || async {}).await
    }

    /// Every live capture of the library with its copies, read in one
    /// snapshot for the library's own clean-ups.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn cleanup_basis(&self) -> Result<CleanupBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = read_cleanup_basis(&mut snapshot).await?;
        snapshot.commit().await?;
        Ok(basis)
    }

    /// What holds each of `assets` now, worded for a refusal: an open
    /// Project's View built or being built, or a session's calibration pin.
    /// A library clean-up re-reads it before moving a copy, since the
    /// review's facts are older.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn cleanup_holds(
        &self,
        assets: &BTreeSet<Uuid>,
    ) -> Result<BTreeMap<Uuid, (ReasonCode, String)>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let holds = holds_now(&mut snapshot, assets).await?;
        snapshot.rollback().await?;
        Ok(holds)
    }

    /// Reserve items `seqs` of library clean-up `storage_operation_id` for
    /// their moves: in one write transaction, read what holds `assets` (the
    /// copy and, before a frame's first move, its siblings) and, when nothing
    /// does, mark every one of `seqs` reserved. From then until each item
    /// settles no View entry or calibration pin can name its copy.
    ///
    /// A hold committed before is returned, nothing is reserved, and in the
    /// same transaction each of `seqs` still pending at the revision given
    /// settles Blocked for `refusal(seq, held, code, holder)`. An item another
    /// driver moved on since that revision keeps its move: a refusal never
    /// lands on a newer revision than the one checked.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read or written.
    pub async fn reserve_cleanup_move(
        &self,
        storage_operation_id: Uuid,
        seqs: &[(u32, Revision)],
        assets: &BTreeSet<Uuid>,
        refusal: &(dyn Fn(u32, Uuid, ReasonCode, &str) -> ItemReason + Sync),
    ) -> Result<Option<(Uuid, String)>> {
        Ok(write_txn!(self, |conn| {
            let holds = holds_now(conn, assets).await?;
            if let Some((held, (code, holder))) = holds.into_iter().next() {
                for &(seq, checked) in seqs {
                    let item = storage::load_item(conn, storage_operation_id, seq).await?;
                    if item.outcome.is_some()
                        || item.phase != ItemPhase::Pending
                        || item.revision != checked
                    {
                        continue;
                    }
                    let change = ItemChange {
                        phase: ItemPhase::Settled,
                        outcome: Some(ItemOutcome::Blocked),
                        reason: Some(refusal(seq, held, code, &holder)),
                        written: None,
                    };
                    storage::advance_item(conn, storage_operation_id, seq, checked, &change)
                        .await?;
                }
                Some((held, holder))
            } else {
                let at = now()?;
                for &(seq, _) in seqs {
                    sqlx::query(
                        "UPDATE library_cleanup_items SET reserved_at = coalesce(reserved_at, ?3) \
                         WHERE storage_operation_id = ?1 AND seq = ?2",
                    )
                    .bind(storage_operation_id.to_string())
                    .bind(i64::from(seq))
                    .bind(&at)
                    .execute(&mut *conn)
                    .await?;
                }
                None
            }
        }))
    }

    /// Journal the items a library clean-up moves (STO-FR-18): a Trash
    /// operation no Project owns, with each item's group, frame and reviewed
    /// copy recorded in the same transaction. Returns its storage operation id.
    ///
    /// # Errors
    /// `InvalidInput` for no item, or an item without a frame or copy.
    pub async fn begin_library_cleanup(&self, items: &[TrashItemDraft]) -> Result<Uuid> {
        let drafts: Vec<StorageItemDraft> = items.iter().map(|item| item.draft.clone()).collect();
        Ok(write_txn!(self, |conn| {
            let id = storage::insert_operation(conn, StorageOperationKind::Trash, &drafts).await?;
            for (seq, item) in items.iter().enumerate() {
                let (Some(item_id), Some(asset_id)) = (item.item_id, item.asset_id) else {
                    return Err(invalid("a library clean-up item names its frame and copy"));
                };
                sqlx::query(
                    "INSERT INTO library_cleanup_items \
                     (storage_operation_id, seq, trash_group, item_id, asset_id) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .bind(id.to_string())
                .bind(i64::try_from(seq).map_err(|_| invalid("too many items"))?)
                .bind(to_text(&item.group)?)
                .bind(item_id.to_string())
                .bind(asset_id.to_string())
                .execute(&mut *conn)
                .await?;
            }
            id
        }))
    }

    /// The items of library clean-up `storage_operation_id`, in journal order.
    ///
    /// # Errors
    /// `NotFound` for an operation no library clean-up recorded.
    pub async fn library_cleanup_items(
        &self,
        storage_operation_id: Uuid,
    ) -> Result<Vec<LibraryCleanupItem>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT seq, trash_group, item_id, asset_id, recorded_at, unrecorded_reason \
             FROM library_cleanup_items WHERE storage_operation_id = ?1 ORDER BY seq",
        )
        .bind(storage_operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        if rows.is_empty() {
            return Err(LibraryError::NotFound(format!("library clean-up {storage_operation_id}")));
        }
        rows.iter()
            .map(|row| {
                Ok(LibraryCleanupItem {
                    seq: u32::try_from(row.try_get::<i64, _>("seq")?)
                        .map_err(|_| corrupt("seq"))?,
                    group: from_text(&row.try_get::<String, _>("trash_group")?)?,
                    item_id: parse_uuid(&row.try_get::<String, _>("item_id")?)?,
                    asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                    recorded: row.try_get::<Option<String>, _>("recorded_at")?.is_some(),
                    unrecorded: row
                        .try_get::<Option<String>, _>("unrecorded_reason")?
                        .map(|reason| from_json(&reason))
                        .transpose()?,
                })
            })
            .collect()
    }

    /// Record the reviewed copy of library clean-up item `seq` Trashed and
    /// mark the item reconciled, in one transaction: a stop leaves both or
    /// neither, and one copy the catalog refuses aborts only its own item.
    ///
    /// The item is claimed first: only an item neither recorded nor refused
    /// records its copy. A driver whose item list went stale, because
    /// another driver settled the item and the copy may since have been put
    /// back, gets the stored outcome and changes no asset.
    ///
    /// # Errors
    /// As [`Catalog::record_trashed`] for this one copy.
    pub async fn record_library_cleanup_item(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        frame: &TrashedFrame,
    ) -> Result<CleanupRecord> {
        Ok(write_txn!(self, |conn| {
            let at = now()?;
            let claimed = sqlx::query(
                "UPDATE library_cleanup_items SET recorded_at = ?3 \
                 WHERE storage_operation_id = ?1 AND seq = ?2 \
                 AND recorded_at IS NULL AND unrecorded_reason IS NULL",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .bind(&at)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if claimed == 0 {
                stored_cleanup_outcome(conn, storage_operation_id, seq).await?
            } else {
                CleanupRecord::Recorded(Box::new(
                    super::super::trash::record_one(conn, storage_operation_id, frame, &at).await?,
                ))
            }
        }))
    }

    /// Keep why the catalog refused to record item `seq`'s moved copy, so
    /// the item is reported with it and no recovery retries it. An item
    /// another driver settled first keeps its outcome, which is returned.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be written.
    pub async fn mark_library_cleanup_unrecorded(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        reason: &ItemReason,
    ) -> Result<CleanupRecord> {
        Ok(write_txn!(self, |conn| {
            let claimed = sqlx::query(
                "UPDATE library_cleanup_items SET unrecorded_reason = ?3 \
                 WHERE storage_operation_id = ?1 AND seq = ?2 \
                 AND recorded_at IS NULL AND unrecorded_reason IS NULL",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .bind(to_json(reason)?)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if claimed == 0 {
                stored_cleanup_outcome(conn, storage_operation_id, seq).await?
            } else {
                CleanupRecord::Unrecorded(reason.clone())
            }
        }))
    }

    /// Library clean-ups a stop left unfinished or unreconciled: operations
    /// a library clean-up journaled, still running or holding an item whose
    /// outcome the catalog has not taken. Only those: another feature's
    /// Trash journal is never one.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn unrecorded_library_cleanups(&self) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT o.id FROM storage_operations o WHERE o.kind = 'trash' \
             AND EXISTS (SELECT 1 FROM library_cleanup_items c WHERE c.storage_operation_id = o.id) \
             AND (o.state <> 'settled' OR EXISTS (SELECT 1 FROM library_cleanup_items c \
                  JOIN storage_items s ON s.op_id = c.storage_operation_id AND s.seq = c.seq \
                  WHERE c.storage_operation_id = o.id AND c.recorded_at IS NULL \
                  AND c.unrecorded_reason IS NULL AND s.outcome = 'trashed')) \
             ORDER BY o.created_at, o.id",
        )
        .fetch_all(&mut *conn)
        .await?;
        ids.iter().map(|id| parse_uuid(id)).collect()
    }

    /// The Trash step a stop left running on an open Project, if any.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn running_wrap_up_trashes(&self) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT t.storage_operation_id FROM wrap_up_trash_items t \
             JOIN project_operations o ON o.id = t.operation_id WHERE o.state = 'active'",
        )
        .fetch_all(&mut *conn)
        .await?;
        ids.iter().map(|id| parse_uuid(id)).collect()
    }

    /// Note that the catalog took the Trashed outcome of items `seqs`.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write cannot commit.
    pub async fn mark_wrap_up_trash_recorded(
        &self,
        storage_operation_id: Uuid,
        seqs: &[u32],
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let at = now()?;
            for seq in seqs {
                sqlx::query(
                    "UPDATE wrap_up_trash_items SET recorded_at = ?3 \
                     WHERE storage_operation_id = ?1 AND seq = ?2 AND recorded_at IS NULL",
                )
                .bind(storage_operation_id.to_string())
                .bind(i64::from(*seq))
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
        });
        Ok(())
    }

    /// Finish a Trash step whose journal settled: record the step Finished
    /// and settle the Project operation in one transaction.
    ///
    /// # Errors
    /// `NotFound` unless its operation is the Project's active one.
    pub async fn finish_trash(&self, trash: &WrapUpTrash) -> Result<WrapUpRecord> {
        Ok(write_txn!(self, |conn| finish_step(conn, &trash.operation, WrapUpStep::Trash).await?))
    }

    /// Settle a Project operation a stop left running whose own step
    /// recorded nothing more to do (a Clean up interrupted between files).
    ///
    /// # Errors
    /// `NotFound` unless `id` is an active operation.
    pub async fn settle_interrupted_operation(&self, id: Uuid) -> Result<()> {
        write_txn!(self, |conn| project_operations::settle_operation(conn, id).await?);
        Ok(())
    }

    /// The Clean up operations a stop left running.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn running_clean_ups(&self) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM project_operations WHERE kind = 'clean_up' AND state = 'active'",
        )
        .fetch_all(&mut *conn)
        .await?;
        ids.iter().map(|id| parse_uuid(id)).collect()
    }
}

// A Trash step read in its own read transaction, so a commit between its
// items and its operation cannot pair them. `between` runs after the items
// are read; production passes a no-op.
pub(super) async fn read_trash_snapshot<F, Fut>(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    between: F,
) -> Result<WrapUpTrash>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let trash = read_trash_with(&mut snapshot, storage_operation_id, between).await?;
    snapshot.rollback().await?;
    Ok(trash)
}

pub(super) async fn read_trash_with<F, Fut>(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    between: F,
) -> Result<WrapUpTrash>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rows = sqlx::query(
        "SELECT seq, operation_id, trash_group, item_id, asset_id, recorded_at \
         FROM wrap_up_trash_items WHERE storage_operation_id = ?1 ORDER BY seq",
    )
    .bind(storage_operation_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    between().await;
    let first = rows
        .first()
        .ok_or_else(|| LibraryError::NotFound(format!("trash step {storage_operation_id}")))?;
    let operation_id = parse_uuid(&first.try_get::<String, _>("operation_id")?)?;
    let operation = read_operation(conn, operation_id).await?;
    let optional = |row: &SqliteRow, column: &str| -> Result<Option<Uuid>> {
        row.try_get::<Option<String>, _>(column)?.as_deref().map(parse_uuid).transpose()
    };
    let items = rows
        .iter()
        .map(|row| {
            Ok(WrapUpTrashItem {
                seq: u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| corrupt("seq"))?,
                group: from_text(&row.try_get::<String, _>("trash_group")?)?,
                item_id: optional(row, "item_id")?,
                asset_id: optional(row, "asset_id")?,
                recorded: row.try_get::<Option<String>, _>("recorded_at")?.is_some(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(WrapUpTrash { operation, storage_operation_id, items })
}

pub(super) async fn read_operation(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<ProjectOperation> {
    let row = sqlx::query(
        "SELECT project_id, kind, state, reserved_at, settled_at FROM project_operations \
         WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("Project operation {id}")))?;
    Ok(ProjectOperation {
        id,
        project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
        kind: from_text(&row.try_get::<String, _>("kind")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        reserved_at: row.try_get("reserved_at")?,
        settled_at: row.try_get("settled_at")?,
    })
}

pub(super) const fn live(asset: &Asset) -> bool {
    !matches!(asset.availability, Availability::Trashed | Availability::Retired)
}

/// Every live copy, in an active location, of these SHA-256 digests.
pub(super) const SAME_BYTES: &str = asset_sql!(live
    "WHERE a.content_sha256 IN (SELECT value FROM json_each(?1)) AND l.lifecycle = 'active' \
     ORDER BY a.location_id, a.id"
);

/// The copies another open Project's installed or previous View places.
pub(super) const IN_OPEN_VIEWS: &str =
    "SELECT DISTINCT e.asset_id, p.name FROM view_manifest_entries e \
     JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
     JOIN projects p ON p.id = e.project_id \
     WHERE m.state IN ('installed', 'previous') AND p.lifecycle = 'open' AND p.id <> ?1 \
     AND e.asset_id IN (SELECT value FROM json_each(?2)) ORDER BY p.name";

/// The copies an open Project's View places or is being built to place.
pub(super) const VIEW_HOLDS: &str =
    "SELECT DISTINCT e.asset_id, p.name FROM view_manifest_entries e \
     JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
     JOIN projects p ON p.id = e.project_id \
     WHERE m.state IN ('building', 'installed', 'previous') AND p.lifecycle = 'open' \
     AND e.asset_id IN (SELECT value FROM json_each(?1)) ORDER BY p.name";

/// What holds each of `assets` now: a View, named by its Projects, or a
/// session's calibration pin.
pub(super) async fn holds_now(
    conn: &mut SqliteConnection,
    assets: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, (ReasonCode, String)>> {
    let mut views: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    if !assets.is_empty() {
        for row in sqlx::query(VIEW_HOLDS).bind(json_ids(assets)?).fetch_all(&mut *conn).await? {
            views
                .entry(parse_uuid(&row.try_get::<String, _>("asset_id")?)?)
                .or_default()
                .push(row.try_get("name")?);
        }
    }
    let mut holds: BTreeMap<Uuid, (ReasonCode, String)> = views
        .into_iter()
        .map(|(asset, projects)| {
            (asset, (ReasonCode::InProjectView, format!("the View of {}", projects.join(", "))))
        })
        .collect();
    for asset in super::super::calibration::pinned_assets(conn, assets).await? {
        holds.entry(asset).or_insert_with(|| {
            (ReasonCode::PinnedByCalibration, "a session's calibration pin".to_owned())
        });
    }
    Ok(holds)
}

/// Every live copy in an active location.
pub(super) const ACTIVE_COPIES: &str =
    asset_sql!(live "WHERE l.lifecycle = 'active' ORDER BY a.location_id, a.id");

pub(super) async fn read_cleanup_basis(conn: &mut SqliteConnection) -> Result<CleanupBasis> {
    let assets: Vec<Asset> = sqlx::query(ACTIVE_COPIES)
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(super::super::asset_from_row)
        .collect::<Result<_>>()?;
    let (_, logical) = logical_captures(conn, &assets).await?;
    let mut frames = Vec::new();
    for (key, group) in logical {
        let group: Vec<Asset> = group.into_iter().filter(live).collect();
        if group.is_empty() {
            continue;
        }
        frames.push(WrapUpFrame {
            key: parse_uuid(&key)?,
            light: group.iter().any(|copy| {
                copy.effective
                    .image_type
                    .as_deref()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("LIGHT"))
            }),
            quality: capture_quality(&group.iter().collect::<Vec<_>>()),
            copies: group,
        });
    }
    frames.sort_by_key(|frame| frame.key);
    let all_copies: BTreeSet<Uuid> =
        frames.iter().flat_map(|frame| frame.copies.iter().map(|copy| copy.id)).collect();
    let (in_open_views, first_observed) = copy_facts(conn, None, &all_copies).await?;
    let pinned = super::super::calibration::pinned_assets(conn, &all_copies).await?;
    Ok(CleanupBasis {
        frames,
        locations: registered_locations(conn).await?,
        in_open_views,
        first_observed,
        pinned,
    })
}

/// Where `copies` are placed by an open Project's View (another Project than
/// `except`), and each one's first observation.
pub(super) async fn copy_facts(
    conn: &mut SqliteConnection,
    except: Option<Uuid>,
    copies: &BTreeSet<Uuid>,
) -> Result<(BTreeMap<Uuid, Vec<String>>, BTreeMap<Uuid, i64>)> {
    let mut in_open_views: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    for row in sqlx::query(IN_OPEN_VIEWS)
        .bind(except.map(|id| id.to_string()).unwrap_or_default())
        .bind(json_ids(copies)?)
        .fetch_all(&mut *conn)
        .await?
    {
        in_open_views
            .entry(parse_uuid(&row.try_get::<String, _>("asset_id")?)?)
            .or_default()
            .push(row.try_get("name")?);
    }
    let mut first_observed = BTreeMap::new();
    for row in sqlx::query(
        "SELECT asset_id, min(id) AS first FROM observations \
         WHERE asset_id IN (SELECT value FROM json_each(?1)) GROUP BY asset_id",
    )
    .bind(json_ids(copies)?)
    .fetch_all(&mut *conn)
    .await?
    {
        first_observed.insert(
            parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
            row.try_get::<i64, _>("first")?,
        );
    }
    Ok((in_open_views, first_observed))
}

pub(super) async fn read_trash_basis(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<TrashBasis> {
    let inputs = project_view::read_inputs(conn, project_id).await?;
    let frames = project_frames(conn, project_id).await?;
    let all_copies: BTreeSet<Uuid> =
        frames.iter().flat_map(|frame| frame.copies.iter().map(|copy| copy.id)).collect();
    let (in_open_views, first_observed) = copy_facts(conn, Some(project_id), &all_copies).await?;
    Ok(TrashBasis {
        project_id,
        name: inputs.name,
        desired_revision: inputs.desired_revision,
        parent: inputs.parent,
        frames,
        locations: registered_locations(conn).await?,
        in_open_views,
        first_observed,
    })
}

/// The Project's held light captures and the raw calibration frames its
/// sessions' pins use, each with every live byte-identical copy.
pub(super) async fn project_frames(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Vec<WrapUpFrame>> {
    let held = project_inputs::held_captures(conn, project_id).await?;
    let held_ids: BTreeSet<Uuid> =
        held.iter().flat_map(|held| held.capture.copies.iter().map(|copy| copy.asset_id)).collect();
    let held_assets: Vec<Asset> =
        load_assets(conn, &held_ids).await?.into_iter().filter(live).collect();
    let (key_of, logical) = logical_captures(conn, &held_assets).await?;
    let calibration = pinned_frames(conn, project_id).await?;
    let calibration_assets: Vec<Asset> =
        load_assets(conn, &calibration).await?.into_iter().filter(live).collect();
    let digests: BTreeSet<String> = held_assets
        .iter()
        .chain(&calibration_assets)
        .filter_map(|asset| asset.fingerprint.content_sha256.clone())
        .collect();
    let same_bytes = same_bytes(conn, &digests).await?;
    let mut frames = Vec::new();
    let mut seen_keys = BTreeSet::new();
    for capture in &held {
        let Some(key) = capture.capture.copies.iter().find_map(|copy| key_of.get(&copy.asset_id))
        else {
            continue;
        };
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let group: Vec<Asset> =
            logical.get(key).into_iter().flatten().filter(|asset| live(asset)).cloned().collect();
        if group.is_empty() {
            continue;
        }
        let quality = capture_quality(&group.iter().collect::<Vec<_>>());
        frames.push(WrapUpFrame {
            key: capture.capture.capture_key,
            light: true,
            quality,
            copies: with_bytes(&group, &same_bytes),
        });
    }
    for asset in &calibration_assets {
        let quality = capture_quality(&[asset]);
        frames.push(WrapUpFrame {
            key: asset.id,
            light: false,
            quality,
            copies: with_bytes(std::slice::from_ref(asset), &same_bytes),
        });
    }
    Ok(frames)
}

/// The raw calibration frames the settled pins of the Project's sessions use.
pub(super) async fn pinned_frames(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<BTreeSet<Uuid>> {
    let mut frames = BTreeSet::new();
    for session in project_desired_sessions(conn, project_id).await? {
        for target in pinned_targets(conn, session).await? {
            frames.extend(target.files.iter().filter_map(|file| file.asset_id));
        }
    }
    Ok(frames)
}

pub(super) async fn same_bytes(
    conn: &mut SqliteConnection,
    digests: &BTreeSet<String>,
) -> Result<Vec<Asset>> {
    if digests.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query(SAME_BYTES)
        .bind(to_json(digests)?)
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(super::super::asset_from_row)
        .collect()
}

/// `group` with every copy of `same_bytes` that holds one of its digests.
pub(super) fn with_bytes(group: &[Asset], same_bytes: &[Asset]) -> Vec<Asset> {
    let digests: BTreeSet<&String> =
        group.iter().filter_map(|asset| asset.fingerprint.content_sha256.as_ref()).collect();
    let mut copies: BTreeMap<Uuid, Asset> =
        group.iter().map(|asset| (asset.id, asset.clone())).collect();
    for asset in same_bytes {
        if asset.fingerprint.content_sha256.as_ref().is_some_and(|sha| digests.contains(sha)) {
            copies.entry(asset.id).or_insert_with(|| asset.clone());
        }
    }
    let mut copies: Vec<Asset> = copies.into_values().collect();
    copies.sort_by_key(|copy| (copy.location_id, copy.id));
    copies
}

pub(super) async fn project_desired_sessions(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT session_id FROM project_sessions WHERE project_id = ?1 ORDER BY session_id",
    )
    .bind(project_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// Every registered location, earliest registered first (D-W74).
pub(super) async fn registered_locations(conn: &mut SqliteConnection) -> Result<Vec<Location>> {
    let rows = sqlx::query("SELECT * FROM locations").fetch_all(&mut *conn).await?;
    let mut located = rows
        .iter()
        .map(|row| {
            let created: String = row.try_get("created_at")?;
            let registered =
                super::super::instant(&created).ok_or_else(|| corrupt("registration time"))?;
            Ok((registered, super::super::location_from_row(row)?))
        })
        .collect::<Result<Vec<_>>>()?;
    located.sort_by_key(|(registered, location)| (*registered, location.id));
    Ok(located.into_iter().map(|(_, location)| location).collect())
}
