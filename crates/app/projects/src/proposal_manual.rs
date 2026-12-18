// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `relation_proposal.manual.create`
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! One `BEGIN IMMEDIATE` transaction stores the evidence envelope, the pending
//! `manual_relation` proposal with its inputs, outputs, target scope and
//! review, the audit row and the event; a refusal stores only the command
//! state and, when the proposal exists, an audit row. Same replay rules as
//! [`crate::proposal_commands`].
//!
//! shortcut: only the four panel relation kinds are stored. A mosaic kind, or
//! any `proposedEdges`, is refused with `validation.request_invalid`: a stored
//! edge needs a centre separation that `MosaicEdge` does not carry. Add the
//! mosaic kinds with the accept engine for them.
//!
//! shortcut: the envelope is stamped with the accepted settings head; with no
//! head yet the command is refused with `matching_settings.revision_not_found`.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    EvidenceTernary, ManualRelationCreateRequest, ManualRelationCreateResponse, ManualRelationKind,
    ManualTargetScope, RelationEvidence,
};
use contracts_core::sessions::heterogeneity::{CanonicalId, SafeText};
use contracts_core::ContractError;
use persistence_lifecycle::repositories::events::insert_event_conn;
use persistence_sessions::repositories::change_sequence::insert_repository_change;
use persistence_topology::repositories::panels;
use persistence_topology::repositories::proposal_reads as reads;
use persistence_topology::repositories::proposal_writes as w;
use persistence_topology::repositories::proposals::{self, InsertProposal, ProposalAudit};
use serde::Serialize;
use serde_json::json;
use sqlx::{Connection as _, SqliteConnection, SqlitePool};

use crate::group_queries::{blocking, storage};
use crate::matching_settings::{digest, now, uuid_v7};
use crate::proposal_commands::{
    begin, canonical, finish, internal, refuse, start, Outcome, Started,
};
use crate::proposal_preconditions::{self as pre, invalid, scaled, Scope, Scoped};
use crate::proposals::proposal_dto;

const OPERATION: &str = "relation_proposal.manual.create";

/// Codes a manual proposal must list when the measurement is unavailable.
const FOOTPRINT_CODE: &str = "footprint_coverage_unavailable";
const CENTRE_CODE: &str = "center_separation_unavailable";
const ROTATION_CODE: &str = "residual_rotation_unavailable";

fn wire<T: Serialize>(value: &T) -> Result<String, ContractError> {
    match serde_json::to_value(value).map_err(internal)? {
        serde_json::Value::String(s) => Ok(s),
        _ => Err(internal("enum did not serialize to a string")),
    }
}

fn not_found(code: ErrorCode, field: &str, id: &str) -> ContractError {
    blocking(code, "not found").with_details(json!({ field: id }))
}

/// `relation_proposal.manual.create`, made by the trusted `actor`.
///
/// # Errors
///
/// - `validation.request_invalid` for a mosaic kind, proposed edges, an
///   out-of-range measurement, an empty or inverted rotation range, a
///   reused envelope ID, or an `equipment: compatible` claim the current
///   equipment resolutions contradict (`evidence.equipment`,
///   `contradicts_current_equipment`; see `pre::equipment_claim`).
/// - `relation_proposal.manual_evidence_disclosure_incomplete` when an
///   unavailable measurement has no code in `missingEvidenceCodes`.
/// - `matching_settings.revision_not_found` when no settings head exists, and
///   `concurrency.stale_revision` when `expectedMatchingSettingsRevision`
///   is not the head.
/// - `relation_proposal.invalid_membership` when a source, subject, member
///   or lineage endpoint is outside the declared target scope.
/// - `panel_group.not_found`, `panel_group.revision_not_found`,
///   `session.not_found`, `target.not_found` for an unknown reference, and
///   `concurrency.stale_revision` for a source revision number that differs.
/// - `idempotency.payload_mismatch`, and storage errors.
pub async fn relation_proposal_manual_create(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &ManualRelationCreateRequest,
) -> Result<ManualRelationCreateResponse, ContractError> {
    let payload = serde_json::to_value(request).map_err(internal)?;
    let mut conn = begin(pool).await?;
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await.map_err(|e| storage(e.into()))?;
    let outcome = create_inner(&mut txn, actor, request, &payload).await;
    finish(txn, outcome).await
}

