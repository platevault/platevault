// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Archive and Close ────────────────────────────────────────────────────────

/// A kept-View link an archive may repoint, with what a no-follow check of
/// it expects.
#[derive(Clone, Debug)]
pub struct KeptLinkRecord {
    pub link: KeptViewLink,
    /// The Project folder's parent and the Project's name.
    pub parent: Option<NativePath>,
    pub project_name: String,
    /// The manifest entry: its path below `View/`, and the link identity Apply wrote.
    pub entry: ManifestEntry,
    /// The entry's latest repoint: the target it now reads and its identity.
    pub repointed: Option<(Uuid, NativePath, FileIdentity)>,
    /// The digest the archive recorded for that repoint's target.
    pub repointed_sha256: Option<String>,
}

/// One file of a confirmed archive, as journaled.
#[derive(Clone, Debug)]
pub struct ArchiveDraft {
    pub session_id: Uuid,
    /// The catalog record as reviewed.
    pub asset: Asset,
    pub to_location_id: Uuid,
    pub to_path: NativePath,
    pub links: Vec<KeptViewLink>,
    /// The reviewed source snapshot and its templated destination.
    pub draft: StorageItemDraft,
}

/// One journaled archive file.
#[derive(Clone, Debug)]
pub struct ArchiveMoveRecord {
    pub seq: u32,
    pub session_id: Uuid,
    pub asset_id: Uuid,
    pub from_location_id: Uuid,
    pub from_path: NativePath,
    pub from_fingerprint: ObservationFingerprint,
    pub to_location_id: Uuid,
    pub to_path: NativePath,
    pub size_bytes: u64,
    pub links: Vec<KeptViewLink>,
    pub repointed: bool,
    pub outcome: Option<ArchiveMoveOutcome>,
    pub reason: Option<ItemReason>,
    /// The journal item's phase, revision and outcome.
    pub phase: ItemPhase,
    pub item_revision: Revision,
    pub item_outcome: Option<ItemOutcome>,
    /// The journal recorded the destination verified (`storage_verified_copies`).
    pub destination_verified: bool,
}

impl ArchiveMoveRecord {
    /// Settled blocked or with its source retained, so the journal holds work
    /// a retry resumes; an uncertain or archived file has none. A verified
    /// Copy (an archive that keeps originals) holds the unfinished record and
    /// reference work.
    pub(super) fn settled_with_work(&self) -> bool {
        matches!(
            self.outcome,
            Some(ArchiveMoveOutcome::Blocked | ArchiveMoveOutcome::SourceRetained)
        ) && matches!(
            self.item_outcome,
            Some(ItemOutcome::Blocked | ItemOutcome::SourceKept | ItemOutcome::Copied)
        )
    }
}

/// A journaled archive: Wrap up's (with its Project operation) or Sessions
/// > Archive's.
#[derive(Clone, Debug)]
pub struct ArchiveRun {
    pub storage_operation_id: Uuid,
    pub project_id: Option<Uuid>,
    pub project_operation: Option<ProjectOperation>,
    pub moves: Vec<ArchiveMoveRecord>,
    pub repointed_links: Vec<KeptViewLink>,
    /// The archive keeps each original: its journal is a Copy, and no source
    /// is ever retired or reclaimed.
    pub keeps_originals: bool,
    /// The kept-View link each refused move was refused at, by move `seq`
    /// and the link's manifest entry.
    pub refused_links: BTreeSet<(u32, Uuid, Revision, u32)>,
}

impl ArchiveRun {
    /// Every move carries an outcome and Wrap up's operation settled.
    #[must_use]
    pub fn settled(&self) -> bool {
        self.moves.iter().all(|step| step.outcome.is_some())
            && self.project_operation.as_ref().is_none_or(|operation| {
                operation.state == platevault_model::ProjectOperationState::Settled
            })
    }

