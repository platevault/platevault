// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// ── Inbox classify fixes, w2r3 (5xe6z, opp4w, yiq2w, cdth7, bqtq3, sew65) ─

use super::*;

/// A database in a file, so a second connection reads what is committed.
async fn file_db(dir: &Path) -> Database {
    let url = format!("sqlite://{}?mode=rwc", dir.join("inbox6.db").display());
    let db = Database::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    db
}

async fn insert_legacy_item(db: &Database, id: &str) {
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id,
            root_id: "root-legacy",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();
}

fn force(item: &str, root: &Path) -> ClassifyRequest {
    ClassifyRequest {
        inbox_item_id: item.to_owned(),
        root_absolute_path: root.to_owned(),
        force_rescan: true,
    }
}

/// astro_plan-opp4w: a failed restore of a manual frame type fails the
/// rescan, and a fresh connection still reads the saved type.
#[tokio::test]
async fn failed_restore_keeps_the_manual_type() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(dir.path()).await;
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
    insert_legacy_item(&db, "item-opp4w").await;
    classify(db.pool(), force("item-opp4w", tmp.path())).await.unwrap();
    repo::set_overrides(db.pool(), "item-opp4w", "light_a.fits", Some("dark"), None, None, None)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_restore BEFORE UPDATE ON inbox_classification_evidence \
         WHEN NEW.manual_override IS NOT NULL \
         BEGIN SELECT RAISE(ABORT, 'injected: restore failed'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = classify(db.pool(), force("item-opp4w", tmp.path()))
        .await
        .expect_err("a failed restore must fail the rescan");
    assert_eq!(err.code, ErrorCode::InternalDatabase, "{err:?}");

    let fresh = file_db(dir.path()).await;
    let saved: Option<String> = sqlx::query_scalar(
        "SELECT manual_override FROM inbox_classification_evidence \
         WHERE inbox_item_id = 'item-opp4w' AND relative_file_path = 'light_a.fits'",
    )
    .fetch_one(fresh.pool())
    .await
    .unwrap();
    assert_eq!(saved.as_deref(), Some("dark"));
}

/// astro_plan-yiq2w: a rejected child insert fails the group command,
/// and the old children and count stay.
#[tokio::test]
async fn rejected_child_insert_fails_the_group_command() {
    let db = test_db().await;
    let sg = "sg-yiq2w";
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    insert_source_group_with_item(&db, sg, "item-yiq2w", "root-yiq2w", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
    let before = classify_state(&db, sg).await;
    sqlx::query(
        "CREATE TRIGGER fail_child BEFORE INSERT ON inbox_items \
         BEGIN SELECT RAISE(ABORT, 'injected: child insert failed'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = classify_source_group(db.pool(), sg, tmp.path())
        .await
        .expect_err("a rejected child insert must fail the command");
    assert_eq!(err.code, ErrorCode::InternalDatabase, "{err:?}");
    assert_eq!(classify_state(&db, sg).await, before, "no child or count change");
}

fn keys(rows: &[persistence_inbox::repositories::inbox::InboxItemRow]) -> Vec<String> {
    let mut k: Vec<String> = rows.iter().map(|r| r.group_key.clone()).collect();
    k.sort();
    k
}

/// astro_plan-cdth7: the group command and a child classify skip the
/// same masters, so group, child, group on an unchanged folder gives
/// the same children each time.
#[tokio::test]
async fn master_membership_is_the_same_from_every_entry() {
    let db = test_db().await;
    let sg = "sg-cdth7";
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");
    insert_source_group_with_item(&db, sg, "item-cdth7", "root-cdth7", "").await;
    store_scanned_masters(&db, "root-cdth7", tmp.path()).await;

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let first = keys(&inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap());
    // The master is its own inbox item (the scan stores it), never a child.
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].starts_with("type=light"), "{first:?}");
    let rows = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    let light = rows.iter().find(|r| r.group_key.starts_with("type=light")).unwrap();

    classify(db.pool(), force(&light.id, tmp.path())).await.unwrap();
    let after_child = keys(&inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap());
    assert_eq!(after_child, first, "a child classify keeps the same children");

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let again = keys(&inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap());
    assert_eq!(again, first);
}

