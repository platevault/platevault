// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// Whether `folder` can hold the symlinks of a Symlinks View: on Windows,
    /// whether Developer Mode is on; elsewhere, whether its filesystem holds
    /// links (PREP-FR-15). Setup, Settings and the Apply sheet check it.
    ///
    /// # Errors
    /// `NotFound`, `AccessDenied` or `SourceUnavailable`, scoped to
    /// `folder`, when it can't hold a file at all.
    pub async fn check_symlinks(
        &self,
        folder: NativePath,
    ) -> Result<SymlinkCapability, LibraryError> {
        let path = folder.to_path_buf()?;
        blocking(move || {
            (Os::SYSTEM.symlinks)(&path).map_err(|error| LibraryError::from_io(&path, &error))
        })
        .await
    }

    /// The Apply sheet's backend part (VSEL-FR-14): the new View as a folder
    /// tree, every reason Apply can't run, the files `PlateVault` didn't
    /// place, the copies a tool changed, and what `View (previous)/` holds,
    /// with the footprint of the new View: which copies become clones.
    /// Reads originals' fingerprints, and only the primary header of a
    /// corrected FITS original, never their other bytes; writes nothing but
    /// the hidden symlink and clone probes it removes.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `InvalidInput` when it has no
    /// subject or no rig (J20 S9), before any file is probed; catalog errors.
    pub async fn apply_preview(&self, project_id: Uuid) -> Result<ApplyPreview, LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        require_subjects_and_rigs(inputs.subjects, inputs.rigs)?;
        blocking(move || Ok(preview(&inputs, Os::SYSTEM))).await
    }

    /// Apply the reviewed sheet in the caller's task, to its settlement:
    /// rebuild the View from the originals, swap it in and retire the old
    /// one (PREP-FR-06/09). [`Self::start_apply`] runs the same Apply in
    /// the background instead.
    ///
    /// # Errors
    /// `Conflict` when the Project or the Library moved since the sheet;
    /// `SymlinksUnavailable` when Windows Developer Mode is off and
    /// `LinksUnsupported` when the processing location holds no links, for
    /// a Symlinks View;
    /// `CorrectionUndeliverable` naming a held frame whose recorded
    /// correction no patched copy can carry; `InvalidInput` when the Project
    /// has no subject or no rig (J20 S9), and naming every other blocker;
    /// `IdentityConflict` when
    /// both the install and restoring the old View failed (the next start
    /// recovers); catalog errors. A build that fails or is canceled reports
    /// that outcome instead.
    pub async fn apply(
        &self,
        request: &ApplyRequest,
        control: &dyn ApplyControl,
    ) -> Result<ApplyReport, LibraryError> {
        self.apply_with(request, control, Os::SYSTEM).await
    }

    /// Start the reviewed Apply (PREP-FR-09): return as soon as its
    /// reservation committed, Running with its operation id, while it runs
    /// on in the background to its settlement, which [`Self::apply_status`]
    /// reads and [`Self::cancel_apply`] can ask for early.
    ///
    /// # Errors
    /// As [`Self::apply`], for whatever refuses it before it reserves the
    /// Project; once reserved it returns Running. A run that breaks off
    /// unsettled reads Stopped with its error, keeping the Project reserved
    /// for the next start to settle.
    pub async fn start_apply(
        self: &Arc<Self>,
        request: &ApplyRequest,
        control: Arc<dyn ApplyControl>,
    ) -> Result<ApplyStatus, LibraryError> {
        let mut started = self.reserve(request, control.as_ref(), Os::SYSTEM).await?;
        // Read from the reservation, never the catalog: once the run is
        // spawned, nothing may turn the start into an error.
        let status = ApplyStatus::Running {
            progress: ApplyProgress {
                operation_id: started.journal.operation_id,
                project_id: started.journal.project_id,
                phase: started.journal.phase,
                started_at: std::mem::take(&mut started.reserved_at),
                waiting: None,
                placed: 0,
                total: started.plan.entries.len() as u64,
            },
            cancel_requested: false,
        };
        let operation_id = started.journal.operation_id;
        let library = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(error) = library.run(started, control.as_ref(), Os::SYSTEM).await {
                tracing::error!(
                    %operation_id,
                    %error,
                    "Apply broke off unsettled; the next start settles it"
                );
            }
        });
        Ok(status)
    }

    /// The durable state of Apply `operation_id` (PREP-FR-09/18): Running
    /// while this process runs it, with where its journal stands and its
    /// wait for a tool; Stopped when it is unsettled with nothing running
    /// it, with the error its run broke off with in this process; Settled
    /// with the report it settled with.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply; catalog errors.
    pub async fn apply_status(&self, operation_id: Uuid) -> Result<ApplyStatus, LibraryError> {
        // Read before the journal: a claim is released only once its run
        // returned, so a claim seen here with an unsettled journal read
        // after it means the run is still going.
        let here = ran().get(&operation_id).map(|ran| match ran {
            Ran::Running(live) => Ok((live.cancel.load(Ordering::Acquire), Arc::clone(live))),
            Ran::BrokeOff(error) => Err(error.clone()),
        });
        Ok(match self.catalog().apply_record(operation_id).await? {
            ApplyRecord::Settled(report) => ApplyStatus::Settled { report },
            ApplyRecord::Unsettled(progress) => match here {
                Some(Ok((cancel_requested, live))) => {
                    ApplyStatus::Running { progress: live.counted(progress), cancel_requested }
                }
                Some(Err(error)) => ApplyStatus::Stopped { progress, error: Some(error) },
                None => ApplyStatus::Stopped { progress, error: None },
            },
        })
    }

    /// The state of the Project's latest Apply, settled or not, read without
    /// an operation id so Apply details survives Close and a reload
    /// (PREP-FR-10). `None` when the Project was never applied.
    ///
    /// # Errors
    /// Catalog errors.
    pub async fn latest_apply_status(
        &self,
        project_id: Uuid,
    ) -> Result<Option<ApplyStatus>, LibraryError> {
        match self.catalog().latest_apply_journal(project_id).await? {
            Some(journal) => self.apply_status(journal.operation_id).await.map(Some),
            None => Ok(None),
        }
    }

    /// Ask the Apply `operation_id` this process runs to stop where it is
    /// safe (PREP-FR-09/18): it keeps the old View, or finishes once the new
    /// View is being installed. Returns its status, never an outcome of its
    /// own: Running with Cancel requested until it stopped, then Settled
    /// with the report that says how it ended. An Apply that settled or
    /// that nothing runs is left as it is.
    ///
    /// # Errors
    /// `NotFound` for an unknown Apply; catalog errors.
    pub async fn cancel_apply(&self, operation_id: Uuid) -> Result<ApplyStatus, LibraryError> {
        if let Some(Ran::Running(live)) = ran().get(&operation_id) {
            live.cancel.store(true, Ordering::Release);
        }
        self.apply_status(operation_id).await
    }

    /// Finish or roll back every Apply an earlier run of `PlateVault` left
    /// unsettled, by its journal and the folder identities it recorded.
    ///
    /// # Errors
    /// Catalog errors; the first recovery that couldn't finish, among them
    /// `InvalidInput` for one only installing its build would settle while the
    /// Project has no subject or no rig (J20 S9).
    pub async fn recover_applies(&self) -> Result<Vec<ApplyReport>, LibraryError> {
        let mut reports = Vec::new();
        for journal in self.catalog().unsettled_applies().await? {
            reports.push(self.recover(journal, Os::SYSTEM).await?);
        }
        Ok(reports)
    }

    /// Review one file `View (previous)/` still holds (D-W110): keep it
    /// where it is (never asked again), move it into `View/` at the same
    /// place, or move it to the OS Trash. A file that changed since it was
    /// recorded is refused.
    ///
    /// # Errors
    /// `NotFound` for an unknown leftover; `InvalidInput` for a review it
    /// can't take, a destination `View/` already holds, or a file that
    /// changed; `IdentityConflict` when the OS Trash can't take it.
    pub async fn review_view_leftover(
        &self,
        project_id: Uuid,
        path: NativePath,
        review: PreviousItemReview,
        os_trash: &dyn OsTrash,
    ) -> Result<(), LibraryError> {
        let inputs = self.catalog().apply_inputs(project_id).await?;
        let mut item = inputs
            .leftovers
            .iter()
            .find(|item| item.path == path)
            .cloned()
            .ok_or_else(|| LibraryError::NotFound(format!("leftover {}", path.display())))?;
        if !item.review.can_become(review) {
            return Err(LibraryError::InvalidInput(format!(
                "{} was already reviewed ({:?})",
                path.display(),
                item.review
            )));
        }
        let project = project_folder(&inputs)?;
        let (at, moved) = (project.clone(), item.clone());
        let ended = review == PreviousItemReview::Moved
            && blocking(move || Ok(leftover_moved(&at, &moved))).await?;
        if !ended {
            // A move an interruption ended may have left the file moved
            // aside: each review acts on it back at its name, never on a
            // hidden file, and the leftover's record takes the file put
            // back, which may be a copy with an identity of its own.
            let (at, moved) = (project.clone(), item.clone());
            if let Some(evidence) = blocking(move || put_back_leftover(&at, &moved)).await? {
                self.catalog().record_previous_item_evidence(project_id, &path, &evidence).await?;
                item.evidence = evidence;
            }
            match review {
                PreviousItemReview::Pending | PreviousItemReview::Kept => {}
                PreviousItemReview::Moved => {
                    let (project, item) = (project.clone(), item.clone());
                    blocking(move || move_leftover(&project, &item)).await?;
                }
                PreviousItemReview::Trashed => {
                    match trash::retire(os_trash, &item.evidence, &[], || Ok(())) {
                        Retirement::Moved => {}
                        Retirement::Unsupported(reason)
                        | Retirement::Blocked(reason)
                        | Retirement::Uncertain(reason) => {
                            return Err(LibraryError::IdentityConflict(reason.detail));
                        }
                    }
                }
            }
        }
        self.catalog().review_previous_item(project_id, &path, review).await?;
        if matches!(review, PreviousItemReview::Moved | PreviousItemReview::Trashed) {
            let previous = project.join(VIEW_PREVIOUS_FOLDER);
            let gone = blocking(move || {
                if files::holds_nothing(&previous) {
                    files::remove_empty_folders(&previous);
                }
                Ok(fs::symlink_metadata(&previous).is_err())
            })
            .await?;
            if gone {
                self.catalog().retire_previous_view(project_id).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn apply_with(
        &self,
        request: &ApplyRequest,
        control: &dyn ApplyControl,
        os: Os,
    ) -> Result<ApplyReport, LibraryError> {
        let started = self.reserve(request, control, os).await?;
        self.run(started, control, os).await
    }

    /// Check the reviewed sheet and reserve the Project for its Apply,
    /// claimed by this process from the moment the reservation commits.
    pub(super) async fn reserve(
        &self,
        request: &ApplyRequest,
        control: &dyn ApplyControl,
        os: Os,
    ) -> Result<Started, LibraryError> {
        // An Open that verified the View starts its process first.
        let _open = crate::handoff::view_swap_guard(request.project_id).await;
        let inputs = self.catalog().apply_inputs(request.project_id).await?;
        // Before the revision check: a sheet whose criteria were cleared
        // since is refused for what it lacks, not as stale.
        require_subjects_and_rigs(inputs.subjects, inputs.rigs)?;
        if inputs.desired_revision != request.desired_revision
            || inputs.basis_digest != request.basis_digest
        {
            return Err(LibraryError::Conflict {
                id: request.project_id,
                current: inputs.desired_revision,
                successors: Vec::new(),
            });
        }
        let inputs = Arc::new(inputs);
        let shared = Arc::clone(&inputs);
        let checked = blocking(move || Ok(check(&shared, os))).await?;
        if !checked.blockers.is_empty() {
            return Err(refusal(&checked.blockers));
        }
        let (Some(project), Some(plan)) = (checked.project, checked.plan) else {
            return Err(LibraryError::InvalidInput("nothing to apply".into()));
        };
        let previous_gone = checked.previous_gone;
        let kept_missing = checked.kept_missing;
        let root = checked.root.unwrap_or(ProjectRoot::Unrelated);
        let root_identity = checked.root_identity;
        let folder = project.clone();
        let expected =
            blocking(move || prepare_tree(&folder, previous_gone, root, root_identity.as_ref()))
                .await?;
        let reserved = self
            .catalog()
            .reserve_apply(&ApplyReservation {
                project_id: request.project_id,
                desired_revision: request.desired_revision,
                basis_digest: &request.basis_digest,
                names: &plan.names,
                expected: &expected,
                previous_gone,
            })
            .await?;
        let claim = Claim::take(reserved.operation_id);
        control.reserved(reserved.operation_id);
        let journal = ApplyJournal {
            operation_id: reserved.operation_id,
            project_id: request.project_id,
            generation: reserved.generation,
            phase: ApplyPhase::Reserved,
            settled_from: None,
            outcome: None,
            expected,
            stop: None,
        };
        let ticked: BTreeSet<PathBuf> =
            request.ticked.iter().filter_map(|path| path.relative_path().ok()).collect();
        Ok(Started {
            claim,
            reserved_at: reserved.reserved_at,
            journal,
            project,
            inputs,
            plan,
            ticked,
            kept_missing,
        })
    }

    /// Build, verify, swap and settle a reserved Apply; its claim ends as
    /// this returns, with the error it broke off with, if any.
    pub(super) async fn run(
        &self,
        started: Started,
        control: &dyn ApplyControl,
        os: Os,
    ) -> Result<ApplyReport, LibraryError> {
        let Started { claim, journal, project, inputs, plan, ticked, kept_missing, .. } = started;
        let control = Claimed { control, cancel: &claim.live.cancel };
        let project_id = journal.project_id;
        let mut run = Run {
            library: self,
            control: &control,
            os,
            journal,
            project,
            inputs,
            snapshots: Arc::new(BTreeMap::new()),
            patches: Arc::new(BTreeMap::new()),
            built: Vec::new(),
            failures: Vec::new(),
            building_made: false,
            kept_missing,
            live: Some(Arc::clone(&claim.live)),
        };
        let run_started = std::time::Instant::now();
        tracing::info!(
            operation_id = %run.journal.operation_id,
            %project_id,
            phase = "start",
            "Apply started"
        );
        let ended = async {
            // What the reservation left, which the swap reads again (plan §3).
            let after = self.catalog().apply_inputs(project_id).await?;
            let Some(reserved) = Reserved::of(&run.inputs, &after) else {
                return run.end(ApplyStop::CatalogMoved).await;
            };
            run.build(plan, &ticked, &reserved).await
        }
        .await;
        if let Err(error) = &ended {
            claim.broke_off(error.response(Some(project_id), None));
        }
        let outcome = match &ended {
            Ok(report) => format!("{:?}", report.outcome),
            Err(_) => "BrokeOff".to_owned(),
        };
        tracing::info!(
            operation_id = %run.journal.operation_id,
            %project_id,
            %outcome,
            elapsed_ms = u64::try_from(run_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "Apply ended"
        );
        ended
    }

    /// Recover one unsettled Apply after a restart.
    pub(super) async fn recover(
        &self,
        journal: ApplyJournal,
        os: Os,
    ) -> Result<ApplyReport, LibraryError> {
        let inputs = Arc::new(self.catalog().apply_inputs(journal.project_id).await?);
        // J20 S9: a Project with no subject or no rig may not have a View
        // installed now; restoring the old one and settling stay possible.
        let refused = require_subjects_and_rigs(inputs.subjects, inputs.rigs).err();
        let may_install = refused.is_none();
        let root = journal.expected.root.to_path_buf()?;
        let expected = journal.expected.clone();
        let phase = journal.phase;
        let installed =
            blocking(move || Ok(recover_folders(&root, &expected, phase, os.rename, may_install)))
                .await?;
        let project = journal.expected.root.to_path_buf()?;
        let mut run = Run {
            library: self,
            control: &Unattended,
            os,
            journal,
            project,
            inputs,
            snapshots: Arc::new(BTreeMap::new()),
            patches: Arc::new(BTreeMap::new()),
            built: Vec::new(),
            failures: Vec::new(),
            building_made: false,
            kept_missing: Vec::new(),
            live: None,
        };
        match installed {
            Recovered::Installed => {
                run.settle_kept_claims().await?;
                if before(run.journal.phase, ApplyPhase::NewInstalled) {
                    run.advance(ApplyPhase::NewInstalled, None).await?;
                }
                run.finish_installed().await
            }
            Recovered::NotInstalled => {
                run.settle_kept_claims().await?;
                run.end(ApplyStop::Interrupted).await
            }
            Recovered::Stuck(detail) => Err(LibraryError::IdentityConflict(detail)),
            Recovered::Refused => Err(refused
                .unwrap_or_else(|| LibraryError::InvalidInput("the Project can't Apply".into()))),
        }
    }
}
