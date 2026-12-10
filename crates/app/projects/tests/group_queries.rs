// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::struct_field_names)]

//! Spec 062 US2 group queries: `panel_group.*` reads and `mosaic.*` error paths.

use sqlx::Acquire;

use app_core_projects::group_queries::{
    mosaic_edge_list, mosaic_query, panel_group_list, panel_group_membership_list,
    panel_group_query,
};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    MosaicQueryRequest, MosaicRevisionPageRequest, PanelGroupQueryRequest,
    PanelGroupRevisionPageRequest, PanelListRequest,
};
use contracts_core::sessions::heterogeneity::{CanonicalId, PageRequest};
use persistence_core::Database;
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
}

async fn seed_panel(db: &Database, created_at: &str) -> Seed {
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
    let target_id = uid7();
    let target = support::insert_spec062_target(pool, &target_id).await;
    let session_id = uid7();
    let (session_row, _) =
        support::insert_light_session(pool, &session_id, &uid7(), op, target, seq, 0).await;
    let group_id = uid7();
    let revision_id = uid7();
    let group_seq = support::insert_sequence(pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    panels::insert_singleton_panel_group(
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
    Seed { group_id, revision_id, session_id, target_id }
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
    assert_eq!(head.matching_settings_revision, 1);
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
