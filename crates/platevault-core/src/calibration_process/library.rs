// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's calibration process commands and the file work behind each
//! step: Stack launches the chosen application on the output folder, Detect
//! reads the folder's settled masters, Import copies the master into the
//! Calibration location under its naming template without replacing a file,
//! Register records it (D-W93: no raw inputs), and Raws records that the
//! session's frames stay in place. No code here moves a raw frame.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use persistence_library::{CalibrationInputSummary, InputQuery, SourceProbe, StoredMaster};
use uuid::Uuid;

use super::{LaunchRefusal, ProcessEffects, ProcessStore, StepError, StepFailure};
use crate::calibration::Rules;
use crate::handoff::{ViewLaunch, ViewLauncher};
use crate::import::{naming_metadata, read_header, sha256_of};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{Availability, CaptureEvidence, CaptureMetadata, EvidenceField};
use crate::{
    CalibrationProcess, CalibrationRules, CandidateRef, DetectedMaster, FrozenRaw, ImportCopy,
    InputForm, InputKind, LibraryError, LocationLifecycle, LocationRole, MasterBasis,
    NamingFrameType, NativePath, OpenCalibrationProcess, ProcessReason, RawsRetirement,
    RetirementBlock, RetirementBlocker, StepState, ToolOutput,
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

/// Processes whose copy install has a thread writing a master's bytes
/// (astro_plan-ih7r5). A [`Claim`] on one is refused while it is here, so a
/// caller future dropped mid-copy never frees the process for a recovery
/// before the thread that still writes has returned.
static COPYING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

fn copying() -> MutexGuard<'static, HashSet<Uuid>> {
    COPYING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The copy fence on one process, released when the last owner drops it.
/// Every thread and owned task that touches the claim file holds a clone
/// until it has returned.
struct Copying(Uuid);

impl Copying {
    fn take(id: Uuid) -> Option<Arc<Self>> {
        copying().insert(id).then(|| Arc::new(Self(id)))
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        copying().remove(&self.0);
    }
}

/// This run's claim on one process, released when dropped.
struct Claim(Uuid);

impl Claim {
    #[allow(clippy::significant_drop_tightening)] // the live lock must span the copying check
    fn take(id: Uuid) -> Option<Self> {
        // Build the claim only once inserted: a dropped one would release
        // another operation's claim. A process whose copy still writes is
        // never free, whatever dropped its claim.
        let mut held = live();
        if copying().contains(&id) {
            return None;
        }
        let inserted = held.insert(id);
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

/// What one process's watch pass came to.
enum Watched {
    /// Examined, its saved step pairs repaired.
    Done,
    /// The pass failed (a store error included); the next pass, relaunch or
    /// not, recovers it.
    Unrecovered,
    /// Another operation held it, so the relaunch pass left it untouched;
    /// the next relaunch pass examines it.
    Busy,
}

impl Watched {
    /// A process another operation holds: pending on a relaunch pass.
    fn busy(process: &CalibrationProcess, relaunch: bool) -> Self {
        if relaunch {
            tracing::warn!(process = %process.id, "calibration process busy; recovery waits");
            return Self::Busy;
        }
        Self::Done
    }
}

/// Hold `id`'s claim, as an operation in flight does, until the guard drops
/// (a test makes a relaunch pass meet a busy process).
#[cfg(feature = "test-pacing")]
#[must_use]
pub(super) fn hold_claim_for_test(id: Uuid) -> Option<impl Drop> {
    Claim::take(id)
}

/// The application launch a process uses; tests supply a fake.
#[derive(Clone)]
pub struct ProcessHost {
    pub launcher: Arc<dyn ViewLauncher>,
}

struct Effects<'a> {
    library: &'a Library,
    host: &'a ProcessHost,
}

struct Store<'a>(&'a Library);

impl ProcessStore for Store<'_> {
    async fn save(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError> {
        #[cfg(feature = "test-pacing")]
        super::pacing::refuse_save(process)?;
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
    async fn watch_one(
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
    async fn watch_claimed(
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

    async fn pass(
        &self,
        process: &mut CalibrationProcess,
        host: &ProcessHost,
        keep: bool,
    ) -> Result<(), LibraryError> {
        // Re-read under the claim: the listing may predate a live write.
        self.reread(process).await?;
        let effects = Effects { library: self, host };
        // Every pass repairs the saved step pairs, whichever command left
        // them (Detect now, Retry or a watch): under the claim no operation
        // of this run owns a step, so one still Running was abandoned and a
        // step To do after a Done one runs on (review 11, blocker 1).
        self.recover_one(process, &effects, keep).await?;
        self.detect_running(process, &effects, keep).await
    }

    /// Run Detect when the watch has it Running.
    async fn detect_running(
        &self,
        process: &mut CalibrationProcess,
        effects: &Effects<'_>,
        keep: bool,
    ) -> Result<(), LibraryError> {
        if process.steps.detect.state == StepState::Running {
            super::detect(process, effects, &Store(self), keep, false, &now()).await?;
        }
        Ok(())
    }

    async fn reread(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError> {
        *process = self.catalog().calibration_process(process.id).await?;
        Ok(())
    }

    /// No caller owns a step under the claim: in-flight steps are abandoned
    /// and run on, and so does a step left To do after the step before it
    /// read Done. Every watch pass runs this (review 11, blocker 1).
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
    /// to hand over and Raws to record against while they still hold these bytes.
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

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn refuse_retry(folder: &Path) -> LibraryError {
    LibraryError::InvalidInput(format!(
        "the last Stack left {}; remove it, then retry",
        folder.display()
    ))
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
    async fn launch(&self, process: &CalibrationProcess) -> Result<(), LaunchRefusal> {
        let profile_id = process.profile_id.unwrap_or_default();
        let mut profile = self.library.catalog().profile(profile_id).await?;
        // Held from the evidence check through the launch: only an
        // application evidenced on the file this handle reads is handed the
        // originals, and the launch starts that file.
        let executable = crate::handoff::held(&mut profile).await?.ok_or_else(|| {
            LibraryError::invalid_field(
                "profile",
                "the application's executable is not a readable file at a full path",
            )
        })?;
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
                return Err(
                    LibraryError::invalid_field("raws", "a raw frame's path is not UTF-8").into()
                );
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
        let (prepared, made) = blocking(move || {
            let mut made = Made::default();
            let prepared = prepare_attempt(&created, copies.as_deref(), originals, &mut made);
            Ok((prepared, made))
        })
        .await?;
        let refusal = match prepared {
            Ok(()) if !executable.unchanged() => LibraryError::IdentityConflict(
                "the application changed while it was being checked; stack again".into(),
            )
            .concerning(profile_id),
            Ok(()) => {
                let mut args = profile.launch_args(&output);
                args.extend(inputs);
                let launch = ViewLaunch {
                    profile_id,
                    executable,
                    args,
                    view: folder.clone(),
                    working: folder.clone(),
                };
                match self.host.launcher.launch(&launch) {
                    Ok(()) => return Ok(()),
                    Err(error) => LibraryError::SourceUnavailable(format!(
                        "the application did not start: {error}"
                    ))
                    .concerning(profile_id),
                }
            }
            Err(refusal) => refusal,
        };
        // No application ran: the folder and copies this attempt made are
        // PlateVault's own staging, removed by tracked name (review 11,
        // blocker 6). A failed removal keeps them and needs attention.
        let attempt = NativePath::from_path(&folder);
        let removed = blocking(move || Ok(remove_attempt(&folder, &made))).await?;
        if let Err(error) = removed {
            tracing::error!(%error, "a refused launch left its attempt folder behind");
            // The folder is named on the process before the error returns
            // (review 12, blocker 5).
            return Err(LaunchRefusal {
                error: LibraryError::SourceUnavailable(format!(
                    "{refusal}; PlateVault could not remove the attempt folder it made at {} \
                     ({error}); the process needs attention",
                    attempt
                        .to_path_buf()
                        .map(|path| path.display().to_string())
                        .unwrap_or_default()
                )),
                leftover: Some(attempt),
            });
        }
        Err(refusal.into())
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

    #[allow(clippy::too_many_lines)] // shortcut: one linear install flow, split when a third install mode lands
    async fn import(&self, process: &mut CalibrationProcess) -> Result<NativePath, StepFailure> {
        let detected = process
            .detected
            .as_ref()
            .ok_or_else(|| StepError::new(ProcessReason::ImportFailed, "Detect found no master"))?;
        let source = detected.path.to_path_buf().map_err(step(ProcessReason::ImportFailed))?;
        let expected = detected.sha256.clone();
        let root = calibration_root(self.library, process.id, ProcessReason::ImportFailed).await?;
        let target = if process.import_staging.is_some() || process.import_installed.is_some() {
            // Staging has started: the journaled target is fixed. A changed
            // naming template never moves it, or forgets an install already
            // published there (review 8, blocker 3); a target outside the
            // validated location refuses, the journal unchanged.
            journaled_target(&root, process.import_target.as_ref())?
        } else {
            self.plan_target(process, &root, &source).await?
        };
        let stored = target.clone();
        let staging = process
            .import_staging
            .as_ref()
            .map(NativePath::to_path_buf)
            .transpose()
            .map_err(step(ProcessReason::ImportFailed))?;
        let staged = process.import_staged.clone();
        let installed = process.import_installed.clone();
        let linking = process.import_linking;
        let copy = process.import_copy.clone();
        // A resumed copy may set permission bits and flush its claim, so its
        // worker holds the copy fence from before it starts until the
        // receipt commits: a dropped caller never frees the process for a
        // second recovery while that worker still runs (astro_plan-ih7r5).
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let mut fence = match copy {
            Some(_) => Some(Copying::take(process.id).ok_or_else(|| {
                import_error("another operation on the process is copying its master")
            })?),
            None => None,
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let resume_fence = fence.clone();
        let (resume_root, resume_target) = (root.clone(), target.clone());
        let (resume_staging, resume_staged) = (staging.clone(), staged.clone());
        let resumed = blocking(move || {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let _fence = resume_fence;
            // An outstanding copy claim takes precedence over
            // `installed.or(staged)` (astro_plan-ih7r5).
            if let Some(copy) = copy.as_ref() {
                return Ok(resume_copied(
                    &resume_root,
                    &resume_target,
                    resume_staging.as_deref(),
                    resume_staged.as_ref(),
                    installed.as_ref(),
                    copy,
                    sync_install,
                ));
            }
            Ok(resume_install(
                &resume_root,
                &resume_target,
                resume_staging.as_deref(),
                resume_staged.as_ref(),
                installed.as_ref(),
                linking,
                sync_install,
            ))
        })
        .await
        .map_err(step(ProcessReason::ImportFailed))??;
        // Only a claim the copy goes on with keeps the fence.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !matches!(resumed, Resume::Claim | Resume::Claimed(_)) {
            drop(fence.take());
        }
        let staged = match resumed {
            Resume::Installed(sha256, fingerprint) => {
                drop_stage(staging.as_deref(), staged.as_ref());
                return Ok(Self::installed(process, sha256, fingerprint, &stored));
            }
            Resume::Install(staging, staged) => (staging, staged),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            claim @ (Resume::Claim | Resume::Claimed(_)) => {
                let file = match claim {
                    Resume::Claimed(file) => Some(file),
                    _ => None,
                };
                let (Some(stage_path), Some(stage_fp)) = (staging.clone(), staged.clone()) else {
                    return Err(import_error("a copy install lost its stage record").into());
                };
                let (sha256, fingerprint) = self
                    .finish_copy(
                        process,
                        &root,
                        &target,
                        (stage_path.clone(), stage_fp.clone()),
                        file,
                        fence.take(),
                    )
                    .await?;
                drop_stage(Some(&stage_path), Some(&stage_fp));
                return Ok(Self::installed(process, sha256, fingerprint, &stored));
            }
            Resume::Stage => {
                // Journal the staging name before the file exists (review 8,
                // blocker 4): a stop during the copy leaves a partial the
                // journal names, which a retry refuses rather than copying
                // again beside it.
                let staging = match process.import_staging.as_ref() {
                    Some(staging) if process.import_staged.is_none() => {
                        staging.to_path_buf().map_err(step(ProcessReason::ImportFailed))?
                    }
                    _ => {
                        let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
                        let name =
                            format!(".platevault-import-{}.partial", Uuid::new_v4().simple());
                        folder.join(name)
                    }
                };
                // A new stage forgets every receipt of the attempt before it
                // (review 10, blocker 7), saved before the copy starts.
                if restage(process, &staging) {
                    Store(self.library).save(process).await.map_err(StepFailure::Store)?;
                }
                let (stage_root, stage_source) = (root.clone(), source.clone());
                let staged = blocking(move || {
                    Ok(stage_copy(
                        &stage_root,
                        &stage_source,
                        &staging,
                        expected.as_deref(),
                        &mut |_| {},
                    ))
                })
                .await
                .map_err(step(ProcessReason::ImportFailed))??;
                process.import_staged = Some(staged.1.clone());
                Store(self.library).save(process).await.map_err(StepFailure::Store)?;
                staged
            }
        };
        let (stage_path, stage_fp) = (staged.0.clone(), staged.1.clone());
        let (sha256, fingerprint) = self.place_guarded(process, root, target, staged).await?;
        drop_stage(Some(&stage_path), Some(&stage_fp));
        Ok(Self::installed(process, sha256, fingerprint, &stored))
    }

    async fn register(&self, process: &CalibrationProcess) -> Result<Uuid, StepFailure> {
        let failed = step(ProcessReason::RegisterFailed);
        let stored = process
            .stored
            .as_ref()
            .ok_or_else(|| {
                StepError::new(ProcessReason::RegisterFailed, "Import stored no master")
            })?
            .to_path_buf()
            .map_err(&failed)?;
        let location =
            calibration_root(self.library, process.id, ProcessReason::RegisterFailed).await?;
        let (Some(expected), Some(identity)) =
            (process.stored_sha256.clone(), process.stored_fingerprint.clone())
        else {
            return Err(StepError::new(
                ProcessReason::RegisterFailed,
                "Import recorded no stored bytes for the master",
            )
            .into());
        };
        let relative = stored
            .strip_prefix(&location.path)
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
        let (output, checked) = (output_identity.clone(), location.clone());
        let journaled = identity.clone();
        let (fingerprint, header, sha256, handle) = blocking(move || {
            // The application's output is still the file Detect read and
            // Import copied: its path, identity and bytes (CAL-FR-07).
            // One opened object: fingerprinted by the path that names it,
            // hashed through the handle, and still named by the path after
            // (review 9, blocker 5).
            let opened = fs::File::open(&source).map_err(io("application output"))?;
            let now = InventoryProbe::default().fingerprint(&source)?;
            let now = crate::ObservationFingerprint { content_sha256: None, ..now };
            let hashed = sha256_of_file(&opened).map_err(io("application output"))?;
            if !handle_names(&opened, &source) || !now.equivalent(&output) || hashed != installed {
                return Err(LibraryError::IdentityConflict(format!(
                    "{} is not the master Import copied",
                    source.display()
                )));
            }
            let stored = read_stored(&checked, &read, &journaled, &mut || {})?;
            if stored.2 != installed {
                return Err(LibraryError::IdentityConflict(
                    "the stored master is not the file Import installed".into(),
                ));
            }
            Ok(stored)
        })
        .await
        .map_err(&failed)?;
        let relative = NativePath::from_path(&relative);
        let classification = Rules
            .classify(&header, &relative)
            .filter(|class| {
                class.kind == process.kind
                    && class.master.as_ref().is_some_and(|m| m.basis != MasterBasis::NameOnly)
            })
            .ok_or_else(|| {
                StepError::new(
                    ProcessReason::RegisterFailed,
                    "the stored file is not a master of the process's kind",
                )
            })?;
        let master = StoredMaster {
            location_id: location.location.id,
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
                process_id: Some(process.id),
            },
        };
        // The catalog store failing is not Register failing (review 11,
        // blocker 2); the file checks inside the transaction are.
        let id =
            self.commit_master(process.id, master, location, stored, handle, identity)
                .await
                .map_err(|error| match error {
                    store @ (LibraryError::PersistenceFailure(_)
                    | LibraryError::Conflict { .. }) => StepFailure::Store(store),
                    other => StepFailure::Step(failed(other)),
                })?;
        self.library.match_calibration_after_commit().await;
        Ok(id)
    }
}

impl Effects<'_> {
    /// Register `master` from the stored file `handle` holds. The path still
    /// names that object, checked before waiting for the catalog writer
    /// (review 8, blocker 1) and again inside its transaction, the handle
    /// held open throughout, so a file changed while the writer was busy is
    /// refused (review 9, blocker 5).
    async fn commit_master(
        &self,
        process_id: Uuid,
        master: StoredMaster,
        root: CalibrationRoot,
        stored: PathBuf,
        handle: fs::File,
        identity: crate::ObservationFingerprint,
    ) -> Result<Uuid, LibraryError> {
        let handle = std::sync::Arc::new(handle);
        let (recheck_root, recheck, held, held_identity) =
            (root.clone(), stored.clone(), handle.clone(), identity.clone());
        blocking(move || recheck_stored(&recheck_root, &recheck, &held, &held_identity)).await?;
        #[cfg(feature = "test-pacing")]
        super::pacing::before_register_writer(&stored);
        // One spawned task owns the handle and the transaction, COMMIT
        // included, awaited through its JoinHandle: a cancelled caller drops
        // only the JoinHandle, so the handle stays open until the COMMIT has
        // returned (review 11, blocker 4).
        let catalog = self.library.catalog_shared();
        let owned = tokio::spawn(async move {
            let check = std::sync::Arc::clone(&handle);
            #[cfg(feature = "test-pacing")]
            let committed = stored.clone();
            let in_txn = move || recheck_stored(&root, &stored, &check, &identity);
            let registered = catalog.register_process_master(process_id, &master, in_txn).await;
            #[cfg(feature = "test-pacing")]
            super::pacing::after_register_commit(&committed);
            drop(handle);
            registered
        });
        owned.await.map_err(|error| {
            LibraryError::PersistenceFailure(format!("the Register task did not finish: {error}"))
        })?
    }

    /// The target the naming template gives the master, journaled before
    /// anything is written; only while no staging has started. A resumed
    /// Import touches the target, or its staging file, only while it is the
    /// object this process journaled (review 5, blocker 3); a file already
    /// there that no journal names stays, and so does any unrelated one.
    async fn plan_target(
        &self,
        process: &mut CalibrationProcess,
        root: &CalibrationRoot,
        source: &Path,
    ) -> Result<PathBuf, StepFailure> {
        let header = {
            let path = source.to_path_buf();
            blocking(move || read_header(&path).map_err(LibraryError::MetadataUnreadable))
                .await
                .map_err(step(ProcessReason::ImportFailed))?
        };
        let frame_type = master_type(process.kind);
        // A failed catalog read is a store error, never Import failing
        // (review 12, blocker 1); a refused template is. A test fault joins
        // the real read before the one mapping below.
        let overrides = async {
            #[cfg(feature = "test-pacing")]
            super::pacing::refuse_read(process.id, "naming overrides")?;
            self.library.catalog().naming_overrides().await
        }
        .await
        .map_err(StepFailure::Store)?;
        let resolution = match crate::naming::resolve_with(
            frame_type,
            &overrides,
            &naming_metadata(&header, frame_type),
        )
        .map_err(step(ProcessReason::ImportFailed))?
        {
            crate::naming::Rendered::Named(resolution) => resolution,
            crate::naming::Rendered::Empty { omitted } => {
                return Err(step(ProcessReason::ImportFailed)(LibraryError::InvalidInput(
                    crate::naming::names_no_folder(frame_type, &omitted),
                ))
                .into());
            }
        };
        let mut target = root.path.clone();
        for segment in resolution.relative_path.split('/').filter(|part| !part.is_empty()) {
            target.push(segment);
        }
        let name = source.file_name().map(ToOwned::to_owned).ok_or_else(|| {
            StepError::new(ProcessReason::ImportFailed, "the master names no file")
        })?;
        target.push(name);
        let planned = NativePath::from_path(&target);
        if process.import_target.as_ref() != Some(&planned) {
            let (probe, contained_root) = (target.clone(), root.path.clone());
            // The one NotFound-only probe (review 10, blocker 1): a denied or
            // failed lookup returns before any receipt is written.
            let taken = blocking(move || {
                Ok(present(&probe).and_then(|taken| {
                    if !taken {
                        return Ok(None);
                    }
                    require_contained(&contained_root, &probe).map_err(import_error)?;
                    Ok(Some(probe))
                }))
            })
            .await
            .map_err(step(ProcessReason::ImportFailed))??;
            if let Some(taken) = taken {
                return Err(StepError::new(
                    ProcessReason::NameTaken,
                    format!("{} holds a file this process did not install", taken.display()),
                )
                .into());
            }
            process.import_target = Some(planned);
            process.import_staging = None;
            process.import_staged = None;
            process.import_linking = false;
            process.import_copy = None;
            Store(self.library).save(process).await.map_err(StepFailure::Store)?;
        }
        Ok(target)
    }
    /// Move the stage to `target` with the catalog writer held, only while
    /// the stored process is still this revision, journaling the result in
    /// the same transaction (review 6, blockers 4 and 5); then check the
    /// install. Returns its digest and fingerprint.
    async fn place_guarded(
        &self,
        process: &mut CalibrationProcess,
        root: CalibrationRoot,
        target: PathBuf,
        staged: (PathBuf, crate::ObservationFingerprint),
    ) -> Result<(String, crate::ObservationFingerprint), StepFailure> {
        let (place_root, place_target) = (root.clone(), target.clone());
        // A volume without a no-replace rename first saves the link mark
        // alone (review 2113-3); the link runs in a second transaction.
        for _ in 0..2 {
            let (place_root, place_target) = (place_root.clone(), place_target.clone());
            let staged = staged.clone();
            let (placed, saved) = self
                .library
                .catalog_shared()
                .calibration_process_guarded(process.clone(), move |current| {
                    match place(&place_root, &staged.0, &place_target, &staged.1, current) {
                        Ok(next) => (Ok(()), Some(next)),
                        Err(error) => (Err(error), None),
                    }
                })
                .await
                .map_err(StepFailure::Store)?;
            *process = saved;
            placed?;
            if process.import_installed.is_some() || process.import_copy.is_some() {
                break;
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if process.import_copy.is_some() && process.import_installed.is_none() {
            return self.finish_copy(process, &root, &target, staged, None, None).await;
        }
        let installed = process
            .import_installed
            .clone()
            .ok_or_else(|| import_error("the install was not journaled"))?;
        Ok(blocking(move || Ok(finish_install(&root, &target, &installed)))
            .await
            .map_err(step(ProcessReason::ImportFailed))??)
    }

    /// Install the stage by a copy (astro_plan-ih7r5): claim the target
    /// name in a guarded transaction that journals the claim's identity,
    /// fill the claim through the handle that made it, then journal the
    /// receipt in a second one with that handle still open. `file` is a
    /// claim an earlier run completed and recovery proved. Every thread
    /// and owned task holds the copy fence until it has returned, so a
    /// dropped caller never frees the process for a recovery while bytes
    /// are still being written. Returns the install's digest and
    /// fingerprint, checked as any install is.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn finish_copy(
        &self,
        process: &mut CalibrationProcess,
        root: &CalibrationRoot,
        target: &Path,
        staged: (PathBuf, crate::ObservationFingerprint),
        file: Option<fs::File>,
        fence: Option<Arc<Copying>>,
    ) -> Result<(String, crate::ObservationFingerprint), StepFailure> {
        let fence = match fence {
            Some(fence) => fence,
            None => Copying::take(process.id).ok_or_else(|| {
                import_error("another operation on the process is copying its master")
            })?,
        };
        let catalog = self.library.catalog_shared();
        let (staging, staged_fp) = staged;
        #[cfg(feature = "test-pacing")]
        let stopped = |point: &'static str| {
            if super::pacing::copy_stop(target, point) || super::pacing::take_stopped(target) {
                return Err(StepFailure::Store(LibraryError::PersistenceFailure(format!(
                    "a test stopped the copy at {point}"
                ))));
            }
            Ok(())
        };
        #[allow(clippy::single_match_else)] // the claim arm is the long one
        let file = match file {
            Some(file) => file,
            None => {
                #[cfg(feature = "test-pacing")]
                stopped("marked")?;
                let claim_fence = Arc::clone(&fence);
                let (claim_root, claim_target, claim_staging, claim_staged) =
                    (root.clone(), target.to_path_buf(), staging.clone(), staged_fp.clone());
                let (claimed, saved) = catalog
                    .calibration_process_guarded(process.clone(), move |current| {
                        let _fence = claim_fence;
                        match claim_copy(
                            &claim_root,
                            &claim_staging,
                            &claim_target,
                            &claim_staged,
                            current,
                        ) {
                            Ok((next, file)) => (Ok(file), Some(next)),
                            Err(error) => (Err(error), None),
                        }
                    })
                    .await
                    .map_err(StepFailure::Store)?;
                *process = saved;
                let file = claimed?;
                #[cfg(feature = "test-pacing")]
                stopped("claimed")?;
                let copy = process
                    .import_copy
                    .clone()
                    .ok_or_else(|| import_error("the claim was not journaled"))?;
                let fill_fence = Arc::clone(&fence);
                let (fill_root, fill_target, fill_staging, fill_staged) =
                    (root.clone(), target.to_path_buf(), staging.clone(), staged_fp.clone());
                let filled = blocking(move || {
                    let _fence = fill_fence;
                    Ok(fill_copy(
                        &fill_root,
                        &fill_staging,
                        &fill_target,
                        &fill_staged,
                        &copy,
                        file,
                    ))
                })
                .await
                .map_err(step(ProcessReason::ImportFailed))?;
                #[cfg(feature = "test-pacing")]
                stopped("filled")?;
                filled?
            }
        };
        let (receipt_root, receipt_target, receipt_staged) =
            (root.clone(), target.to_path_buf(), staged_fp);
        let receipt_fence = Arc::clone(&fence);
        // The handle crosses the COMMIT in the owned task's result, so it is
        // open until the receipt is saved.
        let (kept, saved) = catalog
            .calibration_process_guarded(process.clone(), move |current| {
                let _fence = receipt_fence;
                match receipt_copy(&receipt_root, &receipt_target, &receipt_staged, file, current) {
                    Ok((next, file)) => (Ok(file), Some(next)),
                    Err(error) => (Err(error), None),
                }
            })
            .await
            .map_err(StepFailure::Store)?;
        *process = saved;
        drop(kept?);
        let installed = process
            .import_installed
            .clone()
            .ok_or_else(|| import_error("the install was not journaled"))?;
        let (finish_root, finish_target) = (root.clone(), target.to_path_buf());
        let finished =
            blocking(move || Ok(finish_install(&finish_root, &finish_target, &installed)))
                .await
                .map_err(step(ProcessReason::ImportFailed))??;
        drop(fence);
        Ok(finished)
    }

    /// Record the installed master's bytes and identity on the process.
    fn installed(
        process: &mut CalibrationProcess,
        sha256: String,
        fingerprint: crate::ObservationFingerprint,
        stored: &Path,
    ) -> NativePath {
        process.stored_sha256 = Some(sha256);
        process.stored_fingerprint =
            Some(crate::ObservationFingerprint { content_sha256: None, ..fingerprint });
        NativePath::from_path(stored)
    }
}

/// Whether a frame read now as `fingerprint` and `sha256` differs from
/// its `indexed` evidence.
fn changed_since_indexed(
    indexed: &crate::ObservationFingerprint,
    fingerprint: &crate::ObservationFingerprint,
    sha256: &str,
) -> bool {
    indexed.content_sha256.as_ref().is_some_and(|digest| digest != sha256)
        || !fingerprint
            .equivalent(&crate::ObservationFingerprint { content_sha256: None, ..indexed.clone() })
}

/// The journaled install target once staging has started, while it lies
/// below the validated Calibration location by plain path components; any
/// other refuses and leaves the journal as it is (review 8, blocker 3).
fn journaled_target(
    root: &CalibrationRoot,
    journaled: Option<&NativePath>,
) -> Result<PathBuf, StepError> {
    let target = journaled
        .ok_or_else(|| import_error("staging started with no journaled target"))?
        .to_path_buf()
        .map_err(step(ProcessReason::ImportFailed))?;
    let below = target.strip_prefix(&root.path).is_ok_and(|relative| {
        relative.components().count() > 0
            && relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
    });
    if !below {
        return Err(import_error(format!(
            "{} is not below the Calibration location; the journal stays",
            target.display()
        )));
    }
    Ok(target)
}

/// The active Calibration location of process `id`'s step, its folder
/// checked. Reading the locations is a catalog read: its failure is a store
/// error, returned up the call chain, never the step failing as `reason`
/// (review 12, blocker 1). No such location, or a folder that is not it, is
/// the step's failure.
async fn calibration_root(
    library: &Library,
    id: Uuid,
    reason: ProcessReason,
) -> Result<CalibrationRoot, StepFailure> {
    let location = async {
        #[cfg(feature = "test-pacing")]
        super::pacing::refuse_read(
            id,
            if reason == ProcessReason::ImportFailed {
                "import locations"
            } else {
                "register locations"
            },
        )?;
        #[cfg(not(feature = "test-pacing"))]
        let _ = id;
        library.catalog().list_locations().await
    }
    .await
    .map_err(StepFailure::Store)?
    .into_iter()
    .find(|location| {
        location.role == LocationRole::Calibration
            && location.lifecycle == LocationLifecycle::Active
    })
    .ok_or_else(|| StepError::new(reason, "no active Calibration location"))?;
    blocking(move || CalibrationRoot::checked(location))
        .await
        .map_err(|error| step(reason)(error).into())
}

/// The active Calibration location and its folder, which every step that
/// creates, places or registers a file below it checks again: a missing
/// folder, or another folder at its path (an unplugged drive's mount point),
/// receives no file and no catalog entry (review 7, blocker 1).
#[derive(Clone)]
struct CalibrationRoot {
    path: PathBuf,
    location: crate::Location,
}

impl CalibrationRoot {
    /// `location`, while its folder is the registered volume and folder.
    fn checked(location: crate::Location) -> Result<Self, LibraryError> {
        crate::inventory::validate_location_root(&location)?;
        Ok(Self { path: location.path.to_path_buf()?, location })
    }

    /// Refuse unless the folder is still the registered one.
    fn check(&self) -> Result<(), StepError> {
        crate::inventory::validate_location_root(&self.location).map(drop).map_err(|error| {
            import_error(format!("the Calibration location is not its registered folder: {error}"))
        })
    }
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> LibraryError {
    move |error| LibraryError::SourceUnavailable(format!("{what}: {error}"))
}

/// The folder in an attempt's output folder that holds the working copies
/// an application not proven read-only receives.
const WORKING_COPIES: &str = "PlateVault inputs";

/// A file's identity: device and inode on Unix, the volume serial and file
/// index on Windows.
type CopyId = (u64, u64);

/// What one Stack attempt made before its launch: the attempt folder, the
/// working-copies folder, and each copy's name with the identity of the file
/// the attempt created there, recorded as it is created (review 12,
/// blocker 4).
#[derive(Default)]
struct Made {
    folder: bool,
    copies: bool,
    names: Vec<(std::ffi::OsString, CopyId)>,
}

/// The identity of the file `file` holds.
fn copy_id(file: &fs::File) -> std::io::Result<CopyId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(windows)]
    {
        let information = winapi_util::file::information(file)?;
        Ok((information.volume_serial_number(), information.file_index()))
    }
}

/// Create `name` new in the folder `dir` (`O_EXCL`, no link followed) with
/// the source's permission bits `mode`: an entry already there is refused,
/// never replaced, and a private source stays private. Shared by working
/// copies (review 13, blocker 2) and Import stages (review 14).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn create_new_at(
    dir: &rustix::fd::OwnedFd,
    name: &std::ffi::OsStr,
    mode: u32,
) -> std::io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = Mode::from_raw_mode((mode & 0o777) as _);
    let file = fs::File::from(rustix::fs::openat(dir, name, flags, mode)?);
    // The umask only narrows the bits at creation; set them as the source has
    // them, the way `fs::copy` did.
    rustix::fs::fchmod(&file, mode)?;
    Ok(file)
}

/// The identity of the object `path` names, without following a link;
/// `None` once it is gone.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn named_copy_id(path: &Path) -> std::io::Result<Option<CopyId>> {
    #[cfg(windows)]
    let opened = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .and_then(|file| copy_id(&file))
    };
    #[cfg(not(windows))]
    let opened = fs::symlink_metadata(path).map(|metadata| {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    });
    match opened {
        Ok(id) => Ok(Some(id)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn not_ours(name: &std::ffi::OsStr) -> std::io::Error {
    std::io::Error::other(format!(
        "{} is no longer the working copy PlateVault made; it is left in place",
        Path::new(name).display()
    ))
}

/// Make the attempt `folder`, new and empty, and with `copies` the working
/// copies of `originals` in it, each checked against its frozen digest;
/// `made` records each object as it is made.
fn prepare_attempt(
    folder: &Path,
    copies: Option<&Path>,
    originals: Vec<(PathBuf, PathBuf, String)>,
    made: &mut Made,
) -> Result<(), LibraryError> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).map_err(io("output folder"))?;
    }
    // A new, empty folder per attempt: an existing one is refused.
    fs::create_dir(folder).map_err(io("output folder"))?;
    made.folder = true;
    let Some(copies) = copies else { return Ok(()) };
    fs::create_dir(copies).map_err(io("working copies"))?;
    made.copies = true;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let dir = open_dir(rustix::fs::CWD, copies).map_err(io("working copies"))?;
    for (original, copy, sha256) in originals {
        let name = copy
            .file_name()
            .map(ToOwned::to_owned)
            .ok_or_else(|| LibraryError::invalid_field("raws", "a working copy names no file"))?;
        let mut source = fs::File::open(&original).map_err(io("raw frame"))?;
        // Created new in the fresh folder, never over an entry already there,
        // and recorded by identity before it is filled: a partial copy is
        // ours too, a replaced one is not (review 12, blocker 4).
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let created = {
            use std::os::unix::fs::PermissionsExt;
            let bits = source.metadata().map_err(io("raw frame"))?.permissions().mode();
            create_new_at(&dir, &name, bits)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let created = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&copy);
        let mut file = created.map_err(io("working copy"))?;
        made.names.push((name, copy_id(&file).map_err(io("working copy"))?));
        std::io::copy(&mut source, &mut file).map_err(io("working copy"))?;
        if sha256_of_file(&file).map_err(io("working copy"))? != sha256 {
            return Err(LibraryError::IdentityConflict(format!(
                "{} changed while PlateVault copied it for the application",
                original.display()
            )));
        }
    }
    Ok(())
}

