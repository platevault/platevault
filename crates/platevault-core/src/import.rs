// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import (spec 071 STO-IMP-FR-01..06/08; LIB-FR-16, LIB-AC-17 import side).
//!
//! A preview lists every FITS/XISF frame below a mounted source folder and
//! writes nothing. A file is offered only once its size and modification time
//! stayed unchanged across two checks at least the settle interval apart; it
//! is then reviewed through custody (no-follow fingerprint and SHA-256) and its
//! header classifies it by IMAGETYP. Lights route to a Captures location and
//! every calibration frame to a Calibration location, under the paths the
//! naming templates resolve; files keep their basenames. A file whose SHA-256
//! matches a frame imported from the saved source, a library frame, an earlier
//! file of the import or the bytes already at its destination is a skipped
//! duplicate; different bytes at the destination block the item.
//!
//! Starting approves exactly the Ready items of the shown revision. Execution
//! runs them through the custody journal: Copy is a verified transfer, Move
//! also re-verifies the source against its snapshot immediately before the OS
//! Trash takes it, and a source the OS Trash cannot keep stays where it is.
//! When the source or a destination goes away the import is Interrupted: a
//! folder at its path that is not the previewed source or the location's
//! registered folder (such as the mount point an unmounted share leaves)
//! counts as gone. Verified items keep their state, the rest stay pending, and
//! Retry resumes from the recorded journal, never from file names. Landed
//! copies are indexed by a scan of their destination folder; while one waits
//! for its offline destination the import stays Interrupted.
//!
//! Import review shows the sessions the lights form, split by framing, and
//! the user can merge or re-split them before the import starts.

mod answers;
pub use answers::{
    plan, target, AnswerState, AnswerStatus, Decision, Entry, SessionAnswer, Step, Write,
};
mod calibration;
mod decision;
pub mod devices;
mod review;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metadata_core::{FrameType, MetadataExtractor};
use metadata_fits::FitsExtractor;
use metadata_xisf::XisfExtractor;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::calibration::Rules;
use crate::custody::same_identity;
use crate::custody::trash::OsTrash;
use crate::grouping::{self, observing_night};
use crate::inventory;
use crate::library::{blocking, root_failure, InventoryProbe, Library};
use crate::naming::{names_no_folder, Rendered};
use crate::{
    Availability, CalibrationRules, Camera, CameraChoiceState, CaptureMetadata, CorrectionInput,
    DuplicateScanTrigger, EntryKind, EvidenceItem, ExpectedAsset, FieldPath, FileIdentity,
    FramingMargins, ImageTypeEvidence, ImportBlock, ImportCalibrationChoice,
    ImportCalibrationInput, ImportChoice, ImportDestination, ImportDraft, ImportDuplicate,
    ImportHashProgress, ImportItem, ImportItemPhase, ImportItemRecord, ImportKindState,
    ImportListEntry, ImportListState, ImportMode, ImportOperation, ImportRecord, ImportRepinOptIn,
    ImportRig, ImportSession, ImportSessionTarget, ImportSourceSpec, ImportState, ImportSummary,
    ImportTargetChoice, InputKind, IssueKind, ItemOutcome, ItemPhase, ItemReason, KeptCopy,
    LibraryError, Location, LocationLifecycle, LocationRole, NamingFrameType, NamingMetadata,
    NativePath, ObservationFingerprint, Provenance, ReasonCode, RigFilters, SavedSource,
    SavedSourceView, ScanOperation, ScanState, SettleObservation, SourceEpoch, SplitLimits,
    StorageItem, StorageItemDraft, StorageOperation, StorageOperationKind, StorageOperationState,
    StorageRef, TargetCandidate, TransferDestination, UnknownFilter, Writability,
    FRAMING_LABEL_FIELD,
};
use persistence_library::{Rejoin, SessionWrite};
use platevault_model::{
    camera_choice_state, camera_question, DecisionBinding, ImportDecisionKind, ImportRoot,
};

/// How far apart the two settle checks of a source file are, at least.
pub const DEFAULT_SETTLE_INTERVAL: Duration = Duration::from_secs(2);

/// Scans of one destination folder attempted while other scans keep the
/// location busy.
const SCAN_ATTEMPTS: usize = 8;

const HASH_BUFFER: usize = 1 << 20;

/// How a preview or recheck observes the source.
#[derive(Clone, Copy, Debug)]
pub struct ImportCheck {
    /// Minimum time between the consecutive checks a file must pass unchanged.
    pub settle_interval: Duration,
    /// Test seam: called with the source folder after the first observation
    /// of a file and before the settle wait, so a test can change the source
    /// at a fixed point instead of racing a writer thread against the wait.
    pub between_checks: Option<fn(&Path)>,
    /// Test seam: called with the source folder right after a file's hash is
    /// kept, so a test can drop the source at a fixed file of the pass.
    pub after_hash: Option<fn(&Path)>,
    /// Test seam: called with the source folder right before it is listed,
    /// so a test can drop the source between the look and the listing.
    pub before_listing: Option<fn(&Path)>,
    /// Test seam: reads a file's change time in place of the OS, so a test
    /// can stand for a volume that keeps none (`|_| None`).
    pub change_time: Option<fn(&Path) -> Option<i64>>,
    /// Test seam: called after a run's look found the source or a
    /// destination offline and before the run records it, so a test can
    /// bring the source back in between.
    pub after_offline: Option<fn(&Path)>,
    /// Test seam: called with the step's name after each durable step of a
    /// run, a pause or a recovery, so a test can stop the process there.
    pub after_step: Option<fn(&str)>,
    /// Test seam: called with the step's name before each durable write of
    /// a run, a pause or a recovery; `true` fails that write, as a write the
    /// catalog refuses would, with nothing written.
    pub fail_write: Option<fn(&str) -> bool>,
}

impl Default for ImportCheck {
    fn default() -> Self {
        Self {
            settle_interval: DEFAULT_SETTLE_INTERVAL,
            between_checks: None,
            after_hash: None,
            before_listing: None,
            change_time: None,
            after_offline: None,
            after_step: None,
            fail_write: None,
        }
    }
}

impl ImportCheck {
    fn stepped(&self, step: &str) {
        if let Some(hook) = self.after_step {
            hook(step);
        }
    }

    /// Before the write of `step`: a failure the seam injects.
    fn writing(&self, step: &str) -> Result<(), LibraryError> {
        match self.fail_write {
            Some(fail) if fail(step) => {
                Err(LibraryError::PersistenceFailure(format!("the {step} write failed")))
            }
            _ => Ok(()),
        }
    }

    /// The change time of the file at `path`, through the seam when set.
    fn change_time(&self, path: &Path) -> Option<i64> {
        self.change_time.map_or_else(|| change_time(path), |seam| seam(path))
    }
}

/// What one settle pass has hashed, for [`ImportHashProgress`] and the seam.
struct HashPass<'a> {
    root: &'a Path,
    import_id: Option<Uuid>,
    /// The source's availability epoch the pass reads under.
    epoch: u64,
    check: ImportCheck,
    hashed: u32,
    /// Files the pass may hash, fixed when it starts.
    total: u32,
    hashed_bytes: u64,
    total_bytes: u64,
    /// Per item seq, the digest and camera answer a file held for a read had:
    /// the answer stands when the read gives the same digest.
    returning: HashMap<u32, (Option<String>, Option<Uuid>)>,
    /// A file read failed since the source was last looked at.
    failed: bool,
}

/// What the first check of a pass found for one file.
enum FirstCheck {
    /// Kept on its evidence: nothing to hash.
    Skip,
    /// It could not be read: nothing to hash, and the source is looked at.
    Failed,
    /// Held still since an earlier observation: hash it now.
    Read,
    /// Observed now: hash it once a second check agrees.
    Settle,
}

/// Settle passes run again while the source's epoch moves under them; the
/// last one's digests stay tagged with the epoch they were read under.
const PASS_ATTEMPTS: usize = 4;

/// Imports a runner of this process is executing right now.
static RUNNING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

/// Exclusive claim on one import's execution; released on drop.
struct Runner(Uuid);

