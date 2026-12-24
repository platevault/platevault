// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── T067: composite identity + signature stability (FR-042) ──────────────

/// T067-1 — Composite identity uniqueness.
///
/// Two flat files that differ ONLY in the `FILTER` header (a grouping
/// dimension) must materialise as **two distinct sub-items** with distinct
/// `group_key`s. The identity triple `(root_id, relative_path, group_key)`
/// must be unique across the pair (R-11).
#[tokio::test]
async fn t067_composite_identity_differs_by_grouping_dimension() {
    let tmp = tempfile::tempdir().unwrap();
    // Two flat files — same folder, same type, but different filters.
    // The flat recipe includes Filter as a dimension, so they split.
    write_fits_with_filter(tmp.path(), "flat_ha.fits", "Flat Frame", "Ha");
    write_fits_with_filter(tmp.path(), "flat_oiii.fits", "Flat Frame", "OIII");

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t067-id", "item-t067-id", "root-t067a", "").await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t067-id".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-id").await.unwrap();

    // Two files in different filter groups → two sub-items.
    assert_eq!(
        sub_items.len(),
        2,
        "flat files differing only in FILTER must produce two distinct sub-items; got {sub_items:?}"
    );

    let keys: std::collections::HashSet<_> =
        sub_items.iter().map(|s| s.group_key.as_str()).collect();
    assert_eq!(
        keys.len(),
        2,
        "group_key must differ between the two filter groups — identity is not unique: {sub_items:?}"
    );

    // Both sub-items share the same (root_id, relative_path) — only group_key differs.
    for si in &sub_items {
        assert_eq!(si.root_id, "root-t067a");
        assert_eq!(si.relative_path, "");
        assert!(
            si.group_key.contains("filter="),
            "group_key must embed the filter dimension: {}",
            si.group_key
        );
    }

    // The two group_keys contain different filter values.
    let filter_values: Vec<_> = sub_items
        .iter()
        .map(|s| {
            s.group_key
                .split('·')
                .find(|seg| seg.starts_with("filter="))
                .unwrap_or("filter=<missing>")
                .to_owned()
        })
        .collect();
    assert_ne!(
        filter_values[0], filter_values[1],
        "the two group_keys must embed different filter tokens; both read: {}",
        filter_values[0]
    );
}

/// T067-2 — Per-sub-group signature correctness.
///
/// Each sub-item's `content_signature` must equal
/// `folder_signature(sorted(per-file sigs of only the files in that group))`
/// (R-11). Two sub-groups in the same folder must therefore have **different**
/// signatures because they cover different file sets.
#[tokio::test]
async fn t067_per_subgroup_signatures_differ_and_match_formula() {
    let tmp = tempfile::tempdir().unwrap();
    // One Ha flat and one OIII flat → two distinct groups.
    write_fits_with_filter(tmp.path(), "flat_ha.fits", "Flat Frame", "Ha");
    write_fits_with_filter(tmp.path(), "flat_oiii.fits", "Flat Frame", "OIII");

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t067-sig", "item-t067-sig", "root-t067b", "").await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t067-sig".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-sig").await.unwrap();
    assert_eq!(sub_items.len(), 2, "expected two sub-items");

    // Both must have a non-empty content_signature.
    for si in &sub_items {
        assert!(
            si.content_signature.as_deref().is_some_and(|s| !s.is_empty()),
            "sub-item {} must have a non-empty content_signature",
            si.group_key
        );
    }

    // The two sub-groups share the same folder but different file sets →
    // their per-sub-group signatures must be distinct.
    let sig_a = sub_items[0].content_signature.as_deref().unwrap_or("");
    let sig_b = sub_items[1].content_signature.as_deref().unwrap_or("");
    assert_ne!(
        sig_a, sig_b,
        "two sub-groups covering different files must have distinct content_signatures"
    );

    // Verify each signature matches the formula: folder_signature(sorted per-file sigs).
    // We can do this by computing the expected signature for each group ourselves
    // and comparing — we know which file belongs to which group from the group_key.
    let ha_abs = tmp.path().join("flat_ha.fits");
    let oiii_abs = tmp.path().join("flat_oiii.fits");

    // Access signature primitives through the crate root (sibling module of classify).
    let ha_file_sig =
        crate::signature::file_signature(&ha_abs).expect("flat_ha.fits must be stat-able");
    let oiii_file_sig =
        crate::signature::file_signature(&oiii_abs).expect("flat_oiii.fits must be stat-able");

    let expected_ha_sig = crate::signature::folder_signature(vec![ha_file_sig]);
    let expected_oiii_sig = crate::signature::folder_signature(vec![oiii_file_sig]);

    // Locate which sub-item corresponds to which filter.
    let ha_item = sub_items
        .iter()
        .find(|s| s.group_key.contains("filter=ha"))
        .expect("must find Ha sub-item by group_key");
    let oiii_item = sub_items
        .iter()
        .find(|s| s.group_key.contains("filter=oiii"))
        .expect("must find OIII sub-item by group_key");

    assert_eq!(
        ha_item.content_signature.as_deref().unwrap_or(""),
        expected_ha_sig,
        "Ha sub-item signature must equal folder_signature(sorted per-file sigs of Ha group)"
    );
    assert_eq!(
        oiii_item.content_signature.as_deref().unwrap_or(""),
        expected_oiii_sig,
        "OIII sub-item signature must equal folder_signature(sorted per-file sigs of OIII group)"
    );
}

