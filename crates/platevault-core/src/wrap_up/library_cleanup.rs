// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's clean-ups outside any Project (spec 071 STO-FR-18, D-W156;
//! LIB-FR-22): Sessions › Duplicates and the library's Unusable clean-up.
//!
//! The two offers are planned apart from one catalog snapshot: every extra
//! byte-identical copy of a frame (each naming the kept copy), and every
//! library-Unusable frame whole. The custody refusals are the Project's Trash
//! step's: a copy an open Project's View places, a copy a session's
//! calibration pin holds, an offline location, no recorded digest, an OS
//! Trash that deletes at once. Nothing is preselected and nothing moves
//! before the confirmation, which echoes the review's digest: a hash of the
//! rows shown and of the source and kept-copy evidence each move relies on.
//! Execution recomputes the review and refuses one that moved, then journals
//! the ticked items with their group, frame and reviewed copy in one
//! transaction. Before each move it re-reads the View holds; before a frame's
//! first copy moves it re-verifies every copy of the frame. The OS Trash
//! takes one file at a time, so a frame whose later copy fails after an
//! earlier one moved is reported partial, never as a refusal. Recovery
//! resumes only journals a clean-up recorded and reconciles each item's
//! reviewed copy, never the file now at its path.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use persistence_library::{CleanupRecord, LibraryCleanupItem, TrashedFrame};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::trash::{Facts, Planned};
use crate::custody::trash::OsTrash;
use crate::library::Library;
use crate::{
    ApplicableQuality, ItemChange, ItemOutcome, ItemPhase, ItemReason, LibraryCleanupPick,
    LibraryCleanupReport, LibraryCleanupRequest, LibraryCleanupReview, LibraryError, ReasonCode,
    Revision, StorageItem, StorageOperation, StorageOperationState, TrashGroup, TrashGroupOffer,
    TrashRefusal,
};

const GROUPS: [TrashGroup; 2] = [TrashGroup::RejectedFrames, TrashGroup::DuplicateCopies];

struct Offers {
    review: LibraryCleanupReview,
    planned: BTreeMap<TrashGroup, Vec<Planned>>,
}

