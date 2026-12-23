// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── reclassify_v2 tests (T068) ────────────────────────────────────────────

/// Set up a minimal source group with two evidence files (both unclassified).
/// Returns (source_group_id, item_id).
async fn setup_source_group(db: &Database, sg_id: &str, item_id: &str) -> (String, String) {
    // Insert source group
    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: sg_id,
            root_id: "root-1",
            relative_path: "inbox_folder",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("fits"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    // Insert inbox item linked to the source group
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, group_label, \
          frame_type, file_count, discovered_at, last_scanned_at, \
          content_signature, state, lane) \
         VALUES (?, 'root-1', 'inbox_folder', ?, '', NULL, NULL, 2, \
                 datetime('now'), datetime('now'), 'sig', 'pending_classification', 'fits')",
    )
    .bind(item_id)
    .bind(sg_id)
    .execute(db.pool())
    .await
    .unwrap();

    // Insert two evidence rows
    inbox_repo::insert_evidence(
        db.pool(),
        &InsertEvidence {
            id: &format!("{item_id}-ev-1"),
            inbox_item_id: item_id,
            relative_file_path: "inbox_folder/frame_001.fits",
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

    inbox_repo::insert_evidence(
        db.pool(),
        &InsertEvidence {
            id: &format!("{item_id}-ev-2"),
            inbox_item_id: item_id,
            relative_file_path: "inbox_folder/frame_002.fits",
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

    (sg_id.to_owned(), item_id.to_owned())
}

/// T068: set an arbitrary registry property (temperatureC) — persisted in
/// inbox_file_overrides and NOT written to any file bytes (index-only).
#[tokio::test]
async fn v2_arbitrary_property_persisted_in_overrides_table() {
    let db = test_db().await;
    setup_source_group(&db, "sg-arb", "item-arb").await;

    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-arb".to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "inbox_folder/frame_001.fits".to_owned(),
                properties: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("temperatureC".to_owned(), serde_json::json!(-10.0).into());
                    m.insert("gain".to_owned(), serde_json::json!("100").into());
                    m
                },
            }],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    // The source group is returned.
    assert_eq!(resp.source_group_id, "sg-arb");

    // Overrides must be recorded in inbox_file_overrides.
    let overrides = inbox_repo::list_file_overrides_for_group(db.pool(), "sg-arb").await.unwrap();
    let temp_ov = overrides.iter().find(|o| {
        o.property_key == "temperatureC" && o.relative_file_path == "inbox_folder/frame_001.fits"
    });
    assert!(temp_ov.is_some(), "temperatureC override must be persisted");
    // serde_json serialises -10.0 as "-10.0" via Display on Number.
    assert_eq!(temp_ov.unwrap().value, "-10.0");

    let gain_ov = overrides.iter().find(|o| {
        o.property_key == "gain" && o.relative_file_path == "inbox_folder/frame_001.fits"
    });
    assert!(gain_ov.is_some(), "gain override must be persisted");
    // String JSON values: the implementation stores the inner string (unwrapped from quotes).
    assert_eq!(gain_ov.unwrap().value, "100");
}

/// spec 041 FR-046: when `inbox_file_metadata` already carries a file's
/// identity (recorded by a prior classify), `reclassify_v2` must thread it
/// through to `set_file_override` instead of writing `None, None` — the
/// baseline required for staleness detection to have anything to compare
/// against at the next classify.
#[tokio::test]
async fn v2_generic_override_persists_known_file_identity() {
    let db = test_db().await;
    setup_source_group(&db, "sg-identity", "item-identity").await;

    inbox_repo::upsert_inbox_file_metadata(
        db.pool(),
        &persistence_inbox::repositories::inbox::UpsertFileMetadata {
            inbox_item_id: "item-identity",
            relative_file_path: "inbox_folder/frame_001.fits",
            file_size_bytes: Some(4_194_304),
            file_mtime: Some("2025-10-10T22:00:00Z"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-identity".to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "inbox_folder/frame_001.fits".to_owned(),
                properties: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("gain".to_owned(), serde_json::json!("100").into());
                    m
                },
            }],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    let overrides =
        inbox_repo::list_file_overrides_for_group(db.pool(), "sg-identity").await.unwrap();
    let gain_ov = overrides
        .iter()
        .find(|o| o.property_key == "gain" && o.relative_file_path == "inbox_folder/frame_001.fits")
        .unwrap();
    assert_eq!(gain_ov.file_size_bytes, Some(4_194_304), "identity must be threaded through");
    assert_eq!(gain_ov.file_mtime.as_deref(), Some("2025-10-10T22:00:00Z"));
}

