// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's clean-ups outside any Project (spec 071 STO-FR-18, D-W156;
//! LIB-FR-22): Sessions › Duplicates and the library's Unusable clean-up.
//!
//! The review offers the extra byte-identical copies of every frame (each
//! naming the kept copy) and every library-Unusable light frame, with the
//! custody refusals of the Project's Trash step: a copy an open Project's
//! View places, an offline location, no recorded digest, an OS Trash that
//! deletes at once. Nothing is preselected and nothing moves before the
//! confirmation. The confirmation echoes the review's digest; execution
//! recomputes the review, refuses one that moved, journals the ticked items,
//! re-verifies each copy and the kept copy it relies on immediately before
//! its move, and records moved copies Trashed. A frame moves whole or not at
//! all. Each item's outcome stays in the storage journal.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use persistence_library::TrashedFrame;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::trash::{Facts, Planned};
use crate::custody::trash::OsTrash;
use crate::library::Library;
use crate::{
    ApplicableQuality, ItemOutcome, LibraryCleanupPick, LibraryCleanupReport,
    LibraryCleanupRequest, LibraryCleanupReview, LibraryError, NativePath, StorageItemDraft,
    StorageOperationState, TrashGroup, TrashGroupOffer, TrashRefusal,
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
                if frame.light && frame.quality == ApplicableQuality::Unusable {
                    facts.plan_rejected(frame, &mut planned, &mut refused);
                } else {
                    facts.plan_duplicates(frame, &mut planned, &mut refused);
                }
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
            let encoded = serde_json::to_vec(&groups)
                .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
            let digest = hex::encode(Sha256::digest(encoded));
            Ok(Offers { review: LibraryCleanupReview { digest, groups }, planned })
        })
        .await
    }

    /// Move the ticked items to the OS Trash, each re-verified first.
    ///
    /// # Errors
    /// `Conflict` when the review moved since; `InvalidInput` for an item the
    /// review did not offer, or a pick named twice; journal and catalog
    /// failures.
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
        let mut drafts: Vec<StorageItemDraft> = Vec::new();
        let mut assets: Vec<Option<Uuid>> = Vec::new();
        let mut frames: BTreeMap<Uuid, Vec<u32>> = BTreeMap::new();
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
            for item in row.items {
                if pick.group == TrashGroup::RejectedFrames {
                    frames
                        .entry(pick.id)
                        .or_default()
                        .push(u32::try_from(drafts.len()).unwrap_or(u32::MAX));
                }
                assets.push(item.asset_id);
                drafts.push(item.draft);
            }
        }
        if drafts.is_empty() {
            return Ok(LibraryCleanupReport {
                moved: Vec::new(),
                refused: Vec::new(),
                partial: Vec::new(),
                uncertain: Vec::new(),
            });
        }
        let storage = self.catalog().begin_library_cleanup(&drafts).await?;
        self.catalog().start_storage_operation(storage).await?;
        self.refuse_partial_frames(storage, &frames, &trash).await?;
        let operation = self.run_storage_operation(storage, trash).await?;
        let mut trashed = Vec::new();
        let mut report = LibraryCleanupReport {
            moved: Vec::new(),
            refused: Vec::new(),
            partial: Vec::new(),
            uncertain: Vec::new(),
        };
        for (step, asset) in operation.items.iter().zip(&assets) {
            match (step.outcome, &step.reason) {
                (Some(ItemOutcome::Trashed), _) => {
                    report.moved.push(step.source.path.clone());
                    if let (Some(asset_id), Some(sha256)) = (*asset, step.source.sha256.clone()) {
                        trashed.push(TrashedFrame { asset_id, sha256 });
                    }
                }
                (_, Some(reason)) => report.refused.push(TrashRefusal {
                    id: *asset,
                    path: step.source.path.clone(),
                    reason: reason.clone(),
                }),
                _ => {}
            }
        }
        if !trashed.is_empty() {
            self.record_trashed(storage, &trashed).await?;
        }
        Ok(report)
    }

    /// Finish library clean-ups a stop interrupted: resume the journal, then
    /// record the copies it moved Trashed. The shell calls it at start.
    ///
    /// # Errors
    /// Journal and catalog failures.
    pub async fn recover_library_cleanups(
        &self,
        trash: Arc<dyn OsTrash>,
    ) -> Result<usize, LibraryError> {
        let ids = self.catalog().unrecorded_library_cleanups().await?;
        let locations = self.catalog().list_locations().await?;
        for id in &ids {
            let operation = self.catalog().storage_operation(*id).await?;
            let operation = if operation.state == StorageOperationState::Settled {
                operation
            } else {
                self.catalog().start_storage_operation(*id).await?;
                self.run_storage_operation(*id, Arc::clone(&trash)).await?
            };
            let mut trashed = Vec::new();
            for step in &operation.items {
                let Some(sha256) = step.source.sha256.clone() else { continue };
                if step.outcome != Some(ItemOutcome::Trashed) {
                    continue;
                }
                let Ok(path) = step.source.path.to_path_buf() else { continue };
                for location in &locations {
                    let Ok(root) = location.path.to_path_buf() else { continue };
                    let Ok(relative) = path.strip_prefix(&root) else { continue };
                    let relative = NativePath::from_path(relative);
                    if let Some((asset_id, _)) =
                        self.catalog().live_asset_at(location.id, &relative).await?
                    {
                        trashed.push(TrashedFrame { asset_id, sha256: sha256.clone() });
                        break;
                    }
                }
            }
            if !trashed.is_empty() {
                self.record_trashed(*id, &trashed).await?;
            }
        }
        Ok(ids.len())
    }
}
