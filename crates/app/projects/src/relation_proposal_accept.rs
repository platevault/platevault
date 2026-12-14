// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 `relation_proposal.accept`
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Acceptance runs in the command transaction of [`crate::relation_proposals`]:
//! guard the proposal, re-check that every source revision is still the
//! accepted head, write the revisions, retirements, lineage and any new
//! cross-target association, then record the decision, its audit entry and its
//! events. Any refusal rewinds those writes; the refusal itself commits with
//! one refused audit entry.
//!
//! Supported shapes (every other shape is refused with
//! `relation_proposal.invalid_membership`, violation `relation_kind_unsupported`):
//!
//! - `panel_add` / `panel_replace`: one source panel revision; its group gets
//!   a successor revision (the old members plus the proposed sessions, or the
//!   proposed sessions alone). The destination is the source group.
//! - `panel_merge`: sources are the groups being merged, and every lineage edge
//!   names the same existing successor group, which gets one revision holding
//!   the proposed sessions. The predecessors retire with merge lineage.
//! - `mosaic_create` / `mosaic_edge`: source panel revisions plus their edges.
//!   No accepted mosaic holds a source group: a new mosaic. One does
//!   (`mosaic_edge` only): it gets a successor revision. Two or more:
//!   `relation_proposal.merge_required`.
//!
//! shortcut: `panel_split`, `mosaic_split` and `mosaic_merge` need a
//! per-successor session mapping that `proposal_panel_membership` stores only
//! as a nullable destination, and no proposal producer fills it yet. Support
//! them with that producer. A manual `new_reviewed_cross_target` scope is
//! accepted for mosaic kinds only: a panel group's target columns are fixed at
//! creation, so an association cannot be added to an existing group.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ProposalAcceptRequest, ProposalAcceptResponse, RelationDecisionCounts,
};
use contracts_core::sessions::heterogeneity::shared::{NamedSafeValue, SafeErrorDetails};
use contracts_core::sessions::heterogeneity::{BoundedList, CanonicalId};
use contracts_core::ContractError;
use persistence_topology::repositories::cross_target::{
    insert_cross_target_association, InsertCrossTargetAssociation,
};
use persistence_topology::repositories::mosaics::{self, InsertMosaicRevision, RetireMosaic};
use persistence_topology::repositories::panels::{self, AppendPanelRevision, RetirePanelGroup};
use persistence_topology::repositories::proposals::{self, AcceptProposal};
use persistence_topology::repositories::relation_proposal_commands::{
    self as repo, DecisionResults, ProposalParts, ProposalView,
};
use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};

use crate::group_queries::{blocking, id};
use crate::matching_settings::{details, safe, uuid_v7};
use crate::relation_proposals::{
    audit_applied, emit, in_scope, not_pending, panel_in_scope, proposal_dto, refuse, run_command,
    stale_proposal_revision, violation_error, Cmd, Failure, Scope, OP_ACCEPT,
};

pub use crate::relation_proposals::source_revision_set_digest;

/// `relation_proposal.accept`, made by the trusted `actor`.
///
/// # Errors
///
/// - `relation_proposal.not_found` for an unknown proposal.
/// - `relation_proposal.not_pending` when a decision exists.
/// - `concurrency.stale_revision` when `expectedProposalRevision` is not current.
/// - `relation_proposal.stale` when a source revision is no longer the accepted
///   head, or the source set differs from `expectedSourceRevisionSetDigest`.
/// - `relation_proposal.invalid_membership` for a membership, scope or kind the
///   proposal cannot apply.
/// - `relation_proposal.lineage_cycle` when the proposed lineage has a cycle.
/// - `relation_proposal.merge_required` when an edge would bridge accepted
///   mosaics.
/// - `idempotency.payload_mismatch` when `commandId` was used for other input.
pub async fn relation_proposal_accept(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &ProposalAcceptRequest,
) -> Result<ProposalAcceptResponse, ContractError> {
    run_command(
        pool,
        actor,
        OP_ACCEPT,
        request.mutation_context.command_id.as_str(),
        request,
        |conn, cmd, req| Box::pin(accept_body(conn, cmd, req)),
    )
    .await
}