/// Remove what a refused attempt made in `folder`, through the folder's own
/// handle, then the folder. Each copy goes only while its entry is still the
/// file the attempt created (review 12, blocker 4); a copy already gone
/// (`NotFound`) is not an error. Another object at a name stays, the other
/// copies still go, and the folder is kept with an error; any other failure
/// stops and keeps the rest.
fn remove_attempt(folder: &Path, made: &Made) -> std::io::Result<()> {
    if !made.folder {
        return Ok(());
    }
    let gone = |result: std::io::Result<()>| match result {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    };
    if made.copies {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{openat, unlinkat, AtFlags, Mode, OFlags, CWD};
            let attempt = open_dir(CWD, folder)?;
            let copies = open_dir(&attempt, WORKING_COPIES)?;
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let mut foreign = None;
            for (name, id) in &made.names {
                // shortcut: the identity check and the unlink are two calls,
                // not one atomic step; a swap between them is not caught.
                // Accepted gap (review 13, blocker 1): a reused inode passes
                // the dev/ino check, but only another program writing into
                // our private UUID folder can place one there.
                let entry = match openat(&copies, name.as_os_str(), flags, Mode::empty()) {
                    Err(rustix::io::Errno::NOENT) => continue,
                    Err(error) => return Err(error.into()),
                    Ok(entry) => fs::File::from(entry),
                };
                if copy_id(&entry)? != *id {
                    foreign = Some(name);
                    continue;
                }
                gone(unlinkat(&copies, name.as_os_str(), AtFlags::empty()).map_err(Into::into))?;
            }
            if let Some(name) = foreign {
                return Err(not_ours(name));
            }
            drop(copies);
            unlinkat(&attempt, WORKING_COPIES, AtFlags::REMOVEDIR)?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let copies = folder.join(WORKING_COPIES);
            let mut foreign = None;
            for (name, id) in &made.names {
                let path = copies.join(name);
                match named_copy_id(&path)? {
                    None => {}
                    Some(named) if named != *id => foreign = Some(name),
                    Some(_) => gone(fs::remove_file(path))?,
                }
            }
            if let Some(name) = foreign {
                return Err(not_ours(name));
            }
            fs::remove_dir(&copies)?;
        }
    }
    #[cfg(test)]
    tests::fail_attempt_removal()?;
    fs::remove_dir(folder)
}

/// A working copy's file name: unique per frame, keeping the extension.
fn working_name(raw: &FrozenRaw) -> Result<String, LibraryError> {
    let path = raw.relative_path.to_path_buf()?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| LibraryError::invalid_field("raws", "a raw frame's name is not UTF-8"))?;
    Ok(format!("{} {name}", raw.asset_id.simple()))
}

