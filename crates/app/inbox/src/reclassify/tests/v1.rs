// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Spec 058 T052 (phase 6b, FR-014): a needs-review item resolved into TWO
/// frame types yields exactly two siblings, each carrying its own frame
/// type, with no `mixed` item and no orphaned original row.
///
/// This is the real user flow: classify a folder whose headers are
/// unreadable (one needs-review item), then supply per-file frame types
/// AND the mandatory attributes each type requires, exactly as the
/// "Apply manual overrides" button does. `reclassify_v2` re-derives the
/// groups and reuses `materialize_sub_items` — no bespoke split path, which
/// is what T050 asks for.
///
/// The mandatory attributes are load-bearing, not fixture noise.
/// `materialize_sub_items` suppresses `frame_type` while a group is still
/// needs-review (`classify.rs`), so supplying frame types alone yields two
/// siblings that both carry `frame_type: None` and `needs_review: 1`. That
/// is correct — a light frame without OBJECT/FILTER/EXPTIME is genuinely
/// unresolved — but it means a test that omits them would assert a weaker
/// property than T050 states.
#[tokio::test]
async fn t052_needs_review_resolved_into_two_types_yields_two_siblings() {
    use contracts_core::inbox::{InboxReclassifyFileOverride, InboxReclassifyV2Request};

    let db = test_db().await;
    let root = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&root.path().join("a.fits"), "M42", 0);
    write_ambiguous_fits(&root.path().join("b.fits"), "M42", 1);

    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: "sg-t052",
            root_id: "root-t052",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 2,
        },
    )
    .await
    .unwrap();

    crate::classify::classify_source_group(db.pool(), "sg-t052", root.path()).await.unwrap();

    let before = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t052").await.unwrap();
    assert_eq!(before.len(), 1, "unreadable headers must land as ONE needs-review item");
    assert_eq!(before[0].needs_review, 1, "the pre-resolve item must be needs-review");

    let mut light = std::collections::HashMap::new();
    light.insert("frameType".to_owned(), serde_json::json!("light").into());
    light.insert("filter".to_owned(), serde_json::json!("Ha").into());
    light.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
    light.insert("target".to_owned(), serde_json::json!("M42").into());
    let mut dark = std::collections::HashMap::new();
    dark.insert("frameType".to_owned(), serde_json::json!("dark").into());
    dark.insert("exposureS".to_owned(), serde_json::json!(300.0).into());
    dark.insert("gain".to_owned(), serde_json::json!("100").into());

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some("sg-t052".to_owned()),
            inbox_item_id: None,
            overrides: vec![
                InboxReclassifyFileOverride { file_path: "a.fits".to_owned(), properties: light },
                InboxReclassifyFileOverride { file_path: "b.fits".to_owned(), properties: dark },
            ],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    let after = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t052").await.unwrap();
    assert_eq!(after.len(), 2, "two frame types must yield exactly two siblings");

    let mut types: Vec<String> = after.iter().filter_map(|r| r.frame_type.clone()).collect();
    types.sort();
    assert_eq!(
        types,
        vec!["dark".to_owned(), "light".to_owned()],
        "each sibling must carry its OWN frame type, not inherit one or none"
    );
    assert!(
        after.iter().all(|r| r.needs_review == 0),
        "with every mandatory attribute supplied, neither sibling stays needs-review"
    );

    // No orphaned original: every row for this group IS one of the two
    // siblings, so the pre-resolve needs-review item is gone rather than
    // lingering beside them.
    let all = inbox_repo::list_item_ids_for_source_group(db.pool(), "sg-t052").await.unwrap();
    assert_eq!(
        all.len(),
        2,
        "the pre-resolve item must be replaced by its siblings, not left orphaned alongside them"
    );
}

