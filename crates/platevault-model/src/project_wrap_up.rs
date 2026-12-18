// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Wrap up's sheets, requests and reports (spec 065 PRJ-FR-14/15/25/30, 071
//! STO-FR-01/04/06/13 to STO-FR-16; D-W43, D-W80, D-W97, D-W111, D-W112,
//! D-W116), on the lifecycle and records of [`crate::project_lifecycle`].
//!
//! Each step is reviewed, then confirmed: Clean up offers the View's placed
//! entries (Copies ticked, Symlinks unticked) and whatever `View (previous)/`
//! still holds (unticked); Trash offers three groups, each moving only when
//! its row is ticked (D-W43); Archive lists the Project's sessions with every
//! file's from and to path and the kept-View links it repoints, and its
//! Proceed is Close. Nothing moves that the user didn't review, and every
//! refusal names its reason. `Output/` is never offered.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ClosedSnapshot, EntryPlacement, FileIdentity, ItemPhase, ItemReason, LifecycleTransition,
    Location, NativePath, PreviousItemReason, ProjectLifecycle, ProjectOperationKind, Revision,
    TrashSupport, VolumeIdentity, WrapUpRecord, WrapUpStep, Writability,
};

/// Why Wrap up doesn't open, or one of its steps can't run now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "blocker", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum WrapUpBlocker {
    /// Closed, Closing or Archived: Wrap up is a read-only record.
    NotOpen { lifecycle: ProjectLifecycle },
    /// "Apply or discard N changes first ▸" (provisional, `ClosePolicy`).
    PendingChanges { count: usize },
    /// One operation runs per Project at a time.
    OperationRunning { kind: ProjectOperationKind },
}

/// Where a Project's Wrap up stands: its recorded steps and the step that
/// is current.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct WrapUpStatus {
    pub project_id: Uuid,
    pub lifecycle: ProjectLifecycle,
    pub desired_revision: Revision,
    pub blocker: Option<WrapUpBlocker>,
    /// The recorded steps in order; a Closed Project's read-only record.
    pub records: Vec<WrapUpRecord>,
    /// The first step not recorded yet, while Wrap up is open.
    pub current: Option<WrapUpStep>,
    /// Every lifecycle move from `lifecycle`, each with what triggers it and
    /// why it can't happen now (J12 S1); see
    /// [`ProjectLifecycle::transitions`].
    pub transitions: Vec<LifecycleTransition>,
}

/// The durable state of a Project's Close/archive run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProjectCloseStatus {
    /// The Project's archive operation is active; `progress` is its durable journal view.
    Running { progress: ArchiveProgress },
    /// The operation was stopped before it settled; recovery resumes from `progress`.
    Stopped { progress: ArchiveProgress },
    /// The archive settled, with one outcome per reviewed file.
    Settled { report: ArchiveProgress },
}

// ── Clean up ─────────────────────────────────────────────────────────────────

/// What one Clean up row is.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CleanUpEntryKind {
    /// An entry Apply placed in `View/`, by its manifest seq.
    Placed { seq: u32, placement: EntryPlacement },
    /// A file `View (previous)/` still holds.
    Leftover { reason: PreviousItemReason },
}

/// Another open Project that still references an entry's original: it
/// holds the original's session, or its View places the same original
/// (STO-FR-02).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpReference {
    pub project_id: Uuid,
    pub name: String,
}

/// The original the catalogue retains for an entry, the one Clean up
/// re-verifies before it moves a copy (STO-FR-02/04). Read from the record,
/// never hashed or guessed at review time.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "evidence", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RetainedOriginal {
    /// The original on record: its registered root, its full path (at that
    /// root, ready to show as is), and the size and SHA-256 Apply placed the
    /// entry from.
    OnRecord { root: NativePath, path: NativePath, size_bytes: u64, sha256: String },
    /// A leftover in `View (previous)/` that an earlier Apply placed from
    /// this original, with the size and SHA-256 recorded then. The leftover
    /// no longer verifies against it (it changed, or its original couldn't
    /// be checked), so this records where it came from, never that it still
    /// matches.
    PlacedFrom { root: NativePath, path: NativePath, size_bytes: u64, sha256: String },
    /// No original is on record for this entry, so nothing proves one is
    /// retained.
    Missing,
}

