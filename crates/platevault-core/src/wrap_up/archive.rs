// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Archive and Close (spec 065 PRJ-FR-14/25, 071 STO-FR-06 to STO-FR-08,
//! STO-FR-13; D06, D19, D-W80, D-W111, D-W120).
//!
//! Archive's review lays out every file of the Project's sessions by the
//! naming templates, keeps each session another open Project holds (or
//! whose files its View places) at its path and names that Project, and
//! lists the kept-View links it repoints. A Closed or Archived Project
//! doesn't keep a session, and a suggestion doesn't count. Close project…
//! records the Archive step, the Closed snapshot and the lifecycle in one
//! transaction, then the archive runs while the Project reads Closing.
//!
//! Each file goes through the verified-transfer journal: copied, re-read
//! and verified; then its catalog record moves to the copy, and the
//! destination is announced to new-capture discovery
//! ([`Library::subscribe_recorded_paths`]); then every kept-View link that
//! read the original is rebuilt to read the copy after a no-follow check
//! that it is still the recorded link, and recorded beside the frozen
//! manifest; only then is the original retired to the OS Trash, re-verified
//! first, unless the archive keeps originals (D-W174): then the journal is
//! a Copy and each original stays where it is once its references moved.
//! Once the original settled, retired or kept, the source is
//! announced; until then discovery holds the original at its path by the
//! size and time the move started from. A link that can't be repointed
//! keeps the original. Every step is durable, so a stop resumes from the
//! recorded phase and the archive settles its Project Archived, or Closed
//! when nothing moved.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use persistence_library::{ArchiveAsset, ArchiveDraft, ArchiveRun, KeptLinkRecord};
use platevault_pixels::measure;
use sha2::{Digest, Sha256};
use uuid::Uuid;

mod helpers;
#[allow(clippy::wildcard_imports)]
use helpers::*;

use super::project_folder;
use crate::custody::journal::RetireCheck;
use crate::custody::trash::OsTrash;
use crate::custody::{link_reads, observe_entry, same_identity, transfer};
use crate::import::{classify, naming_metadata, writability};
use crate::inventory::RootRefusal;
use crate::layout::VIEW_FOLDER;
use crate::library::{blocking, Library};
use crate::ArchiveRefused::{ArchiveFolder as Folder, File, UnverifiedCopy, ViewLink};
use crate::{
    inventory, ArchiveDestinationCheck, ArchiveEmptyReason, ArchiveFile, ArchiveMoveOutcome,
    ArchiveOriginals, ArchiveProgress, ArchiveRefused, ArchiveRetryRequest, ArchiveReview,
    ArchiveSelection, ArchiveSessionOffer, Availability, CloseReport, CloseRequest, EntryEvidence,
    EntryKind, FileIdentity, ItemChange, ItemOutcome, ItemPhase, ItemReason, KeptViewLink,
    LibraryError, Location, MeasurementMethod, NamingFallback, NativePath, ObservationFingerprint,
    ReasonCode, Revision, StorageItem, StorageItemDraft, StorageOperationState,
    TransferDestination, Writability,
};

/// What an archive asks while it runs.
pub trait ArchiveControl: Send + Sync {
    /// `PlateVault` is closing: stop before the next durable step. The next
    /// start resumes from it ([`Library::recover_wrap_up`]).
    fn interrupted(&self) -> bool {
        false
    }
}

impl ArchiveControl for crate::apply::Unattended {}

/// Archives this process is running now.
static RUNNING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

/// Exclusive claim on one archive for this process; released on drop.
struct Claim(Uuid);

impl Claim {
    fn take(id: Uuid) -> Result<Self, LibraryError> {
        if RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id) {
            Ok(Self(id))
        } else {
            Err(LibraryError::InvalidInput(format!("archive {id} is already running")))
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&self.0);
    }
}

/// Whether a journaled archive is currently driven by this process.
pub fn archive_running(storage_operation_id: Uuid) -> bool {
    RUNNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&storage_operation_id)
}

/// An archive review and the journal drafts of each selectable session.
struct Plan {
    review: ArchiveReview,
    drafts: BTreeMap<Uuid, Vec<ArchiveDraft>>,
}

type EntryKey = (Uuid, Revision, u32);

const fn key(link: &KeptViewLink) -> EntryKey {
    (link.project_id, link.generation, link.seq)
}

impl Library {
    /// Archive's review of a Project's Wrap up (STO-FR-06/13): its sessions
    /// laid out for `destination`, the ones other open Projects keep, and
    /// the kept-View links the archive repoints. Writes and moves nothing.
    ///
    /// # Errors
    /// `InvalidInput` for a Project that is not open or a retired
    /// destination; `NotFound` for an unknown Project or location.
    pub async fn wrap_up_archive_review(
        &self,
        project_id: Uuid,
        destination: Uuid,
    ) -> Result<ArchiveReview, LibraryError> {
        let sessions = self.archivable_sessions(project_id).await?;
        Ok(self.archive_plan(Some(project_id), &sessions, destination).await?.review)
    }

