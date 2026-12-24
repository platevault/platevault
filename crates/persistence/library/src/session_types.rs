// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session list, detail and correction types of the library catalog.

use std::collections::BTreeMap;

use platevault_model::{
    ApplicableQuality, Asset, Association, AssociationKind, AssociationState, Availability,
    CorrectionInput, EvidenceItem, ExpectedAsset, ObservationFingerprint, Provenance, Revision,
    Session, SessionLineage,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ProjectConsequence, QualityCounts, SessionDuplicates, SessionMeasurements, SessionRig,
};

/// A Sessions filter (LIB-FR-17, LIB-FR-18).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SessionFilter {
    /// The only list that shows Trashed frames: sessions holding any, each
    /// summarized over its Trashed frames alone.
    Trashed,
    /// Sessions with no confirmed Target, whatever their automatic Target row
    /// says (Unresolved, Needs review, Suggested without agreeing evidence or
    /// none). A Target associated by agreeing evidence counts as confirmed
    /// (D-W124).
    NeedsTarget,
    /// The review queue: sessions with a confirmed Target and rig whose
    /// review is not finished, as their readiness reads (LIB-FR-17,
    /// LIB-FR-20).
    NeedsReview,
    /// Sessions with a confirmed Target, or one associated by agreeing
    /// evidence, that are neither a Project's candidate nor a member of any
    /// Project's run.
    NotInAnyProject,
    /// The calibration queue: sessions with a kind neither pinned nor No,
    /// Ready or not, and sessions whose pinned file changed or went missing.
    NeedsCalibration,
    /// Sessions with a live frame whose SHA-256 more than one live copy in
    /// registered locations holds (LIB-FR-22); see [`SessionSummary::duplicates`].
    Duplicates,
}

/// A page of Sessions: light sessions of Captures locations (LIB-FR-16), newest
/// night first. Without a filter every summary covers its live frames only, and a
/// session whose frames are all Trashed is not listed (LIB-FR-18).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuery {
    pub location_id: Option<Uuid>,
    pub include_superseded: bool,
    #[serde(default)]
    pub filter: Option<SessionFilter>,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionSummary {
    pub session: Session,
    pub location_ids: Vec<Uuid>,
    pub asset_count: u64,
    /// Logical captures: content-identical copies in different locations count once.
    pub capture_count: u64,
    pub availability: Availability,
    /// Last recorded observation; never a claim about current live bytes.
    pub last_observed_at: Option<String>,
    pub provisional: bool,
    /// Successor sessions when this record was superseded by a regroup.
    pub successors: Vec<Uuid>,
    /// The confirmed rig as named now; `None` is No rig (EQB-FR-05).
    #[serde(default)]
    pub rig: Option<SessionRig>,
    /// Copies of the session's live frames beyond one per content, and their
    /// bytes (LIB-FR-22); `None` when there are none, and under the Trashed
    /// filter, whose frames never count.
    #[serde(default)]
    pub duplicates: Option<SessionDuplicates>,
    /// Captures in each recorded quality state (VSEL-FR-05).
    #[serde(default)]
    pub quality_counts: QualityCounts,
    /// Median measurements of the session's frames; a column with no value
    /// is Not measured (VSEL-FR-05).
    #[serde(default)]
    pub measurements: SessionMeasurements,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionDetail {
    pub summary: SessionSummary,
    pub assets: Vec<Asset>,
    /// Each logical capture once, naming every physical copy (D16).
    pub members: Vec<SessionMember>,
    pub associations: Vec<Association>,
    pub lineage: Vec<SessionLineage>,
}

/// One logical capture of a session (D16): every recorded physical copy joined by
/// equal SHA-256 across registered locations or by a recorded copy link, Missing
/// ones included, listed once. An asset without such a copy is its own member.
/// Every copy stays registered and protected; each copy's availability is on its
/// asset.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionMember {
    pub copies: Vec<Uuid>,
    pub content_sha256: Option<String>,
    pub applicable_quality: ApplicableQuality,
    /// Each physical copy's own applicable decision (`Asset::applicable_quality`):
    /// a copy whose bytes changed reads so even when a sibling's decision applies.
    pub copy_qualities: BTreeMap<Uuid, ApplicableQuality>,
    /// Unhashed and matching a copy in another location by size, capture key and a
    /// known start time; totals stay provisional until it is hashed.
    pub duplicate_candidate: bool,
}

/// Result of applying (or proposing) catalog corrections plus their regroup.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CorrectionOutcome {
    pub correction_id: Uuid,
    pub assets: Vec<Asset>,
    /// Current sessions holding the corrected assets after the change.
    pub sessions: Vec<Session>,
    /// Superseded session records, preserved unchanged for traceability.
    pub predecessors: Vec<Session>,
    pub lineage: Option<SessionLineage>,
    /// What the regroup does to each Project holding a replaced session: carried
    /// into its successors, released, or kept by a frozen Project (D-W100). Empty
    /// in a plan stored before this field existed.
    #[serde(default)]
    pub project_consequences: Vec<ProjectConsequence>,
}

/// Durable reviewed correction plan; confirming it re-validates every input.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CorrectionPreview {
    pub id: Uuid,
    pub expected: Vec<ExpectedAsset>,
    pub corrections: Vec<CorrectionInput>,
    /// Proposed outcome computed in a rolled-back transaction; its ids are provisional.
    pub proposal: CorrectionOutcome,
    pub confirmed_correction: Option<Uuid>,
    pub created_at: String,
}

/// Automatic association evidence; never a confirmation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedAssociation {
    pub session_id: Uuid,
    pub grouping_revision: Revision,
    pub kind: AssociationKind,
    pub subject_id: Option<Uuid>,
    pub state: AssociationState,
    pub evidence: Vec<EvidenceItem>,
    pub provenance: Provenance,
    /// Exact current member observations the evidence was assessed against,
    /// copied from `SessionDetail.assets` (asset id → fingerprint).
    pub expected_observations: BTreeMap<Uuid, ObservationFingerprint>,
    /// Asset id → `decision_revision` (catalog corrections and decisions).
    pub expected_decisions: BTreeMap<Uuid, Revision>,
    /// Asset id → `observation_revision` (recorded header evidence sequence).
    pub expected_observation_revisions: BTreeMap<Uuid, Revision>,
    /// The `target_generation` of the saved Targets the evidence was assessed
    /// against. A Target suggestion assessed at an older generation is recorded
    /// as `NeedsReview`: its footprint may have changed since. `None` skips
    /// the check.
    pub expected_target_generation: Option<u64>,
}
