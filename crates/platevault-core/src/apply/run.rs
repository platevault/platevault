// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// One Apply from its reservation to its settlement.
pub(super) struct Run<'a> {
    pub(super) library: &'a Library,
    pub(super) control: &'a dyn ApplyControl,
    pub(super) os: Os,
    pub(super) journal: ApplyJournal,
    pub(super) project: PathBuf,
    pub(super) inputs: Arc<ApplyInputs>,
    /// Each original's snapshot, by asset or master id.
    pub(super) snapshots: Arc<BTreeMap<Uuid, EntryEvidence>>,
    /// Each patched copy the build plans, by entry path.
    pub(super) patches: Arc<BTreeMap<PathBuf, PlannedPatch>>,
    pub(super) built: Vec<ManifestEntry>,
    pub(super) failures: Vec<ApplyFailure>,
    pub(super) building_made: bool,
    /// The kept files of `View (previous)/` found gone from disk (D-W137).
    pub(super) kept_missing: Vec<NativePath>,
    /// The counts a status read sees; `None` when recovering.
    pub(super) live: Option<Arc<Live>>,
}

impl Run<'_> {
    pub(super) fn building(&self) -> PathBuf {
        self.project.join(VIEW_BUILDING_FOLDER)
    }

    pub(super) async fn advance(
        &mut self,
        phase: ApplyPhase,
        expected: Option<ExpectedTree>,
    ) -> Result<(), LibraryError> {
        self.library
            .catalog()
            .advance_apply(self.journal.operation_id, phase, expected.as_ref())
            .await?;
        self.journal.phase = phase;
        if let Some(expected) = expected {
            self.journal.expected = expected;
        }
        Ok(())
    }

    pub(super) fn report(
        &self,
        outcome: Option<ApplyOutcome>,
        foreign: Vec<ForeignItem>,
        leftovers: Vec<PreviousItem>,
        delivered: Delivered,
    ) -> ApplyReport {
        ApplyReport {
            project_id: self.journal.project_id,
            operation_id: self.journal.operation_id,
            generation: self.journal.generation,
            outcome,
            failures: self.failures.clone(),
            foreign,
            leftovers,
            kept_missing: self.kept_missing.clone(),
            corrected_values: delivered.corrected_values,
            corrected: delivered.corrected,
            patched_copies: delivered.patched_copies,
            footprint: delivered.footprint,
            stop: self.journal.stop,
        }
    }

    /// `PlateVault` is closing: stop here, the journal unsettled.
    pub(super) fn interrupted(&self) -> Option<ApplyReport> {
        self.control
            .interrupted(self.journal.phase)
            .then(|| self.report(None, Vec::new(), Vec::new(), Delivered::default()))
    }

    /// End before the new View is installed, Failed or Canceled as `stop`
    /// says: the old View stays. The report carries only the code; what
    /// led to it was logged where it happened.
    pub(super) async fn end(&mut self, stop: ApplyStop) -> Result<ApplyReport, LibraryError> {
        let outcome = stop.outcome();
        tracing::info!(
            operation_id = %self.journal.operation_id,
            project_id = %self.journal.project_id,
            ?stop,
            "Apply ended {outcome:?}; the current View is unchanged"
        );
        if outcome == ApplyOutcome::Canceled && self.building_made {
            let building = self.building();
            let ours = self.ours();
            blocking(move || Ok(files::clear_building(&building, &ours))).await?;
        }
        self.journal.stop = Some(stop);
        let report = self.report(Some(outcome), Vec::new(), Vec::new(), Delivered::default());
        self.library.catalog().discard_apply(&self.journal, &self.built, &report).await?;
        Ok(report)
    }

    pub(super) async fn cancel(&mut self) -> Result<ApplyReport, LibraryError> {
        self.end(ApplyStop::Canceled).await
    }

    /// What a `View (building)/` may hold of this Apply's own: copies of the
    /// snapshotted originals and the patched copies it plans.
    pub(super) fn ours(&self) -> Ours {
        Ours {
            digests: self
                .snapshots
                .values()
                .filter_map(|snapshot| snapshot.sha256.clone())
                .collect(),
            patches: Arc::clone(&self.patches),
        }
    }

    /// Record each failure for the report; how many there were.
    pub(super) fn record(&mut self, failures: Vec<(PathBuf, ItemReason)>) -> u64 {
        self.record_native(
            failures
                .into_iter()
                .map(|(path, reason)| (NativePath::from_path(&path), reason))
                .collect(),
        )
    }

    /// [`Self::record`] for failures that already carry their native path,
    /// kept exactly as they were found.
    pub(super) fn record_native(&mut self, failures: Vec<(NativePath, ItemReason)>) -> u64 {
        let count = u64::try_from(failures.len()).unwrap_or(u64::MAX);
        self.failures.extend(
            failures.into_iter().map(|(path, reason)| ApplyFailure {
                reason: files::reported(&path, &reason),
                path,
            }),
        );
        count
    }

    /// A fresh `View (building)/`, after clearing one an earlier failed
    /// Apply of this Project left; the files that clearing couldn't prove
    /// its own instead.
    pub(super) async fn make_building(
        &self,
    ) -> Result<Result<FileIdentity, Vec<PathBuf>>, LibraryError> {
        let building = self.building();
        let ours = self.ours();
        blocking(move || {
            if fs::symlink_metadata(&building).is_ok() {
                let kept = files::clear_building(&building, &ours);
                if !kept.is_empty() {
                    return Ok(Err(kept));
                }
            }
            fs::create_dir(&building).map_err(|error| LibraryError::from_io(&building, &error))?;
            Ok(Ok(observe_folder_identity(&building)?))
        })
        .await
    }

    /// Every original the plan places, snapshotted once: its identity and
    /// SHA-256 against the basis it was chosen or pinned with (D19).
    pub(super) async fn snapshot_sources(
        &self,
        plan: &Plan,
    ) -> Result<(BTreeMap<Uuid, EntryEvidence>, Vec<(PathBuf, ItemReason)>), LibraryError> {
        type Job = (Uuid, PathBuf, PathBuf, crate::ObservationFingerprint, Option<String>, bool);
        let mut wanted: BTreeMap<Uuid, (PathBuf, PathBuf, &PlanEntry)> = BTreeMap::new();
        for entry in &plan.entries {
            if let Some((root, path)) =
                self.inputs.sources.get(&entry.source_id).and_then(|source| {
                    let root =
                        self.inputs.locations.get(&source.location_id)?.path.to_path_buf().ok()?;
                    Some((root, source.path.to_path_buf().ok()?))
                })
            {
                wanted.entry(entry.source_id).or_insert((root, path, entry));
            }
        }
        let jobs: Vec<Job> = wanted
            .into_iter()
            .map(|(id, (root, path, entry))| {
                let pin = !matches!(entry.source, EntrySource::Light { .. });
                (id, root, path, entry.basis.clone(), entry.sha256.clone(), pin)
            })
            .collect();
        // Counted like the build's placed/total, so a status read shows
        // `checked N of M sources` while the originals are snapshotted.
        let live = self.live.clone();
        if let Some(live) = &live {
            live.placed.store(0, Ordering::Release);
            live.total.store(jobs.len() as u64, Ordering::Release);
        }
        blocking(move || {
            let mut snapshots = BTreeMap::new();
            let mut failures = Vec::new();
            // One probe per volume for the whole run (the subprocess on
            // macOS); each file keeps its own native volume-id guard.
            let volumes = crate::inventory::VolumeCache::default();
            let mut warmed: Vec<&Path> = Vec::new();
            for (_, root, ..) in &jobs {
                if !warmed.contains(&root.as_path()) {
                    warmed.push(root);
                    crate::inventory::warm_root(root, &volumes);
                }
            }
            for (id, root, path, basis, sha256, pin) in jobs.iter().cloned() {
                match files::snapshot(&root, &path, &basis, sha256.as_deref(), pin, &volumes) {
                    Ok(snapshot) => {
                        snapshots.insert(id, snapshot);
                    }
                    Err(reason) => failures.push((path, reason)),
                }
                if let Some(live) = &live {
                    live.placed.fetch_add(1, Ordering::Release);
                }
            }
            Ok((snapshots, failures))
        })
        .await
    }

    /// Every patched copy the plan places, with its snapshotted original,
    /// by entry path (PREP-FR-03).
    pub(super) fn planned_patches(&self, plan: &Plan) -> BTreeMap<PathBuf, PlannedPatch> {
        plan.entries
            .iter()
            .filter_map(|entry| {
                let patch = entry.patch.as_ref()?;
                let snapshot = self.snapshots.get(&entry.source_id)?;
                let patch = PlannedPatch {
                    original: snapshot.path.to_path_buf().ok()?,
                    source_sha256: snapshot.sha256.clone()?,
                    patch: patch.clone(),
                };
                Some((entry.path.clone(), patch))
            })
            .collect()
    }

    /// Place every entry, naming each one that can't be placed rather than
    /// stopping at the first; the report when Apply ended there.
    pub(super) async fn place_entries(
        &mut self,
        entries: Vec<PlanEntry>,
    ) -> Result<Option<ApplyReport>, LibraryError> {
        let mut unplaced = false;
        for entry in entries {
            if self.control.canceled() {
                return self.cancel().await.map(Some);
            }
            let Some(snapshot) = self.snapshots.get(&entry.source_id).cloned() else { continue };
            let placing = files::Placing {
                entry: entry.clone(),
                snapshot: snapshot.clone(),
                building: self.building(),
                operation: self.journal.operation_id,
            };
            match blocking(move || Ok(files::place(&placing))).await? {
                Ok(made) => {
                    self.built.push(ManifestEntry {
                        seq: entry.seq,
                        path: NativePath::from_path(&entry.path),
                        group_id: entry.group_id,
                        night: entry.night,
                        source: entry.source,
                        placement: made.placement,
                        source_sha256: snapshot.sha256.clone().unwrap_or_default(),
                        source_fingerprint: snapshot.fingerprint.clone(),
                        written: Some(made.identity),
                        header_patch: entry.patch.map_or_default(|patch| patch.changes),
                        patched_sha256: made.patched_sha256,
                    });
                    if let Some(live) = &self.live {
                        live.placed.fetch_add(1, Ordering::Release);
                    }
                }
                Err(reason) => {
                    // Every blocked input is named, not the first alone.
                    self.record(vec![(entry.path, reason)]);
                    unplaced = true;
                }
            }
        }
        if unplaced {
            return self.end(ApplyStop::EntryNotPlaced).await.map(Some);
        }
        Ok(None)
    }

    /// Snapshot, build, verify, swap against `reserved` and settle.
    pub(super) async fn build(
        &mut self,
        plan: Plan,
        ticked: &BTreeSet<PathBuf>,
        reserved: &Reserved,
    ) -> Result<ApplyReport, LibraryError> {
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }
        let snapshot_started = std::time::Instant::now();
        let (snapshots, unverified) = self.snapshot_sources(&plan).await?;
        self.phase_done("snapshot", snapshots.len(), snapshot_started, unverified.len());
        self.snapshots = Arc::new(snapshots);
        self.patches = Arc::new(self.planned_patches(&plan));
        // Every unverified original is named, and `View (building)/` is made
        // below even then, so Retry has it to clear and rebuild (PREP-AC-05).
        let unverified = (!unverified.is_empty()).then(|| self.record(unverified));
        if unverified.is_none() {
            self.advance(ApplyPhase::SourcesVerified, None).await?;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }

        let identity = match self.make_building().await? {
            Ok(identity) => identity,
            Err(kept) => {
                let failures = kept
                    .into_iter()
                    .map(|path| {
                        let detail = format!("{} is not a file PlateVault placed", path.display());
                        (path, ItemReason::new(ReasonCode::DestinationOccupied, detail))
                    })
                    .collect();
                let count = self.record(failures);
                return self.end(ApplyStop::BuildingNotCleared { count }).await;
            }
        };
        self.building_made = true;
        let mut expected = self.journal.expected.clone();
        expected.building = Some(identity);
        self.advance(ApplyPhase::Building, Some(expected)).await?;
        if let Some(count) = unverified {
            return self.end(ApplyStop::OriginalsUnverified { count }).await;
        }
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }

        if let Some(live) = &self.live {
            live.placed.store(0, Ordering::Release);
            live.total.store(plan.entries.len() as u64, Ordering::Release);
        }
        let build_started = std::time::Instant::now();
        let wanted = plan.entries.len();
        if let Some(report) = self.place_entries(plan.entries).await? {
            return Ok(report);
        }
        self.phase_done("build", self.built.len(), build_started, wanted - self.built.len());

        // BuildVerified: the originals still hold their snapshots and every
        // entry is still the one written, immediately before the swap.
        let (building, built, snapshots) =
            (self.building(), self.built.clone(), Arc::clone(&self.snapshots));
        let failures =
            blocking(move || Ok(files::verify_built(&building, &built, &snapshots))).await?;
        if !failures.is_empty() {
            let count = self.record_native(failures);
            return self.end(ApplyStop::BuildUnverified { count }).await;
        }
        let foreign = match self.foreign_inventory(ticked).await? {
            Ok(foreign) => foreign,
            Err(unreadable) => {
                let count = self.record(unreadable);
                return self.end(ApplyStop::ViewUnreadable { count }).await;
            }
        };
        self.library.catalog().record_apply_build(&self.journal, &self.built, &foreign).await?;
        self.journal.phase = ApplyPhase::BuildVerified;
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }
        let finalize_started = std::time::Instant::now();
        let report = self.swap(reserved).await;
        self.phase_done("finalize", self.built.len(), finalize_started, 0);
        report
    }

    /// One INFO line as an Apply phase ends: the operation, the phase, how
    /// many items it handled and how many it could not, and how long it took.
    /// With the start and outcome lines of `Library::run` they are the
    /// Apply's one span in the log.
    fn phase_done(&self, phase: &str, done: usize, started: std::time::Instant, failed: usize) {
        tracing::info!(
            operation_id = %self.journal.operation_id,
            project_id = %self.journal.project_id,
            phase,
            done,
            failed,
            elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "Apply phase {phase} ended"
        );
    }

    /// The current View's files `PlateVault` didn't place, with the user's
    /// ticks; or the entries that can't be read, never a partial inventory.
    pub(super) async fn foreign_inventory(
        &self,
        ticked: &BTreeSet<PathBuf>,
    ) -> Result<Result<Vec<ForeignItem>, files::Unreadable>, LibraryError> {
        let Some(installed) = &self.inputs.installed else { return Ok(Ok(Vec::new())) };
        let placed = placed(installed);
        let view = self.project.join(VIEW_FOLDER);
        let found = match blocking(move || Ok(files::foreign_files(&view, &placed))).await? {
            Ok(found) => found,
            Err(unreadable) => return Ok(Err(unreadable)),
        };
        Ok(Ok((0_u32..)
            .zip(found)
            .map(|(seq, (path, evidence))| ForeignItem {
                seq,
                ticked: ticked.contains(&path),
                path: NativePath::from_path(&path),
                evidence,
                state: ForeignItemState::Pending,
                reason: None,
            })
            .collect()))
    }

    /// Move the old View aside, waiting for a tool that holds a file in it,
    /// and install the new one; restore the old one if that fails. First the
    /// catalog is read again: an edit or a global change committed during
    /// the build fails Apply here, the old View kept (plan §3). Then the
    /// kept files leave `View (previous)/`, which retires the previous View,
    /// whether or not a current View is there to take its place: one the
    /// user deleted still installs over no previous manifest. The wait for
    /// a tool has no limit, so after one the catalog is read once more, and
    /// an edit committed meanwhile puts the old View back and fails Apply.
    pub(super) async fn swap(&mut self, reserved: &Reserved) -> Result<ApplyReport, LibraryError> {
        if !self.still_reserved(reserved).await? {
            return self.end(ApplyStop::CatalogMoved).await;
        }
        let view = self.project.join(VIEW_FOLDER);
        let previous = self.project.join(VIEW_PREVIOUS_FOLDER);
        let building = self.building();
        let expected = self.journal.expected.clone();
        let old = expected.view.is_some();
        if self.control.canceled() {
            return self.cancel().await;
        }
        if let Some(stop) = self.make_way(old).await? {
            return self.end(stop).await;
        }
        if old {
            let (root, view_path, previous_path) =
                (self.project.clone(), view.clone(), previous.clone());
            let expected = expected.clone();
            let ready =
                blocking(move || Ok(swap_ready(&root, &view_path, &previous_path, &expected)))
                    .await?;
            if let Err(stop) = ready {
                return self.end(stop).await;
            }
            if let Some(report) = self.set_old_view_aside(reserved, &view, &previous).await? {
                return Ok(report);
            }
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let rename = self.os.rename;
        let (from, to) = (building.clone(), view.clone());
        let installed = blocking(move || Ok(rename(&from, &to))).await?;
        if let Err(error) = installed {
            let detail = not_installed(&view, &error);
            if old {
                if let Err(restore) = self.restore_old_view().await? {
                    return Err(LibraryError::IdentityConflict(format!(
                        "{detail}; restoring the old View failed too ({restore}); PlateVault \
                         restores it at the next start"
                    )));
                }
            }
            return self.end(ApplyStop::NotInstalled).await;
        }
        self.advance(ApplyPhase::NewInstalled, None).await?;
        if let Some(report) = self.interrupted() {
            return Ok(report);
        }
        self.finish_installed().await
    }

    /// Move the old View aside (PREP-FR-18), recording the phase it reached;
    /// the report when Apply ended there instead: canceled while it waited,
    /// refused by the OS, or the catalog moved while it waited.
    pub(super) async fn set_old_view_aside(
        &mut self,
        reserved: &Reserved,
        view: &Path,
        previous: &Path,
    ) -> Result<Option<ApplyReport>, LibraryError> {
        let (aside, waited) = self.move_old_view_aside(view, previous).await?;
        let stopped = match aside {
            Aside::Moved if waited => self.after_wait(reserved).await,
            Aside::Moved => self.advance(ApplyPhase::OldMoved, None).await.map(|()| None),
            Aside::Canceled => self.cancel().await.map(Some),
            Aside::Failed => self.end(ApplyStop::AsideFailed).await.map(Some),
        };
        // The write above ended the recorded wait, whichever way it went.
        if waited {
            self.control.waiting(None);
        }
        stopped
    }

    /// One attempt to move the old View aside; while a tool holds a file in
    /// it, the journal records the wait, the control hears of it, and Apply
    /// retries until the file is released or Cancel. Whether it waited.
    pub(super) async fn move_old_view_aside(
        &self,
        view: &Path,
        previous: &Path,
    ) -> Result<(Aside, bool), LibraryError> {
        if let Attempt::Ended(aside) = files::move_aside(self.os.rename, view, previous).await {
            return Ok((aside, false));
        }
        let held = NativePath::from_path(view);
        let folder = view.to_path_buf();
        let holder = blocking(move || Ok(files::holder_of(&folder))).await?;
        self.library
            .catalog()
            .record_apply_wait(self.journal.operation_id, &held, holder.as_deref())
            .await?;
        self.control.waiting(Some(view));
        let aside =
            files::wait_aside(self.os.rename, self.os.poll, view, previous, self.control).await;
        Ok((aside, true))
    }

    /// After waiting for a tool, with the old View aside: record the wait's
    /// end and the phase in one write, then, when the catalog moved
    /// meanwhile, put the old View back and end Failed.
    pub(super) async fn after_wait(
        &mut self,
        reserved: &Reserved,
    ) -> Result<Option<ApplyReport>, LibraryError> {
        self.advance(ApplyPhase::WaitingForRelease, None).await?;
        // The wait has no limit: a source rewritten meanwhile, or a copy
        // changed, is caught before the new View installs (PREP-AC-14).
        let (building, built, snapshots) =
            (self.building(), self.built.clone(), Arc::clone(&self.snapshots));
        let drift =
            blocking(move || Ok(files::verify_built(&building, &built, &snapshots))).await?;
        let moved = !self.still_reserved(reserved).await?;
        if drift.is_empty() && !moved {
            self.advance(ApplyPhase::OldMoved, None).await?;
            return Ok(None);
        }
        if let Err(restore) = self.restore_old_view().await? {
            return Err(LibraryError::IdentityConflict(format!(
                "Apply could not go on after it waited for a tool; restoring the old View \
                 failed ({restore}); PlateVault restores it at the next start"
            )));
        }
        if moved {
            return self.end(ApplyStop::CatalogMoved).await.map(Some);
        }
        let count = self.record_native(drift);
        self.end(ApplyStop::BuildUnverified { count }).await.map(Some)
    }

    /// Whether the catalog, read now, still holds what this Apply reserved.
    pub(super) async fn still_reserved(&self, reserved: &Reserved) -> Result<bool, LibraryError> {
        let now = self.library.catalog().apply_inputs(self.journal.project_id).await?;
        Ok(reserved.holds(&now, self.journal.operation_id))
    }

    /// Move the old View back from `View (previous)/`; the rename's error
    /// when it can't.
    pub(super) async fn restore_old_view(
        &self,
    ) -> Result<Result<(), std::io::Error>, LibraryError> {
        let rename = self.os.rename;
        let (from, to) = (self.project.join(VIEW_PREVIOUS_FOLDER), self.project.join(VIEW_FOLDER));
        blocking(move || Ok(rename(&from, &to))).await
    }

    /// Clear `View (previous)/` for the swap: the kept files leave it
    /// ([`Run::move_kept`]), which retires its manifest. With no current
    /// View to move aside (`old` false), it must then be gone, since the
    /// commit makes the installed manifest previous: why not, if so.
    pub(super) async fn make_way(&mut self, old: bool) -> Result<Option<ApplyStop>, LibraryError> {
        if let Some(stop) = self.move_kept().await? {
            return Ok(Some(stop));
        }
        if old {
            // `swap_ready` checks the name is free right before the swap.
            return Ok(None);
        }
        let previous = self.project.join(VIEW_PREVIOUS_FOLDER);
        let there = blocking(move || Ok(fs::symlink_metadata(&previous).is_ok())).await?;
        Ok(there.then_some(ApplyStop::PreviousAppeared))
    }

    /// Move what the user kept in `View (previous)/` to `View (kept)/`, so
    /// the old View can take its place (D-W110), one file at a time: each
    /// move is claimed in the journal before it starts and recorded as it
    /// ends, its kept leftover then Moved, so an interruption leaves no move
    /// unaccounted for ([`Run::settle_kept_claims`]). A kept file a Move
    /// review's interruption left moved aside is put back first
    /// ([`Run::put_back_kept`]). One gone from disk is named in the report
    /// (D-W137). Once the folder is gone its manifest retires. A file that
    /// can't move fails Apply with the old View in place: why, if so.
    pub(super) async fn move_kept(&mut self) -> Result<Option<ApplyStop>, LibraryError> {
        if let Some(stop) = self.put_back_kept().await? {
            return Ok(Some(stop));
        }
        let project = self.project.clone();
        let kept = match blocking(move || Ok(files::kept_files(&project))).await? {
            Ok(kept) => kept,
            Err(unreadable) => {
                let count = self.record(unreadable);
                return Ok(Some(ApplyStop::PreviousUnreadable { count }));
            }
        };
        let catalog = self.library.catalog();
        let (project_id, operation_id) = (self.journal.project_id, self.journal.operation_id);
        let mut failed = Vec::new();
        for relative in kept {
            let path = NativePath::from_path(&Path::new(VIEW_PREVIOUS_FOLDER).join(&relative));
            let left = match self.move_one_kept(&relative, &path).await? {
                files::Kept::Moved => true,
                files::Kept::Unproven(to, reason) => {
                    failed.push((to, reason));
                    true
                }
                files::Kept::Missing => {
                    if !self.kept_missing.contains(&path) {
                        self.kept_missing.push(path.clone());
                    }
                    true
                }
                files::Kept::Failed(reason) => {
                    failed.push((self.project.join(VIEW_PREVIOUS_FOLDER).join(&relative), reason));
                    false
                }
            };
            catalog.record_kept_move(project_id, operation_id, &path, left).await?;
        }
        // The kept files the sheet found gone are named once (D-W137).
        for path in &self.kept_missing {
            catalog.record_kept_move(project_id, operation_id, path, true).await?;
        }
        let project = self.project.clone();
        let gone = blocking(move || Ok(files::clear_previous(&project))).await?;
        if !failed.is_empty() {
            let count = self.record(failed);
            return Ok(Some(ApplyStop::KeptNotMoved { count }));
        }
        if gone {
            catalog.retire_previous_view(project_id).await?;
        }
        Ok(None)
    }

    /// Put back each kept file the sheet found gone from its name that an
    /// interrupted Move review left moved aside beside it, where the volume
    /// has no no-replace rename ([`files::restore_leftover`]), so it is kept
    /// under its own name and never moves into `View (kept)/` hidden. One
    /// whose name another entry took meanwhile is kept under the visible
    /// name beside it, and named in the report. Either is no longer gone.
    /// One that can't be put back fails Apply before anything moves.
    pub(super) async fn put_back_kept(&mut self) -> Result<Option<ApplyStop>, LibraryError> {
        let gone: Vec<PreviousItem> = self
            .inputs
            .leftovers
            .iter()
            .filter(|item| self.kept_missing.contains(&item.path))
            .cloned()
            .collect();
        let project = self.project.clone();
        let restored = blocking(move || {
            Ok(gone
                .into_iter()
                .filter_map(|item| {
                    let relative = files::in_previous(&item.path)?;
                    Some((item.path, files::restore_leftover(&project, &relative, &item.evidence)))
                })
                .collect::<Vec<_>>())
        })
        .await?;
        let mut failed = Vec::new();
        for (path, outcome) in restored {
            let at = self.project.join(path.relative_path().unwrap_or_default());
            match outcome {
                Ok(files::Restored::Untouched) => continue,
                Ok(files::Restored::Back(evidence)) => {
                    let project_id = self.journal.project_id;
                    let catalog = self.library.catalog();
                    catalog.record_previous_item_evidence(project_id, &path, &evidence).await?;
                }
                Ok(files::Restored::Renamed(visible)) => {
                    let detail = format!(
                        "{} was taken; the file is kept as {}",
                        at.display(),
                        visible.display()
                    );
                    let renamed = (
                        self.project.join(visible),
                        ItemReason::new(ReasonCode::DestinationOccupied, detail),
                    );
                    self.record(vec![renamed]);
                }
                Err(error) => {
                    failed.push((at, ItemReason::new(ReasonCode::WriteFailed, error.to_string())));
                    continue;
                }
            }
            self.kept_missing.retain(|missing| *missing != path);
        }
        if failed.is_empty() {
            return Ok(None);
        }
        let count = self.record(failed);
        Ok(Some(ApplyStop::KeptNotMoved { count }))
    }

    /// Move the kept file at `relative` in `View (previous)/` (`path` from
    /// the Project folder) to the first free name in `View (kept)/`, claimed
    /// before the move starts; a name taken meanwhile is claimed afresh with
    /// the next number.
    pub(super) async fn move_one_kept(
        &self,
        relative: &Path,
        path: &NativePath,
    ) -> Result<files::Kept, LibraryError> {
        let mut number = 1;
        loop {
            let (project, at) = (self.project.clone(), relative.to_path_buf());
            let ready =
                match blocking(move || Ok(files::prepare_kept(&project, &at, number))).await? {
                    Ok(ready) => ready,
                    Err(ended) => return Ok(ended),
                };
            let claim = KeptMove {
                path: path.clone(),
                kept: NativePath::from_path(&Path::new(VIEW_KEPT_FOLDER).join(&ready.kept)),
                evidence: ready.evidence.clone(),
            };
            self.library.catalog().claim_kept_move(self.journal.operation_id, &claim).await?;
            let tried = ready.number;
            let project = self.project.clone();
            if let Ok(ended) = blocking(move || Ok(files::move_one_kept(&project, &ready))).await? {
                return Ok(ended);
            }
            // The kept name was taken meanwhile: claim the next one.
            let Some(next) = tried.checked_add(1) else {
                let reason =
                    ItemReason::new(ReasonCode::DestinationOccupied, "no kept name is left");
                return Ok(files::Kept::Failed(reason));
            };
            number = next;
        }
    }

    /// Settle the kept moves this Apply claimed and an interruption left
    /// unrecorded, before its recovery ends it: a file that left with its
    /// kept name holding it is recorded Moved; one that left without is
    /// gone from disk, and its kept leftover stays for the next Apply to
    /// name (D-W137); one still in `View (previous)/` stays there, the
    /// unfinished copy an interrupted copy left under its claimed kept name
    /// removed ([`files::settle_kept_claim`]). One put back under a visible
    /// name, its own being taken, stays too and is named in the report.
    pub(super) async fn settle_kept_claims(&mut self) -> Result<(), LibraryError> {
        let catalog = self.library.catalog();
        let (project_id, operation_id) = (self.journal.project_id, self.journal.operation_id);
        for claim in catalog.kept_move_claims(operation_id).await? {
            let (project, claimed) = (self.project.clone(), claim.clone());
            let settled =
                blocking(move || Ok(files::settle_kept_claim(&project, &claimed))).await?;
            let left = match settled {
                Ok(files::ClaimedKept::Moved) => true,
                Ok(files::ClaimedKept::Gone | files::ClaimedKept::Stayed) => false,
                Ok(files::ClaimedKept::Renamed(at)) => {
                    let detail = format!(
                        "{} was taken; the file stays as {}",
                        claim.path.display(),
                        at.display()
                    );
                    self.record(vec![(
                        at,
                        ItemReason::new(ReasonCode::DestinationOccupied, detail),
                    )]);
                    false
                }
                Err(detail) => return Err(LibraryError::IdentityConflict(detail)),
            };
            catalog.record_kept_move(project_id, operation_id, &claim.path, left).await?;
        }
        Ok(())
    }

    /// Move each pending ticked foreign file into the new View, recording
    /// its outcome right after (e6tgr). Its destination is claimed before
    /// the move starts, and only when it is free, as `begin()` does: a file
    /// already there is never claimed, so a resumed move can't take it for
    /// its own unfinished copy, and the name is taken.
    pub(super) async fn move_foreign_items(
        &self,
        foreign: &mut [ForeignItem],
        placed: BTreeSet<PathBuf>,
    ) -> Result<(), LibraryError> {
        let catalog = self.library.catalog();
        let operation_id = self.journal.operation_id;
        let (view, previous) =
            (self.project.join(VIEW_FOLDER), self.project.join(VIEW_PREVIOUS_FOLDER));
        let placed = Arc::new(placed);
        let claimed = catalog.apply_foreign_claims(operation_id).await?;
        // An item an earlier attempt at this Apply recorded stays as it is.
        for item in foreign.iter_mut().filter(|item| item.state == ForeignItemState::Pending) {
            let journaled = claimed.contains(&item.seq);
            if item.ticked && !journaled {
                let (into, pending) = (view.clone(), item.clone());
                if blocking(move || Ok(files::foreign_destination_taken(&into, &pending))).await? {
                    item.state = ForeignItemState::Failed;
                    item.reason = Some(ForeignItemFailure::NameTaken);
                    catalog.record_apply_foreign(operation_id, item).await?;
                    continue;
                }
                catalog.claim_apply_foreign(operation_id, item.seq).await?;
            }
            let (from, into, placed, pending) =
                (previous.clone(), view.clone(), Arc::clone(&placed), item.clone());
            *item = blocking(move || {
                Ok(files::move_foreign(&from, &into, &placed, &pending, journaled))
            })
            .await?;
            catalog.record_apply_foreign(operation_id, item).await?;
        }
        Ok(())
    }

    /// From `NewInstalled` on Apply ends Applied: commit the manifest, move
    /// the ticked foreign files and retire the old View.
    pub(super) async fn finish_installed(&mut self) -> Result<ApplyReport, LibraryError> {
        let library = self.library;
        let catalog = library.catalog();
        if before(self.journal.phase, ApplyPhase::ManifestCommitted) {
            catalog.commit_apply(&self.journal).await?;
            self.journal.phase = ApplyPhase::ManifestCommitted;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let inputs = catalog.apply_inputs(self.journal.project_id).await?;
        let mut foreign = catalog.apply_foreign_items(self.journal.operation_id).await?;
        if before(self.journal.phase, ApplyPhase::ForeignTransferred) {
            let placed = inputs.installed.as_ref().map_or_default(placed);
            self.move_foreign_items(&mut foreign, placed).await?;
            self.advance(ApplyPhase::ForeignTransferred, None).await?;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let applied = inputs
            .installed
            .as_ref()
            .filter(|manifest| manifest.generation == self.journal.generation);
        if let Some(profile) = inputs.profile.as_ref().filter(|_| applied.is_some()) {
            let project = self.project.clone();
            let tool = layout::tool_folder(profile.kind, &profile.name);
            blocking(move || make_tool_folders(&project, &tool)).await?;
        }
        if let Some(manifest) = applied.filter(|_| for_siril(&inputs)) {
            self.install_siril(&inputs, manifest).await?;
        }
        let delivered = applied.map_or_default(Delivered::of);
        let Some(old) = inputs.previous.clone() else {
            let report = self.report(Some(ApplyOutcome::Applied), foreign, Vec::new(), delivered);
            catalog.settle_apply(&self.journal, &[], true, &report).await?;
            return Ok(report);
        };
        if before(self.journal.phase, ApplyPhase::RetiringPrevious) {
            self.advance(ApplyPhase::RetiringPrevious, None).await?;
            if let Some(report) = self.interrupted() {
                return Ok(report);
            }
        }
        let sources = files::Original::all(&inputs);
        let project = self.project.clone();
        let retired = blocking(move || Ok(files::retire(&project, &old.entries, &sources))).await?;
        let report =
            self.report(Some(ApplyOutcome::Applied), foreign, retired.leftovers, delivered);
        catalog.settle_apply(&self.journal, &report.leftovers, retired.gone, &report).await?;
        Ok(report)
    }
}

impl Run<'_> {
    /// Link Siril's working sets to the installed View (PREP-FR-17,
    /// PREP-AC-37), only to files the View holds.
    pub(super) async fn install_siril(
        &self,
        inputs: &ApplyInputs,
        manifest: &ViewManifest,
    ) -> Result<(), LibraryError> {
        // The build laid its darks out over the View it replaced, now the
        // previous one; the same input gives the same folders and links.
        let sets = plan::siril_sets(&inputs.basis, &inputs.metadata, inputs.previous.as_ref())
            .map_err(|blocker| refusal(&[blocker]))?;
        let view: Vec<(PathBuf, crate::EntrySource)> = manifest
            .entries
            .iter()
            .filter_map(|entry| Some((entry.path.to_path_buf().ok()?, entry.source)))
            .collect();
        let project = self.project.clone();
        blocking(move || {
            Ok(siril::install(&project, &sets, &view)
                .map_err(|(path, error)| LibraryError::from_io(&path, &error)))
        })
        .await?
    }
}

/// The OS refused to install the new View: its error goes to the log. The
/// text returned is for a `LibraryError` message only; the report carries
/// [`ApplyStop::NotInstalled`].
pub(super) fn not_installed(view: &Path, error: &std::io::Error) -> &'static str {
    tracing::warn!(view = %view.display(), %error, "the new View couldn't be installed");
    "installing the new View failed"
}

