// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::struct_field_names)]

//! Spec 062 US2 group queries: `panel_group.*` reads and `mosaic.*` error paths.

use sqlx::Acquire;

use app_core_projects::group_queries::{
    mosaic_edge_list, mosaic_object_evidence_list, mosaic_panel_list, mosaic_query,
    panel_group_list, panel_group_membership_list, panel_group_query,
};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    CoverageState, MosaicQueryRequest, MosaicRevisionPageRequest, PanelGroupQueryRequest,
    PanelGroupRevisionPageRequest, PanelListRequest,
};
use contracts_core::sessions::heterogeneity::{
    CanonicalId, Cursor, LegacyCanonicalId, PageRequest,
};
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

fn lid(s: &str) -> LegacyCanonicalId {
    LegacyCanonicalId::try_new(s.to_owned()).unwrap()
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
    seed_panel_ids(db, created_at, target, &uid7(), &uid7()).await
}

/// [`seed_panel_in`] with the session and panel revision public IDs given, so a
/// test can store the v4 IDs the Inbox writes.
async fn seed_panel_ids(
    db: &Database,
    created_at: &str,
    target: Option<(i64, String)>,
    session_id: &str,
    revision_id: &str,
) -> Seed {
    let session_id = session_id.to_owned();
    let revision_id = revision_id.to_owned();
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
    let (session_row, _) =
        support::insert_light_session(pool, &session_id, &uid7(), op, target, seq, 0).await;
    let group_id = uid7();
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
            panel_group_id: lid(&s.group_id),
            revision_id: Some(lid(&s.revision_id)),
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
        &PanelGroupQueryRequest { panel_group_id: lid(&uid7()), revision_id: None },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown_group.code, ErrorCode::PanelGroupNotFound);

    let unknown_rev = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: lid(&s.group_id),
            revision_id: Some(lid(&uid7())),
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
            session_id: Some(lid(&s.session_id)),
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
            panel_group_id: lid(&s.group_id),
            revision_id: lid(&s.revision_id),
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
            panel_group_id: lid(&s.group_id),
            revision_id: lid(&uid7()),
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
            evidence_row_id: None,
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
            panel_group_id: lid(&older.group_id),
            revision_id: Some(lid(&older.revision_id)),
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
        &PanelGroupQueryRequest { panel_group_id: lid(&older.group_id), revision_id: None },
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
    seed_mosaic_ids(db, edges, &uid7(), &uid7()).await
}

/// [`seed_mosaic`] whose left panel has these session and revision public IDs.
async fn seed_mosaic_ids(
    db: &Database,
    edges: usize,
    left_session_id: &str,
    left_revision_id: &str,
) -> MosaicSeed {
    let a =
        seed_panel_ids(db, "2026-07-21T00:00:00.000000Z", None, left_session_id, left_revision_id)
            .await;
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
                evidence_row_id: None,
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
            evidence_row_id: None,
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

/// Store one object-evidence row (with panel containment) on `m`'s revision.
async fn insert_object(
    db: &Database,
    m: &MosaicSeed,
    extent: &str,
    state: &str,
    ppm: Option<i64>,
) -> String {
    let pool = db.pool();
    let seq = support::insert_sequence(pool).await;
    let object_id = uid7();
    let object_row: i64 = sqlx::query_scalar(
        "INSERT INTO spec062_canonical_object (public_id, created_at) VALUES (?, ?) RETURNING row_id",
    )
    .bind(&object_id)
    .bind(TS)
    .fetch_one(pool)
    .await
    .unwrap();
    let revision_row: i64 =
        sqlx::query_scalar("SELECT row_id FROM mosaic_revision WHERE public_id = ?")
            .bind(&m.revision_id)
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO mosaic_object_evidence (mosaic_revision_row_id, canonical_object_row_id,
             extent_kind, intersection_state, covered_fraction_ppm, union_geometry_digest,
             catalogue_version, created_sequence)
         VALUES (?, ?, ?, ?, ?, 'union-digest', 'cat-1', ?)",
    )
    .bind(revision_row)
    .bind(object_row)
    .bind(extent)
    .bind(state)
    .bind(ppm)
    .bind(seq)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mosaic_object_panel_evidence (mosaic_revision_row_id, canonical_object_row_id,
             panel_revision_row_id, session_row_id, containment_state, ordinal)
         VALUES (?, ?, ?, ?, ?, 0)",
    )
    .bind(revision_row)
    .bind(object_row)
    .bind(m.left.revision_row)
    .bind(m.left.session_row)
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
    object_id
}

