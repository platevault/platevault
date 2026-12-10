// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's calibration process commands and the file work behind each
//! step: Stack launches the chosen application on the output folder, Detect
//! reads the folder's settled masters, Import copies the master into the
//! Calibration location under its naming template without replacing a file,
//! Register records it (D-W93: no raw inputs), and Raws moves the session's
//! frames to the OS Trash through the custody checks.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use persistence_library::{InputQuery, SourceProbe, StoredMaster, TrashedFrame};
use uuid::Uuid;

use super::{ProcessEffects, ProcessStore, StepError};
use crate::calibration::Rules;
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::handoff::{ViewLaunch, ViewLauncher};
use crate::import::{naming_metadata, read_header, sha256_of};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{
    CalibrationProcess, CalibrationRules, CandidateRef, DetectedMaster, EntryEvidence, EntryKind,
    FrozenRaw, InputForm, InputKind, KeptCopy, LibraryError, LocationLifecycle, LocationRole,
    NamingFrameType, NativePath, OpenCalibrationProcess, ProcessReason, RawMove, RawMoveState,
    StepState,
};

/// A master's last write must be this old before Detect takes it as done.
const SETTLED: Duration = Duration::from_secs(10);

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
        let query = InputQuery { form: Some(InputForm::RawSet), ..InputQuery::default() };
        let raws: Vec<(Uuid, InputKind)> = self
            .calibration_inputs(&query)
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
        let mut process = self.catalog().calibration_process(id).await?;
        // Each attempt writes into a folder of its own, created empty by the
        // launch, so no earlier run's or other set's output is detected.
        let attempt = output_folder.to_path_buf()?.join(format!("PlateVault {}", Uuid::new_v4()));
        process.raws_frozen = self.freeze_raws(&process).await?;
        let effects = Effects { library: self, host };
        let attempt = NativePath::from_path(&attempt);
        super::stack(&mut process, &effects, &Store(self), profile_id, attempt, &now()).await?;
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

    /// The user confirms one frame whose move to the OS Trash did not report
    /// its outcome is in the OS Trash: it is recorded as trashed under the
    /// process's operation. Only an Uncertain frame can be confirmed.
    ///
    /// # Errors
    /// `InvalidInput` when the frame's move is not uncertain.
    pub async fn calibration_confirm_trashed(
        &self,
        id: Uuid,
        asset_id: Uuid,
    ) -> Result<CalibrationProcess, LibraryError> {
        let _ = (id, asset_id);
        Err(LibraryError::InvalidInput("not supported yet".into()))
    }

    /// Cancel a running stack: Stack is To do again; nothing moves.
    ///
    /// # Errors
    /// `InvalidInput` when the process is not stacking.
    pub async fn calibration_cancel_stack(
        &self,
        id: Uuid,
    ) -> Result<CalibrationProcess, LibraryError> {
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
        let mut process = self.catalog().calibration_process(id).await?;
        super::retry(&mut process)?;
        self.catalog().save_calibration_process(&mut process).await?;
        if process.steps.detect.state == StepState::Running {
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
        let effects = Effects { library: self, host };
        if relaunch {
            if let Err(error) = self.recover_one(process, &effects, keep).await {
                tracing::warn!(%error, process = %process.id, "calibration recovery failed");
                return false;
            }
        }
        if process.steps.detect.state == StepState::Running {
            let outcome = super::detect(process, &effects, &Store(self), keep, false, &now()).await;
            warn_failed(process, outcome.err());
        }
        true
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

    /// The set's raw frames of its kind as they are now, for Stack to hand
    /// over and Raws to move only while they still hold these bytes.
    async fn freeze_raws(
        &self,
        process: &CalibrationProcess,
    ) -> Result<Vec<FrozenRaw>, LibraryError> {
        let session = self.catalog().session(process.session_id).await?;
        let mut frames = Vec::new();
        for asset in &session.assets {
            let location = self.catalog().location(asset.location_id).await?;
            frames.push((asset.id, location.path.to_path_buf()?, asset.relative_path.clone()));
        }
        let kind = process.kind;
        let frozen = blocking(move || {
            let mut frozen = Vec::new();
            for (asset_id, root, relative) in frames {
                let path = root.join(relative.to_path_buf()?);
                let header = read_header(&path).map_err(LibraryError::MetadataUnreadable)?;
                let raw = Rules.classify(&header, &relative);
                if !raw.is_some_and(|class| class.master.is_none() && class.kind == kind) {
                    continue;
                }
                let fingerprint = InventoryProbe::default().fingerprint(&path)?;
                let sha256 = sha256_of(&path).ok_or_else(|| {
                    LibraryError::SourceUnavailable(format!("{} is unreadable", path.display()))
                })?;
                frozen.push(FrozenRaw {
                    asset_id,
                    root: NativePath::from_path(&root),
                    relative_path: relative,
                    fingerprint: crate::ObservationFingerprint {
                        content_sha256: None,
                        ..fingerprint
                    },
                    sha256,
                });
            }
            Ok(frozen)
        })
        .await?;
        if frozen.is_empty() {
            return Err(LibraryError::InvalidInput("the raw set holds no raw frames".into()));
        }
        Ok(frozen)
    }

    async fn detect_one(
        &self,
        id: Uuid,
        host: &ProcessHost,
        explicit: bool,
    ) -> Result<CalibrationProcess, LibraryError> {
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
        let mut inputs = Vec::with_capacity(process.raws_frozen.len());
        for raw in &process.raws_frozen {
            let path = raw.root.to_path_buf()?.join(raw.relative_path.to_path_buf()?);
            // shortcut: arguments carry UTF-8 paths only; a non-UTF-8 raw path
            // refuses Stack until profiles take a file list.
            let path = path.to_str().map(ToOwned::to_owned).ok_or_else(|| {
                LibraryError::invalid_field("raws", "a raw frame's path is not UTF-8")
            })?;
            inputs.push(path);
        }
        let output = folder.to_str().map(ToOwned::to_owned).ok_or_else(|| {
            LibraryError::invalid_field("outputFolder", "the output folder is not UTF-8")
        })?;
        let created = folder.clone();
        blocking(move || {
            if let Some(parent) = created.parent() {
                fs::create_dir_all(parent).map_err(io("output folder"))?;
            }
            // A new, empty folder per attempt: an existing one is refused.
            fs::create_dir(&created).map_err(io("output folder"))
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
        blocking(move || {
            Ok(settled_master(&folder, kind).and_then(|mut master| {
                master.sha256 = Some(sha256_of(&master.path.to_path_buf().ok()?)?);
                Some(master)
            }))
        })
        .await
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
        let read = stored.clone();
        let (fingerprint, header, sha256) = blocking(move || {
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
        };
        let id = self.library.catalog().register_process_master(&master).await.map_err(&failed)?;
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
            if journaled == Some(RawMoveState::Moved) {
                continue;
            }
            let gone = matches!(
                fs::symlink_metadata(&path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            );
            match journaled {
                // The user's Retry after an uncertain move confirms it: the
                // frame is recorded as trashed under the same operation.
                Some(RawMoveState::Uncertain) if gone => {
                    self.record_moved(process, operation, &raw).await?;
                    continue;
                }
                Some(RawMoveState::Intent) if gone => {
                    set_journal(process, raw.asset_id, RawMoveState::Uncertain);
                    store.save(process).await.map_err(&failed)?;
                    return Err(unconfirmed(&path));
                }
                None if gone => {
                    return Err(StepError::new(
                        ProcessReason::TrashFailed,
                        format!("{} is gone and no move of it was journaled", path.display()),
                    ));
                }
                _ => {}
            }
            set_journal(process, raw.asset_id, RawMoveState::Intent);
            store.save(process).await.map_err(&failed)?;
            let source = EntryEvidence {
                path: NativePath::from_path(&path),
                root: Some(raw.root.clone()),
                kind: EntryKind::File,
                fingerprint: raw.fingerprint.clone(),
                sha256: Some(raw.sha256.clone()),
            };
            let (trash, kept) = (Arc::clone(&self.host.trash), kept.clone());
            let retirement =
                blocking(move || Ok(trash::retire(trash.as_ref(), &source, &[kept], || Ok(()))))
                    .await
                    .map_err(&failed)?;
            match retirement {
                Retirement::Moved => self.record_moved(process, operation, &raw).await?,
                Retirement::Uncertain(_) => {
                    set_journal(process, raw.asset_id, RawMoveState::Uncertain);
                    store.save(process).await.map_err(&failed)?;
                    return Err(unconfirmed(&path));
                }
                Retirement::Unsupported(reason) | Retirement::Blocked(reason) => {
                    process.raws_journal.retain(|entry| entry.asset_id != raw.asset_id);
                    store.save(process).await.map_err(&failed)?;
                    return Err(StepError::new(ProcessReason::TrashFailed, reason.detail));
                }
            }
        }
        Ok(())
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

    async fn record_moved(
        &self,
        process: &mut CalibrationProcess,
        operation: Uuid,
        raw: &FrozenRaw,
    ) -> Result<(), StepError> {
        let failed = step(ProcessReason::TrashFailed);
        let frame = TrashedFrame { asset_id: raw.asset_id, sha256: raw.sha256.clone() };
        self.library.record_trashed(operation, &[frame]).await.map_err(&failed)?;
        set_journal(process, raw.asset_id, RawMoveState::Moved);
        Store(self.library).save(process).await.map_err(&failed)
    }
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
             Retry records it as trashed once you confirm it is in the OS Trash",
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

/// The newest settled master of `kind` directly in `folder`.
fn settled_master(folder: &Path, kind: InputKind) -> Option<DetectedMaster> {
    let entries = fs::read_dir(folder).ok()?;
    let now = SystemTime::now();
    let mut found: Option<(SystemTime, DetectedMaster)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        let Ok(modified) = metadata.modified() else { continue };
        if !metadata.is_file() || now.duration_since(modified).unwrap_or_default() < SETTLED {
            continue;
        }
        let Ok(header) = read_header(&path) else { continue };
        let relative = NativePath::from_path(Path::new(entry.file_name().as_os_str()));
        let Some(class) = Rules.classify(&header, &relative) else { continue };
        let Some(master) = class.master.filter(|_| class.kind == kind) else { continue };
        if found.as_ref().is_none_or(|(newest, _)| modified > *newest) {
            let detected = DetectedMaster {
                path: NativePath::from_path(&path),
                stack_count: master.stack_count,
                sha256: None,
            };
            found = Some((modified, detected));
        }
    }
    found.map(|(_, master)| master)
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

/// Copy `source` to `target` below `root` without replacing a file, only
/// while `source` holds the `expected` bytes; returns the stored SHA-256.
/// The same bytes already there are the copy a relaunch left; other bytes
/// are Name taken.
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
        return if sha256_of(target).as_deref() == Some(sha256.as_str()) {
            Ok(sha256)
        } else {
            Err(StepError::new(
                ProcessReason::NameTaken,
                format!("{} holds another file", target.display()),
            ))
        };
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
    let temporary = parent.join(format!(".platevault-{}.part", Uuid::new_v4()));
    fs::copy(source, &temporary).map_err(failed)?;
    let installed = fs::hard_link(&temporary, target);
    let _ = fs::remove_file(&temporary);
    match installed {
        Ok(()) if sha256_of(target).as_deref() == Some(sha256.as_str()) => Ok(sha256),
        Ok(()) => Err(StepError::new(
            ProcessReason::ImportFailed,
            format!("{} does not hold the master's bytes", target.display()),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(StepError::new(
            ProcessReason::NameTaken,
            format!("{} holds another file", target.display()),
        )),
        Err(error) => Err(failed(error)),
    }
}