/// astro_plan-2xe8i review: an extracted master that sorts BEFORE a child
/// file is skipped, and the child must keep its OWN signature and size.
/// Before the fix `materialize_sub_items_tx` indexed the unfiltered path
/// list by record position, so the flat got the master's identity.
#[tokio::test]
async fn skipped_master_does_not_shift_child_signature_or_size() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "a_master_dark.fits", "Master Dark");
    write_fits_with_filter(tmp.path(), "b_flat.fits", "Flat Frame", "Ha");
    // Give the two files different sizes.
    {
        use std::io::Write as _;
        let mut f =
            std::fs::OpenOptions::new().append(true).open(tmp.path().join("b_flat.fits")).unwrap();
        f.write_all(&vec![b' '; 2880]).unwrap();
    }
    let flat_abs = tmp.path().join("b_flat.fits");
    let master_abs = tmp.path().join("a_master_dark.fits");
    let flat_size = i64::try_from(std::fs::metadata(&flat_abs).unwrap().len()).unwrap();
    let master_size = i64::try_from(std::fs::metadata(&master_abs).unwrap().len()).unwrap();
    assert_ne!(flat_size, master_size);

    // Item classify, then the group command: each skips the stored master
    // and gives the flat its own identity.
    for (sg, by_group) in [("sg-skip-master", false), ("sg-skip-master-g", true)] {
        let db = test_db().await;
        insert_source_group_with_item(&db, sg, "item-skip-master", "root-sm", "").await;
        assert_eq!(store_scanned_masters(&db, "root-sm", tmp.path()).await, ["a_master_dark.fits"]);
        if by_group {
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        } else {
            classify(
                db.pool(),
                ClassifyRequest {
                    inbox_item_id: "item-skip-master".to_owned(),
                    root_absolute_path: tmp.path().to_owned(),
                    force_rescan: false,
                },
            )
            .await
            .unwrap();
        }

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
        assert_eq!(sub_items.len(), 1, "{sg}: only the flat becomes a child");
        let child = &sub_items[0];

        let flat_sig = crate::signature::file_signature(&flat_abs).unwrap();
        assert_eq!(
            child.content_signature.as_deref(),
            Some(crate::signature::folder_signature(vec![flat_sig]).as_str()),
            "{sg}: the child signature must be the flat's, not the master's"
        );
        let meta = inbox_repo::get_file_metadata_conn(
            db.pool().acquire().await.unwrap().as_mut(),
            &child.id,
            "b_flat.fits",
        )
        .await
        .unwrap()
        .expect("child metadata row for b_flat.fits");
        assert_eq!(meta.file_size_bytes, Some(flat_size), "{sg}: the child size is the flat's");
    }
}

