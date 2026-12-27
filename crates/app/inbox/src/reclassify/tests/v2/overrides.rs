use super::*;

/// T081 (spec 041 FR-035–FR-040): `offset` and `temperatureC` overrides
/// must reach the grouping engine on re-split, not just get persisted to
/// `inbox_file_overrides`. Two dark files with identical header-derived
/// metadata but different `offset`/`temperatureC` overrides must land in
/// two distinct sub-items (Offset and SetTemp are both default dark
/// grouping dimensions — see `grouping::GroupingConfig::default_for`).
#[tokio::test]
async fn v2_offset_and_temperature_overrides_reach_grouping() {
    let db = test_db().await;
    setup_source_group(&db, "sg-offset-temp", "item-offset-temp").await;

    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-offset-temp".to_owned()),
            inbox_item_id: None,
            overrides: vec![
                InboxReclassifyFileOverride {
                    file_path: "inbox_folder/frame_001.fits".to_owned(),
                    properties: {
                        let mut m = std::collections::HashMap::new();
                        m.insert("frameType".to_owned(), serde_json::json!("dark").into());
                        m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                        m.insert("gain".to_owned(), serde_json::json!(100).into());
                        m.insert("offset".to_owned(), serde_json::json!(50).into());
                        m.insert("temperatureC".to_owned(), serde_json::json!(-10.0).into());
                        m
                    },
                },
                InboxReclassifyFileOverride {
                    file_path: "inbox_folder/frame_002.fits".to_owned(),
                    properties: {
                        let mut m = std::collections::HashMap::new();
                        m.insert("frameType".to_owned(), serde_json::json!("dark").into());
                        m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                        m.insert("gain".to_owned(), serde_json::json!(100).into());
                        m.insert("offset".to_owned(), serde_json::json!(500).into());
                        m.insert("temperatureC".to_owned(), serde_json::json!(-20.0).into());
                        m
                    },
                },
            ],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.needs_review_count, 0, "no needs-review files after full override");
    assert_eq!(
        resp.sub_items.len(),
        2,
        "offset/temperatureC overrides must split into two distinct sub-items: {:?}",
        resp.sub_items
    );
    let keys: std::collections::HashSet<_> =
        resp.sub_items.iter().map(|s| s.group_key.as_str()).collect();
    assert_eq!(
        keys.len(),
        2,
        "group_key must differ between the two offset/temperature overrides: {:?}",
        resp.sub_items
    );
    for si in &resp.sub_items {
        assert!(
            si.group_key.contains("offset=") && si.group_key.contains("set_temp="),
            "group_key must embed both offset and set_temp dimensions: {}",
            si.group_key
        );
    }
}

/// T068: unknown property key is rejected.
#[tokio::test]
async fn v2_unknown_property_key_rejected() {
    let db = test_db().await;
    setup_source_group(&db, "sg-unk", "item-unk").await;

    let err = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-unk".to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "inbox_folder/frame_001.fits".to_owned(),
                properties: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("notARealProperty".to_owned(), serde_json::json!("x").into());
                    m
                },
            }],
            bulk: vec![],
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::ValidationRequestEnvelopeInvalid);
    assert!(
        err.message.contains("notARealProperty"),
        "error message must name the bad key: {}",
        err.message
    );
}

/// T068: non-overridable property key (skyRotationDeg) is rejected.
#[tokio::test]
async fn v2_non_overridable_property_rejected() {
    let db = test_db().await;
    setup_source_group(&db, "sg-noo", "item-noo").await;

    let err = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-noo".to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "inbox_folder/frame_001.fits".to_owned(),
                properties: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("skyRotationDeg".to_owned(), serde_json::json!(45.0).into());
                    m
                },
            }],
            bulk: vec![],
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::ValidationRequestEnvelopeInvalid);
}

/// T068: lookup by inboxItemId resolves to the owning source group.
#[tokio::test]
async fn v2_lookup_by_inbox_item_id() {
    let db = test_db().await;
    setup_source_group(&db, "sg-lkup", "item-lkup").await;

    // Use inbox_item_id instead of source_group_id.
    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: None,
            inbox_item_id: Some("item-lkup".to_owned()),
            overrides: vec![],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    // The response must reference the owning source group.
    assert_eq!(resp.source_group_id, "sg-lkup");
}

/// T068: bulk with explicit file_paths applies only to named files.
#[tokio::test]
async fn v2_bulk_with_explicit_paths_applies_only_to_named_files() {
    let db = test_db().await;
    setup_source_group(&db, "sg-bexp", "item-bexp").await;

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-bexp".to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![InboxReclassifyBulk {
                property: "gain".to_owned(),
                value: serde_json::json!(100).into(),
                file_paths: Some(vec!["inbox_folder/frame_001.fits".to_owned()]),
            }],
        },
    )
    .await
    .unwrap();

    let overrides = inbox_repo::list_file_overrides_for_group(db.pool(), "sg-bexp").await.unwrap();
    let gain_overrides: Vec<_> = overrides.iter().filter(|o| o.property_key == "gain").collect();
    // Only frame_001.fits must have a gain override.
    assert_eq!(gain_overrides.len(), 1, "only the named file must have a gain override");
    assert_eq!(gain_overrides[0].relative_file_path, "inbox_folder/frame_001.fits");
}