async fn create_inner(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &ManualRelationCreateRequest,
    payload: &serde_json::Value,
) -> Result<Outcome<ManualRelationCreateResponse>, ContractError> {
    let (actor_row, command_row, at) = match start::<ManualRelationCreateResponse>(
        conn,
        OPERATION,
        actor,
        &request.mutation_context.command_id,
        payload,
    )
    .await?
    {
        Started::Replay(Ok(response)) => return Ok(Outcome::Applied(response)),
        Started::Replay(Err(error)) => return Ok(Outcome::Refused(error)),
        Started::Fresh { actor_row, command_row, at } => (actor_row, command_row, at),
    };
    match apply(conn, actor, request, actor_row, command_row, &at).await? {
        Ok(response) => {
            let json = serde_json::to_string(&response).map_err(internal)?;
            persistence_sessions::repositories::matching_settings_writes::finish_command_applied(
                conn,
                command_row,
                &now(),
                &json,
            )
            .await
            .map_err(storage)?;
            Ok(Outcome::Applied(response))
        }
        Err(error) => {
            refuse(conn, actor_row, command_row, None, OPERATION, error, &json!({})).await
        }
    }
}

/// The unavailable measurements `evidence` must disclose.
fn required_codes(e: &RelationEvidence) -> Vec<&'static str> {
    let mut codes = Vec::new();
    if e.footprint_coverage_percent.is_none() {
        codes.push(FOOTPRINT_CODE);
    }
    if e.center_separation_percent.is_none() {
        codes.push(CENTRE_CODE);
    }
    if e.residual_sky_rotation_deg.is_none() {
        codes.push(ROTATION_CODE);
    }
    codes
}