/// The Project folder and `View/` are still the ones this Apply recorded,
/// and `View (previous)/` is free, right before the swap; else why not, with
/// the folder logged.
pub(super) fn swap_ready(
    root: &Path,
    view: &Path,
    previous: &Path,
    expected: &ExpectedTree,
) -> Result<(), ApplyStop> {
    let is = |path: &Path, identity: &FileIdentity| {
        observe_folder_identity(path).is_ok_and(|observed| same_identity(&observed, identity))
    };
    let refuse = |folder: &Path, stop: ApplyStop| {
        tracing::warn!(folder = %folder.display(), ?stop, "Apply won't swap the View");
        Err(stop)
    };
    if !is(root, &expected.root_identity) {
        return refuse(root, ApplyStop::ProjectFolderReplaced);
    }
    if !expected.view.as_ref().is_some_and(|identity| is(view, identity)) {
        return refuse(view, ApplyStop::ViewReplaced);
    }
    if fs::symlink_metadata(previous).is_ok() {
        return refuse(previous, ApplyStop::PreviousAppeared);
    }
    Ok(())
}

/// Whether a Move review of the leftover `item` already ended, though an
/// interruption kept it from being recorded: `View/` holds the file's
/// bytes and nothing of it stays in `View (previous)/`
/// ([`files::leftover_moved`]).
pub(super) fn leftover_moved(project: &Path, item: &PreviousItem) -> bool {
    files::in_previous(&item.path)
        .is_some_and(|relative| files::leftover_moved(project, &relative, &item.evidence))
}

