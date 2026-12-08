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

use persistence_library::{LibraryCleanupItem, TrashedFrame};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::trash::{Facts, Planned};
use crate::custody::trash::OsTrash;
use crate::library::Library;
use crate::{
    ApplicableQuality, ItemChange, ItemOutcome, ItemPhase, ItemReason, LibraryCleanupPick,
    LibraryCleanupReport, LibraryCleanupRequest, LibraryCleanupReview, LibraryError, NativePath,
    ReasonCode, StorageOperation, StorageOperationState, TrashGroup, TrashGroupOffer, TrashRefusal,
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
                &basis.first_observed,
                trash.as_ref(),
            );
            let mut planned: BTreeMap<TrashGroup, Vec<Planned>> = BTreeMap::new();
            let mut refused: BTreeMap<TrashGroup, Vec<TrashRefusal>> = BTreeMap::new();
            for frame in &basis.frames {
                // The two offers are independent: an Unusable frame's extra
                // copies are still duplicates the user may tick alone.
                facts.plan_duplicates(frame, &mut planned, &mut refused);
                if frame.quality != ApplicableQuality::Unusable {
                    continue;
                }
                if let Some(pinned) = frame.copies.iter().find(|c| basis.pinned.contains(&c.id)) {
                    let path = basis
                        .locations
                        .iter()
                        .find(|location| location.id == pinned.location_id)
                        .and_then(|location| location.path.to_path_buf().ok())
                        .and_then(|root| {
                            Some(root.join(pinned.relative_path.relative_path().ok()?))
                        })
                        .unwrap_or_default();
                    refused.entry(TrashGroup::RejectedFrames).or_default().push(TrashRefusal {
                        id: Some(frame.key),
                        path: NativePath::from_path(&path),
                        reason: ItemReason::new(
                            ReasonCode::Protected,
                            format!("{} is pinned by a session's calibration", path.display()),
                        ),
                    });
                    continue;
                }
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

    /// Run or resume one library clean-up journal to its end, holding each
    /// move to the View holds current before it, then record the moved
    /// reviewed copies Trashed and report each item.
    async fn drive_library_cleanup(
        &self,
        storage: Uuid,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<LibraryCleanupReport, LibraryError> {
        let catalog = self.catalog();
        let items = catalog.library_cleanup_items(storage).await?;
        let mut frames: BTreeMap<Uuid, Vec<u32>> = BTreeMap::new();
        for item in items.iter().filter(|item| item.group == TrashGroup::RejectedFrames) {
            frames.entry(item.item_id).or_default().push(item.seq);
        }
        let mut operation = catalog.storage_operation(storage).await?;
        if operation.state == StorageOperationState::Reviewed {
            operation = catalog.start_storage_operation(storage).await?;
        }
        while operation.state != StorageOperationState::Settled {
            self.hold_next(storage, &items, &operation).await?;
            self.refuse_partial_frames(storage, &frames, trash).await?;
            operation = self.step_storage_operation(storage, Arc::clone(trash)).await?;
        }
        let mut trashed = Vec::new();
        let mut recorded = Vec::new();
        for item in items.iter().filter(|item| !item.recorded) {
            let step = &operation.items[item.seq as usize];
            if step.outcome != Some(ItemOutcome::Trashed) {
                continue;
            }
            recorded.push(item.seq);
            if let Some(sha256) = step.source.sha256.clone() {
                trashed.push(TrashedFrame { asset_id: item.asset_id, sha256 });
            }
        }
        if !trashed.is_empty() {
            self.record_trashed(storage, &trashed).await?;
        }
        if !recorded.is_empty() {
            catalog.mark_library_cleanup_recorded(storage, &recorded).await?;
        }
        Ok(report(&items, &operation))
    }

    /// Block the next pending item when an open Project's View now places
    /// its copy, or, for a frame whose copies are all pending, any of them.
    async fn hold_next(
        &self,
        storage: Uuid,
        items: &[LibraryCleanupItem],
        operation: &StorageOperation,
    ) -> Result<(), LibraryError> {
        let Some(next) = operation.items.iter().find(|step| step.outcome.is_none()) else {
            return Ok(());
        };
        if next.phase != ItemPhase::Pending {
            return Ok(());
        }
        let Some(item) = items.iter().find(|item| item.seq == next.seq) else {
            return Ok(());
        };
        let group: Vec<&LibraryCleanupItem> = if item.group == TrashGroup::RejectedFrames {
            items
                .iter()
                .filter(|other| other.group == item.group && other.item_id == item.item_id)
                .collect()
        } else {
            vec![item]
        };
        let pending = group
            .iter()
            .all(|member| operation.items[member.seq as usize].phase == ItemPhase::Pending);
        let asking: BTreeSet<Uuid> = if pending {
            group.iter().map(|member| member.asset_id).collect()
        } else {
            BTreeSet::from([item.asset_id])
        };
        let held = self.catalog().held_in_open_views(&asking).await?;
        let Some((asset, projects)) = held.iter().next() else { return Ok(()) };
        let blocked: Vec<&LibraryCleanupItem> = if pending { group } else { vec![item] };
        for member in blocked {
            let step = &operation.items[member.seq as usize];
            let detail = if member.asset_id == *asset {
                format!("{} is in the View of {}", step.source.path.display(), projects.join(", "))
            } else {
                format!("another copy of this frame is in the View of {}", projects.join(", "))
            };
            let change = ItemChange {
                phase: ItemPhase::Settled,
                outcome: Some(ItemOutcome::Blocked),
                reason: Some(ItemReason::new(ReasonCode::Protected, detail)),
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

/// Each item's outcome: moved, refused (nothing of it moved), a frame that
/// moved in part, or a move the record cannot prove.
fn report(items: &[LibraryCleanupItem], operation: &StorageOperation) -> LibraryCleanupReport {
    let mut report = empty_report();
    let mut moved_frames = BTreeSet::new();
    let mut stayed_frames = BTreeSet::new();
    for item in items {
        let step = &operation.items[item.seq as usize];
        if item.group == TrashGroup::RejectedFrames {
            if step.outcome == Some(ItemOutcome::Trashed) {
                moved_frames.insert(item.item_id);
            } else {
                stayed_frames.insert(item.item_id);
            }
        }
    }
    let partial: BTreeSet<Uuid> = moved_frames.intersection(&stayed_frames).copied().collect();
    for item in items {
        let step = &operation.items[item.seq as usize];
        let id = Some(item.item_id);
        match (step.outcome, &step.reason) {
            (Some(ItemOutcome::Trashed), _) => report.moved.push(step.source.path.clone()),
            (Some(ItemOutcome::Uncertain), reason) => report.uncertain.push(TrashRefusal {
                id,
                path: step.source.path.clone(),
                reason: reason.clone().unwrap_or_else(|| {
                    ItemReason::new(ReasonCode::Interrupted, "the move cannot be proven")
                }),
            }),
            _ if partial.contains(&item.item_id) => {}
            (_, Some(reason)) => report.refused.push(TrashRefusal {
                id,
                path: step.source.path.clone(),
                reason: reason.clone(),
            }),
            _ => {}
        }
    }
    report.partial = partial.into_iter().collect();
    report
}
