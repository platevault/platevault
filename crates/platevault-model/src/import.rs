// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import (spec 071 STO-IMP-FR-01..06 and STO-IMP-FR-08, LIB-FR-16): saved
//! sources, the templated preview with its holds, duplicates and collisions,
//! and the per-item outcome of a verified Copy or Move.
//!
//! A preview is durable: every source file is recorded with its settle
//! observation, its reviewed evidence (no-follow fingerprint and SHA-256) once
//! it settled, and its header metadata, so the user's choices, a recheck and
//! the execution all decide from the same recorded evidence.

use serde::{Deserialize, Serialize};
use time::Date;
use uuid::Uuid;

use crate::{
    Availability, Camera, CameraResolution, CaptureKey, CaptureMetadata, DeclineOrigin,
    EntryEvidence, FileIdentity, FramingMargins, InputKind, ItemReason, LibraryErrorCode,
    LocationRole, MatchCaution, NamingFallback, NamingFrameType, NativePath,
    ObservationFingerprint, PinState, Revision, SplitLimits,
};

/// A source folder saved under a name, for Import new.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SavedSource {
    pub id: Uuid,
    pub name: String,
    /// Absolute path of a folder the OS has mounted; the app mounts nothing.
    pub path: NativePath,
    /// When an import from this source last settled.
    pub last_imported_at: Option<String>,
    pub created_at: String,
}

/// A saved source with whether its folder can be read now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SavedSourceView {
    #[serde(flatten)]
    pub source: SavedSource,
    /// `Offline` while the folder (an unmounted share or card) is absent.
    pub availability: Availability,
}

/// What a preview reads: a saved source (Import new) or any mounted folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportSourceSpec {
    Saved { id: Uuid },
    Folder { path: NativePath },
}

/// Copy keeps every source; Move sends each re-verified source to the OS Trash.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportMode {
    Copy,
    Move,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportState {
    /// Previewed; nothing has been written.
    Previewed,
    /// Started; approved items are being transferred and indexed.
    Running,
    /// The source (or a destination) went away; verified items keep their
    /// state and the rest stay pending until Retry.
    Interrupted,
    /// Every approved item has an outcome.
    Settled,
}

/// Where an item stands, from the preview through execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportItemPhase {
    /// Routed; starting the import approves it.
    Ready,
    /// No frame type: held until the user sets one; never imported untyped.
    Unclassified,
    /// Size or modification time still changing: held until both stay
    /// unchanged across consecutive checks.
    Settling,
    /// Skipped: its SHA-256 matches a frame already in the library, an
    /// earlier file of this import or one imported from this source.
    Duplicate,
    /// Held: the named block must be resolved first.
    Blocked,
    /// Left out by the user.
    Excluded,
    /// Approved; its verified transfer has not finished.
    Pending,
    /// Move only: the destination verified; the source awaits its re-verified
    /// move to the OS Trash.
    Landed,
    /// The destination verified; the source is untouched.
    Copied,
    /// The destination verified and the re-verified source went to the OS Trash.
    Moved,
    /// The destination verified; the source stayed (no OS Trash, immediate
    /// deletion, or a source or destination that failed its re-verification).
    SourceKept,
    /// Not imported; the reason names why.
    Failed,
    /// An interruption left a state the recorded evidence cannot prove.
    Uncertain,
}

impl ImportItemPhase {
    /// The destination holds a verified copy of the source snapshot.
    #[must_use]
    pub const fn imported(self) -> bool {
        matches!(self, Self::Landed | Self::Copied | Self::Moved | Self::SourceKept)
    }
}

/// What a skipped duplicate matches.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportDuplicate {
    /// A frame already indexed in the library.
    IndexedFrame { asset_id: Uuid },
    /// An earlier file of this import; only the first copy is imported.
    SameImport { seq: u32, source_path: NativePath },
    /// A frame imported earlier from this saved source.
    SameSource { operation_id: Uuid },
    /// The templated destination already holds these exact bytes.
    AtDestination { path: NativePath },
}

/// Why a preview item is held.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportBlock {
    /// No active location has the role; register one (LIB-FR-01).
    MissingRole { role: LocationRole },
    /// Several locations have the role; the user chooses one for the import.
    LocationNotChosen { role: LocationRole },
    /// The chosen location cannot take files.
    DestinationUnwritable { location_id: Uuid, detail: String },
    /// The templated destination holds different bytes; nothing is overwritten.
    Collision { path: NativePath },
    /// An earlier item of this import routes to the same destination.
    CollidesWithItem { seq: u32 },
    /// The naming template refused the item's metadata.
    Naming { detail: String },
    /// The file's header or bytes could not be read.
    Unreadable { detail: String },
    /// The file is no longer in the source.
    SourceMissing,
    /// A library frame may hold these bytes but could not be hashed to prove it.
    DuplicateUnproven { asset_id: Uuid, detail: String },
    /// The file was left out and has changed since: left out again or taken
    /// in, it is answered for the file as it is now.
    ChangedSinceLeftOut,
}

/// A light's confirmed rig, named in the preview.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportRig {
    pub equipment_id: Uuid,
    pub name: String,
    /// The rig version the light's night reads, as routing resolved it.
    /// Start freezes it: matching after Start reads this version, whatever
    /// versions are added since. `None` on records written before it.
    #[serde(default)]
    pub version_id: Option<Uuid>,
}

