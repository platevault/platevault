// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── T077 / FR-054: plan_open legacy items are not re-split ─────────────────

/// A legacy item (already carrying a migration-assigned `source_group_id`,
/// as migration 0049 gives every pre-existing row — see
/// `InboxItemRow::source_group_id`) that is currently `plan_open` must NOT
/// be split into single-type sub-items when classify runs again. This
/// protects the plan's 1:1 link to the single legacy sub-item (FR-054):
/// splitting mid-plan would leave the open plan pointing at a folder-level
/// item while new sibling sub-items appeared underneath it.
#[tokio::test]
async fn t077_plan_open_legacy_item_is_not_split_while_plan_open() {
    let tmp = tempfile::tempdir().unwrap();
    // A mixed folder (light + dark) so a real split would be observable
    // (two sub-items) if the guard were missing.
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
    insert_source_group_with_item(&db, "sg-t077-open", "item-t077-open", "root-t077-open", "")
        .await;

    // Simulate the migration 0049 legacy state: item already carries a
    // source_group_id (set above) but is currently plan_open.
    inbox_repo::update_inbox_item_state(db.pool(), "item-t077-open", "plan_open").await.unwrap();

    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t077-open".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t077-open").await.unwrap();
    assert!(
        sub_items.is_empty(),
        "plan_open legacy item must not be split into sub-items while its plan is open; \
         got {sub_items:?}"
    );

    // The parent item itself must still exist and stay in whatever state
    // classify leaves non-split items in (it is not force-kept at
    // plan_open by classify — the plan_listener owns that transition —
    // but no sub-items must exist underneath it).
    let item = inbox_repo::get_inbox_item(db.pool(), "item-t077-open").await.unwrap();
    assert_eq!(item.source_group_id.as_deref(), Some("sg-t077-open"));
}

/// Once a plan_open item's plan resolves or is discarded (simulated here by
/// directly flipping the state the way `plan_listener::transition_via_plan_id`
/// does), the next classify call must re-derive it into proper single-type
/// sub-items — filesystem-free in the sense that no fresh disk scan or
/// migration re-run is required beyond the item's own already-persisted
/// `source_group_id` link; classify reads the same on-disk files it always
/// does, it just now applies the T066 split it skipped while plan_open.
#[tokio::test]
async fn t077_plan_open_item_re_derives_into_sub_items_after_plan_closes() {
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
    insert_source_group_with_item(
        &db,
        "sg-t077-closed",
        "item-t077-closed",
        "root-t077-closed",
        "",
    )
    .await;

    inbox_repo::update_inbox_item_state(db.pool(), "item-t077-closed", "plan_open").await.unwrap();

    // First classify while plan_open: must not split (guard under test).
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t077-closed".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();
    assert!(
        inbox_repo::list_inbox_sub_items(db.pool(), "sg-t077-closed").await.unwrap().is_empty(),
        "must not split while plan_open"
    );

    // Simulate the plan closing (discard or non-applied terminal state):
    // plan_listener::transition_via_plan_id flips the item back to
    // "classified" and deletes the inbox_plan_links row.
    inbox_repo::update_inbox_item_state(db.pool(), "item-t077-closed", "classified").await.unwrap();

    // Next classify (force_rescan to bypass the content_signature cache,
    // which would otherwise short-circuit before reaching the T066 split
    // step since the folder contents did not change).
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: "item-t077-closed".to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let sub_items = inbox_repo::list_inbox_sub_items(db.pool(), "sg-t077-closed").await.unwrap();
    assert_eq!(
        sub_items.len(),
        2,
        "once the plan closes, the next classify must re-derive the legacy item into \
         single-type sub-items (light + dark); got {sub_items:?}"
    );
    let frame_types: std::collections::HashSet<_> =
        sub_items.iter().filter_map(|s| s.frame_type.as_deref()).collect();
    assert_eq!(
        frame_types,
        std::collections::HashSet::from(["light", "dark"]),
        "re-derived sub-items must cover both frame types present in the folder"
    );
}

