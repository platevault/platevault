// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Wrap up's Trash step (spec 065 PRJ-FR-15/16, 071 STO-FR-14 to STO-FR-16;
//! D19, D-W43, D-W70, D-W74, D-W116): three rows, each moving to the OS
//! Trash only when the user ticks it.
//!
//! - Rejected frames: the Project's light frames whose applicable library
//!   quality is Unusable, every copy or none. A frame another open Project's
//!   View places is refused with its name; a Closed or Archived Project's
//!   kept View doesn't block. Only copies in Captures locations move.
//! - `Processing/` files: every file and link below the Project's
//!   `Processing/`, except what the Output protection keeps (the masters it
//!   offered and nobody adopted, which the step names so the user can adopt
//!   them first). An adopted master's generated source is listed as a
//!   duplicate naming the master it relies on, the kept library copy.
//!   `Output/` is never walked.
//! - Duplicate copies: the extra byte-identical copies of the Project's
//!   light and calibration frames. The kept copy is the one in a Captures or
//!   Calibration location, the earliest registered, else the earliest
//!   registered location; a tie in one location keeps the copy catalogued
//!   first. A copy another open Project's View places is refused.
//!
//! Every refusal is listed with its reason. The consent is per offered item:
//! an unticked row's changes, or a refused item's, never stale a ticked one.
//! Execution recomputes the plan and refuses a ticked row whose offered item
//! moved, journals exactly the items the review offered, re-verifies each copy (and the kept copy a duplicate
//! relies on) and asks the OS Trash again immediately before its move through
//! the storage journal, and moves a rejected frame whole or not at all. Moved
//! library copies are recorded Trashed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use persistence_library::{TrashBasis, TrashItemDraft, TrashedFrame, WrapUpFrame, WrapUpTrash};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::project_folder;
use crate::apply::files;
use crate::custody::trash::{MoveRefused, OsTrash};
use crate::custody::{observe_entry, verify_source};
use crate::layout::PROCESSING_FOLDER;
use crate::library::{blocking, Library};
use crate::project_output::OutputProtection;
use crate::{
    ApplicableQuality, Asset, Availability, CustodyFact, CustodyKind, EntryEvidence, EntryKind,
    ItemChange, ItemOutcome, ItemPhase, ItemReason, KeptCopy, LibraryError, Location, LocationRole,
    NativePath, ObservationFingerprint, ReasonCode, StorageItem, StorageOperationState,
    TrashCandidate, TrashGroup, TrashGroupOffer, TrashRefusal, TrashReport, TrashRequest,
    TrashReview, TrashSupport, WrapUpOutcome, WrapUpStep,
};

/// One row's items with what each journals.
pub(super) struct Planned {
    pub(super) candidate: TrashCandidate,
    pub(super) items: Vec<TrashItemDraft>,
}

/// The review's rows before the OS Trash is asked about them: every row the
/// custody checks offer, whatever the Trash supports where it lies, and
/// every other refusal. The consent covers its offered items; Trash support
/// is asked at the review (which rows the user saw offered) and again at
/// each move, never in the consent itself.
struct Plan {
    project_id: Uuid,
    desired_revision: crate::Revision,
    rows: BTreeMap<TrashGroup, Vec<Planned>>,
    refused: BTreeMap<TrashGroup, Vec<TrashRefusal>>,
    protected_masters: Vec<NativePath>,
    /// The Project's `Processing/` folder, when it has a Project folder.
    processing: Option<PathBuf>,
    /// The locations and open-View placements the plan read, to check a
    /// dropped frame's copies one by one ([`frame_copy_hash`]).
    locations: Vec<Location>,
    in_open_views: BTreeMap<Uuid, Vec<String>>,
}

/// An OS Trash that keeps everything: the plan asks no real Trash.
struct KeepsAll;

impl OsTrash for KeepsAll {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused> {
        Err(MoveRefused::Refused(format!("{} is only planned, never moved", entry.display())))
    }
}

