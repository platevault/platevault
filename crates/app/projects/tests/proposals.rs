// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Spec 062 US2 proposal reads and `relation_proposal.reject`.

use app_core_projects::proposal_commands::relation_proposal_reject;
use app_core_projects::proposals::{relation_proposal_list, relation_proposal_query};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ProposalDecisionKind, ProposalListRequest, ProposalQueryRequest, ProposalRejectRequest,
    RelationProposalKind, RelationProposalState,
};
use contracts_core::sessions::heterogeneity::shared::{CanonicalUuid, MutationContext};
use contracts_core::sessions::heterogeneity::{CanonicalId, NonBlankSafeText, PageRequest};
use persistence_core::Database;
use persistence_topology::repositories::proposals::{self, InsertProposal};
use persistence_topology::test_support as support;
use sqlx::Acquire;

const TS: &str = "2026-07-22T00:00:00.000000Z";
const LOCAL_ACTOR: &str = "00000000-0000-7000-8000-000000000001";

fn uid7() -> String {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

fn cid(s: &str) -> CanonicalId {
    CanonicalId::try_new(s.to_owned()).unwrap()
}

fn digest64(seed: &str) -> String {
    format!("sha256:{:0>64}", seed.chars().filter(char::is_ascii_hexdigit).collect::<String>())
}

struct World {
    db: Database,
    actor: i64,
    cmd: i64,
    cfg: i64,
    settings: i64,
}

async fn world() -> World {
    let db = support::setup_db().await;
    let pool = db.pool();
    let actor = support::insert_actor(pool, LOCAL_ACTOR).await;
    let cfg = support::insert_config_revision(pool, &uid7(), 1).await;
    let cmd = support::insert_command(pool, &uid7(), actor).await;
    let seq = support::insert_sequence(pool).await;
    let settings: i64 = sqlx::query_scalar(
        "INSERT INTO matching_settings_revision (
             public_id, revision_number, same_session_coverage_min_ppm,
             same_session_centre_max_ppm, same_session_rotation_max_udeg,
             sibling_coverage_min_ppm, sibling_centre_max_ppm, sibling_rotation_max_udeg,
             mosaic_overlap_min_ppm, mosaic_overlap_max_ppm, dark_thermal_moderate_millic,
             dark_thermal_severe_millic, flat_orientation_normal_udeg, flat_orientation_red_udeg,
             flat_red_age_days, canonical_digest, actor_row_id, command_row_id,
             created_sequence, created_at)
         VALUES (?, 1, 950000, 20000, 1000000, 900000, 50000, 5000000, 50000, 400000, 500,
             2000, 2000000, 5000000, 7, 'settings-digest', ?, ?, ?, ?)
         RETURNING row_id",
    )
    .bind(uid7())
    .bind(actor)
    .bind(cmd)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    World { db, actor, cmd, cfg, settings }
}