impl Runner {
    fn claim(id: Uuid) -> Result<Self, LibraryError> {
        let claimed = RUNNING.lock().unwrap_or_else(PoisonError::into_inner).insert(id);
        if !claimed {
            return Err(LibraryError::InvalidInput(format!("import {id} is already running")));
        }
        Ok(Self(id))
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        RUNNING.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
    }
}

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
    async fn checked_view(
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

    /// Start a previewed import: record Copy or Move and approve exactly the
    /// Ready items of `expected_revision`, each with its recorded identity and
    /// SHA-256. Nothing is written until [`Self::run_import`]. Each Ready
    /// item's digest must have been read under the source's availability
    /// epoch now, with the source there (STO-IMP-FR-06).
    ///
    /// # Errors
    /// `Conflict` when the preview changed since it was shown, a loss or
    /// return of its source was seen since a digest was read, or once
    /// started; `InvalidInput` when nothing is Ready.
    pub async fn start_import(
        &self,
        id: Uuid,
        expected_revision: u64,
        mode: ImportMode,
    ) -> Result<ImportOperation, LibraryError> {
        let mut shown = self.catalog().import_record(id).await?;
        if shown.revision != expected_revision || shown.state != ImportState::Previewed {
            return Err(LibraryError::Conflict {
                id,
                current: shown.revision,
                successors: Vec::new(),
            });
        }
        // Start takes the token of the revision the review showed as its only
        // description of the subjects: the margins it records (which
        // execution, Retry and every later view split with), the saved
        // Targets and cameras it checks the plan with. A token whose inputs
        // moved is a Conflict, never a Start.
        let token = self.token_or_conflict(&mut shown).await?;
        self.require_reviewed_plan(&shown, &token).await?;
        self.require_one_camera(&shown, &token.inputs().cameras).await?;
        // Start freezes the job in its own transaction: the margins, every
        // decision on the items (already recorded), and each library session
        // a repin reaches as the token showed it. Execution reads only these.
        let frozen = self.frozen_receivers(&shown, &token).await?;
        let epoch = self.source_epoch(&shown.source_path).await?;
        let record = self
            .catalog()
            .start_import(id, expected_revision, epoch.epoch, mode, token.margins(), &frozen)
            .await?;
        self.import_view(record).await
    }

    /// Refuse Start when the plan the review showed is not the plan Start
    /// would freeze: routed again now, with the Settings margins, saved
    /// Targets and rig versions of now, some light would split into another
    /// session than its answers were made for, file under another Target, or
    /// read another rig version, or some answer no longer binds to its
    /// session (a light replaced at its path, another member). The preview
    /// is saved as routed now, its unbound answers taken back, and Start
    /// answers `Conflict` with the new revision, so the review shows it
    /// before anything is applied.
    async fn require_reviewed_plan(
        &self,
        shown: &ImportRecord,
        token: &decision::Token,
    ) -> Result<(), LibraryError> {
        let mut items = shown.items.clone();
        let saved = &token.inputs().saved;
        self.replan_at(
            shown.source_id,
            shown.id,
            &shown.choices,
            &token.snapshot(),
            saved,
            &mut items,
        )
        .await?;
        // The plan inputs Start freezes: every decision each item holds with
        // its binding, the session each light is shown in, the Target it
        // files under and its rig version. Cameras keep their own check at
        // Start (`require_one_camera`, the catalog's Start).
        let planned = |record: &ImportItemRecord| {
            (
                decision::recorded(record),
                record.shown.clone(),
                record.item.target_id,
                record.item.rig.clone(),
                record.item.phase,
            )
        };
        let same = items.len() == shown.items.len()
            && items.iter().zip(&shown.items).all(|(now, then)| planned(now) == planned(then));
        if same {
            return Ok(());
        }
        let (revised, _) = self
            .catalog()
            .revise_import(
                shown.id,
                shown.revision,
                None,
                &shown.source_identity,
                &shown.choices,
                shown.split_override.as_ref(),
                &items,
            )
            .await?;
        Err(LibraryError::Conflict {
            id: shown.id,
            current: revised.revision,
            successors: Vec::new(),
        })
    }

    /// Refuse Start unless each calibration session the Ready darks and bias
    /// join names one camera (LIB-FR-26, LIB-AC-28): the camera each file of
    /// a capture key settles on (its answer, or the one camera of its model)
    /// and the camera that key's library session is linked to, by model or
    /// by confirmation, must agree. An import never changes a session's
    /// camera: a file of one matching camera is never asked, but it may not
    /// join a session linked to another. A file that still needs an answer
    /// is refused by the catalog's Start, in its own transaction, from the
    /// same [`camera_choice_state`].
    async fn require_one_camera(
        &self,
        record: &ImportRecord,
        cameras: &[Camera],
    ) -> Result<(), LibraryError> {
        let mut groups: BTreeMap<String, Vec<(&ImportItem, Uuid, bool)>> = BTreeMap::new();
        for record in &record.items {
            let item = &record.item;
            if item.phase != ImportItemPhase::Ready || item.excluded {
                continue;
            }
            let state = camera_choice_state(record, cameras);
            let Some(camera_id) = state.camera_id() else { continue };
            let answered = matches!(state, CameraChoiceState::Valid { .. });
            let Some(metadata) = &record.metadata else { continue };
            let key = grouping::capture_key(&recorded_metadata(item, metadata)).0;
            groups.entry(key).or_default().push((item, camera_id, answered));
        }
        let named = |item: &ImportItem| item.relative_path.display();
        let camera_name = |camera_id: &Uuid| {
            cameras.iter().find(|camera| camera.id == *camera_id).map_or_else(
                || "no camera".to_owned(),
                |camera| camera.alias.clone().unwrap_or_else(|| camera.model.clone()),
            )
        };
        let refuse = |message: String| LibraryError::InvalidField {
            field: FieldPath::new("cameraChoice"),
            message,
        };
        for (key, items) in groups {
            let existing = self.catalog().linked_cameras_of_key(&key).await?;
            let held: BTreeSet<Uuid> = existing.iter().flatten().copied().collect();
            let mut answers = held.clone();
            answers.extend(items.iter().map(|(_, camera_id, _)| *camera_id));
            if answers.len() > 1 {
                let files: Vec<String> = items
                    .iter()
                    .map(|(item, camera_id, _)| {
                        format!("{} ({})", named(item), camera_name(camera_id))
                    })
                    .collect();
                let library = if held.is_empty() {
                    String::new()
                } else {
                    let held: Vec<String> = held.iter().map(camera_name).collect();
                    format!("; the session they join is on {}", held.join(", "))
                };
                return Err(refuse(format!(
                    "frames of one calibration session were given different cameras: {}{library}",
                    files.join(", ")
                )));
            }
            // Only a user's answer needs the session linked first; a file of
            // one matching camera joins by model, as before.
            if existing.iter().any(Option::is_none)
                && items.iter().any(|(_, _, answered)| *answered)
            {
                let files: Vec<String> = items
                    .iter()
                    .filter(|(_, _, answered)| *answered)
                    .map(|(item, _, _)| named(item))
                    .collect();
                return Err(refuse(format!(
                    "{} join a library session with no confirmed camera; confirm its camera \
                     first",
                    files.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// Execute or resume a started import until every approved item has an
    /// outcome, or until its source or a destination goes offline (the import
    /// is then Interrupted and this is its Retry). Landed copies are indexed;
    /// while one waits for its offline destination the import stays
    /// Interrupted, so its Retry indexes it and records the type the user set.
    ///
    /// # Errors
    /// `InvalidInput` for a preview or while another call runs this import;
    /// journal, scan and catalog failures.
    pub async fn run_import(
        self: &Arc<Self>,
        id: Uuid,
        trash: Arc<dyn OsTrash>,
    ) -> Result<ImportOperation, LibraryError> {
        self.run_import_checked(id, trash, ImportCheck::default()).await
    }

    /// [`Self::run_import`] with the test seams of `check`.
    ///
    /// # Errors
    /// As [`Self::run_import`].
    pub async fn run_import_checked(
        self: &Arc<Self>,
        id: Uuid,
        trash: Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let _runner = Runner::claim(id)?;
        let record = self.catalog().import_record(id).await?;
        let mode = match (record.state, record.mode) {
            (ImportState::Previewed, _) => {
                return Err(LibraryError::InvalidInput(
                    "start the import before running it".into(),
                ));
            }
            (ImportState::Settled, _) => return self.import_view(record).await,
            (_, Some(mode)) => mode,
            (_, None) => {
                return Err(LibraryError::PersistenceFailure(format!(
                    "started import {id} records no mode"
                )));
            }
        };
        match self.drive_import(id, mode, &record, &trash, check).await {
            Ok(view) => {
                if view.state == ImportState::Settled {
                    self.after_release(id).await;
                    // Solving takes seconds per frame: the import has settled
                    // and returns now; the angles land as they are solved.
                    let library = Arc::clone(self);
                    tokio::spawn(async move { library.solve_after_import(id).await });
                }
                Ok(view)
            }
            Err(error) => {
                self.fail_import(id, &error).await;
                self.after_release(id).await;
                Err(error)
            }
        }
    }

    /// After an import settles and releases its library sessions: the
    /// system work the hold deferred on them (Target suggestions in each
    /// destination, calibration matching). Best effort, like after a scan.
    async fn after_release(&self, id: Uuid) {
        let Ok(record) = self.catalog().import_record(id).await else { return };
        if record.state != ImportState::Settled {
            return;
        }
        let locations: BTreeSet<Uuid> =
            record.items.iter().filter_map(|item| item.item.destination_location_id).collect();
        for location_id in locations {
            if let Err(error) = self.refresh_target_suggestions(location_id).await {
                tracing::warn!(%error, %location_id, "target suggestions not refreshed after import");
            }
        }
        self.match_calibration_after_commit().await;
    }

    /// Plate-solve the lights an import indexed that have no sky angle, when
    /// the automatic solver is on. Best effort: a frame that cannot be solved
    /// stays unknown.
    async fn solve_after_import(&self, id: Uuid) {
        let Some(solver) = self.plate_solver() else { return };
        // A setting that cannot be read is the default: on.
        if self.workflow_settings().await.is_ok_and(|record| !record.settings.plate_solve.auto) {
            return;
        }
        let Ok(record) = self.catalog().import_record(id).await else { return };
        let lights: BTreeSet<Uuid> = record
            .items
            .iter()
            .filter(|item| item.item.classification == Some(NamingFrameType::Light))
            .filter_map(|item| item.indexed_asset)
            .collect();
        if lights.is_empty() {
            return;
        }
        match self.plate_solve_frames(solver, &lights, None).await {
            Ok(report) => tracing::info!(
                solved = report.solved.len(),
                failed = report.failed.len(),
                "plate solve after import"
            ),
            Err(error) => tracing::warn!(%error, "plate solve after import stopped"),
        }
    }

    /// An error after Start never leaves the import Running: each approved
    /// item without an outcome ends with the typed reason `Interrupted`,
    /// Failed when nothing was queued for it, else Uncertain, and so does a
    /// transferred copy the error left unindexed: it keeps its destination
    /// and `landed`, the detail says what happened to its source, and the
    /// import then falls short instead of reading clean. The import settles.
    /// When the catalog cannot record that, the import is left Interrupted
    /// for a Retry, never settled clean; the error the run returns already
    /// says why.
    async fn fail_import(&self, id: Uuid, error: &LibraryError) {
        let why = format!("stopped on an error: {error}");
        let Ok(record) = self.catalog().import_record(id).await else {
            let _ = self.catalog().set_import_state(id, ImportState::Interrupted).await;
            return;
        };
        if record.state != ImportState::Running {
            return;
        }
        // An import holding a review answer a transient fault left unwritten
        // is never settled short: it waits for Retry as it is, so the answer
        // still applies (LIB-FR-24). A refused answer holds nothing.
        let outstanding = match self.import_answer_statuses(id).await {
            Ok(statuses) => statuses.iter().any(answers::AnswerStatus::outstanding),
            // Unreadable: a fault, so any answer standing on an item holds.
            Err(_) => record.items.iter().any(|item| {
                !item.item.calibration_choice.is_empty() || !item.item.repin_opt_ins.is_empty()
            }),
        };
        if outstanding {
            let _ = self.catalog().set_import_state(id, ImportState::Interrupted).await;
            return;
        }
        let _ = self.settle_unfinished(id, &record, &why).await;
    }

    /// Give up an interrupted import whose source or destination never
    /// returns: each approved item without an outcome ends `Interrupted` (as
    /// after an error), the import settles and its library sessions are
    /// released. It then reads as a failed or partial import, which Dismiss
    /// can clear. Retry stays the way to resume it; this is the way out.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `InvalidInput` unless the import is
    /// interrupted, or while another call runs it; `PersistenceFailure` when
    /// the catalog cannot record it (the import then stays interrupted).
    pub async fn import_abandon(&self, id: Uuid) -> Result<(), LibraryError> {
        let _runner = Runner::claim(id)?;
        let record = self.catalog().import_record(id).await?;
        if record.state != ImportState::Interrupted {
            return Err(LibraryError::InvalidInput(
                "only an interrupted import can be abandoned".into(),
            ));
        }
        self.settle_unfinished(id, &record, "was abandoned").await?;
        self.after_release(id).await;
        Ok(())
    }

    /// Record the typed reason `Interrupted` on every item without an outcome
    /// and settle the import. `why` completes "the import ...".
    async fn settle_unfinished(
        &self,
        id: Uuid,
        record: &ImportRecord,
        why: &str,
    ) -> Result<(), LibraryError> {
        let open: Vec<ImportItemRecord> = record
            .items
            .iter()
            .filter_map(|item| {
                let mut next = item.clone();
                let detail = match item.item.phase {
                    ImportItemPhase::Pending | ImportItemPhase::Landed => {
                        let queued =
                            item.storage.is_some() || item.item.phase == ImportItemPhase::Landed;
                        next.item.phase = if queued {
                            ImportItemPhase::Uncertain
                        } else {
                            ImportItemPhase::Failed
                        };
                        format!("the import {why}")
                    }
                    phase @ (ImportItemPhase::Copied
                    | ImportItemPhase::Moved
                    | ImportItemPhase::SourceKept)
                        if item.item.landed && !item.item.indexed =>
                    {
                        next.item.phase = ImportItemPhase::Uncertain;
                        format!(
                            "the copy landed ({phase:?}), but the import {why} before indexing it"
                        )
                    }
                    _ => return None,
                };
                next.item.reason = Some(ItemReason::new(ReasonCode::Interrupted, detail));
                Some(next)
            })
            .collect();
        if !open.is_empty() {
            if let Err(error) = self.catalog().record_import_progress(id, &open).await {
                let _ = self.catalog().set_import_state(id, ImportState::Interrupted).await;
                return Err(error);
            }
        }
        self.catalog().set_import_state(id, ImportState::Settled).await.map(|_| ())
    }

    async fn drive_import(
        self: &Arc<Self>,
        id: Uuid,
        mode: ImportMode,
        record: &ImportRecord,
        trash: &Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let roots = self.roots(record).await?;
        let sighting = roots.online(record).await?;
        if !sighting.online {
            self.sighted(&record.source_path, &sighting, check).await?;
            return self.interrupt(id, check).await;
        }
        if record.state == ImportState::Interrupted {
            self.catalog().set_import_state(id, ImportState::Running).await?;
        }
        loop {
            match self.advance_import(id, mode, &roots, trash, check).await? {
                Advance::Continue => {}
                Advance::Offline => return self.interrupt(id, check).await,
                Advance::Done => break,
            }
        }
        let state = if self.index_landed(id, &roots, check).await? {
            ImportState::Interrupted
        } else {
            ImportState::Settled
        };
        let record = self.catalog().set_import_state(id, state).await?;
        if state == ImportState::Settled {
            // LIB-AC-43: a completed Import is followed by a duplicate scan.
            let library = Arc::clone(self);
            tokio::spawn(
                async move { library.scan_duplicates(DuplicateScanTrigger::Import).await },
            );
        }
        self.import_view(record).await
    }

    /// One durable step: take the journal's progress into the items, then
    /// step the open storage operation, or queue the next one.
    async fn advance_import(
        &self,
        id: Uuid,
        mode: ImportMode,
        roots: &Roots,
        trash: &Arc<dyn OsTrash>,
        check: ImportCheck,
    ) -> Result<Advance, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let sighting = roots.online(&record).await?;
        let online = sighting.online;
        if !online {
            // Recorded before anything acts on it: the journal step below
            // can go on without stopping, and a later look may find the
            // source back (R19).
            check.writing("sighting")?;
            self.sighted(&record.source_path, &sighting, check).await?;
            check.stepped("sighting");
        }
        if let Some(storage_id) = record.items.iter().find_map(|item| item.storage) {
            let operation = self.catalog().storage_operation(storage_id.operation_id).await?;
            let changes = journal_changes(&record, &operation, online)?;
            if !changes.is_empty() {
                check.writing("journal")?;
                self.catalog().record_import_progress(id, &changes).await?;
                check.stepped("journal");
            }
            if operation.state == StorageOperationState::Settled {
                return Ok(Advance::Continue);
            }
            if !online {
                return Ok(Advance::Offline);
            }
            check.writing("storage")?;
            self.step_storage_operation(storage_id.operation_id, Arc::clone(trash)).await?;
            check.stepped("storage");
            return Ok(Advance::Continue);
        }
        let phase = |phase| move |item: &&ImportItemRecord| item.item.phase == phase;
        let transfers: Vec<&ImportItemRecord> =
            record.items.iter().filter(phase(ImportItemPhase::Pending)).collect();
        let retirements: Vec<&ImportItemRecord> =
            record.items.iter().filter(phase(ImportItemPhase::Landed)).collect();
        if transfers.is_empty() && retirements.is_empty() {
            return Ok(Advance::Done);
        }
        if !online {
            return Ok(Advance::Offline);
        }
        if transfers.is_empty() {
            self.queue_retirements(id, &retirements, roots).await?;
        } else {
            check.writing("cameras")?;
            let transfers = self.refuse_held_cameras(id, transfers).await?;
            check.stepped("cameras");
            if transfers.is_empty() {
                return Ok(Advance::Continue);
            }
            let kind = match mode {
                ImportMode::Copy => StorageOperationKind::Copy,
                ImportMode::Move => StorageOperationKind::Move,
            };
            let drafts = transfers
                .iter()
                .map(|item| transfer_draft(item, roots))
                .collect::<Result<Vec<_>, _>>()?;
            check.writing("queue")?;
            self.queue(id, kind, &transfers, &drafts).await?;
        }
        check.stepped("queue");
        Ok(Advance::Continue)
    }

    /// An import as Import shows it.
    ///
    /// # Errors
    /// `NotFound` for an unknown import.
    pub async fn import_operation(&self, id: Uuid) -> Result<ImportOperation, LibraryError> {
        // A preview is shown only from its token: the inputs read once and
        // checked against what its revision recorded. A read whose inputs
        // show other subjects records them as a new revision and reads
        // again, so the revision it returns names exactly what it shows.
        let mut current = 0;
        for _ in 0..4 {
            let mut record = self.catalog().import_record(id).await?;
            current = record.revision;
            if record.state != ImportState::Previewed {
                return self.import_view(record).await;
            }
            let inputs = self.preview_inputs(&record).await?;
            let token = match decision::Token::check(&record, inputs) {
                Ok(token) => token,
                Err(inputs) => match self.record_view(&mut record, inputs).await {
                    Ok(_) | Err(LibraryError::Conflict { .. }) => continue,
                    Err(error) => return Err(error),
                },
            };
            match self.preview_view(record, &token).await {
                Err(LibraryError::Conflict { .. }) => {}
                shown => return shown,
            }
        }
        // The inputs moved on every read: retryable.
        Err(LibraryError::Conflict { id, current, successors: Vec::new() })
    }

    /// The inputs a preview is read with, each read once: the Settings
    /// margins, the saved Targets, the cameras, and the library's receivers
    /// of its raw sets.
    async fn preview_inputs(
        &self,
        record: &ImportRecord,
    ) -> Result<decision::Inputs, LibraryError> {
        let defaults = self.framing_margins().await?;
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        let margins = import_margins(&defaults, record);
        let receiving = self.receiving_subjects(&record.items, &margins, &cameras, false).await?;
        Ok(decision::Inputs { defaults, generation, saved, cameras, receiving })
    }

    /// Save a preview as `inputs` show it: the new revision.
    async fn record_view(
        &self,
        record: &mut ImportRecord,
        inputs: decision::Inputs,
    ) -> Result<ImportRecord, LibraryError> {
        let margins = import_margins(&inputs.defaults, record);
        let snapshot = inputs.snapshot(&margins);
        self.replan_at(
            record.source_id,
            record.id,
            &record.choices,
            &snapshot,
            &inputs.saved,
            &mut record.items,
        )
        .await?;
        self.catalog()
            .revise_import(
                record.id,
                record.revision,
                None,
                &record.source_identity,
                &record.choices,
                record.split_override.as_ref(),
                &record.items,
            )
            .await
            .map(|(record, _)| record)
    }

    /// The token of `record`, or `Conflict` with the new revision when its
    /// inputs moved: the moved view is saved first, so the review reads it.
    async fn token_or_conflict(
        &self,
        record: &mut ImportRecord,
    ) -> Result<decision::Token, LibraryError> {
        let inputs = self.preview_inputs(record).await?;
        match decision::Token::check(record, inputs) {
            Ok(token) => Ok(token),
            Err(inputs) => {
                let revised = self.record_view(record, inputs).await?;
                Err(LibraryError::Conflict {
                    id: revised.id,
                    current: revised.revision,
                    successors: Vec::new(),
                })
            }
        }
    }

    /// The view of a preview just saved with `inputs`; read again when the
    /// receivers moved since.
    async fn saved_view(
        &self,
        record: ImportRecord,
        inputs: decision::Inputs,
    ) -> Result<ImportOperation, LibraryError> {
        let id = record.id;
        let mut inputs = inputs;
        let margins = import_margins(&inputs.defaults, &record);
        inputs.receiving =
            self.receiving_subjects(&record.items, &margins, &inputs.cameras, false).await?;
        if let Ok(token) = decision::Token::check(&record, inputs) {
            if let Ok(view) = self.preview_view(record, &token).await {
                return Ok(view);
            }
        }
        Box::pin(self.import_operation(id)).await
    }

    /// Every started import in `states`, most recently updated first, from
    /// its durable operation and item status (Home Pending ingestions,
    /// PRJ-FR-17 section 1). A preview is never listed, nor an import whose
    /// issue the user dismissed: a failed or partial one through
    /// [`Self::import_dismiss`], an interrupted one on its issue row until
    /// Retry (D-W158). See [`ImportListState`] for how a settled import reads.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn import_list(
        &self,
        states: &[ImportListState],
    ) -> Result<Vec<ImportListEntry>, LibraryError> {
        let wanted = |state| states.contains(&state);
        let mut recorded = Vec::new();
        if wanted(ImportListState::Running) {
            recorded.push(ImportState::Running);
        }
        if wanted(ImportListState::Interrupted) {
            recorded.push(ImportState::Interrupted);
        }
        let settled_clean = wanted(ImportListState::Settled);
        if settled_clean || wanted(ImportListState::Failed) || wanted(ImportListState::Partial) {
            recorded.push(ImportState::Settled);
        }
        let records = self.catalog().import_records(&recorded, !settled_clean).await?;
        Ok(records
            .into_iter()
            .filter_map(|record| {
                let items: Vec<ImportItem> =
                    record.items.into_iter().map(|item| item.item).collect();
                let summary = summarize(&items);
                let state = list_state(record.state, &summary)?;
                wanted(state).then_some(ImportListEntry {
                    id: record.id,
                    source_path: record.source_path,
                    state,
                    summary,
                    updated_at: record.updated_at,
                })
            })
            .collect())
    }

    /// Dismiss a settled import that failed or only partly completed: Home's
    /// Pending ingestions stops listing it (owner's answer, 2026-11-02). Its
    /// failed-work issue is recorded dismissed (D-W158); a settled import
    /// never changes again, so it stays dismissed. Dismissing it again keeps
    /// the first record. Nothing else changes; its own page still shows it.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `InvalidInput` for a preview, a
    /// running or interrupted import (which Retry resumes) and one that
    /// settled cleanly; `PersistenceFailure` when the catalog cannot be read
    /// or written.
    pub async fn import_dismiss(&self, id: Uuid) -> Result<(), LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let items: Vec<ImportItem> = record.items.into_iter().map(|item| item.item).collect();
        let refused = match list_state(record.state, &summarize(&items)) {
            Some(ImportListState::Failed | ImportListState::Partial) => None,
            None => Some("a preview has not run"),
            Some(ImportListState::Running) => Some("a running import can't be dismissed"),
            Some(ImportListState::Interrupted) => {
                Some("an interrupted import waits for Retry or Abandon and can't be dismissed")
            }
            Some(ImportListState::Settled) => {
                Some("a cleanly settled import has nothing to dismiss")
            }
        };
        if let Some(refused) = refused {
            return Err(LibraryError::InvalidInput(refused.into()));
        }
        // `IssueKind::of_import(Settled)`, the issue the import list filters on.
        let issue = crate::issues::on_operation(IssueKind::WorkFailed, id, None);
        self.catalog().dismiss_issue(&issue.fingerprint).await
    }

    /// Look at the folder at import source `path` and record it
    /// (STO-IMP-FR-06): the epoch moves when it is gone, back, or another
    /// folder since the last look.
    ///
    /// A look and its record are two steps, and the folder can change
    /// between them (another writer holds the catalog, say). So the folder is
    /// looked at again once the record is in, and recorded again until a
    /// look after the record agrees with it: the epoch returned was current
    /// at a look taken after it was written. A folder that changes under
    /// every attempt is recorded gone.
    async fn source_epoch(&self, path: &NativePath) -> Result<SourceEpoch, LibraryError> {
        Ok(self.observe(path).await?.0)
    }

    /// [`Self::source_epoch`] with the look it confirmed, so an answer shown
    /// to the user comes from the same observation as the epoch that admits
    /// the evidence beside it.
    async fn observe(&self, path: &NativePath) -> Result<(SourceEpoch, Look), LibraryError> {
        let mut seen = look(path).await?;
        for _ in 0..PASS_ATTEMPTS {
            let epoch = self.catalog().observe_import_source(path, seen.seen.as_ref()).await?;
            let again = look(path).await?;
            if same_folder(seen.seen.as_ref(), again.seen.as_ref()) {
                return Ok((epoch, again));
            }
            seen = again;
        }
        let gone = Look { availability: Availability::Offline, seen: None };
        Ok((self.catalog().observe_import_source(path, None).await?, gone))
    }

    /// Record the loss `result` reports before the caller hears of it
    /// (STO-IMP-FR-06): a call that answers `SourceUnavailable` has seen the
    /// source gone, so every digest read through it before then stops
    /// standing, whatever the next look finds. Any other failure may be the
    /// source going away under a read (a folder below the root, a file):
    /// the source is looked at then, and a loss found is recorded.
    async fn recording_loss<T>(
        &self,
        path: &NativePath,
        result: Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        if let Err(error) = &result {
            if reports_loss(error) {
                self.catalog().observe_import_source(path, None).await?;
            } else {
                self.source_epoch(path).await?;
            }
        }
        result
    }

    /// Settle passes over the source, from availability epoch `start`, until
    /// one ends in the epoch it started in or with the source gone
    /// (STO-IMP-FR-06). A pass the epoch moved under while the source stayed
    /// or came back is read again: its digests were read under an epoch that
    /// is no longer current. Returns the items and the epoch the last pass
    /// ended in, which the write compares and sets.
    async fn settled_pass(
        &self,
        path: &NativePath,
        root: &Path,
        import_id: Option<Uuid>,
        mut start: SourceEpoch,
        mut items: Vec<ImportItemRecord>,
        check: ImportCheck,
    ) -> Result<(Vec<ImportItemRecord>, SourceEpoch), LibraryError> {
        let mut passes = 0;
        loop {
            items = self.settle_source(path, root, import_id, start.epoch, items, check).await?;
            passes += 1;
            let end = self.source_epoch(path).await?;
            if end == start || !end.available || passes == PASS_ATTEMPTS {
                return Ok((items, end));
            }
            start = end;
        }
    }

    async fn preview_record(
        &self,
        id: Uuid,
        expected_revision: u64,
    ) -> Result<ImportRecord, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        if record.revision != expected_revision {
            return Err(LibraryError::Conflict {
                id,
                current: record.revision,
                successors: Vec::new(),
            });
        }
        if record.state != ImportState::Previewed {
            // A started job is frozen: every edit of it is a Conflict.
            return Err(LibraryError::Conflict {
                id,
                current: record.revision,
                successors: Vec::new(),
            });
        }
        Ok(record)
    }

    /// Apply `change` to a preview as the token of `expected_revision`
    /// shows it, then route it again with the margins after it. The change
    /// sees the preview only through that token: the inputs are read once
    /// and checked against what the revision showed, and nothing it is
    /// given names a subject read since. The change is refused with
    /// `Conflict`, recording nothing, when some item's subject is no longer
    /// the one `expected_revision` showed (the Settings margins, the saved
    /// Targets, the cameras, the receivers, a rig version): the preview is
    /// saved as it is now instead, so the review reads the new revision.
    /// Each decision the change answers binds to its subject as the change
    /// leaves it.
    async fn revise_preview(
        &self,
        id: Uuid,
        expected_revision: u64,
        change: impl FnOnce(&mut ImportRecord, &decision::Token) -> Result<(), LibraryError>,
    ) -> Result<ImportOperation, LibraryError> {
        let (record, _, inputs) = self.revise_record(id, expected_revision, change).await?;
        self.saved_view(record, inputs).await
    }

    /// [`Self::revise_preview`] without the view: the record as committed, the
    /// preview's raw before-image and the inputs the review read.
    async fn revise_record(
        &self,
        id: Uuid,
        expected_revision: u64,
        change: impl FnOnce(&mut ImportRecord, &decision::Token) -> Result<(), LibraryError>,
    ) -> Result<(ImportRecord, persistence_library::ImportBefore, decision::Inputs), LibraryError>
    {
        let mut record = self.preview_record(id, expected_revision).await?;
        let token = self.token_or_conflict(&mut record).await?;
        // Every decision held binds before the change, so the change's
        // answers are the only unbound ones it binds.
        decision::take_back(&mut record.items, &token.snapshot());
        change(&mut record, &token)?;
        let mut inputs = token.into_inputs();
        let margins = import_margins(&inputs.defaults, &record);
        inputs.receiving =
            self.receiving_subjects(&record.items, &margins, &inputs.cameras, false).await?;
        let snapshot = inputs.snapshot(&margins);
        decision::bind_answered(&mut record.items, &snapshot);
        self.replan_at(
            record.source_id,
            id,
            &record.choices,
            &snapshot,
            &inputs.saved,
            &mut record.items,
        )
        .await?;
        let (record, before) = self
            .catalog()
            .revise_import(
                id,
                expected_revision,
                None,
                &record.source_identity,
                &record.choices,
                record.split_override.as_ref(),
                &record.items,
            )
            .await?;
        Ok((record, before, inputs))
    }

    /// Route `items` again with the saved Targets and cameras of now, and
    /// take back every decision that no longer binds to its subject.
    async fn replan(
        &self,
        source_id: Option<Uuid>,
        operation_id: Uuid,
        choices: &[ImportChoice],
        margins: &FramingMargins,
        items: &mut [ImportItemRecord],
    ) -> Result<(), LibraryError> {
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        // `replan_at` reads the receivers itself, for the items as it routes them.
        let snapshot = decision::Snapshot {
            margins,
            generation: Some(generation),
            cameras: &cameras,
            started: false,
            receiving: &HashMap::new(),
        };
        self.replan_at(source_id, operation_id, choices, &snapshot, &saved, items).await
    }

    /// Route `items` with one snapshot of the inputs and take back every
    /// decision that no longer binds: once before routing, so a Target
    /// choice made for another session files nothing, and once after, when
    /// routing read another rig version; a decision taken back then routes
    /// again. Each light records the session this revision shows it in.
    async fn replan_at(
        &self,
        source_id: Option<Uuid>,
        operation_id: Uuid,
        choices: &[ImportChoice],
        snapshot: &decision::Snapshot<'_>,
        saved: &[TargetCandidate],
        items: &mut [ImportItemRecord],
    ) -> Result<(), LibraryError> {
        let margins = snapshot.margins;
        let targets = (snapshot.generation.unwrap_or_default(), saved);
        // The library's receivers of the import's raw sets, read for the
        // items as they stand at each step.
        let (cameras, started) = (snapshot.cameras, snapshot.started);
        let receiving = self.receiving_subjects(items, margins, cameras, started).await?;
        decision::take_back(items, &decision::Snapshot { receiving: &receiving, ..*snapshot });
        self.route(source_id, operation_id, choices, margins, targets, items).await?;
        let receiving = self.receiving_subjects(items, margins, cameras, started).await?;
        if decision::take_back(items, &decision::Snapshot { receiving: &receiving, ..*snapshot }) {
            self.route(source_id, operation_id, choices, margins, targets, items).await?;
        }
        let receiving = self.receiving_subjects(items, margins, cameras, started).await?;
        decision::mark_shown(items, &decision::Snapshot { receiving: &receiving, ..*snapshot });
        Ok(())
    }

    /// The margins an import's lights split with: the ones Start recorded,
    /// else the Settings default with the import's own centre and rotation
    /// limits, if it has them (CF2, LIB-FR-24).
    async fn import_margins(&self, record: &ImportRecord) -> Result<FramingMargins, LibraryError> {
        if let Some(started) = record.started_margins {
            return Ok(started);
        }
        Ok(import_margins(&self.framing_margins().await?, record))
    }

    // ── Session Targets (D-W129, J31 S3) ─────────────────────────────────────

    /// A saved Target, else one of the bundled index.
    fn known_target(&self, saved: &[TargetCandidate], id: Uuid) -> Option<TargetCandidate> {
        saved.iter().find(|candidate| candidate.id == id).cloned().or_else(|| self.seed_target(id))
    }

    /// The Targets the frames' pointing alone matches, by the library's
    /// target matching (inside every frame's field), nearest the mean field
    /// centre first. OBJECT is left out, so it never prefills a Target.
    fn pointing_matches(
        &self,
        frames: &[CaptureMetadata],
        saved: &[TargetCandidate],
    ) -> Vec<TargetCandidate> {
        let pointing: Vec<CaptureMetadata> =
            frames.iter().map(|frame| CaptureMetadata { object: None, ..frame.clone() }).collect();
        let mut matched: Vec<(f64, TargetCandidate)> = self
            .target_index()
            .candidates_for_frames(&pointing, saved)
            .into_iter()
            .filter_map(|assessment| {
                let centre = assessment.evidence.iter().find_map(|evidence| match evidence {
                    EvidenceItem::Coordinates { ra_deg, dec_deg, qualified: true } => {
                        Some((*ra_deg, *dec_deg))
                    }
                    _ => None,
                })?;
                let separation =
                    crate::targets::separation_from_deg(&assessment.candidate, centre.0, centre.1)
                        .unwrap_or(f64::INFINITY);
                Some((separation, assessment.candidate))
            })
            .collect();
        matched.sort_by(|left, right| left.0.total_cmp(&right.0));
        matched.into_iter().map(|(_, candidate)| candidate).collect()
    }

    /// Each formed session's Target and recommendation. The Target is the
    /// user's choice, else the one Target its pointing matches, else
    /// Unclassified. When its pointing matches several, Unclassified stays
    /// preselected and the nearest is recommended (owner, 2026-10-20);
    /// nothing files under a recommendation until the user chooses it. Once
    /// `started`, a session shows the Target routing filed it under at Start,
    /// whatever Targets were saved since; only its name is read live.
    /// `targets` are the saved Targets with their generation. Each with
    /// whether the user's choice decides it.
    fn session_targets(
        &self,
        formed: &[review::Formed],
        started: bool,
        (generation, saved): (u64, &[TargetCandidate]),
    ) -> Vec<(Option<TargetCandidate>, Option<TargetCandidate>, bool)> {
        formed
            .iter()
            .map(|formed| {
                if started {
                    let filed = formed.filed.and_then(|id| self.known_target(saved, id));
                    return (filed, None, formed.choice.is_some());
                }
                let mut matches = self.pointing_matches(&formed.frames, saved);
                let (prefill, recommended) = if matches.len() > 1 {
                    (None, Some(matches.swap_remove(0)))
                } else {
                    (matches.pop(), None)
                };
                let choice = formed.choice_at(generation);
                let target = match choice {
                    Some(ImportTargetChoice::Unclassified) => None,
                    Some(ImportTargetChoice::Target { target_id }) => {
                        self.known_target(saved, target_id)
                    }
                    None => prefill,
                };
                (target, recommended, choice.is_some())
            })
            .collect()
    }

    /// The formed sessions as import review shows them, each with its Target,
    /// any recommendation and its calibration, and each incoming raw set's
    /// receivers. Once `started`, calibration reads the cameras Start
    /// recorded, as the run does.
    async fn reviewed_sessions(
        &self,
        items: &[ImportItemRecord],
        view: &ViewInputs<'_>,
        started: bool,
    ) -> Result<(Vec<ImportSession>, calibration::Shown), LibraryError> {
        let formed = review::sessions(items, view.margins, review::imported_light);
        let mut shown =
            self.import_calibration(items, &formed, view.margins, view.cameras, started).await?;
        let mut sessions = self.targeted(formed, started, view.targets);
        for (session, calibration) in
            sessions.iter_mut().zip(std::mem::take(&mut shown.calibration))
        {
            session.calibration = calibration;
        }
        Ok((sessions, shown))
    }

    /// The formed sessions as import review shows them, each with its Target
    /// and any recommendation, from the saved Targets `targets` at their
    /// generation.
    fn targeted(
        &self,
        formed: Vec<review::Formed>,
        started: bool,
        targets: (u64, &[TargetCandidate]),
    ) -> Vec<ImportSession> {
        let targets = self.session_targets(&formed, started, targets);
        let shown = |candidate: TargetCandidate| ImportSessionTarget {
            id: candidate.id,
            designation: candidate.designation,
            common_name: candidate.common_name,
        };
        formed
            .into_iter()
            .zip(targets)
            .map(|(formed, (target, recommended, chosen))| ImportSession {
                target: target.map(shown),
                recommended: recommended.map(shown),
                target_chosen: chosen,
                ..formed.session
            })
            .collect()
    }

    // ── Settle checks ────────────────────────────────────────────────────────

    /// List the source and run the settle checks: every file not proven
    /// unchanged by its recorded evidence is observed twice at least
    /// `settle_interval` apart, and reviewed only when both observations agree.
    /// The pass counts the files it may hash before it hashes any, and
    /// tags each digest it reads with availability epoch `epoch`; a file
    /// whose evidence was read under another epoch is read again unless its
    /// stats and its change time are as read (STO-IMP-FR-06, plan task 5).
    ///
    /// A file read that fails may be the source going away: the source at
    /// `path` is looked at then and there, so a loss it finds is recorded and
    /// the pass ends in another epoch than it started in.
    async fn settle_source(
        &self,
        path: &NativePath,
        root: &Path,
        import_id: Option<Uuid>,
        epoch: u64,
        mut items: Vec<ImportItemRecord>,
        check: ImportCheck,
    ) -> Result<Vec<ImportItemRecord>, LibraryError> {
        let listing = root.to_path_buf();
        if let Some(hook) = check.before_listing {
            hook(root);
        }
        let listed = blocking(move || list_frames(&listing)).await?;
        let present: HashSet<NativePath> = listed
            .iter()
            .map(|(relative, _)| NativePath::from_path(&root.join(relative)))
            .collect();
        add_listed(&mut items, root, &listed, None)?;
        let started = Instant::now();
        let mut returning = HashMap::new();
        let (mut read, mut second) = (Vec::new(), Vec::new());
        for (index, record) in items.iter_mut().enumerate() {
            // A file added from another folder is not in this listing; its
            // own probe finds it missing.
            let elsewhere =
                record.item.source_path.to_path_buf().is_ok_and(|path| !path.starts_with(root));
            if !elsewhere && !present.contains(&record.item.source_path) {
                forget_evidence(record);
                record.item.block = Some(ImportBlock::SourceMissing);
                continue;
            }
            match first_check(record, &check, epoch, &mut returning).await? {
                FirstCheck::Skip => {}
                FirstCheck::Failed => {
                    self.source_epoch(path).await?;
                }
                FirstCheck::Read => read.push(index),
                FirstCheck::Settle => second.push(index),
            }
        }
        let total_bytes =
            read.iter().chain(&second).map(|&index| items[index].item.size_bytes).sum();
        let mut pass = HashPass {
            root,
            import_id,
            epoch,
            check,
            hashed: 0,
            total: u32::try_from(read.len() + second.len()).unwrap_or(u32::MAX),
            hashed_bytes: 0,
            total_bytes,
            returning,
            failed: false,
        };
        for index in read {
            self.capture(&mut items[index], &mut pass).await?;
            self.look_after_failure(path, &mut pass).await?;
        }
        if !second.is_empty() {
            if let Some(hook) = check.between_checks {
                hook(root);
            }
            tokio::time::sleep(check.settle_interval.saturating_sub(started.elapsed())).await;
        }
        for index in second {
            self.second_check(&mut items[index], &mut pass).await?;
            self.look_after_failure(path, &mut pass).await?;
        }
        Ok(items)
    }

    /// Look at the source after a failed file read of `pass`
    /// (STO-IMP-FR-06): a loss found is recorded now, not at the pass's end.
    async fn look_after_failure(
        &self,
        path: &NativePath,
        pass: &mut HashPass<'_>,
    ) -> Result<(), LibraryError> {
        if std::mem::take(&mut pass.failed) {
            self.source_epoch(path).await?;
        }
        Ok(())
    }

    async fn second_check(
        &self,
        record: &mut ImportItemRecord,
        pass: &mut HashPass<'_>,
    ) -> Result<(), LibraryError> {
        let Some((observed, _)) = probe(record, &pass.check).await? else {
            pass.failed = true;
            return Ok(());
        };
        let held = record
            .observation
            .as_ref()
            .is_some_and(|previous| same_observation(&previous.fingerprint, &observed));
        if held {
            self.capture(record, pass).await
        } else {
            record.observation =
                Some(SettleObservation { fingerprint: observed, checked_at_ms: now_ms() });
            Ok(())
        }
    }

    /// Review a settled file (fingerprint and SHA-256 through custody) and
    /// read its header; any change while it was read leaves it settling.
    async fn capture(
        &self,
        record: &mut ImportItemRecord,
        pass: &mut HashPass<'_>,
    ) -> Result<(), LibraryError> {
        let stamped = record.item.source_path.to_path_buf()?;
        let check = pass.check;
        let before = blocking(move || Ok(check.change_time(&stamped))).await?;
        let evidence = match self.review_storage_entry(record.item.source_path.clone()).await {
            Ok(evidence) => evidence,
            Err(error) => {
                intake_failure(record, &error);
                pass.failed = true;
                return Ok(());
            }
        };
        if evidence.kind != EntryKind::File {
            record.item.block =
                Some(ImportBlock::Unreadable { detail: "not a regular file".into() });
            return Ok(());
        }
        let settled = record
            .observation
            .as_ref()
            .is_some_and(|previous| same_observation(&previous.fingerprint, &evidence.fingerprint));
        if !settled {
            record.observation = Some(SettleObservation {
                fingerprint: evidence.fingerprint,
                checked_at_ms: now_ms(),
            });
            return Ok(());
        }
        let path = record.item.source_path.to_path_buf()?;
        let header = blocking(move || {
            let header = read_header(&path);
            let after = inventory::probe_fingerprint(&path);
            Ok((header, after, check.change_time(&path)))
        })
        .await?;
        let (header, after, changed) = header;
        match after {
            // A write while it was read moves the change time even when it
            // keeps the size and mtime: the file settles again (R16).
            Ok(after) if same_observation(&after, &evidence.fingerprint) && changed == before => {}
            Ok(after) => {
                record.observation =
                    Some(SettleObservation { fingerprint: after, checked_at_ms: now_ms() });
                return Ok(());
            }
            Err(error) => {
                intake_failure(record, &error);
                pass.failed = true;
                return Ok(());
            }
        }
        let metadata = match header {
            Ok(metadata) => metadata,
            Err(detail) => {
                record.item.block = Some(ImportBlock::Unreadable { detail });
                return Ok(());
            }
        };
        record.item.size_bytes = evidence.fingerprint.size_bytes;
        record.item.sha256.clone_from(&evidence.sha256);
        record.item.image_type.clone_from(&metadata.image_type);
        record.item.classification = classify(&metadata, &record.item.relative_path);
        record.item.block = None;
        record.evidence = Some(evidence);
        record.metadata = Some(metadata);
        record.read_epoch = Some(pass.epoch);
        record.change_ns = record
            .evidence
            .as_ref()
            .and_then(|evidence| kept_change_time(&evidence.fingerprint, before));
        if let Some((digest, camera)) = pass.returning.remove(&record.item.seq) {
            if digest == record.item.sha256 {
                record.item.camera_choice = camera;
            }
        }
        pass.hashed += 1;
        pass.hashed_bytes += record.item.size_bytes;
        let _ = self.import_hashing.send(ImportHashProgress {
            import_id: pass.import_id,
            path: record.item.source_path.clone(),
            hashed: pass.hashed,
            total: pass.total,
            hashed_bytes: pass.hashed_bytes,
            total_bytes: pass.total_bytes,
        });
        if let Some(hook) = pass.check.after_hash {
            hook(pass.root);
        }
        Ok(())
    }

    // ── Routing ──────────────────────────────────────────────────────────────

    /// Route every preview item from its recorded evidence: holds, duplicates,
    /// destination location and templated path, collisions, and the light's
    /// confirmed rig with any unknown FILTER value. A light's `{target}` is
    /// its session's Target, its sessions split within `margins`; never
    /// OBJECT (D-W129).
    async fn route(
        &self,
        source_id: Option<Uuid>,
        operation_id: Uuid,
        choices: &[ImportChoice],
        margins: &FramingMargins,
        targets: (u64, &[TargetCandidate]),
        items: &mut [ImportItemRecord],
    ) -> Result<(), LibraryError> {
        let locations = self.active_locations().await?;
        let mut context = RouteContext {
            writable: destination_writability(&locations).await?,
            locations,
            imported: match source_id {
                Some(source) => self.catalog().imported_from_source(source, operation_id).await?,
                None => HashMap::new(),
            },
            choices,
            first_copy: HashMap::new(),
            claimed: HashMap::new(),
            rigs: HashMap::new(),
            versions: HashMap::new(),
            cameras: self.catalog().cameras().await?,
        };
        let mut placing = Vec::new();
        for (index, record) in items.iter_mut().enumerate() {
            if let Some(frame_type) = self.route_item(record, &mut context).await? {
                placing.push((index, frame_type));
            }
        }
        let to_place: HashSet<u32> =
            placing.iter().map(|&(index, _)| items[index].item.seq).collect();
        let formed = review::sessions(items, margins, |record| to_place.contains(&record.item.seq));
        let targets = self.session_targets(&formed, false, targets);
        let mut target_of: HashMap<u32, &TargetCandidate> = HashMap::new();
        for (formed, (target, _recommended, _chosen)) in formed.iter().zip(&targets) {
            if let Some(target) = target {
                target_of.extend(formed.session.items.iter().map(|seq| (*seq, target)));
            }
        }
        for (index, frame_type) in placing {
            let record = &mut items[index];
            let target = target_of.get(&record.item.seq).copied();
            record.item.target_id = target.map(|target| target.id);
            let target = target.map(|target| target.designation.as_str());
            match self.place(record, frame_type, target, &mut context).await? {
                Some(hold) => hold.apply(&mut record.item),
                None => record.item.phase = ImportItemPhase::Ready,
            }
        }
        Ok(())
    }

    /// Hold the item, or return the frame type it is placed as.
    async fn route_item(
        &self,
        record: &mut ImportItemRecord,
        context: &mut RouteContext<'_>,
    ) -> Result<Option<NamingFrameType>, LibraryError> {
        clear_route(&mut record.item);
        record.item.phase = if record.item.excluded && decision::left_out(record) {
            ImportItemPhase::Excluded
        } else if record.item.excluded {
            // Left out, and changed since: held until answered for the file
            // as it is now, never imported unasked.
            record.item.block = Some(ImportBlock::ChangedSinceLeftOut);
            ImportItemPhase::Blocked
        } else if record.item.block.is_some() {
            ImportItemPhase::Blocked
        } else {
            ImportItemPhase::Settling
        };
        if record.item.phase != ImportItemPhase::Settling {
            return Ok(None);
        }
        let (Some(evidence), Some(metadata)) = (&record.evidence, &record.metadata) else {
            return Ok(None);
        };
        let Some(sha256) = evidence.sha256.as_deref() else { return Ok(None) };
        if let Some(hold) = self.existing_copy(&record.item, sha256, metadata, context).await? {
            hold.apply(&mut record.item);
            return Ok(None);
        }
        let Some(frame_type) = record.item.frame_type() else {
            record.item.phase = ImportItemPhase::Unclassified;
            return Ok(None);
        };
        if frame_type == NamingFrameType::Light {
            let (mut rig, unknown) = self.light_rig(metadata, &mut context.rigs).await?;
            if let Some(rig) = &mut rig {
                let versions = match context.versions.entry(rig.equipment_id) {
                    std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(self.catalog().rig_versions(rig.equipment_id).await?)
                    }
                };
                rig.version_id =
                    platevault_model::RigVersion::for_night(versions, observing_night(metadata))
                        .map(|version| version.id);
            }
            record.item.rig = rig;
            record.item.unknown_filter = unknown;
        }
        record.item.camera = camera_question(record, &context.cameras, false);
        Ok(Some(frame_type))
    }

    /// A copy of these bytes the library or this import already has: a frame
    /// imported from the saved source, a library frame, or an earlier file.
    async fn existing_copy(
        &self,
        item: &ImportItem,
        sha256: &str,
        metadata: &CaptureMetadata,
        context: &mut RouteContext<'_>,
    ) -> Result<Option<Hold>, LibraryError> {
        if let Some(operation_id) = context.imported.get(sha256) {
            return Ok(Some(Hold::Duplicate(ImportDuplicate::SameSource {
                operation_id: *operation_id,
            })));
        }
        match self.indexed_copy(sha256, item.size_bytes, metadata).await? {
            IndexedCopy::Found(asset_id) => {
                return Ok(Some(Hold::Duplicate(ImportDuplicate::IndexedFrame { asset_id })));
            }
            IndexedCopy::Unproven(asset_id, detail) => {
                return Ok(Some(Hold::Block(ImportBlock::DuplicateUnproven { asset_id, detail })));
            }
            IndexedCopy::None => {}
        }
        if let Some((seq, source_path)) = context.first_copy.get(sha256) {
            let duplicate =
                ImportDuplicate::SameImport { seq: *seq, source_path: source_path.clone() };
            return Ok(Some(Hold::Duplicate(duplicate)));
        }
        context.first_copy.insert(sha256.to_owned(), (item.seq, item.source_path.clone()));
        Ok(None)
    }

    /// Route a typed item to its role's location and templated path, held
    /// when the location is missing, unchosen or unwritable, the template
    /// refuses it, or its destination is taken. `{target}` is `target`, the
    /// light's session's Target; OBJECT never fills it (D-W129).
    async fn place(
        &self,
        record: &mut ImportItemRecord,
        frame_type: NamingFrameType,
        target: Option<&str>,
        context: &mut RouteContext<'_>,
    ) -> Result<Option<Hold>, LibraryError> {
        let (Some(evidence), Some(metadata)) = (&record.evidence, &record.metadata) else {
            return Err(missing_evidence(&record.item));
        };
        let size_bytes = evidence.fingerprint.size_bytes;
        let sha256 = evidence.sha256.clone().ok_or_else(|| missing_evidence(&record.item))?;
        let mut naming = naming_metadata(metadata, frame_type);
        naming.target = target.map(str::to_owned);
        let item = &mut record.item;
        let role = role_of(frame_type);
        item.role = Some(role);
        let location = match chosen_location(&context.locations, context.choices, role) {
            Ok(location) => location.clone(),
            Err(block) => return Ok(Some(Hold::Block(block))),
        };
        item.destination_location_id = Some(location.id);
        if let Some(Writability::NotWritable { detail }) = context.writable.get(&location.id) {
            let detail = detail.clone();
            let block = ImportBlock::DestinationUnwritable { location_id: location.id, detail };
            return Ok(Some(Hold::Block(block)));
        }
        let resolution = match self.destination_naming(frame_type, &naming).await {
            Ok(Rendered::Named(resolution)) => resolution,
            // Held, keeping the left-out token names on the row (FR-07).
            Ok(Rendered::Empty { omitted }) => {
                let detail = names_no_folder(frame_type, &omitted);
                item.omitted = omitted;
                return Ok(Some(Hold::Block(ImportBlock::Naming { detail })));
            }
            Err(
                LibraryError::InvalidInput(detail)
                | LibraryError::InvalidField { message: detail, .. },
            ) => {
                return Ok(Some(Hold::Block(ImportBlock::Naming { detail })));
            }
            Err(error) => return Err(error),
        };
        let source = item.source_path.to_path_buf()?;
        let name = source.file_name().ok_or_else(|| {
            LibraryError::InvalidInput(format!("{} names no file", source.display()))
        })?;
        let mut relative = PathBuf::new();
        for segment in resolution.relative_path.split('/').filter(|part| !part.is_empty()) {
            relative.push(segment);
        }
        relative.push(name);
        item.destination_path = Some(NativePath::from_path(&relative));
        item.fallbacks = resolution.fallbacks;
        item.omitted = resolution.omitted;
        let destination = location.path.to_path_buf()?.join(&relative);
        if let Some(seq) = context.claimed.get(&destination) {
            return Ok(Some(Hold::Block(ImportBlock::CollidesWithItem { seq: *seq })));
        }
        let (probe_path, digest) = (destination.clone(), sha256);
        let path = NativePath::from_path(&destination);
        match blocking(move || Ok(occupant(&probe_path, size_bytes, &digest))).await? {
            Occupant::Vacant => {
                context.claimed.insert(destination, item.seq);
                Ok(None)
            }
            Occupant::Same => Ok(Some(Hold::Duplicate(ImportDuplicate::AtDestination { path }))),
            Occupant::Different => Ok(Some(Hold::Block(ImportBlock::Collision { path }))),
        }
    }

    /// Whether a library frame holds these bytes. A recorded digest decides;
    /// an unhashed frame of the same size and DATE-OBS is hashed (and its
    /// digest bound) to prove it either way.
    async fn indexed_copy(
        &self,
        sha256: &str,
        size_bytes: u64,
        metadata: &CaptureMetadata,
    ) -> Result<IndexedCopy, LibraryError> {
        let candidates = self
            .catalog()
            .content_candidates(sha256, size_bytes, metadata.date_obs.as_deref())
            .await?;
        let mut unproven = None;
        for (asset_id, digest) in candidates {
            match digest {
                Some(digest) if digest == sha256 => return Ok(IndexedCopy::Found(asset_id)),
                Some(_) => {}
                None => {
                    match self.catalog().verify_digest(asset_id, InventoryProbe::default()).await {
                        Ok(evidence) if evidence.sha256 == sha256 => {
                            return Ok(IndexedCopy::Found(asset_id));
                        }
                        Ok(_) => {}
                        Err(error) => {
                            unproven = unproven.or_else(|| Some((asset_id, error.to_string())));
                        }
                    }
                }
            }
        }
        Ok(unproven.map_or(IndexedCopy::None, |(asset_id, detail)| {
            IndexedCopy::Unproven(asset_id, detail)
        }))
    }

    /// The light's confirmed rig, when its camera and telescope name exactly
    /// one, and its FILTER value when no filter on that rig matches it.
    async fn light_rig(
        &self,
        metadata: &CaptureMetadata,
        rigs: &mut HashMap<(String, Option<String>), Option<(ImportRig, RigFilters)>>,
    ) -> Result<(Option<ImportRig>, Option<UnknownFilter>), LibraryError> {
        let Some(camera) = trimmed(metadata.camera.as_deref()) else { return Ok((None, None)) };
        let key = (camera, trimmed(metadata.telescope.as_deref()));
        if !rigs.contains_key(&key) {
            let confirmed = self.catalog().confirmed_rigs_for(&key.0, key.1.as_deref()).await?;
            let rig = match confirmed.as_slice() {
                [(equipment_id, name)] => {
                    let filters = self.catalog().rig_filters(*equipment_id).await?;
                    Some((
                        ImportRig {
                            equipment_id: *equipment_id,
                            name: name.clone(),
                            version_id: None,
                        },
                        filters,
                    ))
                }
                _ => None,
            };
            rigs.insert(key.clone(), rig);
        }
        let Some((rig, filters)) = rigs.get(&key).cloned().flatten() else {
            return Ok((None, None));
        };
        let unknown = trimmed(metadata.filter.as_deref())
            .filter(|value| !filters.filters.iter().any(|filter| filter.matches(value)))
            .map(|value| UnknownFilter {
                equipment_id: rig.equipment_id,
                rig_name: rig.name.clone(),
                value,
            });
        Ok((Some(rig), unknown))
    }

    async fn active_locations(&self) -> Result<Vec<Location>, LibraryError> {
        let mut locations = self.catalog().list_locations().await?;
        locations.retain(|location| {
            location.lifecycle == LocationLifecycle::Active
                && location.role != LocationRole::Results
        });
        Ok(locations)
    }

    // ── Execution ────────────────────────────────────────────────────────────

    async fn roots(&self, record: &ImportRecord) -> Result<Roots, LibraryError> {
        let mut destinations = HashMap::new();
        for item in &record.items {
            if let Some(location_id) = item.item.destination_location_id {
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    destinations.entry(location_id)
                {
                    entry.insert(self.catalog().location(location_id).await?);
                }
            }
        }
        Ok(Roots {
            source: record.source_path.to_path_buf()?,
            source_identity: record.source_identity.clone(),
            destinations,
        })
    }

    /// Record the source look of a run's `sighting` that found it offline,
    /// before the run acts on it (STO-IMP-FR-06, R19): that look, not a later
    /// one, so a source that is back by then still leaves its loss for every
    /// preview. A sighting stopped by a destination alone records the source
    /// as it saw it there, which keeps its epoch.
    async fn sighted(
        &self,
        path: &NativePath,
        sighting: &Sighting,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        if let Some(hook) = check.after_offline {
            hook(&path.to_path_buf()?);
        }
        if let Some(look) = &sighting.source {
            self.catalog().observe_import_source(path, look.seen.as_ref()).await?;
        }
        Ok(())
    }

    async fn interrupt(
        self: &Arc<Self>,
        id: Uuid,
        check: ImportCheck,
    ) -> Result<ImportOperation, LibraryError> {
        let record = self.pause(id, check).await?;
        self.import_view(record).await
    }

    /// Stop a started import so it waits for Retry: index what landed and
    /// apply its stored review answers, then read Interrupted. The one
    /// transition both a run that stops and the recovery of a run an earlier
    /// process left take. It advances only from what is recorded and never
    /// rewrites a user's decision, so running it again, after a stop at any
    /// of its steps, reaches the same state.
    async fn pause(
        self: &Arc<Self>,
        id: Uuid,
        check: ImportCheck,
    ) -> Result<ImportRecord, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let roots = self.roots(&record).await?;
        self.index_landed(id, &roots, check).await?;
        check.writing("interrupted")?;
        let record = self.catalog().set_import_state(id, ImportState::Interrupted).await?;
        check.stepped("interrupted");
        Ok(record)
    }

    /// Recover every import an earlier process left Running: its run stopped
    /// with the process, at any step. What its source did after the last
    /// record is unknown, so the source is recorded as seen gone and every
    /// digest read through it stops standing (STO-IMP-FR-06); then it is
    /// paused as a run that stops is, and reads Interrupted with Retry.
    /// An import a run of this process holds is left alone.
    ///
    /// shortcut: one process owns a catalog; a second process opening it
    /// while the first runs an import would pause that import too.
    pub(crate) async fn recover_imports(self: &Arc<Self>, check: ImportCheck) {
        // Opening the catalog already turned each Running import Interrupted
        // (#2404) and named them; a recovery an earlier open left unfinished
        // reads Interrupted too, so every Interrupted import is paused again
        // (pause is idempotent).
        // shortcut: a stop between the catalog's open and the source record
        // below leaves that source unmarked; record the look in the catalog's
        // open if that window matters.
        let crashed = self.catalog().take_recovered_imports();
        let Ok(records) = self
            .catalog()
            .import_records(&[ImportState::Running, ImportState::Interrupted], false)
            .await
        else {
            return;
        };
        for record in records {
            let Ok(_runner) = Runner::claim(record.id) else { continue };
            if crashed.contains(&record.id) || record.state == ImportState::Running {
                if check.writing("uncertain source").is_err() {
                    continue;
                }
                if self.catalog().observe_import_source(&record.source_path, None).await.is_err() {
                    continue;
                }
                check.stepped("uncertain source");
            }
            let _ = self.pause(record.id, check).await;
        }
        // Answers other imports left deferred or due settle now too.
        self.settle_answers(None, check).await;
    }

    async fn queue(
        &self,
        id: Uuid,
        kind: StorageOperationKind,
        items: &[&ImportItemRecord],
        drafts: &[StorageItemDraft],
    ) -> Result<(), LibraryError> {
        let operation = self.catalog().record_storage_operation(kind, drafts).await?;
        let attached = items
            .iter()
            .zip(&operation.items)
            .map(|(record, storage)| ImportItemRecord {
                storage: Some(StorageRef { operation_id: operation.id, seq: storage.seq }),
                ..(*record).clone()
            })
            .collect::<Vec<_>>();
        self.catalog().record_import_progress(id, &attached).await?;
        Ok(())
    }

    /// Move items whose destination verified but whose source could not yet
    /// go to the OS Trash: each source relies on its verified copy, which is
    /// re-verified (D19) together with the source before the move.
    async fn queue_retirements(
        &self,
        id: Uuid,
        items: &[&ImportItemRecord],
        roots: &Roots,
    ) -> Result<(), LibraryError> {
        let mut queued = Vec::new();
        let mut drafts = Vec::new();
        let mut kept = Vec::new();
        for record in items {
            let destination = roots.destination_of(&record.item)?;
            let probe_path = destination.clone();
            let observed =
                blocking(move || Ok(inventory::probe_fingerprint(&probe_path).ok())).await?;
            let copy = match (observed, &record.written, &record.item.sha256) {
                (Some(fingerprint), Some(written), Some(sha256))
                    if same_identity(&fingerprint.identity, written) =>
                {
                    KeptCopy {
                        path: NativePath::from_path(&destination),
                        root: None,
                        fingerprint,
                        sha256: sha256.clone(),
                    }
                }
                _ => {
                    let mut next = (*record).clone();
                    next.item.phase = ImportItemPhase::SourceKept;
                    next.item.reason = Some(ItemReason::new(
                        ReasonCode::KeptCopyUnproven,
                        format!(
                            "{} no longer holds the verified copy; the source stays in place",
                            destination.display()
                        ),
                    ));
                    kept.push(next);
                    continue;
                }
            };
            let source = record.evidence.clone().ok_or_else(|| missing_evidence(&record.item))?;
            drafts.push(StorageItemDraft { source, relied_on: vec![copy], destination: None });
            queued.push(*record);
        }
        if !kept.is_empty() {
            self.catalog().record_import_progress(id, &kept).await?;
        }
        if !drafts.is_empty() {
            self.queue(id, StorageOperationKind::Trash, &queued, &drafts).await?;
        }
        Ok(())
    }

    /// Index every landed, unindexed copy: one scan per destination folder,
    /// then each copy counts as indexed once the catalog holds a frame at its
    /// path with the identity the transfer wrote. What the user set in review
    /// is recorded on the frames. Returns whether a landed copy still waits
    /// for its offline destination; only a scan of that destination can index
    /// it and record what the user set (STO-IMP-FR-08).
    // shortcut: sequential steps over one landed import; split when another step joins.
    #[allow(clippy::cognitive_complexity)]
    async fn index_landed(
        self: &Arc<Self>,
        id: Uuid,
        roots: &Roots,
        check: ImportCheck,
    ) -> Result<bool, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let landed: Vec<&ImportItemRecord> =
            record.items.iter().filter(|item| item.item.landed && !item.item.indexed).collect();
        let mut scopes: Vec<(Uuid, PathBuf)> = Vec::new();
        for record in &landed {
            let (Some(location_id), Some(path)) =
                (record.item.destination_location_id, &record.item.destination_path)
            else {
                continue;
            };
            let folder = path.relative_path()?.parent().map(Path::to_path_buf).unwrap_or_default();
            if !scopes.contains(&(location_id, folder.clone())) {
                scopes.push((location_id, folder));
            }
        }
        // The import's lights are indexed within its own split limits, which
        // the sessions they form record; a light within a standing session's
        // own limits of its anchor rejoins it (CF2, D-W107, owner 2026-10-20).
        let margins = self.import_margins(&record).await?;
        let mut offline = HashSet::new();
        for (location_id, folder) in scopes {
            if roots.destination_online(location_id).await? {
                self.scan_scope(location_id, &folder, margins).await?;
            } else {
                offline.insert(location_id);
            }
        }
        let mut waiting = false;
        let mut indexed = Vec::new();
        let mut decisions = Vec::new();
        let mut skipped = Vec::new();
        for record in landed {
            let (Some(location_id), Some(path), Some(written)) = (
                record.item.destination_location_id,
                &record.item.destination_path,
                &record.written,
            ) else {
                continue;
            };
            if offline.contains(&location_id) {
                waiting = true;
                continue;
            }
            let found = self.catalog().live_asset_at(location_id, path).await?;
            let Some((asset_id, _)) =
                found.filter(|(_, identity)| same_identity(identity, written))
            else {
                skipped.push(destination_changed(record, path));
                continue;
            };
            if !self.holds_approved_bytes(asset_id, record).await {
                skipped.push(destination_changed(record, path));
                continue;
            }
            decisions.push(ReviewDecision {
                asset_id,
                frame_type: recorded_type(&record.item),
                framing_label: record.item.framing_label.clone(),
            });
            let mut next = record.clone();
            next.item.indexed = true;
            next.indexed_asset = Some(asset_id);
            indexed.push(next);
        }
        check.writing("decisions")?;
        self.record_decisions(id, &decisions, &margins).await?;
        check.stepped("decisions");
        check.writing("indexed")?;
        self.record_indexed(id, &indexed, skipped, &decisions).await?;
        check.stepped("indexed");
        // The review's frame types regroup the frames: match the sessions
        // that regroup made, as this import's worker (it holds them). Import
        // never waits on it.
        if let Err(error) = self
            .catalog()
            .match_pending_calibration_as(Some(id), &Rules, InventoryProbe::default())
            .await
        {
            tracing::warn!(%error, "calibration matching failed; the sessions stay pending");
        }
        check.stepped("matching");
        // Then every Target filing of an indexed item not yet settled, from
        // this pass or one a crash or an interruption cut short.
        self.apply_pending(id, &offline).await?;
        // Then what the user answered in review, each answer as derive reads
        // it from the answers and the catalog now (LIB-FR-24). Calibration
        // and repin answers are applied only here, through the frozen-session
        // write guard; an answer still outstanding keeps the import from
        // settling.
        let outstanding = self.settle_answers(Some(id), check).await;
        Ok(waiting || outstanding)
    }

    /// Apply each indexed item's decisions not yet settled (`decided`), and
    /// record them settled: applied, or in `unapplied`. An item whose review
    /// session still waits on a light is left to the pass that indexes it.
    async fn apply_pending(&self, id: Uuid, offline: &HashSet<Uuid>) -> Result<(), LibraryError> {
        let record = self.catalog().import_record(id).await?;
        // An Accept of the import's own raw set waits while a frame of it
        // still waits for its destination: Retry applies it once indexed.
        let deferred = accepts_waiting(&record.items, offline);
        let pending: Vec<(&ImportItemRecord, Uuid)> = record
            .items
            .iter()
            .filter(|item| !item.decided && !deferred.contains(&item.item.seq))
            .filter_map(|item| item.indexed_asset.map(|asset| (item, asset)))
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        // Each indexed light's session as the review showed it: the assets of
        // every light it was shown with (its `shown` binding). A decision
        // reaches only a library session holding exactly these, once all of
        // them are indexed.
        let members = reviewed_members(&record.items, offline);
        let seqs: HashSet<u32> = pending.iter().map(|(item, _)| item.item.seq).collect();
        let mut filed: HashMap<Uuid, BTreeMap<u32, Uuid>> = HashMap::new();
        for (item, asset) in &pending {
            if let Some(target_id) = item.item.target_id {
                filed.entry(target_id).or_default().insert(item.item.seq, *asset);
            }
        }
        let mut unapplied = self.file_under_targets(id, &filed, &members.complete).await?;
        unapplied.extend(members.never.into_iter().filter(|(seq, _)| seqs.contains(seq)));
        // Calibration answers and repins are not applied here: `answers.rs`
        // owns them (`settle_answers`), through the same frozen-session guard.
        let decided: HashSet<u32> = pending
            .iter()
            .filter(|(_, asset)| !members.waiting.contains(asset))
            .map(|(item, _)| item.item.seq)
            .collect();
        self.record_outcome(id, &decided, unapplied).await
    }

    /// Record the items `decided` settled, with each decision execution left
    /// untouched because its library session was not the one the review
    /// showed.
    async fn record_outcome(
        &self,
        id: Uuid,
        decided: &HashSet<u32>,
        unapplied: Vec<(u32, ImportDecisionKind)>,
    ) -> Result<(), LibraryError> {
        if decided.is_empty() && unapplied.is_empty() {
            return Ok(());
        }
        let record = self.catalog().import_record(id).await?;
        let mut changed = Vec::new();
        for mut item in record.items {
            let kinds: Vec<&ImportDecisionKind> = unapplied
                .iter()
                .filter(|(seq, _)| *seq == item.item.seq)
                .map(|(_, kind)| kind)
                .collect();
            let settles = decided.contains(&item.item.seq) && !item.decided;
            if kinds.is_empty() && !settles {
                continue;
            }
            for kind in kinds {
                if !item.unapplied.contains(kind) {
                    item.unapplied.push(kind.clone());
                }
            }
            item.decided |= settles;
            changed.push(item);
        }
        self.catalog().record_import_progress(id, &changed).await?;
        Ok(())
    }

    /// Whether the frame indexing found holds the bytes review approved,
    /// hashed now and bound to its observation: the item's camera answer
    /// binds to that digest, so a copy rewritten before indexing is not the
    /// item's frame. An item with no approved digest has nothing to compare.
    async fn holds_approved_bytes(&self, asset_id: Uuid, record: &ImportItemRecord) -> bool {
        let Some(approved) = record.item.sha256.as_deref() else { return true };
        // An import landing at the frame is an observation that its bytes may
        // have changed: the verification below binds them again (PIX-FR-01).
        if self.catalog().invalidate_content(asset_id).await.is_err() {
            return false;
        }
        let digest = self.catalog().verify_digest(asset_id, InventoryProbe::default()).await;
        matches!(&digest, Ok(evidence) if evidence.sha256 == approved)
    }

    /// Confirm each Target on the library session its imported lights form:
    /// the Target their review session showed, by the user's choice or its
    /// pointing (D-W129, J31 S6/S7). A bundled Target is saved first.
    ///
    /// Only a session holding exactly the lights the review showed together
    /// takes it ([`SessionWrite::Frozen`]): a session another frame joined
    /// since (a standing session they rejoined, a light indexed after Start)
    /// is left as it is, and the Target is returned as not applied.
    async fn file_under_targets(
        &self,
        op: Uuid,
        filed: &HashMap<Uuid, BTreeMap<u32, Uuid>>,
        reviewed: &HashMap<Uuid, BTreeSet<Uuid>>,
    ) -> Result<Vec<(u32, ImportDecisionKind)>, LibraryError> {
        let mut unapplied = Vec::new();
        let mut saved = None;
        for (target_id, lights) in filed {
            // The lights under this Target, per session the review showed.
            let mut by_session: Vec<(&BTreeSet<Uuid>, Vec<u32>)> = Vec::new();
            for (seq, asset_id) in lights {
                let Some(members) = reviewed.get(asset_id) else { continue };
                match by_session.iter_mut().find(|(known, _)| *known == members) {
                    Some((_, seqs)) => seqs.push(*seq),
                    None => by_session.push((members, vec![*seq])),
                }
            }
            for (members, seqs) in by_session {
                let outcome = self.file_session(op, *target_id, members, &mut saved).await;
                match outcome {
                    Ok(()) => {}
                    Err(LibraryError::Conflict { .. }) => unapplied
                        .extend(seqs.into_iter().map(|seq| (seq, ImportDecisionKind::Target))),
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(unapplied)
    }

    /// Confirm `target_id` on the one session holding exactly `members`.
    async fn file_session(
        &self,
        op: Uuid,
        target_id: Uuid,
        members: &BTreeSet<Uuid>,
        saved: &mut Option<Arc<Vec<TargetCandidate>>>,
    ) -> Result<(), LibraryError> {
        let held = self.catalog().sessions_holding(members).await?;
        let [session] = held.as_slice() else {
            return Err(LibraryError::Conflict {
                id: target_id,
                current: 0,
                successors: Vec::new(),
            });
        };
        if saved.is_none() {
            *saved = Some(self.saved_targets().await?);
        }
        let Some(target) =
            self.known_target(saved.as_deref().map_or(&[], |s| s.as_slice()), target_id)
        else {
            return Ok(());
        };
        if matches!(target.provenance, Provenance::Seed { .. }) {
            self.catalog().record_seed_target(&target).await?;
        }
        self.catalog()
            .associate_target_as(
                SessionWrite::Frozen { op, members, rejoin: Rejoin::Exact },
                std::slice::from_ref(session),
                target.id,
            )
            .await?;
        Ok(())
    }

    /// Record the indexed and the skipped landed items, then fail an indexed
    /// frame whose raw set reads another camera ([`Self::check_cameras`]).
    /// A raw set's camera is derived from the indexed items, so it is read
    /// once they are recorded.
    async fn record_indexed(
        &self,
        id: Uuid,
        indexed: &[ImportItemRecord],
        skipped: Vec<ImportItemRecord>,
        decisions: &[ReviewDecision],
    ) -> Result<(), LibraryError> {
        let progress: Vec<ImportItemRecord> = indexed.iter().cloned().chain(skipped).collect();
        if !progress.is_empty() {
            self.catalog().record_import_progress(id, &progress).await?;
        }
        let mismatched = self.check_cameras(indexed, decisions).await?;
        if !mismatched.is_empty() {
            self.catalog().record_import_progress(id, &mismatched).await?;
        }
        Ok(())
    }

    /// Refuse, right before it is queued, a calibration item whose raw set
    /// already reads another camera than the one Start saved on it
    /// (LIB-FR-26): it ends Failed with `CameraMismatch` and nothing on disk
    /// is touched. This only reads the set's derived camera; it writes no
    /// link and reserves nothing, so a set that changes after this check is
    /// caught by [`Self::check_cameras`] after indexing. Returns the items
    /// still to queue.
    async fn refuse_held_cameras<'a>(
        &self,
        id: Uuid,
        transfers: Vec<&'a ImportItemRecord>,
    ) -> Result<Vec<&'a ImportItemRecord>, LibraryError> {
        let mut refused = Vec::new();
        let mut left = Vec::with_capacity(transfers.len());
        for record in transfers {
            let chosen = record.item.camera.as_ref().and_then(|q| q.chosen);
            let (Some(camera_id), None, Some(metadata)) =
                (chosen, &record.storage, &record.metadata)
            else {
                left.push(record);
                continue;
            };
            let key = grouping::capture_key(&recorded_metadata(&record.item, metadata)).0;
            let held: BTreeSet<Uuid> = self
                .catalog()
                .linked_cameras_of_key(&key)
                .await?
                .into_iter()
                .flatten()
                .filter(|held| *held != camera_id)
                .collect();
            if held.is_empty() {
                left.push(record);
                continue;
            }
            let held: Vec<String> = held.iter().map(Uuid::to_string).collect();
            let mut next = record.clone();
            next.item.phase = ImportItemPhase::Failed;
            next.item.reason = Some(ItemReason::new(
                ReasonCode::CameraMismatch,
                format!(
                    "{} was saved for camera {camera_id}, but its raw set reads camera {}; \
                     nothing moved",
                    record.item.relative_path.display(),
                    held.join(", ")
                ),
            ));
            refused.push(next);
        }
        if !refused.is_empty() {
            self.catalog().record_import_progress(id, &refused).await?;
        }
        Ok(left)
    }

    /// Report, after indexing, an imported frame whose raw set reads another
    /// camera than the one Start saved on it (LIB-FR-26). Nothing is written
    /// to the set: its camera is derived when read, from a link the user
    /// confirmed, else from the one camera all its members' imports agree
    /// on. A frame whose set reads another camera ends Failed with
    /// `CameraMismatch`: it is in the library, but its answer was not
    /// applied. A set whose members disagree reads no camera and needs an
    /// answer; its frames are not failed. `indexed` and `decisions` are the
    /// indexed frames and their assets, in step; the failed frames come back.
    async fn check_cameras(
        &self,
        indexed: &[ImportItemRecord],
        decisions: &[ReviewDecision],
    ) -> Result<Vec<ImportItemRecord>, LibraryError> {
        let assets: BTreeSet<Uuid> = indexed
            .iter()
            .zip(decisions)
            .filter(|(record, _)| record.item.camera.as_ref().and_then(|q| q.chosen).is_some())
            .map(|(_, decision)| decision.asset_id)
            .collect();
        let mut failed = Vec::new();
        if assets.is_empty() {
            return Ok(failed);
        }
        for session in self.catalog().sessions_holding(&assets).await? {
            let Some(held) = self.catalog().session_camera(session.session_id).await? else {
                continue;
            };
            let detail = self.catalog().session(session.session_id).await?;
            let members: BTreeSet<Uuid> = detail.assets.iter().map(|asset| asset.id).collect();
            for (record, decision) in indexed.iter().zip(decisions) {
                let Some(camera_id) = record.item.camera.as_ref().and_then(|q| q.chosen) else {
                    continue;
                };
                if camera_id == held.id || !members.contains(&decision.asset_id) {
                    continue;
                }
                let mut record = record.clone();
                record.item.phase = ImportItemPhase::Failed;
                record.item.reason = Some(ItemReason::new(
                    ReasonCode::CameraMismatch,
                    format!(
                        "{} is in the library, but its raw set reads camera {}, not {camera_id} \
                         as Start saved",
                        record.item.relative_path.display(),
                        held.id
                    ),
                ));
                failed.push(record);
            }
        }
        Ok(failed)
    }

    /// Record what the user set in review on the indexed frames, in one
    /// reviewed correction so they regroup once: a frame type as the frame's
    /// IMAGETYP correction and a merge as its framing label. The header bytes
    /// are untouched. A session the regroup forms is split within the
    /// import's `margins`, which it records as its own (D-W107).
    async fn record_decisions(
        &self,
        op: Uuid,
        decisions: &[ReviewDecision],
        margins: &FramingMargins,
    ) -> Result<(), LibraryError> {
        let mut expected = Vec::new();
        let mut corrections = Vec::new();
        for decision in decisions {
            let mut fields = Vec::new();
            if let Some(frame_type) = decision.frame_type {
                fields.push(("imageType", image_type_text(frame_type).to_owned()));
            }
            if let Some(label) = &decision.framing_label {
                fields.push((FRAMING_LABEL_FIELD, label.clone()));
            }
            if fields.is_empty() {
                continue;
            }
            let asset = self.catalog().asset(decision.asset_id).await?;
            expected.push(ExpectedAsset {
                asset_id: asset.id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint,
            });
            corrections.extend(fields.into_iter().map(|(field, value)| CorrectionInput {
                asset_id: asset.id,
                field: field.into(),
                value: serde_json::Value::String(value),
            }));
        }
        if corrections.is_empty() {
            return Ok(());
        }
        let preview =
            self.preview_correction_owned(Some(op), &expected, &corrections, margins).await?;
        self.confirm_correction_owned(Some(op), preview.id, &expected, margins).await?;
        Ok(())
    }

    /// Scan one destination folder within the import's `margins` and wait
    /// for the scan to end. A scan already running on the location is
    /// waited for first.
    async fn scan_scope(
        self: &Arc<Self>,
        location_id: Uuid,
        folder: &Path,
        margins: FramingMargins,
    ) -> Result<ScanOperation, LibraryError> {
        for _ in 0..SCAN_ATTEMPTS {
            let mut progress = self.subscribe_scan_progress();
            let running = self
                .catalog()
                .list_operations(Some(location_id), 0, 1)
                .await?
                .into_iter()
                .find(|operation| operation.state == ScanState::Running);
            if let Some(running) = running {
                self.scan_finished(&mut progress, running.id).await?;
                continue;
            }
            let scope = (!folder.as_os_str().is_empty()).then(|| NativePath::from_path(folder));
            let started = self.scan_within(location_id, scope, margins).await;
            match started {
                Ok(operation) => return self.scan_finished(&mut progress, operation.id).await,
                // Another scan began between the check and this one.
                Err(LibraryError::InvalidInput(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(LibraryError::SourceUnavailable(format!(
            "location {location_id} kept scanning; the landed copies are indexed on Retry"
        )))
    }

    async fn scan_finished(
        &self,
        progress: &mut tokio::sync::broadcast::Receiver<ScanOperation>,
        id: Uuid,
    ) -> Result<ScanOperation, LibraryError> {
        let current = self.catalog().scan_status(id).await?;
        if current.state != ScanState::Running {
            return Ok(current);
        }
        loop {
            match progress.recv().await {
                Ok(operation) if operation.id == id && operation.state != ScanState::Running => {
                    return Ok(operation);
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let current = self.catalog().scan_status(id).await?;
                    if current.state != ScanState::Running {
                        return Ok(current);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    return Err(LibraryError::SourceUnavailable(
                        "scan progress closed before the scan ended".into(),
                    ));
                }
            }
        }
    }

    // ── View ─────────────────────────────────────────────────────────────────

    /// The view of a started or settled import: the margins Start recorded,
    /// with the saved Targets and cameras of now (a started import shows the
    /// Targets and cameras Start froze on its items). A preview is shown only
    /// from its token ([`Self::preview_view`]), so one reaching here is
    /// read through [`Self::import_operation`].
    async fn import_view(&self, record: ImportRecord) -> Result<ImportOperation, LibraryError> {
        if record.state == ImportState::Previewed {
            return Box::pin(self.import_operation(record.id)).await;
        }
        let margins = self.import_margins(&record).await?;
        let (generation, saved) = self.saved_targets_at().await?;
        let cameras = self.catalog().cameras().await?;
        let view =
            ViewInputs { margins: &margins, targets: (generation, &saved), cameras: &cameras };
        self.render(record, &view).await.map(|(view, _)| view)
    }

    /// A preview as `token` shows it: rendered from the token's inputs
    /// alone. `Conflict` when the library's receivers of its raw sets are no
    /// longer the ones the token holds; the caller reads again.
    async fn preview_view(
        &self,
        record: ImportRecord,
        token: &decision::Token,
    ) -> Result<ImportOperation, LibraryError> {
        let inputs = token.inputs();
        let view = ViewInputs {
            margins: token.margins(),
            targets: (inputs.generation, &inputs.saved),
            cameras: &inputs.cameras,
        };
        let (id, revision) = (record.id, record.revision);
        let (view, receivers) = self.render(record, &view).await?;
        if receivers != inputs.receiving {
            return Err(LibraryError::Conflict { id, current: revision, successors: Vec::new() });
        }
        Ok(view)
    }

    async fn render(
        &self,
        mut record: ImportRecord,
        view: &ViewInputs<'_>,
    ) -> Result<(ImportOperation, HashMap<u32, String>), LibraryError> {
        let previewed = record.state == ImportState::Previewed;
        let source_availability = if previewed {
            // One observation gives both the availability shown and the
            // epoch that admits the digests beside it (STO-IMP-FR-06).
            let (epoch, seen) = self.observe(&record.source_path).await?;
            if hold_stale(&mut record.items, epoch) {
                let (source_id, id) = (record.source_id, record.id);
                self.route(
                    source_id,
                    id,
                    &record.choices,
                    view.margins,
                    view.targets,
                    &mut record.items,
                )
                .await?;
            }
            seen.against(&record.source_identity)
        } else {
            // A started import's look is recorded too: a loss it sees stops
            // the digests every preview of the folder read before it (R3').
            // Its own items keep what Start recorded; execution re-verifies.
            self.observe(&record.source_path).await?.1.against(&record.source_identity)
        };
        let locations = self.active_locations().await?;
        let margins = *view.margins;
        let (sessions, shown) = self.reviewed_sessions(&record.items, view, !previewed).await?;
        let (receiving, receivers) = (shown.receiving, shown.receivers);
        let probes = locations.clone();
        let volumes = blocking(move || {
            Ok(probes
                .iter()
                .map(|location| match mounted_root(location) {
                    Ok(root) => (fs4::available_space(&root).ok(), writability(&root)),
                    Err(error) => (None, Writability::NotWritable { detail: error.to_string() }),
                })
                .collect::<Vec<_>>())
        })
        .await?;
        let cameras = view.cameras;
        let items: Vec<ImportItem> = record
            .items
            .into_iter()
            .map(|record| {
                // In a preview the question is judged against the cameras
                // now, as Start judges it: an edited or deleted camera asks
                // again. Once started, it shows the camera Start recorded.
                if !previewed {
                    return record.item;
                }
                let camera = (record.item.phase == ImportItemPhase::Ready
                    || record.item.camera.is_some())
                .then(|| camera_question(&record, cameras, false))
                .flatten();
                ImportItem { camera, ..record.item }
            })
            .collect();
        let destinations = locations
            .iter()
            .zip(volumes)
            .map(|(location, (free_bytes, writability))| {
                let routed = items.iter().filter(|item| {
                    item.destination_location_id == Some(location.id) && counts_toward(item.phase)
                });
                let (count, bytes) = routed.fold((0_u64, 0_u64), |(count, bytes), item| {
                    (count + 1, bytes + item.size_bytes)
                });
                ImportDestination {
                    role: location.role,
                    location_id: location.id,
                    name: location.name.clone(),
                    path: location.path.clone(),
                    chosen: chosen_location(&locations, &record.choices, location.role)
                        .is_ok_and(|chosen| chosen.id == location.id),
                    items: count,
                    bytes,
                    free_bytes,
                    writability,
                }
            })
            .collect();
        Ok((
            ImportOperation {
                id: record.id,
                source_id: record.source_id,
                source_path: record.source_path,
                source_availability,
                mode: record.mode,
                state: record.state,
                revision: record.revision,
                summary: summarize(&items),
                items,
                destinations,
                sessions,
                receiving,
                split_limits: margins.split,
                split_overridden: record.split_override.is_some(),
                created_at: record.created_at,
                updated_at: record.updated_at,
                settled_at: record.settled_at,
            },
            receivers,
        ))
    }
}

/// The inputs one view is rendered from.
struct ViewInputs<'a> {
    margins: &'a FramingMargins,
    targets: (u64, &'a [TargetCandidate]),
    cameras: &'a [Camera],
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// What the user set in review on one indexed frame.
struct ReviewDecision {
    asset_id: Uuid,
    /// The frame type the user set, when it differs from the header's.
    frame_type: Option<NamingFrameType>,
    framing_label: Option<String>,
}

/// The roots an import reads from and writes to, with the identity each must
/// still have: the source as the preview observed it, and each destination
/// as its location registered it.
struct Roots {
    source: PathBuf,
    source_identity: FileIdentity,
    destinations: HashMap<Uuid, Location>,
}

impl Roots {
    fn destination(&self, location_id: Uuid) -> Result<&Location, LibraryError> {
        self.destinations.get(&location_id).ok_or_else(|| {
            LibraryError::PersistenceFailure(format!("location {location_id} is not loaded"))
        })
    }

    fn destination_of(&self, item: &ImportItem) -> Result<PathBuf, LibraryError> {
        let (Some(location_id), Some(path)) =
            (item.destination_location_id, &item.destination_path)
        else {
            return Err(LibraryError::PersistenceFailure(format!(
                "import item {} has no destination",
                item.seq
            )));
        };
        Ok(self.destination(location_id)?.path.to_path_buf()?.join(path.relative_path()?))
    }

    async fn destination_online(&self, location_id: Uuid) -> Result<bool, LibraryError> {
        let location = self.destination(location_id)?.clone();
        blocking(move || Ok(mounted_root(&location).is_ok())).await
    }

    /// While an approved item is unsettled, the source folder is the one the
    /// preview observed, each folder added to the import is the one the user
    /// approved, and each such item's destination is its location's
    /// registered folder. With nothing left to transfer or retire, the
    /// sources are not needed and not looked at.
    async fn online(&self, record: &ImportRecord) -> Result<Sighting, LibraryError> {
        let mut unsettled = false;
        let mut destinations: Vec<Location> = Vec::new();
        let mut added: Vec<ImportRoot> = Vec::new();
        for item in &record.items {
            if matches!(item.item.phase, ImportItemPhase::Pending | ImportItemPhase::Landed) {
                unsettled = true;
                if let Some(root) = &item.added_root {
                    if !added.contains(root) {
                        added.push(root.clone());
                    }
                }
                if let Some(location_id) = item.item.destination_location_id {
                    if !destinations.iter().any(|known| known.id == location_id) {
                        destinations.push(self.destination(location_id)?.clone());
                    }
                }
            }
        }
        let source = unsettled.then(|| (self.source.clone(), self.source_identity.clone()));
        blocking(move || {
            let source = source.map(|(root, identity)| (look_at(&root), identity));
            let added_online = added.iter().all(|root| {
                root.path.to_path_buf().is_ok_and(|path| {
                    look_at(&path).against(&root.identity) == Availability::Available
                })
            });
            let online = added_online
                && source.as_ref().is_none_or(|(look, identity)| {
                    look.against(identity) == Availability::Available
                })
                && destinations.iter().all(|location| mounted_root(location).is_ok());
            Ok(Sighting { online, source: source.map(|(look, _)| look) })
        })
        .await
    }
}

/// What one look of a run saw: whether it can go on, and the source look
/// that decided it (none when the source was not needed).
struct Sighting {
    online: bool,
    source: Option<Look>,
}

/// What one execution step left to do.
enum Advance {
    Continue,
    /// The source or a destination is offline: interrupt, keeping state.
    Offline,
    /// Every approved item has an outcome.
    Done,
}

enum IndexedCopy {
    None,
    Found(Uuid),
    Unproven(Uuid, String),
}

enum Occupant {
    Vacant,
    Same,
    Different,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// The first check of a pass reading under availability epoch `epoch`: keep
/// a file on evidence its stats (size, mtime, file ID) still match. Where the
/// volume keeps a change time, that time must also be as it was read: one
/// that moved reads the file again, whatever its size and mtime say
/// (STO-AC-15), and so does evidence read before change times were kept.
/// Where the volume keeps none, matching stats keep the finished digest
/// across an unmount and return, as LIB-AC-20 (064:54) states: hashing
/// resumes and "does not rehash completed ones"; execution verifies the
/// bytes against it before anything moves (STO-AC-15, STO-IMP-FR-04). A kept
/// digest is confirmed under `epoch`.
async fn first_check(
    record: &mut ImportItemRecord,
    check: &ImportCheck,
    epoch: u64,
    returning: &mut HashMap<u32, (Option<String>, Option<Uuid>)>,
) -> Result<FirstCheck, LibraryError> {
    let Some((observed, changed)) = probe(record, check).await? else {
        return Ok(FirstCheck::Failed);
    };
    record.item.size_bytes = observed.size_bytes;
    let proven = record
        .evidence
        .as_ref()
        .is_some_and(|evidence| same_observation(&evidence.fingerprint, &observed));
    let current = record.read_epoch == Some(epoch);
    let unchanged = match (record.change_ns, kept_change_time(&observed, changed)) {
        (Some(read), Some(now)) => read == now,
        (None, Some(_)) => false,
        (_, None) => true,
    };
    if proven && record.metadata.is_some() && unchanged {
        record.read_epoch = Some(epoch);
        record.item.block = None;
        return Ok(FirstCheck::Skip);
    }
    if record.evidence.is_some() && !current {
        returning.insert(record.item.seq, (record.item.sha256.clone(), record.item.camera_choice));
    }
    forget_evidence(record);
    let interval = i64::try_from(check.settle_interval.as_millis()).unwrap_or(i64::MAX);
    let held = record
        .observation
        .as_ref()
        .filter(|previous| same_observation(&previous.fingerprint, &observed))
        .map(|previous| previous.checked_at_ms);
    match held {
        Some(since) if now_ms().saturating_sub(since) >= interval => Ok(FirstCheck::Read),
        Some(_) => Ok(FirstCheck::Settle),
        None => {
            record.observation =
                Some(SettleObservation { fingerprint: observed, checked_at_ms: now_ms() });
            Ok(FirstCheck::Settle)
        }
    }
}

/// Hold every file whose evidence epoch `now` does not admit
/// (STO-IMP-FR-06): the source was seen gone, back or replaced since it was
/// read. Returns whether any file is held.
fn hold_stale(items: &mut [ImportItemRecord], now: SourceEpoch) -> bool {
    let mut held = false;
    for record in items.iter_mut() {
        if record.evidence.is_some() && !now.admits(record.read_epoch) {
            record.item.block = Some(ImportBlock::SourceMissing);
            held = true;
        }
    }
    held
}

/// One look at the folder at import source `path` (STO-IMP-FR-06).
async fn look(path: &NativePath) -> Result<Look, LibraryError> {
    match path.to_path_buf() {
        Ok(root) => blocking(move || Ok(look_at(&root))).await,
        Err(_) => Ok(Look { availability: Availability::Unreadable, seen: None }),
    }
}

/// What one look at an import source folder found: how it reads and, while
/// a folder can be read there, its identity (the epoch's observation).
#[derive(Clone, Debug)]
struct Look {
    availability: Availability,
    seen: Option<FileIdentity>,
}

impl Look {
    /// The availability of the source a preview recorded at `recorded`
    /// (LIB-FR-19), from this look alone. The mount point an unmounted share
    /// leaves is on another volume and reads Offline; another folder on the
    /// same volume reads as an identity conflict.
    fn against(&self, recorded: &FileIdentity) -> Availability {
        match &self.seen {
            None => self.availability,
            Some(seen) if same_identity(seen, recorded) => Availability::Available,
            Some(seen) if seen.volume == recorded.volume => Availability::IdentityConflict,
            Some(_) => Availability::Offline,
        }
    }
}

fn look_at(root: &Path) -> Look {
    match folder_availability(root) {
        Availability::Available => match inventory::observe_folder_identity(root) {
            Ok(seen) => Look { availability: Availability::Available, seen: Some(seen) },
            Err(error) => Look {
                availability: root_failure(&error).unwrap_or(Availability::Offline),
                seen: None,
            },
        },
        availability => Look { availability, seen: None },
    }
}

/// Whether two looks found the same folder, or both found none.
fn same_folder(left: Option<&FileIdentity>, right: Option<&FileIdentity>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.is_recorded(right),
        (None, None) => true,
        _ => false,
    }
}

/// Whether `error` says the source was seen gone.
fn reports_loss(error: &LibraryError) -> bool {
    match error {
        LibraryError::Context { error, .. } => reports_loss(error),
        LibraryError::SourceUnavailable(_) => true,
        _ => false,
    }
}

fn same_observation(left: &ObservationFingerprint, right: &ObservationFingerprint) -> bool {
    left.identity == right.identity
        && left.size_bytes == right.size_bytes
        && left.modified_ns == right.modified_ns
}

fn trimmed(value: Option<&str>) -> Option<String> {
    value.map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned)
}

/// An import's margins: `defaults` with the import's own split limits.
fn import_margins(defaults: &FramingMargins, record: &ImportRecord) -> FramingMargins {
    FramingMargins { split: record.split_override.unwrap_or(defaults.split), ..*defaults }
}

/// Refuse `extra` (the folder at `folder`) when it is the source or an added
/// folder of `record`, or inside one, by resolved path: an alias such as
/// `x/../card` is part of the import already.
async fn refuse_included(
    record: &ImportRecord,
    root: &Path,
    extra: &Path,
    folder: &NativePath,
) -> Result<(), LibraryError> {
    let mut included = vec![root.to_path_buf()];
    for added in record.items.iter().filter_map(|item| item.added_root.as_ref()) {
        included.push(added.path.to_path_buf()?);
    }
    let candidate = extra.to_path_buf();
    let alias = blocking(move || {
        let resolved = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let candidate = resolved(&candidate);
        Ok(included.iter().any(|folder| candidate.starts_with(resolved(folder))))
    })
    .await?;
    if alias || extra.starts_with(root) {
        return Err(LibraryError::InvalidInput(format!(
            "{} is already part of the import",
            folder.display()
        )));
    }
    Ok(())
}

/// Add an item for each of `listed` (paths below `root`) the import does not
/// hold yet. `added` is the approved folder of a folder added to the import.
fn add_listed(
    items: &mut Vec<ImportItemRecord>,
    root: &Path,
    listed: &[(PathBuf, u64)],
    added: Option<&ImportRoot>,
) -> Result<(), LibraryError> {
    let known: HashSet<NativePath> =
        items.iter().map(|record| record.item.source_path.clone()).collect();
    for (relative, _) in listed {
        let source_path = NativePath::from_path(&root.join(relative));
        if !known.contains(&source_path) {
            let seq = u32::try_from(items.len())
                .map_err(|_| LibraryError::InvalidInput("too many source files".into()))?;
            let mut record = new_record(seq, source_path, NativePath::from_path(relative));
            record.added_root = added.cloned();
            items.push(record);
        }
    }
    Ok(())
}

fn new_record(seq: u32, source_path: NativePath, relative_path: NativePath) -> ImportItemRecord {
    ImportItemRecord {
        item: ImportItem {
            seq,
            source_path,
            relative_path,
            size_bytes: 0,
            sha256: None,
            image_type: None,
            classification: None,
            user_type: None,
            framing_label: None,
            target_choice: None,
            calibration_choice: Vec::new(),
            repin_opt_ins: Vec::new(),
            answer_refusals: Vec::new(),
            camera_choice: None,
            camera: None,
            target_id: None,
            excluded: false,
            role: None,
            destination_location_id: None,
            destination_path: None,
            fallbacks: Vec::new(),
            omitted: Vec::new(),
            rig: None,
            unknown_filter: None,
            phase: ImportItemPhase::Settling,
            duplicate: None,
            block: None,
            reason: None,
            landed: false,
            indexed: false,
        },
        observation: None,
        evidence: None,
        metadata: None,
        storage: None,
        written: None,
        indexed_asset: None,
        read_epoch: None,
        change_ns: None,
        added_root: None,
        decisions: Vec::new(),
        shown: None,
        frozen: Vec::new(),
        unapplied: Vec::new(),
        decided: false,
    }
}

/// Drop what a file's earlier review established; it settles again.
fn forget_evidence(record: &mut ImportItemRecord) {
    record.evidence = None;
    record.metadata = None;
    record.read_epoch = None;
    record.change_ns = None;
    record.item.sha256 = None;
    record.item.image_type = None;
    record.item.classification = None;
    record.item.block = None;
}

fn intake_failure(record: &mut ImportItemRecord, error: &LibraryError) {
    forget_evidence(record);
    let mut inner = error;
    while let LibraryError::Context { error, .. } = inner {
        inner = error;
    }
    record.item.block = Some(match inner {
        LibraryError::NotFound(_) => ImportBlock::SourceMissing,
        // Changed while it was read: it settles again.
        LibraryError::IdentityConflict(_) => {
            record.observation = None;
            return;
        }
        other => ImportBlock::Unreadable { detail: other.to_string() },
    });
}

/// Observe a listed file, with its change time; a failure is recorded on the
/// item.
async fn probe(
    record: &mut ImportItemRecord,
    check: &ImportCheck,
) -> Result<Option<(ObservationFingerprint, Option<i64>)>, LibraryError> {
    let path = record.item.source_path.to_path_buf()?;
    let check = *check;
    let probed =
        blocking(move || Ok((inventory::probe_fingerprint(&path), check.change_time(&path))))
            .await?;
    match probed {
        (Ok(observed), changed) => {
            record.item.block = None;
            Ok(Some((observed, changed)))
        }
        (Err(error), _) => {
            intake_failure(record, &error);
            Ok(None)
        }
    }
}

/// The change time of the entry at `path`, in nanoseconds since the epoch: a
/// write or a metadata change moves it, and no call sets it back, so a write
/// that keeps the size and mtime still shows (STO-AC-15).
#[cfg(unix)]
fn change_time(path: &Path) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).ok()?;
    meta.ctime().checked_mul(1_000_000_000)?.checked_add(meta.ctime_nsec())
}

/// shortcut: std exposes no change time off Unix, so a digest there is kept
/// on its stats alone (LIB-AC-20) and a write that keeps size and mtime
/// shows only at execution; read `ChangeTime` through
/// `GetFileInformationByHandleEx` to see it on Check again too.
#[cfg(not(unix))]
fn change_time(_path: &Path) -> Option<i64> {
    None
}

/// `changed` where the file's volume keeps its change time across a remount:
/// a volume whose file IDs are stable (ext4, xfs, btrfs, APFS, NFS, SMB with
/// server file IDs). FAT, exFAT and `WebDAV` keep none worth trusting (FAT
/// reports the creation time), so there a digest stands on its stats alone
/// (LIB-AC-20).
fn kept_change_time(fingerprint: &ObservationFingerprint, changed: Option<i64>) -> Option<i64> {
    changed.filter(|_| fingerprint.identity.volume.file_ids_stable)
}

fn preview_item(
    items: &mut [ImportItemRecord],
    id: Uuid,
    seq: u32,
) -> Result<&mut ImportItemRecord, LibraryError> {
    items
        .iter_mut()
        .find(|record| record.item.seq == seq)
        .ok_or_else(|| LibraryError::NotFound(format!("import {id} item {seq}")))
}

fn clear_route(item: &mut ImportItem) {
    item.role = None;
    item.destination_location_id = None;
    item.destination_path = None;
    item.target_id = None;
    item.fallbacks = Vec::new();
    item.omitted = Vec::new();
    item.rig = None;
    item.unknown_filter = None;
    item.camera = None;
    item.duplicate = None;
    if !matches!(item.block, Some(ImportBlock::SourceMissing | ImportBlock::Unreadable { .. })) {
        item.block = None;
    }
}

/// Why a routed item is not Ready.
enum Hold {
    Duplicate(ImportDuplicate),
    Block(ImportBlock),
}

impl Hold {
    fn apply(self, item: &mut ImportItem) {
        match self {
            Self::Duplicate(duplicate) => {
                item.duplicate = Some(duplicate);
                item.phase = ImportItemPhase::Duplicate;
            }
            Self::Block(block) => {
                item.block = Some(block);
                item.phase = ImportItemPhase::Blocked;
            }
        }
    }
}

/// What routing one preview reads once and accumulates item by item.
struct RouteContext<'a> {
    locations: Vec<Location>,
    writable: HashMap<Uuid, Writability>,
    imported: HashMap<String, Uuid>,
    choices: &'a [ImportChoice],
    /// The first item of each SHA-256 in this import.
    first_copy: HashMap<String, (u32, NativePath)>,
    /// Destinations claimed by earlier items of this import.
    claimed: HashMap<PathBuf, u32>,
    rigs: HashMap<(String, Option<String>), Option<(ImportRig, RigFilters)>>,
    /// Each confirmed rig's versions, read once per routing.
    versions: HashMap<Uuid, Vec<platevault_model::RigVersion>>,
    /// The rigs' cameras, read once per routing.
    cameras: Vec<Camera>,
}

const fn role_of(frame_type: NamingFrameType) -> LocationRole {
    match frame_type {
        NamingFrameType::Light => LocationRole::Captures,
        _ => LocationRole::Calibration,
    }
}

/// The location a role's items go to: the user's choice, else the only one.
fn chosen_location<'a>(
    locations: &'a [Location],
    choices: &[ImportChoice],
    role: LocationRole,
) -> Result<&'a Location, ImportBlock> {
    let mut of_role = locations.iter().filter(|location| location.role == role);
    if let Some(choice) = choices.iter().find(|choice| choice.role == role) {
        if let Some(location) = of_role.clone().find(|location| location.id == choice.location_id) {
            return Ok(location);
        }
    }
    match (of_role.next(), of_role.next()) {
        (None, _) => Err(ImportBlock::MissingRole { role }),
        (Some(only), None) => Ok(only),
        (Some(_), Some(_)) => Err(ImportBlock::LocationNotChosen { role }),
    }
}

