// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// ── astro_plan-2xe8i review 5: group fence, plan links, stale, preview ────

use super::*;

fn force(item: &str, root: &Path) -> ClassifyRequest {
    ClassifyRequest {
        inbox_item_id: item.to_owned(),
        root_absolute_path: root.to_owned(),
        force_rescan: true,
    }
}

/// A complete light: type, target, filter, exposure and date.
fn write_complete_light(dir: &Path, name: &str) {
    write_complete_frame(dir, name, "Light Frame");
}

/// A light's header cards with `imagetyp` as its frame type.
fn write_complete_frame(dir: &Path, name: &str, imagetyp: &str) {
    let mut block = vec![b' '; 2880];
    let typ = format!("IMAGETYP= '{imagetyp}'");
    let cards = [
        typ.as_str(),
        "OBJECT  = 'M42'",
        "FILTER  = 'Ha'",
        "EXPTIME = 300.0",
        "DATE-OBS= '2025-10-10T22:00:00'",
    ];
    for (i, card) in cards.iter().enumerate() {
        let line = format!("{card:<80}");
        block[i * 80..i * 80 + 80].copy_from_slice(line.as_bytes());
    }
    block[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
    std::fs::write(dir.join(name), &block).unwrap();
}

async fn children(
    db: &Database,
    sg: &str,
) -> Vec<persistence_inbox::repositories::inbox::InboxItemRow> {
    inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap()
}

fn child_of<'a>(
    rows: &'a [persistence_inbox::repositories::inbox::InboxItemRow],
    prefix: &str,
) -> &'a persistence_inbox::repositories::inbox::InboxItemRow {
    rows.iter().find(|c| c.group_key.starts_with(prefix)).unwrap()
}