#[tokio::test]
async fn mosaic_object_evidence_list_excludes_zero_intersection_across_pages() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 0).await;
    let zero = insert_object(&db, &m, "extended", "partial", Some(0)).await;
    let positive = insert_object(&db, &m, "extended", "partial", Some(1)).await;
    let full = insert_object(&db, &m, "extended", "full", None).await;
    let outside = insert_object(&db, &m, "point", "partial", Some(0)).await;
    let inside_point = insert_object(&db, &m, "point", "full", None).await;

    // One item per page: an excluded row must neither appear nor cut a page short.
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let p =
            mosaic_object_evidence_list(db.pool(), &edge_req(&m, page(1, cursor))).await.unwrap();
        assert_eq!(p.items.len(), 1, "every page is full until the last");
        for item in &p.items {
            assert_eq!(item.panel_containment_refs.len(), 1);
            seen.push((item.canonical_object_id.as_str().to_owned(), item.coverage_state));
        }
        cursor = p.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let mut expected = vec![
        (positive, CoverageState::Partial),
        (full, CoverageState::Full),
        (inside_point, CoverageState::Full),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(seen, expected);
    assert!(!seen.iter().any(|(id, _)| id == &zero || id == &outside));
}

#[tokio::test]
async fn panel_group_list_continuation_over_untracked_retirement_is_unavailable() {
    let db = support::setup_db().await;
    let older = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let first = panel_group_list(db.pool(), &list_req(page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().unwrap();

    // A retirement with no lineage edge records no sequence.
    support::insert_sequence(db.pool()).await;
    sqlx::query("UPDATE panel_group SET status = 'retired', retired_at = ? WHERE row_id = ?")
        .bind(TS)
        .bind(older.group_row)
        .execute(db.pool())
        .await
        .unwrap();

    let err = panel_group_list(db.pool(), &list_req(page(1, Some(cursor)))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationSnapshotUnavailable);

    // A fresh first page reads the live state at the current watermark.
    let fresh = panel_group_list(db.pool(), &list_req(page(10, None))).await.unwrap();
    let retired = fresh.items.iter().find(|g| g.panel_group_id.as_str() == older.group_id);
    assert!(retired.is_some_and(|g| g.retired));
}

/// Mark a panel group retired with no lineage edge and no new sequence.
async fn retire_untracked(db: &Database, group_row: i64) {
    sqlx::query("UPDATE panel_group SET status = 'retired', retired_at = ? WHERE row_id = ?")
        .bind(TS)
        .bind(group_row)
        .execute(db.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn panel_group_list_continuation_over_same_watermark_retirement_is_unavailable() {
    let db = support::setup_db().await;
    let older = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    seed_panel(&db, "2026-07-22T00:00:00.000000Z").await;

    let first = panel_group_list(db.pool(), &list_req(page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().unwrap();

    // The retirement writes no sequence: the continuation keeps the watermark.
    retire_untracked(&db, older.group_row).await;

    let err = panel_group_list(db.pool(), &list_req(page(1, Some(cursor)))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationSnapshotUnavailable);
}

#[tokio::test]
async fn panel_group_list_continuation_ignores_untracked_retirement_in_other_target() {
    let db = support::setup_db().await;
    let a = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let a2 = seed_panel_in(
        &db,
        "2026-07-22T00:00:00.000000Z",
        Some((a.target_row, a.target_id.clone())),
    )
    .await;
    let other = seed_panel(&db, "2026-07-23T00:00:00.000000Z").await;
    let req = |p| PanelListRequest {
        target_id: Some(cid(&a.target_id)),
        session_id: None,
        active_only: false,
        page: p,
    };

    let first = panel_group_list(db.pool(), &req(page(1, None))).await.unwrap();
    assert_eq!(first.items[0].panel_group_id.as_str(), a2.group_id);
    let cursor = first.next_cursor.clone().unwrap();

    // The sequence advances too, so only the target scope keeps this page.
    support::insert_sequence(db.pool()).await;
    retire_untracked(&db, other.group_row).await;

    let next = panel_group_list(db.pool(), &req(page(1, Some(cursor)))).await.unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].panel_group_id.as_str(), a.group_id);
    assert!(!next.items[0].retired);
}

/// The `k` sort key a cursor carries.
fn cursor_key(c: &Cursor) -> Vec<String> {
    let wire: serde_json::Value =
        serde_json::from_slice(&hex::decode(c.as_str()).unwrap()).unwrap();
    serde_json::from_value(wire["k"].clone()).unwrap()
}

#[tokio::test]
async fn child_list_cursors_store_the_complete_sort_key() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 2).await;

    let panels = mosaic_panel_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    assert_eq!(
        cursor_key(panels.next_cursor.as_ref().unwrap()),
        vec!["0".to_owned(), m.left.revision_id.clone(), m.left.group_id.clone()]
    );

    let edges = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    assert_eq!(
        cursor_key(edges.next_cursor.as_ref().unwrap()),
        vec!["0".to_owned(), edges.items[0].edge.edge_id.as_str().to_owned()]
    );

    // The same cursor cut to its ordinal (the earlier shape) is not a complete key.
    let real = edges.next_cursor.as_ref().unwrap();
    let mut short: serde_json::Value =
        serde_json::from_slice(&hex::decode(real.as_str()).unwrap()).unwrap();
    short["k"] = serde_json::json!(["0"]);
    let cursor = Cursor::try_new(hex::encode(serde_json::to_vec(&short).unwrap())).unwrap();
    let err = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, Some(cursor)))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);
}