/// What applying a proposal wrote.
#[derive(Default)]
struct Applied {
    results: DecisionResults,
    association_public_id: Option<String>,
    /// `(group type, group public ID, previous revision, new revision)`.
    head_changes: Vec<(&'static str, String, String, String)>,
    association_event: Option<serde_json::Value>,
}

fn unsupported(view: &ProposalView) -> Result<Failure, ContractError> {
    Ok(refuse(
        violation_error(
            ErrorCode::RelationProposalInvalidMembership,
            &view.public_id,
            &["relation_kind_unsupported"],
        )?,
        Some(view.row_id),
    ))
}

fn violation(view: &ProposalView, codes: &[&str]) -> Result<Failure, ContractError> {
    Ok(refuse(
        violation_error(ErrorCode::RelationProposalInvalidMembership, &view.public_id, codes)?,
        Some(view.row_id),
    ))
}

/// The scope of a stored proposal.
async fn stored_scope(
    conn: &mut SqliteConnection,
    view: &ProposalView,
    parts: &ProposalParts,
) -> Result<Option<Scope>, Failure> {
    let Some(manual) = &view.manual else { return Ok(None) };
    let association_row = match &manual.association_public_id {
        Some(public) => repo::association_row(conn, public).await?,
        None => None,
    };
    Ok(Some(Scope {
        kind: match manual.target_scope_kind.as_str() {
            "same_target" => "same_target",
            "existing_cross_target" => "existing_cross_target",
            _ => "new_reviewed_cross_target",
        },
        target_rows: parts.target_rows.clone(),
        association_row,
        purpose: manual.purpose.clone(),
    }))
}

fn stale_error(
    view: &ProposalView,
    stale: &[(String, String, String, i64)],
) -> Result<ContractError, ContractError> {
    let error =
        blocking(ErrorCode::RelationProposalStale, "a source revision is no longer the head");
    let (Ok(proposal_id), true) = (id(view.public_id.clone(), "proposalId"), !stale.is_empty())
    else {
        return Ok(error);
    };
    let refs = stale
        .iter()
        .filter_map(|(kind, entity, revision, number)| {
            Some(contracts_core::sessions::heterogeneity::shared::RevisionRef {
                entity_type: safe(kind).ok()?,
                entity_id: CanonicalId::try_new(entity.clone()).ok()?,
                revision_id: CanonicalId::try_new(revision.clone()).ok()?,
                revision_number: u64::try_from(*number).ok()?,
            })
        })
        .collect::<Vec<_>>();
    let total = u64::try_from(stale.len()).unwrap_or(u64::MAX);
    let truncated = refs.len() > 500;
    let revisions = BoundedList::try_new(refs.into_iter().take(500).collect())
        .map_err(|e| ContractError::internal(e.reason_code))?;
    Ok(error.with_details(details(&SafeErrorDetails::StaleRevisions {
        proposal_id,
        revisions,
        total_count: total,
        truncated,
    })?))
}

#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
async fn accept_body(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    request: &ProposalAcceptRequest,
) -> Result<ProposalAcceptResponse, Failure> {
    let public_id = request.proposal_id.as_str();
    let view = repo::fetch_proposal_view(conn, public_id, None)
        .await?
        .ok_or_else(|| refuse(blocking(ErrorCode::RelationProposalNotFound, "not found"), None))?;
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
    let stale = repo::stale_source_revisions(conn, view.row_id).await?;
    if !stale.is_empty() {
        return Err(refuse(stale_error(&view, &stale)?, Some(view.row_id)));
    }
    let sources = repo::source_revision_ids(conn, view.row_id).await?;
    if source_revision_set_digest(&sources) != request.expected_source_revision_set_digest.as_str()
    {
        let code = safe("source_set_digest_mismatch")?;
        return Err(refuse(
            blocking(ErrorCode::RelationProposalStale, "the source revision set changed")
                .with_details(details(&SafeErrorDetails::Domain {
                    code,
                    values: BoundedList::<NamedSafeValue, 100>::default(),
                    decision_snapshot_id: None,
                })?),
            Some(view.row_id),
        ));
    }
    let parts = repo::fetch_parts(conn, view.row_id).await?;
    // The evidence the proposal used is gone when a referenced session was
    // replaced by a reclassification after the proposal was made.
    let referenced: Vec<i64> = parts
        .session_inputs
        .iter()
        .map(|(s, _)| *s)
        .chain(parts.panel_memberships.iter().map(|(_, s)| *s))
        .collect();
    if repo::sessions_superseded_since(conn, &referenced, view.created_sequence).await? {
        return Err(refuse(stale_error(&view, &[])?, Some(view.row_id)));
    }
    let scope = stored_scope(conn, &view, &parts).await?;
    let kind = view.manual.as_ref().map_or_else(|| view.kind.clone(), |m| m.relation_kind.clone());
    let config = repo::proposal_config_revision(conn, view.row_id).await?;
    let applied = match kind.as_str() {
        "panel_add" | "panel_replace" => {
            apply_panel_revision(conn, cmd, &view, &parts, scope.as_ref(), config, &kind).await?
        }
        "panel_merge" => {
            apply_panel_merge(conn, cmd, &view, &parts, scope.as_ref(), config).await?
        }
        "mosaic_merge" => {
            apply_mosaic_merge(conn, cmd, &view, &parts, scope.as_ref(), config).await?
        }
        "mosaic_create" | "mosaic_edge" => {
            apply_mosaic(conn, cmd, &view, &parts, scope.as_ref(), config, &kind).await?
        }
        _ => return Err(unsupported(&view)?),
    };

    let r = &applied.results;
    let counts = RelationDecisionCounts {
        accepted_revision_count: (r.panel_revisions.len() + r.mosaic_revisions.len()) as u64,
        retired_group_count: (r.retired_panel_groups.len() + r.retired_mosaics.len()) as u64,
        session_supersession_count: 0,
        panel_lineage_count: r.panel_lineage.len() as u64,
        mosaic_lineage_count: r.mosaic_lineage.len() as u64,
    };
    let reason = request.mutation_context.reason.as_ref().map_or("accepted", |r| r.as_str());
    let (audit_public_id, audit_row) = audit_applied(
        conn,
        cmd,
        OP_ACCEPT,
        view.row_id,
        "accepted",
        &json!({
            "actorId": cmd.actor.as_str(),
            "relationKind": kind,
            "acceptedRevisionCount": counts.accepted_revision_count,
            "retiredGroupCount": counts.retired_group_count,
            "panelLineageCount": counts.panel_lineage_count,
            "mosaicLineageCount": counts.mosaic_lineage_count,
            "crossTargetAssociationId": applied.association_public_id,
        }),
    )
    .await?;
    let snapshot_public_id = uuid_v7();
    let snapshot_row = proposals::accept_proposal(
        conn,
        &AcceptProposal {
            proposal_row_id: view.row_id,
            expected_proposal_revision: view.proposal_revision,
            decision_snapshot_public_id: &snapshot_public_id,
            accepted_revision_count: i64::try_from(counts.accepted_revision_count).unwrap_or(0),
            retired_group_count: i64::try_from(counts.retired_group_count).unwrap_or(0),
            lineage_count: i64::try_from(r.panel_lineage.len() + r.mosaic_lineage.len())
                .unwrap_or(0),
            actor_row_id: cmd.actor_row,
            reason_code: reason,
            audit_row_id: audit_row,
            decided_sequence: cmd.sequence,
            decided_at: &cmd.at,
        },
    )
    .await?;
    repo::insert_decision_results(conn, snapshot_row, &applied.results).await?;

    if let Some(event) = applied.association_event {
        emit(conn, cmd, "cross_target_association.created", event).await?;
    }
    for (group_type, group, previous, accepted) in &applied.head_changes {
        emit(
            conn,
            cmd,
            "group.head_changed",
            json!({
                "groupType": group_type,
                "groupId": group,
                "previousRevisionId": previous,
                "acceptedRevisionId": accepted,
            }),
        )
        .await?;
    }
    emit(
        conn,
        cmd,
        "relation_proposal.accepted",
        json!({
            "proposalId": public_id,
            "decisionSnapshotId": snapshot_public_id,
            "resultCounts": counts,
            "crossTargetAssociationId": applied.association_public_id,
        }),
    )
    .await?;

    let view = repo::fetch_proposal_view(conn, public_id, None)
        .await?
        .ok_or_else(|| ContractError::internal("proposal vanished"))?;
    Ok(ProposalAcceptResponse {
        proposal: proposal_dto(conn, view).await?,
        decision_snapshot_id: id(snapshot_public_id, "decisionSnapshotId")?,
        result_counts: counts,
        cross_target_association_id: applied
            .association_public_id
            .map(|a| id(a, "crossTargetAssociationId"))
            .transpose()?,
        audit_id: id(audit_public_id, "auditId")?,
    })
}

/// The proposal's envelope copied for one output revision, when it has one.
async fn output_evidence(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    view: &ProposalView,
) -> Result<Option<i64>, Failure> {
    match view.evidence_row_id {
        Some(row) => {
            Ok(Some(repo::copy_evidence(conn, row, &uuid_v7(), cmd.sequence, &cmd.at).await?))
        }
        None => Ok(None),
    }
}

/// Session rows that another active group's head already holds, as a
/// violation list.
async fn membership_violations(
    conn: &mut SqliteConnection,
    sessions: &[i64],
    added: &[i64],
    allowed_groups: &[i64],
    scope: Option<&Scope>,
) -> Result<Vec<&'static str>, Failure> {
    let mut found = Vec::new();
    for s in sessions {
        if repo::other_active_group_holding_session(conn, *s, allowed_groups).await?.is_some() {
            found.push("session_in_other_group");
            break;
        }
    }
    // Every member's target belongs to the declared scope.
    if let Some(scope) = scope {
        for s in sessions {
            let target = repo::session_target_row(conn, *s).await?;
            if !target.is_some_and(|t| scope.target_rows.contains(&t)) {
                found.push("member_outside_scope");
                break;
            }
        }
    }
    // A revision never holds both sides of a supersession, nor a session a
    // reclassification already replaced.
    if repo::supersession_conflict(conn, sessions, added).await? {
        found.push("supersession_conflict");
    }
    Ok(found)
}