/// Whether each location can take new files: only its registered folder can,
/// so a location whose folder is not mounted reads not writable.
async fn destination_writability(
    locations: &[Location],
) -> Result<HashMap<Uuid, Writability>, LibraryError> {
    let locations = locations.to_vec();
    blocking(move || {
        Ok(locations
            .iter()
            .map(|location| {
                let state = match mounted_root(location) {
                    Ok(root) => writability(&root),
                    Err(error) => Writability::NotWritable { detail: error.to_string() },
                };
                (location.id, state)
            })
            .collect())
    })
    .await
}

/// The header frame type (STO-IMP-FR-02): a calibration frame or master by
/// the calibration rules (IMAGETYP, stack count, then a labelled name
/// inference), else a single light by IMAGETYP. A file without IMAGETYP is
/// Unclassified: neither its name nor its stack count stands in for the
/// frame-type header.
pub(crate) fn classify(
    metadata: &CaptureMetadata,
    relative_path: &NativePath,
) -> Option<NamingFrameType> {
    if metadata.image_type.as_deref().is_none_or(|text| text.trim().is_empty()) {
        return None;
    }
    if let Some(found) = Rules.classify(metadata, relative_path) {
        let master = found.master.is_some();
        return Some(match (found.kind, master) {
            (InputKind::Bias, false) => NamingFrameType::Bias,
            (InputKind::Dark, false) => NamingFrameType::Dark,
            (InputKind::Flat, false) => NamingFrameType::Flat,
            (InputKind::Bias, true) => NamingFrameType::MasterBias,
            (InputKind::Dark, true) => NamingFrameType::MasterDark,
            (InputKind::Flat, true) => NamingFrameType::MasterFlat,
        });
    }
    let single = metadata.stack_count.is_none_or(|count| count <= 1);
    (matches!(metadata.image_type_evidence(), ImageTypeEvidence::Known(FrameType::Light)) && single)
        .then_some(NamingFrameType::Light)
}

