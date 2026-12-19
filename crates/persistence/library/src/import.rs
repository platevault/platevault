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

/// `value` as the column to store over `stored`: the one pass-through writer
/// ([`crate::patch_stored`]), so every key the write leaves alone, a newer
/// build's included, keeps its stored bytes.
fn patched<T: Serialize + ?Sized>(stored: &str, value: &T) -> Result<String> {
    crate::patch_stored(Some(stored), value, &[])
}

/// `value` as a nullable column over `stored`: `None` clears it.
fn patched_opt<T: Serialize>(stored: Option<&str>, value: Option<&T>) -> Result<Option<String>> {
    value.map(|value| crate::patch_stored(stored, value, &[])).transpose()
}

/// One SQLite value as stored, for a raw before-image.
#[derive(Clone, Debug, PartialEq)]
enum Raw {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// A preview's rows as stored, column names with each row's values: what an
/// Undo writes back exactly (063 FR-029), columns a newer build added included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawRows {
    columns: Vec<String>,
    rows: Vec<Vec<Raw>>,
}

impl RawRows {
    async fn read(conn: &mut SqliteConnection, id: Uuid) -> Result<Self> {
        let rows = sqlx::query("SELECT * FROM import_items WHERE op_id = ?1 ORDER BY seq")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?;
        let mut raw = Self::default();
        if let Some(first) = rows.first() {
            raw.columns = first.columns().iter().map(|column| column.name().to_owned()).collect();
        }
        for row in &rows {
            let mut values = Vec::with_capacity(raw.columns.len());
            for index in 0..raw.columns.len() {
                let value = row.try_get_raw(index)?;
                values.push(if value.is_null() {
                    Raw::Null
                } else {
                    match value.type_info().name() {
                        "INTEGER" => Raw::Integer(row.try_get(index)?),
                        "REAL" => Raw::Real(row.try_get(index)?),
                        "BLOB" => Raw::Blob(row.try_get(index)?),
                        _ => Raw::Text(row.try_get(index)?),
                    }
                });
            }
            raw.rows.push(values);
        }
        Ok(raw)
    }

    async fn write(&self, conn: &mut SqliteConnection) -> Result<()> {
        let names = self.columns.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>();
        let slots = (1..=names.len()).map(|at| format!("?{at}")).collect::<Vec<_>>();
        let sql = format!(
            "INSERT INTO import_items ({}) VALUES ({})",
            names.join(", "),
            slots.join(", ")
        );
        for row in &self.rows {
            // The names are the table's own, as SQLite reported them.
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
            for value in row {
                query = match value {
                    Raw::Null => query.bind(None::<String>),
                    Raw::Integer(value) => query.bind(*value),
                    Raw::Real(value) => query.bind(*value),
                    Raw::Text(value) => query.bind(value.clone()),
                    Raw::Blob(value) => query.bind(value.clone()),
                };
            }
            query.execute(&mut *conn).await?;
        }
        Ok(())
    }
}

/// A preview as stored before a [`Catalog::revise_import`]: the raw
/// `split_override` column and item rows an Undo puts back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportBefore {
    pub split_override: Option<String>,
    pub items: RawRows,
}