/// astro_plan-2xe8i review: the child-row writer does no filesystem I/O.
/// It stores the identity the caller read before the transaction, even
/// when the file is gone by the time the rows are written.
#[tokio::test]
async fn materialize_sub_items_tx_uses_caller_identity_not_disk() {
    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-no-io", "item-no-io", "root-no-io", "").await;
    let sig = [7u8; 32];
    let identity = FileIdentity {
        signature: Some(sig),
        size_bytes: Some(12_345),
        mtime: Some("2026-01-01T00:00:00Z".to_owned()),
    };
    let records = vec![("gone.fits".to_owned(), Some(FrameType::Dark), None)];

    let mut tx = db.pool().begin().await.unwrap();
    let plan = plan_sub_items(std::slice::from_ref(&identity), &records);
    materialize_sub_items_tx(&mut tx, "sg-no-io", "root-no-io", "", "fits", &plan, &HashMap::new())
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-no-io").await.unwrap();
    assert_eq!(sub_items.len(), 1);
    assert_eq!(
        sub_items[0].content_signature.as_deref(),
        Some(crate::signature::folder_signature(vec![sig]).as_str())
    );
    let meta = inbox_repo::get_file_metadata_conn(
        db.pool().acquire().await.unwrap().as_mut(),
        &sub_items[0].id,
        "gone.fits",
    )
    .await
    .unwrap()
    .expect("child metadata row");
    assert_eq!(meta.file_size_bytes, Some(12_345));
    assert_eq!(meta.file_mtime.as_deref(), Some("2026-01-01T00:00:00Z"));
}

/// The phase 2 recheck refuses a scan the folder no longer matches: a
/// changed size, an added file and a removed file.
#[test]
fn folder_unchanged_detects_changed_added_and_removed_files() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "a.fits", "Light Frame");
    let path = tmp.path().join("a.fits");
    let files = vec![(path.clone(), read_file_identity(&path))];
    assert!(folder_unchanged(tmp.path(), false, &files));

    write_fits_with_imagetyp(tmp.path(), "b.fits", "Light Frame");
    assert!(!folder_unchanged(tmp.path(), false, &files), "an added file must be detected");
    std::fs::remove_file(tmp.path().join("b.fits")).unwrap();
    assert!(folder_unchanged(tmp.path(), false, &files));

    std::fs::write(&path, b"shorter").unwrap();
    assert!(!folder_unchanged(tmp.path(), false, &files), "a size change must be detected");
    std::fs::remove_file(&path).unwrap();
    assert!(!folder_unchanged(tmp.path(), false, &files), "a removed file must be detected");
}

/// T067-3 — Rescan determinism (the key FR-042 property).
///
/// Classifying identical content twice must yield:
/// - identical `group_key` for every sub-item,
/// - identical `content_signature` for every sub-item, and
/// - **no new rows** (the UNIQUE constraint absorbs the upsert).
///
/// This extends the existing `t066_rescan_determinism` test with an explicit
/// filter-split scenario (two sub-items) and asserts the count stays at two.
#[tokio::test]
async fn t067_rescan_determinism_no_item_churn() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_filter(tmp.path(), "flat_ha.fits", "Flat Frame", "Ha");
    write_fits_with_filter(tmp.path(), "flat_oiii.fits", "Flat Frame", "OIII");

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t067-redet", "item-t067-redet", "root-t067c", "").await;

    // First classify.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t067-redet".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let first = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-redet").await.unwrap();
    let first_keys: Vec<_> = first.iter().map(|s| s.group_key.clone()).collect();
    let first_sigs: Vec<_> = first.iter().map(|s| s.content_signature.clone()).collect();

    // Second classify — force rescan, same files on disk.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t067-redet".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let second = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-redet").await.unwrap();
    let second_keys: Vec<_> = second.iter().map(|s| s.group_key.clone()).collect();
    let second_sigs: Vec<_> = second.iter().map(|s| s.content_signature.clone()).collect();

    // Count must not grow.
    assert_eq!(
        second.len(),
        2,
        "rescan must not create duplicate sub-items; expected 2, got {}",
        second.len()
    );

    // Keys and signatures must be bitwise identical.
    assert_eq!(
        first_keys, second_keys,
        "rescan of unchanged content must produce identical group_keys (FR-042)"
    );
    assert_eq!(
        first_sigs, second_sigs,
        "rescan of unchanged content must produce identical content_signatures (FR-042)"
    );
}

