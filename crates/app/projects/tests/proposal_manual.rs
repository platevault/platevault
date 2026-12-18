// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Spec 062 US2 `relation_proposal.manual.create`.

use app_core_projects::matching_settings::SETTINGS_ENTITY_ID;
use app_core_projects::proposal_commands::relation_proposal_reject;
use app_core_projects::proposal_manual::relation_proposal_manual_create;
use app_core_projects::proposals::{relation_proposal_list, relation_proposal_query};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationCreateRequest, ManualTargetScope, ProposalListRequest, ProposalQueryRequest,
    ProposalRejectRequest, RelationProposalKind, RelationProposalState,
};
use contracts_core::sessions::heterogeneity::{CanonicalId, PageRequest, SafeErrorDetails};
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
    other_target_row: i64,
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
    let other_target_row = support::insert_spec062_target(pool, &other_target).await;
    let w = World { db, actor_row, cfg, cmd, target, target_row, other_target, other_target_row };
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
    panel_in(w, w.target_row).await
}

async fn panel_in(w: &World, target_row: i64) -> Panel {
    let pool = w.db.pool();
    let seq = support::insert_sequence(pool).await;
    let cmd = support::insert_command(pool, &uid7(), w.actor_row).await;
    let op = support::insert_materialization_operation(pool, &uid7(), cmd, w.cfg, seq).await;
    let session = uid7();
    let (session_row, _) =
        support::insert_light_session(pool, &session, &uid7(), op, target_row, seq, 0).await;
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
            canonical_target_row_id: target_row,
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
        "equipment": "unknown",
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
        "expectedMatchingSettingsRevision": 1,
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

// ── Preconditions, one invariant violated at a time ───────────────────────────────

/// `(code, discriminator)` of a refusal: the first stale ref's entity type,
/// the first membership violation's reason, the stale revision's entity type,
/// or the first field error's reason.
fn which(e: &contracts_core::ContractError) -> (ErrorCode, String) {
    let v = serde_json::to_value(e).unwrap();
    let d = &v["details"];
    let tag = [
        &d["staleRefs"][0]["entityType"],
        &d["violations"][0]["reason"],
        &d["entityType"],
        &d["fields"][0]["reasonCode"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .unwrap_or("")
    .to_owned();
    (e.code, tag)
}

/// Row counts every accept writes to: nothing changes on a refusal.
async fn accept_footprint(w: &World) -> Vec<i64> {
    let mut counts = Vec::new();
    for sql in [
        "SELECT COUNT(*) FROM panel_group_revision",
        "SELECT COUNT(*) FROM panel_revision_session",
        "SELECT COUNT(*) FROM panel_group WHERE status = 'retired'",
        "SELECT COUNT(*) FROM panel_group_lineage",
        "SELECT COUNT(*) FROM relation_decision_snapshot",
        "SELECT COUNT(*) FROM relation_proposal WHERE state <> 'pending'",
        "SELECT COALESCE(SUM(proposal_revision), 0) FROM relation_proposal",
        "SELECT COUNT(*) FROM events WHERE topic = 'relation_proposal.accepted'",
    ] {
        counts.push(one(w, sql).await);
    }
    counts
}

async fn session_row_of(w: &World, session: &str) -> i64 {
    sqlx::query_scalar("SELECT row_id FROM session WHERE public_id = ?")
        .bind(session)
        .fetch_one(w.db.pool())
        .await
        .unwrap()
}

async fn proposal_row_of(w: &World, proposal: &str) -> i64 {
    sqlx::query_scalar("SELECT row_id FROM relation_proposal WHERE public_id = ?")
        .bind(proposal)
        .fetch_one(w.db.pool())
        .await
        .unwrap()
}

/// Give a session a newer accepted metadata resolution.
async fn advance_resolution(w: &World, session: &str) {
    let pool = w.db.pool();
    let row = session_row_of(w, session).await;
    let seq = support::insert_sequence(pool).await;
    let resolution: i64 = sqlx::query_scalar(
        "INSERT INTO session_metadata_resolution
             (public_id, session_row_id, revision_number, state, actor_row_id,
              command_row_id, created_sequence, created_at)
         VALUES (?, ?, 1, 'accepted', ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(row)
    .bind(w.actor_row)
    .bind(w.cmd)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO session_metadata_resolution_head (session_row_id, head_resolution_row_id)
         VALUES (?, ?)",
    )
    .bind(row)
    .bind(resolution)
    .execute(pool)
    .await
    .unwrap();
}

/// Record `replacement` as the replacement of `predecessor`.
async fn supersede(w: &World, predecessor: &str, replacement: &str) {
    let pool = w.db.pool();
    let (p, r) = (session_row_of(w, predecessor).await, session_row_of(w, replacement).await);
    let seq = support::insert_sequence(pool).await;
    let (plan, _) = support::insert_applied_reclassification_plan_revision(
        pool,
        p,
        w.actor_row,
        w.cfg,
        w.cmd,
        seq,
    )
    .await;
    sqlx::query("INSERT INTO session_supersession VALUES (?, ?, 'light', ?, 0, ?, ?)")
        .bind(p)
        .bind(r)
        .bind(plan)
        .bind(seq)
        .bind(TS)
        .execute(pool)
        .await
        .unwrap();
}

async fn create(w: &World, req: Value) -> String {
    relation_proposal_manual_create(w.db.pool(), &actor(), &parse(req))
        .await
        .unwrap()
        .proposal
        .proposal_id
        .as_str()
        .to_owned()
}

#[derive(Clone, Copy, Debug)]
enum AcceptCase {
    StaleHead,
    StaleEvidence,
    ScopeTarget,
    OutsideScope,
    SupersessionPair,
    InAnotherGroup,
}

/// Each accept invariant violated alone refuses with its own error, leaves
/// the proposal pending at its revision and writes nothing.
#[tokio::test]
async fn accept_refuses_each_violated_invariant_alone_with_its_own_error() {
    let mut seen = Vec::new();
    for case in [
        AcceptCase::StaleHead,
        AcceptCase::StaleEvidence,
        AcceptCase::ScopeTarget,
        AcceptCase::OutsideScope,
        AcceptCase::SupersessionPair,
        AcceptCase::InAnotherGroup,
    ] {
        let w = world(true).await;
        let (a, b) = (panel(&w).await, panel(&w).await);
        if matches!(case, AcceptCase::SupersessionPair) {
            supersede(&w, &a.session, &b.session).await;
        }
        let req = if matches!(case, AcceptCase::InAnotherGroup) {
            request(&w, &a, &b, evidence(true, &[]), &uid7())
        } else {
            lineage_request(&w, &a, &b, "panel_add")
        };
        let id = create(&w, req).await;
        let row = proposal_row_of(&w, &id).await;
        match case {
            AcceptCase::StaleHead => {
                let c = panel(&w).await;
                let other = create(&w, lineage_request(&w, &a, &c, "panel_add")).await;
                relation_proposal_accept(
                    w.db.pool(),
                    &actor(),
                    &accept_request(&other, &a, &uid7()),
                )
                .await
                .unwrap();
            }
            AcceptCase::StaleEvidence => advance_resolution(&w, &b.session).await,
            AcceptCase::ScopeTarget => {
                sqlx::query("INSERT INTO proposal_target_scope VALUES (?, ?, 1)")
                    .bind(row)
                    .bind(w.other_target_row)
                    .execute(w.db.pool())
                    .await
                    .unwrap();
            }
            AcceptCase::OutsideScope => {
                // A subject of another target, stamped so its evidence is current.
                let stranger = panel_in(&w, w.other_target_row).await;
                let s = session_row_of(&w, &stranger.session).await;
                sqlx::query("INSERT INTO proposal_session_input VALUES (?, ?, 'subject', 1)")
                    .bind(row)
                    .bind(s)
                    .execute(w.db.pool())
                    .await
                    .unwrap();
                sqlx::query(
                    "INSERT INTO proposal_session_evidence VALUES (?, ?, NULL, NULL, 'subject')",
                )
                .bind(row)
                .bind(s)
                .execute(w.db.pool())
                .await
                .unwrap();
            }
            AcceptCase::SupersessionPair | AcceptCase::InAnotherGroup => {}
        }
        let before = accept_footprint(&w).await;
        let err =
            relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&id, &a, &uid7()))
                .await
                .unwrap_err();
        assert_eq!(accept_footprint(&w).await, before, "{case:?} changed rows");
        assert_eq!(
            sqlx::query_as::<_, (String, i64)>(
                "SELECT state, proposal_revision FROM relation_proposal WHERE row_id = ?"
            )
            .bind(row)
            .fetch_one(w.db.pool())
            .await
            .unwrap(),
            ("pending".to_owned(), 1),
            "{case:?}"
        );
        let expected = match case {
            AcceptCase::StaleHead => (ErrorCode::RelationProposalStale, "panel_group"),
            AcceptCase::StaleEvidence => (ErrorCode::RelationProposalStale, "session"),
            AcceptCase::ScopeTarget => {
                (ErrorCode::RelationProposalInvalidMembership, "scope_target_mismatch")
            }
            AcceptCase::OutsideScope => {
                (ErrorCode::RelationProposalInvalidMembership, "outside_target_scope")
            }
            AcceptCase::SupersessionPair => {
                (ErrorCode::RelationProposalInvalidMembership, "superseded_with_replacement")
            }
            AcceptCase::InAnotherGroup => {
                (ErrorCode::RelationProposalInvalidMembership, "in_another_group")
            }
        };
        let got = which(&err);
        assert_eq!((got.0, got.1.as_str()), expected, "{case:?}");
        assert!(!seen.contains(&got), "{case:?} shares its error with another case");
        seen.push(got);
    }
}

/// Review P1: a session's evidence head advanced after the proposal was
/// written, while the panel head stayed current.
#[tokio::test]
async fn accept_refuses_when_a_joining_session_evidence_head_moved() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    advance_resolution(&w, &b.session).await;
    let id = create(&w, lineage_request(&w, &a, &b, "panel_add")).await;
    // Current when stamped: a second resolution for B moves its head.
    let pool = w.db.pool();
    let row = session_row_of(&w, &b.session).await;
    let seq = support::insert_sequence(pool).await;
    let previous: i64 = sqlx::query_scalar(
        "SELECT head_resolution_row_id FROM session_metadata_resolution_head WHERE session_row_id = ?",
    )
    .bind(row)
    .fetch_one(pool)
    .await
    .unwrap();
    let next: i64 = sqlx::query_scalar(
        "INSERT INTO session_metadata_resolution
             (public_id, session_row_id, revision_number, predecessor_resolution_row_id, state,
              actor_row_id, command_row_id, created_sequence, created_at)
         VALUES (?, ?, 2, ?, 'accepted', ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(row)
    .bind(previous)
    .bind(w.actor_row)
    .bind(w.cmd)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE session_metadata_resolution_head
         SET head_resolution_row_id = ?, head_generation = head_generation + 1
         WHERE session_row_id = ?",
    )
    .bind(next)
    .bind(row)
    .execute(pool)
    .await
    .unwrap();

    let err = relation_proposal_accept(pool, &actor(), &accept_request(&id, &a, &uid7()))
        .await
        .unwrap_err();
    assert_eq!(which(&err), (ErrorCode::RelationProposalStale, "session".to_owned()));
    let v = serde_json::to_value(&err).unwrap();
    assert_eq!(v["details"]["staleRefs"][0]["entityId"], json!(b.session));
    assert_eq!(v["details"]["staleRefs"][0]["revisionNumber"], json!(2));
    assert_eq!(one(&w, "SELECT COUNT(*) FROM panel_group WHERE status = 'retired'").await, 0);
}

/// A database failure after the first writes rolls every write back.
#[tokio::test]
async fn accept_rolls_back_when_the_decision_snapshot_write_fails() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let id = create(&w, lineage_request(&w, &a, &b, "panel_add")).await;
    sqlx::query(
        "CREATE TRIGGER test_fail_snapshot BEFORE INSERT ON relation_decision_snapshot
         BEGIN SELECT RAISE(ABORT, 'forced failure'); END",
    )
    .execute(w.db.pool())
    .await
    .unwrap();
    let before = accept_footprint(&w).await;
    relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&id, &a, &uid7()))
        .await
        .unwrap_err();
    assert_eq!(accept_footprint(&w).await, before);
    assert_eq!(
        text(&w, "SELECT state FROM relation_proposal ORDER BY row_id LIMIT 1").await,
        "pending"
    );
}

