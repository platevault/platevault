// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import records (spec 071 STO-IMP-FR-01..06/08): saved sources, the recorded
//! preview and each item's route, evidence and phase.
//!
//! The catalog only records; it never reads or writes the files an item
//! names. A preview is revised by compare-and-swap on its revision, so Start
//! approves exactly the items the user saw. Once started, the import's runner
//! records each item's phase and storage journal item as its transfer advances.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use platevault_model::{
    camera_choice_state, camera_question, CameraChoiceState, CaptureMetadata, DecisionBinding,
    EntryEvidence, ExpectedSession, FileIdentity, FramingMargins, FrozenSession, ImportAnswer,
    ImportAnswerOutcome, ImportAnswerRecord, ImportAnswerRefusal, ImportBlock,
    ImportCalibrationChoice, ImportCameraQuestion, ImportChoice, ImportDecision,
    ImportDecisionKind, ImportDraft, ImportDuplicate, ImportItem, ImportItemPhase,
    ImportItemRecord, ImportMode, ImportRecord, ImportRig, ImportRoot, ImportState,
    ImportTargetChoice, InputKind, InputRef, IssueKind, ItemReason, LibraryError, LibraryErrorCode,
    LocationRole, NamingFallback, NamingFrameType, NativePath, ObservationFingerprint, ReasonCode,
    Revision, SavedSource, SettleObservation, SourceEpoch, SplitLimits, StorageRef, UnknownFilter,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Column, Connection, Row, TypeInfo, ValueRef};
use uuid::Uuid;

use super::{
    conflict, db_size, from_json, from_text, issues, now, parse_uuid, path_from_key, path_key,
    revision, to_json, to_text, Catalog, Result,
};

mod answers;
mod raw;
pub use raw::*;
mod rows;
pub use rows::*;
mod session_write;
pub use session_write::*;

impl Catalog {
    /// Save a mounted folder under a name for Import new.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or a relative path; `Conflict` when the
    /// folder is already saved.
    pub async fn save_import_source(&self, name: &str, path: &NativePath) -> Result<SavedSource> {
        let name = name.trim();
        if name.is_empty() {
            return Err(LibraryError::InvalidInput("a saved source needs a name".into()));
        }
        if !path.to_path_buf()?.is_absolute() {
            return Err(LibraryError::InvalidInput("an import source path is absolute".into()));
        }
        let id = Uuid::new_v4();
        let source = write_txn!(self, |conn| {
            let existing: Option<String> =
                sqlx::query_scalar("SELECT id FROM import_sources WHERE path = ?1")
                    .bind(path_key(path))
                    .fetch_optional(&mut *conn)
                    .await?;
            if let Some(existing) = existing {
                return Err(conflict(parse_uuid(&existing)?, 1));
            }
            sqlx::query(
                "INSERT INTO import_sources (id, name, path, last_imported_at, created_at) \
                 VALUES (?1, ?2, ?3, NULL, ?4)",
            )
            .bind(id.to_string())
            .bind(name)
            .bind(path_key(path))
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            load_source(conn, id).await?
        });
        Ok(source)
    }

