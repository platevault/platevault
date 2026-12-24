// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// The source group `set_overrides` creates for `item-root` below.
#[cfg(unix)]
const LEGACY_GROUP: &str = "sg-auto-item-root";

/// A classification cached before bd astro-plan-3pvvc stored the file
/// `a\b.fits` as `a/b.fits`, and the user set overrides on that row: the
/// evidence-row ones (frame type, filter, exposure, binning) and the
/// property ones in `inbox_file_overrides` (target, gain, offset,
/// temperature, durable frame type), with the file's identity. The nested
/// `a/b.fits` has a different size, so reading its identity for a
/// staleness check would mark the untouched file's overrides stale.
/// Returns the database after the next classify, which recomputes the
/// root item.
#[cfg(unix)]
async fn reclassify_overrides_stored_under_old_text(root: &Path) -> Database {
    use persistence_inbox::repositories::inbox as inbox_repo;

    let nested_dir = root.join("a");
    std::fs::create_dir_all(&nested_dir).unwrap();
    write_fits_with_imagetyp(root, "a\\b.fits", "Light Frame");
    write_fits_with_imagetyp(&nested_dir, "b.fits", "Dark Frame");
    std::fs::OpenOptions::new()
        .append(true)
        .open(nested_dir.join("b.fits"))
        .unwrap()
        .write_all(b"a longer file")
        .unwrap();

    let db = test_db().await;
    let pool = db.pool();
    repo::insert_inbox_item(
        pool,
        &InsertInboxItem {
            id: "item-root",
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();
    let classify_root = || {
        classify(
            pool,
            ClassifyRequest {
                inbox_item_id: "item-root".to_owned(),
                root_absolute_path: root.to_owned(),
                force_rescan: false,
            },
        )
    };
    classify_root().await.unwrap();

    // Store the evidence and metadata rows the way the old producer did,
    // then set overrides on the old row.
    for table in ["inbox_classification_evidence", "inbox_file_metadata"] {
        // AssertSqlSafe: `table` comes from the fixed list above.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET relative_file_path = 'a/b.fits' \
             WHERE inbox_item_id = 'item-root'"
        )))
        .execute(pool)
        .await
        .unwrap();
    }
    inbox_repo::set_overrides(
        pool,
        "item-root",
        "a/b.fits",
        Some("dark"),
        Some("Ha"),
        Some(120.0),
        Some("2x2"),
    )
    .await
    .unwrap();
    let real = std::fs::metadata(root.join("a\\b.fits")).unwrap();
    let size = i64::try_from(real.len()).ok();
    let mtime = time::OffsetDateTime::from(real.modified().unwrap()).format(&Rfc3339).unwrap();
    for (key, value) in [
        ("target", "M 42"),
        ("gain", "100"),
        ("offset", "50"),
        ("temperatureC", "-10"),
        ("frameType", "dark"),
    ] {
        inbox_repo::set_file_override(
            pool,
            LEGACY_GROUP,
            "a/b.fits",
            key,
            value,
            size,
            Some(&mtime),
        )
        .await
        .unwrap();
    }

    classify_root().await.unwrap();
    db
}

/// The recompute keys the evidence by the file's own text, and the
/// evidence-row overrides must follow it there instead of being dropped
/// with the old row.
#[cfg(unix)]
#[tokio::test]
async fn overrides_on_a_row_stored_under_the_old_backslash_text_follow_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let db = reclassify_overrides_stored_under_old_text(tmp.path()).await;

    let rows = inbox_repo::list_evidence(db.pool(), "item-root").await.unwrap();
    let [row] = rows.as_slice() else { panic!("one evidence row, got {rows:?}") };
    assert_eq!(row.relative_file_path, "a\\b.fits");
    assert_eq!(
        (
            row.manual_override.as_deref(),
            row.override_filter.as_deref(),
            row.override_exposure_s,
            row.override_binning.as_deref()
        ),
        (Some("dark"), Some("Ha"), Some(120.0), Some("2x2")),
        "the overrides follow the file they were set on"
    );
    assert_eq!(row.override_stale, 0, "the file the overrides name did not change");
}

