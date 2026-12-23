// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// The inputs a preview is read with, each read once: the Settings
    /// margins, the saved Targets, the cameras, and the library's receivers
    /// of its raw sets.
    pub(super) async fn preview_inputs(
        &self,
        record: &ImportRecord,
    ) -> Result<decision::Inputs, LibraryError> {
        let defaults = self.framing_margins().await?;
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        let margins = import_margins(&defaults, record);
        let receiving = self.receiving_subjects(&record.items, &margins, &cameras, false).await?;
        Ok(decision::Inputs { defaults, generation, saved, cameras, receiving })
    }

    /// Save a preview as `inputs` show it: the new revision.
    pub(super) async fn record_view(
        &self,
        record: &mut ImportRecord,
        inputs: decision::Inputs,
    ) -> Result<ImportRecord, LibraryError> {
        let margins = import_margins(&inputs.defaults, record);
        let snapshot = inputs.snapshot(&margins);
        self.replan_at(
            record.source_id,
            record.id,
            &record.choices,
            &snapshot,
            &inputs.saved,
            &mut record.items,
        )
        .await?;
        self.catalog()
            .revise_import(
                record.id,
                record.revision,
                None,
                &record.source_identity,
                &record.choices,
                record.split_override.as_ref(),
                &record.items,
            )
            .await
            .map(|(record, _)| record)
    }

    /// The token of `record`, or `Conflict` with the new revision when its
    /// inputs moved: the moved view is saved first, so the review reads it.
    pub(super) async fn token_or_conflict(
        &self,
        record: &mut ImportRecord,
    ) -> Result<decision::Token, LibraryError> {
        let inputs = self.preview_inputs(record).await?;
        match decision::Token::check(record, inputs) {
            Ok(token) => Ok(token),
            Err(inputs) => {
                let revised = self.record_view(record, inputs).await?;
                Err(LibraryError::Conflict {
                    id: revised.id,
                    current: revised.revision,
                    successors: Vec::new(),
                })
            }
        }
    }

    /// The view of a preview just saved with `inputs`; read again when the
    /// receivers moved since.
    pub(super) async fn saved_view(
        &self,
        record: ImportRecord,
        inputs: decision::Inputs,
    ) -> Result<ImportOperation, LibraryError> {
        let id = record.id;
        let mut inputs = inputs;
        let margins = import_margins(&inputs.defaults, &record);
        inputs.receiving =
            self.receiving_subjects(&record.items, &margins, &inputs.cameras, false).await?;
        if let Ok(token) = decision::Token::check(&record, inputs) {
            if let Ok(view) = self.preview_view(record, &token).await {
                return Ok(view);
            }
        }
        Box::pin(self.import_operation(id)).await
    }

    /// Every started import in `states`, most recently updated first, from
    /// its durable operation and item status (Home Pending ingestions,
    /// PRJ-FR-17 section 1). A preview is never listed, nor an import whose
    /// issue the user dismissed: a failed or partial one through
    /// [`Self::import_dismiss`], an interrupted one on its issue row until
    /// Retry (D-W158). See [`ImportListState`] for how a settled import reads.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn import_list(
        &self,
        states: &[ImportListState],
    ) -> Result<Vec<ImportListEntry>, LibraryError> {
        let wanted = |state| states.contains(&state);
        let mut recorded = Vec::new();
        if wanted(ImportListState::Running) {
            recorded.push(ImportState::Running);
        }
        if wanted(ImportListState::Interrupted) {
            recorded.push(ImportState::Interrupted);
        }
        let settled_clean = wanted(ImportListState::Settled);
        if settled_clean || wanted(ImportListState::Failed) || wanted(ImportListState::Partial) {
            recorded.push(ImportState::Settled);
        }
        let records = self.catalog().import_records(&recorded, !settled_clean).await?;
        Ok(records
            .into_iter()
            .filter_map(|record| {
                let items: Vec<ImportItem> =
                    record.items.into_iter().map(|item| item.item).collect();
                let summary = summarize(&items);
                let state = list_state(record.state, &summary)?;
                wanted(state).then_some(ImportListEntry {
                    id: record.id,
                    source_path: record.source_path,
                    state,
                    summary,
                    updated_at: record.updated_at,
                })
            })
            .collect())
    }

    /// Dismiss a settled import that failed or only partly completed: Home's
    /// Pending ingestions stops listing it (owner's answer, 2026-11-02). Its
    /// failed-work issue is recorded dismissed (D-W158); a settled import
    /// never changes again, so it stays dismissed. Dismissing it again keeps
    /// the first record. Nothing else changes; its own page still shows it.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `InvalidInput` for a preview, a
    /// running or interrupted import (which Retry resumes) and one that
    /// settled cleanly; `PersistenceFailure` when the catalog cannot be read
    /// or written.
    pub async fn import_dismiss(&self, id: Uuid) -> Result<(), LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let items: Vec<ImportItem> = record.items.into_iter().map(|item| item.item).collect();
        let refused = match list_state(record.state, &summarize(&items)) {
            Some(ImportListState::Failed | ImportListState::Partial) => None,
            None => Some("a preview has not run"),
            Some(ImportListState::Running) => Some("a running import can't be dismissed"),
            Some(ImportListState::Interrupted) => {
                Some("an interrupted import waits for Retry or Abandon and can't be dismissed")
            }
            Some(ImportListState::Settled) => {
                Some("a cleanly settled import has nothing to dismiss")
            }
        };
        if let Some(refused) = refused {
            return Err(LibraryError::InvalidInput(refused.into()));
        }
        // `IssueKind::of_import(Settled)`, the issue the import list filters on.
        let issue = crate::issues::on_operation(IssueKind::WorkFailed, id, None);
        self.catalog().dismiss_issue(&issue.fingerprint).await
    }

    /// Look at the folder at import source `path` and record it
    /// (STO-IMP-FR-06): the epoch moves when it is gone, back, or another
    /// folder since the last look.
    ///
    /// A look and its record are two steps, and the folder can change
    /// between them (another writer holds the catalog, say). So the folder is
    /// looked at again once the record is in, and recorded again until a
    /// look after the record agrees with it: the epoch returned was current
    /// at a look taken after it was written. A folder that changes under
    /// every attempt is recorded gone.
    pub(super) async fn source_epoch(
        &self,
        path: &NativePath,
    ) -> Result<SourceEpoch, LibraryError> {
        Ok(self.observe(path).await?.0)
    }

    /// [`Self::source_epoch`] with the look it confirmed, so an answer shown
    /// to the user comes from the same observation as the epoch that admits
    /// the evidence beside it.
    pub(super) async fn observe(
        &self,
        path: &NativePath,
    ) -> Result<(SourceEpoch, Look), LibraryError> {
        let mut seen = look(path).await?;
        for _ in 0..PASS_ATTEMPTS {
            let epoch = self.catalog().observe_import_source(path, seen.seen.as_ref()).await?;
            let again = look(path).await?;
            if same_folder(seen.seen.as_ref(), again.seen.as_ref()) {
                return Ok((epoch, again));
            }
            seen = again;
        }
        let gone = Look { availability: Availability::Offline, seen: None };
        Ok((self.catalog().observe_import_source(path, None).await?, gone))
    }

    /// Record the loss `result` reports before the caller hears of it
    /// (STO-IMP-FR-06): a call that answers `SourceUnavailable` has seen the
    /// source gone, so every digest read through it before then stops
    /// standing, whatever the next look finds. Any other failure may be the
    /// source going away under a read (a folder below the root, a file):
    /// the source is looked at then, and a loss found is recorded.
    pub(super) async fn recording_loss<T>(
        &self,
        path: &NativePath,
        result: Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        if let Err(error) = &result {
            if reports_loss(error) {
                self.catalog().observe_import_source(path, None).await?;
            } else {
                self.source_epoch(path).await?;
            }
        }
        result
    }

    /// Settle passes over the source, from availability epoch `start`, until
    /// one ends in the epoch it started in or with the source gone
    /// (STO-IMP-FR-06). A pass the epoch moved under while the source stayed
    /// or came back is read again: its digests were read under an epoch that
    /// is no longer current. Returns the items and the epoch the last pass
    /// ended in, which the write compares and sets.
    pub(super) async fn settled_pass(
        &self,
        path: &NativePath,
        root: &Path,
        import_id: Option<Uuid>,
        mut start: SourceEpoch,
        mut items: Vec<ImportItemRecord>,
        check: ImportCheck,
    ) -> Result<(Vec<ImportItemRecord>, SourceEpoch), LibraryError> {
        let mut passes = 0;
        loop {
            items = self.settle_source(path, root, import_id, start.epoch, items, check).await?;
            passes += 1;
            let end = self.source_epoch(path).await?;
            if end == start || !end.available || passes == PASS_ATTEMPTS {
                return Ok((items, end));
            }
            start = end;
        }
    }

    pub(super) async fn preview_record(
        &self,
        id: Uuid,
        expected_revision: u64,
    ) -> Result<ImportRecord, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        if record.revision != expected_revision {
            return Err(LibraryError::Conflict {
                id,
                current: record.revision,
                successors: Vec::new(),
            });
        }
        if record.state != ImportState::Previewed {
            // A started job is frozen: every edit of it is a Conflict.
            return Err(LibraryError::Conflict {
                id,
                current: record.revision,
                successors: Vec::new(),
            });
        }
        Ok(record)
    }

    /// Apply `change` to a preview as the token of `expected_revision`
    /// shows it, then route it again with the margins after it. The change
    /// sees the preview only through that token: the inputs are read once
    /// and checked against what the revision showed, and nothing it is
    /// given names a subject read since. The change is refused with
    /// `Conflict`, recording nothing, when some item's subject is no longer
    /// the one `expected_revision` showed (the Settings margins, the saved
    /// Targets, the cameras, the receivers, a rig version): the preview is
    /// saved as it is now instead, so the review reads the new revision.
    /// Each decision the change answers binds to its subject as the change
    /// leaves it.
    pub(super) async fn revise_preview(
        &self,
        id: Uuid,
        expected_revision: u64,
        change: impl FnOnce(&mut ImportRecord, &decision::Token) -> Result<(), LibraryError>,
    ) -> Result<ImportOperation, LibraryError> {
        let (record, _, inputs) = self.revise_record(id, expected_revision, change).await?;
        self.saved_view(record, inputs).await
    }

    /// [`Self::revise_preview`] without the view: the record as committed, the
    /// preview's raw before-image and the inputs the review read.
    pub(super) async fn revise_record(
        &self,
        id: Uuid,
        expected_revision: u64,
        change: impl FnOnce(&mut ImportRecord, &decision::Token) -> Result<(), LibraryError>,
    ) -> Result<(ImportRecord, persistence_library::ImportBefore, decision::Inputs), LibraryError>
    {
        let mut record = self.preview_record(id, expected_revision).await?;
        let token = self.token_or_conflict(&mut record).await?;
        // Every decision held binds before the change, so the change's
        // answers are the only unbound ones it binds.
        decision::take_back(&mut record.items, &token.snapshot());
        change(&mut record, &token)?;
        let mut inputs = token.into_inputs();
        let margins = import_margins(&inputs.defaults, &record);
        inputs.receiving =
            self.receiving_subjects(&record.items, &margins, &inputs.cameras, false).await?;
        let snapshot = inputs.snapshot(&margins);
        decision::bind_answered(&mut record.items, &snapshot);
        self.replan_at(
            record.source_id,
            id,
            &record.choices,
            &snapshot,
            &inputs.saved,
            &mut record.items,
        )
        .await?;
        let (record, before) = self
            .catalog()
            .revise_import(
                id,
                expected_revision,
                None,
                &record.source_identity,
                &record.choices,
                record.split_override.as_ref(),
                &record.items,
            )
            .await?;
        Ok((record, before, inputs))
    }

    /// Route `items` again with the saved Targets and cameras of now, and
    /// take back every decision that no longer binds to its subject.
    pub(super) async fn replan(
        &self,
        source_id: Option<Uuid>,
        operation_id: Uuid,
        choices: &[ImportChoice],
        margins: &FramingMargins,
        items: &mut [ImportItemRecord],
    ) -> Result<(), LibraryError> {
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        // `replan_at` reads the receivers itself, for the items as it routes them.
        let snapshot = decision::Snapshot {
            margins,
            generation: Some(generation),
            cameras: &cameras,
            started: false,
            receiving: &HashMap::new(),
        };
        self.replan_at(source_id, operation_id, choices, &snapshot, &saved, items).await
    }

    /// Route `items` with one snapshot of the inputs and take back every
    /// decision that no longer binds: once before routing, so a Target
    /// choice made for another session files nothing, and once after, when
    /// routing read another rig version; a decision taken back then routes
    /// again. Each light records the session this revision shows it in.
    pub(super) async fn replan_at(
        &self,
        source_id: Option<Uuid>,
        operation_id: Uuid,
        choices: &[ImportChoice],
        snapshot: &decision::Snapshot<'_>,
        saved: &[TargetCandidate],
        items: &mut [ImportItemRecord],
    ) -> Result<(), LibraryError> {
        let margins = snapshot.margins;
        let targets = (snapshot.generation.unwrap_or_default(), saved);
        // The library's receivers of the import's raw sets, read for the
        // items as they stand at each step.
        let (cameras, started) = (snapshot.cameras, snapshot.started);
        let receiving = self.receiving_subjects(items, margins, cameras, started).await?;
        decision::take_back(items, &decision::Snapshot { receiving: &receiving, ..*snapshot });
        self.route(source_id, operation_id, choices, margins, targets, items).await?;
        let receiving = self.receiving_subjects(items, margins, cameras, started).await?;
        if decision::take_back(items, &decision::Snapshot { receiving: &receiving, ..*snapshot }) {
            self.route(source_id, operation_id, choices, margins, targets, items).await?;
        }
        let receiving = self.receiving_subjects(items, margins, cameras, started).await?;
        decision::mark_shown(items, &decision::Snapshot { receiving: &receiving, ..*snapshot });
        Ok(())
    }

    /// The margins an import's lights split with: the ones Start recorded,
    /// else the Settings default with the import's own centre and rotation
    /// limits, if it has them (CF2, LIB-FR-24).
    pub(super) async fn import_margins(
        &self,
        record: &ImportRecord,
    ) -> Result<FramingMargins, LibraryError> {
        if let Some(started) = record.started_margins {
            return Ok(started);
        }
        Ok(import_margins(&self.framing_margins().await?, record))
    }
}
