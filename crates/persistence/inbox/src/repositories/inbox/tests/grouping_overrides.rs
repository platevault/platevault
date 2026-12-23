// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── grouping_keys_for_items (spec 041 multi-level grouping) ───────────────

/// Helper: upsert one metadata row with the common header fields set.
#[allow(clippy::too_many_arguments)]
async fn meta_row(
    pool: &SqlitePool,
    item: &str,
    path: &str,
    object: Option<&str>,
    date_obs: Option<&str>,
    filter: Option<&str>,
    exposure_s: Option<f64>,
    instrume: Option<&str>,
) {
    let m = UpsertFileMetadata {
        inbox_item_id: item,
        relative_file_path: path,
        object,
        date_obs,
        filter,
        exposure_s,
        instrume,
        ..Default::default()
    };
    upsert_inbox_file_metadata(pool, &m).await.unwrap();
}

#[tokio::test]
async fn grouping_uniform_metadata_yields_single_values() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-uniform")).await.unwrap();

    // Two files agree on every dimension; date_obs carries a full timestamp.
    meta_row(
        pool,
        "g-uniform",
        "a.fits",
        Some("M31"),
        Some("2025-10-10T22:01:00"),
        Some("Ha"),
        Some(300.0),
        Some("ASI2600"),
    )
    .await;
    meta_row(
        pool,
        "g-uniform",
        "b.fits",
        Some("M31"),
        Some("2025-10-10T23:59:00"),
        Some("Ha"),
        Some(300.0),
        Some("ASI2600"),
    )
    .await;

    let keys = grouping_keys_for_items(pool, &["g-uniform".to_owned()]).await.unwrap();
    let g = keys.get("g-uniform").expect("item present");
    assert_eq!(g.group_target.as_deref(), Some("M31"));
    // Same calendar day despite differing timestamps -> single date label.
    assert_eq!(g.group_date.as_deref(), Some("2025-10-10"));
    assert_eq!(g.group_filter.as_deref(), Some("Ha"));
    // 300.0 trims to "300s".
    assert_eq!(g.group_exposure.as_deref(), Some("300s"));
    assert_eq!(g.group_instrument.as_deref(), Some("ASI2600"));
}

#[tokio::test]
async fn grouping_divergent_metadata_yields_mixed() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-mixed")).await.unwrap();

    meta_row(
        pool,
        "g-mixed",
        "a.fits",
        Some("M31"),
        Some("2025-10-10T22:00:00"),
        Some("Ha"),
        Some(300.0),
        Some("ASI2600"),
    )
    .await;
    meta_row(
        pool,
        "g-mixed",
        "b.fits",
        Some("NGC7000"),
        Some("2025-10-11T22:00:00"),
        Some("OIII"),
        Some(120.0),
        Some("ASI1600"),
    )
    .await;

    let keys = grouping_keys_for_items(pool, &["g-mixed".to_owned()]).await.unwrap();
    let g = keys.get("g-mixed").unwrap();
    assert_eq!(g.group_target.as_deref(), Some("Mixed"));
    assert_eq!(g.group_date.as_deref(), Some("Mixed"));
    assert_eq!(g.group_filter.as_deref(), Some("Mixed"));
    assert_eq!(g.group_exposure.as_deref(), Some("Mixed"));
    assert_eq!(g.group_instrument.as_deref(), Some("Mixed"));
}

#[tokio::test]
async fn grouping_absent_metadata_yields_none() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-empty")).await.unwrap();

    // No metadata, no evidence rows at all.
    let keys = grouping_keys_for_items(pool, &["g-empty".to_owned()]).await.unwrap();
    // Either absent from the map or present with all-None — both default to None.
    let g = keys.get("g-empty").cloned().unwrap_or_default();
    assert_eq!(g.group_target, None);
    assert_eq!(g.group_frame_type, None);
    assert_eq!(g.group_date, None);
    assert_eq!(g.group_filter, None);
    assert_eq!(g.group_exposure, None);
    assert_eq!(g.group_instrument, None);
}