/// The review sessions of a job's indexed lights ([`reviewed_members`]).
struct Reviewed {
    /// Each indexed asset of a complete review session: its members.
    complete: HashMap<Uuid, BTreeSet<Uuid>>,
    /// The decisions of the lights of a session a light will never join.
    never: Vec<(u32, ImportDecisionKind)>,
    /// The indexed assets of a session still waiting on a light.
    waiting: HashSet<Uuid>,
}

/// Each indexed light's session as the review showed it: the assets of every
/// light the job imports that was shown with it (the same `shown` binding).
/// A light shown alone, or a frame shown in no session, is its own.
///
/// Only a session whose every imported light is indexed is `reviewed`: one
/// still waiting on a light (to transfer, or on an offline destination) is
/// left to the pass that indexes it (`waiting`). One a light will never join
/// (it failed, or its copy changed) is not applied: each decision its
/// indexed lights carry is `never`, never a decision on the subset.
/// The items holding an Accept of the import's own raw set one of whose
/// frames is not indexed yet and still waits (Pending, or landed on an
/// offline destination): their decisions are left for the pass that indexes
/// it, never recorded as unapplied.
fn accepts_waiting(items: &[ImportItemRecord], offline: &HashSet<Uuid>) -> HashSet<u32> {
    let waits = |seq: &u32| {
        items.iter().find(|record| record.item.seq == *seq).is_some_and(|record| {
            record.indexed_asset.is_none()
                && (record.item.phase == ImportItemPhase::Pending
                    || (record.item.landed
                        && record
                            .item
                            .destination_location_id
                            .is_some_and(|at| offline.contains(&at))))
        })
    };
    items
        .iter()
        .filter(|record| {
            record.item.calibration_choice.iter().any(|choice| {
                choice.choice == ImportCalibrationChoice::Accept
                    && choice.reviewed.as_ref().is_some_and(|input| input.items.iter().any(waits))
            })
        })
        .map(|record| record.item.seq)
        .collect()
}