#[derive(Clone, Copy, Debug)]
enum CreateCase {
    SettingsRevision,
    WrongTarget,
    EmptyBound,
    SourceRevisionNumber,
    Disclosure,
}

/// Each manual.create invariant violated alone refuses with its own error
/// and writes no proposal and no envelope.
#[tokio::test]
async fn create_refuses_each_violated_invariant_alone_with_its_own_error() {
    let mut seen = Vec::new();
    for case in [
        CreateCase::SettingsRevision,
        CreateCase::WrongTarget,
        CreateCase::EmptyBound,
        CreateCase::SourceRevisionNumber,
        CreateCase::Disclosure,
    ] {
        let w = world(true).await;
        let (a, b) = (panel(&w).await, panel(&w).await);
        let mut req = request(&w, &a, &b, evidence(true, &[]), &uid7());
        match case {
            CreateCase::SettingsRevision => req["expectedMatchingSettingsRevision"] = json!(999),
            CreateCase::WrongTarget => {
                req["targetScope"]["canonicalTargetId"] = json!(w.other_target);
            }
            CreateCase::EmptyBound => {
                req["evidence"]["allowedResidualRotationRangesDeg"] = json!([
                    { "min": 0.5, "max": 0.5, "minInclusive": false, "maxInclusive": true }
                ]);
            }
            CreateCase::SourceRevisionNumber => {
                req["sourceRevisionRefs"][0]["revisionNumber"] = json!(2);
            }
            CreateCase::Disclosure => {
                req["evidence"] = evidence(false, &["footprint_coverage_unavailable"]);
            }
        }
        let err = refused(&w, req).await;
        assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_proposal").await, 0, "{case:?}");
        assert_eq!(one(&w, "SELECT COUNT(*) FROM relation_evidence").await, 0, "{case:?}");
        assert_eq!(one(&w, "SELECT COUNT(*) FROM proposal_session_evidence").await, 0, "{case:?}");
        let expected = match case {
            CreateCase::SettingsRevision => {
                (ErrorCode::ConcurrencyStaleRevision, "matching_settings")
            }
            CreateCase::WrongTarget => {
                (ErrorCode::RelationProposalInvalidMembership, "outside_target_scope")
            }
            CreateCase::EmptyBound => (ErrorCode::ValidationRequestInvalid, "empty"),
            CreateCase::SourceRevisionNumber => {
                (ErrorCode::ConcurrencyStaleRevision, "panel_group")
            }
            CreateCase::Disclosure => {
                (ErrorCode::RelationProposalManualEvidenceDisclosureIncomplete, "")
            }
        };
        let got = which(&err);
        assert_eq!((got.0, got.1.as_str()), expected, "{case:?}");
        assert!(!seen.contains(&got), "{case:?} shares its error with another case");
        seen.push(got);
    }
}