/// The BULK override path must clear the confirm gate, not just the
/// per-file path (T051).
///
/// The Inbox UI's "Apply manual overrides" sends `bulk` entries when the
/// user sets a frame type for the whole selection — which is what the L3
/// journey `inbox_ui_unclassified_gate_bulk_reclassify_unblocks_confirm`
/// drives. `t052_...` above covers the per-file `overrides` path only, so
/// a bulk-specific regression can hide behind it.
///
/// Asserts the property the UI actually gates on: after the bulk apply,
/// `get_inbox_item_metadata` for the resulting item reports NO missing
/// path attributes. Asserting on `frame_type` alone would not catch the
/// case where the item resolves but the durable override never reaches
/// the file metadata read that `canConfirm` consults.
#[tokio::test]
async fn t051_bulk_override_clears_missing_path_attributes() {
    use contracts_core::inbox::{InboxReclassifyBulk, InboxReclassifyV2Request};

    let db = test_db().await;
    let root = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&root.path().join("ambiguous_001.fits"), "M42", 0);

    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: "sg-t051",
            root_id: "root-t051",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    crate::classify::classify_source_group(db.pool(), "sg-t051", root.path()).await.unwrap();

    let bulk_of = |property: &str, value: serde_json::Value| InboxReclassifyBulk {
        property: property.to_owned(),
        value: value.into(),
        // The UI's `handleBulkApply` always sends the SELECTED file paths,
        // never the all-files form — so the scoped form is what the L3
        // journey exercises and what this must cover.
        file_paths: Some(vec!["ambiguous_001.fits".to_owned()]),
    };

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some("sg-t051".to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![
                bulk_of("frameType", serde_json::json!("light")),
                bulk_of("exposureS", serde_json::json!(300.0)),
                bulk_of("filter", serde_json::json!("Ha")),
                bulk_of("target", serde_json::json!("M42")),
            ],
        },
    )
    .await
    .unwrap();

    let ids = inbox_repo::list_item_ids_for_source_group(db.pool(), "sg-t051").await.unwrap();
    assert_eq!(ids.len(), 1, "one file of one type must yield exactly one item");

    let files = crate::metadata::get_inbox_item_metadata(db.pool(), &ids[0]).await.unwrap();
    assert_eq!(files.len(), 1, "the item must expose its one file");
    assert_eq!(
        files[0].frame_type_effective.as_deref(),
        Some("light"),
        "the bulk frameType override must reach the per-file metadata read"
    );
    assert!(
        !files[0].missing_path_attributes.iter().any(|a| a == "image type"),
        "a supplied frame type must clear the \"image type\" gate; still missing: {:?}",
        files[0].missing_path_attributes
    );
}

/// The v1 `reclassify` path does not split, and that is by design.
///
/// Originally written as a "T050 gap" test on the belief that resolving a
/// needs-review item into two frame types never splits. That belief was
/// wrong: it came from probing this v1 entry point, which is item-scoped
/// and never calls `materialize_sub_items`. The path the UI actually uses,
/// `reclassify_v2`, splits correctly — see
/// `t052_needs_review_resolved_into_two_types_yields_two_siblings`.
///
/// Kept, reframed, because the distinction is load-bearing and easy to trip
/// over: v1 reports an aggregate verdict for one item, v2 re-derives the
/// whole group. A future change that routes group-scoped work through v1
/// would silently stop splitting, and this pins that.
///
/// It also pins that v1 reports `unclassified` rather than `mixed` — the
/// reclassify path had its own `mixed` arm that the first T035 pass missed.
#[tokio::test]
async fn v1_reclassify_reports_an_aggregate_verdict_without_splitting() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-t052").await;

    let resp = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-t052".to_owned(),
            overrides: vec![
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_001.fits".to_owned(),
                    frame_type: "light".to_owned(),
                    ..Default::default()
                },
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_002.fits".to_owned(),
                    frame_type: "dark".to_owned(),
                    ..Default::default()
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resp.updated_type, "unclassified",
        "two distinct resolved frame types are not one thing; `mixed` is retired (T035)"
    );
    assert_eq!(resp.frame_type, None);
    assert_eq!(resp.applied_count, 2, "both overrides must still be applied");

    // The T050 gap itself: no siblings are materialized for the group.
    let sg = inbox_repo::get_source_group_id_for_item(db.pool(), "item-t052")
        .await
        .unwrap()
        .expect("the fixture item is linked to a source group");
    let subs = inbox_repo::list_inbox_sub_items(db.pool(), &sg).await.unwrap();
    assert!(
        subs.is_empty(),
        "v1 `reclassify` is item-scoped and must NOT materialise siblings; \
         group-scoped re-derivation belongs to `reclassify_v2`"
    );
}

#[tokio::test]
async fn reclassify_two_files_to_dark() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-1").await;

    let resp = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-1".to_owned(),
            overrides: vec![
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_001.fits".to_owned(),
                    frame_type: "dark".to_owned(),
                    ..Default::default()
                },
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_002.fits".to_owned(),
                    frame_type: "dark".to_owned(),
                    ..Default::default()
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.updated_type, "single_type");
    assert_eq!(resp.frame_type, Some("dark".to_owned()));
    assert_eq!(resp.remaining_unclassified, 0);
    assert_eq!(resp.applied_count, 2);
}