/// Every property override in `inbox_file_overrides` stored under the old
/// text moves to the file's own text, and the untouched file's overrides
/// stay fresh.
#[cfg(unix)]
#[tokio::test]
async fn property_overrides_stored_under_the_old_backslash_text_follow_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let db = reclassify_overrides_stored_under_old_text(tmp.path()).await;

    let file_overrides: Vec<(String, String, String, i64)> =
        inbox_repo::list_file_overrides_for_group(db.pool(), LEGACY_GROUP)
            .await
            .unwrap()
            .into_iter()
            .map(|o| (o.relative_file_path, o.property_key, o.value, o.override_stale))
            .collect();
    let moved =
        |key: &str, value: &str| ("a\\b.fits".to_owned(), key.to_owned(), value.to_owned(), 0);
    assert_eq!(
        file_overrides,
        [
            moved("binning", "2x2"),
            moved("exposureS", "120"),
            moved("filter", "Ha"),
            moved("frameType", "dark"),
            moved("gain", "100"),
            moved("offset", "50"),
            moved("target", "M 42"),
            moved("temperatureC", "-10"),
        ],
        "every property override moves to the file's own text and stays fresh"
    );
}

/// `file_for_stored_text` names the file whose wire text is the stored text,
/// or else the one file whose old text it is. When several files have
/// that old text, it names none.
#[test]
fn file_for_stored_text_maps_old_text_to_exactly_one_file() {
    let files = [
        ("p/x.fits".to_owned(), Path::new("/r/p/x.fits")),
        ("p/a\\b.fits".to_owned(), Path::new("/r/p/a\\b.fits")),
        ("q\\r/s.fits".to_owned(), Path::new("/r/q\\r/s.fits")),
        ("q/r\\s.fits".to_owned(), Path::new("/r/q/r\\s.fits")),
    ];
    let text = |stored: &str| file_for_stored_text(stored, &files).map(|(text, _)| text.as_str());
    assert_eq!(text("p/x.fits"), Some("p/x.fits"));
    assert_eq!(text("p/a\\b.fits"), Some("p/a\\b.fits"));
    assert_eq!(text("p/a/b.fits"), Some("p/a\\b.fits"));
    assert_eq!(text("q/r/s.fits"), None, "two files have this old text");
    assert_eq!(text("p/y.fits"), None);
}

/// spec 041 FR-046: a generic `inbox_file_overrides` entry (set via
/// `set_file_override`, the reclassify_v2/cone_search path — not the
/// legacy `set_overrides` evidence columns exercised above) must be
/// flagged `override_stale` once classify observes the file's on-disk
/// identity has drifted from what was recorded when the override was set.
#[tokio::test]
async fn classify_marks_generic_file_override_stale_on_changed_file() {
    use persistence_inbox::repositories::inbox as inbox_repo;
    use std::io::Write;

    let tmp = tempfile::tempdir().unwrap();
    let file_path = tmp.path().join("light_001.fits");
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-fovr-stale", "item-fovr-stale", "root-fovr", "").await;

    // First classify records the file's identity in inbox_file_metadata.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-fovr-stale".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let identity =
        inbox_repo::list_inbox_file_metadata(db.pool(), "item-fovr-stale").await.unwrap();
    let (size, mtime) = identity
        .iter()
        .find(|m| m.relative_file_path == "light_001.fits")
        .map(|m| (m.file_size_bytes, m.file_mtime.clone()))
        .expect("identity recorded by first classify");

    // Set a generic override carrying that identity (mirrors what
    // reclassify_v2/cone_search now do).
    inbox_repo::set_file_override(
        db.pool(),
        "sg-fovr-stale",
        "light_001.fits",
        "gain",
        "100",
        size,
        mtime.as_deref(),
    )
    .await
    .unwrap();

    let before =
        inbox_repo::list_file_overrides_for_group(db.pool(), "sg-fovr-stale").await.unwrap();
    assert_eq!(before[0].override_stale, 0, "override freshly set, not yet stale");

    // Mutate the file so its size changes.
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&file_path).unwrap();
        f.write_all(b"extra bytes that change size").unwrap();
    }

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-fovr-stale".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let after =
        inbox_repo::list_file_overrides_for_group(db.pool(), "sg-fovr-stale").await.unwrap();
    let ov = after.iter().find(|o| o.relative_file_path == "light_001.fits").unwrap();
    assert_eq!(ov.override_stale, 1, "override_stale must be 1 after file size changed");
    assert_eq!(ov.value, "100", "override value must survive being marked stale");
}