/// Baseline for the two link tests below: a real FITS file in the folder
/// IS enumerated, so a later assertion of "not enumerated" is evidence of
/// the link gate rather than of a broken walker.
#[test]
fn real_fits_file_is_enumerated() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "real.fits", "LIGHT");

    let found = enumerate_fits_files(tmp.path());
    assert_eq!(found.len(), 1, "a real FITS file in the folder must be enumerated");
}

/// Issue #1233: a symlink to a FITS file outside the inbox folder must not
/// be pulled into classification. `is_file()` resolves the link, so the
/// explicit link gate is what refuses it.
#[cfg(unix)]
#[test]
fn symlinked_fits_file_is_not_enumerated() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    write_fits_with_imagetyp(&outside, "elsewhere.fits", "LIGHT");

    let folder = tmp.path().join("inbox_folder");
    std::fs::create_dir_all(&folder).unwrap();
    std::os::unix::fs::symlink(outside.join("elsewhere.fits"), folder.join("linked.fits")).unwrap();

    let found = enumerate_fits_files(&folder);
    assert!(found.is_empty(), "a symlinked FITS file must not be enumerated: {found:?}");
}

/// Windows counterpart: files reached through a junction must not be
/// enumerated either. Junctions are directory-only, so the link sits on
/// the folder the walker would descend into.
#[cfg(windows)]
#[test]
fn fits_file_behind_junction_is_not_enumerated() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    write_fits_with_imagetyp(&outside, "elsewhere.fits", "LIGHT");

    let folder = tmp.path().join("inbox_folder");
    std::fs::create_dir_all(&folder).unwrap();
    let junction = folder.join("junction_to_outside");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", junction.to_str().unwrap(), outside.to_str().unwrap()])
        .status()
        .expect("mklink invocation failed");
    assert!(status.success(), "mklink /J failed to create the test junction");

    // The walker is non-recursive, so the junction itself is the entry it
    // must refuse; enumerating it as a directory would be a regression.
    let found = enumerate_fits_files(&folder);
    assert!(found.is_empty(), "nothing behind a junction may be enumerated: {found:?}");
}

// ── astro_plan-2xe8i round 3: the three-phase scan ─────────────────────────

/// A classified folder of two M42 lights with a filter override on one of
/// them, ready for a rescan.
async fn classified_folder_with_override(
    db: &Database,
    sg_id: &str,
    item_id: &str,
) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["light_a.fits", "light_b.fits"] {
        write_fits_full(
            tmp.path(),
            name,
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
    }
    insert_source_group_with_item(db, sg_id, item_id, &format!("root-{sg_id}"), "").await;
    classify(db.pool(), rescan_request(item_id, tmp.path())).await.unwrap();
    repo::set_overrides(db.pool(), item_id, "light_a.fits", None, Some("OIII"), None, None)
        .await
        .unwrap();
    tmp
}

fn rescan_request(item_id: &str, root: &Path) -> ClassifyRequest {
    ClassifyRequest {
        inbox_item_id: item_id.to_owned(),
        root_absolute_path: root.to_owned(),
        force_rescan: true,
    }
}

