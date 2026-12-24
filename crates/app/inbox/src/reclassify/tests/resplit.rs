// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Confirm staleness guard: per-item signatures (spec 058 Q-5) ───────────

/// `folder_signature(vec![])` — sha256 of empty input. The value every
/// re-split sub-item carried while `reclassify_v2` passed no file paths.
const EMPTY_SET_SIGNATURE: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Seed a source group + placeholder item and run the real classify pass.
async fn seed_and_classify(
    pool: &sqlx::SqlitePool,
    root: &std::path::Path,
    sg_id: &str,
    item_id: &str,
    root_id: &str,
) {
    upsert_inbox_source_group(
        pool,
        &UpsertSourceGroup {
            id: sg_id,
            root_id,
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
         VALUES (?, ?, '', ?, '', NULL, NULL, 1, \
                 datetime('now'), datetime('now'), 'sig', 'pending_classification', 'fits')",
    )
    .bind(item_id)
    .bind(root_id)
    .bind(sg_id)
    .execute(pool)
    .await
    .unwrap();

    crate::classify::classify(
        pool,
        crate::classify::ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: root.to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
}

/// Run `reclassify_v2` over the whole group and return the re-materialized
/// sub-items' stored `content_signature`s — the exact values `confirm.rs`
/// compares the request's signature against.
async fn resplit_signatures(
    pool: &sqlx::SqlitePool,
    root: &std::path::Path,
    sg_id: &str,
) -> Vec<String> {
    reclassify_v2(
        pool,
        InboxReclassifyV2Request {
            root_absolute_path: root.to_string_lossy().into_owned(),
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

    let mut sigs: Vec<String> = inbox_repo::list_inbox_sub_items(pool, sg_id)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|r| r.content_signature)
        .collect();
    sigs.sort();
    sigs
}

/// Two-direction control for the confirm staleness guard (spec 058 Q-5).
///
/// `reclassify_v2` used to call `materialize_sub_items` with an empty
/// `file_paths` slice, so every re-split sub-item's `content_signature`
/// became `folder_signature(vec![])` — the fixed constant
/// [`EMPTY_SET_SIGNATURE`], identical in every folder and every library.
/// `confirm.rs`'s TOCTOU guard therefore compared equal unconditionally and
/// could never fire on the reclassify path; it would also have compared
/// equal between two entirely unrelated items.
///
/// Asserts both properties the guard depends on: signatures distinguish
/// distinct items, and they track the files' actual bytes on disk.
#[tokio::test]
async fn v2_resplit_signatures_are_per_item_and_track_file_content() {
    let db = test_db().await;

    let root_a = tempfile::tempdir().unwrap();
    let file_a = root_a.path().join("frame_a.fits");
    write_ambiguous_fits(&file_a, "M42", 0);
    seed_and_classify(db.pool(), root_a.path(), "sg-sig-a", "item-sig-a", "root-sig-a").await;
    let sigs_a = resplit_signatures(db.pool(), root_a.path(), "sg-sig-a").await;

    let root_b = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&root_b.path().join("frame_b.fits"), "M31", 1024);
    seed_and_classify(db.pool(), root_b.path(), "sg-sig-b", "item-sig-b", "root-sig-b").await;
    let sigs_b = resplit_signatures(db.pool(), root_b.path(), "sg-sig-b").await;

    assert!(!sigs_a.is_empty(), "re-split must materialize at least one sub-item");

    // Direction 1: the empty-set constant is gone — signatures hash real files.
    for sig in sigs_a.iter().chain(&sigs_b) {
        assert_ne!(
            sig, EMPTY_SET_SIGNATURE,
            "re-split sub-item still carries the signature of the empty set — \
             reclassify_v2 is not hashing its files"
        );
    }

    // Direction 2: two unrelated items no longer collide.
    assert_ne!(
        sigs_a, sigs_b,
        "two items that have both been through reclassify_v2 share an identical \
         signature — the confirm staleness guard cannot distinguish them"
    );

    // Direction 3: a genuine file change is detected. Evidence is served
    // from the DB cache, so only the on-disk bytes move here — precisely
    // the TOCTOU the guard exists to catch.
    write_ambiguous_fits(&file_a, "M42", 2880);
    let sigs_a_after = resplit_signatures(db.pool(), root_a.path(), "sg-sig-a").await;
    assert_ne!(
        sigs_a, sigs_a_after,
        "sub-item signature did not change after its file changed on disk — \
         confirm would build a plan from a stale picture"
    );
}

/// Spec 058 T012: **a bare source group — scan-time placeholder removed
/// per FR-015 — materializes sub-items directly, with no `inbox_items`
/// row ever required.**
///
/// Previously pinned (as `source_group_without_items_cannot_be_classified_today_058`)
/// asserting the OPPOSITE: neither `classify()` (keyed on `inbox_item_id`,
/// fails `InboxItemNotFound` without one) nor `reclassify_v2()` (rebuilds
/// `file_records` from `inbox_classification_evidence`/
/// `inbox_file_metadata`, which are only ever written against an item id)
/// could turn a bare source group into item rows — so removing the
/// placeholder would have left every scanned folder permanently
/// unclassifiable. `classify_source_group` (`classify.rs`) closes that
/// gap: it loads the source group row, enumerates the folder's FITS/XISF
/// files straight from disk, and calls `materialize_sub_items` with the
/// group's own identity — no item row, no evidence, no cache read
/// required. Inverted here now that the entry point exists.
#[tokio::test]
async fn classify_source_group_materializes_sub_items_from_a_bare_group_058() {
    let db = test_db().await;
    let root = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&root.path().join("frame.fits"), "M42", 0);

    upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: "sg-bare",
            root_id: "root-bare",
            relative_path: "",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();

    // Deliberately NO inbox_items row — this is the post-FR-015 shape.
    let resp =
        crate::classify::classify_source_group(db.pool(), "sg-bare", root.path()).await.unwrap();

    assert!(
        resp.materialized_sub_item_count >= 1,
        "classify_source_group materialized no sub-items for a bare source group \
         with a real FITS file on disk"
    );

    assert!(
        inbox_repo::list_inbox_sub_items(db.pool(), "sg-bare")
            .await
            .unwrap()
            .into_iter()
            .find_map(|r| r.content_signature)
            .is_some(),
        "no inbox_items sub-item rows were actually persisted for the bare source group"
    );
}

/// Spec 058 SC-003 (T023): **no `inbox_items` row may report
/// `state = 'classified'` while carrying no frame type.**
///
/// Swept table-wide after running the REAL classify pass over all three
/// folder shapes 058 names — uniform, mixed, and needs-review — because the
/// two writers that produced the violation are on different code paths:
/// the folder aggregate is flipped by `classify()`'s step 9, while a
/// needs-review sub-item is written by `upsert_inbox_sub_item`. A test
/// scoped to either one alone passes while the other still lies.
///
/// **Scope**: the SELECT is table-wide, but the fixture is classify-only —
/// it never confirms an item, opens a plan or cancels one, so the plan
/// lifecycle writers are out of its reach no matter what the sweep selects.
/// They are guarded separately by `app_core`'s
/// `cancel_does_not_report_classified_without_a_frame_type_sc003` and by
/// `plan_listener`'s
/// `discarded_plan_does_not_report_classified_without_a_frame_type_sc003`.
/// Neither can be driven from here: `app_core` depends on this crate, so
/// SC-003 needs three tests rather than one.
#[tokio::test]
async fn no_item_reports_classified_without_a_frame_type_sc003() {
    let db = test_db().await;

    let light = |object: &str| {
        vec![
            "IMAGETYP= 'LIGHT'".to_owned(),
            format!("OBJECT  = '{object}'"),
            "FILTER  = 'Ha'".to_owned(),
            "EXPTIME =            300.0".to_owned(),
            "GAIN    =              100".to_owned(),
        ]
    };
    let dark = || {
        vec![
            "IMAGETYP= 'DARK'".to_owned(),
            "EXPTIME =            300.0".to_owned(),
            "GAIN    =              100".to_owned(),
        ]
    };

    // Uniform — every file the same fully-attributed frame type.
    let uniform = tempfile::tempdir().unwrap();
    write_fits_cards(&uniform.path().join("a.fits"), &light("M42"), 0);
    write_fits_cards(&uniform.path().join("b.fits"), &light("M42"), 80);
    seed_and_classify(db.pool(), uniform.path(), "sg-u", "item-u", "root-u").await;

    // Mixed — two frame types in one folder, so the aggregate resolves to
    // no single frame type at all. This is the #711 shape.
    let mixed = tempfile::tempdir().unwrap();
    write_fits_cards(&mixed.path().join("a.fits"), &light("M31"), 0);
    write_fits_cards(&mixed.path().join("b.fits"), &dark(), 160);
    seed_and_classify(db.pool(), mixed.path(), "sg-m", "item-m", "root-m").await;

    // Needs-review — an unmapped IMAGETYP yields no frame type.
    let review = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&review.path().join("a.fits"), "M13", 240);
    seed_and_classify(db.pool(), review.path(), "sg-r", "item-r", "root-r").await;

    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM inbox_items").fetch_one(db.pool()).await.unwrap();
    assert!(total >= 3, "fixture is vacuous — classify produced no item rows at all");

    // Positive direction. Without this, a regression that leaves EVERY row
    // at `pending_classification` — classification silently never
    // completing — satisfies the sweep below trivially and stays green.
    let classified: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM inbox_items
         WHERE state = 'classified' AND frame_type IS NOT NULL",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(
        classified >= 1,
        "fixture is vacuous — no row reached `classified` at all, so the sweep below \
         proves nothing"
    );

    let offenders: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, state, COALESCE(group_key, '<null>') FROM inbox_items
         WHERE state = 'classified' AND frame_type IS NULL",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();

    assert!(
        offenders.is_empty(),
        "SC-003: {} row(s) report `classified` with no frame type: {offenders:?}",
        offenders.len()
    );
}

