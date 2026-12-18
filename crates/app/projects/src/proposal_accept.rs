// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `relation_proposal.accept`
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! One `BEGIN IMMEDIATE` transaction runs [`preconditions`], the one check of
//! every invariant acceptance guards, and then applies the proposal: a
//! successor panel revision, the retirement of every panel group whose
//! sessions move, the lineage between them, the decision snapshot with its
//! reference rows, an audit row and the events. A failed guard stores a
//! refusal and changes nothing else. Same replay rules as
//! [`crate::proposal_commands`].
//!
//! `expectedSourceRevisionSetDigest` is [`source_revision_set_digest`] over
//! the proposal's source panel revision IDs.
//!
//! shortcut: only `panel_add` and `panel_replace` manual proposals in a
//! `same_target` scope are accepted; every other kind or scope is refused
//! with `validation.request_invalid`. A split or merge needs destination
//! groups the stored proposal does not name yet, a cross-target scope needs
//! the association written with the group link, and mosaic kinds need the
//! topology engine for edges.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ProposalAcceptRequest, ProposalAcceptResponse, RelationDecisionCounts,
};
use contracts_core::sessions::heterogeneity::CanonicalId;
use contracts_core::ContractError;
use persistence_core::DbError;
use persistence_lifecycle::repositories::events::insert_event_conn;
use persistence_sessions::repositories::change_sequence::insert_repository_change;
use persistence_sessions::repositories::matching_settings_writes as repo;
use persistence_topology::repositories::panels::{
    self, AppendPanelRevision, PanelGroupRevisionRow, PanelGroupRow, RetirePanelGroup,
};
use persistence_topology::repositories::proposal_reads as reads;
use persistence_topology::repositories::proposal_writes as w;
use persistence_topology::repositories::proposals::{self, AcceptProposal, ProposalAudit};
use serde_json::json;
use sqlx::{Connection as _, SqliteConnection, SqlitePool};

use crate::group_queries::{blocking, storage};
use crate::matching_settings::{digest, now, uuid_v7};
use crate::proposal_commands::{
    begin, canonical, finish, internal, refuse, start, Outcome, Started,
};
use crate::proposal_preconditions::{self as pre, invalid, membership_refused, Scope};
use crate::proposals::proposal_dto;

const OPERATION: &str = "relation_proposal.accept";

/// The digest a caller sends as `expectedSourceRevisionSetDigest`: the
/// source panel revision public IDs, sorted, as one JSON array.
#[must_use]
pub fn source_revision_set_digest(revision_ids: &[String]) -> String {
    let mut ids = revision_ids.to_vec();
    ids.sort_unstable();
    digest(&json!(ids))
}

/// `relation_proposal.accept`, made by the trusted `actor`.
///
/// # Errors
///
/// - `relation_proposal.not_found`, `relation_proposal.not_pending`.
/// - `concurrency.stale_revision` for another `expectedProposalRevision`.
/// - `relation_proposal.stale` when the source digest differs, a source or
///   donor revision is no longer its group's accepted head (a `panel_group`
///   ref), the representative the revision would keep is not the stamped
///   one, or a basis session's metadata- or equipment-resolution head moved
///   since the proposal was written (a `session` ref). The basis is listed in
///   the freshness model of [`crate::proposal_preconditions`].
/// - `relation_proposal.invalid_membership` when the scope does not name the
///   group's target, a session is outside the scope, a session is already in
///   an active group that the proposal does not retire, a moving group keeps
///   sessions that stay behind, or the result holds a superseded session with
///   its replacement. Each violation names its `reason`.
/// - `relation_proposal.lineage_cycle` for a lineage edge that closes a cycle.
/// - `validation.request_invalid` for an unsupported kind or scope.
/// - `idempotency.payload_mismatch`, and storage errors.
pub async fn relation_proposal_accept(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &ProposalAcceptRequest,
) -> Result<ProposalAcceptResponse, ContractError> {
    let payload = serde_json::to_value(request).map_err(internal)?;
    let mut conn = begin(pool).await?;
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await.map_err(|e| storage(e.into()))?;
    let outcome = accept_inner(&mut txn, actor, request, &payload).await;
    finish(txn, outcome).await
}

