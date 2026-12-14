// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 relation proposals: `relation_proposal.list`, `.query`,
//! `.manual.create` and `.reject`; `.accept` lives in
//! [`crate::relation_proposal_accept`]
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Reads follow [`crate::group_queries`]: one read transaction per request, a
//! page fixes the read watermark, and a proposal's state and revision come from
//! the visibility history at that watermark.
//!
//! Every command runs in one tracked `BEGIN IMMEDIATE` transaction that rolls
//! back on drop: it records its command row (idempotency by command ID and
//! payload digest), runs the guards against what that transaction reads, then
//! writes the result, an `audit_event` and the outbox event, or, for a refusal
//! about an existing proposal, the command row as `refused` and one refused
//! audit entry.
//!
//! shortcut: the desktop has one local principal ([`LOCAL_ACTOR_ID`]); the
//! adapter passes it, and a proposal stored before migration 3 reports it as
//! its creator. Add a real principal when the adapter has one.
//! shortcut: a manual proposal cannot be created before the first settings
//! update, because the envelope is stamped with a stored settings revision and
//! the defaults (revision 0) have no row.

use std::future::Future;
use std::pin::Pin;

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    EvidenceTernary, ManualRelationCreateRequest, ManualRelationCreateResponse, ManualRelationKind,
    ManualRelationReview, ManualTargetScope, ParityEvidence, ProposalDecision,
    ProposalDecisionKind, ProposalListRequest, ProposalQueryRequest, ProposalRejectRequest,
    ProposalRejectResponse, RelationEvidence, RelationProposal, RelationProposalKind,
    RelationProposalState, TargetCompatibility, ThresholdComparison, ThresholdMeasurement,
    ThresholdOutcome,
};
use contracts_core::sessions::heterogeneity::shared::{ContractRange, SafeErrorDetails, Violation};
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, Digest, FiniteDecimal, NonBlankSafeText, Page, Rfc3339Timestamp,
    SafeText,
};
use contracts_core::{ContractError, FieldError};
use persistence_core::DbError;
use persistence_lifecycle::repositories::events::insert_event_conn;
use persistence_sessions::repositories::actors::ensure_spec062_actor;
use persistence_sessions::repositories::change_sequence::insert_repository_change;
use persistence_sessions::repositories::matching_settings_writes as ledger;
use persistence_topology::repositories::proposals::{self, RejectProposal};
use persistence_topology::repositories::relation_proposal_commands as repo;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;
use sqlx::{Connection as _, SqliteConnection, SqlitePool};

use crate::group_queries::{
    begin_read, blocking, build_page, decode_cursor, id, read_watermark, storage, KeyPart,
};
use crate::matching_settings::{
    code_name, decimal, details, digest, now, safe, uuid_v7, LOCAL_ACTOR_ID, SETTINGS_ENTITY_ID,
};
use crate::relation_proposal_resolve::resolve_parts;

pub(crate) const OP_CREATE: &str = "relation_proposal.manual.create";
pub(crate) const OP_ACCEPT: &str = "relation_proposal.accept";
pub(crate) const OP_REJECT: &str = "relation_proposal.reject";

/// A failed command: the error to return, and whether the transaction commits
/// a recorded refusal (`refused`) or rolls back (a storage or internal fault).
pub(crate) struct Failure {
    /// Boxed: `ContractError` is large and `Failure` rides in many `Result`s.
    pub(crate) error: Box<ContractError>,
    pub(crate) refused: bool,
    /// The proposal the refused audit entry is about, when one exists.
    pub(crate) proposal_row: Option<i64>,
}

impl From<ContractError> for Failure {
    fn from(error: ContractError) -> Self {
        Self { error: Box::new(error), refused: false, proposal_row: None }
    }
}

impl From<DbError> for Failure {
    fn from(e: DbError) -> Self {
        storage(e).into()
    }
}

/// A refusal to record. `proposal_row` names the proposal to audit it against.
pub(crate) fn refuse(error: ContractError, proposal_row: Option<i64>) -> Failure {
    Failure { error: Box::new(error), refused: true, proposal_row }
}

/// The command a body runs under.
pub(crate) struct Cmd {
    pub(crate) row: i64,
    pub(crate) actor_row: i64,
    pub(crate) actor: CanonicalId,
    pub(crate) at: String,
    /// The `repository_change` of this command.
    pub(crate) sequence: i64,
    pub(crate) command_id: String,
}

pub(crate) type BodyFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send + 'a>>;

enum Begin<T> {
    Replay(Result<T, ContractError>),
    Run(Box<Cmd>),
}

async fn begin_command<R: Serialize, T: DeserializeOwned>(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    operation: &str,
    command_id: &str,
    request: &R,
) -> Result<Begin<T>, ContractError> {
    let payload =
        serde_json::to_value(request).map_err(|e| ContractError::internal(e.to_string()))?;
    let payload_digest =
        digest(&json!({ "operation": operation, "actorId": actor.as_str(), "request": payload }));
    if let Some(prior) = ledger::find_command(conn, command_id).await.map_err(storage)? {
        if prior.digest != payload_digest {
            let command_id =
                contracts_core::sessions::heterogeneity::shared::CanonicalUuid::try_new(
                    command_id.to_owned(),
                )
                .map_err(|e| ContractError::internal(e.reason_code))?;
            let error = blocking(ErrorCode::IdempotencyPayloadMismatch, "commandId reused")
                .with_details(details(&SafeErrorDetails::Idempotency { command_id })?);
            return Ok(Begin::Replay(Err(error)));
        }
        let recorded =
            prior.response.ok_or_else(|| ContractError::internal("command has no response"))?;
        let parse = |e: serde_json::Error| ContractError::internal(e.to_string());
        return match prior.state.as_str() {
            "applied" => Ok(Begin::Replay(Ok(serde_json::from_str(&recorded).map_err(parse)?))),
            "refused" => Ok(Begin::Replay(Err(serde_json::from_str(&recorded).map_err(parse)?))),
            other => Err(ContractError::internal(format!("command state {other}"))),
        };
    }
    let at = now();
    let actor_row = ensure_spec062_actor(conn, actor.as_str(), &at).await.map_err(storage)?;
    let row = ledger::insert_executing_command(
        conn,
        command_id,
        actor_row,
        operation,
        &payload_digest,
        &at,
    )
    .await
    .map_err(storage)?;
    let sequence = insert_repository_change(conn, Some(row), &at).await.map_err(storage)?;
    Ok(Begin::Run(Box::new(Cmd {
        row,
        actor_row,
        actor: actor.clone(),
        at,
        sequence,
        command_id: command_id.to_owned(),
    })))
}

