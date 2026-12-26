// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use metadata_core::{
    v1_normalization_table, FrameType, ImageTypNormalizationTable, RawFileMetadata,
};
/// The file-name keyword rules `WorkflowSettings::keyword_matching` holds.
pub use metadata_core::{KeywordMatching, KeywordRule, MatchField};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Gives a type with a hand-written `Serialize` the IPC type of the value it
/// writes, for the `wire` derives (a derive would describe its fields instead).
#[cfg(feature = "wire")]
macro_rules! wire_as {
    ($ty:ty => $wire:ty) => {
        impl specta::Type for $ty {
            fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
                <$wire as specta::Type>::definition(types)
            }
        }
        impl schemars::JsonSchema for $ty {
            fn inline_schema() -> bool {
                <$wire as schemars::JsonSchema>::inline_schema()
            }
            fn schema_name() -> std::borrow::Cow<'static, str> {
                <$wire as schemars::JsonSchema>::schema_name()
            }
            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                <$wire as schemars::JsonSchema>::json_schema(generator)
            }
        }
    };
}

mod activity;
pub use activity::*;
pub mod naming;
pub use naming::*;
mod filter_alias;
pub use filter_alias::*;
pub mod rig;
pub use rig::*;
mod equipment_record;
pub use equipment_record::*;
mod planning;
pub use planning::*;
pub mod camera_response;
mod moon_settings;
pub mod passband;
mod plan_criteria;
pub use moon_settings::*;
pub mod registry;
pub use plan_criteria::*;
mod calibration;
#[cfg(feature = "wire")]
pub mod plan_criteria_ts;
pub use calibration::*;
mod calibration_process;
pub use calibration_process::*;
mod project;
pub use project::*;
mod subject_deadline;
pub use subject_deadline::*;
mod frame_review;
pub use frame_review::*;
pub mod storage;
pub use storage::*;
mod catalogue;
pub use catalogue::*;
mod volume;
pub use volume::*;
mod folder_browse;
pub use folder_browse::*;
pub mod import;
pub use import::*;
mod session_filters;
pub use session_filters::*;
mod targets_list;
pub use targets_list::*;
mod prepare;
pub use prepare::*;
mod issues;
pub use issues::*;
mod preferences;
pub use preferences::*;
mod undo;
pub use undo::*;
mod home;
pub use home::*;
mod lookup_provider;
pub use lookup_provider::*;
mod setup;
pub use setup::*;

// The F4 Project model (D-W93 to D-W116): canonical types and invariants the
// persistence schema and every F4 unit share.
mod workflow_settings;
pub use workflow_settings::*;
mod rig_version;
pub use rig_version::*;
mod session_calibration;
pub use session_calibration::*;
mod session_matching;
pub use session_matching::*;
mod session_intake;
pub use session_intake::*;
mod session_framing;
pub use session_framing::*;
mod project_inputs;
pub use project_inputs::*;
mod project_picker;
pub use project_picker::*;
mod project_view;
pub use project_view::*;
mod project_folder;
pub use project_folder::*;
mod link_probe;
pub use link_probe::*;
mod project_lifecycle;
pub use project_lifecycle::*;
mod project_output;
pub use project_output::*;
mod project_apply;
pub use project_apply::*;
mod project_wrap_up;
pub use project_wrap_up::*;

time::serde::format_description!(pub(crate) iso_date, Date, "[year]-[month]-[day]");

/// Comparison key of user text such as a FILTER value, a group name or a
/// camera alias: trimmed, NFC and lowercase.
pub(crate) fn comparison_key(value: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    value.trim().nfc().collect::<String>().to_lowercase()
}

/// Refuse a `field` that is not a SHA-256 digest in lowercase hex. `field`
/// is the value's path on the validated value (see [`FieldPath`]).
pub(crate) fn require_sha256(field: &str, value: &str) -> Result<(), LibraryError> {
    let hex =
        value.len() == 64 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if hex {
        Ok(())
    } else {
        Err(LibraryError::invalid_field(
            field,
            format!("{field} is not a lowercase SHA-256 digest"),
        ))
    }
}

/// The parts of a path relative to a folder `PlateVault` owns, refusing an
/// empty path, an absolute one and parent traversal as a refusal of `field`,
/// the path's place on the validated value.
pub(crate) fn relative_parts(
    field: &str,
    path: &NativePath,
) -> Result<Vec<std::ffi::OsString>, LibraryError> {
    let relative = path.relative_path().map_err(|error| error.within_field(field))?;
    let parts: Vec<std::ffi::OsString> = relative
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return Err(LibraryError::invalid_field(field, format!("{field} is empty")));
    }
    Ok(parts)
}