/// Blocker 1: a failure on the LAST write of a rescan leaves every row the
/// previous classify wrote — evidence, overrides, children, breakdown and
/// signature — as it was.
#[tokio::test]
async fn rescan_failing_on_its_last_write_keeps_the_previous_state() {
    let db = test_db().await;
    let (sg, item) = ("sg-late-fail", "item-late-fail");
    let tmp = classified_folder_with_override(&db, sg, item).await;
    // The rescan would change the result: a new dark frame joins the folder.
    write_fits_full(tmp.path(), "dark_c.fits", "Dark Frame", None, None, Some(300.0), None);
    let before = classify_state(&db, sg).await;
    assert!(
        before.iter().any(|r| r.starts_with("breakdown") && r.contains(item)),
        "the first classify must have written the item's breakdown: {before:#?}"
    );

    // The item's own breakdown rows are the last write of phase 3.
    sqlx::query(
        "CREATE TRIGGER fail_last_write BEFORE INSERT ON inbox_classification_breakdown \
         WHEN NEW.inbox_item_id = 'item-late-fail' \
         BEGIN SELECT RAISE(ABORT, 'injected: late write failed'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = classify(db.pool(), rescan_request(item, tmp.path()))
        .await
        .expect_err("a failed write must fail the classify");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert_eq!(classify_state(&db, sg).await, before, "no part of the rescan may persist");
}

/// Blocker 2: a file added after phase 1 read the folder makes the run
/// stale, and nothing is written.
#[tokio::test]
async fn file_added_during_classify_is_stale_and_writes_nothing() {
    let db = test_db().await;
    let (sg, item) = ("sg-added", "item-added");
    let tmp = classified_folder_with_override(&db, sg, item).await;
    let before = classify_state(&db, sg).await;

    let folder = tmp.path().to_owned();
    test_hooks::set(test_hooks::Point::BeforeRecheck, item, move || {
        write_fits_full(
            &folder,
            "light_new.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
    });
    let err = classify(db.pool(), rescan_request(item, tmp.path()))
        .await
        .expect_err("an added file must make the classify stale");
    assert_eq!(err.code, ErrorCode::ClassificationStale);
    assert_eq!(classify_state(&db, sg).await, before, "a stale classify writes nothing");
}

/// Blocker 3: the stored destination preview comes from the headers
/// phase 1 read. A header that changes after the recheck never reaches it.
#[tokio::test]
async fn header_change_after_the_scan_never_reaches_the_preview() {
    let db = test_db().await;
    let (sg, item) = ("sg-preview", "item-preview");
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
    insert_source_group_with_item(&db, sg, item, "root-preview", "").await;

    // Same size, other target: written once phase 2 has passed.
    let folder = tmp.path().to_owned();
    // The mtime moves a minute on, so a later header read cannot be
    // served the scanned header from the second-resolution extract cache.
    test_hooks::set(test_hooks::Point::AfterRecheck, item, move || {
        let path = folder.join("light_a.fits");
        write_fits_full(
            &folder,
            "light_a.fits",
            "Light Frame",
            Some("M31"),
            Some("Ha"),
            Some(300.0),
            None,
        );
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
    });
    let resp = classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();

    let stored: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT destination_preview FROM inbox_classification_breakdown WHERE inbox_item_id = ?",
    )
    .bind(item)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(stored.len(), 1, "one light breakdown row");
    let preview = stored[0].as_deref().expect("the default pattern resolves a preview");
    assert!(preview.contains("M42"), "the preview must describe the scanned file: {preview}");
    assert!(!preview.contains("M31"), "a later header must not reach the preview: {preview}");
    assert_eq!(resp.breakdown[0].destination_preview.as_deref(), Some(preview));
}

/// Blocker 4: a panicking read worker is an error, never success with an
/// old count — in `classify_source_group` and in the pool wrapper that
/// `reclassify` calls.
#[tokio::test]
async fn panicking_read_worker_is_an_error() {
    let db = test_db().await;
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
    insert_source_group_with_item(&db, "sg-panic", "item-panic", "root-panic", "").await;

    test_hooks::set(test_hooks::Point::ReadWorker, "sg-panic", || panic!("injected worker panic"));
    let err = classify_source_group(db.pool(), "sg-panic", tmp.path())
        .await
        .expect_err("a panicked worker must fail classify_source_group");
    assert_eq!(err.code, ErrorCode::InternalError);

    let fc =
        classify_one_file(&tmp.path().join("light_a.fits"), tmp.path(), &v1_normalization_table());
    let records = vec![(fc.relative_path, fc.frame_type, fc.raw_meta)];
    test_hooks::set(test_hooks::Point::ReadWorker, "sg-panic", || panic!("injected worker panic"));
    let revision = group_revision(db.pool(), "sg-panic").await.unwrap();
    let err = materialize_sub_items(
        db.pool(),
        &revision,
        "sg-panic",
        "root-panic",
        "",
        "fits",
        &[tmp.path().join("light_a.fits")],
        &records,
        &[],
    )
    .await
    .expect_err("a panicked worker must fail materialize_sub_items");
    assert_eq!(err.code, ErrorCode::InternalError);
    let children = inbox_repo::list_inbox_sub_items(db.pool(), "sg-panic").await.unwrap();
    assert!(children.is_empty(), "no child may be written after a failed read: {children:?}");
}

async fn stored_filter(db: &Database, sg_id: &str, path: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT value FROM inbox_file_overrides \
         WHERE source_group_id = ? AND relative_file_path = ? AND property_key = 'filter'",
    )
    .bind(sg_id)
    .bind(path)
    .fetch_optional(db.pool())
    .await
    .unwrap()
}