// ── T066: sub-item materialization tests ─────────────────────────────────

#[tokio::test]
async fn t066_single_type_folder_produces_one_sub_item() {
    // A folder with only light frames → one single-type sub-item.
    // T070: lights need OBJECT+FILTER+EXPTIME to pass the mandatory-attr gate.
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    write_fits_full(
        tmp.path(),
        "light_002.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t066-single", "item-t066-single", "root-sg1", "").await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t066-single".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    // Exactly one classified sub-item in the source group.
    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-single").await.unwrap();
    assert_eq!(sub_items.len(), 1, "single-type folder must produce exactly one sub-item");
    let si = &sub_items[0];
    assert_eq!(si.frame_type.as_deref(), Some("light"), "sub-item frame_type must be 'light'");
    assert!(si.group_key.starts_with("type=light"), "group_key must start with type=light");
    assert!(si.content_signature.is_some(), "sub-item must have a content_signature");
    assert_eq!(si.file_count, 2, "sub-item file_count must match files in the group");

    // Source group child_count updated.
    let sg = q_inbox::get_source_group_by_id(db.pool(), "sg-t066-single").await.unwrap().unwrap();
    assert_eq!(sg.child_count, 1, "source group child_count must be 1");
}

/// Spec 058 T031 / FR-003 / SC-002: a folder with N distinct groups yields
/// exactly N items **and no aggregate**.
///
/// The existing `t066_*` tests pin the N half, but they were written while
/// the folder placeholder still existed — they counted sub-items beside an
/// aggregate rather than instead of one. This asserts both halves together,
/// through the post-FR-015 entry point: a bare source group with no item
/// row, classified via `classify_source_group`.
///
/// The no-aggregate half is asserted by comparing the UNFILTERED item count
/// for the group against the sub-item count. `list_inbox_sub_items` filters
/// `group_key != ''` in SQL, so asserting "no returned row has an empty
/// group_key" against it would be vacuous — it cannot return one. Only the
/// unfiltered `list_item_ids_for_source_group` can observe a resurrected
/// parent, so the two counts must agree.
#[tokio::test]
async fn t031_two_frame_types_yield_two_items_and_no_aggregate() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "dark.fits", "Dark Frame");

    let db = test_db().await;
    inbox_repo::upsert_inbox_source_group(
        db.pool(),
        &inbox_repo::UpsertSourceGroup {
            id: "sg-t031",
            root_id: "root-t031",
            relative_path: "",
            content_signature: Some("sig-t031"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 2,
        },
    )
    .await
    .unwrap();

    // No inbox_items row exists — the post-FR-015 shape scan now produces.
    let resp = classify_source_group(db.pool(), "sg-t031", tmp.path()).await.unwrap();
    assert_eq!(
        resp.materialized_sub_item_count, 2,
        "a folder holding lights and darks must materialize exactly two items"
    );

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t031").await.unwrap();
    assert_eq!(sub_items.len(), 2, "expected exactly two sub-items for this source group");

    let all_items = inbox_repo::list_item_ids_for_source_group(db.pool(), "sg-t031").await.unwrap();
    assert_eq!(
        all_items.len(),
        sub_items.len(),
        "every inbox_items row for this group must BE one of its sub-items; \
         a surplus row is an aggregate (group_key = ''), which FR-003 forbids"
    );
}

