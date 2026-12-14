// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value
)]

//! Spec 062 US2 relation proposals: `relation_proposal.list`, `.query`,
//! `.manual.create`, `.accept` and `.reject` (astro_plan-sgupp).

use app_core_projects::group_queries::{
    mosaic_query, panel_group_list, panel_group_membership_list, panel_group_query,
};
use app_core_projects::matching_settings::{matching_settings_update, LOCAL_ACTOR_ID};
use app_core_projects::relation_proposal_accept::{
    relation_proposal_accept, source_revision_set_digest,
};
use app_core_projects::relation_proposals::{
    relation_proposal_list, relation_proposal_manual_create, relation_proposal_query,
    relation_proposal_reject,
};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationCreateRequest, ManualRelationCreateResponse, MosaicQueryRequest,
    PanelGroupQueryRequest, PanelGroupRevisionPageRequest, PanelListRequest, ProposalAcceptRequest,
    ProposalDecisionKind, ProposalListRequest, ProposalQueryRequest, ProposalRejectRequest,
    RelationProposal, RelationProposalKind, RelationProposalState,
};
use contracts_core::sessions::heterogeneity::settings::{
    GeometryThresholdPatch, MatchingSettingsPatch, MatchingSettingsUpdateRequest,
};
use contracts_core::sessions::heterogeneity::shared::{CanonicalUuid, EntityRef};
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, Cursor, FiniteDecimal, LegacyCanonicalId, MutationContext,
    PageRequest, SafeText,
};
use persistence_core::Database;
use persistence_topology::repositories::panels::{self, InsertSingletonPanel};
use persistence_topology::test_support as support;
use serde_json::{json, Value};
use sqlx::Acquire;

const TS: &str = "2026-12-14T00:00:00.000000Z";

fn uid7() -> String {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

fn actor() -> CanonicalId {
    CanonicalId::try_new(LOCAL_ACTOR_ID).unwrap()
}

fn cid(s: &str) -> CanonicalId {
    CanonicalId::try_new(s.to_owned()).unwrap()
}

fn mutation() -> MutationContext {
    MutationContext {
        command_id: CanonicalUuid::try_new(uid7()).unwrap(),
        reason: None,
        approval_digest: None,
    }
}

struct Panel {
    group_id: String,
    revision_id: String,
    session_id: String,
    target_id: String,
    target_row: i64,
}

async fn config_row(db: &Database) -> i64 {
    match sqlx::query_scalar::<_, i64>(
        "SELECT row_id FROM spec062_config_revision WHERE revision_number = 1",
    )
    .fetch_optional(db.pool())
    .await
    .unwrap()
    {
        Some(row) => row,
        None => support::insert_config_revision(db.pool(), &uid7(), 1).await,
    }
}

async fn new_target(db: &Database) -> (i64, String) {
    let id = uid7();
    (support::insert_spec062_target(db.pool(), &id).await, id)
}

/// A light session of `target`, not in any panel group.
async fn free_session(db: &Database, target_row: i64) -> (i64, String) {
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let actor_row = support::insert_actor(pool, &uid7()).await;
    let cfg = config_row(db).await;
    let cmd = support::insert_command(pool, &uid7(), actor_row).await;
    let op = support::insert_materialization_operation(pool, &uid7(), cmd, cfg, seq).await;
    let id = uid7();
    let (row, _) = support::insert_light_session(pool, &id, &uid7(), op, target_row, seq, 0).await;
    (row, id)
}

/// A singleton panel group with one session in `target`.
async fn panel_in(db: &Database, target: &(i64, String)) -> Panel {
    let (session_row, session_id) = free_session(db, target.0).await;
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let actor_row = support::insert_actor(pool, &uid7()).await;
    let cfg = config_row(db).await;
    let group_id = uid7();
    let revision_id = uid7();
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    panels::insert_singleton_panel_group(
        &mut tx,
        &InsertSingletonPanel {
            group_public_id: &group_id,
            revision_public_id: &revision_id,
            session_row_id: session_row,
            canonical_target_row_id: target.0,
            config_revision_row_id: cfg,
            actor_row_id: actor_row,
            created_sequence: seq,
            created_at: TS,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Panel { group_id, revision_id, session_id, target_id: target.1.clone(), target_row: target.0 }
}

async fn db_with_settings() -> Database {
    let db = support::setup_db().await;
    let patch = MatchingSettingsPatch {
        same_session: Some(GeometryThresholdPatch {
            coverage_min_percent: Some(FiniteDecimal::try_new(96.0).unwrap()),
            ..GeometryThresholdPatch::default()
        }),
        ..MatchingSettingsPatch::default()
    };
    matching_settings_update(
        db.pool(),
        &actor(),
        &MatchingSettingsUpdateRequest {
            expected_revision: 0,
            patch,
            acknowledged_warning_codes: BoundedList::default(),
            mutation_context: mutation(),
        },
    )
    .await
    .unwrap();
    db
}

fn evidence(missing: &[&str]) -> Value {
    json!({
        "evidenceId": uid7(),
        "targetCompatibility": "same_target",
        "footprintCoveragePercent": 97.5,
        "centerSeparationPercent": 1.0,
        "residualSkyRotationDeg": 0.5,
        "allowedResidualRotationRangesDeg": [
            { "min": -1.0, "max": 1.0, "minInclusive": true, "maxInclusive": true }
        ],
        "parity": "match",
        "acquisitionGeometry": "compatible",
        "equipment": "unknown",
        "missingEvidenceCodes": missing,
        "thresholdSnapshot": [
            { "key": "coverage", "measuredValue": 97.5, "unit": "percent",
              "comparison": "gte", "thresholdValue": 95.0, "outcome": "pass" }
        ],
    })
}

fn panel_ref(p: &Panel) -> Value {
    json!({ "entityType": "panel_group", "entityId": p.group_id,
            "revisionId": p.revision_id, "revisionNumber": 1 })
}

fn session_ref(id: &str) -> Value {
    json!({ "entityType": "session", "entityId": id })
}

fn group_ref(p: &Panel) -> Value {
    json!({ "entityType": "panel_group", "entityId": p.group_id })
}

/// A request body; `fields` overrides or adds to the defaults.
fn request(kind: &str, scope: Value, fields: Value) -> ManualRelationCreateRequest {
    let mut body = json!({
        "relationKind": kind,
        "targetScope": scope,
        "evidence": evidence(&["equipment.unknown"]),
        "expectedMatchingSettingsRevision": 1,
        "reviewReason": "Reviewed by hand",
        "mutationContext": { "commandId": uid7() },
    });
    for (k, v) in fields.as_object().unwrap() {
        body[k] = v.clone();
    }
    serde_json::from_value(body).unwrap()
}

fn same_target(p: &Panel) -> Value {
    json!({ "kind": "same_target", "canonicalTargetId": p.target_id })
}

#[tokio::test]
async fn a_panel_relation_refuses_a_new_cross_target_scope_at_create() {
    // Review r3: accept always refuses this combination, so create must too.
    let db = db_with_settings().await;
    let (t1, t2) = (new_target(&db).await, new_target(&db).await);
    let panel = panel_in(&db, &t1).await;
    let (_, other) = free_session(&db, t2.0).await;
    let scope = json!({ "kind": "new_reviewed_cross_target",
        "canonicalTargetIds": [t1.1, t2.1], "purpose": "Pair" });
    for kind in ["panel_add", "panel_replace"] {
        let req = request(
            kind,
            scope.clone(),
            json!({
                "sourceRevisionRefs": [panel_ref(&panel)],
                "subjectRefs": [session_ref(&other)],
                "proposedMembershipRefs": [session_ref(&other)],
            }),
        );
        let err = relation_proposal_manual_create(db.pool(), &actor(), &req).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership, "{kind}");
        assert!(violation_codes(&err).contains(&"cross_target_panel_unsupported".to_owned()));
    }
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_proposal").await, 0);
}

fn panel_add(p: &Panel, added: &str) -> ManualRelationCreateRequest {
    request(
        "panel_add",
        same_target(p),
        json!({
            "sourceRevisionRefs": [panel_ref(p)],
            "subjectRefs": [session_ref(added)],
            "proposedMembershipRefs": [session_ref(added)],
        }),
    )
}

async fn create(db: &Database, req: &ManualRelationCreateRequest) -> ManualRelationCreateResponse {
    relation_proposal_manual_create(db.pool(), &actor(), req).await.unwrap()
}

async fn accept_request(db: &Database, proposal: &RelationProposal) -> ProposalAcceptRequest {
    let mut conn = db.pool().acquire().await.unwrap();
    let row: i64 = sqlx::query_scalar("SELECT row_id FROM relation_proposal WHERE public_id = ?")
        .bind(proposal.proposal_id.as_str())
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    let sources =
        persistence_topology::repositories::relation_proposal_commands::source_revision_ids(
            &mut conn, row,
        )
        .await
        .unwrap();
    ProposalAcceptRequest {
        proposal_id: proposal.proposal_id.clone(),
        expected_proposal_revision: proposal.proposal_revision,
        expected_source_revision_set_digest:
            contracts_core::sessions::heterogeneity::Digest::try_new(source_revision_set_digest(
                &sources,
            ))
            .unwrap(),
        mutation_context: mutation(),
    }
}

async fn accept(
    db: &Database,
    proposal: &RelationProposal,
) -> Result<
    contracts_core::sessions::heterogeneity::relations::ProposalAcceptResponse,
    contracts_core::ContractError,
> {
    let req = accept_request(db, proposal).await;
    relation_proposal_accept(db.pool(), &actor(), &req).await
}

async fn count(db: &Database, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(db.pool()).await.unwrap()
}

fn page(limit: u32, cursor: Option<Cursor>) -> PageRequest {
    PageRequest::try_new(cursor, limit).unwrap()
}

fn list_all(p: PageRequest) -> ProposalListRequest {
    ProposalListRequest { state: None, kind: None, target_id: None, subject_ref: None, page: p }
}

// ── create, query, list ─────────────────────────────────────────────────────

#[tokio::test]
async fn manual_create_stores_a_pending_proposal_that_query_and_list_return() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;

    let created = create(&db, &panel_add(&panel, &free)).await;
    let p = &created.proposal;
    assert_eq!(p.kind, RelationProposalKind::ManualRelation);
    assert_eq!(p.state, RelationProposalState::Pending);
    assert_eq!(p.proposal_revision, 1);
    assert_eq!((p.source_revision_count, p.subject_count, p.proposed_membership_count), (1, 1, 1));
    assert_eq!((p.proposed_edge_count, p.proposed_lineage_count), (0, 0));
    assert_eq!(p.matching_settings_revision, 1);
    assert_eq!(p.created_by.as_str(), LOCAL_ACTOR_ID);
    assert!(p.decision.is_none() && p.superseded_by_proposal_id.is_none());
    let manual = p.manual_relation.as_ref().expect("manual review");
    assert_eq!(manual.review_reason.as_str(), "Reviewed by hand");
    assert_eq!(manual.missing_evidence_codes.len(), 1);
    assert!(p.manual_relation_consistent());
    let e = &p.evidence;
    assert!((e.footprint_coverage_percent.unwrap().get() - 97.5).abs() < 1e-9);
    assert!((e.center_separation_percent.unwrap().get() - 1.0).abs() < 1e-9);
    assert!((e.residual_sky_rotation_deg.unwrap().get() - 0.5).abs() < 1e-9);
    assert_eq!(e.allowed_residual_rotation_ranges_deg.len(), 1);
    assert_eq!(e.threshold_snapshot.len(), 1);
    assert_eq!(e.missing_evidence_codes[0].as_str(), "equipment.unknown");

    let queried = relation_proposal_query(
        db.pool(),
        &ProposalQueryRequest { proposal_id: p.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(&queried, p);

    let listed = relation_proposal_list(db.pool(), &list_all(page(10, None))).await.unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(&listed.items[0], p);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM audit_event WHERE action = 'relation_proposal.manual.create' AND outcome = 'applied'").await, 1);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events WHERE topic = 'relation_proposal.created'").await,
        1
    );
}

#[tokio::test]
async fn manual_create_replays_by_command_id_and_refuses_a_changed_payload() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let req = panel_add(&panel, &free);

    let first = create(&db, &req).await;
    let again = create(&db, &req).await;
    assert_eq!(first, again, "a replay returns the recorded response");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_proposal").await, 1);

    let mut changed = req.clone();
    changed.review_reason =
        contracts_core::sessions::heterogeneity::NonBlankSafeText::try_new("Other reason").unwrap();
    let err = relation_proposal_manual_create(db.pool(), &actor(), &changed).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::IdempotencyPayloadMismatch);
}