fn reviewed_members(items: &[ImportItemRecord], offline: &HashSet<Uuid>) -> Reviewed {
    #[derive(Default)]
    struct Group {
        members: BTreeSet<Uuid>,
        waiting: bool,
        never: bool,
    }
    // Whether the job imports the item at all: Start made it Pending.
    let imported = |record: &ImportItemRecord| {
        matches!(
            record.item.phase,
            ImportItemPhase::Pending
                | ImportItemPhase::Landed
                | ImportItemPhase::Copied
                | ImportItemPhase::Moved
                | ImportItemPhase::SourceKept
                | ImportItemPhase::Failed
                | ImportItemPhase::Uncertain
        )
    };
    let waiting = |record: &ImportItemRecord| {
        record.item.phase == ImportItemPhase::Pending
            || (record.item.landed
                && record.item.destination_location_id.is_some_and(|at| offline.contains(&at)))
    };
    let mut by_shown: HashMap<&DecisionBinding, Group> = HashMap::new();
    for record in items.iter().filter(|record| imported(record)) {
        let Some(shown) = &record.shown else { continue };
        let group = by_shown.entry(shown).or_default();
        match record.indexed_asset {
            Some(asset) => {
                group.members.insert(asset);
            }
            None if waiting(record) => group.waiting = true,
            None => group.never = true,
        }
    }
    let mut out = Reviewed { complete: HashMap::new(), never: Vec::new(), waiting: HashSet::new() };
    for record in items {
        let Some(asset) = record.indexed_asset else { continue };
        let Some(shown) = &record.shown else {
            out.complete.insert(asset, BTreeSet::from([asset]));
            continue;
        };
        let Some(group) = by_shown.get(shown) else { continue };
        if group.never {
            let seq = record.item.seq;
            for choice in &record.item.calibration_choice {
                if choice.choice != ImportCalibrationChoice::Later {
                    let kind = ImportDecisionKind::Calibration { input: choice.kind };
                    out.never.push((seq, kind));
                }
            }
            if record.item.target_id.is_some() {
                out.never.push((seq, ImportDecisionKind::Target));
            }
            for opt in &record.item.repin_opt_ins {
                out.never.push((seq, ImportDecisionKind::Repin { session_id: opt.session_id }));
            }
        } else if group.waiting {
            out.waiting.insert(asset);
        } else {
            out.complete.insert(asset, group.members.clone());
        }
    }
    out
}