/// A FILTER value no filter on the light's confirmed rig matches: the
/// "Add {value} to {rig}" prompt of PLAN-EQ-FR-04. It holds nothing back.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UnknownFilter {
    pub equipment_id: Uuid,
    pub rig_name: String,
    pub value: String,
}

/// One source file of an import.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportItem {
    pub seq: u32,
    /// Absolute path of the source file.
    pub source_path: NativePath,
    /// The same path below the source folder.
    pub relative_path: NativePath,
    pub size_bytes: u64,
    /// SHA-256 of the settled source snapshot.
    pub sha256: Option<String>,
    /// The header IMAGETYP as read.
    pub image_type: Option<String>,
    /// The frame type the header gives; `None` is Unclassified.
    pub classification: Option<NamingFrameType>,
    /// The frame type the user set; it overrides the header.
    pub user_type: Option<NamingFrameType>,
    /// The framing label a merge in import review gave the light: lights with
    /// one label form one session. Indexing records it as the frame's
    /// [`crate::FRAMING_LABEL_FIELD`] correction (LIB-FR-24, D-W107).
    #[serde(default)]
    pub framing_label: Option<String>,
    /// The Target the user chose for the light's session in import review;
    /// `None` keeps the one its pointing matches (D-W129).
    #[serde(default)]
    pub target_choice: Option<ImportTargetChoice>,
    /// What the user chose in import review for each calibration kind of
    /// the light's session (LIB-FR-24); a kind not listed is left to
    /// matching.
    #[serde(default)]
    pub calibration_choice: Vec<ImportKindChoice>,
    /// The library sessions the user ticked to repin to the raw set this
    /// calibration frame forms: an "Also use for" or "Better for" opt-in
    /// (LIB-FR-25, LIB-FR-29), each with the state the user reviewed.
    #[serde(default)]
    pub repin_opt_ins: Vec<ImportRepinOptIn>,
    /// The answers about this item the catalog refused to write.
    #[serde(default)]
    pub answer_refusals: Vec<ImportAnswerRefusal>,
    /// The Target the light's session files under, as its route named
    /// `{target}` from it; `None` is Unclassified. Never OBJECT.
    #[serde(default)]
    pub target_id: Option<Uuid>,
    /// The camera the user chose for a dark or bias whose header model names
    /// several cameras of the rigs (LIB-FR-26, D-W104). Indexing confirms it
    /// on the session the frame forms.
    #[serde(default)]
    pub camera_choice: Option<Uuid>,
    /// The "which camera?" question import review asks for such a frame;
    /// `None` when its model names one camera, none, or it isn't a dark or
    /// bias.
    #[serde(default)]
    pub camera: Option<ImportCameraQuestion>,
    pub excluded: bool,
    pub role: Option<LocationRole>,
    pub destination_location_id: Option<Uuid>,
    /// Below the destination location: the templated folder and the source's
    /// own basename.
    pub destination_path: Option<NativePath>,
    /// Template tokens that resolved to their fallback.
    pub fallbacks: Vec<NamingFallback>,
    /// Template tokens left out of `destination_path` for having no value, in
    /// template order (STO-IMP-FR-07). Empty on records written before it.
    #[serde(default)]
    pub omitted: Vec<String>,
    pub rig: Option<ImportRig>,
    pub unknown_filter: Option<UnknownFilter>,
    pub phase: ImportItemPhase,
    pub duplicate: Option<ImportDuplicate>,
    pub block: Option<ImportBlock>,
    /// Custody reason of a failed, kept or uncertain transfer.
    pub reason: Option<ItemReason>,
    /// The destination holds a verified copy.
    pub landed: bool,
    /// The landed copy is indexed in the library (LIB-FR-16).
    pub indexed: bool,
}

impl ImportItem {
    /// The frame type the item imports as: the user's, else the header's.
    #[must_use]
    pub fn frame_type(&self) -> Option<NamingFrameType> {
        self.user_type.or(self.classification)
    }
}

/// The Target a user chose for a session in import review (D-W129): one to
/// file it under, or Unclassified.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportTargetChoice {
    Unclassified,
    Target { target_id: Uuid },
}

/// What the user chose for one calibration kind of a new light session in
/// import review (LIB-FR-24): confirm its suggestion, set it to No, or leave
/// it for later, when the session waits in "Needs calibration".
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportCalibrationChoice {
    Accept,
    No,
    Later,
}

/// One kind's choice, as a light records it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportKindChoice {
    pub kind: InputKind,
    pub choice: ImportCalibrationChoice,
    /// The input review showed when the user chose Accept: Start confirms
    /// only a suggestion of this input, never one that replaced it.
    #[serde(default)]
    pub reviewed: Option<ImportCalibrationInput>,
}

/// One decision of import review: what it decides about the item it is
/// recorded on (LIB-FR-24, STO-IMP-FR-03).
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ImportDecisionKind {
    /// The frame type the user set (`ImportItem::user_type`).
    FrameType,
    /// Leave out (`ImportItem::excluded`).
    LeaveOut,
    /// A merge (`ImportItem::framing_label`).
    Merge,
    /// The camera of a dark or bias (`ImportItem::camera_choice`).
    Camera,
    /// The session's Target (`ImportItem::target_choice`).
    Target,
    /// One calibration kind's answer (`ImportItem::calibration_choice`).
    Calibration { input: InputKind },
    /// An "Also use for" or "Better for" opt-in (`ImportItem::repin_opt_ins`).
    Repin { session_id: Uuid },
}