/// The item fields kept in the `detail` column.
// shortcut: the detail is a flat record of independent item flags; group
// them when one more lands.
#[allow(clippy::struct_excessive_bools)]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredDetail {
    relative_path: NativePath,
    size_bytes: u64,
    image_type: Option<String>,
    excluded: bool,
    #[serde(default)]
    framing_label: Option<String>,
    #[serde(default)]
    target_choice: Option<ImportTargetChoice>,
    #[serde(default)]
    target_id: Option<Uuid>,
    #[serde(default)]
    camera_choice: Option<Uuid>,
    #[serde(default)]
    camera: Option<ImportCameraQuestion>,
    role: Option<LocationRole>,
    fallbacks: Vec<NamingFallback>,
    #[serde(default)]
    omitted: Vec<String>,
    rig: Option<ImportRig>,
    unknown_filter: Option<UnknownFilter>,
    duplicate: Option<ImportDuplicate>,
    block: Option<ImportBlock>,
    landed: bool,
    indexed: bool,
    observation: Option<SettleObservation>,
    evidence: Option<EntryEvidence>,
    metadata: Option<CaptureMetadata>,
    written: Option<FileIdentity>,
    #[serde(default)]
    indexed_asset: Option<Uuid>,
    #[serde(default)]
    read_epoch: Option<u64>,
    #[serde(default)]
    change_ns: Option<i64>,
    #[serde(default)]
    added_root: Option<ImportRoot>,
    #[serde(default)]
    decisions: Vec<ImportDecision>,
    #[serde(default)]
    shown: Option<DecisionBinding>,
    #[serde(default)]
    frozen: Vec<FrozenSession>,
    #[serde(default)]
    unapplied: Vec<ImportDecisionKind>,
    #[serde(default)]
    decided: bool,
}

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

    /// Record what became of answer `answer_seq` on `session_id`. Each
    /// outcome is recorded once; an applied answer is never applied there
    /// again.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write fails.
    pub async fn record_answer_outcome(
        &self,
        answer_seq: u64,
        session_id: Uuid,
        outcome: ImportAnswerOutcome,
        detail: Option<&str>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            outcome_row(conn, answer_seq, session_id, outcome, detail).await?;
        });
        Ok(())
    }

    /// What became of each answer of import `id` on each session: (answer
    /// seq, session) to its outcomes, each with its detail.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn answer_outcomes(
        &self,
        id: Uuid,
    ) -> Result<BTreeMap<(u64, Uuid), BTreeMap<ImportAnswerOutcome, Option<String>>>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT p.answer_seq, p.session_id, p.outcome, p.detail \
             FROM import_answer_outcomes p \
             JOIN import_answers a ON a.seq = p.answer_seq WHERE a.op_id = ?1",
        )
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        let mut outcomes: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for row in &rows {
            let seq: i64 = row.try_get("answer_seq")?;
            let seq = u64::try_from(seq)
                .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt answer {seq}")))?;
            let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            let text: String = row.try_get("outcome")?;
            let outcome = ImportAnswerOutcome::parse(&text).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!("corrupt answer outcome {text}"))
            })?;
            outcomes
                .entry((seq, session))
                .or_default()
                .insert(outcome, row.try_get::<Option<String>, _>("detail")?);
        }
        Ok(outcomes)
    }

    /// Record that answers reached sessions: each (answer seq, session,
    /// kind) once. From then on the answer counts toward that kind's target.
    ///
    /// # Errors
    /// `PersistenceFailure` when the write fails.
    pub async fn bind_answer_sessions(&self, reached: &[(u64, Uuid, InputKind)]) -> Result<()> {
        if reached.is_empty() {
            return Ok(());
        }
        write_txn!(self, |conn| {
            let at = now()?;
            for (seq, session_id, kind) in reached {
                sqlx::query(
                    "INSERT OR IGNORE INTO import_answer_sessions \
                     (answer_seq, session_id, kind, recorded_at) VALUES (?1, ?2, ?3, ?4)",
                )
                .bind(seq_value(*seq)?)
                .bind(session_id.to_string())
                .bind(kind.as_str())
                .bind(&at)
                .execute(&mut *conn)
                .await?;
            }
        });
        Ok(())
    }

    /// The (session, kind) pairs answer `seq` reached.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn answer_sessions(&self, seq: u64) -> Result<Vec<(Uuid, InputKind)>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT session_id, kind FROM import_answer_sessions WHERE answer_seq = ?1 \
             ORDER BY session_id, kind",
        )
        .bind(seq_value(seq)?)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                    from_text(&row.try_get::<String, _>("kind")?)?,
                ))
            })
            .collect()
    }

    /// Every entry on `session_id`'s `kind`, by seq: the user's decisions
    /// and the answers of started imports that reached it, each answer with
    /// its import and what became of it there.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn calibration_entries(
        &self,
        session_id: Uuid,
        kind: InputKind,
    ) -> Result<Vec<CalibrationEntry>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT seq, NULL AS op_id, NULL AS items, NULL AS answer FROM calibration_decisions \
                 WHERE session_id = ?1 AND kind = ?2 \
             UNION ALL \
             SELECT a.seq, a.op_id, a.items, a.answer FROM import_answer_sessions b \
                 JOIN import_answers a ON a.seq = b.answer_seq \
                 JOIN import_operations o ON o.id = a.op_id \
                 WHERE b.session_id = ?1 AND b.kind = ?2 AND o.state <> 'previewed' \
             ORDER BY 1",
        )
        .bind(session_id.to_string())
        .bind(kind.as_str())
        .fetch_all(&mut *conn)
        .await?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in &rows {
            let seq: i64 = row.try_get("seq")?;
            let seq = u64::try_from(seq)
                .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt entry {seq}")))?;
            let answer = match row.try_get::<Option<String>, _>("op_id")? {
                None => None,
                Some(op) => Some((
                    parse_uuid(&op)?,
                    ImportAnswerRecord {
                        seq,
                        items: from_json(&row.try_get::<String, _>("items")?)?,
                        answer: from_json(&row.try_get::<String, _>("answer")?)?,
                    },
                )),
            };
            let mut outcomes = std::collections::BTreeSet::new();
            if answer.is_some() {
                let found: Vec<String> = sqlx::query_scalar(
                    "SELECT outcome FROM import_answer_outcomes \
                     WHERE answer_seq = ?1 AND session_id = ?2",
                )
                .bind(seq_value(seq)?)
                .bind(session_id.to_string())
                .fetch_all(&mut *conn)
                .await?;
                for text in found {
                    outcomes.insert(ImportAnswerOutcome::parse(&text).ok_or_else(|| {
                        LibraryError::PersistenceFailure(format!("corrupt answer outcome {text}"))
                    })?);
                }
            }
            entries.push(CalibrationEntry { seq, answer, outcomes });
        }
        Ok(entries)
    }

    /// The imports whose answers can still need a write: those still open
    /// (previewed, running or interrupted), those holding an answer with
    /// no outcome yet, and those with an answer bound only to sessions a
    /// regroup has since superseded, so it binds to their successors.
    ///
    /// shortcut: an answer whose frames are all gone stays in this set and is
    /// read again at each settle point; prune it if that ever costs.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn imports_with_open_answers(&self) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT a.op_id FROM import_answers a \
             JOIN import_operations o ON o.id = a.op_id \
             WHERE o.state IN ('previewed', 'running', 'interrupted') \
                OR NOT EXISTS (SELECT 1 FROM import_answer_outcomes p \
                               WHERE p.answer_seq = a.seq) \
                OR (EXISTS (SELECT 1 FROM import_answer_sessions b \
                            JOIN sessions s ON s.id = b.session_id \
                            WHERE b.answer_seq = a.seq AND s.superseded_by IS NOT NULL) \
                    AND NOT EXISTS (SELECT 1 FROM import_answer_sessions b \
                            JOIN sessions s ON s.id = b.session_id \
                            WHERE b.answer_seq = a.seq AND s.superseded_by IS NULL)) \
             ORDER BY a.op_id",
        )
        .fetch_all(&mut *conn)
        .await?;
        ids.iter().map(|id| parse_uuid(id)).collect()
    }

    /// The calibration input `id` names as it reads now: an adopted master
    /// at its revision, or a current session's raw set at its grouping
    /// revision; `None` for neither.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn current_input(&self, id: Uuid) -> Result<Option<InputRef>> {
        let mut conn = self.reader().await?;
        let master: Option<i64> =
            sqlx::query_scalar("SELECT revision FROM adopted_masters WHERE id = ?1")
                .bind(id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        if let Some(revision) = master {
            return Ok(Some(InputRef::Master { master_id: id, revision: revision_of(revision)? }));
        }
        let session: Option<i64> = sqlx::query_scalar(
            "SELECT grouping_revision FROM sessions WHERE id = ?1 AND superseded_by IS NULL",
        )
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
        session
            .map(|revision| {
                Ok(InputRef::RawSet { session_id: id, grouping_revision: revision_of(revision)? })
            })
            .transpose()
    }

    /// Whether an import other than `op` holds `session_id` now
    /// (`session_holds`): a frozen write of `op` waits for it to settle.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn session_held_by_other(&self, session_id: Uuid, op: Uuid) -> Result<bool> {
        let mut conn = self.reader().await?;
        held_by_other_than(&mut conn, session_id, op).await
    }

    /// The current sessions holding any of these frames, as a Target
    /// confirmation expects them: the sessions an import's lights formed.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn sessions_holding(
        &self,
        asset_ids: &std::collections::BTreeSet<Uuid>,
    ) -> Result<Vec<ExpectedSession>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT DISTINCT s.id, s.grouping_revision, s.decision_revision FROM assets a \
             JOIN sessions s ON s.id = a.session_id WHERE s.superseded_by IS NULL \
             AND a.id IN (SELECT value FROM json_each(?1)) ORDER BY s.id",
        )
        .bind(super::json_ids(asset_ids)?)
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ExpectedSession {
                    session_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    grouping_revision: revision(row.try_get("grouping_revision")?)?,
                    decision_revision: revision(row.try_get("decision_revision")?)?,
                })
            })
            .collect()
    }
}