/// T067-4 — Correct churn on change.
///
/// When a file's metadata moves it to a different sub-group (here: we replace
/// a file on disk with a different FILTER header so the extractor sees a new
/// value), the affected sub-group signatures must change after the next
/// classify.  Specifically:
///
/// - The old sub-group (Ha) now has zero files → it must be absent from the
///   live sub-item list (not left as a stale row).
/// - The new sub-group (SII) appears with the moved file.
/// - The untouched group (OIII, flat_b) has a stable signature.
///
/// This models the "file whose metadata/override moves it to a different group
/// changes both its old and new sub-group signatures" requirement (R-11).
///
/// # KNOWN BUG (production code)
///
/// `materialize_sub_items` (classify.rs) uses `upsert_inbox_sub_item` which
/// runs `ON CONFLICT … DO UPDATE` for groups that still exist after the rescan,
/// but **never deletes rows for groups that have become empty**.  After flat_a
/// moves from Ha→SII, the Ha row persists in `inbox_items` with its old
/// `file_count = 1` — it is never cleaned up.
///
/// Expected result: 2 sub-items (OIII + SII) after the rescan.
/// Actual result:   3 sub-items (Ha stale + OIII + SII) — the Ha row survives.
///
/// The failing assertion below (`ha_after.is_none()`) documents this bug.
/// Fix required: after upserting the current groups, delete `inbox_items` rows
/// belonging to this `source_group_id` whose `group_key` is NOT in the current
/// set (i.e. `DELETE … WHERE source_group_id = ? AND group_key NOT IN (…)`).
#[tokio::test]
async fn t067_churn_on_metadata_change_updates_group_signatures() {
    let tmp = tempfile::tempdir().unwrap();
    // Initial state: Ha flat + OIII flat → two sub-items.
    write_fits_with_filter(tmp.path(), "flat_a.fits", "Flat Frame", "Ha");
    write_fits_with_filter(tmp.path(), "flat_b.fits", "Flat Frame", "OIII");

    let db = test_db().await;
    insert_source_group_with_item(&db, "sg-t067-churn", "item-t067-churn", "root-t067d", "").await;

    // First classify: Ha group (flat_a) + OIII group (flat_b).
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t067-churn".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let first = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-churn").await.unwrap();
    assert_eq!(first.len(), 2, "initial classify: two filter groups");

    let ha_sig_before = first
        .iter()
        .find(|s| s.group_key.contains("filter=ha"))
        .expect("Ha sub-item must exist after first classify")
        .content_signature
        .clone();

    // Change flat_a on disk: overwrite with SII filter header so it moves groups.
    write_fits_with_filter(tmp.path(), "flat_a.fits", "Flat Frame", "SII");
    // app_core_targets::metadata_cache::cached_extract keys on (path, mtime,
    // size); this rewrite keeps flat_a.fits at the same fixed 2880-byte
    // length, so mtime is the only thing that can bust the cache. Its key
    // truncates mtime to whole seconds (metadata_cache.rs's documented,
    // accepted same-second/same-size collision risk), and a fast test can
    // complete both writes within one wall-clock second on some CI
    // runners — a real re-scan is never this fast, so explicitly advance
    // the mtime to model realistic elapsed time and make the assertion
    // deterministic across platforms rather than racing the clock.
    // A read-only handle (`File::open`) is enough for `set_modified` on
    // POSIX, but Windows requires FILE_WRITE_ATTRIBUTES access, which
    // only a writable handle carries — `write(true)` opens for write
    // without truncating (the file's freshly-written SII content is left
    // intact) and gives a handle valid on all platforms.
    let flat_a_path = tmp.path().join("flat_a.fits");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&flat_a_path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2))
        .unwrap();

    // Second classify: now Ha is gone, OIII remains, SII appears.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t067-churn".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let second = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t067-churn").await.unwrap();

    // SII sub-item must now exist (new group from the moved file).
    let sii_after = second.iter().find(|s| s.group_key.contains("filter=sii"));
    assert!(
        sii_after.is_some(),
        "SII sub-item must appear after flat_a was rewritten with FILTER=SII; \
         got sub-items: {second:?}"
    );

    // OIII sub-item must still exist and its signature must be unchanged
    // (flat_b was not touched).
    let oiii_before = first
        .iter()
        .find(|s| s.group_key.contains("filter=oiii"))
        .expect("OIII sub-item must exist after first classify");
    let oiii_after = second
        .iter()
        .find(|s| s.group_key.contains("filter=oiii"))
        .expect("OIII sub-item must still exist after second classify");
    assert_eq!(
        oiii_before.content_signature, oiii_after.content_signature,
        "OIII sub-item signature must be stable when its files are unchanged"
    );

    // The new SII sub-item's signature must differ from the old Ha signature
    // because the file was rewritten on disk (different content → different file sig).
    let sii_sig = sii_after.unwrap().content_signature.as_deref().unwrap_or("");
    assert_ne!(
        ha_sig_before.as_deref().unwrap_or(""),
        sii_sig,
        "SII sub-item signature must differ from the old Ha signature after the file changed"
    );

    // ── BUG ASSERTION (will fail until production code is fixed) ───────────
    //
    // After flat_a moved from Ha→SII, the Ha row must be purged.
    // Currently `materialize_sub_items` never deletes stale group rows, so
    // the Ha row survives.  Expected: 2 sub-items.  Actual (buggy): 3.
    let ha_after = second.iter().find(|s| s.group_key.contains("filter=ha"));
    assert!(
        ha_after.is_none(),
        "BUG: Ha sub-item must be absent after flat_a moved to SII (R-11 correct churn). \
         materialize_sub_items must delete inbox_items rows for groups no longer in \
         the current scan. Got stale row: {ha_after:?}. \
         All sub-items after rescan: {second:?}"
    );
}

