// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// Every calibration process, after giving each indexed raw calibration
    /// session without one a process awaiting Stack.
    ///
    /// # Errors
    /// A persistence failure.
    pub async fn calibration_processes(&self) -> Result<Vec<CalibrationProcess>, LibraryError> {
        let raws: Vec<(Uuid, InputKind)> = self
            .raw_sets()
            .await?
            .into_iter()
            .filter_map(|input| match input.input {
                CandidateRef::RawSet { session_id, .. } => Some((session_id, input.kind)),
                _ => None,
            })
            .collect();
        self.catalog().ensure_calibration_processes(&raws).await?;
        self.catalog().calibration_processes().await
    }

    /// Every listed raw set, page by page until a short page.
    pub(super) async fn raw_sets(&self) -> Result<Vec<CalibrationInputSummary>, LibraryError> {
        const PAGE: u32 = 1000;
        let mut all = Vec::new();
        loop {
            let offset = u32::try_from(all.len()).map_err(|_| {
                LibraryError::PersistenceFailure("too many raw calibration sets".into())
            })?;
            let query = InputQuery {
                form: Some(InputForm::RawSet),
                offset,
                limit: PAGE,
                ..InputQuery::default()
            };
            let page = self.calibration_inputs(&query).await?;
            let short = page.len() < PAGE as usize;
            all.extend(page);
            if short {
                return Ok(all);
            }
        }
    }

    /// Home's Open work (PRJ-FR-17 §3): every running, waiting or failed
    /// process with its step progress and the Projects using its session.
    ///
    /// # Errors
    /// A persistence failure.
    pub async fn calibration_open_work(&self) -> Result<Vec<OpenCalibrationProcess>, LibraryError> {
        let processes = self.calibration_processes().await?;
        let mut projects = self.catalog().calibration_process_projects().await?;
        Ok(processes
            .iter()
            .filter_map(|process| {
                process.open_work(projects.remove(&process.session_id).unwrap_or_default())
            })
            .collect())
    }

    /// Whether process `id`'s raw frames may go to the OS Trash, and what
    /// stands in the way (CAL-FR-27; astro_plan-pq6ad). A read: nothing moves.
    ///
    /// # Errors
    /// `NotFound` for an unknown process; a persistence failure.
    pub async fn calibration_raws_retirement(
        &self,
        id: Uuid,
    ) -> Result<RawsRetirement, LibraryError> {
        Ok(retirement(&self.catalog().calibration_process(id).await?))
    }

    /// Move process `id`'s raw frames to the OS Trash after the user
    /// confirmed (CAL-FR-27, J36 S5-S7; astro_plan-pq6ad). `revision` is the
    /// one [`Self::calibration_raws_retirement`] read: the process must still
    /// be at it, so the confirmation covers exactly the blockers the user
    /// saw. Hard blockers refuse; confirmable ones need `confirm`. Keep raw
    /// calibration frames refuses, read now.
    ///
    /// Every frame's intent is saved first. The mover then runs in one
    /// revision-checked transaction that holds the catalog writer until each
    /// frame's outcome is recorded, and each frame is re-verified against
    /// the bytes Stack froze right before its move. A process that ended
    /// mid-move reads `Partial` with the unproven frames `Uncertain` after
    /// the next watch pass; calling this again retries what did not move.
    ///
    /// # Errors
    /// `Conflict` for a stale `revision`; `InvalidInput` for a hard blocker,
    /// a missing confirmation, kept raws or raws already Trashed, or an
    /// operation in flight; `NotFound`; a persistence failure.
    pub async fn calibration_trash_raws(
        &self,
        id: Uuid,
        revision: crate::Revision,
        confirm: bool,
        trash: Arc<dyn OsTrash>,
    ) -> Result<RawsTrashReport, LibraryError> {
        let _claim = Claim::require(id)?;
        let mut process = self.catalog().calibration_process(id).await?;
        if process.revision != revision {
            return Err(LibraryError::Conflict {
                id,
                current: process.revision,
                successors: Vec::new(),
            });
        }
        if !matches!(process.raws, Some(RawsOutcome::PendingReview | RawsOutcome::Partial)) {
            return Err(LibraryError::InvalidInput(
                "the raw frames are kept, not yet reviewed, or already in the Trash".into(),
            ));
        }
        if self.keep_raw_frames().await? {
            return Err(LibraryError::InvalidInput(
                "Keep raw calibration frames is on; the raw frames stay".into(),
            ));
        }
        let blockers = retirement(&process).blockers;
        if blockers.iter().any(|blocker| !blocker.confirmable) {
            return Err(LibraryError::InvalidInput(
                "a blocker no confirmation clears stands in the way; the raw frames stay".into(),
            ));
        }
        if !blockers.is_empty() && !confirm {
            return Err(LibraryError::InvalidInput(
                "the raw frames need the user's confirmation; they stay".into(),
            ));
        }
        // Intent first: a process that ends in the mover still says which
        // frames it was moving.
        let moved: BTreeSet<Uuid> = process
            .raws_journal
            .iter()
            .filter(|entry| entry.state == RawMoveState::Moved)
            .map(|entry| entry.asset_id)
            .collect();
        process.raws_journal = process
            .raws_frozen
            .iter()
            .map(|raw| RawMove {
                asset_id: raw.asset_id,
                state: if moved.contains(&raw.asset_id) {
                    RawMoveState::Moved
                } else {
                    RawMoveState::Intent
                },
                reason: None,
            })
            .collect();
        process.raws = Some(RawsOutcome::Partial);
        self.catalog().save_calibration_process(&mut process).await?;
        let ((), saved) = self
            .catalog_shared()
            .calibration_process_guarded(process, move |current| {
                ((), Some(trash_frames(current, trash.as_ref())))
            })
            .await?;
        Ok(trash_report(&saved))
    }

    /// Stack: hand the raws to profile `profile_id` with `output_folder`,
    /// then watch the folder. A refused launch changes nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown process or profile; `InvalidInput` while it
    /// stacks or once registered, or for a relative output folder;
    /// `SourceUnavailable` when the application does not start.
    pub async fn calibration_stack(
        &self,
        id: Uuid,
        profile_id: Uuid,
        output_folder: NativePath,
        host: &ProcessHost,
    ) -> Result<CalibrationProcess, LibraryError> {
        if !output_folder.to_path_buf()?.is_absolute() {
            return Err(LibraryError::invalid_field(
                "outputFolder",
                "the output folder is not absolute",
            ));
        }
        let _claim = Claim::require(id)?;
        let mut process = self.catalog().calibration_process(id).await?;
        // Each attempt writes into a folder of its own, created empty by the
        // launch, so no earlier run's or other set's output is detected.
        let folder = output_folder.to_path_buf()?.join(format!("PlateVault {}", Uuid::new_v4()));
        // The candidate manifest; the saved process keeps the earlier one
        // until the claim saves, and gets it back on a refusal.
        let (frozen, evidence) = self.freeze_raws(&process).await?;
        let effects = Effects { library: self, host };
        let attempt = NativePath::from_path(&folder);
        let stacked = super::super::stack(
            &mut process,
            &effects,
            &Store(self),
            profile_id,
            attempt.clone(),
            frozen,
            evidence,
            &now(),
        )
        .await;
        if let Err(refusal) = stacked {
            // Only a refused launch leaves the folder for removal, and only an
            // empty one goes. Once the application started, the folder is
            // its own: a failed save after the launch keeps it and the
            // process needs attention, the saved Stack claim watched on the
            // next relaunch pass (review 10, blocker 3).
            if process.output_folder.as_ref() == Some(&attempt)
                && process.steps.stack.state != StepState::Failed
            {
                return Err(LibraryError::PersistenceFailure(format!(
                    "the application started on {} but its launch was not saved ({refusal}); \
                     the folder stays and the process needs attention",
                    folder.display()
                )));
            }
            // The launch removed what its attempt made (review 11, blocker 6).
            return Err(refusal);
        }
        Ok(process)
    }

    /// Detect now: look for the master; nothing there fails Detect with
    /// Tool output not found.
    ///
    /// # Errors
    /// `InvalidInput` when the process is not stacking; a persistence failure.
    pub async fn calibration_detect_now(
        &self,
        id: Uuid,
        host: &ProcessHost,
    ) -> Result<CalibrationProcess, LibraryError> {
        self.detect_one(id, host, true).await
    }

    /// Cancel a running stack: Stack is To do again; nothing moves.
    ///
    /// # Errors
    /// `InvalidInput` when the process is not stacking.
    pub async fn calibration_cancel_stack(
        &self,
        id: Uuid,
    ) -> Result<CalibrationProcess, LibraryError> {
        let _claim = Claim::require(id)?;
        let mut process = self.catalog().calibration_process(id).await?;
        super::super::cancel(&mut process)?;
        self.catalog().save_calibration_process(&mut process).await?;
        Ok(process)
    }

    /// Retry the failed step and run on from it; the raws are never handed
    /// to the application again.
    ///
    /// # Errors
    /// `InvalidInput` when no step failed; a persistence failure.
    pub async fn calibration_retry(
        &self,
        id: Uuid,
        host: &ProcessHost,
    ) -> Result<CalibrationProcess, LibraryError> {
        let claim = Claim::require(id)?;
        let mut process = self.catalog().calibration_process(id).await?;
        if process.failure().is_some_and(|failure| failure.step == crate::ProcessStep::Stack) {
            // A Stack that left its attempt folder is retried only once the
            // folder is gone (review 12, blocker 5).
            if let Some(folder) = process.output_folder.as_ref() {
                let folder = folder.to_path_buf()?;
                match fs::symlink_metadata(&folder) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    _ => {
                        return Err(refuse_retry(&folder));
                    }
                }
            }
        }
        super::super::retry(&mut process)?;
        self.catalog().save_calibration_process(&mut process).await?;
        if process.steps.detect.state == StepState::Running {
            drop(claim);
            return self.detect_one(id, host, false).await;
        }
        let keep = self.keep_raw_frames().await?;
        super::super::advance(
            &mut process,
            &Effects { library: self, host },
            &Store(self),
            keep,
            &now(),
        )
        .await?;
        Ok(process)
    }

    /// One watch pass, and the relaunch resume when `relaunch`: in-flight
    /// steps are To do again and run on, and each running watch looks for its
    /// master. A watch with nothing written yet keeps waiting and raises no
    /// failure. Returns the processes that changed.
    ///
    /// # Errors
    /// A persistence failure; one process's file failure is recorded on it.
    pub async fn calibration_watch(
        &self,
        host: &ProcessHost,
        relaunch: bool,
    ) -> Result<Vec<Uuid>, LibraryError> {
        let keep = self.keep_raw_frames().await?;
        let mut changed = Vec::new();
        let (mut unrecovered, mut busy) = (0_usize, 0_usize);
        for mut process in self.catalog().calibration_processes().await? {
            let revision = process.revision;
            match self.watch_one(&mut process, host, relaunch, keep).await {
                Watched::Done => {}
                Watched::Unrecovered => unrecovered += 1,
                Watched::Busy => busy += 1,
            }
            if process.revision != revision {
                changed.push(process.id);
            }
        }
        if unrecovered + busy > 0 {
            return Err(LibraryError::PersistenceFailure(format!(
                "{unrecovered} calibration processes did not recover and {busy} were busy; the \
                 next relaunch pass examines them"
            )));
        }
        Ok(changed)
    }

    /// One process's pass.
    pub(super) async fn watch_one(
        &self,
        process: &mut CalibrationProcess,
        host: &ProcessHost,
        relaunch: bool,
        keep: bool,
    ) -> Watched {
        // This run's own operation owns the process: leave it to it. A
        // relaunch pass has not examined it, so it stays pending, untouched
        // and reported, for the next relaunch pass (review 9, blocker 6).
        let Some(_claim) = Claim::take(process.id) else { return Watched::busy(process, relaunch) };
        self.watch_claimed(process, host, keep).await
    }

    /// One claimed process's pass. Any failure, a store error included, is
    /// `Unrecovered` on every pass (review 10, blocker 4); the next pass
    /// repairs it from the saved state.
    pub(super) async fn watch_claimed(
        &self,
        process: &mut CalibrationProcess,
        host: &ProcessHost,
        keep: bool,
    ) -> Watched {
        match self.pass(process, host, keep).await {
            Ok(()) => Watched::Done,
            Err(error) => {
                tracing::warn!(%error, process = %process.id, "calibration watch pass failed");
                Watched::Unrecovered
            }
        }
    }

    pub(super) async fn pass(
        &self,
        process: &mut CalibrationProcess,
        host: &ProcessHost,
        keep: bool,
    ) -> Result<(), LibraryError> {
        // Re-read under the claim: the listing may predate a live write.
        self.reread(process).await?;
        if reconcile_raws(process) {
            self.catalog().save_calibration_process(process).await?;
        }
        let effects = Effects { library: self, host };
        // Every pass repairs the saved step pairs, whichever command left
        // them (Detect now, Retry or a watch): under the claim no operation
        // of this run owns a step, so one still Running was abandoned and a
        // step To do after a Done one runs on (review 11, blocker 1).
        self.recover_one(process, &effects, keep).await?;
        self.detect_running(process, &effects, keep).await
    }

    /// Run Detect when the watch has it Running.
    pub(super) async fn detect_running(
        &self,
        process: &mut CalibrationProcess,
        effects: &Effects<'_>,
        keep: bool,
    ) -> Result<(), LibraryError> {
        if process.steps.detect.state == StepState::Running {
            super::super::detect(process, effects, &Store(self), keep, false, &now()).await?;
        }
        Ok(())
    }

    pub(super) async fn reread(
        &self,
        process: &mut CalibrationProcess,
    ) -> Result<(), LibraryError> {
        *process = self.catalog().calibration_process(process.id).await?;
        Ok(())
    }

    /// No caller owns a step under the claim: in-flight steps are abandoned
    /// and run on, and so does a step left To do after the step before it
    /// read Done. Every watch pass runs this (review 11, blocker 1).
    pub(super) async fn recover_one(
        &self,
        process: &mut CalibrationProcess,
        effects: &Effects<'_>,
        keep: bool,
    ) -> Result<(), LibraryError> {
        if super::super::recover(process) {
            self.catalog().save_calibration_process(process).await?;
        }
        super::super::advance(process, effects, &Store(self), keep, &now()).await
    }

    /// The set's included raw frames as they are now, one available copy per
    /// logical member (the inventory leaves Unusable members out), for Stack
    /// to hand over and Raws to record against while they still hold these bytes.
    /// A copy whose bytes differ from its indexed digest, or no member left,
    /// refuses Stack. Also returns the set's effective catalog evidence that
    /// identifies its master (review 4, blocker 1): members that disagree, or
    /// a set without its camera and its kind's key value, refuse Stack.
    pub(super) async fn freeze_raws(
        &self,
        process: &CalibrationProcess,
    ) -> Result<(Vec<FrozenRaw>, BTreeMap<String, String>), LibraryError> {
        let input = self
            .raw_sets()
            .await?
            .into_iter()
            .find(|summary| summary.input.id() == process.session_id)
            .ok_or_else(|| LibraryError::NotFound("the raw set is not listed".into()))?
            .input;
        let detail = self.calibration_input(&input).await?;
        let mut frames = Vec::new();
        let mut evidence: Option<BTreeMap<String, String>> = None;
        for member in &detail.members {
            let copy = member
                .copies
                .iter()
                .find(|copy| copy.availability == Availability::Available)
                .ok_or_else(|| {
                    LibraryError::InvalidInput(
                        "a frame of the raw set has no available copy".into(),
                    )
                })?;
            let location = self.catalog().location(copy.location_id).await?;
            if location.lifecycle != LocationLifecycle::Active {
                return Err(LibraryError::InvalidInput(
                    "a frame of the raw set is not in an active location".into(),
                ));
            }
            let asset = self.catalog().asset(copy.asset_id).await?;
            let identity = identity(process.kind, &asset.effective);
            if evidence.as_ref().is_some_and(|set| *set != identity) {
                return Err(LibraryError::InvalidInput(
                    "the raw set's frames disagree on their camera, exposure, filter, size, \
                     gain or temperature"
                        .into(),
                ));
            }
            evidence = Some(identity);
            frames.push((copy.clone(), location.path.to_path_buf()?));
        }
        let evidence = evidence.unwrap_or_default();
        if let Some(field) = required_fields(process.kind)
            .iter()
            .find(|field| evidence.get(&key(**field)).is_none_or(|value| value == ABSENT))
        {
            return Err(LibraryError::InvalidInput(format!(
                "the raw set's catalog evidence has no {}; correct it before Stack",
                key(*field)
            )));
        }
        if frames.is_empty() {
            return Err(LibraryError::InvalidInput(
                "the raw set holds no usable raw frames".into(),
            ));
        }
        let kind = process.kind;
        blocking(move || {
            let mut frozen = Vec::new();
            for (copy, root) in frames {
                let relative = copy.relative_path.clone();
                let path = root.join(relative.to_path_buf()?);
                let header = read_header(&path).map_err(LibraryError::MetadataUnreadable)?;
                let raw = Rules.classify(&header, &relative);
                if !raw.is_some_and(|class| class.master.is_none() && class.kind == kind) {
                    return Err(LibraryError::InvalidInput(format!(
                        "{} is not a raw frame of the set's kind",
                        path.display()
                    )));
                }
                let fingerprint = InventoryProbe::default().fingerprint(&path)?;
                let sha256 = sha256_of(&path).ok_or_else(|| {
                    LibraryError::SourceUnavailable(format!("{} is unreadable", path.display()))
                })?;
                let fingerprint =
                    crate::ObservationFingerprint { content_sha256: None, ..fingerprint };
                if changed_since_indexed(&copy.fingerprint, &fingerprint, &sha256) {
                    return Err(LibraryError::IdentityConflict(format!(
                        "{} changed since it was indexed; rescan before Stack",
                        path.display()
                    )));
                }
                frozen.push(FrozenRaw {
                    asset_id: copy.asset_id,
                    root: NativePath::from_path(&root),
                    relative_path: relative,
                    fingerprint,
                    sha256,
                });
            }
            Ok((frozen, evidence))
        })
        .await
    }

    pub(super) async fn detect_one(
        &self,
        id: Uuid,
        host: &ProcessHost,
        explicit: bool,
    ) -> Result<CalibrationProcess, LibraryError> {
        let _claim = Claim::require(id)?;
        let keep = self.keep_raw_frames().await?;
        let mut process = self.catalog().calibration_process(id).await?;
        let effects = Effects { library: self, host };
        super::super::detect(&mut process, &effects, &Store(self), keep, explicit, &now()).await?;
        Ok(process)
    }

    pub(super) async fn keep_raw_frames(&self) -> Result<bool, LibraryError> {
        Ok(self.workflow_settings().await?.settings.calibration.keep_raw_frames)
    }
}
