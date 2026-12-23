// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn insert_and_get_inbox_item() {
    let db = test_db().await;
    insert_inbox_item(db.pool(), &sample_item("item-1")).await.unwrap();
    let row = get_inbox_item(db.pool(), "item-1").await.unwrap();
    assert_eq!(row.id, "item-1");
    assert_eq!(row.state, "pending_classification");
    assert_eq!(row.lane, "fits");
}

#[tokio::test]
async fn update_inbox_item_state_transitions() {
    let db = test_db().await;
    insert_inbox_item(db.pool(), &sample_item("item-2")).await.unwrap();
    update_inbox_item_state(db.pool(), "item-2", "classified").await.unwrap();
    let row = get_inbox_item(db.pool(), "item-2").await.unwrap();
    assert_eq!(row.state, "classified");
}

#[tokio::test]
async fn upsert_classification_and_get() {
    let db = test_db().await;
    insert_inbox_item(db.pool(), &sample_item("item-3")).await.unwrap();

    // Migration 0048 renamed 'single_type' → 'classified' in the CHECK constraint.
    let c = UpsertClassification {
        inbox_item_id: "item-3",
        result: "classified",
        frame_type: Some("light"),
        content_signature: "sig-xyz",
        unclassified_file_count: 0,
    };
    upsert_classification(db.pool(), &c).await.unwrap();

    let row = get_classification(db.pool(), "item-3").await.unwrap().unwrap();
    assert_eq!(row.result, "classified");
    assert_eq!(row.frame_type, Some("light".to_owned()));
}

#[tokio::test]
async fn insert_and_list_evidence() {
    let db = test_db().await;
    insert_inbox_item(db.pool(), &sample_item("item-4")).await.unwrap();

    let ev = InsertEvidence {
        id: "ev-1",
        inbox_item_id: "item-4",
        relative_file_path: "2025-10-10/lights/frame_001.fits",
        frame_type: Some("light"),
        evidence_source: "imagetyp_header",
        raw_value: Some("Light Frame"),
        unclassified: false,
        manual_override: None,
        is_master: false,
        master_detector: None,
    };
    insert_evidence(db.pool(), &ev).await.unwrap();

    let rows = list_evidence(db.pool(), "item-4").await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].relative_file_path, "2025-10-10/lights/frame_001.fits");
    assert_eq!(rows[0].frame_type, Some("light".to_owned()));
}

#[tokio::test]
async fn plan_link_insert_and_get() {
    let db = test_db().await;
    insert_inbox_item(db.pool(), &sample_item("item-6")).await.unwrap();

    // Need a real plan row to satisfy FK
    let plan_insert = persistence_plans::repositories::plans::InsertPlan {
        id: "plan-inbox-1",
        title: "Inbox Split",
        origin: "inbox",
        origin_path: None,
        plan_type: "split",
        destructive_destination: "archive",
        parent_plan_id: None,
        total_bytes_required: 0,
    };
    persistence_plans::repositories::plans::insert_plan(db.pool(), &plan_insert).await.unwrap();

    insert_plan_link_conn(db.pool().acquire().await.unwrap().as_mut(), "item-6", "plan-inbox-1")
        .await
        .unwrap();
    let link = get_plan_link(db.pool(), "item-6").await.unwrap().unwrap();
    assert_eq!(link.plan_id, "plan-inbox-1");
}

#[tokio::test]
async fn duplicate_plan_link_fails() {
    let db = test_db().await;
    insert_inbox_item(db.pool(), &sample_item("item-7")).await.unwrap();

    let plan_insert = persistence_plans::repositories::plans::InsertPlan {
        id: "plan-inbox-2",
        title: "Inbox Split 2",
        origin: "inbox",
        origin_path: None,
        plan_type: "split",
        destructive_destination: "archive",
        parent_plan_id: None,
        total_bytes_required: 0,
    };
    persistence_plans::repositories::plans::insert_plan(db.pool(), &plan_insert).await.unwrap();

    insert_plan_link_conn(db.pool().acquire().await.unwrap().as_mut(), "item-7", "plan-inbox-2")
        .await
        .unwrap();
    // Second insert must fail (PK constraint)
    let err = insert_plan_link_conn(
        db.pool().acquire().await.unwrap().as_mut(),
        "item-7",
        "plan-inbox-2",
    )
    .await;
    assert!(err.is_err());
}