    /// Whether a retry of move `seq` is accepted (STO-FR-08): the one rule
    /// both the progress's `retryable` and the retry itself apply. The file
    /// settled with journal work to resume, every file before it has an
    /// outcome, so the journal's next open item is this one and no other
    /// file moves, and the archive did not close its Project without an
    /// archive (a Closed Project can't become Archived).
    #[must_use]
    pub fn retryable(&self, seq: u32) -> bool {
        let closed = self.project_id.is_some()
            && self.settled()
            && !self.moves.iter().any(|step| step.repointed);
        let mut before = self.moves.iter().take_while(|step| step.seq != seq);
        !closed
            && before.all(|step| step.outcome.is_some())
            && self.moves.iter().any(|step| step.seq == seq && step.settled_with_work())
    }
    #[must_use]
    pub fn progress(&self, locations: &BTreeMap<Uuid, Location>) -> ArchiveProgress {
        let absolute = |location: Uuid, path: &NativePath| {
            locations
                .get(&location)
                .and_then(|location| {
                    let root = location.path.to_path_buf().ok()?;
                    Some(NativePath::from_path(&root.join(path.relative_path().ok()?)))
                })
                .unwrap_or_else(|| path.clone())
        };
        let repointed: BTreeSet<(Uuid, Revision, u32)> = self
            .repointed_links
            .iter()
            .map(|link| (link.project_id, link.generation, link.seq))
            .collect();
        let reference = |step: &ArchiveMoveRecord, link: &KeptViewLink| {
            let entry = (link.project_id, link.generation, link.seq);
            // The link a settled move was refused at no longer reads the
            // archive copy, whatever its earlier repoint recorded.
            let state = if step.outcome.is_some()
                && self.refused_links.contains(&(step.seq, entry.0, entry.1, entry.2))
            {
                ArchiveReferenceState::Blocked
            } else if repointed.contains(&entry) {
                ArchiveReferenceState::Completed
            } else {
                match step.outcome {
                    None => ArchiveReferenceState::Pending,
                    Some(ArchiveMoveOutcome::Uncertain) => ArchiveReferenceState::Uncertain,
                    Some(_) => ArchiveReferenceState::Blocked,
                }
            };
            ArchiveReference { link: link.clone(), state }
        };
        ArchiveProgress {
            storage_operation_id: self.storage_operation_id,
            project_id: self.project_id,
            settled: self.settled(),
            // An archive that keeps originals retires none, so it reclaims
            // nothing.
            expected_reclaim_bytes: if self.keeps_originals {
                0
            } else {
                self.moves.iter().map(|step| step.size_bytes).sum()
            },
            // A source in the OS Trash still holds its bytes until the Trash
            // is emptied, which PlateVault doesn't measure.
            trashed_bytes: self
                .moves
                .iter()
                .filter(|step| step.item_outcome == Some(ItemOutcome::Moved))
                .map(|step| step.size_bytes)
                .sum(),
            observed_reclaim_bytes: None,
            moves: self
                .moves
                .iter()
                .map(|step| ArchiveMove {
                    seq: step.seq,
                    session_id: step.session_id,
                    file: ArchiveFile {
                        asset_id: step.asset_id,
                        from: absolute(step.from_location_id, &step.from_path),
                        to: absolute(step.to_location_id, &step.to_path),
                        size_bytes: step.size_bytes,
                    },
                    repointed: step.repointed,
                    outcome: step.outcome,
                    reason: step.reason.clone(),
                    phase: step.phase,
                    item_revision: step.item_revision,
                    destination_verified: step.destination_verified,
                    references: step.links.iter().map(|link| reference(step, link)).collect(),
                    retryable: self.retryable(step.seq),
                })
                .collect(),
            repointed_links: self.repointed_links.clone(),
        }
    }
}

/// What Close took: the lifecycle it left, the snapshot and the archive it
/// journaled.
#[derive(Clone, Debug)]
pub struct ClosedProject {
    pub lifecycle: ProjectLifecycle,
    pub snapshot: ClosedSnapshot,
    pub storage_operation_id: Option<Uuid>,
}