/// What reviewed Clean up does with one row, decided before anything moves
/// (STO-FR-04/05). Execution still checks each row again.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CleanUpAction {
    /// A link `PlateVault` placed: deleted after its no-follow check, never
    /// sent to the Trash.
    Delete,
    /// Moved to the OS Trash.
    Trash,
    /// Its location has no safe OS Trash, so it stays; Keep files or Reveal
    /// location instead (STO-FR-05). There is no permanent-delete fallback.
    Blocked { reason: ItemReason },
}

/// What review recorded for a row and execution re-verifies before it
/// moves (STO-FR-04, D19).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpEvidence {
    /// The no-follow identity on record; `None` when none was recorded.
    pub identity: Option<FileIdentity>,
    /// The SHA-256 a file must still hold: a copy's placed (or patched)
    /// bytes. `None` for a link, or when no digest is on record.
    pub sha256: Option<String>,
    /// A link's recorded target path, read without following it.
    pub link_target: Option<NativePath>,
}

/// Trash support for one folder Clean up offers rows from (`View/` or
/// `View (previous)/`), with how many of its rows can go and how many stay.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpLocation {
    /// Relative to the Project folder.
    pub folder: NativePath,
    pub support: TrashSupport,
    /// Rows Clean up can delete or move to the OS Trash.
    pub movable: usize,
    /// Rows refused because the OS Trash can't take them.
    pub blocked: usize,
}

/// One Clean up row (STO-FR-01/02).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpEntry {
    /// Relative to the Project folder: below `View/` or `View (previous)/`.
    pub path: NativePath,
    pub kind: CleanUpEntryKind,
    /// A link's size is never a promised reclaim.
    pub size_bytes: u64,
    /// Other open Projects that reference the entry's original, by name.
    pub other_projects: Vec<CleanUpReference>,
    pub retained_original: RetainedOriginal,
    pub evidence: CleanUpEvidence,
    pub action: CleanUpAction,
    /// Copies are ticked, unless another Project references them or the OS
    /// Trash can't take them; Symlinks and leftovers are not.
    pub preselected: bool,
}

/// The Clean up step as it opens. `Processing/`, `Output/`, originals and
/// library frames are never listed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpReview {
    pub project_id: Uuid,
    pub desired_revision: Revision,
    /// The installed View's generation, if there is one.
    pub generation: Option<Revision>,
    /// SHA-256 of this review; Clean up refuses a request that no longer
    /// matches it.
    pub digest: String,
    /// One per folder that has rows, in row order.
    pub locations: Vec<CleanUpLocation>,
    pub entries: Vec<CleanUpEntry>,
}

/// The rows the user confirmed, by path; anything else stays.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpRequest {
    pub project_id: Uuid,
    pub desired_revision: Revision,
    pub generation: Option<Revision>,
    /// The reviewed [`CleanUpReview::digest`].
    pub digest: String,
    pub selected: Vec<NativePath>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CleanUpOutcome {
    /// A link `PlateVault` placed, deleted after its no-follow check.
    Deleted,
    /// A copy or leftover that went to the OS Trash.
    Trashed,
    /// Left in place, naming why.
    Kept { reason: ItemReason },
    /// Where the entry is was not proven: the reason names where it was last
    /// known and claims no current place.
    Uncertain { reason: ItemReason },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpResult {
    pub path: NativePath,
    pub outcome: CleanUpOutcome,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CleanUpReport {
    pub record: WrapUpRecord,
    /// One result per selected row.
    pub results: Vec<CleanUpResult>,
    /// `View/` held nothing more, so it was removed and its manifest retired.
    pub view_removed: bool,
}

// ── Trash ────────────────────────────────────────────────────────────────────

/// The three rows of the Trash step (PRJ-FR-15).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum TrashGroup {
    /// "Move N rejected frames to Trash (size)": every copy of each
    /// library-Unusable frame, or none.
    RejectedFrames,
    /// "Move N processing files to Trash (size)": `Processing/` files.
    ProcessingFiles,
    /// "Move N duplicate copies to Trash (size)": extra byte-identical copies.
    DuplicateCopies,
}

impl TrashGroup {
    pub const ORDER: [Self; 3] =
        [Self::RejectedFrames, Self::ProcessingFiles, Self::DuplicateCopies];
}

/// One item a Trash row moves under its approval.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashCandidate {
    /// The frame's capture key, or the duplicate copy's asset id; `None` for
    /// a `Processing/` file.
    pub id: Option<Uuid>,
    /// The absolute paths it moves: every copy of a rejected frame, else one.
    pub files: Vec<NativePath>,
    pub size_bytes: u64,
    /// The copy a duplicate keeps, named.
    pub kept: Option<NativePath>,
}