/// Review 3, blocker 1 (rule W1): a filter the user saves while a rescan
/// runs is the one stored afterwards. The rescan reads overrides inside
/// its write transaction and never writes them back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn filter_saved_during_a_rescan_survives() {
    let db = test_db().await;
    let (sg, item) = ("sg-save-during", "item-save-during");
    let tmp = classified_folder_with_override(&db, sg, item).await;
    repo::set_overrides(db.pool(), item, "light_a.fits", None, Some("Ha"), None, None)
        .await
        .unwrap();

    let pool = db.pool().clone();
    test_hooks::set(test_hooks::Point::AfterRecheck, item, move || {
        block_on_db(repo::set_overrides(
            &pool,
            "item-save-during",
            "light_a.fits",
            None,
            Some("OIII"),
            None,
            None,
        ))
        .unwrap();
    });
    classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
    assert_eq!(stored_filter(&db, sg, "light_a.fits").await.as_deref(), Some("OIII"));
}

/// Review 3, blocker 2 (rule W1): an override read that fails aborts the
/// rescan; it is never read as "no overrides", so the manual type stays.
#[tokio::test]
async fn failed_override_read_aborts_and_keeps_the_manual_type() {
    let db = test_db().await;
    let (sg, item) = ("sg-read-fail", "item-read-fail");
    let tmp = classified_folder_with_override(&db, sg, item).await;
    repo::set_overrides(db.pool(), item, "light_a.fits", Some("dark"), None, None, None)
        .await
        .unwrap();
    // A value the evidence row type cannot decode: the override read fails.
    sqlx::query(
        "UPDATE inbox_classification_evidence SET raw_value = X'00FF' \
         WHERE inbox_item_id = ? AND relative_file_path = 'light_b.fits'",
    )
    .bind(item)
    .execute(db.pool())
    .await
    .unwrap();
    let before = classify_state(&db, sg).await;
    assert!(
        before.iter().any(|r| r.contains("light_a.fits") && r.contains("Some(\"dark\")")),
        "the manual type is set: {before:#?}"
    );

    let err = classify(db.pool(), rescan_request(item, tmp.path()))
        .await
        .expect_err("a failed override read must fail the classify");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert_eq!(classify_state(&db, sg).await, before, "nothing may change");
}

