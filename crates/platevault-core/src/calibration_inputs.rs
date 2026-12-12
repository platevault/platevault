// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration inputs, master adoption and session matching (spec 068 as
//! amended by D-W101 to D-W106) on the composed library: each method
//! composes one catalog method with the calibration [`Rules`] and, where
//! files are hashed, the disk probe.

use std::sync::Arc;

use persistence_library::{
    CalibrationInputDetail, CalibrationInputSummary, InputQuery, MasterTrashFile,
    MasterTrashOutcome, MasterTrashReport, MasterTrashResult, MasterTrashReview,
};
use uuid::Uuid;

use crate::calibration::Rules;
use crate::custody::trash::{self, OsTrash, Retirement};
use crate::custody::verify_source;
use crate::library::{blocking, InventoryProbe, Library};
use crate::{
    AdoptedMaster, AdoptionDestination, AdoptionOperation, AdoptionReview, AdoptionSource,
    AdoptionState, BetterMatch, CandidateRef, CustodyFact, EntryEvidence, EntryKind, InputKind,
    InputRef, ItemReason, LibraryError, MatchCaution, MatchOffer, ReasonCode, Revision,
    SessionCalibration,
};

impl Library {
    /// Raw sets, adopted masters and detected candidates in group order.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::calibration_inputs`].
    pub async fn calibration_inputs(
        &self,
        query: &InputQuery,
    ) -> Result<Vec<CalibrationInputSummary>, LibraryError> {
        self.catalog().calibration_inputs(query, &Rules).await
    }

    /// One input's evidence, members, excluded members and provenance.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::calibration_input`].
    pub async fn calibration_input(
        &self,
        input: &CandidateRef,
    ) -> Result<CalibrationInputDetail, LibraryError> {
        self.catalog().calibration_input(input, &Rules).await
    }

    /// Durably review adopting a detected master; writes no file.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::review_adoption`].
    pub async fn calibration_review_adoption(
        &self,
        source: &AdoptionSource,
        destination: &AdoptionDestination,
    ) -> Result<AdoptionReview, LibraryError> {
        self.catalog().review_adoption(source, destination, &Rules, InventoryProbe::default()).await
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

    /// Review Move to Trash on a library master (CAL-FR-17): each version's
    /// file with its identity and SHA-256, and the sessions pinned to one.
    /// Read-only.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::trash_master_review`].
    pub async fn trash_master_review(
        &self,
        master_id: Uuid,
    ) -> Result<MasterTrashReview, LibraryError> {
        self.catalog().trash_master_review(master_id).await
    }

    /// Move to Trash on a library master (CAL-FR-17, STO-FR-04/05): the
    /// review is taken again and must still be `reviewed`, and every version
    /// is reserved against new Project use in that same transaction. Every
    /// file is then re-verified before the first moves, and each again
    /// immediately before its own move (D19); files go to the OS Trash only.
    /// A file the OS Trash cannot take stays with its version and pins,
    /// named; one whose move cannot be proven is uncertain and keeps them
    /// too. The versions whose file moved leave the library, releasing their
    /// sessions, which are matched again.
    ///
    /// # Errors
    /// `Conflict` when the master or any of its files changed since
    /// `reviewed`, moving nothing; as [`Self::trash_master_review`]; catalog
    /// errors before any file moved.
    pub async fn trash_master(
        &self,
        reviewed: &MasterTrashReview,
        os_trash: Arc<dyn OsTrash>,
    ) -> Result<MasterTrashReport, LibraryError> {
        let catalog = self.catalog();
        catalog.trash_master_reserve(reviewed).await?;
        let master = reviewed.master_id;
        let reserved: Vec<Uuid> = reviewed.files.iter().map(|file| file.master_id).collect();
        let files = reviewed.files.clone();
        let mut results = match blocking(move || retire_files(&files, os_trash.as_ref())).await {
            Ok(results) => results,
            Err(error) => {
                catalog.trash_master_files(master, &reserved, &[]).await?;
                return Err(error);
            }
        };
        let moved: Vec<Uuid> = results
            .iter()
            .filter(|result| result.outcome == MasterTrashOutcome::Trashed)
            .map(|result| result.master_id)
            .collect();
        let recorded = catalog.trash_master_files(master, &reserved, &moved).await;
        let released = match recorded {
            Ok(Some(released)) => released,
            unrecorded => {
                let detail = match &unrecorded {
                    Err(error) => format!("the catalog could not record the move: {error}"),
                    Ok(_) => "the reservation against Project use lapsed during the move".into(),
                };
                if unrecorded.is_err() {
                    log_release(catalog.trash_master_files(master, &reserved, &[]).await);
                }
                for result in &mut results {
                    if result.outcome == MasterTrashOutcome::Trashed {
                        result.outcome = MasterTrashOutcome::Uncertain {
                            reason: ItemReason::new(ReasonCode::Interrupted, detail.clone()),
                        };
                    }
                }
                Vec::new()
            }
        };
        if !released.is_empty() {
            log_matching(self.match_pending_calibration().await);
        }
        let master_removed =
            results.iter().all(|result| result.outcome == MasterTrashOutcome::Trashed);
        Ok(MasterTrashReport { results, released, master_removed })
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
}

/// The reviewed evidence of one version file.
fn evidence(file: &MasterTrashFile) -> EntryEvidence {
    EntryEvidence {
        path: file.path.clone(),
        root: Some(file.root.clone()),
        kind: EntryKind::File,
        fingerprint: file.fingerprint.clone(),
        sha256: Some(file.sha256.clone()),
    }
}

/// Move every reviewed version file to the OS Trash: all are re-verified
/// first, so a file changed since review refuses the whole move with
/// `Conflict` before any moves (CAL-FR-17); each is verified again just
/// before its own move.
fn retire_files(
    files: &[MasterTrashFile],
    os_trash: &dyn OsTrash,
) -> Result<Vec<MasterTrashResult>, LibraryError> {
    if let Some(changed) = files.iter().find(|file| verify_source(&evidence(file)).is_err()) {
        return Err(LibraryError::Conflict {
            id: changed.master_id,
            current: changed.revision,
            successors: Vec::new(),
        });
    }
    Ok(files.iter().map(|file| retire_file(file, os_trash)).collect())
}

/// Move one reviewed version file to the OS Trash, re-verified first.
fn retire_file(file: &MasterTrashFile, os_trash: &dyn OsTrash) -> MasterTrashResult {
    let outcome = match trash::retire(os_trash, &evidence(file), &[], || Ok(())) {
        Retirement::Moved => MasterTrashOutcome::Trashed,
        Retirement::Unsupported(reason) | Retirement::Blocked(reason) => {
            MasterTrashOutcome::Kept { reason }
        }
        Retirement::Uncertain(reason) => MasterTrashOutcome::Uncertain { reason },
    };
    MasterTrashResult { master_id: file.master_id, path: file.path.clone(), outcome }
}

/// Releasing a reservation after a failed record never hides that failure.
fn log_release(released: Result<Option<Vec<Uuid>>, LibraryError>) {
    if let Err(error) = released {
        tracing::warn!(%error, "the Move to Trash reservation stays until the next open");
    }
}

/// Matching after a committed change never fails that change (LIB-FR-24).
fn log_matching(matched: Result<Vec<Uuid>, LibraryError>) {
    if let Err(error) = matched {
        tracing::warn!(%error, "calibration matching failed; the sessions stay pending");
    }
}
