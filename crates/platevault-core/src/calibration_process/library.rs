// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's calibration process commands and the file work behind each
//! step: Stack launches the chosen application on the output folder, Detect
//! reads the folder's settled masters, Import copies the master into the
//! Calibration location under its naming template without replacing a file,
//! Register records it (D-W93: no raw inputs), and Raws moves the session's
//! frames to the OS Trash through the custody checks.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use persistence_library::{
    CalibrationInputSummary, InputQuery, SourceProbe, StoredMaster, TrashedFrame,
};
use uuid::Uuid;

use super::{ProcessEffects, ProcessStore, StepError};
use crate::calibration::Rules;
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::handoff::{ViewLaunch, ViewLauncher};
use crate::import::{naming_metadata, read_header, sha256_of};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{
    ApplicableQuality, Availability, CaptureEvidence, CaptureMetadata, EvidenceField, StepRecord,
};
use crate::{
    CalibrationProcess, CalibrationRules, CandidateRef, DetectedMaster, EntryEvidence, EntryKind,
    FrameReconcile, FrozenRaw, InputForm, InputKind, KeptCopy, LibraryError, LocationLifecycle,
    LocationRole, NamingFrameType, NativePath, OpenCalibrationProcess, PendingFrame, ProcessReason,
    RawMove, RawMoveState, StepState, ToolOutput,
};

/// A master's last write must be this old before Detect takes it as done.
const SETTLED: Duration = Duration::from_secs(10);

/// Processes an operation of this app run owns (review 3, blocker 8): a
/// relaunch pass and the watch leave them alone, and a second operation on
/// one is refused. A new run starts with none, so a Running step the catalog
/// holds from an earlier run is abandoned, and one this run holds is live.
static LIVE: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

fn live() -> MutexGuard<'static, HashSet<Uuid>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// This run's claim on one process, released when dropped.
struct Claim(Uuid);

impl Claim {
    fn take(id: Uuid) -> Option<Self> {
        // Build the claim only once inserted: a dropped one would release
        // another operation's claim.
        let inserted = live().insert(id);
        inserted.then(|| Self(id))
    }

    fn require(id: Uuid) -> Result<Self, LibraryError> {
        Self::take(id).ok_or_else(|| {
            LibraryError::InvalidInput("another operation on the process is in flight".into())
        })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        live().remove(&self.0);
    }
}

/// The application launch and the OS Trash a process uses; tests supply fakes.
#[derive(Clone)]
pub struct ProcessHost {
    pub launcher: Arc<dyn ViewLauncher>,
    pub trash: Arc<dyn OsTrash>,
}

struct Effects<'a> {
    library: &'a Library,
    host: &'a ProcessHost,
}

struct Store<'a>(&'a Library);