fn ordinals(sessions: &[i64]) -> Vec<(i64, i64)> {
    (0_i64..).zip(sessions).map(|(ordinal, s)| (*s, ordinal)).collect()
}

/// `panel_add` and `panel_replace`: one successor revision of the source group.
async fn apply_panel_revision(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    view: &ProposalView,
    parts: &ProposalParts,
    scope: Option<&Scope>,
    config: i64,
    kind: &str,
) -> Result<Applied, Failure> {
    let sources: Vec<i64> = parts
        .panel_revision_inputs
        .iter()
        .filter(|(_, role)| *role == "source")
        .map(|(row, _)| *row)
        .collect();
    let [source_row] = sources.as_slice() else {
        return Err(violation(view, &["source_count"])?);
    };
    let source = repo::panel_revision_ref_by_row(conn, *source_row)
        .await?
        .ok_or_else(|| ContractError::internal("source revision vanished"))?;
    let proposed: Vec<i64> = parts.panel_memberships.iter().map(|(_, s)| *s).collect();
    if proposed.is_empty() {
        return Err(violation(view, &["no_members"])?);
    }
    let current = repo::panel_revision_session_rows(conn, source.revision_row_id).await?;
    let mut codes: Vec<&'static str> = Vec::new();
    if scope.is_some_and(|s| !panel_in_scope(s, source.target_row_id, source.association_row_id)) {
        codes.push("source_outside_scope");
    }
    if scope.is_some_and(|s| s.kind == "new_reviewed_cross_target") {
        codes.push("cross_target_panel_unsupported");
    }
    let final_members: Vec<i64> = if kind == "panel_add" {
        if proposed.iter().any(|s| current.contains(s)) {
            codes.push("already_member");
        }
        current.iter().chain(proposed.iter()).copied().collect()
    } else {
        proposed.clone()
    };
    let mut seen = final_members.clone();
    seen.sort_unstable();
    seen.dedup();
    if seen.len() != final_members.len() {
        codes.push("duplicate_member");
    }
    let added: Vec<i64> = final_members.iter().filter(|s| !current.contains(s)).copied().collect();
    codes.extend(
        membership_violations(conn, &final_members, &added, &[source.group_row_id], scope).await?,
    );
    if !codes.is_empty() {
        codes.sort_unstable();
        codes.dedup();
        return Err(violation(view, &codes)?);
    }
    let representative = repo::panel_revision_representative(conn, source.revision_row_id).await?;
    let representative =
        if final_members.contains(&representative) { representative } else { final_members[0] };
    let evidence_row = output_evidence(conn, cmd, view).await?;
    let new_public_id = uuid_v7();
    let members = ordinals(&final_members);
    let new_row = panels::append_panel_revision(
        conn,
        &AppendPanelRevision {
            revision_public_id: &new_public_id,
            panel_group_row_id: source.group_row_id,
            parent_revision_row_id: source.revision_row_id,
            current_revision_number: source.revision_number,
            members: &members,
            representative_session_row_id: representative,
            proposal_row_id: view.row_id,
            evidence_row_id: evidence_row,
            config_revision_row_id: config,
            actor_row_id: cmd.actor_row,
            reason_code: "accepted",
            created_sequence: cmd.sequence,
            created_at: &cmd.at,
            expected_head_generation: source.head_generation,
        },
    )
    .await?;
    let mut applied = Applied::default();
    applied.results.panel_revisions.push(new_row);
    applied.head_changes.push((
        "panel",
        source.group_public_id,
        source.revision_public_id,
        new_public_id,
    ));
    Ok(applied)
}

