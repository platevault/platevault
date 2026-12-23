// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's calibration process commands and the file work behind each
//! step: Stack launches the chosen application on the output folder, Detect
//! reads the folder's settled masters, Import copies the master into the
//! Calibration location under its naming template without replacing a file,
//! Register records it (D-W93: no raw inputs), and Raws records that the
//! session's frames stay in place. Only [`Library::calibration_trash_raws`], after the
//! user's confirmation, moves a raw frame.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use persistence_library::{CalibrationInputSummary, InputQuery, SourceProbe, StoredMaster};
use uuid::Uuid;

use super::{LaunchRefusal, ProcessEffects, ProcessStore, StepError, StepFailure};
use crate::calibration::Rules;
use crate::custody::trash::{retire, OsTrash, Retirement};
use crate::custody::{observe_source, same_identity};
use crate::handoff::{ViewLaunch, ViewLauncher};
use crate::import::{naming_metadata, read_header, sha256_of};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{Availability, CaptureEvidence, CaptureMetadata, EvidenceField};
use crate::{
    CalibrationProcess, CalibrationRules, CandidateRef, DetectedMaster, EntryKind, FrozenRaw,
    ImportCopy, InputForm, InputKind, ItemReason, LibraryError, LocationLifecycle, LocationRole,
    MasterBasis, NamingFrameType, NativePath, OpenCalibrationProcess, ProcessReason, RawMove,
    RawMoveState, RawsOutcome, RawsRetirement, RawsTrashRemaining, RawsTrashReport, ReasonCode,
    RetirementBlock, RetirementBlocker, StepState, ToolOutput,
};

mod copy;
mod install_folder;
mod resume;

#[allow(clippy::wildcard_imports)]
use self::copy::*;
#[allow(clippy::wildcard_imports)]
use self::install_folder::*;
#[allow(clippy::wildcard_imports)]
use self::resume::*;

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
        let profile = self.library.catalog().profile(profile_id).await?;
        let executable =
            crate::handoff::launch_executable(profile.executable.as_ref().ok_or_else(|| {
                LibraryError::invalid_field("profile", "the application has no executable")
            })?)?;
        let folder = process.output_folder.as_ref().map(NativePath::to_path_buf).transpose()?;
        let folder = folder.unwrap_or_default();
        // The application the user chose reads the raw frames where they are.
        // Each path goes to the OS as it is: a folder or file name that isn't
        // valid text must not stop the handoff.
        let mut inputs: Vec<OsString> = Vec::with_capacity(process.raws_frozen.len());
        for raw in &process.raws_frozen {
            let path = raw.root.to_path_buf()?.join(raw.relative_path.to_path_buf()?);
            inputs.push(path.into_os_string());
        }
        let created = folder.clone();
        let (prepared, made) = blocking(move || {
            let mut made = false;
            let prepared = prepare_attempt(&created, &mut made);
            Ok((prepared, made))
        })
        .await?;
        let refusal = match prepared {
            Ok(()) => {
                let mut args = profile.launch_args(folder.as_os_str());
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
        // No application ran: the folder this attempt made is PlateVault's
        // own, and still empty. A failed removal keeps it and needs attention.
        let attempt = NativePath::from_path(&folder);
        let removed = blocking(move || Ok(remove_attempt(&folder, made))).await?;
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

/// Create `name` new in the folder `dir` (`O_EXCL`, no link followed) with
/// the source's permission bits `mode`: an entry already there is refused,
/// never replaced, and a private source stays private. Used by Import stages
/// (review 14).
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

/// Make the attempt `folder`, new and empty; `made` is set once it exists.
fn prepare_attempt(folder: &Path, made: &mut bool) -> Result<(), LibraryError> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).map_err(io("output folder"))?;
    }
    // A new, empty folder per attempt: an existing one is refused.
    fs::create_dir(folder).map_err(io("output folder"))?;
    *made = true;
    Ok(())
}