#[tokio::test]
async fn grouping_partial_nulls_count_as_distinct_non_null() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-partial")).await.unwrap();

    // One file has a filter, the other is null -> 1 distinct non-null value.
    meta_row(pool, "g-partial", "a.fits", None, None, Some("Lum"), None, None).await;
    meta_row(pool, "g-partial", "b.fits", None, None, None, None, None).await;

    let keys = grouping_keys_for_items(pool, &["g-partial".to_owned()]).await.unwrap();
    let g = keys.get("g-partial").unwrap();
    assert_eq!(g.group_filter.as_deref(), Some("Lum"));
    assert_eq!(g.group_target, None);
    assert_eq!(g.group_exposure, None);
}

#[tokio::test]
async fn grouping_exposure_fractional_label() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-frac")).await.unwrap();

    meta_row(pool, "g-frac", "a.fits", None, None, None, Some(1.5), None).await;

    let keys = grouping_keys_for_items(pool, &["g-frac".to_owned()]).await.unwrap();
    let g = keys.get("g-frac").unwrap();
    assert_eq!(g.group_exposure.as_deref(), Some("1.5s"));
}

#[tokio::test]
async fn grouping_dominant_frame_type_from_evidence() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-dom")).await.unwrap();

    // 3 darks vs 1 light -> dominant = "dark" (NOT "Mixed").
    for (i, ft) in [("e1", "dark"), ("e2", "dark"), ("e3", "dark"), ("e4", "light")] {
        let path = format!("{i}.fits");
        let ev = InsertEvidence {
            id: i,
            inbox_item_id: "g-dom",
            relative_file_path: &path,
            frame_type: Some(ft),
            evidence_source: "imagetyp_header",
            raw_value: Some(ft),
            unclassified: false,
            manual_override: None,
            is_master: false,
            master_detector: None,
        };
        insert_evidence(pool, &ev).await.unwrap();
    }

    let keys = grouping_keys_for_items(pool, &["g-dom".to_owned()]).await.unwrap();
    let g = keys.get("g-dom").unwrap();
    assert_eq!(g.group_frame_type.as_deref(), Some("dark"));
}

#[tokio::test]
async fn grouping_dominant_frame_type_respects_manual_override() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item("g-ovr")).await.unwrap();

    // Two files extracted as light, but both overridden to flat -> dominant flat.
    for (i, ft) in [("o1", "light"), ("o2", "light")] {
        let path = format!("{i}.fits");
        let ev = InsertEvidence {
            id: i,
            inbox_item_id: "g-ovr",
            relative_file_path: &path,
            frame_type: Some(ft),
            evidence_source: "imagetyp_header",
            raw_value: Some(ft),
            unclassified: false,
            manual_override: Some("flat"),
            is_master: false,
            master_detector: None,
        };
        insert_evidence(pool, &ev).await.unwrap();
    }

    let keys = grouping_keys_for_items(pool, &["g-ovr".to_owned()]).await.unwrap();
    assert_eq!(keys.get("g-ovr").unwrap().group_frame_type.as_deref(), Some("flat"));
}