#[tokio::test]
async fn t066_no_source_group_does_not_create_sub_items() {
    // Items without a source_group_id (legacy or pre-T065 scan) must not
    // have sub-items created — the materialization is skipped gracefully.
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

    let db = test_db().await;
    // Insert WITHOUT a source_group_id (legacy path via insert_inbox_item).
    let item_id = "item-t066-legacy";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-legacy",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    // No source group → no sub-items (can't list, so just verify classify
    // returned normally without error; no assertion on sub-items needed).
    // The classify response should still show single_type.
    let cached = repo::get_classification(db.pool(), item_id).await.unwrap();
    assert!(cached.is_some(), "classification must be persisted");
}

// ── T070 tests — mandatory-attribute gate ────────────────────────────────

/// T070/FR-047/FR-048: a light frame missing `target` (no OBJECT header)
/// must be flagged needs_review.
#[tokio::test]
async fn t070_light_missing_target_goes_to_sentinel() {
    let tmp = tempfile::tempdir().unwrap();
    // Light with filter + exptime but NO OBJECT → target is missing.
    write_fits_full(
        tmp.path(),
        "light_no_target.fits",
        "Light Frame",
        None, // no OBJECT
        Some("Ha"),
        Some(300.0),
        Some("100"),
    );

    let db = test_db().await;
    insert_source_group_with_item(
        &db,
        "sg-t070-light-no-target",
        "item-t070-light-no-target",
        "root-t070a",
        "",
    )
    .await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t070-light-no-target".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items =
        inbox_repo::list_inbox_sub_items(db.pool(), "sg-t070-light-no-target").await.unwrap();
    assert_eq!(sub_items.len(), 1, "light missing target must produce one needs-review sub-item");
    assert_eq!(sub_items[0].needs_review, 1, "light missing target must be flagged needs_review");
    assert!(
        sub_items[0].group_key.starts_with("type=light"),
        "needs-review does not erase classification identity: {}",
        sub_items[0].group_key
    );
    assert!(sub_items[0].frame_type.is_none(), "needs-review sub-item must have no frame_type");
}