/// Remove the folder a refused attempt made. No application ran, so it is
/// empty; a failed removal is reported and the folder kept.
fn remove_attempt(folder: &Path, made: bool) -> std::io::Result<()> {
    if !made {
        return Ok(());
    }
    #[cfg(test)]
    tests::fail_attempt_removal()?;
    fs::remove_dir(folder)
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

/// Move each frame whose journal entry is not Moved to the OS Trash, each
/// re-verified against the bytes Stack froze immediately before its move,
/// and return the process with every outcome journaled: `Trashed` once all
/// frames are Moved, else `Partial`.
fn trash_frames(current: &CalibrationProcess, trash: &dyn OsTrash) -> CalibrationProcess {
    let mut next = current.clone();
    for entry in &mut next.raws_journal {
        if entry.state == RawMoveState::Moved {
            continue;
        }
        let Some(raw) = current.raws_frozen.iter().find(|raw| raw.asset_id == entry.asset_id)
        else {
            continue;
        };
        let (state, reason) = match trash_frame(raw, trash) {
            Ok(()) => (RawMoveState::Moved, None),
            Err((state, reason)) => (state, Some(reason)),
        };
        entry.state = state;
        entry.reason = reason;
    }
    let all_moved = next.raws_journal.iter().all(|entry| entry.state == RawMoveState::Moved);
    next.raws = Some(if all_moved { RawsOutcome::Trashed } else { RawsOutcome::Partial });
    next
}

fn trash_frame(raw: &FrozenRaw, trash: &dyn OsTrash) -> Result<(), (RawMoveState, ItemReason)> {
    let stayed = |reason| (RawMoveState::Stayed, reason);
    let unavailable = |error: LibraryError| {
        stayed(ItemReason::new(ReasonCode::SourceUnavailable, error.to_string()))
    };
    let root = raw.root.to_path_buf().map_err(unavailable)?;
    let path = root.join(raw.relative_path.relative_path().map_err(unavailable)?);
    let seen = observe_source(&root, &path).map_err(unavailable)?;
    let ours = seen.kind == EntryKind::File
        && same_identity(&seen.fingerprint.identity, &raw.fingerprint.identity)
        && seen.sha256.as_deref() == Some(raw.sha256.as_str());
    if !ours {
        return Err(stayed(ItemReason::new(
            ReasonCode::SourceDrift,
            format!("{} is no longer the frame Stack handed over", path.display()),
        )));
    }
    match retire(trash, &seen, &[], || Ok(())) {
        Retirement::Moved => Ok(()),
        Retirement::Unsupported(reason) | Retirement::Blocked(reason) => Err(stayed(reason)),
        Retirement::Uncertain(reason) => Err((RawMoveState::Uncertain, reason)),
    }
}

fn trash_report(process: &CalibrationProcess) -> RawsTrashReport {
    let remaining: Vec<RawsTrashRemaining> = process
        .raws_journal
        .iter()
        .filter(|entry| entry.state != RawMoveState::Moved)
        .filter_map(|entry| {
            let raw = process.raws_frozen.iter().find(|raw| raw.asset_id == entry.asset_id)?;
            let path = raw.root.to_path_buf().ok()?.join(raw.relative_path.relative_path().ok()?);
            let reason = entry.reason.clone().unwrap_or_else(|| {
                ItemReason::new(ReasonCode::Interrupted, "the move did not finish")
            });
            Some(RawsTrashRemaining {
                asset_id: entry.asset_id,
                path: NativePath::from_path(&path),
                reason,
            })
        })
        .collect();
    RawsTrashReport {
        process_id: process.id,
        revision: process.revision,
        outcome: process.raws.unwrap_or(RawsOutcome::Partial),
        moved: u32::try_from(process.raws_journal.len() - remaining.len()).unwrap_or(u32::MAX),
        remaining,
    }
}

/// A journaled move that never recorded its outcome: the process ended
/// between asking the OS Trash and saving what it did, so where the frame is
/// is unproven. Returns whether anything changed.
fn reconcile_raws(process: &mut CalibrationProcess) -> bool {
    let mut changed = false;
    for entry in &mut process.raws_journal {
        if entry.state == RawMoveState::Intent {
            entry.state = RawMoveState::Uncertain;
            entry.reason = Some(ItemReason::new(
                ReasonCode::Interrupted,
                "the library closed while the frame was being moved to the Trash; review it again",
            ));
            changed = true;
        }
    }
    changed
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
mod tests;
