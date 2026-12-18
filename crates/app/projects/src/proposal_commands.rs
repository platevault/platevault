// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 proposal commands: `relation_proposal.reject`
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Each command is one `BEGIN IMMEDIATE` transaction that records the command,
//! runs the guards against rows read in that transaction, and writes either
//! the result (state change, decision snapshot, audit row, event) or the
//! refusal (command state and one audit row). A replay of the same command
//! and payload returns the recorded response or refusal; a changed payload is
//! refused with `idempotency.payload_mismatch`.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ProposalRejectRequest, ProposalRejectResponse,
};
use contracts_core::sessions::heterogeneity::shared::{CanonicalUuid, SafeErrorDetails};
use contracts_core::sessions::heterogeneity::{CanonicalId, Digest, SafeText};
use contracts_core::ContractError;
use persistence_core::DbError;
use persistence_lifecycle::repositories::events::insert_event_conn;
use persistence_sessions::repositories::actors::ensure_spec062_actor;
use persistence_sessions::repositories::change_sequence::insert_repository_change;
use persistence_sessions::repositories::matching_settings_writes as repo;
use persistence_topology::repositories::proposal_reads as reads;
use persistence_topology::repositories::proposals::{self, ProposalAudit, RejectProposal};
use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::{Connection as _, SqliteConnection, SqlitePool};

use crate::group_queries::{bad_value, blocking, storage};
use crate::matching_settings::{code_name, digest, now, uuid_v7};
use crate::proposals::proposal_dto;

const REJECT: &str = "relation_proposal.reject";

/// What a transaction commits: the response or a refusal.
pub(crate) enum Outcome<T> {
    Applied(T),
    Refused(ContractError),
}

/// The start of a command: a replay of a recorded outcome, or a fresh
/// command row.
pub(crate) enum Started<T> {
    Replay(Result<T, ContractError>),
    Fresh { actor_row: i64, command_row: i64, at: String },
}

pub(crate) fn internal(e: impl std::fmt::Display) -> ContractError {
    ContractError::internal(e.to_string())
}

pub(crate) fn canonical(value: String) -> Result<CanonicalId, ContractError> {
    CanonicalId::try_new(value).map_err(|e| ContractError::internal(e.reason_code))
}

fn command_uuid(value: &CanonicalUuid) -> CanonicalUuid {
    value.clone()
}

/// Record the command, or replay a recorded one with the same payload.
pub(crate) async fn start<T: DeserializeOwned>(
    conn: &mut SqliteConnection,
    operation: &str,
    actor: &CanonicalId,
    command_id: &CanonicalUuid,
    request: &serde_json::Value,
) -> Result<Started<T>, ContractError> {
    let payload_digest =
        digest(&json!({ "operation": operation, "actorId": actor.as_str(), "request": request }));
    if let Some(prior) = repo::find_command(conn, command_id.as_str()).await.map_err(storage)? {
        if prior.digest != payload_digest {
            return Ok(Started::Replay(Err(blocking(
                ErrorCode::IdempotencyPayloadMismatch,
                "commandId reused",
            )
            .with_details(
                serde_json::to_value(SafeErrorDetails::Idempotency {
                    command_id: command_uuid(command_id),
                })
                .map_err(internal)?,
            ))));
        }
        let recorded = prior.response.ok_or_else(|| internal("command has no response"))?;
        return match prior.state.as_str() {
            "applied" => {
                Ok(Started::Replay(Ok(serde_json::from_str(&recorded).map_err(internal)?)))
            }
            "refused" => {
                Ok(Started::Replay(Err(serde_json::from_str(&recorded).map_err(internal)?)))
            }
            other => Err(internal(format!("command state {other}"))),
        };
    }
    let at = now();
    let actor_row = ensure_spec062_actor(conn, actor.as_str(), &at).await.map_err(storage)?;
    let command_row = repo::insert_executing_command(
        conn,
        command_id.as_str(),
        actor_row,
        operation,
        &payload_digest,
        &at,
    )
    .await
    .map_err(storage)?;
    Ok(Started::Fresh { actor_row, command_row, at })
}

/// A connection with foreign keys on, in one immediate transaction; the
/// caller runs its body on it and passes the outcome to [`finish`].
pub(crate) async fn begin(
    pool: &SqlitePool,
) -> Result<sqlx::pool::PoolConnection<sqlx::Sqlite>, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| storage(e.into()))?;
    repo::enable_foreign_keys(&mut conn).await.map_err(storage)?;
    Ok(conn)
}