const V4_SESSION: &str = "2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e05";
const V4_REVISION: &str = "2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e04";

#[tokio::test]
async fn mosaic_object_evidence_list_returns_inbox_v4_containment_ids() {
    let db = support::setup_db().await;
    let m = seed_mosaic_ids(&db, 0, V4_SESSION, V4_REVISION).await;
    assert_eq!(m.left.revision_id, V4_REVISION);
    let object = insert_object(&db, &m, "extended", "full", None).await;

    let p = mosaic_object_evidence_list(db.pool(), &edge_req(&m, page(10, None))).await.unwrap();
    assert_eq!(p.items.len(), 1);
    let item = &p.items[0];
    assert_eq!(item.canonical_object_id.as_str(), object);
    assert_eq!(item.panel_containment_refs.len(), 1);
    assert_eq!(item.panel_containment_refs[0].entity_id.as_str(), V4_REVISION);
    assert_eq!(item.session_containment_refs.len(), 1);
    assert_eq!(item.session_containment_refs[0].entity_id.as_str(), V4_SESSION);
}

/// `c` with its sort key replaced by `key`.
fn with_key(c: &Cursor, key: &[&str]) -> Cursor {
    let mut wire: serde_json::Value =
        serde_json::from_slice(&hex::decode(c.as_str()).unwrap()).unwrap();
    wire["k"] = serde_json::json!(key);
    Cursor::try_new(hex::encode(serde_json::to_vec(&wire).unwrap())).unwrap()
}

