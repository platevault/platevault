// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[cfg(feature = "test-pacing")]
use super::super::pacing;
#[allow(clippy::wildcard_imports)]
use super::*;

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
    pub(super) async fn commit_master(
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
        pacing::before_register_writer(&stored);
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
            pacing::after_register_commit(&committed);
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
    pub(super) async fn plan_target(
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
            pacing::refuse_read(process.id, "naming overrides")?;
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
    pub(super) async fn place_guarded(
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
    pub(super) async fn finish_copy(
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
            if pacing::copy_stop(target, point) || pacing::take_stopped(target) {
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
    pub(super) fn installed(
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