#[tokio::test]
async fn manual_create_guards_leave_no_proposal_behind() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let other_target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let (_, foreign) = free_session(&db, other_target.0).await;

    // A different settings revision than the accepted one.
    let mut stale = panel_add(&panel, &free);
    stale.expected_matching_settings_revision = 7;
    let err = relation_proposal_manual_create(db.pool(), &actor(), &stale).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);

    // A missing measurement that the envelope does not list.
    let mut undisclosed = panel_add(&panel, &free);
    undisclosed.evidence.center_separation_percent = None;
    let err = relation_proposal_manual_create(db.pool(), &actor(), &undisclosed).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalManualEvidenceDisclosureIncomplete);
    assert_eq!(err.details.0["missingEvidenceCodes"][0], "footprint.unavailable");

    // A session outside the declared target scope.
    let err = relation_proposal_manual_create(db.pool(), &actor(), &panel_add(&panel, &foreign))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);

    // Unknown references.
    let err = relation_proposal_manual_create(db.pool(), &actor(), &panel_add(&panel, &uid7()))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SessionNotFound);

    // A reused envelope ID.
    let first = panel_add(&panel, &free);
    create(&db, &first).await;
    let mut reuse = panel_add(&panel, &free);
    reuse.evidence.evidence_id = first.evidence.evidence_id.clone();
    let err = relation_proposal_manual_create(db.pool(), &actor(), &reuse).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationRequestInvalid);

    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_proposal").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_evidence").await, 1);
    // A refused command replays its refusal.
    let err = relation_proposal_manual_create(db.pool(), &actor(), &stale).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);
}

#[tokio::test]
async fn manual_create_refuses_envelope_values_it_cannot_store() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let range = |min: f64, max: f64, min_inclusive: bool| {
        contracts_core::sessions::heterogeneity::shared::ContractRange {
            min: FiniteDecimal::try_new(min).unwrap(),
            max: FiniteDecimal::try_new(max).unwrap(),
            min_inclusive,
            max_inclusive: true,
        }
    };
    let mut over = panel_add(&panel, &free);
    over.evidence.footprint_coverage_percent = Some(FiniteDecimal::try_new(150.0).unwrap());
    let mut open = panel_add(&panel, &free);
    open.evidence.allowed_residual_rotation_ranges_deg =
        BoundedList::try_new(vec![range(-1.0, 1.0, false)]).unwrap();
    let mut inverted = panel_add(&panel, &free);
    inverted.evidence.allowed_residual_rotation_ranges_deg =
        BoundedList::try_new(vec![range(2.0, 1.0, true)]).unwrap();
    for req in [over, open, inverted] {
        let err = relation_proposal_manual_create(db.pool(), &actor(), &req).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationRequestInvalid);
    }
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_evidence").await, 0);
}

#[tokio::test]
async fn manual_create_needs_a_stored_settings_revision() {
    let db = support::setup_db().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let mut req = panel_add(&panel, &free);
    req.expected_matching_settings_revision = 0;
    let err = relation_proposal_manual_create(db.pool(), &actor(), &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsRevisionNotFound);
}

#[tokio::test]
async fn query_of_an_unknown_proposal_is_not_found() {
    let db = db_with_settings().await;
    let err =
        relation_proposal_query(db.pool(), &ProposalQueryRequest { proposal_id: cid(&uid7()) })
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotFound);
}