#[tokio::test]
async fn strict_cursor_keys_reject_v4_and_legacy_keys_accept_it() {
    let db = support::setup_db().await;
    let m = seed_mosaic(&db, 2).await;
    insert_object(&db, &m, "extended", "full", None).await;
    insert_object(&db, &m, "extended", "full", None).await;

    // Canonical object IDs are strict v7.
    let objects =
        mosaic_object_evidence_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    let forged = with_key(objects.next_cursor.as_ref().unwrap(), &[V4_REVISION]);
    let err = mosaic_object_evidence_list(db.pool(), &edge_req(&m, page(1, Some(forged))))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);

    // Edge IDs are strict v7.
    let edges = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    let forged = with_key(edges.next_cursor.as_ref().unwrap(), &["0", V4_REVISION]);
    let err = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, Some(forged)))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);

    // Panel revision and panel group IDs may be the Inbox's v4 IDs.
    let panels = mosaic_panel_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    let legacy = with_key(panels.next_cursor.as_ref().unwrap(), &["0", V4_REVISION, V4_SESSION]);
    let next = mosaic_panel_list(db.pool(), &edge_req(&m, page(1, Some(legacy)))).await.unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].ordinal, 1);
}

#[tokio::test]
async fn panel_group_list_continuation_ignores_untracked_retirement_outside_session_filter() {
    let db = support::setup_db().await;
    let a = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let target = Some((a.target_row, a.target_id.clone()));
    // A second head on the same target that also holds session A.
    let a2 = seed_panel_in(&db, "2026-07-22T00:00:00.000000Z", target.clone()).await;
    sqlx::query(
        "INSERT INTO panel_revision_session (panel_revision_row_id, session_row_id, ordinal)
         VALUES (?, ?, 1)",
    )
    .bind(a2.revision_row)
    .bind(a.session_row)
    .execute(db.pool())
    .await
    .unwrap();
    // A third group on the same target that holds only session B.
    let b = seed_panel_in(&db, "2026-07-23T00:00:00.000000Z", target).await;
    let req = |p| PanelListRequest {
        target_id: Some(cid(&a.target_id)),
        session_id: Some(lid(&a.session_id)),
        active_only: false,
        page: p,
    };

    let first = panel_group_list(db.pool(), &req(page(1, None))).await.unwrap();
    assert_eq!(first.items[0].panel_group_id.as_str(), a2.group_id);
    let cursor = first.next_cursor.clone().unwrap();

    retire_untracked(&db, b.group_row).await;
    let next = panel_group_list(db.pool(), &req(page(1, Some(cursor.clone())))).await.unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].panel_group_id.as_str(), a.group_id);

    // A retirement inside the session filter still fails closed.
    retire_untracked(&db, a2.group_row).await;
    let err = panel_group_list(db.pool(), &req(page(1, Some(cursor)))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PaginationSnapshotUnavailable);
}

/// Store matching-settings revision 1 as the head, using `s`'s actor and
/// command, and return its row ID.
async fn insert_settings_head(db: &Database, s: &Seed, seq: i64) -> i64 {
    let row: i64 = sqlx::query_scalar(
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
    .bind(s.actor)
    .bind(s.cmd)
    .bind(seq)
    .bind(TS)
    .fetch_one(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO matching_settings_head (singleton, head_revision_row_id) VALUES (1, ?)",
    )
    .bind(row)
    .execute(db.pool())
    .await
    .unwrap();
    row
}

/// Insert a `relation_evidence` envelope with `geometry` and these allowed
/// rotation ranges (microdegrees); return `(row_id, public_id)`.
async fn insert_envelope(
    db: &Database,
    settings_row: i64,
    seq: i64,
    geometry: &str,
    rotations: &[(i64, i64)],
) -> (i64, String) {
    let public_id = uid7();
    let row: i64 = sqlx::query_scalar(
        "INSERT INTO relation_evidence (public_id, target_compatibility, parity,
             acquisition_geometry, equipment, settings_revision_row_id, input_digest,
             created_sequence, created_at)
         VALUES (?, 'same_target', 'match', ?, 'unknown', ?, 'input', ?, ?)
         RETURNING row_id",
    )
    .bind(&public_id)
    .bind(geometry)
    .bind(settings_row)
    .bind(seq)
    .bind(TS)
    .fetch_one(db.pool())
    .await
    .unwrap();
    for (ordinal, (lower, upper)) in rotations.iter().enumerate() {
        sqlx::query("INSERT INTO relation_evidence_allowed_rotation VALUES (?, ?, ?, ?, ?)")
            .bind(row)
            .bind(i64::try_from(ordinal).unwrap())
            .bind(lower)
            .bind(upper)
            .bind(seq)
            .execute(db.pool())
            .await
            .unwrap();
    }
    (row, public_id)
}