/// An envelope with measured values, two missing codes and one measurement.
async fn envelope(w: &World) -> i64 {
    let pool = w.db.pool();
    let seq = support::insert_sequence(pool).await;
    let row: i64 = sqlx::query_scalar(
        "INSERT INTO relation_evidence (public_id, target_compatibility, parity,
             acquisition_geometry, equipment, footprint_coverage_ppm, centre_separation_ppm,
             residual_sky_rotation_udeg, settings_revision_row_id, input_digest,
             created_sequence, created_at)
         VALUES (?, 'same_target', 'match', 'compatible', 'unknown', 955000, 12500, 250000, ?,
             'input', ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(w.settings)
    .bind(seq)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO relation_evidence_allowed_rotation VALUES (?, 0, 0, 1000000, ?)")
        .bind(row)
        .bind(seq)
        .execute(pool)
        .await
        .unwrap();
    for (ordinal, code) in ["footprint", "orientation"].iter().enumerate() {
        sqlx::query("INSERT INTO relation_evidence_missing_code VALUES (?, ?, ?, ?)")
            .bind(row)
            .bind(i64::try_from(ordinal).unwrap())
            .bind(code)
            .bind(seq)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO relation_evidence_measurement VALUES
             (?, 0, 'coverage', 955000, 'ppm', 'gte', 950000, 'pass', 'digest', ?)",
    )
    .bind(row)
    .bind(seq)
    .execute(pool)
    .await
    .unwrap();
    row
}

/// A pending proposal of `kind` made at `created_at`; `(row_id, public_id)`.
async fn proposal(
    w: &World,
    kind: &str,
    created_at: &str,
    evidence: Option<i64>,
    created_by: Option<i64>,
) -> (i64, String) {
    let pool = w.db.pool();
    let seq = support::insert_sequence(pool).await;
    let public_id = uid7();
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let row = proposals::insert_proposal(
        &mut tx,
        &InsertProposal {
            public_id: &public_id,
            kind,
            basis_digest: &digest64(&uid7()),
            evidence_digest: &uid7(),
            config_revision_row_id: w.cfg,
            created_sequence: seq,
            created_at,
            evidence_row_id: evidence,
            created_by_actor_row_id: created_by,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (row, public_id)
}

fn page(limit: u32) -> PageRequest {
    PageRequest::try_new(None, limit).unwrap()
}

fn list_all(limit: u32) -> ProposalListRequest {
    ProposalListRequest {
        state: None,
        kind: None,
        target_id: None,
        subject_ref: None,
        page: page(limit),
    }
}

fn reject_req(id: &str, revision: u64, reason: &str, command: &str) -> ProposalRejectRequest {
    ProposalRejectRequest {
        proposal_id: cid(id),
        expected_proposal_revision: revision,
        rejection_reason: NonBlankSafeText::try_new(reason).unwrap(),
        mutation_context: MutationContext {
            command_id: CanonicalUuid::try_new(command).unwrap(),
            reason: None,
            approval_digest: None,
        },
    }
}

fn actor() -> CanonicalId {
    cid(LOCAL_ACTOR)
}

#[tokio::test]
async fn query_returns_the_proposal_with_its_envelope_and_creator() {
    let w = world().await;
    let evidence = envelope(&w).await;
    let (row, id) = proposal(&w, "panel_add", TS, Some(evidence), Some(w.actor)).await;
    let session = support::insert_spec062_target(w.db.pool(), &uid7()).await;
    let _ = (row, session);

    let got = relation_proposal_query(w.db.pool(), &ProposalQueryRequest { proposal_id: cid(&id) })
        .await
        .unwrap();
    assert_eq!(got.proposal_id.as_str(), id);
    assert_eq!(got.proposal_revision, 1);
    assert_eq!(got.kind, RelationProposalKind::PanelAdd);
    assert_eq!(got.state, RelationProposalState::Pending);
    assert_eq!(got.created_by.as_str(), LOCAL_ACTOR);
    assert_eq!(got.matching_settings_revision, 1);
    assert!(got.manual_relation.is_none() && got.decision.is_none());
    let e = &got.evidence;
    assert_eq!(e.footprint_coverage_percent.unwrap().get(), 95.5);
    assert_eq!(e.center_separation_percent.unwrap().get(), 1.25);
    assert_eq!(e.residual_sky_rotation_deg.unwrap().get(), 0.25);
    assert_eq!(e.allowed_residual_rotation_ranges_deg.len(), 1);
    let codes: Vec<&str> = e
        .missing_evidence_codes
        .iter()
        .map(contracts_core::sessions::heterogeneity::SafeText::as_str)
        .collect();
    assert_eq!(codes, ["footprint", "orientation"]);
    assert_eq!(e.threshold_snapshot.len(), 1);
}

#[tokio::test]
async fn a_proposal_without_creator_reads_as_the_local_actor() {
    let w = world().await;
    let evidence = envelope(&w).await;
    let (_, id) = proposal(&w, "panel_add", TS, Some(evidence), None).await;
    let got = relation_proposal_query(w.db.pool(), &ProposalQueryRequest { proposal_id: cid(&id) })
        .await
        .unwrap();
    assert_eq!(got.created_by.as_str(), LOCAL_ACTOR);
}

#[tokio::test]
async fn unknown_and_envelope_less_proposals_are_not_found() {
    let w = world().await;
    let (_, bare) = proposal(&w, "panel_add", TS, None, Some(w.actor)).await;
    for id in [uid7(), bare.clone()] {
        let err =
            relation_proposal_query(w.db.pool(), &ProposalQueryRequest { proposal_id: cid(&id) })
                .await
                .unwrap_err();
        assert_eq!(err.code, ErrorCode::RelationProposalNotFound);
    }
    let page = relation_proposal_list(w.db.pool(), &list_all(10)).await.unwrap();
    assert!(page.items.is_empty(), "an envelope-less proposal is not listed");
}

#[tokio::test]
async fn list_pages_newest_first_filters_and_keeps_its_watermark() {
    let w = world().await;
    let evidence_a = envelope(&w).await;
    let evidence_b = envelope(&w).await;
    let evidence_c = envelope(&w).await;
    let (_, oldest) =
        proposal(&w, "panel_add", "2026-07-22T00:00:01.000000Z", Some(evidence_a), Some(w.actor))
            .await;
    let (_, middle) = proposal(
        &w,
        "mosaic_create",
        "2026-07-22T00:00:02.000000Z",
        Some(evidence_b),
        Some(w.actor),
    )
    .await;
    let (_, newest) =
        proposal(&w, "panel_add", "2026-07-22T00:00:03.000000Z", Some(evidence_c), Some(w.actor))
            .await;

    let first = relation_proposal_list(w.db.pool(), &list_all(2)).await.unwrap();
    let ids: Vec<&str> = first.items.iter().map(|p| p.proposal_id.as_str()).collect();
    assert_eq!(ids, [newest.as_str(), middle.as_str()]);
    let cursor = first.next_cursor.clone().expect("a second page");

    // A proposal made after the first page is outside its watermark.
    let evidence_d = envelope(&w).await;
    proposal(&w, "panel_add", "2026-07-22T00:00:04.000000Z", Some(evidence_d), Some(w.actor)).await;
    let mut next = list_all(2);
    next.page = PageRequest::try_new(Some(cursor.clone()), 2).unwrap();
    let second = relation_proposal_list(w.db.pool(), &next).await.unwrap();
    let ids: Vec<&str> = second.items.iter().map(|p| p.proposal_id.as_str()).collect();
    assert_eq!(ids, [oldest.as_str()]);

    // The cursor belongs to its filter set.
    let mut other = list_all(2);
    other.kind = Some(RelationProposalKind::PanelAdd);
    other.page = PageRequest::try_new(Some(cursor), 2).unwrap();
    let err = relation_proposal_list(w.db.pool(), &other).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);

    let mut by_kind = list_all(10);
    by_kind.kind = Some(RelationProposalKind::MosaicCreate);
    let only = relation_proposal_list(w.db.pool(), &by_kind).await.unwrap();
    assert_eq!(only.items.len(), 1);
    let mut rejected = list_all(10);
    rejected.state = Some(RelationProposalState::Rejected);
    assert!(relation_proposal_list(w.db.pool(), &rejected).await.unwrap().items.is_empty());
    let mut unknown_target = list_all(10);
    unknown_target.target_id = Some(cid(&uid7()));
    let err = relation_proposal_list(w.db.pool(), &unknown_target).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::CanonicalTargetNotFound);
}

#[tokio::test]
async fn list_filters_by_target_scope() {
    let w = world().await;
    let evidence = envelope(&w).await;
    let other_evidence = envelope(&w).await;
    let (row, scoped) = proposal(&w, "panel_add", TS, Some(evidence), Some(w.actor)).await;
    proposal(&w, "panel_add", TS, Some(other_evidence), Some(w.actor)).await;
    let target_id = uid7();
    let target = support::insert_spec062_target(w.db.pool(), &target_id).await;
    sqlx::query("INSERT INTO proposal_target_scope VALUES (?, ?, 0)")
        .bind(row)
        .bind(target)
        .execute(w.db.pool())
        .await
        .unwrap();
    let mut request = list_all(10);
    request.target_id = Some(cid(&target_id));
    let got = relation_proposal_list(w.db.pool(), &request).await.unwrap();
    let ids: Vec<&str> = got.items.iter().map(|p| p.proposal_id.as_str()).collect();
    assert_eq!(ids, [scoped.as_str()]);
}

async fn state_of(w: &World, id: &str) -> (String, i64) {
    sqlx::query_as("SELECT state, proposal_revision FROM relation_proposal WHERE public_id = ?")
        .bind(id)
        .fetch_one(w.db.pool())
        .await
        .unwrap()
}

async fn count(w: &World, table: &str) -> i64 {
    let sql = match table {
        "relation_rejection" => "SELECT COUNT(*) FROM relation_rejection",
        "relation_decision_snapshot" => "SELECT COUNT(*) FROM relation_decision_snapshot",
        "audit_event" => "SELECT COUNT(*) FROM audit_event",
        other => panic!("unknown table {other}"),
    };
    sqlx::query_scalar(sql).fetch_one(w.db.pool()).await.unwrap()
}

#[tokio::test]
async fn reject_decides_the_proposal_and_replays_its_response() {
    let w = world().await;
    let evidence = envelope(&w).await;
    let (_, id) = proposal(&w, "manual_relation", TS, Some(evidence), Some(w.actor)).await;
    let command = uid7();
    let request = reject_req(&id, 1, "wrong target", &command);

    let response = relation_proposal_reject(w.db.pool(), &actor(), &request).await.unwrap();
    assert_eq!(response.proposal.state, RelationProposalState::Rejected);
    assert_eq!(response.proposal.proposal_revision, 2);
    let decision = response.proposal.decision.as_ref().expect("decision");
    assert_eq!(decision.decision, ProposalDecisionKind::Rejected);
    assert_eq!(decision.reason.as_str(), "wrong target");
    assert_eq!(decision.audit_id, response.audit_id);
    assert!(response.suppression_fingerprint.as_str().starts_with("sha256:"));
    assert_eq!(state_of(&w, &id).await, ("rejected".to_owned(), 2));
    assert_eq!(count(&w, "relation_rejection").await, 1);
    assert_eq!(count(&w, "relation_decision_snapshot").await, 1);
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events WHERE topic = 'relation_proposal.rejected'",
    )
    .fetch_one(w.db.pool())
    .await
    .unwrap();
    assert_eq!(events, 1);

    // The same command and payload return the recorded response and write nothing.
    let replay = relation_proposal_reject(w.db.pool(), &actor(), &request).await.unwrap();
    assert_eq!(replay, response);
    assert_eq!(count(&w, "relation_decision_snapshot").await, 1);
    assert_eq!(count(&w, "audit_event").await, 1);

    // A rejected proposal reads back with its decision, and a later page sees it.
    let page = relation_proposal_list(w.db.pool(), &list_all(10)).await.unwrap();
    assert_eq!(page.items[0].state, RelationProposalState::Rejected);
}

