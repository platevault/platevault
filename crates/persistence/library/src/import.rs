// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import records (spec 071 STO-IMP-FR-01..06/08): saved sources, the recorded
//! preview and each item's route, evidence and phase.
//!
//! The catalog only records; it never reads or writes the files an item
//! names. A preview is revised by compare-and-swap on its revision, so Start
//! approves exactly the items the user saw. Once started, the import's runner
//! records each item's phase and storage journal item as its transfer advances.

use std::collections::{BTreeSet, HashMap};

use platevault_model::{
    camera_choice_state, camera_question, CameraChoiceState, CaptureMetadata, DecisionBinding,
    EntryEvidence, ExpectedSession, FileIdentity, FramingMargins, FrozenSession, ImportBlock,
    ImportCalibrationChoice, ImportCameraQuestion, ImportChoice, ImportDecision,
    ImportDecisionKind, ImportDraft, ImportDuplicate, ImportItem, ImportItemPhase,
    ImportItemRecord, ImportKindChoice, ImportMode, ImportRecord, ImportRepinOptIn, ImportRig,
    ImportRoot, ImportState, ImportTargetChoice, IssueKind, ItemReason, LibraryError, LocationRole,
    NamingFallback, NamingFrameType, NativePath, ObservationFingerprint, ReasonCode, Revision,
    SavedSource, SettleObservation, SplitLimits, StorageRef, UnknownFilter,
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
    calibration_choice: Vec<ImportKindChoice>,
    #[serde(default)]
    repin_opt_ins: Vec<ImportRepinOptIn>,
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
    /// (a recheck observes the source again and may add files). A column
    /// whose value this write leaves as it was stays byte for byte; a
    /// changed one is merged onto the stored JSON ([`crate::keep_unknown`]).
    /// Answers the record and the preview's raw before-image, which an Undo
    /// restores with [`Self::restore_import`] (063 FR-029).
    ///
    /// # Errors
    /// `Conflict` for a stale `expected` revision; `InvalidInput` once the
    /// import has started, for items not numbered `0..n` or for limits out
    /// of range.
    pub async fn revise_import(
        &self,
        id: Uuid,
        expected: Revision,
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
            if state != ImportState::Previewed {
                // A started job is frozen: its decisions change no more.
                return Err(conflict(id, current));
            }
            let before_items = RawRows::read(conn, id).await?;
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
    /// become Pending. Nothing on disk changes.
    ///
    /// # Errors
    /// `Conflict` for a stale `expected` revision; `InvalidInput` once started
    /// or when no item is Ready; `InvalidField` on `cameraChoice`, naming the
    /// files, when a Ready item still needs a camera answer.
    pub async fn start_import(
        &self,
        id: Uuid,
        expected: Revision,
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
    /// write's transaction owns `op`'s held sessions ([`own`]).
    Frozen { op: Uuid, members: &'a BTreeSet<Uuid> },
    /// [`Self::Frozen`] confirming or pinning input `input`: the write
    /// reaches only that input, and a raw set must hold exactly the
    /// calibration `files` the review showed, checked in the same
    /// transaction. `files` is `None` for a master, which has no members.
    FrozenPin {
        op: Uuid,
        members: &'a BTreeSet<Uuid>,
        input: Uuid,
        files: Option<&'a BTreeSet<Uuid>>,
    },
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
        SessionWrite::Frozen { op, members } => {
            if live_members(conn, session_id).await? != *members {
                return Err(refused());
            }
            own(conn, op).await?;
        }
        SessionWrite::FrozenPin { op, members, input, files } => {
            if live_members(conn, session_id).await? != *members {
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
/// Retry resumes it. A stray worker ownership is cleared.
pub async fn recover_imports(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "UPDATE import_operations SET state = 'interrupted', updated_at = ?1 \
         WHERE state = 'running'",
    )
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    disown(conn).await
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
        calibration_choice: item.calibration_choice.clone(),
        repin_opt_ins: item.repin_opt_ins.clone(),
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
        items: rows.iter().map(item_from_row).collect::<Result<_>>()?,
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
            calibration_choice: detail.calibration_choice,
            repin_opt_ins: detail.repin_opt_ins,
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
}