/// Review P1: a `same_target` scope that owns neither panel.
#[tokio::test]
async fn create_refuses_a_scope_that_owns_none_of_the_references() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let mut req = request(&w, &a, &b, evidence(true, &[]), &uid7());
    req["targetScope"]["canonicalTargetId"] = json!(w.other_target);
    let err = refused(&w, req).await;
    let v = serde_json::to_value(&err).unwrap();
    let refs: Vec<&str> = v["details"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["ref"].as_str().unwrap())
        .collect();
    // The source revision, the subject and the member.
    assert_eq!(refs, [a.revision.as_str(), b.session.as_str(), b.session.as_str()]);
}

/// Review P2: the stale settings error decodes as `SafeErrorDetails` and
/// names the settings entity.
#[tokio::test]
async fn create_settings_conflict_details_decode_with_the_settings_entity_id() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let mut req = request(&w, &a, &b, evidence(true, &[]), &uid7());
    req["expectedMatchingSettingsRevision"] = json!(999);
    let err = refused(&w, req).await;
    let v = serde_json::to_value(&err).unwrap();
    let details: SafeErrorDetails = serde_json::from_value(v["details"].clone()).unwrap();
    let SafeErrorDetails::StaleEntity {
        entity_type,
        entity_id,
        expected_revision,
        actual_revision,
    } = details
    else {
        panic!("not a stale_entity: {details:?}");
    };
    assert_eq!(entity_type.as_str(), "matching_settings");
    assert_eq!(entity_id.as_str(), SETTINGS_ENTITY_ID);
    assert_eq!((expected_revision, actual_revision), (999, 1));
}