/// T068: bulk set-all — apply one value across all files in the group when
/// file_paths is omitted.
#[tokio::test]
async fn v2_bulk_set_all_applies_to_every_file() {
    let db = test_db().await;
    setup_source_group(&db, "sg-bulk", "item-bulk").await;

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-bulk".to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![InboxReclassifyBulk {
                property: "gain".to_owned(),
                value: serde_json::json!(125).into(),
                file_paths: None, // all files
            }],
        },
    )
    .await
    .unwrap();

    let overrides = inbox_repo::list_file_overrides_for_group(db.pool(), "sg-bulk").await.unwrap();
    // Both files must have gain overrides.
    let gain_overrides: Vec<_> = overrides.iter().filter(|o| o.property_key == "gain").collect();
    assert_eq!(gain_overrides.len(), 2, "bulk set-all must apply to both files");
    for ov in &gain_overrides {
        assert_eq!(ov.value, "125", "gain value must be 125 for file {}", ov.relative_file_path);
    }
}

/// T068: frameType correction (the one exception to fill-missing-only) —
/// writes manual_override on the evidence row.
#[tokio::test]
async fn v2_frame_type_correction_writes_manual_override() {
    let db = test_db().await;
    setup_source_group(&db, "sg-ft", "item-ft").await;

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-ft".to_owned()),
            inbox_item_id: None,
            overrides: vec![
                InboxReclassifyFileOverride {
                    file_path: "inbox_folder/frame_001.fits".to_owned(),
                    properties: {
                        let mut m = std::collections::HashMap::new();
                        m.insert("frameType".to_owned(), serde_json::json!("dark").into());
                        // darks need exposure + gain to clear the R-14 mandatory gate
                        // (T070) — without them the file routes to needs-review.
                        m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                        m.insert("gain".to_owned(), serde_json::json!(100).into());
                        m
                    },
                },
                InboxReclassifyFileOverride {
                    file_path: "inbox_folder/frame_002.fits".to_owned(),
                    properties: {
                        let mut m = std::collections::HashMap::new();
                        m.insert("frameType".to_owned(), serde_json::json!("dark").into());
                        // darks need exposure + gain to clear the R-14 mandatory gate
                        // (T070) — without them the file routes to needs-review.
                        m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                        m.insert("gain".to_owned(), serde_json::json!(100).into());
                        m
                    },
                },
            ],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    // manual_override must be written on both evidence rows.
    let evidence = inbox_repo::list_evidence(db.pool(), "item-ft").await.unwrap();
    for ev in &evidence {
        assert_eq!(
            ev.manual_override.as_deref(),
            Some("dark"),
            "manual_override must be 'dark' for {}",
            ev.relative_file_path
        );
    }
}