impl ProcessStore for Store<'_> {
    async fn save(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError> {
        self.0.catalog().save_calibration_process(process).await
    }
}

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
    async fn raw_sets(&self) -> Result<Vec<CalibrationInputSummary>, LibraryError> {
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
        let stacked = super::stack(
            &mut process,
            &effects,
            &Store(self),
            profile_id,
            attempt,
            frozen,
            evidence,
            &now(),
        )
        .await;
        if let Err(refusal) = stacked {
            // Only an empty folder goes: whatever the refused attempt left stays.
            let _ = fs::remove_dir(&folder);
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

    /// The frames of a process whose move to the OS Trash did not report
    /// its outcome, each with what is at its path now.
    ///
    /// # Errors
    /// `NotFound` for an unknown process.
    pub async fn calibration_pending_frames(
        &self,
        id: Uuid,
    ) -> Result<Vec<PendingFrame>, LibraryError> {
        let process = self.catalog().calibration_process(id).await?;
        let mut frames = Vec::new();
        for raw in &process.raws_frozen {
            if !matches!(
                journal_state(&process, raw.asset_id),
                Some(RawMoveState::Intent | RawMoveState::Uncertain)
            ) {
                continue;
            }
            let path = raw.root.to_path_buf()?.join(raw.relative_path.to_path_buf()?);
            let (probe, expected) = (path.clone(), raw.sha256.clone());
            let present = blocking(move || Ok(holds(&probe, &expected))).await?;
            frames.push(PendingFrame {
                asset_id: raw.asset_id,
                path: NativePath::from_path(&path),
                present: present == Some(true),
                replaced: present == Some(false),
            });
        }
        Ok(frames)
    }

    /// The user settles one frame whose move to the OS Trash did not report
    /// its outcome (an Intent a stop interrupted, or an Uncertain move;
    /// review 4, blocker 6): still at its path (verified against the bytes
    /// Stack froze, and not moved), in the OS Trash (recorded as trashed
    /// under the process's operation) or elsewhere (settled, never moved by
    /// this process). The frame's path must be empty for the last two.
    ///
    /// # Errors
    /// `InvalidInput` when the frame's move is settled or Raws is moving;
    /// `IdentityConflict` when the evidence contradicts the answer.
    pub async fn calibration_reconcile_frame(
        &self,
        id: Uuid,
        asset_id: Uuid,
        answer: FrameReconcile,
    ) -> Result<CalibrationProcess, LibraryError> {
        let _claim = Claim::require(id)?;
        let mut process = self.catalog().calibration_process(id).await?;
        if process.steps.raws.state == StepState::Running {
            return Err(LibraryError::InvalidInput("the raws are moving".into()));
        }
        if !matches!(
            journal_state(&process, asset_id),
            Some(RawMoveState::Intent | RawMoveState::Uncertain)
        ) {
            return Err(LibraryError::InvalidInput("the frame's move is settled".into()));
        }
        let (Some(operation), Some(raw)) = (
            process.raws_operation,
            process.raws_frozen.iter().find(|raw| raw.asset_id == asset_id).cloned(),
        ) else {
            return Err(LibraryError::InvalidInput("the frame is not one Stack froze".into()));
        };
        let path = raw.root.to_path_buf()?.join(raw.relative_path.to_path_buf()?);
        let (probe, expected) = (path.clone(), raw.sha256.clone());
        let present = blocking(move || Ok(holds(&probe, &expected))).await?;
        match (answer, present) {
            (FrameReconcile::StillPresent, Some(true)) => {
                process.raws_journal.retain(|entry| entry.asset_id != asset_id);
            }
            (FrameReconcile::StillPresent, _) => {
                return Err(LibraryError::IdentityConflict(format!(
                    "{} does not hold the frame Stack handed over",
                    path.display()
                )));
            }
            (_, Some(_)) => {
                return Err(LibraryError::IdentityConflict(format!(
                    "{} is still at its path",
                    path.display()
                )));
            }
            (FrameReconcile::Trashed, None) => {
                let frame = TrashedFrame { asset_id, sha256: raw.sha256 };
                self.record_trashed(operation, &[frame]).await?;
                set_journal(&mut process, asset_id, RawMoveState::Moved);
            }
            (FrameReconcile::NotTrashed, None) => {
                set_journal(&mut process, asset_id, RawMoveState::Elsewhere);
            }
        }
        self.catalog().save_calibration_process(&mut process).await?;
        Ok(process)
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
        super::cancel(&mut process)?;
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
        super::retry(&mut process)?;
        self.catalog().save_calibration_process(&mut process).await?;
        if process.steps.detect.state == StepState::Running {
            drop(claim);
            return self.detect_one(id, host, false).await;
        }
        let keep = self.keep_raw_frames().await?;
        super::advance(&mut process, &Effects { library: self, host }, &Store(self), keep, &now())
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
        let mut unrecovered = 0_usize;
        for mut process in self.catalog().calibration_processes().await? {
            let revision = process.revision;
            if !self.watch_one(&mut process, host, relaunch, keep).await {
                unrecovered += 1;
            }
            if process.revision != revision {
                changed.push(process.id);
            }
        }
        if unrecovered > 0 {
            return Err(LibraryError::PersistenceFailure(format!(
                "{unrecovered} calibration processes did not recover; the next relaunch pass \
                 retries them"
            )));
        }
        Ok(changed)
    }

    /// One process's pass; `false` when its relaunch recovery failed.
    async fn watch_one(
        &self,
        process: &mut CalibrationProcess,
        host: &ProcessHost,
        relaunch: bool,
        keep: bool,
    ) -> bool {
        // This run's own operation owns the process: leave it to it.
        let Some(_claim) = Claim::take(process.id) else { return true };
        // Re-read under the claim: the listing may predate a live write.
        if let Err(error) = self.reread(process).await {
            tracing::warn!(%error, process = %process.id, "calibration watch read failed");
            return !relaunch;
        }
        let effects = Effects { library: self, host };
        if relaunch {
            if let Err(error) = self.recover_one(process, &effects, keep).await {
                tracing::warn!(%error, process = %process.id, "calibration recovery failed");
                return false;
            }
        }
        self.detect_running(process, &effects, keep).await;
        true
    }

    /// Run Detect when the watch has it Running.
    async fn detect_running(
        &self,
        process: &mut CalibrationProcess,
        effects: &Effects<'_>,
        keep: bool,
    ) {
        if process.steps.detect.state == StepState::Running {
            let outcome = super::detect(process, effects, &Store(self), keep, false, &now()).await;
            warn_failed(process, outcome.err());
        }
    }

    async fn reread(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError> {
        *process = self.catalog().calibration_process(process.id).await?;
        Ok(())
    }

    /// No caller owns a step at a relaunch: in-flight steps are abandoned
    /// and run on, and so does a step left To do after the step before it
    /// read Done.
    async fn recover_one(
        &self,
        process: &mut CalibrationProcess,
        effects: &Effects<'_>,
        keep: bool,
    ) -> Result<(), LibraryError> {
        if super::recover(process) {
            self.catalog().save_calibration_process(process).await?;
        }
        super::advance(process, effects, &Store(self), keep, &now()).await
    }

    /// The set's included raw frames as they are now, one available copy per
    /// logical member (the inventory leaves Unusable members out), for Stack
    /// to hand over and Raws to move only while they still hold these bytes.
    /// A copy whose bytes differ from its indexed digest, or no member left,
    /// refuses Stack. Also returns the set's effective catalog evidence that
    /// identifies its master (review 4, blocker 1): members that disagree, or
    /// a set without its camera and its kind's key value, refuse Stack.
    async fn freeze_raws(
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
        if let Some(field) =
            required_fields(process.kind).iter().find(|field| !evidence.contains_key(&key(**field)))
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
                if copy
                    .fingerprint
                    .content_sha256
                    .as_ref()
                    .is_some_and(|indexed| *indexed != sha256)
                    || !fingerprint.equivalent(&crate::ObservationFingerprint {
                        content_sha256: None,
                        ..copy.fingerprint.clone()
                    })
                {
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

    async fn detect_one(
        &self,
        id: Uuid,
        host: &ProcessHost,
        explicit: bool,
    ) -> Result<CalibrationProcess, LibraryError> {
        let _claim = Claim::require(id)?;
        let keep = self.keep_raw_frames().await?;
        let mut process = self.catalog().calibration_process(id).await?;
        let effects = Effects { library: self, host };
        super::detect(&mut process, &effects, &Store(self), keep, explicit, &now()).await?;
        Ok(process)
    }

    async fn keep_raw_frames(&self) -> Result<bool, LibraryError> {
        Ok(self.workflow_settings().await?.settings.calibration.keep_raw_frames)
    }
}

fn warn_failed(process: &CalibrationProcess, error: Option<LibraryError>) {
    if let Some(error) = error {
        tracing::warn!(%error, process = %process.id, "calibration watch pass failed");
    }
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn step(reason: ProcessReason) -> impl Fn(LibraryError) -> StepError {
    move |error| StepError::new(reason, error.to_string())
}

const fn master_type(kind: InputKind) -> NamingFrameType {
    match kind {
        InputKind::Bias => NamingFrameType::MasterBias,
        InputKind::Dark => NamingFrameType::MasterDark,
        InputKind::Flat => NamingFrameType::MasterFlat,
    }
}

impl ProcessEffects for Effects<'_> {
    async fn launch(&self, process: &CalibrationProcess) -> Result<(), LibraryError> {
        let profile_id = process.profile_id.unwrap_or_default();
        let profile = self.library.catalog().profile(profile_id).await?;
        let executable = profile
            .executable
            .as_ref()
            .ok_or_else(|| {
                LibraryError::invalid_field("profile", "the application has no executable")
            })?
            .to_path_buf()?;
        let folder = process.output_folder.as_ref().map(NativePath::to_path_buf).transpose()?;
        let folder = folder.unwrap_or_default();
        // Only an application proven to leave its inputs unchanged reads the
        // originals; any other gets working copies (review 4, blocker 2).
        let copies =
            (!profile.capability_evidence.inputs_read_only()).then(|| folder.join(WORKING_COPIES));
        let mut originals = Vec::with_capacity(process.raws_frozen.len());
        for raw in &process.raws_frozen {
            let path = raw.root.to_path_buf()?.join(raw.relative_path.to_path_buf()?);
            let handed = match &copies {
                Some(copies) => copies.join(working_name(raw)?),
                None => path.clone(),
            };
            // shortcut: arguments carry UTF-8 paths only; a non-UTF-8 raw path
            // refuses Stack until profiles take a file list.
            if handed.to_str().is_none() {
                return Err(LibraryError::invalid_field("raws", "a raw frame's path is not UTF-8"));
            }
            originals.push((path, handed, raw.sha256.clone()));
        }
        let inputs: Vec<String> = originals
            .iter()
            .filter_map(|(_, handed, _)| handed.to_str().map(ToOwned::to_owned))
            .collect();
        let output = folder.to_str().map(ToOwned::to_owned).ok_or_else(|| {
            LibraryError::invalid_field("outputFolder", "the output folder is not UTF-8")
        })?;
        let created = folder.clone();
        blocking(move || {
            if let Some(parent) = created.parent() {
                fs::create_dir_all(parent).map_err(io("output folder"))?;
            }
            // A new, empty folder per attempt: an existing one is refused.
            fs::create_dir(&created).map_err(io("output folder"))?;
            if let Some(copies) = copies {
                fs::create_dir(&copies).map_err(io("working copies"))?;
                for (original, copy, sha256) in originals {
                    fs::copy(&original, &copy).map_err(io("working copy"))?;
                    if sha256_of(&copy).as_deref() != Some(sha256.as_str()) {
                        return Err(LibraryError::IdentityConflict(format!(
                            "{} changed while PlateVault copied it for the application",
                            original.display()
                        )));
                    }
                }
            }
            Ok(())
        })
        .await?;
        let mut args = profile.launch_args(&output);
        args.extend(inputs);
        let launch = ViewLaunch { profile_id, executable, args, view: folder };
        self.host.launcher.launch(&launch).map_err(|error| {
            LibraryError::SourceUnavailable(format!("the application did not start: {error}"))
                .concerning(profile_id)
        })
    }

    async fn find_master(
        &self,
        process: &CalibrationProcess,
    ) -> Result<Option<DetectedMaster>, LibraryError> {
        let Some(folder) = process.output_folder.as_ref() else { return Ok(None) };
        let folder = folder.to_path_buf()?;
        let kind = process.kind;
        let set = process.set_evidence.clone();
        blocking(move || settled_master(&folder, kind, &set)).await
    }

    async fn import(&self, process: &mut CalibrationProcess) -> Result<NativePath, StepError> {
        let detected = process
            .detected
            .as_ref()
            .ok_or_else(|| StepError::new(ProcessReason::ImportFailed, "Detect found no master"))?;
        let source = detected.path.to_path_buf().map_err(step(ProcessReason::ImportFailed))?;
        let header = {
            let path = source.clone();
            blocking(move || read_header(&path).map_err(LibraryError::MetadataUnreadable))
                .await
                .map_err(step(ProcessReason::ImportFailed))?
        };
        let frame_type = master_type(process.kind);
        let resolution = self
            .library
            .resolve_naming(frame_type, &naming_metadata(&header, frame_type))
            .await
            .map_err(step(ProcessReason::ImportFailed))?;
        let root =
            calibration_root(self.library).await.map_err(step(ProcessReason::ImportFailed))?;
        let mut target = root.clone();
        for segment in resolution.relative_path.split('/').filter(|part| !part.is_empty()) {
            target.push(segment);
        }
        let name = source.file_name().map(ToOwned::to_owned).ok_or_else(|| {
            StepError::new(ProcessReason::ImportFailed, "the master names no file")
        })?;
        target.push(name);
        let stored = target.clone();
        let expected = detected.sha256.clone();
        // Journal the target before writing it, so a resumed Import knows
        // its own (possibly partial) file from an unrelated one (review 4,
        // blocker 4). A file already there that no journal names stays.
        let planned = NativePath::from_path(&target);
        if process.import_target.as_ref() != Some(&planned) {
            let (probe, contained_root) = (target.clone(), root.clone());
            let taken = blocking(move || {
                if fs::symlink_metadata(&probe).is_err() {
                    return Ok(None);
                }
                require_contained(&contained_root, &probe)?;
                Ok(Some(probe))
            })
            .await
            .map_err(step(ProcessReason::ImportFailed))?;
            if let Some(taken) = taken {
                return Err(StepError::new(
                    ProcessReason::NameTaken,
                    format!("{} holds a file this process did not install", taken.display()),
                ));
            }
            process.import_target = Some(planned);
            Store(self.library).save(process).await.map_err(step(ProcessReason::ImportFailed))?;
        }
        let (sha256, fingerprint) = blocking(move || {
            Ok(store_copy(&root, &source, &target, expected.as_deref()).and_then(|sha256| {
                let fingerprint = InventoryProbe::default()
                    .fingerprint(&target)
                    .map_err(step(ProcessReason::ImportFailed))?;
                Ok((sha256, fingerprint))
            }))
        })
        .await
        .map_err(step(ProcessReason::ImportFailed))??;
        process.stored_sha256 = Some(sha256);
        process.stored_fingerprint =
            Some(crate::ObservationFingerprint { content_sha256: None, ..fingerprint });
        Ok(NativePath::from_path(&stored))
    }

    async fn register(&self, process: &CalibrationProcess) -> Result<Uuid, StepError> {
        let failed = step(ProcessReason::RegisterFailed);
        let stored = process
            .stored
            .as_ref()
            .ok_or_else(|| {
                StepError::new(ProcessReason::RegisterFailed, "Import stored no master")
            })?
            .to_path_buf()
            .map_err(&failed)?;
        let location = calibration_location(self.library).await.map_err(&failed)?;
        let root = location.path.to_path_buf().map_err(&failed)?;
        let (Some(expected), Some(identity)) =
            (process.stored_sha256.clone(), process.stored_fingerprint.clone())
        else {
            return Err(StepError::new(
                ProcessReason::RegisterFailed,
                "Import recorded no stored bytes for the master",
            ));
        };
        let relative = stored
            .strip_prefix(&root)
            .map_err(|_| {
                StepError::new(ProcessReason::RegisterFailed, "the master left its location")
            })?
            .to_path_buf();
        let detected = process.detected.clone().ok_or_else(|| {
            StepError::new(ProcessReason::RegisterFailed, "Detect found no master")
        })?;
        let output_identity = detected.fingerprint.clone().ok_or_else(|| {
            StepError::new(ProcessReason::RegisterFailed, "Detect recorded no output identity")
        })?;
        let source = detected.path.to_path_buf().map_err(&failed)?;
        let read = stored.clone();
        let installed = expected.clone();
        let output = output_identity.clone();
        let (fingerprint, header, sha256) = blocking(move || {
            // The application's output is still the file Detect read and
            // Import copied: its path, identity and bytes (CAL-FR-07).
            let now = InventoryProbe::default().fingerprint(&source)?;
            let now = crate::ObservationFingerprint { content_sha256: None, ..now };
            if !now.equivalent(&output) || sha256_of(&source).as_deref() != Some(installed.as_str())
            {
                return Err(LibraryError::IdentityConflict(format!(
                    "{} is not the master Import copied",
                    source.display()
                )));
            }
            require_contained(&root, &read)?;
            let fingerprint = InventoryProbe::default().fingerprint(&read)?;
            let header = read_header(&read).map_err(LibraryError::MetadataUnreadable)?;
            let sha256 = sha256_of(&read).ok_or_else(|| {
                LibraryError::SourceUnavailable("the master is unreadable".into())
            })?;
            Ok((fingerprint, header, sha256))
        })
        .await
        .map_err(&failed)?;
        let now = crate::ObservationFingerprint { content_sha256: None, ..fingerprint.clone() };
        if sha256 != expected || !now.equivalent(&identity) {
            return Err(StepError::new(
                ProcessReason::RegisterFailed,
                "the stored master is not the file Import installed",
            ));
        }
        let relative = NativePath::from_path(&relative);
        let classification = Rules
            .classify(&header, &relative)
            .filter(|class| class.master.is_some() && class.kind == process.kind)
            .ok_or_else(|| {
                StepError::new(
                    ProcessReason::RegisterFailed,
                    "the stored file is not a master of the process's kind",
                )
            })?;
        let master = StoredMaster {
            location_id: location.id,
            relative_path: relative,
            fingerprint: crate::ObservationFingerprint {
                content_sha256: Some(sha256),
                ..fingerprint
            },
            classification,
            observed: header,
            tool_output: ToolOutput {
                path: detected.path,
                fingerprint: output_identity,
                sha256: expected,
            },
        };
        let id = self
            .library
            .catalog()
            .register_process_master(process.id, &master)
            .await
            .map_err(&failed)?;
        self.library.match_calibration_after_commit().await;
        Ok(id)
    }

    async fn trash_raws(&self, process: &mut CalibrationProcess) -> Result<(), StepError> {
        let failed = step(ProcessReason::TrashFailed);
        if process.raws_frozen.is_empty() {
            return Err(StepError::new(ProcessReason::TrashFailed, "Stack froze no raw frames"));
        }
        let kept = self.retained_master(process).await?;
        let operation = *process.raws_operation.get_or_insert_with(Uuid::new_v4);
        let store = Store(self.library);
        store.save(process).await.map_err(&failed)?;
        for raw in process.raws_frozen.clone() {
            let path = raw
                .root
                .to_path_buf()
                .and_then(|root| Ok(root.join(raw.relative_path.to_path_buf()?)))
                .map_err(&failed)?;
            let journaled = journal_state(process, raw.asset_id);
            if matches!(journaled, Some(RawMoveState::Moved | RawMoveState::Elsewhere)) {
                continue;
            }
            let gone = matches!(
                fs::symlink_metadata(&path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            );
            match journaled {
                // An uncertain move waits for the user's per-frame answer
                // (calibration_reconcile_frame); neither a Retry nor a
                // missing path settles it.
                Some(RawMoveState::Uncertain) => return Err(unconfirmed(&path)),
                Some(RawMoveState::Intent) if gone => {
                    return Err(self.uncertain(process, &raw, &path).await);
                }
                None if gone => {
                    return Err(StepError::new(
                        ProcessReason::TrashFailed,
                        format!("{} is gone and no move of it was journaled", path.display()),
                    ));
                }
                _ => {}
            }
            self.move_one(process, &raw, &path, operation, &kept).await?;
        }
        Ok(())
    }
}

impl Effects<'_> {
    async fn paths_changed(&self, asset_id: Uuid) {
        if let Ok(asset) = self.library.catalog().asset(asset_id).await {
            self.library.recorded_paths_changed(asset.location_id);
        }
    }

    /// Move one frozen frame to the OS Trash under the catalog guard.
    async fn move_one(
        &self,
        process: &mut CalibrationProcess,
        raw: &FrozenRaw,
        path: &Path,
        operation: Uuid,
        kept: &KeptCopy,
    ) -> Result<(), StepError> {
        let failed = step(ProcessReason::TrashFailed);
        // An early refusal; the guarded move re-checks it, and any
        // quality decision after this read aborts the move.
        let decided = self.recordable(raw).await?;
        set_journal(process, raw.asset_id, RawMoveState::Intent);
        Store(self.library).save(process).await.map_err(&failed)?;
        let source = EntryEvidence {
            path: NativePath::from_path(path),
            root: Some(raw.root.clone()),
            kind: EntryKind::File,
            fingerprint: raw.fingerprint.clone(),
            sha256: Some(raw.sha256.clone()),
        };
        let (trash, kept) = (Arc::clone(&self.host.trash), kept.clone());
        let frame = TrashedFrame { asset_id: raw.asset_id, sha256: raw.sha256.clone() };
        // The catalog writer is held from the final check through the
        // move and its record, so a quality decision either commits
        // first and aborts the move, or waits until it is recorded
        // (review 4, blocker 3).
        let guarded = self
            .library
            .catalog()
            .trash_guarded(operation, &frame, Some(decided), move || {
                let retirement = trash::retire(trash.as_ref(), &source, &[kept], || Ok(()));
                let moved = matches!(retirement, Retirement::Moved);
                (retirement, moved)
            })
            .await;
        match guarded {
            Ok(Ok(Retirement::Moved)) => {
                self.paths_changed(raw.asset_id).await;
                set_journal(process, raw.asset_id, RawMoveState::Moved);
                Store(self.library).save(process).await.map_err(&failed)
            }
            Ok(Ok(Retirement::Uncertain(_))) => Err(self.uncertain(process, raw, path).await),
            Ok(Ok(Retirement::Unsupported(reason) | Retirement::Blocked(reason))) => {
                Err(self.not_moved(process, raw, reason.detail).await)
            }
            Ok(Err(refusal)) => Err(self.not_moved(process, raw, refusal).await),
            Err(error) if path_gone(path) => {
                tracing::warn!(%error, "a moved raw frame was not recorded");
                Err(self.uncertain(process, raw, path).await)
            }
            Err(error) => Err(self.not_moved(process, raw, error.to_string()).await),
        }
    }
}

impl Effects<'_> {
    /// The registered master every raw move relies on, re-read before each
    /// move.
    async fn retained_master(&self, process: &CalibrationProcess) -> Result<KeptCopy, StepError> {
        let failed = step(ProcessReason::TrashFailed);
        let (Some(stored), Some(sha256), Some(fingerprint)) = (
            process.stored.clone(),
            process.stored_sha256.clone(),
            process.stored_fingerprint.clone(),
        ) else {
            return Err(StepError::new(ProcessReason::TrashFailed, "no registered master"));
        };
        let location = calibration_location(self.library).await.map_err(&failed)?;
        Ok(KeptCopy { path: stored, root: Some(location.path), fingerprint, sha256 })
    }

    /// Journal an uncertain move and fail Raws in the same save, so no
    /// recovery can read Running over it (review 3, blocker 6).
    async fn uncertain(
        &self,
        process: &mut CalibrationProcess,
        raw: &FrozenRaw,
        path: &Path,
    ) -> StepError {
        let error = unconfirmed(path);
        set_journal(process, raw.asset_id, RawMoveState::Uncertain);
        process.steps.raws = StepRecord {
            state: StepState::Failed,
            at: None,
            reason: Some(error.reason),
            detail: Some(error.detail.clone()),
        };
        match Store(self.library).save(process).await {
            Ok(()) => error,
            Err(save) => StepError::new(ProcessReason::TrashFailed, save.to_string()),
        }
    }

    /// The catalog would record this frame's move: refuse before it moves.
    /// Returns the asset's decision revision as read.
    async fn recordable(&self, raw: &FrozenRaw) -> Result<crate::Revision, StepError> {
        let asset = self
            .library
            .catalog()
            .asset(raw.asset_id)
            .await
            .map_err(step(ProcessReason::TrashFailed))?;
        let refuse = |why: &str| {
            Err(StepError::new(
                ProcessReason::TrashFailed,
                format!("{} {why}; it stays in place", asset.relative_path.display()),
            ))
        };
        if asset.availability != Availability::Available {
            return refuse("is not available in the catalog");
        }
        if asset.applicable_quality() == ApplicableQuality::Unusable {
            return refuse("is marked Unusable");
        }
        if asset.fingerprint.content_sha256.as_ref().is_some_and(|sha| *sha != raw.sha256) {
            return refuse("holds bytes other than its indexed digest");
        }
        Ok(asset.decision_revision)
    }

    /// The frame did not move: drop its intent and fail with `detail`.
    async fn not_moved(
        &self,
        process: &mut CalibrationProcess,
        raw: &FrozenRaw,
        detail: String,
    ) -> StepError {
        process.raws_journal.retain(|entry| entry.asset_id != raw.asset_id);
        match Store(self.library).save(process).await {
            Ok(()) => StepError::new(ProcessReason::TrashFailed, detail),
            Err(save) => StepError::new(ProcessReason::TrashFailed, save.to_string()),
        }
    }
}

/// None when nothing is at `path`, else whether it holds `sha256`.
fn holds(path: &Path, sha256: &str) -> Option<bool> {
    if path_gone(path) {
        return None;
    }
    Some(sha256_of(path).as_deref() == Some(sha256))
}

fn path_gone(path: &Path) -> bool {
    matches!(
        fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

fn journal_state(process: &CalibrationProcess, asset_id: Uuid) -> Option<RawMoveState> {
    process.raws_journal.iter().find(|entry| entry.asset_id == asset_id).map(|entry| entry.state)
}

fn set_journal(process: &mut CalibrationProcess, asset_id: Uuid, state: RawMoveState) {
    match process.raws_journal.iter_mut().find(|entry| entry.asset_id == asset_id) {
        Some(entry) => entry.state = state,
        None => process.raws_journal.push(RawMove { asset_id, state }),
    }
}

fn unconfirmed(path: &Path) -> StepError {
    StepError::new(
        ProcessReason::TrashFailed,
        format!(
            "the move of {} to the OS Trash did not report its outcome and the frame is gone; \
             confirm it is in the OS Trash to record it as trashed",
            path.display()
        ),
    )
}

async fn calibration_location(library: &Library) -> Result<crate::Location, LibraryError> {
    library
        .catalog()
        .list_locations()
        .await?
        .into_iter()
        .find(|location| {
            location.role == LocationRole::Calibration
                && location.lifecycle == LocationLifecycle::Active
        })
        .ok_or_else(|| LibraryError::NotFound("no active Calibration location".into()))
}

async fn calibration_root(library: &Library) -> Result<PathBuf, LibraryError> {
    calibration_location(library).await?.path.to_path_buf()
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> LibraryError {
    move |error| LibraryError::SourceUnavailable(format!("{what}: {error}"))
}

/// The folder in an attempt's output folder that holds the working copies
/// an application not proven read-only receives.
const WORKING_COPIES: &str = "PlateVault inputs";

/// A working copy's file name: unique per frame, keeping the extension.
fn working_name(raw: &FrozenRaw) -> Result<String, LibraryError> {
    let path = raw.relative_path.to_path_buf()?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| LibraryError::invalid_field("raws", "a raw frame's name is not UTF-8"))?;
    Ok(format!("{} {name}", raw.asset_id.simple()))
}

/// The evidence that identifies a master of `kind` for a set.
fn identity_fields(kind: InputKind) -> &'static [EvidenceField] {
    use EvidenceField::{Camera, Exposure, Filter, Gain, Height, SetTemperature, Width};
    match kind {
        InputKind::Bias => &[Camera, Width, Height, Gain],
        InputKind::Dark => &[Camera, Width, Height, Gain, Exposure, SetTemperature],
        InputKind::Flat => &[Camera, Width, Height, Gain, Filter],
    }
}

/// The evidence a set must carry before Stack.
fn required_fields(kind: InputKind) -> &'static [EvidenceField] {
    match kind {
        InputKind::Bias => &[EvidenceField::Camera],
        InputKind::Dark => &[EvidenceField::Camera, EvidenceField::Exposure],
        InputKind::Flat => &[EvidenceField::Camera, EvidenceField::Filter],
    }
}

fn key(field: EvidenceField) -> String {
    format!("{field:?}")
}

/// The canonical identity values `metadata` records for `kind`.
fn identity(kind: InputKind, metadata: &CaptureMetadata) -> BTreeMap<String, String> {
    let evidence = CaptureEvidence::from_metadata(metadata, &BTreeSet::new(), None, None);
    identity_fields(kind)
        .iter()
        .filter_map(|field| evidence.get(*field).map(|value| (key(*field), value.value.clone())))
        .collect()
}

/// The one finished master of `kind` directly in `folder`: settled, its
/// image complete (every pixel byte its header declares is there), and
/// recording every value of the set's frozen `set` evidence (a value it
/// lacks is a mismatch; review 4, blocker 1). Each candidate is read once
/// into a private snapshot whose digest is the one Import installs, and its
/// header and pixels are read from that snapshot. None while no file
/// qualifies; two that qualify are ambiguous and refused.
fn settled_master(
    folder: &Path,
    kind: InputKind,
    set: &BTreeMap<String, String>,
) -> Result<Option<DetectedMaster>, LibraryError> {
    let Ok(entries) = fs::read_dir(folder) else { return Ok(None) };
    let now = SystemTime::now();
    let mut found: Vec<DetectedMaster> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        let Ok(modified) = metadata.modified() else { continue };
        if !metadata.is_file() || now.duration_since(modified).unwrap_or_default() < SETTLED {
            continue;
        }
        let Some(container) = container_of(&path) else { continue };
        let Ok(before) = InventoryProbe::default().fingerprint(&path) else { continue };
        let Some((snapshot, sha256)) = snapshot(&path) else { continue };
        let Ok(after) = InventoryProbe::default().fingerprint(&path) else { continue };
        if !after.equivalent(&before) {
            continue;
        }
        let Ok(header) = read_header(snapshot.path()) else { continue };
        let relative = NativePath::from_path(Path::new(entry.file_name().as_os_str()));
        let Some(class) = Rules.classify(&header, &relative) else { continue };
        let Some(master) = class.master.filter(|_| class.kind == kind) else { continue };
        if set.is_empty() || !complete_image(snapshot.path(), container) {
            continue;
        }
        let master_identity = identity(kind, &header);
        if set.iter().any(|(field, value)| master_identity.get(field) != Some(value)) {
            continue;
        }
        found.push(DetectedMaster {
            path: NativePath::from_path(&path),
            stack_count: master.stack_count,
            sha256: Some(sha256),
            fingerprint: Some(crate::ObservationFingerprint { content_sha256: None, ..after }),
        });
    }
    if found.len() > 1 {
        return Err(LibraryError::InvalidInput(format!(
            "{} holds {} finished masters of the set's kind; remove all but one",
            folder.display(),
            found.len()
        )));
    }
    Ok(found.pop())
}

/// Copy `path` once into a private temporary file, hashing the bytes read.
fn snapshot(path: &Path) -> Option<(tempfile::NamedTempFile, String)> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    let extension = path.extension()?.to_str()?;
    let mut copy = tempfile::Builder::new().suffix(&format!(".{extension}")).tempfile().ok()?;
    let mut source = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = source.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        copy.write_all(&buffer[..read]).ok()?;
    }
    copy.flush().ok()?;
    Some((copy, hex::encode(hasher.finalize())))
}

