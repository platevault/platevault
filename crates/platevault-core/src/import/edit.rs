// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// Save a mounted folder under a name, for Import new.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or a path that is not a real folder;
    /// `Conflict` when the folder is already saved.
    pub async fn save_import_source(
        &self,
        name: String,
        path: NativePath,
    ) -> Result<SavedSource, LibraryError> {
        let root = path.to_path_buf()?;
        let availability = blocking(move || Ok(folder_availability(&root))).await?;
        if availability != Availability::Available {
            return Err(LibraryError::InvalidInput(format!(
                "{} is not a readable folder ({availability:?})",
                path.display()
            )));
        }
        self.catalog().save_import_source(&name, &path).await
    }

    /// Every saved source with whether its folder can be read now. Each
    /// look moves the source's availability epoch when it finds the folder
    /// gone or back (STO-IMP-FR-06), so every preview of it reads again.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn import_sources(&self) -> Result<Vec<SavedSourceView>, LibraryError> {
        let sources = self.catalog().import_sources().await?;
        let mut views = Vec::with_capacity(sources.len());
        for source in sources {
            // The availability listed is the look recorded (STO-IMP-FR-06).
            let (_, seen) = self.observe(&source.path).await?;
            views.push(SavedSourceView { source, availability: seen.availability });
        }
        Ok(views)
    }

    /// Preview an import of every frame below a source folder. Nothing is
    /// written to any location; the preview is recorded for the user's
    /// choices and Start.
    ///
    /// # Errors
    /// `NotFound` for an unknown saved source; `SourceUnavailable` when the
    /// folder is not mounted or cannot be listed; catalog failures.
    pub async fn preview_import(
        &self,
        source: ImportSourceSpec,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let (source_id, source_path) = match source {
            ImportSourceSpec::Saved { id } => {
                (Some(id), self.catalog().import_source(id).await?.path)
            }
            ImportSourceSpec::Folder { path } => (None, path),
        };
        let result = async {
            let start = self.source_epoch(&source_path).await?;
            let (root, source_identity) = observe_source(&source_path).await?;
            let (mut items, _) =
                self.settled_pass(&source_path, &root, None, start, Vec::new(), check).await?;
            // One read of the inputs: the preview is routed, recorded and shown
            // with them (a Settings write after this read is not in the view).
            let defaults = self.framing_margins().await?;
            let (generation, saved) = self.saved_targets_at().await?;
            let cameras = self.catalog().cameras().await?;
            let margins = defaults;
            self.route(source_id, Uuid::nil(), &[], &margins, (generation, &saved), &mut items)
                .await?;
            let receiving = self.receiving_subjects(&items, &margins, &cameras, false).await?;
            let inputs = decision::Inputs { defaults, generation, saved, cameras, receiving };
            decision::mark_shown(&mut items, &inputs.snapshot(&margins));
            let draft =
                ImportDraft { source_id, source_path: source_path.clone(), source_identity, items };
            Ok((self.catalog().record_import(&draft).await?, inputs))
        }
        .await;
        let (record, inputs) = self.recording_loss(&source_path, result).await?;
        self.saved_view(record, inputs).await
    }

    /// Check the source again: settling files that held still are offered,
    /// changed files settle again, new files are added, and every item is
    /// routed again (a saved naming template or a new location takes effect).
    /// The source's identity is recorded again with them: a file whose
    /// reviewed evidence came from another folder at this path settles again.
    /// A file is kept on its evidence only while the source's availability
    /// epoch is the one it was read under (STO-IMP-FR-06); the write needs
    /// the epoch the pass ended in to be current.
    ///
    /// # Errors
    /// `Conflict` for a stale revision or an epoch moved by a loss seen
    /// during the write; `InvalidInput` once started;
    /// `SourceUnavailable` while the source folder is offline.
    pub async fn recheck_import(
        &self,
        id: Uuid,
        expected_revision: u64,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let record = self.preview_record(id, expected_revision).await?;
        let path = record.source_path.clone();
        let result = async {
            let start = self.source_epoch(&record.source_path).await?;
            let (root, source_identity) = observe_source(&record.source_path).await?;
            let margins = self.import_margins(&record).await?;
            let (mut items, epoch) = self
                .settled_pass(&record.source_path, &root, Some(id), start, record.items, check)
                .await?;
            self.replan(record.source_id, id, &record.choices, &margins, &mut items).await?;
            let (record, _) = self
                .catalog()
                .revise_import(
                    id,
                    expected_revision,
                    Some(epoch.epoch),
                    &source_identity,
                    &record.choices,
                    record.split_override.as_ref(),
                    &items,
                )
                .await?;
            Ok(record)
        }
        .await;
        let record = self.recording_loss(&path, result).await?;
        self.import_view(record).await
    }

    /// Add the frames of another folder to this preview, so calibration the
    /// review found missing can come from outside the source (STO-IMP-FR-03,
    /// STO-IMP-AC-11). The folder's frames join the same import, settle and
    /// route like the source's own, and the review reads them at once.
    /// Selecting an added folder again, by the path it was added with, lists
    /// it again: a frame that arrived in it since joins under the identity
    /// the folder was approved with. A recheck keeps the folder's frames; it
    /// does not list it again.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `InvalidInput` once started, for a
    /// folder inside the source or an added folder, another folder now at an
    /// added folder's path, or one with no new frame; `SourceUnavailable`
    /// while either folder is offline.
    pub async fn add_import_folder(
        &self,
        id: Uuid,
        expected_revision: u64,
        folder: NativePath,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let record = self.preview_record(id, expected_revision).await?;
        let path = record.source_path.clone();
        let result = async {
            let start = self.source_epoch(&record.source_path).await?;
            let (root, source_identity) = observe_source(&record.source_path).await?;
            let (extra, extra_identity) = observe_source(&folder).await?;
            let reselected = record
                .items
                .iter()
                .filter_map(|item| item.added_root.as_ref())
                .find(|added| added.path == folder);
            let approved = match reselected {
                Some(added) if same_identity(&extra_identity, &added.identity) => added.clone(),
                Some(_) => {
                    return Err(LibraryError::InvalidInput(format!(
                        "{} is another folder than the one added to the import",
                        folder.display()
                    )));
                }
                None => {
                    refuse_included(&record, &root, &extra, &folder).await?;
                    ImportRoot { path: folder.clone(), identity: extra_identity }
                }
            };
            let listing = extra.clone();
            let listed = blocking(move || list_frames(&listing)).await?;
            let margins = self.import_margins(&record).await?;
            let mut items = record.items;
            let known = items.len();
            add_listed(&mut items, &extra, &listed, Some(&approved))?;
            if items.len() == known {
                return Err(LibraryError::InvalidInput(format!(
                    "{} holds no frame the import does not have",
                    folder.display()
                )));
            }
            let (mut items, epoch) = self
                .settled_pass(&record.source_path, &root, Some(id), start, items, check)
                .await?;
            self.replan(record.source_id, id, &record.choices, &margins, &mut items).await?;
            let (record, _) = self
                .catalog()
                .revise_import(
                    id,
                    expected_revision,
                    Some(epoch.epoch),
                    &source_identity,
                    &record.choices,
                    record.split_override.as_ref(),
                    &items,
                )
                .await?;
            Ok(record)
        }
        .await;
        let record = self.recording_loss(&path, result).await?;
        self.import_view(record).await
    }

    /// Set (or clear) the frame type of a preview item; an Unclassified frame
    /// is offered once it has one.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown item;
    /// `InvalidInput` once started.
    pub async fn set_import_type(
        &self,
        id: Uuid,
        expected_revision: u64,
        seq: u32,
        frame_type: Option<NamingFrameType>,
    ) -> Result<ImportOperation, LibraryError> {
        self.revise_preview(id, expected_revision, |record, _| {
            let record = preview_item(&mut record.items, id, seq)?;
            record.item.user_type = frame_type;
            decision::answered(record, &ImportDecisionKind::FrameType);
            Ok(())
        })
        .await
    }

    /// Leave a preview item out of the import, or take it back in.
    ///
    /// # Errors
    /// As [`Self::set_import_type`].
    pub async fn set_import_excluded(
        &self,
        id: Uuid,
        expected_revision: u64,
        seq: u32,
        excluded: bool,
    ) -> Result<ImportOperation, LibraryError> {
        self.revise_preview(id, expected_revision, |record, _| {
            let record = preview_item(&mut record.items, id, seq)?;
            record.item.excluded = excluded;
            decision::answered(record, &ImportDecisionKind::LeaveOut);
            Ok(())
        })
        .await
    }

    /// Choose the location a role's items go to when the role has several.
    ///
    /// # Errors
    /// `InvalidInput` for a retired location, one of another role or the
    /// Results role; otherwise as [`Self::set_import_type`].
    pub async fn choose_import_location(
        &self,
        id: Uuid,
        expected_revision: u64,
        role: LocationRole,
        location_id: Uuid,
    ) -> Result<ImportOperation, LibraryError> {
        self.preview_record(id, expected_revision).await?;
        let location = self.catalog().location(location_id).await?;
        if role == LocationRole::Results
            || location.role != role
            || location.lifecycle != LocationLifecycle::Active
        {
            return Err(LibraryError::InvalidInput(format!(
                "{} is not an active {role:?} location",
                location.name
            )));
        }
        self.revise_preview(id, expected_revision, |record, _| {
            record.choices.retain(|chosen| chosen.role != role);
            record.choices.push(ImportChoice { role, location_id });
            Ok(())
        })
        .await
    }

    /// Choose the Target the session holding item `seq` files under, or
    /// Unclassified (`None`), in place of the one its pointing matches
    /// (D-W129, J31 S5a/S9). The choice alone files the session: its lights'
    /// `{target}` folder and, once indexed, the Target confirmed on the
    /// sessions they form. Nothing is written to any location.
    ///
    /// # Errors
    /// `NotFound` for a Target neither saved nor in the bundled index;
    /// `InvalidInput` for an item in no session; otherwise as
    /// [`Self::set_import_type`].
    pub async fn choose_import_target(
        &self,
        id: Uuid,
        expected_revision: u64,
        seq: u32,
        target_id: Option<Uuid>,
    ) -> Result<ImportOperation, LibraryError> {
        self.checked_view(id, expected_revision).await?;
        let choice = match target_id {
            Some(target_id) => ImportTargetChoice::Target { target_id },
            None => ImportTargetChoice::Unclassified,
        };
        self.revise_preview(id, expected_revision, |record, token| {
            // The Target must be one the checked token holds.
            if let Some(target_id) = target_id {
                if self.known_target(&token.inputs().saved, target_id).is_none() {
                    return Err(LibraryError::NotFound(format!("target {target_id}")));
                }
            }
            review::choose_target(&mut record.items, seq, token.margins(), choice)
        })
        .await
    }

    /// The preview as the token of `expected_revision` shows it: `Conflict`
    /// for another revision or a started import, before anything the edit
    /// names is resolved against it.
    pub(super) async fn checked_view(
        &self,
        id: Uuid,
        expected_revision: u64,
    ) -> Result<ImportOperation, LibraryError> {
        let current = self.import_operation(id).await?;
        if current.revision != expected_revision || current.state != ImportState::Previewed {
            return Err(LibraryError::Conflict {
                id,
                current: current.revision,
                successors: Vec::new(),
            });
        }
        Ok(current)
    }

    /// Answer one calibration kind of the new light session holding `seq`
    /// (LIB-FR-24): Accept its suggestion, No, or Later; `None` takes the
    /// answer back and leaves the kind to matching. Applied once the
    /// session's lights are indexed.
    ///
    /// Accept names the input the review showed in `shown`: the suggestion is
    /// read again now, because the import revision does not move when the
    /// library does, and Accept pins only that input.
    ///
    /// # Errors
    /// `InvalidInput` for an item in no session, or an Accept without `shown`;
    /// `Conflict` when the suggestion is no longer `shown`, so the review
    /// reads the preview again; otherwise as [`Self::set_import_type`].
    pub async fn choose_import_calibration(
        &self,
        id: Uuid,
        expected_revision: u64,
        seq: u32,
        kind: InputKind,
        choice: Option<ImportCalibrationChoice>,
        shown: Option<&ImportCalibrationInput>,
    ) -> Result<ImportOperation, LibraryError> {
        self.preview_record(id, expected_revision).await?;
        let reviewed = if choice == Some(ImportCalibrationChoice::Accept) {
            let shown = shown.ok_or_else(|| {
                LibraryError::InvalidInput(format!(
                    "Accept names the {} input the review showed",
                    kind.as_str()
                ))
            })?;
            let current = self.checked_view(id, expected_revision).await?;
            let state = current
                .sessions
                .iter()
                .find(|session| session.items.contains(&seq))
                .and_then(|session| session.calibration.iter().find(|review| review.kind == kind))
                .map(|review| &review.state);
            match state {
                Some(
                    ImportKindState::Suggested { input, .. } | ImportKindState::Pinned { input },
                ) if input == shown => Some(input.clone()),
                Some(ImportKindState::Suggested { .. } | ImportKindState::Pinned { .. }) => {
                    // The library changed under the review: show it again.
                    return Err(LibraryError::Conflict {
                        id,
                        current: current.revision,
                        successors: Vec::new(),
                    });
                }
                _ => {
                    return Err(LibraryError::InvalidInput(format!(
                        "the session of item {seq} has no {} suggestion to accept",
                        kind.as_str()
                    )))
                }
            }
        } else {
            None
        };
        // The answer binds to its subject as the review showed it, and the
        // revision appends it to the answer log in the same transaction
        // (`revise_import`). It is applied by `answers::settle_answers` once
        // its frames are indexed: the one path that writes a review answer
        // to the library.
        self.revise_preview(id, expected_revision, |record, token| {
            review::choose_calibration(
                &mut record.items,
                seq,
                token.margins(),
                kind,
                choice,
                reviewed.as_ref(),
            )
        })
        .await
    }

    /// Tick (or untick) one library session to repin to the raw set the
    /// import's calibration frame `seq` belongs to: an "Also use for" or
    /// "Better for" opt-in (LIB-FR-25, LIB-FR-29). Applied once the raw set
    /// is indexed; a session the raw set no longer passes is left as it is.
    ///
    /// # Errors
    /// `InvalidInput` for an item that is not a calibration frame of this
    /// import, or a session the review does not offer it; otherwise as
    /// [`Self::set_import_type`].
    pub async fn choose_import_repin(
        &self,
        id: Uuid,
        expected_revision: u64,
        seq: u32,
        session_id: Uuid,
        ticked: bool,
    ) -> Result<ImportOperation, LibraryError> {
        let current = self.checked_view(id, expected_revision).await?;
        let set =
            current.receiving.iter().find(|set| set.items.contains(&seq)).ok_or_else(|| {
                LibraryError::InvalidInput(format!(
                    "item {seq} is in no calibration set of the import"
                ))
            })?;
        let offered = set
            .also_use_for
            .iter()
            .chain(&set.better_for)
            .any(|receiver| receiver.session_id == session_id);
        if ticked && !offered {
            return Err(LibraryError::InvalidInput(format!(
                "session {session_id} is not offered this calibration set"
            )));
        }
        let reviewed = if ticked {
            let status =
                self.catalog().session_calibration(session_id, InventoryProbe::default()).await?;
            Some(status.calibration.kind(set.kind).clone())
        } else {
            None
        };
        // The tick is an answer about every frame of the set (LIB-FR-24), as
        // for a calibration answer: bound and logged by the revision.
        let items = set.items.clone();
        self.revise_preview(id, expected_revision, |record, _| {
            for record in record.items.iter_mut().filter(|r| items.contains(&r.item.seq)) {
                let item = &mut record.item;
                item.repin_opt_ins.retain(|known| known.session_id != session_id);
                if let Some(reviewed) = reviewed.clone() {
                    item.repin_opt_ins.push(ImportRepinOptIn { session_id, reviewed });
                }
                decision::answered(record, &ImportDecisionKind::Repin { session_id });
            }
            Ok(())
        })
        .await
    }

    /// Choose which camera the darks or bias `seqs` were taken with, when
    /// their header model names several cameras of the rigs (LIB-FR-26,
    /// LIB-AC-28). Once indexed, the sessions they form are confirmed on that
    /// camera, so they match by its alias rather than by model. Nothing is
    /// written to any location.
    ///
    /// # Errors
    /// `InvalidInput` when an item asks no camera question or `camera_id` is
    /// not one of its choices; otherwise as [`Self::set_import_type`].
    pub async fn choose_import_camera(
        &self,
        id: Uuid,
        expected_revision: u64,
        seqs: &[u32],
        camera_id: Uuid,
    ) -> Result<ImportOperation, LibraryError> {
        self.preview_record(id, expected_revision).await?;
        if seqs.is_empty() {
            return Err(LibraryError::InvalidInput("choose the frames the camera took".into()));
        }
        self.revise_preview(id, expected_revision, |record, token| {
            // The candidates the checked token showed, never a later read.
            let cameras = &token.inputs().cameras;
            for seq in seqs {
                let record = record
                    .items
                    .iter_mut()
                    .find(|record| record.item.seq == *seq)
                    .ok_or_else(|| LibraryError::InvalidInput(format!("no item {seq}")))?;
                let offered = match camera_choice_state(record, cameras) {
                    CameraChoiceState::NotNeeded | CameraChoiceState::Resolved { .. } => false,
                    CameraChoiceState::Valid { candidates, .. }
                    | CameraChoiceState::NeedsAnswer { candidates } => {
                        candidates.contains(&camera_id)
                    }
                };
                if !offered {
                    return Err(LibraryError::InvalidInput(format!(
                        "item {seq} offers no camera {camera_id} to choose"
                    )));
                }
                record.item.camera_choice = Some(camera_id);
                decision::answered(record, &ImportDecisionKind::Camera);
            }
            Ok(())
        })
        .await
    }

    /// Give this import its own centre and rotation limits, or (`None`) split
    /// it with the Settings default again (CF2). Only this import's sessions
    /// change; the Settings default and every other import keep theirs.
    ///
    /// # Errors
    /// `InvalidInput` for limits out of range; otherwise as
    /// [`Self::set_import_type`].
    pub async fn set_import_split_limits(
        &self,
        id: Uuid,
        expected_revision: u64,
        limits: Option<SplitLimits>,
    ) -> Result<ImportOperation, LibraryError> {
        self.preview_record(id, expected_revision).await?;
        if let Some(limits) = &limits {
            limits.validate()?;
        }
        self.revise_preview(id, expected_revision, |record, _| {
            record.split_override = limits;
            Ok(())
        })
        .await
    }

    /// Use Settings (063 FR-029): drop this import's own limits over
    /// `expected_revision`, so it splits with the Settings default again.
    /// Answers the Undo, holding the limits it dropped as recorded at that
    /// revision; `None` when the import had none.
    ///
    /// # Errors
    /// As [`Self::set_import_split_limits`].
    pub async fn use_settings_split(
        &self,
        id: Uuid,
        expected_revision: u64,
    ) -> Result<Option<crate::UndoToken>, LibraryError> {
        let mut dropped = false;
        // The token comes from the committed write alone: no read after the
        // commit can turn a committed write into a reported failure.
        let (record, before, _) = self
            .revise_record(id, expected_revision, |record, _| {
                dropped = record.split_override.take().is_some();
                Ok(())
            })
            .await?;
        Ok(dropped.then(|| {
            self.issue_entry(
                format!("import/{id}"),
                record.revision,
                crate::undo::Entry::ImportSplit { id, before, after: record.revision },
            )
        }))
    }

    /// Undo of [`Self::use_settings_split`]: put the preview's raw
    /// before-image (`split_override` and every item row) back exactly, with
    /// no rebuild from typed values or the library's current state, while the
    /// import is still at `after`, the revision the action left; the revision
    /// it leaves (063 FR-029). Ok only once committed, and nothing fallible
    /// follows the commit.
    pub(crate) async fn restore_import_split(
        &self,
        id: Uuid,
        before: &persistence_library::ImportBefore,
        after: u64,
    ) -> Result<u64, LibraryError> {
        self.catalog().restore_import(id, after, before).await
    }

    /// The sessions the import's lights would form with `limits`, for import
    /// review to recalculate live as its sliders move (CF2). Reads the
    /// recorded preview and saves nothing.
    ///
    /// # Errors
    /// `InvalidInput` for limits out of range; `NotFound` for an unknown
    /// import.
    pub async fn preview_import_split(
        &self,
        id: Uuid,
        limits: &SplitLimits,
    ) -> Result<Vec<ImportSession>, LibraryError> {
        limits.validate()?;
        let record = self.catalog().import_record(id).await?;
        let margins = FramingMargins { split: *limits, ..self.import_margins(&record).await? };
        let started = record.state != ImportState::Previewed;
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        let view =
            ViewInputs { margins: &margins, targets: (generation, &saved), cameras: &cameras };
        // A what-if for the sliders: no decision is made against it.
        Ok(self.reviewed_sessions(&record.items, &view, started).await?.0)
    }

    /// Merge sessions of the import's lights into one before the import
    /// starts (LIB-FR-24, D-W107). `seqs` name an item of each session; only
    /// sessions that differ in framing alone merge. Nothing is written to any
    /// location or session: indexing records the merge on the frames.
    ///
    /// # Errors
    /// `InvalidInput` for fewer than two sessions, sessions of different
    /// capture keys or an item in no session; otherwise as
    /// [`Self::set_import_type`].
    pub async fn merge_import_sessions(
        &self,
        id: Uuid,
        expected_revision: u64,
        seqs: &[u32],
    ) -> Result<ImportOperation, LibraryError> {
        let label = Uuid::new_v4().to_string();
        self.revise_preview(id, expected_revision, |record, token| {
            review::merge(&mut record.items, seqs, token.margins(), &label)
        })
        .await
    }

    /// Re-split the merged session holding item `seq`: its lights split by
    /// framing again.
    ///
    /// # Errors
    /// `InvalidInput` for a session that was not merged or an item in no
    /// session; otherwise as [`Self::set_import_type`].
    pub async fn resplit_import_session(
        &self,
        id: Uuid,
        expected_revision: u64,
        seq: u32,
    ) -> Result<ImportOperation, LibraryError> {
        self.revise_preview(id, expected_revision, |record, token| {
            review::resplit(&mut record.items, seq, token.margins())
        })
        .await
    }
}