#[tokio::test]
async fn list_filters_pages_and_fixes_its_watermark() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let mut ids = Vec::new();
    for n in 0..3 {
        let panel = panel_in(&db, &target).await;
        let (_, free) = free_session(&db, target.0).await;
        // Distinct creation times keep the order readable.
        let req = panel_add(&panel, &free);
        let created = create(&db, &req).await;
        sqlx::query("UPDATE relation_proposal_visibility_history SET visible_sequence = visible_sequence WHERE 0")
            .execute(db.pool())
            .await
            .unwrap();
        ids.push((n, created.proposal.proposal_id.as_str().to_owned()));
    }
    let first = relation_proposal_list(db.pool(), &list_all(page(2, None))).await.unwrap();
    assert_eq!(first.items.len(), 2);
    let watermark = first.watermark.clone().expect("a watermark");
    let cursor = first.next_cursor.clone().expect("a second page");

    // A proposal created after the first page stays out of later pages.
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    create(&db, &panel_add(&panel, &free)).await;

    let second =
        relation_proposal_list(db.pool(), &list_all(page(2, Some(cursor.clone())))).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(second.next_cursor.is_none());
    assert_eq!(second.watermark, Some(watermark));
    let mut seen: Vec<String> = first
        .items
        .iter()
        .chain(second.items.iter())
        .map(|p| p.proposal_id.as_str().to_owned())
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3, "no proposal lost or repeated");

    // A cursor from another filter set is refused.
    let mut other = list_all(page(2, Some(cursor)));
    other.state = Some(RelationProposalState::Accepted);
    let err = relation_proposal_list(db.pool(), &other).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);

    // State, kind, target and subject filters.
    let mut by_state = list_all(page(10, None));
    by_state.state = Some(RelationProposalState::Accepted);
    assert!(relation_proposal_list(db.pool(), &by_state).await.unwrap().items.is_empty());
    let mut by_kind = list_all(page(10, None));
    by_kind.kind = Some(RelationProposalKind::ManualRelation);
    assert_eq!(relation_proposal_list(db.pool(), &by_kind).await.unwrap().items.len(), 4);
    let mut by_target = list_all(page(10, None));
    by_target.target_id = Some(cid(&target.1));
    assert_eq!(relation_proposal_list(db.pool(), &by_target).await.unwrap().items.len(), 4);
    by_target.target_id = Some(cid(&new_target(&db).await.1));
    assert!(relation_proposal_list(db.pool(), &by_target).await.unwrap().items.is_empty());
    let mut by_subject = list_all(page(10, None));
    by_subject.subject_ref = Some(EntityRef {
        entity_type: SafeText::try_new("session").unwrap(),
        entity_id: cid(&free),
    });
    assert_eq!(relation_proposal_list(db.pool(), &by_subject).await.unwrap().items.len(), 1);
    by_subject.subject_ref = Some(EntityRef {
        entity_type: SafeText::try_new("session").unwrap(),
        entity_id: cid(&uid7()),
    });
    let err = relation_proposal_list(db.pool(), &by_subject).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::SessionNotFound);
}

#[tokio::test]
async fn a_list_page_shows_the_state_the_proposal_had_at_its_watermark() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let panel2 = panel_in(&db, &target).await;
    let (_, free2) = free_session(&db, target.0).await;
    let one = create(&db, &panel_add(&panel, &free)).await.proposal;
    let two = create(&db, &panel_add(&panel2, &free2)).await.proposal;

    let first = relation_proposal_list(db.pool(), &list_all(page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().expect("a second page");
    // Decide the proposal the second page will show.
    let shown_first = first.items[0].proposal_id.clone();
    let rest = if shown_first == one.proposal_id { &two } else { &one };
    accept(&db, rest).await.unwrap();
    let second = relation_proposal_list(db.pool(), &list_all(page(1, Some(cursor)))).await.unwrap();
    assert_eq!(second.items[0].proposal_id, rest.proposal_id);
    assert_eq!(second.items[0].state, RelationProposalState::Pending, "as of the watermark");
    assert!(second.items[0].decision.is_none());
    let now = relation_proposal_query(
        db.pool(),
        &ProposalQueryRequest { proposal_id: rest.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(now.state, RelationProposalState::Accepted);
}

// ── accept ──────────────────────────────────────────────────────────────────

#[tokio::test]
async fn accept_panel_add_appends_a_revision_and_records_the_decision() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;

    let accepted = accept(&db, &proposal).await.unwrap();
    assert_eq!(accepted.proposal.state, RelationProposalState::Accepted);
    assert_eq!(accepted.proposal.proposal_revision, 2);
    let decision = accepted.proposal.decision.as_ref().expect("a decision");
    assert_eq!(decision.decision, ProposalDecisionKind::Accepted);
    assert_eq!(decision.audit_id, accepted.audit_id);
    let counts = &accepted.result_counts;
    assert_eq!(
        (counts.accepted_revision_count, counts.retired_group_count, counts.panel_lineage_count),
        (1, 0, 0)
    );
    assert!(accepted.cross_target_association_id.is_none());

    let head = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: LegacyCanonicalId::try_new(panel.group_id.clone()).unwrap(),
            revision_id: None,
        },
    )
    .await
    .unwrap()
    .accepted_head;
    assert_eq!(head.revision_number, 2);
    assert_eq!(head.session_count, 2);
    assert_eq!(head.matching_settings_revision, Some(1));
    // The output revision records an envelope of its own.
    assert!(head.representative_evidence_id.is_some());
    assert_ne!(
        head.representative_evidence_id.as_ref().map(CanonicalId::as_str),
        Some(proposal.evidence.evidence_id.as_str())
    );
    let members = panel_group_membership_list(
        db.pool(),
        &PanelGroupRevisionPageRequest {
            panel_group_id: LegacyCanonicalId::try_new(panel.group_id.clone()).unwrap(),
            revision_id: LegacyCanonicalId::try_new(head.revision_id.as_str().to_owned()).unwrap(),
            page: page(10, None),
        },
    )
    .await
    .unwrap();
    let ids: Vec<&str> = members.items.iter().map(|m| m.session_id.as_str()).collect();
    assert_eq!(ids, vec![panel.session_id.as_str(), free.as_str()]);

    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_panel_revision").await, 1);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events WHERE topic = 'relation_proposal.accepted'").await,
        1
    );
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events WHERE topic = 'group.head_changed'").await,
        1
    );
    assert_eq!(count(&db, "SELECT COUNT(*) FROM audit_event WHERE action = 'relation_proposal.accept' AND outcome = 'applied'").await, 1);

    // A decided proposal cannot be decided again; the replay of the first
    // accept returns its recorded response.
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotPending);
}

#[tokio::test]
async fn accept_refuses_a_stale_proposal_revision_or_source_set_and_audits_the_refusal() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;

    let mut wrong_revision = accept_request(&db, &proposal).await;
    wrong_revision.expected_proposal_revision = 9;
    let err = relation_proposal_accept(db.pool(), &actor(), &wrong_revision).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);

    let mut wrong_digest = accept_request(&db, &proposal).await;
    wrong_digest.expected_source_revision_set_digest =
        contracts_core::sessions::heterogeneity::Digest::try_new(source_revision_set_digest(&[]))
            .unwrap();
    let err = relation_proposal_accept(db.pool(), &actor(), &wrong_digest).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalStale);

    let after = relation_proposal_query(
        db.pool(),
        &ProposalQueryRequest { proposal_id: proposal.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(after.state, RelationProposalState::Pending, "a refusal decides nothing");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM audit_event WHERE action = 'relation_proposal.accept' AND outcome = 'refused'").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_snapshot").await, 0);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events WHERE topic = 'relation_proposal.accepted'").await,
        0
    );
}