/// Finding 1: a group scan that read the folder before another scan
/// committed is stale; it never deletes the newer child or its edit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_group_scan_keeps_the_newer_child_and_its_edit() {
    let db = test_db().await;
    let sg = "sg-r5-fence";
    let tmp = tempfile::tempdir().unwrap();
    write_complete_light(tmp.path(), "light_a.fits");
    insert_source_group_with_item(&db, sg, "item-r5-fence", "root-r5-fence", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let (pool, folder) = (db.pool().clone(), tmp.path().to_owned());
    test_hooks::set(test_hooks::Point::AfterRecheck, sg, move || {
        write_fits_full(&folder, "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
        block_on_db(classify_source_group(&pool, "sg-r5-fence", &folder)).unwrap();
        let rows = block_on_db(inbox_repo::list_inbox_sub_items(&pool, "sg-r5-fence")).unwrap();
        let dark = child_of(&rows, "type=dark").id.clone();
        block_on_db(repo::set_overrides(
            &pool,
            &dark,
            "dark_b.fits",
            Some("dark"),
            None,
            None,
            None,
        ))
        .unwrap();
    });
    let err = classify_source_group(db.pool(), sg, tmp.path())
        .await
        .expect_err("the older scan must be stale");
    assert_eq!(err.code, ErrorCode::ClassificationStale, "{err:?}");

    let rows = children(&db, sg).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    let dark = child_of(&rows, "type=dark");
    let evidence = inbox_repo::list_evidence(db.pool(), &dark.id).await.unwrap();
    assert_eq!(evidence.len(), 1, "{evidence:#?}");
    assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
}

/// A light and a dark child, with a plan linking the light; then a
/// second light joins the folder, so any rescan of the light would
/// change its count.
async fn linked_light(db: &Database, sg: &str) -> (tempfile::TempDir, String) {
    use persistence_plans::repositories::plans;
    let tmp = tempfile::tempdir().unwrap();
    write_complete_light(tmp.path(), "light_a.fits");
    write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
    insert_source_group_with_item(db, sg, &format!("item-{sg}"), &format!("root-{sg}"), "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let light = child_of(&children(db, sg).await, "type=light").id.clone();
    let plan_id = format!("plan-{sg}");
    plans::insert_plan(
        db.pool(),
        &plans::InsertPlan {
            id: &plan_id,
            title: "Test plan",
            origin: "inbox",
            origin_path: None,
            plan_type: "split",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    inbox_repo::insert_plan_link_conn(
        db.pool().acquire().await.unwrap().as_mut(),
        &light,
        &plan_id,
    )
    .await
    .unwrap();
    inbox_repo::update_inbox_item_state(db.pool(), &light, "plan_open").await.unwrap();
    write_complete_light(tmp.path(), "light_c.fits");
    (tmp, light)
}

async fn linked_snapshot(db: &Database, id: &str) -> String {
    let row = inbox_repo::get_inbox_item(db.pool(), id).await.unwrap();
    let evidence = inbox_repo::list_evidence(db.pool(), id).await.unwrap();
    let files: Vec<&str> = evidence.iter().map(|e| e.relative_file_path.as_str()).collect();
    format!(
        "{} {} {} {:?} {:?}",
        row.state, row.file_count, row.group_key, row.content_signature, files
    )
}

/// Finding 2: a direct rescan of a plan-linked child is refused and
/// changes nothing.
#[tokio::test]
async fn direct_rescan_of_a_linked_child_is_refused() {
    let db = test_db().await;
    let sg = "sg-r5-link-direct";
    let (tmp, light) = linked_light(&db, sg).await;
    let before = linked_snapshot(&db, &light).await;
    let err = classify(db.pool(), force(&light, tmp.path()))
        .await
        .expect_err("a linked child must not be rescanned");
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "{err:?}");
    assert_eq!(linked_snapshot(&db, &light).await, before);
    assert!(before.starts_with("plan_open 1 "), "{before}");
}

/// Every child of the group, with its files and manual types.
async fn group_snapshot(db: &Database, sg: &str) -> String {
    let mut out = Vec::new();
    for row in children(db, sg).await {
        out.push(linked_snapshot(db, &row.id).await);
        let evidence = inbox_repo::list_evidence(db.pool(), &row.id).await.unwrap();
        let manual: Vec<_> = evidence
            .iter()
            .map(|e| (e.relative_file_path.clone(), e.manual_override.clone()))
            .collect();
        out.push(format!("{} {manual:?}", row.id));
    }
    out.sort();
    out.join("\n")
}

/// Finding 2 (review 5) and the review-6 ruling: rescanning the
/// linked child's sibling is refused and changes no row.
#[tokio::test]
async fn sibling_rescan_of_a_linked_group_is_refused() {
    let db = test_db().await;
    let sg = "sg-r5-link-sibling";
    let (tmp, light) = linked_light(&db, sg).await;
    let before = group_snapshot(&db, sg).await;
    let dark = child_of(&children(&db, sg).await, "type=dark").id.clone();
    let err = classify(db.pool(), force(&dark, tmp.path()))
        .await
        .expect_err("a group with a linked child must not be rescanned");
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "{err:?}");
    assert_eq!(group_snapshot(&db, sg).await, before);
    assert!(linked_snapshot(&db, &light).await.starts_with("plan_open 1 "));
}

/// Finding 2 (review 5) and the review-6 ruling: the source-group
/// command is refused and changes no row.
#[tokio::test]
async fn group_rescan_of_a_linked_group_is_refused() {
    let db = test_db().await;
    let sg = "sg-r5-link-group";
    let (tmp, _light) = linked_light(&db, sg).await;
    let before = group_snapshot(&db, sg).await;
    let err = classify_source_group(db.pool(), sg, tmp.path())
        .await
        .expect_err("a group with a linked child must not be rescanned");
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "{err:?}");
    assert_eq!(group_snapshot(&db, sg).await, before);
}

/// Review 6 blocker 1: the dark sibling's file is saved as `light`
/// with light grouping metadata, so a rescan would move it into the
/// linked light child and delete the sibling. Every entry refuses
/// before any write; both children and the saved type survive.
#[tokio::test]
async fn regroup_into_a_linked_child_is_refused() {
    let db = test_db().await;
    let sg = "sg-r6-into-linked";
    let (tmp, _light) = linked_light(&db, sg).await;
    std::fs::remove_file(tmp.path().join("light_c.fits")).unwrap();
    write_complete_frame(tmp.path(), "dark_b.fits", "Dark Frame");
    let dark = child_of(&children(&db, sg).await, "type=dark").id.clone();
    repo::set_overrides(db.pool(), &dark, "dark_b.fits", Some("light"), None, None, None)
        .await
        .unwrap();
    let before = group_snapshot(&db, sg).await;
    assert!(before.contains("Some(\"light\")"), "{before}");

    let err = classify_source_group(db.pool(), sg, tmp.path()).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "group: {err:?}");
    let err = classify(db.pool(), force(&dark, tmp.path())).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "sibling: {err:?}");
    assert_eq!(group_snapshot(&db, sg).await, before);
    assert_eq!(children(&db, sg).await.len(), 2);
}

