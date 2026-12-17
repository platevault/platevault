// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Spec 062 US2 `relation_proposal.manual.create`.

use app_core_projects::proposal_commands::relation_proposal_reject;
use app_core_projects::proposal_manual::relation_proposal_manual_create;
use app_core_projects::proposals::{relation_proposal_list, relation_proposal_query};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationCreateRequest, ManualTargetScope, ProposalListRequest, ProposalQueryRequest,
    ProposalRejectRequest, RelationProposalKind, RelationProposalState,
};
use contracts_core::sessions::heterogeneity::{CanonicalId, PageRequest};
use persistence_core::Database;
use persistence_topology::repositories::panels::{self, InsertSingletonPanel};
use persistence_topology::test_support as support;
use serde_json::{json, Value};
use sqlx::Acquire;

const TS: &str = "2026-07-22T00:00:00.000000Z";
const LOCAL_ACTOR: &str = "00000000-0000-7000-8000-000000000001";

fn uid7() -> String {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

fn actor() -> CanonicalId {
    CanonicalId::try_new(LOCAL_ACTOR.to_owned()).unwrap()
}

struct Panel {
    group: String,
    revision: String,
    session: String,
}

struct World {
    db: Database,
    actor_row: i64,
    cfg: i64,
    cmd: i64,
    target: String,
    target_row: i64,
    other_target: String,
}

async fn world(with_settings_head: bool) -> World {
    let db = support::setup_db().await;
    let pool = db.pool();
    let actor_row = support::insert_actor(pool, LOCAL_ACTOR).await;
    let cfg = support::insert_config_revision(pool, &uid7(), 1).await;
    let cmd = support::insert_command(pool, &uid7(), actor_row).await;
    let target = uid7();
    let target_row = support::insert_spec062_target(pool, &target).await;
    let other_target = uid7();
    support::insert_spec062_target(pool, &other_target).await;
    let w = World { db, actor_row, cfg, cmd, target, target_row, other_target };
    if with_settings_head {
        let seq = support::insert_sequence(w.db.pool()).await;
        let row: i64 = sqlx::query_scalar(
            "INSERT INTO matching_settings_revision (
                 public_id, revision_number, same_session_coverage_min_ppm,
                 same_session_centre_max_ppm, same_session_rotation_max_udeg,
                 sibling_coverage_min_ppm, sibling_centre_max_ppm, sibling_rotation_max_udeg,
                 mosaic_overlap_min_ppm, mosaic_overlap_max_ppm, dark_thermal_moderate_millic,
                 dark_thermal_severe_millic, flat_orientation_normal_udeg,
                 flat_orientation_red_udeg, flat_red_age_days, canonical_digest, actor_row_id,
                 command_row_id, created_sequence, created_at)
             VALUES (?, 1, 950000, 20000, 1000000, 900000, 50000, 5000000, 50000, 400000, 500,
                 2000, 2000000, 5000000, 7, 'settings-digest', ?, ?, ?, ?)
             RETURNING row_id",
        )
        .bind(uid7())
        .bind(w.actor_row)
        .bind(w.cmd)
        .bind(seq)
        .bind(TS)
        .fetch_one(w.db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO matching_settings_head (singleton, head_revision_row_id) VALUES (1, ?)",
        )
        .bind(row)
        .execute(w.db.pool())
        .await
        .unwrap();
    }
    w
}