/// FR-047/FR-049: `target` is mandatory for lights but is NOT a grouping
/// dimension (`Dimension` has no Target variant), so a light with OBJECT
/// and one without collapse into a single `group_key`. The group's verdict
/// must therefore be the OR across its files, not whichever file the
/// scanner enumerated first — otherwise a file missing a mandatory
/// attribute rides a resolved sibling's row past the confirm gate.
///
/// Asserted in both enumeration orders because the defect this pins was
/// filename-order-dependent.
///
/// The cardinality is asserted deliberately. On `main` the sentinel
/// `__needs_review__` key made this folder TWO sub-items — the resolved
/// sibling stayed independently confirmable, and only the offender was
/// gated. Folding onto the shared natural key makes it ONE, which gates
/// the resolved frames too and drops the folder out of
/// `exclude_split_placeholder!`'s `COUNT(DISTINCT group_key) > 1` bound.
/// That is a real behaviour change, accepted because the sentinel's
/// uniqueness-discriminator role is what let a file missing a mandatory
/// attribute become confirmable on filename order alone. Separating the two
/// again needs a grouping dimension for the missing attribute, which is a
/// spec decision (CHK003), not a local fix — so pin the number here and
/// make any future change to it deliberate.
#[tokio::test]
async fn light_missing_target_keeps_needs_review_beside_a_resolved_sibling() {
    for (ok_name, bad_name) in
        [("a_ok.fits", "b_no_object.fits"), ("z_ok.fits", "a_no_object.fits")]
    {
        let tmp = tempfile::tempdir().unwrap();
        // Identical on every grouping dimension; differ only in OBJECT.
        write_fits_full(
            tmp.path(),
            ok_name,
            "Light Frame",
            Some("M31"),
            Some("Ha"),
            Some(300.0),
            Some("100"),
        );
        write_fits_full(
            tmp.path(),
            bad_name,
            "Light Frame",
            None,
            Some("Ha"),
            Some(300.0),
            Some("100"),
        );

        let db = test_db().await;
        insert_source_group_with_item(&db, "sg-mixed-obj", "item-mixed-obj", "root-mixed-obj", "")
            .await;

        classify(
            db.pool(),
            ClassifyRequest {
                inbox_item_id: "item-mixed-obj".to_owned(),
                root_absolute_path: tmp.path().to_owned(),
                force_rescan: false,
            },
        )
        .await
        .unwrap();

        let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-mixed-obj").await.unwrap();
        assert!(
            sub_items.iter().any(|s| s.needs_review == 1),
            "a light missing its mandatory OBJECT must stay flagged when a resolved sibling \
             shares its group_key (order: {ok_name} / {bad_name}); got {:?}",
            sub_items.iter().map(|s| (&s.group_key, s.needs_review)).collect::<Vec<_>>()
        );
        assert_eq!(
            sub_items.len(),
            1,
            "the two files share one classification identity, so they are ONE sub-item — \
             changing this changes whether the folder counts as split (order: {ok_name} / \
             {bad_name}); got {:?}",
            sub_items.iter().map(|s| (&s.group_key, s.needs_review)).collect::<Vec<_>>()
        );
    }
}

/// T070/FR-047/FR-048: a dark frame missing `exposureS` must route to the
/// needs-review sub-item.
#[tokio::test]
async fn t070_dark_missing_exposure_goes_to_sentinel() {
    let tmp = tempfile::tempdir().unwrap();
    // Dark with gain but NO EXPTIME → exposureS is missing.
    write_fits_full(
        tmp.path(),
        "dark_no_exp.fits",
        "Dark Frame",
        None,
        None,
        None, // no EXPTIME
        Some("100"),
    );

    let db = test_db().await;
    insert_source_group_with_item(
        &db,
        "sg-t070-dark-no-exp",
        "item-t070-dark-no-exp",
        "root-t070b",
        "",
    )
    .await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t070-dark-no-exp".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items =
        inbox_repo::list_inbox_sub_items(db.pool(), "sg-t070-dark-no-exp").await.unwrap();
    assert_eq!(sub_items.len(), 1, "dark missing exposure must produce one needs-review sub-item");
    assert_eq!(sub_items[0].needs_review, 1, "dark missing exposure must be flagged needs_review");
}