/// T068: fill-missing-only — a property set via override is persisted; the
/// file bytes are never touched (index-only). No filesystem mutation test
/// is needed (we use in-memory DB only and there are no real files).
#[tokio::test]
async fn v2_fill_missing_only_index_not_file_bytes() {
    let db = test_db().await;
    setup_source_group(&db, "sg-fmo", "item-fmo").await;

    // Set exposureS via per-file override.
    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-fmo".to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "inbox_folder/frame_001.fits".to_owned(),
                properties: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                    m
                },
            }],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    // Override is in the overrides table — not in inbox_file_metadata
    // (metadata is only written by classify which reads real file headers).
    let overrides = inbox_repo::list_file_overrides_for_group(db.pool(), "sg-fmo").await.unwrap();
    let exp_ov = overrides.iter().find(|o| {
        o.property_key == "exposureS" && o.relative_file_path == "inbox_folder/frame_001.fits"
    });
    assert!(exp_ov.is_some(), "exposureS override must be in overrides table");
    // serde_json serialises 300.0 as "300.0" via Value::to_string().
    assert_eq!(exp_ov.unwrap().value, "300.0");

    // inbox_file_metadata row must NOT exist (no classify was run with real files).
    let metadata = inbox_repo::list_inbox_file_metadata(db.pool(), "item-fmo").await.unwrap();
    assert!(
        metadata.is_empty(),
        "inbox_file_metadata must be empty — reclassify does not write file bytes"
    );
}

/// T068: reclassify triggers re-split — after applying a frameType override
/// materialize_sub_items is called and the sub-items are re-materialized.
#[tokio::test]
async fn v2_reclassify_triggers_resplit_into_sub_items() {
    let db = test_db().await;
    setup_source_group(&db, "sg-split", "item-split").await;

    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: "/nonexistent-root".to_owned(),
            source_group_id: Some("sg-split".to_owned()),
            inbox_item_id: None,
            overrides: vec![
                InboxReclassifyFileOverride {
                    file_path: "inbox_folder/frame_001.fits".to_owned(),
                    properties: {
                        let mut m = std::collections::HashMap::new();
                        m.insert("frameType".to_owned(), serde_json::json!("dark").into());
                        // darks need exposure + gain to clear the R-14 mandatory gate
                        // (T070) — without them the file routes to needs-review.
                        m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                        m.insert("gain".to_owned(), serde_json::json!(100).into());
                        m
                    },
                },
                InboxReclassifyFileOverride {
                    file_path: "inbox_folder/frame_002.fits".to_owned(),
                    properties: {
                        let mut m = std::collections::HashMap::new();
                        m.insert("frameType".to_owned(), serde_json::json!("dark").into());
                        // darks need exposure + gain to clear the R-14 mandatory gate
                        // (T070) — without them the file routes to needs-review.
                        m.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
                        m.insert("gain".to_owned(), serde_json::json!(100).into());
                        m
                    },
                },
            ],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    // Both files are dark → should produce one sub-item with frame_type=dark.
    // (Grouping uses available metadata; with no extracted metadata all darks
    //  share the same unknown-dimension sentinel bucket = one group.)
    assert!(!resp.sub_items.is_empty(), "re-split must produce at least one sub-item");
    let dark_item = resp.sub_items.iter().find(|s| s.frame_type.as_deref() == Some("dark"));
    assert!(dark_item.is_some(), "must have a dark sub-item after re-split");
    assert_eq!(resp.needs_review_count, 0, "no needs-review files after full override");
}