async fn panel(w: &World) -> Panel {
    let pool = w.db.pool();
    let seq = support::insert_sequence(pool).await;
    let cmd = support::insert_command(pool, &uid7(), w.actor_row).await;
    let op = support::insert_materialization_operation(pool, &uid7(), cmd, w.cfg, seq).await;
    let session = uid7();
    let (session_row, _) =
        support::insert_light_session(pool, &session, &uid7(), op, w.target_row, seq, 0).await;
    let group = uid7();
    let revision = uid7();
    let group_seq = support::insert_sequence(pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    panels::insert_singleton_panel_group(
        &mut tx,
        &InsertSingletonPanel {
            group_public_id: &group,
            revision_public_id: &revision,
            session_row_id: session_row,
            canonical_target_row_id: w.target_row,
            config_revision_row_id: w.cfg,
            actor_row_id: w.actor_row,
            created_sequence: group_seq,
            created_at: TS,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Panel { group, revision, session }
}

fn evidence(measured: bool, codes: &[&str]) -> Value {
    let mut e = json!({
        "evidenceId": uid7(),
        "targetCompatibility": "same_target",
        "allowedResidualRotationRangesDeg": [],
        "parity": "unknown",
        "acquisitionGeometry": "unknown",
        "equipment": "compatible",
        "missingEvidenceCodes": codes,
        "thresholdSnapshot": [],
    });
    if measured {
        e["footprintCoveragePercent"] = json!(95.5);
        e["centerSeparationPercent"] = json!(1.25);
        e["residualSkyRotationDeg"] = json!(0.25);
        e["allowedResidualRotationRangesDeg"] =
            json!([{ "min": 0.0, "max": 1.0, "minInclusive": true, "maxInclusive": true }]);
        e["thresholdSnapshot"] = json!([{
            "key": "coverage", "measuredValue": 95.5, "unit": "percent",
            "comparison": "gte", "thresholdValue": 95.0, "outcome": "pass"
        }]);
    }
    e
}

#[allow(clippy::needless_pass_by_value)]
fn request(w: &World, source: &Panel, joining: &Panel, evidence: Value, command: &str) -> Value {
    json!({
        "relationKind": "panel_add",
        "sourceRevisionRefs": [{
            "entityType": "panel_group",
            "entityId": source.group,
            "revisionId": source.revision,
            "revisionNumber": 1
        }],
        "subjectRefs": [{ "entityType": "session", "entityId": joining.session }],
        "proposedMembershipRefs": [{ "entityType": "session", "entityId": joining.session }],
        "targetScope": { "kind": "same_target", "canonicalTargetId": w.target },
        "evidence": evidence,
        "reviewReason": "same field, reframed",
        "mutationContext": { "commandId": command }
    })
}

fn parse(value: Value) -> ManualRelationCreateRequest {
    serde_json::from_value(value).expect("request decodes")
}

async fn one(w: &World, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(w.db.pool()).await.unwrap()
}

#[tokio::test]
async fn creates_a_pending_manual_proposal_that_reads_back_and_replays() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let req = parse(request(
        &w,
        &a,
        &b,
        evidence(
            false,
            &[
                "footprint_coverage_unavailable",
                "center_separation_unavailable",
                "residual_rotation_unavailable",
            ],
        ),
        &uid7(),
    ));

    let created = relation_proposal_manual_create(w.db.pool(), &actor(), &req).await.unwrap();
    let p = &created.proposal;
    assert_eq!(p.kind, RelationProposalKind::ManualRelation);
    assert_eq!(p.state, RelationProposalState::Pending);
    assert_eq!(p.created_by.as_str(), LOCAL_ACTOR);
    assert_eq!((p.source_revision_count, p.subject_count, p.proposed_membership_count), (1, 1, 1));
    assert_eq!(p.matching_settings_revision, 1);
    let review = p.manual_relation.as_ref().expect("manual review");
    assert_eq!(review.review_reason.as_str(), "same field, reframed");
    assert!(
        matches!(&review.target_scope, ManualTargetScope::SameTarget { canonical_target_id } if canonical_target_id.as_str() == w.target)
    );
    assert_eq!(review.missing_evidence_codes.len(), 3);
    assert!(p.evidence.footprint_coverage_percent.is_none());

    let queried = relation_proposal_query(
        w.db.pool(),
        &ProposalQueryRequest { proposal_id: p.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(&queried, p);
    let listed = relation_proposal_list(
        w.db.pool(),
        &ProposalListRequest {
            state: None,
            kind: None,
            target_id: Some(CanonicalId::try_new(w.target.clone()).unwrap()),
            subject_ref: None,
            page: PageRequest::try_new(None, 10).unwrap(),
        },
    )
    .await
    .unwrap();
    assert_eq!(listed.items.len(), 1);

    let replay = relation_proposal_manual_create(w.db.pool(), &actor(), &req).await.unwrap();
    assert_eq!(replay, created);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_proposal").await, 1);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_evidence").await, 1);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM audit_event").await, 1);

    // The proposal can be rejected by the same path a user takes.
    let reject: ProposalRejectRequest = serde_json::from_value(json!({
        "proposalId": p.proposal_id,
        "expectedProposalRevision": 1,
        "rejectionReason": "not this one",
        "mutationContext": { "commandId": uid7() }
    }))
    .unwrap();
    let rejected = relation_proposal_reject(w.db.pool(), &actor(), &reject).await.unwrap();
    assert_eq!(rejected.proposal.state, RelationProposalState::Rejected);
    assert_eq!(rejected.proposal.manual_relation, p.manual_relation);
}

#[tokio::test]
async fn stores_measured_evidence_in_stored_units() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let req = parse(request(&w, &a, &b, evidence(true, &[]), &uid7()));
    let p = relation_proposal_manual_create(w.db.pool(), &actor(), &req).await.unwrap().proposal;
    assert_eq!(p.evidence.footprint_coverage_percent.unwrap().get(), 95.5);
    assert_eq!(p.evidence.center_separation_percent.unwrap().get(), 1.25);
    assert_eq!(p.evidence.residual_sky_rotation_deg.unwrap().get(), 0.25);
    assert_eq!(p.evidence.threshold_snapshot.len(), 1);
    assert_eq!(one(&w, "SELECT footprint_coverage_ppm FROM relation_evidence").await, 955_000);
    assert_eq!(
        one(&w, "SELECT upper_udeg FROM relation_evidence_allowed_rotation").await,
        1_000_000
    );
}

async fn refused(w: &World, req: Value) -> contracts_core::ContractError {
    relation_proposal_manual_create(w.db.pool(), &actor(), &parse(req)).await.unwrap_err()
}

#[tokio::test]
async fn refuses_incomplete_disclosure_and_writes_nothing() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    // Nothing measured, only the footprint code listed.
    let req = request(&w, &a, &b, evidence(false, &["footprint_coverage_unavailable"]), &uid7());
    let err = refused(&w, req.clone()).await;
    assert_eq!(err.code, ErrorCode::RelationProposalManualEvidenceDisclosureIncomplete);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_proposal").await, 0);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_evidence").await, 0);
    // A refusal replays.
    assert_eq!(refused(&w, req).await, err);
}