#[tokio::test]
async fn accept_refuses_when_a_source_is_no_longer_the_head() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free_a) = free_session(&db, target.0).await;
    let (_, free_b) = free_session(&db, target.0).await;
    let first = create(&db, &panel_add(&panel, &free_a)).await.proposal;
    let second = create(&db, &panel_add(&panel, &free_b)).await.proposal;
    let second_accept = accept_request(&db, &second).await;

    accept(&db, &first).await.unwrap();
    let err = relation_proposal_accept(db.pool(), &actor(), &second_accept).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalStale);
    let revisions = err.details.0["revisions"].as_array().expect("stale revisions").len();
    assert_eq!(revisions, 1);
    let still = relation_proposal_query(
        db.pool(),
        &ProposalQueryRequest { proposal_id: second.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(still.state, RelationProposalState::Pending);
    // The group kept the first proposal's revision only.
    let groups = panel_group_list(
        db.pool(),
        &PanelListRequest {
            target_id: None,
            session_id: None,
            active_only: true,
            page: page(10, None),
        },
    )
    .await
    .unwrap();
    assert_eq!(groups.items[0].revision_number, 2);
    assert_eq!(groups.items[0].session_count, 2);
}

#[tokio::test]
async fn accept_refuses_a_session_that_another_group_now_holds() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let other = panel_in(&db, &target).await;
    // The proposal adds the other group's session to the first group.
    let proposal = create(&db, &panel_add(&panel, &other.session_id)).await.proposal;
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(err.details.0["violations"][0]["code"], "session_in_other_group");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM panel_group_revision").await, 2);
}

#[tokio::test]
async fn accept_panel_merge_creates_a_new_group_and_retires_every_predecessor() {
    // FR-044: a genuine merge creates a new logical identity linked to retired
    // predecessors; neither predecessor is reused.
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let a = panel_in(&db, &target).await;
    let b = panel_in(&db, &target).await;
    let members: Vec<Value> =
        [&a.session_id, &b.session_id].iter().map(|s| session_ref(s)).collect();
    let new_group = uid7();
    let merge = |members: Vec<Value>| {
        request(
            "panel_merge",
            same_target(&a),
            json!({
                "sourceRevisionRefs": [panel_ref(&a), panel_ref(&b)],
                "subjectRefs": [session_ref(&a.session_id)],
                "proposedMembershipRefs": members,
                "proposedLineage": [
                    { "predecessorGroupId": a.group_id, "successorGroupId": new_group },
                    { "predecessorGroupId": b.group_id, "successorGroupId": new_group },
                ],
            }),
        )
    };

    // Dropping a member of the predecessors is refused.
    let dropped = create(&db, &merge(members[..1].to_vec())).await.proposal;
    let err = accept(&db, &dropped).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(err.details.0["violations"][0]["code"], "member_dropped");

    let proposal = create(&db, &merge(members)).await.proposal;
    assert_eq!(proposal.source_revision_count, 2);
    let accepted = accept(&db, &proposal).await.unwrap();
    let counts = &accepted.result_counts;
    assert_eq!(
        (counts.accepted_revision_count, counts.retired_group_count, counts.panel_lineage_count),
        (1, 2, 2)
    );
    let heads = panel_group_list(
        db.pool(),
        &PanelListRequest {
            target_id: None,
            session_id: None,
            active_only: true,
            page: page(10, None),
        },
    )
    .await
    .unwrap();
    assert_eq!(heads.items.len(), 1, "only the new group stays active");
    let merged = heads.items[0].panel_group_id.as_str().to_owned();
    assert_eq!(merged, new_group, "the group the proposal named");
    assert_eq!(heads.items[0].session_count, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_retired_panel_group").await, 2);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM panel_group_lineage WHERE kind = 'merge'").await,
        2
    );
    let retired: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM panel_group g JOIN panel_group n ON n.row_id = (SELECT successor_group_row_id FROM panel_group_lineage WHERE predecessor_group_row_id = g.row_id)
         WHERE g.status = 'retired' AND n.public_id = ?",
    )
    .bind(&merged)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(retired, 2);
    // Both histories stay queryable under their retired IDs.
    let history = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: LegacyCanonicalId::try_new(a.group_id.clone()).unwrap(),
            revision_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(history.accepted_head.revision_number, 1);
}

#[tokio::test]
async fn a_merge_lineage_names_its_sources_and_one_new_identity() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let (a, b, c) =
        (panel_in(&db, &target).await, panel_in(&db, &target).await, panel_in(&db, &target).await);
    let merge = |lineage: Value| {
        request(
            "panel_merge",
            same_target(&a),
            json!({
                "sourceRevisionRefs": [panel_ref(&a), panel_ref(&b)],
                "subjectRefs": [session_ref(&a.session_id)],
                "proposedMembershipRefs": [session_ref(&a.session_id), session_ref(&b.session_id)],
                "proposedLineage": lineage,
            }),
        )
    };
    let fresh = uid7();
    let refused = |req: ManualRelationCreateRequest| {
        let db = &db;
        async move {
            let err = relation_proposal_manual_create(db.pool(), &actor(), &req).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
            violation_codes(&err)
        }
    };
    // An existing group is not a new identity (the review's reuse probe).
    let reuse = json!([
        { "predecessorGroupId": a.group_id, "successorGroupId": c.group_id },
        { "predecessorGroupId": b.group_id, "successorGroupId": c.group_id },
    ]);
    assert_eq!(refused(merge(reuse)).await, vec!["successor_exists".to_owned()]);
    let into_source = json!([
        { "predecessorGroupId": a.group_id, "successorGroupId": a.group_id },
        { "predecessorGroupId": b.group_id, "successorGroupId": a.group_id },
    ]);
    assert_eq!(refused(merge(into_source)).await, vec!["successor_exists".to_owned()]);
    // The predecessors are the sources, and there is one successor.
    let partial = json!([{ "predecessorGroupId": a.group_id, "successorGroupId": fresh }]);
    assert_eq!(refused(merge(partial)).await, vec!["lineage_sources_mismatch".to_owned()]);
    let two = json!([
        { "predecessorGroupId": a.group_id, "successorGroupId": fresh },
        { "predecessorGroupId": b.group_id, "successorGroupId": uid7() },
    ]);
    assert_eq!(refused(merge(two)).await, vec!["one_successor_required".to_owned()]);
    // Add has no lineage.
    let mut add = panel_add(&a, &c.session_id);
    add.proposed_lineage = serde_json::from_value(json!([
        { "predecessorGroupId": a.group_id, "successorGroupId": fresh }
    ]))
    .unwrap();
    let err = relation_proposal_manual_create(db.pool(), &actor(), &add).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationRequestInvalid);
    assert_eq!(err.details.0["fields"][0]["field"], "proposedLineage");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_proposal").await, 0);
}

#[tokio::test]
async fn manual_create_refuses_the_split_kinds_that_could_never_be_accepted() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let a = panel_in(&db, &target).await;
    let b = panel_in(&db, &target).await;
    let c = panel_in(&db, &target).await;
    let panel_split = request(
        "panel_split",
        same_target(&a),
        json!({
            "sourceRevisionRefs": [panel_ref(&a)],
            "subjectRefs": [session_ref(&a.session_id)],
            "proposedMembershipRefs": [session_ref(&b.session_id), session_ref(&c.session_id)],
            "proposedLineage": [
                { "predecessorGroupId": a.group_id, "successorGroupId": b.group_id },
                { "predecessorGroupId": a.group_id, "successorGroupId": c.group_id },
            ],
        }),
    );
    let mosaic_split = request(
        "mosaic_split",
        same_target(&a),
        json!({
            "sourceRevisionRefs": [{ "entityType": "mosaic", "entityId": uid7(),
                "revisionId": uid7(), "revisionNumber": 1 }],
            "subjectRefs": [group_ref(&a)],
            "proposedMembershipRefs": [group_ref(&a)],
            "proposedEdges": [edge(&uid7(), &uid7())],
            "proposedLineage": [{ "predecessorGroupId": uid7(), "successorGroupId": uid7() }],
        }),
    );
    for req in [panel_split, mosaic_split] {
        let err = relation_proposal_manual_create(db.pool(), &actor(), &req).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationRequestInvalid);
        assert_eq!(err.details.0["fields"][0]["field"], "relationKind");
    }
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_proposal").await, 0);
}

// ── mosaics ─────────────────────────────────────────────────────────────────

