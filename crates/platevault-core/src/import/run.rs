// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// Start a previewed import: record Copy or Move and approve exactly the
    /// Ready items of `expected_revision`, each with its recorded identity and
    /// SHA-256. Nothing is written until [`Self::run_import`]. Each Ready
    /// item's digest must have been read under the source's availability
    /// epoch now, with the source there (STO-IMP-FR-06).
    ///
    /// # Errors
    /// `Conflict` when the preview changed since it was shown, a loss or
    /// return of its source was seen since a digest was read, or once
    /// started; `InvalidInput` when nothing is Ready.
    pub async fn start_import(
        &self,
        id: Uuid,
        expected_revision: u64,
        mode: ImportMode,
    ) -> Result<ImportOperation, LibraryError> {
        let mut shown = self.catalog().import_record(id).await?;
        if shown.revision != expected_revision || shown.state != ImportState::Previewed {
            return Err(LibraryError::Conflict {
                id,
                current: shown.revision,
                successors: Vec::new(),
            });
        }
        // Start takes the token of the revision the review showed as its only
        // description of the subjects: the margins it records (which
        // execution, Retry and every later view split with), the saved
        // Targets and cameras it checks the plan with. A token whose inputs
        // moved is a Conflict, never a Start.
        let token = self.token_or_conflict(&mut shown).await?;
        self.require_reviewed_plan(&shown, &token).await?;
        self.require_one_camera(&shown, &token.inputs().cameras).await?;
        // Start freezes the job in its own transaction: the margins, every
        // decision on the items (already recorded), and each library session
        // a repin reaches as the token showed it. Execution reads only these.
        let frozen = self.frozen_receivers(&shown, &token).await?;
        let epoch = self.source_epoch(&shown.source_path).await?;
        let record = self
            .catalog()
            .start_import(id, expected_revision, epoch.epoch, mode, token.margins(), &frozen)
            .await?;
        self.import_view(record).await
    }

    /// Refuse Start when the plan the review showed is not the plan Start
    /// would freeze: routed again now, with the Settings margins, saved
    /// Targets and rig versions of now, some light would split into another
    /// session than its answers were made for, file under another Target, or
    /// read another rig version, or some answer no longer binds to its
    /// session (a light replaced at its path, another member). The preview
    /// is saved as routed now, its unbound answers taken back, and Start
    /// answers `Conflict` with the new revision, so the review shows it
    /// before anything is applied.
    pub(super) async fn require_reviewed_plan(
        &self,
        shown: &ImportRecord,
        token: &decision::Token,
    ) -> Result<(), LibraryError> {
        let mut items = shown.items.clone();
        let saved = &token.inputs().saved;
        self.replan_at(
            shown.source_id,
            shown.id,
            &shown.choices,
            &token.snapshot(),
            saved,
            &mut items,
        )
        .await?;
        // The plan inputs Start freezes: every decision each item holds with
        // its binding, the session each light is shown in, the Target it
        // files under and its rig version. Cameras keep their own check at
        // Start (`require_one_camera`, the catalog's Start).
        let planned = |record: &ImportItemRecord| {
            (
                decision::recorded(record),
                record.shown.clone(),
                record.item.target_id,
                record.item.rig.clone(),
                record.item.phase,
            )
        };
        let same = items.len() == shown.items.len()
            && items.iter().zip(&shown.items).all(|(now, then)| planned(now) == planned(then));
        if same {
            return Ok(());
        }
        let (revised, _) = self
            .catalog()
            .revise_import(
                shown.id,
                shown.revision,
                None,
                &shown.source_identity,
                &shown.choices,
                shown.split_override.as_ref(),
                &items,
            )
            .await?;
        Err(LibraryError::Conflict {
            id: shown.id,
            current: revised.revision,
            successors: Vec::new(),
        })
    }

    /// Refuse Start unless each calibration session the Ready darks and bias
    /// join names one camera (LIB-FR-26, LIB-AC-28): the camera each file of
    /// a capture key settles on (its answer, or the one camera of its model)
    /// and the camera that key's library session is linked to, by model or
    /// by confirmation, must agree. An import never changes a session's
    /// camera: a file of one matching camera is never asked, but it may not
    /// join a session linked to another. A file that still needs an answer
    /// is refused by the catalog's Start, in its own transaction, from the
    /// same [`camera_choice_state`].
    pub(super) async fn require_one_camera(
        &self,
        record: &ImportRecord,
        cameras: &[Camera],
    ) -> Result<(), LibraryError> {
        let mut groups: BTreeMap<String, Vec<(&ImportItem, Uuid, bool)>> = BTreeMap::new();
        for record in &record.items {
            let item = &record.item;
            if item.phase != ImportItemPhase::Ready || item.excluded {
                continue;
            }
            let state = camera_choice_state(record, cameras);
            let Some(camera_id) = state.camera_id() else { continue };
            let answered = matches!(state, CameraChoiceState::Valid { .. });
            let Some(metadata) = &record.metadata else { continue };
            let key = grouping::capture_key(&recorded_metadata(item, metadata), None).0;
            groups.entry(key).or_default().push((item, camera_id, answered));
        }
        let named = |item: &ImportItem| item.relative_path.display();
        let camera_name = |camera_id: &Uuid| {
            cameras.iter().find(|camera| camera.id == *camera_id).map_or_else(
                || "no camera".to_owned(),
                |camera| camera.alias.clone().unwrap_or_else(|| camera.model.clone()),
            )
        };
        let refuse = |message: String| LibraryError::InvalidField {
            field: FieldPath::new("cameraChoice"),
            message,
        };
        for (key, items) in groups {
            let existing = self.catalog().linked_cameras_of_key(&key).await?;
            let held: BTreeSet<Uuid> = existing.iter().flatten().copied().collect();
            let mut answers = held.clone();
            answers.extend(items.iter().map(|(_, camera_id, _)| *camera_id));
            if answers.len() > 1 {
                let files: Vec<String> = items
                    .iter()
                    .map(|(item, camera_id, _)| {
                        format!("{} ({})", named(item), camera_name(camera_id))
                    })
                    .collect();
                let library = if held.is_empty() {
                    String::new()
                } else {
                    let held: Vec<String> = held.iter().map(camera_name).collect();
                    format!("; the session they join is on {}", held.join(", "))
                };
                return Err(refuse(format!(
                    "frames of one calibration session were given different cameras: {}{library}",
                    files.join(", ")
                )));
            }
            // Only a user's answer needs the session linked first; a file of
            // one matching camera joins by model, as before.
            if existing.iter().any(Option::is_none)
                && items.iter().any(|(_, _, answered)| *answered)
            {
                let files: Vec<String> = items
                    .iter()
                    .filter(|(_, _, answered)| *answered)
                    .map(|(item, _, _)| named(item))
                    .collect();
                return Err(refuse(format!(
                    "{} join a library session with no confirmed camera; confirm its camera \
                     first",
                    files.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// Execute or resume a started import until every approved item has an
    /// outcome, or until its source or a destination goes offline (the import
    /// is then Interrupted and this is its Retry). Landed copies are indexed;
    /// while one waits for its offline destination the import stays
    /// Interrupted, so its Retry indexes it and records the type the user set.
    ///
    /// # Errors
    /// `InvalidInput` for a preview or while another call runs this import;
    /// journal, scan and catalog failures.
    pub async fn run_import(
        self: &Arc<Self>,
        id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<ImportOperation, LibraryError> {
        self.run_import_checked(id, trash, ImportCheck::default()).await
    }

    /// [`Self::run_import`] with the test seams of `check`.
    ///
    /// # Errors
    /// As [`Self::run_import`].
    pub async fn run_import_checked(
        self: &Arc<Self>,
        id: Uuid,
        trash: Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let _runner = Runner::claim(id)?;
        let record = self.catalog().import_record(id).await?;
        let mode = match (record.state, record.mode) {
            (ImportState::Previewed, _) => {
                return Err(LibraryError::InvalidInput(
                    "start the import before running it".into(),
                ));
            }
            (ImportState::Settled, _) => return self.import_view(record).await,
            (_, Some(mode)) => mode,
            (_, None) => {
                return Err(LibraryError::PersistenceFailure(format!(
                    "started import {id} records no mode"
                )));
            }
        };
        match self.drive_import_logged(id, mode, &record, &trash, check).await {
            Ok(view) => {
                if view.state == ImportState::Settled {
                    self.after_release(id).await;
                    // Solving takes seconds per frame: the import has settled
                    // and returns now; the angles land as they are solved.
                    let library = Arc::clone(self);
                    tokio::spawn(async move { library.solve_after_import(id).await });
                }
                Ok(view)
            }
            Err(error) => {
                self.fail_import(id, &error).await;
                self.after_release(id).await;
                Err(error)
            }
        }
    }

    /// After an import settles and releases its library sessions: the
    /// system work the hold deferred on them (Target suggestions in each
    /// destination, calibration matching). Best effort, like after a scan.
    pub(super) async fn after_release(&self, id: Uuid) {
        let Ok(record) = self.catalog().import_record(id).await else { return };
        if record.state != ImportState::Settled {
            return;
        }
        let locations: BTreeSet<Uuid> =
            record.items.iter().filter_map(|item| item.item.destination_location_id).collect();
        for location_id in locations {
            if let Err(error) = self.refresh_target_suggestions(location_id).await {
                tracing::warn!(%error, %location_id, "target suggestions not refreshed after import");
            }
        }
        self.match_calibration_after_commit().await;
    }

    /// Plate-solve the lights an import indexed that have no sky angle, when
    /// the automatic solver is on. Best effort: a frame that cannot be solved
    /// stays unknown.
    pub(super) async fn solve_after_import(&self, id: Uuid) {
        let Some(solver) = self.plate_solver() else { return };
        // A setting that cannot be read is the default: on.
        if self.workflow_settings().await.is_ok_and(|record| !record.settings.plate_solve.auto) {
            return;
        }
        let Ok(record) = self.catalog().import_record(id).await else { return };
        let lights: BTreeSet<Uuid> = record
            .items
            .iter()
            .filter(|item| item.item.classification == Some(NamingFrameType::Light))
            .filter_map(|item| item.indexed_asset)
            .collect();
        if lights.is_empty() {
            return;
        }
        match self.plate_solve_frames(solver, &lights, None).await {
            Ok(report) => tracing::info!(
                solved = report.solved.len(),
                failed = report.failed.len(),
                "plate solve after import"
            ),
            Err(error) => tracing::warn!(%error, "plate solve after import stopped"),
        }
    }

    /// An error after Start never leaves the import Running: each approved
    /// item without an outcome ends with the typed reason `Interrupted`,
    /// Failed when nothing was queued for it, else Uncertain, and so does a
    /// transferred copy the error left unindexed: it keeps its destination
    /// and `landed`, the detail says what happened to its source, and the
    /// import then falls short instead of reading clean. The import settles.
    /// When the catalog cannot record that, the import is left Interrupted
    /// for a Retry, never settled clean; the error the run returns already
    /// says why.
    pub(super) async fn fail_import(&self, id: Uuid, error: &LibraryError) {
        let why = format!("stopped on an error: {error}");
        let Ok(record) = self.catalog().import_record(id).await else {
            let _ = self.catalog().set_import_state(id, ImportState::Interrupted).await;
            return;
        };
        if record.state != ImportState::Running {
            return;
        }
        // An import holding a review answer a transient fault left unwritten
        // is never settled short: it waits for Retry as it is, so the answer
        // still applies (LIB-FR-24). A refused answer holds nothing.
        let outstanding = match self.import_answer_statuses(id).await {
            Ok(statuses) => statuses.iter().any(answers::AnswerStatus::outstanding),
            // Unreadable: a fault, so any answer standing on an item holds.
            Err(_) => record.items.iter().any(|item| {
                !item.item.calibration_choice.is_empty() || !item.item.repin_opt_ins.is_empty()
            }),
        };
        if outstanding {
            let _ = self.catalog().set_import_state(id, ImportState::Interrupted).await;
            return;
        }
        let _ = self.settle_unfinished(id, &record, &why).await;
    }

    /// Give up an interrupted import whose source or destination never
    /// returns: each approved item without an outcome ends `Interrupted` (as
    /// after an error), the import settles and its library sessions are
    /// released. It then reads as a failed or partial import, which Dismiss
    /// can clear. Retry stays the way to resume it; this is the way out.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `InvalidInput` unless the import is
    /// interrupted, or while another call runs it; `PersistenceFailure` when
    /// the catalog cannot record it (the import then stays interrupted).
    pub async fn import_abandon(&self, id: Uuid) -> Result<(), LibraryError> {
        let _runner = Runner::claim(id)?;
        let record = self.catalog().import_record(id).await?;
        if record.state != ImportState::Interrupted {
            return Err(LibraryError::InvalidInput(
                "only an interrupted import can be abandoned".into(),
            ));
        }
        self.settle_unfinished(id, &record, "was abandoned").await?;
        self.after_release(id).await;
        Ok(())
    }

    /// Record the typed reason `Interrupted` on every item without an outcome
    /// and settle the import. `why` completes "the import ...".
    pub(super) async fn settle_unfinished(
        &self,
        id: Uuid,
        record: &ImportRecord,
        why: &str,
    ) -> Result<(), LibraryError> {
        let open: Vec<ImportItemRecord> = record
            .items
            .iter()
            .filter_map(|item| {
                let mut next = item.clone();
                let detail = match item.item.phase {
                    ImportItemPhase::Pending | ImportItemPhase::Landed => {
                        let queued =
                            item.storage.is_some() || item.item.phase == ImportItemPhase::Landed;
                        next.item.phase = if queued {
                            ImportItemPhase::Uncertain
                        } else {
                            ImportItemPhase::Failed
                        };
                        format!("the import {why}")
                    }
                    phase @ (ImportItemPhase::Copied
                    | ImportItemPhase::Moved
                    | ImportItemPhase::SourceKept)
                        if item.item.landed && !item.item.indexed =>
                    {
                        next.item.phase = ImportItemPhase::Uncertain;
                        format!(
                            "the copy landed ({phase:?}), but the import {why} before indexing it"
                        )
                    }
                    _ => return None,
                };
                next.item.reason = Some(ItemReason::new(ReasonCode::Interrupted, detail));
                Some(next)
            })
            .collect();
        if !open.is_empty() {
            if let Err(error) = self.catalog().record_import_progress(id, &open).await {
                let _ = self.catalog().set_import_state(id, ImportState::Interrupted).await;
                return Err(error);
            }
        }
        self.catalog().set_import_state(id, ImportState::Settled).await.map(|_| ())
    }

    /// [`Self::drive_import`] with its start and outcome at INFO.
    async fn drive_import_logged(
        self: &Arc<Self>,
        id: Uuid,
        mode: ImportMode,
        record: &ImportRecord,
        trash: &Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let began = std::time::Instant::now();
        tracing::info!(operation_id = %id, "import run started");
        let driven = self.drive_import(id, mode, record, trash, check).await;
        tracing::info!(operation_id = %id, ok = driven.is_ok(), elapsed = ?began.elapsed(), "import run ended");
        driven
    }

    pub(super) async fn drive_import(
        self: &Arc<Self>,
        id: Uuid,
        mode: ImportMode,
        record: &ImportRecord,
        trash: &Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let roots = self.roots(record).await?;
        let sighting = roots.online(record).await?;
        if !sighting.online {
            self.sighted(&record.source_path, &sighting, check).await?;
            return self.interrupt(id, check).await;
        }
        if record.state == ImportState::Interrupted {
            self.catalog().set_import_state(id, ImportState::Running).await?;
        }
        loop {
            match self.advance_import(id, mode, &roots, trash, check).await? {
                Advance::Continue => {}
                Advance::Offline => return self.interrupt(id, check).await,
                Advance::Done => break,
            }
        }
        let state = if self.index_landed(id, &roots, check).await? {
            ImportState::Interrupted
        } else {
            ImportState::Settled
        };
        let record = self.catalog().set_import_state(id, state).await?;
        if state == ImportState::Settled {
            // LIB-AC-43: a completed Import is followed by a duplicate scan.
            let library = Arc::clone(self);
            tokio::spawn(
                async move { library.scan_duplicates(DuplicateScanTrigger::Import).await },
            );
        }
        self.import_view(record).await
    }

    /// One durable step: take the journal's progress into the items, then
    /// step the open storage operation, or queue the next one.
    pub(super) async fn advance_import(
        &self,
        id: Uuid,
        mode: ImportMode,
        roots: &Roots,
        trash: &Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<Advance, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let sighting = roots.online(&record).await?;
        let online = sighting.online;
        if !online {
            // Recorded before anything acts on it: the journal step below
            // can go on without stopping, and a later look may find the
            // source back (R19).
            check.writing("sighting")?;
            self.sighted(&record.source_path, &sighting, check).await?;
            check.stepped("sighting");
        }
        if let Some(storage_id) = record.items.iter().find_map(|item| item.storage) {
            let operation = self.catalog().storage_operation(storage_id.operation_id).await?;
            let changes = journal_changes(&record, &operation, online)?;
            if !changes.is_empty() {
                check.writing("journal")?;
                self.catalog().record_import_progress(id, &changes).await?;
                check.stepped("journal");
            }
            if operation.state == StorageOperationState::Settled {
                return Ok(Advance::Continue);
            }
            if !online {
                return Ok(Advance::Offline);
            }
            check.writing("storage")?;
            self.step_storage_operation(storage_id.operation_id, Arc::clone(trash)).await?;
            check.stepped("storage");
            return Ok(Advance::Continue);
        }
        let phase = |phase| move |item: &&ImportItemRecord| item.item.phase == phase;
        let transfers: Vec<&ImportItemRecord> =
            record.items.iter().filter(phase(ImportItemPhase::Pending)).collect();
        let retirements: Vec<&ImportItemRecord> =
            record.items.iter().filter(phase(ImportItemPhase::Landed)).collect();
        if transfers.is_empty() && retirements.is_empty() {
            return Ok(Advance::Done);
        }
        if !online {
            return Ok(Advance::Offline);
        }
        if transfers.is_empty() {
            self.queue_retirements(id, &retirements, roots).await?;
        } else {
            check.writing("cameras")?;
            let transfers = self.refuse_held_cameras(id, transfers).await?;
            check.stepped("cameras");
            if transfers.is_empty() {
                return Ok(Advance::Continue);
            }
            let kind = match mode {
                ImportMode::Copy => StorageOperationKind::Copy,
                ImportMode::Move => StorageOperationKind::Move,
            };
            let drafts = transfers
                .iter()
                .map(|item| transfer_draft(item, roots))
                .collect::<Result<Vec<_>, _>>()?;
            check.writing("queue")?;
            self.queue(id, kind, &transfers, &drafts).await?;
        }
        check.stepped("queue");
        Ok(Advance::Continue)
    }

    /// An import as Import shows it.
    ///
    /// # Errors
    /// `NotFound` for an unknown import.
    pub async fn import_operation(&self, id: Uuid) -> Result<ImportOperation, LibraryError> {
        // A preview is shown only from its token: the inputs read once and
        // checked against what its revision recorded. A read whose inputs
        // show other subjects records them as a new revision and reads
        // again, so the revision it returns names exactly what it shows.
        let mut current = 0;
        for _ in 0..4 {
            let mut record = self.catalog().import_record(id).await?;
            current = record.revision;
            if record.state != ImportState::Previewed {
                return self.import_view(record).await;
            }
            let inputs = self.preview_inputs(&record).await?;
            let token = match decision::Token::check(&record, inputs) {
                Ok(token) => token,
                Err(inputs) => match self.record_view(&mut record, inputs).await {
                    Ok(_) | Err(LibraryError::Conflict { .. }) => continue,
                    Err(error) => return Err(error),
                },
            };
            match self.preview_view(record, &token).await {
                Err(LibraryError::Conflict { .. }) => {}
                shown => return shown,
            }
        }
        // The inputs moved on every read: retryable.
        Err(LibraryError::Conflict { id, current, successors: Vec::new() })
    }
}