    /// Sessions > Archive's review (LIB-FR-17, STO-FR-13): the same rule for
    /// the sessions the user selected; no Project closes or changes.
    ///
    /// # Errors
    /// As [`Self::wrap_up_archive_review`].
    pub async fn sessions_archive_review(
        &self,
        sessions: &[Uuid],
        destination: Uuid,
    ) -> Result<ArchiveReview, LibraryError> {
        let sessions: BTreeSet<Uuid> = sessions.iter().copied().collect();
        Ok(self.archive_plan(None, &sessions, destination).await?.review)
    }

    /// Run Sessions > Archive as reviewed: the kept Views of Closed and
    /// Archived Projects that read the moved files are repointed.
    ///
    /// # Errors
    /// `Conflict` when the review moved; `InvalidInput` for a session that
    /// can't move or that an open Project now keeps; journal and catalog
    /// failures.
    pub async fn sessions_archive(
        &self,
        selection: &ArchiveSelection,
        trash: Arc<dyn OsTrash>,
        control: &dyn ArchiveControl,
    ) -> Result<ArchiveProgress, LibraryError> {
        let sessions: BTreeSet<Uuid> = selection.sessions.iter().copied().collect();
        let drafts = self.confirmed(None, &sessions, selection).await?;
        let storage = self.catalog().begin_sessions_archive(&drafts, selection.originals).await?;
        self.run_archive(storage, &trash, control).await
    }

    /// Close project… (PRJ-FR-14/25): Archive's Proceed. Records the Archive
    /// step, takes the Closed snapshot and locks the Project for good, then
    /// runs the selected archive while the Project reads Closing; it ends
    /// Archived, or Closed when nothing was archived. With no session
    /// selected the Project closes with no archive. A stop (`control`)
    /// leaves the Project Closing until [`Self::recover_wrap_up`] resumes it.
    ///
    /// # Errors
    /// `Conflict` when the Project or the archive review moved since the
    /// user saw it; `InvalidInput` while Wrap up doesn't open, before Trash
    /// is recorded, or for a session that can't move; catalog and journal
    /// failures.
    pub async fn close_project(
        &self,
        request: &CloseRequest,
        trash: Arc<dyn OsTrash>,
        control: &dyn ArchiveControl,
    ) -> Result<CloseReport, LibraryError> {
        let project_id = request.project_id;
        let (drafts, originals) = match &request.archive {
            Some(selection) if !selection.sessions.is_empty() => {
                let sessions = self.archivable_sessions(project_id).await?;
                (self.confirmed(Some(project_id), &sessions, selection).await?, selection.originals)
            }
            _ => (Vec::new(), ArchiveOriginals::default()),
        };
        let method = MeasurementMethod::new(measure::METHOD.name, measure::METHOD.version);
        let closed = self
            .catalog()
            .close_project(project_id, request.desired_revision, &method, &drafts, originals)
            .await?;
        let archive = match closed.storage_operation_id {
            Some(storage) => Some(self.run_archive(storage, &trash, control).await?),
            None => None,
        };
        let lifecycle = self.catalog().wrap_up_status(project_id).await?.lifecycle;
        Ok(CloseReport { lifecycle, snapshot: closed.snapshot, archive })
    }

    async fn archivable_sessions(&self, project_id: Uuid) -> Result<BTreeSet<Uuid>, LibraryError> {
        let desired = self.catalog().project_desired(project_id).await?;
        if !desired.lifecycle.is_open() {
            return Err(LibraryError::InvalidInput(format!(
                "a {} Project is locked; its Archive is a read-only record",
                desired.lifecycle
            )));
        }
        Ok(desired.sessions.iter().map(|held| held.session_id).collect())
    }