    /// Record what the folder at import source `path` is now: `seen` is its
    /// identity, `None` while nothing can be read there (STO-IMP-FR-06).
    ///
    /// The epoch belongs to the folder, not to the path: every spelling that
    /// was ever seen at a folder (by its components, [`source_key`], or by
    /// the folder's identity: a link, a folded case) shares its epoch and
    /// its last seen presence for good, also while the folder is gone. A
    /// folder seen gone through any spelling, or seen back after that, moves
    /// the epoch; so does a path leaving the folder for another. Epochs are
    /// drawn from one counter, so a value is never handed out twice.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn observe_import_source(
        &self,
        path: &NativePath,
        seen: Option<&FileIdentity>,
    ) -> Result<SourceEpoch> {
        let key = source_key(path);
        let epoch = write_txn!(self, |conn| {
            let at: Option<i64> =
                sqlx::query_scalar("SELECT folder FROM import_source_paths WHERE path = ?1")
                    .bind(&key)
                    .fetch_optional(&mut *conn)
                    .await?;
            let (folder, epoch) = match seen {
                Some(seen) => {
                    let (folder, epoch) = match seen_folder(conn, seen).await? {
                        Some((folder, epoch, true)) => (folder, epoch),
                        Some((folder, _, false)) => {
                            (folder, move_folder(conn, folder, true).await?)
                        }
                        None => {
                            let epoch = next_epoch(conn).await?;
                            let folder = sqlx::query_scalar(
                                "INSERT INTO import_source_folders (identity, epoch, present) \
                                 VALUES (?1, ?2, 1) RETURNING id",
                            )
                            .bind(to_json(seen)?)
                            .bind(epoch)
                            .fetch_one(&mut *conn)
                            .await?;
                            (folder, epoch)
                        }
                    };
                    if let Some(left) = at.filter(|&left| left != folder) {
                        move_folder(conn, left, false).await?;
                    }
                    (folder, SourceEpoch { epoch: as_epoch(epoch), available: true })
                }
                None => {
                    if let Some(folder) = at {
                        let (epoch, present): (i64, bool) = sqlx::query_as(
                            "SELECT epoch, present FROM import_source_folders WHERE id = ?1",
                        )
                        .bind(folder)
                        .fetch_one(&mut *conn)
                        .await?;
                        let epoch =
                            if present { move_folder(conn, folder, false).await? } else { epoch };
                        (folder, SourceEpoch { epoch: as_epoch(epoch), available: false })
                    } else {
                        let epoch = next_epoch(conn).await?;
                        let folder = sqlx::query_scalar(
                            "INSERT INTO import_source_folders (identity, epoch, present) \
                             VALUES (NULL, ?1, 0) RETURNING id",
                        )
                        .bind(epoch)
                        .fetch_one(&mut *conn)
                        .await?;
                        (folder, SourceEpoch { epoch: as_epoch(epoch), available: false })
                    }
                }
            };
            sqlx::query(
                "INSERT INTO import_source_paths (path, folder) VALUES (?1, ?2) \
                 ON CONFLICT (path) DO UPDATE SET folder = excluded.folder",
            )
            .bind(&key)
            .bind(folder)
            .execute(&mut *conn)
            .await?;
            epoch
        });
        Ok(epoch)
    }

    /// Every saved source, by name.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn import_sources(&self) -> Result<Vec<SavedSource>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT id, name, path, last_imported_at, created_at FROM import_sources \
             ORDER BY name, id",
        )
        .fetch_all(&mut *conn)
        .await?;
        rows.iter().map(source_from_row).collect()
    }

    /// # Errors
    /// `NotFound` for an unknown source.
    pub async fn import_source(&self, id: Uuid) -> Result<SavedSource> {
        let mut conn = self.reader().await?;
        load_source(&mut conn, id).await
    }

    /// Record a new preview. Nothing on disk changes.
    ///
    /// # Errors
    /// `NotFound` for an unknown saved source; `InvalidInput` for items whose
    /// sequence numbers are not `0..n` in order.
    pub async fn record_import(&self, draft: &ImportDraft) -> Result<ImportRecord> {
        check_sequence(&draft.items)?;
        let id = Uuid::new_v4();
        let record = write_txn!(self, |conn| {
            if let Some(source) = draft.source_id {
                load_source(conn, source).await?;
            }
            let at = now()?;
            sqlx::query(
                "INSERT INTO import_operations (id, source_id, source_path, source_identity, \
                 mode, state, choices, revision, created_at, updated_at, settled_at) \
                 VALUES (?1, ?2, ?3, ?4, NULL, 'previewed', '[]', 1, ?5, ?5, NULL)",
            )
            .bind(id.to_string())
            .bind(draft.source_id.map(|source| source.to_string()))
            .bind(path_key(&draft.source_path))
            .bind(to_json(&draft.source_identity)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            for item in &draft.items {
                insert_item(conn, id, item).await?;
            }
            load_import(conn, id).await?
        });
        Ok(record)
    }

    /// # Errors
    /// `NotFound` for an unknown import.
    pub async fn import_record(&self, id: Uuid) -> Result<ImportRecord> {
        let mut conn = self.reader().await?;
        load_import_snapshot(&mut conn, id, || async {}).await
    }

    /// The imports in `states`, most recently updated first, read in one
    /// snapshot. With `settled_with_failures`, a Settled import is read only
    /// when it falls short (`ImportSummary::falls_short`): an item Failed or
    /// stayed Uncertain, or kept its source with a verification reason, so a
    /// list of failed and partial imports never loads every import that
    /// settled cleanly. An import whose issue ([`IssueKind::of_import`]) the
    /// user dismissed is left out: an interrupted one until Retry forgets the
    /// dismissal, a settled one for good.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable record.
    pub async fn import_records(
        &self,
        states: &[ImportState],
        settled_with_failures: bool,
    ) -> Result<Vec<ImportRecord>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let rows = sqlx::query(
            "SELECT o.id, o.state FROM import_operations o \
             WHERE o.state IN (SELECT value FROM json_each(?1)) \
             AND (?2 = 0 OR o.state <> 'settled' OR EXISTS (SELECT 1 FROM import_items i \
                 WHERE i.op_id = o.id AND (i.phase IN ('failed', 'uncertain') \
                 OR (i.phase = 'source_kept' AND json_extract(i.reason, '$.code') IN \
                     (SELECT value FROM json_each(?3)))))) \
             ORDER BY o.updated_at DESC, o.id",
        )
        .bind(to_json(&states)?)
        .bind(settled_with_failures)
        .bind(to_json(&ReasonCode::VERIFICATION)?)
        .fetch_all(&mut *snapshot)
        .await?;
        let dismissed = issues::dismissals(&mut snapshot).await?;
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
            let state: ImportState = from_text(&row.try_get::<String, _>("state")?)?;
            let issue = IssueKind::of_import(state);
            if issue.is_some_and(|kind| issues::is_dismissed(&dismissed, kind, id)) {
                continue;
            }
            records.push(load_import(&mut snapshot, id).await?);
        }
        snapshot.rollback().await?;
        Ok(records)
    }

    /// Replace a preview's source identity, choices, split limits and items
    /// (a recheck observes the source again and may add files). With
    /// `read_epoch`, the write also needs that availability epoch of the
    /// source to be current (STO-IMP-FR-06). A column whose value this write
    /// leaves as it was stays byte for byte; a changed one is merged onto the
    /// stored JSON ([`crate::keep_unknown`]). Answers the record and the
    /// preview's raw before-image, which an Undo restores with
    /// [`Self::restore_import`] (063 FR-029).
    ///
    /// # Errors
    /// `Conflict` for a stale `expected` revision or a moved epoch;
    /// `InvalidInput` once the import has started, for items not numbered
    /// `0..n` or for limits out of range.
    #[allow(clippy::too_many_arguments)] // one write of a preview's whole state
    pub async fn revise_import(
        &self,
        id: Uuid,
        expected: Revision,
        read_epoch: Option<u64>,
        source_identity: &FileIdentity,
        choices: &[ImportChoice],
        split_override: Option<&SplitLimits>,
        items: &[ImportItemRecord],
    ) -> Result<(ImportRecord, ImportBefore)> {
        if let Some(limits) = split_override {
            limits.validate()?;
        }
        check_sequence(items)?;
        let record = write_txn!(self, |conn| {
            let (state, current) = operation_head(conn, id).await?;
            if current != expected {
                return Err(conflict(id, current));
            }
            if let Some(read_epoch) = read_epoch {
                require_epoch(conn, id, current, read_epoch, false).await?;
            }
            if state != ImportState::Previewed {
                // A started job is frozen: its decisions change no more.
                return Err(conflict(id, current));
            }
            let before_items = RawRows::read(conn, id).await?;
            append_answer_changes(conn, id, items).await?;
            // Surviving items are updated in place, so the columns this build
            // doesn't name keep their values; only removed items are deleted.
            let last = items.last().map_or(-1, |item| i64::from(item.item.seq));
            sqlx::query("DELETE FROM import_items WHERE op_id = ?1 AND seq > ?2")
                .bind(id.to_string())
                .bind(last)
                .execute(&mut *conn)
                .await?;
            for item in items {
                write_item(conn, id, item).await?;
            }
            let (stored_identity, stored_choices, stored_split): (String, String, Option<String>) =
                sqlx::query_as(
                    "SELECT source_identity, choices, split_override FROM import_operations \
                     WHERE id = ?1",
                )
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
            let identity = patched(&stored_identity, source_identity)?;
            let chosen = patched(&stored_choices, &choices)?;
            let split = patched_opt(stored_split.as_deref(), split_override)?;
            sqlx::query(
                "UPDATE import_operations SET source_identity = ?2, choices = ?3, \
                 split_override = ?5, revision = revision + 1, updated_at = ?4 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(identity)
            .bind(chosen)
            .bind(now()?)
            .bind(split)
            .execute(&mut *conn)
            .await?;
            let before = ImportBefore { split_override: stored_split, items: before_items };
            (load_import(conn, id).await?, before)
        });
        Ok(record)
    }

    /// Undo of a [`Self::revise_import`]: write `before`, the raw
    /// `split_override` column and item rows it answered, back exactly, while
    /// the preview is still at `after`; the revision it leaves (063 FR-029).
    ///
    /// # Errors
    /// `Conflict` for a stale `after`; `InvalidInput` once the import has started.
    pub async fn restore_import(
        &self,
        id: Uuid,
        after: Revision,
        before: &ImportBefore,
    ) -> Result<Revision> {
        Ok(write_txn!(self, |conn| {
            require_preview(conn, id, after).await?;
            sqlx::query("DELETE FROM import_items WHERE op_id = ?1")
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            before.items.write(conn).await?;
            sqlx::query(
                "UPDATE import_operations SET split_override = ?2, revision = revision + 1, \
                 updated_at = ?3 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(before.split_override.as_deref())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            after + 1
        }))
    }

    /// Start a previewed import: record its mode and the framing `margins` it
    /// splits with from now on, and approve exactly its Ready items, which
    /// become Pending. Nothing on disk changes. Every Ready item's evidence
    /// must have been read under `read_epoch`, the source's current
    /// availability epoch, with the source there (STO-IMP-FR-06).
    ///
    /// # Errors
    /// `Conflict` for a stale `expected` revision, a moved epoch or a Ready
    /// item read under another; `InvalidInput` once started
    /// or when no item is Ready; `InvalidField` on `cameraChoice`, naming the
    /// files, when a Ready item still needs a camera answer.
    pub async fn start_import(
        &self,
        id: Uuid,
        expected: Revision,
        read_epoch: u64,
        mode: ImportMode,
        margins: &FramingMargins,
        frozen: &[FrozenSession],
    ) -> Result<ImportRecord> {
        margins.validate()?;
        let record = write_txn!(self, |conn| {
            let (state, current) = operation_head(conn, id).await?;
            if current != expected {
                return Err(conflict(id, current));
            }
            if state != ImportState::Previewed {
                return Err(conflict(id, current));
            }
            require_epoch(conn, id, current, read_epoch, true).await?;
            let unread: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM import_items WHERE op_id = ?1 AND phase = 'ready' \
                 AND coalesce(json_extract(detail, '$.readEpoch') <> ?2, 1)",
            )
            .bind(id.to_string())
            .bind(i64::try_from(read_epoch).unwrap_or(i64::MAX))
            .fetch_one(&mut *conn)
            .await?;
            if unread > 0 {
                return Err(conflict(id, current));
            }
            settle_cameras(conn, id).await?;
            freeze_receivers(conn, id, frozen).await?;
            let approved = sqlx::query(
                "UPDATE import_items SET phase = 'pending' WHERE op_id = ?1 AND phase = 'ready'",
            )
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if approved == 0 {
                return Err(LibraryError::InvalidInput("no item is ready to import".into()));
            }
            sqlx::query(
                "UPDATE import_operations SET mode = ?2, state = 'running', started_margins = ?4, \
                 revision = revision + 1, updated_at = ?3 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(to_text(&mode)?)
            .bind(now()?)
            .bind(to_json(margins)?)
            .execute(&mut *conn)
            .await?;
            load_import(conn, id).await?
        });
        Ok(record)
    }

    /// Record the execution progress of started items: phase, reason,
    /// landing, indexing and their current storage journal item.
    ///
    /// # Errors
    /// `InvalidInput` unless the import is running or interrupted, or for an
    /// item of another source path; `NotFound` for an unknown item.
    pub async fn record_import_progress(
        &self,
        id: Uuid,
        items: &[ImportItemRecord],
    ) -> Result<ImportRecord> {
        let record = write_txn!(self, |conn| {
            let (state, _) = operation_head(conn, id).await?;
            if !matches!(state, ImportState::Running | ImportState::Interrupted) {
                return Err(LibraryError::InvalidInput(
                    "only a started, unsettled import records progress".into(),
                ));
            }
            for item in items {
                update_item(conn, id, item).await?;
            }
            sqlx::query(
                "UPDATE import_operations SET revision = revision + 1, updated_at = ?2 \
                 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            load_import(conn, id).await?
        });
        Ok(record)
    }

    /// Move a started import between Running and Interrupted, or settle it.
    /// Settling records when its saved source was last imported.
    ///
    /// # Errors
    /// `InvalidInput` for a preview, a settled import, or settling while an
    /// approved item is still Pending or Landed.
    pub async fn set_import_state(&self, id: Uuid, next: ImportState) -> Result<ImportRecord> {
        let record = write_txn!(self, |conn| {
            let (state, _) = operation_head(conn, id).await?;
            let allowed = matches!(state, ImportState::Running | ImportState::Interrupted)
                && next != ImportState::Previewed;
            if !allowed {
                return Err(LibraryError::InvalidInput(format!(
                    "an import cannot go from {state:?} to {next:?}"
                )));
            }
            let at = now()?;
            if next == ImportState::Settled {
                let open: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM import_items WHERE op_id = ?1 \
                     AND phase IN ('pending', 'landed')",
                )
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
                if open > 0 {
                    return Err(LibraryError::InvalidInput(format!(
                        "{open} approved item(s) have no outcome yet"
                    )));
                }
                sqlx::query(
                    "UPDATE import_sources SET last_imported_at = ?2 WHERE id = \
                     (SELECT source_id FROM import_operations WHERE id = ?1)",
                )
                .bind(id.to_string())
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
            if state == ImportState::Interrupted && next != ImportState::Interrupted {
                // Its interrupted issue ends; interrupting it again is a new one (D-W158).
                issues::forget_dismissal(conn, IssueKind::WorkInterrupted, id).await?;
            }
            sqlx::query(
                "UPDATE import_operations SET state = ?2, revision = revision + 1, \
                 updated_at = ?3, settled_at = CASE WHEN ?2 = 'settled' THEN ?3 END \
                 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(to_text(&next)?)
            .bind(&at)
            .execute(&mut *conn)
            .await?;
            load_import(conn, id).await?
        });
        Ok(record)
    }

    /// SHA-256 digests of frames imported from a saved source by other
    /// imports, each with the earliest import that landed it.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn imported_from_source(
        &self,
        source_id: Uuid,
        excluding: Uuid,
    ) -> Result<HashMap<String, Uuid>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT i.sha256, o.id FROM import_items i \
             JOIN import_operations o ON o.id = i.op_id \
             WHERE o.source_id = ?1 AND o.id <> ?2 AND i.sha256 IS NOT NULL \
             AND i.phase IN ('landed', 'copied', 'moved', 'source_kept') \
             ORDER BY o.created_at DESC, o.id DESC",
        )
        .bind(source_id.to_string())
        .bind(excluding.to_string())
        .fetch_all(&mut *conn)
        .await?;
        let mut imported = HashMap::with_capacity(rows.len());
        for row in rows {
            imported.insert(row.try_get("sha256")?, parse_uuid(&row.try_get::<String, _>("id")?)?);
        }
        Ok(imported)
    }

    /// Live frames of active locations that hold, or may hold, these bytes: a
    /// frame whose recorded digest is `sha256`, and an unhashed frame of the
    /// same size and observed DATE-OBS (identical bytes share both), each with
    /// its proven current digest: the durable identity's, with no rehash owed
    /// (PIX-FR-01). A recorded digest is history, never proof: a frame whose
    /// identity was invalidated since reads `None` and must be hashed. Missing
    /// frames are left out.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn content_candidates(
        &self,
        sha256: &str,
        size_bytes: u64,
        date_obs: Option<&str>,
    ) -> Result<Vec<(Uuid, Option<String>)>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT a.id, CASE WHEN a.verification_pending <> 0 THEN NULL \
             WHEN i.asset_id IS NULL THEN a.content_sha256 ELSE i.current_digest END AS proven \
             FROM live_assets a \
             JOIN locations l ON l.id = a.location_id \
             LEFT JOIN asset_identity i ON i.asset_id = a.id \
             WHERE l.lifecycle = 'active' AND a.availability <> 'missing' \
             AND (a.content_sha256 = ?1 OR i.current_digest = ?1 \
             OR ((a.content_sha256 IS NULL OR proven IS NULL) AND a.size_bytes = ?2 \
             AND json_extract(a.observed, '$.dateObs') IS ?3)) \
             ORDER BY proven IS NULL, a.id",
        )
        .bind(sha256)
        .bind(db_size(size_bytes)?)
        .bind(date_obs)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| Ok((parse_uuid(&row.try_get::<String, _>("id")?)?, row.try_get("proven")?)))
            .collect()
    }

    /// Rigs confirmed on current sessions whose live frames come from this
    /// camera and telescope (trimmed header values; no telescope matches
    /// frames without one), by name.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn confirmed_rigs_for(
        &self,
        camera: &str,
        telescope: Option<&str>,
    ) -> Result<Vec<(Uuid, String)>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT DISTINCT x.equipment_id, e.name FROM associations x \
             JOIN equipment e ON e.id = x.equipment_id \
             JOIN sessions s ON s.id = x.session_id AND s.superseded_by IS NULL \
             JOIN live_assets a ON a.session_id = s.id \
             WHERE x.kind = 'equipment' AND x.state = 'confirmed' \
             AND trim(json_extract(a.effective, '$.camera')) = ?1 \
             AND nullif(trim(json_extract(a.effective, '$.telescope')), '') IS ?2 \
             ORDER BY e.name, x.equipment_id",
        )
        .bind(camera)
        .bind(telescope)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok((parse_uuid(&row.try_get::<String, _>("equipment_id")?)?, row.try_get("name")?))
            })
            .collect()
    }

    /// The live frame indexed at a location-relative path, with the identity
    /// it was observed with.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn live_asset_at(
        &self,
        location_id: Uuid,
        relative_path: &NativePath,
    ) -> Result<Option<(Uuid, FileIdentity)>> {
        let mut conn = self.reader().await?;
        let row = sqlx::query(
            "SELECT id, fingerprint FROM live_assets WHERE location_id = ?1 AND path_key = ?2",
        )
        .bind(location_id.to_string())
        .bind(path_key(relative_path))
        .fetch_optional(&mut *conn)
        .await?;
        row.map(|row| {
            let fingerprint: ObservationFingerprint =
                from_json(&row.try_get::<String, _>("fingerprint")?)?;
            Ok((parse_uuid(&row.try_get::<String, _>("id")?)?, fingerprint.identity))
        })
        .transpose()
    }
}
#[cfg(test)]
mod tests {
    use platevault_model::{
        FileIdentity, ImportDraft, NativePath, PathSensitivity, VolumeIdentity,
    };