/// Who writes a library session's decisions (its calibration kinds and its
/// Target or equipment confirmation).
#[derive(Clone, Copy, Debug)]
pub enum SessionWrite<'a> {
    /// The user, from the library: refused while an import job holds the
    /// session.
    User,
    /// Import `op`'s worker applying its frozen decision: only to the
    /// session with exactly these members, the ones the review showed. The
    /// write's transaction owns `op`'s held sessions ([`own`]). `rejoin`
    /// says whether a session holding more than `members` may be reached
    /// ([`Rejoin`]).
    Frozen { op: Uuid, members: &'a BTreeSet<Uuid>, rejoin: Rejoin },
    /// [`Self::Frozen`] confirming or pinning input `input`: the write
    /// reaches only that input, and a raw set must hold exactly the
    /// calibration `files` the review showed, checked in the same
    /// transaction. `files` is `None` for a master, which has no members.
    FrozenPin {
        op: Uuid,
        members: &'a BTreeSet<Uuid>,
        rejoin: Rejoin,
        input: Uuid,
        files: Option<&'a BTreeSet<Uuid>>,
    },
}

/// Whether a frozen write may reach a library session holding more than
/// its `members`: the import's own lights, which may have rejoined it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejoin {
    /// Only the session with exactly `members` (a repin's receiver, a
    /// Target filing).
    Exact,
    /// Also a session whose live members include all of `members`, every
    /// other one a frame another import indexed, while the writing import
    /// holds it: the hold, taken when its lights landed, keeps every other
    /// writer out. A scan-indexed extra refuses (fails closed).
    WhileHeld,
    /// [`Self::WhileHeld`], or the user's Retry of an answer of a settled
    /// import, which holds nothing: the same members rule, without the hold.
    /// Another job holding the session still refuses it.
    SettledRetry,
}

/// Whether the session a frozen write reaches is the one its review showed:
/// exactly `members`, or as `rejoin` allows.
async fn members_hold(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    op: Uuid,
    members: &BTreeSet<Uuid>,
    rejoin: Rejoin,
) -> Result<bool> {
    let live = live_members(conn, session_id).await?;
    if live == *members {
        return Ok(true);
    }
    if rejoin == Rejoin::Exact || members.is_empty() || !live.is_superset(members) {
        return Ok(false);
    }
    // Every extra member is a frame an import indexed (another import's, or
    // this import's own frames another answer is about): a light a scan
    // indexed (after Start, say) is one no review showed, so it refuses.
    for extra in live.difference(members) {
        let imported: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM import_items \
             WHERE json_extract(detail, '$.indexedAsset') = ?1 LIMIT 1",
        )
        .bind(extra.to_string())
        .fetch_optional(&mut *conn)
        .await?;
        if imported.is_none() {
            return Ok(false);
        }
    }
    if rejoin == Rejoin::SettledRetry {
        return Ok(true);
    }
    let held: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM session_holds WHERE session_id = ?1 AND op_id = ?2")
            .bind(session_id.to_string())
            .bind(op.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(held.is_some())
}

impl SessionWrite<'_> {
    /// The input a frozen write may confirm or pin, if it names one.
    #[must_use]
    pub const fn input(&self) -> Option<Uuid> {
        match self {
            Self::FrozenPin { input, .. } => Some(*input),
            Self::User | Self::Frozen { .. } => None,
        }
    }
}