// ── US4: re-derivation without lifecycle coupling (spec 058) ──────────────

/// Write a minimal FITS file carrying `cards` verbatim.
fn write_fits(path: &std::path::Path, cards: &[&str]) {
    let mut data = vec![b' '; 2880];
    for (i, c) in cards.iter().enumerate() {
        data[i * 80..i * 80 + 80].copy_from_slice(format!("{c:<80}").as_bytes());
    }
    data[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
    std::fs::write(path, &data).unwrap();
}

/// A folder holding one bias and one flat: two files whose headers already
/// determine two *different* frame types, so classify materialises exactly
/// two sibling items with no needs-review between them. Returns the root.
///
/// Both frame types are chosen so their mandatory-attribute sets
/// (`mandatory_set_for`: bias → gain, flat → filter) are satisfied from the
/// header alone — US4's premise is that nothing here is re-asked.
async fn seed_two_sibling_folder(
    db: &Database,
    sg_id: &str,
    item_id: &str,
    root_id: &str,
) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write_fits(
        &root.path().join("bias_001.fits"),
        &["IMAGETYP= 'Bias Frame'", "GAIN    = 100", "EXPTIME = 0.0"],
    );
    write_fits(
        &root.path().join("flat_001.fits"),
        &["IMAGETYP= 'Flat Field'", "FILTER  = 'Ha'", "EXPTIME = 3.0"],
    );
    seed_and_classify(db.pool(), root.path(), sg_id, item_id, root_id).await;
    root
}