/// C1 integration test (no mocks): register a real source via
/// `register_source_batch`, insert an inbox item for that source's id, then
/// call `list_unacknowledged_across_roots` and assert the row comes back
/// with the correct `root_path`. Verifies the JOIN hits `registered_sources`
/// not the absent `library_root` table.
#[tokio::test]
async fn list_unacknowledged_joins_registered_sources() {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    let db = test_db().await;
    let pool = db.pool();

    // Register a source via the real batch function (same path the wizard uses).
    let batch_req = RegisterSourceBatchRequest {
        sources: vec![RegisterSourceRequest {
            kind: SourceKind::Inbox,
            path: "/astro/inbox".to_owned(),
            kind_subtype: None,
            scan_depth: ScanDepth::Recursive,
            organization_state: OrganizationState::Unorganized,
        }],
    };
    let batch_resp =
        persistence_lifecycle::repositories::first_run::register_source_batch(pool, &batch_req)
            .await
            .unwrap();
    let source_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    // Insert an inbox item pointing at that source id.
    let item = InsertInboxItem {
        id: "cross-root-item-1",
        root_id: &source_id,
        relative_path: "2025-11-01/lights",
        file_count: 5,
        content_signature: Some("sig-cross"),
        lane: "fits",
    };
    insert_inbox_item(pool, &item).await.unwrap();

    // Must return ≥1 row with the correct root_path.
    let rows = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    assert_eq!(rows.len(), 1, "expected 1 unacknowledged item");
    assert_eq!(rows[0].root_path, "/astro/inbox", "root_path must match registered_sources.path");
    assert_eq!(rows[0].id, "cross-root-item-1");
    assert_eq!(rows[0].state, "pending_classification");
    assert_eq!(
        rows[0].organization_state, "unorganized",
        "org-state must be carried from registered_sources (inbox ⇒ unorganized)"
    );
}

/// T012 / T042, SC-002b (spec 058): a scanned-but-unclassified folder is
/// exactly ONE row, and that row is not an inbox item.
///
/// This is the property the whole feature turns on. Scan writes the source
/// group and no item (FR-015); `list_unclassified_source_groups` surfaces
/// it precisely because no item references it. While scan still wrote a
/// folder placeholder, that `NOT EXISTS` clause was false for every scanned
/// folder, so this query returned nothing and the source-group row was
/// unreachable in practice.
///
/// The second half is the two-direction control and is the real point:
/// linking a single item to the group makes the group row VANISH. That
/// proves the placeholder is what was hiding it, rather than asserting the
/// happy path and inferring the cause.
///
/// Worth recording why this test exists at Layer 1 at all: when the
/// scan-time placeholder was deleted, the entire workspace suite stayed
/// green (2528/2528). `inbox_scan_folder`'s placeholder behaviour had no
/// Layer-1 coverage whatsoever — only the `#[ignore]`d L3 journeys touched
/// it. A silent green is exactly how this change could have shipped broken.
#[tokio::test]
async fn scanned_folder_is_one_source_group_row_and_no_item() {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    let db = test_db().await;
    let pool = db.pool();

    let batch_req = RegisterSourceBatchRequest {
        sources: vec![RegisterSourceRequest {
            kind: SourceKind::Inbox,
            path: "/astro/inbox".to_owned(),
            kind_subtype: None,
            scan_depth: ScanDepth::Recursive,
            organization_state: OrganizationState::Unorganized,
        }],
    };
    let batch_resp =
        persistence_lifecycle::repositories::first_run::register_source_batch(pool, &batch_req)
            .await
            .unwrap();
    let source_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    // Exactly what scan now writes for a folder: the group, and nothing else.
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-scanned",
            root_id: &source_id,
            relative_path: "2025-11-01/lights",
            content_signature: Some("sig-scanned"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 4,
        },
    )
    .await
    .unwrap();

    let groups = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert_eq!(groups.len(), 1, "a scanned folder must be exactly one row");
    assert_eq!(groups[0].id, "sg-scanned");

    // ...and that row is NOT an inbox item. Nothing is confirmable yet.
    let items = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    assert!(
        items.is_empty(),
        "a scanned-but-unclassified folder must produce no inbox item; got {:?}",
        items.iter().map(|i| &i.id).collect::<Vec<_>>()
    );

    // Two-direction control: give the group an item — as the deleted
    // scan-time placeholder did — and the group row disappears.
    upsert_inbox_sub_item(
        pool,
        &UpsertInboxSubItem {
            id: "item-materialized",
            root_id: &source_id,
            relative_path: "2025-11-01/lights",
            source_group_id: "sg-scanned",
            group_key: "type=light",
            group_label: "(root) · lights",
            frame_type: Some("light"),
            content_signature: "sig-sub",
            file_count: 4,
            lane: "fits",
            needs_review: false,
        },
    )
    .await
    .unwrap();

    let groups_after = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert!(
        groups_after.is_empty(),
        "once the folder has an item row the source-group row must not \
         also be listed — that double-count is the contradiction FR-001 removes"
    );
}