async fn revision_public(db: &Database, group_id: &str) -> String {
    sqlx::query_scalar(
        "SELECT r.public_id FROM panel_group g JOIN panel_group_revision r ON r.row_id = g.head_revision_row_id WHERE g.public_id = ?",
    )
    .bind(group_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

fn edge(left: &str, right: &str) -> Value {
    json!({
        "edgeId": uid7(),
        "leftPanelRevisionId": left,
        "rightPanelRevisionId": right,
        "overlapPercent": 12.5,
        "residualSkyRotationDeg": 0.25,
        "allowedResidualRotationRangesDeg": [],
        "parityMatch": true,
        "acquisitionGeometryCompatible": true,
        "evidenceId": uid7(),
        "stale": false,
    })
}

fn mosaic_request(
    kind: &str,
    scope: Value,
    panels: &[&Panel],
    edges: Vec<Value>,
) -> ManualRelationCreateRequest {
    request(
        kind,
        scope,
        json!({
            "sourceRevisionRefs": panels.iter().map(|p| panel_ref(p)).collect::<Vec<_>>(),
            "subjectRefs": [group_ref(panels[0])],
            "proposedEdges": edges,
        }),
    )
}

async fn mosaic_ids(db: &Database) -> Vec<String> {
    sqlx::query_scalar("SELECT public_id FROM mosaic ORDER BY row_id")
        .fetch_all(db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn accept_mosaic_create_then_mosaic_edge_extends_it_and_a_bridge_needs_a_merge() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let a = panel_in(&db, &target).await;
    let b = panel_in(&db, &target).await;
    let c = panel_in(&db, &target).await;
    let d = panel_in(&db, &target).await;
    let (ra, rb) =
        (revision_public(&db, &a.group_id).await, revision_public(&db, &b.group_id).await);
    let create_proposal = create(
        &db,
        &mosaic_request("mosaic_create", same_target(&a), &[&a, &b], vec![edge(&ra, &rb)]),
    )
    .await
    .proposal;
    assert_eq!(
        (create_proposal.proposed_edge_count, create_proposal.source_revision_count),
        (1, 2)
    );
    let accepted = accept(&db, &create_proposal).await.unwrap();
    assert_eq!(accepted.result_counts.accepted_revision_count, 1);
    let mosaics = mosaic_ids(&db).await;
    assert_eq!(mosaics.len(), 1);
    let head = mosaic_query(
        db.pool(),
        &MosaicQueryRequest { mosaic_id: cid(&mosaics[0]), revision_id: None },
    )
    .await
    .unwrap()
    .accepted_head;
    assert_eq!((head.revision_number, head.panel_count, head.edge_count), (1, 2, 1));
    assert_eq!(
        head.intended_target_id.as_ref().map(CanonicalId::as_str),
        Some(a.target_id.as_str())
    );
    assert!(head.captured_union_evidence_id.is_some());

    // An edge from a panel of the mosaic to a new panel extends the mosaic.
    let rc = revision_public(&db, &c.group_id).await;
    let extend = create(
        &db,
        &mosaic_request("mosaic_edge", same_target(&a), &[&b, &c], vec![edge(&rb, &rc)]),
    )
    .await
    .proposal;
    accept(&db, &extend).await.unwrap();
    assert_eq!(mosaic_ids(&db).await.len(), 1);
    let head = mosaic_query(
        db.pool(),
        &MosaicQueryRequest { mosaic_id: cid(&mosaics[0]), revision_id: None },
    )
    .await
    .unwrap()
    .accepted_head;
    assert_eq!((head.revision_number, head.panel_count, head.edge_count), (2, 3, 2));

    // A second mosaic, then an edge between the two needs a merge.
    let rd = revision_public(&db, &d.group_id).await;
    let e = panel_in(&db, &target).await;
    let re = revision_public(&db, &e.group_id).await;
    let second = create(
        &db,
        &mosaic_request("mosaic_create", same_target(&a), &[&d, &e], vec![edge(&rd, &re)]),
    )
    .await
    .proposal;
    accept(&db, &second).await.unwrap();
    assert_eq!(mosaic_ids(&db).await.len(), 2);
    let bridge = create(
        &db,
        &mosaic_request("mosaic_edge", same_target(&a), &[&c, &d], vec![edge(&rc, &rd)]),
    )
    .await
    .proposal;
    let err = accept(&db, &bridge).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalMergeRequired);
    assert_eq!(err.details.0["mosaicCount"], 2);

    // A mosaic_create over panels that already sit in a mosaic is refused.
    let again = create(
        &db,
        &mosaic_request("mosaic_create", same_target(&a), &[&a, &b], vec![edge(&ra, &rb)]),
    )
    .await
    .proposal;
    let err = accept(&db, &again).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
}

#[tokio::test]
async fn accept_a_reviewed_cross_target_scope_creates_the_association_with_the_mosaic() {
    let db = db_with_settings().await;
    let t1 = new_target(&db).await;
    let t2 = new_target(&db).await;
    let a = panel_in(&db, &t1).await;
    let b = panel_in(&db, &t2).await;
    let (ra, rb) =
        (revision_public(&db, &a.group_id).await, revision_public(&db, &b.group_id).await);
    let scope = json!({
        "kind": "new_reviewed_cross_target",
        "canonicalTargetIds": [t1.1, t2.1],
        "purpose": "Rosette and its neighbour",
    });
    let mut req = mosaic_request("mosaic_create", scope, &[&a, &b], vec![edge(&ra, &rb)]);
    req.evidence.target_compatibility =
        contracts_core::sessions::heterogeneity::relations::TargetCompatibility::ReviewedCrossTarget;
    let proposal = create(&db, &req).await.proposal;
    assert!(matches!(
        proposal.manual_relation.as_ref().unwrap().target_scope,
        contracts_core::sessions::heterogeneity::relations::ManualTargetScope::NewReviewedCrossTarget { .. }
    ));
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM cross_target_association").await,
        0,
        "creating reserves nothing"
    );

    let accepted = accept(&db, &proposal).await.unwrap();
    let association = accepted.cross_target_association_id.expect("an association");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM cross_target_association").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM cross_target_association_target").await, 2);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events WHERE topic = 'cross_target_association.created'")
            .await,
        1
    );
    let mosaics = mosaic_ids(&db).await;
    let head = mosaic_query(
        db.pool(),
        &MosaicQueryRequest { mosaic_id: cid(&mosaics[0]), revision_id: None },
    )
    .await
    .unwrap()
    .accepted_head;
    assert_eq!(head.cross_target_association_id.as_ref(), Some(&association));
    assert!(head.intended_target_id.is_none());
}

#[tokio::test]
async fn a_refused_acceptance_creates_no_association() {
    let db = db_with_settings().await;
    let t1 = new_target(&db).await;
    let t2 = new_target(&db).await;
    let a = panel_in(&db, &t1).await;
    let b = panel_in(&db, &t2).await;
    let (ra, rb) =
        (revision_public(&db, &a.group_id).await, revision_public(&db, &b.group_id).await);
    let scope = json!({
        "kind": "new_reviewed_cross_target",
        "canonicalTargetIds": [t1.1, t2.1],
        "purpose": "Two targets",
    });
    // Two panels, an edge that does not connect them to a third source.
    let c = panel_in(&db, &t1).await;
    let rc = revision_public(&db, &c.group_id).await;
    let req = mosaic_request("mosaic_create", scope, &[&a, &b, &c], vec![edge(&ra, &rb)]);
    let proposal = create(&db, &req).await.proposal;
    let _ = rc;
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(err.details.0["violations"][0]["code"], "edges_not_connected");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM cross_target_association").await, 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM mosaic").await, 0);
}

// ── review round 1 ───────────────────────────────────────────────────────────

fn violation_codes(err: &contracts_core::ContractError) -> Vec<String> {
    err.details.0["violations"]
        .as_array()
        .map(|v| v.iter().map(|x| x["code"].as_str().unwrap_or_default().to_owned()).collect())
        .unwrap_or_default()
}

fn mosaic_ref(mosaic: &str, revision: &str, number: u64) -> Value {
    json!({ "entityType": "mosaic", "entityId": mosaic,
            "revisionId": revision, "revisionNumber": number })
}

async fn mosaic_head(db: &Database, mosaic: &str) -> (String, u64) {
    let head =
        mosaic_query(db.pool(), &MosaicQueryRequest { mosaic_id: cid(mosaic), revision_id: None })
            .await
            .unwrap()
            .accepted_head;
    (head.revision_id.as_str().to_owned(), head.revision_number)
}