/// A logical capture's key and copies (D16): at least one copy, each once in
/// asset id order, the key the smallest. A refusal names `copies`, the
/// copy out of order, or `captureKey`.
pub(crate) fn validate_copies(key: Uuid, copies: &[CopyBasis]) -> Result<(), LibraryError> {
    let invalid = |field: &str, message: String| Err(LibraryError::invalid_field(field, message));
    let Some(first) = copies.first() else {
        return invalid("copies", format!("capture {key} names no copy"));
    };
    if first.asset_id != key {
        return invalid("captureKey", format!("capture {key} is keyed by its smallest copy"));
    }
    if let Some(index) = copies.windows(2).position(|pair| pair[0].asset_id >= pair[1].asset_id) {
        let field = format!("copies.{}.assetId", index + 1);
        return invalid(&field, format!("capture {key} lists its copies once, in order"));
    }
    Ok(())
}

pub type Revision = u64;

mod error;
pub use error::*;
mod native_path;
pub use native_path::*;

mod asset;
pub use asset::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ExpectedAsset {
    pub asset_id: Uuid,
    pub decision_revision: Revision,
    pub fingerprint: ObservationFingerprint,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ExpectedSession {
    pub session_id: Uuid,
    pub grouping_revision: Revision,
    pub decision_revision: Revision,
}
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CaptureKey(pub String);
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCandidate {
    pub key: CaptureKey,
    pub asset_ids: Vec<Uuid>,
    pub provisional: Vec<String>,
    pub date_basis: Option<String>,
    /// The framing intake split the session by; `None` for frames without
    /// pointing and for frames that are not lights (D-W107).
    #[serde(default)]
    pub framing: Option<SessionFraming>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupingResult {
    pub sessions: Vec<SessionCandidate>,
}
/// A current session a regroup passes to the grouping beside the assets:
/// its members whose capture evidence did not change, and the framing it
/// records. The grouping keeps those members in it and compares other
/// frames with its anchor by its own split limits (D-W107), so a regroup
/// re-splits no session with limits other than its own.
#[derive(Clone, Debug)]
pub struct StandingSession {
    pub key: CaptureKey,
    pub asset_ids: Vec<Uuid>,
    pub framing: Option<SessionFraming>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Session {
    pub id: Uuid,
    pub key: CaptureKey,
    pub grouping_revision: Revision,
    pub decision_revision: Revision,
    pub asset_ids: Vec<Uuid>,
    pub provisional: Vec<String>,
    pub date_basis: Option<String>,
    /// The framing the session was split by at intake; `None` without pointing.
    #[serde(default)]
    pub framing: Option<SessionFraming>,
    /// The user's name for the session (LIB-FR-28); `None` reads as the derived label.
    #[serde(default)]
    pub name: Option<String>,
    /// The user's notes; `None` is no notes.
    #[serde(default)]
    pub notes: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionLineage {
    pub correction_id: Uuid,
    pub predecessors: Vec<Uuid>,
    pub successors: Vec<Uuid>,
    pub moved_assets: Vec<Uuid>,
    pub grouping_revision: Revision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum AssociationState {
    Unresolved,
    Suggested,
    NeedsReview,
    Confirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum AssociationKind {
    Target,
    Equipment,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Provenance {
    Seed { dataset: String },
    User,
    Provider { name: String, id: Option<String> },
    Observed { fields: Vec<String> },
    Inferred { rule: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum EvidenceItem {
    Alias {
        normalized: String,
        agrees: bool,
    },
    Coordinates {
        ra_deg: f64,
        dec_deg: f64,
        qualified: bool,
    },
    Footprint {
        overlap: f64,
        qualified: bool,
    },
    /// The frames' field(s) against the object's extent: `cover` is the share of
    /// the object inside the field(s), `fill` the share of the field(s) the object
    /// occupies, `part` that the frames show only a part of the object.
    Coverage {
        cover: f64,
        fill: f64,
        part: bool,
    },
    Header {
        field: String,
        value: String,
    },
    Unknown {
        field: String,
    },
    Conflict {
        field: String,
        values: Vec<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Association {
    pub session_id: Uuid,
    pub kind: AssociationKind,
    pub subject_id: Option<Uuid>,
    pub state: AssociationState,
    pub evidence: Vec<EvidenceItem>,
    pub provenance: Provenance,
    pub observation_basis: BTreeMap<Uuid, ObservationFingerprint>,
    pub decision_revision: Revision,
    /// What the library had recorded before the user's confirmation replaced
    /// it: the automatic subject and state, or Unresolved with no subject when
    /// nothing was recorded. `None` while the row is still the automatic
    /// record, and for a confirmation made before this was kept. The first
    /// confirmation's snapshot stays through later ones. A regrouped session
    /// inherits it only when every predecessor recorded the same one; mixed
    /// history leaves it `None`.
    #[serde(default)]
    pub recorded: Option<RecordedAssociation>,
}

/// An association as it was recorded before the user confirmed one (LIB-FR-20).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RecordedAssociation {
    pub subject_id: Option<Uuid>,
    pub state: AssociationState,
    pub evidence: Vec<EvidenceItem>,
    pub provenance: Provenance,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CorrectionInput {
    pub asset_id: Uuid,
    pub field: String,
    #[cfg_attr(feature = "wire", specta(type = JsonValueWire))]
    pub value: serde_json::Value,
}

/// Any JSON value as a named type: the bindings reference it rather than
/// inline `serde_json::Value`'s self-referential shape, which specta refuses.
#[cfg(feature = "wire")]
#[derive(specta::Type, schemars::JsonSchema)]
#[serde(rename = "JsonValue", untagged)]
#[allow(dead_code, reason = "only the IPC type derives read it")]
enum JsonValueWire {
    Null(()),
    Bool(bool),
    Number(f64),
    String(String),
    // The derives expand into nested items, where `Self` doesn't resolve.
    #[allow(clippy::use_self)]
    Array(Vec<JsonValueWire>),
    #[allow(clippy::use_self)]
    Object(BTreeMap<String, JsonValueWire>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ScanState {
    Running,
    Completed,
    Partial,
    Failed,
    Canceled,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ScanProgress {
    pub discovered: u64,
    pub metadata_read: u64,
    pub unsupported: u64,
    pub unreadable: u64,
    pub complete_directories: u64,
    /// Unhashed cross-location duplicate candidates this scan set out to hash.
    #[serde(default)]
    pub duplicate_candidates: u64,
    /// Duplicate candidates whose digest this scan bound so far.
    #[serde(default)]
    pub duplicates_verified: u64,
    /// Decided frames, and copies carrying a decided copy's digest, this scan
    /// set out to rehash (D19), less those it ends Trashed or Missing
    /// (LIB-FR-18). A scan resuming an interrupted rehash counts only the
    /// remaining files (LIB-FR-19).
    #[serde(default)]
    pub rehash_total: u64,
    /// Of those, the rehashes this scan completed so far.
    #[serde(default)]
    pub rehashed: u64,
    /// Rehashes an interrupted earlier scan completed that this scan keeps
    /// instead of hashing those files again (LIB-FR-19).
    #[serde(default)]
    pub rehash_kept: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFile {
    pub relative_path: NativePath,
    pub fingerprint: ObservationFingerprint,
    pub format: ImageFormat,
    pub metadata: CaptureMetadata,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ScanIssue {
    pub relative_path: NativePath,
    pub reason: String,
    pub availability: Availability,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanBatch {
    pub files: Vec<ScanFile>,
    pub issues: Vec<ScanIssue>,
    pub progress: ScanProgress,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanObservation {
    pub location_id: Uuid,
    pub root_identity: FileIdentity,
    pub files: Vec<ScanFile>,
    pub issues: Vec<ScanIssue>,
    pub complete_scopes: Vec<NativePath>,
    pub incomplete_scopes: Vec<NativePath>,
    pub progress: ScanProgress,
    pub state: ScanState,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ScanOperation {
    pub id: Uuid,
    #[serde(default)]
    pub revision: Revision,
    pub location_id: Uuid,
    pub state: ScanState,
    pub progress: ScanProgress,
    pub issues: Vec<ScanIssue>,
    pub complete_scopes: Vec<NativePath>,
    pub incomplete_scopes: Vec<NativePath>,
    /// The scope to retry for a scan a restart stopped (spec 063 FR-039), else
    /// none: the scope it was running over, or the root when an incomplete scope
    /// lies outside that. It holds every incomplete scope, so one Retry resumes them all.
    #[serde(default)]
    pub interrupted_scope: Option<NativePath>,
    pub started_at: String,
    pub finished_at: Option<String>,
}
#[derive(Clone, Debug)]
pub struct ScanOptions {
    pub batch_size: usize,
    pub relative_scope: Option<NativePath>,
}
impl Default for ScanOptions {
    fn default() -> Self {
        Self { batch_size: 64, relative_scope: None }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetAlias {
    pub text: String,
    pub normalized: String,
    pub kind: String,
    pub provenance: Provenance,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetCandidate {
    pub id: Uuid,
    pub designation: String,
    pub aliases: Vec<TargetAlias>,
    pub common_name: Option<String>,
    pub object_type: String,
    pub coordinates: Option<SkyCoordinates>,
    pub provenance: Provenance,
    pub provider_id: Option<String>,
    /// Catalogued angular size; `None` when no catalogue records one.
    #[serde(default)]
    pub angular_size: Option<AngularSize>,
    /// Bundled-catalogue entries this object is listed under.
    #[serde(default)]
    pub catalogues: Vec<CatalogueMembership>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SkyCoordinates {
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub frame: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetRecord {
    pub candidate: TargetCandidate,
    pub decision_revision: Revision,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetCone {
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub radius_deg: f64,
}
impl TargetCone {
    /// Validate a finite spherical cone in degrees.
    ///
    /// # Errors
    /// `InvalidInput` naming the field for a coordinate outside its physical
    /// range or a non-finite value.
    pub fn validate(&self) -> Result<(), LibraryError> {
        let refuse = |field| Err(LibraryError::invalid_field(field, "invalid sky cone in degrees"));
        if !self.ra_deg.is_finite() || !(0.0..360.0).contains(&self.ra_deg) {
            return refuse("raDeg");
        }
        if !self.dec_deg.is_finite() || !(-90.0..=90.0).contains(&self.dec_deg) {
            return refuse("decDeg");
        }
        if !self.radius_deg.is_finite() || !(0.0..=180.0).contains(&self.radius_deg) {
            return refuse("radiusDeg");
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Equipment {
    pub id: Uuid,
    pub name: String,
    pub camera: Option<String>,
    pub telescope: Option<String>,
    pub focal_length_mm: Option<f64>,
    pub pixel_size_um: Option<f64>,
    pub sensor_width_px: Option<u32>,
    pub sensor_height_px: Option<u32>,
    /// Mono or OSC, from the camera; `None` while unknown.
    pub color_kind: Option<ColorKind>,
    pub decision_revision: Revision,
    pub state: AssociationState,
    pub provenance: Provenance,
}
/// Coverage is split by session, location and availability, not just session.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CoverageContribution {
    pub session_id: Uuid,
    pub location_id: Uuid,
    pub date_basis: Option<String>,
    pub channel: Option<String>,
    pub captured_seconds: f64,
    pub usable_seconds: f64,
    pub unreviewed_seconds: f64,
    pub unknown_exposure_count: u64,
    pub drifted_decisions: u64,
    /// Decided frames outside applicable totals until their rehash finishes.
    pub verification_pending: u64,
    /// Unhashed frames matching a copy in another location by size, capture key
    /// and start time; totals stay provisional until they are hashed.
    pub duplicate_candidates: u64,
    /// Logical captures whose copies carry conflicting explicit decisions.
    pub conflicting_decisions: u64,
    /// Logical captures whose copies' SHA-256 differ (conflicting copies).
    pub conflicting_copies: u64,
    pub availability: Availability,
    pub last_observed_at: String,
    /// Oldest last completed verification behind this contribution's usable
    /// exposure (D19); `None` when no applicable decision counts.
    #[serde(default)]
    pub last_verified_at: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetCoverage {
    pub target_id: Uuid,
    pub covered_location_ids: Vec<Uuid>,
    pub provisional: bool,
    /// Oldest last completed verification behind the applicable-usable exposure
    /// (D19): totals count each decision as of that verification and reading them
    /// starts no rehash. `None` when no applicable decision counts.
    #[serde(default)]
    pub last_verified_at: Option<String>,
    pub contributions: Vec<CoverageContribution>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DigestEvidence {
    pub sha256: String,
    pub fingerprint: ObservationFingerprint,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RemapItem {
    pub asset_id: Uuid,
    pub original_digest: DigestEvidence,
    pub candidate_path: NativePath,
    pub candidate_fingerprint: ObservationFingerprint,
    pub candidate_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RemapReview {
    pub id: Uuid,
    pub location_id: Uuid,
    pub expected_revision: Revision,
    pub proposed_root: NativePath,
    pub proposed_identity: FileIdentity,
    /// The kind of volume the proposed root was observed on, which applying
    /// the review records for the location.
    pub proposed_volume_kind: VolumeKind,
    pub items: Vec<RemapItem>,
    pub blocked: Vec<RemapBlock>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RemapBlock {
    pub asset_id: Option<Uuid>,
    pub reason: RemapBlockReason,
    pub message: String,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RemapBlockReason {
    NoByteProof,
    Mismatch,
    Collision,
    Drift,
    IdentityConflict,
}

/// Kind of a record outside the library that holds library asset ids.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ReferenceKind {
    /// A Project holding copies of the captures it holds (PRJ).
    Project,
    /// An adopted master's provenance record, or a session's calibration pins
    /// (CAL).
    Calibration,
    /// A Project's installed View, whose entries place library copies (VSEL).
    View,
}

/// One record of another feature naming the library assets it holds. The
/// library reads these to review Retire location and never writes them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct AssetReference {
    pub kind: ReferenceKind,
    pub id: Uuid,
    pub name: String,
    /// The record's own revision: a Project's or a master's revision, or a
    /// session's calibration generation.
    pub revision: Revision,
    /// The referenced assets among those asked about.
    pub asset_ids: Vec<Uuid>,
    /// A View's entries placing those assets, one per entry, by the entry's
    /// own path relative to `View/`; empty for every other kind.
    #[serde(default)]
    pub entries: Vec<ReferenceEntry>,
}

/// One View entry placing a library copy: the copy and the entry's path
/// relative to the Project's `View/` folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReferenceEntry {
    pub asset_id: Uuid,
    pub path: NativePath,
}

/// A recorded copy of a location under a Retire location review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RetireAsset {
    pub asset_id: Uuid,
    pub relative_path: NativePath,
}

/// A current session holding copies of a location under a Retire location review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RetireSession {
    pub session_id: Uuid,
    pub grouping_revision: Revision,
    /// The location's copies among the session's members.
    pub asset_ids: Vec<Uuid>,
}

/// The Project holding a session whose pinned calibration file is at a location
/// being reviewed for retirement.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RetirePinProject {
    pub project_id: Uuid,
    pub name: String,
    pub lifecycle: ProjectLifecycle,
}

/// A current blocker to retiring a location.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RetireBlock {
    /// A pinned calibration file is held at the location.
    PinnedCalibration {
        session_id: Uuid,
        /// Internal capture-grouping key, not a display label.
        /// The UI must resolve and render the session's display label.
        capture_key: String,
        kinds: Vec<InputKind>,
        projects: Vec<RetirePinProject>,
    },
}

/// Durable review of Retire location (LIB-FR-15): the location, its root and
/// availability, and every asset, session, Project and View referencing its
/// copies, and the adopted masters made from them. Calibration pins add a
/// blocker before confirmation, which rechecks them. Retiring deletes, moves or
/// modifies no file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RetireReview {
    pub id: Uuid,
    pub location_id: Uuid,
    pub location_name: String,
    pub root: NativePath,
    pub availability: Availability,
    pub expected_revision: Revision,
    pub assets: Vec<RetireAsset>,
    pub sessions: Vec<RetireSession>,
    pub references: Vec<AssetReference>,
    /// Projects holding its copies or holding a session whose pin holds a file.
    pub projects: Vec<RetirePinProject>,
    /// Pinned calibration sessions as one blocked-state entry each.
    pub blocked: Vec<RetireBlock>,
    /// Reference kinds whose records were read; a kind not listed was not checked.
    pub consulted: Vec<ReferenceKind>,
    /// What retiring does and does not change, for the reviewer.
    pub statement: String,
}

#[cfg(test)]
mod tests {
    use super::LibraryError;

    /// A failed catalog read (a missing column, a failed query) surfaces as a
    /// persistence failure, never as a row to repair or a lookup miss; only
    /// `RowNotFound` means "no such record".
    #[test]
    fn a_sqlx_failure_is_a_persistence_failure_and_a_missing_row_is_not_found() {
        let read_failure = LibraryError::from(sqlx::Error::ColumnNotFound("moon".into()));
        assert!(matches!(read_failure, LibraryError::PersistenceFailure(_)), "{read_failure:?}");

        let missing = LibraryError::from(sqlx::Error::RowNotFound);
        assert!(matches!(missing, LibraryError::NotFound(_)), "{missing:?}");
    }
}