/// Review P1: a reference whose entity type is not the one its position
/// takes is refused, never read as another entity with the same ID.
#[tokio::test]
async fn create_refuses_a_reference_of_another_entity_type_and_writes_nothing() {
    for (field, path) in [
        ("subjectRefs", "/subjectRefs/0/entityType"),
        ("proposedMembershipRefs", "/proposedMembershipRefs/0/entityType"),
        ("sourceRevisionRefs", "/sourceRevisionRefs/0/entityType"),
    ] {
        let w = world(true).await;
        let (a, b) = (panel(&w).await, panel(&w).await);
        let mut req = request(&w, &a, &b, evidence(true, &[]), &uid7());
        // The session's ID under a panel revision type, and the reverse.
        *req.pointer_mut(path).unwrap() =
            json!(if field == "sourceRevisionRefs" { "session" } else { "panel_group_revision" });
        let err = refused(&w, req).await;
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(err.code, ErrorCode::ValidationRequestInvalid, "{field}");
        assert_eq!(v["details"]["fields"][0]["field"], json!(field), "{field}");
        assert_eq!(which(&err).1, "entity_type_unsupported", "{field}");
        for sql in [
            "SELECT COUNT(*) FROM relation_proposal",
            "SELECT COUNT(*) FROM relation_evidence",
            "SELECT COUNT(*) FROM proposal_session_input",
            "SELECT COUNT(*) FROM proposal_session_evidence",
        ] {
            assert_eq!(one(&w, sql).await, 0, "{field}: {sql}");
        }
    }
}