/// A pending proposal that carries the envelope `evidence_row`.
async fn insert_proposal_with_envelope(
    db: &Database,
    kind: &str,
    cfg: i64,
    seq: i64,
    evidence_row: i64,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO relation_proposal (public_id, proposal_revision, kind, basis_digest,
             evidence_digest, config_revision_row_id, state, created_sequence, created_at,
             evidence_row_id)
         VALUES (?, 1, ?, ?, 'evidence', ?, 'pending', ?, ?, ?) RETURNING row_id",
    )
    .bind(uid7())
    .bind(kind)
    .bind(uid7())
    .bind(cfg)
    .bind(seq)
    .bind(TS)
    .bind(evidence_row)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn accepted_panel_revision_reads_its_envelope_and_settings_revision() {
    let db = support::setup_db().await;
    let s = seed_panel(&db, TS).await;
    let seq = support::insert_sequence(db.pool()).await;
    let settings = insert_settings_head(&db, &s, seq).await;
    let (evidence, evidence_id) = insert_envelope(&db, settings, seq, "compatible", &[]).await;
    let proposal = insert_proposal_with_envelope(&db, "panel_replace", s.cfg, seq, evidence).await;
    let revision_id = uid7();
    let mut conn = begin(&db).await;
    panels::append_panel_revision(
        &mut conn,
        &panels::AppendPanelRevision {
            revision_public_id: &revision_id,
            panel_group_row_id: s.group_row,
            parent_revision_row_id: s.revision_row,
            current_revision_number: 1,
            members: &[(s.session_row, 0)],
            representative_session_row_id: s.session_row,
            proposal_row_id: proposal,
            evidence_row_id: Some(evidence),
            config_revision_row_id: s.cfg,
            actor_row_id: s.actor,
            reason_code: "replace",
            created_sequence: seq,
            created_at: TS,
            expected_head_generation: 0,
        },
    )
    .await
    .unwrap();
    drop(conn);

    let res = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest {
            panel_group_id: lid(&s.group_id),
            revision_id: Some(lid(&s.revision_id)),
        },
    )
    .await
    .unwrap();
    let head = &res.accepted_head;
    assert_eq!(head.revision_id.as_str(), revision_id);
    assert_eq!(
        head.representative_evidence_id.as_ref().map(CanonicalId::as_str),
        Some(evidence_id.as_str())
    );
    assert_eq!(head.matching_settings_revision, Some(1));
    // The ingestion revision has neither link.
    let first = res.requested_revision.unwrap();
    assert_eq!(first.representative_evidence_id, None);
    assert_eq!(first.matching_settings_revision, None);
}

