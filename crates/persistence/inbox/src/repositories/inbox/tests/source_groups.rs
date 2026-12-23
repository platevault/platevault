// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Source-group upsert tests (T065) ──────────────────────────────────────

/// First scan inserts the source group row with the expected fields.
#[tokio::test]
async fn upsert_source_group_inserts_on_first_scan() {
    let db = test_db().await;
    let pool = db.pool();

    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-t065-1",
            root_id: "root-1",
            relative_path: "2025-10-10/lights",
            content_signature: Some("sig-abc123"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    let row = crate::repositories::q_inbox::get_source_group_by_id(pool, "sg-t065-1")
        .await
        .unwrap()
        .expect("source group must exist after upsert");

    assert_eq!(row.id, "sg-t065-1");
    assert_eq!(row.root_id, "root-1");
    assert_eq!(row.relative_path, "2025-10-10/lights");
    assert_eq!(row.content_signature.as_deref(), Some("sig-abc123"));
    assert_eq!(row.format.as_deref(), Some("fits"));
    assert_eq!(row.lane.as_deref(), Some("move"));
    assert_eq!(row.child_count, 0, "child_count starts at 0 (classify sets it)");
}

/// Rescan refreshes last_scanned_at and content_signature without duplicating the row.
#[tokio::test]
async fn upsert_source_group_rescan_refreshes_without_duplicate() {
    let db = test_db().await;
    let pool = db.pool();

    // First scan.
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-t065-2",
            root_id: "root-2",
            relative_path: "2025-11-01/darks",
            content_signature: Some("sig-old"),
            format: Some("fits"),
            lane: Some("catalogue"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    let first = crate::repositories::q_inbox::get_source_group_by_id(pool, "sg-t065-2")
        .await
        .unwrap()
        .unwrap();

    // Record discovered_at so we can verify it is preserved on rescan.
    let discovered_at_first = first.discovered_at.clone();

    // Rescan: same (root_id, relative_path), new signature.
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-t065-2-ignored", // id ignored on conflict; original preserved
            root_id: "root-2",
            relative_path: "2025-11-01/darks",
            content_signature: Some("sig-new"),
            format: Some("fits"),
            lane: Some("catalogue"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    // Look up by the ORIGINAL id: the rescan's "sg-t065-2-ignored" id must
    // never have been persisted (ON CONFLICT DO UPDATE does not touch id).
    let second = crate::repositories::q_inbox::get_source_group_by_id(pool, "sg-t065-2")
        .await
        .unwrap()
        .unwrap();

    // Row count is still 1 (not duplicated).
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM inbox_source_groups WHERE root_id = 'root-2' AND relative_path = '2025-11-01/darks'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(count.0, 1, "rescan must not duplicate the source group row");

    // content_signature updated.
    assert_eq!(second.content_signature.as_deref(), Some("sig-new"));

    // discovered_at preserved.
    assert_eq!(second.discovered_at, discovered_at_first);

    // child_count still 0 (classify hasn't run).
    assert_eq!(second.child_count, 0);
}

/// Two distinct leaf folders under the same root produce two source group rows.
#[tokio::test]
async fn upsert_source_group_two_leaf_folders_produce_two_rows() {
    let db = test_db().await;
    let pool = db.pool();

    for (id, path) in [("sg-t065-a", "session/lights"), ("sg-t065-b", "session/darks")] {
        upsert_inbox_source_group(
            pool,
            &UpsertSourceGroup {
                id,
                root_id: "root-multi",
                relative_path: path,
                content_signature: Some("sig"),
                format: Some("fits"),
                lane: Some("move"),
                file_count: 1,
            },
        )
        .await
        .unwrap();
    }

    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM inbox_source_groups WHERE root_id = 'root-multi'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(count.0, 2, "each leaf folder is a distinct source group row");
}

/// Video-lane leaf folder is stored with lane = "move" (video sources are never
/// catalogue-in-place).  Format field carries "video".
#[tokio::test]
async fn upsert_source_group_video_lane_stored() {
    let db = test_db().await;
    let pool = db.pool();

    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-t065-vid",
            root_id: "root-vid",
            relative_path: "planetary/jupiter",
            content_signature: None,
            format: Some("video"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    let row = crate::repositories::q_inbox::get_source_group_by_id(pool, "sg-t065-vid")
        .await
        .unwrap()
        .expect("video source group must be persisted");

    assert_eq!(row.format.as_deref(), Some("video"));
    assert_eq!(row.lane.as_deref(), Some("move"));
}

// ── last_scanned_by_root (P6a) ─────────────────────────────────────────────

/// No source-group rows for a root → absent from the map (never scanned).
#[tokio::test]
async fn last_scanned_by_root_empty_when_no_scans() {
    let db = test_db().await;
    let map = last_scanned_by_root(db.pool()).await.unwrap();
    assert!(map.is_empty());
}

/// Rescanning a root's leaf folder advances its `last_scanned_at`, and the
/// map reports the MOST RECENT scan across all of that root's leaf folders.
#[tokio::test]
async fn last_scanned_by_root_reports_max_across_leaf_folders() {
    let db = test_db().await;
    let pool = db.pool();

    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-scan-a",
            root_id: "root-scan",
            relative_path: "2025-10-10/lights",
            content_signature: Some("sig-a"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    // A second leaf folder under the same root, scanned slightly later.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-scan-b",
            root_id: "root-scan",
            relative_path: "2025-10-11/lights",
            content_signature: Some("sig-b"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    let later = crate::repositories::q_inbox::get_source_group_by_id(pool, "sg-scan-b")
        .await
        .unwrap()
        .expect("second group must exist");

    let map = last_scanned_by_root(pool).await.unwrap();
    assert_eq!(
        map.get("root-scan"),
        Some(&later.last_scanned_at),
        "must report the most recent scan across the root's leaf folders"
    );
}

/// Distinct roots are reported independently.
#[tokio::test]
async fn last_scanned_by_root_keys_by_root_id() {
    let db = test_db().await;
    let pool = db.pool();

    for root_id in ["root-x", "root-y"] {
        upsert_inbox_source_group(
            pool,
            &UpsertSourceGroup {
                id: &format!("sg-{root_id}"),
                root_id,
                relative_path: "leaf",
                content_signature: None,
                format: Some("fits"),
                lane: Some("move"),
                file_count: 1,
            },
        )
        .await
        .unwrap();
    }

    let map = last_scanned_by_root(pool).await.unwrap();
    assert!(map.contains_key("root-x"));
    assert!(map.contains_key("root-y"));
}

// ── list_inbox_attribution_geometry (spec 008 Q27, F-Framing-5) ──────────

#[tokio::test]
async fn list_inbox_attribution_geometry_round_trips_staged_fields() {
    let db = test_db().await;
    let pool = db.pool();

    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, group_key, \
          discovered_at, last_scanned_at, state, lane) \
         VALUES ('item-geo', 'root-1', '2025-10-10/lights', '', \
                 '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', \
                 'pending_classification', 'fits')",
    )
    .execute(pool)
    .await
    .unwrap();

    upsert_inbox_file_metadata(
        pool,
        &UpsertFileMetadata {
            inbox_item_id: "item-geo",
            relative_file_path: "light_001.fits",
            telescop: Some("RASA 8"),
            instrume: Some("ASI2600MM"),
            focal_length_mm: Some(400.0),
            ra_deg: Some(83.633),
            dec_deg: Some(22.0145),
            rotator_angle_deg: Some(1.5),
            pixel_size_um: Some(3.76),
            naxis1: Some(6248),
            naxis2: Some(4176),
            object: Some("M 42"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let rows = list_inbox_attribution_geometry(pool, "item-geo").await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.telescop.as_deref(), Some("RASA 8"));
    assert_eq!(row.instrume.as_deref(), Some("ASI2600MM"));
    assert_eq!(row.focal_length_mm, Some(400.0));
    assert_eq!(row.ra_deg, Some(83.633));
    assert_eq!(row.dec_deg, Some(22.0145));
    assert_eq!(row.rotator_angle_deg, Some(1.5));
    assert_eq!(row.pixel_size_um, Some(3.76));
    assert_eq!(row.naxis1, Some(6248));
    assert_eq!(row.naxis2, Some(4176));
    assert_eq!(row.object.as_deref(), Some("M 42"));
}

#[tokio::test]
async fn list_inbox_attribution_geometry_empty_for_unknown_item() {
    let db = test_db().await;
    let rows = list_inbox_attribution_geometry(db.pool(), "no-such-item").await.unwrap();
    assert!(rows.is_empty());
}

/// Register one inbox source and return its id.
async fn seed_inbox_source(pool: &SqlitePool, path: &str) -> String {
    use domain_core::first_run::{
        OrganizationState, RegisterSourceBatchRequest, RegisterSourceRequest, ScanDepth, SourceKind,
    };
    let resp = persistence_lifecycle::repositories::first_run::register_source_batch(
        pool,
        &RegisterSourceBatchRequest {
            sources: vec![RegisterSourceRequest {
                kind: SourceKind::Inbox,
                path: path.to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Unorganized,
            }],
        },
    )
    .await
    .unwrap();
    resp.items[0].source_id.as_deref().unwrap().to_owned()
}

/// Spec 058 T013, FR-016 + FR-017: a scanned folder is represented in the
/// list by its source group *only* while it has produced no item rows, and
/// stops being represented that way the moment materialization writes one.
///
/// FR-017's "the source-group row is replaced by the folder's item rows" is
/// asserted here as a property of the query, not of a separate swap step.
#[tokio::test]
async fn unclassified_source_group_is_listed_until_it_has_items_058() {
    let db = test_db().await;
    let pool = db.pool();
    let source_id = seed_inbox_source(pool, "/astro/inbox").await;

    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-unclassified",
            root_id: &source_id,
            relative_path: "2026-01-01/lights",
            content_signature: Some("sig-folder"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 7,
        },
    )
    .await
    .unwrap();

    let rows = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert_eq!(rows.len(), 1, "a scanned folder with no items must be listed (FR-016)");
    assert_eq!(rows[0].id, "sg-unclassified");
    assert_eq!(rows[0].root_path, "/astro/inbox", "root_path must join registered_sources");
    assert_eq!(rows[0].relative_path, "2026-01-01/lights");
    assert_eq!(rows[0].file_count, 7, "the scanned sub-frame count must survive on the group");
    assert_eq!(rows[0].lane.as_deref(), Some("move"), "group lane, not the fits/video lane");

    // Classification materializes one item for the group.
    upsert_inbox_sub_item(
        pool,
        &UpsertInboxSubItem {
            id: "sub-light",
            root_id: &source_id,
            relative_path: "2026-01-01/lights",
            source_group_id: "sg-unclassified",
            group_key: "type=light",
            group_label: "(root) · light",
            frame_type: Some("light"),
            content_signature: "sig-sub",
            file_count: 7,
            lane: "fits",
            needs_review: false,
        },
    )
    .await
    .unwrap();

    let rows = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert!(
        rows.is_empty(),
        "FR-017: once the group has item rows it must no longer be listed as a \
         source-group row — otherwise the folder is represented twice"
    );
}

/// Spec 058 FR-015 master carve-out — pinned at the layer that actually
/// implements it.
///
/// This query has no master-awareness and structurally cannot have any:
/// `q_desktop::insert_inbox_master_item` omits `source_group_id` from its
/// INSERT, so master rows always carry NULL there and can never satisfy the
/// `NOT EXISTS` clause. The ONLY thing that excludes a masters-only folder
/// is `file_count = 0`, written by scan's `sub_frame_count()`, which
/// subtracts the detected masters. The asserted pair below states exactly
/// that, so this cannot be misread as coverage of the carve-out arithmetic
/// itself — that lives in
/// `crates/app/core/tests/scan_masters_integration.rs`.
#[tokio::test]
async fn only_file_count_excludes_a_masters_only_folder_058() {
    let db = test_db().await;
    let pool = db.pool();
    let source_id = seed_inbox_source(pool, "/astro/inbox").await;

    let group = |file_count: i64| UpsertSourceGroup {
        id: "sg-masters",
        root_id: &source_id,
        relative_path: "masters",
        content_signature: Some("sig-masters"),
        format: Some("fits"),
        lane: Some("move"),
        file_count,
    };

    // Two real master rows, exactly as scan writes them.
    for (id, name) in [("m-1", "masterDark.fits"), ("m-2", "masterBias.fits")] {
        persistence_targets::repositories::q_desktop::insert_inbox_master_item(
            pool,
            id,
            &source_id,
            &format!("masters/{name}"),
            "move",
            "fits",
            "dark",
            None,
            Some(30.0),
        )
        .await
        .unwrap();
    }

    upsert_inbox_source_group(pool, &group(0)).await.unwrap();
    let rows = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert!(
        rows.is_empty(),
        "a folder with no sub-frames left to classify must not appear as a \
         scanned-but-unclassified row (FR-015 master carve-out)"
    );

    // Converse: the same master rows are still present, yet a non-zero
    // `file_count` lists the folder anyway. `file_count` is load-bearing on
    // its own; nothing in this query reads `is_master_item`.
    upsert_inbox_source_group(pool, &group(2)).await.unwrap();
    let rows = list_unclassified_source_groups(pool, 100).await.unwrap();
    assert_eq!(
        rows.len(),
        1,
        "the query is master-blind: only `file_count` excludes the folder, so \
         scan's `sub_frame_count()` is the whole carve-out"
    );
}

// ── #711 stale-placeholder regression tests ───────────────────────────────────
//
// `materialize_sub_items` previously never purged the `group_key = ''`
// placeholder inserted before classify runs, because `list_inbox_sub_items`
// excludes that row.  The three tests below pin that the projections never
// see it once a real sibling sub-item exists.

/// A stale `group_key = ''` placeholder must be absent from
/// `list_unacknowledged_across_roots` once a real sub-item exists for the
/// same source group.
#[tokio::test]
async fn list_unacknowledged_excludes_stale_placeholder_when_sub_item_exists() {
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
                path: "/astro/inbox-711".to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Unorganized,
            }],
        },
    )
    .await
    .unwrap();
    let root_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    sqlx::query(
        "INSERT INTO inbox_source_groups \
         (id, root_id, relative_path, discovered_at, last_scanned_at, child_count) \
         VALUES ('sg-711', ?, '2025-11-01/needs-review', \
                 '2025-11-01T00:00:00Z', '2025-11-01T00:00:00Z', 1)",
    )
    .bind(&root_id)
    .execute(pool)
    .await
    .unwrap();

    // Stale placeholder: group_key='' left un-purged by materialize_sub_items.
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, \
          discovered_at, last_scanned_at, content_signature, state, lane) \
         VALUES ('placeholder-item', ?, '2025-11-01/needs-review', 'sg-711', '', \
                 '2025-11-01T00:00:00Z', '2025-11-01T00:00:00Z', 'sig-shared', \
                 'classified', 'fits')",
    )
    .bind(&root_id)
    .execute(pool)
    .await
    .unwrap();

    // Two real materialized sub-items: exclusion requires >= 2 siblings so that
    // an unsplit single-type folder (placeholder + 1 sub-item) is not affected.
    upsert_inbox_sub_item(
        pool,
        &UpsertInboxSubItem {
            id: "sub-item-needs-review",
            root_id: &root_id,
            relative_path: "2025-11-01/needs-review",
            source_group_id: "sg-711",
            group_key: "type=unknown",
            group_label: "(root) · needs review",
            frame_type: None,
            content_signature: "sig-shared",
            file_count: 1,
            lane: "fits",
            needs_review: true,
        },
    )
    .await
    .unwrap();
    upsert_inbox_sub_item(
        pool,
        &UpsertInboxSubItem {
            id: "sub-item-light",
            root_id: &root_id,
            relative_path: "2025-11-01/needs-review",
            source_group_id: "sg-711",
            group_key: "type=light",
            group_label: "(root) · light",
            frame_type: Some("light"),
            content_signature: "sig-light",
            file_count: 1,
            lane: "fits",
            needs_review: false,
        },
    )
    .await
    .unwrap();

    let rows = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert!(
        !ids.contains(&"placeholder-item"),
        "stale placeholder must be excluded once two real sub-items exist: {ids:?}"
    );
    assert!(
        ids.contains(&"sub-item-needs-review"),
        "the real materialized sub-item must still be listed: {ids:?}"
    );
}