    use super::*;

    // An import with no items; a second connection then commits a valid item
    // between the snapshot reader's row read and its items read.
    #[tokio::test]
    async fn import_reads_row_and_items_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let draft = ImportDraft {
            source_id: None,
            source_path: NativePath::from_path(dir.path()),
            source_identity: FileIdentity {
                volume: VolumeIdentity {
                    filesystem: "apfs".into(),
                    stable_id: Some("test-volume".into()),
                    file_ids_stable: true,
                    case: PathSensitivity::Sensitive,
                    normalization: PathSensitivity::Sensitive,
                },
                file_id: Some("1".into()),
            },
            items: Vec::new(),
        };
        let record = catalog.record_import(&draft).await.unwrap();
        let id = record.id.to_string();
        let mut conn = catalog.reader().await.unwrap();
        let relative = NativePath::from_path(std::path::Path::new("a.fits"));
        let source = path_key(&NativePath::from_path(&dir.path().join("a.fits")));
        let detail = serde_json::json!({
            "relativePath": relative,
            "sizeBytes": 5,
            "excluded": false,
            "fallbacks": [],
            "landed": false,
            "indexed": false,
        })
        .to_string();
        let read = load_import_snapshot(&mut conn, record.id, || async {
            let mut writer = catalog.writer().await.unwrap();
            sqlx::query(
                "INSERT INTO import_items (op_id, seq, source_path, phase, detail) \
                 VALUES (?1, 0, ?2, 'ready', ?3)",
            )
            .bind(&id)
            .bind(&source)
            .bind(&detail)
            .execute(&mut *writer)
            .await
            .unwrap();
            drop(writer);
        })
        .await
        .unwrap();
        drop(conn);
        assert!(read.items.is_empty(), "{read:?}");
        let fresh = catalog.import_record(record.id).await.unwrap();
        assert_eq!(fresh.items.len(), 1, "the writer committed after the first read");
        assert_eq!(fresh.items[0].item.relative_path, relative);
        assert_eq!(fresh.items[0].item.size_bytes, 5);
        catalog.close().await.unwrap();
    }

    /// STO-IMP-FR-06: one key per folder spelling, by components, never by
    /// text prefix.
    #[test]
    fn a_source_key_is_its_components() {
        let unix = |text: &str| source_key(&NativePath::UnixBytes(text.as_bytes().to_vec()));
        let windows =
            |text: &str| source_key(&NativePath::WindowsUtf16(text.encode_utf16().collect()));
        for same in ["/a/card/", "/a//card", "/a/./card", "//a/card//"] {
            assert_eq!(unix(same), unix("/a/card"), "{same}");
        }
        assert_ne!(unix("/a/b"), unix("/a/bc"));
        assert_ne!(unix("/a/b/"), unix("/a/bc"));
        assert_ne!(unix("/a/b/../c"), unix("/a/c"), "a link may stand before ..");
        assert_ne!(unix("/a/Card"), unix("/a/card"), "Unix names keep their case");
        assert_eq!(windows(r"E:\DCIM\"), windows("e:/dcim"));
        assert_ne!(windows(r"E:\DCIM"), windows(r"E:\DCIMX"));
        assert_ne!(windows("/a/card"), unix("/a/card"));
    }
}