#[tokio::test]
async fn mosaic_and_edge_read_their_envelopes() {
    let db = support::setup_db().await;
    let a = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let b = seed_panel_in(&db, TS, Some((a.target_row, a.target_id.clone()))).await;
    let (left, right) = if a.revision_row < b.revision_row { (a, b) } else { (b, a) };
    let seq = support::insert_sequence(db.pool()).await;
    let settings = insert_settings_head(&db, &left, seq).await;
    let (union_row, union_id) = insert_envelope(&db, settings, seq, "compatible", &[]).await;
    let (edge_env, edge_env_id) = insert_envelope(
        &db,
        settings,
        seq,
        "incompatible",
        &[(-2_500_000, -500_000), (500_000, 2_500_000)],
    )
    .await;
    let proposal =
        insert_proposal_with_envelope(&db, "mosaic_create", left.cfg, seq, union_row).await;
    let mut conn = begin(&db).await;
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
            evidence_digest: "digest",
            config_revision_row_id: left.cfg,
            evidence_row_id: Some(edge_env),
            created_sequence: seq,
            created_at: TS,
        },
    )
    .await
    .unwrap();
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
            evidence_row_id: Some(union_row),
            config_revision_row_id: left.cfg,
            actor_row_id: left.actor,
            reason_code: "create",
            panels: &[
                (left.revision_row, left.group_row, 0),
                (right.revision_row, right.group_row, 1),
            ],
            edge_evidence_row_ids: &[(edge, 0)],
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
    drop(conn);

    let res = mosaic_query(
        db.pool(),
        &MosaicQueryRequest { mosaic_id: cid(&mosaic_id), revision_id: None },
    )
    .await
    .unwrap();
    assert_eq!(
        res.accepted_head.captured_union_evidence_id.as_ref().map(CanonicalId::as_str),
        Some(union_id.as_str())
    );
    assert_eq!(res.accepted_head.matching_settings_revision, Some(1));

    let m = MosaicSeed { mosaic_id, revision_id, edge_rows: vec![edge], left, right };
    let edges = mosaic_edge_list(db.pool(), &edge_req(&m, page(10, None))).await.unwrap();
    let e = &edges.items[0].edge;
    assert_eq!(e.evidence_id.as_ref().map(CanonicalId::as_str), Some(edge_env_id.as_str()));
    assert_eq!(e.acquisition_geometry_compatible, Some(false));
    let ranges: Vec<(f64, f64)> = e
        .allowed_residual_rotation_ranges_deg
        .as_ref()
        .unwrap()
        .iter()
        .map(|r| (r.min.get(), r.max.get()))
        .collect();
    assert_eq!(ranges, vec![(-2.5, -0.5), (0.5, 2.5)]);
}

/// Append a successor revision to `s` for `proposal` with its own envelope.
async fn append_with_envelope(db: &Database, s: &Seed, proposal: i64, seq: i64, evidence: i64) {
    let mut conn = begin(db).await;
    panels::append_panel_revision(
        &mut conn,
        &panels::AppendPanelRevision {
            revision_public_id: &uid7(),
            panel_group_row_id: s.group_row,
            parent_revision_row_id: s.revision_row,
            current_revision_number: 1,
            members: &[(s.session_row, 0)],
            representative_session_row_id: s.session_row,
            proposal_row_id: proposal,
            evidence_row_id: Some(evidence),
            config_revision_row_id: s.cfg,
            actor_row_id: s.actor,
            reason_code: "split",
            created_sequence: seq,
            created_at: TS,
            expected_head_generation: 0,
        },
    )
    .await
    .unwrap();
}

async fn head_evidence_id(db: &Database, s: &Seed) -> Option<String> {
    let res = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest { panel_group_id: lid(&s.group_id), revision_id: None },
    )
    .await
    .unwrap();
    res.accepted_head.representative_evidence_id.map(|id| id.as_str().to_owned())
}