#[tokio::test]
async fn refuses_unknown_references_stale_revisions_and_unsupported_kinds() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let ok = |e: Value| request(&w, &a, &b, e, &uid7());
    let full = || evidence(true, &[]);

    let mut req = ok(full());
    req["subjectRefs"][0]["entityId"] = json!(uid7());
    assert_eq!(refused(&w, req).await.code, ErrorCode::SessionNotFound);

    let mut req = ok(full());
    req["sourceRevisionRefs"][0]["revisionNumber"] = json!(9);
    assert_eq!(refused(&w, req).await.code, ErrorCode::ConcurrencyStaleRevision);

    let mut req = ok(full());
    req["sourceRevisionRefs"][0]["entityId"] = json!(b.group);
    assert_eq!(refused(&w, req).await.code, ErrorCode::PanelGroupRevisionNotFound);

    let mut req = ok(full());
    req["targetScope"]["canonicalTargetId"] = json!(uid7());
    assert_eq!(refused(&w, req).await.code, ErrorCode::CanonicalTargetNotFound);

    let mut req = ok(full());
    req["targetScope"] = json!({ "kind": "new_reviewed_cross_target", "canonicalTargetIds": [w.target, w.other_target], "purpose": "one field" });
    let created =
        relation_proposal_manual_create(w.db.pool(), &actor(), &parse(req)).await.unwrap();
    assert!(matches!(
        created.proposal.manual_relation.unwrap().target_scope,
        ManualTargetScope::NewReviewedCrossTarget { .. }
    ));
    assert_eq!(one(&w, "SELECT COUNT(*) FROM proposal_target_scope").await, 2);

    // A split stores its lineage; a mosaic kind never decodes without edges,
    // which are not stored.
    let mut req = ok(full());
    req["relationKind"] = json!("panel_split");
    req["proposedLineage"] =
        json!([{ "predecessorGroupId": a.group, "successorGroupId": b.group }]);
    let split = relation_proposal_manual_create(w.db.pool(), &actor(), &parse(req)).await.unwrap();
    assert_eq!(split.proposal.proposed_lineage_count, 1);
    let mut req = ok(full());
    req["relationKind"] = json!("mosaic_edge");
    assert!(serde_json::from_value::<ManualRelationCreateRequest>(req).is_err());
}