/// astro_plan-bqtq3: the first split of a group reads the frame type
/// saved on its legacy item, groups with it and seeds the child.
#[tokio::test]
async fn first_split_uses_the_legacy_items_saved_type() {
    let db = test_db().await;
    let (sg, item) = ("sg-bqtq3", "item-bqtq3");
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    insert_source_group_with_item(&db, sg, item, "root-bqtq3", "").await;
    inbox_repo::update_inbox_item_state(db.pool(), item, "plan_open").await.unwrap();
    classify(db.pool(), force(item, tmp.path())).await.unwrap();
    repo::set_overrides(db.pool(), item, "light_a.fits", Some("bias"), None, None, None)
        .await
        .unwrap();

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let rows = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].group_key.starts_with("type=bias"), "{}", rows[0].group_key);
    let evidence = inbox_repo::list_evidence(db.pool(), &rows[0].id).await.unwrap();
    assert_eq!(evidence[0].manual_override.as_deref(), Some("bias"), "{evidence:#?}");
}

/// astro_plan-sew65: after a child rescan a light with no FILTER keeps
/// its header type and asks for the filter, not the frame type.
#[tokio::test]
async fn child_rescan_keeps_the_header_type_of_a_review_file() {
    let db = test_db().await;
    let sg = "sg-sew65";
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        None,
        Some(300.0),
        None,
    );
    insert_source_group_with_item(&db, sg, "item-sew65", "root-sew65", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let child = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap().remove(0);

    classify(db.pool(), force(&child.id, tmp.path())).await.unwrap();

    let child = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap().remove(0);
    let files = crate::metadata::get_inbox_item_metadata(db.pool(), &child.id).await.unwrap();
    assert_eq!(files[0].image_typ.as_deref(), Some("Light Frame"));
    assert_eq!(files[0].frame_type_effective.as_deref(), Some("light"));
    assert!(files[0].missing_mandatory.iter().any(|k| k == "filter"), "{files:#?}");
    assert!(!files[0].missing_mandatory.iter().any(|k| k == "frameType"), "{files:#?}");
}

/// The group's evidence rows, by file: (item, raw, source, manual).
async fn group_evidence(
    db: &Database,
    sg: &str,
) -> Vec<(String, Option<String>, String, Option<String>)> {
    let mut out = Vec::new();
    for child in inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap() {
        for ev in inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap() {
            out.push((ev.relative_file_path, ev.raw_value, ev.evidence_source, ev.manual_override));
        }
    }
    out.sort();
    out
}

/// Review 2115-1, blocker 1: a master-named file whose header the scan
/// could not read has no master row, so it stays a child of its
/// folder from both entry points instead of vanishing.
#[tokio::test]
async fn unread_master_named_file_stays_a_child() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
    std::fs::write(tmp.path().join("masterDark.fits"), b"not a fits header").unwrap();

    for (sg, by_group) in [("sg-unread-g", true), ("sg-unread-i", false)] {
        let db = test_db().await;
        insert_source_group_with_item(&db, sg, "item-unread", "root-unread", "").await;
        assert!(
            store_scanned_masters(&db, "root-unread", tmp.path()).await.is_empty(),
            "the scan extracts no master from an unreadable header"
        );
        if by_group {
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        } else {
            classify(db.pool(), force("item-unread", tmp.path())).await.unwrap();
        }
        let files: Vec<String> = group_evidence(&db, sg).await.into_iter().map(|e| e.0).collect();
        assert_eq!(files, ["light_a.fits", "masterDark.fits"], "{sg}: no file is hidden");
    }
}

/// Review 2115-1, blocker 1: a valid master added since the last scan
/// has no row of its own yet, so it stays a child until a scan stores it.
#[tokio::test]
async fn master_added_since_the_scan_stays_a_child() {
    let db = test_db().await;
    let sg = "sg-new-master";
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
    insert_source_group_with_item(&db, sg, "item-new-master", "root-new-master", "").await;
    store_scanned_masters(&db, "root-new-master", tmp.path()).await;
    write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let files: Vec<String> = group_evidence(&db, sg).await.into_iter().map(|e| e.0).collect();
    assert_eq!(files, ["light_a.fits", "master_dark.fits"]);

    // Once a scan stores it, the master leaves the children.
    store_scanned_masters(&db, "root-new-master", tmp.path()).await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let files: Vec<String> = group_evidence(&db, sg).await.into_iter().map(|e| e.0).collect();
    assert_eq!(files, ["light_a.fits"]);
}

