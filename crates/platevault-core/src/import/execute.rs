// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    // ── Execution ────────────────────────────────────────────────────────────

    pub(super) async fn roots(&self, record: &ImportRecord) -> Result<Roots, LibraryError> {
        let mut destinations = HashMap::new();
        for item in &record.items {
            if let Some(location_id) = item.item.destination_location_id {
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    destinations.entry(location_id)
                {
                    entry.insert(self.catalog().location(location_id).await?);
                }
            }
        }
        Ok(Roots {
            source: record.source_path.to_path_buf()?,
            source_identity: record.source_identity.clone(),
            destinations,
        })
    }

    /// Record the source look of a run's `sighting` that found it offline,
    /// before the run acts on it (STO-IMP-FR-06, R19): that look, not a later
    /// one, so a source that is back by then still leaves its loss for every
    /// preview. A sighting stopped by a destination alone records the source
    /// as it saw it there, which keeps its epoch.
    pub(super) async fn sighted(
        &self,
        path: &NativePath,
        sighting: &Sighting,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        if let Some(hook) = check.after_offline {
            hook(&path.to_path_buf()?);
        }
        if let Some(look) = &sighting.source {
            self.catalog().observe_import_source(path, look.seen.as_ref()).await?;
        }
        Ok(())
    }

    pub(super) async fn interrupt(
        self: &Arc<Self>,
        id: Uuid,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let record = self.pause(id, check).await?;
        self.import_view(record).await
    }

    /// Stop a started import so it waits for Retry: index what landed and
    /// apply its stored review answers, then read Interrupted. The one
    /// transition both a run that stops and the recovery of a run an earlier
    /// process left take. It advances only from what is recorded and never
    /// rewrites a user's decision, so running it again, after a stop at any
    /// of its steps, reaches the same state.
    pub(super) async fn pause(
        self: &Arc<Self>,
        id: Uuid,
        check: ImportCheck,
    ) -> Result<ImportRecord, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let roots = self.roots(&record).await?;
        self.index_landed(id, &roots, check).await?;
        check.writing("interrupted")?;
        let record = self.catalog().set_import_state(id, ImportState::Interrupted).await?;
        check.stepped("interrupted");
        Ok(record)
    }

    /// Recover every import an earlier process left Running: its run stopped
    /// with the process, at any step. What its source did after the last
    /// record is unknown, so the source is recorded as seen gone and every
    /// digest read through it stops standing (STO-IMP-FR-06); then it is
    /// paused as a run that stops is, and reads Interrupted with Retry.
    /// An import a run of this process holds is left alone.
    ///
    /// shortcut: one process owns a catalog; a second process opening it
    /// while the first runs an import would pause that import too.
    pub(crate) async fn recover_imports(self: &Arc<Self>, check: ImportCheck) {
        // Opening the catalog already turned each Running import Interrupted
        // (#2404) and named them; a recovery an earlier open left unfinished
        // reads Interrupted too, so every Interrupted import is paused again
        // (pause is idempotent).
        // shortcut: a stop between the catalog's open and the source record
        // below leaves that source unmarked; record the look in the catalog's
        // open if that window matters.
        let crashed = self.catalog().take_recovered_imports();
        let Ok(records) = self
            .catalog()
            .import_records(&[ImportState::Running, ImportState::Interrupted], false)
            .await
        else {
            return;
        };
        for record in records {
            let Ok(_runner) = Runner::claim(record.id) else { continue };
            if crashed.contains(&record.id) || record.state == ImportState::Running {
                if check.writing("uncertain source").is_err() {
                    continue;
                }
                if self.catalog().observe_import_source(&record.source_path, None).await.is_err() {
                    continue;
                }
                check.stepped("uncertain source");
            }
            let _ = self.pause(record.id, check).await;
        }
        // Answers other imports left deferred or due settle now too.
        self.settle_answers(None, check).await;
    }

    pub(super) async fn queue(
        &self,
        id: Uuid,
        kind: StorageOperationKind,
        items: &[&ImportItemRecord],
        drafts: &[StorageItemDraft],
    ) -> Result<(), LibraryError> {
        let operation = self.catalog().record_storage_operation(kind, drafts).await?;
        let attached = items
            .iter()
            .zip(&operation.items)
            .map(|(record, storage)| ImportItemRecord {
                storage: Some(StorageRef { operation_id: operation.id, seq: storage.seq }),
                ..(*record).clone()
            })
            .collect::<Vec<_>>();
        self.catalog().record_import_progress(id, &attached).await?;
        Ok(())
    }

    /// Move items whose destination verified but whose source could not yet
    /// go to the OS Trash: each source relies on its verified copy, which is
    /// re-verified (D19) together with the source before the move.
    pub(super) async fn queue_retirements(
        &self,
        id: Uuid,
        items: &[&ImportItemRecord],
        roots: &Roots,
    ) -> Result<(), LibraryError> {
        let mut queued = Vec::new();
        let mut drafts = Vec::new();
        let mut kept = Vec::new();
        for record in items {
            let destination = roots.destination_of(&record.item)?;
            let probe_path = destination.clone();
            let observed =
                blocking(move || Ok(inventory::probe_fingerprint(&probe_path).ok())).await?;
            let copy = match (observed, &record.written, &record.item.sha256) {
                (Some(fingerprint), Some(written), Some(sha256))
                    if same_identity(&fingerprint.identity, written) =>
                {
                    KeptCopy {
                        path: NativePath::from_path(&destination),
                        root: None,
                        fingerprint,
                        sha256: sha256.clone(),
                    }
                }
                _ => {
                    let mut next = (*record).clone();
                    next.item.phase = ImportItemPhase::SourceKept;
                    next.item.reason = Some(ItemReason::new(
                        ReasonCode::KeptCopyUnproven,
                        format!(
                            "{} no longer holds the verified copy; the source stays in place",
                            destination.display()
                        ),
                    ));
                    kept.push(next);
                    continue;
                }
            };
            let source = record.evidence.clone().ok_or_else(|| missing_evidence(&record.item))?;
            drafts.push(StorageItemDraft { source, relied_on: vec![copy], destination: None });
            queued.push(*record);
        }
        if !kept.is_empty() {
            self.catalog().record_import_progress(id, &kept).await?;
        }
        if !drafts.is_empty() {
            self.queue(id, StorageOperationKind::Trash, &queued, &drafts).await?;
        }
        Ok(())
    }

    /// Index every landed, unindexed copy: one scan per destination folder,
    /// then each copy counts as indexed once the catalog holds a frame at its
    /// path with the identity the transfer wrote. What the user set in review
    /// is recorded on the frames. Returns whether a landed copy still waits
    /// for its offline destination; only a scan of that destination can index
    /// it and record what the user set (STO-IMP-FR-08).
    // shortcut: sequential steps over one landed import; split when another step joins.
    #[allow(clippy::cognitive_complexity)]
    pub(super) async fn index_landed(
        self: &Arc<Self>,
        id: Uuid,
        roots: &Roots,
        check: ImportCheck,
    ) -> Result<bool, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let landed: Vec<&ImportItemRecord> =
            record.items.iter().filter(|item| item.item.landed && !item.item.indexed).collect();
        let mut scopes: Vec<(Uuid, PathBuf)> = Vec::new();
        for record in &landed {
            let (Some(location_id), Some(path)) =
                (record.item.destination_location_id, &record.item.destination_path)
            else {
                continue;
            };
            let folder = path.relative_path()?.parent().map(Path::to_path_buf).unwrap_or_default();
            if !scopes.contains(&(location_id, folder.clone())) {
                scopes.push((location_id, folder));
            }
        }
        // The import's lights are indexed within its own split limits, which
        // the sessions they form record; a light within a standing session's
        // own limits of its anchor rejoins it (CF2, D-W107, owner 2026-10-20).
        let margins = self.import_margins(&record).await?;
        let mut offline = HashSet::new();
        for (location_id, folder) in scopes {
            if roots.destination_online(location_id).await? {
                self.scan_scope(location_id, &folder, margins).await?;
            } else {
                offline.insert(location_id);
            }
        }
        let mut waiting = false;
        let mut indexed = Vec::new();
        let mut decisions = Vec::new();
        let mut skipped = Vec::new();
        for record in landed {
            let (Some(location_id), Some(path), Some(written)) = (
                record.item.destination_location_id,
                &record.item.destination_path,
                &record.written,
            ) else {
                continue;
            };
            if offline.contains(&location_id) {
                waiting = true;
                continue;
            }
            let found = self.catalog().live_asset_at(location_id, path).await?;
            let Some((asset_id, _)) =
                found.filter(|(_, identity)| same_identity(identity, written))
            else {
                skipped.push(destination_changed(record, path));
                continue;
            };
            if !self.holds_approved_bytes(asset_id, record).await {
                skipped.push(destination_changed(record, path));
                continue;
            }
            decisions.push(ReviewDecision {
                asset_id,
                frame_type: recorded_type(&record.item),
                framing_label: record.item.framing_label.clone(),
            });
            let mut next = record.clone();
            next.item.indexed = true;
            next.indexed_asset = Some(asset_id);
            indexed.push(next);
        }
        check.writing("decisions")?;
        self.record_decisions(id, &decisions, &margins).await?;
        check.stepped("decisions");
        check.writing("indexed")?;
        self.record_indexed(id, &indexed, skipped, &decisions).await?;
        check.stepped("indexed");
        // The review's frame types regroup the frames: match the sessions
        // that regroup made, as this import's worker (it holds them). Import
        // never waits on it.
        if let Err(error) = self
            .catalog()
            .match_pending_calibration_as(Some(id), &Rules, InventoryProbe::default())
            .await
        {
            tracing::warn!(%error, "calibration matching failed; the sessions stay pending");
        }
        check.stepped("matching");
        // Then every Target filing of an indexed item not yet settled, from
        // this pass or one a crash or an interruption cut short.
        self.apply_pending(id, &offline).await?;
        // Then what the user answered in review, each answer as derive reads
        // it from the answers and the catalog now (LIB-FR-24). Calibration
        // and repin answers are applied only here, through the frozen-session
        // write guard; an answer still outstanding keeps the import from
        // settling.
        let outstanding = self.settle_answers(Some(id), check).await;
        Ok(waiting || outstanding)
    }

    /// Apply each indexed item's decisions not yet settled (`decided`), and
    /// record them settled: applied, or in `unapplied`. An item whose review
    /// session still waits on a light is left to the pass that indexes it.
    pub(super) async fn apply_pending(
        &self,
        id: Uuid,
        offline: &HashSet<Uuid>,
    ) -> Result<(), LibraryError> {
        let record = self.catalog().import_record(id).await?;
        // An Accept of the import's own raw set waits while a frame of it
        // still waits for its destination: Retry applies it once indexed.
        let deferred = accepts_waiting(&record.items, offline);
        let pending: Vec<(&ImportItemRecord, Uuid)> = record
            .items
            .iter()
            .filter(|item| !item.decided && !deferred.contains(&item.item.seq))
            .filter_map(|item| item.indexed_asset.map(|asset| (item, asset)))
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        // Each indexed light's session as the review showed it: the assets of
        // every light it was shown with (its `shown` binding). A decision
        // reaches only a library session holding exactly these, once all of
        // them are indexed.
        let members = reviewed_members(&record.items, offline);
        let seqs: HashSet<u32> = pending.iter().map(|(item, _)| item.item.seq).collect();
        let mut filed: HashMap<Uuid, BTreeMap<u32, Uuid>> = HashMap::new();
        for (item, asset) in &pending {
            if let Some(target_id) = item.item.target_id {
                filed.entry(target_id).or_default().insert(item.item.seq, *asset);
            }
        }
        let mut unapplied = self.file_under_targets(id, &filed, &members.complete).await?;
        unapplied.extend(members.never.into_iter().filter(|(seq, _)| seqs.contains(seq)));
        // Calibration answers and repins are not applied here: `answers.rs`
        // owns them (`settle_answers`), through the same frozen-session guard.
        let decided: HashSet<u32> = pending
            .iter()
            .filter(|(_, asset)| !members.waiting.contains(asset))
            .map(|(item, _)| item.item.seq)
            .collect();
        self.record_outcome(id, &decided, unapplied).await
    }

    /// Record the items `decided` settled, with each decision execution left
    /// untouched because its library session was not the one the review
    /// showed.
    pub(super) async fn record_outcome(
        &self,
        id: Uuid,
        decided: &HashSet<u32>,
        unapplied: Vec<(u32, ImportDecisionKind)>,
    ) -> Result<(), LibraryError> {
        if decided.is_empty() && unapplied.is_empty() {
            return Ok(());
        }
        let record = self.catalog().import_record(id).await?;
        let mut changed = Vec::new();
        for mut item in record.items {
            let kinds: Vec<&ImportDecisionKind> = unapplied
                .iter()
                .filter(|(seq, _)| *seq == item.item.seq)
                .map(|(_, kind)| kind)
                .collect();
            let settles = decided.contains(&item.item.seq) && !item.decided;
            if kinds.is_empty() && !settles {
                continue;
            }
            for kind in kinds {
                if !item.unapplied.contains(kind) {
                    item.unapplied.push(kind.clone());
                }
            }
            item.decided |= settles;
            changed.push(item);
        }
        self.catalog().record_import_progress(id, &changed).await?;
        Ok(())
    }

    /// Whether the frame indexing found holds the bytes review approved,
    /// hashed now and bound to its observation: the item's camera answer
    /// binds to that digest, so a copy rewritten before indexing is not the
    /// item's frame. An item with no approved digest has nothing to compare.
    pub(super) async fn holds_approved_bytes(
        &self,
        asset_id: Uuid,
        record: &ImportItemRecord,
    ) -> bool {
        let Some(approved) = record.item.sha256.as_deref() else { return true };
        // An import landing at the frame is an observation that its bytes may
        // have changed: the verification below binds them again (PIX-FR-01).
        if self.catalog().invalidate_content(asset_id).await.is_err() {
            return false;
        }
        let digest = self.catalog().verify_digest(asset_id, InventoryProbe::default()).await;
        matches!(&digest, Ok(evidence) if evidence.sha256 == approved)
    }

    /// Confirm each Target on the library session its imported lights form:
    /// the Target their review session showed, by the user's choice or its
    /// pointing (D-W129, J31 S6/S7). A bundled Target is saved first.
    ///
    /// Only a session holding exactly the lights the review showed together
    /// takes it ([`SessionWrite::Frozen`]): a session another frame joined
    /// since (a standing session they rejoined, a light indexed after Start)
    /// is left as it is, and the Target is returned as not applied.
    pub(super) async fn file_under_targets(
        &self,
        op: Uuid,
        filed: &HashMap<Uuid, BTreeMap<u32, Uuid>>,
        reviewed: &HashMap<Uuid, BTreeSet<Uuid>>,
    ) -> Result<Vec<(u32, ImportDecisionKind)>, LibraryError> {
        let mut unapplied = Vec::new();
        let mut saved = None;
        for (target_id, lights) in filed {
            // The lights under this Target, per session the review showed.
            let mut by_session: Vec<(&BTreeSet<Uuid>, Vec<u32>)> = Vec::new();
            for (seq, asset_id) in lights {
                let Some(members) = reviewed.get(asset_id) else { continue };
                match by_session.iter_mut().find(|(known, _)| *known == members) {
                    Some((_, seqs)) => seqs.push(*seq),
                    None => by_session.push((members, vec![*seq])),
                }
            }
            for (members, seqs) in by_session {
                let outcome = self.file_session(op, *target_id, members, &mut saved).await;
                match outcome {
                    Ok(()) => {}
                    Err(LibraryError::Conflict { .. }) => unapplied
                        .extend(seqs.into_iter().map(|seq| (seq, ImportDecisionKind::Target))),
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(unapplied)
    }

    /// Confirm `target_id` on the one session holding exactly `members`.
    pub(super) async fn file_session(
        &self,
        op: Uuid,
        target_id: Uuid,
        members: &BTreeSet<Uuid>,
        saved: &mut Option<Arc<Vec<TargetCandidate>>>,
    ) -> Result<(), LibraryError> {
        let held = self.catalog().sessions_holding(members).await?;
        let [session] = held.as_slice() else {
            return Err(LibraryError::Conflict {
                id: target_id,
                current: 0,
                successors: Vec::new(),
            });
        };
        if saved.is_none() {
            *saved = Some(self.saved_targets().await?);
        }
        let Some(target) =
            self.known_target(saved.as_deref().map_or(&[], |s| s.as_slice()), target_id)
        else {
            return Ok(());
        };
        if matches!(target.provenance, Provenance::Seed { .. }) {
            self.catalog().record_seed_target(&target).await?;
        }
        self.catalog()
            .associate_target_as(
                SessionWrite::Frozen { op, members, rejoin: Rejoin::Exact },
                std::slice::from_ref(session),
                target.id,
            )
            .await?;
        Ok(())
    }

    /// Record the indexed and the skipped landed items, then fail an indexed
    /// frame whose raw set reads another camera ([`Self::check_cameras`]).
    /// A raw set's camera is derived from the indexed items, so it is read
    /// once they are recorded.
    pub(super) async fn record_indexed(
        &self,
        id: Uuid,
        indexed: &[ImportItemRecord],
        skipped: Vec<ImportItemRecord>,
        decisions: &[ReviewDecision],
    ) -> Result<(), LibraryError> {
        let progress: Vec<ImportItemRecord> = indexed.iter().cloned().chain(skipped).collect();
        if !progress.is_empty() {
            self.catalog().record_import_progress(id, &progress).await?;
        }
        let mismatched = self.check_cameras(indexed, decisions).await?;
        if !mismatched.is_empty() {
            self.catalog().record_import_progress(id, &mismatched).await?;
        }
        Ok(())
    }

    /// Refuse, right before it is queued, a calibration item whose raw set
    /// already reads another camera than the one Start saved on it
    /// (LIB-FR-26): it ends Failed with `CameraMismatch` and nothing on disk
    /// is touched. This only reads the set's derived camera; it writes no
    /// link and reserves nothing, so a set that changes after this check is
    /// caught by [`Self::check_cameras`] after indexing. Returns the items
    /// still to queue.
    pub(super) async fn refuse_held_cameras<'a>(
        &self,
        id: Uuid,
        transfers: Vec<&'a ImportItemRecord>,
    ) -> Result<Vec<&'a ImportItemRecord>, LibraryError> {
        let mut refused = Vec::new();
        let mut left = Vec::with_capacity(transfers.len());
        for record in transfers {
            let chosen = record.item.camera.as_ref().and_then(|q| q.chosen);
            let (Some(camera_id), None, Some(metadata)) =
                (chosen, &record.storage, &record.metadata)
            else {
                left.push(record);
                continue;
            };
            let key = grouping::capture_key(&recorded_metadata(&record.item, metadata), None).0;
            let held: BTreeSet<Uuid> = self
                .catalog()
                .linked_cameras_of_key(&key)
                .await?
                .into_iter()
                .flatten()
                .filter(|held| *held != camera_id)
                .collect();
            if held.is_empty() {
                left.push(record);
                continue;
            }
            let held: Vec<String> = held.iter().map(Uuid::to_string).collect();
            let mut next = record.clone();
            next.item.phase = ImportItemPhase::Failed;
            next.item.reason = Some(ItemReason::new(
                ReasonCode::CameraMismatch,
                format!(
                    "{} was saved for camera {camera_id}, but its raw set reads camera {}; \
                     nothing moved",
                    record.item.relative_path.display(),
                    held.join(", ")
                ),
            ));
            refused.push(next);
        }
        if !refused.is_empty() {
            self.catalog().record_import_progress(id, &refused).await?;
        }
        Ok(left)
    }

    /// Report, after indexing, an imported frame whose raw set reads another
    /// camera than the one Start saved on it (LIB-FR-26). Nothing is written
    /// to the set: its camera is derived when read, from a link the user
    /// confirmed, else from the one camera all its members' imports agree
    /// on. A frame whose set reads another camera ends Failed with
    /// `CameraMismatch`: it is in the library, but its answer was not
    /// applied. A set whose members disagree reads no camera and needs an
    /// answer; its frames are not failed. `indexed` and `decisions` are the
    /// indexed frames and their assets, in step; the failed frames come back.
    pub(super) async fn check_cameras(
        &self,
        indexed: &[ImportItemRecord],
        decisions: &[ReviewDecision],
    ) -> Result<Vec<ImportItemRecord>, LibraryError> {
        let assets: BTreeSet<Uuid> = indexed
            .iter()
            .zip(decisions)
            .filter(|(record, _)| record.item.camera.as_ref().and_then(|q| q.chosen).is_some())
            .map(|(_, decision)| decision.asset_id)
            .collect();
        let mut failed = Vec::new();
        if assets.is_empty() {
            return Ok(failed);
        }
        for session in self.catalog().sessions_holding(&assets).await? {
            let Some(held) = self.catalog().session_camera(session.session_id).await? else {
                continue;
            };
            let detail = self.catalog().session(session.session_id).await?;
            let members: BTreeSet<Uuid> = detail.assets.iter().map(|asset| asset.id).collect();
            for (record, decision) in indexed.iter().zip(decisions) {
                let Some(camera_id) = record.item.camera.as_ref().and_then(|q| q.chosen) else {
                    continue;
                };
                if camera_id == held.id || !members.contains(&decision.asset_id) {
                    continue;
                }
                let mut record = record.clone();
                record.item.phase = ImportItemPhase::Failed;
                record.item.reason = Some(ItemReason::new(
                    ReasonCode::CameraMismatch,
                    format!(
                        "{} is in the library, but its raw set reads camera {}, not {camera_id} \
                         as Start saved",
                        record.item.relative_path.display(),
                        held.id
                    ),
                ));
                failed.push(record);
            }
        }
        Ok(failed)
    }

    /// Record what the user set in review on the indexed frames, in one
    /// reviewed correction so they regroup once: a frame type as the frame's
    /// IMAGETYP correction and a merge as its framing label. The header bytes
    /// are untouched. A session the regroup forms is split within the
    /// import's `margins`, which it records as its own (D-W107).
    pub(super) async fn record_decisions(
        &self,
        op: Uuid,
        decisions: &[ReviewDecision],
        margins: &FramingMargins,
    ) -> Result<(), LibraryError> {
        let mut expected = Vec::new();
        let mut corrections = Vec::new();
        for decision in decisions {
            let mut fields = Vec::new();
            if let Some(frame_type) = decision.frame_type {
                fields.push(("imageType", image_type_text(frame_type).to_owned()));
            }
            if let Some(label) = &decision.framing_label {
                fields.push((FRAMING_LABEL_FIELD, label.clone()));
            }
            if fields.is_empty() {
                continue;
            }
            let asset = self.catalog().asset(decision.asset_id).await?;
            expected.push(ExpectedAsset {
                asset_id: asset.id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint,
            });
            corrections.extend(fields.into_iter().map(|(field, value)| CorrectionInput {
                asset_id: asset.id,
                field: field.into(),
                value: serde_json::Value::String(value),
            }));
        }
        if corrections.is_empty() {
            return Ok(());
        }
        let preview =
            self.preview_correction_owned(Some(op), &expected, &corrections, margins).await?;
        self.confirm_correction_owned(Some(op), preview.id, &expected, margins).await?;
        Ok(())
    }

    /// Scan one destination folder within the import's `margins` and wait
    /// for the scan to end. A scan already running on the location is
    /// waited for first.
    pub(super) async fn scan_scope(
        self: &Arc<Self>,
        location_id: Uuid,
        folder: &Path,
        margins: FramingMargins,
    ) -> Result<ScanOperation, LibraryError> {
        for _ in 0..SCAN_ATTEMPTS {
            let mut progress = self.subscribe_scan_progress();
            let running = self
                .catalog()
                .list_operations(Some(location_id), 0, 1)
                .await?
                .into_iter()
                .find(|operation| operation.state == ScanState::Running);
            if let Some(running) = running {
                self.scan_finished(&mut progress, running.id).await?;
                continue;
            }
            let scope = (!folder.as_os_str().is_empty()).then(|| NativePath::from_path(folder));
            let started = self.scan_within(location_id, scope, margins).await;
            match started {
                Ok(operation) => return self.scan_finished(&mut progress, operation.id).await,
                // Another scan began between the check and this one.
                Err(LibraryError::InvalidInput(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(LibraryError::SourceUnavailable(format!(
            "location {location_id} kept scanning; the landed copies are indexed on Retry"
        )))
    }

    pub(super) async fn scan_finished(
        &self,
        progress: &mut tokio::sync::broadcast::Receiver<ScanOperation>,
        id: Uuid,
    ) -> Result<ScanOperation, LibraryError> {
        let current = self.catalog().scan_status(id).await?;
        if current.state != ScanState::Running {
            return Ok(current);
        }
        loop {
            match progress.recv().await {
                Ok(operation) if operation.id == id && operation.state != ScanState::Running => {
                    return Ok(operation);
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let current = self.catalog().scan_status(id).await?;
                    if current.state != ScanState::Running {
                        return Ok(current);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    return Err(LibraryError::SourceUnavailable(
                        "scan progress closed before the scan ended".into(),
                    ));
                }
            }
        }
    }
}