/// Commit a response or its recorded refusal; any other error rolls back.
/// A transaction dropped without either rolls back too.
pub(crate) async fn finish<T>(
    txn: sqlx::Transaction<'_, sqlx::Sqlite>,
    outcome: Result<Outcome<T>, ContractError>,
) -> Result<T, ContractError> {
    match outcome {
        Ok(Outcome::Applied(response)) => {
            txn.commit().await.map_err(|e| storage(e.into()))?;
            Ok(response)
        }
        Ok(Outcome::Refused(error)) => {
            txn.commit().await.map_err(|e| storage(e.into()))?;
            Err(error)
        }
        Err(error) => {
            let _ = txn.rollback().await;
            Err(error)
        }
    }
}

/// A refusal: the command ends `refused` with the error stored for replay,
/// and one audit row names the proposal when it exists.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn refuse<T>(
    conn: &mut SqliteConnection,
    actor_row: i64,
    command_row: i64,
    proposal_row: Option<i64>,
    action: &str,
    error: ContractError,
    payload: &serde_json::Value,
) -> Result<Outcome<T>, ContractError> {
    let at = now();
    let code = code_name(error.code);
    let error_json = serde_json::to_string(&error).map_err(internal)?;
    repo::finish_command_refused(conn, command_row, &at, &code, &error_json)
        .await
        .map_err(storage)?;
    if let Some(proposal_row) = proposal_row {
        let sequence =
            insert_repository_change(conn, Some(command_row), &at).await.map_err(storage)?;
        proposals::insert_proposal_audit(
            conn,
            &ProposalAudit {
                public_id: &uuid_v7(),
                command_row_id: command_row,
                proposal_row_id: proposal_row,
                actor_row_id: actor_row,
                action,
                outcome: "refused",
                reason_code: &code,
                payload_json: &payload.to_string(),
                created_sequence: sequence,
                occurred_at: &at,
            },
        )
        .await
        .map_err(storage)?;
    }
    Ok(Outcome::Refused(error))
}

fn not_found(proposal_id: &CanonicalId) -> ContractError {
    blocking(ErrorCode::RelationProposalNotFound, "proposal not found")
        .with_details(json!({ "proposalId": proposal_id.as_str() }))
}

/// `relation_proposal.reject`, made by the trusted `actor`.
///
/// # Errors
///
/// - `relation_proposal.not_found` for an unknown proposal.
/// - `relation_proposal.not_pending` when a decision already exists.
/// - `concurrency.stale_revision` when `expectedProposalRevision` is not the
///   proposal's revision.
/// - `idempotency.payload_mismatch` when `commandId` was used for other input.
/// - a storage error.
pub async fn relation_proposal_reject(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &ProposalRejectRequest,
) -> Result<ProposalRejectResponse, ContractError> {
    let payload = serde_json::to_value(request).map_err(internal)?;
    let mut conn = begin(pool).await?;
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await.map_err(|e| storage(e.into()))?;
    let outcome = reject_inner(&mut txn, actor, request, payload).await;
    finish(txn, outcome).await
}

