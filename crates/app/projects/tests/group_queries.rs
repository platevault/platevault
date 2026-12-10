// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::struct_field_names)]

//! Spec 062 US2 group queries: `panel_group.*` reads and `mosaic.*` error paths.

use sqlx::Acquire;

use app_core_projects::group_queries::{
    mosaic_edge_list, mosaic_panel_list, mosaic_query, panel_group_list,
    panel_group_membership_list, panel_group_query,
};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    MosaicQueryRequest, MosaicRevisionPageRequest, PanelGroupQueryRequest,
    PanelGroupRevisionPageRequest, PanelListRequest,
};
use contracts_core::sessions::heterogeneity::{CanonicalId, Cursor, PageRequest};
use persistence_core::Database;
use persistence_topology::repositories::mosaics::{self, InsertEdgeEvidence, InsertMosaicRevision};
use persistence_topology::repositories::panels::{self, InsertSingletonPanel};
use persistence_topology::test_support as support;

const TS: &str = "2026-07-22T00:00:00.000000Z";

/// A fresh UUIDv7-shaped ID: version nibble 7, RFC 4122 variant.
fn uid7() -> String {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

fn cid(s: &str) -> CanonicalId {
    CanonicalId::try_new(s.to_owned()).unwrap()
}

struct Seed {
    group_id: String,
    revision_id: String,
    session_id: String,
    target_id: String,
    group_row: i64,
    revision_row: i64,
    session_row: i64,
    actor: i64,
    cfg: i64,
    cmd: i64,
    target_row: i64,
}

async fn seed_panel(db: &Database, created_at: &str) -> Seed {
    seed_panel_in(db, created_at, None).await
}

/// Seed a singleton panel, in `target` (row ID, public ID) or a fresh target.
async fn seed_panel_in(db: &Database, created_at: &str, target: Option<(i64, String)>) -> Seed {
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let actor = support::insert_actor(pool, &uid7()).await;
    let cfg = match sqlx::query_scalar::<_, i64>(
        "SELECT row_id FROM spec062_config_revision WHERE revision_number = 1",
    )
    .fetch_optional(pool)
    .await
    .unwrap()
    {
        Some(row) => row,
        None => support::insert_config_revision(pool, &uid7(), 1).await,
    };
    let cmd = support::insert_command(pool, &uid7(), actor).await;
    let op = support::insert_materialization_operation(pool, &uid7(), cmd, cfg, seq).await;
    let (target, target_id) = if let Some(t) = target {
        t
    } else {
        let id = uid7();
        (support::insert_spec062_target(pool, &id).await, id)
    };
    let session_id = uid7();
    let (session_row, _) =
        support::insert_light_session(pool, &session_id, &uid7(), op, target, seq, 0).await;
    let group_id = uid7();
    let revision_id = uid7();
    let group_seq = support::insert_sequence(pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let (group_row, revision_row) = panels::insert_singleton_panel_group(
        &mut tx,
        &InsertSingletonPanel {
            group_public_id: &group_id,
            revision_public_id: &revision_id,
            session_row_id: session_row,
            canonical_target_row_id: target,
            config_revision_row_id: cfg,
            actor_row_id: actor,
            created_sequence: group_seq,
            created_at,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Seed {
        group_id,
        revision_id,
        session_id,
        target_id,
        group_row,
        revision_row,
        session_row,
        actor,
        cfg,
        cmd,
        target_row: target,
    }
}

fn page(
    limit: u32,
    cursor: Option<contracts_core::sessions::heterogeneity::Cursor>,
) -> PageRequest {
    PageRequest::try_new(cursor, limit).unwrap()
}

#[tokio::test]
async fn panel_group_query_returns_head_and_requested_revision() {
    let db = support::setup_db().await;
    let s = seed_panel(&db, TS).await;

    let res = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: cid(&s.group_id),
            revision_id: Some(cid(&s.revision_id)),
        },
    )
    .await
    .unwrap();

    let head = &res.accepted_head;
    assert_eq!(head.panel_group_id.as_str(), s.group_id);
    assert_eq!(head.revision_id.as_str(), s.revision_id);
    assert_eq!(head.revision_number, 1);
    assert!(head.accepted_head);
    assert!(!head.retired);
    assert_eq!(head.session_count, 1);
    assert_eq!(head.representative_session_id.as_str(), s.session_id);
    assert_eq!(
        head.canonical_target_id.as_ref().map(CanonicalId::as_str),
        Some(s.target_id.as_str())
    );
    // No matching-settings link is stored; the configuration version never
    // stands in for it.
    assert_eq!(head.matching_settings_revision, None);
    assert_eq!(res.requested_revision.as_ref(), Some(head));
}

#[tokio::test]
async fn panel_group_query_unknown_ids_map_to_contract_codes() {
    let db = support::setup_db().await;
    let s = seed_panel(&db, TS).await;

    let unknown_group = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest { panel_group_id: cid(&uid7()), revision_id: None },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown_group.code, ErrorCode::PanelGroupNotFound);

    let unknown_rev = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: cid(&s.group_id),
            revision_id: Some(cid(&uid7())),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown_rev.code, ErrorCode::PanelGroupRevisionNotFound);
}

