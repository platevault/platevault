// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration inputs, master adoption and session matching (spec 068 as
//! amended by D-W101 to D-W106) on the composed library: each method
//! composes one catalog method with the calibration [`Rules`] and, where
//! files are hashed, the disk probe.

use std::sync::Arc;

use persistence_library::{
    CalibrationInputDetail, CalibrationInputSummary, InputQuery, MasterTrashBasis, OwnCopyBasis,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::calibration::Rules;
use crate::custody::trash::{retire, OsTrash, Retirement};
use crate::custody::{observe_source, same_identity};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{
    AdoptedMaster, AdoptionDestination, AdoptionOperation, AdoptionReview, AdoptionSource,
    AdoptionState, BetterMatch, CalibrationInputUse, CandidateRef, CustodyFact, EntryEvidence,
    EntryKind, InputKind, InputRef, ItemReason, LibraryError, MasterTrashFile,
    MasterTrashRemaining, MasterTrashReport, MasterTrashReview, MatchCaution, MatchOffer,
    OwnCopyTrashOutcome, OwnCopyTrashReport, OwnCopyTrashReview, ReasonCode, Revision,
    SessionCalibration,
};

impl Library {
    /// Raw sets, adopted masters and detected candidates in group order. Each
    /// adopted master's copy is rehashed first, so one changed in place lists
    /// drifted ([`persistence_library::Catalog::verify_adopted_masters`]).
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::calibration_inputs`].
    pub async fn calibration_inputs(
        &self,
        query: &InputQuery,
    ) -> Result<Vec<CalibrationInputSummary>, LibraryError> {
        self.catalog().verify_adopted_masters(InventoryProbe::default()).await?;
        self.catalog().calibration_inputs(query, &Rules).await
    }

    /// The notices for Results locations the catalog retired, not yet
    /// dismissed (LIB-FR-32).
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::retired_results_notices`].
    pub async fn retired_results_notices(
        &self,
    ) -> Result<Vec<persistence_library::RetiredResultsNotice>, LibraryError> {
        self.catalog().retired_results_notices(&Rules).await
    }

    /// One input's evidence, members, excluded members and provenance.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::calibration_input`].
    pub async fn calibration_input(
        &self,
        input: &CandidateRef,
    ) -> Result<CalibrationInputDetail, LibraryError> {
        self.catalog().verify_adopted_masters(InventoryProbe::default()).await?;
        self.catalog().calibration_input(input, &Rules).await
    }

    /// Durably review adopting a detected master, or a generated master a
    /// Project's `Processing/` offered (CAL-FR-06/07); writes no file.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::review_adoption`] and
    /// [`persistence_library::Catalog::review_offer_adoption`].
    pub async fn calibration_review_adoption(
        &self,
        source: &AdoptionSource,
        destination: &AdoptionDestination,
    ) -> Result<AdoptionReview, LibraryError> {
        match source {
            AdoptionSource::Asset { .. } => {
                self.catalog()
                    .review_adoption(source, destination, &Rules, InventoryProbe::default())
                    .await
            }
            AdoptionSource::Offer { offer_id, expected_sha256 } => {
                let read =
                    crate::project_output::read_offer(self, *offer_id, expected_sha256).await?;
                self.catalog()
                    .review_offer_adoption(&read, destination, InventoryProbe::default())
                    .await
            }
        }
    }

    /// Confirm a reviewed adoption and return the settled operation.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::adopt_master`].
    pub async fn calibration_adopt(
        &self,
        review: Uuid,
        expected: Revision,
    ) -> Result<AdoptionOperation, LibraryError> {
        Box::pin(self.catalog().adopt_master(review, expected, InventoryProbe::default())).await
    }

    /// Durable adoption operations, including interrupted ones after restart.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::list_adoptions`].
    pub async fn calibration_list_adoptions(
        &self,
        state: Option<AdoptionState>,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<AdoptionOperation>, LibraryError> {
        self.catalog().list_adoptions(state, offset, limit).await
    }

    /// The calibration files STO keeps in protected Keep.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::calibration_custody_facts`].
    pub async fn calibration_custody_facts(&self) -> Result<Vec<CustodyFact>, LibraryError> {
        self.catalog().calibration_custody_facts(&Rules).await
    }

    /// The inputs ranked strictly above a session's pin (CAL-FR-25,
    /// LIB-FR-29). A hint only; nothing is repinned.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::better_matches`].
    pub async fn better_matches(&self) -> Result<Vec<BetterMatch>, LibraryError> {
        self.catalog().better_matches(&Rules, InventoryProbe::default()).await
    }

    /// Every input matching offers one kind of a light session, best first,
    /// with its evaluation and cautions: what Reassign offers. Read-only.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::calibration_candidates`].
    pub async fn calibration_candidates(
        &self,
        session_id: Uuid,
        kind: InputKind,
    ) -> Result<Vec<MatchOffer>, LibraryError> {
        self.catalog()
            .calibration_candidates(session_id, kind, &Rules, InventoryProbe::default())
            .await
    }

    /// Hide an adopted master (CAL-FR-16) and match the sessions it released
    /// against what remains. Returns the released sessions. A matching
    /// failure leaves them pending, as after any commit, and is logged.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::hide_master`].
    pub async fn hide_master(&self, master_id: Uuid) -> Result<Vec<Uuid>, LibraryError> {
        let (released, matched) = self
            .catalog()
            .hide_master_and_match(master_id, &Rules, InventoryProbe::default())
            .await?;
        log_matching(matched);
        Ok(released)
    }

    /// Restore a hidden master (CAL-FR-16) and match the sessions still
    /// waiting, which may take it. A matching failure leaves them pending.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::restore_master`].
    pub async fn restore_master(&self, master_id: Uuid) -> Result<(), LibraryError> {
        let ((), matched) = self
            .catalog()
            .restore_master_and_match(master_id, &Rules, InventoryProbe::default())
            .await?;
        log_matching(matched);
        Ok(())
    }

    /// Name the camera of a master whose records chose different cameras
    /// (CAL-FR-05) and match the sessions waiting, which may take it. A
    /// matching failure leaves them pending.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::resolve_master_camera`].
    pub async fn resolve_master_camera(
        &self,
        master_id: Uuid,
        camera: Uuid,
    ) -> Result<(), LibraryError> {
        let ((), matched) = self
            .catalog()
            .resolve_master_camera_and_match(master_id, camera, &Rules, InventoryProbe::default())
            .await?;
        log_matching(matched);
        Ok(())
    }

    /// Add an adopted master as a dated version of a library master
    /// (CAL-FR-14, CAL-AC-16). No pin moves: each version was already
    /// matched on its own. Returns the record's versions in capture order.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::add_master_version`].
    pub async fn add_master_version(
        &self,
        master_id: Uuid,
        version_id: Uuid,
    ) -> Result<Vec<AdoptedMaster>, LibraryError> {
        self.catalog().add_master_version(master_id, version_id).await
    }

    /// The dated versions of a library master, in capture order (CAL-FR-14).
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::master_versions`].
    pub async fn master_versions(
        &self,
        master_id: Uuid,
    ) -> Result<Vec<AdoptedMaster>, LibraryError> {
        self.catalog().master_versions(master_id).await
    }

    /// Who uses a library master with all its versions (CAL-FR-16): the
    /// Projects Hide refuses on and the sessions it releases. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; see
    /// [`persistence_library::Catalog::calibration_input_use`].
    pub async fn master_use(&self, master_id: Uuid) -> Result<CalibrationInputUse, LibraryError> {
        let versions = self.catalog().master_versions(master_id).await?;
        let version =
            versions.iter().find(|v| v.id == master_id).or_else(|| versions.first()).ok_or_else(
                || LibraryError::NotFound(format!("master {master_id} has no versions")),
            )?;
        let input = InputRef::Master { master_id: version.id, revision: version.revision };
        self.catalog().calibration_input_use(&input).await
    }

    /// Match the calibration of every session whose matching is pending
    /// (LIB-FR-23 to LIB-FR-25): the library calls this after each scan and
    /// import commit and when it opens, and the shell after a rig
    /// confirmation. Frames a match binds are hashed with the disk probe.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::match_pending_calibration`].
    pub async fn match_pending_calibration(&self) -> Result<Vec<Uuid>, LibraryError> {
        self.catalog().match_pending_calibration(&Rules, InventoryProbe::default()).await
    }

    /// Matching after a commit. Import and scans never wait on calibration
    /// (LIB-FR-24): a failure leaves the sessions pending for the next
    /// commit or start, and is logged rather than failing the commit's
    /// caller.
    pub(crate) async fn match_calibration_after_commit(&self) {
        if let Err(error) = self.match_pending_calibration().await {
            tracing::warn!(%error, "calibration matching failed; the sessions stay pending");
        }
    }

    /// Matching after a scan, and when the library opens: masters already
    /// inside a Calibration location are registered where they lie first, so
    /// the sessions match against them (CAL-FR-06). An import commit does not
    /// adopt: shortcut: a master an import lands in Calibration is adopted at
    /// the next scan or start; move it into `match_calibration_after_commit`
    /// when the import tests no longer review those masters themselves.
    pub(crate) async fn match_calibration_after_scan(&self) {
        if let Err(error) =
            self.catalog().adopt_masters_in_place(&Rules, InventoryProbe::default()).await
        {
            tracing::warn!(%error, "adopting masters in place failed; they stay candidates");
        }
        self.match_calibration_after_commit().await;
    }

    /// Reassign a session's calibration kind to a raw set or master the
    /// user picked, checked against the session with the calibration rules;
    /// with `reviewed`, refused when the input's cautions are no longer those.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::reassign_calibration`].
    pub async fn reassign_calibration(
        &self,
        session_id: Uuid,
        kind: InputKind,
        input: InputRef,
        expected: Revision,
        reviewed: Option<&[MatchCaution]>,
    ) -> Result<SessionCalibration, LibraryError> {
        self.catalog()
            .reassign_calibration(
                session_id,
                kind,
                input,
                expected,
                reviewed,
                &Rules,
                InventoryProbe::default(),
            )
            .await
    }

    /// [`Self::reassign_calibration`] as `decided` carries it out.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::reassign_calibration`].
    pub async fn reassign_calibration_by(
        &self,
        write: persistence_library::SessionWrite<'_>,
        session_id: Uuid,
        kind: InputKind,
        input: InputRef,
        expected: Revision,
        decided: persistence_library::DecidedBy,
    ) -> Result<SessionCalibration, LibraryError> {
        self.catalog()
            .reassign_calibration_as(
                write,
                session_id,
                kind,
                input,
                expected,
                None,
                &Rules,
                InventoryProbe::default(),
                decided,
            )
            .await
    }
}

