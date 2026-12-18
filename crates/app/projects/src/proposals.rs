// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 proposal queries: `relation_proposal.list` and
//! `relation_proposal.query`
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Paging, cursors and watermarks work as in [`crate::group_queries`]; the
//! reads are `persistence_topology::repositories::proposal_reads`.
//!
//! shortcut: a proposal row written before migration 0003 has no creator and
//! reads as the local actor; a proposal with no stored envelope is hidden
//! (see `proposal_reads`). Nothing writes either today.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::EvidenceTernary;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationKind, ManualRelationReview, ManualTargetScope, ParityEvidence, ProposalDecision,
    ProposalDecisionKind, ProposalListRequest, ProposalQueryRequest, RelationEvidence,
    RelationProposal, RelationProposalKind, RelationProposalState, TargetCompatibility,
    ThresholdComparison, ThresholdMeasurement, ThresholdOutcome,
};
use contracts_core::sessions::heterogeneity::shared::ContractRange;
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, Digest, NonBlankSafeText, Page, SafeText,
};
use contracts_core::ContractError;
use persistence_topology::repositories::proposal_reads as reads;
use sqlx::SqlitePool;

use crate::group_queries::{
    bad_value, begin_read, build_page, decimal, decode_cursor, id, not_found, opt_id,
    read_watermark, safe_text, storage, timestamp, u64_of, KeyPart,
};
use crate::matching_settings::LOCAL_ACTOR_ID;

fn kind_of<T: serde::de::DeserializeOwned>(value: &str, field: &str) -> Result<T, ContractError> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|_| bad_value(field))
}

#[allow(clippy::cast_precision_loss)]
fn micro(
    value: i64,
    field: &str,
) -> Result<contracts_core::sessions::heterogeneity::FiniteDecimal, ContractError> {
    decimal(value as f64 / 1_000_000.0, field)
}

#[allow(clippy::cast_precision_loss)]
fn percent(
    ppm: i64,
    field: &str,
) -> Result<contracts_core::sessions::heterogeneity::FiniteDecimal, ContractError> {
    decimal(ppm as f64 / 10_000.0, field)
}

fn ternary(value: &str, field: &str) -> Result<EvidenceTernary, ContractError> {
    kind_of(value, field)
}