#[allow(clippy::too_many_lines)]
async fn reject_inner(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &ProposalRejectRequest,
    payload: serde_json::Value,
) -> Result<Outcome<ProposalRejectResponse>, ContractError> {
    let (actor_row, command_row, at) = match start::<ProposalRejectResponse>(
        conn,
        REJECT,
        actor,
        &request.mutation_context.command_id,
        &payload,
    )
    .await?
    {
        Started::Replay(Ok(response)) => return Ok(Outcome::Applied(response)),
        Started::Replay(Err(error)) => return Ok(Outcome::Refused(error)),
        Started::Fresh { actor_row, command_row, at } => (actor_row, command_row, at),
    };
    let audit_payload = json!({
        "actorId": actor.as_str(),
        "proposalId": request.proposal_id.as_str(),
        "expectedProposalRevision": request.expected_proposal_revision,
    });
    let row = match proposals::fetch_proposal_by_public_id(conn, request.proposal_id.as_str()).await
    {
        Ok(row) => row,
        Err(DbError::NotFound(_)) => {
            let error = not_found(&request.proposal_id);
            return refuse(
                conn,
                actor_row,
                command_row,
                None,
                "relation_proposal.reject",
                error,
                &audit_payload,
            )
            .await;
        }
        Err(e) => return Err(storage(e)),
    };
    if row.state != "pending" {
        let error = blocking(ErrorCode::RelationProposalNotPending, "proposal already decided")
            .with_details(
                json!({ "proposalId": request.proposal_id.as_str(), "state": row.state }),
            );
        return refuse(
            conn,
            actor_row,
            command_row,
            Some(row.row_id),
            "relation_proposal.reject",
            error,
            &audit_payload,
        )
        .await;
    }
    let expected = i64::try_from(request.expected_proposal_revision)
        .map_err(|_| bad_value("expectedProposalRevision"))?;
    if row.proposal_revision != expected {
        let error = blocking(ErrorCode::ConcurrencyStaleRevision, "proposal revision changed")
            .with_details(
                serde_json::to_value(SafeErrorDetails::StaleEntity {
                    entity_type: SafeText::try_new("relation_proposal")
                        .map_err(|e| ContractError::internal(e.reason_code))?,
                    entity_id: request.proposal_id.clone(),
                    expected_revision: request.expected_proposal_revision,
                    actual_revision: u64::try_from(row.proposal_revision)
                        .map_err(|_| bad_value("proposalRevision"))?,
                })
                .map_err(internal)?,
            );
        return refuse(
            conn,
            actor_row,
            command_row,
            Some(row.row_id),
            "relation_proposal.reject",
            error,
            &audit_payload,
        )
        .await;
    }

    let sequence = insert_repository_change(conn, Some(command_row), &at).await.map_err(storage)?;
    // Equivalent automatic proposals stay suppressed while this fingerprint
    // (kind, basis, evidence and settings revision) is unchanged.
    let fingerprint = digest(&json!({
        "kind": row.kind,
        "basisDigest": row.basis_digest,
        "evidenceDigest": row.evidence_digest,
        "configRevisionRowId": row.config_revision_row_id,
    }));
    let audit_id = uuid_v7();
    let reason = request.rejection_reason.as_str();
    let audit_row = proposals::insert_proposal_audit(
        conn,
        &ProposalAudit {
            public_id: &audit_id,
            command_row_id: command_row,
            proposal_row_id: row.row_id,
            actor_row_id: actor_row,
            action: "relation_proposal.rejected",
            outcome: "applied",
            reason_code: reason,
            payload_json: &json!({
                "actorId": actor.as_str(),
                "proposalId": request.proposal_id.as_str(),
                "rejectionReason": reason,
                "suppressionFingerprint": fingerprint,
            })
            .to_string(),
            created_sequence: sequence,
            occurred_at: &at,
        },
    )
    .await
    .map_err(storage)?;
    let decision_snapshot_id = uuid_v7();
    proposals::reject_proposal(
        conn,
        &RejectProposal {
            proposal_row_id: row.row_id,
            expected_proposal_revision: expected,
            rejection_public_id: &uuid_v7(),
            actor_row_id: actor_row,
            reason_code: reason,
            note: None,
            decided_sequence: sequence,
            decided_at: &at,
            decision_snapshot_public_id: &decision_snapshot_id,
            audit_row_id: audit_row,
        },
    )
    .await
    .map_err(storage)?;

    let view = reads::fetch_proposal_view(conn, request.proposal_id.as_str(), sequence)
        .await
        .map_err(storage)?;
    let response = ProposalRejectResponse {
        proposal: proposal_dto(view)?,
        suppression_fingerprint: Digest::try_new(fingerprint)
            .map_err(|e| ContractError::internal(e.reason_code))?,
        audit_id: canonical(audit_id)?,
    };
    let event = json!({
        "event": "relation_proposal.rejected",
        "eventId": uuid_v7(),
        "occurredAt": at,
        "actorId": actor.as_str(),
        "commandId": request.mutation_context.command_id.as_str(),
        "entityRefs": [],
        "proposalId": request.proposal_id.as_str(),
        "suppressionFingerprint": response.suppression_fingerprint.as_str(),
        "rejectionReason": reason,
    });
    insert_event_conn(conn, "relation_proposal.rejected", "user", &at, &event.to_string())
        .await
        .map_err(storage)?;
    let response_json = serde_json::to_string(&response).map_err(internal)?;
    repo::finish_command_applied(conn, command_row, &at, &response_json).await.map_err(storage)?;
    Ok(Outcome::Applied(response))
}