/// A landed copy indexing found missing or replaced at its destination,
/// which was scanned just now: it keeps its transfer facts and falls short
/// as Uncertain with `DestinationChanged`, never a clean Settled.
fn destination_changed(record: &ImportItemRecord, path: &NativePath) -> ImportItemRecord {
    let mut next = record.clone();
    let phase = next.item.phase;
    next.item.phase = ImportItemPhase::Uncertain;
    next.item.reason = Some(ItemReason::new(
        ReasonCode::DestinationChanged,
        format!(
            "the copy landed ({phase:?}), but the library has no frame with the identity \
             and bytes written at {}: it is missing, was replaced or was changed",
            path.display()
        ),
    ));
    next
}

/// The frame type review records on a frame: the user's type where it
/// differs from the header's classification. Indexing writes it as the
/// frame's IMAGETYP correction; Start keys sessions by it the same way.
fn recorded_type(item: &ImportItem) -> Option<NamingFrameType> {
    item.user_type.filter(|typed| Some(*typed) != item.classification)
}

/// `metadata` with what review records on the frame applied, as the
/// frame reads once indexed: its [recorded type](recorded_type) and its
/// framing label. Start derives a frame's capture key from it.
fn recorded_metadata(item: &ImportItem, metadata: &CaptureMetadata) -> CaptureMetadata {
    let mut metadata = metadata.clone();
    if let Some(frame_type) = recorded_type(item) {
        metadata.image_type = Some(image_type_text(frame_type).to_owned());
    }
    if let Some(label) = &item.framing_label {
        metadata.framing_label = Some(label.clone());
    }
    metadata
}