/// The catalog criteria inventory groups a set of `kind` by (camera,
/// dimensions, binning, gain, offset; exposure and set temperature for
/// darks; filter and optical train for flats): every one is frozen at Stack,
/// and a master must record the same value, or the same absence (review 5,
/// blocker 1).
fn identity_fields(kind: InputKind) -> &'static [EvidenceField] {
    use EvidenceField::{
        BinningX, BinningY, Camera, Exposure, Filter, FocalLength, Gain, Height, Offset,
        SetTemperature, Telescope, Width,
    };
    match kind {
        InputKind::Bias => &[Camera, Width, Height, BinningX, BinningY, Gain, Offset],
        InputKind::Dark => {
            &[Camera, Width, Height, BinningX, BinningY, Gain, Offset, Exposure, SetTemperature]
        }
        InputKind::Flat => &[
            Camera,
            Width,
            Height,
            BinningX,
            BinningY,
            Gain,
            Offset,
            Filter,
            Telescope,
            FocalLength,
        ],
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

/// A criterion the set does not record: a master must not record it either.
const ABSENT: &str = "";

/// The canonical identity values `metadata` records for `kind`, each
/// criterion present, an unrecorded one as [`ABSENT`].
fn identity(kind: InputKind, metadata: &CaptureMetadata) -> BTreeMap<String, String> {
    let evidence = CaptureEvidence::from_metadata(metadata, &BTreeSet::new(), None, None);
    identity_fields(kind)
        .iter()
        .map(|field| {
            let value = evidence.get(*field).map_or_else(|| ABSENT.to_owned(), |v| v.value.clone());
            (key(*field), value)
        })
        .collect()
}

/// The calibration kind `metadata`'s IMAGETYP names, master token
/// stripped; never the file name (astro_plan-pq6ad, finding 2).
fn header_kind(metadata: &CaptureMetadata) -> Option<InputKind> {
    let image_type = metadata.image_type.as_deref().map(str::trim).filter(|t| !t.is_empty())?;
    InputKind::from_frame_type(calibration_master_detect::parse_frame_type(image_type)?)
}

/// What stands between `process`'s raw frames and the OS Trash: a master
/// registered for them, a header kind, a stack count equal to the frames
/// handed over and every matching value known (astro_plan-pq6ad, findings
/// 1, 2 and 4). A count or unknown value the user may confirm. The other
/// blockers cannot be confirmed away. `NoHandedRaws` clears once Stack
/// freezes a raw frame. `NotRegistered` clears only with a registered
/// master and Raws Done: Raws runs only after Register is done (CAL-FR-27,
/// `specs/068-calibration-inputs/spec.md:106`), so a read between the two
/// saves still reports it. On an already registered process there is no
/// re-Stack, so its raws stay in place.
fn retirement(process: &CalibrationProcess) -> RawsRetirement {
    let block = |block, field, confirmable| RetirementBlocker { block, field, confirmable };
    let handed = u32::try_from(process.raws_frozen.len()).unwrap_or(u32::MAX);
    let detected = process.detected.as_ref();
    let stack_count = detected.and_then(|master| master.stack_count);
    let mut blockers = Vec::new();
    if process.steps.raws.state != StepState::Done || process.master_id.is_none() {
        blockers.push(block(RetirementBlock::NotRegistered, None, false));
    }
    if handed == 0 {
        blockers.push(block(RetirementBlock::NoHandedRaws, None, false));
    }
    if detected.and_then(|master| master.header_kind) != Some(process.kind) {
        blockers.push(block(RetirementBlock::KindNotInHeader, None, false));
    }
    match stack_count {
        None => blockers.push(block(RetirementBlock::CountUnknown, None, true)),
        Some(count) if count != handed => {
            blockers.push(block(RetirementBlock::CountDiffers, None, true));
        }
        Some(_) => {}
    }
    // Detect takes only a master that records the set's values, so a value
    // the set leaves unrecorded is unrecorded on the master too.
    for field in identity_fields(process.kind) {
        if process.set_evidence.get(&key(*field)).is_none_or(|value| value == ABSENT) {
            blockers.push(block(RetirementBlock::ValueUnknown, Some(*field), true));
        }
    }
    RawsRetirement {
        process_id: process.id,
        revision: process.revision,
        handed,
        stack_count,
        blockers,
    }
}

/// The one finished master of `kind` directly in `folder`: settled, its
/// image complete (every pixel byte its header declares is there), and
/// recording every value of the set's frozen `set` evidence (a value it
/// lacks is a mismatch; review 4, blocker 1). Each candidate is read once
/// into a private snapshot whose digest is the one Import installs, and its
/// header and pixels are read from that snapshot. None while no file
/// qualifies; two that qualify are ambiguous and refused. A folder, entry or
/// candidate that cannot be read is an error, so the process needs attention:
/// it is never read as no master, and never leaves one of two possible
/// masters looking like the only one (review 11, blocker 5). Only an entry
/// gone since the listing (`NotFound`), a known non-image, and a file still
/// being written are passed over.
fn settled_master(
    folder: &Path,
    kind: InputKind,
    set: &BTreeMap<String, String>,
) -> Result<Option<DetectedMaster>, LibraryError> {
    let unreadable = |what: &Path, error: &dyn std::fmt::Display| {
        LibraryError::SourceUnavailable(format!(
            "{} cannot be read ({error}); Detect cannot check the output folder and the \
             process needs attention",
            what.display()
        ))
    };
    let entries = fs::read_dir(folder).map_err(|error| unreadable(folder, &error))?;
    let now = SystemTime::now();
    let mut found: Vec<DetectedMaster> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| unreadable(folder, &error))?;
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unreadable(&path, &error)),
        };
        let modified = metadata.modified().map_err(|error| unreadable(&path, &error))?;
        if !metadata.is_file() || now.duration_since(modified).unwrap_or_default() < SETTLED {
            continue;
        }
        let Some(container) = container_of(&path) else { continue };
        let before = InventoryProbe::default()
            .fingerprint(&path)
            .map_err(|error| unreadable(&path, &error))?;
        let (snapshot, sha256) = read_snapshot(&path).map_err(|error| unreadable(&path, &error))?;
        let after = InventoryProbe::default()
            .fingerprint(&path)
            .map_err(|error| unreadable(&path, &error))?;
        if !after.equivalent(&before) {
            continue;
        }
        // A header that cannot be read, like a snapshot, stops selection: it
        // may be the one master beside another (review 12, blocker 2).
        let header = read_header(snapshot.path()).map_err(|error| unreadable(&path, &error))?;
        let relative = NativePath::from_path(Path::new(entry.file_name().as_os_str()));
        let Some(class) = Rules.classify(&header, &relative) else { continue };
        // The name is never master evidence: only a stack count or a master
        // IMAGETYP in the file makes it the set's master (review 5,
        // blocker 2).
        let Some(master) = class.master.filter(|_| class.kind == kind) else { continue };
        if master.basis == MasterBasis::NameOnly {
            continue;
        }
        // A set frozen without every criterion takes no master.
        if identity_fields(kind).iter().any(|field| !set.contains_key(&key(*field))) {
            continue;
        }
        if !complete_image(snapshot.path(), container).map_err(|error| unreadable(&path, &error))? {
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
            header_kind: header_kind(&header),
        });
    }
    if found.len() > 1 {
        return Err(LibraryError::InvalidInput(format!(
            "{} holds {} finished masters of the set's kind; remove all but one; the process \
             needs attention",
            folder.display(),
            found.len()
        )));
    }
    Ok(found.pop())
}

/// Copy `path` once into a private temporary file, hashing the bytes read.
fn read_snapshot(path: &Path) -> std::io::Result<(tempfile::NamedTempFile, String)> {
    let source = fs::File::open(path)?;
    snapshot_of(&source, path).ok_or_else(|| std::io::Error::other("the snapshot read failed"))
}

/// Copy the bytes `source` holds, from its start, into a private temporary
/// file named with `path`'s extension, hashing them as they are read.
fn snapshot_of(mut source: &fs::File, path: &Path) -> Option<(tempfile::NamedTempFile, String)> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, Write};
    let extension = path.extension()?.to_str()?;
    let mut copy = tempfile::Builder::new().suffix(&format!(".{extension}")).tempfile().ok()?;
    source.seek(std::io::SeekFrom::Start(0)).ok()?;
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

/// Whether the file decodes as one whole FITS or XISF image. Truncated or
/// malformed data is an incomplete image (`false`); a failed open or read is
/// an error, never an incomplete image (review 12, blocker 2).
fn complete_image(path: &Path, container: platevault_pixels::Container) -> std::io::Result<bool> {
    let file = fs::File::open(path)?;
    decodes_whole(container, &mut std::io::BufReader::new(file))
}

/// Whether `reader` decodes as one whole image: a read failure is an error;
/// truncated or malformed data reads `false`.
fn decodes_whole(
    container: platevault_pixels::Container,
    reader: &mut dyn std::io::Read,
) -> std::io::Result<bool> {
    use platevault_pixels::PixelError;
    match platevault_pixels::decode::decode(container, reader, &AtomicBool::new(false)) {
        Ok(_) => Ok(true),
        Err(PixelError::Io(error)) if error.kind() != std::io::ErrorKind::UnexpectedEof => {
            Err(error)
        }
        Err(_) => Ok(false),
    }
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

/// Journal a new stage at `staging`: the attempt's earlier per-attempt
/// receipts (staged copy, installed master, stored bytes) are cleared with
/// it, so recovery never takes an obsolete install for this one (review 10,
/// blocker 7). The fixed target stays. Returns whether anything changed.
fn restage(process: &mut CalibrationProcess, staging: &Path) -> bool {
    let before = process.clone();
    process.import_staging = Some(NativePath::from_path(staging));
    process.import_staged = None;
    process.import_installed = None;
    process.import_linking = false;
    process.import_copy = None;
    process.stored = None;
    process.stored_sha256 = None;
    process.stored_fingerprint = None;
    *process != before
}

/// What a resumed Import finds of its journaled install.
enum Resume {
    /// The target is the object this process installed: its digest and
    /// fingerprint.
    Installed(String, crate::ObservationFingerprint),
    /// The journaled staging file is intact and the target is free.
    Install(PathBuf, crate::ObservationFingerprint),
    /// Nothing of this process's is there: stage a new copy.
    Stage,
    /// A copy install is marked and its claim not yet made; the stage is
    /// proved (astro_plan-ih7r5).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Claim,
    /// A copy install's claim is complete, proved through this handle, and
    /// has no receipt yet (astro_plan-ih7r5).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Claimed(fs::File),
}

/// `path` is the very object `staged` journaled: same volume and file ID
/// (a file system without stable IDs proves nothing), size and bytes.
fn same_object(path: &Path, staged: &crate::ObservationFingerprint) -> bool {
    let Ok(now) = InventoryProbe::default().fingerprint(path) else { return false };
    now.identity.file_id.is_some()
        && now.identity == staged.identity
        && now.size_bytes == staged.size_bytes
        && staged.content_sha256.is_some()
        && sha256_of(path) == staged.content_sha256
}

fn import_error(error: impl std::fmt::Display) -> StepError {
    StepError::new(ProcessReason::ImportFailed, error.to_string())
}

/// A handle on `file` the platform can flush: Windows' `FlushFileBuffers`
/// needs write access, so a read-only handle cannot (review 6, blocker 3).
/// It opens the existing file without truncating or creating it. Windows
/// stages carry no read-only attribute (the master's mode is not copied
/// there), so this open succeeds.
#[cfg(windows)]
fn flush_handle(file: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().write(true).open(file)
}

/// The install flush: the verified handle and the name it was verified at.
type SyncInstall = fn(&fs::File, &Path) -> Result<(), StepError>;

/// Flush the verified install `held` (named `file`) and its folder to the
/// volume as the platform allows, and the folder sync custody uses, which
/// Windows skips; an error fails Import (review 5, blocker 9). On Linux and
/// macOS `fsync` works on the read handle itself, so an install that keeps
/// a read-only master's mode is never reopened for write (review 2113-4,
/// blocker B4). Windows flushes through [`flush_handle`].
fn sync_install(held: &fs::File, file: &Path) -> Result<(), StepError> {
    #[cfg(windows)]
    {
        let _ = held;
        let handle = flush_handle(file).map_err(import_error)?;
        fs_pathsafe::sync::sync(&handle).map_err(import_error)?;
    }
    #[cfg(not(windows))]
    fs_pathsafe::sync::sync(held).map_err(import_error)?;
    let folder = file.parent().ok_or_else(|| import_error("no folder"))?;
    crate::custody::transfer::sync_folder(folder).map_err(import_error)
}

/// The state of a journaled install: the target when it is this process's
/// object (synced again before it counts), the staging file when it is, or a
/// new stage. The target is this process's object when it is the journaled
/// install (`installed`) or the journaled stage, renamed with its identity
/// kept; the same bytes under another identity are not. Any other entry at
/// the target is `NameTaken` and left alone. A file at the journaled staging
/// name that is not the journaled stage, including one whose identity was
/// never journaled, refuses: no second copy is made beside it.
///
/// An attempt journaled `linking` (its stage published, or about to be, by a
/// hard link) is recovered only by [`resume_linked`].
fn resume_install(
    root: &CalibrationRoot,
    target: &Path,
    staging: Option<&Path>,
    staged: Option<&crate::ObservationFingerprint>,
    installed: Option<&crate::ObservationFingerprint>,
    linking: bool,
    sync: SyncInstall,
) -> Result<Resume, StepError> {
    if linking {
        return resume_linked(root, target, staging, staged, installed, sync);
    }
    if present(target)? {
        let owned = installed.or(staged);
        let ours = owned.is_some_and(|owned| {
            require_contained(&root.path, target).is_ok() && same_object(target, owned)
        });
        let Some(owned) = owned.filter(|_| ours) else {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds a file this process did not install", target.display()),
            ));
        };
        // The same held-object, digest and root checks a fresh placement
        // ends with, not a by-name reopen (review 9, blocker 3).
        let (sha256, fingerprint) = finish_install_with(root, target, owned, sync)?;
        return Ok(Resume::Installed(sha256, fingerprint));
    }
    match (staging, staged) {
        (Some(staging), Some(staged)) if same_object(staging, staged) => {
            Ok(Resume::Install(staging.to_path_buf(), staged.clone()))
        }
        // A journaled stage that is there but not provably this process's:
        // it stays, and no second full-size copy joins it (review 7,
        // blocker 3). The attempt needs attention.
        (Some(staging), _) if present(staging)? => Err(import_error(format!(
            "{} is left from an earlier attempt and is not the journaled stage; it stays \
             and the attempt needs attention",
            staging.display()
        ))),
        _ => Ok(Resume::Stage),
    }
}

/// Recover an attempt journaled as publishing by a hard link (review 2113-3,
/// conductor ruling on blocker 6). It completes only when the file ID tells
/// a reused number apart and both names are there, readable, and the one
/// journaled object: then the stage's name is that object too, so neither
/// name can be a replacement. Anything else needs review: nothing is
/// touched, and no stage or target is made, whatever names remain. A stop
/// between the mark and the link lands here too, with no target.
fn resume_linked(
    root: &CalibrationRoot,
    target: &Path,
    staging: Option<&Path>,
    staged: Option<&crate::ObservationFingerprint>,
    installed: Option<&crate::ObservationFingerprint>,
    sync: SyncInstall,
) -> Result<Resume, StepError> {
    let proved = match (staging, staged) {
        (Some(staging), Some(staged)) => {
            let owned = installed.unwrap_or(staged);
            tells_reuse_apart(staged.identity.file_id.as_deref())
                && owned.identity == staged.identity
                && require_contained(&root.path, target).is_ok()
                && same_object(staging, staged)
                && same_object(target, owned)
                && names_one_entry(staging, target)
        }
        _ => false,
    };
    if !proved {
        return Err(import_error(format!(
            "{} was being installed by a link, and its names or file ID can't prove it is this \
             install; every file stays and the attempt needs attention",
            target.display()
        )));
    }
    let owned = installed.or(staged).expect("proved above");
    let (sha256, fingerprint) = finish_install_with(root, target, owned, sync)?;
    // The sync and digest read are slow: the stage's name may have gone or
    // been replaced meanwhile. It must still be the verified object, one
    // entry with the target, before the attempt counts; else it needs
    // review and nothing is touched (review 2113-4, blocker B6).
    let (staging, staged) = (staging.expect("proved above"), staged.expect("proved above"));
    let still_linked = names_one_entry(staging, target)
        && InventoryProbe::default().fingerprint(staging).is_ok_and(|now| {
            now.identity == staged.identity && now.size_bytes == staged.size_bytes
        })
        // Both names must still open for reading as the verified object: a
        // mode changed meanwhile leaves the held handle readable but
        // neither name (review 2113-5).
        && opens_as(root, staging, &staged.identity)
        && opens_as(root, target, &staged.identity);
    if !still_linked {
        return Err(import_error(format!(
            "{}'s stage name changed while the link install was verified; every file stays and \
             the attempt needs attention",
            target.display()
        )));
    }
    Ok(Resume::Installed(sha256, fingerprint))
}

/// Whether a fresh read-only open of `path`, not following a link, holds
/// `claim` ([`held_is`], against `path`'s folder opened from `root`).
fn opens_as(root: &CalibrationRoot, path: &Path, claim: &crate::FileIdentity) -> bool {
    let Some(Ok(opened)) = path.parent().map(|folder| InstallFolder::open(root, folder, None))
    else {
        return false;
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{openat, Mode, OFlags, CWD};
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        openat(CWD, path, flags, Mode::empty())
            .is_ok_and(|fd| held_is(&fs::File::from(fd), &opened, claim))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (opened, claim);
        false
    }
}

/// The needs-attention outcome of a copy install: nothing changed, no file
/// made or removed.
fn copy_attention(detail: impl std::fmt::Display) -> StepError {
    import_error(format!("{detail}; every file stays and the attempt needs attention"))
}

/// A read-only handle on `name` in `opened`'s folder, no link followed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_in(opened: &InstallFolder, name: &std::ffi::OsStr) -> std::io::Result<fs::File> {
    use rustix::fs::{openat, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(fs::File::from(openat(&opened.handle, name, flags, Mode::empty())?))
}

/// The stage `name`, opened and proved through its own handle: the journaled
/// volume and file ID, size and, when given, permission bits. Returns the
/// handle whose bytes and permissions are copied (astro_plan-ih7r5, point 4).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn prove_stage(
    opened: &InstallFolder,
    name: &std::ffi::OsStr,
    staged: &crate::ObservationFingerprint,
    mode: Option<u32>,
) -> Result<fs::File, StepError> {
    use std::os::unix::fs::MetadataExt;
    let changed = || copy_attention("the stage is not the journaled one any more");
    let stage = open_in(opened, name).map_err(import_error)?;
    let held = stage.metadata().map_err(import_error)?;
    if !held_is(&stage, opened, &staged.identity)
        || held.len() != staged.size_bytes
        || mode.is_some_and(|mode| held.mode() & 0o7777 != mode)
    {
        return Err(changed());
    }
    Ok(stage)
}

/// Mark the install as a copy: the stage proved through its handle, the
/// target name free, the final permission bits read from that handle. The
/// mark is saved before the claim file exists (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn mark_copy(
    opened: &InstallFolder,
    from: &std::ffi::OsStr,
    to: &std::ffi::OsStr,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
) -> Result<CalibrationProcess, StepError> {
    use std::os::unix::fs::MetadataExt;
    let stage = prove_stage(opened, from, staged, None)?;
    match opened.entry(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", to.to_string_lossy()),
            ));
        }
        Err(error) => return Err(import_error(error)),
    }
    let mode = stage.metadata().map_err(import_error)?.mode() & 0o7777;
    let mut next = current.clone();
    next.import_linking = false;
    next.import_copy = Some(ImportCopy { mode, claimed: None });
    Ok(next)
}