/// The guard a write of a library session's decisions passes, in the write's
/// transaction. One rule for every writer: the write is refused (`Conflict`,
/// changing nothing) while any job other than the writer holds the session
/// (`session_holds`, one row per holding job), and a frozen write also when
/// the session or its input no longer is what the review showed. The
/// storage triggers on every decision table refuse the same writes on their
/// own; this names the session in the `Conflict`.
pub async fn guard_session_write(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    write: SessionWrite<'_>,
) -> Result<()> {
    let current: i64 = sqlx::query_scalar("SELECT grouping_revision FROM sessions WHERE id = ?1")
        .bind(session_id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .unwrap_or(0);
    let refused = || LibraryError::Conflict {
        id: session_id,
        current: u64::try_from(current).unwrap_or_default(),
        successors: Vec::new(),
    };
    match write {
        SessionWrite::Frozen { op, members, rejoin } => {
            if !members_hold(conn, session_id, op, members, rejoin).await? {
                return Err(refused());
            }
            own(conn, op).await?;
        }
        SessionWrite::FrozenPin { op, members, rejoin, input, files } => {
            if !members_hold(conn, session_id, op, members, rejoin).await? {
                return Err(refused());
            }
            if let Some(files) = files {
                if live_members(conn, input).await? != *files {
                    return Err(refused());
                }
            }
            own(conn, op).await?;
        }
        SessionWrite::User => {}
    }
    if held_by_another(conn, session_id).await? {
        return Err(refused());
    }
    Ok(())
}

/// Whether a job other than `op` holds `session_id`.
async fn held_by_other_than(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    op: Uuid,
) -> Result<bool> {
    let held: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM session_holds WHERE session_id = ?1 AND op_id <> ?2")
            .bind(session_id.to_string())
            .bind(op.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(held.is_some())
}

/// Whether a job other than the current transaction's worker holds
/// `session_id` (any job, outside a worker): the hold triggers refuse its
/// decision writes.
pub async fn held_by_another(conn: &mut SqliteConnection, session_id: Uuid) -> Result<bool> {
    let held: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM session_holds WHERE session_id = ?1 \
         AND op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1)",
    )
    .bind(session_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(held.is_some())
}

/// Make the current transaction import `op`'s worker: the hold triggers let
/// it write the sessions `op` holds. Only that worker calls it; `write_txn!`
/// clears it before every commit ([`disown`]).
pub async fn own(conn: &mut SqliteConnection, op: Uuid) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO session_hold_owner (id, op_id) VALUES (1, ?1)")
        .bind(op.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// End the current transaction's ownership ([`own`]): the end of every
/// `write_txn!`, before its commit.
pub async fn disown(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DELETE FROM session_hold_owner").execute(&mut *conn).await?;
    Ok(())
}

/// [`disown`], then commit and answer `value`: the end of every `write_txn!`.
pub async fn disown_and_commit<T>(mut txn: crate::WriteTxn<'_>, value: T) -> Result<T> {
    disown(txn.conn()).await?;
    txn.commit_with(value).await
}

/// Opening the catalog turns every Running import Interrupted: no worker of
/// this process runs it yet, so its owner is gone. Its holds stay, and
/// Retry resumes it. A stray worker ownership is cleared. Returns the
/// imports it turned, so the library can index what they landed.
pub async fn recover_imports(conn: &mut SqliteConnection) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "UPDATE import_operations SET state = 'interrupted', updated_at = ?1 \
         WHERE state = 'running' RETURNING id",
    )
    .bind(now()?)
    .fetch_all(&mut *conn)
    .await?;
    disown(conn).await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// Hold, in the transaction that makes them visible, the library sessions a
/// started import's landed lights are in: one row per holding job, so two
/// jobs whose lights land in one session both hold it until each settles.
/// Run where a regroup publishes membership (a scan's batch and its finish,
/// a correction).
pub async fn publish_holds(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO session_holds (session_id, op_id) \
         SELECT DISTINCT a.session_id, i.op_id FROM import_operations o \
         JOIN import_items i ON i.op_id = o.id \
         JOIN assets a ON a.location_id = i.destination_location_id \
             AND a.path_key = i.destination_path \
         WHERE o.state IN ('running', 'interrupted') \
             AND json_extract(i.detail, '$.landed') = 1 AND a.session_id IS NOT NULL",
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The frames a session holds now.
async fn live_members(conn: &mut SqliteConnection, session_id: Uuid) -> Result<BTreeSet<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM live_assets WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// Freeze, in Start's transaction, each library session a repin opt-in
/// reaches: `frozen` holds what the checked token showed, and each must
/// still be the session now (its members and calibration generation) or
/// Start is `Conflict`. An opt-in with no frozen session is `Conflict` too.
async fn freeze_receivers(
    conn: &mut SqliteConnection,
    id: Uuid,
    frozen: &[FrozenSession],
) -> Result<()> {
    for session in frozen {
        let generation: Option<i64> =
            sqlx::query_scalar("SELECT generation FROM session_calibration WHERE session_id = ?1")
                .bind(session.session_id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        let same_generation =
            generation.and_then(|g| u64::try_from(g).ok()) == Some(session.generation);
        if !same_generation || live_members(conn, session.session_id).await? != session.members {
            let (_, current) = operation_head(conn, id).await?;
            return Err(conflict(id, current));
        }
        // A receiver another job holds is that job's until it settles: Start
        // cannot freeze a decision it may never apply.
        if held_by_other_than(conn, session.session_id, id).await? {
            let (_, current) = operation_head(conn, id).await?;
            return Err(conflict(id, current));
        }
        sqlx::query("INSERT OR IGNORE INTO session_holds (session_id, op_id) VALUES (?1, ?2)")
            .bind(session.session_id.to_string())
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let record = load_import(conn, id).await?;
    for mut item in record.items {
        if item.item.excluded {
            continue;
        }
        let mut reached = Vec::new();
        for opt in &item.item.repin_opt_ins {
            let Some(session) = frozen.iter().find(|s| s.session_id == opt.session_id) else {
                return Err(conflict(id, record.revision));
            };
            reached.push(session.clone());
        }
        // Each library raw set an Accept reviewed, as it is now: execution
        // confirms it only while it holds these files. A raw set whose
        // grouping moved since the review showed it makes Start a Conflict.
        for choice in &item.item.calibration_choice {
            let accepted = match (&choice.choice, &choice.reviewed) {
                (ImportCalibrationChoice::Accept, Some(reviewed)) => {
                    reviewed.input_id.map(|set| (set, reviewed.revision))
                }
                _ => None,
            };
            let Some((set, shown)) = accepted else { continue };
            let grouping: Option<i64> =
                sqlx::query_scalar("SELECT grouping_revision FROM sessions WHERE id = ?1")
                    .bind(set.to_string())
                    .fetch_optional(&mut *conn)
                    .await?;
            let Some(grouping) = grouping else { continue };
            let grouping = revision(grouping)?;
            if shown != Some(grouping) {
                return Err(conflict(id, record.revision));
            }
            if reached.iter().all(|frozen| frozen.session_id != set) {
                reached.push(FrozenSession {
                    session_id: set,
                    generation: grouping,
                    members: live_members(conn, set).await?,
                });
            }
        }
        if reached.is_empty() {
            continue;
        }
        item.frozen = reached;
        update_item(conn, id, &item).await?;
    }
    Ok(())
}

fn check_sequence(items: &[ImportItemRecord]) -> Result<()> {
    for (index, record) in items.iter().enumerate() {
        if usize::try_from(record.item.seq).ok() != Some(index) {
            return Err(LibraryError::InvalidInput(format!(
                "import item {} is out of sequence",
                record.item.seq
            )));
        }
    }
    Ok(())
}

async fn load_source(conn: &mut SqliteConnection, id: Uuid) -> Result<SavedSource> {
    let row = sqlx::query(
        "SELECT id, name, path, last_imported_at, created_at FROM import_sources WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("import source {id}")))?;
    source_from_row(&row)
}

fn source_from_row(row: &SqliteRow) -> Result<SavedSource> {
    Ok(SavedSource {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        path: path_from_key(&row.try_get::<Vec<u8>, _>("path")?)?,
        last_imported_at: row.try_get("last_imported_at")?,
        created_at: row.try_get("created_at")?,
    })
}

async fn operation_head(conn: &mut SqliteConnection, id: Uuid) -> Result<(ImportState, Revision)> {
    let row = sqlx::query("SELECT state, revision FROM import_operations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("import {id}")))?;
    Ok((from_text(&row.try_get::<String, _>("state")?)?, revision(row.try_get("revision")?)?))
}

/// The answers given in review of import `id`, oldest first.
async fn read_answers(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<ImportAnswerRecord>> {
    let rows =
        sqlx::query("SELECT seq, items, answer FROM import_answers WHERE op_id = ?1 ORDER BY seq")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    rows.iter()
        .map(|row| {
            let seq: i64 = row.try_get("seq")?;
            Ok(ImportAnswerRecord {
                seq: u64::try_from(seq).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt answer {seq}"))
                })?,
                items: from_json(&row.try_get::<String, _>("items")?)?,
                answer: from_json(&row.try_get::<String, _>("answer")?)?,
            })
        })
        .collect()
}

/// The answers of import `id` refused on a session and not applied there
/// since. Only a refusal of the answer that is still the target of the
/// session's kind can be retried; any other is history.
async fn read_refusals(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<ImportAnswerRefusal>> {
    let rows = sqlx::query(
        "SELECT p.answer_seq, p.session_id, p.detail, a.answer, \
             NOT EXISTS (SELECT 1 FROM import_answer_outcomes q WHERE q.answer_seq = p.answer_seq \
                 AND q.session_id = p.session_id AND q.outcome = 'superseded') \
             AND EXISTS (SELECT 1 FROM import_answer_sessions b \
                 WHERE b.answer_seq = p.answer_seq AND b.session_id = p.session_id \
                 AND p.answer_seq = (SELECT max(seq) FROM ( \
                     SELECT d.seq FROM calibration_decisions d \
                         WHERE d.session_id = b.session_id AND d.kind = b.kind \
                     UNION ALL SELECT c.answer_seq FROM import_answer_sessions c \
                         JOIN import_answers ca ON ca.seq = c.answer_seq \
                         JOIN import_operations co ON co.id = ca.op_id \
                         WHERE c.session_id = b.session_id AND c.kind = b.kind \
                             AND co.state <> 'previewed'))) AS retry \
         FROM import_answer_outcomes p \
         JOIN import_answers a ON a.seq = p.answer_seq \
         WHERE a.op_id = ?1 AND p.outcome = 'refused' AND NOT EXISTS ( \
             SELECT 1 FROM import_answer_outcomes q WHERE q.answer_seq = p.answer_seq \
                 AND q.session_id = p.session_id AND q.outcome = 'applied') \
         ORDER BY p.answer_seq, p.session_id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let seq: i64 = row.try_get("answer_seq")?;
            let detail = row.try_get::<Option<String>, _>("detail")?.unwrap_or_default();
            // A detail no typed reason reads from is shown as it is.
            let refusal = serde_json::from_str::<StoredRefusal>(&detail).unwrap_or(StoredRefusal {
                code: LibraryErrorCode::PersistenceFailure,
                reason: detail,
            });
            let kind = match from_json(&row.try_get::<String, _>("answer")?)? {
                ImportAnswer::Calibration { kind, .. } => Some(kind),
                ImportAnswer::Repin { .. } => None,
            };
            Ok(ImportAnswerRefusal {
                answer_seq: u64::try_from(seq).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt answer {seq}"))
                })?,
                session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                kind,
                code: refusal.code,
                reason: refusal.reason,
                retry: row.try_get::<bool, _>("retry")?,
            })
        })
        .collect()
}

/// A refused outcome's detail: the refusal's typed reason and its text.
#[derive(Deserialize)]
struct StoredRefusal {
    code: LibraryErrorCode,
    reason: String,
}

/// One entry on a session's calibration kind (#2407 r13): a user's
/// decision (`answer` is `None`) or an answer of a started import that
/// reached it, with its import and what became of it on this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalibrationEntry {
    pub seq: u64,
    pub answer: Option<(Uuid, ImportAnswerRecord)>,
    pub outcomes: std::collections::BTreeSet<ImportAnswerOutcome>,
}

/// Who a calibration write on a session's kind carries out: the user, whose
/// decision takes the next seq of the one sequence space, or import answer
/// `seq`, recorded applied there in the same transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecidedBy {
    User,
    Answer(u64),
}

fn seq_value(seq: u64) -> Result<i64> {
    i64::try_from(seq).map_err(|_| LibraryError::InvalidInput(format!("answer {seq}")))
}

fn revision_of(value: i64) -> Result<Revision> {
    Revision::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt revision {value}")))
}

async fn outcome_row(
    conn: &mut SqliteConnection,
    answer_seq: u64,
    session_id: Uuid,
    outcome: ImportAnswerOutcome,
    detail: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO import_answer_outcomes \
         (answer_seq, session_id, outcome, detail, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(seq_value(answer_seq)?)
    .bind(session_id.to_string())
    .bind(outcome.as_str())
    .bind(detail)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Record a calibration write on `session_id`'s `kind` as `decided`, in
/// the write's own transaction. A user's decision takes the next value of
/// `import_answers`' AUTOINCREMENT sequence, which the next answer then
/// passes: one counter for both.
pub async fn record_decided(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: InputKind,
    decided: DecidedBy,
    at: &str,
) -> Result<()> {
    match decided {
        DecidedBy::Answer(seq) => {
            outcome_row(conn, seq, session_id, ImportAnswerOutcome::Applied, None).await
        }
        DecidedBy::User => {
            let seq: i64 = sqlx::query_scalar(
                "SELECT max(coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'import_answers'), 0), \
                     coalesce((SELECT max(seq) FROM import_answers), 0), \
                     coalesce((SELECT max(seq) FROM calibration_decisions), 0)) + 1",
            )
            .fetch_one(&mut *conn)
            .await?;
            sqlx::query(
                "INSERT INTO calibration_decisions (seq, session_id, kind, decided_at) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(seq)
            .bind(session_id.to_string())
            .bind(kind.as_str())
            .bind(at)
            .execute(&mut *conn)
            .await?;
            let moved =
                sqlx::query("UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'import_answers'")
                    .bind(seq)
                    .execute(&mut *conn)
                    .await?;
            if moved.rows_affected() == 0 {
                sqlx::query(
                    "INSERT INTO sqlite_sequence (name, seq) VALUES ('import_answers', ?1)",
                )
                .bind(seq)
                .execute(&mut *conn)
                .await?;
            }
            Ok(())
        }
    }
}

/// Append to the answer log the calibration and repin answers a revision of
/// the preview's items makes (LIB-FR-24): each question whose answer on some
/// items differs from the one the log gives them, as one answer about those
/// items. The log stays the one record of answers, so a decision #2404's
/// bindings take back is an answer with none. Run in the revision's
/// transaction, before the items are written.
async fn append_answer_changes(
    conn: &mut SqliteConnection,
    id: Uuid,
    items: &[ImportItemRecord],
) -> Result<()> {
    let stored = load_import(conn, id).await?;
    let mut changes: Vec<(ImportAnswer, Vec<u32>)> = Vec::new();
    let mut change = |answer: ImportAnswer, seq: u32| match changes
        .iter_mut()
        .find(|(known, _)| *known == answer)
    {
        Some((_, seqs)) => seqs.push(seq),
        None => changes.push((answer, vec![seq])),
    };
    for record in items {
        let item = &record.item;
        let old = stored.items.iter().find(|old| old.item.seq == item.seq).map(|old| &old.item);
        let old_choices = old.map_or(&[][..], |old| old.calibration_choice.as_slice());
        let mut kinds: Vec<InputKind> = Vec::new();
        for choice in old_choices.iter().chain(&item.calibration_choice) {
            if !kinds.contains(&choice.kind) {
                kinds.push(choice.kind);
            }
        }
        for kind in kinds {
            let was = old_choices.iter().find(|choice| choice.kind == kind);
            let now = item.calibration_choice.iter().find(|choice| choice.kind == kind);
            if was != now {
                change(ImportAnswer::Calibration { kind, given: now.cloned() }, item.seq);
            }
        }
        let old_ticks = old.map_or(&[][..], |old| old.repin_opt_ins.as_slice());
        let mut sessions: Vec<Uuid> =
            old_ticks.iter().chain(&item.repin_opt_ins).map(|opt| opt.session_id).collect();
        sessions.sort_unstable();
        sessions.dedup();
        for session_id in sessions {
            let was = old_ticks.iter().find(|opt| opt.session_id == session_id);
            let now = item.repin_opt_ins.iter().find(|opt| opt.session_id == session_id);
            if was != now {
                change(ImportAnswer::Repin { session_id, given: now.cloned() }, item.seq);
            }
        }
    }
    let at = now()?;
    for (answer, seqs) in changes {
        sqlx::query(
            "INSERT INTO import_answers (op_id, items, answer, recorded_at) \
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(id.to_string())
        .bind(to_json(&seqs)?)
        .bind(to_json(&answer)?)
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Set `item`'s answers as the latest answer about it to each question says.
fn answered(item: &mut ImportItem, answers: &[ImportAnswerRecord]) {
    let mut latest: Vec<&ImportAnswer> = Vec::new();
    for record in answers.iter().filter(|record| record.items.contains(&item.seq)) {
        latest.retain(|known| !known.same_question(&record.answer));
        latest.push(&record.answer);
    }
    item.calibration_choice.clear();
    item.repin_opt_ins.clear();
    for answer in latest {
        match answer {
            ImportAnswer::Calibration { given: Some(given), .. } => {
                item.calibration_choice.push(given.clone());
            }
            ImportAnswer::Repin { given: Some(given), .. } => {
                item.repin_opt_ins.push(given.clone());
            }
            ImportAnswer::Calibration { given: None, .. }
            | ImportAnswer::Repin { given: None, .. } => {}
        }
    }
}

/// Refuse a write of import `id` unless `read_epoch` is its source path's
/// current availability epoch (STO-IMP-FR-06): a loss or return observed
/// since moved the epoch. With `available`, the source must also have been
/// there when last seen.
async fn require_epoch(
    conn: &mut SqliteConnection,
    id: Uuid,
    current: Revision,
    read_epoch: u64,
    available: bool,
) -> Result<()> {
    let path: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT source_path FROM import_operations WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let row = match path {
        Some(path) => {
            sqlx::query(
                "SELECT f.epoch, f.present AS available FROM import_source_paths p \
                 JOIN import_source_folders f ON f.id = p.folder WHERE p.path = ?1",
            )
            .bind(source_key(&path_from_key(&path)?))
            .fetch_optional(&mut *conn)
            .await?
        }
        None => None,
    };
    let admitted = row.is_some_and(|row| {
        let epoch = row.try_get::<i64, _>("epoch").ok().and_then(|epoch| u64::try_from(epoch).ok());
        epoch == Some(read_epoch)
            && (!available || row.try_get::<bool, _>("available").unwrap_or(false))
    });
    if admitted {
        Ok(())
    } else {
        Err(conflict(id, current))
    }
}

/// The folder of import sources last seen at identity `seen`: its id, epoch
/// and whether it was there at the last look (STO-IMP-FR-06).
async fn seen_folder(
    conn: &mut SqliteConnection,
    seen: &FileIdentity,
) -> Result<Option<(i64, i64, bool)>> {
    let rows = sqlx::query(
        "SELECT id, identity, epoch, present FROM import_source_folders \
         WHERE identity IS NOT NULL ORDER BY id",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        let identity: FileIdentity = from_json(&row.try_get::<String, _>("identity")?)?;
        if identity.is_recorded(seen) || seen.is_recorded(&identity) {
            return Ok(Some((row.try_get("id")?, row.try_get("epoch")?, row.try_get("present")?)));
        }
    }
    Ok(None)
}

/// Move the epoch of `folder`, now seen there (`present`) or not: evidence
/// read through any spelling of it before no longer stands. Returns the new
/// epoch.
async fn move_folder(conn: &mut SqliteConnection, folder: i64, present: bool) -> Result<i64> {
    let epoch = next_epoch(conn).await?;
    sqlx::query("UPDATE import_source_folders SET epoch = ?2, present = ?3 WHERE id = ?1")
        .bind(folder)
        .bind(epoch)
        .bind(present)
        .execute(&mut *conn)
        .await?;
    Ok(epoch)
}

/// An epoch no import source folder has had: one past the highest, since
/// epochs only grow.
async fn next_epoch(conn: &mut SqliteConnection) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT coalesce(max(epoch), -1) + 1 FROM import_source_folders")
        .fetch_one(&mut *conn)
        .await?)
}

fn as_epoch(epoch: i64) -> u64 {
    u64::try_from(epoch).unwrap_or(0)
}

/// The epoch key of an import source path (STO-IMP-FR-06): its components,
/// so `card`, `card/`, `card//` and `share/./card` are one source while
/// `card` and `cardx` stay two. Built once from the path's components, never
/// by comparing text: empty and `.` components drop, `..` stays (a link may
/// stand before it). A Windows path also folds ASCII case.
///
/// shortcut: non-ASCII case and links are not folded here; the folder
/// identity in [`seen_folder`] joins those once both spellings were seen.
fn source_key(path: &NativePath) -> Vec<u8> {
    let (tag, units): (u8, Vec<u16>) = match path {
        NativePath::UnixBytes(bytes) => (0, bytes.iter().map(|&byte| u16::from(byte)).collect()),
        NativePath::WindowsUtf16(units) => (1, units.clone()),
    };
    let separator = |unit: u16| unit == u16::from(b'/') || (tag == 1 && unit == u16::from(b'\\'));
    let push = |key: &mut Vec<u8>, unit: u16| {
        if tag == 0 {
            key.push(u8::try_from(unit).unwrap_or(u8::MAX));
        } else {
            let folded =
                if (u16::from(b'A')..=u16::from(b'Z')).contains(&unit) { unit + 32 } else { unit };
            key.extend_from_slice(&folded.to_le_bytes());
        }
    };
    let mut key = vec![tag];
    if units.first().copied().is_some_and(separator) {
        push(&mut key, u16::from(b'/'));
    }
    let components = units
        .split(|&unit| separator(unit))
        .filter(|component| !component.is_empty() && *component != [u16::from(b'.')]);
    for (index, component) in components.enumerate() {
        if index > 0 {
            push(&mut key, u16::from(b'/'));
        }
        for &unit in component {
            push(&mut key, unit);
        }
    }
    key
}

/// Refuse Start, in its own transaction, while a Ready file still needs a
/// camera answer against the cameras now (LIB-FR-26): several cameras of its
/// model and none chosen, or a chosen camera since deleted or no longer of
/// its model. The check is [`camera_choice_state`], the same one Recheck
/// and the import view ask from, so nothing moves on an answer review would
/// ask again. Answering or excluding the file clears the way.
///
/// Otherwise record on each Ready file the camera that check settled on (its
/// answer, or the one camera of its model), in the same transaction: Copy,
/// Move, adoption and the camera deletion guard read that, never a question
/// an earlier Recheck saved.
async fn settle_cameras(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    let cameras = crate::rigs::cameras::load_cameras(conn).await?;
    let record = load_import(conn, id).await?;
    let unanswered: Vec<String> = record
        .items
        .iter()
        .filter(|record| record.item.phase == ImportItemPhase::Ready && !record.item.excluded)
        .filter(|record| {
            matches!(camera_choice_state(record, &cameras), CameraChoiceState::NeedsAnswer { .. })
        })
        .map(|record| record.item.relative_path.display())
        .collect();
    if unanswered.is_empty() {
        for record in &record.items {
            if record.item.phase != ImportItemPhase::Ready || record.item.excluded {
                continue;
            }
            let camera = camera_question(record, &cameras, true);
            if camera != record.item.camera {
                let mut settled = record.clone();
                settled.item.camera = camera;
                update_item(conn, id, &settled).await?;
            }
        }
        return Ok(());
    }
    Err(LibraryError::InvalidField {
        field: platevault_model::FieldPath::new("cameraChoice"),
        message: format!(
            "choose the camera for {}; with no matching camera, add one and recheck, or \
             exclude the file",
            unanswered.join(", ")
        ),
    })
}

fn detail_of(record: &ImportItemRecord) -> StoredDetail {
    let item = &record.item;
    StoredDetail {
        relative_path: item.relative_path.clone(),
        size_bytes: item.size_bytes,
        image_type: item.image_type.clone(),
        excluded: item.excluded,
        framing_label: item.framing_label.clone(),
        target_choice: item.target_choice,
        target_id: item.target_id,
        camera_choice: item.camera_choice,
        camera: item.camera.clone(),
        role: item.role,
        fallbacks: item.fallbacks.clone(),
        omitted: item.omitted.clone(),
        rig: item.rig.clone(),
        unknown_filter: item.unknown_filter.clone(),
        duplicate: item.duplicate.clone(),
        block: item.block.clone(),
        landed: item.landed,
        indexed: item.indexed,
        observation: record.observation.clone(),
        evidence: record.evidence.clone(),
        metadata: record.metadata.clone(),
        written: record.written.clone(),
        indexed_asset: record.indexed_asset,
        read_epoch: record.read_epoch,
        change_ns: record.change_ns,
        added_root: record.added_root.clone(),
        decisions: record.decisions.clone(),
        shown: record.shown.clone(),
        frozen: record.frozen.clone(),
        unapplied: record.unapplied.clone(),
        decided: record.decided,
    }
}

fn frame_type_text(frame_type: Option<NamingFrameType>) -> Option<&'static str> {
    frame_type.map(NamingFrameType::as_str)
}

// The stored `reason` and `detail` of item `seq`, when its row holds `source`.
async fn stored_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    item: &ImportItemRecord,
) -> Result<Option<(bool, Option<String>, String)>> {
    let row: Option<(Vec<u8>, Option<String>, String)> = sqlx::query_as(
        "SELECT source_path, reason, detail FROM import_items WHERE op_id = ?1 AND seq = ?2",
    )
    .bind(id.to_string())
    .bind(i64::from(item.item.seq))
    .fetch_optional(&mut *conn)
    .await?;
    let source = path_key(&item.item.source_path);
    Ok(row.map(|(path, reason, detail)| (path == source, reason, detail)))
}

// Write a preview item: in place over the stored row of the same file, so
// every column this build doesn't name keeps its value (063 FR-029); a
// row of another file is replaced.
async fn write_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
) -> Result<()> {
    match stored_item(conn, id, record).await? {
        Some((true, reason, detail)) => {
            set_item(conn, id, record, reason.as_deref(), &detail, true).await
        }
        Some((false, ..)) => {
            sqlx::query("DELETE FROM import_items WHERE op_id = ?1 AND seq = ?2")
                .bind(id.to_string())
                .bind(i64::from(record.item.seq))
                .execute(&mut *conn)
                .await?;
            insert_item(conn, id, record).await
        }
        None => insert_item(conn, id, record).await,
    }
}

// Update the named columns of a stored item row, `reason` and `detail`
// patched over the stored text; `all` also sets the preview's columns.
async fn set_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
    reason: Option<&str>,
    detail: &str,
    all: bool,
) -> Result<()> {
    let item = &record.item;
    let reason = patched_opt(reason, item.reason.as_ref())?;
    let detail = patched(detail, &detail_of(record))?;
    let sql = if all {
        "UPDATE import_items SET phase = ?3, reason = ?4, detail = ?5, storage_op_id = ?6, \
         storage_seq = ?7, sha256 = ?9, classification = ?10, user_type = ?11, \
         destination_location_id = ?12, destination_path = ?13 \
         WHERE op_id = ?1 AND seq = ?2 AND source_path = ?8"
    } else {
        "UPDATE import_items SET phase = ?3, reason = ?4, detail = ?5, storage_op_id = ?6, \
         storage_seq = ?7 WHERE op_id = ?1 AND seq = ?2 AND source_path = ?8"
    };
    let mut query = sqlx::query(sql)
        .bind(id.to_string())
        .bind(i64::from(item.seq))
        .bind(to_text(&item.phase)?)
        .bind(reason)
        .bind(detail)
        .bind(record.storage.map(|storage| storage.operation_id.to_string()))
        .bind(record.storage.map(|storage| i64::from(storage.seq)))
        .bind(path_key(&item.source_path));
    if all {
        query = query
            .bind(item.sha256.as_deref())
            .bind(frame_type_text(item.classification))
            .bind(frame_type_text(item.user_type))
            .bind(item.destination_location_id.map(|location| location.to_string()))
            .bind(item.destination_path.as_ref().map(path_key));
    }
    let updated = query.execute(&mut *conn).await?.rows_affected();
    if updated == 0 {
        return Err(LibraryError::NotFound(format!("import {id} item {}", item.seq)));
    }
    Ok(())
}

async fn insert_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
) -> Result<()> {
    let item = &record.item;
    let reason = item.reason.as_ref().map(to_json).transpose()?;
    let detail = to_json(&detail_of(record))?;
    sqlx::query(
        "INSERT INTO import_items (op_id, seq, source_path, sha256, classification, user_type, \
         destination_location_id, destination_path, phase, reason, detail, storage_op_id, \
         storage_seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )
    .bind(id.to_string())
    .bind(i64::from(item.seq))
    .bind(path_key(&item.source_path))
    .bind(item.sha256.as_deref())
    .bind(frame_type_text(item.classification))
    .bind(frame_type_text(item.user_type))
    .bind(item.destination_location_id.map(|location| location.to_string()))
    .bind(item.destination_path.as_ref().map(path_key))
    .bind(to_text(&item.phase)?)
    .bind(reason)
    .bind(detail)
    .bind(record.storage.map(|storage| storage.operation_id.to_string()))
    .bind(record.storage.map(|storage| i64::from(storage.seq)))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Refuse unless `id` is a preview at `expected`.
async fn require_preview(conn: &mut SqliteConnection, id: Uuid, expected: Revision) -> Result<()> {
    let (state, current) = operation_head(conn, id).await?;
    if current != expected {
        return Err(conflict(id, current));
    }
    if state != ImportState::Previewed {
        return Err(LibraryError::InvalidInput(
            "an import that has started is no longer a preview".into(),
        ));
    }
    Ok(())
}

async fn update_item(
    conn: &mut SqliteConnection,
    id: Uuid,
    record: &ImportItemRecord,
) -> Result<()> {
    // Progress patches the stored columns as a preview edit does (063 FR-029).
    let Some((true, reason, detail)) = stored_item(conn, id, record).await? else {
        return Err(LibraryError::NotFound(format!("import {id} item {}", record.item.seq)));
    };
    set_item(conn, id, record, reason.as_deref(), &detail, false).await
}

// One import read in its own read transaction, so a commit between its row
// and its items cannot pair them. `between` runs after the row is read;
// production passes a no-op.
async fn load_import_snapshot<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<ImportRecord>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let record = read_import(&mut snapshot, id, between).await?;
    snapshot.rollback().await?;
    Ok(record)
}

/// Version 40 to 41: each import records the framing margins Start split
/// it with. An import started earlier keeps none and splits as it did.
///
/// # Errors
/// The catalog's write errors.
pub async fn upgrade_from_40(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("ALTER TABLE import_operations ADD COLUMN started_margins TEXT")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// Reads on the caller's transaction.
async fn load_import(conn: &mut SqliteConnection, id: Uuid) -> Result<ImportRecord> {
    read_import(conn, id, || async {}).await
}

// `between` runs after the operation row is read; production passes a no-op.
async fn read_import<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<ImportRecord>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let row = sqlx::query(
        "SELECT source_id, source_path, source_identity, mode, state, choices, split_override, \
         started_margins, revision, created_at, updated_at, settled_at FROM import_operations \
         WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("import {id}")))?;
    between().await;
    let rows = sqlx::query(
        "SELECT seq, source_path, sha256, classification, user_type, destination_location_id, \
         destination_path, phase, reason, detail, storage_op_id, storage_seq \
         FROM import_items WHERE op_id = ?1 ORDER BY seq",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let answers = read_answers(conn, id).await?;
    let refusals = read_refusals(conn, id).await?;
    let mut items: Vec<ImportItemRecord> = rows.iter().map(item_from_row).collect::<Result<_>>()?;
    for item in &mut items {
        answered(&mut item.item, &answers);
        item.item.answer_refusals = answers
            .iter()
            .filter(|answer| answer.items.contains(&item.item.seq))
            .flat_map(|answer| refusals.iter().filter(move |r| r.answer_seq == answer.seq))
            .cloned()
            .collect();
    }
    Ok(ImportRecord {
        id,
        source_id: row
            .try_get::<Option<String>, _>("source_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        source_path: path_from_key(&row.try_get::<Vec<u8>, _>("source_path")?)?,
        source_identity: from_json(&row.try_get::<String, _>("source_identity")?)?,
        mode: row.try_get::<Option<String>, _>("mode")?.as_deref().map(from_text).transpose()?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        choices: from_json(&row.try_get::<String, _>("choices")?)?,
        split_override: row
            .try_get::<Option<String>, _>("split_override")?
            .as_deref()
            .map(from_json)
            .transpose()?,
        started_margins: row
            .try_get::<Option<String>, _>("started_margins")?
            .as_deref()
            .map(from_json)
            .transpose()?,
        revision: revision(row.try_get("revision")?)?,
        items,
        answers,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        settled_at: row.try_get("settled_at")?,
    })
}

fn frame_type_of(text: Option<String>) -> Result<Option<NamingFrameType>> {
    text.map(|text| {
        NamingFrameType::from_stored(&text).ok_or_else(|| {
            LibraryError::PersistenceFailure(format!("corrupt import frame type {text}"))
        })
    })
    .transpose()
}

fn item_from_row(row: &SqliteRow) -> Result<ImportItemRecord> {
    let seq: i64 = row.try_get("seq")?;
    let seq = u32::try_from(seq)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt import item {seq}")))?;
    let detail: StoredDetail = from_json(&row.try_get::<String, _>("detail")?)?;
    let storage = match row.try_get::<Option<String>, _>("storage_op_id")? {
        Some(operation) => {
            let storage_seq: i64 = row.try_get("storage_seq")?;
            Some(StorageRef {
                operation_id: parse_uuid(&operation)?,
                seq: u32::try_from(storage_seq).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt storage item {storage_seq}"))
                })?,
            })
        }
        None => None,
    };
    let phase: ImportItemPhase = from_text(&row.try_get::<String, _>("phase")?)?;
    let reason: Option<ItemReason> =
        row.try_get::<Option<String>, _>("reason")?.as_deref().map(from_json).transpose()?;
    Ok(ImportItemRecord {
        item: ImportItem {
            seq,
            source_path: path_from_key(&row.try_get::<Vec<u8>, _>("source_path")?)?,
            relative_path: detail.relative_path,
            size_bytes: detail.size_bytes,
            sha256: row.try_get("sha256")?,
            image_type: detail.image_type,
            classification: frame_type_of(row.try_get("classification")?)?,
            user_type: frame_type_of(row.try_get("user_type")?)?,
            excluded: detail.excluded,
            framing_label: detail.framing_label,
            target_choice: detail.target_choice,
            calibration_choice: Vec::new(),
            repin_opt_ins: Vec::new(),
            answer_refusals: Vec::new(),
            target_id: detail.target_id,
            camera_choice: detail.camera_choice,
            camera: detail.camera,
            role: detail.role,
            destination_location_id: row
                .try_get::<Option<String>, _>("destination_location_id")?
                .as_deref()
                .map(parse_uuid)
                .transpose()?,
            destination_path: row
                .try_get::<Option<Vec<u8>>, _>("destination_path")?
                .as_deref()
                .map(path_from_key)
                .transpose()?,
            fallbacks: detail.fallbacks,
            omitted: detail.omitted,
            rig: detail.rig,
            unknown_filter: detail.unknown_filter,
            phase,
            duplicate: detail.duplicate,
            block: detail.block,
            reason,
            landed: detail.landed,
            indexed: detail.indexed,
        },
        observation: detail.observation,
        evidence: detail.evidence,
        metadata: detail.metadata,
        storage,
        written: detail.written,
        indexed_asset: detail.indexed_asset,
        read_epoch: detail.read_epoch,
        change_ns: detail.change_ns,
        added_root: detail.added_root,
        decisions: detail.decisions,
        shown: detail.shown,
        frozen: detail.frozen,
        unapplied: detail.unapplied,
        decided: detail.decided,
    })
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