#[tokio::test]
async fn t066_mixed_folder_produces_n_sub_items() {
    // A folder with lights + darks → two single-type sub-items.
    // T070: lights need OBJECT+FILTER+EXPTIME; darks need EXPTIME+GAIN.
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_ha.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    write_fits_full(tmp.path(), "dark_1.fits", "Dark Frame", None, None, Some(300.0), Some("100"));
    write_fits_full(tmp.path(), "dark_2.fits", "Dark Frame", None, None, Some(300.0), Some("100"));

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t066-mixed", "item-t066-mixed", "root-sg2", "").await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t066-mixed".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-mixed").await.unwrap();
    assert_eq!(sub_items.len(), 2, "mixed folder must produce one sub-item per frame type");

    let types: Vec<_> = sub_items.iter().filter_map(|s| s.frame_type.as_deref()).collect();
    assert!(types.contains(&"light"), "must have a light sub-item");
    assert!(types.contains(&"dark"), "must have a dark sub-item");

    // Each sub-item has its own group_key and content_signature.
    let keys: std::collections::HashSet<_> =
        sub_items.iter().map(|s| s.group_key.as_str()).collect();
    assert_eq!(keys.len(), 2, "each sub-item must have a distinct group_key");

    for si in &sub_items {
        assert!(si.content_signature.is_some(), "each sub-item must have a content_signature");
        // file_count per group (1 light, 2 darks).
        if si.frame_type.as_deref() == Some("light") {
            assert_eq!(si.file_count, 1);
        } else {
            assert_eq!(si.file_count, 2);
        }
    }

    // Source group child_count updated.
    let sg = q_inbox::get_source_group_by_id(db.pool(), "sg-t066-mixed").await.unwrap().unwrap();
    assert_eq!(sg.child_count, 2, "source group child_count must be 2");
}

#[tokio::test]
async fn t066_rescan_determinism() {
    // Classifying unchanged content twice must produce identical group keys
    // and no duplicated sub-items (FR-042).
    // T070: lights need OBJECT+FILTER+EXPTIME; darks need EXPTIME+GAIN.
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    write_fits_full(
        tmp.path(),
        "dark_001.fits",
        "Dark Frame",
        None,
        None,
        Some(300.0),
        Some("100"),
    );

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t066-determ", "item-t066-determ", "root-sg3", "").await;

    // First classify.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t066-determ".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let items_first = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-determ").await.unwrap();
    let keys_first: Vec<String> = items_first.iter().map(|i| i.group_key.clone()).collect();
    let sigs_first: Vec<Option<String>> =
        items_first.iter().map(|i| i.content_signature.clone()).collect();

    // Second classify (force_rescan = true on unchanged content).
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t066-determ".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let items_second = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-determ").await.unwrap();
    let keys_second: Vec<String> = items_second.iter().map(|i| i.group_key.clone()).collect();
    let sigs_second: Vec<Option<String>> =
        items_second.iter().map(|i| i.content_signature.clone()).collect();

    // Same group_keys.
    assert_eq!(
        keys_first, keys_second,
        "rescan of unchanged content must produce identical group_keys (FR-042)"
    );
    // Same signatures.
    assert_eq!(
        sigs_first, sigs_second,
        "rescan of unchanged content must produce identical content_signatures (FR-042)"
    );
    // No duplicates — still exactly 2 sub-items.
    assert_eq!(items_second.len(), 2, "rescan must not create duplicate sub-items");
}

#[tokio::test]
async fn t066_unclassifiable_file_goes_to_sentinel_bucket() {
    // A file with no IMAGETYP → one needs-review sub-item (spec 058 FR-028).
    let tmp = tempfile::tempdir().unwrap();
    // No IMAGETYP card.
    let path = tmp.path().join("mystery.fits");
    let mut data = vec![b' '; 2880];
    data[0..3].copy_from_slice(b"END");
    std::fs::write(&path, &data).unwrap();

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t066-sentinel", "item-t066-sentinel", "root-sg4", "")
        .await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t066-sentinel".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t066-sentinel").await.unwrap();
    assert_eq!(sub_items.len(), 1, "unclassifiable file must produce one needs-review sub-item");
    let si = &sub_items[0];
    assert_eq!(si.needs_review, 1, "unclassifiable file must be flagged needs_review");
    assert_eq!(
        si.group_key, GROUP_KEY_TYPE_UNKNOWN,
        "a file with no determinable frame type keys on the undetermined-type identity"
    );
    assert!(si.frame_type.is_none(), "needs-review sub-item must have no frame_type");
}