/// Run one command in a `BEGIN IMMEDIATE` transaction: replay a recorded
/// outcome, or run `body` and commit its result, or commit its recorded
/// refusal, or roll back on any other failure.
pub(crate) async fn run_command<R, T>(
    pool: &SqlitePool,
    actor: &CanonicalId,
    operation: &'static str,
    command_id: &str,
    request: &R,
    body: for<'a> fn(&'a mut SqliteConnection, &'a Cmd, &'a R) -> BodyFuture<'a, T>,
) -> Result<T, ContractError>
where
    R: Serialize + Sync,
    T: Serialize + DeserializeOwned,
{
    let mut conn = pool.acquire().await.map_err(|e| storage(e.into()))?;
    ledger::enable_foreign_keys(&mut conn).await.map_err(storage)?;
    // Rolls back on drop, so a cancelled or failed command never returns an
    // open transaction to the pool.
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await.map_err(|e| storage(e.into()))?;
    let cmd = match begin_command::<R, T>(&mut txn, actor, operation, command_id, request).await {
        Ok(Begin::Replay(outcome)) => {
            txn.commit().await.map_err(|e| storage(e.into()))?;
            return outcome;
        }
        Ok(Begin::Run(cmd)) => cmd,
        Err(error) => {
            let _ = txn.rollback().await;
            return Err(error);
        }
    };
    // A refusal commits its command row and audit entry only: the body's own
    // writes go back to this savepoint first.
    sqlx::query("SAVEPOINT command_body")
        .execute(&mut *txn)
        .await
        .map_err(|e| storage(e.into()))?;
    match body(&mut txn, &cmd, request).await {
        Ok(response) => {
            let json = serde_json::to_string(&response)
                .map_err(|e| ContractError::internal(e.to_string()))?;
            ledger::finish_command_applied(&mut txn, cmd.row, &cmd.at, &json)
                .await
                .map_err(storage)?;
            txn.commit().await.map_err(|e| storage(e.into()))?;
            Ok(response)
        }
        Err(Failure { error, refused: true, proposal_row }) => {
            let rewind = sqlx::query("ROLLBACK TO command_body").execute(&mut *txn).await;
            let record = match rewind {
                Ok(_) => record_refusal(&mut txn, &cmd, operation, &error, proposal_row).await,
                Err(e) => Err(storage(e.into())),
            };
            if let Err(e) = record {
                let _ = txn.rollback().await;
                return Err(e);
            }
            txn.commit().await.map_err(|e| storage(e.into()))?;
            Err(*error)
        }
        Err(Failure { error, .. }) => {
            let _ = txn.rollback().await;
            Err(*error)
        }
    }
}

async fn record_refusal(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    operation: &str,
    error: &ContractError,
    proposal_row: Option<i64>,
) -> Result<(), ContractError> {
    let code = code_name(error.code);
    let error_json =
        serde_json::to_string(error).map_err(|e| ContractError::internal(e.to_string()))?;
    ledger::finish_command_refused(conn, cmd.row, &now(), &code, &error_json)
        .await
        .map_err(storage)?;
    if let Some(proposal_row) = proposal_row {
        let payload = json!({ "actorId": cmd.actor.as_str(), "errorCode": code }).to_string();
        repo::insert_proposal_audit(
            conn,
            &repo::ProposalAudit {
                public_id: &uuid_v7(),
                command_row_id: cmd.row,
                proposal_row_id: proposal_row,
                actor_row_id: cmd.actor_row,
                action: operation,
                outcome: "refused",
                reason_code: &code,
                payload_json: &payload,
                created_sequence: cmd.sequence,
                occurred_at: &cmd.at,
            },
        )
        .await
        .map_err(storage)?;
    }
    Ok(())
}

// ── DTO assembly ────────────────────────────────────────────────────────────

fn parse_enum<T: DeserializeOwned>(value: &str, field: &str) -> Result<T, ContractError> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|_| crate::group_queries::bad_value(field))
}

#[allow(clippy::cast_precision_loss)]
fn micro(value: i64, field: &str) -> Result<FiniteDecimal, ContractError> {
    decimal(value as f64 / 1e6, field)
}

/// A percent of a ppm value: 1 000 000 ppm is 100 %.
#[allow(clippy::cast_precision_loss)]
fn percent(ppm: i64, field: &str) -> Result<FiniteDecimal, ContractError> {
    decimal(ppm as f64 / 10_000.0, field)
}

/// The missing-evidence code a stored proposal without an envelope reports.
const NOT_RECORDED: &str = "evidence.not_recorded";