async fn accept_inner(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &ProposalAcceptRequest,
    payload: &serde_json::Value,
) -> Result<Outcome<ProposalAcceptResponse>, ContractError> {
    let (actor_row, command_row, at) = match start::<ProposalAcceptResponse>(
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
    let inputs = w::proposal_inputs(conn, request.proposal_id.as_str()).await.map_err(storage)?;
    match apply(conn, actor, request, inputs.as_ref(), actor_row, command_row, &at).await? {
        Ok(response) => {
            let json = serde_json::to_string(&response).map_err(internal)?;
            repo::finish_command_applied(conn, command_row, &now(), &json)
                .await
                .map_err(storage)?;
            Ok(Outcome::Applied(response))
        }
        Err(error) => {
            let audit = json!({
                "actorId": actor.as_str(),
                "proposalId": request.proposal_id.as_str(),
            });
            refuse(
                conn,
                actor_row,
                command_row,
                inputs.map(|i| i.row_id),
                "relation_proposal.accept",
                error,
                &audit,
            )
            .await
        }
    }
}

/// What [`preconditions`] proved and the writes need.
struct Plan<'a> {
    inputs: &'a w::ProposalInputs,
    expected: i64,
    group: PanelGroupRow,
    head: PanelGroupRevisionRow,
    /// The accepted membership, in order.
    members: Vec<i64>,
    /// The stamped kept representative of the accepted revision.
    representative: i64,
    /// `(group row, head generation)` of every group this proposal retires.
    moving: Vec<(i64, i64)>,
}

/// Every invariant acceptance guards, checked in one place inside the accept
/// transaction, before any write: proposal state and revision, supported
/// kind and scope, the source digest and head, target identity, session
/// evidence freshness, membership, supersession pairs and lineage cycles.
/// The outer `Err` is a storage failure; the inner `Err` the refusal of the
/// first invariant that fails.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
async fn preconditions<'a>(
    conn: &mut SqliteConnection,
    request: &ProposalAcceptRequest,
    inputs: Option<&'a w::ProposalInputs>,
) -> Result<Result<Plan<'a>, ContractError>, ContractError> {
    macro_rules! refuse_with {
        ($e:expr) => {
            return Ok(Err($e))
        };
    }
    macro_rules! guard {
        ($e:expr) => {
            match $e {
                Ok(v) => v,
                Err(e) => return Ok(Err(e)),
            }
        };
    }
    let proposal_id = request.proposal_id.as_str();
    let Some(inputs) = inputs else {
        refuse_with!(blocking(ErrorCode::RelationProposalNotFound, "proposal not found")
            .with_details(json!({ "proposalId": proposal_id })));
    };
    if inputs.state != "pending" {
        refuse_with!(blocking(ErrorCode::RelationProposalNotPending, "proposal already decided")
            .with_details(json!({ "proposalId": proposal_id, "state": inputs.state })));
    }
    let expected = i64::try_from(request.expected_proposal_revision)
        .map_err(|_| internal("expectedProposalRevision"))?;
    if inputs.revision != expected {
        refuse_with!(blocking(ErrorCode::ConcurrencyStaleRevision, "proposal revision changed")
            .with_details(json!({
                "entityType": "relation_proposal",
                "entityId": proposal_id,
                "expectedRevision": request.expected_proposal_revision,
                "actualRevision": inputs.revision,
            })));
    }
    let replace = match inputs.manual.as_ref() {
        Some((relation, scope)) if scope == "same_target" => match relation.as_str() {
            "panel_add" => false,
            "panel_replace" => true,
            _ => refuse_with!(invalid("proposalId", "unsupported_kind")),
        },
        _ => refuse_with!(invalid("proposalId", "unsupported_scope")),
    };
    let [(source_revision_row, _)] = inputs.source_panel_revisions.as_slice() else {
        refuse_with!(invalid("proposalId", "unsupported_kind"));
    };
    let source_ids: Vec<String> =
        inputs.source_panel_revisions.iter().map(|r| r.1.clone()).collect();
    let digest_matches = source_revision_set_digest(&source_ids)
        == request.expected_source_revision_set_digest.as_str();

    // The source revision is still its group's accepted head.
    let (group, head) = guard!(pre::source_head(conn, proposal_id, *source_revision_row).await?);
    if !digest_matches {
        let refs: Vec<_> = source_ids
            .iter()
            .map(|id| json!({ "entityType": "panel_group", "entityId": group.public_id, "revisionId": id, "revisionNumber": head.revision_number }))
            .collect();
        refuse_with!(pre::stale(proposal_id, &refs));
    }

    // Target identity: a same-target scope names exactly the group's target,
    // and every subject and member is of it.
    if group.canonical_target_row_id.is_none()
        || inputs.scope_targets.as_slice() != [group.canonical_target_row_id.unwrap_or_default()]
    {
        refuse_with!(membership_refused(
            Some(proposal_id),
            &[json!({ "ref": group.public_id, "reason": "scope_target_mismatch" })],
        ));
    }
    let mut scoped = Vec::new();
    for (row, id) in inputs.subject_sessions.iter().chain(&inputs.member_sessions) {
        scoped.push(pre::scoped_session(conn, *row, id).await?);
    }
    guard!(pre::target_scope(
        Some(proposal_id),
        &Scope { targets: &inputs.scope_targets, association: None },
        &scoped,
    ));

    // Every donor group keeps the head stamped when the proposal was written.
    guard!(pre::donor_heads(conn, proposal_id, &inputs.lineage, &inputs.donor_revisions).await?);

    // Every basis session keeps the evidence revision the proposal used.
    let mut referenced = inputs.subject_sessions.clone();
    for member in &inputs.member_sessions {
        if !referenced.iter().any(|(row, _)| row == &member.0) {
            referenced.push(member.clone());
        }
    }
    guard!(pre::session_evidence(conn, proposal_id, &referenced, &inputs.session_evidence).await?);

    // Membership: every proposed session sits either in the source group or
    // in a group this proposal retires into it.
    let mut violations = Vec::new();
    let mut moving: Vec<(i64, i64)> = Vec::new(); // (group row, head generation)
    for (session_row, session_id) in &inputs.member_sessions {
        match panels::find_active_panel_group_for_session(conn, *session_row)
            .await
            .map_err(storage)?
        {
            Some((holder, _, _, _)) if holder == group.row_id => {
                if !replace {
                    violations.push(json!({ "ref": session_id, "reason": "already_member" }));
                }
            }
            Some((holder, _, _, _)) => {
                if !inputs.lineage.contains(&(holder, group.row_id)) {
                    violations.push(json!({ "ref": session_id, "reason": "in_another_group" }));
                } else if !moving.iter().any(|(g, _)| *g == holder) {
                    let (holder_group, _) =
                        panels::fetch_panel_group_head(conn, holder).await.map_err(storage)?;
                    moving.push((holder, holder_group.head_generation));
                }
            }
            None => {}
        }
    }
    // Every retired group moves whole: none of its sessions stay behind.
    for (holder, _) in &moving {
        let (_, moving_head) =
            panels::fetch_panel_group_head(conn, *holder).await.map_err(storage)?;
        let moving_members =
            w::revision_session_rows(conn, moving_head.row_id).await.map_err(storage)?;
        if moving_members.iter().any(|m| !inputs.member_sessions.iter().any(|(row, _)| row == m)) {
            violations
                .push(json!({ "ref": moving_head.public_id, "reason": "members_left_behind" }));
        }
    }
    for (predecessor, successor) in &inputs.lineage {
        if *successor != group.row_id || !moving.iter().any(|(g, _)| g == predecessor) {
            violations.push(json!({ "ref": group.public_id, "reason": "lineage_unused" }));
        }
    }
    if !violations.is_empty() {
        refuse_with!(membership_refused(Some(proposal_id), &violations));
    }

    // The accepted membership holds no superseded session with its
    // replacement (FR-046).
    let head_members = w::revision_session_rows(conn, head.row_id).await.map_err(storage)?;
    let mut members: Vec<i64> = if replace { Vec::new() } else { head_members };
    for (session_row, _) in &inputs.member_sessions {
        if !members.contains(session_row) {
            members.push(*session_row);
        }
    }
    guard!(pre::no_supersession_pair(conn, proposal_id, &members).await?);
    let representative = if members.contains(&head.representative_session_row_id) {
        head.representative_session_row_id
    } else {
        *members.first().ok_or_else(|| internal("empty panel revision"))?
    };
    guard!(
        pre::kept_representative(conn, proposal_id, &inputs.session_evidence, representative)
            .await?
    );

    for (holder, _) in &moving {
        if panels::lineage_cycle_exists(conn, *holder, group.row_id).await.map_err(storage)? {
            refuse_with!(blocking(ErrorCode::RelationProposalLineageCycle, "lineage would cycle")
                .with_details(json!({
                    "proposalId": proposal_id,
                    "groupCount": 2,
                    "groupIds": [group.public_id],
                    "truncated": false,
                })));
        }
    }
    Ok(Ok(Plan { inputs, expected, group, head, members, representative, moving }))
}