/// Matching after a committed change never fails that change (LIB-FR-24).
fn log_matching(matched: Result<Vec<Uuid>, LibraryError>) {
    if let Err(error) = matched {
        tracing::warn!(%error, "calibration matching failed; the sessions stay pending");
    }
}

impl Library {
    /// Review moving `PlateVault`'s own unregistered copy, left at an adoption
    /// destination by adoption `operation_id`, to the OS Trash (CAL-FR-07,
    /// STO-FR-04/05). Moves and records nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown operation; `InvalidInput` for one that left
    /// no unregistered copy; `IdentityConflict` when the file at the
    /// destination is no longer the copy the adoption installed and its
    /// review hashed, or a master is registered there.
    pub async fn calibration_review_own_copy_trash(
        &self,
        operation_id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<OwnCopyTrashReview, LibraryError> {
        Ok(self.own_copy_offer(operation_id, trash).await?.0)
    }

    /// Move the own copy the review named to the OS Trash, re-verified first
    /// (D19): only the file that still holds the recorded identity and the
    /// reviewed digest moves. The catalog admits the attempt first and holds
    /// the copy's destination until its outcome is recorded, so no adoption
    /// registers that copy while it moves, and none runs when it starts. Every
    /// attempt of a known operation records its outcome: moved, refused or
    /// failed with a reason. The copy is never registered or reused; the
    /// caller reviews adoption again afterwards, with every check re-run.
    ///
    /// # Errors
    /// `Conflict` when the review moved since, or an adoption or another Move
    /// to Trash is using the copy; the errors of
    /// [`Self::calibration_review_own_copy_trash`].
    pub async fn calibration_trash_own_copy(
        &self,
        operation_id: Uuid,
        digest: &str,
        trash: Arc<dyn OsTrash>,
    ) -> Result<OwnCopyTrashReport, LibraryError> {
        let (attempt, basis) = self.catalog().begin_own_copy_trash(operation_id).await?;
        let digest = digest.to_owned();
        let moved = blocking(move || {
            let (review, evidence) = match own_copy_check(basis, operation_id, trash.as_ref()) {
                Ok(checked) => checked,
                Err(error) => return Ok(Err(error)),
            };
            if review.digest != digest {
                return Ok(Err(LibraryError::Conflict {
                    id: operation_id,
                    current: 0,
                    successors: Vec::new(),
                }));
            }
            let result = match retire(trash.as_ref(), &evidence, &[], || Ok(())) {
                Retirement::Moved => OwnCopyTrashOutcome::Moved,
                Retirement::Unsupported(reason) | Retirement::Blocked(reason) => {
                    OwnCopyTrashOutcome::Refused { reason }
                }
                Retirement::Uncertain(reason) => OwnCopyTrashOutcome::Failed { reason },
            };
            Ok(Ok(OwnCopyTrashReport { path: review.path, result }))
        })
        .await;
        match moved {
            Ok(Ok(report)) => {
                self.catalog().settle_own_copy_trash(attempt, &report.result).await?;
                Ok(report)
            }
            Ok(Err(refused)) => {
                let reason = ItemReason::new(ReasonCode::SourceDrift, refused.to_string());
                let outcome = OwnCopyTrashOutcome::Refused { reason };
                self.catalog().settle_own_copy_trash(attempt, &outcome).await?;
                Err(refused)
            }
            Err(error) => {
                let reason = ItemReason::new(ReasonCode::TrashFailed, error.to_string());
                let outcome = OwnCopyTrashOutcome::Failed { reason };
                self.catalog().settle_own_copy_trash(attempt, &outcome).await?;
                Err(error)
            }
        }
    }

    async fn own_copy_offer(
        &self,
        operation_id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<(OwnCopyTrashReview, EntryEvidence), LibraryError> {
        let basis = self.catalog().own_copy_basis(operation_id).await?;
        blocking(move || own_copy_check(basis, operation_id, trash.as_ref())).await
    }
}

impl Library {
    /// Review moving a whole library master, every version file, to the OS
    /// Trash (CAL-FR-17, CAL-AC-20): each file with its identity and SHA-256,
    /// and the sessions pinned on it, which then need calibration again.
    /// Moves and records nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `MasterRefused` while a Project, open,
    /// Closed or Archived, uses it, naming the Projects; `IdentityConflict`
    /// when a file is no longer the one the catalog recorded.
    pub async fn calibration_trash_master_review(
        &self,
        master_id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<MasterTrashReview, LibraryError> {
        let basis = self.catalog().master_trash_basis(master_id).await?;
        Ok(blocking(move || master_trash_check(basis, trash.as_ref())).await?.0)
    }

    /// Move the reviewed master's files to the OS Trash, each re-verified
    /// immediately before its move (D19), then remove the files' master
    /// records. Project use is checked again first. A file that did not move
    /// keeps its record and its pins; only pins to moved files are released,
    /// and the report names the files that remain. Matching runs for the
    /// released sessions afterwards.
    ///
    /// # Errors
    /// `Conflict` when the review moved since; `IdentityConflict` when a file
    /// changed since the review, with nothing moved; the errors of
    /// [`Self::calibration_trash_master_review`].
    pub async fn calibration_trash_master(
        &self,
        master_id: Uuid,
        digest: &str,
        trash: Arc<dyn OsTrash>,
    ) -> Result<MasterTrashReport, LibraryError> {
        let basis = self.catalog().begin_master_trash(master_id).await?;
        let record = basis.master_id;
        let digest = digest.to_owned();
        let (mut report, moved) = blocking(move || {
            let (review, evidence) = master_trash_check(basis, trash.as_ref())?;
            if review.digest != digest {
                return Err(LibraryError::Conflict {
                    id: record,
                    current: 0,
                    successors: Vec::new(),
                });
            }
            let mut report = MasterTrashReport {
                master_id: record,
                moved: Vec::new(),
                remaining: Vec::new(),
                released_sessions: Vec::new(),
            };
            let mut moved = std::collections::BTreeSet::new();
            for (file, evidence) in review.files.iter().zip(&evidence) {
                let reason = match retire(trash.as_ref(), evidence, &[], || Ok(())) {
                    Retirement::Moved => {
                        moved.insert(file.master_id);
                        report.moved.push(file.path.clone());
                        continue;
                    }
                    Retirement::Unsupported(reason)
                    | Retirement::Blocked(reason)
                    | Retirement::Uncertain(reason) => reason,
                };
                report.remaining.push(MasterTrashRemaining {
                    master_id: file.master_id,
                    path: file.path.clone(),
                    reason,
                });
            }
            Ok((report, moved))
        })
        .await?;
        // A file the OS Trash took is gone whatever the catalog write does:
        // an error here leaves its record to read as a missing file.
        report.released_sessions = self.catalog().settle_master_trash(record, &moved).await?;
        log_matching(
            self.catalog().match_pending_calibration(&Rules, InventoryProbe::default()).await,
        );
        Ok(report)
    }
}

/// Every version file still holds the identity and digest the catalog
/// recorded. Returns the review a confirmation echoes and each file's
/// evidence, in review order, for the move to re-verify.
fn master_trash_check(
    basis: MasterTrashBasis,
    trash: &dyn OsTrash,
) -> Result<(MasterTrashReview, Vec<EntryEvidence>), LibraryError> {
    let mut files = Vec::with_capacity(basis.versions.len());
    let mut evidence = Vec::with_capacity(basis.versions.len());
    for version in &basis.versions {
        let root = version.root.to_path_buf()?;
        let path = root.join(version.relative.relative_path()?);
        let seen = observe_source(&root, &path)?;
        let ours = seen.kind == EntryKind::File
            && same_identity(&seen.fingerprint.identity, &version.fingerprint.identity)
            && seen.sha256.as_deref() == Some(version.sha256.as_str());
        if !ours {
            return Err(LibraryError::IdentityConflict(format!(
                "{} is no longer the master file the library recorded; nothing moves",
                path.display()
            )));
        }
        files.push(MasterTrashFile {
            master_id: version.id,
            path: seen.path.clone(),
            identity: seen.fingerprint.identity.clone(),
            size_bytes: seen.fingerprint.size_bytes,
            sha256: version.sha256.clone(),
            support: trash.support(&path, seen.fingerprint.size_bytes),
        });
        evidence.push(seen);
    }
    let supports: Vec<_> = files.iter().map(|file| &file.support).collect();
    let encoded = serde_json::to_vec(&(basis.master_id, &evidence, supports, &basis.sessions))
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    let review = MasterTrashReview {
        master_id: basis.master_id,
        files,
        sessions: basis.sessions,
        digest: hex::encode(Sha256::digest(encoded)),
    };
    Ok((review, evidence))
}

/// The file at the copy's path is the copy adoption `operation_id` left: it
/// holds the recorded identity and the reviewed digest. Returns the review a
/// confirmation echoes and the evidence a move re-verifies.
fn own_copy_check(
    basis: OwnCopyBasis,
    operation_id: Uuid,
    trash: &dyn OsTrash,
) -> Result<(OwnCopyTrashReview, EntryEvidence), LibraryError> {
    let root = basis.root.to_path_buf()?;
    let path = root.join(basis.relative.relative_path()?);
    let evidence = observe_source(&root, &path)?;
    let ours = evidence.kind == EntryKind::File
        && same_identity(&evidence.fingerprint.identity, &basis.installed.identity)
        && evidence.sha256.as_deref() == Some(basis.sha256.as_str());
    if !ours {
        return Err(LibraryError::IdentityConflict(format!(
            "{} is no longer the copy adoption {operation_id} left; nothing moves",
            path.display()
        )));
    }
    let size_bytes = evidence.fingerprint.size_bytes;
    let support = trash.support(&path, size_bytes);
    let encoded = serde_json::to_vec(&(operation_id, &evidence, &support))
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    let review = OwnCopyTrashReview {
        operation_id,
        path: evidence.path.clone(),
        size_bytes,
        sha256: basis.sha256,
        support,
        digest: hex::encode(Sha256::digest(encoded)),
    };
    Ok((review, evidence))
}