/// `group_key → inbox_items.id` for a source group's materialised siblings.
///
/// The row id is the identity FR-018/SC-008 talk about: it is what
/// `inbox_plan_links`, evidence, metadata and the UI's selection all key
/// on, so a new id for the same group means every one of those is orphaned.
async fn sibling_identity(
    pool: &sqlx::SqlitePool,
    sg_id: &str,
) -> std::collections::BTreeMap<String, String> {
    inbox_repo::list_inbox_sub_items(pool, sg_id)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.group_key, r.id))
        .collect()
}

/// T039/T041 (FR-018, SC-008): re-scanning an unchanged folder must not
/// change the identity of its existing items.
///
/// "Identity" asserted here is `inbox_items.id` — the primary key every
/// plan link, evidence row and metadata row references. The natural key
/// `(root_id, relative_path, group_key)` is what makes it stable:
/// `upsert_inbox_sub_item` targets that triple in `ON CONFLICT` and returns
/// the PRE-EXISTING row's id, discarding the freshly generated one. This
/// test verifies that rather than assuming it, and uses
/// `force_rescan: true` so the classification cache cannot make the second
/// pass a no-op.
#[tokio::test]
async fn rescan_of_unchanged_folder_preserves_sub_item_identity() {
    let db = test_db().await;
    let root = seed_two_sibling_folder(&db, "sg-churn", "item-churn", "root-churn").await;

    let before = sibling_identity(db.pool(), "sg-churn").await;
    assert_eq!(
        before.len(),
        2,
        "fixture must materialise two siblings before the rescan, got {before:?}"
    );

    // A genuine re-scan of a folder nothing has touched.
    crate::classify::classify(
        db.pool(),
        crate::classify::ClassifyRequest {
            inbox_item_id: "item-churn".to_owned(),
            root_absolute_path: root.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let after = sibling_identity(db.pool(), "sg-churn").await;
    assert_eq!(
        before, after,
        "re-scanning an unchanged folder churned item identity: the same \
         group_keys came back under different inbox_items.id values, \
         orphaning every plan link, evidence and metadata row keyed to them"
    );
}

/// T038 (FR-014): re-derivation must not propagate state between siblings.
///
/// Re-typing the *flat*'s file must move only the flat sibling. The bias
/// sibling shares nothing but a source group, so its id, frame type, file
/// count and content signature must all come back untouched.
#[tokio::test]
async fn resplit_does_not_propagate_state_between_siblings() {
    let db = test_db().await;
    let root = seed_two_sibling_folder(&db, "sg-prop", "item-prop", "root-prop").await;

    let rows_before = inbox_repo::list_inbox_sub_items(db.pool(), "sg-prop").await.unwrap();
    let bias_before = rows_before
        .iter()
        .find(|r| r.frame_type.as_deref() == Some("bias"))
        .expect("fixture must materialise a bias sibling")
        .clone();

    // Re-type ONLY the flat's file. `file_paths` names it explicitly, so
    // nothing about this request concerns the bias sibling.
    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some("sg-prop".to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![
                InboxReclassifyBulk {
                    property: "frameType".to_owned(),
                    value: serde_json::json!("dark").into(),
                    file_paths: Some(vec!["flat_001.fits".to_owned()]),
                },
                InboxReclassifyBulk {
                    property: "exposureS".to_owned(),
                    value: serde_json::json!(300.0).into(),
                    file_paths: Some(vec!["flat_001.fits".to_owned()]),
                },
                InboxReclassifyBulk {
                    property: "gain".to_owned(),
                    value: serde_json::json!("100").into(),
                    file_paths: Some(vec!["flat_001.fits".to_owned()]),
                },
            ],
        },
    )
    .await
    .unwrap();

    let rows_after = inbox_repo::list_inbox_sub_items(db.pool(), "sg-prop").await.unwrap();

    // The flat sibling moved — otherwise the assertions below are vacuous.
    assert!(
        rows_after.iter().any(|r| r.frame_type.as_deref() == Some("dark")),
        "re-derivation did not apply the flat's new frame type; the \
         isolation assertions below would prove nothing"
    );

    let bias_after = rows_after
        .iter()
        .find(|r| r.id == bias_before.id)
        .expect("the bias sibling was destroyed by a re-derivation that never named it");
    assert_eq!(
        (
            bias_after.frame_type.as_deref(),
            bias_after.file_count,
            bias_after.content_signature.as_deref(),
            bias_after.needs_review,
            bias_after.state.as_str(),
        ),
        (
            bias_before.frame_type.as_deref(),
            bias_before.file_count,
            bias_before.content_signature.as_deref(),
            bias_before.needs_review,
            bias_before.state.as_str(),
        ),
        "re-deriving one sibling propagated state to the other: the bias \
         sibling changed although none of its files were named"
    );
}

/// Companion to T038, covering the case its tuple cannot reach: a sibling
/// whose lifecycle has already moved PAST `classified`.
///
/// Both siblings are `classified` in the T038 fixture, so the `state` entry
/// in its tuple is satisfied by any implementation and proves nothing on
/// its own. The clobber only becomes observable once a sibling is
/// `resolved`, which is reachable in production WITHOUT an open plan: on
/// `plan.applying.completed` with `terminal_state == "applied"`,
/// `handle_plan_completed` picks `new_state = "resolved"` and
/// `transition_via_plan_id` then deletes the plan link
/// (plan_listener.rs:390-397). The item is therefore `resolved` with no
/// link row, so the group-wide open-plan interlock above — which scans
/// `get_plan_link` per sibling — does not refuse the re-derivation.
///
/// `upsert_inbox_sub_item` writes `state = 'classified'` unconditionally on
/// its conflict branch (persistence/db/src/repositories/inbox.rs:545), so
/// re-deriving the flat resurrects the already-organized bias sibling in
/// the Inbox.
///
/// Ignored because the fix belongs to that conflict clause, which is
/// outside this file's ownership boundary in the concurrent spec 058 split.
/// Observe it with
/// `cargo nextest run -p app_core_inbox --run-ignored all resurrect`.
#[tokio::test]
#[ignore = "reproduces a latent state clobber; the fix belongs in \
            persistence_db upsert_inbox_sub_item, not in this crate"]
async fn resplit_does_not_resurrect_a_resolved_sibling() {
    let db = test_db().await;
    let root = seed_two_sibling_folder(&db, "sg-res", "item-res", "root-res").await;

    let bias_id = inbox_repo::list_inbox_sub_items(db.pool(), "sg-res")
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.frame_type.as_deref() == Some("bias"))
        .expect("fixture must materialise a bias sibling")
        .id;

    // The post-apply resting state: resolved, and with no plan link, so the
    // open-plan interlock cannot be what protects this sibling.
    inbox_repo::update_inbox_item_state(db.pool(), &bias_id, "resolved").await.unwrap();
    assert!(
        inbox_repo::get_plan_link(db.pool(), &bias_id).await.unwrap().is_none(),
        "fixture must leave the resolved sibling without a plan link, or the \
         interlock — not the upsert — is what this test measures"
    );

    reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some("sg-res".to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![InboxReclassifyBulk {
                property: "frameType".to_owned(),
                value: serde_json::json!("dark").into(),
                file_paths: Some(vec!["flat_001.fits".to_owned()]),
            }],
        },
    )
    .await
    .unwrap();

    let bias_after = inbox_repo::list_inbox_sub_items(db.pool(), "sg-res")
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.id == bias_id)
        .expect("the resolved sibling was destroyed by a re-derivation that never named it");

    assert_eq!(
        bias_after.state, "resolved",
        "re-deriving the flat sibling reset the resolved bias sibling's \
         state, resurrecting an already-organized item in the Inbox"
    );
}