/// Run the guards and write the proposal. The outer `Result` is a storage
/// failure (rolls back); the inner `Err` is a refusal to record.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
async fn apply(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &ManualRelationCreateRequest,
    actor_row: i64,
    command_row: i64,
    at: &str,
) -> Result<Result<ManualRelationCreateResponse, ContractError>, ContractError> {
    macro_rules! refuse_with {
        ($e:expr) => {
            return Ok(Err($e))
        };
    }
    if request.proposed_edges.as_ref().is_some_and(|e| !e.is_empty()) {
        refuse_with!(invalid("proposedEdges", "unsupported"));
    }
    let relation_kind = wire(&request.relation_kind)?;
    if !matches!(
        request.relation_kind,
        ManualRelationKind::PanelAdd
            | ManualRelationKind::PanelReplace
            | ManualRelationKind::PanelSplit
            | ManualRelationKind::PanelMerge
    ) {
        refuse_with!(invalid("relationKind", "unsupported"));
    }

    let evidence = &request.evidence;
    let listed: Vec<&str> = evidence.missing_evidence_codes.iter().map(SafeText::as_str).collect();
    let absent: Vec<&str> =
        required_codes(evidence).into_iter().filter(|c| !listed.contains(c)).collect();
    if !absent.is_empty() {
        refuse_with!(blocking(
            ErrorCode::RelationProposalManualEvidenceDisclosureIncomplete,
            "missing evidence is not disclosed",
        )
        .with_details(json!({ "missingEvidenceCodes": absent })));
    }

    let Some(head) = w::settings_head(conn).await.map_err(storage)? else {
        refuse_with!(blocking(ErrorCode::MatchingSettingsRevisionNotFound, "no settings revision"));
    };
    if let Err(e) =
        pre::settings_revision(request.expected_matching_settings_revision, head.revision_number)
    {
        refuse_with!(e);
    }
    if w::evidence_exists(conn, evidence.evidence_id.as_str()).await.map_err(storage)? {
        refuse_with!(invalid("evidence.evidenceId", "duplicate"));
    }

    // Every reference names the entity type its position takes; the panel
    // kinds read sources as panel revisions and the rest as sessions.
    let typed = request
        .source_revision_refs
        .iter()
        .map(|r| ("sourceRevisionRefs", r.entity_type.as_str(), "panel_group"))
        .chain(
            request.subject_refs.iter().map(|r| ("subjectRefs", r.entity_type.as_str(), "session")),
        )
        .chain(
            request
                .proposed_membership_refs
                .iter()
                .flat_map(|l| l.iter())
                .map(|r| ("proposedMembershipRefs", r.entity_type.as_str(), "session")),
        );
    for (field, actual, expected) in typed {
        if let Err(e) = pre::entity_type(field, actual, expected) {
            refuse_with!(e);
        }
    }

    // Sources: each names a panel revision of its group at a revision number.
    let mut scoped = Vec::new();
    let mut source_rows = Vec::new();
    let mut destination = None;
    for source in &request.source_revision_refs {
        let Some(found) = w::panel_revision_by_public_id(conn, source.revision_id.as_str())
            .await
            .map_err(storage)?
        else {
            refuse_with!(not_found(
                ErrorCode::PanelGroupRevisionNotFound,
                "revisionId",
                source.revision_id.as_str()
            ));
        };
        if found.group_public_id != source.entity_id.as_str() {
            refuse_with!(not_found(
                ErrorCode::PanelGroupRevisionNotFound,
                "revisionId",
                source.revision_id.as_str()
            ));
        }
        if u64::try_from(found.revision_number).ok() != Some(source.revision_number) {
            refuse_with!(blocking(
                ErrorCode::ConcurrencyStaleRevision,
                "source revision number changed"
            )
            .with_details(json!({
                "entityType": "panel_group",
                "entityId": source.entity_id.as_str(),
                "expectedRevision": source.revision_number,
                "actualRevision": found.revision_number,
            })));
        }
        destination.get_or_insert(found.group_row_id);
        source_rows.push(found.row_id);
        scoped.push(Scoped {
            reference: source.revision_id.as_str().to_owned(),
            target: found.group_target_row_id,
            association: found.group_association_row_id,
        });
    }
    let mut subject_rows = Vec::new();
    for subject in &request.subject_refs {
        match w::session_row(conn, subject.entity_id.as_str()).await.map_err(storage)? {
            Some(row) => {
                subject_rows.push(row);
                scoped.push(pre::scoped_session(conn, row, subject.entity_id.as_str()).await?);
            }
            None => refuse_with!(not_found(
                ErrorCode::SessionNotFound,
                "sessionId",
                subject.entity_id.as_str()
            )),
        }
    }
    let mut member_rows = Vec::new();
    for member in request.proposed_membership_refs.iter().flat_map(|l| l.iter()) {
        match w::session_row(conn, member.entity_id.as_str()).await.map_err(storage)? {
            Some(row) => {
                member_rows.push(row);
                scoped.push(pre::scoped_session(conn, row, member.entity_id.as_str()).await?);
            }
            None => refuse_with!(not_found(
                ErrorCode::SessionNotFound,
                "sessionId",
                member.entity_id.as_str()
            )),
        }
    }
    let mut lineage_rows = Vec::new();
    for pair in request.proposed_lineage.iter().flat_map(|l| l.iter()) {
        let predecessor =
            w::panel_group_row(conn, pair.predecessor_group_id.as_str()).await.map_err(storage)?;
        let successor =
            w::panel_group_row(conn, pair.successor_group_id.as_str()).await.map_err(storage)?;
        match (predecessor, successor) {
            (Some(p), Some(s)) => {
                for ((_, target, association), id) in
                    [(p, &pair.predecessor_group_id), (s, &pair.successor_group_id)]
                {
                    scoped.push(Scoped { reference: id.as_str().to_owned(), target, association });
                }
                lineage_rows.push((p.0, s.0));
            }
            (None, _) => refuse_with!(not_found(
                ErrorCode::PanelGroupNotFound,
                "panelGroupId",
                pair.predecessor_group_id.as_str()
            )),
            (_, None) => refuse_with!(not_found(
                ErrorCode::PanelGroupNotFound,
                "panelGroupId",
                pair.successor_group_id.as_str()
            )),
        }
    }

    // Target scope.
    let (scope_kind, association_row, purpose, target_rows) = match &request.target_scope {
        ManualTargetScope::SameTarget { canonical_target_id } => {
            let Some(row) =
                w::target_row(conn, canonical_target_id.as_str()).await.map_err(storage)?
            else {
                refuse_with!(not_found(
                    ErrorCode::CanonicalTargetNotFound,
                    "targetId",
                    canonical_target_id.as_str()
                ));
            };
            ("same_target", None, None, vec![row])
        }
        ManualTargetScope::ExistingCrossTarget { cross_target_association_id } => {
            let Some((association, targets)) =
                w::association_targets(conn, cross_target_association_id.as_str())
                    .await
                    .map_err(storage)?
            else {
                refuse_with!(invalid("targetScope.crossTargetAssociationId", "unknown"));
            };
            ("existing_cross_target", Some(association), None, targets)
        }
        ManualTargetScope::NewReviewedCrossTarget { canonical_target_ids, purpose } => {
            let mut rows = Vec::new();
            for target in canonical_target_ids {
                match w::target_row(conn, target.as_str()).await.map_err(storage)? {
                    Some(row) if !rows.contains(&row) => rows.push(row),
                    Some(_) => {}
                    None => refuse_with!(not_found(
                        ErrorCode::CanonicalTargetNotFound,
                        "targetId",
                        target.as_str()
                    )),
                }
            }
            if rows.len() < 2 {
                refuse_with!(invalid("targetScope.canonicalTargetIds", "too_few"));
            }
            ("new_reviewed_cross_target", None, Some(purpose.as_str().to_owned()), rows)
        }
    };
    if let Err(e) = pre::target_scope(
        None,
        &Scope { targets: &target_rows, association: association_row },
        &scoped,
    ) {
        refuse_with!(e);
    }

    // The equipment basis (freshness model in `proposal_preconditions`): the
    // representative the accepted revision keeps, the other source members
    // and each donor group's head and members.
    let mut source_members = Vec::new();
    let mut kept = None;
    for (i, row) in source_rows.iter().enumerate() {
        let revision = panels::fetch_panel_revision_by_row_id(conn, *row).await.map_err(storage)?;
        if i == 0 {
            kept = match request.relation_kind {
                ManualRelationKind::PanelAdd => Some(revision.representative_session_row_id),
                ManualRelationKind::PanelReplace => {
                    Some(if member_rows.contains(&revision.representative_session_row_id) {
                        revision.representative_session_row_id
                    } else {
                        member_rows
                            .first()
                            .copied()
                            .unwrap_or(revision.representative_session_row_id)
                    })
                }
                _ => None,
            };
        }
        source_members.extend(w::revision_session_rows(conn, *row).await.map_err(storage)?);
    }
    let mut donors = Vec::new();
    let mut donor_members = Vec::new();
    for (predecessor, _) in &lineage_rows {
        let (_, head) =
            panels::fetch_panel_group_head(conn, *predecessor).await.map_err(storage)?;
        donors.push((*predecessor, head.row_id));
        donor_members.extend(w::revision_session_rows(conn, head.row_id).await.map_err(storage)?);
    }
    if request.evidence.equipment == EvidenceTernary::Compatible {
        if let Some(reference) = kept.or_else(|| member_rows.first().copied()) {
            // The accepted revision keeps the source members of a `panel_add`.
            let mut compared = member_rows.clone();
            if request.relation_kind == ManualRelationKind::PanelAdd {
                compared.extend(source_members.iter().filter(|r| **r != reference));
            }
            if let Err(e) = pre::equipment_claim(conn, reference, &compared).await? {
                refuse_with!(e);
            }
        }
    }

    // Measurements in stored units.
    let footprint = evidence
        .footprint_coverage_percent
        .as_ref()
        .map(|v| scaled(v.get(), 10_000.0, "evidence.footprintCoveragePercent"))
        .transpose();
    let centre = evidence
        .center_separation_percent
        .as_ref()
        .map(|v| scaled(v.get(), 10_000.0, "evidence.centerSeparationPercent"))
        .transpose();
    let rotation = evidence
        .residual_sky_rotation_deg
        .as_ref()
        .map(|v| scaled(v.get(), 1e6, "evidence.residualSkyRotationDeg"))
        .transpose();
    let (footprint, centre, rotation) = match (footprint, centre, rotation) {
        (Ok(f), Ok(c), Ok(r)) => (f, c, r),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => refuse_with!(e),
    };
    if footprint.is_some_and(|v| !(0..=1_000_000).contains(&v)) {
        refuse_with!(invalid("evidence.footprintCoveragePercent", "out_of_range"));
    }
    if centre.is_some_and(|v| v < 0) {
        refuse_with!(invalid("evidence.centerSeparationPercent", "out_of_range"));
    }
    let allowed = match pre::rotation_ranges(&evidence.allowed_residual_rotation_ranges_deg) {
        Ok(ranges) => ranges,
        Err(e) => refuse_with!(e),
    };
    let mut measurements = Vec::new();
    for m in &evidence.threshold_snapshot {
        let measured = scaled(m.measured_value.get(), 1e6, "evidence.thresholdSnapshot");
        let threshold = scaled(m.threshold_value.get(), 1e6, "evidence.thresholdSnapshot");
        match (measured, threshold) {
            (Ok(measured), Ok(threshold)) => measurements.push((
                m.key.as_str().to_owned(),
                measured,
                m.unit.as_str().to_owned(),
                wire(&m.comparison)?,
                threshold,
                wire(&m.outcome)?,
            )),
            (Err(e), _) | (_, Err(e)) => refuse_with!(e),
        }
    }
    let mut keys: Vec<&str> = evidence.threshold_snapshot.iter().map(|m| m.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    if keys.len() != evidence.threshold_snapshot.len() {
        refuse_with!(invalid("evidence.thresholdSnapshot", "duplicate_key"));
    }

    // ── Writes ───────────────────────────────────────────────────────────────
    let sequence = insert_repository_change(conn, Some(command_row), at).await.map_err(storage)?;
    let config_row = w::ensure_config_revision(
        conn,
        &uuid_v7(),
        head.revision_number,
        &head.canonical_digest,
        at,
    )
    .await
    .map_err(storage)?;
    let input_digest = digest(&serde_json::to_value(evidence).map_err(internal)?);
    let target_compatibility = wire(&evidence.target_compatibility)?;
    let parity = wire(&evidence.parity)?;
    let acquisition_geometry = wire(&evidence.acquisition_geometry)?;
    let equipment = wire(&evidence.equipment)?;
    let evidence_row = w::insert_evidence(
        conn,
        &w::NewEvidence {
            public_id: evidence.evidence_id.as_str(),
            target_compatibility: &target_compatibility,
            parity: &parity,
            acquisition_geometry: &acquisition_geometry,
            equipment: &equipment,
            footprint_coverage_ppm: footprint,
            centre_separation_ppm: centre,
            residual_sky_rotation_udeg: rotation,
            settings_revision_row_id: head.row_id,
            input_digest: &input_digest,
            allowed_rotation_udeg: allowed,
            missing_codes: listed.clone(),
            measurements: measurements
                .iter()
                .map(|m| w::NewMeasurement {
                    key: &m.0,
                    measured_value_micro: m.1,
                    unit: &m.2,
                    comparison: &m.3,
                    threshold_value_micro: m.4,
                    outcome: &m.5,
                })
                .collect(),
            created_sequence: sequence,
            created_at: at,
        },
    )
    .await
    .map_err(storage)?;

    let basis_digest = digest(&json!({
        "relationKind": relation_kind,
        "sources": request.source_revision_refs,
        "subjects": request.subject_refs,
        "memberships": request.proposed_membership_refs,
        "lineage": request.proposed_lineage,
        "targetScope": request.target_scope,
    }));
    let proposal_id = uuid_v7();
    let proposal_row = proposals::insert_proposal(
        conn,
        &InsertProposal {
            public_id: &proposal_id,
            kind: "manual_relation",
            basis_digest: &basis_digest,
            evidence_digest: &input_digest,
            config_revision_row_id: config_row,
            created_sequence: sequence,
            created_at: at,
            evidence_row_id: Some(evidence_row),
            created_by_actor_row_id: Some(actor_row),
        },
    )
    .await
    .map_err(storage)?;
    w::insert_panel_revision_inputs(conn, proposal_row, &source_rows).await.map_err(storage)?;
    w::insert_session_inputs(conn, proposal_row, &subject_rows).await.map_err(storage)?;
    let basis: Vec<(i64, w::BasisRole)> = kept
        .iter()
        .map(|r| (*r, w::BasisRole::KeptRepresentative))
        .chain(member_rows.iter().map(|r| (*r, w::BasisRole::Member)))
        .chain(subject_rows.iter().map(|r| (*r, w::BasisRole::Subject)))
        .chain(source_members.iter().map(|r| (*r, w::BasisRole::SourceMember)))
        .chain(donor_members.iter().map(|r| (*r, w::BasisRole::DonorMember)))
        .collect();
    w::insert_session_evidence(conn, proposal_row, &basis).await.map_err(storage)?;
    w::insert_donor_revisions(conn, proposal_row, &donors).await.map_err(storage)?;
    w::insert_panel_memberships(conn, proposal_row, destination, &member_rows)
        .await
        .map_err(storage)?;
    let lineage_kind = match request.relation_kind {
        ManualRelationKind::PanelSplit => "split",
        ManualRelationKind::PanelMerge => "merge",
        _ => "identity_change",
    };
    w::insert_panel_lineage(conn, proposal_row, lineage_kind, &lineage_rows)
        .await
        .map_err(storage)?;
    w::insert_target_scope(conn, proposal_row, &target_rows).await.map_err(storage)?;
    w::insert_manual_review(
        conn,
        &w::NewManualReview {
            proposal_row_id: proposal_row,
            relation_kind: &relation_kind,
            review_reason: request.review_reason.as_str(),
            scope_kind,
            cross_target_association_row_id: association_row,
            purpose: purpose.as_deref(),
            created_sequence: sequence,
        },
    )
    .await
    .map_err(storage)?;

    let audit_id = uuid_v7();
    proposals::insert_proposal_audit(
        conn,
        &ProposalAudit {
            public_id: &audit_id,
            command_row_id: command_row,
            proposal_row_id: proposal_row,
            actor_row_id: actor_row,
            action: "relation_proposal.manual_created",
            outcome: "applied",
            reason_code: request.review_reason.as_str(),
            payload_json: &json!({
                "actorId": actor.as_str(),
                "proposalId": proposal_id,
                "relationKind": relation_kind,
                "targetScope": request.target_scope,
                "reviewReason": request.review_reason.as_str(),
                "evidenceId": evidence.evidence_id.as_str(),
                "missingEvidenceCodes": listed,
            })
            .to_string(),
            created_sequence: sequence,
            occurred_at: at,
        },
    )
    .await
    .map_err(storage)?;
    let event = json!({
        "event": "relation_proposal.created",
        "eventId": uuid_v7(),
        "occurredAt": at,
        "actorId": actor.as_str(),
        "commandId": request.mutation_context.command_id.as_str(),
        "entityRefs": [],
        "proposalId": proposal_id,
        "kind": "manual_relation",
        "subjectCount": subject_rows.len(),
        "basisFingerprint": basis_digest,
        "manualRelationKind": relation_kind,
        "missingEvidenceCodeCount": listed.len(),
    });
    insert_event_conn(conn, "relation_proposal.created", "user", at, &event.to_string())
        .await
        .map_err(storage)?;

    let view = reads::fetch_proposal_view(conn, &proposal_id, sequence).await.map_err(storage)?;
    Ok(Ok(ManualRelationCreateResponse {
        proposal: proposal_dto(view)?,
        audit_id: canonical(audit_id)?,
    }))
}