#[tokio::test]
async fn one_proposal_stores_two_outputs_with_their_own_envelopes() {
    let db = support::setup_db().await;
    let a = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let b = seed_panel_in(&db, TS, Some((a.target_row, a.target_id.clone()))).await;
    let seq = support::insert_sequence(db.pool()).await;
    let settings = insert_settings_head(&db, &a, seq).await;
    let (env_a, first_envelope_id) = insert_envelope(&db, settings, seq, "compatible", &[]).await;
    let (env_b, second_envelope_id) = insert_envelope(&db, settings, seq, "compatible", &[]).await;
    let proposal = insert_proposal_with_envelope(&db, "panel_split", a.cfg, seq, env_a).await;
    append_with_envelope(&db, &a, proposal, seq, env_a).await;
    append_with_envelope(&db, &b, proposal, seq, env_b).await;
    assert_eq!(head_evidence_id(&db, &a).await, Some(first_envelope_id));
    assert_eq!(head_evidence_id(&db, &b).await, Some(second_envelope_id));
}

#[tokio::test]
async fn singleton_ingestion_links_the_current_settings_head() {
    let db = support::setup_db().await;
    let a = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let seq = support::insert_sequence(db.pool()).await;
    insert_settings_head(&db, &a, seq).await;
    // Ingested after the settings head exists.
    let b = seed_panel_in(&db, TS, Some((a.target_row, a.target_id.clone()))).await;
    let res = panel_group_query(
        db.pool(),
        &PanelGroupQueryRequest { panel_group_id: lid(&b.group_id), revision_id: None },
    )
    .await
    .unwrap();
    assert_eq!(res.accepted_head.matching_settings_revision, Some(1));
    assert_eq!(res.accepted_head.representative_evidence_id, None);
}

#[tokio::test]
async fn an_earlier_edge_page_omits_rotation_ranges_written_later() {
    let db = support::setup_db().await;
    let a = seed_panel(&db, "2026-07-21T00:00:00.000000Z").await;
    let b = seed_panel_in(&db, TS, Some((a.target_row, a.target_id.clone()))).await;
    let (left, right) = if a.revision_row < b.revision_row { (a, b) } else { (b, a) };
    let seq = support::insert_sequence(db.pool()).await;
    let settings = insert_settings_head(&db, &left, seq).await;
    let proposal =
        support::insert_pending_proposal(db.pool(), &uid7(), "mosaic_create", left.cfg, seq).await;
    let mut conn = begin(&db).await;
    let mut edges = Vec::new();
    let mut envelopes = Vec::new();
    for i in 0..2 {
        let (env, _) =
            insert_envelope(&db, settings, seq, "compatible", &[(-1_000_000, 1_000_000)]).await;
        envelopes.push(env);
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
                evidence_row_id: Some(env),
                created_sequence: seq,
                created_at: TS,
            },
        )
        .await
        .unwrap();
        edges.push(edge);
    }
    let mosaic_id = uid7();
    let revision_id = uid7();
    let pinned: Vec<(i64, i64)> = edges.iter().copied().zip(0..).collect();
    mosaics::upsert_mosaic_revision(
        &mut conn,
        &InsertMosaicRevision {
            mosaic_public_id: &mosaic_id,
            revision_public_id: &revision_id,
            canonical_target_row_id: Some(left.target_row),
            cross_target_association_row_id: None,
            proposal_row_id: proposal,
            evidence_row_id: None,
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
    drop(conn);
    let m = MosaicSeed { mosaic_id, revision_id, edge_rows: edges, left, right };
    let first = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, None))).await.unwrap();
    let cursor = first.next_cursor.clone().unwrap();
    // A range written after the first page's watermark.
    let later = support::insert_sequence(db.pool()).await;
    sqlx::query(
        "INSERT INTO relation_evidence_allowed_rotation VALUES (?, 1, 2000000, 3000000, ?)",
    )
    .bind(envelopes[1])
    .bind(later)
    .execute(db.pool())
    .await
    .unwrap();
    let second = mosaic_edge_list(db.pool(), &edge_req(&m, page(1, Some(cursor)))).await.unwrap();
    let ranges = second.items[0].edge.allowed_residual_rotation_ranges_deg.as_ref().unwrap();
    assert_eq!(ranges.len(), 1);
}