/// A folder of two M42 lights classified through its folder item, with
/// the child it produced.
async fn folder_with_one_child(db: &Database, sg: &str, item: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["light_a.fits", "light_b.fits"] {
        write_fits_full(
            tmp.path(),
            name,
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
    }
    insert_source_group_with_item(db, sg, item, &format!("root-{sg}"), "").await;
    classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
    tmp
}

/// Review 3, blocker 3 (rule W1): a forced rescan of a real child keeps
/// the manual type on its evidence; the child writer does not drop it.
#[tokio::test]
async fn child_rescan_keeps_an_evidence_only_manual_type() {
    let db = test_db().await;
    let (sg, item) = ("sg-child-rescan", "item-child-rescan");
    let tmp = folder_with_one_child(&db, sg, item).await;
    let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    assert_eq!(children.len(), 1, "one light child");
    let child = children[0].id.clone();
    repo::set_overrides(db.pool(), &child, "light_a.fits", Some("light"), None, None, None)
        .await
        .unwrap();

    classify(db.pool(), rescan_request(&child, tmp.path())).await.unwrap();

    let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    assert_eq!(children.len(), 1, "still one light child");
    assert_eq!(children[0].id, child, "the same child row");
    let evidence = inbox_repo::list_evidence(db.pool(), &child).await.unwrap();
    let a = evidence.iter().find(|e| e.relative_file_path == "light_a.fits").unwrap();
    assert_eq!(a.manual_override.as_deref(), Some("light"), "{evidence:#?}");
}

/// Review 3, blocker 4 (rule W2): a folder that loses its last non-master
/// file loses its children too, and its child count is 0.
#[tokio::test]
async fn empty_child_plan_removes_the_old_children() {
    let db = test_db().await;
    let (sg, item) = ("sg-empty-plan", "item-empty-plan");
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "a_master_dark.fits", "Master Dark");
    write_fits_with_filter(tmp.path(), "b_flat.fits", "Flat Frame", "Ha");
    insert_source_group_with_item(&db, sg, item, "root-empty-plan", "").await;
    store_scanned_masters(&db, "root-empty-plan", tmp.path()).await;
    classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
    assert_eq!(inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap().len(), 1);

    std::fs::remove_file(tmp.path().join("b_flat.fits")).unwrap();
    classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();

    let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    assert!(children.is_empty(), "the flat child must go: {children:?}");
    assert!(classify_state(&db, sg).await.contains(&"child_count 0".to_owned()));
}

/// Review 3, blocker 5 (rule W3): the source-group command rechecks the
/// listing like classify does; a file added after the read is stale.
#[tokio::test]
async fn source_group_command_refuses_a_changed_listing() {
    let db = test_db().await;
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
    insert_source_group_with_item(&db, "sg-sg-stale", "item-sg-stale", "root-sg-stale", "").await;
    let folder = tmp.path().to_owned();
    test_hooks::set(test_hooks::Point::BeforeRecheck, "sg-sg-stale", move || {
        write_fits_full(
            &folder,
            "light_new.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
    });
    let err = classify_source_group(db.pool(), "sg-sg-stale", tmp.path())
        .await
        .expect_err("an added file must make the command stale");
    assert_eq!(err.code, ErrorCode::ClassificationStale);
    let children = inbox_repo::list_inbox_sub_items(db.pool(), "sg-sg-stale").await.unwrap();
    assert!(children.is_empty(), "a stale command writes no child: {children:?}");
}

/// Review 3, blocker 6 (rule W4): a cache hit reads classification,
/// evidence and breakdown in one read transaction. A scan committed
/// between those reads does not reach the response.
///
/// A file-backed database: the shared-cache in-memory one locks tables
/// instead of giving the reader a snapshot.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cache_hit_describes_one_committed_scan() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("cache.db").display());
    let db = Database::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    let item = "item-cache-snap";
    let tmp = single_light_fixture(&db, item).await;
    let request = |force_rescan| ClassifyRequest {
        inbox_item_id: item.to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan,
    };
    let first = classify(db.pool(), request(true)).await.unwrap();
    assert_eq!(first.breakdown.len(), 1);

    let pool = db.pool().clone();
    test_hooks::set(test_hooks::Point::CacheRead, item, move || {
        block_on_db(
            sqlx::query(
                "UPDATE inbox_classification_breakdown SET count = 99 \
                 WHERE inbox_item_id = 'item-cache-snap'",
            )
            .execute(&pool),
        )
        .unwrap();
    });
    let cached = classify(db.pool(), request(false)).await.unwrap();
    assert_eq!(cached.breakdown[0].count, first.breakdown[0].count, "one scan only");
    let now: i64 = sqlx::query_scalar(
        "SELECT count FROM inbox_classification_breakdown WHERE inbox_item_id = ?",
    )
    .bind(item)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(now, 99, "the concurrent commit did land");
}