/// A standalone `group_key = ''` item with no `source_group_id` (a freshly
/// scanned, not-yet-classified folder) must NOT be filtered — the #711
/// exclusion only applies when a real sibling sub-item exists.
#[tokio::test]
async fn list_unacknowledged_keeps_unclassified_item_with_no_siblings() {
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
                path: "/astro/inbox-711b".to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Unorganized,
            }],
        },
    )
    .await
    .unwrap();
    let root_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "fresh-item",
            root_id: &root_id,
            relative_path: "2025-11-02/lights",
            file_count: 3,
            content_signature: Some("sig-fresh"),
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let rows = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    assert!(rows.iter().any(|r| r.id == "fresh-item"));
}

/// #711 follow-up: `inbox_stats`, `count_distinct_inbox_folders`, and
/// `list_unacknowledged_across_roots` must all agree on exactly one real
/// folder when a stale placeholder that carries its own evidence rows is
/// present alongside its materialized sibling.
#[tokio::test]
#[allow(clippy::too_many_lines)] // linear fixture setup for 2 rows × 2 evidence each
async fn list_and_stats_agree_when_stale_placeholder_has_evidence() {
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
                path: "/astro/inbox-711c".to_owned(),
                kind_subtype: None,
                scan_depth: ScanDepth::Recursive,
                organization_state: OrganizationState::Unorganized,
            }],
        },
    )
    .await
    .unwrap();
    let root_id = batch_resp.items[0].source_id.as_deref().unwrap().to_owned();

    sqlx::query(
        "INSERT INTO inbox_source_groups \
         (id, root_id, relative_path, discovered_at, last_scanned_at, child_count) \
         VALUES ('sg-711c', ?, '2025-11-03/lights-2f', \
                 '2025-11-03T00:00:00Z', '2025-11-03T00:00:00Z', 1)",
    )
    .bind(&root_id)
    .execute(pool)
    .await
    .unwrap();

    // Stale placeholder that still carries evidence rows from the original
    // classify pass — it satisfies the evidence JOIN in inbox_stats.
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, \
          discovered_at, last_scanned_at, content_signature, file_count, state, lane) \
         VALUES ('placeholder-2f', ?, '2025-11-03/lights-2f', 'sg-711c', '', \
                 '2025-11-03T00:00:00Z', '2025-11-03T00:00:00Z', 'sig-2f', 2, \
                 'classified', 'fits')",
    )
    .bind(&root_id)
    .execute(pool)
    .await
    .unwrap();
    for (ev_id, path) in [
        ("ev-placeholder-2f-a", "lights-2f/frame_001.fits"),
        ("ev-placeholder-2f-b", "lights-2f/frame_002.fits"),
    ] {
        insert_evidence(
            pool,
            &InsertEvidence {
                id: ev_id,
                inbox_item_id: "placeholder-2f",
                relative_file_path: path,
                frame_type: Some("light"),
                evidence_source: "imagetyp_header",
                raw_value: Some("Light Frame"),
                unclassified: false,
                manual_override: None,
                is_master: false,
                master_detector: None,
            },
        )
        .await
        .unwrap();
    }

    // Two real materialized sub-items for the same folder (lights + darks split).
    // The >= 2 bound requires both to be present before the placeholder is excluded.
    let sub_id = upsert_inbox_sub_item(
        pool,
        &UpsertInboxSubItem {
            id: "sub-2f",
            root_id: &root_id,
            relative_path: "2025-11-03/lights-2f",
            source_group_id: "sg-711c",
            group_key: "type=light",
            group_label: "(root) · light",
            frame_type: Some("light"),
            content_signature: "sig-2f",
            file_count: 2,
            lane: "fits",
            needs_review: false,
        },
    )
    .await
    .unwrap();
    for (ev_id, path) in
        [("ev-sub-2f-a", "lights-2f/frame_001.fits"), ("ev-sub-2f-b", "lights-2f/frame_002.fits")]
    {
        insert_evidence(
            pool,
            &InsertEvidence {
                id: ev_id,
                inbox_item_id: &sub_id,
                relative_file_path: path,
                frame_type: Some("light"),
                evidence_source: "imagetyp_header",
                raw_value: Some("Light Frame"),
                unclassified: false,
                manual_override: None,
                is_master: false,
                master_detector: None,
            },
        )
        .await
        .unwrap();
    }
    // Second sub-item (dark group) to reach the >= 2 sibling threshold.
    upsert_inbox_sub_item(
        pool,
        &UpsertInboxSubItem {
            id: "sub-2f-dark",
            root_id: &root_id,
            relative_path: "2025-11-03/lights-2f",
            source_group_id: "sg-711c",
            group_key: "type=dark",
            group_label: "(root) · dark",
            frame_type: Some("dark"),
            content_signature: "sig-2f-dark",
            file_count: 1,
            lane: "fits",
            needs_review: false,
        },
    )
    .await
    .unwrap();

    // 1. List: only the real sub-item, never the stale placeholder.
    let rows = list_unacknowledged_across_roots(pool, 100).await.unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert!(!ids.contains(&"placeholder-2f"), "list must exclude the stale placeholder: {ids:?}");
    assert!(ids.contains(&"sub-2f"), "list must include the real sub-item: {ids:?}");

    // 2. count_distinct_inbox_folders: exactly 1, not 2.
    let distinct = count_distinct_inbox_folders(pool).await.unwrap();
    assert_eq!(distinct, 1, "stale placeholder must not inflate the distinct-folder count");

    // 3. inbox_stats: 'light' folder_count is 1, not 2.
    let stats = inbox_stats(pool).await.unwrap();
    let light = stats.iter().find(|r| r.frame_type == "light").expect("light row present");
    assert_eq!(
        light.folder_count, 1,
        "stale placeholder must not inflate inbox_stats' per-type folder_count"
    );
}