#[tokio::test]
async fn panel_group_list_pages_newest_first_and_fixes_watermark() {
    let db = support::setup_db().await;
    let older = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let newer = seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let req = |p: PageRequest| PanelListRequest {
        target_id: None,
        session_id: None,
        active_only: true,
        page: p,
    };
    let first = panel_group_list(db.pool(), &req(page(1, None))).await.unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].panel_group_id.as_str(), newer.group_id);
    let watermark = first.watermark.clone().expect("list pages carry a watermark");

    // A group accepted after the first page stays out of later pages.
    seed_panel(&db, "2026-07-23T00:00:00.000000Z").await;

    let cursor = first.next_cursor.clone().expect("a second page");
    let second = panel_group_list(db.pool(), &req(page(1, Some(cursor)))).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].panel_group_id.as_str(), older.group_id);
    assert!(second.next_cursor.is_none());
    assert_eq!(second.watermark, Some(watermark));
}

#[tokio::test]
async fn panel_group_list_rejects_cursor_from_another_filter() {
    let db = support::setup_db().await;
    seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let s = seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let first = panel_group_list(
        db.pool(),
        &PanelListRequest {
            target_id: None,
            session_id: None,
            active_only: true,
            page: page(1, None),
        },
    )
    .await
    .unwrap();
    let err = panel_group_list(
        db.pool(),
        &PanelListRequest {
            target_id: Some(cid(&s.target_id)),
            session_id: None,
            active_only: true,
            page: page(1, first.next_cursor),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);
}

#[tokio::test]
async fn panel_group_list_filters_by_session() {
    let db = support::setup_db().await;
    seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let s = seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let res = panel_group_list(
        db.pool(),
        &PanelListRequest {
            target_id: None,
            session_id: Some(cid(&s.session_id)),
            active_only: true,
            page: page(10, None),
        },
    )
    .await
    .unwrap();
    let ids: Vec<&str> = res.items.iter().map(|i| i.panel_group_id.as_str()).collect();
    assert_eq!(ids, vec![s.group_id.as_str()]);
}

#[tokio::test]
async fn panel_group_membership_list_returns_ordinal_members() {
    let db = support::setup_db().await;
    let s = seed_panel(&db, TS).await;

    let res = panel_group_membership_list(
        db.pool(),
        &PanelGroupRevisionPageRequest {
            panel_group_id: cid(&s.group_id),
            revision_id: cid(&s.revision_id),
            page: page(10, None),
        },
    )
    .await
    .unwrap();
    assert_eq!(res.items.len(), 1);
    assert_eq!(res.items[0].session_id.as_str(), s.session_id);
    assert_eq!(res.items[0].ordinal, 0);
    assert!(res.next_cursor.is_none());

    let err = panel_group_membership_list(
        db.pool(),
        &PanelGroupRevisionPageRequest {
            panel_group_id: cid(&s.group_id),
            revision_id: cid(&uid7()),
            page: page(10, None),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::PanelGroupRevisionNotFound);
}

#[tokio::test]
async fn mosaic_reads_unknown_mosaic_map_to_not_found() {
    let db = support::setup_db().await;

    let err =
        mosaic_query(db.pool(), &MosaicQueryRequest { mosaic_id: cid(&uid7()), revision_id: None })
            .await
            .unwrap_err();
    assert_eq!(err.code, ErrorCode::MosaicNotFound);

    let err = mosaic_edge_list(
        db.pool(),
        &MosaicRevisionPageRequest {
            mosaic_id: cid(&uid7()),
            revision_id: cid(&uid7()),
            page: page(10, None),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::MosaicNotFound);
}

// ── snapshot consistency and mosaic edges against the migration schema ──────

async fn begin(db: &Database) -> sqlx::pool::PoolConnection<sqlx::Sqlite> {
    db.pool().acquire().await.unwrap()
}

fn list_req(p: PageRequest) -> PanelListRequest {
    PanelListRequest { target_id: None, session_id: None, active_only: false, page: p }
}

#[tokio::test]
async fn panel_group_list_second_page_reads_head_at_watermark_after_replacement() {
    let db = support::setup_db().await;
    let older = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let first = panel_group_list(db.pool(), &list_req(page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().unwrap();

    // Replace the older group's head after the first page.
    let seq = support::insert_sequence(db.pool()).await;
    let proposal =
        support::insert_pending_proposal(db.pool(), &uid7(), "panel_replace", older.cfg, seq).await;
    let mut conn = begin(&db).await;
    panels::append_panel_revision(
        &mut conn,
        &panels::AppendPanelRevision {
            revision_public_id: &uid7(),
            panel_group_row_id: older.group_row,
            parent_revision_row_id: older.revision_row,
            current_revision_number: 1,
            members: &[(older.session_row, 0)],
            representative_session_row_id: older.session_row,
            proposal_row_id: proposal,
            config_revision_row_id: older.cfg,
            actor_row_id: older.actor,
            reason_code: "replace",
            created_sequence: seq,
            created_at: "2026-07-24T00:00:00.000000Z",
            expected_head_generation: 0,
        },
    )
    .await
    .unwrap();
    drop(conn);

    let second = panel_group_list(db.pool(), &list_req(page(1, Some(cursor)))).await.unwrap();
    assert_eq!(second.items.len(), 1);
    let item = &second.items[0];
    assert_eq!(item.panel_group_id.as_str(), older.group_id);
    assert_eq!(item.revision_id.as_str(), older.revision_id);
    assert!(item.accepted_head, "the revision was the head at the page watermark");

    // A fresh read sees the replacement.
    let now = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: cid(&older.group_id),
            revision_id: Some(cid(&older.revision_id)),
        },
    )
    .await
    .unwrap();
    assert_eq!(now.accepted_head.revision_number, 2);
    assert!(!now.requested_revision.unwrap().accepted_head);
}

#[tokio::test]
async fn panel_group_list_second_page_reads_retirement_at_watermark() {
    let db = support::setup_db().await;
    let older = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let newer = seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let first = panel_group_list(db.pool(), &list_req(page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().unwrap();

    let seq = support::insert_sequence(db.pool()).await;
    let proposal =
        support::insert_pending_proposal(db.pool(), &uid7(), "panel_merge", older.cfg, seq).await;
    let mut conn = begin(&db).await;
    panels::retire_panel_group(
        &mut conn,
        &panels::RetirePanelGroup {
            group_row_id: older.group_row,
            successor_group_row_id: newer.group_row,
            lineage_kind: "merge",
            proposal_row_id: proposal,
            lineage_ordinal: 0,
            created_sequence: seq,
            created_at: "2026-07-24T00:00:00.000000Z",
            expected_head_generation: 0,
        },
    )
    .await
    .unwrap();
    drop(conn);

    let second = panel_group_list(db.pool(), &list_req(page(1, Some(cursor)))).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(!second.items[0].retired, "not retired at the page watermark");
    assert_eq!(second.items[0].successor_group_count, 0);

    let now = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest { panel_group_id: cid(&older.group_id), revision_id: None },
    )
    .await
    .unwrap();
    assert!(now.accepted_head.retired);
    assert_eq!(now.accepted_head.successor_group_count, 1);
}

#[tokio::test]
async fn cursor_with_unreached_watermark_is_rejected() {
    use sha2::Digest as _;
    let db = support::setup_db().await;
    seed_panel(&db, TS).await;
    let forged = serde_json::json!({
        "q": "panel_group.list",
        "f": hex::encode(sha2::Sha256::digest(b"None|None|false")),
        "w": 1_000_000,
        "k": ["2026-07-22T00:00:00.000000Z", uid7()],
    });
    let cursor = Cursor::try_new(hex::encode(serde_json::to_vec(&forged).unwrap())).unwrap();
    let err = panel_group_list(db.pool(), &list_req(page(1, Some(cursor)))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);
}

struct MosaicSeed {
    mosaic_id: String,
    revision_id: String,
    edge_rows: Vec<i64>,
    left: Seed,
    right: Seed,
}

/// A mosaic over two panels with `edges` edge evidence rows between them.
async fn seed_mosaic(db: &Database, edges: usize) -> MosaicSeed {
    let a = seed_panel(db, "2026-07-21T00:00:00.000000Z").await;
    let b =
        seed_panel_in(db, "2026-07-22T00:00:00.000000Z", Some((a.target_row, a.target_id.clone())))
            .await;
    let (left, right) = if a.revision_row < b.revision_row { (a, b) } else { (b, a) };
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let proposal =
        support::insert_pending_proposal(pool, &uid7(), "mosaic_create", left.cfg, seq).await;
    let mut conn = begin(db).await;
    let mut edge_rows = Vec::new();
    for i in 0..edges {
        let edge = mosaics::insert_edge_evidence(
            &mut conn,
            &InsertEdgeEvidence {
                public_id: &uid7(),
                left_panel_revision_row_id: left.revision_row,
                right_panel_revision_row_id: right.revision_row,
                overlap_ppm: 100_000,
                centre_separation_udeg: 1_000,
                residual_orientation_udeg: 500_000,
                parity_match: true,
                evidence_digest: &format!("digest-{i}"),
                config_revision_row_id: left.cfg,
                created_sequence: seq,
                created_at: TS,
            },
        )
        .await
        .unwrap();
        edge_rows.push(edge);
    }
    let pinned: Vec<(i64, i64)> =
        edge_rows.iter().enumerate().map(|(i, r)| (*r, i64::try_from(i).unwrap())).collect();
    let mosaic_id = uid7();
    let revision_id = uid7();
    mosaics::upsert_mosaic_revision(
        &mut conn,
        &InsertMosaicRevision {
            mosaic_public_id: &mosaic_id,
            revision_public_id: &revision_id,
            canonical_target_row_id: Some(left.target_row),
            cross_target_association_row_id: None,
            proposal_row_id: proposal,
            config_revision_row_id: left.cfg,
            actor_row_id: left.actor,
            reason_code: "create",
            panels: &[
                (left.revision_row, left.group_row, 0),
                (right.revision_row, right.group_row, 1),
            ],
            edge_evidence_row_ids: &pinned,
            created_sequence: seq,
            created_at: TS,
        },
        None,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    MosaicSeed { mosaic_id, revision_id, edge_rows, left, right }
}

async fn invalidate(db: &Database, edge_row: i64, by: &Seed, reason: &str) {
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let (plan, _) = support::insert_applied_reclassification_plan_revision(
        pool,
        by.session_row,
        by.actor,
        by.cfg,
        by.cmd,
        seq,
    )
    .await;
    let mut conn = begin(db).await;
    mosaics::invalidate_edge_evidence(&mut conn, edge_row, plan, reason, seq, TS).await.unwrap();
}

fn edge_req(m: &MosaicSeed, p: PageRequest) -> MosaicRevisionPageRequest {
    MosaicRevisionPageRequest {
        mosaic_id: cid(&m.mosaic_id),
        revision_id: cid(&m.revision_id),
        page: p,
    }
}

#[tokio::test]
async fn mosaic_edge_list_reports_fresh_edge_and_newest_invalidation() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 1).await;

    let fresh = mosaic_edge_list(db.pool(), &edge_req(&m, page(10, None))).await.unwrap();
    assert_eq!(fresh.items.len(), 1);
    let edge = &fresh.items[0].edge;
    assert!(!edge.stale);
    assert!(edge.stale_fields_consistent());
    assert_eq!(edge.evidence_id, None);
    assert_eq!(edge.acquisition_geometry_compatible, None);

    invalidate(&db, m.edge_rows[0], &m.left, "first_reason").await;
    invalidate(&db, m.edge_rows[0], &m.right, "second_reason").await;

    let stale = mosaic_edge_list(db.pool(), &edge_req(&m, page(10, None))).await.unwrap();
    let edge = &stale.items[0].edge;
    assert!(edge.stale);
    assert!(edge.stale_fields_consistent());
    assert_eq!(
        edge.invalidation_reason_code
            .as_ref()
            .map(contracts_core::sessions::heterogeneity::SafeText::as_str),
        Some("second_reason")
    );
}

#[tokio::test]
async fn mosaic_edge_list_second_page_reads_staleness_at_watermark() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 2).await;

    let first = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    assert_eq!(first.items.len(), 1);
    let cursor = first.next_cursor.clone().unwrap();

    invalidate(&db, m.edge_rows[1], &m.left, "after_first_page").await;

    let second = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, Some(cursor)))).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(!second.items[0].edge.stale, "invalidated after the page watermark");

    let now = mosaic_edge_list(db.pool(), &edge_req(&m, page(10, None))).await.unwrap();
    assert!(now.items[1].edge.stale);
}

#[tokio::test]
async fn mosaic_query_returns_head_without_settings_substitution() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 1).await;
    let res = mosaic_query(
        db.pool(),
        &MosaicQueryRequest { mosaic_id: cid(&m.mosaic_id), revision_id: None },
    )
    .await
    .unwrap();
    assert_eq!(res.accepted_head.revision_id.as_str(), m.revision_id);
    assert!(res.accepted_head.accepted_head);
    assert_eq!(res.accepted_head.panel_count, 2);
    assert_eq!(res.accepted_head.edge_count, 1);
    assert_eq!(res.accepted_head.matching_settings_revision, None);
}

#[tokio::test]
async fn mosaic_panel_list_pages_panels_in_ordinal_order() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 0).await;
    let first = mosaic_panel_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].ordinal, 0);
    assert_eq!(first.items[0].panel_revision_id.as_str(), m.left.revision_id);
    let second =
        mosaic_panel_list(db.pool(), &edge_req(&m, page(1, first.next_cursor))).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].ordinal, 1);
    assert_eq!(second.items[0].panel_group_id.as_str(), m.right.group_id);
    assert!(second.next_cursor.is_none());
}