fn container_of(path: &Path) -> Option<platevault_pixels::Container> {
    let extension = path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("fits" | "fit" | "fts") => Some(platevault_pixels::Container::Fits),
        Some("xisf") => Some(platevault_pixels::Container::Xisf),
        _ => None,
    }
}

/// The file decodes as one whole FITS or XISF image.
fn complete_image(path: &Path, container: platevault_pixels::Container) -> bool {
    let Ok(file) = fs::File::open(path) else { return false };
    let mut reader = std::io::BufReader::new(file);
    platevault_pixels::decode::decode(container, &mut reader, &AtomicBool::new(false)).is_ok()
}

/// `path` is a regular file whose real path lies below `root`'s.
fn require_contained(root: &Path, path: &Path) -> Result<(), LibraryError> {
    let metadata = fs::symlink_metadata(path).map_err(io("stored master"))?;
    let (real_root, real) = (
        fs::canonicalize(root).map_err(io("Calibration location"))?,
        fs::canonicalize(path).map_err(io("stored master"))?,
    );
    if !metadata.is_file() || !real.starts_with(&real_root) {
        return Err(LibraryError::IdentityConflict(format!(
            "{} is not a file below the Calibration location",
            path.display()
        )));
    }
    Ok(())
}

/// Install `source` at `target` below `root`, only while `source` holds the
/// `expected` bytes; returns the stored SHA-256. The caller journaled
/// `target` as this process's: a file there with the master's bytes is this
/// process's finished install, and any other is its own interrupted write,
/// replaced. The file is created new (never replacing one that appears
/// meanwhile), synced, and its folder synced, with no hard link, so a volume
/// without links (exFAT) takes it.
fn store_copy(
    root: &Path,
    source: &Path,
    target: &Path,
    expected: Option<&str>,
) -> Result<String, StepError> {
    let failed =
        |error: std::io::Error| StepError::new(ProcessReason::ImportFailed, error.to_string());
    let contained = |path: &Path| {
        require_contained(root, path)
            .map_err(|error| StepError::new(ProcessReason::ImportFailed, error.to_string()))
    };
    let sha256 = sha256_of(source)
        .ok_or_else(|| StepError::new(ProcessReason::ImportFailed, "the master is unreadable"))?;
    if expected.is_some_and(|expected| expected != sha256) {
        return Err(StepError::new(
            ProcessReason::ImportFailed,
            "the master changed after Detect read it",
        ));
    }
    if fs::symlink_metadata(target).is_ok() {
        contained(target)?;
        if sha256_of(target).as_deref() == Some(sha256.as_str()) {
            return Ok(sha256);
        }
        fs::remove_file(target).map_err(failed)?;
    }
    let parent =
        target.parent().ok_or_else(|| StepError::new(ProcessReason::ImportFailed, "no folder"))?;
    fs::create_dir_all(parent).map_err(failed)?;
    if !fs::canonicalize(parent)
        .and_then(|real| Ok(real.starts_with(fs::canonicalize(root)?)))
        .map_err(failed)?
    {
        return Err(StepError::new(
            ProcessReason::ImportFailed,
            format!("{} leads outside the Calibration location", parent.display()),
        ));
    }
    let mut file = match fs::File::options().write(true).create_new(true).open(target) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", target.display()),
            ));
        }
        Err(error) => return Err(failed(error)),
    };
    let mut reader = fs::File::open(source).map_err(failed)?;
    std::io::copy(&mut reader, &mut file).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    // shortcut: a folder cannot be opened for syncing on Windows; NTFS
    // journals the entry, so the sync is skipped there.
    if let Ok(folder) = fs::File::open(parent) {
        let _ = folder.sync_all();
    }
    if sha256_of(target).as_deref() == Some(sha256.as_str()) {
        Ok(sha256)
    } else {
        Err(StepError::new(
            ProcessReason::ImportFailed,
            format!("{} does not hold the master's bytes", target.display()),
        ))
    }
}