    /// The drafts of the sessions `selection` confirmed, against the review
    /// as it stands now.
    async fn confirmed(
        &self,
        project: Option<Uuid>,
        sessions: &BTreeSet<Uuid>,
        selection: &ArchiveSelection,
    ) -> Result<Vec<ArchiveDraft>, LibraryError> {
        let mut plan = self.archive_plan(project, sessions, selection.destination).await?;
        if plan.review.digest != selection.digest {
            return Err(LibraryError::Conflict {
                id: project.unwrap_or(selection.destination),
                current: 0,
                successors: Vec::new(),
            });
        }
        if let Some(refusal) = &plan.review.destination_refusal {
            return Err(LibraryError::InvalidInput(refusal.detail.clone()));
        }
        let mut drafts = Vec::new();
        for session in &selection.sessions {
            let Some(session_drafts) = plan.drafts.remove(session) else {
                let why = plan
                    .review
                    .sessions
                    .iter()
                    .find(|offer| offer.session_id == *session)
                    .map_or_else(
                        || "it is not one of the reviewed sessions".to_owned(),
                        |offer| match (&offer.hold, offer.kept_by.is_empty()) {
                            (_, false) => format!("{} holds it", offer.kept_by.join(", ")),
                            (Some(hold), true) => hold.detail.clone(),
                            (None, true) => "it has no file to move".to_owned(),
                        },
                    );
                return Err(LibraryError::InvalidInput(format!(
                    "session {session} can't be archived: {why}"
                )));
            };
            drafts.extend(session_drafts);
        }
        if drafts.is_empty() {
            return Err(LibraryError::InvalidInput("the archive has no file to move".into()));
        }
        Ok(drafts)
    }

    // One pass lays out, holds and drafts each file in review order, as the
    // run Prepare planner does (prepare.rs); splitting it scatters the holds.
    #[allow(clippy::too_many_lines)]
    async fn archive_plan(
        &self,
        project: Option<Uuid>,
        sessions: &BTreeSet<Uuid>,
        destination_id: Uuid,
    ) -> Result<Plan, LibraryError> {
        let catalog = self.catalog();
        let destination = catalog.location(destination_id).await?;
        if !destination.is_archive_destination() {
            return Err(LibraryError::InvalidInput(format!(
                "location '{}' is not an active archive location",
                destination.name
            )));
        }
        let root = destination.path.to_path_buf()?;
        let assets = catalog.archive_assets(sessions).await?;
        let holders = catalog.archive_holders(project, sessions).await?;
        let asset_ids: BTreeSet<Uuid> = assets.iter().map(|asset| asset.asset.id).collect();
        let links = catalog.kept_view_links(project, &asset_ids).await?;
        let locations: BTreeMap<Uuid, Location> = catalog
            .list_locations()
            .await?
            .into_iter()
            .map(|location| (location.id, location))
            .collect();
        let (probe, destination_refusal) = {
            let destination = destination.clone();
            blocking(move || Ok(probe_destination(&destination))).await?
        };
        let mut layouts = BTreeMap::new();
        for asset in &assets {
            layouts.insert(asset.asset.id, self.archive_layout(asset).await?);
        }
        let mut claimed: BTreeSet<PathBuf> = BTreeSet::new();
        let mut offers = Vec::new();
        let mut drafts = BTreeMap::new();
        let mut listed_links = Vec::new();
        for session in sessions {
            let kept_by = holders.get(session).cloned().unwrap_or_default();
            let mut files = Vec::new();
            let mut hold: Option<ItemReason> = None;
            let mut session_drafts = Vec::new();
            for archived in assets.iter().filter(|asset| asset.session_id == *session) {
                let asset = &archived.asset;
                let Some(from) = absolute(&locations, asset.location_id, &asset.relative_path)
                else {
                    continue;
                };
                let laid_out = layouts.remove(&asset.id).unwrap_or_else(|| Err(String::new()));
                let to_path = match &laid_out {
                    Ok((to_path, _)) => Some(to_path.clone()),
                    Err(detail) => {
                        hold.get_or_insert_with(|| {
                            ItemReason::new(ReasonCode::WriteFailed, format!("naming: {detail}"))
                        });
                        None
                    }
                };
                let to =
                    to_path.as_ref().and_then(|path| Some(root.join(path.relative_path().ok()?)));
                files.push(ArchiveFile {
                    asset_id: asset.id,
                    from: NativePath::from_path(&from),
                    to: to
                        .as_deref()
                        .map_or_else(|| destination.path.clone(), NativePath::from_path),
                    size_bytes: asset.fingerprint.size_bytes,
                });
                let (Some(to_path), Some(to)) = (to_path, to) else { continue };
                let refusal = if asset.location_id == destination_id {
                    Some((
                        ReasonCode::DestinationOccupied,
                        "it is already in the archive location".into(),
                    ))
                } else if asset.availability != Availability::Available {
                    Some((
                        ReasonCode::SourceUnavailable,
                        format!("{} is not online", from.display()),
                    ))
                } else if asset.fingerprint.content_sha256.is_none() {
                    Some((
                        ReasonCode::SourceDrift,
                        format!("{} has no recorded digest", from.display()),
                    ))
                } else if fs::symlink_metadata(&to).is_ok() || !claimed.insert(to.clone()) {
                    Some((ReasonCode::DestinationOccupied, format!("{} is taken", to.display())))
                } else {
                    None
                };
                if let Some((code, detail)) = refusal {
                    hold.get_or_insert_with(|| ItemReason::new(code, detail));
                    continue;
                }
                let reads: Vec<KeptViewLink> = links
                    .iter()
                    .filter(|record| record.link.asset_id == asset.id)
                    .filter_map(|record| {
                        absolute_link(record)
                            .map(|link| KeptViewLink { link, ..record.link.clone() })
                    })
                    .collect();
                listed_links.extend(reads.iter().cloned());
                session_drafts.push(ArchiveDraft {
                    session_id: *session,
                    asset: asset.clone(),
                    to_location_id: destination_id,
                    to_path: to_path.clone(),
                    links: reads,
                    draft: StorageItemDraft {
                        source: EntryEvidence {
                            path: NativePath::from_path(&from),
                            root: locations.get(&asset.location_id).map(|at| at.path.clone()),
                            kind: EntryKind::File,
                            fingerprint: ObservationFingerprint {
                                content_sha256: None,
                                ..asset.fingerprint.clone()
                            },
                            sha256: asset.fingerprint.content_sha256.clone(),
                        },
                        relied_on: Vec::new(),
                        destination: Some(TransferDestination {
                            root: destination.path.clone(),
                            relative: to_path,
                        }),
                    },
                });
            }
            if kept_by.is_empty()
                && hold.is_none()
                && !session_drafts.is_empty()
                && destination_refusal.is_none()
            {
                drafts.insert(*session, session_drafts);
            }
            offers.push(ArchiveSessionOffer { session_id: *session, files, kept_by, hold });
        }
        let selectable: BTreeSet<Uuid> = drafts.keys().copied().collect();
        let review_links: Vec<KeptViewLink> = listed_links
            .into_iter()
            .filter(|link| {
                assets.iter().any(|asset| {
                    asset.asset.id == link.asset_id && selectable.contains(&asset.session_id)
                })
            })
            .collect();
        let destination_check = ArchiveDestinationCheck {
            volume: destination.identity.volume.clone(),
            identity_matches: probe.identity_matches,
            free_bytes: probe.free_bytes,
            writability: probe.writability,
        };
        let digest = {
            let encoded =
                serde_json::to_vec(&(&offers, &review_links, destination_id, &destination_refusal))
                    .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
            hex::encode(Sha256::digest(encoded))
        };
        let empty_reason =
            drafts.is_empty().then(|| empty_reason(&offers, destination_refusal.is_some()));
        Ok(Plan {
            review: ArchiveReview {
                project_id: project,
                destination: destination_id,
                sessions: offers,
                links: review_links,
                destination_check,
                destination_refusal,
                digest,
                empty_reason,
            },
            drafts,
        })
    }