/// Review 6 blocker 2: the linked light's own file now reads as a
/// dark of another size, so a rescan would list it in a second
/// child. The rescan refuses; the path keeps exactly one owner.
#[tokio::test]
async fn regroup_out_of_a_linked_child_is_refused() {
    let db = test_db().await;
    let sg = "sg-r6-out-of-linked";
    let (tmp, light) = linked_light(&db, sg).await;
    std::fs::remove_file(tmp.path().join("light_c.fits")).unwrap();
    write_fits_full(tmp.path(), "light_a.fits", "Dark Frame", None, None, Some(300.0), None);
    let before = group_snapshot(&db, sg).await;

    let err = classify_source_group(db.pool(), sg, tmp.path()).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "group: {err:?}");
    let err = classify(db.pool(), force(&light, tmp.path())).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan, "child: {err:?}");
    assert_eq!(group_snapshot(&db, sg).await, before);
    let mut owners = 0;
    for row in children(&db, sg).await {
        let evidence = inbox_repo::list_evidence(db.pool(), &row.id).await.unwrap();
        owners += evidence.iter().filter(|e| e.relative_file_path == "light_a.fits").count();
    }
    assert_eq!(owners, 1, "light_a.fits must have one owner");
}

/// Review 6 blocker 3: a `reclassify_v2` that collected its records
/// before a group scan committed a new child is stale; it never
/// deletes the newer child or its saved type.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_reclassify_keeps_the_newer_child_and_its_edit() {
    use contracts_core::inbox::InboxReclassifyV2Request;
    let db = test_db().await;
    let sg = "sg-r6-reclassify";
    let tmp = tempfile::tempdir().unwrap();
    write_complete_light(tmp.path(), "light_a.fits");
    insert_source_group_with_item(&db, sg, "item-r6-recl", "root-r6-recl", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let (pool, folder) = (db.pool().clone(), tmp.path().to_owned());
    test_hooks::set(test_hooks::Point::ReadWorker, sg, move || {
        write_fits_full(&folder, "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
        block_on_db(classify_source_group(&pool, "sg-r6-reclassify", &folder)).unwrap();
        let rows =
            block_on_db(inbox_repo::list_inbox_sub_items(&pool, "sg-r6-reclassify")).unwrap();
        let dark = child_of(&rows, "type=dark").id.clone();
        block_on_db(repo::set_overrides(
            &pool,
            &dark,
            "dark_b.fits",
            Some("dark"),
            None,
            None,
            None,
        ))
        .unwrap();
    });
    let err = crate::reclassify::reclassify_v2(
        db.pool(),
        InboxReclassifyV2Request {
            root_absolute_path: tmp.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg.to_owned()),
            inbox_item_id: None,
            overrides: vec![],
            bulk: vec![],
        },
    )
    .await
    .expect_err("the older reclassify must be stale");
    assert_eq!(err.code, ErrorCode::ClassificationStale, "{err:?}");

    let rows = children(&db, sg).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    let dark = child_of(&rows, "type=dark");
    let evidence = inbox_repo::list_evidence(db.pool(), &dark.id).await.unwrap();
    assert_eq!(evidence.len(), 1, "{evidence:#?}");
    assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
}

/// Review 7 blocker: a plan opens on another connection after
/// `reclassify_v2` passed its first plan check but before its edit
/// is written. The call is refused and the saved frame type, on the
/// evidence row and in the durable override table, stays `dark`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_reclassify_keeps_the_saved_frame_type() {
    use contracts_core::inbox::{InboxReclassifyFileOverride, InboxReclassifyV2Request};
    use persistence_plans::repositories::plans;
    let sg = "sg-r7-staged";
    let db_dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", db_dir.path().join("r7.db").display());
    let db = Database::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    let tmp = tempfile::tempdir().unwrap();
    write_complete_light(tmp.path(), "light_a.fits");
    write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
    insert_source_group_with_item(&db, sg, "item-r7", "root-r7", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let request = |frame_type: &str| {
        let mut props = std::collections::HashMap::new();
        props.insert("frameType".to_owned(), serde_json::json!(frame_type).into());
        InboxReclassifyV2Request {
            root_absolute_path: tmp.path().to_string_lossy().into_owned(),
            source_group_id: Some(sg.to_owned()),
            inbox_item_id: None,
            overrides: vec![InboxReclassifyFileOverride {
                file_path: "dark_b.fits".to_owned(),
                properties: props,
            }],
            bulk: vec![],
        }
    };
    crate::reclassify::reclassify_v2(db.pool(), request("dark")).await.unwrap();

    let pool = db.pool().clone();
    test_hooks::set(test_hooks::Point::ReadWorker, sg, move || {
        let rows = block_on_db(inbox_repo::list_inbox_sub_items(&pool, "sg-r7-staged")).unwrap();
        let light = child_of(&rows, "type=light").id.clone();
        block_on_db(plans::insert_plan(
            &pool,
            &plans::InsertPlan {
                id: "plan-r7",
                title: "Test plan",
                origin: "inbox",
                origin_path: None,
                plan_type: "split",
                destructive_destination: "archive",
                parent_plan_id: None,
                total_bytes_required: 0,
            },
        ))
        .unwrap();
        let mut conn = block_on_db(pool.acquire()).unwrap();
        block_on_db(inbox_repo::insert_plan_link_conn(conn.as_mut(), &light, "plan-r7")).unwrap();
        drop(conn);
        block_on_db(inbox_repo::update_inbox_item_state(&pool, &light, "plan_open")).unwrap();
    });
    let err = crate::reclassify::reclassify_v2(db.pool(), request("light"))
        .await
        .expect_err("a plan opened meanwhile must refuse the edit");
    assert!(
        matches!(err.code, ErrorCode::InboxHasOpenPlan | ErrorCode::ClassificationStale),
        "{err:?}"
    );

    let rows = children(&db, sg).await;
    let dark = child_of(&rows, "type=dark");
    let evidence = inbox_repo::list_evidence(db.pool(), &dark.id).await.unwrap();
    let saved = evidence.iter().find(|e| e.relative_file_path == "dark_b.fits").unwrap();
    assert_eq!(saved.manual_override.as_deref(), Some("dark"), "{evidence:#?}");
    let durable: Option<String> = sqlx::query_scalar(
        "SELECT value FROM inbox_file_overrides \
         WHERE source_group_id = ? AND relative_file_path = 'dark_b.fits' \
         AND property_key = 'frameType'",
    )
    .bind(sg)
    .fetch_optional(db.pool())
    .await
    .unwrap();
    assert_eq!(durable.as_deref(), Some("dark"));
}