/// Review 2115-1, blocker 2: before masters left the children, a
/// master could be a child with a saved correction. The rescan after
/// the upgrade keeps that child and its correction, from both entries.
#[tokio::test]
async fn upgrade_keeps_a_correction_on_an_old_master_child() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

    for (sg, by_group) in [("sg-upg-g", true), ("sg-upg-i", false)] {
        let db = test_db().await;
        let root = "root-upg";
        insert_source_group_with_item(&db, sg, "item-upg", root, "").await;
        // The pre-upgrade rows: the master as a child of the folder,
        // with an evidence-only correction.
        let old = format!("{sg}-old-dark");
        inbox_repo::upsert_inbox_sub_item(
            db.pool(),
            &inbox_repo::UpsertInboxSubItem {
                id: &old,
                root_id: root,
                relative_path: "",
                source_group_id: sg,
                group_key: "type=dark",
                group_label: "(root) · dark",
                frame_type: Some("dark"),
                content_signature: "old",
                file_count: 1,
                lane: "fits",
                needs_review: false,
            },
        )
        .await
        .unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        repo::insert_evidence_batch(
            &mut conn,
            &[repo::InsertEvidence {
                id: &format!("{sg}-ev"),
                inbox_item_id: &old,
                relative_file_path: "master_dark.fits",
                frame_type: Some("dark"),
                evidence_source: "imagetyp_header",
                raw_value: Some("Master Dark"),
                unclassified: false,
                manual_override: None,
                is_master: true,
                master_detector: None,
            }],
        )
        .await
        .unwrap();
        drop(conn);
        repo::set_overrides(db.pool(), &old, "master_dark.fits", Some("bias"), None, None, None)
            .await
            .unwrap();
        store_scanned_masters(&db, root, tmp.path()).await;

        if by_group {
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        } else {
            let rows = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
            // The correction regroups the file as bias, so the old dark
            // child is retired and the classify says so.
            let err = classify(db.pool(), force(&rows[0].id, tmp.path()))
                .await
                .expect_err("the old dark child is regrouped");
            assert_eq!(err.code, ErrorCode::InboxItemNotFound, "{err:?}");
            let saved: Vec<_> =
                group_evidence(&db, sg).await.into_iter().filter_map(|e| e.3).collect();
            assert_eq!(saved, ["bias"], "{sg}: the child classify kept the correction");
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        }

        let saved: Vec<_> = group_evidence(&db, sg)
            .await
            .into_iter()
            .filter(|e| e.3.is_some())
            .map(|e| (e.0, e.3))
            .collect();
        assert_eq!(
            saved,
            [("master_dark.fits".to_owned(), Some("bias".to_owned()))],
            "{sg}: the correction is never dropped"
        );
    }
}

/// astro_plan-bqtq3: a legacy item's saved frame type survives a
/// first split started by the item command, and the next group
/// command keeps both the child's key and its saved correction.
#[tokio::test]
async fn item_split_keeps_the_legacy_items_saved_type() {
    let db = test_db().await;
    let (sg, item) = ("sg-bqtq3-i", "item-bqtq3-i");
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    insert_source_group_with_item(&db, sg, item, "root-bqtq3-i", "").await;
    // A legacy row with evidence and a saved type, not split yet.
    inbox_repo::update_inbox_item_state(db.pool(), item, "plan_open").await.unwrap();
    classify(db.pool(), force(item, tmp.path())).await.unwrap();
    repo::set_overrides(db.pool(), item, "light_a.fits", Some("bias"), None, None, None)
        .await
        .unwrap();
    inbox_repo::update_inbox_item_state(db.pool(), item, "pending_classification").await.unwrap();

    classify(db.pool(), force(item, tmp.path())).await.unwrap();
    let after_item = group_evidence_with_keys(&db, sg).await;
    assert_eq!(after_item.len(), 1, "{after_item:?}");
    assert!(after_item[0].0.starts_with("type=bias"), "{after_item:?}");
    assert_eq!(after_item[0].1.as_deref(), Some("bias"), "item: correction saved");

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let after_group = group_evidence_with_keys(&db, sg).await;
    assert_eq!(after_group.len(), 1, "{after_group:?}");
    assert!(after_group[0].0.starts_with("type=bias"), "{after_group:?}");
    assert_eq!(after_group[0].1.as_deref(), Some("bias"), "group: correction saved");
}

/// (child group key, manual type) of every evidence row of the group.
async fn group_evidence_with_keys(db: &Database, sg: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for child in inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap() {
        for ev in inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap() {
            out.push((child.group_key.clone(), ev.manual_override));
        }
    }
    out
}

