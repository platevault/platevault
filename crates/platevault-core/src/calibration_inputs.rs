// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration inputs, master adoption and session matching (spec 068 as
//! amended by D-W101 to D-W106) on the composed library: each method
//! composes one catalog method with the calibration [`Rules`] and, where
//! files are hashed, the disk probe.

use std::sync::Arc;

use persistence_library::{
    AdoptionLeftover, CalibrationInputDetail, CalibrationInputSummary, InputQuery,
};
use uuid::Uuid;

use crate::calibration::Rules;
use crate::custody::observe_source;
use crate::custody::trash::{retire_held, HeldRetirement, OsTrash};
use crate::library::{blocking, InventoryProbe, Library};
use crate::{
    AdoptionDestination, AdoptionOperation, AdoptionReview, AdoptionSource, AdoptionState,
    BetterMatch, CandidateRef, CustodyFact, EntryEvidence, InputKind, InputRef, ItemReason,
    LibraryError, NativePath, Revision, SessionCalibration,
};

/// How a reviewed Move to Trash of a leftover copy ended (STO-FR-12).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LeftoverTrash {
    /// The copy left its path through the OS Trash.
    Trashed,
    /// This operation moved nothing; `reason` says why.
    Kept { reason: ItemReason },
    /// An entry could not be returned to its name. `at` is where it is,
    /// verified to hold it now (possibly in the OS Trash), or `None` when
    /// where it is is not known; `reason` names the last place it was seen.
    /// Nothing is reported as moved or kept. Review the destination again
    /// before retrying.
    Stranded { at: Option<NativePath>, reason: ItemReason },
}

/// An entry a stopped Move to Trash left in its slot that startup recovery
/// could not put back ([`Library::recover_leftover_trash`]); `at` when its
/// place is verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedLeftover {
    pub at: Option<NativePath>,
    pub detail: String,
}

impl Library {
    /// Startup recovery of Move to Trash slots (STO-FR-12,
    /// `design-g881x-3zacf.md` section 1): every entry a stop left set aside below a
    /// Calibration location root goes back to its destination name when that
    /// name is free and the root is the registered folder. Nothing is deleted,
    /// overwritten or moved to the Trash; an entry that cannot go back stays
    /// and is returned. The shell calls it at start.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn recover_leftover_trash(&self) -> Result<Vec<StagedLeftover>, LibraryError> {
        self.catalog()
            .settle_adoption_slots(|sites| {
                let mut left = Vec::new();
                for site in sites {
                    left.extend(settle_site(&site));
                }
                left
            })
            .await
    }
}

#[cfg(target_os = "linux")]
fn settle_site(site: &persistence_library::AdoptionSlots) -> Vec<StagedLeftover> {
    let Ok(root) = site.root.to_path_buf() else { return Vec::new() };
    let slots: Vec<_> = site
        .slots
        .iter()
        .filter_map(|(slot, path)| Some((slot.clone(), path.relative_path().ok()?)))
        .collect();
    crate::custody::staging::settle(&root, &site.root_identity, &slots)
        .into_iter()
        .map(|left| StagedLeftover {
            at: left.at.as_deref().map(NativePath::from_path),
            detail: left.detail,
        })
        .collect()
}

/// Nothing is ever set aside off Linux.
#[cfg(not(target_os = "linux"))]
const fn settle_site(_site: &persistence_library::AdoptionSlots) -> Vec<StagedLeftover> {
    Vec::new()
}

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

    /// `PlateVault`'s own unregistered copy at a destination, with the evidence
    /// a reviewed Move to Trash re-verifies (STO-FR-12). The evidence is read
    /// from the registered root, never following a link. `None` when the
    /// destination holds no recorded copy of ours.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::adoption_leftover`]; access and
    /// identity errors from reading the entry.
    pub async fn calibration_review_leftover(
        &self,
        destination: &AdoptionDestination,
    ) -> Result<Option<(AdoptionLeftover, EntryEvidence)>, LibraryError> {
        let Some(leftover) =
            self.catalog().adoption_leftover(destination, InventoryProbe::default()).await?
        else {
            return Ok(None);
        };
        let (root, path) = (leftover.root.to_path_buf()?, leftover.path.to_path_buf()?);
        let evidence = blocking(move || observe_source(&root, &path)).await?;
        Ok(leftover.is_reviewed(&evidence).then_some((leftover, evidence)))
    }

    /// Move the reviewed leftover to the OS Trash. It moves only while the
    /// destination still holds the recorded copy the user reviewed, no master
    /// is registered there, the retained source still holds the reviewed bytes
    /// and the evidence still matches the entry (D19). Confirmation and
    /// registration are held off meanwhile. Adoption then retries with a new
    /// review.
    ///
    /// # Errors
    /// `IdentityConflict` when `reviewed` is not the recorded leftover now at
    /// the destination; see [`Self::calibration_review_leftover`].
    pub async fn calibration_trash_leftover(
        &self,
        destination: &AdoptionDestination,
        reviewed: &EntryEvidence,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<LeftoverTrash, LibraryError> {
        let (trash, evidence) = (Arc::clone(trash), reviewed.clone());
        self.catalog()
            .retire_adoption_leftover(
                destination,
                reviewed,
                InventoryProbe::default(),
                move |leftover| match retire_held(
                    trash.as_ref(),
                    &evidence,
                    &leftover.root_identity,
                    std::slice::from_ref(&leftover.source),
                    &leftover.operation_id.to_string(),
                ) {
                    HeldRetirement::Moved => LeftoverTrash::Trashed,
                    HeldRetirement::Kept(reason) => LeftoverTrash::Kept { reason },
                    HeldRetirement::Stranded { at, reason } => LeftoverTrash::Stranded {
                        at: at.as_deref().map(NativePath::from_path),
                        reason,
                    },
                },
            )
            .await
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
    /// user picked, checked against the session with the calibration rules.
    ///
    /// # Errors
    /// See [`persistence_library::Catalog::reassign_calibration`].
    pub async fn reassign_calibration(
        &self,
        session_id: Uuid,
        kind: InputKind,
        input: InputRef,
        expected: Revision,
    ) -> Result<SessionCalibration, LibraryError> {
        self.catalog()
            .reassign_calibration(
                session_id,
                kind,
                input,
                expected,
                &Rules,
                InventoryProbe::default(),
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