/// Finding 4: a filter-only override keeps its stale warning across
/// child and group rescans; only a save clears it.
#[tokio::test]
async fn rescan_keeps_a_filter_only_stale_warning() {
    let db = test_db().await;
    let sg = "sg-r5-filter-stale";
    let tmp = tempfile::tempdir().unwrap();
    write_complete_light(tmp.path(), "light_a.fits");
    insert_source_group_with_item(&db, sg, "item-r5-fs", "root-r5-fs", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let light = children(&db, sg).await.remove(0);
    repo::set_overrides(db.pool(), &light.id, "light_a.fits", None, Some("Ha"), None, None)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE inbox_classification_evidence SET override_stale = 1 \
         WHERE inbox_item_id = ?",
    )
    .bind(&light.id)
    .execute(db.pool())
    .await
    .unwrap();
    let stale = |id: String| {
        let pool = db.pool().clone();
        async move {
            let v: i64 = sqlx::query_scalar(
                "SELECT override_stale FROM inbox_classification_evidence \
                 WHERE inbox_item_id = ? AND relative_file_path = 'light_a.fits'",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            v
        }
    };

    classify(db.pool(), force(&light.id, tmp.path())).await.unwrap();
    assert_eq!(stale(light.id.clone()).await, 1, "a child rescan keeps the warning");
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    assert_eq!(stale(light.id.clone()).await, 1, "a group rescan keeps the warning");
    repo::set_overrides(db.pool(), &light.id, "light_a.fits", None, Some("Ha"), None, None)
        .await
        .unwrap();
    assert_eq!(stale(light.id.clone()).await, 0, "a save clears it");
}

/// Finding 7: a forced child classify returns the destination
/// preview, and the cached answer returns the same path.
#[tokio::test]
async fn child_classify_returns_the_destination_preview() {
    let db = test_db().await;
    let sg = "sg-r5-preview";
    let tmp = tempfile::tempdir().unwrap();
    write_complete_light(tmp.path(), "light_a.fits");
    insert_source_group_with_item(&db, sg, "item-r5-pv", "root-r5-pv", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let light = children(&db, sg).await.remove(0);

    let fresh = classify(db.pool(), force(&light.id, tmp.path())).await.unwrap();
    let cached = classify(
        db.pool(),
        ClassifyRequest { force_rescan: false, ..force(&light.id, tmp.path()) },
    )
    .await
    .unwrap();
    for resp in [&fresh, &cached] {
        assert_eq!(resp.breakdown.len(), 1, "{resp:#?}");
        // The light's own header: OBJECT, FILTER, DATE-OBS, type.
        let preview = resp.breakdown[0].destination_preview.as_deref();
        assert_eq!(preview, Some("M42/Ha/2025-10-10/light/"), "{resp:#?}");
    }
    assert_eq!(fresh.breakdown[0].destination_preview, cached.breakdown[0].destination_preview);
}