    /// The templated destination of an archived frame (STO-IMP-FR-07): its
    /// type's template folder, then its file name. `{target}` uses the
    /// session's confirmed Target; without one it falls back to `unclassified`
    /// as in import (D-W107, D-W129). Header OBJECT is only a label. `Err`
    /// names why the template can't lay it out.
    pub(crate) async fn archive_layout(
        &self,
        asset: &ArchiveAsset,
    ) -> Result<Result<(NativePath, Vec<NamingFallback>), String>, LibraryError> {
        let frame = &asset.asset;
        let Some(frame_type) = classify(&frame.effective, &frame.relative_path) else {
            return Ok(Err("the frame has no frame-type header to choose its template".into()));
        };
        let mut metadata = naming_metadata(&frame.effective, frame_type);
        metadata.target.clone_from(&asset.target);
        let resolution = match self.resolve_naming(frame_type, &metadata).await {
            Ok(resolution) => resolution,
            Err(
                LibraryError::InvalidInput(detail)
                | LibraryError::InvalidField { message: detail, .. },
            ) => return Ok(Err(detail)),
            Err(error) => return Err(error),
        };
        let source = frame.relative_path.relative_path()?;
        let name = source.file_name().ok_or_else(|| {
            LibraryError::InvalidInput(format!("{} names no file", source.display()))
        })?;
        let mut relative = PathBuf::new();
        for segment in resolution.relative_path.split('/').filter(|part| !part.is_empty()) {
            relative.push(segment);
        }
        relative.push(name);
        Ok(Ok((NativePath::from_path(&relative), resolution.fallbacks)))
    }