/// Issue #724 + spec 058 T011 (FR-029, SC-003): reclassifying every file
/// of a needs-review item with all mandatory attributes for the resolved
/// frame type must resolve it, so `inbox_confirm`'s gate no longer rejects
/// the item forever.
///
/// The resolve records the frame type, the classification identity, the
/// `classified` state and `needs_review = 0` in one statement.
///
/// This does NOT establish SC-003 generally: `upsert_inbox_sub_item`
/// hardcodes `state = 'classified'` (inbox.rs:536,543), so an UNRESOLVED
/// needs-review row sits at `classified` with a NULL `frame_type` for as
/// long as it stays unresolved. That is a live SC-003 violation, pinned by
/// `needs_review_resolves_atomically_onto_its_natural_key_058` and fixed
/// by T018 — not by this test.
#[tokio::test]
async fn reclassify_fully_resolved_clears_needs_review() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-724").await;
    // A key classify actually produces for a flat missing FILTER: the
    // absent grouping dimension renders as SENTINEL_MISSING. Injecting a
    // bare "type=flat" would only assert that a hand-written constant
    // survives a round trip.
    flag_needs_review(&db, "item-recl-724", "type=flat·filter=∅·exposure=∅").await;

    let resp = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-724".to_owned(),
            overrides: vec![
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_001.fits".to_owned(),
                    frame_type: "flat".to_owned(),
                    filter: Some("L".to_owned()),
                    ..Default::default()
                },
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_002.fits".to_owned(),
                    frame_type: "flat".to_owned(),
                    filter: Some("L".to_owned()),
                    ..Default::default()
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.updated_type, "single_type");
    assert_eq!(resp.frame_type, Some("flat".to_owned()));

    let (needs_review, frame_type, state, group_key): (i64, Option<String>, String, String) =
        sqlx::query_as(
            "SELECT needs_review, frame_type, state, group_key FROM inbox_items WHERE id = ?",
        )
        .bind("item-recl-724")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        needs_review, 0,
        "needs_review must clear once every mandatory attribute is supplied"
    );
    assert_eq!(
        frame_type.as_deref(),
        Some("flat"),
        "resolving must record the frame type in the same statement"
    );
    assert_eq!(state, "classified", "resolving must record the classified state");
    // No synthetic `resolved=<id>` token is appended. KNOWN GAP: the
    // resolve rewrites the row through `upsert_inbox_sub_item` with
    // `group_key` passed through unchanged, so the identity still records
    // the now-supplied FILTER as absent and will never converge with a
    // sibling carrying the real value — defeating T006's ON CONFLICT
    // rationale. Re-keying from override-merged metadata is a re-split
    // decision owned by T012-T016; asserted as-is so it stays visible.
    assert_eq!(
        group_key, "type=flat·filter=∅·exposure=∅",
        "resolve passes group_key through unchanged (stale ∅ identity — T012-T016)"
    );

    // SC-003 as written: unqualified. A `needs_review = 0` qualifier here
    // would exclude exactly the rows that violate it.
    let violations: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM inbox_items
          WHERE state = 'classified' AND frame_type IS NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(violations, 0, "SC-003: no item may be classified with no frame type");
}

/// Issue #711 Instance B: overriding every file's frame_type to a single
/// agreed type is not enough to report "classified" while the item is
/// still flagged needs-review and a DIFFERENT mandatory attribute for
/// that type (dark requires exposureS + gain) remains unsupplied.
/// Without the fix, step 6's frame-type-only aggregation reported
/// "single_type"/"dark" (matching `inbox_classify`'s cached response and
/// wrongly enabling the detail panel's Confirm), while `group_key` stayed
/// `__needs_review__` (matching the list row) — the exact list/detail
/// disagreement #711 reports.
///
/// Spec 058 T009 changed this test's MECHANISM only: needs-review is read
/// from `inbox_items.needs_review` (FR-028) instead of the retired
/// `__needs_review__` `group_key` sentinel. The invariant is unchanged and
/// not weakened — frame-type agreement alone must still not report the item
/// classified, and the API response, the item row and the cached
/// classification must still agree (SC-011).
#[tokio::test]
async fn reclassify_type_agreement_without_mandatory_attrs_stays_needs_review() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-711b").await;
    flag_needs_review(&db, "item-recl-711b", "type=dark").await;

    let resp = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-711b".to_owned(),
            overrides: vec![
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_001.fits".to_owned(),
                    frame_type: "dark".to_owned(),
                    ..Default::default()
                },
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_002.fits".to_owned(),
                    frame_type: "dark".to_owned(),
                    ..Default::default()
                },
            ],
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resp.updated_type, "unclassified",
        "frame-type agreement alone must not report classified while exposureS/gain \
         are still missing for dark frames"
    );
    assert_eq!(resp.frame_type, None);

    let (needs_review, frame_type): (i64, Option<String>) =
        sqlx::query_as("SELECT needs_review, frame_type FROM inbox_items WHERE id = ?")
            .bind("item-recl-711b")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        needs_review, 1,
        "needs_review must stay set — the item is not actually fully resolved"
    );
    assert_eq!(frame_type, None, "an unresolved item must carry no frame type");

    // The cached classification must agree with the DB result above: a
    // subsequent inbox.classify cache-hit reads this row.
    let cached =
        inbox_repo::get_classification(db.pool(), "item-recl-711b").await.unwrap().unwrap();
    assert_eq!(cached.result, "unclassified");
    assert_eq!(cached.frame_type, None);
}