impl Library {
    /// The Trash step as it opens: its three rows with what each moves,
    /// keeps and refuses, the custody refusals of `trash` included. It hashes
    /// the `Processing/` files so execution can re-verify them; it moves and
    /// records nothing.
    ///
    /// # Errors
    /// `InvalidInput` for a Project that is not open; `NotFound` for an
    /// unknown Project; catalog errors.
    pub async fn trash_review(
        &self,
        project_id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<TrashReview, LibraryError> {
        let plan = self.trash_plan(project_id, Scan::Full).await?;
        blocking(move || review(&plan, trash.as_ref())).await
    }

    /// Execute the Trash step for the rows the user ticked (D-W43) and record
    /// it: Finished, or Skipped when nothing was ticked though something was
    /// offered. An unticked row moves nothing and its changes stale nothing.
    /// Of a ticked row, exactly the items the review offered are journaled;
    /// one the OS Trash no longer keeps is refused by name at its move.
    ///
    /// # Errors
    /// `Conflict` when an offered item of a ticked row moved since the user
    /// saw it (the response names every such item and nothing moves), or
    /// for a damaged digest;
    /// `InvalidInput` while Wrap up doesn't open or before Clean up is
    /// recorded; journal and catalog failures.
    pub async fn wrap_up_trash(
        &self,
        request: &TrashRequest,
        trash: Arc<dyn OsTrash>,
    ) -> Result<TrashReport, LibraryError> {
        let project_id = request.project_id;
        let consent = parse_digest(&request.digest);
        let ticked: BTreeSet<TrashGroup> = request.ticked.iter().copied().collect();
        // Execution lists no folder: each approved `Processing/` file is
        // reached by the path its consent names, so a folder that can't be
        // listed never hides it.
        let approved = consent.as_ref().map_or(Some(Vec::new()), |consent| {
            consent
                .get(&TrashGroup::ProcessingFiles)
                .filter(|_| ticked.contains(&TrashGroup::ProcessingFiles))
                .map_or(Some(Vec::new()), |offer| {
                    offer
                        .approved()
                        .map(|token| {
                            split_token(token)
                                .1
                                .and_then(|tag| tag.paths.first()?.relative_path().ok())
                        })
                        .collect()
                })
        });
        let mut plan = self
            .trash_plan(project_id, Scan::Approved(approved.clone().unwrap_or_default()))
            .await?;
        let conflict =
            |current| LibraryError::Conflict { id: project_id, current, successors: Vec::new() };
        let (Some(consent), Some(_)) = (consent, approved) else {
            return Err(conflict(plan.desired_revision));
        };
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        // Every refused approved item is collected before anything is
        // journaled: one refusal moves nothing, and names all of them.
        let mut refused = Vec::new();
        for group in TrashGroup::ORDER.into_iter().filter(|group| ticked.contains(group)) {
            let Some(offer) = consent.get(&group) else {
                return Err(conflict(plan.desired_revision));
            };
            // Each approved item is checked on its own: a refused or
            // unoffered item, changed or gone, stales nothing.
            let mut current = BTreeMap::new();
            for planned in plan.rows.remove(&group).unwrap_or_default() {
                current.insert(row_hash(group, &planned)?, planned);
            }
            for token in offer.approved() {
                let (hash, tag) = split_token(token);
                let Some(planned) = current.remove(hash) else {
                    let copies_now = self.copies_now(group, tag.as_ref()).await?;
                    refused.extend(refusal(group, &plan, tag, &copies_now, current.values()));
                    continue;
                };
                // A copy the rejected-frames row moves isn't moved again.
                items.extend(
                    planned
                        .items
                        .into_iter()
                        .filter(|item| seen.insert(item.draft.source.path.clone())),
                );
            }
        }
        if !refused.is_empty() {
            for item in &refused {
                tracing::warn!(path = ?item.path, reason = ?item.reason.code, "trash: an approved item is gone or changed since review");
            }
            return Err(LibraryError::ApprovalRefused {
                id: project_id,
                current: plan.desired_revision,
                refused: refused.into(),
            });
        }
        if items.is_empty() {
            let offered = consent.values().any(|offer| offer.approved().next().is_some());
            let outcome = if offered { WrapUpOutcome::Skipped } else { WrapUpOutcome::Finished };
            let record = self
                .catalog()
                .record_wrap_up_step(project_id, plan.desired_revision, WrapUpStep::Trash, outcome)
                .await?;
            return Ok(TrashReport { record, moved: Vec::new(), refused: Vec::new() });
        }
        let journal = self.catalog().begin_trash(project_id, plan.desired_revision, &items).await?;
        self.drive_trash(journal, &trash).await
    }

    /// The catalog's record now of each copy a dropped rejected frame's token
    /// names, in its paths' order (`None` for one the catalog no longer
    /// has); empty when the token names no copy ids, so none can be checked.
    async fn copies_now(
        &self,
        group: TrashGroup,
        tag: Option<&TokenTag>,
    ) -> Result<Vec<Option<Asset>>, LibraryError> {
        let Some(tag) = tag.filter(|tag| {
            group == TrashGroup::RejectedFrames && tag.assets.len() == tag.paths.len()
        }) else {
            return Ok(Vec::new());
        };
        let mut copies = Vec::with_capacity(tag.assets.len());
        for &id in &tag.assets {
            copies.push(match self.catalog().asset(id).await {
                Ok(asset) => Some(asset),
                Err(LibraryError::NotFound(_)) => None,
                Err(error) => return Err(error),
            });
        }
        Ok(copies)
    }

    async fn trash_plan(&self, project_id: Uuid, scan: Scan) -> Result<Plan, LibraryError> {
        let status = self.catalog().wrap_up_status(project_id).await?;
        if !status.lifecycle.is_open() {
            return Err(LibraryError::InvalidInput(format!(
                "a {} Project is locked; its Trash step is a read-only record",
                status.lifecycle
            )));
        }
        let basis = self.catalog().trash_basis(project_id).await?;
        let protection = self.output_protection(project_id).await?;
        let custody = self.calibration_custody_facts().await?;
        blocking(move || plan(&basis, &protection, &custody, &scan)).await
    }

    /// Run or resume a journaled Trash step until it settles, record the
    /// Trashed library copies, which announces their locations to new-capture
    /// discovery ([`Library::record_trashed`]), and the step Finished.
    pub(super) async fn drive_trash(
        &self,
        journal: WrapUpTrash,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<TrashReport, LibraryError> {
        let catalog = self.catalog();
        let storage = journal.storage_operation_id;
        let operation = catalog.storage_operation(storage).await?;
        if operation.state == StorageOperationState::Reviewed {
            catalog.start_storage_operation(storage).await?;
        }
        let mut frames: BTreeMap<Uuid, Vec<u32>> = BTreeMap::new();
        for item in journal.items.iter().filter(|item| item.group == TrashGroup::RejectedFrames) {
            if let Some(frame) = item.item_id {
                frames.entry(frame).or_default().push(item.seq);
            }
        }
        // Only an approved item gone or changed refuses the batch; refused frames and rejected duplicates never block the approved moves.
        self.refuse_partial_frames(storage, &frames, trash).await?;
        let operation = self.run_storage_operation(storage, Arc::clone(trash)).await?;
        let mut trashed = Vec::new();
        let mut recorded = Vec::new();
        for item in journal.items.iter().filter(|item| !item.recorded) {
            let step = &operation.items[item.seq as usize];
            if step.outcome != Some(ItemOutcome::Trashed) {
                continue;
            }
            recorded.push(item.seq);
            if let (Some(asset_id), Some(sha256)) = (item.asset_id, step.source.sha256.clone()) {
                trashed.push(TrashedFrame { asset_id, sha256 });
            }
        }
        if !trashed.is_empty() {
            self.record_trashed(storage, &trashed).await?;
        }
        catalog.mark_wrap_up_trash_recorded(storage, &recorded).await?;
        let record = catalog.finish_trash(&journal).await?;
        let mut moved = Vec::new();
        let mut refused = Vec::new();
        for (item, step) in journal.items.iter().zip(&operation.items) {
            match (step.outcome, &step.reason) {
                (Some(ItemOutcome::Trashed), _) => moved.push(step.source.path.clone()),
                (_, Some(reason)) => refused.push(TrashRefusal {
                    id: item.item_id,
                    path: step.source.path.clone(),
                    reason: reason.clone(),
                }),
                _ => {}
            }
        }
        Ok(TrashReport { record, moved, refused })
    }

    /// A rejected frame moves whole (STO-FR-15): before the first of its
    /// copies moves, every copy re-verifies, and one that doesn't refuses
    /// them all, naming it.
    pub(super) async fn refuse_partial_frames(
        &self,
        storage: Uuid,
        frames: &BTreeMap<Uuid, Vec<u32>>,
        trash: &Arc<dyn OsTrash>,
    ) -> Result<(), LibraryError> {
        let catalog = self.catalog();
        for seqs in frames.values() {
            let operation = catalog.storage_operation(storage).await?;
            let steps: Vec<StorageItem> =
                operation.items.into_iter().filter(|step| seqs.contains(&step.seq)).collect();
            if !steps.iter().all(|step| step.phase == ItemPhase::Pending) {
                continue;
            }
            let sources: Vec<EntryEvidence> =
                steps.iter().map(|step| step.source.clone()).collect();
            let trash = Arc::clone(trash);
            let refusal = blocking(move || {
                Ok(sources.iter().find_map(|source| {
                    movable(source, trash.as_ref()).err().map(|why| (source.path.clone(), why))
                }))
            })
            .await?;
            let Some((path, reason)) = refusal else { continue };
            for step in &steps {
                let why = if step.source.path == path {
                    reason.clone()
                } else {
                    ItemReason::new(
                        reason.code,
                        format!(
                            "another copy of this frame was refused: {}: {}",
                            path.display(),
                            reason.detail
                        ),
                    )
                };
                let change = ItemChange {
                    phase: ItemPhase::Settled,
                    outcome: Some(ItemOutcome::Blocked),
                    reason: Some(why),
                    written: None,
                };
                catalog.advance_storage_item(storage, step.seq, step.revision, &change).await?;
            }
        }
        Ok(())
    }
}

/// D19 for one copy about to move: its volume keeps what the OS Trash
/// receives, and it still holds its reviewed identity and digest.
fn movable(source: &EntryEvidence, trash: &dyn OsTrash) -> Result<(), ItemReason> {
    let path = source
        .path
        .to_path_buf()
        .map_err(|error| ItemReason::new(ReasonCode::SourceUnavailable, error.to_string()))?;
    if let TrashSupport::Unsupported { reason, detail } =
        trash.support(&path, source.fingerprint.size_bytes)
    {
        return Err(ItemReason::new(
            ReasonCode::TrashUnsupported,
            format!("{detail} ({reason:?})"),
        ));
    }
    verify_source(source)
}

/// What the rejected-frame and duplicate rows read about library copies:
/// shared by the Project's Trash step and the library's own clean-ups.
pub(super) struct Facts<'a> {
    pub(super) locations: BTreeMap<Uuid, (usize, &'a Location)>,
    pub(super) in_open_views: &'a BTreeMap<Uuid, Vec<String>>,
    /// Copies a session's calibration pin holds; they never move.
    pub(super) pinned: &'a BTreeSet<Uuid>,
    pub(super) first_observed: &'a BTreeMap<Uuid, i64>,
    pub(super) trash: &'a dyn OsTrash,
}

impl<'a> Facts<'a> {
    pub(super) fn new(
        locations: &'a [Location],
        in_open_views: &'a BTreeMap<Uuid, Vec<String>>,
        pinned: &'a BTreeSet<Uuid>,
        first_observed: &'a BTreeMap<Uuid, i64>,
        trash: &'a dyn OsTrash,
    ) -> Self {
        let locations = locations
            .iter()
            .enumerate()
            .map(|(order, location)| (location.id, (order, location)))
            .collect();
        Self { locations, in_open_views, pinned, first_observed, trash }
    }

    fn file(&self, asset: &Asset) -> Option<PathBuf> {
        let (_, location) = self.locations.get(&asset.location_id)?;
        Some(location.path.to_path_buf().ok()?.join(asset.relative_path.relative_path().ok()?))
    }

    fn library_copy(
        &self,
        copy: &Asset,
        captures_only: bool,
    ) -> Result<EntryEvidence, (Option<NativePath>, ItemReason)> {
        let path = self.file(copy);
        if let Some(path) = path.as_deref().filter(|_| self.pinned.contains(&copy.id)) {
            return Err((
                Some(NativePath::from_path(path)),
                ItemReason::new(
                    ReasonCode::PinnedByCalibration,
                    format!("{} is pinned by a session's calibration", path.display()),
                ),
            ));
        }
        library_copy(copy, path, &self.locations, self.in_open_views, self.trash, captures_only)
    }

    /// A library-Unusable frame: every copy or none.
    pub(super) fn plan_rejected(
        &self,
        frame: &WrapUpFrame,
        planned: &mut BTreeMap<TrashGroup, Vec<Planned>>,
        refused: &mut BTreeMap<TrashGroup, Vec<TrashRefusal>>,
    ) {
        let copies: Vec<&Asset> =
            frame.copies.iter().filter(|copy| copy.availability != Availability::Missing).collect();
        let Some(first) = copies.first() else { return };
        let mut items = Vec::new();
        let mut refusal = None;
        for copy in &copies {
            match self.library_copy(copy, true) {
                Ok(evidence) => items.push(TrashItemDraft {
                    group: TrashGroup::RejectedFrames,
                    item_id: Some(frame.key),
                    asset_id: Some(copy.id),
                    draft: crate::StorageItemDraft {
                        source: evidence,
                        relied_on: Vec::new(),
                        destination: None,
                    },
                }),
                Err(refusal_of) => {
                    refusal = Some(refusal_of);
                    break;
                }
            }
        }
        match refusal {
            Some((path, reason)) => {
                refused.entry(TrashGroup::RejectedFrames).or_default().push(TrashRefusal {
                    id: Some(frame.key),
                    path: path.unwrap_or_else(|| {
                        NativePath::from_path(&self.file(first).unwrap_or_default())
                    }),
                    reason,
                });
            }
            None => planned.entry(TrashGroup::RejectedFrames).or_default().push(Planned {
                candidate: TrashCandidate {
                    id: Some(frame.key),
                    files: items.iter().map(|item| item.draft.source.path.clone()).collect(),
                    size_bytes: reclaim(items.iter().map(|item| &item.draft.source)),
                    kept: None,
                },
                items,
            }),
        }
    }

    /// The extra byte-identical copies among `copies`, each naming the copy kept.
    pub(super) fn plan_duplicates<'c>(
        &self,
        copies: impl IntoIterator<Item = &'c Asset>,
        planned: &mut BTreeMap<TrashGroup, Vec<Planned>>,
        refused: &mut BTreeMap<TrashGroup, Vec<TrashRefusal>>,
    ) {
        let mut by_bytes: BTreeMap<&str, Vec<&Asset>> = BTreeMap::new();
        for copy in copies.into_iter().filter(|copy| copy.availability != Availability::Missing) {
            if let Some(sha) = copy.fingerprint.content_sha256.as_deref() {
                by_bytes.entry(sha).or_default().push(copy);
            }
        }
        for copies in by_bytes.into_values().filter(|copies| copies.len() > 1) {
            let Some(keeper) = keeper(&copies, &self.locations, self.first_observed) else {
                continue;
            };
            let kept_path = self.file(keeper);
            for extra in copies.iter().filter(|copy| copy.id != keeper.id) {
                let kept = kept_copy(keeper, kept_path.as_deref(), &self.locations);
                let checked = kept.and_then(|kept| {
                    self.library_copy(extra, false)
                        .map_err(|(_, reason)| reason)
                        .map(|evidence| (evidence, kept))
                });
                match checked {
                    Ok((evidence, kept)) => {
                        planned.entry(TrashGroup::DuplicateCopies).or_default().push(Planned {
                            candidate: TrashCandidate {
                                id: Some(extra.id),
                                files: vec![evidence.path.clone()],
                                size_bytes: reclaim([&evidence]),
                                kept: Some(kept.path.clone()),
                            },
                            items: vec![TrashItemDraft {
                                group: TrashGroup::DuplicateCopies,
                                item_id: Some(extra.id),
                                asset_id: Some(extra.id),
                                draft: crate::StorageItemDraft {
                                    source: evidence,
                                    relied_on: vec![kept],
                                    destination: None,
                                },
                            }],
                        });
                    }
                    Err(reason) => {
                        refused.entry(TrashGroup::DuplicateCopies).or_default().push(
                            TrashRefusal {
                                id: Some(extra.id),
                                path: NativePath::from_path(&self.file(extra).unwrap_or_default()),
                                reason,
                            },
                        );
                    }
                }
            }
        }
    }
}

/// The three rows in one pass over the basis, in the step's order; kept
/// together because each row's refusals read the same location and View
/// facts. No OS Trash is asked: [`review`] asks it.
#[allow(clippy::too_many_lines)]
fn plan(
    basis: &TrashBasis,
    protection: &OutputProtection,
    custody: &[CustodyFact],
    scan: &Scan,
) -> Result<Plan, LibraryError> {
    let no_pins = BTreeSet::new();
    let trash = &KeepsAll;
    let facts =
        Facts::new(&basis.locations, &basis.in_open_views, &no_pins, &basis.first_observed, trash);
    let locations = &facts.locations;
    let mut planned: BTreeMap<TrashGroup, Vec<Planned>> = BTreeMap::new();
    let mut refused: BTreeMap<TrashGroup, Vec<TrashRefusal>> = BTreeMap::new();

    // Rejected frames.
    for frame in basis
        .frames
        .iter()
        .filter(|frame| frame.light && frame.quality == ApplicableQuality::Unusable)
    {
        facts.plan_rejected(frame, &mut planned, &mut refused);
    }

    // Processing files: a Project folder or `Processing/` that is a link, or
    // holds anything that can't be read, is refused as such, never offered
    // in part. Both are entered as themselves, as Apply enters the Project
    // folder, so a linked Project folder offers nothing from outside it.
    let mut protected_masters = Vec::new();
    let mut processing_at = None;
    if let Some(project) = project_folder(basis.parent.as_ref(), &basis.name)? {
        let processing = project.join(PROCESSING_FOLDER);
        processing_at = Some(processing.clone());
        let scanned = match scan {
            Scan::Full => files::files_below_from(&project, Path::new(PROCESSING_FOLDER)),
            // Execution lists no folder (STO-FR-15): it stats each approved
            // path, reached from the Project folder without following a link.
            // One no longer there, or reached through a link, is simply not
            // planned: a conflict.
            Scan::Approved(approved) => Ok(approved
                .iter()
                .filter(|relative| reached_as_itself(&project, relative))
                .cloned()
                .collect()),
        };
        match scanned {
            Ok(found) => {
                for relative in found {
                    let path = processing.join(&relative);
                    if protection.protects(&path) {
                        protected_masters.push(NativePath::from_path(&path));
                        continue;
                    }
                    let checked = processing_file(&path).and_then(|evidence| {
                        let kept = protection
                            .adopted_source_digest(&path)
                            .map(|digest| {
                                adopted_kept_copy(&path, &evidence, digest, custody, locations)
                            })
                            .transpose()?;
                        Ok((evidence, kept))
                    });
                    match checked {
                        Ok((evidence, _))
                            if protection.protects_bytes(evidence.sha256.as_deref()) =>
                        {
                            protected_masters.push(NativePath::from_path(&path));
                        }
                        Ok((evidence, kept)) => {
                            planned.entry(TrashGroup::ProcessingFiles).or_default().push(Planned {
                                candidate: TrashCandidate {
                                    id: None,
                                    files: vec![evidence.path.clone()],
                                    size_bytes: reclaim([&evidence]),
                                    kept: kept.as_ref().map(|kept| kept.path.clone()),
                                },
                                items: vec![TrashItemDraft {
                                    group: TrashGroup::ProcessingFiles,
                                    item_id: None,
                                    asset_id: None,
                                    draft: crate::StorageItemDraft {
                                        source: evidence,
                                        relied_on: kept.into_iter().collect(),
                                        destination: None,
                                    },
                                }],
                            });
                        }
                        Err(reason) => {
                            refused.entry(TrashGroup::ProcessingFiles).or_default().push(
                                TrashRefusal {
                                    id: None,
                                    path: NativePath::from_path(&path),
                                    reason,
                                },
                            );
                        }
                    }
                }
            }
            Err(unreadable) => refused.entry(TrashGroup::ProcessingFiles).or_default().extend(
                unreadable.into_iter().map(|(path, reason)| TrashRefusal {
                    id: None,
                    path: NativePath::from_path(&path),
                    reason,
                }),
            ),
        }
    }

    // Duplicate copies.
    for frame in &basis.frames {
        facts.plan_duplicates(&frame.copies, &mut planned, &mut refused);
    }

    Ok(Plan {
        project_id: basis.project_id,
        desired_revision: basis.desired_revision,
        rows: planned,
        refused,
        protected_masters,
        processing: processing_at,
        locations: basis.locations.clone(),
        in_open_views: basis.in_open_views.clone(),
    })
}

/// How the `Processing/` files are found: the review lists all of it;
/// execution stats only the approved paths (relative to `Processing/`),
/// listing no folder.
enum Scan {
    Full,
    Approved(Vec<PathBuf>),
}

/// Whether `Processing/relative` names an entry below the Project folder
/// reached as itself: every folder from `project` down is a real folder,
/// not a link or junction, read by stat alone so a folder that can't be
/// listed is still crossed.
fn reached_as_itself(project: &Path, relative: &Path) -> bool {
    let normal = relative.components().all(|part| matches!(part, Component::Normal(_)));
    if !normal || relative.as_os_str().is_empty() {
        return false;
    }
    let mut folder = project.to_path_buf();
    let real = |folder: &Path| {
        fs::symlink_metadata(folder).is_ok_and(|metadata| {
            metadata.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&metadata)
        })
    };
    if !real(&folder) {
        return false;
    }
    folder.push(PROCESSING_FOLDER);
    if !real(&folder) {
        return false;
    }
    relative.parent().into_iter().flat_map(Path::components).all(|part| {
        folder.push(part);
        real(&folder)
    })
}