/// The journal still names this install, marked as a copy.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn copy_journal<'a>(
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &'a CalibrationProcess,
) -> Result<&'a ImportCopy, StepError> {
    let journaled = current.import_target.as_ref() == Some(&NativePath::from_path(target))
        && current.import_staging.as_ref() == Some(&NativePath::from_path(staging))
        && current.import_staged.as_ref() == Some(staged);
    match current.import_copy.as_ref() {
        Some(copy) if journaled && staging.parent() == target.parent() => Ok(copy),
        _ => Err(import_error("the journal no longer names this install; the stage stays")),
    }
}

/// Make the claim: an empty private file at the target name, created
/// exclusively, its identity read through the handle that created it and
/// returned in the next journal, which the caller saves in the same
/// transaction (astro_plan-ih7r5, point 1). The stage is proved first; a
/// name already taken is `NameTaken`, untouched. A stop between the create
/// and the commit leaves an unnamed empty file, which recovery treats as
/// needing attention (point 6).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn claim_copy(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
) -> Result<(CalibrationProcess, fs::File), StepError> {
    let copy = copy_journal(staging, target, staged, current)?;
    if copy.claimed.is_some() {
        return Err(import_error("the target is already claimed; recovery decides"));
    }
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let (Some(from), Some(to)) = (staging.file_name(), target.file_name()) else {
        return Err(import_error("no file name"));
    };
    let opened = InstallFolder::open(root, folder, None)?;
    prove_stage(&opened, from, staged, Some(copy.mode))?;
    let file = match opened.create_new(to, 0o600) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", target.display()),
            ));
        }
        Err(error) => return Err(import_error(error)),
    };
    let identity = crate::FileIdentity {
        volume: staged.identity.volume.clone(),
        file_id: held_file_id(&file),
    };
    if !held_is(&file, &opened, &identity) || !handle_names(&file, target) {
        return Err(copy_attention(format!(
            "{} was made, but its file ID can't be read through its own handle",
            target.display()
        )));
    }
    let mut next = current.clone();
    next.import_copy = Some(ImportCopy { mode: copy.mode, claimed: Some(identity) });
    Ok((next, file))
}

/// Copy the proved stage into the claim, through the claim's own handle:
/// bytes hashed as they are read from the stage handle, flushed, read back,
/// then the final permission bits applied with `fchmod` on that handle and
/// flushed again, so no step reopens the target for writing (a `0444`
/// master needs none). Nothing is ever truncated or rewritten by name; a
/// failure leaves the claim as it is (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn fill_copy(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    copy: &ImportCopy,
    claim: fs::File,
) -> Result<fs::File, StepError> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::os::unix::fs::MetadataExt;
    let claimed =
        copy.claimed.as_ref().ok_or_else(|| import_error("the claim was not journaled"))?;
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let from = staging.file_name().ok_or_else(|| import_error("no file name"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let proved = |claim: &fs::File| held_is(claim, &opened, claimed) && handle_names(claim, target);
    if !proved(&claim) {
        return Err(copy_attention(format!(
            "{} is not the claim this install made",
            target.display()
        )));
    }
    let mut stage = prove_stage(&opened, from, staged, Some(copy.mode))?;
    // In userspace, so every byte is hashed (`io::copy` may skip the read).
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut writer = &claim;
    loop {
        let read = match stage.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(import_error(error)),
        };
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read]).map_err(import_error)?;
    }
    let digest = hex::encode(hasher.finalize());
    if staged.content_sha256.as_deref() != Some(digest.as_str()) {
        return Err(copy_attention("the stage's bytes are not the journaled digest"));
    }
    let flush = |claim: &fs::File| fs_pathsafe::sync::sync(claim).map_err(import_error);
    flush(&claim)?;
    let read_back = sha256_of_file(&claim).map_err(import_error)?;
    if read_back != digest || claim.metadata().map_err(import_error)?.len() != staged.size_bytes {
        return Err(copy_attention(format!(
            "{} does not read back as the master",
            target.display()
        )));
    }
    #[cfg(feature = "test-pacing")]
    if super::pacing::copy_stop(target, "written") {
        super::pacing::record_stop(target);
        return Err(import_error("a test stopped the copy"));
    }
    rustix::fs::fchmod(&claim, rustix::fs::Mode::from_raw_mode((copy.mode & 0o7777) as _))
        .map_err(|error| import_error(std::io::Error::from(error)))?;
    if claim.metadata().map_err(import_error)?.mode() & 0o7777 != copy.mode {
        return Err(copy_attention(format!(
            "{} did not take the master's permission bits",
            target.display()
        )));
    }
    flush(&claim)?;
    opened.sync()?;
    if !proved(&claim) {
        return Err(copy_attention(format!("{} was replaced while copied", target.display())));
    }
    Ok(claim)
}

/// The receipt for a complete claim: the claim re-proved through `claim`'s
/// own handle (volume and file ID, name, size, permission bits), then
/// journaled as the install. `claim` is returned so it stays open until the
/// caller's transaction has committed (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn receipt_copy(
    root: &CalibrationRoot,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    claim: fs::File,
    current: &CalibrationProcess,
) -> Result<(CalibrationProcess, fs::File), StepError> {
    use std::os::unix::fs::MetadataExt;
    let copy = current.import_copy.as_ref().filter(|_| {
        current.import_target.as_ref() == Some(&NativePath::from_path(target))
            && current.import_installed.is_none()
    });
    let Some((copy, claimed)) = copy.and_then(|copy| Some((copy, copy.claimed.as_ref()?))) else {
        return Err(import_error("the journal holds no claim for this install"));
    };
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let held = claim.metadata().map_err(import_error)?;
    let not_claim =
        || copy_attention(format!("{} is not the claim this install made", target.display()));
    if !held_is(&claim, &opened, claimed)
        || !handle_names(&claim, target)
        || held.len() != staged.size_bytes
        || held.mode() & 0o7777 != copy.mode
    {
        return Err(not_claim());
    }
    let now = InventoryProbe::default().fingerprint(target).map_err(import_error)?;
    if now.identity != *claimed {
        return Err(not_claim());
    }
    let mut next = current.clone();
    next.import_installed = Some(crate::ObservationFingerprint {
        content_sha256: staged.content_sha256.clone(),
        ..now
    });
    Ok((next, claim))
}

/// Recover an attempt journaled as a copy install (astro_plan-ih7r5). It
/// never writes bytes: it accepts a claim that is already complete, proved
/// through its own handle by volume and file ID and by digest, and finishes
/// its permission bits, receipt and flush. Anything else (a claim that is
/// partial, replaced, or whose file ID can't tell reuse apart; an unnamed
/// empty file left by a stop between create and commit; a missing or
/// changed stage) needs attention, and every file stays. An outstanding
/// claim is decided here, before `installed.or(staged)` is ever read.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn resume_copied(
    root: &CalibrationRoot,
    target: &Path,
    staging: Option<&Path>,
    staged: Option<&crate::ObservationFingerprint>,
    installed: Option<&crate::ObservationFingerprint>,
    copy: &ImportCopy,
    sync: SyncInstall,
) -> Result<Resume, StepError> {
    use std::os::unix::fs::MetadataExt;
    if let Some(installed) = installed {
        if copy.claimed.as_ref() != Some(&installed.identity) {
            return Err(copy_attention(format!(
                "{}'s receipt is not the journaled claim",
                target.display()
            )));
        }
        let (sha256, fingerprint) = finish_install_with(root, target, installed, sync)?;
        return Ok(Resume::Installed(sha256, fingerprint));
    }
    let Some(claimed) = copy.claimed.as_ref() else {
        // Marked, no claim journaled: a file at the target is an orphan of
        // a stop between create and commit, or someone else's.
        let proved = match (staging, staged) {
            (Some(staging), Some(staged)) => same_object(staging, staged),
            _ => false,
        };
        if !proved || present(target)? {
            return Err(copy_attention(format!(
                "{} was being installed by a copy; its stage is not intact or the name is taken",
                target.display()
            )));
        }
        return Ok(Resume::Claim);
    };
    let attention = |why: &str| {
        copy_attention(format!("{} was being installed by a copy: {why}", target.display()))
    };
    let Some(staged) = staged else { return Err(attention("its stage record is gone")) };
    // A file ID is volume-local: the same number on another volume is
    // another file, so no bit of it is touched (review 2240-1, finding 3).
    if claimed.volume != staged.identity.volume {
        return Err(attention("its claim is journaled on another volume"));
    }
    if !tells_reuse_apart(claimed.file_id.as_deref()) {
        return Err(attention("its file ID can't tell a reused number apart"));
    }
    require_contained(&root.path, target).map_err(import_error)?;
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let name = target.file_name().ok_or_else(|| import_error("no file name"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let Ok(handle) = open_in(&opened, name) else { return Err(attention("the claim is gone")) };
    let held = handle.metadata().map_err(import_error)?;
    if !held_is(&handle, &opened, claimed) || !handle_names(&handle, target) {
        return Err(attention("the target is not the claim"));
    }
    if held.len() != staged.size_bytes
        || sha256_of_file(&handle).map_err(import_error)?.as_str()
            != staged.content_sha256.as_deref().unwrap_or_default()
    {
        return Err(attention("the claim is partial or holds other bytes"));
    }
    let mode = held.mode() & 0o7777;
    if mode != copy.mode {
        if mode != 0o600 {
            return Err(attention("the claim has permission bits this install never set"));
        }
        // Through the proven read-only handle: a `0444` master needs no
        // write-open of its target.
        #[cfg(feature = "test-pacing")]
        super::pacing::before_copy_chmod(target);
        rustix::fs::fchmod(&handle, rustix::fs::Mode::from_raw_mode((copy.mode & 0o7777) as _))
            .map_err(|error| import_error(std::io::Error::from(error)))?;
    }
    sync(&handle, target)?;
    if !held_is(&handle, &opened, claimed) || !handle_names(&handle, target) {
        return Err(attention("the target changed while it was checked"));
    }
    Ok(Resume::Claimed(handle))
}

/// A copy install is only made on Linux and macOS.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn resume_copied(
    _: &CalibrationRoot,
    target: &Path,
    _: Option<&Path>,
    _: Option<&crate::ObservationFingerprint>,
    _: Option<&crate::ObservationFingerprint>,
    _: &ImportCopy,
    _: SyncInstall,
) -> Result<Resume, StepError> {
    Err(copy_attention(format!("{} was being installed by a copy", target.display())))
}

/// Whether anything is at `path`. Only `NotFound` reads as absent; any other
/// error (a permission or I/O failure) propagates, so an unreadable receipt
/// never counts as a missing file and nothing is changed (review 9,
/// blocker 3).
fn present(path: &Path) -> Result<bool, StepError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(import_error(format!(
            "{} cannot be read ({error}); the attempt is left as it is",
            path.display()
        ))),
    }
}

/// Copy `source`, only while it holds the `expected` bytes, into the
/// journaled `staging` file, created new in its folder opened from the
/// verified Calibration location ([`InstallFolder`]) and synced; returns its
/// fingerprint with its digest. Nothing is ever deleted here (review 9,
/// blocker 2): a copy that fails keeps its journaled partial, which a retry
/// refuses, so the attempt needs attention instead of a deletion by name. A
/// file already at `staging` (left by a stop before its identity was
/// journaled) is refused, not copied over or beside. `before_create` runs
/// before each folder is made (a test removes or replaces folders there).
fn stage_copy(
    root: &CalibrationRoot,
    source: &Path,
    staging: &Path,
    expected: Option<&str>,
    before_create: &mut dyn FnMut(&Path),
) -> Result<(PathBuf, crate::ObservationFingerprint), StepError> {
    let parent = staging.parent().ok_or_else(|| import_error("no folder"))?;
    let name = staging.file_name().ok_or_else(|| import_error("no file name"))?;
    // The registered folder first, so a missing one is never recreated
    // (review 7, blocker 1), then each folder below it, one at a time,
    // relative to the folder handles already verified (review 9, blocker 1).
    let folder = InstallFolder::open(root, parent, Some(before_create))?;
    // The install proves itself by file ID across a restart, so it lands
    // only on the registered volume, whose IDs registration proved stable
    // (review 7, blocker 3). A volume without stable IDs, such as exFAT,
    // gets no partial copy, now or on a retry (astro_plan-z7hm8).
    let identity = crate::inventory::observe_folder_identity(parent).map_err(import_error)?;
    if !installable(&identity, root) {
        return Err(import_error(format!(
            "{} is on another volume than the Calibration location, or one without stable \
             file IDs; Import installs only on the registered volume",
            parent.display()
        )));
    }
    let mut reader = fs::File::open(source).map_err(import_error)?;
    // The stage takes the master's permission bits before any byte is
    // written: a private master stays private, staged and installed.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        reader.metadata().map_err(import_error)?.permissions().mode()
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let mode = 0;
    let file = match folder.create_new(name, mode) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(import_error(format!(
                "{} is left from an earlier attempt that did not record it; it stays and the \
                 attempt needs attention",
                staging.display()
            )));
        }
        Err(error) => return Err(import_error(error)),
    };
    let failed = |error: StepError| {
        import_error(format!(
            "{}; the partial copy {} stays and the attempt needs attention",
            error.detail,
            staging.display()
        ))
    };
    folder.verify().map_err(failed)?;
    std::io::copy(&mut reader, &mut &file).map_err(import_error).map_err(failed)?;
    fs_pathsafe::sync::sync(&file).map_err(import_error).map_err(failed)?;
    let sha256 = sha256_of_file(&file).map_err(import_error).map_err(failed)?;
    if expected.is_some_and(|expected| expected != sha256) {
        return Err(failed(import_error("the master changed after Detect read it")));
    }
    let fingerprint =
        InventoryProbe::default().fingerprint(staging).map_err(import_error).map_err(failed)?;
    if !handle_names(&file, staging) {
        return Err(failed(import_error(format!(
            "{} was replaced while staged",
            staging.display()
        ))));
    }
    folder.verify().map_err(failed)?;
    Ok((
        staging.to_path_buf(),
        crate::ObservationFingerprint { content_sha256: Some(sha256), ..fingerprint },
    ))
}

/// The install folder below the Calibration location, opened one level at a
/// time from the registered root (review 9, blocker 1). It never makes the
/// root itself: a vanished root leaves the first level nothing to be made in.
///
/// On Linux and macOS each level is a directory handle opened relative to the
/// verified one above it (`mkdirat`/`openat`, no links followed), and the
/// stage and the install are created and renamed relative to the last
/// handle, so a folder swapped at a path afterwards receives no write. On
/// Windows the same holds through folder handles
/// ([`fs_dir_handle_windows::Dir`]: `NtCreateFile` with `RootDirectory`,
/// `FileRenameInformation` without replace; astro_plan-9nzb3). On other platforms
/// each level's `(volume, file ID)` is recorded after it is made and checked
/// again immediately before and after every write; anything that differs
/// refuses. shortcut: that leaves a race between the check and the write on
/// those platforms (a folder swapped in that gap), accepted until a
/// supported target needs it.
///
/// Nothing made here is removed again: a refusal leaves any folder it made.
struct InstallFolder {
    /// Each level from the root down, with the identity it was opened as.
    chain: Vec<(PathBuf, crate::FileIdentity)>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    handle: rustix::fd::OwnedFd,
    /// The last level's folder handle; entries are made relative to it.
    #[cfg(windows)]
    handle: fs_dir_handle_windows::Dir,
    /// The device the registered root's handle is on.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    root_dev: rustix::fs::Dev,
}

impl InstallFolder {
    /// Open `folder` below `root`; with `create`, make each missing level
    /// (calling the hook with its path first).
    fn open(
        root: &CalibrationRoot,
        folder: &Path,
        mut create: Option<&mut dyn FnMut(&Path)>,
    ) -> Result<Self, StepError> {
        let relative = folder.strip_prefix(&root.path).map_err(|_| {
            import_error(format!("{} is not below the Calibration location", folder.display()))
        })?;
        root.check()?;
        let identity =
            crate::inventory::observe_folder_identity(&root.path).map_err(import_error)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let handle = open_dir(rustix::fs::CWD, &root.path).map_err(import_error)?;
        #[cfg(windows)]
        let handle = fs_dir_handle_windows::Dir::open(&root.path).map_err(import_error)?;
        let mut this = Self {
            chain: vec![(root.path.clone(), identity)],
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            root_dev: rustix::fs::fstat(&handle)
                .map_err(|error| import_error(std::io::Error::from(error)))?
                .st_dev,
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            handle,
        };
        // The handle is the folder the check validated.
        this.verify()?;
        root.check()?;
        let mut current = root.path.clone();
        for part in relative.components() {
            let std::path::Component::Normal(part) = part else {
                return Err(import_error(format!("{} is not a plain path", folder.display())));
            };
            current.push(part);
            if let Some(hook) = create.as_mut() {
                hook(&current);
            }
            root.check()?;
            this.verify()?;
            if create.is_some() {
                // The folder the new one goes in is on the registered volume
                // with stable IDs, checked on the opened handle before each
                // mkdirat (review 10, blocker 5). The parent is synced after
                // every mkdirat, on EEXIST too, so a retry after a failed or
                // interrupted sync performs it before anything is published
                // (review 11, blocker 3).
                this.on_registered_volume(root)?;
                this.make(part, &current)?;
                this.sync()?;
            }
            this.descend(part, &current)?;
            root.check()?;
            this.verify()?;
        }
        Ok(this)
    }

    /// Refuse unless every level still names the object it was opened as.
    fn verify(&self) -> Result<(), StepError> {
        for (path, identity) in &self.chain {
            let now = crate::inventory::observe_folder_identity(path);
            if now.as_ref().ok() != Some(identity) {
                return Err(import_error(format!(
                    "{} is not the folder Import opened; it leads outside the Calibration location",
                    path.display()
                )));
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{fstat, statat, AtFlags, CWD};
            let os = |error: rustix::io::Errno| import_error(std::io::Error::from(error));
            let held = fstat(&self.handle).map_err(os)?;
            let (path, _) = self.chain.last().expect("the root is always there");
            let named = statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW).map_err(os)?;
            let same = held.st_dev == named.st_dev && held.st_ino == named.st_ino;
            if !same {
                return Err(import_error(format!(
                    "{} is not the folder Import opened",
                    path.display()
                )));
            }
        }
        #[cfg(windows)]
        {
            let (path, _) = self.chain.last().expect("the root is always there");
            if !handle_names(self.handle.as_file(), path) {
                return Err(import_error(format!(
                    "{} is not the folder Import opened",
                    path.display()
                )));
            }
        }
        Ok(())
    }