/// The stored envelope as the contract's `RelationEvidence`.
pub(crate) fn evidence_dto(e: reads::EvidenceView) -> Result<RelationEvidence, ContractError> {
    let ranges = e
        .allowed_rotation_udeg
        .iter()
        .map(|r| {
            Ok(ContractRange {
                min: micro(r.lower_udeg, "allowedResidualRotationRangesDeg")?,
                max: micro(r.upper_udeg, "allowedResidualRotationRangesDeg")?,
                min_inclusive: r.lower_inclusive,
                max_inclusive: r.upper_inclusive,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let measurements = e
        .measurements
        .into_iter()
        .map(|m| {
            Ok(ThresholdMeasurement {
                key: safe_text(m.key, "thresholdSnapshot.key")?,
                measured_value: micro(m.measured_value_micro, "thresholdSnapshot.measuredValue")?,
                unit: safe_text(m.unit, "thresholdSnapshot.unit")?,
                comparison: kind_of::<ThresholdComparison>(&m.comparison, "comparison")?,
                threshold_value: micro(
                    m.threshold_value_micro,
                    "thresholdSnapshot.thresholdValue",
                )?,
                outcome: kind_of::<ThresholdOutcome>(&m.outcome, "outcome")?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let missing = e
        .missing_codes
        .into_iter()
        .map(|c| safe_text(c, "missingEvidenceCodes"))
        .collect::<Result<Vec<_>, ContractError>>()?;
    Ok(RelationEvidence {
        evidence_id: id(e.public_id, "evidenceId")?,
        target_compatibility: kind_of::<TargetCompatibility>(
            &e.target_compatibility,
            "targetCompatibility",
        )?,
        footprint_coverage_percent: e
            .footprint_coverage_ppm
            .map(|v| percent(v, "footprintCoveragePercent"))
            .transpose()?,
        center_separation_percent: e
            .centre_separation_ppm
            .map(|v| percent(v, "centerSeparationPercent"))
            .transpose()?,
        residual_sky_rotation_deg: e
            .residual_sky_rotation_udeg
            .map(|v| micro(v, "residualSkyRotationDeg"))
            .transpose()?,
        allowed_residual_rotation_ranges_deg: BoundedList::try_new(ranges)
            .map_err(|_| bad_value("allowedResidualRotationRangesDeg"))?,
        parity: kind_of::<ParityEvidence>(&e.parity, "parity")?,
        acquisition_geometry: ternary(&e.acquisition_geometry, "acquisitionGeometry")?,
        equipment: ternary(&e.equipment, "equipment")?,
        missing_evidence_codes: BoundedList::try_new(missing)
            .map_err(|_| bad_value("missingEvidenceCodes"))?,
        threshold_snapshot: BoundedList::try_new(measurements)
            .map_err(|_| bad_value("thresholdSnapshot"))?,
    })
}

fn manual_dto(
    m: reads::ManualReviewView,
    missing: &BoundedList<SafeText, 100>,
) -> Result<ManualRelationReview, ContractError> {
    let targets = m
        .target_ids
        .iter()
        .map(|t| id(t.clone(), "targetScope"))
        .collect::<Result<Vec<_>, ContractError>>()?;
    let target_scope = match m.scope_kind.as_str() {
        "same_target" => ManualTargetScope::SameTarget {
            canonical_target_id: targets
                .into_iter()
                .next()
                .ok_or_else(|| bad_value("targetScope"))?,
        },
        "existing_cross_target" => ManualTargetScope::ExistingCrossTarget {
            cross_target_association_id: id(
                m.cross_target_association_id.ok_or_else(|| bad_value("targetScope"))?,
                "crossTargetAssociationId",
            )?,
        },
        "new_reviewed_cross_target" => ManualTargetScope::NewReviewedCrossTarget {
            canonical_target_ids: BoundedList::try_new(targets)
                .map_err(|_| bad_value("canonicalTargetIds"))?,
            purpose: NonBlankSafeText::try_new(m.purpose.ok_or_else(|| bad_value("purpose"))?)
                .map_err(|_| bad_value("purpose"))?,
        },
        _ => return Err(bad_value("scopeKind")),
    };
    Ok(ManualRelationReview {
        relation_kind: kind_of::<ManualRelationKind>(&m.relation_kind, "relationKind")?,
        review_reason: NonBlankSafeText::try_new(m.review_reason)
            .map_err(|_| bad_value("reviewReason"))?,
        target_scope,
        missing_evidence_codes: missing.clone(),
    })
}

/// A stored proposal as the contract's `RelationProposal`.
pub(crate) fn proposal_dto(v: reads::ProposalView) -> Result<RelationProposal, ContractError> {
    let stored = v.evidence.ok_or_else(|| bad_value("evidence"))?;
    // The envelope's settings revision is the one its verdicts were measured
    // against, and the one the proposal is stamped with.
    let matching_settings_revision =
        u64_of(stored.settings_revision_number, "matchingSettingsRevision")?;
    let evidence = evidence_dto(stored)?;
    let manual_relation =
        v.manual_review.map(|m| manual_dto(m, &evidence.missing_evidence_codes)).transpose()?;
    let decision = v
        .decision
        .map(|d| {
            Ok(ProposalDecision {
                decision: kind_of::<ProposalDecisionKind>(&d.decision_kind, "decision")?,
                decided_at: timestamp(d.decided_at)?,
                reason: safe_text(d.reason_code, "reason")?,
                audit_id: id(d.audit_id, "auditId")?,
            })
        })
        .transpose()?;
    Ok(RelationProposal {
        proposal_id: id(v.public_id, "proposalId")?,
        proposal_revision: u64_of(v.revision, "proposalRevision")?,
        kind: kind_of::<RelationProposalKind>(&v.kind, "kind")?,
        state: kind_of::<RelationProposalState>(&v.state, "state")?,
        source_revision_count: u64_of(v.counts.source_revisions, "sourceRevisionCount")?,
        subject_count: u64_of(v.counts.subjects, "subjectCount")?,
        proposed_membership_count: u64_of(v.counts.memberships, "proposedMembershipCount")?,
        proposed_edge_count: u64_of(v.counts.edges, "proposedEdgeCount")?,
        proposed_lineage_count: u64_of(v.counts.lineage, "proposedLineageCount")?,
        evidence,
        matching_settings_revision,
        basis_fingerprint: Digest::try_new(v.basis_digest)
            .map_err(|_| bad_value("basisFingerprint"))?,
        created_at: timestamp(v.created_at)?,
        created_by: id(v.created_by.unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned()), "createdBy")?,
        manual_relation,
        decision,
        superseded_by_proposal_id: opt_id(v.superseded_by, "supersededByProposalId")?,
    })
}

/// `relation_proposal.query`.
///
/// # Errors
///
/// `relation_proposal.not_found` for an unknown proposal or one without a
/// stored envelope, `internal.*` for storage failures.
pub async fn relation_proposal_query(
    pool: &SqlitePool,
    request: &ProposalQueryRequest,
) -> Result<RelationProposal, ContractError> {
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, None).await?;
    let view = reads::fetch_proposal_view(&mut tx, request.proposal_id.as_str(), watermark)
        .await
        .map_err(not_found(ErrorCode::RelationProposalNotFound))?;
    proposal_dto(view)
}

fn enum_name<T: serde::Serialize>(value: &T) -> Result<String, ContractError> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        _ => Err(bad_value("filter")),
    }
}

/// `relation_proposal.list`, ordered `createdAt DESC, proposalId ASC`.
///
/// # Errors
///
/// `target.not_found` for an unknown `targetId`, `pagination.cursor_invalid`
/// for a foreign cursor, `validation.payload_too_large`, `internal.*`.
pub async fn relation_proposal_list(
    pool: &SqlitePool,
    request: &ProposalListRequest,
) -> Result<Page<RelationProposal>, ContractError> {
    const QUERY: &str = "relation_proposal.list";
    let state = request.state.as_ref().map(enum_name).transpose()?;
    let kind = request.kind.as_ref().map(enum_name).transpose()?;
    let subject =
        request.subject_ref.as_ref().map(|s| (s.entity_type.as_str(), s.entity_id.as_str()));
    let filters = format!(
        "{state:?}|{kind:?}|{:?}|{subject:?}",
        request.target_id.as_ref().map(CanonicalId::as_str)
    );
    let after = decode_cursor(&request.page, QUERY, &filters, &[KeyPart::Timestamp, KeyPart::Id])?;
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, after.as_ref().map(|(w, _)| *w)).await?;
    let target_row_id = match &request.target_id {
        Some(t) => Some(
            reads::target_row_id(&mut tx, t.as_str())
                .await
                .map_err(not_found(ErrorCode::CanonicalTargetNotFound))?,
        ),
        None => None,
    };
    let filter = reads::ProposalFilter {
        state: state.as_deref(),
        kind: kind.as_deref(),
        target_row_id,
        subject,
    };
    let limit = request.page.limit;
    let after_key = after.as_ref().map(|(_, k)| (k[0].as_str(), k[1].as_str()));
    let views = reads::list_proposal_views(&mut tx, watermark, &filter, after_key, limit + 1)
        .await
        .map_err(storage)?;
    let rows = views
        .into_iter()
        .map(|v| {
            let key = vec![v.created_at.clone(), v.public_id.clone()];
            Ok((proposal_dto(v)?, key))
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    build_page(rows, limit, QUERY, &filters, watermark)
}
