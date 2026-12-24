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
mod edit;
mod execute;
mod files;
mod journal;
mod plan;
mod records;
mod review;
mod routing;
mod run;
mod session_targets;
mod settle;
mod view;

#[allow(clippy::wildcard_imports, unused_imports)]
use self::{files::*, journal::*, plan::*};
pub(crate) use self::{
    files::{mounted_root, read_header, sha256_of, writability},
    plan::{classify, naming_metadata},
};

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

impl Library {}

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

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};
    use std::path::Path;

    use super::{files::opened_writability, Writability};

    #[test]
    pub(super) fn a_folder_refusing_new_entries_is_not_writable_and_an_unexplained_failure_unknown()
    {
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