/// The digest of a decision's exact subject as the user decided it: the
/// decision's value, its subject's members (seq and content SHA-256 each),
/// and its rig versions, saved-Target generation or calibration input where
/// they apply. A decision applies only while its subject still has this
/// digest; the empty binding of a record from before never applies.
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DecisionBinding(String);

impl DecisionBinding {
    /// The binding of a SHA-256 digest.
    #[must_use]
    pub fn from_sha256(digest: &[u8]) -> Self {
        use std::fmt::Write;
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        Self(hex)
    }
}

/// A decision of import review with the binding it was made with. Every
/// decision an item holds has one; one without it is never applied.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDecision {
    pub kind: ImportDecisionKind,
    pub binding: DecisionBinding,
}

/// A library session ticked to repin, with the kind's state the user
/// reviewed: a change to that state since leaves the session as it is.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportRepinOptIn {
    pub session_id: Uuid,
    pub reviewed: PinState,
}

/// The calibration a new light session's kind will use: a library input, or
/// a raw set this import brings in (its `items`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportCalibrationInput {
    /// The library input's id; `None` for a raw set of this import.
    pub input_id: Option<Uuid>,
    /// The import's items forming it; empty for a library input.
    pub items: Vec<u32>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "crate::iso_date::option")]
    pub captured: Option<Date>,
    /// The library input's revision the review showed (a raw set's
    /// grouping revision); `None` for a raw set of this import. Start is a
    /// `Conflict` once the input moved on, and execution confirms only it.
    #[serde(default)]
    pub revision: Option<Revision>,
}

/// How one kind of a new light session reads in import review (LIB-FR-24).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportKindState {
    /// Pinned automatically once imported.
    Pinned { input: ImportCalibrationInput },
    /// Suggested for the user to confirm, with why it is not pinned.
    Suggested { input: ImportCalibrationInput, cautions: Vec<MatchCaution> },
    /// Nothing matches: add calibration files, choose No, or leave it.
    NotFound,
    /// No by a camera's "Don't use" setting.
    Declined { origin: DeclineOrigin },
}

/// One calibration kind of a new light session in import review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportKindReview {
    pub kind: InputKind,
    pub state: ImportKindState,
    /// The user's answer; `None` leaves the kind to matching.
    pub choice: Option<ImportCalibrationChoice>,
}

/// A library session an incoming raw set is offered to, as "Ha · 12 Oct".
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportReceiver {
    pub session_id: Uuid,
    pub filter: Option<String>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "crate::iso_date::option")]
    pub night: Option<Date>,
}

/// What one raw set this import brings in will calibrate (LIB-FR-25,
/// LIB-FR-29): the waiting library sessions it will pin and those it only
/// suggests itself to, and the unticked opt-ins to repin sessions set to No
/// or pinned to a strictly worse match. A pin never changes silently.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportReceiving {
    pub kind: InputKind,
    /// The items forming the raw set; the first stands for it in an opt-in.
    pub items: Vec<u32>,
    /// "Used for: …".
    pub used_for: Vec<ImportReceiver>,
    /// Matches outside the window or with unknown rotation.
    pub suggested_for: Vec<ImportReceiver>,
    /// "Also use for these sessions", unticked unless opted in.
    pub also_use_for: Vec<ImportReceiver>,
    /// "Better for: …", unticked unless opted in.
    pub better_for: Vec<ImportReceiver>,
    /// The sessions the user ticked.
    pub opted_in: Vec<Uuid>,
}

/// Which of several cameras of one model a dark or bias was taken with
/// (LIB-AC-28). Nothing is preselected; unanswered, the frames match by
/// model, which several cameras of it leave ambiguous.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportCameraQuestion {
    /// The camera model the header names.
    pub model: String,
    /// The cameras of that model, in id order. Empty when no camera of the
    /// rigs matches any more: the user adds a matching camera and rechecks,
    /// or excludes the file.
    pub choices: Vec<ImportCameraOption>,
    /// The camera the user chose, while it is still one of `choices`.
    pub chosen: Option<Uuid>,
}

/// A camera import review offers, named by its alias.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportCameraOption {
    pub camera_id: Uuid,
    /// The camera's alias, else its model.
    pub name: String,
}

/// Whether a frame needs a camera answer, judged against the rigs' cameras
/// now (LIB-FR-26, LIB-AC-28). Recheck, the import view and Start all read
/// it from [`camera_choice_state`], so they never disagree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CameraChoiceState {
    /// Not a dark or bias, or no header model: it matches by model and
    /// never blocks. A stale answer is ignored.
    NotNeeded,
    /// No answer and exactly one camera of its model: that camera, without
    /// asking. Start records it and the session check uses it.
    Resolved { camera_id: Uuid },
    /// The answer is one of the cameras its model names now.
    Valid { camera_id: Uuid, candidates: Vec<Uuid> },
    /// Several cameras of its model and no answer, or an answer that is no
    /// longer one of them (deleted, or its model edited). `candidates` may be
    /// empty. Start refuses it until answered or excluded.
    NeedsAnswer { candidates: Vec<Uuid> },
}