/// Issue #755 CI fix (R-14): the real user flow doesn't stop at
/// `reclassify_v2`'s own response — the frontend immediately selects the
/// freshly materialized sub-item and calls `inbox.classify` on it AGAIN
/// (`useInboxClassification`, real `Real-UI` E2E
/// `inbox_ui_unclassified_gate_bulk_reclassify_unblocks_confirm`). That
/// second call must not silently re-derive from the on-disk header (which
/// still says the pre-override, unmapped IMAGETYP) and lose the override.
#[tokio::test]
#[allow(clippy::too_many_lines)] // real-pipeline regression test: scan/classify/reclassify/classify
async fn v2_reclassify_resplit_subitem_classify_stays_single_type() {
    let root = tempfile::tempdir().unwrap();
    // "Frame Unknown" is not a mapped IMAGETYP (classify.rs:
    // v1_normalization_table) — matches the real E2E fixture exactly, and
    // deliberately carries NO EXPTIME/EXPOSURE header (also matching the
    // E2E fixture, which only sets IMAGETYP/OBJECT/FILTER/DATE-OBS) so
    // this test also settles whether `exposureS` genuinely gates a light
    // frame out of the resolved bucket here.
    let fits_path = root.path().join("ambiguous_001.fits");
    {
        let mut data = vec![b' '; 2880];
        let cards = ["IMAGETYP= 'Frame Unknown'", "OBJECT  = 'M42'", "FILTER  = 'Ha'"];
        for (i, c) in cards.iter().enumerate() {
            let card = format!("{c:<80}");
            data[i * 80..i * 80 + 80].copy_from_slice(card.as_bytes());
        }
        data[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
        std::fs::write(&fits_path, &data).unwrap();
    }

    let db = test_db().await;
    let sg_id = "sg-persist";
    let placeholder_id = "item-persist-ph";

    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: sg_id,
            root_id: "root-1",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("fits"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, group_label, \
          frame_type, file_count, discovered_at, last_scanned_at, \
          content_signature, state, lane) \
         VALUES (?, 'root-1', '', ?, '', NULL, NULL, 1, \
                 datetime('now'), datetime('now'), 'sig', 'pending_classification', 'fits')",
    )
    .bind(placeholder_id)
    .bind(sg_id)
    .execute(db.pool())
    .await
    .unwrap();

    // Real classify (not a hand-rolled evidence fixture) so evidence +
    // per-file metadata + the initial needs-review sub-item all come from
    // the SAME real pipeline the E2E journey drives.
    let first = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: placeholder_id.to_owned(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(first.classification_type, "unclassified");

    // Bulk reclassify: frameType -> light AND exposureS, exactly what the
    // bulk-apply UI sends once the generic bulk-property editor (issue
    // #755/R-13) also fills the exposure field — `exposureS` is a hard
    // mandatory key for light frames alongside target/filter (spec 041
    // R-14/FR-047), and the fixture's header carries no EXPTIME.
    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg_id.to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![
                InboxReclassifyBulk {
                    property: "frameType".to_owned(),
                    value: serde_json::json!("light").into(),
                    file_paths: None,
                },
                InboxReclassifyBulk {
                    property: "exposureS".to_owned(),
                    value: serde_json::json!(300.0).into(),
                    file_paths: None,
                },
            ],
        },
    )
    .await
    .unwrap();

    let light_item = resp.sub_items.iter().find(|s| s.frame_type.as_deref() == Some("light"));
    assert!(
        light_item.is_some(),
        "expected a resolved 'light' sub-item after the frameType override: {:?}",
        resp.sub_items
    );
    let light_item = light_item.unwrap();
    assert!(
        light_item.missing_mandatory.is_empty(),
        "resolved sub-item must report no missing mandatory attrs: {light_item:?}"
    );

    // The real regression: select the post-split sub-item and classify it
    // again, exactly like `useInboxClassification` does after the
    // frontend's post-split selection handoff.
    let second = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: light_item.inbox_item_id.clone(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        second.classification_type, "single_type",
        "re-selecting the post-split sub-item must stay single_type, not regress to \
         unclassified by silently re-deriving from the raw on-disk header"
    );
    assert_eq!(second.frame_type, Some("light".to_owned()));
}