/// A panel pair joined into one accepted mosaic; returns the mosaic ID.
async fn mosaic_of(db: &Database, target: &(i64, String), a: &Panel, b: &Panel) -> String {
    let (ra, rb) = (revision_public(db, &a.group_id).await, revision_public(db, &b.group_id).await);
    let proposal = create(
        db,
        &mosaic_request(
            "mosaic_create",
            json!({ "kind": "same_target",
            "canonicalTargetId": target.1 }),
            &[a, b],
            vec![edge(&ra, &rb)],
        ),
    )
    .await
    .proposal;
    accept(db, &proposal).await.unwrap();
    sqlx::query_scalar(
        "SELECT m.public_id FROM mosaic m JOIN mosaic_revision_panel p ON p.mosaic_revision_row_id = m.head_revision_row_id JOIN panel_group g ON g.row_id = p.panel_group_row_id WHERE g.public_id = ?",
    )
    .bind(&a.group_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_proposal_carries_the_digest_accept_expects() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;
    let expected =
        source_revision_set_digest(&[("panel_group".to_owned(), panel.revision_id.clone())]);
    assert_eq!(proposal.source_revision_set_digest.as_str(), expected);
    let req = ProposalAcceptRequest {
        proposal_id: proposal.proposal_id.clone(),
        expected_proposal_revision: proposal.proposal_revision,
        expected_source_revision_set_digest: proposal.source_revision_set_digest.clone(),
        mutation_context: mutation(),
    };
    relation_proposal_accept(db.pool(), &actor(), &req).await.unwrap();
}

#[tokio::test]
async fn an_existing_cross_target_scope_holds_only_its_own_targets() {
    let db = db_with_settings().await;
    let (t1, t2, t3) = (new_target(&db).await, new_target(&db).await, new_target(&db).await);
    let (a, b) = (panel_in(&db, &t1).await, panel_in(&db, &t2).await);
    let (ra, rb) =
        (revision_public(&db, &a.group_id).await, revision_public(&db, &b.group_id).await);
    let new_scope = json!({ "kind": "new_reviewed_cross_target",
        "canonicalTargetIds": [t1.1, t2.1], "purpose": "Pair" });
    let association = accept(
        &db,
        &create(&db, &mosaic_request("mosaic_create", new_scope, &[&a, &b], vec![edge(&ra, &rb)]))
            .await
            .proposal,
    )
    .await
    .unwrap()
    .cross_target_association_id
    .unwrap();
    let scope = json!({ "kind": "existing_cross_target",
        "crossTargetAssociationId": association.as_str() });

    let (c, d, outside) =
        (panel_in(&db, &t1).await, panel_in(&db, &t2).await, panel_in(&db, &t3).await);
    let (rc, rd, ro) = (
        revision_public(&db, &c.group_id).await,
        revision_public(&db, &d.group_id).await,
        revision_public(&db, &outside.group_id).await,
    );
    // A subject session of another target is outside the association.
    let mut foreign_subject =
        mosaic_request("mosaic_create", scope.clone(), &[&c, &d], vec![edge(&rc, &rd)]);
    foreign_subject.subject_refs = BoundedList::try_new(vec![EntityRef {
        entity_type: SafeText::try_new("session").unwrap(),
        entity_id: cid(&outside.session_id),
    }])
    .unwrap();
    let err =
        relation_proposal_manual_create(db.pool(), &actor(), &foreign_subject).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert!(violation_codes(&err).contains(&"subject_outside_scope".to_owned()));

    // So is a source panel group of another target.
    let foreign_source =
        mosaic_request("mosaic_create", scope.clone(), &[&c, &outside], vec![edge(&rc, &ro)]);
    let err =
        relation_proposal_manual_create(db.pool(), &actor(), &foreign_source).await.unwrap_err();
    assert!(violation_codes(&err).contains(&"source_outside_scope".to_owned()));

    // Its own targets' panels are inside.
    let inside = mosaic_request("mosaic_create", scope, &[&c, &d], vec![edge(&rc, &rd)]);
    create(&db, &inside).await;
}

/// Two accepted mosaics (a,b) and (c,d), plus the merge request builder.
struct Merge {
    db: Database,
    panels: [Panel; 4],
    mosaics: [String; 2],
    sources: [(String, u64); 2],
    successor: String,
}

async fn two_mosaics() -> Merge {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let (a, b, c, d) = (
        panel_in(&db, &target).await,
        panel_in(&db, &target).await,
        panel_in(&db, &target).await,
        panel_in(&db, &target).await,
    );
    let m1 = mosaic_of(&db, &target, &a, &b).await;
    let m2 = mosaic_of(&db, &target, &c, &d).await;
    let sources = [mosaic_head(&db, &m1).await, mosaic_head(&db, &m2).await];
    Merge { db, panels: [a, b, c, d], mosaics: [m1, m2], sources, successor: uid7() }
}

impl Merge {
    fn request(&self, members: &[&Panel], edges: Vec<Value>) -> ManualRelationCreateRequest {
        request(
            "mosaic_merge",
            same_target(&self.panels[0]),
            json!({
                "sourceRevisionRefs": [
                    mosaic_ref(&self.mosaics[0], &self.sources[0].0, self.sources[0].1),
                    mosaic_ref(&self.mosaics[1], &self.sources[1].0, self.sources[1].1),
                ],
                "subjectRefs": [group_ref(&self.panels[0])],
                "proposedMembershipRefs": members.iter().map(|p| group_ref(p)).collect::<Vec<_>>(),
                "proposedEdges": edges,
                "proposedLineage": [
                    { "predecessorGroupId": self.mosaics[0], "successorGroupId": self.successor },
                    { "predecessorGroupId": self.mosaics[1], "successorGroupId": self.successor },
                ],
            }),
        )
    }

    async fn bridge(&self) -> Value {
        let rb = revision_public(&self.db, &self.panels[1].group_id).await;
        let rc = revision_public(&self.db, &self.panels[2].group_id).await;
        edge(&rb, &rc)
    }

    fn all(&self) -> Vec<&Panel> {
        self.panels.iter().collect()
    }
}

#[tokio::test]
async fn accept_mosaic_merge_creates_a_new_mosaic_and_retires_every_predecessor() {
    // FR-044: a merge creates a new logical identity linked to retired
    // predecessors, and the retired mosaics stay queryable.
    let m = two_mosaics().await;
    let db = &m.db;
    let ra = revision_public(db, &m.panels[0].group_id).await;
    let rb = revision_public(db, &m.panels[1].group_id).await;

    // The bridge is a stored edge between the mosaics' panels: with one that
    // joins nothing new the merged panels stay disconnected.
    let disconnected = create(db, &m.request(&m.all(), vec![edge(&ra, &rb)])).await.proposal;
    let err = accept(db, &disconnected).await.unwrap_err();
    assert_eq!(violation_codes(&err), vec!["edges_not_connected".to_owned()]);
    // A merge that drops a panel is refused too.
    let three = m.request(&m.all()[..3], vec![m.bridge().await]);
    let err = accept(db, &create(db, &three).await.proposal).await.unwrap_err();
    assert_eq!(
        violation_codes(&err),
        vec!["edge_endpoint_not_pinned".to_owned(), "member_dropped".to_owned()]
    );

    let proposal = create(db, &m.request(&m.all(), vec![m.bridge().await])).await.proposal;
    let accepted = accept(db, &proposal).await.unwrap();
    let counts = &accepted.result_counts;
    assert_eq!(
        (counts.accepted_revision_count, counts.retired_group_count, counts.mosaic_lineage_count),
        (1, 2, 2)
    );
    let ids = mosaic_ids(db).await;
    assert_eq!(ids.len(), 3, "the two predecessors and the new mosaic");
    let fresh: Vec<&String> = ids.iter().filter(|i| !m.mosaics.contains(i)).collect();
    assert_eq!(fresh, vec![&m.successor], "the mosaic the proposal named");
    let head = mosaic_query(
        db.pool(),
        &MosaicQueryRequest { mosaic_id: cid(fresh[0]), revision_id: None },
    )
    .await
    .unwrap()
    .accepted_head;
    assert_eq!((head.revision_number, head.panel_count, head.edge_count), (1, 4, 3));
    for old in &m.mosaics {
        let status: String = sqlx::query_scalar("SELECT status FROM mosaic WHERE public_id = ?")
            .bind(old)
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(status, "retired");
        let retired =
            mosaic_query(db.pool(), &MosaicQueryRequest { mosaic_id: cid(old), revision_id: None })
                .await
                .unwrap()
                .accepted_head;
        assert_eq!(retired.revision_number, 1, "history stays queryable");
    }
    assert_eq!(count(db, "SELECT COUNT(*) FROM mosaic_lineage WHERE kind = 'merge'").await, 2);
    assert_eq!(count(db, "SELECT COUNT(*) FROM relation_decision_retired_mosaic").await, 2);
}

#[tokio::test]
async fn a_merge_edge_must_join_panels_the_new_revision_pins() {
    // Review r2: an extra edge to an unselected panel committed an edge whose
    // endpoint the new revision does not pin.
    let m = two_mosaics().await;
    let db = &m.db;
    let target = (m.panels[0].target_row, m.panels[0].target_id.clone());
    let fifth = panel_in(db, &target).await;
    let (rd, r5) = (
        revision_public(db, &m.panels[3].group_id).await,
        revision_public(db, &fifth.group_id).await,
    );
    let req = m.request(&m.all(), vec![m.bridge().await, edge(&rd, &r5)]);
    let proposal = create(db, &req).await.proposal;
    let err = accept(db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(violation_codes(&err), vec!["edge_endpoint_not_pinned".to_owned()]);
    assert_eq!(count(db, "SELECT COUNT(*) FROM mosaic").await, 2);
    assert_eq!(count(db, "SELECT COUNT(*) FROM mosaic_revision").await, 2);
    assert_eq!(dangling_edges(db).await, 0);
}

async fn dangling_edges(db: &Database) -> i64 {
    count(
        db,
        "SELECT COUNT(*) FROM mosaic_revision_edge e
         JOIN mosaic_edge_evidence v ON v.row_id = e.edge_evidence_row_id
         WHERE NOT EXISTS (SELECT 1 FROM mosaic_revision_panel p
                 WHERE p.mosaic_revision_row_id = e.mosaic_revision_row_id
                   AND p.panel_revision_row_id = v.left_panel_revision_row_id)
            OR NOT EXISTS (SELECT 1 FROM mosaic_revision_panel p
                 WHERE p.mosaic_revision_row_id = e.mosaic_revision_row_id
                   AND p.panel_revision_row_id = v.right_panel_revision_row_id)",
    )
    .await
}

#[tokio::test]
async fn the_database_refuses_an_edge_outside_its_mosaic_revision() {
    let m = two_mosaics().await;
    let db = &m.db;
    let rev: i64 =
        sqlx::query_scalar("SELECT head_revision_row_id FROM mosaic WHERE public_id = ?")
            .bind(&m.mosaics[0])
            .fetch_one(db.pool())
            .await
            .unwrap();
    // An edge between the other mosaic's panels, pinned to this revision.
    let foreign: i64 = sqlx::query_scalar(
        "SELECT e.edge_evidence_row_id FROM mosaic_revision_edge e
         JOIN mosaic m ON m.head_revision_row_id = e.mosaic_revision_row_id
         WHERE m.public_id = ?",
    )
    .bind(&m.mosaics[1])
    .fetch_one(db.pool())
    .await
    .unwrap();
    let err = sqlx::query(
        "INSERT INTO mosaic_revision_edge (mosaic_revision_row_id, edge_evidence_row_id, ordinal)
         VALUES (?, ?, 9)",
    )
    .bind(rev)
    .bind(foreign)
    .execute(db.pool())
    .await
    .unwrap_err();
    assert!(err.to_string().contains("edge endpoints"), "{err}");
}

async fn supersede(db: &Database, predecessor: i64, replacement: i64) {
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let actor_row = support::insert_actor(pool, &uid7()).await;
    let cfg = config_row(db).await;
    let cmd = support::insert_command(pool, &uid7(), actor_row).await;
    let (plan, _) = support::insert_applied_reclassification_plan_revision(
        pool,
        predecessor,
        actor_row,
        cfg,
        cmd,
        seq,
    )
    .await;
    sqlx::query(
        "INSERT INTO session_supersession (predecessor_session_row_id, replacement_session_row_id,
             kind, applied_plan_revision_row_id, ordinal, created_sequence, created_at)
         VALUES (?, ?, 'light', ?, 0, ?, ?)",
    )
    .bind(predecessor)
    .bind(replacement)
    .bind(plan)
    .bind(seq)
    .bind(TS)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn accept_refuses_a_session_and_its_replacement_in_one_revision() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let ((old_row, old), (new_row, new)) =
        (free_session(&db, target.0).await, free_session(&db, target.0).await);
    supersede(&db, old_row, new_row).await;
    // Adding the replaced session is refused; so is holding both sides.
    let adds_replaced = create(&db, &panel_add(&panel, &old)).await.proposal;
    let err = accept(&db, &adds_replaced).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(violation_codes(&err), vec!["supersession_conflict".to_owned()]);
    let both = request(
        "panel_add",
        same_target(&panel),
        json!({
            "sourceRevisionRefs": [panel_ref(&panel)],
            "subjectRefs": [session_ref(&new)],
            "proposedMembershipRefs": [session_ref(&new), session_ref(&old)],
        }),
    );
    let err = accept(&db, &create(&db, &both).await.proposal).await.unwrap_err();
    assert_eq!(violation_codes(&err), vec!["supersession_conflict".to_owned()]);
    // The replacement alone is fine.
    accept(&db, &create(&db, &panel_add(&panel, &new)).await.proposal).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM panel_group_revision").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_snapshot").await, 1);
}