    /// Retry one archive file that settled blocked or with its source
    /// retained (STO-FR-08, D06): it resumes from the work its journal
    /// recorded, and no other file moves. A copy the journal verified
    /// resumes there, checked again with the destination root before its
    /// record, links and source move; an installed copy never verified is
    /// read again; with neither, the copy starts over. Every kept-View link
    /// of the file is checked first (STO-FR-07).
    ///
    /// # Errors
    /// `InvalidInput` while the archive runs, for a file
    /// `ArchiveRun::retryable` refuses, or while one of its kept-View links
    /// changed since it was recorded; `Conflict` when the file moved since the
    /// user saw it; journal and catalog failures.
    pub async fn retry_archive_move(
        &self,
        request: &ArchiveRetryRequest,
        trash: Arc<dyn OsTrash>,
        control: &dyn ArchiveControl,
    ) -> Result<ArchiveProgress, LibraryError> {
        let storage = request.storage_operation_id;
        let claim = Claim::take(storage)?;
        let catalog = self.catalog();
        let run = catalog.archive_run(storage).await?;
        let step = run.moves.iter().find(|step| step.seq == request.seq).ok_or_else(|| {
            LibraryError::NotFound(format!("archive file {} of {storage}", request.seq))
        })?;
        if step.item_revision != request.item_revision {
            return Err(LibraryError::Conflict {
                id: storage,
                current: step.item_revision,
                successors: Vec::new(),
            });
        }
        if !run.retryable(step.seq) {
            return Err(LibraryError::InvalidInput(format!(
                "archive file {} has no recorded work to retry",
                request.seq
            )));
        }
        let item = self.journal_item(storage, step.seq).await?;
        let locations: BTreeMap<Uuid, Location> = catalog
            .list_locations()
            .await?
            .into_iter()
            .map(|location| (location.id, location))
            .collect();
        let (Some(from), Some(to)) = (
            absolute(&locations, step.from_location_id, &step.from_path),
            absolute(&locations, step.to_location_id, &step.to_path),
        ) else {
            return Err(LibraryError::PersistenceFailure(format!(
                "archive move {} has no source or destination",
                step.seq
            )));
        };
        let records =
            catalog.kept_view_links(run.project_id, &BTreeSet::from([step.asset_id])).await?;
        let done = run.repointed_links.iter().map(key).collect();
        if let Err(reason) = links_hold(records, done, locations.clone(), from, to.clone()).await? {
            return Err(LibraryError::InvalidInput(format!(
                "archive file {} can't retry: {}",
                request.seq, reason.detail
            )));
        }
        let installed = match &item.written {
            Some(written) if !step.destination_verified => {
                let identity = written.identity.clone();
                blocking(move || Ok(transfer::holds(&to, &identity))).await?
            }
            _ => false,
        };
        let (resume, written) = if step.item_outcome == Some(ItemOutcome::Copied) {
            // A kept original's verified copy: only its record and references
            // are unfinished, and no source is ever retired.
            (ItemPhase::Settled, None)
        } else if step.destination_verified {
            (ItemPhase::DestinationVerified, item.written.as_ref())
        } else if installed {
            (ItemPhase::Installed, item.written.as_ref())
        } else {
            (ItemPhase::Pending, None)
        };
        catalog
            .reopen_archive_move(storage, step.seq, request.item_revision, resume, written)
            .await?;
        self.drive_archive(claim, storage, &trash, control, Some(step.seq)).await
    }

    /// Run or resume a journaled archive until every file has an outcome,
    /// then settle it and its Closing Project. Returns where it stands; a
    /// stop leaves it resumable.
    pub(super) async fn run_archive(
        &self,
        storage: Uuid,
        trash: &Arc<dyn OsTrash>,
        control: &dyn ArchiveControl,
    ) -> Result<ArchiveProgress, LibraryError> {
        let claim = Claim::take(storage)?;
        self.drive_archive(claim, storage, trash, control, None).await
    }

    /// Drive each file without an outcome, or only file `only` for a retry,
    /// then settle the archive once every file has one.
    async fn drive_archive(
        &self,
        _claim: Claim,
        storage: Uuid,
        trash: &Arc<dyn OsTrash>,
        control: &dyn ArchiveControl,
        only: Option<u32>,
    ) -> Result<ArchiveProgress, LibraryError> {
        let catalog = self.catalog();
        let locations: BTreeMap<Uuid, Location> = catalog
            .list_locations()
            .await?
            .into_iter()
            .map(|location| (location.id, location))
            .collect();
        let mut run = catalog.archive_run(storage).await?;
        for index in 0..run.moves.len() {
            if run.moves[index].outcome.is_some()
                || only.is_some_and(|seq| seq != run.moves[index].seq)
            {
                continue;
            }
            if control.interrupted() {
                return Ok(run.progress(&locations));
            }
            self.archive_one(&run, index, trash, control, &locations).await?;
            run = catalog.archive_run(storage).await?;
            let step = &run.moves[index];
            if step.outcome.is_none() {
                return Ok(run.progress(&locations));
            }
            // Its record moved and its original settled, retired to the OS
            // Trash or kept beside the copy: the source no longer records
            // the path at all, so new-capture discovery reads it again. Until
            // now the catalog reported the original held there.
            if step.repointed {
                self.recorded_paths_changed(step.from_location_id);
            }
        }
        if run.moves.iter().any(|step| step.outcome.is_none()) {
            return Ok(run.progress(&locations));
        }
        let operation = catalog.storage_operation(storage).await?;
        if operation.state != StorageOperationState::Settled {
            catalog.settle_storage_operation(storage).await?;
        }
        catalog.settle_archive(storage).await?;
        Ok(catalog.archive_run(storage).await?.progress(&locations))
    }