/// `panel_merge`: the successor group gets one revision, the predecessors retire.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
async fn apply_panel_merge(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    view: &ProposalView,
    parts: &ProposalParts,
    scope: Option<&Scope>,
    config: i64,
) -> Result<Applied, Failure> {
    let mut sources = Vec::new();
    for (row, role) in &parts.panel_revision_inputs {
        if *role == "source" {
            sources.push(
                repo::panel_revision_ref_by_row(conn, *row)
                    .await?
                    .ok_or_else(|| ContractError::internal("source revision vanished"))?,
            );
        }
    }
    let successors: Vec<i64> = {
        let mut s: Vec<i64> = parts.panel_lineage.iter().map(|(_, succ, _)| *succ).collect();
        s.sort_unstable();
        s.dedup();
        s
    };
    let [successor_row] = successors.as_slice() else {
        return Err(violation(view, &["one_successor_required"])?);
    };
    let source_groups: Vec<i64> = sources.iter().map(|s| s.group_row_id).collect();
    let mut codes: Vec<&'static str> = Vec::new();
    if sources.len() < 2 {
        codes.push("source_count");
    }
    if source_groups.contains(successor_row) {
        codes.push("successor_is_source");
    }
    let lineage_preds: Vec<i64> = parts.panel_lineage.iter().map(|(p, _, _)| *p).collect();
    if !source_groups.iter().all(|g| lineage_preds.contains(g))
        || !lineage_preds.iter().all(|p| source_groups.contains(p))
    {
        codes.push("lineage_sources_mismatch");
    }
    if !codes.is_empty() {
        return Err(violation(view, &codes)?);
    }
    let successor = repo::panel_head_ref_by_row(conn, *successor_row)
        .await?
        .ok_or_else(|| violation(view, &["successor_not_found"]).unwrap_or_else(Into::into))?;
    if successor.group_status != "active" {
        return Err(violation(view, &["successor_retired"])?);
    }
    if scope.is_some_and(|s| {
        !panel_in_scope(s, successor.target_row_id, successor.association_row_id)
            || s.kind == "new_reviewed_cross_target"
    }) {
        return Err(violation(view, &["successor_outside_scope"])?);
    }
    for (pred, succ, _) in &parts.panel_lineage {
        if panels::lineage_cycle_exists(conn, *pred, *succ).await? {
            return Err(refuse(
                blocking(ErrorCode::RelationProposalLineageCycle, "lineage would contain a cycle"),
                Some(view.row_id),
            ));
        }
    }
    let proposed: Vec<i64> = parts.panel_memberships.iter().map(|(_, s)| *s).collect();
    let mut required = repo::panel_revision_session_rows(conn, successor.revision_row_id).await?;
    for s in &sources {
        required.extend(repo::panel_revision_session_rows(conn, s.revision_row_id).await?);
    }
    let mut seen = proposed.clone();
    seen.sort_unstable();
    seen.dedup();
    if seen.len() != proposed.len() {
        codes.push("duplicate_member");
    }
    if required.iter().any(|s| !proposed.contains(s)) {
        codes.push("member_dropped");
    }
    let mut allowed = source_groups.clone();
    allowed.push(*successor_row);
    let added: Vec<i64> = proposed.iter().filter(|s| !required.contains(s)).copied().collect();
    codes.extend(membership_violations(conn, &proposed, &added, &allowed, scope).await?);
    if !codes.is_empty() {
        codes.sort_unstable();
        codes.dedup();
        return Err(violation(view, &codes)?);
    }
    let representative =
        repo::panel_revision_representative(conn, successor.revision_row_id).await?;
    let representative =
        if proposed.contains(&representative) { representative } else { proposed[0] };
    let evidence_row = output_evidence(conn, cmd, view).await?;
    let new_public_id = uuid_v7();
    let members = ordinals(&proposed);
    let new_row = panels::append_panel_revision(
        conn,
        &AppendPanelRevision {
            revision_public_id: &new_public_id,
            panel_group_row_id: successor.group_row_id,
            parent_revision_row_id: successor.revision_row_id,
            current_revision_number: successor.revision_number,
            members: &members,
            representative_session_row_id: representative,
            proposal_row_id: view.row_id,
            evidence_row_id: evidence_row,
            config_revision_row_id: config,
            actor_row_id: cmd.actor_row,
            reason_code: "accepted",
            created_sequence: cmd.sequence,
            created_at: &cmd.at,
            expected_head_generation: successor.head_generation,
        },
    )
    .await?;
    let mut applied = Applied::default();
    applied.results.panel_revisions.push(new_row);
    applied.head_changes.push((
        "panel",
        successor.group_public_id.clone(),
        successor.revision_public_id.clone(),
        new_public_id,
    ));
    for (ordinal, source) in (0_i64..).zip(&sources) {
        panels::retire_panel_group(
            conn,
            &RetirePanelGroup {
                group_row_id: source.group_row_id,
                successor_group_row_id: successor.group_row_id,
                lineage_kind: "merge",
                proposal_row_id: view.row_id,
                lineage_ordinal: ordinal,
                created_sequence: cmd.sequence,
                created_at: &cmd.at,
                expected_head_generation: source.head_generation,
            },
        )
        .await?;
        applied.results.retired_panel_groups.push(source.group_row_id);
        applied.results.panel_lineage.push((source.group_row_id, successor.group_row_id));
    }
    Ok(applied)
}