#[tokio::test]
async fn refuses_without_a_settings_head_and_reused_envelope_ids() {
    let w = world(false).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let req = request(&w, &a, &b, evidence(true, &[]), &uid7());
    assert_eq!(refused(&w, req).await.code, ErrorCode::MatchingSettingsRevisionNotFound);

    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let e = evidence(true, &[]);
    relation_proposal_manual_create(
        w.db.pool(),
        &actor(),
        &parse(request(&w, &a, &b, e.clone(), &uid7())),
    )
    .await
    .unwrap();
    let err = refused(&w, request(&w, &a, &b, e, &uid7())).await;
    assert_eq!(err.code, ErrorCode::ValidationRequestInvalid);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_proposal").await, 1);
}

// ── relation_proposal.accept ────────────────────────────────────────────────

use app_core_projects::proposal_accept::{relation_proposal_accept, source_revision_set_digest};
use contracts_core::sessions::heterogeneity::relations::ProposalAcceptRequest;

fn lineage_request(w: &World, source: &Panel, joining: &Panel, kind: &str) -> Value {
    let mut req = request(w, source, joining, evidence(true, &[]), &uid7());
    req["relationKind"] = json!(kind);
    req["proposedLineage"] =
        json!([{ "predecessorGroupId": joining.group, "successorGroupId": source.group }]);
    req
}

fn accept_request(proposal_id: &str, source: &Panel, command: &str) -> ProposalAcceptRequest {
    serde_json::from_value(json!({
        "proposalId": proposal_id,
        "expectedProposalRevision": 1,
        "expectedSourceRevisionSetDigest": source_revision_set_digest(std::slice::from_ref(&source.revision)),
        "mutationContext": { "commandId": command }
    }))
    .unwrap()
}

async fn text(w: &World, sql: &'static str) -> String {
    sqlx::query_scalar(sql).fetch_one(w.db.pool()).await.unwrap()
}

#[tokio::test]
async fn accept_adds_the_session_retires_its_group_and_records_the_decision() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let created = relation_proposal_manual_create(
        w.db.pool(),
        &actor(),
        &parse(lineage_request(&w, &a, &b, "panel_add")),
    )
    .await
    .unwrap();
    let id = created.proposal.proposal_id.as_str().to_owned();
    let command = uid7();
    let accept = accept_request(&id, &a, &command);

    let done = relation_proposal_accept(w.db.pool(), &actor(), &accept).await.unwrap();
    assert_eq!(done.proposal.state, RelationProposalState::Accepted);
    assert_eq!(done.proposal.proposal_revision, 2);
    assert_eq!(done.result_counts.accepted_revision_count, 1);
    assert_eq!(done.result_counts.retired_group_count, 1);
    assert_eq!(done.result_counts.panel_lineage_count, 1);
    assert!(done.cross_target_association_id.is_none());
    assert_eq!(done.proposal.decision.as_ref().unwrap().audit_id, done.audit_id);

    // Group A has a second revision holding both sessions; group B is retired.
    assert_eq!(
        one(&w, "SELECT COUNT(*) FROM panel_group_revision WHERE revision_number = 2").await,
        1
    );
    assert_eq!(one(&w, "SELECT COUNT(*) FROM panel_revision_session prs JOIN panel_group_revision r ON r.row_id = prs.panel_revision_row_id WHERE r.revision_number = 2").await, 2);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM panel_group WHERE status = 'retired'").await, 1);
    assert_eq!(text(&w, "SELECT kind FROM panel_group_lineage").await, "merge");
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_decision_panel_revision").await, 1);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_decision_retired_panel_group").await, 1);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_decision_panel_lineage").await, 1);
    let events: i64 = one(&w, "SELECT COUNT(*) FROM events WHERE topic IN ('relation_proposal.accepted','group.head_changed')").await;
    assert_eq!(events, 2);

    // Replay returns the recorded response and writes nothing.
    let replay = relation_proposal_accept(w.db.pool(), &actor(), &accept).await.unwrap();
    assert_eq!(replay, done);
    assert_eq!(
        one(&w, "SELECT COUNT(*) FROM panel_group_revision WHERE revision_number = 2").await,
        1
    );

    // A decided proposal cannot be accepted again.
    let again = relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&id, &a, &uid7()))
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::RelationProposalNotPending);
}