/// The IMAGETYP text a user-set frame type is recorded as.
const fn image_type_text(frame_type: NamingFrameType) -> &'static str {
    match frame_type {
        NamingFrameType::Light => "Light",
        NamingFrameType::Flat => "Flat",
        NamingFrameType::Dark => "Dark",
        NamingFrameType::Bias => "Bias",
        NamingFrameType::MasterFlat => "Master Flat",
        NamingFrameType::MasterDark => "Master Dark",
        NamingFrameType::MasterBias => "Master Bias",
    }
}

/// What the nine naming tokens resolve from; absent values take fallbacks.
pub(crate) fn naming_metadata(
    metadata: &CaptureMetadata,
    frame_type: NamingFrameType,
) -> NamingMetadata {
    let number = |value: Option<f64>| {
        value.filter(|value| value.is_finite()).map(|value| (value + 0.0).to_string())
    };
    NamingMetadata {
        target: trimmed(metadata.object.as_deref()),
        filter: trimmed(metadata.filter.as_deref()),
        date: observing_night(metadata).map(|night| night.to_string()),
        frame_type: Some(frame_type.as_str().to_owned()),
        camera: trimmed(metadata.camera.as_deref()),
        exposure: number(metadata.exposure_seconds),
        gain: number(metadata.gain),
        binning: match (metadata.binning_x, metadata.binning_y) {
            (Some(x), Some(y)) => Some(format!("{x}x{y}")),
            _ => None,
        },
        set_temp: number(metadata.set_temperature_c),
    }
}