/// T040 (FR-019): folder-level re-derivation is anchored to the source
/// group, not to whichever item the caller happened to name.
///
/// There is no folder-representative item to anchor on after spec 058, so
/// `reclassify_v2` called with one sibling's `inbox_item_id` must widen to
/// the whole group: a bulk with `file_paths: None` means "every file in the
/// group", including the files of siblings the caller never mentioned.
#[tokio::test]
async fn resplit_by_sibling_item_id_is_anchored_to_the_whole_group() {
    let db = test_db().await;
    let root = seed_two_sibling_folder(&db, "sg-anchor", "item-anchor", "root-anchor").await;

    let bias_id = inbox_repo::list_inbox_sub_items(db.pool(), "sg-anchor")
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.frame_type.as_deref() == Some("bias"))
        .expect("fixture must materialise a bias sibling")
        .id;

    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            // Named by ONE sibling, not by the group.
            source_group_id: None,
            inbox_item_id: Some(bias_id.clone()),
            overrides: vec![],
            bulk: vec![InboxReclassifyBulk {
                property: "temperatureC".to_owned(),
                value: serde_json::json!(-10.0).into(),
                file_paths: None,
            }],
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.source_group_id, "sg-anchor", "the item id must resolve to its group");

    let touched: std::collections::BTreeSet<String> =
        inbox_repo::list_file_overrides_for_group(db.pool(), "sg-anchor")
            .await
            .unwrap()
            .into_iter()
            .filter(|o| o.property_key == "temperatureC")
            .map(|o| o.relative_file_path)
            .collect();
    assert_eq!(
        touched,
        ["bias_001.fits".to_owned(), "flat_001.fits".to_owned()].into_iter().collect(),
        "a group-wide bulk reached only the named item's files — \
         re-derivation is still anchored to a single item, so the sibling \
         the caller did not name was left out of its own folder's re-derivation"
    );
}