    /// Refuse unless this level is on the registered volume, with stable
    /// file IDs: its recorded identity, and on Linux and macOS the device of
    /// the opened handle itself.
    fn on_registered_volume(&self, root: &CalibrationRoot) -> Result<(), StepError> {
        let (path, identity) = self.chain.last().expect("the root is always there");
        #[cfg(test)]
        let identity = &tests::seen_level(path, identity);
        let mut same = installable(identity, root);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let held = rustix::fs::fstat(&self.handle)
                .map_err(|error| import_error(std::io::Error::from(error)))?;
            same &= held.st_dev == self.root_dev;
        }
        if !same {
            return Err(import_error(format!(
                "{} is on another volume than the Calibration location, or one without stable \
                 file IDs; Import makes no folder there",
                path.display()
            )));
        }
        Ok(())
    }

    /// Flush this folder, so a name just made in it survives a power loss.
    fn sync(&self) -> Result<(), StepError> {
        #[cfg(test)]
        tests::count_folder_sync()?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let synced = rustix::fs::fsync(&self.handle).map_err(std::io::Error::from);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let synced = crate::custody::transfer::sync_folder(
            &self.chain.last().expect("the root is always there").0,
        );
        synced.map_err(import_error)
    }

    /// Make `part` in this folder, unless it is already there.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn make(&self, part: &std::ffi::OsStr, _: &Path) -> Result<(), StepError> {
        match rustix::fs::mkdirat(&self.handle, part, rustix::fs::Mode::from_raw_mode(0o777)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => Ok(()),
            Err(error) => Err(import_error(std::io::Error::from(error))),
        }
    }

    #[cfg(windows)]
    fn make(&self, part: &std::ffi::OsStr, _: &Path) -> Result<(), StepError> {
        match self.handle.create_dir(part) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(import_error(error)),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn make(&self, _: &std::ffi::OsStr, path: &Path) -> Result<(), StepError> {
        match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(import_error(error)),
        }
    }

    fn descend(&mut self, part: &std::ffi::OsStr, path: &Path) -> Result<(), StepError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.handle = open_dir(&self.handle, part).map_err(import_error)?;
        }
        #[cfg(windows)]
        {
            self.handle = self.handle.open_dir(part).map_err(import_error)?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let _ = part;
        let identity = crate::inventory::observe_folder_identity(path).map_err(import_error)?;
        self.chain.push((path.to_path_buf(), identity));
        Ok(())
    }

    /// Create `name` new in this folder, for reading and writing, with the
    /// source's permission bits `mode` on Linux and macOS.
    fn create_new(&self, name: &std::ffi::OsStr, mode: u32) -> std::io::Result<fs::File> {
        self.verify().map_err(|error| std::io::Error::other(error.detail))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let file = create_new_at(&self.handle, name, mode)?;
        #[cfg(windows)]
        let file = {
            let _ = mode;
            self.handle.create_file(name)?
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let file = {
            let _ = mode;
            let (path, _) = self.chain.last().expect("the root is always there");
            fs::OpenOptions::new().read(true).write(true).create_new(true).open(path.join(name))?
        };
        Ok(file)
    }

    /// The identity of the entry `name` in this folder, read relative to the
    /// opened folder on Linux and macOS, no link followed.
    fn entry(&self, name: &std::ffi::OsStr) -> std::io::Result<impl PartialEq> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let id = {
            use rustix::fs::{statat, AtFlags};
            let stat = statat(&self.handle, name, AtFlags::SYMLINK_NOFOLLOW)?;
            (stat.st_dev, stat.st_ino)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let id = {
            let (path, _) = self.chain.last().expect("the root is always there");
            InventoryProbe::default()
                .fingerprint(&path.join(name))
                .map_err(|error| std::io::Error::other(error.to_string()))?
                .identity
        };
        Ok(id)
    }

    /// Rename `from` to `to` in this folder, never replacing an entry; the
    /// renamed object keeps its identity. With `link`, a hard link publishes
    /// it instead, on Linux and macOS only. Without `link`, a volume that has
    /// no no-replace rename but may link answers `WouldBlock`: the caller
    /// saves its link mark, then calls again with `link` (review 2113-3). On
    /// Windows the rename moves the object of the handle it opened on `from`,
    /// and only when that handle is the journaled `staged` identity
    /// ([`held_is`]); otherwise `InvalidData`, nothing renamed (review 2279-2,
    /// finding 3). Elsewhere no call renames by handle: the caller checks
    /// `from` by name before and `to` after.
    fn rename_noreplace(
        &self,
        from: &std::ffi::OsStr,
        to: &std::ffi::OsStr,
        link: bool,
        staged: &crate::FileIdentity,
    ) -> std::io::Result<()> {
        self.verify().map_err(|error| std::io::Error::other(error.detail))?;
        #[cfg(test)]
        let lacks = tests::volume_lacks();
        #[cfg(all(not(test), feature = "test-pacing"))]
        let lacks = super::pacing::volume_lacks(&self.chain.last().expect("the root is there").0);
        #[cfg(all(not(test), not(feature = "test-pacing")))]
        let lacks = 0_u8;
        let unsupported = || {
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "this volume has neither a no-replace rename nor hard links",
            )
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{linkat, renameat_with, AtFlags, RenameFlags};
            use rustix::io::Errno;
            let _ = staged;
            let renamed = if link || lacks >= 1 {
                Err(Errno::INVAL)
            } else {
                renameat_with(&self.handle, from, &self.handle, to, RenameFlags::NOREPLACE)
            };
            match renamed {
                Ok(()) => return Ok(()),
                // macOS has both ENOTSUP and EOPNOTSUPP; Linux one value.
                Err(errno)
                    if [Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS]
                        .contains(&errno) => {}
                Err(error) => return Err(error.into()),
            }
            if lacks >= 2 {
                return Err(unsupported());
            }
            if !link {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "the link mark must be saved before a link publishes",
                ));
            }
            // A hard link refuses a taken name atomically and keeps the
            // stage's identity, so the journal still names the install
            // (astro_plan-z7hm8). A volume without links either refuses as
            // before: no copy is made in its place.
            match linkat(&self.handle, from, &self.handle, to, AtFlags::empty()) {
                Ok(()) => {}
                Err(errno)
                    if [Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS, Errno::PERM]
                        .contains(&errno) =>
                {
                    return Err(unsupported());
                }
                Err(error) => return Err(error.into()),
            }
            // The stage's name stays: no call removes a name only while it
            // names this object, so removing it could take a replacement
            // (review 2113-1, blocker 3). [`drop_stage`] logs the leftover.
        }
        #[cfg(windows)]
        {
            if lacks >= 2 || link {
                return Err(unsupported());
            }
            self.handle.rename_noreplace_checked(from, to, |file| held_is(file, self, staged))?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            if lacks >= 2 || link {
                return Err(unsupported());
            }
            let _ = staged;
            let (path, _) = self.chain.last().expect("the root is always there");
            crate::custody::transfer::rename_keeping_identity(&path.join(from), &path.join(to))?;
        }
        Ok(())
    }
}

/// A directory handle on `path` relative to `at`, following no link.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_dir<Fd: rustix::fd::AsFd, P: rustix::path::Arg>(
    at: Fd,
    path: P,
) -> std::io::Result<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::openat(at, path, flags, Mode::empty())?)
}

/// Move the journaled staging file to `target` without replacing anything
/// ([`crate::custody::transfer::move_noreplace`]), and return `current` with
/// the object now at `target` journaled as its install. It runs with the
/// catalog writer held on `current`'s revision ([`Catalog`]'s
/// `calibration_process_guarded`), and first re-checks that the journal still
/// names this staging file for `target`, that both lie below the Calibration
/// location, and that the staging file is still the journaled object (review
/// 6, blocker 5). A changed stage stays where it is. An entry that appeared
/// at `target` is `NameTaken`, untouched. On a volume without a no-replace
/// rename it returns `current` with only the link mark set and no install:
/// the caller saves that, then calls again to link (review 2113-3).
///
/// [`Catalog`]: persistence_library::Catalog
fn place(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
) -> Result<CalibrationProcess, StepError> {
    place_with(root, staging, target, staged, current, &mut || {})
}

/// [`place`], running `before_rename` between the last check of the stage
/// and its publication (a test replaces the stage there).
fn place_with(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    current: &CalibrationProcess,
    before_rename: &mut dyn FnMut(),
) -> Result<CalibrationProcess, StepError> {
    let journaled = current.import_target.as_ref() == Some(&NativePath::from_path(target))
        && current.import_staging.as_ref() == Some(&NativePath::from_path(staging))
        && current.import_staged.as_ref() == Some(staged);
    if !journaled {
        return Err(import_error("the journal no longer names this install; the stage stays"));
    }
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    if staging.parent() != Some(folder) {
        return Err(import_error("the stage is not in the install folder; it stays"));
    }
    let (Some(from), Some(to)) = (staging.file_name(), target.file_name()) else {
        return Err(import_error("no file name"));
    };
    // The folder opened again from the verified root; the rename happens
    // relative to it (review 9, blocker 1).
    let opened = InstallFolder::open(root, folder, None)?;
    require_contained(&root.path, staging).map_err(import_error)?;
    // The entry the folder handle names, pinned before the stage is proved
    // and checked again right before the rename: placement publishes only
    // the entry it staged (review 10, blocker 6). On Windows the rename
    // itself moves the object of a handle checked against the journaled
    // identity (review 2279-2, finding 3). shortcut: Linux and macOS have no
    // rename by handle, so there an entry swapped between that last check
    // and the rename itself is caught only after it (the identity check
    // below); upgrade if such a call becomes available.
    let changed = || {
        import_error(format!(
            "{} changed before publication; it stays and the attempt needs attention",
            staging.display()
        ))
    };
    let pinned = opened.entry(from).map_err(import_error)?;
    if !same_object(staging, staged) {
        return Err(import_error(format!(
            "{} is not the staged master any more; it stays",
            staging.display()
        )));
    }
    if opened.entry(from).map_err(import_error)? != pinned {
        return Err(changed());
    }
    before_rename();
    opened.verify()?;
    if opened.entry(from).ok().as_ref() != Some(&pinned) {
        return Err(changed());
    }
    // A rename keeps the staged identity, which the journal recorded before
    // the move: a stop before the catalog commits still finds this object at
    // the target as its own (review 7, blocker 2). A hard link, where the
    // volume has no no-replace rename, keeps it too. A volume that could only
    // publish a copy, with an identity known only after it appears, refuses.
    match opened.rename_noreplace(from, to, current.import_linking, &staged.identity) {
        Ok(()) => {}
        // The handle Windows renames by is not the journaled stage: nothing
        // was renamed (review 2279-2, finding 3).
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Err(changed()),
        // No no-replace rename: save the link mark alone first, so a resumed
        // Import knows a link may publish this stage (review 2113-3). The
        // stage stays untouched until the next transaction links it.
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            let mut next = current.clone();
            next.import_linking = true;
            return Ok(next);
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", target.display()),
            ));
        }
        // Neither a no-replace rename nor a hard link: the stage is
        // installed by a copy, journaled before any byte is written
        // (astro_plan-ih7r5). Windows never gets here: its move is a
        // no-replace publish.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            return mark_copy(&opened, from, to, staged, current);
        }
        Err(error) => return Err(import_error(error)),
    }
    opened.verify()?;
    if opened.entry(to).ok().as_ref() != Some(&pinned) {
        return Err(import_error(format!(
            "{} is not the entry the install staged; it stays and the attempt needs attention",
            target.display()
        )));
    }
    let expected = staged.identity.clone();
    let now = InventoryProbe::default().fingerprint(target).map_err(import_error)?;
    if now.identity != expected {
        return Err(import_error(format!(
            "{} is not the object the install put there",
            target.display()
        )));
    }
    let mut next = current.clone();
    next.import_installed = Some(crate::ObservationFingerprint {
        content_sha256: staged.content_sha256.clone(),
        ..now
    });
    Ok(next)
}

/// The journaled stage's name after a linked install: it stays,
/// because no call removes a name only while it names one object, so a
/// removal could take a file that replaced the stage (review 2113-1, blocker
/// 3). The leftover holds the master's bytes and is logged for clearing.
fn drop_stage(staging: Option<&Path>, staged: Option<&crate::ObservationFingerprint>) {
    if let (Some(staging), Some(_)) = (staging, staged) {
        if fs::symlink_metadata(staging).is_ok() {
            tracing::info!(
                stage = %staging.display(),
                "the Import stage's name stays beside the install; clear it by hand"
            );
        }
    }
}

/// Whether the stable file ID `id` tells an entry made under a reused
/// number apart from the one recorded: on Unix only with the kernel file
/// handle part, whose inode generation changes on reuse
/// ([`crate::FileIdentity::unix_file_id`]); an NTFS file index carries a
/// reuse sequence.
fn tells_reuse_apart(id: Option<&str>) -> bool {
    #[cfg(unix)]
    {
        id.is_some_and(|id| id.contains(':'))
    }
    #[cfg(not(unix))]
    {
        id.is_some()
    }
}

/// The stable file ID of the object `file` holds open, read through that
/// handle itself: on Unix its inode number and, on Linux, the kernel file
/// handle read from it; on Windows its file index. `None` when it can't be
/// read.
fn held_file_id(file: &fs::File) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        #[cfg(test)]
        if crate::inventory::reads_inode_only() {
            return Some(crate::FileIdentity::unix_file_id(1, None));
        }
        let inode = file.metadata().ok()?.ino();
        let kernel = fs_file_handle_linux::of_file(file).ok()?;
        Some(crate::FileIdentity::unix_file_id(inode, kernel.as_deref()))
    }
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(file).ok()?;
        Some(format!("{:016X}", info.file_index()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        None
    }
}

/// Whether `a` and `b` name one entry now, as a hard link does: on Unix by
/// device and inode. Elsewhere Import makes no link, so never.
fn names_one_entry(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(a), Ok(b)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
            return false;
        };
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

/// Whether the object `file` holds is `claim`, read through that handle
/// alone (review 2113-2, blocker 4). A file ID is volume-local, so the volume
/// comes from the handle too, never from a path lookup: on Linux and macOS
/// its device is the device of the verified root's handle in `opened`, on
/// Windows its volume serial is the claim's volume. Its file ID
/// ([`held_file_id`]) is the claim's.
fn held_is(file: &fs::File, opened: &InstallFolder, claim: &crate::FileIdentity) -> bool {
    let same_id = claim.file_id.is_some() && held_file_id(file) == claim.file_id;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        same_id && rustix::fs::fstat(file).is_ok_and(|held| held.st_dev == opened.root_dev)
    }
    #[cfg(windows)]
    {
        let _ = opened;
        // The spelling the volume probe records for a serial.
        same_id
            && winapi_util::file::information(file).is_ok_and(|info| {
                Some(format!("{:08X}", info.volume_serial_number())) == claim.volume.stable_id
            })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (opened, same_id);
        false
    }
}

/// The placed install's last checks, on the journaled object itself: below
/// the registered Calibration location, the `installed` identity before and
/// after its bytes are read through one handle, flushed with its folder, and
/// holding the master's bytes (review 7, blocker 4). The opened handle's own
/// volume and file ID are the journaled ones ([`held_is`]). Returns its
/// digest and the journaled identity, which Register then holds the file to.
fn finish_install(
    root: &CalibrationRoot,
    target: &Path,
    installed: &crate::ObservationFingerprint,
) -> Result<(String, crate::ObservationFingerprint), StepError> {
    finish_install_with(root, target, installed, sync_install)
}

/// [`finish_install`] with the flush `sync` (a test fails it).
fn finish_install_with(
    root: &CalibrationRoot,
    target: &Path,
    installed: &crate::ObservationFingerprint,
    sync: SyncInstall,
) -> Result<(String, crate::ObservationFingerprint), StepError> {
    root.check()?;
    require_contained(&root.path, target).map_err(import_error)?;
    let folder = target.parent().ok_or_else(|| import_error("no folder"))?;
    let opened = InstallFolder::open(root, folder, None)?;
    let is_installed = || {
        InventoryProbe::default().fingerprint(target).is_ok_and(|now| {
            now.identity.file_id.is_some()
                && now.identity == installed.identity
                && now.size_bytes == installed.size_bytes
        })
    };
    let not_installed =
        || import_error(format!("{} is not the object this process installed", target.display()));
    if !is_installed() {
        return Err(not_installed());
    }
    let handle = fs::File::open(target).map_err(import_error)?;
    if !held_is(&handle, &opened, &installed.identity) {
        return Err(not_installed());
    }
    sync(&handle, target)?;
    let sha256 = sha256_of_file(&handle).map_err(import_error)?;
    opened.verify()?;
    if !is_installed()
        || !handle_names(&handle, target)
        || !held_is(&handle, &opened, &installed.identity)
    {
        return Err(not_installed());
    }
    if installed.content_sha256.as_deref() != Some(sha256.as_str()) {
        return Err(import_error(format!("{} does not hold the master's bytes", target.display())));
    }
    Ok((sha256, installed.clone()))
}

/// Whether a folder observed as `folder` can hold an install: on the
/// registered volume, with a stable file ID (review 7, blocker 3).
fn installable(folder: &crate::FileIdentity, root: &CalibrationRoot) -> bool {
    folder.volume == root.location.identity.volume && folder.file_id.is_some()
}

/// The SHA-256 of the bytes `file` holds, read from its start.
fn sha256_of_file(mut file: &fs::File) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek};
    file.seek(std::io::SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
    }
}

/// Whether `path` still names the file `handle` holds: on Unix by device and
/// inode, on Windows by the volume serial and file index of both handles.
fn handle_names(handle: &fs::File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(held), Ok(named)) = (handle.metadata(), fs::symlink_metadata(path)) else {
            return false;
        };
        held.dev() == named.dev() && held.ino() == named.ino()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let Ok(named) = fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        else {
            return false;
        };
        let (Ok(held), Ok(named)) =
            (winapi_util::file::information(handle), winapi_util::file::information(&named))
        else {
            return false;
        };
        held.volume_serial_number() == named.volume_serial_number()
            && held.file_index() == named.file_index()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (handle, path);
        false
    }
}

/// `path` names the object `handle` holds, and that object is the journaled
/// `identity`; returns the path's fingerprint.
fn stored_identity(
    path: &Path,
    handle: &fs::File,
    identity: &crate::ObservationFingerprint,
) -> Result<crate::ObservationFingerprint, LibraryError> {
    let now = InventoryProbe::default().fingerprint(path)?;
    let bare = crate::ObservationFingerprint { content_sha256: None, ..now.clone() };
    if !handle_names(handle, path) || !bare.equivalent(identity) {
        return Err(LibraryError::IdentityConflict(format!(
            "{} is not the file Import installed",
            path.display()
        )));
    }
    Ok(now)
}

/// The last check before Register's catalog write: the Calibration folder is
/// the registered one and `path` still names the object `handle` holds, the
/// journaled `identity`.
fn recheck_stored(
    root: &CalibrationRoot,
    path: &Path,
    handle: &fs::File,
    identity: &crate::ObservationFingerprint,
) -> Result<(), LibraryError> {
    crate::inventory::validate_location_root(&root.location)?;
    require_contained(&root.path, path)?;
    stored_identity(path, handle, identity).map(drop)
}

