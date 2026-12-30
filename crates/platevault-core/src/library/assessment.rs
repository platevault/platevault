// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Library {
    /// others were attempted.
    pub(crate) async fn refresh_sessions(
        &self,
        outcome: &CorrectionOutcome,
    ) -> Result<(), LibraryError> {
        let saved = self.saved_targets_at().await?;
        let mut sessions: Vec<Uuid> = outcome.sessions.iter().map(|session| session.id).collect();
        for successor in outcome.lineage.iter().flat_map(|lineage| &lineage.successors) {
            if !sessions.contains(successor) {
                sessions.push(*successor);
            }
        }
        let mut failure = None;
        for session in sessions {
            if let Err(error) = self.refresh_session_suggestion(session, saved.0, &saved.1).await {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    pub(crate) async fn refresh_target_suggestions(
        &self,
        location_id: Uuid,
    ) -> Result<(), LibraryError> {
        let saved = self.saved_targets_at().await?;
        let mut offset = 0_u32;
        loop {
            // Only the ids: each session is read in full when it is assessed.
            let ids = self
                .catalog
                .list_session_ids(&SessionQuery {
                    location_id: Some(location_id),
                    include_superseded: false,
                    filter: None,
                    offset,
                    limit: 1000,
                })
                .await?;
            let count = u32::try_from(ids.len())
                .map_err(|_| LibraryError::PersistenceFailure("session page exceeds u32".into()))?;
            for id in ids {
                match self.refresh_session_suggestion(id, saved.0, &saved.1).await {
                    // Still conflicting after every re-read: the session is marked for
                    // review instead of keeping an assessment nobody recorded. A
                    // session an import holds is left to the refresh after it settles.
                    Err(LibraryError::Conflict { .. }) => {
                        match self.catalog.mark_assessment_conflict(id).await {
                            Err(LibraryError::Conflict { .. }) => {}
                            other => drop(other?),
                        }
                    }
                    other => other?,
                }
            }
            if count < 1000 {
                return Ok(());
            }
            offset = offset.checked_add(count).ok_or_else(|| {
                LibraryError::PersistenceFailure("session index exceeds u32".into())
            })?;
        }
    }

    /// Read, assess and record one session. A `Conflict` means a concurrent writer
    /// (a quality decision, a correction or another location's scan) changed it
    /// after the read: the session is re-read and re-assessed, at most
    /// [`ASSESSMENT_ATTEMPTS`] times, and a superseded session hands over to its
    /// successors. A conflict that persists is returned to the caller.
    pub(super) async fn refresh_session_suggestion(
        &self,
        session_id: Uuid,
        generation: u64,
        saved: &[TargetCandidate],
    ) -> Result<(), LibraryError> {
        let mut queue = vec![session_id];
        let mut visited = Vec::new();
        while let Some(id) = queue.pop() {
            if visited.contains(&id) {
                continue;
            }
            visited.push(id);
            let mut attempt = 0;
            loop {
                attempt += 1;
                let detail = self.catalog.session(id).await?;
                if !detail.summary.successors.is_empty() {
                    queue.extend(detail.summary.successors);
                    break;
                }
                match self.record_assessment(&detail, generation, saved).await {
                    Ok(()) => break,
                    Err(LibraryError::Conflict { successors, .. }) if !successors.is_empty() => {
                        queue.extend(successors);
                        break;
                    }
                    Err(LibraryError::Conflict { .. }) if attempt < ASSESSMENT_ATTEMPTS => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    /// Assess one read of a session and record the result against exactly that read.
    ///
    /// # Errors
    /// `Conflict` when the session changed after `detail` was read.
    pub(super) async fn record_assessment(
        &self,
        detail: &SessionDetail,
        generation: u64,
        saved: &[TargetCandidate],
    ) -> Result<(), LibraryError> {
        let session_id = detail.summary.session.id;
        // One frame per logical capture: identical copies are one observation.
        let frames = detail
            .members
            .iter()
            .filter_map(|member| {
                detail.assets.iter().find(|asset| member.copies.contains(&asset.id))
            })
            .map(crate::Asset::target_frame)
            .collect::<Vec<_>>();
        let assessments = self.targets.candidates_for_frames(&frames, saved);
        // Only the library's own Targets associate or ask for a review; seed
        // rows are offers to choose from and never change the session (J28 S13).
        let library: Vec<&crate::targets::TargetAssessment> = assessments
            .iter()
            .filter(|assessment| saved.iter().any(|target| target.id == assessment.candidate.id))
            .collect();
        let mut qualified =
            library.iter().filter(|assessment| assessment.state == AssociationState::Suggested);
        let first = qualified.next();
        let unique = first.filter(|_| qualified.next().is_none());
        let (subject_id, state, evidence, provenance) = if let Some(assessment) = unique {
            (
                Some(assessment.candidate.id),
                AssociationState::Suggested,
                assessment.evidence.clone(),
                assessment.provenance.clone(),
            )
        } else {
            let review = library.iter().any(|assessment| {
                matches!(
                    assessment.state,
                    AssociationState::Suggested | AssociationState::NeedsReview
                )
            });
            let state =
                if review { AssociationState::NeedsReview } else { AssociationState::Unresolved };
            (
                None,
                state,
                vec![crate::EvidenceItem::Unknown { field: "qualified unique target".into() }],
                crate::Provenance::Inferred { rule: crate::targets::ASSOCIATION_RULE.into() },
            )
        };
        #[cfg(test)]
        if self
            .forced_conflicts
            .try_update(Ordering::AcqRel, Ordering::Acquire, |left| left.checked_sub(1))
            .is_ok()
        {
            return Err(LibraryError::Conflict {
                id: session_id,
                current: detail.summary.session.grouping_revision,
                successors: Vec::new(),
            });
        }
        let recorded = self
            .catalog
            .record_suggestions(&[SuggestedAssociation {
                session_id,
                grouping_revision: detail.summary.session.grouping_revision,
                expected_observations: detail
                    .assets
                    .iter()
                    .map(|asset| (asset.id, asset.fingerprint.clone()))
                    .collect(),
                expected_decisions: detail
                    .assets
                    .iter()
                    .map(|asset| (asset.id, asset.decision_revision))
                    .collect(),
                expected_observation_revisions: detail
                    .assets
                    .iter()
                    .map(|asset| (asset.id, asset.observation_revision))
                    .collect(),
                expected_target_generation: Some(generation),
                kind: AssociationKind::Target,
                subject_id,
                state,
                evidence,
                provenance,
            }])
            .await;
        recorded?;
        self.confirm_settled(detail, &assessments, &frames, saved).await
    }

    /// Confirm the one Target whose name, centre and pointing all agree with
    /// the session's frames (owner ruling Q1, 2026-12-30), unless the session
    /// already has a confirmed Target: a person's choice is never overridden.
    /// A seed hit is recorded as a library Target first. Everything short of
    /// the three-way match stays recorded as a suggestion or review for the user.
    async fn confirm_settled(
        &self,
        detail: &SessionDetail,
        assessments: &[crate::targets::TargetAssessment],
        frames: &[platevault_model::CaptureMetadata],
        saved: &[TargetCandidate],
    ) -> Result<(), LibraryError> {
        let held = detail.associations.iter().any(|association| {
            association.kind == AssociationKind::Target
                && association.state == AssociationState::Confirmed
        });
        let mut settled =
            assessments.iter().filter(|a| crate::targets::settles_without_review(a, frames));
        let (Some(only), None, false) = (settled.next(), settled.next(), held) else {
            return Ok(());
        };
        let candidate = &only.candidate;
        if !saved.iter().any(|target| target.id == candidate.id) {
            self.catalog.record_seed_target(candidate).await?;
        }
        let session = self.catalog.session(detail.summary.session.id).await?.summary.session;
        let expected = platevault_model::ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        // The name, centre and pointing the rule relied on, so the row says why.
        let mut evidence = only.evidence.clone();
        let mut names: Vec<&str> = frames
            .iter()
            .filter(|frame| frame.is_light() == Some(true))
            .filter_map(|frame| frame.object.as_deref())
            .collect();
        names.sort_unstable();
        names.dedup();
        evidence
            .push(crate::EvidenceItem::Header { field: "OBJECT".into(), value: names.join(", ") });
        self.catalog
            .associate_target_by_rule(
                &[expected],
                candidate.id,
                crate::targets::AUTO_CONFIRM_RULE,
                &evidence,
            )
            .await
            .map(drop)
    }

    /// Hash the cross-location duplicate candidates of a scan whose walk finished
    /// readable, in CAS-bound chunks with a progress event after each, stopping at
    /// the next file once the scan is canceled. A canceled or failed walk hashes
    /// nothing; unhashed candidates keep their totals provisional.
    pub(super) async fn verify_copies(
        &self,
        id: Uuid,
        state: ScanState,
        canceled: &Arc<AtomicBool>,
    ) -> Result<(), LibraryError> {
        if !matches!(state, ScanState::Completed | ScanState::Partial)
            || canceled.load(Ordering::Acquire)
        {
            return Ok(());
        }
        let work = self.catalog.duplicate_verification_work(id).await?;
        // One run of reads: every chunk reuses the probe of each root's volume.
        let probe = InventoryProbe::default();
        for chunk in work.chunks(COPY_CHUNK) {
            if canceled.load(Ordering::Acquire) {
                break;
            }
            let status = self
                .catalog
                .verify_duplicate_candidates(id, chunk, probe.clone(), Arc::clone(canceled))
                .await?;
            let _ = self.progress.send(status);
        }
        Ok(())
    }

    pub(super) async fn run_scan(
        self: &Arc<Self>,
        id: Uuid,
        relative_scope: Option<NativePath>,
        margins: Option<FramingMargins>,
        canceled: &Arc<AtomicBool>,
    ) -> Result<(), LibraryError> {
        let operation = self.catalog.scan_status(id).await?;
        let location = self.catalog.location(operation.location_id).await?;
        let margins = match margins {
            Some(margins) => margins,
            None => self.framing_margins().await?,
        };
        // Sessions with a confirmed rig are grouped on its field (PRJ-FR-31).
        let fields = Arc::new(self.rig_fields().await?);
        let scan_fields = Arc::clone(&fields);
        // The pair verdicts the batches measure, read back by the next batch.
        let memo = Arc::new(PairMemo::default());
        let scan_memo = Arc::clone(&memo);
        let catalog = Arc::clone(&self.catalog);
        let progress = self.progress.clone();
        let flag = Arc::clone(canceled);
        let handle = tokio::runtime::Handle::current();
        let scan_location = location.clone();
        let library = Arc::clone(self);
        // One run of root checks for the whole scan, so each check reuses the
        // root's volume probe wherever the platform can confirm it is still the
        // same volume (`inventory::VolumeCache`).
        let root_probe = InventoryProbe::default();
        let walk_probe = root_probe.clone();
        let observation = blocking(move || {
            let options = ScanOptions { relative_scope, ..ScanOptions::default() };
            let mut next_assessment = u64::try_from(options.batch_size).unwrap_or(u64::MAX);
            inventory::scan(
                &scan_location,
                &options,
                |batch| {
                    // The platform probe runs outside the writer lock. Catalog
                    // compares it with both registration and scan-begin identity.
                    let identity = walk_probe.root_identity(&scan_location)?;
                    let applied = handle.block_on(catalog.apply_scan_batch(
                        id,
                        &identity,
                        &batch,
                        OnRigs { margins: &margins, fields: &scan_fields, memo: Some(&*scan_memo) },
                    ))?;
                    let _ = progress.send(applied);
                    if batch.progress.metadata_read >= next_assessment {
                        handle.block_on(library.refresh_target_suggestions(scan_location.id))?;
                        next_assessment = batch.progress.metadata_read.saturating_mul(2);
                    }
                    Ok(())
                },
                &flag,
            )
        })
        .await;
        match observation {
            Ok(observation) => {
                // Cross-location duplicate candidates are hashed before the terminal
                // state, so totals leave provisional scope with the scan (D16).
                self.verify_copies(id, observation.state, canceled).await?;
                let catalog = Arc::clone(&self.catalog);
                let handle = tokio::runtime::Handle::current();
                let completed = blocking(move || {
                    handle.block_on(catalog.finish_scan(
                        id,
                        &observation,
                        |location: &Location| root_probe.root_identity(location),
                        OnRigs { margins: &margins, fields: &fields, memo: Some(&*memo) },
                    ))
                })
                .await?;
                self.refresh_target_suggestions(location.id).await?;
                // Calibration is matched after the commit (LIB-FR-23).
                self.match_calibration_after_scan().await;
                let _ = self.progress.send(completed);
                Ok(())
            }
            Err(error) => {
                let checked_location = location.clone();
                if let Err(root_error) =
                    blocking(move || inventory::validate_location_root(&checked_location)).await
                {
                    if let Some(availability) = root_failure(&root_error) {
                        self.catalog
                            .mark_location_unavailable(
                                location.id,
                                availability,
                                &root_error.to_string(),
                            )
                            .await?;
                    }
                }
                Err(error)
            }
        }
    }
}