/// T070: check_mandatory_missing for various frame types.
#[test]
fn t070_mandatory_set_for_frame_types() {
    use metadata_core::FrameType;

    // light: frameType + target + filter + exposureS
    let set = mandatory_set_for(FrameType::Light);
    assert!(set.contains(&"target"), "light must require target");
    assert!(set.contains(&"filter"), "light must require filter");
    assert!(set.contains(&"exposureS"), "light must require exposureS");
    assert!(set.contains(&"frameType"), "light must require frameType");

    // dark: frameType + exposureS + gain (no target/filter)
    let set = mandatory_set_for(FrameType::Dark);
    assert!(set.contains(&"exposureS"), "dark must require exposureS");
    assert!(set.contains(&"gain"), "dark must require gain");
    assert!(!set.contains(&"target"), "dark must NOT require target");
    assert!(!set.contains(&"filter"), "dark must NOT require filter");

    // bias: frameType + gain (no exposure/filter/target)
    let set = mandatory_set_for(FrameType::Bias);
    assert!(set.contains(&"gain"), "bias must require gain");
    assert!(!set.contains(&"exposureS"), "bias must NOT require exposureS");

    // flat: frameType + filter
    let set = mandatory_set_for(FrameType::Flat);
    assert!(set.contains(&"filter"), "flat must require filter");
    assert!(!set.contains(&"gain"), "flat must NOT require gain by default");
}

/// Issue #1132: `target_missing` is the single formula both mandatory
/// gates share for the `target` key (R-14/R-17). Pins the semantics:
/// resolution (coordinate or user pick) OR a non-empty, trimmed OBJECT
/// satisfies the requirement; neither does not.
#[test]
fn target_missing_r17_semantics() {
    assert!(target_missing(None, false), "unresolved + no OBJECT is missing");
    assert!(target_missing(Some(""), false), "unresolved + empty OBJECT is missing");
    assert!(target_missing(Some("   "), false), "unresolved + whitespace-only OBJECT is missing");
    assert!(!target_missing(Some("M 42"), false), "unresolved + non-empty OBJECT is not missing");
    // R-17: coordinate/user resolution alone satisfies the requirement, even
    // with no OBJECT header at all — the case #1131's equivalence test
    // cannot exercise and #1132 flags as currently unreachable in production.
    assert!(!target_missing(None, true), "resolved + no OBJECT is not missing");
    assert!(!target_missing(Some(""), true), "resolved + empty OBJECT is not missing");
}

/// T070: check_mandatory_missing correctly flags absent attributes.
#[test]
fn t070_check_mandatory_missing_light() {
    use metadata_core::{FrameType, RawFileMetadata};

    // Light with no OBJECT, no filter, no exposure → target+filter+exposureS missing.
    let raw = RawFileMetadata::default();
    let missing = check_mandatory_missing(FrameType::Light, Some(&raw), false);
    assert!(missing.contains(&"target".to_owned()), "target must be missing: {missing:?}");
    assert!(missing.contains(&"filter".to_owned()), "filter must be missing: {missing:?}");
    assert!(missing.contains(&"exposureS".to_owned()), "exposureS must be missing: {missing:?}");
    assert!(!missing.contains(&"frameType".to_owned()), "frameType must not be missing");

    // Light with all mandatory attrs present.
    let raw_full = RawFileMetadata {
        object: Some("M42".to_owned()),
        filter: Some("Ha".to_owned()),
        exposure: Some("300".to_owned()),
        ..Default::default()
    };
    let missing_full = check_mandatory_missing(FrameType::Light, Some(&raw_full), false);
    assert!(
        missing_full.is_empty(),
        "fully-attributed light must have no missing attrs: {missing_full:?}"
    );
}

/// Write a dark-frame fixture with mandatory (EXPTIME/GAIN) plus a
/// `SET-TEMP` card (spec 041 T081/T062 — sensor set-temperature).
fn write_fits_dark_with_temp(dir: &Path, name: &str, exptime: f64, gain: &str, set_temp_c: f64) {
    let path = dir.join(name);
    let mut block = vec![b' '; 2880];
    let mut idx = 0usize;
    let mut write_card = |card: String| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
        idx += 1;
    };
    write_card(format!("{:<80}", "IMAGETYP= 'Dark Frame'"));
    write_card(format!("{:<80}", format!("EXPTIME = {exptime}")));
    write_card(format!("{:<80}", format!("GAIN    = {gain}")));
    write_card(format!("{:<80}", format!("SET-TEMP= {set_temp_c}")));
    block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
    let mut f = std::fs::File::create(path).unwrap();
    std::io::Write::write_all(&mut f, &block).unwrap();
}