#[tokio::test]
async fn accept_is_stale_when_a_session_was_replaced_after_the_proposal() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let ((free_row, free), (other_row, _)) =
        (free_session(&db, target.0).await, free_session(&db, target.0).await);
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;
    supersede(&db, free_row, other_row).await;
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalStale);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM panel_group_revision").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_snapshot").await, 0);
    let still = relation_proposal_query(
        db.pool(),
        &ProposalQueryRequest { proposal_id: proposal.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(still.state, RelationProposalState::Pending);
}

/// Advance a session's accepted metadata-resolution head to `revision`.
async fn set_resolution_head(db: &Database, session_row: i64, revision: i64) {
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let actor_row = support::insert_actor(pool, &uid7()).await;
    let cmd = support::insert_command(pool, &uid7(), actor_row).await;
    sqlx::query(
        "INSERT INTO session_metadata_resolution
             (public_id, session_row_id, revision_number, predecessor_resolution_row_id, state,
              actor_row_id, command_row_id, created_sequence, created_at)
         VALUES (?1, ?2, ?3,
                 (SELECT row_id FROM session_metadata_resolution WHERE session_row_id = ?2 AND revision_number = ?3 - 1),
                 'accepted', ?4, ?5, ?6, ?7)",
    )
    .bind(uid7())
    .bind(session_row)
    .bind(revision)
    .bind(actor_row)
    .bind(cmd)
    .bind(seq)
    .bind(TS)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO session_metadata_resolution_head (session_row_id, head_resolution_row_id, head_generation)
         SELECT ?1, row_id, ?2 FROM session_metadata_resolution WHERE session_row_id = ?1 AND revision_number = ?3
         ON CONFLICT(session_row_id) DO UPDATE SET
             head_resolution_row_id = excluded.head_resolution_row_id,
             head_generation = excluded.head_generation",
    )
    .bind(session_row)
    .bind(revision - 1)
    .bind(revision)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn accept_is_stale_when_a_session_evidence_head_moved_after_the_proposal() {
    // Review r2: the reviewed session evidence advanced without a supersession
    // and the proposal still committed a panel revision.
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (free_row, free) = free_session(&db, target.0).await;
    set_resolution_head(&db, free_row, 1).await;
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;
    set_resolution_head(&db, free_row, 2).await;
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalStale);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM panel_group_revision").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_snapshot").await, 0);
    let still = relation_proposal_query(
        db.pool(),
        &ProposalQueryRequest { proposal_id: proposal.proposal_id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(still.state, RelationProposalState::Pending);
    // A fresh review of the new evidence is accepted.
    let fresh = create(&db, &panel_add(&panel, &free)).await.proposal;
    accept(&db, &fresh).await.unwrap();
}

#[tokio::test]
async fn accept_holds_when_the_session_evidence_is_unchanged() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (free_row, free) = free_session(&db, target.0).await;
    set_resolution_head(&db, free_row, 1).await;
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;
    accept(&db, &proposal).await.unwrap();
}