/// An item a row lists as not selectable, with its reason.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashRefusal {
    pub id: Option<Uuid>,
    pub path: NativePath,
    pub reason: ItemReason,
}

/// One Trash row: what it moves, its size and what it refuses.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashGroupOffer {
    pub group: TrashGroup,
    pub items: Vec<TrashCandidate>,
    /// The expected reclaim.
    pub size_bytes: u64,
    pub refused: Vec<TrashRefusal>,
    /// The recommended rows are preselected; none of these is.
    pub preselected: bool,
}

/// The Trash step as it opens.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashReview {
    pub project_id: Uuid,
    pub desired_revision: Revision,
    /// SHA-256 of the offers; Trash refuses a sheet that no longer matches.
    pub digest: String,
    /// One row per [`TrashGroup`], in order.
    pub groups: Vec<TrashGroupOffer>,
    /// Masters `Processing/` offered that stay protected; adopt one first
    /// (CAL-FR-06).
    pub protected_masters: Vec<NativePath>,
}

/// The rows the user ticked (D-W43): an unticked row moves nothing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashRequest {
    pub project_id: Uuid,
    pub digest: String,
    pub ticked: Vec<TrashGroup>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashReport {
    pub record: WrapUpRecord,
    /// The files that reached the OS Trash.
    pub moved: Vec<NativePath>,
    /// Every approved item that stayed, with its reason.
    pub refused: Vec<TrashRefusal>,
}

// ── Archive and Close ────────────────────────────────────────────────────────

/// One file an archive moves: from its path to the templated one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveFile {
    pub asset_id: Uuid,
    pub from: NativePath,
    pub to: NativePath,
    pub size_bytes: u64,
}

/// One session row of an archive review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveSessionOffer {
    pub session_id: Uuid,
    pub files: Vec<ArchiveFile>,
    /// The open Projects that hold it: it stays at its path, not selectable.
    pub kept_by: Vec<String>,
    /// Why it can't move otherwise (naming, occupied, offline, already there).
    pub hold: Option<ItemReason>,
}

/// A link in a Closed or Archived Project's kept View that points at a file
/// the archive moves: it is repointed and recorded (D-W111).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct KeptViewLink {
    pub project_id: Uuid,
    pub project: String,
    /// The manifest entry the link is.
    pub generation: Revision,
    pub seq: u32,
    pub asset_id: Uuid,
    /// The link itself, absolute; never followed.
    pub link: NativePath,
}

/// Archive's review: the sessions it can move to `destination`, the ones it
/// keeps, and the kept-View links it repoints.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveReview {
    /// The Project whose Wrap up archives; `None` for Sessions > Archive.
    pub project_id: Option<Uuid>,
    pub destination: Uuid,
    pub sessions: Vec<ArchiveSessionOffer>,
    pub links: Vec<KeptViewLink>,
    /// The destination as the review checked it (STO-FR-06).
    pub destination_check: ArchiveDestinationCheck,
    /// The destination's own refusal (offline, unwritable, or another volume
    /// or folder at its path); while set nothing moves. Session holds never
    /// carry it.
    pub destination_refusal: Option<ItemReason>,
    /// SHA-256 of the review; archiving refuses one that no longer matches.
    pub digest: String,
    /// Why no session can be selected, when none can (J12 S2); `None` while
    /// at least one can move. Derived from the fields above, so not part of
    /// `digest`.
    pub empty_reason: Option<ArchiveEmptyReason>,
}