/// Issue #711 Instance A (unsplit-folder variant): `grouping_keys_for_items`
/// must surface the item's own cached `inbox_classifications.result` so the
/// list badge can distinguish a genuinely-unclassified unsplit folder from
/// one that resolved to a single type, instead of trusting
/// `inbox_items.state` (which `classify()` sets to `"classified"`
/// unconditionally regardless of the actual result).
#[tokio::test]
async fn grouping_surfaces_cached_classification_result() {
    let db = test_db().await;
    let pool = db.pool();
    insert_inbox_item(pool, &sample_item_at("g-cls-unclassified", "folder-a")).await.unwrap();
    upsert_classification(
        pool,
        &UpsertClassification {
            inbox_item_id: "g-cls-unclassified",
            result: "unclassified",
            frame_type: None,
            content_signature: "sig",
            unclassified_file_count: 2,
        },
    )
    .await
    .unwrap();

    insert_inbox_item(pool, &sample_item_at("g-cls-classified", "folder-b")).await.unwrap();
    upsert_classification(
        pool,
        &UpsertClassification {
            inbox_item_id: "g-cls-classified",
            result: "classified",
            frame_type: Some("dark"),
            content_signature: "sig",
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();

    // Never classified — no inbox_classifications row at all.
    insert_inbox_item(pool, &sample_item_at("g-cls-never", "folder-c")).await.unwrap();

    let keys = grouping_keys_for_items(
        pool,
        &["g-cls-unclassified".to_owned(), "g-cls-classified".to_owned(), "g-cls-never".to_owned()],
    )
    .await
    .unwrap();

    assert_eq!(
        keys.get("g-cls-unclassified").unwrap().classification_result.as_deref(),
        Some("unclassified")
    );
    assert_eq!(
        keys.get("g-cls-classified").unwrap().classification_result.as_deref(),
        Some("classified")
    );
    assert_eq!(keys.get("g-cls-never").cloned().unwrap_or_default().classification_result, None);
}

/// set_overrides writes the frame-type override and resets override_stale.
///
/// NOTE (migration 0048): override_filter/override_exposure_s/override_binning
/// have been moved to inbox_file_overrides. set_overrides now only updates
/// manual_override (frame-type correction) on the evidence row. Non-type
/// override parameters (_filter, _exposure_s, _binning) are accepted but
/// silently ignored until T069 rewrites the override persistence layer.
#[tokio::test]
async fn set_overrides_writes_all_columns_and_resets_stale() {
    let db = test_db().await;
    let pool = db.pool();

    // Set up: source group + item + evidence row.
    // An inbox_source_groups row is required so set_overrides can write
    // non-type values to inbox_file_overrides (migration 0048 data path).
    sqlx::query(
        "INSERT INTO inbox_source_groups \
         (id, root_id, relative_path, discovered_at, last_scanned_at, child_count) \
         VALUES ('sg-overrides-1', 'root-1', '2025-10-10/lights', \
                 '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', 1)",
    )
    .execute(pool)
    .await
    .unwrap();

    // Insert the inbox_item with source_group_id set.
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, \
          discovered_at, last_scanned_at, state, lane) \
         VALUES ('item-overrides-1', 'root-1', '2025-10-10/lights', \
                 'sg-overrides-1', '', \
                 '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', \
                 'pending_classification', 'fits')",
    )
    .execute(pool)
    .await
    .unwrap();

    insert_evidence(
        pool,
        &InsertEvidence {
            id: "ev-overrides-1",
            inbox_item_id: "item-overrides-1",
            relative_file_path: "folder/file.fits",
            frame_type: None,
            evidence_source: "none",
            raw_value: None,
            unclassified: true,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();

    // First manually mark stale so we can verify it is reset.
    mark_override_stale_conn(
        pool.acquire().await.unwrap().as_mut(),
        "item-overrides-1",
        "folder/file.fits",
    )
    .await
    .unwrap();

    // Apply full overrides — now actually writes non-type values to
    // inbox_file_overrides and frame-type to the evidence row.
    let updated = set_overrides(
        pool,
        "item-overrides-1",
        "folder/file.fits",
        Some("dark"),
        Some("Ha"),
        Some(120.0),
        Some("2x2"),
    )
    .await
    .unwrap();
    assert!(updated, "set_overrides must return true (row found)");

    // Read back via list_evidence — override values are JOIN'd from
    // inbox_file_overrides by the updated query.
    let rows = list_evidence(pool, "item-overrides-1").await.unwrap();
    assert_eq!(rows.len(), 1);
    let ev = &rows[0];
    assert_eq!(ev.manual_override.as_deref(), Some("dark"));
    assert_eq!(ev.override_stale, 0, "freshly-set override must not be stale");
    assert_eq!(ev.evidence_source, "manual_override");
    // Non-type overrides are read back from inbox_file_overrides via the JOIN.
    assert_eq!(ev.override_filter.as_deref(), Some("Ha"));
    assert_eq!(ev.override_exposure_s, Some(120.0));
    assert_eq!(ev.override_binning.as_deref(), Some("2x2"));
}

/// mark_override_stale sets override_stale=1.
#[tokio::test]
async fn mark_override_stale_sets_flag() {
    let db = test_db().await;
    let pool = db.pool();

    insert_inbox_item(pool, &sample_item("item-stale-1")).await.unwrap();
    insert_evidence(
        pool,
        &InsertEvidence {
            id: "ev-stale-1",
            inbox_item_id: "item-stale-1",
            relative_file_path: "folder/stale.fits",
            frame_type: None,
            evidence_source: "none",
            raw_value: None,
            unclassified: true,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();

    // Initially stale=0 (DEFAULT).
    let rows_before = list_evidence(pool, "item-stale-1").await.unwrap();
    assert_eq!(rows_before[0].override_stale, 0);

    mark_override_stale_conn(
        pool.acquire().await.unwrap().as_mut(),
        "item-stale-1",
        "folder/stale.fits",
    )
    .await
    .unwrap();

    let rows_after = list_evidence(pool, "item-stale-1").await.unwrap();
    assert_eq!(rows_after[0].override_stale, 1, "override_stale must be 1 after mark");
}

/// spec 041 FR-046: `set_file_override` round-trips the file identity
/// (size/mtime) through `list_file_overrides_for_group`, and
/// `mark_file_override_stale` flips `override_stale` on every property row
/// for that path without touching other files' rows.
#[tokio::test]
async fn mark_file_override_stale_sets_flag_for_path_only() {
    let db = test_db().await;
    let pool = db.pool();

    // inbox_file_overrides.source_group_id is FK-constrained to
    // inbox_source_groups(id).
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-fovr-1",
            root_id: "root-1",
            relative_path: "folder",
            content_signature: None,
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    set_file_override(
        pool,
        "sg-fovr-1",
        "folder/a.fits",
        "temperatureC",
        "-10.0",
        Some(4_194_304),
        Some("2025-10-10T22:00:00Z"),
    )
    .await
    .unwrap();
    set_file_override(
        pool,
        "sg-fovr-1",
        "folder/a.fits",
        "gain",
        "100",
        Some(4_194_304),
        Some("2025-10-10T22:00:00Z"),
    )
    .await
    .unwrap();
    set_file_override(pool, "sg-fovr-1", "folder/b.fits", "gain", "200", None, None).await.unwrap();

    let before = list_file_overrides_for_group(pool, "sg-fovr-1").await.unwrap();
    let a_temp = before
        .iter()
        .find(|o| o.relative_file_path == "folder/a.fits" && o.property_key == "temperatureC")
        .unwrap();
    assert_eq!(a_temp.file_size_bytes, Some(4_194_304), "identity must round-trip");
    assert_eq!(a_temp.file_mtime.as_deref(), Some("2025-10-10T22:00:00Z"));
    assert_eq!(a_temp.override_stale, 0);

    mark_file_override_stale_conn(
        pool.acquire().await.unwrap().as_mut(),
        "sg-fovr-1",
        "folder/a.fits",
    )
    .await
    .unwrap();

    let after = list_file_overrides_for_group(pool, "sg-fovr-1").await.unwrap();
    for o in after.iter().filter(|o| o.relative_file_path == "folder/a.fits") {
        assert_eq!(o.override_stale, 1, "every property row for the stale path must flip");
    }
    let b = after.iter().find(|o| o.relative_file_path == "folder/b.fits").unwrap();
    assert_eq!(b.override_stale, 0, "unrelated file must be untouched");
}

/// bd astro-plan-3pvvc: `rekey_file_overrides_conn` moves every override of
/// one file in a group to another path with its value, identity and flag. An
/// override the target path already has for the same property is kept, and
/// the moved file's one for that property goes. Other files and groups are
/// untouched.
#[tokio::test]
async fn rekey_file_overrides_moves_a_files_overrides_and_keeps_existing_ones() {
    let db = test_db().await;
    let pool = db.pool();
    for id in ["sg-rekey", "sg-other"] {
        upsert_inbox_source_group(
            pool,
            &UpsertSourceGroup {
                id,
                root_id: "root-1",
                relative_path: id,
                content_signature: None,
                format: Some("fits"),
                lane: Some("move"),
                file_count: 1,
            },
        )
        .await
        .unwrap();
    }
    let identity = (Some(4_194_304), Some("2025-10-10T22:00:00Z"));
    for (group, path, key, value) in [
        ("sg-rekey", "a/b.fits", "target", "M 42"),
        ("sg-rekey", "a/b.fits", "gain", "100"),
        ("sg-rekey", "a\\b.fits", "gain", "120"),
        ("sg-rekey", "x.fits", "gain", "200"),
        ("sg-other", "a/b.fits", "gain", "300"),
    ] {
        set_file_override(pool, group, path, key, value, identity.0, identity.1).await.unwrap();
    }
    mark_file_override_stale_conn(pool.acquire().await.unwrap().as_mut(), "sg-rekey", "a/b.fits")
        .await
        .unwrap();

    let mut paths: Vec<String> = list_file_overrides_for_group(pool, "sg-rekey")
        .await
        .unwrap()
        .into_iter()
        .map(|o| o.relative_file_path)
        .collect();
    paths.dedup();
    assert_eq!(paths, ["a/b.fits", "a\\b.fits", "x.fits"]);
    let mut conn = pool.acquire().await.unwrap();
    rekey_file_overrides_conn(&mut conn, "sg-rekey", "a/b.fits", "a\\b.fits").await.unwrap();
    drop(conn);

    let rows = |group: &'static str| async move {
        list_file_overrides_for_group(pool, group)
            .await
            .unwrap()
            .into_iter()
            .map(|o| (o.relative_file_path, o.property_key, o.value, o.override_stale))
            .collect::<Vec<_>>()
    };
    let row = |path: &str, key: &str, value: &str, stale: i64| {
        (path.to_owned(), key.to_owned(), value.to_owned(), stale)
    };
    assert_eq!(
        rows("sg-rekey").await,
        [
            row("a\\b.fits", "gain", "120", 0),
            row("a\\b.fits", "target", "M 42", 1),
            row("x.fits", "gain", "200", 0),
        ]
    );
    assert_eq!(rows("sg-other").await, [row("a/b.fits", "gain", "300", 0)]);
    let moved = list_file_overrides_for_group(pool, "sg-rekey").await.unwrap();
    let target = moved.iter().find(|o| o.property_key == "target").unwrap();
    assert_eq!((target.file_size_bytes, target.file_mtime.as_deref()), identity);
}

/// #1294: `list_evidence` must join the `target` override the same way it
/// already joins filter/exposureS/binning/frameType — otherwise a target
/// override (written by `cone_search::confirm`) is a write nobody reads
/// back, and the mandatory-attribute gate in `app_core_inbox::metadata`
/// (which reads `list_evidence` rows) never sees it.
#[tokio::test]
async fn list_evidence_joins_target_override() {
    let db = test_db().await;
    let pool = db.pool();

    // inbox_file_overrides.source_group_id is FK-constrained to
    // inbox_source_groups(id); the evidence row's item must link to it.
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: "sg-target-1",
            root_id: "root-1",
            relative_path: "folder",
            content_signature: None,
            format: Some("fits"),
            lane: Some("move"),
            // Spec 058 T013 added this field after #1294 was written. The
            // group is only an FK anchor for the evidence row here, so the
            // count is never asserted; 1 matches the single item below.
            file_count: 1,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, \
          discovered_at, last_scanned_at, state, lane) \
         VALUES ('item-target-1', 'root-1', 'folder', 'sg-target-1', '', \
                 '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', \
                 'pending_classification', 'fits')",
    )
    .execute(pool)
    .await
    .unwrap();
    insert_evidence(
        pool,
        &InsertEvidence {
            id: "ev-target-1",
            inbox_item_id: "item-target-1",
            relative_file_path: "folder/light.fits",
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

    let before = list_evidence(pool, "item-target-1").await.unwrap();
    assert_eq!(before[0].override_target, None, "no override set yet");

    set_file_override(pool, "sg-target-1", "folder/light.fits", "target", "M 31", None, None)
        .await
        .unwrap();

    let after = list_evidence(pool, "item-target-1").await.unwrap();
    assert_eq!(after[0].override_target.as_deref(), Some("M 31"));
}

/// get_file_metadata returns None before any classify and Some after upsert.
#[tokio::test]
async fn get_file_metadata_returns_row_after_upsert() {
    let db = test_db().await;
    let pool = db.pool();

    insert_inbox_item(pool, &sample_item("item-getmeta-1")).await.unwrap();

    // Before upsert: None.
    let before = get_file_metadata_conn(
        pool.acquire().await.unwrap().as_mut(),
        "item-getmeta-1",
        "folder/light.fits",
    )
    .await
    .unwrap();
    assert!(before.is_none());

    // Upsert metadata.
    upsert_inbox_file_metadata(
        pool,
        &UpsertFileMetadata {
            inbox_item_id: "item-getmeta-1",
            relative_file_path: "folder/light.fits",
            filter: Some("Ha"),
            exposure_s: Some(300.0),
            file_size_bytes: Some(4_194_304),
            file_mtime: Some("2025-10-10T22:00:00Z"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // After upsert: row present.
    let after = get_file_metadata_conn(
        pool.acquire().await.unwrap().as_mut(),
        "item-getmeta-1",
        "folder/light.fits",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(after.filter.as_deref(), Some("Ha"));
    assert_eq!(after.exposure_s, Some(300.0));
    assert_eq!(after.file_size_bytes, Some(4_194_304));
}

/// T040 — `inbox_stats` returns per-type counts across active items.
///
/// Fixture:
///   item-stats-1  (state=classified):  2 light frames (is_master=0)
///   item-stats-2  (state=classified):  1 dark frame  (is_master=0)
///   item-stats-3  (state=classified):  1 dark master (is_master=1)
///
/// Expected stats:
///   light → folder_count=1, image_count=2, master_count=0
///   dark  → folder_count=2, image_count=1, master_count=1
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn inbox_stats_returns_per_type_counts() {
    let db = test_db().await;
    let pool = db.pool();

    // item-stats-1: two light frames
    insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "item-stats-1",
            root_id: "root-1",
            relative_path: "2025-10-10/lights-stats",
            file_count: 2,
            content_signature: Some("sig-s1"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    update_inbox_item_state(pool, "item-stats-1", "classified").await.unwrap();
    for (ev_id, path) in [
        ("ev-stats-1a", "lights-stats/frame_001.fits"),
        ("ev-stats-1b", "lights-stats/frame_002.fits"),
    ] {
        insert_evidence(
            pool,
            &InsertEvidence {
                id: ev_id,
                inbox_item_id: "item-stats-1",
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

    // item-stats-2: one dark frame
    insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "item-stats-2",
            root_id: "root-1",
            relative_path: "2025-10-10/darks-stats",
            file_count: 1,
            content_signature: Some("sig-s2"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    update_inbox_item_state(pool, "item-stats-2", "classified").await.unwrap();
    insert_evidence(
        pool,
        &InsertEvidence {
            id: "ev-stats-2",
            inbox_item_id: "item-stats-2",
            relative_file_path: "darks-stats/dark_001.fits",
            frame_type: Some("dark"),
            evidence_source: "imagetyp_header",
            raw_value: Some("Dark Frame"),
            unclassified: false,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();

    // item-stats-3: one dark master (is_master=true)
    insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "item-stats-3",
            root_id: "root-1",
            relative_path: "2025-10-10/dark-masters-stats",
            file_count: 1,
            content_signature: Some("sig-s3"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    update_inbox_item_state(pool, "item-stats-3", "classified").await.unwrap();
    insert_evidence(
        pool,
        &InsertEvidence {
            id: "ev-stats-3",
            inbox_item_id: "item-stats-3",
            relative_file_path: "dark-masters-stats/master_dark.fits",
            frame_type: Some("dark"),
            evidence_source: "imagetyp_header",
            raw_value: Some("Dark Frame"),
            unclassified: false,
            manual_override: None,
            is_master: true,
            master_detector: None,
        },
    )
    .await
    .unwrap();

    let rows = inbox_stats(pool).await.unwrap();

    let light = rows.iter().find(|r| r.frame_type == "light").unwrap();
    assert_eq!(light.image_count, 2, "light image_count");
    assert_eq!(light.master_count, 0, "light master_count");
    assert_eq!(light.folder_count, 1, "light folder_count");

    let dark = rows.iter().find(|r| r.frame_type == "dark").unwrap();
    assert_eq!(dark.image_count, 1, "dark image_count");
    assert_eq!(dark.master_count, 1, "dark master_count");
    assert_eq!(dark.folder_count, 2, "dark folder_count");
}