/// What a digest token names beside its hash: the reviewed item's id and
/// its paths, relative to `Processing/` for a `Processing/` file, else
/// every library copy the row moves, with each path's [`copy_hash`] at
/// review (in the same order) so a refusal names the copy that changed,
/// and each library copy's asset id, so a frame that drops out of the plan
/// still has each copy checked against its own hash ([`frame_copy_hash`]).
#[derive(serde::Serialize, serde::Deserialize)]
struct TokenTag {
    id: Option<Uuid>,
    paths: Vec<NativePath>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    copies: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    assets: Vec<Uuid>,
}

/// The hash of what `row` plans for the copy at `path`: its asset, source
/// evidence and kept copies. `None` when the row moves nothing at `path`.
fn copy_hash(row: &Planned, path: &NativePath) -> Option<String> {
    let drafts: Vec<_> = row
        .items
        .iter()
        .filter(|item| &item.draft.source.path == path)
        .map(|item| (item.asset_id, &item.draft.source, &item.draft.relied_on))
        .collect();
    if drafts.is_empty() {
        return None;
    }
    sha256_json(&drafts).ok()
}

/// What [`copy_hash`] gives for `copy` as a rejected frame's copy planned
/// from the catalog now; `None` when its custody checks refuse it (no
/// recorded digest, not online, in another open View).
fn frame_copy_hash(facts: &Facts<'_>, copy: &Asset) -> Option<String> {
    let evidence = facts.library_copy(copy, true).ok()?;
    let relied_on: Vec<KeptCopy> = Vec::new();
    sha256_json(&[(Some(copy.id), &evidence, &relied_on)]).ok()
}