fn is_link(metadata: &fs::Metadata) -> bool {
    fs_pathsafe::is_link_or_junction_metadata(metadata)
}

/// Whether a source or location folder is mounted and readable.
fn folder_availability(root: &Path) -> Availability {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => Availability::Available,
        Ok(_) => Availability::Unreadable,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Availability::Unreadable
        }
        Err(_) => Availability::Offline,
    }
}

/// A location's folder, only while it is the registered volume and folder
/// (LIB-FR-19): the mount point an unmounted share leaves, or another folder
/// at the path, is refused.
pub(crate) fn mounted_root(location: &Location) -> Result<PathBuf, LibraryError> {
    inventory::validate_location_root(location)?;
    location.path.to_path_buf()
}

/// The mounted source folder of a preview, with the identity every later
/// check holds it to.
async fn observe_source(path: &NativePath) -> Result<(PathBuf, FileIdentity), LibraryError> {
    let root = path.to_path_buf()?;
    if !root.is_absolute() {
        return Err(LibraryError::InvalidInput("an import source path is absolute".into()));
    }
    let probe = root.clone();
    let observed = blocking(move || match folder_availability(&probe) {
        Availability::Available => inventory::observe_folder_identity(&probe).map(Ok),
        availability => Ok(Err(availability)),
    })
    .await?;
    match observed {
        Ok(identity) => Ok((root, identity)),
        Err(availability) => Err(LibraryError::Context {
            error: Box::new(LibraryError::SourceUnavailable(format!(
                "the import source is {availability:?}; PlateVault mounts nothing"
            ))),
            scope: Some(path.clone()),
            identity: None,
        }),
    }
}

/// Whether a folder can take new files, checked without writing anything.
pub(crate) fn writability(root: &Path) -> Writability {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => platform_writability(root),
        Ok(_) => {
            Writability::NotWritable { detail: format!("{} is not a real folder", root.display()) }
        }
        Err(error) => Writability::NotWritable { detail: format!("{}: {error}", root.display()) },
    }
}

#[cfg(unix)]
fn platform_writability(root: &Path) -> Writability {
    match rustix::fs::access(root, rustix::fs::Access::WRITE_OK) {
        Ok(()) => Writability::Writable,
        Err(error) => Writability::NotWritable { detail: format!("{}: {error}", root.display()) },
    }
}

/// Open the folder itself for the rights the import uses below it (new files
/// and new template folders). The open runs the folder's access check, and a
/// write-protected volume refuses it, without writing anything. PlateVault
/// enables no backup privilege, so the backup-semantics flag that lets a
/// folder be opened bypasses no check.
#[cfg(windows)]
fn platform_writability(root: &Path) -> Writability {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_ADD_FILE: u32 = 0x0002;
    const FILE_ADD_SUBDIRECTORY: u32 = 0x0004;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let opened = fs::OpenOptions::new()
        .access_mode(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root)
        .map(drop);
    opened_writability(root, opened)
}

/// What opening a folder for new entries says about its writability: a
/// refused access check, a write-protected volume or a folder gone since it
/// was inspected is not writable; any other failure leaves it unknown.
#[cfg(any(windows, test))]
fn opened_writability(root: &Path, opened: std::io::Result<()>) -> Writability {
    use std::io::ErrorKind;
    match opened {
        Ok(()) => Writability::Writable,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::NotFound
            ) =>
        {
            Writability::NotWritable { detail: format!("{}: {error}", root.display()) }
        }
        Err(error) => Writability::Unknown {
            detail: format!("{} could not be checked for writing: {error}", root.display()),
        },
    }
}

#[cfg(not(any(unix, windows)))]
fn platform_writability(root: &Path) -> Writability {
    Writability::Unknown {
        detail: format!(
            "{} cannot be proven writable without writing to it on this platform",
            root.display()
        ),
    }
}

/// Every FITS/XISF frame below `root`, relative and sorted. Links are not
/// followed and dot-files (such as macOS `._` companion files) are skipped.
/// A failure to list `root` itself is the source going away
/// (`SourceUnavailable`, STO-IMP-FR-06); one below it is that folder's own.
fn list_frames(root: &Path) -> Result<Vec<(PathBuf, u64)>, LibraryError> {
    let failure = |folder: &Path, error: &std::io::Error| {
        if folder == root {
            LibraryError::Context {
                error: Box::new(LibraryError::SourceUnavailable(format!(
                    "the import source could not be listed: {error}"
                ))),
                scope: Some(NativePath::from_path(root)),
                identity: None,
            }
        } else {
            LibraryError::from_io(folder, error)
        }
    };
    let mut frames = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(relative) = folders.pop() {
        let folder = root.join(&relative);
        let entries = fs::read_dir(&folder).map_err(|error| failure(&folder, &error))?;
        for entry in entries {
            let entry = entry.map_err(|error| failure(&folder, &error))?;
            let name = entry.file_name();
            if name.as_encoded_bytes().first() == Some(&b'.') {
                continue;
            }
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| LibraryError::from_io(&path, &error))?;
            if is_link(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                folders.push(relative.join(&name));
            } else if metadata.is_file() && extractor_for(&path).is_some() {
                frames.push((relative.join(&name), metadata.len()));
            }
        }
    }
    frames.sort();
    Ok(frames)
}

fn extractor_for(path: &Path) -> Option<&'static dyn MetadataExtractor> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if FitsExtractor.supports_extension(&extension) {
        Some(&FitsExtractor)
    } else if XisfExtractor.supports_extension(&extension) {
        Some(&XisfExtractor)
    } else {
        None
    }
}

pub(crate) fn read_header(path: &Path) -> Result<CaptureMetadata, String> {
    let extractor = extractor_for(path).ok_or_else(|| "not a FITS or XISF frame".to_owned())?;
    match extractor.extract(path) {
        Ok(Some(raw)) => Ok(CaptureMetadata::from(&raw)),
        Ok(None) => Err("metadata unreadable: the adapter declined the file".into()),
        Err(error) => Err(format!("header unreadable: {error}")),
    }
}

/// What a templated destination already holds, compared without following a
/// link: these exact bytes, different ones, or nothing.
fn occupant(path: &Path, size_bytes: u64, sha256: &str) -> Occupant {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Occupant::Vacant,
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {
            if metadata.len() == size_bytes
                && sha256_of(path).is_some_and(|digest| digest == sha256)
            {
                Occupant::Same
            } else {
                Occupant::Different
            }
        }
        _ => Occupant::Different,
    }
}

pub(crate) fn sha256_of(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; HASH_BUFFER];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(hex::encode(hasher.finalize()))
}

fn missing_evidence(item: &ImportItem) -> LibraryError {
    LibraryError::PersistenceFailure(format!(
        "approved import item {} has no reviewed evidence",
        item.seq
    ))
}

fn transfer_draft(
    record: &ImportItemRecord,
    roots: &Roots,
) -> Result<StorageItemDraft, LibraryError> {
    let source = record.evidence.clone().ok_or_else(|| missing_evidence(&record.item))?;
    let (Some(location_id), Some(relative)) =
        (record.item.destination_location_id, record.item.destination_path.clone())
    else {
        return Err(LibraryError::PersistenceFailure(format!(
            "approved import item {} has no destination",
            record.item.seq
        )));
    };
    let root = roots.destination(location_id)?.path.clone();
    Ok(StorageItemDraft {
        source,
        relied_on: Vec::new(),
        destination: Some(TransferDestination { root, relative }),
    })
}

/// Import item changes the journal's recorded progress implies: a copy that
/// verified is landed, a settled item takes its outcome, and an item stopped
/// because its source or destination went offline stays pending for Retry.
/// `online` is [`Roots::online`] for this record: the journal's items are its
/// unsettled ones, so it covers each of their sources and destinations.
fn journal_changes(
    record: &ImportRecord,
    operation: &StorageOperation,
    online: bool,
) -> Result<Vec<ImportItemRecord>, LibraryError> {
    let mut changes = Vec::new();
    for current in &record.items {
        let Some(storage) = current.storage.filter(|storage| storage.operation_id == operation.id)
        else {
            continue;
        };
        let journal =
            operation.items.iter().find(|item| item.seq == storage.seq).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!(
                    "storage operation {} has no item {} for import item {}",
                    operation.id, storage.seq, current.item.seq
                ))
            })?;
        let next = settle_from_journal(current, journal, operation.kind, online);
        if next.item != current.item
            || next.storage != current.storage
            || next.written != current.written
        {
            changes.push(next);
        }
    }
    Ok(changes)
}

fn settle_from_journal(
    current: &ImportItemRecord,
    journal: &StorageItem,
    kind: StorageOperationKind,
    online: bool,
) -> ImportItemRecord {
    let mut next = current.clone();
    let verified = matches!(journal.phase, ItemPhase::DestinationVerified | ItemPhase::Retiring);
    if verified
        || matches!(
            journal.outcome,
            Some(ItemOutcome::Copied | ItemOutcome::Moved | ItemOutcome::SourceKept)
        )
    {
        mark_landed(&mut next, journal);
    }
    let Some(outcome) = journal.outcome else { return next };
    next.storage = None;
    next.item.reason.clone_from(&journal.reason);
    let stopped_by_unmount = outcome == ItemOutcome::Blocked
        && !online
        && journal.reason.as_ref().is_some_and(|reason| {
            matches!(
                reason.code,
                ReasonCode::SourceUnavailable
                    | ReasonCode::WriteFailed
                    | ReasonCode::DestinationChanged
            )
        });
    next.item.phase = match outcome {
        _ if stopped_by_unmount && next.item.landed => ImportItemPhase::Landed,
        _ if stopped_by_unmount => ImportItemPhase::Pending,
        ItemOutcome::Copied => ImportItemPhase::Copied,
        ItemOutcome::Moved | ItemOutcome::Trashed => ImportItemPhase::Moved,
        ItemOutcome::SourceKept => ImportItemPhase::SourceKept,
        ItemOutcome::Blocked if next.item.landed => ImportItemPhase::SourceKept,
        ItemOutcome::Blocked => ImportItemPhase::Failed,
        ItemOutcome::Uncertain => ImportItemPhase::Uncertain,
    };
    if kind == StorageOperationKind::Trash && outcome == ItemOutcome::Trashed {
        next.item.reason = None;
    }
    next
}

fn mark_landed(next: &mut ImportItemRecord, journal: &StorageItem) {
    next.item.landed = true;
    if next.written.is_none() {
        next.written = journal.written.as_ref().map(|written| written.identity.clone());
    }
}

/// Phases whose items occupy their destination's count and bytes.
const fn counts_toward(phase: ImportItemPhase) -> bool {
    matches!(
        phase,
        ImportItemPhase::Ready
            | ImportItemPhase::Pending
            | ImportItemPhase::Landed
            | ImportItemPhase::Copied
            | ImportItemPhase::Moved
            | ImportItemPhase::SourceKept
    )
}

/// How a started import reads in its list; `None` for a preview. A settled
/// import that [falls short](ImportSummary::falls_short) is Failed or
/// Partial, the rule [`persistence_library::Catalog::import_records`]
/// prefilters on and the run page reads as partial.
fn list_state(state: ImportState, summary: &ImportSummary) -> Option<ImportListState> {
    Some(match state {
        ImportState::Previewed => return None,
        ImportState::Running => ImportListState::Running,
        ImportState::Interrupted => ImportListState::Interrupted,
        ImportState::Settled if !summary.falls_short() => ImportListState::Settled,
        ImportState::Settled if summary.imported == 0 => ImportListState::Failed,
        ImportState::Settled => ImportListState::Partial,
    })
}

fn summarize(items: &[ImportItem]) -> ImportSummary {
    let mut summary = ImportSummary::default();
    for item in items {
        if item.landed {
            summary.imported += 1;
        }
        let count = match item.phase {
            ImportItemPhase::Ready => &mut summary.ready,
            ImportItemPhase::Unclassified => &mut summary.unclassified,
            ImportItemPhase::Settling => &mut summary.settling,
            ImportItemPhase::Duplicate => &mut summary.duplicates,
            ImportItemPhase::Blocked => &mut summary.blocked,
            ImportItemPhase::Excluded => &mut summary.excluded,
            ImportItemPhase::Pending | ImportItemPhase::Landed => &mut summary.pending,
            ImportItemPhase::Moved => &mut summary.sources_trashed,
            ImportItemPhase::SourceKept => &mut summary.sources_kept,
            ImportItemPhase::Failed => &mut summary.failed,
            ImportItemPhase::Uncertain => &mut summary.uncertain,
            ImportItemPhase::Copied => continue,
        };
        *count += 1;
        let verification = item
            .reason
            .as_ref()
            .is_some_and(|reason| ReasonCode::VERIFICATION.contains(&reason.code));
        if verification
            && matches!(item.phase, ImportItemPhase::SourceKept | ImportItemPhase::Failed)
        {
            summary.failed_verification += 1;
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};
    use std::path::Path;

    use super::{opened_writability, Writability};

    #[test]
    fn a_folder_refusing_new_entries_is_not_writable_and_an_unexplained_failure_unknown() {
        let root = Path::new("Captures");
        assert_eq!(opened_writability(root, Ok(())), Writability::Writable);
        for kind in
            [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem, ErrorKind::NotFound]
        {
            let refused = opened_writability(root, Err(Error::from(kind)));
            assert!(matches!(refused, Writability::NotWritable { .. }), "{kind:?}: {refused:?}");
        }
        let unexplained = opened_writability(root, Err(Error::other("flags not supported")));
        assert!(matches!(unexplained, Writability::Unknown { .. }), "{unexplained:?}");
    }
}
