// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's calibration process commands and the file work behind each
//! step: Stack launches the chosen application on the output folder, Detect
//! reads the folder's settled masters, Import copies the master into the
//! Calibration location under its naming template without replacing a file,
//! Register records it (D-W93: no raw inputs), and Raws moves the session's
//! frames to the OS Trash through the custody checks.

use std::collections::BTreeSet;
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
    InputForm, InputKind, LibraryError, LocationLifecycle, LocationRole, NamingFrameType,
    NativePath, OpenCalibrationProcess, ProcessReason, StepState,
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
        let effects = Effects { library: self, host };
        super::stack(&mut process, &effects, &Store(self), profile_id, output_folder, &now())
            .await?;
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
        for mut process in self.catalog().calibration_processes().await? {
            let revision = process.revision;
            let effects = Effects { library: self, host };
            if relaunch && super::recover(&mut process) {
                self.catalog().save_calibration_process(&mut process).await?;
                super::advance(&mut process, &effects, &Store(self), keep, &now()).await?;
            }
            if process.steps.detect.state == StepState::Running {
                let outcome =
                    super::detect(&mut process, &effects, &Store(self), keep, false, &now()).await;
                if let Err(error) = outcome {
                    tracing::warn!(%error, process = %process.id, "calibration watch pass failed");
                }
            }
            if process.revision != revision {
                changed.push(process.id);
            }
        }
        Ok(changed)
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
        let created = folder.clone();
        blocking(move || fs::create_dir_all(&created).map_err(io("output folder"))).await?;
        let launch = ViewLaunch {
            profile_id,
            executable,
            args: profile.launch_args(&folder.to_string_lossy()),
            view: folder,
        };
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
        blocking(move || Ok(settled_master(&folder, kind))).await
    }

    async fn import(&self, process: &CalibrationProcess) -> Result<NativePath, StepError> {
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
        let mut target = root;
        for segment in resolution.relative_path.split('/').filter(|part| !part.is_empty()) {
            target.push(segment);
        }
        let name = source.file_name().map(ToOwned::to_owned).ok_or_else(|| {
            StepError::new(ProcessReason::ImportFailed, "the master names no file")
        })?;
        target.push(name);
        let stored = target.clone();
        blocking(move || Ok(store_copy(&source, &target)))
            .await
            .map_err(step(ProcessReason::ImportFailed))??;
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
        let relative = stored
            .strip_prefix(&root)
            .map_err(|_| {
                StepError::new(ProcessReason::RegisterFailed, "the master left its location")
            })?
            .to_path_buf();
        let read = stored.clone();
        let (fingerprint, header, sha256) = blocking(move || {
            let fingerprint = InventoryProbe::default().fingerprint(&read)?;
            let header = read_header(&read).map_err(LibraryError::MetadataUnreadable)?;
            let sha256 = sha256_of(&read).ok_or_else(|| {
                LibraryError::SourceUnavailable("the master is unreadable".into())
            })?;
            Ok((fingerprint, header, sha256))
        })
        .await
        .map_err(&failed)?;
        let relative = NativePath::from_path(&relative);
        let classification = Rules.classify(&header, &relative).ok_or_else(|| {
            StepError::new(ProcessReason::RegisterFailed, "the stored file is not a master")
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

    async fn trash_raws(&self, process: &CalibrationProcess) -> Result<(), StepError> {
        let failed = step(ProcessReason::TrashFailed);
        let session = self.library.catalog().session(process.session_id).await.map_err(&failed)?;
        let mut evidence = Vec::new();
        let mut roots = BTreeSet::new();
        for asset in &session.assets {
            let location =
                self.library.catalog().location(asset.location_id).await.map_err(&failed)?;
            let root = location.path.to_path_buf().map_err(&failed)?;
            roots.insert(asset.location_id);
            evidence.push((asset.id, asset.fingerprint.clone(), root, asset.relative_path.clone()));
        }
        let trash = Arc::clone(&self.host.trash);
        let frames =
            blocking(move || Ok(retire_all(trash.as_ref(), evidence))).await.map_err(&failed)?;
        let (frames, refusal) = frames;
        if !frames.is_empty() {
            self.library.record_trashed(Uuid::new_v4(), &frames).await.map_err(&failed)?;
        }
        refusal.map_or(Ok(()), |detail| Err(StepError::new(ProcessReason::TrashFailed, detail)))
    }
}

type Evidence = (Uuid, crate::ObservationFingerprint, PathBuf, NativePath);

/// Move each frame to the OS Trash after the custody re-reads it; stops at
/// the first refusal. Returns the frames moved and the refusal.
fn retire_all(trash: &dyn OsTrash, evidence: Vec<Evidence>) -> (Vec<TrashedFrame>, Option<String>) {
    let mut moved = Vec::new();
    for (asset_id, fingerprint, root, relative) in evidence {
        let Ok(relative_path) = relative.to_path_buf() else {
            return (moved, Some(format!("asset {asset_id} has an unreadable path")));
        };
        let path = root.join(relative_path);
        let Some(sha256) = sha256_of(&path) else {
            return (moved, Some(format!("{} is unreadable", path.display())));
        };
        let source = EntryEvidence {
            path: NativePath::from_path(&path),
            root: Some(NativePath::from_path(&root)),
            kind: EntryKind::File,
            fingerprint: crate::ObservationFingerprint { content_sha256: None, ..fingerprint },
            sha256: Some(sha256.clone()),
        };
        match trash::retire(trash, &source, &[], || Ok(())) {
            Retirement::Moved => moved.push(TrashedFrame { asset_id, sha256 }),
            Retirement::Unsupported(reason)
            | Retirement::Blocked(reason)
            | Retirement::Uncertain(reason) => return (moved, Some(reason.detail)),
        }
    }
    (moved, None)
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
            };
            found = Some((modified, detected));
        }
    }
    found.map(|(_, master)| master)
}

/// Copy `source` to `target` without replacing a file: the same bytes
/// already there are the copy a relaunch left; other bytes are Name taken.
fn store_copy(source: &Path, target: &Path) -> Result<(), StepError> {
    let failed =
        |error: std::io::Error| StepError::new(ProcessReason::ImportFailed, error.to_string());
    if fs::symlink_metadata(target).is_ok() {
        return if sha256_of(target).is_some() && sha256_of(target) == sha256_of(source) {
            Ok(())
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
    let temporary = parent.join(format!(".platevault-{}.part", Uuid::new_v4()));
    fs::copy(source, &temporary).map_err(failed)?;
    let installed = fs::hard_link(&temporary, target);
    let _ = fs::remove_file(&temporary);
    match installed {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(StepError::new(
            ProcessReason::NameTaken,
            format!("{} holds another file", target.display()),
        )),
        Err(error) => Err(failed(error)),
    }
}