/// #854 CI race: a concurrent `classify` wipes and re-inserts evidence
/// rows, losing the `manual_override` a racing `reclassify_v2` just wrote
/// (the group-keyed exposureS survived while frameType vanished in the
/// CI failure dump). The durable group-keyed 'frameType' override must
/// make ANY later classify converge back to the user's reclassify state —
/// even a force-rescan that rebuilds evidence from raw headers after the
/// evidence-row override was destroyed.
#[tokio::test]
#[allow(clippy::too_many_lines)] // real-pipeline regression test: scan/classify/reclassify/rescan
async fn classify_converges_to_durable_frame_type_after_manual_override_lost() {
    let root = tempfile::tempdir().unwrap();
    // Unmapped IMAGETYP + no EXPTIME — the real E2E fixture shape.
    let fits_path = root.path().join("ambiguous_001.fits");
    {
        let mut data = vec![b' '; 2880];
        let cards = ["IMAGETYP= 'Frame Unknown'", "OBJECT  = 'M42'", "FILTER  = 'Ha'"];
        for (i, c) in cards.iter().enumerate() {
            let card = format!("{c:<80}");
            data[i * 80..i * 80 + 80].copy_from_slice(card.as_bytes());
        }
        data[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
        std::fs::write(&fits_path, &data).unwrap();
    }

    let db = test_db().await;
    let sg_id = "sg-durable-ft";
    let placeholder_id = "item-durable-ft";

    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: sg_id,
            root_id: "root-1",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("fits"),
            file_count: 1,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, group_label, \
          frame_type, file_count, discovered_at, last_scanned_at, \
          content_signature, state, lane) \
         VALUES (?, 'root-1', '', ?, '', NULL, NULL, 1, \
                 datetime('now'), datetime('now'), 'sig', 'pending_classification', 'fits')",
    )
    .bind(placeholder_id)
    .bind(sg_id)
    .execute(db.pool())
    .await
    .unwrap();

    let first = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: placeholder_id.to_owned(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(first.classification_type, "unclassified");

    // User bulk-reclassifies: frameType light + exposureS 300.
    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg_id.to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![
                InboxReclassifyBulk {
                    property: "frameType".to_owned(),
                    value: serde_json::json!("light").into(),
                    file_paths: None,
                },
                InboxReclassifyBulk {
                    property: "exposureS".to_owned(),
                    value: serde_json::json!(300.0).into(),
                    file_paths: None,
                },
            ],
        },
    )
    .await
    .unwrap();
    let light = resp
        .sub_items
        .iter()
        .find(|s| s.frame_type.as_deref() == Some("light"))
        .expect("re-split must produce a light sub-item")
        .clone();

    // Simulate the racing classify's damage: the evidence-row
    // manual_override is destroyed (wipe + re-insert with the raw header
    // values re-applied from an EMPTY pre-write snapshot).
    sqlx::query("UPDATE inbox_classification_evidence SET manual_override = NULL")
        .execute(db.pool())
        .await
        .unwrap();

    // A full force-rescan re-derives from the raw on-disk header (still
    // the unmapped 'Frame Unknown'); the durable group-keyed frameType
    // override must bring the file back to a resolved light state.
    let after = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: light.inbox_item_id.clone(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        after.classification_type, "single_type",
        "classify must converge to the durable frameType override, not revert to \
         unclassified after the evidence-row manual_override is lost"
    );
    assert_eq!(after.frame_type, Some("light".to_owned()));
    assert!(
        after.unclassified_files.is_empty(),
        "no needs-review files once the durable overrides are layered: {:?}",
        after.unclassified_files
    );
}