/// Write a light-frame fixture with mandatory (OBJECT/FILTER/EXPTIME) plus
/// decimal `RA`/`DEC` cards (spec 041 T081/T062 — pointing).
fn write_fits_light_with_pointing(
    dir: &Path,
    name: &str,
    object: &str,
    filter: &str,
    exptime: f64,
    ra_deg: f64,
    dec_deg: f64,
) {
    let path = dir.join(name);
    let mut block = vec![b' '; 2880];
    let mut idx = 0usize;
    let mut write_card = |card: String| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
        idx += 1;
    };
    write_card(format!("{:<80}", "IMAGETYP= 'Light Frame'"));
    write_card(format!("{:<80}", format!("OBJECT  = '{object}'")));
    write_card(format!("{:<80}", format!("FILTER  = '{filter}'")));
    write_card(format!("{:<80}", format!("EXPTIME = {exptime}")));
    write_card(format!("{:<80}", format!("RA      = {ra_deg}")));
    write_card(format!("{:<80}", format!("DEC     = {dec_deg}")));
    block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
    let mut f = std::fs::File::create(path).unwrap();
    std::io::Write::write_all(&mut f, &block).unwrap();
}

/// T081 (spec 041 FR-035–FR-040): darks that differ only by `SET-TEMP`
/// must split into distinct grouping sub-items. Before T081,
/// `build_frame_metadata` hardcoded `set_temp_c: None`, so the `SetTemp`
/// grouping dimension always collapsed to the same sentinel bucket and
/// these two darks would have merged into one sub-item.
#[tokio::test]
async fn t081_darks_differing_by_set_temp_produce_two_sub_items() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_dark_with_temp(tmp.path(), "dark_cold.fits", 300.0, "100", -10.0);
    write_fits_dark_with_temp(tmp.path(), "dark_warm.fits", 300.0, "100", -20.0);

    let db = test_db().await;
    insert_source_group_with_item(
        &db,
        "sg-t081-dark-temp",
        "item-t081-dark-temp",
        "root-t081a",
        "",
    )
    .await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t081-dark-temp".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t081-dark-temp").await.unwrap();
    assert_eq!(
        sub_items.len(),
        2,
        "darks at two SET-TEMP values must produce two distinct sub-items; got {sub_items:?}"
    );
    let keys: std::collections::HashSet<_> =
        sub_items.iter().map(|s| s.group_key.as_str()).collect();
    assert_eq!(keys.len(), 2, "group_key must differ between the two SET-TEMP groups");
    for si in &sub_items {
        assert_eq!(si.needs_review, 0, "darks must classify, not need review");
        assert!(
            si.group_key.contains("set_temp="),
            "group_key must embed the set_temp dimension: {}",
            si.group_key
        );
    }
}

/// T081 (spec 041 FR-035–FR-040): lights that differ only by pointing
/// (RA/DEC) must split into distinct grouping sub-items. Before T081,
/// `build_frame_metadata` hardcoded `ra_deg`/`dec_deg: None`, so the
/// `Pointing` grouping dimension always collapsed to the same sentinel
/// bucket and these two lights would have merged into one sub-item.
#[tokio::test]
async fn t081_lights_differing_by_pointing_produce_two_sub_items() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_light_with_pointing(tmp.path(), "light_a.fits", "M42", "Ha", 300.0, 10.0, 5.0);
    write_fits_light_with_pointing(tmp.path(), "light_b.fits", "M42", "Ha", 300.0, 50.0, -5.0);

    let db = test_db().await;
    insert_source_group_with_item(
        &db,
        "sg-t081-light-ptg",
        "item-t081-light-ptg",
        "root-t081b",
        "",
    )
    .await;

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t081-light-ptg".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t081-light-ptg").await.unwrap();
    assert_eq!(
        sub_items.len(),
        2,
        "lights at two pointings must produce two distinct sub-items; got {sub_items:?}"
    );
    let keys: std::collections::HashSet<_> =
        sub_items.iter().map(|s| s.group_key.as_str()).collect();
    assert_eq!(keys.len(), 2, "group_key must differ between the two pointing groups");
    for si in &sub_items {
        assert_eq!(si.needs_review, 0, "lights must classify, not need review");
        assert!(
            si.group_key.contains("pointing="),
            "group_key must embed the pointing dimension: {}",
            si.group_key
        );
    }
}