/// The camera answer `record` needs against the current `cameras`: the
/// candidates are recomputed from the header model each time, and a saved
/// answer counts only while it is still one of them.
#[must_use]
pub fn camera_choice_state(record: &ImportItemRecord, cameras: &[Camera]) -> CameraChoiceState {
    let asked = matches!(
        record.item.frame_type(),
        Some(
            NamingFrameType::Dark
                | NamingFrameType::Bias
                | NamingFrameType::MasterDark
                | NamingFrameType::MasterBias
        )
    );
    let model = record.metadata.as_ref().and_then(|metadata| metadata.camera.as_deref());
    let Some(model) = model.map(str::trim).filter(|model| asked && !model.is_empty()) else {
        return CameraChoiceState::NotNeeded;
    };
    let candidates = match Camera::resolve_model(cameras, model) {
        CameraResolution::Unknown => Vec::new(),
        CameraResolution::Model { camera_id } => vec![camera_id],
        CameraResolution::Choose { camera_ids } => camera_ids,
    };
    match record.item.camera_choice {
        Some(camera_id) if candidates.contains(&camera_id) => {
            CameraChoiceState::Valid { camera_id, candidates }
        }
        Some(_) => CameraChoiceState::NeedsAnswer { candidates },
        None => match candidates.as_slice() {
            [] => CameraChoiceState::NotNeeded,
            [camera_id] => CameraChoiceState::Resolved { camera_id: *camera_id },
            _ => CameraChoiceState::NeedsAnswer { candidates },
        },
    }
}

impl CameraChoiceState {
    /// The camera this state settles on, if any: the valid answer, or the
    /// one camera of the model.
    #[must_use]
    pub fn camera_id(&self) -> Option<Uuid> {
        match self {
            Self::Valid { camera_id, .. } | Self::Resolved { camera_id } => Some(*camera_id),
            Self::NotNeeded | Self::NeedsAnswer { .. } => None,
        }
    }
}

/// The "which camera?" question import review shows for `record`, from
/// [`camera_choice_state`] against the current `cameras` (LIB-AC-28): the
/// model's cameras, with the answer while it is still one of them. A frame
/// that needs an answer is asked even with no matching camera left. With
/// `settled`, a frame of one matching camera gets a one-choice question
/// naming it as chosen: Start records that, so Copy and Move index on the
/// camera Start checked, not on a later state.
#[must_use]
pub fn camera_question(
    record: &ImportItemRecord,
    cameras: &[Camera],
    settled: bool,
) -> Option<ImportCameraQuestion> {
    let (candidates, chosen) = match camera_choice_state(record, cameras) {
        CameraChoiceState::Resolved { camera_id } if settled => (vec![camera_id], Some(camera_id)),
        CameraChoiceState::NotNeeded | CameraChoiceState::Resolved { .. } => return None,
        CameraChoiceState::Valid { camera_id, candidates } => (candidates, Some(camera_id)),
        CameraChoiceState::NeedsAnswer { candidates } => (candidates, None),
    };
    let model = record
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.camera.as_deref())
        .map(str::trim)
        .filter(|model| !model.is_empty())?
        .to_owned();
    let choices = candidates
        .iter()
        .filter_map(|id| cameras.iter().find(|camera| camera.id == *id))
        .map(|camera| ImportCameraOption {
            camera_id: camera.id,
            name: camera.alias.clone().unwrap_or_else(|| camera.model.clone()),
        })
        .collect();
    Some(ImportCameraQuestion { model, choices, chosen })
}

/// One file's hash kept during an Import preview or recheck, the
/// `import_hashing` event payload (STO-IMP-FR-06). Counts are of this pass, so
/// a lost event loses no total. A file whose evidence an earlier pass kept is
/// not hashed again unless its stats changed or the source was seen gone
/// since: then it is read again after the remount.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportHashProgress {
    /// The import being rechecked; `None` for a new preview, which has no
    /// record yet.
    pub import_id: Option<Uuid>,
    /// The source file just hashed.
    pub path: NativePath,
    /// Files hashed so far in this pass, this one included.
    pub hashed: u32,
    /// Files this pass may hash, counted when it starts; it never grows.
    pub total: u32,
    /// Bytes hashed so far in this pass.
    pub hashed_bytes: u64,
    /// Bytes of the files counted in `total`.
    pub total_bytes: u64,
}

/// The last settle check of a source file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettleObservation {
    pub fingerprint: ObservationFingerprint,
    /// Milliseconds since the Unix epoch when the fingerprint was taken.
    pub checked_at_ms: i64,
}

/// The storage journal item carrying an import item's current transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageRef {
    pub operation_id: Uuid,
    pub seq: u32,
}