/// Why an archive review offers nothing to archive (J12 S2), checked in this
/// order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ArchiveEmptyReason {
    /// The Project, or the selection, holds no session.
    NoSessions,
    /// No reviewed session has a file recorded at a registered location.
    NoFiles,
    /// The destination refuses ([`ArchiveReview::destination_refusal`]).
    DestinationRefused,
    /// Every session with files stays: `kept` are held by another open
    /// Project, `held` by their own [`ArchiveSessionOffer::hold`].
    NoneMovable { kept: u32, held: u32 },
}

/// The archive destination's volume, free space and writability, read
/// without writing (STO-FR-06).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveDestinationCheck {
    /// The volume the location was registered on.
    pub volume: VolumeIdentity,
    /// Whether the root is still the registered folder on that volume;
    /// `None` when offline or it could not be observed.
    pub identity_matches: Option<bool>,
    /// Free bytes on the destination volume; `None` when unknown or the
    /// identity does not match.
    pub free_bytes: Option<u64>,
    pub writability: Writability,
}

/// One place an archive can go (STO-FR-06): an Active Captures location, and
/// whether it is the Default the Archive step preselects.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveDestination {
    pub location: Location,
    pub is_default: bool,
}

/// What an archive does with each original once its copy verifies
/// (D-W174). `Trash` is the default: the original goes to the OS Trash.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ArchiveOriginals {
    /// Move each original to the OS Trash once its copy verifies.
    #[default]
    Trash,
    /// Leave each original where it is; the catalog record moves to the copy.
    Keep,
}

/// What the confirmed archive moves.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveSelection {
    pub destination: Uuid,
    pub sessions: Vec<Uuid>,
    pub digest: String,
    /// Keep or trash the originals; absent reads as `Trash`.
    #[serde(default)]
    pub originals: ArchiveOriginals,
}

/// Close project…: Archive's Proceed. With no session selected it closes with
/// no archive, which is valid.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CloseRequest {
    pub project_id: Uuid,
    pub desired_revision: Revision,
    pub archive: Option<ArchiveSelection>,
}

/// What an archive refused a file at, so its reason names its real subject.
/// Recorded beside the move, not on the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveRefused {
    /// The file: its verified copy, its original or its archive name.
    File,
    /// Its archive copy while it was written, before it verified.
    UnverifiedCopy,
    /// One of its kept-View links.
    ViewLink,
    /// The archive folder: its registered root or a folder below it.
    ArchiveFolder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ArchiveMoveOutcome {
    /// Copied, verified, every link repointed and the source retired, or
    /// left in place when the archive keeps originals.
    Archived,
    /// The record and links moved to the verified copy, but the source stays:
    /// its retirement was refused or a link could not be repointed.
    SourceRetained,
    /// Nothing moved for this file; the reason names why.
    Blocked,
    /// An interruption left a state the recorded evidence cannot prove.
    Uncertain,
}

/// Where one kept-View link of an archived file stands (STO-FR-07).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ArchiveReferenceState {
    /// Repointed to the archive copy and recorded.
    Completed,
    /// Its file has no outcome yet; the link still reads the source.
    Pending,
    /// Its file settled without this link repointed; the link reads the
    /// source, which stays.
    Blocked,
    /// Its file settled uncertain; where the link reads is not proven.
    Uncertain,
}

/// One kept-View link of an archived file and where it stands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveReference {
    pub link: KeptViewLink,
    pub state: ArchiveReferenceState,
}