/// `mosaic_create` and `mosaic_edge`: a new mosaic, or a successor revision.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
async fn apply_mosaic(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    view: &ProposalView,
    parts: &ProposalParts,
    scope: Option<&Scope>,
    config: i64,
    kind: &str,
) -> Result<Applied, Failure> {
    let mut sources = Vec::new();
    for (row, role) in &parts.panel_revision_inputs {
        if *role == "source" {
            sources.push(
                repo::panel_revision_ref_by_row(conn, *row)
                    .await?
                    .ok_or_else(|| ContractError::internal("source revision vanished"))?,
            );
        }
    }
    let mut codes: Vec<&'static str> = Vec::new();
    if (kind == "mosaic_edge" && (sources.len() != 2 || parts.edges.len() != 1))
        || sources.len() < 2
        || parts.edges.is_empty()
    {
        codes.push("source_or_edge_count");
    }
    if scope.is_some_and(|s| {
        sources.iter().any(|p| !in_scope(s, p.target_row_id, p.association_row_id))
    }) {
        codes.push("source_outside_scope");
    }
    // Every edge joins two source revisions, and together they connect them.
    let source_rows: Vec<i64> = sources.iter().map(|s| s.revision_row_id).collect();
    let mut component: Vec<usize> = (0..source_rows.len()).collect();
    for edge in &parts.edges {
        let (left, right) = repo::edge_endpoints(conn, *edge).await?;
        match (
            source_rows.iter().position(|r| *r == left),
            source_rows.iter().position(|r| *r == right),
        ) {
            (Some(a), Some(b)) => {
                let (from, to) = (component[a], component[b]);
                for c in &mut component {
                    if *c == from {
                        *c = to;
                    }
                }
            }
            _ => codes.push("edge_endpoint_not_in_sources"),
        }
    }
    let existing = repo::active_mosaics_with_panel_groups(
        conn,
        &sources.iter().map(|s| s.group_row_id).collect::<Vec<_>>(),
    )
    .await?;
    if existing.is_empty() && component.iter().any(|c| *c != component[0]) {
        codes.push("edges_not_connected");
    }
    if kind == "mosaic_create" && !existing.is_empty() {
        codes.push("mosaic_exists");
    }
    if !codes.is_empty() {
        codes.sort_unstable();
        codes.dedup();
        return Err(violation(view, &codes)?);
    }
    if existing.len() > 1 {
        let ids: Vec<&str> = existing.iter().map(|m| m.mosaic_public_id.as_str()).collect();
        return Err(refuse(
            blocking(ErrorCode::RelationProposalMergeRequired, "a bridge needs a mosaic merge")
                .with_details(json!({
                    "proposalId": view.public_id,
                    "mosaicCount": existing.len(),
                    "mosaicIds": ids,
                    "truncated": false,
                })),
            Some(view.row_id),
        ));
    }

    let mut applied = Applied::default();
    let evidence_row = output_evidence(conn, cmd, view).await?;
    let new_public_id = uuid_v7();
    let mosaic_public_id = uuid_v7();
    // Pins and edges: the accepted head's, then the proposal's new ones.
    let (mut pins, mut edge_rows): (Vec<(i64, i64)>, Vec<i64>) = match existing.first() {
        Some(m) => (
            repo::mosaic_revision_pins(conn, m.revision_row_id).await?,
            repo::mosaic_revision_edge_rows(conn, m.revision_row_id).await?,
        ),
        None => (Vec::new(), Vec::new()),
    };
    for s in &sources {
        if !pins.iter().any(|(_, g)| *g == s.group_row_id) {
            pins.push((s.revision_row_id, s.group_row_id));
        }
    }
    for e in &parts.edges {
        if !edge_rows.contains(e) {
            edge_rows.push(*e);
        }
    }
    let panel_pins: Vec<(i64, i64, i64)> =
        (0_i64..).zip(&pins).map(|(o, (rev, group))| (*rev, *group, o)).collect();
    let edge_pins: Vec<(i64, i64)> = edge_rows.iter().copied().zip(0_i64..).collect();

    // Where the mosaic lives: the scope, the existing mosaic, or the sources'
    // one common target.
    let (target_row, association_row) = match (existing.first(), scope) {
        (Some(m), Some(s)) => {
            if s.kind == "new_reviewed_cross_target"
                || !in_scope(s, m.target_row_id, m.association_row_id)
            {
                return Err(violation(view, &["mosaic_outside_scope"])?);
            }
            (m.target_row_id, m.association_row_id)
        }
        (Some(m), None) => (m.target_row_id, m.association_row_id),
        (None, Some(s)) => match s.kind {
            "same_target" => (s.target_rows.first().copied(), None),
            "existing_cross_target" => (None, s.association_row),
            _ => {
                let purpose = s.purpose.clone().unwrap_or_default();
                let targets: Vec<(i64, i64)> = s.target_rows.iter().copied().zip(0_i64..).collect();
                let public = uuid_v7();
                let row = insert_cross_target_association(
                    conn,
                    &InsertCrossTargetAssociation {
                        public_id: &public,
                        purpose: &purpose,
                        accepted_proposal_row_id: view.row_id,
                        actor_row_id: cmd.actor_row,
                        targets: &targets,
                        created_sequence: cmd.sequence,
                        created_at: &cmd.at,
                    },
                )
                .await?;
                applied.association_event = Some(json!({
                    "crossTargetAssociationId": public,
                    "acceptedProposalId": view.public_id,
                    "canonicalTargetCount": targets.len(),
                }));
                applied.association_public_id = Some(public);
                (None, Some(row))
            }
        },
        (None, None) => {
            let mut targets: Vec<i64> = sources.iter().filter_map(|s| s.target_row_id).collect();
            targets.sort_unstable();
            targets.dedup();
            match (targets.as_slice(), sources.iter().any(|s| s.association_row_id.is_some())) {
                ([one], false) => (Some(*one), None),
                _ => return Err(violation(view, &["cross_target_review_required"])?),
            }
        }
    };
    let (mosaic_public, existing_mosaic, expected_generation, number, parent) =
        match existing.first() {
            Some(m) => (
                m.mosaic_public_id.clone(),
                Some(m.mosaic_row_id),
                Some(m.head_generation),
                Some(m.revision_number),
                Some(m.revision_row_id),
            ),
            None => (mosaic_public_id.clone(), None, None, None, None),
        };
    let (_, new_row) = mosaics::upsert_mosaic_revision(
        conn,
        &InsertMosaicRevision {
            mosaic_public_id: &mosaic_public_id,
            revision_public_id: &new_public_id,
            canonical_target_row_id: target_row,
            cross_target_association_row_id: association_row,
            proposal_row_id: view.row_id,
            evidence_row_id: evidence_row,
            config_revision_row_id: config,
            actor_row_id: cmd.actor_row,
            reason_code: "accepted",
            panels: &panel_pins,
            edge_evidence_row_ids: &edge_pins,
            created_sequence: cmd.sequence,
            created_at: &cmd.at,
        },
        existing_mosaic,
        expected_generation,
        number,
        parent,
    )
    .await?;
    applied.results.mosaic_revisions.push(new_row);
    let previous = existing.first().map_or_else(String::new, |m| m.revision_public_id.clone());
    applied.head_changes.push(("mosaic", mosaic_public, previous, new_public_id));
    Ok(applied)
}