/// The sessions of `sessions` that an open Project other than `project`
/// holds, or whose files its View places, with those Projects' names.
pub(super) const HOLDERS: &str = "SELECT s.session_id, p.name FROM project_sessions s \
     JOIN projects p ON p.id = s.project_id \
     WHERE p.lifecycle = 'open' AND p.id IS NOT ?1 \
     AND s.session_id IN (SELECT value FROM json_each(?2)) \
     UNION SELECT a.session_id, p.name FROM view_manifest_entries e \
     JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
     JOIN projects p ON p.id = e.project_id JOIN assets a ON a.id = e.asset_id \
     WHERE m.state IN ('installed', 'previous') AND p.lifecycle = 'open' AND p.id IS NOT ?1 \
     AND a.session_id IN (SELECT value FROM json_each(?2)) ORDER BY 2";

/// The links of kept Views that read one of `?1`: installed manifests of
/// Projects that are not open, or of `?2` itself, less what Clean up removed.
pub(super) const KEPT_LINKS: &str =
    "SELECT e.project_id, e.generation, e.seq, e.asset_id, e.entry, \
         p.name, p.processing_parent FROM view_manifest_entries e \
     JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
     JOIN projects p ON p.id = e.project_id \
     WHERE m.state = 'installed' AND e.placement = 'symlink' \
     AND e.asset_id IN (SELECT value FROM json_each(?1)) \
     AND (p.lifecycle <> 'open' OR p.id IS ?2) \
     AND NOT EXISTS (SELECT 1 FROM view_entry_removals r WHERE r.project_id = e.project_id \
         AND r.generation = e.generation AND r.seq = e.seq) \
     ORDER BY p.name, e.project_id, e.generation, e.seq";