impl Library {
    /// Review both clean-ups; moves and records nothing.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn library_cleanup_review(
        &self,
        trash: Arc<dyn OsTrash>,
    ) -> Result<LibraryCleanupReview, LibraryError> {
        Ok(self.cleanup_offers(&trash).await?.review)
    }

    async fn cleanup_offers(&self, trash: &Arc<dyn OsTrash>) -> Result<Offers, LibraryError> {
        let basis = self.catalog().cleanup_basis().await?;
        let trash = Arc::clone(trash);
        crate::library::blocking(move || {
            let facts = Facts::new(
                &basis.locations,
                &basis.in_open_views,
                &basis.pinned,
                &basis.first_observed,
                trash.as_ref(),
            );
            let mut planned: BTreeMap<TrashGroup, Vec<Planned>> = BTreeMap::new();
            let mut refused: BTreeMap<TrashGroup, Vec<TrashRefusal>> = BTreeMap::new();
            // The two offers are independent: an Unusable frame's extra
            // copies are still duplicates the user may tick alone. Copies
            // are byte-identical by digest wherever they sit, two in one
            // location included, which no logical capture joins.
            facts.plan_duplicates(
                basis.frames.iter().flat_map(|frame| &frame.copies),
                &mut planned,
                &mut refused,
            );
            for frame in
                basis.frames.iter().filter(|frame| frame.quality == ApplicableQuality::Unusable)
            {
                facts.plan_rejected(frame, &mut planned, &mut refused);
            }
            let groups: Vec<TrashGroupOffer> = GROUPS
                .into_iter()
                .map(|group| {
                    let items: Vec<_> = planned
                        .get(&group)
                        .into_iter()
                        .flatten()
                        .map(|planned| planned.candidate.clone())
                        .collect();
                    TrashGroupOffer {
                        group,
                        size_bytes: items.iter().map(|item| item.size_bytes).sum(),
                        items,
                        refused: refused.remove(&group).unwrap_or_default(),
                        preselected: false,
                    }
                })
                .collect();
            let digest = consent_digest(&groups, &planned)?;
            Ok(Offers { review: LibraryCleanupReview { digest, groups }, planned })
        })
        .await
    }

    /// Move the ticked items to the OS Trash, each re-verified first.
    ///
    /// # Errors
    /// `Conflict` when the review moved since; `InvalidInput` for an item the
    /// review did not offer, a pick named twice, or an extra copy ticked with
    /// its own Unusable frame; journal and catalog failures.
    pub async fn library_cleanup(
        &self,
        request: &LibraryCleanupRequest,
        trash: Arc<dyn OsTrash>,
    ) -> Result<LibraryCleanupReport, LibraryError> {
        let mut offers = self.cleanup_offers(&trash).await?;
        if offers.review.digest != request.digest {
            return Err(LibraryError::Conflict {
                id: Uuid::nil(),
                current: 0,
                successors: Vec::new(),
            });
        }
        let picks: BTreeSet<LibraryCleanupPick> = request.selected.iter().copied().collect();
        if picks.len() != request.selected.len() {
            return Err(LibraryError::InvalidInput("an item is ticked twice".into()));
        }
        let mut items = Vec::new();
        for pick in &picks {
            let found = offers.planned.get_mut(&pick.group).and_then(|rows| {
                rows.iter()
                    .position(|row| row.candidate.id == Some(pick.id))
                    .map(|at| rows.remove(at))
            });
            let Some(row) = found else {
                return Err(LibraryError::InvalidInput(format!(
                    "{} is not offered for this clean-up",
                    pick.id
                )));
            };
            items.extend(row.items);
        }
        let mut owners: BTreeMap<Uuid, TrashGroup> = BTreeMap::new();
        for item in &items {
            let Some(asset) = item.asset_id else { continue };
            if owners.insert(asset, item.group).is_some_and(|group| group != item.group) {
                return Err(LibraryError::InvalidInput(format!(
                    "copy {asset} is ticked both as an extra copy and with its Unusable frame"
                )));
            }
        }
        if items.is_empty() {
            return Ok(empty_report());
        }
        let storage = self.catalog().begin_library_cleanup(&items).await?;
        self.drive_library_cleanup(storage, &trash).await
    }

    /// Run or resume one library clean-up journal to its end, then record
    /// the moved reviewed copies Trashed and report each item. Each item is
    /// reserved before it moves: its holds are read and the reservation
    /// recorded in one transaction, and a reserved copy takes no new hold. A
    /// stop after the reservation leaves it in force, so an item resumed in
    /// any phase, `Retiring` included, moves only a copy nothing can hold.
    async fn drive_library_cleanup(
        &self,
        storage: Uuid,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<LibraryCleanupReport, LibraryError> {
        let catalog = self.catalog();
        let items = catalog.library_cleanup_items(storage).await?;
        let mut operation = catalog.storage_operation(storage).await?;
        if operation.state == StorageOperationState::Reviewed {
            operation = catalog.start_storage_operation(storage).await?;
        }
        while operation.state != StorageOperationState::Settled {
            let Some(next) = operation.items.iter().find(|step| step.outcome.is_none()).cloned()
            else {
                operation = self.step_storage_operation(storage, Arc::clone(trash)).await?;
                continue;
            };
            if next.phase == ItemPhase::Pending
                && !self.reserve_cleanup_item(storage, &items, &operation, &next, trash).await?
            {
                operation = catalog.storage_operation(storage).await?;
                continue;
            }
            // Only the item this driver checked moves: another driver that
            // moved it on first leaves this step a no-op, and the next pass
            // reserves the item that is open now.
            operation =
                self.step_storage_item(storage, next.seq, next.revision, Arc::clone(trash)).await?;
        }
        let items = self.reconcile(storage, items, &operation).await?;
        Ok(report(&items, &operation))
    }

    /// Record each moved reviewed copy Trashed, one transaction per item: a
    /// copy the catalog refuses keeps its reason and the others still record.
    async fn reconcile(
        &self,
        storage: Uuid,
        mut items: Vec<LibraryCleanupItem>,
        operation: &StorageOperation,
    ) -> Result<Vec<LibraryCleanupItem>, LibraryError> {
        let catalog = self.catalog();
        let mut locations = BTreeSet::new();
        for item in items.iter_mut().filter(|item| !item.recorded && item.unrecorded.is_none()) {
            let step = &operation.items[item.seq as usize];
            if step.outcome != Some(ItemOutcome::Trashed) {
                continue;
            }
            let Some(sha256) = step.source.sha256.clone() else { continue };
            let frame = TrashedFrame { asset_id: item.asset_id, sha256 };
            match catalog.record_library_cleanup_item(storage, item.seq, &frame).await {
                Ok(CleanupRecord::Recorded(trashed)) => {
                    item.recorded = true;
                    locations.insert(trashed.asset.location_id);
                }
                // Another driver settled the item first: keep its outcome.
                Ok(CleanupRecord::AlreadyRecorded) => item.recorded = true,
                Ok(CleanupRecord::Unrecorded(reason)) => item.unrecorded = Some(reason),
                Err(error) if refuses_record(&error) => {
                    let reason = ItemReason::new(ReasonCode::Interrupted, error.to_string());
                    match catalog
                        .mark_library_cleanup_unrecorded(storage, item.seq, &reason)
                        .await?
                    {
                        CleanupRecord::AlreadyRecorded => item.recorded = true,
                        CleanupRecord::Unrecorded(kept) => item.unrecorded = Some(kept),
                        CleanupRecord::Recorded(_) => {}
                    }
                }
                Err(error) => return Err(error),
            }
        }
        for location in locations {
            self.recorded_paths_changed(location);
        }
        Ok(items)
    }

    /// Prepare the pending item `next` to move, or settle it Blocked. A
    /// rejected frame moves whole: once one of its copies stayed, the rest
    /// stay; before its first copy moves, every copy re-verifies and any
    /// hold on any copy keeps them all. Returns whether `next` is reserved.
    async fn reserve_cleanup_item(
        &self,
        storage: Uuid,
        items: &[LibraryCleanupItem],
        operation: &StorageOperation,
        next: &StorageItem,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<bool, LibraryError> {
        let catalog = self.catalog();
        let Some(item) = items.iter().find(|item| item.seq == next.seq) else {
            return Err(LibraryError::PersistenceFailure(format!(
                "storage item {} has no library clean-up record",
                next.seq
            )));
        };
        let siblings: Vec<&LibraryCleanupItem> = if item.group == TrashGroup::RejectedFrames {
            items
                .iter()
                .filter(|other| other.group == item.group && other.item_id == item.item_id)
                .collect()
        } else {
            vec![item]
        };
        let steps = |operation: &StorageOperation| -> Vec<StorageItem> {
            siblings.iter().map(|member| operation.items[member.seq as usize].clone()).collect()
        };
        if let Some(stayed) = steps(operation)
            .into_iter()
            .find(|step| step.outcome.is_some_and(|outcome| outcome != ItemOutcome::Trashed))
        {
            let reason = stayed.reason.clone().unwrap_or_else(|| {
                ItemReason::new(ReasonCode::Interrupted, "the copy did not move")
            });
            let why = ItemReason::new(
                reason.code,
                format!(
                    "another copy of this frame stayed: {}: {}",
                    stayed.source.path.display(),
                    reason.detail
                ),
            );
            self.block_cleanup_steps(storage, &steps(operation), &why).await?;
            return Ok(false);
        }
        let first = steps(operation).iter().all(|step| step.phase == ItemPhase::Pending);
        if first && siblings.len() > 1 {
            let frame = BTreeMap::from([(item.item_id, siblings.iter().map(|s| s.seq).collect())]);
            self.refuse_partial_frames(storage, &frame, trash).await?;
            let now = catalog.storage_operation(storage).await?;
            if now.items[next.seq as usize].outcome.is_some() {
                return Ok(false);
            }
        }
        let asking: BTreeSet<Uuid> = if first {
            siblings.iter().map(|member| member.asset_id).collect()
        } else {
            BTreeSet::from([item.asset_id])
        };
        let current = catalog.storage_operation(storage).await?;
        // Before a frame's first move every open copy of it is reserved in
        // the same transaction as the hold check, so no hold can take a
        // sibling while the first copy moves (STO-FR-15). A hold refuses
        // those copies in that transaction too, each only at the revision
        // read here: a copy another driver started moving since keeps its
        // move, and its result still records.
        let reserving: Vec<(u32, Revision)> = if first {
            siblings
                .iter()
                .map(|member| &current.items[member.seq as usize])
                .filter(|step| step.outcome.is_none())
                .map(|step| (step.seq, step.revision))
                .collect()
        } else {
            let step = &current.items[next.seq as usize];
            vec![(step.seq, step.revision)]
        };
        let refusal = |seq: u32, held: Uuid, code: ReasonCode, holder: &str| {
            let detail = match items.iter().find(|item| item.seq == seq) {
                Some(member) if member.asset_id == held => format!(
                    "{} is held by {holder}",
                    current.items[seq as usize].source.path.display()
                ),
                _ => format!("another copy of this frame is held by {holder}"),
            };
            ItemReason::new(code, detail)
        };
        let held = catalog.reserve_cleanup_move(storage, &reserving, &asking, &refusal).await?;
        Ok(held.is_none())
    }

    /// Settle each still-pending step of `steps` Blocked for `reason`.
    async fn block_cleanup_steps(
        &self,
        storage: Uuid,
        steps: &[StorageItem],
        reason: &ItemReason,
    ) -> Result<(), LibraryError> {
        for step in steps.iter().filter(|step| step.outcome.is_none()) {
            let change = ItemChange {
                phase: ItemPhase::Settled,
                outcome: Some(ItemOutcome::Blocked),
                reason: Some(reason.clone()),
                written: None,
            };
            self.catalog().advance_storage_item(storage, step.seq, step.revision, &change).await?;
        }
        Ok(())
    }

    /// Finish library clean-ups a stop interrupted: resume each journal a
    /// clean-up recorded, then record its moved reviewed copies Trashed.
    /// Another feature's Trash journal is never touched. The shell calls it
    /// at start.
    ///
    /// # Errors
    /// Journal and catalog failures.
    pub async fn recover_library_cleanups(
        &self,
        trash: Arc<dyn OsTrash>,
    ) -> Result<usize, LibraryError> {
        let ids = self.catalog().unrecorded_library_cleanups().await?;
        for id in &ids {
            self.drive_library_cleanup(*id, &trash).await?;
        }
        Ok(ids.len())
    }
}

fn empty_report() -> LibraryCleanupReport {
    LibraryCleanupReport {
        moved: Vec::new(),
        refused: Vec::new(),
        partial: Vec::new(),
        uncertain: Vec::new(),
        unrecorded: Vec::new(),
        failed: Vec::new(),
    }
}

/// Whether `error` is the catalog refusing one copy's Trashed record, as
/// opposed to the catalog failing.
fn refuses_record(error: &LibraryError) -> bool {
    match error {
        LibraryError::Context { error, .. } => refuses_record(error),
        LibraryError::InvalidInput(_)
        | LibraryError::IdentityConflict(_)
        | LibraryError::NotFound(_) => true,
        _ => false,
    }
}

/// The consent digest: the rows shown and, for every offered item, the
/// source and kept-copy evidence its move relies on, so a rescan that
/// refreshes an identity or the bytes under unchanged rows is a new review.
fn consent_digest(
    groups: &[TrashGroupOffer],
    planned: &BTreeMap<TrashGroup, Vec<Planned>>,
) -> Result<String, LibraryError> {
    let evidence: Vec<_> = planned
        .iter()
        .flat_map(|(group, rows)| {
            rows.iter().map(move |row| {
                let drafts: Vec<_> = row
                    .items
                    .iter()
                    .map(|item| (item.asset_id, &item.draft.source, &item.draft.relied_on))
                    .collect();
                (group, row.candidate.id, drafts)
            })
        })
        .collect();
    let encoded = serde_json::to_vec(&(groups, evidence))
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    Ok(hex::encode(Sha256::digest(encoded)))
}

/// Each item's outcome: moved, refused (nothing of it moved), a copy that
/// stayed while other copies of its frame moved, a move the record cannot
/// prove, a moved copy whose record the catalog refused, or an entry that
/// took the copy's path and could not be put back.
fn report(items: &[LibraryCleanupItem], operation: &StorageOperation) -> LibraryCleanupReport {
    let mut report = empty_report();
    let moved_frames: BTreeSet<Uuid> = items
        .iter()
        .filter(|item| item.group == TrashGroup::RejectedFrames)
        .filter(|item| operation.items[item.seq as usize].outcome == Some(ItemOutcome::Trashed))
        .map(|item| item.item_id)
        .collect();
    for item in items {
        let step = &operation.items[item.seq as usize];
        let row = |reason: Option<&ItemReason>, fallback: (ReasonCode, &str)| TrashRefusal {
            id: Some(item.item_id),
            path: step.source.path.clone(),
            reason: reason.cloned().unwrap_or_else(|| ItemReason::new(fallback.0, fallback.1)),
        };
        let not_put_back =
            step.reason.as_ref().is_some_and(|reason| reason.code == ReasonCode::PutBackFailed);
        match step.outcome {
            _ if not_put_back => {
                report.failed.push(row(step.reason.as_ref(), (ReasonCode::PutBackFailed, "")));
            }
            Some(ItemOutcome::Trashed) => {
                report.moved.push(step.source.path.clone());
                if let Some(reason) = &item.unrecorded {
                    report.unrecorded.push(row(Some(reason), (ReasonCode::Interrupted, "")));
                }
            }
            Some(ItemOutcome::Uncertain) => report.uncertain.push(row(
                step.reason.as_ref(),
                (ReasonCode::Interrupted, "the move cannot be proven"),
            )),
            _ if item.group == TrashGroup::RejectedFrames
                && moved_frames.contains(&item.item_id) =>
            {
                report.partial.push(row(
                    step.reason.as_ref(),
                    (ReasonCode::Interrupted, "the copy did not move"),
                ));
            }
            _ => report.refused.push(row(
                step.reason.as_ref(),
                (ReasonCode::Interrupted, "the copy did not move"),
            )),
        }
    }
    report
}