/// Check [`preconditions`] and apply the proposal. The outer `Err` rolls back
/// (storage); the inner `Err` is a refusal to record.
#[allow(clippy::too_many_lines)]
async fn apply(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &ProposalAcceptRequest,
    inputs: Option<&w::ProposalInputs>,
    actor_row: i64,
    command_row: i64,
    at: &str,
) -> Result<Result<ProposalAcceptResponse, ContractError>, ContractError> {
    let plan = match preconditions(conn, request, inputs).await? {
        Ok(plan) => plan,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let Plan { inputs, expected, group, head, members, representative, moving } = plan;
    let proposal_id = request.proposal_id.as_str();

    // ── Writes ───────────────────────────────────────────────────────────────
    let sequence = insert_repository_change(conn, Some(command_row), at).await.map_err(storage)?;
    let ordered: Vec<(i64, i64)> = members
        .iter()
        .enumerate()
        .map(|(i, row)| (*row, i64::try_from(i).unwrap_or(i64::MAX)))
        .collect();
    let revision_public_id = uuid_v7();
    let new_revision = panels::append_panel_revision(
        conn,
        &AppendPanelRevision {
            revision_public_id: &revision_public_id,
            panel_group_row_id: group.row_id,
            parent_revision_row_id: head.row_id,
            current_revision_number: head.revision_number,
            members: &ordered,
            representative_session_row_id: representative,
            proposal_row_id: inputs.row_id,
            evidence_row_id: inputs.evidence_row_id,
            config_revision_row_id: inputs.config_revision_row_id,
            actor_row_id: actor_row,
            reason_code: "relation_proposal_accepted",
            created_sequence: sequence,
            created_at: at,
            expected_head_generation: group.head_generation,
        },
    )
    .await
    .map_err(storage)?;
    let mut retired = Vec::new();
    let mut lineage = Vec::new();
    for (ordinal, (holder, generation)) in moving.iter().enumerate() {
        panels::retire_panel_group(
            conn,
            &RetirePanelGroup {
                group_row_id: *holder,
                successor_group_row_id: group.row_id,
                lineage_kind: "merge",
                proposal_row_id: inputs.row_id,
                lineage_ordinal: i64::try_from(ordinal).unwrap_or(i64::MAX),
                created_sequence: sequence,
                created_at: at,
                expected_head_generation: *generation,
            },
        )
        .await
        .map_err(storage)?;
        retired.push(*holder);
        lineage.push((*holder, group.row_id));
    }

    let audit_id = uuid_v7();
    let audit_row = proposals::insert_proposal_audit(
        conn,
        &ProposalAudit {
            public_id: &audit_id,
            command_row_id: command_row,
            proposal_row_id: inputs.row_id,
            actor_row_id: actor_row,
            action: "relation_proposal.accepted",
            outcome: "applied",
            reason_code: "relation_proposal_accepted",
            payload_json: &json!({
                "actorId": actor.as_str(),
                "proposalId": proposal_id,
                "acceptedRevisionCount": 1,
                "retiredGroupCount": retired.len(),
                "panelLineageCount": lineage.len(),
            })
            .to_string(),
            created_sequence: sequence,
            occurred_at: at,
        },
    )
    .await
    .map_err(storage)?;
    let snapshot_id = uuid_v7();
    let snapshot_row = proposals::accept_proposal(
        conn,
        &AcceptProposal {
            proposal_row_id: inputs.row_id,
            expected_proposal_revision: expected,
            decision_snapshot_public_id: &snapshot_id,
            accepted_revision_count: 1,
            retired_group_count: i64::try_from(retired.len()).unwrap_or(i64::MAX),
            lineage_count: i64::try_from(lineage.len()).unwrap_or(i64::MAX),
            actor_row_id: actor_row,
            reason_code: "relation_proposal_accepted",
            audit_row_id: audit_row,
            decided_sequence: sequence,
            decided_at: at,
        },
    )
    .await
    .map_err(|e| match e {
        DbError::CasFailed(_) => internal("proposal changed during acceptance"),
        other => storage(other),
    })?;
    w::insert_panel_decision_rows(conn, snapshot_row, &[new_revision], &retired, &lineage)
        .await
        .map_err(storage)?;

    let counts = RelationDecisionCounts {
        accepted_revision_count: 1,
        retired_group_count: retired.len() as u64,
        session_supersession_count: 0,
        panel_lineage_count: lineage.len() as u64,
        mosaic_lineage_count: 0,
    };
    for (topic, body) in [
        (
            "relation_proposal.accepted",
            json!({
                "proposalId": proposal_id,
                "decisionSnapshotId": snapshot_id,
                "resultCounts": counts,
            }),
        ),
        (
            "group.head_changed",
            json!({
                "groupType": "panel",
                "groupId": group.public_id,
                "previousRevisionId": head.public_id,
                "acceptedRevisionId": revision_public_id,
            }),
        ),
    ] {
        let mut event = body;
        event["event"] = json!(topic);
        event["eventId"] = json!(uuid_v7());
        event["occurredAt"] = json!(at);
        event["actorId"] = json!(actor.as_str());
        event["commandId"] = json!(request.mutation_context.command_id.as_str());
        event["entityRefs"] = json!([]);
        insert_event_conn(conn, topic, "user", at, &event.to_string()).await.map_err(storage)?;
    }

    let view = reads::fetch_proposal_view(conn, proposal_id, sequence).await.map_err(storage)?;
    Ok(Ok(ProposalAcceptResponse {
        proposal: proposal_dto(view)?,
        decision_snapshot_id: canonical(snapshot_id)?,
        result_counts: counts,
        cross_target_association_id: None,
        audit_id: canonical(audit_id)?,
    }))
}