/// An import item with the recorded evidence it is routed and executed from.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportItemRecord {
    pub item: ImportItem,
    pub observation: Option<SettleObservation>,
    /// Reviewed no-follow fingerprint and SHA-256 of the settled snapshot.
    pub evidence: Option<EntryEvidence>,
    pub metadata: Option<CaptureMetadata>,
    pub storage: Option<StorageRef>,
    /// Identity of the copy the transfer wrote, once it landed.
    pub written: Option<FileIdentity>,
    /// The catalog asset indexing found the landed copy as. Adoption and a
    /// raw set's derived camera key the camera chosen in review by it: a
    /// verified remap keeps the asset, while another scanned copy of the
    /// bytes is another asset.
    #[serde(default)]
    pub indexed_asset: Option<Uuid>,
    /// The availability epoch of the source this evidence was read or last
    /// confirmed under (STO-IMP-FR-06, [`SourceEpoch`]). The evidence stands
    /// while that epoch is current and the source is there. After the epoch
    /// moved, matching stats stand in for a read only with an unmoved
    /// [`Self::change_ns`]; a Check again then confirms it in the new epoch.
    #[serde(default)]
    pub read_epoch: Option<u64>,
    /// The file's change time when this evidence was read, in nanoseconds,
    /// where its volume keeps one across a remount (STO-IMP-FR-06, plan
    /// task 5): equal, with the stats, it shows a finished digest still
    /// stands after the source went away and came back. `None` where the
    /// volume keeps none; such a digest is read again after a loss.
    #[serde(default)]
    pub change_ns: Option<i64>,
    /// For a frame of a folder added to the import: that folder as the user
    /// approved it, so Start, transfer and retirement hold it to the same
    /// identity as the source. `None` for the source's own frames.
    #[serde(default)]
    pub added_root: Option<ImportRoot>,
    /// The binding of each decision the item holds (`ImportItem`'s
    /// `user_type`, `excluded`, `framing_label`, `camera_choice`,
    /// `target_choice`, `calibration_choice` and `repin_opt_ins`).
    #[serde(default)]
    pub decisions: Vec<ImportDecision>,
    /// The binding of the light's session as the preview's revision showed
    /// it: an edit against that revision is refused once the session's
    /// binding is another, so an answer is never given for lights the user
    /// did not see.
    #[serde(default)]
    pub shown: Option<DecisionBinding>,
    /// Each library session a repin opt-in of this item reaches, and each
    /// library raw set an Accept of this item reviewed, as Start froze it:
    /// the members (and a receiver's calibration generation) the review
    /// showed. Execution writes the repin or the confirmation only while the
    /// session and the raw set are as frozen.
    #[serde(default)]
    pub frozen: Vec<FrozenSession>,
    /// Each decision execution did not apply because its library session
    /// was no longer the one the review showed (its members or generation):
    /// left untouched, never settled as applied.
    #[serde(default)]
    pub unapplied: Vec<ImportDecisionKind>,
    /// Execution settled this item's decisions: each applied or recorded in
    /// `unapplied`. An indexed item without it is replayed by Retry.
    #[serde(default)]
    pub decided: bool,
}

/// A library session as an import's Start froze it: the members and the
/// calibration generation the review showed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenSession {
    pub session_id: Uuid,
    pub generation: Revision,
    pub members: std::collections::BTreeSet<Uuid>,
}

/// A folder an import reads from, with the identity it must still have.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRoot {
    pub path: NativePath,
    pub identity: FileIdentity,
}

/// How often the folder at an import source path was seen to change
/// (STO-IMP-FR-06): the epoch moves each time an observation finds it gone,
/// or back after that, or a path leaves it for another folder. Every preview
/// of the folder, through any spelling, shares it.
///
/// The availability model:
///
/// - **Root identity.** An epoch belongs to a folder, not to a path. A path
///   is keyed by its components, so `card`, `card/` and `share/./card` are
///   one path and `card`, `cardx` two; every path seen at a folder (matched
///   by identity: a link, a folded case) keeps that folder while it is
///   gone, so a loss seen through one spelling, the first or any later one,
///   moves the epoch every other spelling reads. Epoch values come from one
///   counter and are never reused.
/// - **Observation.** A look at the folder and its record are two steps. A
///   look is recorded, then the folder is looked at again; the epoch handed
///   back is the one a look taken after its record agreed with, and what the
///   user is shown (a preview's or a saved source's availability) is that
///   same look. Every call that answers `SourceUnavailable`, a root that
///   cannot be listed included, records the loss before it returns; any
///   other failed call looks at the source first.
/// - **Probe window.** A pass reads files between a confirmed look at its
///   start and one at its end. Each digest is tagged with the epoch at the
///   start; a pass whose end epoch differs reads again.
/// - **Invariant.** A digest is shown only while its tag is the current epoch
///   and the folder was there at the last look. The catalog write that keeps
///   it compares the epoch in the same transaction (the CAS), so a loss
///   recorded at any time before that write refuses it.
/// - **Reuse.** Check again confirms a finished digest in the current epoch
///   without reading the file when its stats and its change time are as
///   read (plan task 5, LIB-FR-19), and reads it otherwise. Where the volume
///   keeps no change time, a digest read under another epoch is read again.
/// - **Limit.** A loss and return that both fall between two looks, with the
///   folder's identity unchanged, is not seen; where the volume keeps no
///   change time, a write keeping size and mtime is then not seen either,
///   and execution re-verifies (STO-AC-15).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEpoch {
    pub epoch: u64,
    /// Whether the latest observation found a folder there.
    pub available: bool,
}

impl SourceEpoch {
    /// Whether evidence read under `read_epoch` still stands.
    #[must_use]
    pub fn admits(self, read_epoch: Option<u64>) -> bool {
        self.available && read_epoch == Some(self.epoch)
    }
}

/// The location chosen for a role that has several.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportChoice {
    pub role: LocationRole,
    pub location_id: Uuid,
}