/// Issue #1114: once the user supplies the frame type, the needs-review
/// sub-item must stop reporting `frameType` as missing and must name the
/// mandatory attributes that are ACTUALLY still absent (dark requires
/// exposureS + gain; the fixture header carries neither).
///
/// Before the fix `missing_mandatory` was hardcoded to `vec!["frameType"]`
/// for every sentinel row, so the response asked the user for the one thing
/// they had just supplied and never named the real blockers.
///
/// **Adapted for spec 058 on merge (2026-07-20).** On `main` this test
/// located the row by `group_key == SENTINEL_NEEDS_REVIEW`; 058 retires
/// that sentinel (T006/T007) so the key now carries classification
/// identity only. The row is found by `frame_type.is_none()` instead — a
/// needs-review row never carries one (T018 derives `state` from exactly
/// that). Deliberately NOT keyed on `missing_mandatory` being non-empty,
/// which would make the assertion below circular. The invariant #1114
/// pins is unchanged: only the way the row is addressed moved.
#[tokio::test]
async fn v2_partially_resolved_reports_real_missing_attrs_not_frame_type() {
    let db = test_db().await;
    let root = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&root.path().join("ambiguous_001.fits"), "M42", 0);
    seed_and_classify(db.pool(), root.path(), "sg-1114", "item-1114-ph", "root-1114").await;

    // The user supplies ONLY the frame type — exactly the partially
    // resolved state #1114 describes.
    let resp = reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: root.path().to_string_lossy().into_owned(),
            source_group_id: Some("sg-1114".to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![InboxReclassifyBulk {
                property: "frameType".to_owned(),
                value: serde_json::json!("dark").into(),
                file_paths: None,
            }],
        },
    )
    .await
    .unwrap();

    let needs_review = resp
        .sub_items
        .iter()
        .find(|s| s.frame_type.is_none())
        .unwrap_or_else(|| panic!("expected a needs-review sub-item: {:?}", resp.sub_items));

    assert!(
        !needs_review.missing_mandatory.iter().any(|k| k == "frameType"),
        "must not ask again for the frame type the user just supplied: {:?}",
        needs_review.missing_mandatory
    );
    assert_eq!(
        needs_review.missing_mandatory,
        vec!["exposureS".to_owned(), "gain".to_owned()],
        "must name the mandatory attributes actually still absent for a dark frame"
    );
}