/// Review 2115-2, finding 2: a filter-only or exposure-only edit on
/// an old master child keeps the file on its child, from both entry
/// points, and the child still reads the saved value.
#[tokio::test]
async fn upgrade_keeps_a_value_edit_on_an_old_master_child() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_full(
        tmp.path(),
        "light_a.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some(300.0),
        None,
    );
    write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

    for (sg, by_group, filter, exposure) in [
        ("sg-val-gf", true, Some("Ha"), None),
        ("sg-val-if", false, Some("Ha"), None),
        ("sg-val-ge", true, None, Some(30.0)),
        ("sg-val-ie", false, None, Some(30.0)),
    ] {
        let db = test_db().await;
        let root = "root-val";
        insert_source_group_with_item(&db, sg, "item-val", root, "").await;
        let old = format!("{sg}-old-dark");
        inbox_repo::upsert_inbox_sub_item(
            db.pool(),
            &inbox_repo::UpsertInboxSubItem {
                id: &old,
                root_id: root,
                relative_path: "",
                source_group_id: sg,
                group_key: "type=dark",
                group_label: "(root) · dark",
                frame_type: Some("dark"),
                content_signature: "old",
                file_count: 1,
                lane: "fits",
                needs_review: false,
            },
        )
        .await
        .unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        repo::insert_evidence_batch(
            &mut conn,
            &[repo::InsertEvidence {
                id: &format!("{sg}-ev"),
                inbox_item_id: &old,
                relative_file_path: "master_dark.fits",
                frame_type: Some("dark"),
                evidence_source: "imagetyp_header",
                raw_value: Some("Master Dark"),
                unclassified: false,
                manual_override: None,
                is_master: true,
                master_detector: None,
            }],
        )
        .await
        .unwrap();
        drop(conn);
        repo::set_overrides(db.pool(), &old, "master_dark.fits", None, filter, exposure, None)
            .await
            .unwrap();
        store_scanned_masters(&db, root, tmp.path()).await;

        if by_group {
            classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
        } else if let Err(err) = classify(db.pool(), force(&old, tmp.path())).await {
            // The value can regroup the file under a new key; the old
            // child is then retired, which is the only error allowed.
            assert_eq!(err.code, ErrorCode::InboxItemNotFound, "{sg}: {err:?}");
        }

        let mut owner = None;
        for child in inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap() {
            for ev in inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap() {
                if ev.relative_file_path == "master_dark.fits" {
                    owner = Some(ev);
                }
            }
        }
        let ev = owner.unwrap_or_else(|| panic!("{sg}: a child still owns the file"));
        assert_eq!(ev.override_filter.as_deref(), filter, "{sg}");
        assert_eq!(ev.override_exposure_s, exposure, "{sg}");
    }
}

/// Review 2115-1, blocker 3: an edit never rewrites a file's recorded
/// header. The edited light keeps its raw `Light Frame`, an untouched
/// sibling keeps its raw `mystery`, and a file with no assigned type
/// has no header source, from the group command and after the edit.
#[tokio::test]
async fn an_edit_keeps_every_files_scanned_header() {
    use contracts_core::inbox::{InboxReclassifyFileOverride, InboxReclassifyV2Request};
    let db = test_db().await;
    let sg = "sg-raw-header";
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_a.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "odd_b.fits", "mystery");
    insert_source_group_with_item(&db, sg, "item-raw", "root-raw", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let expect_odd = ("odd_b.fits".to_owned(), Some("mystery".to_owned()), "none".to_owned(), None);
    let after_group = group_evidence(&db, sg).await;
    assert_eq!(after_group[1], expect_odd, "no type, no header source: {after_group:#?}");

    let mut props = std::collections::HashMap::new();
    props.insert("frameType".to_owned(), serde_json::json!("bias").into());
    crate::reclassify::reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: tmp.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg.to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "light_a.fits".to_owned(),
                properties: props,
            }],
            bulk: vec![],
        },
    )
    .await
    .unwrap();

    let after_edit = group_evidence(&db, sg).await;
    assert_eq!(
        after_edit,
        [
            (
                "light_a.fits".to_owned(),
                Some("Light Frame".to_owned()),
                "manual_override".to_owned(),
                Some("bias".to_owned())
            ),
            expect_odd,
        ],
        "{after_edit:#?}"
    );
}