// ── astro_plan-2xe8i review 4: one folder pipeline for every caller ───────

/// `names` as M42 Ha lights, the source group `sg` with its folder item,
/// and the children the source-group command writes for them.
async fn grouped_lights(db: &Database, sg: &str, names: &[&str]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for name in names {
        write_fits_full(
            tmp.path(),
            name,
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(300.0),
            None,
        );
    }
    insert_source_group_with_item(db, sg, &format!("item-{sg}"), &format!("root-{sg}"), "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    tmp
}

async fn only_child(
    db: &Database,
    sg: &str,
) -> persistence_inbox::repositories::inbox::InboxItemRow {
    let mut children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    assert_eq!(children.len(), 1, "one child: {children:?}");
    children.remove(0)
}

/// C2 (review 4, blocker 1): an evidence key is matched through the one
/// shared key. A child's manual type stored under the old text of the
/// Unix name `a\b.fits` (`a/b.fits`) is kept by the source-group command.
#[cfg(unix)]
#[tokio::test]
async fn source_group_command_keeps_a_manual_type_under_old_text() {
    let db = test_db().await;
    let sg = "sg-old-key";
    let tmp = grouped_lights(&db, sg, &["a\\b.fits"]).await;
    let child = only_child(&db, sg).await;
    // The row a scan before bd astro-plan-3pvvc left: old text, dark.
    for table in ["inbox_classification_evidence", "inbox_file_metadata"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET relative_file_path = 'a/b.fits' WHERE inbox_item_id = ?"
        )))
        .bind(&child.id)
        .execute(db.pool())
        .await
        .unwrap();
    }
    sqlx::query(
        "UPDATE inbox_classification_evidence SET manual_override = 'dark' \
         WHERE inbox_item_id = ?",
    )
    .bind(&child.id)
    .execute(db.pool())
    .await
    .unwrap();

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let child = only_child(&db, sg).await;
    assert!(child.group_key.starts_with("type=dark"), "{child:?}");
    let evidence = inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap();
    assert_eq!(evidence.len(), 1, "{evidence:#?}");
    assert_eq!(evidence[0].relative_file_path, "a\\b.fits");
    assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
}

/// C1 (review 4, blocker 2): the source-group command reads the manual
/// type before it plans, so a light header the user marked dark makes a
/// dark child whose key, classification and evidence agree.
#[tokio::test]
async fn source_group_command_groups_by_the_manual_type() {
    let db = test_db().await;
    let sg = "sg-manual-first";
    let tmp = grouped_lights(&db, sg, &["light_a.fits"]).await;
    let light = only_child(&db, sg).await;
    repo::set_overrides(db.pool(), &light.id, "light_a.fits", Some("dark"), None, None, None)
        .await
        .unwrap();

    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();

    let child = only_child(&db, sg).await;
    assert!(child.group_key.starts_with("type=dark"), "{child:?}");
    let evidence = inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap();
    assert_eq!(evidence.len(), 1, "{evidence:#?}");
    assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"));
    let breakdown =
        inbox_repo::list_breakdown_conn(&mut db.pool().acquire().await.unwrap(), &child.id)
            .await
            .unwrap();
    assert!(breakdown.iter().all(|b| b.kind != "light"), "no light entry: {breakdown:#?}");
}

/// C1 (review 4, blocker 3): a forced rescan of a child whose files the
/// manual type moves to another group writes the new child, retires the
/// old one and says so; it never writes against the retired id.
#[tokio::test]
async fn child_rescan_that_regroups_the_child_keeps_the_new_child() {
    let db = test_db().await;
    let sg = "sg-regroup";
    let tmp = grouped_lights(&db, sg, &["light_a.fits"]).await;
    let light = only_child(&db, sg).await;
    repo::set_overrides(db.pool(), &light.id, "light_a.fits", Some("dark"), None, None, None)
        .await
        .unwrap();

    let err = classify(db.pool(), rescan_request(&light.id, tmp.path()))
        .await
        .expect_err("the light child no longer exists");
    assert_eq!(err.code, ErrorCode::InboxItemNotFound, "{err:?}");

    let child = only_child(&db, sg).await;
    assert_ne!(child.id, light.id, "a changed key is a new row");
    assert!(child.group_key.starts_with("type=dark"), "{child:?}");
    let evidence = inbox_repo::list_evidence(db.pool(), &child.id).await.unwrap();
    assert_eq!(evidence[0].manual_override.as_deref(), Some("dark"), "{evidence:#?}");
}