fn evidence_dto(row: repo::EvidenceRow) -> Result<RelationEvidence, ContractError> {
    let ranges = row
        .allowed_rotations
        .iter()
        .map(|&(lower, upper)| {
            Ok(ContractRange {
                min: micro(lower, "allowedResidualRotationRangesDeg")?,
                max: micro(upper, "allowedResidualRotationRangesDeg")?,
                min_inclusive: true,
                max_inclusive: true,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let codes =
        row.missing_codes.iter().map(|c| safe(c)).collect::<Result<Vec<_>, ContractError>>()?;
    let thresholds = row
        .measurements
        .iter()
        .map(|m| {
            Ok(ThresholdMeasurement {
                key: safe(&m.key)?,
                measured_value: micro(m.measured_value_micro, "measuredValue")?,
                unit: safe(&m.unit)?,
                comparison: parse_enum::<ThresholdComparison>(&m.comparison, "comparison")?,
                threshold_value: micro(m.threshold_value_micro, "thresholdValue")?,
                outcome: parse_enum::<ThresholdOutcome>(&m.outcome, "outcome")?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let bound = |e: contracts_core::sessions::heterogeneity::ValidationError| {
        ContractError::internal(e.reason_code)
    };
    Ok(RelationEvidence {
        evidence_id: id(row.public_id, "evidenceId")?,
        target_compatibility: parse_enum::<TargetCompatibility>(
            &row.target_compatibility,
            "targetCompatibility",
        )?,
        footprint_coverage_percent: row
            .footprint_coverage_ppm
            .map(|v| percent(v, "footprintCoveragePercent"))
            .transpose()?,
        center_separation_percent: row
            .centre_separation_ppm
            .map(|v| percent(v, "centerSeparationPercent"))
            .transpose()?,
        residual_sky_rotation_deg: row
            .residual_sky_rotation_udeg
            .map(|v| micro(v, "residualSkyRotationDeg"))
            .transpose()?,
        allowed_residual_rotation_ranges_deg: BoundedList::try_new(ranges).map_err(bound)?,
        parity: parse_enum::<ParityEvidence>(&row.parity, "parity")?,
        acquisition_geometry: parse_enum::<EvidenceTernary>(
            &row.acquisition_geometry,
            "acquisitionGeometry",
        )?,
        equipment: parse_enum::<EvidenceTernary>(&row.equipment, "equipment")?,
        missing_evidence_codes: BoundedList::try_new(codes).map_err(bound)?,
        threshold_snapshot: BoundedList::try_new(thresholds).map_err(bound)?,
    })
}

/// The envelope of a proposal stored without one: everything unknown.
fn unrecorded_evidence(proposal_public_id: &str) -> Result<RelationEvidence, ContractError> {
    let bound = |e: contracts_core::sessions::heterogeneity::ValidationError| {
        ContractError::internal(e.reason_code)
    };
    Ok(RelationEvidence {
        evidence_id: id(proposal_public_id.to_owned(), "evidenceId")?,
        target_compatibility: TargetCompatibility::SameTarget,
        footprint_coverage_percent: None,
        center_separation_percent: None,
        residual_sky_rotation_deg: None,
        allowed_residual_rotation_ranges_deg: BoundedList::default(),
        parity: ParityEvidence::Unknown,
        acquisition_geometry: EvidenceTernary::Unknown,
        equipment: EvidenceTernary::Unknown,
        missing_evidence_codes: BoundedList::try_new(vec![safe(NOT_RECORDED)?]).map_err(bound)?,
        threshold_snapshot: BoundedList::default(),
    })
}

fn manual_dto(
    m: repo::ManualReviewView,
    missing: &BoundedList<SafeText, 100>,
) -> Result<ManualRelationReview, ContractError> {
    let bound = |e: contracts_core::sessions::heterogeneity::ValidationError| {
        ContractError::internal(e.reason_code)
    };
    let non_blank = |v: &str, f: &str| {
        NonBlankSafeText::try_new(v.to_owned()).map_err(|_| crate::group_queries::bad_value(f))
    };
    let target_scope = match m.target_scope_kind.as_str() {
        "same_target" => ManualTargetScope::SameTarget {
            canonical_target_id: id(
                m.target_public_ids.first().cloned().unwrap_or_default(),
                "canonicalTargetId",
            )?,
        },
        "existing_cross_target" => ManualTargetScope::ExistingCrossTarget {
            cross_target_association_id: id(
                m.association_public_id.unwrap_or_default(),
                "crossTargetAssociationId",
            )?,
        },
        _ => ManualTargetScope::NewReviewedCrossTarget {
            canonical_target_ids: BoundedList::try_new(
                m.target_public_ids
                    .into_iter()
                    .map(|t| id(t, "canonicalTargetIds"))
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .map_err(bound)?,
            purpose: non_blank(&m.purpose.unwrap_or_default(), "purpose")?,
        },
    };
    Ok(ManualRelationReview {
        relation_kind: parse_enum::<ManualRelationKind>(&m.relation_kind, "relationKind")?,
        review_reason: non_blank(&m.review_reason, "reviewReason")?,
        target_scope,
        missing_evidence_codes: missing.clone(),
    })
}

/// The digest a client sends as `expectedSourceRevisionSetDigest`, and that a
/// proposal carries as `sourceRevisionSetDigest`: SHA-256 over the JSON array
/// of `[entityType, revisionId]` pairs of its source revisions, sorted.
#[must_use]
pub fn source_revision_set_digest(sources: &[(String, String)]) -> String {
    let mut sorted = sources.to_vec();
    sorted.sort();
    digest(&json!(sorted))
}

/// The `RelationProposal` of a stored proposal.
pub(crate) async fn proposal_dto(
    conn: &mut SqliteConnection,
    v: repo::ProposalView,
) -> Result<RelationProposal, ContractError> {
    let evidence = match v.evidence_row_id {
        Some(row) => evidence_dto(repo::fetch_evidence(conn, row).await.map_err(storage)?)?,
        None => unrecorded_evidence(&v.public_id)?,
    };
    let manual_relation =
        v.manual.map(|m| manual_dto(m, &evidence.missing_evidence_codes)).transpose()?;
    let decision = v
        .decision
        .map(|d| {
            Ok(ProposalDecision {
                decision: parse_enum::<ProposalDecisionKind>(&d.decision_kind, "decision")?,
                decided_at: Rfc3339Timestamp::try_new(d.decided_at)
                    .map_err(|_| crate::group_queries::bad_value("decidedAt"))?,
                reason: safe(&d.reason)?,
                audit_id: id(d.audit_public_id, "auditId")?,
            })
        })
        .transpose()?;
    let count = |n: i64, f: &str| u64::try_from(n).map_err(|_| crate::group_queries::bad_value(f));
    let source_set = repo::source_revision_ids(conn, v.row_id).await.map_err(storage)?;
    Ok(RelationProposal {
        proposal_id: id(v.public_id, "proposalId")?,
        proposal_revision: count(v.proposal_revision, "proposalRevision")?,
        kind: parse_enum::<RelationProposalKind>(&v.kind, "kind")?,
        state: parse_enum::<RelationProposalState>(&v.state, "state")?,
        source_revision_count: count(v.source_revision_count, "sourceRevisionCount")?,
        subject_count: count(v.subject_count, "subjectCount")?,
        proposed_membership_count: count(v.proposed_membership_count, "proposedMembershipCount")?,
        proposed_edge_count: count(v.proposed_edge_count, "proposedEdgeCount")?,
        proposed_lineage_count: count(v.proposed_lineage_count, "proposedLineageCount")?,
        evidence,
        matching_settings_revision: count(
            v.settings_revision_number.unwrap_or(0),
            "matchingSettingsRevision",
        )?,
        basis_fingerprint: Digest::try_new(v.basis_digest)
            .map_err(|_| crate::group_queries::bad_value("basisFingerprint"))?,
        source_revision_set_digest: Digest::try_new(source_revision_set_digest(&source_set))
            .map_err(|_| crate::group_queries::bad_value("sourceRevisionSetDigest"))?,
        created_at: Rfc3339Timestamp::try_new(v.created_at)
            .map_err(|_| crate::group_queries::bad_value("createdAt"))?,
        created_by: id(
            v.created_by_public_id.unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned()),
            "createdBy",
        )?,
        manual_relation,
        decision,
        superseded_by_proposal_id: v
            .superseded_by_public_id
            .map(|p| id(p, "supersededByProposalId"))
            .transpose()?,
    })
}

fn not_found() -> ContractError {
    blocking(ErrorCode::RelationProposalNotFound, "not found")
}

// ── Reads ───────────────────────────────────────────────────────────────────

/// `relation_proposal.query`.
///
/// # Errors
///
/// `relation_proposal.not_found` for an unknown proposal, `internal.*` for
/// storage failures.
pub async fn relation_proposal_query(
    pool: &SqlitePool,
    request: &ProposalQueryRequest,
) -> Result<RelationProposal, ContractError> {
    let mut tx = begin_read(pool).await?;
    let view = repo::fetch_proposal_view(&mut tx, request.proposal_id.as_str(), None)
        .await
        .map_err(storage)?
        .ok_or_else(not_found)?;
    proposal_dto(&mut tx, view).await
}

/// `relation_proposal.list`: proposals at the read watermark, newest first,
/// ordered `createdAt DESC, proposalId ASC`.
///
/// # Errors
///
/// `target.not_found`-style codes for unknown filter IDs,
/// `pagination.cursor_invalid` for a foreign cursor,
/// `validation.payload_too_large`, `internal.*` otherwise.
pub async fn relation_proposal_list(
    pool: &SqlitePool,
    request: &ProposalListRequest,
) -> Result<Page<RelationProposal>, ContractError> {
    const QUERY: &str = "relation_proposal.list";
    let state = request.state.map(|s| enum_name(&s)).transpose()?;
    let kind = request.kind.map(|k| enum_name(&k)).transpose()?;
    let filters = format!(
        "{state:?}|{kind:?}|{:?}|{:?}",
        request.target_id.as_ref().map(CanonicalId::as_str),
        request.subject_ref.as_ref().map(|r| (r.entity_type.as_str(), r.entity_id.as_str()))
    );
    let after = decode_cursor(&request.page, QUERY, &filters, &[KeyPart::Timestamp, KeyPart::Id])?;
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, after.as_ref().map(|(w, _)| *w)).await?;
    let mut filter = repo::ProposalFilter {
        state: state.as_deref(),
        kind: kind.as_deref(),
        target_public_id: request.target_id.as_ref().map(CanonicalId::as_str),
        ..repo::ProposalFilter::default()
    };
    if let Some(target) = &request.target_id {
        if repo::target_row(&mut tx, target.as_str()).await.map_err(storage)?.is_none() {
            return Err(blocking(ErrorCode::CanonicalTargetNotFound, "not found"));
        }
    }
    if let Some(subject) = &request.subject_ref {
        match subject.entity_type.as_str() {
            "session" => {
                let row = repo::session_ref(&mut tx, subject.entity_id.as_str())
                    .await
                    .map_err(storage)?
                    .ok_or_else(|| blocking(ErrorCode::SessionNotFound, "not found"))?;
                filter.session_row_id = Some(row.0);
            }
            "panel_group" => {
                filter.panel_group_row_id = Some(
                    repo::panel_group_row(&mut tx, subject.entity_id.as_str())
                        .await
                        .map_err(storage)?
                        .ok_or_else(|| blocking(ErrorCode::PanelGroupNotFound, "not found"))?,
                );
            }
            "mosaic" => {
                filter.mosaic_row_id = Some(
                    repo::mosaic_row(&mut tx, subject.entity_id.as_str())
                        .await
                        .map_err(storage)?
                        .ok_or_else(|| blocking(ErrorCode::MosaicNotFound, "not found"))?,
                );
            }
            _ => {
                return Err(ContractError::request_invalid(vec![FieldError {
                    field: "subjectRef.entityType".to_owned(),
                    code: "unsupported_entity_type".to_owned(),
                    message: "subjectRef names a session, panel_group or mosaic".to_owned(),
                }]));
            }
        }
    }
    let limit = request.page.limit;
    let after_key = after.as_ref().map(|(_, k)| (k[0].as_str(), k[1].as_str()));
    let views = repo::list_proposal_views(&mut tx, watermark, &filter, after_key, limit + 1)
        .await
        .map_err(storage)?;
    let mut rows = Vec::with_capacity(views.len());
    for view in views {
        let key = vec![view.created_at.clone(), view.public_id.clone()];
        rows.push((proposal_dto(&mut tx, view).await?, key));
    }
    build_page(rows, limit, QUERY, &filters, watermark)
}

fn enum_name<T: Serialize>(value: &T) -> Result<String, ContractError> {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(|| ContractError::internal("enum has no wire name"))
}

// ── Shared command helpers ──────────────────────────────────────────────────

/// A refusal of `code` with the violations on `proposal_public_id`.
pub(crate) fn violation_error(
    code: ErrorCode,
    proposal_public_id: &str,
    violation_codes: &[&str],
) -> Result<ContractError, ContractError> {
    let violations = violation_codes
        .iter()
        .map(|c| {
            Ok(Violation { code: safe(c)?, field: None, entity_ref: None, evidence_ref: None })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let error = blocking(code, "relation proposal refused");
    // The details carry the proposal ID only when it is a strict UUIDv7.
    let Ok(proposal_id) = CanonicalId::try_new(proposal_public_id.to_owned()) else {
        return Ok(error);
    };
    let violations =
        BoundedList::try_new(violations).map_err(|e| ContractError::internal(e.reason_code))?;
    Ok(error.with_details(details(&SafeErrorDetails::Violations { proposal_id, violations })?))
}

/// The stale-revision refusal: the expected revision is not the current one.
pub(crate) fn stale_proposal_revision(
    proposal_public_id: &str,
    expected: u64,
    actual: u64,
) -> Result<ContractError, ContractError> {
    let entity_id = id(proposal_public_id.to_owned(), "proposalId")?;
    Ok(blocking(ErrorCode::ConcurrencyStaleRevision, "proposal revision changed").with_details(
        details(&SafeErrorDetails::StaleEntity {
            entity_type: safe("relation_proposal")?,
            entity_id,
            expected_revision: expected,
            actual_revision: actual,
        })?,
    ))
}

pub(crate) fn invalid(field: &str, code: &str) -> ContractError {
    ContractError::request_invalid(vec![FieldError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: format!("{field}: {code}"),
    }])
}

pub(crate) fn not_pending(view: &repo::ProposalView) -> Result<ContractError, ContractError> {
    let proposal_id = id(view.public_id.clone(), "proposalId")?;
    Ok(blocking(ErrorCode::RelationProposalNotPending, "proposal already decided").with_details(
        details(&SafeErrorDetails::Entity {
            entity_type: safe(&format!("relation_proposal.{}", view.state))?,
            entity_id: proposal_id,
        })?,
    ))
}

/// Publish an outbox event.
pub(crate) async fn emit(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    topic: &str,
    mut payload: serde_json::Value,
) -> Result<(), ContractError> {
    payload["event"] = json!(topic);
    payload["eventId"] = json!(uuid_v7());
    payload["occurredAt"] = json!(cmd.at);
    payload["actorId"] = json!(cmd.actor.as_str());
    payload["commandId"] = json!(cmd.command_id);
    insert_event_conn(conn, topic, "user", &cmd.at, &payload.to_string()).await.map_err(storage)?;
    Ok(())
}

/// Record an applied command's audit entry about a proposal; returns its public ID.
pub(crate) async fn audit_applied(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    operation: &str,
    proposal_row: i64,
    reason_code: &str,
    payload: &serde_json::Value,
) -> Result<(String, i64), ContractError> {
    let public_id = uuid_v7();
    let row = repo::insert_proposal_audit(
        conn,
        &repo::ProposalAudit {
            public_id: &public_id,
            command_row_id: cmd.row,
            proposal_row_id: proposal_row,
            actor_row_id: cmd.actor_row,
            action: operation,
            outcome: "applied",
            reason_code,
            payload_json: &payload.to_string(),
            created_sequence: cmd.sequence,
            occurred_at: &cmd.at,
        },
    )
    .await
    .map_err(storage)?;
    Ok((public_id, row))
}

// ── relation_proposal.reject ────────────────────────────────────────────────

/// `relation_proposal.reject`, made by the trusted `actor`.
///
/// # Errors
///
/// - `relation_proposal.not_found` for an unknown proposal.
/// - `relation_proposal.not_pending` when a decision exists.
/// - `concurrency.stale_revision` when `expectedProposalRevision` is not current.
/// - `idempotency.payload_mismatch` when `commandId` was used for other input.
pub async fn relation_proposal_reject(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &ProposalRejectRequest,
) -> Result<ProposalRejectResponse, ContractError> {
    run_command(
        pool,
        actor,
        OP_REJECT,
        request.mutation_context.command_id.as_str(),
        request,
        |conn, cmd, req| Box::pin(reject_body(conn, cmd, req)),
    )
    .await
}

async fn reject_body(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    request: &ProposalRejectRequest,
) -> Result<ProposalRejectResponse, Failure> {
    let public_id = request.proposal_id.as_str();
    let view = repo::fetch_proposal_view(conn, public_id, None)
        .await?
        .ok_or_else(|| refuse(not_found(), None))?;
    if view.state != "pending" {
        return Err(refuse(not_pending(&view)?, Some(view.row_id)));
    }
    let actual = u64::try_from(view.proposal_revision).unwrap_or(0);
    if actual != request.expected_proposal_revision {
        return Err(refuse(
            stale_proposal_revision(public_id, request.expected_proposal_revision, actual)?,
            Some(view.row_id),
        ));
    }
    let reason = request.rejection_reason.as_str();
    let (audit_public_id, audit_row) = audit_applied(
        conn,
        cmd,
        OP_REJECT,
        view.row_id,
        "rejected",
        &json!({ "actorId": cmd.actor.as_str(), "rejectionReason": reason }),
    )
    .await?;
    let config: i64 =
        sqlx::query_scalar("SELECT config_revision_row_id FROM relation_proposal WHERE row_id = ?")
            .bind(view.row_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| storage(e.into()))?;
    let evidence_digest: String =
        sqlx::query_scalar("SELECT evidence_digest FROM relation_proposal WHERE row_id = ?")
            .bind(view.row_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| storage(e.into()))?;
    proposals::reject_proposal(
        conn,
        &RejectProposal {
            proposal_row_id: view.row_id,
            expected_proposal_revision: view.proposal_revision,
            rejection_public_id: &uuid_v7(),
            actor_row_id: cmd.actor_row,
            reason_code: reason,
            note: Some(reason),
            decided_sequence: cmd.sequence,
            decided_at: &cmd.at,
            decision_snapshot_public_id: &uuid_v7(),
            audit_row_id: audit_row,
        },
    )
    .await?;
    // The fingerprint is what suppresses an equivalent automatic proposal:
    // its basis, its evidence and the configuration it was generated under.
    let fingerprint = digest(&json!({
        "kind": view.kind,
        "basisDigest": view.basis_digest,
        "evidenceDigest": evidence_digest,
        "configRevisionRow": config,
    }));
    emit(
        conn,
        cmd,
        "relation_proposal.rejected",
        json!({
            "proposalId": public_id,
            "suppressionFingerprint": fingerprint,
            "rejectionReason": reason,
        }),
    )
    .await?;
    let view = repo::fetch_proposal_view(conn, public_id, None)
        .await?
        .ok_or_else(|| ContractError::internal("proposal vanished"))?;
    Ok(ProposalRejectResponse {
        proposal: proposal_dto(conn, view).await?,
        suppression_fingerprint: Digest::try_new(fingerprint)
            .map_err(|e| ContractError::internal(e.reason_code))?,
        audit_id: id(audit_public_id, "auditId")?,
    })
}

// ── relation_proposal.manual.create ─────────────────────────────────────────

/// `relation_proposal.manual.create`, made by the trusted `actor`.
///
/// # Errors
///
/// - `concurrency.stale_revision` when `expectedMatchingSettingsRevision` is
///   not the accepted settings revision.
/// - `matching_settings.revision_not_found` before the first settings update.
/// - `session.not_found`, `panel_group.not_found`, `panel_group.revision_not_found`,
///   `mosaic.not_found`, `mosaic.revision_not_found`, `target.not_found` for
///   unknown references.
/// - `relation_proposal.manual_evidence_disclosure_incomplete` when the
///   evidence leaves a required measurement unavailable without its code.
/// - `relation_proposal.invalid_membership` when a subject or output is outside
///   the declared target scope.
/// - `validation.request_invalid` for an out-of-range envelope value, an
///   unsupported entity type, or a reused evidence or edge ID.
pub async fn relation_proposal_manual_create(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &ManualRelationCreateRequest,
) -> Result<ManualRelationCreateResponse, ContractError> {
    run_command(
        pool,
        actor,
        OP_CREATE,
        request.mutation_context.command_id.as_str(),
        request,
        |conn, cmd, req| Box::pin(create_body(conn, cmd, req)),
    )
    .await
}

/// The codes the envelope must list: every geometry or orientation measurement
/// it does not carry. The names are the ones the manual relation dialog offers.
fn required_missing_codes(e: &RelationEvidence) -> Vec<&'static str> {
    let mut codes = Vec::new();
    if e.footprint_coverage_percent.is_none() || e.center_separation_percent.is_none() {
        codes.push("footprint.unavailable");
    }
    if e.residual_sky_rotation_deg.is_none() {
        codes.push("orientation.unavailable");
    }
    if e.parity == ParityEvidence::Unknown {
        codes.push("parity.unknown");
    }
    if e.acquisition_geometry == EvidenceTernary::Unknown {
        codes.push("geometry.unresolved");
    }
    codes
}

/// A decimal in stored units, or the field it broke.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn stored(value: FiniteDecimal, scale: f64, field: &str) -> Result<i64, ContractError> {
    let scaled = (value.get() * scale).round();
    if scaled.abs() > 9.0e15 {
        return Err(invalid(field, "out_of_range"));
    }
    Ok(scaled as i64)
}

/// The request's envelope in stored units, stamped with `settings_row`.
fn evidence_row(
    e: &RelationEvidence,
    settings_row: i64,
) -> Result<repo::EvidenceRow, ContractError> {
    let bounded = |v: Option<FiniteDecimal>, scale: f64, field: &str, max: Option<i64>| {
        v.map(|v| {
            let n = stored(v, scale, field)?;
            if n < 0 || max.is_some_and(|m| n > m) {
                return Err(invalid(field, "out_of_range"));
            }
            Ok(n)
        })
        .transpose()
    };
    let allowed_rotations = e
        .allowed_residual_rotation_ranges_deg
        .iter()
        .map(|r| {
            let field = "evidence.allowedResidualRotationRangesDeg";
            if !r.min_inclusive || !r.max_inclusive {
                return Err(invalid(field, "closed_ranges_only"));
            }
            let (lower, upper) = (stored(r.min, 1e6, field)?, stored(r.max, 1e6, field)?);
            if lower > upper {
                return Err(invalid(field, "range_inverted"));
            }
            Ok((lower, upper))
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let measurements = e
        .threshold_snapshot
        .iter()
        .map(|m| {
            let field = "evidence.thresholdSnapshot";
            let measured = stored(m.measured_value, 1e6, field)?;
            let threshold = stored(m.threshold_value, 1e6, field)?;
            let source = digest(&json!({
                "key": m.key, "measured": measured, "unit": m.unit,
                "comparison": m.comparison, "threshold": threshold, "outcome": m.outcome,
            }));
            Ok(repo::MeasurementRow {
                key: m.key.as_str().to_owned(),
                measured_value_micro: measured,
                unit: m.unit.as_str().to_owned(),
                comparison: enum_name(&m.comparison)?,
                threshold_value_micro: threshold,
                outcome: enum_name(&m.outcome)?,
                source_evidence_digest: source,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    let mut keys: Vec<&str> = e.threshold_snapshot.iter().map(|m| m.key.as_str()).collect();
    keys.sort_unstable();
    if keys.windows(2).any(|w| w[0] == w[1]) {
        return Err(invalid("evidence.thresholdSnapshot", "duplicate_key"));
    }
    let row = repo::EvidenceRow {
        public_id: e.evidence_id.as_str().to_owned(),
        target_compatibility: enum_name(&e.target_compatibility)?,
        parity: enum_name(&e.parity)?,
        acquisition_geometry: enum_name(&e.acquisition_geometry)?,
        equipment: enum_name(&e.equipment)?,
        footprint_coverage_ppm: bounded(
            e.footprint_coverage_percent,
            10_000.0,
            "evidence.footprintCoveragePercent",
            Some(1_000_000),
        )?,
        centre_separation_ppm: bounded(
            e.center_separation_percent,
            10_000.0,
            "evidence.centerSeparationPercent",
            None,
        )?,
        residual_sky_rotation_udeg: e
            .residual_sky_rotation_deg
            .map(|v| stored(v, 1e6, "evidence.residualSkyRotationDeg"))
            .transpose()?,
        settings_revision_row_id: settings_row,
        input_digest: String::new(),
        missing_codes: e.missing_evidence_codes.iter().map(|c| c.as_str().to_owned()).collect(),
        allowed_rotations,
        measurements,
    };
    let input_digest = digest(&json!({
        "targetCompatibility": row.target_compatibility, "parity": row.parity,
        "acquisitionGeometry": row.acquisition_geometry, "equipment": row.equipment,
        "footprintPpm": row.footprint_coverage_ppm, "centrePpm": row.centre_separation_ppm,
        "rotationUdeg": row.residual_sky_rotation_udeg, "missing": row.missing_codes,
        "ranges": row.allowed_rotations,
        "measurements": row.measurements.iter().map(|m| &m.source_evidence_digest).collect::<Vec<_>>(),
    }));
    Ok(repo::EvidenceRow { input_digest, ..row })
}

/// The scope a manual proposal declares, with its target and association rows.
pub(crate) struct Scope {
    pub(crate) kind: &'static str,
    pub(crate) target_rows: Vec<i64>,
    pub(crate) association_row: Option<i64>,
    pub(crate) purpose: Option<String>,
}

async fn resolve_scope(
    conn: &mut SqliteConnection,
    scope: &ManualTargetScope,
) -> Result<Scope, Failure> {
    let target = |row: Option<i64>| {
        row.ok_or_else(|| blocking(ErrorCode::CanonicalTargetNotFound, "target not found"))
    };
    Ok(match scope {
        ManualTargetScope::SameTarget { canonical_target_id } => Scope {
            kind: "same_target",
            target_rows: vec![target(repo::target_row(conn, canonical_target_id.as_str()).await?)?],
            association_row: None,
            purpose: None,
        },
        ManualTargetScope::ExistingCrossTarget { cross_target_association_id } => {
            let row = repo::association_row(conn, cross_target_association_id.as_str())
                .await?
                .ok_or_else(|| invalid("targetScope.crossTargetAssociationId", "not_found"))?;
            Scope {
                kind: "existing_cross_target",
                target_rows: repo::association_target_rows(conn, row).await?,
                association_row: Some(row),
                purpose: None,
            }
        }
        ManualTargetScope::NewReviewedCrossTarget { canonical_target_ids, purpose } => {
            let mut rows = Vec::new();
            for t in canonical_target_ids {
                let row = target(repo::target_row(conn, t.as_str()).await?)?;
                if !rows.contains(&row) {
                    rows.push(row);
                }
            }
            Scope {
                kind: "new_reviewed_cross_target",
                target_rows: rows,
                association_row: None,
                purpose: Some(purpose.as_str().to_owned()),
            }
        }
    })
}

/// Whether a group (by target and association) belongs to the scope. An
/// existing association holds its own groups and every group of its targets.
pub(crate) fn in_scope(scope: &Scope, target: Option<i64>, association: Option<i64>) -> bool {
    match scope.kind {
        "existing_cross_target" => {
            association == scope.association_row
                || target.is_some_and(|t| scope.target_rows.contains(&t))
        }
        _ => target.is_some_and(|t| scope.target_rows.contains(&t)),
    }
}

/// [`in_scope`] for a panel group that a panel relation changes: under an
/// existing association only its own groups qualify, because a group's target
/// columns are fixed when it is created.
pub(crate) fn panel_in_scope(scope: &Scope, target: Option<i64>, association: Option<i64>) -> bool {
    if scope.kind == "existing_cross_target" {
        return association == scope.association_row;
    }
    in_scope(scope, target, association)
}

pub(crate) fn kind_is_panel(kind: ManualRelationKind) -> bool {
    matches!(
        kind,
        ManualRelationKind::PanelAdd
            | ManualRelationKind::PanelReplace
            | ManualRelationKind::PanelSplit
            | ManualRelationKind::PanelMerge
    )
}

pub(crate) fn kind_is_mosaic_lineage(kind: ManualRelationKind) -> bool {
    matches!(kind, ManualRelationKind::MosaicSplit | ManualRelationKind::MosaicMerge)
}

pub(crate) fn lineage_kind(kind: ManualRelationKind) -> &'static str {
    match kind {
        ManualRelationKind::PanelSplit | ManualRelationKind::MosaicSplit => "split",
        ManualRelationKind::PanelMerge | ManualRelationKind::MosaicMerge => "merge",
        _ => "identity_change",
    }
}

#[allow(clippy::too_many_lines)]
async fn create_body(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    request: &ManualRelationCreateRequest,
) -> Result<ManualRelationCreateResponse, Failure> {
    // A split needs a per-successor mapping of the proposed members that the
    // request cannot carry, so a split could never be accepted: refuse it here.
    if matches!(
        request.relation_kind,
        ManualRelationKind::PanelSplit | ManualRelationKind::MosaicSplit
    ) {
        return Err(refuse(invalid("relationKind", "split_unsupported"), None));
    }
    // The envelope was measured under the accepted settings revision.
    let Some((settings_row, settings_number)) = repo::settings_head(conn).await? else {
        return Err(refuse(
            blocking(ErrorCode::MatchingSettingsRevisionNotFound, "no settings revision is stored")
                .with_details(json!({ "revision": 0 })),
            None,
        ));
    };
    let actual = u64::try_from(settings_number).unwrap_or(0);
    if actual != request.expected_matching_settings_revision {
        let entity_id = id(SETTINGS_ENTITY_ID.to_owned(), "settingsEntityId")?;
        return Err(refuse(
            blocking(ErrorCode::ConcurrencyStaleRevision, "settings revision changed")
                .with_details(details(&SafeErrorDetails::StaleEntity {
                    entity_type: safe("matching_settings")?,
                    entity_id,
                    expected_revision: request.expected_matching_settings_revision,
                    actual_revision: actual,
                })?),
            None,
        ));
    }
    let listed: Vec<&str> =
        request.evidence.missing_evidence_codes.iter().map(SafeText::as_str).collect();
    let absent: Vec<&'static str> = required_missing_codes(&request.evidence)
        .into_iter()
        .filter(|c| !listed.contains(c))
        .collect();
    if !absent.is_empty() {
        return Err(refuse(
            blocking(
                ErrorCode::RelationProposalManualEvidenceDisclosureIncomplete,
                "a missing measurement is not disclosed",
            )
            .with_details(json!({ "missingEvidenceCodes": absent })),
            None,
        ));
    }
    let evidence = evidence_row(&request.evidence, settings_row)?;
    if repo::evidence_public_id_exists(conn, &evidence.public_id).await? {
        return Err(refuse(invalid("evidence.evidenceId", "already_used"), None));
    }
    let scope = resolve_scope(conn, &request.target_scope).await?;
    let proposal_public_id = uuid_v7();
    let evidence_row_id = repo::insert_evidence(conn, &evidence, cmd.sequence, &cmd.at).await?;
    let created = resolve_parts(conn, request, &scope, &proposal_public_id, cmd).await?;
    let sources: Vec<(String, String)> = {
        let mut v = Vec::new();
        for r in &request.source_revision_refs {
            v.push((r.entity_type.as_str().to_owned(), r.revision_id.as_str().to_owned()));
        }
        v.sort();
        v
    };
    let basis_digest = digest(&json!({
        "kind": "manual_relation",
        // A manual proposal is a deliberate review: its own ID keeps an earlier,
        // rejected one with the same content from blocking a fresh review
        // under UNIQUE(kind, basis_digest, evidence_digest, config revision).
        "proposalId": proposal_public_id,
        "relationKind": request.relation_kind,
        "sources": sources,
        "subjects": request.subject_refs.iter().map(|s| (s.entity_type.as_str(), s.entity_id.as_str())).collect::<Vec<_>>(),
        "members": request.proposed_membership_refs.as_ref().map(|m| m.iter().map(|e| e.entity_id.as_str()).collect::<Vec<_>>()),
        "edges": request.proposed_edges.as_ref().map(|m| m.iter().map(|e| e.edge_id.as_str()).collect::<Vec<_>>()),
        "lineage": request.proposed_lineage.as_ref().map(|m| m.iter().map(|l| (l.predecessor_group_id.as_str(), l.successor_group_id.as_str())).collect::<Vec<_>>()),
        "scope": request.target_scope,
    }));
    let created_by = cmd.actor_row;
    let proposal_row = repo::insert_manual_proposal(
        conn,
        &repo::NewManualProposal {
            public_id: &proposal_public_id,
            basis_digest: &basis_digest,
            evidence_digest: &evidence.input_digest,
            config_revision_row_id: created.max_config_row,
            evidence_row_id,
            created_by_actor_row_id: created_by,
            created_sequence: cmd.sequence,
            created_at: &cmd.at,
            review: repo::ManualReviewRow {
                relation_kind: enum_name(&request.relation_kind)?,
                review_reason: request.review_reason.as_str().to_owned(),
                target_scope_kind: scope.kind.to_owned(),
                association_row_id: scope.association_row,
                purpose: scope.purpose.clone(),
            },
            parts: created.parts,
        },
    )
    .await?;
    let (audit_public_id, _) = audit_applied(
        conn,
        cmd,
        OP_CREATE,
        proposal_row,
        "manual_relation_created",
        &json!({
            "actorId": cmd.actor.as_str(),
            "relationKind": request.relation_kind,
            "targetScope": request.target_scope,
            "reviewReason": request.review_reason.as_str(),
            "evidenceId": evidence.public_id,
            "missingEvidenceCodes": evidence.missing_codes,
        }),
    )
    .await?;
    emit(
        conn,
        cmd,
        "relation_proposal.created",
        json!({
            "proposalId": proposal_public_id,
            "kind": "manual_relation",
            "subjectCount": request.subject_refs.len(),
            "basisFingerprint": basis_digest,
            "manualRelationKind": request.relation_kind,
            "missingEvidenceCodeCount": evidence.missing_codes.len(),
        }),
    )
    .await?;
    let view = repo::fetch_proposal_view(conn, &proposal_public_id, None)
        .await?
        .ok_or_else(|| ContractError::internal("proposal vanished"))?;
    Ok(ManualRelationCreateResponse {
        proposal: proposal_dto(conn, view).await?,
        audit_id: id(audit_public_id, "auditId")?,
    })
}