/// A recorded import operation and its items.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    pub id: Uuid,
    pub source_id: Option<Uuid>,
    pub source_path: NativePath,
    /// The source folder as the preview observed it: its volume and, where
    /// the volume's IDs are stable, its folder ID. Another folder at the path,
    /// or the mount point an unmounted share left, is not this source.
    pub source_identity: FileIdentity,
    pub mode: Option<ImportMode>,
    pub state: ImportState,
    pub choices: Vec<ImportChoice>,
    /// The import's own centre and rotation limits; `None` splits with the
    /// Settings default (CF2).
    pub split_override: Option<SplitLimits>,
    /// The margins Start recorded: the Settings default with the import's
    /// own split limits, as they were when it started (LIB-FR-24). Execution,
    /// Retry and every later view split with them. `None` while a preview,
    /// and for an import started before they were recorded.
    #[serde(default)]
    pub started_margins: Option<FramingMargins>,
    pub revision: Revision,
    pub items: Vec<ImportItemRecord>,
    /// Every answer the user gave in review, oldest first (LIB-FR-24). The
    /// items' `calibration_choice` and `repin_opt_ins` are read from it.
    pub answers: Vec<ImportAnswerRecord>,
    pub created_at: String,
    pub updated_at: String,
    pub settled_at: Option<String>,
}

/// One answer the user gave in review, as the catalog keeps it: appended,
/// never changed or removed (LIB-FR-24). A later answer to the same question
/// is a new record with a higher `seq`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAnswerRecord {
    pub seq: u64,
    /// The frames the answer is about, by item `seq`: the lights of the
    /// session for a calibration answer, the calibration set for a repin.
    pub items: Vec<u32>,
    pub answer: ImportAnswer,
}

/// What one review answer said.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ImportAnswer {
    /// The answer for `kind` of the light session the items form; `None`
    /// takes it back.
    Calibration { kind: InputKind, given: Option<ImportKindChoice> },
    /// Whether library session `session_id` takes the calibration set the
    /// items form; `None` unticks it.
    Repin { session_id: Uuid, given: Option<ImportRepinOptIn> },
}

impl ImportAnswer {
    /// Two answers to the same question replace one another.
    #[must_use]
    pub fn same_question(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Calibration { kind: a, .. }, Self::Calibration { kind: b, .. }) => a == b,
            (Self::Repin { session_id: a, .. }, Self::Repin { session_id: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// What became of one answer on one library session, kept as a durable fact.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ImportAnswerOutcome {
    /// Written, or the session already read so.
    Applied,
    /// A later answer, or a change since review, decides the session.
    Superseded,
    /// The catalog refused the write for what it is: a Retry of the answer
    /// tries it again.
    Refused,
}

impl ImportAnswerOutcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Superseded => "superseded",
            Self::Refused => "refused",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Applied, Self::Superseded, Self::Refused]
            .into_iter()
            .find(|outcome| outcome.as_str() == text)
    }
}

/// A review answer the catalog refused to write on a library session: the
/// import settled, and Retry of this answer alone tries it again.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportAnswerRefusal {
    /// The answer, by its seq.
    pub answer_seq: u64,
    pub session_id: Uuid,
    /// The calibration kind the answer was about; `None` for a repin.
    pub kind: Option<InputKind>,
    /// The refusal's typed reason.
    pub code: LibraryErrorCode,
    pub reason: String,
    /// The answer is still the target of the session's kind, so Retry of it
    /// can still change the session; any other refusal is history.
    pub retry: bool,
}

/// A new preview to record.
#[derive(Clone, Debug)]
pub struct ImportDraft {
    pub source_id: Option<Uuid>,
    pub source_path: NativePath,
    pub source_identity: FileIdentity,
    pub items: Vec<ImportItemRecord>,
}

/// Whether a destination folder can take new files, checked without writing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Writability {
    Writable,
    NotWritable {
        detail: String,
    },
    /// No check that writes nothing could answer: the platform has none, or
    /// the Windows access check failed for a reason other than a refusal. A
    /// failed write still blocks only its item.
    Unknown {
        detail: String,
    },
}

/// One location an import may write to, with what the import puts there.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportDestination {
    pub role: LocationRole,
    pub location_id: Uuid,
    pub name: String,
    pub path: NativePath,
    /// The location this import writes the role's items to.
    pub chosen: bool,
    /// Ready (or, once started, approved) items routed here and their bytes.
    pub items: u64,
    pub bytes: u64,
    /// Free bytes on the location's volume; `None` when it cannot be read.
    pub free_bytes: Option<u64>,
    pub writability: Writability,
}

/// Exact per-item counts of an import (STO-IMP-FR-06).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportSummary {
    pub ready: u64,
    /// Destinations that hold a verified copy.
    pub imported: u64,
    pub duplicates: u64,
    pub unclassified: u64,
    pub settling: u64,
    pub blocked: u64,
    pub excluded: u64,
    /// Approved items still waiting for their transfer or source retirement.
    pub pending: u64,
    pub failed: u64,
    /// Items whose destination or source failed its verification.
    pub failed_verification: u64,
    /// Move sources sent to the OS Trash.
    pub sources_trashed: u64,
    /// Move sources kept beside their verified copy.
    pub sources_kept: u64,
    pub uncertain: u64,
}

impl ImportSummary {
    /// Some approved item didn't come across as reviewed: it Failed, stayed
    /// Uncertain, or failed verification (a Failed item, or a kept source
    /// whose source or kept copy didn't verify). The run page reads such a
    /// settled import as partial, and the import list as Failed or Partial.
    #[must_use]
    pub const fn falls_short(&self) -> bool {
        self.failed > 0 || self.failed_verification > 0 || self.uncertain > 0
    }
}