#[tokio::test]
async fn accept_replace_keeps_only_the_proposed_sessions() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let created = relation_proposal_manual_create(
        w.db.pool(),
        &actor(),
        &parse(lineage_request(&w, &a, &b, "panel_replace")),
    )
    .await
    .unwrap();
    let id = created.proposal.proposal_id.as_str().to_owned();
    relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&id, &a, &uid7()))
        .await
        .unwrap();
    assert_eq!(one(&w, "SELECT COUNT(*) FROM panel_revision_session prs JOIN panel_group_revision r ON r.row_id = prs.panel_revision_row_id WHERE r.revision_number = 2").await, 1);
}

#[tokio::test]
async fn accept_refuses_stale_digest_stale_head_and_ungrouped_moves() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let created = relation_proposal_manual_create(
        w.db.pool(),
        &actor(),
        &parse(lineage_request(&w, &a, &b, "panel_add")),
    )
    .await
    .unwrap();
    let id = created.proposal.proposal_id.as_str().to_owned();

    // A digest of other sources.
    let mut bad: Value = serde_json::to_value(accept_request(&id, &a, &uid7())).unwrap();
    bad["expectedSourceRevisionSetDigest"] =
        json!(source_revision_set_digest(&["other".to_owned()]));
    let err =
        relation_proposal_accept(w.db.pool(), &actor(), &serde_json::from_value(bad).unwrap())
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalStale);

    // Unknown proposal and wrong revision.
    let err =
        relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&uid7(), &a, &uid7()))
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotFound);
    let mut wrong: Value = serde_json::to_value(accept_request(&id, &a, &uid7())).unwrap();
    wrong["expectedProposalRevision"] = json!(5);
    let err =
        relation_proposal_accept(w.db.pool(), &actor(), &serde_json::from_value(wrong).unwrap())
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);
    assert_eq!(
        one(&w, "SELECT COUNT(*) FROM panel_group_revision WHERE revision_number = 2").await,
        0
    );

    // Without the lineage that retires B's group, B's session is in another group.
    let no_lineage = request(&w, &a, &b, evidence(true, &[]), &uid7());
    let open =
        relation_proposal_manual_create(w.db.pool(), &actor(), &parse(no_lineage)).await.unwrap();
    let err = relation_proposal_accept(
        w.db.pool(),
        &actor(),
        &accept_request(open.proposal.proposal_id.as_str(), &a, &uid7()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM panel_group WHERE status = 'retired'").await, 0);

    // Move A's head, then the first proposal is stale and nothing changes.
    let c = panel(&w).await;
    let advance = relation_proposal_manual_create(
        w.db.pool(),
        &actor(),
        &parse(lineage_request(&w, &a, &c, "panel_add")),
    )
    .await
    .unwrap();
    relation_proposal_accept(
        w.db.pool(),
        &actor(),
        &accept_request(advance.proposal.proposal_id.as_str(), &a, &uid7()),
    )
    .await
    .unwrap();
    let err = relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&id, &a, &uid7()))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalStale);
    assert_eq!(text(&w, "SELECT state FROM relation_proposal WHERE public_id = (SELECT public_id FROM relation_proposal ORDER BY row_id LIMIT 1)").await, "pending");
}