/// Move one reviewed leftover from `View (previous)/` into `View/` at the
/// same place, once it is still the recorded file, never over an entry.
/// Its review first puts back a file an interrupted move left moved aside
/// ([`put_back_leftover`]).
pub(super) fn move_leftover(project: &Path, item: &PreviousItem) -> Result<(), LibraryError> {
    let relative = files::in_previous(&item.path).ok_or_else(|| {
        LibraryError::InvalidInput(format!("{} is not in View (previous)/", item.path.display()))
    })?;
    let from = project.join(VIEW_PREVIOUS_FOLDER).join(&relative);
    let to_root = project.join(VIEW_FOLDER);
    let now = observe_entry(&from)?;
    if !same_identity(&now.fingerprint.identity, &item.evidence.fingerprint.identity)
        || now.sha256 != item.evidence.sha256
        || now.kind != item.evidence.kind
    {
        return Err(LibraryError::InvalidInput(format!(
            "{} changed since it was left in View (previous)/",
            from.display()
        )));
    }
    let folder = relative.parent().unwrap_or_else(|| Path::new(""));
    transfer::ensure_folder(&to_root, folder)
        .map_err(|reason| LibraryError::InvalidInput(reason.detail))?;
    transfer::rename_noreplace(&from, &to_root.join(&relative)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            LibraryError::InvalidInput(format!("View/ already holds {}", relative.display()))
        } else {
            LibraryError::from_io(&from, &error)
        }
    })
}