/// Where a started import stands, as its list reads it. A settled import
/// falls short when an item Failed, stayed Uncertain, or kept its source
/// because the source or its kept copy failed verification (the run page's
/// partial rule, [`ImportSummary::falls_short`]). It is then Failed when
/// nothing came across and Partial when something did, otherwise Settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportListState {
    Running,
    Interrupted,
    Failed,
    Partial,
    Settled,
}

/// One started import with its durable state and exact counts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportListEntry {
    pub id: Uuid,
    pub source_path: NativePath,
    pub state: ImportListState,
    pub summary: ImportSummary,
    pub updated_at: String,
}

/// One session the import's lights form at intake, as import review shows it
/// before the import is confirmed (LIB-FR-04, LIB-FR-24, D-W107): a night's
/// lights of one capture key split by framing, merged or re-split by the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportSession {
    pub key: CaptureKey,
    /// The items, in capture order; the first stands for the session in a
    /// merge or re-split.
    pub items: Vec<u32>,
    /// 1 for the night's first framing of the key, 2 for "framing 2", and so
    /// on; `None` for lights without pointing, which stay in one session.
    pub framing: Option<u32>,
    /// The user merged it: its items carry one framing label.
    pub merged: bool,
    /// What a default name shows: OBJECT, FILTER, the exposure and the night
    /// of its first item. OBJECT is only a hint: it never chooses or names
    /// the session's Target (D-W129, J31 S3).
    pub object: Option<String>,
    pub filter: Option<String>,
    pub exposure_seconds: Option<f64>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "crate::iso_date::option")]
    pub night: Option<Date>,
    /// The Target the session files under: the user's choice, else the one
    /// Target its pointing matches; `None` is Unclassified, preselected when
    /// it has no pointing or no matching Target.
    pub target: Option<ImportSessionTarget>,
    /// The user chose `target` (or Unclassified) rather than its pointing.
    pub target_chosen: bool,
    /// When the session's pointing matches several Targets: the nearest to
    /// its field centre, offered for one choice. Unclassified stays
    /// preselected and nothing files under it until the user chooses it.
    pub recommended: Option<ImportSessionTarget>,
    /// Its darks, flats and bias (LIB-FR-24).
    #[serde(default)]
    pub calibration: Vec<ImportKindReview>,
}

/// A session's Target as import review names it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportSessionTarget {
    pub id: Uuid,
    /// What `{target}` names its folder with.
    pub designation: String,
    pub common_name: Option<String>,
}

/// An import as Import shows it: the preview before it starts, then its
/// progress and outcomes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportOperation {
    pub id: Uuid,
    pub source_id: Option<Uuid>,
    pub source_path: NativePath,
    /// `Offline` while the source folder is absent (an unmounted share).
    pub source_availability: Availability,
    pub mode: Option<ImportMode>,
    pub state: ImportState,
    /// Every user choice and recheck bumps it; Start approves exactly the
    /// items shown at this revision.
    pub revision: Revision,
    pub items: Vec<ImportItem>,
    pub destinations: Vec<ImportDestination>,
    pub summary: ImportSummary,
    /// The sessions the import's lights form; merge and re-split change them
    /// until the import starts.
    pub sessions: Vec<ImportSession>,
    /// What each raw set this import brings in will calibrate (LIB-FR-25,
    /// LIB-FR-29).
    #[serde(default)]
    pub receiving: Vec<ImportReceiving>,
    /// The centre and rotation limits the sessions split with: the import's
    /// own when `split_overridden`, else the Settings default (CF2).
    pub split_limits: SplitLimits,
    pub split_overridden: bool,
    pub created_at: String,
    pub updated_at: String,
    pub settled_at: Option<String>,
}

/// A capture application whose default folder layout Import recognises
/// on a removable device, so Import names the device by it (STO-IMP-FR-10).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CaptureLayout {
    /// ZWO ASIAIR: `Autorun/`, `Plan/` or `Live/` at the volume root, or in
    /// an `ASIAIR/` folder there.
    Asiair,
    /// N.I.N.A.: frame-type folders in capitals (`LIGHT/`, `FLAT/`, `DARK/`,
    /// `BIAS/`, `DARKFLAT/`), as its default `$$IMAGETYPE$$` path writes them.
    Nina,
    /// `SharpCap`: a `SharpCap Captures/` folder or `*.CameraSettings.txt`
    /// sidecars.
    #[serde(rename = "sharpcap")]
    SharpCap,
    /// Ekos in `KStars`: `*.esq` sequence or `*.esl` schedule files, or frame
    /// names such as `M31_Light_Ha_300_secs_2026-10-02T21-30-12_001.fits`.
    Ekos,
    /// Sequence Generator Pro: `*.sgf` sequence files.
    Sgp,
    /// Voyager: frame names such as `M31_LIGHT_Ha_300s_BIN1_-10C_….fit`.
    Voyager,
}