/// The stored master's fingerprint, header and digest, all from one opened
/// object (review 8, blocker 1): the path names that object, the journaled
/// `identity`, before and after its bytes are read, and the header is read
/// from a private copy of those same bytes. `between` runs after the first
/// check (a test replaces the file there). Returns the handle too, so the
/// caller checks the path against it again before it writes.
fn read_stored(
    root: &CalibrationRoot,
    path: &Path,
    identity: &crate::ObservationFingerprint,
    between: &mut dyn FnMut(),
) -> Result<(crate::ObservationFingerprint, CaptureMetadata, String, fs::File), LibraryError> {
    crate::inventory::validate_location_root(&root.location)?;
    require_contained(&root.path, path)?;
    let handle = fs::File::open(path).map_err(io("stored master"))?;
    let before = stored_identity(path, &handle, identity)?;
    between();
    let (copy, sha256) = snapshot_of(&handle, path)
        .ok_or_else(|| LibraryError::SourceUnavailable("the master is unreadable".into()))?;
    let after = stored_identity(path, &handle, identity)?;
    if after != before {
        return Err(LibraryError::IdentityConflict(format!(
            "{} changed while Register read it",
            path.display()
        )));
    }
    let header = read_header(copy.path()).map_err(LibraryError::MetadataUnreadable)?;
    Ok((after, header, sha256, handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    thread_local! {
        /// A folder this thread's checks see on another volume, as a mount
        /// below the Calibration location would be.
        static FOREIGN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        static FOLDER_SYNCS: Cell<usize> = const { Cell::new(0) };
        /// Folder syncs still to fail on this thread.
        static FAIL_SYNCS: Cell<usize> = const { Cell::new(0) };
    }

    /// The identity a level's volume check sees (`FOREIGN` reads as another
    /// volume).
    pub(super) fn seen_level(path: &Path, identity: &crate::FileIdentity) -> crate::FileIdentity {
        let mut seen = identity.clone();
        if FOREIGN.with_borrow(|foreign| foreign.as_deref() == Some(path)) {
            seen.volume.stable_id = Some("ANOTHER-VOLUME".into());
        }
        seen
    }

    thread_local! {
        static FAIL_REMOVAL: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn fail_attempt_removal() -> std::io::Result<()> {
        if FAIL_REMOVAL.replace(false) {
            return Err(std::io::Error::other("a test failed the removal"));
        }
        Ok(())
    }

    pub(super) fn count_folder_sync() -> Result<(), StepError> {
        if FAIL_SYNCS.get() > 0 {
            FAIL_SYNCS.set(FAIL_SYNCS.get() - 1);
            return Err(import_error("a test failed the folder sync"));
        }
        FOLDER_SYNCS.set(FOLDER_SYNCS.get() + 1);
        Ok(())
    }

    /// `folder` as a registered Calibration location.
    fn root_at(folder: &Path) -> CalibrationRoot {
        let identity = crate::inventory::observe_folder_identity(folder).unwrap();
        CalibrationRoot {
            path: folder.to_path_buf(),
            location: crate::Location {
                id: Uuid::new_v4(),
                name: "Calibration".into(),
                path: NativePath::from_path(folder),
                role: LocationRole::Calibration,
                identity,
                decision_revision: 1,
                availability: Availability::Available,
                free_bytes: None,
                used_bytes: None,
                low_space: None,
                last_observed_at: None,
                lifecycle: LocationLifecycle::Active,
                volume_kind: crate::VolumeKind::Local,
            },
        }
    }

    /// Stage `source` for `target` under a fresh journaled staging name.
    fn stage(
        root: &CalibrationRoot,
        source: &Path,
        target: &Path,
        expected: Option<&str>,
    ) -> Result<(PathBuf, crate::ObservationFingerprint), StepError> {
        let staging = target
            .parent()
            .unwrap()
            .join(format!(".platevault-import-{}.partial", Uuid::new_v4().simple()));
        stage_copy(root, source, &staging, expected, &mut |_| {})
    }

    /// The process journal an install of `staging` at `target` runs under.
    fn journaled(
        target: &Path,
        staging: &Path,
        staged: &crate::ObservationFingerprint,
    ) -> CalibrationProcess {
        let mut process = CalibrationProcess::awaiting_stack(Uuid::new_v4(), InputKind::Dark, "t");
        process.import_target = Some(NativePath::from_path(target));
        process.import_staging = Some(NativePath::from_path(staging));
        process.import_staged = Some(staged.clone());
        process
    }

    fn staged_master(folder: &Path) -> (PathBuf, PathBuf, crate::ObservationFingerprint) {
        let (source, target) = (folder.join("source.fits"), folder.join("Masters/master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let (staging, staged) = stage(&root_at(folder), &source, &target, None).unwrap();
        let placed = place(
            &root_at(folder),
            &staging,
            &target,
            &staged,
            &journaled(&target, &staging, &staged),
        )
        .unwrap();
        finish_install(&root_at(folder), &target, placed.import_installed.as_ref().unwrap())
            .unwrap();
        (source, target, staged)
    }

    /// Review 5, blocker 9: a resumed Import counts its own install only
    /// once the install's sync succeeds again; a failed sync fails Import.
    #[test]
    fn a_resumed_install_counts_only_after_its_sync() {
        let temp = tempfile::tempdir().unwrap();
        let (_, target, staged) = staged_master(temp.path());
        let failing: SyncInstall = |_, _| Err(import_error("the volume refused the flush"));
        let error = resume_install(
            &root_at(temp.path()),
            &target,
            None,
            Some(&staged),
            None,
            false,
            failing,
        )
        .err()
        .expect("a failed sync fails the resumed Import");
        assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        let resumed = resume_install(
            &root_at(temp.path()),
            &target,
            None,
            Some(&staged),
            None,
            false,
            sync_install,
        )
        .unwrap();
        assert!(matches!(resumed, Resume::Installed(..)));
    }

    /// Review 5, blocker 3: an install never replaces an entry that
    /// appeared at its target; the entry's bytes stay.
    #[test]
    fn an_install_onto_a_taken_name_is_name_taken() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
        fs::write(&target, b"someone else's").unwrap();
        let process = journaled(&target, &staging, &staged);
        let error = place(&root_at(temp.path()), &staging, &target, &staged, &process).unwrap_err();
        assert_eq!(error.reason, ProcessReason::NameTaken);
        assert_eq!(fs::read(&target).unwrap(), b"someone else's");
    }

    /// Review 6, blocker 3: the flush handle can write, which Windows'
    /// `FlushFileBuffers` needs; a read-only handle cannot. It changes
    /// nothing in the file.
    #[cfg(windows)]
    #[test]
    fn the_flush_handle_is_write_capable() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("master.fits");
        fs::write(&file, b"master bytes").unwrap();
        let len = fs::metadata(&file).unwrap().len();
        assert!(fs::File::open(&file).unwrap().set_len(len).is_err(), "read-only control");
        flush_handle(&file).unwrap().set_len(len).expect("the flush handle can write");
        assert_eq!(fs::read(&file).unwrap(), b"master bytes");
    }

    /// Review 6, blocker 3, on Windows: both the initial install and its
    /// resume flush the installed file.
    #[cfg(windows)]
    #[test]
    fn windows_flushes_the_install_and_its_resume() {
        let temp = tempfile::tempdir().unwrap();
        let (_, target, staged) = staged_master(temp.path());
        sync_install(&fs::File::open(&target).unwrap(), &target)
            .expect("the initial install flushes");
        let resumed = resume_install(
            &root_at(temp.path()),
            &target,
            None,
            Some(&staged),
            None,
            false,
            sync_install,
        )
        .unwrap();
        assert!(matches!(resumed, Resume::Installed(..)));
    }

    /// Review 6, blocker 4: an install copied onto its target (a volume
    /// without a no-replace rename) has an identity of its own. Resume takes
    /// it as this process's only through the journaled install; the same
    /// bytes under another identity stay `NameTaken`.
    #[test]
    fn a_journaled_copied_install_resumes_and_same_bytes_do_not() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
        // The copy fallback: a new object at the target, the stage gone.
        fs::copy(&staging, &target).unwrap();
        fs::remove_file(&staging).unwrap();
        let installed = crate::ObservationFingerprint {
            content_sha256: staged.content_sha256.clone(),
            ..InventoryProbe::default().fingerprint(&target).unwrap()
        };
        assert_ne!(installed.identity, staged.identity);
        let lookalike = temp.path().join("lookalike.fits");
        fs::copy(&target, &lookalike).unwrap();
        let other = crate::ObservationFingerprint {
            content_sha256: staged.content_sha256.clone(),
            ..InventoryProbe::default().fingerprint(&lookalike).unwrap()
        };
        for owned in [None, Some(&other)] {
            let error = resume_install(
                &root_at(temp.path()),
                &target,
                Some(&staging),
                Some(&staged),
                owned,
                false,
                sync_install,
            )
            .err()
            .expect("same bytes alone are not this install");
            assert_eq!(error.reason, ProcessReason::NameTaken);
        }
        let resumed = resume_install(
            &root_at(temp.path()),
            &target,
            Some(&staging),
            Some(&staged),
            Some(&installed),
            false,
            sync_install,
        )
        .unwrap();
        assert!(matches!(resumed, Resume::Installed(..)));
        assert_eq!(fs::read(&target).unwrap(), b"master bytes");
    }

    /// Review 6, blocker 4: the install journals the object it put at the
    /// target.
    #[test]
    fn the_install_journals_its_target_object() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
        let placed = place(
            &root_at(temp.path()),
            &staging,
            &target,
            &staged,
            &journaled(&target, &staging, &staged),
        )
        .unwrap();
        let installed = placed.import_installed.expect("the install is journaled");
        assert_eq!(
            installed.identity,
            InventoryProbe::default().fingerprint(&target).unwrap().identity
        );
        assert_eq!(installed.content_sha256, staged.content_sha256);
    }

    /// Review 6, blocker 5: right before the move, a stage that is no longer
    /// the journaled object, or a journal that no longer names it, stays
    /// where it is and nothing is installed.
    #[test]
    fn a_changed_stage_stays_where_it_is() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
        let process = journaled(&target, &staging, &staged);

        let mut moved_on = process.clone();
        moved_on.import_staging = Some(NativePath::from_path(&temp.path().join("other.partial")));
        assert!(place(&root_at(temp.path()), &staging, &target, &staged, &moved_on).is_err());
        assert!(staging.exists() && !target.exists());

        fs::remove_file(&staging).unwrap();
        fs::write(&staging, b"other bytes!").unwrap();
        let error = place(&root_at(temp.path()), &staging, &target, &staged, &process).unwrap_err();
        assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        assert_eq!(fs::read(&staging).unwrap(), b"other bytes!");
        assert!(!target.exists());
    }

    /// Review 7, blocker 1: a missing Calibration folder is not recreated,
    /// and neither it nor a replacement folder at its path gets a stage or
    /// an install.
    #[test]
    fn only_the_registered_folder_takes_an_install() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Calibration");
        fs::create_dir(&folder).unwrap();
        let (source, target) = (temp.path().join("source.fits"), folder.join("Masters/m.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(&folder);
        fs::rename(&folder, temp.path().join("unplugged")).unwrap();
        assert!(stage(&root, &source, &target, None).is_err());
        assert!(!folder.exists(), "the missing folder is not recreated");
        fs::create_dir(&folder).unwrap();
        assert!(stage(&root, &source, &target, None).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "the replacement gets nothing");

        // Replaced after staging: the placement refuses and the stage stays.
        let (folder, target) =
            (temp.path().join("unplugged"), temp.path().join("unplugged/m.fits"));
        let root = root_at(&folder);
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let journal = journaled(&target, &staging, &staged);
        let aside = temp.path().join("aside");
        fs::rename(&folder, &aside).unwrap();
        fs::create_dir(&folder).unwrap();
        fs::rename(aside.join(staging.file_name().unwrap()), &staging).unwrap();
        assert!(place(&root, &staging, &target, &staged, &journal).is_err());
        assert!(!target.exists(), "the replacement gets no install");
    }

    /// Review 7, blocker 2: the install is the journaled stage under its new
    /// name, so a stop after the move and before the catalog commits its
    /// receipt still resumes it as this process's; the same bytes under
    /// another identity stay `NameTaken`.
    #[test]
    fn a_stop_before_the_receipt_commits_resumes_the_install() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        // The placement ran; its saved journal never committed.
        place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged)).unwrap();
        let resumed = resume_install(
            &root_at(temp.path()),
            &target,
            Some(&staging),
            Some(&staged),
            None,
            false,
            sync_install,
        )
        .unwrap();
        let Resume::Installed(_, identity) = resumed else { panic!("the install resumes") };
        assert_eq!(identity.identity, staged.identity);

        let moved = temp.path().join("moved.fits");
        fs::rename(&target, &moved).unwrap();
        fs::copy(&moved, &target).unwrap();
        let error = resume_install(
            &root_at(temp.path()),
            &target,
            Some(&staging),
            Some(&staged),
            None,
            false,
            sync_install,
        )
        .err()
        .expect("equal bytes are not this install");
        assert_eq!(error.reason, ProcessReason::NameTaken);
    }

    /// Review 7, blocker 3: a folder on another volume than the registered
    /// one (a volume without stable file IDs mounted below it) gets no
    /// partial copy, and a retry beside a journaled stage it cannot prove
    /// its own adds no second one.
    #[test]
    fn an_unprovable_volume_or_stage_gets_no_partial_copy() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("m/master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let partials = || {
            fs::read_dir(temp.path().join("m")).map_or(0, |entries| {
                entries
                    .filter(|entry| {
                        entry.as_ref().unwrap().file_name().to_string_lossy().ends_with(".partial")
                    })
                    .count()
            })
        };
        let root = root_at(temp.path());
        let folder = crate::inventory::observe_folder_identity(temp.path()).unwrap();
        assert!(installable(&folder, &root));
        let without_ids = crate::FileIdentity { file_id: None, ..folder.clone() };
        let mut other = folder;
        other.volume.stable_id = Some("ANOTHER-VOLUME".into());
        assert!(!installable(&without_ids, &root), "a volume without stable IDs (exFAT)");
        assert!(!installable(&other, &root), "another volume mounted below the location");

        let mut elsewhere = root_at(temp.path());
        elsewhere.location.identity.volume.stable_id = Some("ANOTHER-VOLUME".into());
        let error = stage(&elsewhere, &source, &target, None).unwrap_err();
        assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        assert_eq!(partials(), 0);

        let (staging, mut staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
        staged.identity.file_id = None; // what restart evidence holds on exFAT
        let error = resume_install(
            &root_at(temp.path()),
            &target,
            Some(&staging),
            Some(&staged),
            None,
            false,
            sync_install,
        )
        .err()
        .expect("an unprovable stage is not restaged beside");
        assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        assert_eq!(partials(), 1, "no second partial");
        assert!(staging.exists(), "the stage stays");
    }

    /// Review 7, blocker 4: a file with the master's bytes that replaced the
    /// install between placement and final verification is not registered;
    /// verification returns the journaled identity, never the replacement's.
    #[test]
    fn a_replacement_before_final_verification_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let placed =
            place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
                .unwrap();
        let installed = placed.import_installed.unwrap();
        let held = temp.path().join("held.fits");
        fs::rename(&target, &held).unwrap();
        fs::write(&target, b"master bytes").unwrap();
        assert!(finish_install(&root, &target, &installed).is_err(), "the replacement is refused");
        fs::remove_file(&target).unwrap();
        fs::rename(&held, &target).unwrap();
        let (_, verified) = finish_install(&root, &target, &installed).unwrap();
        assert_eq!(verified, installed, "Register gets the journaled identity");
    }

    /// Review 8, blocker 1: Register reads the header and the digest from
    /// the one object the path named when it was checked; an equal-bytes
    /// replacement while it reads is refused, and a recheck before the
    /// catalog write catches one after it.
    #[test]
    fn a_replacement_during_register_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let (_, target, staged) = staged_master(temp.path());
        let root = root_at(temp.path());
        let identity = crate::ObservationFingerprint { content_sha256: None, ..staged };
        let swap = || {
            let held = temp.path().join("held.fits");
            fs::copy(&target, &held).unwrap();
            fs::rename(&held, &target).unwrap();
        };
        // The control: the installed object gets past the identity checks
        // to its header (these test bytes are not a FITS image).
        let control = read_stored(&root, &target, &identity, &mut || {}).unwrap_err();
        assert!(matches!(control, LibraryError::MetadataUnreadable(_)), "{control:?}");
        let error = read_stored(&root, &target, &identity, &mut || swap()).unwrap_err();
        assert!(matches!(error, LibraryError::IdentityConflict(_)), "{error:?}");
        // Replaced after the read: the recheck against the held handle.
        fs::create_dir(temp.path().join("again")).unwrap();
        let (_, target, staged) = staged_master(&temp.path().join("again"));
        let identity = crate::ObservationFingerprint { content_sha256: None, ..staged };
        let handle = fs::File::open(&target).unwrap();
        assert!(stored_identity(&target, &handle, &identity).is_ok());
        let held = target.with_extension("held");
        fs::copy(&target, &held).unwrap();
        fs::rename(&held, &target).unwrap();
        assert!(stored_identity(&target, &handle, &identity).is_err());
    }

    /// Review 8, blocker 4: a file already at the journaled staging name
    /// (a stop before its identity was journaled) is refused and left as it
    /// is, and a stage that fails after its file was created stays (review 9, blocker 2).
    #[test]
    fn a_stage_without_a_receipt_is_refused_and_a_failed_one_kept() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.fits");
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let staging = temp.path().join("m/.platevault-import-x.partial");
        fs::create_dir(temp.path().join("m")).unwrap();
        fs::write(&staging, b"half a co").unwrap();
        assert!(stage_copy(&root, &source, &staging, None, &mut |_| {}).is_err());
        assert_eq!(fs::read(&staging).unwrap(), b"half a co", "the partial stays");
        let resumed = resume_install(
            &root_at(temp.path()),
            &temp.path().join("m/master.fits"),
            Some(&staging),
            None,
            None,
            false,
            sync_install,
        );
        assert!(resumed.is_err(), "no second copy beside an unrecorded partial");
        fs::remove_file(&staging).unwrap();
        assert!(stage_copy(&root, &source, &staging, Some("not the digest"), &mut |_| {}).is_err());
        // Review 9, blocker 2: nothing is deleted on a failure path; the
        // journaled partial stays, and a retry refuses beside it.
        assert_eq!(fs::read(&staging).unwrap(), b"master bytes", "the failed stage stays");
        let again = resume_install(
            &root,
            &temp.path().join("m/master.fits"),
            Some(&staging),
            None,
            None,
            false,
            sync_install,
        );
        assert!(again.is_err(), "the attempt needs attention");
    }

    /// Review 9, blocker 1: a parent folder replaced after it was made and
    /// before the next level is made receives nothing, and neither does the
    /// folder it was swapped for; staging refuses.
    #[test]
    fn a_replaced_parent_folder_receives_no_write() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Calibration");
        fs::create_dir(&folder).unwrap();
        let source = temp.path().join("source.fits");
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(&folder);
        let staging = folder.join("masters/darks/.platevault-import-x.partial");
        let (masters, aside) = (folder.join("masters"), temp.path().join("masters-aside"));
        let mut swap = |path: &Path| {
            if path.ends_with("darks") && !aside.exists() {
                fs::rename(&masters, &aside).unwrap();
                fs::create_dir(&masters).unwrap();
            }
        };
        assert!(stage_copy(&root, &source, &staging, None, &mut swap).is_err());
        assert_eq!(fs::read_dir(&masters).unwrap().count(), 0, "the replacement gets nothing");
        assert_eq!(fs::read_dir(&aside).unwrap().count(), 0, "the moved folder gets nothing");
    }

    /// Review 9, blocker 3: a receipt that cannot be read (here a folder
    /// without permission) is an error, never an absent file: Import does not
    /// stage a new copy, and the journal and the files stay as they were.
    #[cfg(unix)]
    #[test]
    fn an_unreadable_receipt_is_not_a_missing_file() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("m");
        fs::create_dir(&folder).unwrap();
        let staging = folder.join(".platevault-import-x.partial");
        fs::write(&staging, b"half a co").unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::symlink_metadata(&staging).is_ok() {
            // Running with privileges that ignore folder permissions.
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let resumed = resume_install(
            &root_at(temp.path()),
            &folder.join("master.fits"),
            Some(&staging),
            None,
            None,
            false,
            sync_install,
        );
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(resumed.is_err(), "an unreadable receipt refuses, never Stage");
        assert_eq!(fs::read(&staging).unwrap(), b"half a co", "the partial stays");
    }

    /// Review 8, blocker 5: the Calibration folder lost, or replaced, after
    /// its check and before the staging folders are made, is never
    /// recreated, and the replacement keeps nothing.
    #[test]
    fn a_root_lost_during_folder_creation_is_not_recreated() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Calibration");
        fs::create_dir(&folder).unwrap();
        let source = temp.path().join("source.fits");
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(&folder);
        let staging = folder.join("masters/darks/.platevault-import-x.partial");
        let aside = temp.path().join("unplugged");
        let mut lose = |_: &Path| {
            if !aside.exists() {
                fs::rename(&folder, &aside).unwrap();
            }
        };
        assert!(stage_copy(&root, &source, &staging, None, &mut lose).is_err());
        assert!(!folder.exists(), "the lost folder is not recreated");
        assert_eq!(fs::read_dir(&aside).unwrap().count(), 0);

        let (folder, aside) = (aside, temp.path().join("unplugged-again"));
        let root = root_at(&folder);
        let staging = folder.join("masters/darks/.platevault-import-x.partial");
        let mut replace = |_: &Path| {
            if !aside.exists() {
                fs::rename(&folder, &aside).unwrap();
                fs::create_dir(&folder).unwrap();
            }
        };
        assert!(stage_copy(&root, &source, &staging, None, &mut replace).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "the replacement keeps nothing");
        assert_eq!(fs::read_dir(&aside).unwrap().count(), 0);
    }
    /// Review 10, blocker 5: a child folder on another volume (a mount below
    /// the location) with a missing grandchild is refused before anything is
    /// made in it, and nothing is staged.
    #[test]
    fn a_folder_on_another_volume_gets_no_new_child() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.fits");
        fs::write(&source, b"master bytes").unwrap();
        let mount = temp.path().join("mount");
        fs::create_dir(&mount).unwrap();
        FOREIGN.with_borrow_mut(|foreign| *foreign = Some(mount.clone()));
        let staging = mount.join("darks/.platevault-import-x.partial");
        let staged = stage_copy(&root_at(temp.path()), &source, &staging, None, &mut |_| {});
        FOREIGN.with_borrow_mut(|foreign| *foreign = None);
        let error = staged.expect_err("a folder on another volume is refused");
        assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        assert_eq!(fs::read_dir(&mount).unwrap().count(), 0, "nothing made on the other volume");
    }

    /// Review 10, blocker 8, and review 11, blocker 3: each folder Import
    /// opens for staging is synced through its parent, on every pass.
    #[test]
    fn each_new_folder_is_synced_through_its_parent() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.fits");
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let before = FOLDER_SYNCS.get();
        let staging = temp.path().join("masters/darks/.platevault-import-a.partial");
        stage_copy(&root, &source, &staging, None, &mut |_| {}).unwrap();
        assert_eq!(FOLDER_SYNCS.get() - before, 2, "masters and darks, each through its parent");
        let again = temp.path().join("masters/darks/.platevault-import-b.partial");
        stage_copy(&root, &source, &again, None, &mut |_| {}).unwrap();
        assert_eq!(FOLDER_SYNCS.get() - before, 4, "existing folders are synced again");
    }

    /// Review 11, blocker 6: a refused attempt's tracked copies and folders
    /// are removed; a failed removal is an error and keeps the folder.
    #[test]
    fn a_refused_attempt_is_removed_by_tracked_name() {
        let temp = tempfile::tempdir().unwrap();
        let made_attempt = |name: &str| {
            let folder = temp.path().join(name);
            let copies = folder.join(WORKING_COPIES);
            let original = temp.path().join("raw.fits");
            fs::write(&original, b"raw").unwrap();
            let sha = sha256_of(&original).unwrap();
            let mut made = Made::default();
            prepare_attempt(
                &folder,
                Some(&copies),
                vec![(original, copies.join("a.fits"), sha)],
                &mut made,
            )
            .unwrap();
            (folder, made)
        };
        let (folder, made) = made_attempt("one");
        remove_attempt(&folder, &made).unwrap();
        assert!(!folder.exists(), "the copy, the copies folder and the attempt are gone");
        let (folder, made) = made_attempt("two");
        FAIL_REMOVAL.set(true);
        assert!(remove_attempt(&folder, &made).is_err(), "a failed removal is reported");
        assert!(folder.is_dir(), "the folder stays for attention");
    }

    /// Review 12, blocker 4: a working copy is created new; a destination
    /// already taken is refused, never written over, and cleanup removes only
    /// the copy this attempt created.
    #[test]
    fn a_working_copy_never_replaces_an_entry() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("attempt");
        let copies = folder.join(WORKING_COPIES);
        let (first, second) = (temp.path().join("a.fits"), temp.path().join("b.fits"));
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let originals = vec![
            (first.clone(), copies.join("x.fits"), sha256_of(&first).unwrap()),
            (second.clone(), copies.join("x.fits"), sha256_of(&second).unwrap()),
        ];
        let mut made = Made::default();
        assert!(prepare_attempt(&folder, Some(&copies), originals, &mut made).is_err());
        assert_eq!(fs::read(copies.join("x.fits")).unwrap(), b"first", "not written over");
        assert_eq!(made.names.len(), 1, "only the created copy is recorded");
        remove_attempt(&folder, &made).unwrap();
        assert!(!folder.exists());
    }

    /// Review 13, blocker 2: a working copy keeps the raw's permission bits;
    /// a private raw gives a private copy under umask 022.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_private_raw_gives_a_private_copy() {
        use rustix::fs::Mode;
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("attempt");
        let copies = folder.join(WORKING_COPIES);
        let original = temp.path().join("raw.fits");
        fs::write(&original, b"raw").unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o600)).unwrap();
        let sha = sha256_of(&original).unwrap();
        let previous = rustix::process::umask(Mode::from_raw_mode(0o022));
        let mut made = Made::default();
        let prepared = prepare_attempt(
            &folder,
            Some(&copies),
            vec![(original, copies.join("a.fits"), sha)],
            &mut made,
        );
        rustix::process::umask(previous);
        prepared.unwrap();
        let copy_bits = fs::metadata(copies.join("a.fits")).unwrap().permissions().mode() & 0o777;
        assert_eq!(copy_bits, 0o600, "no group or other access");
    }

    /// Review 14: a private master gives a private stage and a private
    /// installed file under umask 022. The umask is process-wide, so the case
    /// runs alone in a child test process.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_private_master_gives_a_private_stage_and_install() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "PLATEVAULT_PRIVATE_MASTER_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "calibration_process::library::tests::a_private_master_gives_a_private_stage_and_install",
                    "--exact",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "the child test failed");
            return;
        }
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
        let temp = tempfile::tempdir().unwrap();
        let (source, target) =
            (temp.path().join("source.fits"), temp.path().join("Masters/master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let bits = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(bits(&staging), 0o600, "the stage has no group or other access");
        place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged)).unwrap();
        assert_eq!(bits(&target), 0o600, "the installed master has no group or other access");
    }

    /// Review 12, blocker 4: a copy replaced after it was made is not
    /// the attempt's: cleanup leaves it, removes the rest and keeps the folder.
    #[test]
    fn a_replaced_working_copy_is_left_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("attempt");
        let copies = folder.join(WORKING_COPIES);
        let mut originals = Vec::new();
        for name in ["a.fits", "b.fits"] {
            let original = temp.path().join(name);
            fs::write(&original, name.as_bytes()).unwrap();
            let sha = sha256_of(&original).unwrap();
            originals.push((original, copies.join(name), sha));
        }
        let mut made = Made::default();
        prepare_attempt(&folder, Some(&copies), originals, &mut made).unwrap();
        // Held by a second link, so the replacement cannot reuse its inode.
        fs::hard_link(copies.join("a.fits"), temp.path().join("held")).unwrap();
        fs::remove_file(copies.join("a.fits")).unwrap();
        fs::write(copies.join("a.fits"), b"someone else's").unwrap();
        assert!(remove_attempt(&folder, &made).is_err(), "a replaced copy needs attention");
        assert_eq!(fs::read(copies.join("a.fits")).unwrap(), b"someone else's");
        assert!(!copies.join("b.fits").exists(), "PlateVault's own copy goes");
    }

    /// Review 12, blocker 2: a failed reopen or pixel read is an error, never
    /// an incomplete image; truncated data is incomplete.
    #[test]
    fn a_failed_pixel_read_is_not_an_incomplete_image() {
        struct Failing;
        impl std::io::Read for Failing {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            }
        }
        let fits = platevault_pixels::Container::Fits;
        assert!(decodes_whole(fits, &mut Failing).is_err(), "a read failure");
        assert!(!decodes_whole(fits, &mut &b"SIMPLE  =                    T"[..]).unwrap());
        let temp = tempfile::tempdir().unwrap();
        assert!(complete_image(&temp.path().join("gone.fits"), fits).is_err(), "a reopen");
    }

    /// Review 11, blocker 3: a parent sync that fails after its mkdirat is
    /// performed by the retry, though the child already exists.
    #[test]
    fn a_failed_parent_sync_is_redone_on_retry() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.fits");
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let staging = temp.path().join("masters/darks/.platevault-import-a.partial");
        FAIL_SYNCS.set(1);
        assert!(stage_copy(&root, &source, &staging, None, &mut |_| {}).is_err());
        assert!(temp.path().join("masters").is_dir(), "mkdirat ran, its sync failed");
        assert!(!staging.exists(), "nothing staged after a failed sync");
        let before = FOLDER_SYNCS.get();
        stage_copy(&root, &source, &staging, None, &mut |_| {}).unwrap();
        assert_eq!(FOLDER_SYNCS.get() - before, 2, "the retry syncs the root for masters too");
    }

    /// Review 10, blocker 6: a stage entry replaced between its last check
    /// and its publication keeps its name; the replacement is not moved to
    /// the target, and the attempt needs attention.
    #[test]
    fn a_stage_entry_replaced_before_publication_keeps_its_name() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let journal = journaled(&target, &staging, &staged);
        let aside = temp.path().join("aside.partial");
        let mut swap = || {
            fs::rename(&staging, &aside).unwrap();
            fs::write(&staging, b"master bytes").unwrap();
        };
        let error = place_with(&root, &staging, &target, &staged, &journal, &mut swap)
            .expect_err("a changed entry is not published");
        assert!(error.detail.contains("needs attention"), "{}", error.detail);
        assert!(!target.exists(), "the replacement is not moved to the target");
        assert!(staging.exists() && aside.exists(), "both entries keep their names");
    }

    /// Review 10, blocker 7: a new stage clears every receipt of the attempt
    /// before it, the installed one included; the fixed target stays.
    #[test]
    fn restaging_clears_every_earlier_receipt() {
        let temp = tempfile::tempdir().unwrap();
        let (_, target, staged) = staged_master(temp.path());
        let old = temp.path().join("Masters/.platevault-import-old.partial");
        let mut process = journaled(&target, &old, &staged);
        process.import_installed = Some(staged.clone());
        process.stored = Some(NativePath::from_path(&target));
        process.stored_sha256 = staged.content_sha256.clone();
        process.stored_fingerprint = Some(staged);
        let new = temp.path().join("Masters/.platevault-import-new.partial");
        assert!(restage(&mut process, &new));
        assert_eq!(process.import_target, Some(NativePath::from_path(&target)), "target fixed");
        assert_eq!(process.import_staging, Some(NativePath::from_path(&new)));
        assert_eq!(process.import_staged, None);
        assert_eq!(process.import_installed, None, "no obsolete install survives");
        assert_eq!(
            (process.stored.as_ref(), process.stored_sha256.as_ref()),
            (None, None),
            "no stored bytes survive"
        );
        assert_eq!(process.stored_fingerprint, None);
        assert!(!restage(&mut process, &new), "nothing more to clear");
    }

    thread_local! {
        /// What this thread's install volume lacks: 1 a no-replace rename,
        /// 2 hard links too (astro_plan-z7hm8).
        static LACKS: Cell<u8> = const { Cell::new(0) };
    }

    pub(super) fn volume_lacks() -> u8 {
        LACKS.get()
    }

    /// A volume that lacks what `level` names for the scope of `run`.
    fn lacking<T>(level: u8, run: impl FnOnce() -> T) -> T {
        LACKS.set(level);
        let out = run();
        LACKS.set(0);
        out
    }

    /// [`place`] as [`Library::place_guarded`] runs it: once, and again
    /// over the saved link mark when the first call only set it.
    fn publish(
        root: &CalibrationRoot,
        staging: &Path,
        target: &Path,
        staged: &crate::ObservationFingerprint,
        journal: &CalibrationProcess,
    ) -> Result<CalibrationProcess, StepError> {
        let next = place(root, staging, target, staged, journal)?;
        if next.import_installed.is_some() {
            return Ok(next);
        }
        place(root, staging, target, staged, &next)
    }

    /// astro_plan-z7hm8: without a no-replace rename, a hard link publishes
    /// the stage under its own identity, so the install is the stage and the
    /// stage's name stays (review 2113-1, blocker 3). Only Linux and macOS
    /// link (review 2113-2, blocker 7). The link mark is returned on its own
    /// first, before anything is published (review 2113-3).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_volume_without_noreplace_rename_links_the_stage() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let journal = journaled(&target, &staging, &staged);
        let marked = lacking(1, || place(&root, &staging, &target, &staged, &journal)).unwrap();
        assert!(marked.import_linking, "the link mark comes first");
        assert!(marked.import_installed.is_none() && !target.exists(), "nothing published yet");
        let placed = lacking(1, || place(&root, &staging, &target, &staged, &marked)).unwrap();
        let installed = placed.import_installed.expect("the linked install is journaled");
        assert!(placed.import_linking, "the mark stays with the install");
        assert_eq!(installed.identity, staged.identity, "the link keeps the stage's identity");
        assert!(names_one_entry(&staging, &target), "the stage's own name stays on the install");
        assert_eq!(fs::read(&target).unwrap(), b"master bytes");
    }

    /// Review 2113-3: a rename-published attempt carries no link mark.
    #[test]
    fn a_renamed_install_carries_no_link_mark() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let placed =
            place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
                .unwrap();
        assert!(placed.import_installed.is_some() && !placed.import_linking);
    }

    /// Review 2113-2, blocker 7: Windows publishes with its native move,
    /// which keeps the stage's identity and removes the stage's name.
    #[cfg(windows)]
    #[test]
    fn windows_publishes_by_its_native_move() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let placed = lacking(1, || {
            place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
        })
        .unwrap();
        let installed = placed.import_installed.expect("the moved install is journaled");
        assert_eq!(installed.identity, staged.identity, "the move keeps the stage's identity");
        assert!(!staging.exists(), "the move removes the stage's name");
        assert_eq!(fs::read(&target).unwrap(), b"master bytes");
    }

    /// A copy install set up to the point a stop can land: the mark saved,
    /// then the claim made and saved (astro_plan-ih7r5).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    struct Copying {
        root: CalibrationRoot,
        staging: PathBuf,
        target: PathBuf,
        staged: crate::ObservationFingerprint,
        marked: CalibrationProcess,
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn copy_setup(folder: &Path, mode: u32) -> Copying {
        use std::os::unix::fs::PermissionsExt;
        let (source, target) = (folder.join("source.fits"), folder.join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(mode)).unwrap();
        let root = root_at(folder);
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let journal = journaled(&target, &staging, &staged);
        let marked = lacking(2, || place(&root, &staging, &target, &staged, &journal)).unwrap();
        Copying { root, staging, target, staged, marked }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    impl Copying {
        fn claim(&self) -> (CalibrationProcess, fs::File) {
            claim_copy(&self.root, &self.staging, &self.target, &self.staged, &self.marked).unwrap()
        }

        fn fill(&self, claimed: &CalibrationProcess, file: fs::File) -> fs::File {
            let copy = claimed.import_copy.as_ref().unwrap();
            fill_copy(&self.root, &self.staging, &self.target, &self.staged, copy, file).unwrap()
        }

        fn resume(&self, process: &CalibrationProcess) -> Result<Resume, StepError> {
            resume_copied(
                &self.root,
                &self.target,
                Some(&self.staging),
                Some(&self.staged),
                process.import_installed.as_ref(),
                process.import_copy.as_ref().unwrap(),
                sync_install,
            )
        }
    }

    /// astro_plan-ih7r5: a volume with neither a no-replace rename nor hard
    /// links marks the install as a copy and makes nothing yet: no file at
    /// the target, the stage untouched.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_volume_without_rename_or_links_marks_a_copy() {
        let temp = tempfile::tempdir().unwrap();
        let set = copy_setup(temp.path(), 0o644);
        let copy = set.marked.import_copy.as_ref().expect("the copy mark is saved first");
        assert_eq!((copy.mode, copy.claimed.as_ref()), (0o644, None));
        assert!(!set.marked.import_linking && set.marked.import_installed.is_none());
        assert!(!set.target.exists(), "no claim before the mark is saved");
        assert_eq!(fs::read(&set.staging).unwrap(), b"master bytes", "the stage stays");
    }

    /// The claim's identity is journaled with the claim: the next journal
    /// names the file just made, empty and private, before a byte is written.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_claim_is_journaled_before_any_byte_is_written() {
        let temp = tempfile::tempdir().unwrap();
        let set = copy_setup(temp.path(), 0o644);
        let (claimed, file) = set.claim();
        let identity = claimed.import_copy.unwrap().claimed.expect("the claim is journaled");
        assert!(held_is(
            &file,
            &InstallFolder::open(&set.root, temp.path(), None).unwrap(),
            &identity
        ));
        assert_eq!(fs::read(&set.target).unwrap(), b"", "no byte yet");
    }

    /// A full copy installs the master with the stage's bytes and mode, and
    /// the receipt carries the claim's identity.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_copy_installs_the_master() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let set = copy_setup(temp.path(), 0o640);
        let (claimed, file) = set.claim();
        let file = set.fill(&claimed, file);
        let (receipt, _) =
            receipt_copy(&set.root, &set.target, &set.staged, file, &claimed).unwrap();
        let installed = receipt.import_installed.expect("the receipt is journaled");
        assert_eq!(Some(&installed.identity), claimed.import_copy.unwrap().claimed.as_ref());
        assert_eq!(fs::read(&set.target).unwrap(), b"master bytes");
        let mode = fs::metadata(&set.target).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o640);
        finish_install(&set.root, &set.target, &installed).unwrap();
    }

    /// Point 5: a read-only master finishes, the final flush needing no
    /// write-open, from a fresh copy and from a recovery after the stop. A
    /// fresh install needs only the handle it holds; a recovery needs a file
    /// ID that tells a reused number apart, which Linux has from its kernel
    /// file handle and macOS lacks (review 2240-1, finding 2).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_read_only_master_finishes() {
        use std::os::unix::fs::PermissionsExt;
        let read_only = |temp: &Path| {
            let set = copy_setup(temp, 0o444);
            let (claimed, file) = set.claim();
            let file = set.fill(&claimed, file);
            assert_eq!(fs::metadata(&set.target).unwrap().permissions().mode() & 0o7777, 0o444);
            (set, claimed, file)
        };
        // Fresh: the receipt is taken through the handle that filled it,
        // whatever the file ID can tell.
        for inode_only in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let fresh = || {
                let (set, claimed, file) = read_only(temp.path());
                let (receipt, _) =
                    receipt_copy(&set.root, &set.target, &set.staged, file, &claimed).unwrap();
                finish_install(&set.root, &set.target, receipt.import_installed.as_ref().unwrap())
                    .unwrap();
            };
            if inode_only {
                crate::inventory::with_inode_only_ids(fresh);
            } else {
                fresh();
            }
        }
        // Resumed with an inode-only ID, as on macOS: refused, and every
        // file stays as it was.
        let temp = tempfile::tempdir().unwrap();
        crate::inventory::with_inode_only_ids(|| {
            let (set, claimed, file) = read_only(temp.path());
            drop(file);
            let error = set.resume(&claimed).err().expect("an inode-only claim is not recovered");
            assert!(error.detail.contains("reused number"), "{}", error.detail);
            assert_eq!(fs::read(&set.target).unwrap(), b"master bytes", "the claim stays");
            assert_eq!(fs::read(&set.staging).unwrap(), b"master bytes", "the stage stays");
        });
        // Resumed with a kernel file handle, as on Linux: recovered.
        #[cfg(target_os = "linux")]
        {
            let temp = tempfile::tempdir().unwrap();
            let (set, claimed, file) = read_only(temp.path());
            drop(file);
            let Resume::Claimed(handle) =
                set.resume(&claimed).expect("a complete 0444 claim resumes")
            else {
                panic!("the claim is recovered")
            };
            let (receipt, _) =
                receipt_copy(&set.root, &set.target, &set.staged, handle, &claimed).unwrap();
            finish_install(&set.root, &set.target, receipt.import_installed.as_ref().unwrap())
                .unwrap();
        }
    }

    /// Recovery never writes: a partial claim, a claim holding other bytes
    /// and a replaced claim all need attention and every file stays.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_refuses_a_claim_that_is_not_complete() {
        for case in ["empty", "other bytes", "replaced"] {
            let temp = tempfile::tempdir().unwrap();
            let set = copy_setup(temp.path(), 0o644);
            let (claimed, file) = set.claim();
            assert!(
                tells_reuse_apart(
                    claimed
                        .import_copy
                        .as_ref()
                        .unwrap()
                        .claimed
                        .as_ref()
                        .unwrap()
                        .file_id
                        .as_deref()
                ),
                "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
                temp.path().display()
            );
            drop(file);
            let after: &[u8] = match case {
                "empty" => b"",
                "other bytes" => {
                    fs::write(&set.target, b"other bytes!").unwrap();
                    b"other bytes!"
                }
                _ => {
                    fs::remove_file(&set.target).unwrap();
                    fs::write(&set.target, b"master bytes").unwrap();
                    b"master bytes"
                }
            };
            let error = set.resume(&claimed).err().unwrap_or_else(|| panic!("{case}: recovered"));
            assert!(error.detail.contains("needs attention"), "{case}: {}", error.detail);
            assert_eq!(fs::read(&set.target).unwrap(), after, "{case}: target untouched");
            assert_eq!(fs::read(&set.staging).unwrap(), b"master bytes", "{case}: stage");
        }
    }

    /// Point 6: a stop between the create and the journal leaves an empty
    /// file no journal names; it needs attention and stays. Without a file
    /// at the target, recovery makes the claim.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_stop_between_create_and_journal_needs_attention() {
        let temp = tempfile::tempdir().unwrap();
        let set = copy_setup(temp.path(), 0o644);
        assert!(matches!(set.resume(&set.marked), Ok(Resume::Claim)), "nothing made yet");
        fs::write(&set.target, b"").unwrap();
        let error = set.resume(&set.marked).err().expect("an unnamed file is not adopted");
        assert!(error.detail.contains("needs attention"), "{}", error.detail);
        assert_eq!(fs::read(&set.target).unwrap(), b"", "the file stays");
    }

    /// Point 3: while a copy's fence is held, no operation can claim the
    /// process, so a recovery never runs beside a thread still writing.
    #[test]
    fn a_held_copy_fence_blocks_a_new_claim() {
        let id = Uuid::new_v4();
        let fence = super::Copying::take(id).expect("the fence is free");
        assert!(super::Copying::take(id).is_none(), "one copy at a time");
        assert!(Claim::take(id).is_none(), "no claim while a copy writes");
        drop(fence);
        assert!(Claim::take(id).is_some(), "free again once the writer returned");
    }

    /// Review 2113-2, blocker 6: a linked install whose file IDs can't tell
    /// a reused number apart is never recovered on a size and digest match;
    /// both names stay for review.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_linked_install_with_indistinguishable_ids_needs_review() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        crate::inventory::with_inode_only_ids(|| {
            let root = root_at(temp.path());
            let (staging, staged) = stage(&root, &source, &target, None).unwrap();
            let placed = lacking(1, || {
                publish(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
            })
            .unwrap();
            // A stop before the receipt commits, and after it.
            for installed in [None, placed.import_installed.as_ref()] {
                let error = resume_install(
                    &root,
                    &target,
                    Some(&staging),
                    Some(&staged),
                    installed,
                    true,
                    sync_install,
                )
                .err()
                .expect("an indistinguishable linked install is not recovered");
                assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
            }
            assert_eq!(fs::read(&target).unwrap(), b"master bytes", "the install stays");
            assert!(names_one_entry(&staging, &target), "the stage's name stays");
        });
    }

    /// What happens to one name of a linked install before the resume.
    #[cfg(target_os = "linux")]
    #[derive(Clone, Copy, Debug)]
    enum Lost {
        StageMissing,
        StageReplaced,
        StageUnreadable,
        TargetMissing,
    }

    /// Review 2113-3, conductor ruling on blocker 6: a linked attempt whose
    /// stage is missing, replaced or unreadable, or whose target is missing,
    /// needs review before and after its receipt commits. Nothing is
    /// touched: no target is made and the surviving files keep their bytes.
    /// It runs where file IDs tell reuse apart, so only the names refuse.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_linked_install_missing_a_name_needs_review() {
        use std::os::unix::fs::PermissionsExt;
        for lost in
            [Lost::StageMissing, Lost::StageReplaced, Lost::StageUnreadable, Lost::TargetMissing]
        {
            for receipt in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let source = temp.path().join("source.fits");
                let target = temp.path().join("master.fits");
                fs::write(&source, b"master bytes").unwrap();
                let root = root_at(temp.path());
                let (staging, staged) = stage(&root, &source, &target, None).unwrap();
                assert!(
                    tells_reuse_apart(staged.identity.file_id.as_deref()),
                    "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
                    temp.path().display()
                );
                let journal = journaled(&target, &staging, &staged);
                let placed =
                    lacking(1, || publish(&root, &staging, &target, &staged, &journal)).unwrap();
                let installed = placed.import_installed.clone();
                match lost {
                    Lost::StageMissing => fs::remove_file(&staging).unwrap(),
                    Lost::StageReplaced => {
                        fs::remove_file(&staging).unwrap();
                        fs::write(&staging, b"master bytes").unwrap();
                    }
                    Lost::StageUnreadable => {
                        fs::set_permissions(&staging, fs::Permissions::from_mode(0o000)).unwrap();
                        assert!(fs::read(&staging).is_err(), "the stage must be unreadable");
                    }
                    Lost::TargetMissing => fs::remove_file(&target).unwrap(),
                }
                let resumed = resume_install(
                    &root,
                    &target,
                    Some(&staging),
                    Some(&staged),
                    installed.as_ref().filter(|_| receipt),
                    true,
                    sync_install,
                );
                let error =
                    resumed.err().unwrap_or_else(|| panic!("{lost:?}/{receipt}: recovered"));
                assert_eq!(error.reason, ProcessReason::ImportFailed, "{lost:?}: {}", error.detail);
                // The stage and the install share one object, so an
                // unreadable stage is an unreadable install too.
                if matches!(lost, Lost::StageUnreadable) {
                    fs::set_permissions(&staging, fs::Permissions::from_mode(0o644)).unwrap();
                }
                let bytes = b"master bytes".to_vec();
                let stage_now = (!matches!(lost, Lost::StageMissing)).then(|| bytes.clone());
                let target_now = (!matches!(lost, Lost::TargetMissing)).then(|| bytes.clone());
                assert_eq!(fs::read(&staging).ok(), stage_now, "{lost:?}/{receipt}: stage");
                assert_eq!(fs::read(&target).ok(), target_now, "{lost:?}/{receipt}: target");
                if matches!(lost, Lost::TargetMissing) {
                    assert!(!target.exists(), "{lost:?}/{receipt}: no new target");
                }
                let names: Vec<_> =
                    fs::read_dir(temp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
                assert!(names.len() <= 3, "{lost:?}/{receipt}: no new file: {names:?}");
            }
        }
    }

    /// Review 2113-3: a stop after the link mark and before the link needs
    /// review too; the stage is not published on its own.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_marked_unpublished_link_needs_review() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let marked = lacking(1, || {
            place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
        })
        .unwrap();
        assert!(marked.import_linking);
        let error =
            resume_install(&root, &target, Some(&staging), Some(&staged), None, true, sync_install)
                .err()
                .expect("a marked attempt without its link is not resumed");
        assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        assert!(!target.exists(), "no target is made");
        assert_eq!(fs::read(&staging).unwrap(), b"master bytes", "the stage stays");
    }

    /// astro_plan-z7hm8: with file IDs that tell reuse apart, a linked
    /// install is recovered after a stop before its receipt commits, and
    /// after it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_linked_install_resumes_after_a_stop() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        assert!(
            tells_reuse_apart(staged.identity.file_id.as_deref()),
            "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
            temp.path().display()
        );
        let placed = lacking(1, || {
            publish(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
        })
        .unwrap();
        for installed in [None, placed.import_installed.as_ref()] {
            let resumed = resume_install(
                &root,
                &target,
                Some(&staging),
                Some(&staged),
                installed,
                true,
                sync_install,
            )
            .unwrap();
            assert!(matches!(resumed, Resume::Installed(..)));
        }
    }

    /// Review 2113-4, blocker B4: a read-only (0444) master keeps its mode
    /// through the link publication, and its final verification and linked
    /// recovery never reopen it for write. Root ignores the mode, so the
    /// write-open control fails the test under root.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_read_only_master_installs_verifies_and_recovers() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        assert!(
            tells_reuse_apart(staged.identity.file_id.as_deref()),
            "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
            temp.path().display()
        );
        let placed = lacking(1, || {
            publish(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
        })
        .unwrap();
        let installed = placed.import_installed.expect("the link is journaled");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&target), 0o444, "the install keeps the master's mode");
        assert!(fs::OpenOptions::new().write(true).open(&target).is_err(), "write-open control");
        finish_install(&root, &target, &installed).expect("final verification of a 0444 install");
        for receipt in [None, Some(&installed)] {
            let resumed = resume_install(
                &root,
                &target,
                Some(&staging),
                Some(&staged),
                receipt,
                true,
                sync_install,
            )
            .unwrap_or_else(|error| panic!("{receipt:?}: {}", error.detail));
            assert!(matches!(resumed, Resume::Installed(..)));
        }
        assert_eq!(mode(&target), 0o444, "the mode stays");
        assert_eq!(fs::read(&target).unwrap(), b"master bytes");
    }

    #[cfg(target_os = "linux")]
    thread_local! {
        /// The stage name the test sync changes after it flushes, and how.
        static LATE_CHANGE: RefCell<Option<(PathBuf, Lost)>> = const { RefCell::new(None) };
    }

    /// [`sync_install`], then the change [`LATE_CHANGE`] holds: the window
    /// after the both-name check and before the attempt is accepted.
    #[cfg(target_os = "linux")]
    fn sync_then_change_stage(held: &fs::File, file: &Path) -> Result<(), StepError> {
        sync_install(held, file)?;
        if let Some((staging, lost)) = LATE_CHANGE.take() {
            if matches!(lost, Lost::StageUnreadable) {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&staging, fs::Permissions::from_mode(0o000)).unwrap();
                return Ok(());
            }
            fs::remove_file(&staging).unwrap();
            if matches!(lost, Lost::StageReplaced) {
                fs::write(&staging, b"master bytes").unwrap();
            }
        }
        Ok(())
    }

    /// Review 2113-4, blocker B6: a stage name that goes or is replaced
    /// during the final sync and digest read is caught before the linked
    /// attempt is accepted, before and after its receipt commits. It needs
    /// review and nothing is touched: the target keeps its bytes and no file
    /// is made.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stage_changed_during_linked_verification_needs_review() {
        for lost in [Lost::StageMissing, Lost::StageReplaced, Lost::StageUnreadable] {
            for receipt in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let source = temp.path().join("source.fits");
                let target = temp.path().join("master.fits");
                fs::write(&source, b"master bytes").unwrap();
                let root = root_at(temp.path());
                let (staging, staged) = stage(&root, &source, &target, None).unwrap();
                assert!(
                    tells_reuse_apart(staged.identity.file_id.as_deref()),
                    "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
                    temp.path().display()
                );
                let journal = journaled(&target, &staging, &staged);
                let placed =
                    lacking(1, || publish(&root, &staging, &target, &staged, &journal)).unwrap();
                let installed = placed.import_installed.clone();
                LATE_CHANGE.set(Some((staging.clone(), lost)));
                let resumed = resume_install(
                    &root,
                    &target,
                    Some(&staging),
                    Some(&staged),
                    installed.as_ref().filter(|_| receipt),
                    true,
                    sync_then_change_stage,
                );
                assert!(LATE_CHANGE.take().is_none(), "{lost:?}/{receipt}: the sync ran");
                if matches!(lost, Lost::StageUnreadable) {
                    use std::os::unix::fs::PermissionsExt;
                    // Review 2113-5: neither name opens for reading now.
                    assert!(fs::File::open(&staging).is_err(), "{receipt}: stage opens");
                    assert!(fs::File::open(&target).is_err(), "{receipt}: target opens");
                    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
                }
                let error =
                    resumed.err().unwrap_or_else(|| panic!("{lost:?}/{receipt}: recovered"));
                assert_eq!(error.reason, ProcessReason::ImportFailed, "{lost:?}: {}", error.detail);
                assert_eq!(fs::read(&target).unwrap(), b"master bytes", "{lost:?}/{receipt}");
                let stage_now =
                    (!matches!(lost, Lost::StageMissing)).then(|| b"master bytes".to_vec());
                assert_eq!(fs::read(&staging).ok(), stage_now, "{lost:?}/{receipt}: stage");
                let names: Vec<_> =
                    fs::read_dir(temp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
                assert!(names.len() <= 3, "{lost:?}/{receipt}: no new file: {names:?}");
            }
        }
    }

    /// Review 2113-2, blocker 4: the handle proof binds the volume. The same
    /// local file ID on another volume is not the install.
    #[test]
    fn the_handle_proof_binds_the_volume() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("master.fits");
        fs::write(&target, b"master bytes").unwrap();
        let root = root_at(temp.path());
        #[allow(unused_mut)]
        let mut opened = InstallFolder::open(&root, temp.path(), None).unwrap();
        let file = fs::File::open(&target).unwrap();
        #[allow(unused_mut)]
        let mut claim = InventoryProbe::default().fingerprint(&target).unwrap().identity;
        assert!(held_is(&file, &opened, &claim), "the handle is the install");
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            opened.root_dev = opened.root_dev.wrapping_add(1);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            claim.volume.stable_id = Some("00000000".into());
        }
        assert!(!held_is(&file, &opened, &claim), "the same local ID on another volume is not");
    }

    /// Review 2279-2, finding 3: on Windows the publishing rename checks the
    /// handle it renames against the journaled identity. A stage whose handle
    /// is another object is not published; the journaled one is.
    #[cfg(windows)]
    #[test]
    fn a_stage_is_published_only_from_a_handle_on_the_journaled_object() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let opened = InstallFolder::open(&root, temp.path(), None).unwrap();
        let (from, to) = (staging.file_name().unwrap(), target.file_name().unwrap());
        let mut other = staged.identity.clone();
        other.file_id = Some("FFFFFFFFFFFFFFFF".into());
        let error = opened.rename_noreplace(from, to, false, &other).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{error}");
        assert!(!target.exists(), "another object's handle publishes nothing");
        assert!(staging.exists(), "the stage keeps its name");
        opened.rename_noreplace(from, to, false, &staged.identity).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"master bytes");
        assert!(!staging.exists());
    }

    /// Review 2113-1, blocker 3: removing the stage's name can't be bound to
    /// the staged object, so cleanup leaves the name; a replacement that took
    /// it survives.
    #[cfg(unix)]
    #[test]
    fn stage_cleanup_never_removes_a_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
        fs::write(&source, b"master bytes").unwrap();
        crate::inventory::with_inode_only_ids(|| {
            let root = root_at(temp.path());
            let (staging, staged) = stage(&root, &source, &target, None).unwrap();
            fs::remove_file(&staging).unwrap();
            fs::write(&staging, b"master bytes").unwrap();
            drop_stage(Some(&staging), Some(&staged));
            assert_eq!(fs::read(&staging).unwrap(), b"master bytes", "the replacement survives");
        });
    }
}