/// C1 (review 4, blocker 4): a forced rescan of one of two children
/// answers with that child's own counts and writes no folder totals into
/// it; the cached answer is the same.
#[tokio::test]
async fn child_rescan_keeps_the_child_session_own_counts() {
    let db = test_db().await;
    let sg = "sg-own-counts";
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
    write_fits_full(tmp.path(), "dark_b.fits", "Dark Frame", None, None, Some(300.0), None);
    insert_source_group_with_item(&db, sg, "item-own-counts", "root-own-counts", "").await;
    classify_source_group(db.pool(), sg, tmp.path()).await.unwrap();
    let children = inbox_repo::list_inbox_sub_items(db.pool(), sg).await.unwrap();
    assert_eq!(children.len(), 2, "{children:?}");
    let light = children.iter().find(|c| c.group_key.starts_with("type=light")).unwrap().clone();

    let fresh = classify(db.pool(), rescan_request(&light.id, tmp.path())).await.unwrap();
    let cached = classify(
        db.pool(),
        ClassifyRequest { force_rescan: false, ..rescan_request(&light.id, tmp.path()) },
    )
    .await
    .unwrap();

    for resp in [&fresh, &cached] {
        assert_eq!(resp.inbox_item_id, light.id);
        let kinds: Vec<(&str, usize)> =
            resp.breakdown.iter().map(|b| (b.kind.as_str(), b.count)).collect();
        assert_eq!(kinds, vec![("light", 1)], "{resp:#?}");
        assert_eq!(resp.sample_files, vec!["light_a.fits".to_owned()]);
    }
    let row = inbox_repo::get_inbox_item(db.pool(), &light.id).await.unwrap();
    assert_eq!(row.file_count, 1, "{row:?}");
    let evidence = inbox_repo::list_evidence(db.pool(), &light.id).await.unwrap();
    assert_eq!(evidence.len(), 1, "{evidence:#?}");
}

async fn evidence_stale(db: &Database, item: &str, path: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT override_stale FROM inbox_classification_evidence \
         WHERE inbox_item_id = ? AND relative_file_path = ?",
    )
    .bind(item)
    .bind(path)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

/// C3 (review 4, blocker 5): a rescan carries a stale warning forward;
/// only the user's save clears it.
#[tokio::test]
async fn second_rescan_keeps_the_stale_warning() {
    let db = test_db().await;
    let (sg, item) = ("sg-stale-twice", "item-stale-twice");
    let tmp = classified_folder_with_override(&db, sg, item).await;
    repo::set_overrides(db.pool(), item, "light_a.fits", Some("dark"), None, None, None)
        .await
        .unwrap();
    // The file changes size after the override was set.
    std::fs::OpenOptions::new()
        .append(true)
        .open(tmp.path().join("light_a.fits"))
        .unwrap()
        .write_all(&[b' '; 2880])
        .unwrap();

    classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
    assert_eq!(evidence_stale(&db, item, "light_a.fits").await, 1, "the first rescan warns");
    classify(db.pool(), rescan_request(item, tmp.path())).await.unwrap();
    assert_eq!(evidence_stale(&db, item, "light_a.fits").await, 1, "a rescan never clears it");

    repo::set_overrides(db.pool(), item, "light_a.fits", Some("dark"), None, None, None)
        .await
        .unwrap();
    assert_eq!(evidence_stale(&db, item, "light_a.fits").await, 0, "the user's save clears it");
}
