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
    session_row: i64,
    group_row: i64,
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
    let (group_row, _) = panels::insert_singleton_panel_group(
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
    Panel {
        group_id,
        revision_id,
        session_id,
        session_row,
        group_row,
        target_id: target.1.clone(),
        target_row: target.0,
    }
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
async fn accept_panel_merge_retires_the_predecessors_into_the_successor() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let a = panel_in(&db, &target).await;
    let b = panel_in(&db, &target).await;
    let successor = panel_in(&db, &target).await;
    let all = [&a.session_id, &b.session_id, &successor.session_id];
    let members: Vec<Value> = all.iter().map(|s| session_ref(s)).collect();
    let merge = |members: Vec<Value>| {
        request(
            "panel_merge",
            same_target(&a),
            json!({
                "sourceRevisionRefs": [panel_ref(&a), panel_ref(&b)],
                "subjectRefs": [session_ref(&a.session_id)],
                "proposedMembershipRefs": members,
                "proposedLineage": [
                    { "predecessorGroupId": a.group_id, "successorGroupId": successor.group_id },
                    { "predecessorGroupId": b.group_id, "successorGroupId": successor.group_id },
                ],
            }),
        )
    };

    // Dropping a member of the predecessors is refused.
    let dropped = create(&db, &merge(members[..2].to_vec())).await.proposal;
    let err = accept(&db, &dropped).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(err.details.0["violations"][0]["code"], "member_dropped");

    let proposal = create(&db, &merge(members)).await.proposal;
    assert_eq!((proposal.proposed_lineage_count, proposal.source_revision_count), (2, 2));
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
    assert_eq!(heads.items.len(), 1, "only the successor stays active");
    assert_eq!(heads.items[0].panel_group_id.as_str(), successor.group_id);
    assert_eq!(heads.items[0].session_count, 3);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM relation_decision_retired_panel_group").await, 2);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM panel_group_lineage WHERE kind = 'merge'").await,
        2
    );
    let _ = (a.group_row, a.session_row, a.target_row);
}

#[tokio::test]
async fn accept_refuses_a_kind_it_cannot_apply() {
    let db = db_with_settings().await;
    let target = new_target(&db).await;
    let a = panel_in(&db, &target).await;
    let b = panel_in(&db, &target).await;
    let c = panel_in(&db, &target).await;
    let split = request(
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
    let proposal = create(&db, &split).await.proposal;
    let err = accept(&db, &proposal).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalInvalidMembership);
    assert_eq!(err.details.0["violations"][0]["code"], "relation_kind_unsupported");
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