/// One file of a running or settled archive.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveMove {
    pub seq: u32,
    pub session_id: Uuid,
    pub file: ArchiveFile,
    /// The catalog record names the archive copy.
    pub repointed: bool,
    pub outcome: Option<ArchiveMoveOutcome>,
    pub reason: Option<ItemReason>,
    /// The verified-transfer journal phase; `Settled` once it has an outcome.
    pub phase: ItemPhase,
    /// The journal item's revision; [`ArchiveRetryRequest`] echoes it.
    pub item_revision: Revision,
    /// The destination re-read matched the source snapshot at some point,
    /// as the journal recorded it.
    pub destination_verified: bool,
    /// Each kept-View link that read this file when the archive was confirmed.
    pub references: Vec<ArchiveReference>,
    /// Retry is offered: [`ArchiveRetryRequest`] for this file would be
    /// accepted (the backend's own rule, `ArchiveRun::retryable`).
    pub retryable: bool,
}

/// Retry one settled archive file from its recorded journal work (STO-FR-08).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveRetryRequest {
    pub storage_operation_id: Uuid,
    pub seq: u32,
    /// [`ArchiveMove::item_revision`] as the user saw it.
    pub item_revision: Revision,
}

/// An archive's durable progress.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ArchiveProgress {
    /// The verified-transfer journal operation.
    pub storage_operation_id: Uuid,
    pub project_id: Option<Uuid>,
    pub settled: bool,
    pub moves: Vec<ArchiveMove>,
    /// The kept-View links repointed so far.
    pub repointed_links: Vec<KeptViewLink>,
    /// The bytes retiring every file's source would free.
    pub expected_reclaim_bytes: u64,
    /// The bytes of the sources the journal recorded moved to the OS Trash.
    /// They still take space on their volume until the Trash is emptied.
    pub trashed_bytes: u64,
    /// The bytes the archive measurably freed; `None` while unmeasured,
    /// since a source in the OS Trash frees nothing yet.
    pub observed_reclaim_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CloseReport {
    /// Closing while the archive runs or was interrupted, then Archived, or
    /// Closed when nothing was archived.
    pub lifecycle: ProjectLifecycle,
    pub snapshot: ClosedSnapshot,
    pub archive: Option<ArchiveProgress>,
}

// ── Duplicate ────────────────────────────────────────────────────────────────

/// Duplicate…: the new Project's name and what the user kept ticked
/// (PRJ-FR-30). Subjects and rigs always come along; sessions bring their
/// groups and overrides; nothing links back to the original.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DuplicateRequest {
    pub project_id: Uuid,
    pub name: String,
    pub sessions: Vec<Uuid>,
    pub goals: bool,
    pub notes: bool,
    pub settings: bool,
}

// ── Library clean-ups (STO-FR-18) ────────────────────────────────────────────

/// The library's two clean-ups outside any Project: Unusable frames and
/// extra byte-identical copies, as they open (STO-FR-18, D-W156).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibraryCleanupReview {
    /// Names the review; the confirmation echoes it.
    pub digest: String,
    /// `RejectedFrames` then `DuplicateCopies`. Nothing is preselected.
    pub groups: Vec<TrashGroupOffer>,
}

/// One ticked item: a rejected frame's or an extra copy's
/// `TrashCandidate::id` in its row. The row keeps a frame's key apart from a
/// copy's id.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibraryCleanupPick {
    pub group: TrashGroup,
    pub id: Uuid,
}

/// The items the user ticked in a review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibraryCleanupRequest {
    pub digest: String,
    pub selected: Vec<LibraryCleanupPick>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibraryCleanupReport {
    /// The files that reached the OS Trash.
    pub moved: Vec<NativePath>,
    /// Every approved item that stayed, with its reason. Nothing of it moved.
    pub refused: Vec<TrashRefusal>,
    /// The copies of Unusable frames that stayed while other copies of the
    /// same frame moved, each with the frame's id and its reason: the OS
    /// Trash takes one file at a time, so a frame is never moved atomically.
    pub partial: Vec<TrashRefusal>,
    /// Items whose recorded state cannot prove where the file is: it may be
    /// in place or already in the OS Trash, or it could not be put back, and
    /// the reason's detail names where it was last known. The clean-up
    /// stopped at the first put-back that failed.
    pub uncertain: Vec<TrashRefusal>,
    /// Copies that reached the OS Trash but whose reviewed record the
    /// catalog refused to mark Trashed, with its reason; a rescan settles them.
    pub unrecorded: Vec<TrashRefusal>,
}