#[tokio::test]
async fn partial_reclassify_leaves_remaining_unclassified() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-2").await;

    let resp = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-2".to_owned(),
            overrides: vec![ReclassifyOverride {
                file_path: "inbox_folder/mystery_001.fits".to_owned(),
                frame_type: "light".to_owned(),
                ..Default::default()
            }],
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.remaining_unclassified, 1);
    assert_eq!(resp.applied_count, 1);
}

/// After applying overrides, `inbox_classification_breakdown` rows must be
/// written so that a subsequent `classify` cache-hit returns a non-empty
/// breakdown (regression guard for bug 2b).
#[tokio::test]
async fn reclassify_rebuilds_breakdown_rows() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-bd").await;

    // Apply overrides to both files.
    reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-bd".to_owned(),
            overrides: vec![
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_001.fits".to_owned(),
                    frame_type: "light".to_owned(),
                    ..Default::default()
                },
                ReclassifyOverride {
                    file_path: "inbox_folder/mystery_002.fits".to_owned(),
                    frame_type: "dark".to_owned(),
                    ..Default::default()
                },
            ],
        },
    )
    .await
    .unwrap();

    // Breakdown rows must now exist and reflect the overrides.
    let rows = inbox_repo::list_breakdown_conn(
        db.pool().acquire().await.unwrap().as_mut(),
        "item-recl-bd",
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 2, "one breakdown row per distinct frame type");

    let mut kinds: Vec<&str> = rows.iter().map(|r| r.kind.as_str()).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, ["dark", "light"]);

    let light_row = rows.iter().find(|r| r.kind == "light").unwrap();
    assert_eq!(light_row.count, 1);

    let dark_row = rows.iter().find(|r| r.kind == "dark").unwrap();
    assert_eq!(dark_row.count, 1);
}

/// Applying a non-type override (filter/exposure/binning) persists the
/// override columns and the effective metadata DTO reflects them.
#[tokio::test]
async fn non_type_override_persists_filter_exposure_binning() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-nontype").await;

    // Apply a non-type override: only filter/exposure/binning, no frame_type.
    let resp = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-nontype".to_owned(),
            overrides: vec![ReclassifyOverride {
                file_path: "inbox_folder/mystery_001.fits".to_owned(),
                frame_type: String::new(), // no type override
                filter: Some("Ha".to_owned()),
                exposure_s: Some(300.0),
                binning: Some("2x2".to_owned()),
            }],
        },
    )
    .await
    .unwrap();

    // Type aggregation: mystery_001 has no frame_type and no manual_override
    // (frame_type_opt was None), so unclassified count includes it.
    assert_eq!(resp.applied_count, 1);

    // Verify the evidence row has the override columns written.
    let evidence = inbox_repo::list_evidence(db.pool(), "item-recl-nontype").await.unwrap();
    let ev001 =
        evidence.iter().find(|e| e.relative_file_path == "inbox_folder/mystery_001.fits").unwrap();
    assert_eq!(ev001.override_filter.as_deref(), Some("Ha"));
    assert_eq!(ev001.override_exposure_s, Some(300.0));
    assert_eq!(ev001.override_binning.as_deref(), Some("2x2"));
    assert_eq!(ev001.override_stale, 0, "freshly-set override is not stale");
    assert_eq!(ev001.evidence_source, "manual_override");
}

#[tokio::test]
async fn missing_file_path_returns_error() {
    let db = test_db().await;
    setup_unclassified_item(&db, "item-recl-3").await;

    let err = reclassify(
        db.pool(),
        ReclassifyRequest {
            inbox_item_id: "item-recl-3".to_owned(),
            overrides: vec![ReclassifyOverride {
                file_path: "nonexistent/path.fits".to_owned(),
                frame_type: "dark".to_owned(),
                ..Default::default()
            }],
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::FileNotFound);
}