/// One marker of a capture layout that recognition found on a device; the
/// device's "How it was recognised" note names each one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LayoutMarker {
    /// ASIAIR's `Autorun/` folder.
    AutorunFolder,
    /// ASIAIR's `Plan/` folder.
    PlanFolder,
    /// ASIAIR's `Live/` folder.
    LiveFolder,
    /// N.I.N.A.'s `LIGHT/` folder.
    LightFolder,
    /// N.I.N.A.'s `FLAT/` folder.
    FlatFolder,
    /// N.I.N.A.'s `DARK/` folder.
    DarkFolder,
    /// N.I.N.A.'s `BIAS/` folder.
    BiasFolder,
    /// N.I.N.A.'s `DARKFLAT/` folder.
    DarkflatFolder,
    /// The `SharpCap Captures/` folder.
    SharpcapCapturesFolder,
    /// `SharpCap`'s `*.CameraSettings.txt` sidecars.
    CameraSettingsFiles,
    /// Ekos `*.esq` sequence files.
    EkosSequenceFiles,
    /// Ekos `*.esl` schedule files.
    EkosScheduleFiles,
    /// Ekos frame names (`…_Light_Ha_300_secs_…`).
    EkosFrameNames,
    /// SGP `*.sgf` sequence files.
    SgpSequenceFiles,
    /// Voyager frame names (`…_LIGHT_Ha_300s_BIN1_…`).
    VoyagerFrameNames,
}

impl LayoutMarker {
    /// The layout this marker belongs to.
    #[must_use]
    pub const fn layout(self) -> CaptureLayout {
        match self {
            Self::AutorunFolder | Self::PlanFolder | Self::LiveFolder => CaptureLayout::Asiair,
            Self::LightFolder
            | Self::FlatFolder
            | Self::DarkFolder
            | Self::BiasFolder
            | Self::DarkflatFolder => CaptureLayout::Nina,
            Self::SharpcapCapturesFolder | Self::CameraSettingsFiles => CaptureLayout::SharpCap,
            Self::EkosSequenceFiles | Self::EkosScheduleFiles | Self::EkosFrameNames => {
                CaptureLayout::Ekos
            }
            Self::SgpSequenceFiles => CaptureLayout::Sgp,
            Self::VoyagerFrameNames => CaptureLayout::Voyager,
        }
    }
}

/// How a removable device's layout was recognised.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LayoutRecognition {
    pub layout: CaptureLayout,
    /// Every marker of `layout` found on the device, in [`LayoutMarker`]
    /// order, such as `[autorun_folder, plan_folder]`; never empty.
    pub matched: Vec<LayoutMarker>,
}

/// A connected removable volume (USB or SD) that Import lists under
/// Removable devices without a folder pick (STO-IMP-FR-10).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RemovableDevice {
    /// The volume's mount point; preview it as `ImportSourceSpec::Folder`.
    pub root: NativePath,
    /// The volume's name: its mount folder (`Card-1`), or its drive (`E:`)
    /// on Windows.
    pub name: String,
    /// The recognised capture layout; absent (`null`) for a generic device.
    pub layout: Option<LayoutRecognition>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_and_block_fields_are_camel_case() {
        let id = Uuid::new_v4();
        let source_path = NativePath::UnixBytes(b"/Volumes/card/light_001.fits".to_vec());
        let duplicates = [
            (ImportDuplicate::IndexedFrame { asset_id: id }, "assetId"),
            (ImportDuplicate::SameImport { seq: 1, source_path }, "sourcePath"),
            (ImportDuplicate::SameSource { operation_id: id }, "operationId"),
        ];
        for (duplicate, field) in duplicates {
            let wire = serde_json::to_value(&duplicate).unwrap();
            assert!(wire.get(field).is_some(), "{wire}");
            assert_eq!(serde_json::from_value::<ImportDuplicate>(wire).unwrap(), duplicate);
        }
        let blocks = [
            (
                ImportBlock::DestinationUnwritable { location_id: id, detail: "x".into() },
                "locationId",
            ),
            (ImportBlock::DuplicateUnproven { asset_id: id, detail: "x".into() }, "assetId"),
        ];
        for (block, field) in blocks {
            let wire = serde_json::to_value(&block).unwrap();
            assert!(wire.get(field).is_some(), "{wire}");
            assert_eq!(serde_json::from_value::<ImportBlock>(wire).unwrap(), block);
        }
        let wire = serde_json::to_value(ImportDuplicate::IndexedFrame { asset_id: id }).unwrap();
        assert_eq!(wire["kind"], "indexed_frame", "variant tags stay snake_case");
    }

    #[test]
    fn capture_layouts_cross_the_wire_by_their_product_names() {
        let layouts = [
            (CaptureLayout::Asiair, "asiair"),
            (CaptureLayout::Nina, "nina"),
            (CaptureLayout::SharpCap, "sharpcap"),
            (CaptureLayout::Ekos, "ekos"),
            (CaptureLayout::Sgp, "sgp"),
            (CaptureLayout::Voyager, "voyager"),
        ];
        for (layout, name) in layouts {
            assert_eq!(serde_json::to_value(layout).unwrap(), name);
        }
        let generic = RemovableDevice {
            root: NativePath::UnixBytes(b"/Volumes/Card-2".to_vec()),
            name: "Card-2".into(),
            layout: None,
        };
        assert!(serde_json::to_value(&generic).unwrap()["layout"].is_null());
        let card = RemovableDevice {
            layout: Some(LayoutRecognition {
                layout: CaptureLayout::Asiair,
                matched: vec![LayoutMarker::AutorunFolder, LayoutMarker::PlanFolder],
            }),
            ..generic
        };
        let wire = serde_json::to_value(&card).unwrap();
        assert_eq!(wire["layout"]["matched"], serde_json::json!(["autorun_folder", "plan_folder"]));
        assert_eq!(serde_json::from_value::<RemovableDevice>(wire).unwrap(), card);
        assert_eq!(LayoutMarker::SharpcapCapturesFolder.layout(), CaptureLayout::SharpCap);
    }
}