/// Real-UI E2E `inbox_ui_unclassified_gate_bulk_reclassify_unblocks_confirm`
/// regression: the user's FIRST bulk apply sets ONLY frameType=light (the
/// generic bulk editor's exposure field is left blank). A light frame is
/// missing its mandatory `exposureS` (the fixture header carries no
/// EXPTIME), so that first reclassify correctly re-splits the group into a
/// NEEDS-REVIEW sub-item. The user then supplies the exposure and applies
/// AGAIN — this SECOND reclassify_v2 must resolve the group to a `light`
/// sub-item so Confirm can enable. The single-call happy-path tests never
/// exercise a reclassify whose input is the DB state a PRIOR reclassify's
/// re-split left behind, which is where `materialize_sub_items`' swallowed
/// write errors surfaced as an empty `sub_items` (Confirm stuck disabled).
#[tokio::test]
#[allow(clippy::too_many_lines)] // real-pipeline regression test: scan/classify/reclassify×2
async fn v2_second_reclassify_after_needs_review_resplit_resolves_single_type() {
    let root = tempfile::tempdir().unwrap();
    // Unmapped IMAGETYP + no EXPTIME — the real E2E fixture shape.
    let fits_path = root.path().join("ambiguous_001.fits");
    {
        let mut data = vec![b' '; 2880];
        let cards = ["IMAGETYP= 'Frame Unknown'", "OBJECT  = 'M42'", "FILTER  = 'Ha'"];
        for (i, c) in cards.iter().enumerate() {
            let card = format!("{c:<80}");
            data[i * 80..i * 80 + 80].copy_from_slice(card.as_bytes());
        }
        data[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
        std::fs::write(&fits_path, &data).unwrap();
    }

    let db = test_db().await;
    let sg_id = "sg-two-apply";
    let placeholder_id = "item-two-apply";

    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: sg_id,
            root_id: "root-1",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("fits"),
            file_count: 1,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, group_label, \
          frame_type, file_count, discovered_at, last_scanned_at, \
          content_signature, state, lane) \
         VALUES (?, 'root-1', '', ?, '', NULL, NULL, 1, \
                 datetime('now'), datetime('now'), 'sig', 'pending_classification', 'fits')",
    )
    .bind(placeholder_id)
    .bind(sg_id)
    .execute(db.pool())
    .await
    .unwrap();

    let first = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: placeholder_id.to_owned(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(first.classification_type, "unclassified");

    // Apply #1 — ONLY frameType=light. Light is missing its mandatory
    // exposureS, so this correctly routes to a needs-review sub-item.
    let apply1 = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg_id.to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![InboxReclassifyBulk {
                property: "frameType".to_owned(),
                value: serde_json::json!("light").into(),
                file_paths: None,
            }],
        },
    )
    .await
    .unwrap();
    assert_eq!(
        apply1.needs_review_count, 1,
        "light without exposureS must be needs-review after apply #1: {apply1:?}"
    );

    // Apply #2 — frameType=light + exposureS=300. Mandatory now satisfied;
    // the group must resolve to a single `light` sub-item.
    let apply2 = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg_id.to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![
                InboxReclassifyBulk {
                    property: "frameType".to_owned(),
                    value: serde_json::json!("light").into(),
                    file_paths: None,
                },
                InboxReclassifyBulk {
                    property: "exposureS".to_owned(),
                    value: serde_json::json!(300.0).into(),
                    file_paths: None,
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(
        apply2.needs_review_count, 0,
        "apply #2 supplies exposureS, so nothing is needs-review: {apply2:?}"
    );
    let light = apply2.sub_items.iter().find(|s| s.frame_type.as_deref() == Some("light"));
    assert!(
        light.is_some(),
        "apply #2 must resolve the group to a light sub-item (Confirm gate): {:?}",
        apply2.sub_items
    );
    assert!(
        light.unwrap().missing_mandatory.is_empty(),
        "resolved light sub-item must report no missing mandatory attrs: {light:?}"
    );
}

/// Real-UI E2E `inbox_ui_unclassified_gate_bulk_reclassify_unblocks_confirm`
/// faithful backend replay: the E2E does ONE bulk apply carrying BOTH
/// frameType=light AND exposureS=300 (two bulk entries, both filePaths:None),
/// identified by `inboxItemId` = the folder PLACEHOLDER (group_key=''),
/// after a real `classify()` left it unclassified. The failing CI dump shows
/// this returns `subItems:[] / needsReviewCount:0` — no light sub-item is
/// materialized, so Confirm never enables. This replays that exact shape.
#[tokio::test]
#[allow(clippy::too_many_lines)] // real-pipeline regression test: scan/classify/reclassify/refetch
async fn v2_single_combined_apply_on_placeholder_resolves_single_type() {
    let root = tempfile::tempdir().unwrap();
    let fits_path = root.path().join("ambiguous_001.fits");
    {
        let mut data = vec![b' '; 2880];
        let cards = ["IMAGETYP= 'Frame Unknown'", "OBJECT  = 'M42'", "FILTER  = 'Ha'"];
        for (i, c) in cards.iter().enumerate() {
            let card = format!("{c:<80}");
            data[i * 80..i * 80 + 80].copy_from_slice(card.as_bytes());
        }
        data[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
        std::fs::write(&fits_path, &data).unwrap();
    }

    let db = test_db().await;
    let sg_id = "sg-combined";
    let placeholder_id = "item-combined";

    // The source group carries the MOVE-vs-catalogue lane an unorganized
    // root gets at scan time ('move'), NOT the fits/video lane inbox_items
    // requires. reclassify_v2 must not propagate this into the sub-item
    // upsert (issue #854 — 'move' fails CHECK(lane IN ('fits','video')),
    // silently dropping the resolved sub-item so Confirm never re-enables).
    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: sg_id,
            root_id: "root-1",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, group_label, \
          frame_type, file_count, discovered_at, last_scanned_at, \
          content_signature, state, lane) \
         VALUES (?, 'root-1', '', ?, '', NULL, NULL, 1, \
                 datetime('now'), datetime('now'), 'sig', 'pending_classification', 'fits')",
    )
    .bind(placeholder_id)
    .bind(sg_id)
    .execute(db.pool())
    .await
    .unwrap();

    let first = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: placeholder_id.to_owned(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(first.classification_type, "unclassified");

    // ONE apply, both properties, identified by inbox_item_id — the exact
    // E2E shape.
    let apply = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: None,
            inbox_item_id: Some(placeholder_id.to_owned()),
            overrides: vec![],
            bulk: vec![
                InboxReclassifyBulk {
                    property: "frameType".to_owned(),
                    value: serde_json::json!("light").into(),
                    file_paths: None,
                },
                InboxReclassifyBulk {
                    property: "exposureS".to_owned(),
                    value: serde_json::json!(300.0).into(),
                    file_paths: None,
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(apply.needs_review_count, 0, "first apply must resolve: {apply:?}");
    assert!(
        apply.sub_items.iter().any(|s| s.frame_type.as_deref() == Some("light")),
        "first apply must resolve to a light sub-item: {:?}",
        apply.sub_items
    );

    // The frontend refetches the placeholder's classification after the
    // apply (store.ts invalidates the classify query). This re-runs
    // `materialize_sub_items` for the (now light) group, which is the
    // re-materialization that used to seed the discarded ON-CONFLICT id
    // and strand the real sub-item without evidence (issue #854).
    let _ = crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: placeholder_id.to_owned(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: true,
        },
    )
    .await;

    // Second apply — same overrides, still identified by the PLACEHOLDER id,
    // now against the materialized light-sub-item state. This is what the
    // E2E's UI-apply-then-refetch/retry actually exercises.
    let apply2 = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: None,
            inbox_item_id: Some(placeholder_id.to_owned()),
            overrides: vec![],
            bulk: vec![
                InboxReclassifyBulk {
                    property: "frameType".to_owned(),
                    value: serde_json::json!("light").into(),
                    file_paths: None,
                },
                InboxReclassifyBulk {
                    property: "exposureS".to_owned(),
                    value: serde_json::json!(300.0).into(),
                    file_paths: None,
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(apply2.needs_review_count, 0, "second apply must stay resolved: {apply2:?}");
    let light = apply2.sub_items.iter().find(|s| s.frame_type.as_deref() == Some("light"));
    assert!(
        light.is_some(),
        "second apply must still resolve to a light sub-item: {:?}",
        apply2.sub_items
    );
}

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