/// Insert an accepted equipment resolution for a session and point its head
/// at it. Returns its row.
async fn advance_equipment(w: &World, session: &str, focal_mm: i64, severity: &str) -> i64 {
    let pool = w.db.pool();
    let row = session_row_of(w, session).await;
    let seq = support::insert_sequence(pool).await;
    let previous: Option<i64> = sqlx::query_scalar(
        "SELECT head_resolution_row_id FROM session_equipment_resolution_head
         WHERE session_row_id = ?",
    )
    .bind(row)
    .fetch_optional(pool)
    .await
    .unwrap();
    let number = if previous.is_some() { 2 } else { 1 };
    let next: i64 = sqlx::query_scalar(
        "INSERT INTO session_equipment_resolution
             (public_id, session_row_id, revision_number, predecessor_resolution_row_id,
              focal_length_reported_um, comparison_severity, assignment_mode,
              config_revision_row_id, actor_row_id, created_sequence, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 'reviewed', ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(row)
    .bind(number)
    .bind(previous)
    .bind(focal_mm * 1000)
    .bind(severity)
    .bind(w.cfg)
    .bind(w.actor_row)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO session_equipment_resolution_head (session_row_id, head_resolution_row_id)
         VALUES (?, ?)
         ON CONFLICT (session_row_id) DO UPDATE
         SET head_resolution_row_id = excluded.head_resolution_row_id,
             head_generation = head_generation + 1",
    )
    .bind(row)
    .bind(next)
    .execute(pool)
    .await
    .unwrap();
    next
}

/// Review P1: the joining session's accepted equipment resolution moved
/// after the proposal was written, while its metadata head and the source
/// panel head stayed current. Unmoved, the same proposal accepts.
#[tokio::test]
async fn accept_refuses_when_a_joining_session_equipment_resolution_moved() {
    for moved in [false, true] {
        let w = world(true).await;
        let (a, b) = (panel(&w).await, panel(&w).await);
        let first = advance_equipment(&w, &b.session, 500, "normal").await;
        let id = create(&w, lineage_request(&w, &a, &b, "panel_add")).await;
        let _ = first;
        if moved {
            advance_equipment(&w, &b.session, 900, "red").await;
        }
        let before = accept_footprint(&w).await;
        let result =
            relation_proposal_accept(w.db.pool(), &actor(), &accept_request(&id, &a, &uid7()))
                .await;
        if !moved {
            result.unwrap();
            continue;
        }
        let err = result.unwrap_err();
        assert_eq!(which(&err), (ErrorCode::RelationProposalStale, "session".to_owned()));
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(v["details"]["staleRefs"][0]["entityId"], json!(b.session));
        assert_eq!(v["details"]["staleRefs"][0]["revisionNumber"], json!(2));
        assert_eq!(accept_footprint(&w).await, before);
        assert_eq!(one(&w, "SELECT COUNT(*) FROM panel_group WHERE status = 'retired'").await, 0);
    }
}

/// Review P1: a caller's settings revision other than the head.
#[tokio::test]
async fn create_refuses_a_settings_revision_other_than_the_head() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let mut req = request(&w, &a, &b, evidence(true, &[]), &uid7());
    req["expectedMatchingSettingsRevision"] = json!(999);
    let err = refused(&w, req).await;
    let v = serde_json::to_value(&err).unwrap();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);
    assert_eq!(v["details"]["expectedRevision"], json!(999));
    assert_eq!(v["details"]["actualRevision"], json!(1));
}