/// Put the leftover `item` back at its name where an interrupted move into
/// `View/` left it moved aside beside it ([`files::restore_leftover`]), so
/// its review acts on it there and no later Apply keeps it hidden. Returns
/// the file's evidence once put back, which its record then takes: on a
/// volume without a no-replace rename it is a copy with an identity of its
/// own; `None` when nothing was moved aside.
///
/// # Errors
/// `InvalidInput` for a path outside `View (previous)/`, or when its name
/// was taken meanwhile, so it stays under the visible name beside it the
/// error names; the put-back's I/O error.
pub(super) fn put_back_leftover(
    project: &Path,
    item: &PreviousItem,
) -> Result<Option<EntryEvidence>, LibraryError> {
    let relative = files::in_previous(&item.path).ok_or_else(|| {
        LibraryError::InvalidInput(format!("{} is not in View (previous)/", item.path.display()))
    })?;
    match files::restore_leftover(project, &relative, &item.evidence) {
        Ok(files::Restored::Untouched) => Ok(None),
        Ok(files::Restored::Back(evidence)) => Ok(Some(*evidence)),
        Ok(files::Restored::Renamed(at)) => Err(LibraryError::InvalidInput(format!(
            "{} was taken while it was moved aside; it stays as {}",
            item.path.display(),
            at.display()
        ))),
        Err(error) => {
            Err(LibraryError::from_io(&project.join(VIEW_PREVIOUS_FOLDER).join(&relative), &error))
        }
    }
}