/// FR-015 master carve-out: a folder whose files are ALL detected masters
/// has no sub-frames left to classify, so it must NOT surface a
/// source-group row. Scan records `file_count = 0` for exactly this case,
/// and the `file_count > 0` predicate is what keeps the queue honest.
#[tokio::test]
async fn masters_only_folder_surfaces_no_source_group_row() {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    let db = test_db().await;
    let pool = db.pool();

    let batch_req = RegisterSourceBatchRequest {
        sources: vec![RegisterSourceRequest {
            kind: SourceKind::Inbox,
            path: "/astro/inbox".to_owned(),
            kind_subtype: None,
            scan_depth: ScanDepth::Recursive,
            organization_state: OrganizationState::Unorganized,
        }],
    };
    let batch_resp =
        persistence_lifecycle::repositories::first_run::register_source_batch(pool, &batch_req)
            .await
            .unwrap();
    let source_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-masters-only",
            root_id: &source_id,
            relative_path: "calibration/masters",
            content_signature: Some("sig-masters"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 0,
        },
    )
    .await
    .unwrap();

    let groups = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert!(
        groups.is_empty(),
        "a masters-only folder has nothing left to classify and must not \
         appear as an unclassified source group"
    );
}

/// T034 / CHK016 (spec 058): siblings of one folder come back in a stable,
/// deterministic order.
///
/// Siblings materialised from one folder share a root path AND a relative
/// path, so `ORDER BY r.path, i.relative_path` ties on *both* keys and
/// SQLite may return them in any order — the Inbox list could reorder under
/// the user between two identical queries. `group_key` is the only column
/// that distinguishes siblings.
///
/// The fixture inserts the three siblings in *descending* `group_key` order
/// so insertion order (rowid) is the exact reverse of the expected result.
/// A query that has lost the tiebreak therefore cannot pass by coincidence.
///
/// Two-direction control (recorded 2026-07-20): dropping `, i.group_key`
/// from the ORDER BY fails this test with
/// `["type=light", "type=dark", "type=bias"]` — i.e. rowid order, the exact
/// non-determinism CHK016 describes. Restoring it passes.
#[tokio::test]
async fn list_unacknowledged_orders_siblings_by_group_key() {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    let db = test_db().await;
    let pool = db.pool();

    let batch_req = RegisterSourceBatchRequest {
        sources: vec![RegisterSourceRequest {
            kind: SourceKind::Inbox,
            path: "/astro/inbox".to_owned(),
            kind_subtype: None,
            scan_depth: ScanDepth::Recursive,
            organization_state: OrganizationState::Unorganized,
        }],
    };
    let batch_resp =
        persistence_lifecycle::repositories::first_run::register_source_batch(pool, &batch_req)
            .await
            .unwrap();
    let source_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    // The siblings' owning source group must exist — `source_group_id` is a
    // real FK, so this is not optional scaffolding.
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-siblings",
            root_id: &source_id,
            relative_path: "2025-11-01/session",
            content_signature: Some("sig-sg"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 3,
        },
    )
    .await
    .unwrap();

    // Deliberately inserted in reverse of the expected order.
    for (id, key, ft) in [
        ("sib-light", "type=light", "light"),
        ("sib-dark", "type=dark", "dark"),
        ("sib-bias", "type=bias", "bias"),
    ] {
        upsert_inbox_sub_item(
            pool,
            &UpsertInboxSubItem {
                id,
                root_id: &source_id,
                relative_path: "2025-11-01/session",
                source_group_id: "sg-siblings",
                group_key: key,
                group_label: "(root) · session",
                frame_type: Some(ft),
                content_signature: "sig-sib",
                file_count: 1,
                lane: "fits",
                needs_review: false,
            },
        )
        .await
        .unwrap();
    }

    let rows = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    let keys: Vec<&str> = rows.iter().map(|r| r.group_key.as_str()).collect();

    assert_eq!(
        keys,
        vec!["type=bias", "type=dark", "type=light"],
        "siblings of one folder must order by group_key; got insertion order instead, \
         so the Inbox list can reorder under the user between identical queries"
    );
}