    /// Advance one file to its outcome, stopping at a durable step when
    /// `control` asks.
    // The file's durable steps in their journal order; each early return is a
    // recorded resume point. Each journal step and reference move follows a
    // check of the destination root (STO-FR-06/07).
    async fn archive_one(
        &self,
        run: &ArchiveRun,
        index: usize,
        trash: &Arc<dyn OsTrash>,
        control: &dyn ArchiveControl,
        locations: &BTreeMap<Uuid, Location>,
    ) -> Result<(), LibraryError> {
        let storage = run.storage_operation_id;
        let step = &run.moves[index];
        let destination = locations.get(&step.to_location_id).ok_or_else(|| {
            LibraryError::PersistenceFailure(format!(
                "archive move {} has no destination",
                step.seq
            ))
        })?;
        let item = loop {
            let item = self.journal_item(storage, step.seq).await?;
            if item.outcome.is_some()
                || matches!(item.phase, ItemPhase::DestinationVerified | ItemPhase::Retiring)
            {
                break item;
            }
            if control.interrupted() {
                return Ok(());
            }
            // Each journal step writes below the destination root.
            if let Err(reason) = destination_root(destination).await? {
                return self
                    .keep_source(storage, &item, ArchiveMoveOutcome::Blocked, (reason, Folder))
                    .await;
            }
            self.step_storage_operation(storage, Arc::clone(trash)).await?;
        };
        // An archive that keeps originals journals a Copy, which settles
        // Copied once the copy verifies: its references move after that.
        let copied = item.outcome == Some(ItemOutcome::Copied);
        if item.outcome.is_some() && !copied {
            return self.settle_move(storage, step.repointed, &item).await;
        }
        if (copied || item.phase == ItemPhase::DestinationVerified)
            && self.move_references(run, index, &item, control, locations).await?.is_break()
        {
            return Ok(());
        }
        let item = loop {
            let item = self.journal_item(storage, step.seq).await?;
            if item.outcome.is_some() {
                break item;
            }
            // Retiring settles the file archived on the copy at the root; a
            // retirement already requested is resumed whatever the root.
            if item.phase == ItemPhase::DestinationVerified {
                if let Err(reason) = destination_root(destination).await? {
                    return self
                        .keep_source(
                            storage,
                            &item,
                            ArchiveMoveOutcome::SourceRetained,
                            (reason, Folder),
                        )
                        .await;
                }
            }
            // Immediately before the source moves to the OS Trash, first or
            // resumed, every kept-View link must read the archive copy
            // (STO-FR-07); one that does not keeps the source.
            let records = self
                .catalog()
                .kept_view_links(run.project_id, &BTreeSet::from([step.asset_id]))
                .await?;
            let to = absolute(locations, step.to_location_id, &step.to_path).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!(
                    "archive move {} has no destination",
                    step.seq
                ))
            })?;
            let held = locations.clone();
            // Link evidence belongs to the attempt that produced the journal
            // outcome: this attempt starts without any, and its check records
            // the link it refuses before the journal settles the item, so a
            // restart between that write and the move's settlement still
            // finds it. An attempt that settles for another reason (Trash
            // unsupported, source missing, a copy check) leaves none.
            self.catalog().record_archive_link_check(storage, step.seq, None).await?;
            let (catalog, handle) = (self.catalog_shared(), tokio::runtime::Handle::current());
            let (operation, seq) = (storage, step.seq);
            let check: RetireCheck = Box::new(move || {
                let Err(refusal) = links_read_archive(&records, &held, &to) else {
                    return Ok(());
                };
                handle
                    .block_on(catalog.record_archive_link_check(
                        operation,
                        seq,
                        Some(&refusal.link),
                    ))
                    .map_err(|error| {
                        ItemReason::new(ReasonCode::Interrupted, format!("{error}"))
                    })?;
                Err(refusal.reason)
            });
            self.step_storage_item_checked(
                storage,
                item.seq,
                item.revision,
                Arc::clone(trash),
                check,
            )
            .await?;
        };
        self.settle_move(storage, true, &item).await
    }

    /// Move a verified file's catalog record, then each of its kept-View
    /// links, to the archive copy; `Break` once the file settled without
    /// retiring its original, or `control` asked to stop.
    async fn move_references(
        &self,
        run: &ArchiveRun,
        index: usize,
        item: &StorageItem,
        control: &dyn ArchiveControl,
        locations: &BTreeMap<Uuid, Location>,
    ) -> Result<ControlFlow<()>, LibraryError> {
        let catalog = self.catalog();
        let storage = run.storage_operation_id;
        let step = &run.moves[index];
        let missing = |what: &str| {
            LibraryError::PersistenceFailure(format!("archive move {} has no {what}", step.seq))
        };
        let destination =
            locations.get(&step.to_location_id).ok_or_else(|| missing("destination"))?;
        let to = absolute(locations, step.to_location_id, &step.to_path)
            .ok_or_else(|| missing("destination"))?;
        let from = absolute(locations, step.from_location_id, &step.from_path)
            .ok_or_else(|| missing("source"))?;
        let settled = |outcome, reason: ItemReason, refused| async move {
            self.keep_source(storage, item, outcome, (reason, refused))
                .await
                .map(|()| ControlFlow::Break(()))
        };
        // The record and every link move only to the registered root's copy
        // whose bytes were just read again. Refused before the record moved,
        // the source stays catalogued.
        let checked = match destination_root(destination).await? {
            Ok(()) => verified_copy(item, &to).await?.map_err(|reason| (reason, File)),
            Err(reason) => Err((reason, Folder)),
        };
        let fingerprint = match checked {
            Ok(fingerprint) => fingerprint,
            Err((reason, refused)) if step.repointed => {
                return settled(ArchiveMoveOutcome::SourceRetained, reason, refused).await;
            }
            Err((reason, refused)) => {
                return settled(ArchiveMoveOutcome::Blocked, reason, refused).await;
            }
        };
        if !step.repointed {
            match catalog.record_archive_repoint(storage, step.seq, &fingerprint).await {
                // The record now reads the copy's path: new-capture discovery
                // reads the destination again. The source is read again once
                // the original settled (`run_archive`).
                Ok(()) => self.recorded_paths_changed(step.to_location_id),
                Err(LibraryError::IdentityConflict(detail)) => {
                    let reason = ItemReason::new(
                        ReasonCode::DestinationOccupied,
                        format!(
                            "{detail}; the original stays and {} is left for review",
                            to.display()
                        ),
                    );
                    return settled(ArchiveMoveOutcome::Blocked, reason, File).await;
                }
                Err(error) => return Err(error),
            }
            if control.interrupted() {
                return Ok(ControlFlow::Break(()));
            }
        }
        let done: BTreeSet<EntryKey> = run.repointed_links.iter().map(key).collect();
        let records =
            catalog.kept_view_links(run.project_id, &BTreeSet::from([step.asset_id])).await?;
        for record in records.iter().filter(|record| !done.contains(&key(&record.link))) {
            // An Open of this Project holds the guard from its check through
            // its launch: a link is never swapped under a verified Open, and
            // an Open never checks a link that is half repointed.
            let _open = crate::handoff::view_swap_guard(record.link.project_id).await;
            let repointed = match destination_root(destination).await? {
                Ok(()) => self
                    .repoint(storage, record, locations, &from, &to)
                    .await?
                    .map_err(|reason| (reason, ViewLink)),
                Err(reason) => Err((reason, Folder)),
            };
            let identity = match repointed {
                Ok(identity) => identity,
                Err((reason, refused)) => {
                    return settled(ArchiveMoveOutcome::SourceRetained, reason, refused).await;
                }
            };
            let link = absolute_link(record).map_or_else(
                || record.link.clone(),
                |link| KeptViewLink { link, ..record.link.clone() },
            );
            catalog.record_kept_link_repoint(storage, step.seq, &link, &identity).await?;
        }
        // Every link of the file, those an earlier run repointed too, now
        // reads the copy with the identity its repoint recorded; one that
        // does not keeps the source (STO-FR-07).
        let records =
            catalog.kept_view_links(run.project_id, &BTreeSet::from([step.asset_id])).await?;
        let held = locations.clone();
        if let Err(refusal) = blocking(move || Ok(links_read_archive(&records, &held, &to))).await?
        {
            // The link refused names itself: progress and Activity point to it.
            return self
                .keep_source_with(
                    storage,
                    item,
                    ArchiveMoveOutcome::SourceRetained,
                    (refusal.reason, ViewLink),
                    Some(&refusal.link),
                )
                .await
                .map(|()| ControlFlow::Break(()));
        }
        if control.interrupted() {
            return Ok(ControlFlow::Break(()));
        }
        Ok(ControlFlow::Continue(()))
    }

    async fn journal_item(&self, storage: Uuid, seq: u32) -> Result<StorageItem, LibraryError> {
        self.catalog()
            .storage_operation(storage)
            .await?
            .items
            .into_iter()
            .find(|item| item.seq == seq)
            .ok_or_else(|| LibraryError::PersistenceFailure(format!("journal item {seq} is gone")))
    }

    /// Record a file's outcome from its settled journal item: once its
    /// record moved, a source the journal kept is retained beside the
    /// archive copy.
    async fn settle_move(
        &self,
        storage: Uuid,
        repointed: bool,
        item: &StorageItem,
    ) -> Result<(), LibraryError> {
        let journal = item.outcome.unwrap_or(ItemOutcome::Uncertain);
        let outcome = match (journal, repointed) {
            (ItemOutcome::Moved | ItemOutcome::Copied, true) => ArchiveMoveOutcome::Archived,
            (ItemOutcome::Uncertain, _) => ArchiveMoveOutcome::Uncertain,
            (_, true) => ArchiveMoveOutcome::SourceRetained,
            (_, false) => ArchiveMoveOutcome::Blocked,
        };
        let reason = item.reason.clone().or_else(|| {
            (outcome != ArchiveMoveOutcome::Archived).then(|| {
                ItemReason::new(
                    ReasonCode::Interrupted,
                    "the file settled without its record moving",
                )
            })
        });
        // A link the retirement check refused is recorded with the catalog
        // and settles the move as refused at it.
        let refused = (outcome != ArchiveMoveOutcome::Archived).then(|| journal_refusal(item));
        self.catalog()
            .settle_archive_move(storage, item.seq, outcome, reason.as_ref(), refused, None)
            .await
    }

    /// Settle a file without retiring its original: a verified copy stays
    /// beside the source it kept, an unverified one is blocked where the
    /// journal left it. A journal not yet started starts so its first file
    /// can settle. `refused` names what the reason is about.
    async fn keep_source(
        &self,
        storage: Uuid,
        item: &StorageItem,
        outcome: ArchiveMoveOutcome,
        refusal: (ItemReason, ArchiveRefused),
    ) -> Result<(), LibraryError> {
        self.keep_source_with(storage, item, outcome, refusal, None).await
    }

    /// [`Self::keep_source`], naming the kept-View `link` the file was
    /// refused at.
    async fn keep_source_with(
        &self,
        storage: Uuid,
        item: &StorageItem,
        outcome: ArchiveMoveOutcome,
        (reason, refused): (ItemReason, ArchiveRefused),
        link: Option<&KeptViewLink>,
    ) -> Result<(), LibraryError> {
        // A kept original's item already settled Copied; only the move settles.
        if item.phase == ItemPhase::Settled {
            return self
                .catalog()
                .settle_archive_move(storage, item.seq, outcome, Some(&reason), Some(refused), link)
                .await;
        }
        let kept = if item.phase == ItemPhase::DestinationVerified {
            ItemOutcome::SourceKept
        } else {
            ItemOutcome::Blocked
        };
        if item.phase == ItemPhase::Pending {
            self.catalog().start_storage_operation(storage).await?;
        }
        let change = ItemChange {
            phase: ItemPhase::Settled,
            outcome: Some(kept),
            reason: Some(reason.clone()),
            written: item.written.clone(),
        };
        // One transaction: a restart never reads the item settled without
        // the move's outcome and what refused it.
        self.catalog()
            .settle_archive_item(
                storage,
                item.seq,
                item.revision,
                &change,
                outcome,
                &reason,
                refused,
                link,
            )
            .await
    }

    /// Rebuild one kept-View link to read the archive copy.
    async fn repoint(
        &self,
        storage: Uuid,
        record: &KeptLinkRecord,
        locations: &BTreeMap<Uuid, Location>,
        from: &Path,
        to: &Path,
    ) -> Result<Result<FileIdentity, ItemReason>, LibraryError> {
        let Some(link) = absolute_link(record).and_then(|link| link.to_path_buf().ok()) else {
            return Ok(Err(no_folder(record)));
        };
        let (identity, reads) = match recorded_target(record, &link, locations, from) {
            Ok(recorded) => recorded,
            Err(reason) => return Ok(Err(reason)),
        };
        let staged = link.with_file_name(format!(".pv-repoint-{storage}-{}", record.link.seq));
        let to = to.to_path_buf();
        blocking(move || Ok(repoint_link(&link, &identity, &reads, &to, &staged))).await
    }
}

/// The repoint contract covers the current platform's swap. On Windows the
/// tests exercise `move_aside`; they skip only when Developer Mode is off.
#[cfg(test)]
mod tests;