/// `mosaic_merge`: the successor mosaic gets one revision holding every
/// panel and edge of the merged mosaics, and each predecessor retires.
///
/// The successor is the one existing mosaic every lineage edge names; it may be
/// one of the source mosaics. The proposed memberships are the successor's
/// complete panel set and the proposed edges join the mosaics.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
async fn apply_mosaic_merge(
    conn: &mut SqliteConnection,
    cmd: &Cmd,
    view: &ProposalView,
    parts: &ProposalParts,
    scope: Option<&Scope>,
    config: i64,
) -> Result<Applied, Failure> {
    let mut sources = Vec::new();
    for (row, role) in &parts.mosaic_revision_inputs {
        if *role == "source" {
            sources.push(
                repo::mosaic_revision_ref_by_row(conn, *row)
                    .await?
                    .ok_or_else(|| ContractError::internal("source revision vanished"))?,
            );
        }
    }
    let mut successors: Vec<i64> = parts.mosaic_lineage.iter().map(|(_, s, _)| *s).collect();
    successors.sort_unstable();
    successors.dedup();
    let [successor_row] = successors.as_slice() else {
        return Err(violation(view, &["one_successor_required"])?);
    };
    let mut preds: Vec<i64> = parts.mosaic_lineage.iter().map(|(p, _, _)| *p).collect();
    preds.sort_unstable();
    let mut expected: Vec<i64> =
        sources.iter().map(|s| s.mosaic_row_id).filter(|m| m != successor_row).collect();
    expected.sort_unstable();
    if preds.is_empty() || preds != expected {
        return Err(violation(view, &["lineage_sources_mismatch"])?);
    }
    let successor = repo::mosaic_head_ref_by_row(conn, *successor_row)
        .await?
        .ok_or_else(|| ContractError::internal("successor vanished"))?;
    let mut codes: Vec<&'static str> = Vec::new();
    if successor.mosaic_status != "active" {
        codes.push("successor_retired");
    }
    if scope.is_some_and(|s| {
        s.kind == "new_reviewed_cross_target"
            || !in_scope(s, successor.target_row_id, successor.association_row_id)
    }) {
        codes.push("successor_outside_scope");
    }
    if !codes.is_empty() {
        return Err(violation(view, &codes)?);
    }
    for pred in &preds {
        if mosaics::mosaic_lineage_cycle_exists(conn, *pred, *successor_row).await? {
            return Err(refuse(
                blocking(ErrorCode::RelationProposalLineageCycle, "lineage would contain a cycle"),
                Some(view.row_id),
            ));
        }
    }

    // The panel set: complete, current, and held by no other mosaic.
    let mut pred_heads = Vec::new();
    for pred in &preds {
        pred_heads.push(
            repo::mosaic_head_ref_by_row(conn, *pred)
                .await?
                .ok_or_else(|| ContractError::internal("predecessor vanished"))?,
        );
    }
    let mut required_groups: Vec<i64> = Vec::new();
    let mut edge_rows: Vec<i64> = Vec::new();
    for head in pred_heads.iter().chain(std::iter::once(&successor)) {
        for (_, group) in repo::mosaic_revision_pins(conn, head.revision_row_id).await? {
            required_groups.push(group);
        }
        for edge in repo::mosaic_revision_edge_rows(conn, head.revision_row_id).await? {
            if !edge_rows.contains(&edge) {
                edge_rows.push(edge);
            }
        }
    }
    for edge in &parts.edges {
        if !edge_rows.contains(edge) {
            edge_rows.push(*edge);
        }
    }
    let mut pins: Vec<(i64, i64)> = Vec::new();
    for (_, revision) in &parts.mosaic_memberships {
        let panel = repo::panel_revision_ref_by_row(conn, *revision)
            .await?
            .ok_or_else(|| ContractError::internal("member revision vanished"))?;
        if !panel.is_head || panel.group_status != "active" {
            codes.push("member_not_head");
        }
        if pins.iter().any(|(_, g)| *g == panel.group_row_id) {
            codes.push("duplicate_member");
        }
        pins.push((panel.revision_row_id, panel.group_row_id));
    }
    let groups: Vec<i64> = pins.iter().map(|(_, g)| *g).collect();
    if required_groups.iter().any(|g| !groups.contains(g)) {
        codes.push("member_dropped");
    }
    let mut allowed: Vec<i64> = preds.clone();
    allowed.push(*successor_row);
    for m in repo::active_mosaics_with_panel_groups(conn, &groups).await? {
        if !allowed.contains(&m.mosaic_row_id) {
            codes.push("panel_in_other_mosaic");
        }
    }
    // The merged edges connect every panel into one component.
    let mut component: Vec<usize> = (0..groups.len()).collect();
    for edge in &edge_rows {
        let (left, right) = repo::edge_endpoints(conn, *edge).await?;
        let mut ends = Vec::new();
        for revision in [left, right] {
            let panel = repo::panel_revision_ref_by_row(conn, revision).await?;
            ends.push(panel.and_then(|p| groups.iter().position(|g| *g == p.group_row_id)));
        }
        if let [Some(a), Some(b)] = ends[..] {
            let (from, to) = (component[a], component[b]);
            for c in &mut component {
                if *c == from {
                    *c = to;
                }
            }
        }
    }
    if component.iter().any(|c| *c != component[0]) {
        codes.push("edges_not_connected");
    }
    if !codes.is_empty() {
        codes.sort_unstable();
        codes.dedup();
        return Err(violation(view, &codes)?);
    }

    let evidence_row = output_evidence(conn, cmd, view).await?;
    let new_public_id = uuid_v7();
    let panel_pins: Vec<(i64, i64, i64)> =
        (0_i64..).zip(&pins).map(|(o, (rev, group))| (*rev, *group, o)).collect();
    let edge_pins: Vec<(i64, i64)> = edge_rows.iter().copied().zip(0_i64..).collect();
    let (_, new_row) = mosaics::upsert_mosaic_revision(
        conn,
        &InsertMosaicRevision {
            mosaic_public_id: &successor.mosaic_public_id,
            revision_public_id: &new_public_id,
            canonical_target_row_id: successor.target_row_id,
            cross_target_association_row_id: successor.association_row_id,
            proposal_row_id: view.row_id,
            evidence_row_id: evidence_row,
            config_revision_row_id: config,
            actor_row_id: cmd.actor_row,
            reason_code: "accepted",
            panels: &panel_pins,
            edge_evidence_row_ids: &edge_pins,
            created_sequence: cmd.sequence,
            created_at: &cmd.at,
        },
        Some(successor.mosaic_row_id),
        Some(successor.head_generation),
        Some(successor.revision_number),
        Some(successor.revision_row_id),
    )
    .await?;
    let mut applied = Applied::default();
    applied.results.mosaic_revisions.push(new_row);
    applied.head_changes.push((
        "mosaic",
        successor.mosaic_public_id.clone(),
        successor.revision_public_id.clone(),
        new_public_id,
    ));
    for (ordinal, pred) in (0_i64..).zip(&pred_heads) {
        mosaics::retire_mosaic(
            conn,
            &RetireMosaic {
                mosaic_row_id: pred.mosaic_row_id,
                successor_mosaic_row_id: successor.mosaic_row_id,
                lineage_kind: "merge",
                proposal_row_id: view.row_id,
                lineage_ordinal: ordinal,
                created_sequence: cmd.sequence,
                created_at: &cmd.at,
                expected_head_generation: pred.head_generation,
            },
        )
        .await?;
        applied.results.retired_mosaics.push(pred.mosaic_row_id);
        applied.results.mosaic_lineage.push((pred.mosaic_row_id, successor.mosaic_row_id));
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::source_revision_set_digest;

    #[test]
    fn source_set_digest_ignores_order_and_is_a_spec_digest() {
        let a = ("panel_group".to_owned(), "b".to_owned());
        let b = ("panel_group".to_owned(), "a".to_owned());
        let one = source_revision_set_digest(&[a.clone(), b.clone()]);
        assert_eq!(one, source_revision_set_digest(&[b, a]));
        assert!(contracts_core::sessions::heterogeneity::Digest::try_new(one).is_ok());
    }
}