/// The refusals of one approved item that no longer matches its review,
/// named by the id and paths its token carries. Each reviewed path is
/// classified by stat: gone only when nothing sits there, unreachable when
/// the stat fails any other way (such as a folder that can't be searched),
/// changed when the copy is there but is planned differently from its
/// review: by `current`'s row for the item, else, for a rejected frame that
/// dropped out of the plan, by its own catalog record now (`copies_now`).
/// When no copy can be checked, every reviewed copy is named; when none
/// explains the change (the token carries no per-copy hashes, or the row
/// changed as a whole), the first path is named as changed.
fn refusal<'a>(
    group: TrashGroup,
    plan: &Plan,
    tag: Option<TokenTag>,
    copies_now: &[Option<Asset>],
    current: impl IntoIterator<Item = &'a Planned>,
) -> Vec<TrashRefusal> {
    let processing = plan.processing.as_deref();
    let id = tag.as_ref().and_then(|tag| tag.id);
    let (paths, copies) = tag.map(|tag| (tag.paths, tag.copies)).unwrap_or_default();
    let paths: Vec<PathBuf> = paths
        .iter()
        .filter_map(|path| match (group, processing) {
            (TrashGroup::ProcessingFiles, Some(root)) => {
                path.relative_path().ok().map(|relative| root.join(relative))
            }
            _ => path.to_path_buf().ok(),
        })
        .collect();
    let named: Vec<NativePath> = paths.iter().map(|path| NativePath::from_path(path)).collect();
    // The same item as planned now: by id, else by a path it moves.
    let now = current.into_iter().find(|row| match id {
        Some(id) => row.candidate.id == Some(id),
        None => row.candidate.files.iter().any(|file| named.contains(file)),
    });
    let refused = |path: &Path, code, detail: String| TrashRefusal {
        id,
        path: NativePath::from_path(path),
        reason: ItemReason::new(code, detail),
    };
    let (no_pins, no_order) = (BTreeSet::new(), BTreeMap::new());
    let facts = Facts::new(&plan.locations, &plan.in_open_views, &no_pins, &no_order, &KeepsAll);
    // Each copy's hash as planned now; `None` when it can't be checked.
    let hash_now = |index: usize| match now {
        Some(row) => Some(copy_hash(row, &named[index])),
        None => copies_now
            .get(index)
            .map(|copy| copy.as_ref().and_then(|copy| frame_copy_hash(&facts, copy))),
    };
    let (mut checked, mut unchecked) = (false, Vec::new());
    let mut out = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => out.push(refused(
                path,
                ReasonCode::SourceUnavailable,
                "gone since its review".to_string(),
            )),
            Err(error) => {
                tracing::warn!(?path, kind = ?error.kind(), "trash: an approved item can't be reached since review");
                out.push(refused(
                    path,
                    ReasonCode::SourceUnavailable,
                    format!("unreachable since its review ({:?})", error.kind()),
                ));
            }
            Ok(_) => {
                let Some(reviewed) = copies.get(index) else { continue };
                let planned = hash_now(index);
                checked |= planned.is_some();
                match planned {
                    Some(planned) if planned.as_ref() == Some(reviewed) => {}
                    Some(_) => out.push(refused(
                        path,
                        ReasonCode::SourceDrift,
                        "changed since its review".to_string(),
                    )),
                    None => unchecked.push(path),
                }
            }
        }
    }
    // Only when no copy could be checked is every reviewed copy named.
    if !checked {
        out.extend(unchecked.into_iter().map(|path| {
            refused(path, ReasonCode::SourceDrift, "changed since its review".to_string())
        }));
    }
    if out.is_empty() {
        out.push(match paths.first() {
            Some(first) => {
                refused(first, ReasonCode::SourceDrift, "changed since its review".to_string())
            }
            None => refused(
                &processing.and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default(),
                ReasonCode::SourceDrift,
                "changed or gone since its review".to_string(),
            ),
        });
    }
    out
}

/// A digest token: its item hash and what it names ([`TokenTag`]); `None`
/// when the token names nothing or doesn't decode.
fn split_token(token: &str) -> (&str, Option<TokenTag>) {
    let Some((hash, encoded)) = token.split_once('~') else { return (token, None) };
    let tag = hex::decode(encoded).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    (hash, tag)
}

/// The token for `hash`, carrying the item's id and paths.
fn token(hash: &str, tag: &TokenTag) -> Result<String, LibraryError> {
    let encoded = serde_json::to_vec(tag)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    Ok(format!("{hash}~{}", hex::encode(encoded)))
}

mod kept;
mod review;
#[allow(clippy::wildcard_imports)]
use kept::*;
pub(super) use kept::{consented, reclaim};
#[allow(clippy::wildcard_imports)]
use review::*;