/// **#1202 probe, requested on PR #1194 (2026-07-20).**
///
/// `inbox_ui_unsplit_unclassified_folder_badge_is_not_classified` fails on
/// `main` with the Inbox list coming back **completely empty** after
/// classify (`Type cells were []`), not with a wrong badge. The open
/// question was which layer empties it, because the answer decides whether
/// T020 fixes #1202 or ships it:
///
/// - rows returned here => the backend is fine, the defect is above it, and
///   the placeholder is NOT the only row that renders — T020 is safe;
/// - no rows => the placeholder is currently the only thing rendering, and
///   deleting it would make the empty list *guaranteed* while 058 believed
///   it had fixed it.
///
/// This asserts the FIRST outcome at Layer 1, on this branch, against the
/// #1202 fixture (one file, `IMAGETYP='Frame Unknown'`, OBJECT + FILTER
/// present).
///
/// ⚠️ **The `registered_sources` row is inserted by hand and in full on
/// purpose.** `list_unacknowledged_across_roots` JOINs that table for
/// `r.path`, so a missing row yields zero results and a false "backend is
/// broken" reading. The long-standing `insert_source_group_with_item`
/// helper in `classify.rs` gets this wrong four ways (writes a
/// non-existent `organization_state`, `scan_depth = 1` against a
/// `CHECK (scan_depth IN ('recursive','single'))`, and omits NOT NULL
/// `created_at`/`created_via`) and swallows the failure via
/// `INSERT OR IGNORE`, which is why 17 classify tests join an empty table
/// (#1266). Do not "simplify" this back onto that helper.
#[tokio::test]
async fn unsplit_unclassified_folder_still_lists_rows_after_classify_1202() {
    let db = test_db().await;
    let root = tempfile::tempdir().unwrap();
    write_ambiguous_fits(&root.path().join("frame_001.fits"), "M42", 0);

    // Valid registered_sources row — see the warning above.
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, kind, path, scan_depth, created_at, created_via) \
         VALUES (?, 'inbox', ?, 'recursive', '2026-07-20T00:00:00Z', 'settings_add')",
    )
    .bind("root-1202")
    .bind(root.path().to_string_lossy().into_owned())
    .execute(db.pool())
    .await
    .unwrap();

    seed_and_classify(db.pool(), root.path(), "sg-1202", "item-1202", "root-1202").await;

    let rows =
        persistence_inbox::repositories::inbox::list_unacknowledged_across_roots(db.pool(), 500)
            .await
            .unwrap();

    // Composition, not just count. `!rows.is_empty()` would be satisfied
    // by the placeholder alone — which is exactly the case that makes T020
    // UNSAFE — so the placeholder (`group_key = ''`) and the materialized
    // sub-items are counted separately.
    let (placeholders, sub_items): (Vec<_>, Vec<_>) =
        rows.iter().partition(|r| r.group_key.is_empty());

    eprintln!(
        "#1202 probe: {} row(s) total — {} placeholder, {} sub-item; keys {:?}",
        rows.len(),
        placeholders.len(),
        sub_items.len(),
        rows.iter().map(|r| r.group_key.clone()).collect::<Vec<_>>()
    );

    assert!(
        !rows.is_empty(),
        "#1202: the repository layer returned NO rows at all for an unsplit \
         unclassified folder."
    );
    assert!(
        !sub_items.is_empty(),
        "#1202: the ONLY row the repository returned is the scan-time \
         placeholder — no materialized sub-item survives the query. T020 \
         deletes that placeholder, so it would make the empty list \
         GUARANTEED rather than fixing it. rows: {:?}",
        rows.iter().map(|r| (&r.id, &r.group_key, &r.state)).collect::<Vec<_>>()
    );
}