#[tokio::test]
async fn a_rejected_manual_proposal_does_not_block_a_fresh_equivalent_review() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let first = create(&db, &panel_add(&panel, &free)).await.proposal;
    relation_proposal_reject(db.pool(), &actor(), &reject_request(&first, "Not yet"))
        .await
        .unwrap();
    let again = create(&db, &panel_add(&panel, &free)).await.proposal;
    assert_eq!(again.state, RelationProposalState::Pending);
    assert_ne!(again.proposal_id, first.proposal_id);
    accept(&db, &again).await.unwrap();
}

#[tokio::test]
async fn a_list_page_hides_a_successor_that_did_not_exist_at_its_watermark() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let mut made = Vec::new();
    for _ in 0..3 {
        let panel = panel_in(&db, &target).await;
        let (_, free) = free_session(&db, target.0).await;
        made.push(create(&db, &panel_add(&panel, &free)).await.proposal);
    }
    let first = relation_proposal_list(db.pool(), &list_all(page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().expect("a second page");
    let second_id = {
        let page2 = relation_proposal_list(db.pool(), &list_all(page(1, Some(cursor.clone()))))
            .await
            .unwrap();
        page2.items[0].proposal_id.clone()
    };
    // Supersede that proposal by the one on the first page, after the watermark.
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let actor_row: i64 = sqlx::query_scalar("SELECT row_id FROM spec062_actor LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    let replacement: i64 =
        sqlx::query_scalar("SELECT row_id FROM relation_proposal WHERE public_id = ?")
            .bind(first.items[0].proposal_id.as_str())
            .fetch_one(pool)
            .await
            .unwrap();
    let row: i64 = sqlx::query_scalar("SELECT row_id FROM relation_proposal WHERE public_id = ?")
        .bind(second_id.as_str())
        .fetch_one(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE relation_proposal SET state = 'superseded', proposal_revision = 2,
             superseded_by_proposal_row_id = ?, actor_row_id = ?, reason_code = 'corrected',
             decided_sequence = ?, decided_at = ? WHERE row_id = ?",
    )
    .bind(replacement)
    .bind(actor_row)
    .bind(seq)
    .bind(TS)
    .bind(row)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE relation_proposal_visibility_history SET hidden_sequence = ?
         WHERE proposal_row_id = ? AND hidden_sequence IS NULL",
    )
    .bind(seq)
    .bind(row)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO relation_proposal_visibility_history
             (proposal_row_id, proposal_revision, state, visible_sequence)
         VALUES (?, 2, 'superseded', ?)",
    )
    .bind(row)
    .bind(seq)
    .execute(pool)
    .await
    .unwrap();

    let second = relation_proposal_list(db.pool(), &list_all(page(1, Some(cursor)))).await.unwrap();
    let shown = &second.items[0];
    assert_eq!(shown.proposal_id, second_id);
    assert_eq!(shown.state, RelationProposalState::Pending, "as of the watermark");
    assert_eq!(shown.proposal_revision, 1);
    assert!(shown.superseded_by_proposal_id.is_none(), "the successor did not exist yet");
    let now = relation_proposal_query(db.pool(), &ProposalQueryRequest { proposal_id: second_id })
        .await
        .unwrap();
    assert_eq!(now.state, RelationProposalState::Superseded);
    assert_eq!(now.superseded_by_proposal_id.as_ref(), Some(&first.items[0].proposal_id));
}

#[tokio::test]
async fn the_subject_filter_and_count_use_the_subject_role_only() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let ((_, member), (_, subject)) =
        (free_session(&db, target.0).await, free_session(&db, target.0).await);
    let req = request(
        "panel_add",
        same_target(&panel),
        json!({
            "sourceRevisionRefs": [panel_ref(&panel)],
            "subjectRefs": [session_ref(&subject)],
            "proposedMembershipRefs": [session_ref(&member)],
        }),
    );
    let created = create(&db, &req).await.proposal;
    assert_eq!(created.subject_count, 1);
    let by = |id: &str| {
        let mut list = list_all(page(10, None));
        list.subject_ref = Some(EntityRef {
            entity_type: SafeText::try_new("session").unwrap(),
            entity_id: cid(id),
        });
        list
    };
    assert_eq!(relation_proposal_list(db.pool(), &by(&subject)).await.unwrap().items.len(), 1);
    assert!(relation_proposal_list(db.pool(), &by(&member)).await.unwrap().items.is_empty());
    let by_group = {
        let mut list = list_all(page(10, None));
        list.subject_ref = Some(EntityRef {
            entity_type: SafeText::try_new("panel_group").unwrap(),
            entity_id: cid(&panel.group_id),
        });
        list
    };
    assert!(
        relation_proposal_list(db.pool(), &by_group).await.unwrap().items.is_empty(),
        "a source panel group is not a subject"
    );
}

// ── reject ──────────────────────────────────────────────────────────────────

fn reject_request(proposal: &RelationProposal, reason: &str) -> ProposalRejectRequest {
    ProposalRejectRequest {
        proposal_id: proposal.proposal_id.clone(),
        expected_proposal_revision: proposal.proposal_revision,
        rejection_reason: contracts_core::sessions::heterogeneity::NonBlankSafeText::try_new(
            reason,
        )
        .unwrap(),
        mutation_context: mutation(),
    }
}

#[tokio::test]
async fn reject_records_the_decision_the_suppression_and_the_audit() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let panel = panel_in(&db, &target).await;
    let (_, free) = free_session(&db, target.0).await;
    let proposal = create(&db, &panel_add(&panel, &free)).await.proposal;

    let stale =
        ProposalRejectRequest { expected_proposal_revision: 5, ..reject_request(&proposal, "No") };
    let err = relation_proposal_reject(db.pool(), &actor(), &stale).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);

    let req = reject_request(&proposal, "Different targets");
    let rejected = relation_proposal_reject(db.pool(), &actor(), &req).await.unwrap();
    assert_eq!(rejected.proposal.state, RelationProposalState::Rejected);
    assert_eq!(rejected.proposal.proposal_revision, 2);
    let decision = rejected.proposal.decision.as_ref().unwrap();
    assert_eq!(decision.decision, ProposalDecisionKind::Rejected);
    assert_eq!(decision.reason.as_str(), "Different targets");
    assert_eq!(decision.audit_id, rejected.audit_id);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_rejection").await, 1);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events WHERE topic = 'relation_proposal.rejected'").await,
        1
    );
    // The group is untouched.
    assert_eq!(count(&db, "SELECT COUNT(*) FROM panel_group_revision").await, 1);

    // A replay returns the recorded response; a second reject is refused.
    let again = relation_proposal_reject(db.pool(), &actor(), &req).await.unwrap();
    assert_eq!(again, rejected);
    let err = relation_proposal_reject(db.pool(), &actor(), &reject_request(&proposal, "Again"))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotPending);
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotPending);

    let listed = relation_proposal_list(
        db.pool(),
        &ProposalListRequest {
            state: Some(RelationProposalState::Rejected),
            kind: None,
            target_id: None,
            subject_ref: None,
            page: page(10, None),
        },
    )
    .await
    .unwrap();
    assert_eq!(listed.items.len(), 1);
}

#[tokio::test]
async fn reject_of_an_unknown_proposal_is_not_found() {
    let db = db_with_settings().await;
    let req = ProposalRejectRequest {
        proposal_id: cid(&uid7()),
        expected_proposal_revision: 1,
        rejection_reason: contracts_core::sessions::heterogeneity::NonBlankSafeText::try_new("x")
            .unwrap(),
        mutation_context: mutation(),
    };
    let err = relation_proposal_reject(db.pool(), &actor(), &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotFound);
}