/// A session's Target designation, or `None` for Unclassified: its user
/// confirmation or the one current Target holding every light's pointing
/// ([`crate::admission::current_target_association`]), never a stored
/// inferred association. Naming (Frame Review, Import, Archive) fills
/// `{target}` from this, never from the frame's OBJECT label (D-W107, D-W129,
/// D-W124).
///
/// # Errors
/// `NotFound` for an unknown session; `PersistenceFailure` for a corrupt
/// record.
pub async fn confirmed_target(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<String>> {
    let targets = crate::admission::CurrentTargets::read(conn).await?;
    let Some(target_id) =
        crate::admission::session_target(conn, session_id, &targets).await?.target()
    else {
        return Ok(None);
    };
    Ok(sqlx::query_scalar("SELECT designation FROM targets WHERE id = ?1")
        .bind(target_id.to_string())
        .fetch_optional(&mut *conn)
        .await?)
}

/// A live frame copy of a session Archive may transfer.
#[derive(Clone, Debug)]
pub struct ArchiveAsset {
    pub session_id: Uuid,
    pub asset: Asset,
    /// The session's confirmed Target, or `None` for Unclassified; archive
    /// naming uses the confirmed Target or its `unclassified` fallback, never
    /// the frame's OBJECT label (D-W107, D-W129).
    pub target: Option<String>,
}

impl Catalog {
    /// The open Projects other than `project` that keep each of `sessions`
    /// at its path: they hold it or their View places its files. A
    /// suggestion doesn't count.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn archive_holders(
        &self,
        project: Option<Uuid>,
        sessions: &BTreeSet<Uuid>,
    ) -> Result<BTreeMap<Uuid, Vec<String>>> {
        let mut conn = self.reader().await?;
        holders(&mut conn, project, sessions).await
    }

    /// The live frame copies of `sessions`, ordered by their location's
    /// registration, then path, each with its session's confirmed Target.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn archive_assets(&self, sessions: &BTreeSet<Uuid>) -> Result<Vec<ArchiveAsset>> {
        let mut conn = self.reader().await?;
        // One read transaction: each row's session read agrees with the rows.
        let mut conn = conn.begin().await?;
        let rows = sqlx::query(asset_sql!(live
            "WHERE a.session_id IN (SELECT value FROM json_each(?1)) \
             ORDER BY l.created_at, l.id, a.path_key"
        ))
        .bind(json_ids(sessions)?)
        .fetch_all(&mut *conn)
        .await?;
        let mut assets = Vec::with_capacity(rows.len());
        // Each session resolves once in this snapshot, not once per frame.
        let mut targets: BTreeMap<Uuid, Option<String>> = BTreeMap::new();
        for row in &rows {
            let asset = asset_from_row(row)?;
            let session: Option<String> =
                sqlx::query_scalar("SELECT session_id FROM assets WHERE id = ?1")
                    .bind(asset.id.to_string())
                    .fetch_one(&mut *conn)
                    .await?;
            let session_id =
                parse_uuid(&session.ok_or_else(|| corrupt("archive frame without a session"))?)?;
            let target = if let Some(target) = targets.get(&session_id) {
                target.clone()
            } else {
                let target = confirmed_target(&mut conn, session_id).await?;
                targets.insert(session_id, target.clone());
                target
            };
            assets.push(ArchiveAsset { session_id, asset, target });
        }
        Ok(assets)
    }

    /// The kept-View links that read one of `assets`.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn kept_view_links(
        &self,
        project: Option<Uuid>,
        assets: &BTreeSet<Uuid>,
    ) -> Result<Vec<KeptLinkRecord>> {
        let mut conn = self.reader().await?;
        // One read transaction: each link's repoint read agrees with the links.
        let mut conn = conn.begin().await?;
        let rows = sqlx::query(KEPT_LINKS)
            .bind(json_ids(assets)?)
            .bind(project.map(|id| id.to_string()))
            .fetch_all(&mut *conn)
            .await?;
        let mut links = Vec::with_capacity(rows.len());
        for row in &rows {
            let project_id = parse_uuid(&row.try_get::<String, _>("project_id")?)?;
            let generation = revision(row.try_get("generation")?)?;
            let seq = u32::try_from(row.try_get::<i64, _>("seq")?).map_err(|_| corrupt("seq"))?;
            let entry: ManifestEntry = from_json(&row.try_get::<String, _>("entry")?)?;
            let parent = row
                .try_get::<Option<String>, _>("processing_parent")?
                .map(|parent| from_json::<NativePath>(&parent))
                .transpose()?;
            let latest = sqlx::query(
                "SELECT target_location_id, target_path, link_identity, sha256 FROM view_entry_repoints \
                 WHERE project_id = ?1 AND generation = ?2 AND seq = ?3 \
                 ORDER BY repointed_at DESC, rowid DESC LIMIT 1",
            )
            .bind(project_id.to_string())
            .bind(super::super::db_revision(generation)?)
            .bind(i64::from(seq))
            .fetch_optional(&mut *conn)
            .await?;
            let repointed_sha256 =
                latest.as_ref().map(|latest| latest.try_get::<String, _>("sha256")).transpose()?;
            let repointed = latest
                .map(|latest| -> Result<_> {
                    Ok((
                        parse_uuid(&latest.try_get::<String, _>("target_location_id")?)?,
                        path_from_key(&latest.try_get::<Vec<u8>, _>("target_path")?)?,
                        from_json(&latest.try_get::<String, _>("link_identity")?)?,
                    ))
                })
                .transpose()?;
            let project_name: String = row.try_get("name")?;
            links.push(KeptLinkRecord {
                link: KeptViewLink {
                    project_id,
                    project: project_name.clone(),
                    generation,
                    seq,
                    asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                    link: entry.path.clone(),
                },
                parent,
                project_name,
                entry,
                repointed,
                repointed_sha256,
            });
        }
        Ok(links)
    }

    /// Close project… (PRJ-FR-14/25): in one transaction, record the
    /// Archive step (Finished with its operation when `archive` moves
    /// anything, else Skipped), take the Closed snapshot of the last
    /// installed View's basis, or the desired basis labelled never applied,
    /// with the goals frozen as `method` counts them, journal the archive
    /// (a Move, or a Copy when it keeps `originals`),
    /// and move the lifecycle to Closing, or Closed with no archive. No
    /// Reopen follows (`ClosePolicy::CURRENT`).
    ///
    /// # Errors
    /// `Conflict` for a stale Project revision; `InvalidInput` while Wrap up
    /// doesn't open, before Trash is recorded, or naming the open Projects
    /// that now keep an archived session; `NotFound` for an unknown Project.
    pub async fn close_project(
        &self,
        project_id: Uuid,
        expected: Revision,
        method: &MeasurementMethod,
        archive: &[ArchiveDraft],
        originals: ArchiveOriginals,
    ) -> Result<ClosedProject> {
        Ok(write_txn!(self, |conn| {
            require_step(conn, project_id, WrapUpStep::Archive, expected).await?;
            let sessions: BTreeSet<Uuid> = archive.iter().map(|draft| draft.session_id).collect();
            require_unheld(conn, Some(project_id), &sessions).await?;
            let operation = if archive.is_empty() {
                None
            } else {
                Some(
                    project_operations::reserve_operation(
                        conn,
                        project_id,
                        ProjectOperationKind::Archive,
                    )
                    .await?,
                )
            };
            let outcome =
                if operation.is_some() { WrapUpOutcome::Finished } else { WrapUpOutcome::Skipped };
            insert_record(
                conn,
                project_id,
                WrapUpStep::Archive,
                outcome,
                operation.as_ref().map(|op| op.id),
            )
            .await?;
            let snapshot = take_snapshot(conn, project_id, method).await?;
            let storage_operation_id = match &operation {
                Some(operation) => Some(
                    journal_archive(conn, Some((project_id, operation.id)), archive, originals)
                        .await?,
                ),
                None => None,
            };
            let next = if operation.is_some() {
                ProjectLifecycle::Closing
            } else {
                ProjectLifecycle::Closed
            };
            let lifecycle = ProjectLifecycle::Open.transition(next)?;
            let at = now()?;
            sqlx::query(
                "UPDATE projects SET lifecycle = ?2, closed_at = ?3, updated_at = ?3 WHERE id = ?1",
            )
            .bind(project_id.to_string())
            .bind(to_text(&lifecycle)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            ClosedProject { lifecycle, snapshot, storage_operation_id }
        }))
    }

    /// A Closed, Closing or Archived Project's snapshot; `None` while open.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn closed_snapshot(&self, project_id: Uuid) -> Result<Option<ClosedSnapshot>> {
        let mut conn = self.reader().await?;
        let snapshot: Option<String> =
            sqlx::query_scalar("SELECT snapshot FROM project_snapshots WHERE project_id = ?1")
                .bind(project_id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        snapshot.as_deref().map(from_json).transpose()
    }

    /// Journal Sessions > Archive (LIB-FR-17, STO-FR-13): no Project closes
    /// or changes; a session an open Project keeps is refused.
    ///
    /// # Errors
    /// `InvalidInput` for no file or naming the open Projects that keep a
    /// session.
    pub async fn begin_sessions_archive(
        &self,
        archive: &[ArchiveDraft],
        originals: ArchiveOriginals,
    ) -> Result<Uuid> {
        if archive.is_empty() {
            return Err(invalid("an archive needs a file to move"));
        }
        Ok(write_txn!(self, |conn| {
            let sessions: BTreeSet<Uuid> = archive.iter().map(|draft| draft.session_id).collect();
            require_unheld(conn, None, &sessions).await?;
            journal_archive(conn, None, archive, originals).await?
        }))
    }

    /// A journaled archive by its storage operation.
    ///
    /// # Errors
    /// `NotFound` for an operation no archive journaled.
    pub async fn archive_run(&self, storage_operation_id: Uuid) -> Result<ArchiveRun> {
        let mut conn = self.reader().await?;
        read_archive_snapshot(&mut conn, storage_operation_id, || async {}).await
    }

    /// The latest durable Close/archive run for `project_id`, if it closed with an archive.
    ///
    /// Reads the operation and every file from the same SQLite snapshot.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt record.
    pub async fn project_archive_run(&self, project_id: Uuid) -> Result<Option<ArchiveRun>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let row = sqlx::query(
            "SELECT m.storage_operation_id FROM archive_moves m \
             JOIN project_operations o ON o.id = m.project_operation_id \
             WHERE m.project_id = ?1 AND o.kind = 'archive' \
             ORDER BY o.reserved_at DESC LIMIT 1",
        )
        .bind(project_id.to_string())
        .fetch_optional(&mut *snapshot)
        .await?;
        let run = if let Some(row) = row {
            let id = parse_uuid(&row.try_get::<String, _>("storage_operation_id")?)?;
            Some(read_archive(&mut snapshot, id).await?)
        } else {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1)")
                    .bind(project_id.to_string())
                    .fetch_one(&mut *snapshot)
                    .await?;
            if !exists {
                return Err(LibraryError::NotFound(format!("project {project_id}")));
            }
            None
        };
        snapshot.rollback().await?;
        Ok(run)
    }

    /// Every archive a stop left unsettled: one with a move that has no
    /// outcome, a Closing Project's whose operation is still active, or one
    /// whose storage operation is still Running (every item settled before
    /// the operation did).
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt record.
    pub async fn unsettled_archives(&self) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT m.storage_operation_id FROM archive_moves m \
             LEFT JOIN project_operations o ON o.id = m.project_operation_id \
             JOIN storage_operations s ON s.id = m.storage_operation_id \
             WHERE m.outcome IS NULL OR o.state = 'active' OR s.state = 'running' ORDER BY 1",
        )
        .fetch_all(&mut *conn)
        .await?;
        ids.iter().map(|id| parse_uuid(id)).collect()
    }

    /// The archive copy of move `seq` verified: move the frame's catalog
    /// record to it, keeping its id, decisions and memberships and rebinding
    /// the bases bound to the observation it left. Its kept-View links are
    /// repointed after this and recorded one by one
    /// ([`Catalog::record_kept_link_repoint`]).
    ///
    /// # Errors
    /// `IdentityConflict` when the record changed since review or the
    /// catalog records another frame at the destination; `InvalidInput`
    /// for a settled or repointed move.
    pub async fn record_archive_repoint(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        to_fingerprint: &ObservationFingerprint,
    ) -> Result<()> {
        if to_fingerprint.content_sha256.is_none() {
            return Err(invalid("a verified archive copy carries its digest"));
        }
        write_txn!(self, |conn| {
            let step = read_move(conn, storage_operation_id, seq).await?;
            if step.outcome.is_some() || step.repointed {
                return Err(invalid(format!("archive move {seq} already moved its record")));
            }
            let at = move_asset_record(
                conn,
                &RecordMove {
                    asset_id: step.asset_id,
                    from_location_id: step.from_location_id,
                    from_path: &step.from_path,
                    from_fingerprint: &step.from_fingerprint,
                    to_location_id: step.to_location_id,
                    to_path: &step.to_path,
                    to_fingerprint,
                },
            )
            .await?;
            sqlx::query(
                "UPDATE archive_moves SET repointed_at = ?3 \
                 WHERE storage_operation_id = ?1 AND seq = ?2",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .bind(&at)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// Record that `link`, one of move `seq`'s kept-View links, now reads the
    /// archive copy, with the link's new no-follow `identity` (D-W111).
    ///
    /// # Errors
    /// `InvalidInput` before the move's record moved; `PersistenceFailure`
    /// when the schema refuses it (an open Project's View).
    pub async fn record_kept_link_repoint(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        link: &KeptViewLink,
        identity: &FileIdentity,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let step = read_move(conn, storage_operation_id, seq).await?;
            if !step.repointed {
                return Err(invalid(format!("archive move {seq} has not moved its record yet")));
            }
            let sha256 = load_asset(conn, step.asset_id)
                .await?
                .fingerprint
                .content_sha256
                .ok_or_else(|| corrupt("archived frame digest"))?;
            sqlx::query(
                "INSERT INTO view_entry_repoints (project_id, generation, seq, \
                 storage_operation_id, target_location_id, target_path, sha256, \
                 link_identity, repointed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(link.project_id.to_string())
            .bind(super::super::db_revision(link.generation)?)
            .bind(i64::from(link.seq))
            .bind(storage_operation_id.to_string())
            .bind(step.to_location_id.to_string())
            .bind(path_key(&step.to_path))
            .bind(&sha256)
            .bind(to_json(identity)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// Record, before the journal settles a file's retirement, the kept-View
    /// link its final check refused (`None`: the check passed, so none is
    /// held). A restart between the journal's write and the move's
    /// settlement then still settles the move refused at that link.
    ///
    /// # Errors
    /// `PersistenceFailure` for a move that does not exist.
    pub async fn record_archive_link_check(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        refused: Option<&KeptViewLink>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query(
                "DELETE FROM archive_move_refused_links \
                 WHERE storage_operation_id = ?1 AND seq = ?2",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .execute(&mut *conn)
            .await?;
            if let Some(link) = refused {
                sqlx::query(
                    "INSERT INTO archive_move_refused_links \
                     (storage_operation_id, seq, project_id, generation, entry_seq) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .bind(storage_operation_id.to_string())
                .bind(i64::from(seq))
                .bind(link.project_id.to_string())
                .bind(super::super::db_revision(link.generation)?)
                .bind(i64::from(link.seq))
                .execute(&mut *conn)
                .await?;
            }
        });
        Ok(())
    }

    /// Settle archive move `seq` with its outcome, and what it was refused at.
    /// `link` is the kept-View link a [`ArchiveRefused::ViewLink`] refusal
    /// names.
    ///
    /// # Errors
    /// `PersistenceFailure` for a move already settled.
    pub async fn settle_archive_move(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        outcome: ArchiveMoveOutcome,
        reason: Option<&ItemReason>,
        refused: Option<ArchiveRefused>,
        link: Option<&KeptViewLink>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            settle_move(conn, storage_operation_id, seq, outcome, reason, refused, link).await?;
        });
        Ok(())
    }

    /// Settle journal item `seq` with `change` and its archive move with
    /// `outcome` in one transaction, so a restart never reads the item
    /// settled without the move's outcome and what refused it. The last
    /// item settles its storage operation in the same transaction.
    ///
    /// # Errors
    /// As [`Catalog::advance_storage_item`] and [`Catalog::settle_archive_move`].
    #[allow(clippy::too_many_arguments)]
    pub async fn settle_archive_item(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        expected: Revision,
        change: &ItemChange,
        outcome: ArchiveMoveOutcome,
        reason: &ItemReason,
        refused: ArchiveRefused,
        link: Option<&KeptViewLink>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            storage::advance_item(conn, storage_operation_id, seq, expected, change).await?;
            settle_move(
                conn,
                storage_operation_id,
                seq,
                outcome,
                Some(reason),
                Some(refused),
                link,
            )
            .await?;
            storage::settle_when_done(conn, storage_operation_id).await?;
        });
        Ok(())
    }

    /// Reopen settled archive move `seq` for a retry (STO-FR-08): its journal
    /// item resumes at `resume` with `written` as its recorded copy, the move
    /// loses its outcome and the journal operation runs again. Only the
    /// recorded work resumes: `DestinationVerified` needs a copy the journal
    /// recorded verified, `Installed` a recorded copy it never verified,
    /// `Pending` none. A kept original's Copy already settled `Copied`: it
    /// resumes at `Settled`, which leaves the journal item as it is and
    /// reopens only the move's record and reference work.
    ///
    /// # Errors
    /// `Conflict` when the journal item is no longer at `expected`;
    /// `InvalidInput` for a file that is not retryable or a resume the
    /// journal can't back.
    pub async fn reopen_archive_move(
        &self,
        storage_operation_id: Uuid,
        seq: u32,
        expected: Revision,
        resume: ItemPhase,
        written: Option<&WrittenCopy>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let run = read_archive(conn, storage_operation_id).await?;
            let step = run
                .moves
                .iter()
                .find(|step| step.seq == seq)
                .ok_or_else(|| LibraryError::NotFound(format!("archive move {seq}")))?;
            if step.item_revision != expected {
                return Err(super::super::conflict(storage_operation_id, step.item_revision));
            }
            if !run.retryable(seq) {
                return Err(invalid(format!("archive file {seq} has no recorded work to retry")));
            }
            let backed = match resume {
                ItemPhase::Pending => written.is_none(),
                ItemPhase::Installed => written.is_some() && !step.destination_verified,
                ItemPhase::DestinationVerified => written.is_some() && step.destination_verified,
                ItemPhase::Settled => step.item_outcome == Some(ItemOutcome::Copied),
                _ => false,
            };
            if !backed {
                return Err(invalid(format!(
                    "archive file {seq} can't resume at {resume:?} from its journal"
                )));
            }
            let at = now()?;
            if resume == ItemPhase::Settled {
                // The journal item stays Copied, but this retry is a new
                // attempt: a request made against the earlier revision no
                // longer applies.
                sqlx::query(
                    "UPDATE storage_items SET revision = revision + 1, updated_at = ?3 \
                     WHERE op_id = ?1 AND seq = ?2 AND phase = 'settled'",
                )
                .bind(storage_operation_id.to_string())
                .bind(i64::from(seq))
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE storage_items SET phase = ?3, outcome = NULL, reason = NULL, \
                     written = ?4, revision = revision + 1, updated_at = ?5 \
                     WHERE op_id = ?1 AND seq = ?2 AND phase = 'settled'",
                )
                .bind(storage_operation_id.to_string())
                .bind(i64::from(seq))
                .bind(to_text(&resume)?)
                .bind(written.map(to_json).transpose()?)
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
            sqlx::query(
                "UPDATE storage_operations SET state = 'running', revision = revision + 1, \
                 updated_at = ?2 WHERE id = ?1 AND state <> 'running'",
            )
            .bind(storage_operation_id.to_string())
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            sqlx::query(
                "UPDATE archive_moves SET outcome = NULL, reason = NULL \
                 WHERE storage_operation_id = ?1 AND seq = ?2",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .execute(&mut *conn)
            .await?;
            // The move settles again: its settlement (when and what refused
            // it) is written with that outcome.
            sqlx::query(
                "DELETE FROM archive_move_settlements \
                 WHERE storage_operation_id = ?1 AND seq = ?2",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .execute(&mut *conn)
            .await?;
            sqlx::query(
                "DELETE FROM archive_move_refused_links \
                 WHERE storage_operation_id = ?1 AND seq = ?2",
            )
            .bind(storage_operation_id.to_string())
            .bind(i64::from(seq))
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// Settle an archive whose every move carries an outcome: Wrap up's
    /// operation settles, and its Closing Project becomes Archived when a
    /// record moved to the archive, else Closed. Returns that lifecycle.
    ///
    /// # Errors
    /// `InvalidInput` while a move has no outcome.
    pub async fn settle_archive(
        &self,
        storage_operation_id: Uuid,
    ) -> Result<Option<ProjectLifecycle>> {
        Ok(write_txn!(self, |conn| {
            let run = read_archive(conn, storage_operation_id).await?;
            if run.moves.iter().any(|step| step.outcome.is_none()) {
                return Err(invalid("an archive settles once every file has an outcome"));
            }
            let Some(operation) = &run.project_operation else { return Ok(None) };
            if operation.state == platevault_model::ProjectOperationState::Active {
                project_operations::settle_operation(conn, operation.id).await?;
            }
            let current: String =
                sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
                    .bind(operation.project_id.to_string())
                    .fetch_one(&mut *conn)
                    .await?;
            let current: ProjectLifecycle = from_text(&current)?;
            if current == ProjectLifecycle::Closing {
                let next = if run.moves.iter().any(|step| step.repointed) {
                    ProjectLifecycle::Archived
                } else {
                    ProjectLifecycle::Closed
                };
                let next = current.transition(next)?;
                sqlx::query("UPDATE projects SET lifecycle = ?2, updated_at = ?3 WHERE id = ?1")
                    .bind(operation.project_id.to_string())
                    .bind(to_text(&next)?)
                    .bind(now()?)
                    .execute(&mut *conn)
                    .await?;
                Some(next)
            } else {
                Some(current)
            }
        }))
    }
}