#[tokio::test]
async fn reject_refuses_stale_revision_decided_unknown_and_reused_commands() {
    let w = world().await;
    let evidence = envelope(&w).await;
    let (_, id) = proposal(&w, "manual_relation", TS, Some(evidence), Some(w.actor)).await;

    let stale = reject_req(&id, 7, "no", &uid7());
    let err = relation_proposal_reject(w.db.pool(), &actor(), &stale).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);
    assert_eq!(state_of(&w, &id).await, ("pending".to_owned(), 1));
    // A refusal is recorded once and replays unchanged.
    let audits = count(&w, "audit_event").await;
    let again = relation_proposal_reject(w.db.pool(), &actor(), &stale).await.unwrap_err();
    assert_eq!(again, err);
    assert_eq!(count(&w, "audit_event").await, audits);

    let command = uid7();
    relation_proposal_reject(w.db.pool(), &actor(), &reject_req(&id, 1, "no", &command))
        .await
        .unwrap();
    let err = relation_proposal_reject(w.db.pool(), &actor(), &reject_req(&id, 2, "no", &uid7()))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotPending);

    let err =
        relation_proposal_reject(w.db.pool(), &actor(), &reject_req(&uid7(), 1, "no", &uid7()))
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::RelationProposalNotFound);

    let err =
        relation_proposal_reject(w.db.pool(), &actor(), &reject_req(&id, 1, "other", &command))
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::IdempotencyPayloadMismatch);
    assert_eq!(state_of(&w, &id).await, ("rejected".to_owned(), 2));
    let _ = w.cmd;
}