/// Spec 041 regression: the inbox list must carry each item's owning source
/// organization_state (not a hardcoded "unorganized"), so the grouping
/// "Org. state" dimension is correct for organized library roots too.
#[tokio::test]
async fn list_unacknowledged_carries_real_organization_state() {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    let db = test_db().await;
    let pool = db.pool();

    // Two sources: an unorganized inbox and an organized light-frames library,
    // each registered via the real batch path the wizard uses.
    let batch_req = RegisterSourceBatchRequest {
        sources: vec![
            RegisterSourceRequest {
                kind: SourceKind::Inbox,
                path: "/astro/inbox".to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Unorganized,
            },
            RegisterSourceRequest {
                kind: SourceKind::LightFrames,
                path: "/astro/library".to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Organized,
            },
        ],
    };
    let batch_resp =
        persistence_lifecycle::repositories::first_run::register_source_batch(pool, &batch_req)
            .await
            .unwrap();
    let inbox_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();
    let library_id = batch_resp.items[1].source_id.as_deref().unwrap().to_owned();

    insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "org-item-inbox",
            root_id: &inbox_id,
            relative_path: "2025-11-01/lights",
            file_count: 3,
            content_signature: Some("sig-inbox"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "org-item-library",
            root_id: &library_id,
            relative_path: "M31/lights",
            file_count: 7,
            content_signature: Some("sig-library"),
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let rows = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    let by_id: std::collections::HashMap<&str, &InboxListRow> =
        rows.iter().map(|r| (r.id.as_str(), r)).collect();

    assert_eq!(by_id.get("org-item-inbox").unwrap().organization_state, "unorganized");
    assert_eq!(
        by_id.get("org-item-library").unwrap().organization_state,
        "organized",
        "organized library source must surface as 'organized' in the list"
    );
}

/// Spec 058 FR-028/FR-029 (T005, T011): `needs_review` is its own column,
/// and resolving an item out of needs-review moves the flag, the frame
/// type and the state in ONE statement (FR-029).
///
/// SC-003 closed here at T018: the state is now derived from whether the
/// row carries a frame type, so an UNRESOLVED needs-review row reports
/// `pending_classification` rather than claiming to be classified with a
/// NULL `frame_type`.
///
/// The last assertion is the one that matters for T006: the resolve
/// converges onto the item's NATURAL classification key via `ON CONFLICT`,
/// leaving exactly one row. That is why `clear_needs_review_sentinel`'s
/// synthetic `type=<ft>·resolved=<item-id>` key can be deleted rather than
/// replaced — it existed only to dodge the UNIQUE constraint that this
/// convergence is supposed to enforce.
#[tokio::test]
async fn needs_review_resolves_atomically_onto_its_natural_key_058() {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    let db = test_db().await;
    let pool = db.pool();

    let batch_resp = persistence_lifecycle::repositories::first_run::register_source_batch(
        pool,
        &RegisterSourceBatchRequest {
            sources: vec![RegisterSourceRequest {
                kind: SourceKind::Inbox,
                path: "/astro/inbox".to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Unorganized,
            }],
        },
    )
    .await
    .unwrap();
    let source_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-nr",
            root_id: &source_id,
            relative_path: "lights",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    // An unresolved needs-review item. Its group_key is already the
    // classification identity it will eventually resolve to; needs_review
    // carries the review status separately (FR-028).
    let unresolved = UpsertInboxSubItem {
        id: "sub-nr",
        root_id: &source_id,
        relative_path: "lights",
        source_group_id: "sg-nr",
        group_key: "type=light",
        group_label: "(root) · light",
        frame_type: None,
        content_signature: "sig-sub",
        file_count: 1,
        lane: "fits",
        needs_review: true,
    };
    let first_id = upsert_inbox_sub_item(pool, &unresolved).await.unwrap();

    let (nr, ft, state): (i64, Option<String>, String) =
        sqlx::query_as("SELECT needs_review, frame_type, state FROM inbox_items WHERE id = ?")
            .bind(&first_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(nr, 1, "needs_review must persist as its own field, not as a group_key value");
    assert_eq!(ft, None, "an unresolved needs-review item carries no frame type");
    assert_eq!(
        state, "pending_classification",
        "SC-003: a row with no frame type must not report `classified` (T018)"
    );

    // The user supplies the missing attributes; re-materialization writes
    // the resolved item with a DIFFERENT freshly-generated id but the SAME
    // natural key.
    let resolved = UpsertInboxSubItem {
        id: "sub-nr-regenerated",
        frame_type: Some("light"),
        needs_review: false,
        ..unresolved.clone()
    };
    let persisted_id = upsert_inbox_sub_item(pool, &resolved).await.unwrap();

    assert_eq!(
        persisted_id, first_id,
        "ON CONFLICT must converge onto the pre-existing row — two rows sharing a \
         classification identity in one folder ARE the same item (T006)"
    );

    let (nr, ft, state): (i64, Option<String>, String) =
        sqlx::query_as("SELECT needs_review, frame_type, state FROM inbox_items WHERE id = ?")
            .bind(&persisted_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(nr, 0, "resolving must clear needs_review");
    assert_eq!(ft.as_deref(), Some("light"), "resolving must record the frame type");
    assert_eq!(state, "classified", "resolving must record the classified state");

    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM inbox_items WHERE root_id = ? AND relative_path = 'lights'",
    )
    .bind(&source_id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        rows, 1,
        "the resolve must not leave a second row behind — no synthetic \
         `resolved=<id>` discriminator is needed to avoid the UNIQUE constraint"
    );
}