/// Review P2: an exclusive endpoint survives create, query and list.
#[tokio::test]
async fn rotation_range_endpoint_flags_round_trip() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    let mut e = evidence(true, &[]);
    e["allowedResidualRotationRangesDeg"] = json!([
        { "min": -0.5, "max": 0.5, "minInclusive": false, "maxInclusive": true },
        { "min": 1.0, "max": 2.0, "minInclusive": true, "maxInclusive": false }
    ]);
    let created = relation_proposal_manual_create(
        w.db.pool(),
        &actor(),
        &parse(request(&w, &a, &b, e, &uid7())),
    )
    .await
    .unwrap();
    let flags = |p: &contracts_core::sessions::heterogeneity::relations::RelationProposal| {
        p.evidence
            .allowed_residual_rotation_ranges_deg
            .iter()
            .map(|r| (r.min_inclusive, r.max_inclusive))
            .collect::<Vec<_>>()
    };
    let want = vec![(false, true), (true, false)];
    assert_eq!(flags(&created.proposal), want);
    let queried = relation_proposal_query(
        w.db.pool(),
        &ProposalQueryRequest { proposal_id: created.proposal.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(flags(&queried), want);
    let listed = relation_proposal_list(
        w.db.pool(),
        &ProposalListRequest {
            state: None,
            kind: None,
            target_id: None,
            subject_ref: None,
            page: PageRequest::try_new(None, 10).unwrap(),
        },
    )
    .await
    .unwrap();
    assert_eq!(flags(&listed.items[0]), want);
}

/// Review P2: the subject filter matches subjects only, never sources.
#[tokio::test]
async fn list_subject_filter_ignores_source_revisions() {
    let w = world(true).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    create(&w, request(&w, &a, &b, evidence(true, &[]), &uid7())).await;
    let list = |entity_type: &str, entity_id: &str| {
        let req: ProposalListRequest = serde_json::from_value(json!({
            "subjectRef": { "entityType": entity_type, "entityId": entity_id },
            "page": { "limit": 10 }
        }))
        .unwrap();
        let pool = w.db.pool().clone();
        async move { relation_proposal_list(&pool, &req).await.unwrap().items.len() }
    };
    assert_eq!(list("panel_group_revision", &a.revision).await, 0, "source only");
    assert_eq!(list("session", &b.session).await, 1, "subject");
}

// ── Stale equipment evidence: the sequence matrix (review r3) ──────────────────

/// One camera and optical profile, for equipment resolutions that resolve
/// them.
async fn kit(w: &World) -> (i64, i64) {
    let pool = w.db.pool();
    let seq = support::insert_sequence(pool).await;
    let camera: i64 = sqlx::query_scalar(
        "INSERT INTO camera (public_id, display_name, created_sequence, created_at)
         VALUES (?, 'cam', ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    let profile: i64 = sqlx::query_scalar(
        "INSERT INTO optical_profile
             (public_id, display_name, representative_focal_length_um,
              representative_raster_width, representative_raster_height,
              created_sequence, created_at)
         VALUES (?, 'scope', 500000, 6000, 4000, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    (camera, profile)
}

/// Give a session a new accepted equipment resolution on `(camera, profile)`
/// and point its head at it.
async fn equip(w: &World, session: &str, kit: (i64, i64), focal_mm: i64, severity: &str) {
    let (camera, profile) = kit;
    let pool = w.db.pool();
    let session_row = session_row_of(w, session).await;
    let seq = support::insert_sequence(pool).await;
    let previous: Option<i64> = sqlx::query_scalar(
        "SELECT head_resolution_row_id FROM session_equipment_resolution_head
         WHERE session_row_id = ?",
    )
    .bind(session_row)
    .fetch_optional(pool)
    .await
    .unwrap();
    let number: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(revision_number), 0) + 1 FROM session_equipment_resolution
         WHERE session_row_id = ?",
    )
    .bind(session_row)
    .fetch_one(pool)
    .await
    .unwrap();
    let next: i64 = sqlx::query_scalar(
        "INSERT INTO session_equipment_resolution
             (public_id, session_row_id, revision_number, predecessor_resolution_row_id,
              camera_row_id, optical_profile_row_id, focal_length_reported_um,
              comparison_severity, assignment_mode, config_revision_row_id, actor_row_id,
              created_sequence, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'reviewed', ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(session_row)
    .bind(number)
    .bind(previous)
    .bind(camera)
    .bind(profile)
    .bind(focal_mm * 1000)
    .bind(severity)
    .bind(w.cfg)
    .bind(w.actor_row)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO session_equipment_resolution_head (session_row_id, head_resolution_row_id)
         VALUES (?, ?)
         ON CONFLICT (session_row_id) DO UPDATE
         SET head_resolution_row_id = excluded.head_resolution_row_id,
             head_generation = head_generation + 1",
    )
    .bind(session_row)
    .bind(next)
    .execute(pool)
    .await
    .unwrap();
}

/// A panel's current head as a [`Panel`] source, and its revision number.
async fn head_of(w: &World, p: &Panel) -> (Panel, i64) {
    let (revision, number): (String, i64) = sqlx::query_as(
        "SELECT r.public_id, r.revision_number FROM panel_group g
         JOIN panel_group_revision r ON r.row_id = g.head_revision_row_id
         WHERE g.public_id = ?",
    )
    .bind(&p.group)
    .fetch_one(w.db.pool())
    .await
    .unwrap();
    (Panel { group: p.group.clone(), revision, session: p.session.clone() }, number)
}

/// A `panel_add` of `joining` into `source`'s current head, retiring
/// `joining`'s group, with the given equipment claim.
async fn add_request(w: &World, source: &Panel, joining: &Panel, equipment: &str) -> Value {
    let (head, number) = head_of(w, source).await;
    let mut req = lineage_request(w, &head, joining, "panel_add");
    req["sourceRevisionRefs"][0]["revisionNumber"] = json!(number);
    req["evidence"]["equipment"] = json!(equipment);
    req
}

/// Accept `id` against `source`'s current head.
async fn accept_now(
    w: &World,
    id: &str,
    source: &Panel,
) -> Result<
    contracts_core::sessions::heterogeneity::relations::ProposalAcceptResponse,
    contracts_core::ContractError,
> {
    let (head, _) = head_of(w, source).await;
    relation_proposal_accept(w.db.pool(), &actor(), &accept_request(id, &head, &uid7())).await
}

/// Add `joining` to `source` through an accepted proposal with no claim.
async fn add_member(w: &World, source: &Panel, joining: &Panel) {
    let id = create(w, add_request(w, source, joining, "unknown").await).await;
    accept_now(w, &id, source).await.unwrap();
}

/// A new head revision of `group` with `members` and `representative`,
/// attributed to an existing proposal row.
async fn append_revision(w: &World, group: &Panel, members: &[&str], representative: &str) {
    let pool = w.db.pool();
    let group_row: i64 = sqlx::query_scalar("SELECT row_id FROM panel_group WHERE public_id = ?")
        .bind(&group.group)
        .fetch_one(pool)
        .await
        .unwrap();
    let proposal: i64 = sqlx::query_scalar("SELECT MIN(row_id) FROM relation_proposal")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut rows = Vec::new();
    for (i, m) in members.iter().enumerate() {
        rows.push((session_row_of(w, m).await, i64::try_from(i).unwrap()));
    }
    let rep = session_row_of(w, representative).await;
    let seq = support::insert_sequence(pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let (g, head) = panels::fetch_panel_group_head(&mut tx, group_row).await.unwrap();
    panels::append_panel_revision(
        &mut tx,
        &panels::AppendPanelRevision {
            revision_public_id: &uid7(),
            panel_group_row_id: group_row,
            parent_revision_row_id: head.row_id,
            current_revision_number: head.revision_number,
            members: &rows,
            representative_session_row_id: rep,
            proposal_row_id: proposal,
            evidence_row_id: None,
            config_revision_row_id: w.cfg,
            actor_row_id: w.actor_row,
            reason_code: "test_edit",
            created_sequence: seq,
            created_at: TS,
            expected_head_generation: g.head_generation,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// One edit made between `manual.create` and `accept`.
#[derive(Clone, Copy, Debug)]
enum Edit {
    None,
    /// Review r3 sequence 1: the kept source representative's equipment.
    RepresentativeEquipment,
    MemberEquipment,
    SourceMemberEquipment,
    MemberMetadata,
    SourceMemberAdd,
    SourceMemberRemove,
    SourceRepresentative,
    DonorRevision,
    DonorMemberAdd,
}

/// Every equipment fact a `panel_add` with an `equipment: compatible` claim
/// depends on, edited alone between create and accept, makes accept refuse
/// with `relation_proposal.stale` naming the moved fact, and write nothing.
/// Source A holds sessions A (representative) and C; B joins from its own
/// group, which accept retires. All share one camera, profile and 500 mm.
#[tokio::test]
#[allow(clippy::many_single_char_names)]
async fn accept_refuses_every_stale_equipment_basis_edit() {
    for edit in [
        Edit::None,
        Edit::RepresentativeEquipment,
        Edit::MemberEquipment,
        Edit::SourceMemberEquipment,
        Edit::MemberMetadata,
        Edit::SourceMemberAdd,
        Edit::SourceMemberRemove,
        Edit::SourceRepresentative,
        Edit::DonorRevision,
        Edit::DonorMemberAdd,
    ] {
        let w = world(true).await;
        let k = kit(&w).await;
        let (a, b, c) = (panel(&w).await, panel(&w).await, panel(&w).await);
        for p in [&a, &b, &c] {
            equip(&w, &p.session, k, 500, "normal").await;
        }
        add_member(&w, &a, &c).await;
        let id = create(&w, add_request(&w, &a, &b, "compatible").await).await;
        let a_group = head_of(&w, &a).await.0;
        let b_group = head_of(&w, &b).await.0;
        let moved: (&str, &str) = match edit {
            Edit::None => ("", ""),
            Edit::RepresentativeEquipment => {
                equip(&w, &a.session, k, 900, "red").await;
                ("session", a.session.as_str())
            }
            Edit::MemberEquipment => {
                equip(&w, &b.session, k, 900, "red").await;
                ("session", b.session.as_str())
            }
            Edit::SourceMemberEquipment => {
                equip(&w, &c.session, k, 900, "red").await;
                ("session", c.session.as_str())
            }
            Edit::MemberMetadata => {
                advance_resolution(&w, &b.session).await;
                ("session", b.session.as_str())
            }
            Edit::SourceMemberAdd => {
                let d = panel(&w).await;
                add_member(&w, &a, &d).await;
                ("panel_group", a_group.group.as_str())
            }
            Edit::SourceMemberRemove => {
                append_revision(&w, &a, &[&a.session], &a.session).await;
                ("panel_group", a_group.group.as_str())
            }
            Edit::SourceRepresentative => {
                append_revision(&w, &a, &[&a.session, &c.session], &c.session).await;
                ("panel_group", a_group.group.as_str())
            }
            Edit::DonorRevision => {
                append_revision(&w, &b, &[&b.session], &b.session).await;
                ("panel_group", b_group.group.as_str())
            }
            Edit::DonorMemberAdd => {
                let d = panel(&w).await;
                add_member(&w, &b, &d).await;
                ("panel_group", b_group.group.as_str())
            }
        };
        let before = accept_footprint(&w).await;
        // Accept against the source head the proposal was written for.
        let result = relation_proposal_accept(
            w.db.pool(),
            &actor(),
            &accept_request(&id, &a_group, &uid7()),
        )
        .await;
        if matches!(edit, Edit::None) {
            assert_eq!(result.unwrap().result_counts.retired_group_count, 1);
            continue;
        }
        let err = result.expect_err(&format!("{edit:?} accepted"));
        assert_eq!(err.code, ErrorCode::RelationProposalStale, "{edit:?}");
        let v = serde_json::to_value(&err).unwrap();
        let refs = v["details"]["staleRefs"].as_array().unwrap().clone();
        assert!(
            refs.iter()
                .any(|r| r["entityType"] == json!(moved.0) && r["entityId"] == json!(moved.1)),
            "{edit:?}: {refs:?}"
        );
        assert_eq!(accept_footprint(&w).await, before, "{edit:?} changed rows");
    }
}

/// The kept representative is named in the stored basis, not by the caller.
#[tokio::test]
async fn create_stamps_the_kept_source_representative() {
    let w = world(true).await;
    let k = kit(&w).await;
    let (a, b) = (panel(&w).await, panel(&w).await);
    equip(&w, &a.session, k, 500, "normal").await;
    equip(&w, &b.session, k, 500, "normal").await;
    create(&w, add_request(&w, &a, &b, "compatible").await).await;
    let kept: String = sqlx::query_scalar(
        "SELECT s.public_id FROM proposal_session_evidence e JOIN session s ON s.row_id = e.session_row_id
         WHERE e.basis_role = 'kept_representative'",
    )
    .fetch_one(w.db.pool())
    .await
    .unwrap();
    assert_eq!(kept, a.session);
    assert_eq!(one(&w, "SELECT COUNT(*) FROM proposal_donor_revision").await, 1);
}

/// Review r3 sequence 2: B is measured at 500 mm, then changes to 900 mm/red
/// before the unchanged request is submitted. Create checks the compatible
/// claim against the current resolutions (`sessions-groups-proposals.md:663-669`
/// guards evidence at submission) and stores nothing; each other contradiction
/// is refused the same way, and a claim of `unknown` is not checked.
///
/// Review r4: the check reads the stored FR-090 outcome (same camera, same
/// optical profile, severity not `red`) and compares no focal lengths, so a
/// 505 mm session on the 500 mm session's profile (`normal` or `yellow`) is
/// created. A pair on one profile is compatible whatever the focal readings.
#[tokio::test]
#[allow(clippy::many_single_char_names)]
async fn create_refuses_a_compatible_claim_the_current_equipment_contradicts() {
    #[derive(Clone, Copy, Debug)]
    enum Change {
        Same,
        Unknown,
        FocalAndRed,
        /// 500 vs 505 mm, same camera and profile, `normal`.
        Near,
        /// 500 vs 525 mm: exactly 5% from the representative, `normal`.
        FivePercent,
        /// Review band (FR-090 above 5% through 10%): `yellow` is not `red`.
        Yellow,
        /// 900 mm on the same profile at `normal`: the stored outcome rules.
        FarSameProfile,
        Red,
        Camera,
        Profile,
        NoHead,
        RepresentativeRed,
        /// Found by the round-4 adversary: a kept source member that is
        /// neither the representative nor proposed.
        SourceMember,
    }
    for change in [
        Change::Same,
        Change::Unknown,
        Change::FocalAndRed,
        Change::Near,
        Change::FivePercent,
        Change::Yellow,
        Change::FarSameProfile,
        Change::Red,
        Change::Camera,
        Change::Profile,
        Change::NoHead,
        Change::RepresentativeRed,
        Change::SourceMember,
    ] {
        let w = world(true).await;
        let k = kit(&w).await;
        let other = kit(&w).await;
        let (a, b, c) = (panel(&w).await, panel(&w).await, panel(&w).await);
        equip(&w, &a.session, k, 500, "normal").await;
        equip(&w, &c.session, k, 500, "normal").await;
        add_member(&w, &a, &c).await;
        if !matches!(change, Change::NoHead) {
            equip(&w, &b.session, k, 500, "normal").await;
        }
        // Measured above; the request is prepared now, the edit lands next.
        let claim = if matches!(change, Change::Unknown) { "unknown" } else { "compatible" };
        let req = add_request(&w, &a, &b, claim).await;
        match change {
            Change::Same | Change::NoHead => {}
            Change::Unknown | Change::FocalAndRed => equip(&w, &b.session, k, 900, "red").await,
            Change::Near => equip(&w, &b.session, k, 505, "normal").await,
            Change::FivePercent => equip(&w, &b.session, k, 525, "normal").await,
            Change::Yellow => equip(&w, &b.session, k, 540, "yellow").await,
            Change::FarSameProfile => equip(&w, &b.session, k, 900, "normal").await,
            Change::Red => equip(&w, &b.session, k, 500, "red").await,
            Change::Camera => equip(&w, &b.session, (other.0, k.1), 500, "normal").await,
            Change::Profile => equip(&w, &b.session, (k.0, other.1), 500, "normal").await,
            Change::RepresentativeRed => equip(&w, &a.session, k, 500, "red").await,
            Change::SourceMember => equip(&w, &c.session, k, 900, "red").await,
        }
        let before = (
            one(&w, "SELECT COUNT(*) FROM relation_proposal").await,
            one(&w, "SELECT COUNT(*) FROM relation_evidence").await,
        );
        let result = relation_proposal_manual_create(w.db.pool(), &actor(), &parse(req)).await;
        if matches!(
            change,
            Change::Same
                | Change::Unknown
                | Change::Near
                | Change::FivePercent
                | Change::Yellow
                | Change::FarSameProfile
        ) {
            result.unwrap();
            continue;
        }
        let err = result.expect_err(&format!("{change:?} created"));
        assert_eq!(err.code, ErrorCode::ValidationRequestInvalid, "{change:?}");
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(v["details"]["fields"][0]["field"], json!("evidence.equipment"), "{change:?}");
        let after = (
            one(&w, "SELECT COUNT(*) FROM relation_proposal").await,
            one(&w, "SELECT COUNT(*) FROM relation_evidence").await,
        );
        assert_eq!(after, before, "{change:?} stored rows");
    }
}
