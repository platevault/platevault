// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn classify_missing_item_is_not_found() {
    let db = test_db().await;
    let tmp = tempfile::tempdir().unwrap();
    let req = ClassifyRequest {
        inbox_item_id: "no-such-item".to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };
    let err = classify(db.pool(), req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxItemNotFound);
}

#[tokio::test]
async fn classify_db_read_failure_is_not_reported_as_not_found() {
    let db = test_db().await;
    let tmp = tempfile::tempdir().unwrap();
    db.pool().close().await;
    let req = ClassifyRequest {
        inbox_item_id: "item-x".to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };
    let err = classify(db.pool(), req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InternalDatabase);
}

#[test]
fn scan_folder_blocking_multi_file_and_empty() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "a.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "b.fits", "Light Frame");
    std::fs::write(tmp.path().join("note.txt"), b"x").unwrap();
    let scan = scan_folder_blocking(tmp.path(), tmp.path(), false).unwrap();
    assert_eq!(scan.file_paths.len(), 2);
    assert_eq!(scan.file_work.len(), 2);
    assert!(scan.file_work.iter().all(|w| w.identity.size_bytes == Some(2880)));
    assert_ne!(scan.content_signature, "");

    let empty = tempfile::tempdir().unwrap();
    let err = scan_folder_blocking(empty.path(), empty.path(), false).err().unwrap();
    assert_eq!(err.code, ErrorCode::MetadataUnreadable);
}

#[tokio::test]
async fn classify_single_type_light_folder() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "light_002.fits", "Light Frame");

    let db = test_db().await;

    // Insert the item
    let item_id = "item-classify-1";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let req = ClassifyRequest {
        inbox_item_id: item_id.to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };

    let resp = classify(db.pool(), req).await.unwrap();
    assert_eq!(resp.classification_type, "single_type");
    assert_eq!(resp.frame_type, Some("light".to_owned()));
    assert_ne!(resp.content_signature, "");
}

/// Regression (#1101, headline site): when the `state = 'classified'` write
/// fails, classify MUST NOT return `Ok`. Previously the result was dropped
/// with `.await.ok()`, so the caller was told the item was classified while
/// the row still said otherwise — a false statement in the DB and the root
/// of the #711 badge disagreement.
///
/// The failure is injected with a trigger scoped to exactly that write, so
/// every earlier write in the run still succeeds and only the state
/// transition breaks.
#[tokio::test]
async fn classify_surfaces_failed_item_state_write() {
    let db = test_db().await;
    let item_id = "item-1101-state";
    let tmp = single_light_fixture(&db, item_id).await;

    // Spec 058 SC-003: `classify` only writes `state = 'classified'` for a
    // row that carries its OWN frame type — a folder row does not, and
    // marking it classified is the #711 badge defect. This test is about
    // error PROPAGATION, not about which state value is chosen, so give the
    // row a frame type: that is the case where the write this trigger
    // blocks is legitimately attempted.
    sqlx::query("UPDATE inbox_items SET frame_type = 'light' WHERE id = ?")
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();

    sqlx::query(
        "CREATE TRIGGER block_classified BEFORE UPDATE ON inbox_items \
         WHEN NEW.state = 'classified' \
         BEGIN SELECT RAISE(ABORT, 'injected: state write failed'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .expect_err("classify must not report success when the state write fails");

    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert!(
        err.message.contains("mark item classified"),
        "error must name the failed operation, got: {}",
        err.message
    );

    // The DB must not claim the item is classified either.
    let state: String = sqlx::query_scalar("SELECT state FROM inbox_items WHERE id = ?")
        .bind(item_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_ne!(state, "classified");
}

/// Regression (#1101): evidence rows ARE the classification result, so a
/// failed evidence write must surface rather than yielding a response
/// describing rows that were never persisted.
#[tokio::test]
async fn classify_surfaces_failed_evidence_write() {
    let db = test_db().await;
    let item_id = "item-1101-evidence";
    let tmp = single_light_fixture(&db, item_id).await;

    sqlx::query("DROP TABLE inbox_classification_evidence").execute(db.pool()).await.unwrap();

    let err = classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .expect_err("classify must not report success when the evidence write fails");

    assert_eq!(err.code, ErrorCode::InternalDatabase);
}

/// Regression (PR #457 Layer-2 Inbox journeys): a SECOND classify of an
/// unchanged item hits `build_response_from_cache`, which must translate
/// the persisted DB vocabulary ('classified', migration 0049) back to the
/// API vocabulary ('single_type'). Leaking 'classified' permanently
/// disabled the frontend's Confirm gate (`canConfirm` requires exactly
/// 'single_type') for any already-classified item.
#[tokio::test]
async fn classify_cache_hit_keeps_api_vocabulary() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

    let db = test_db().await;
    let item_id = "item-classify-cache-vocab";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let req = || ClassifyRequest {
        inbox_item_id: item_id.to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };

    let first = classify(db.pool(), req()).await.unwrap();
    assert_eq!(first.classification_type, "single_type");

    // Unchanged content → this is the cache path.
    let second = classify(db.pool(), req()).await.unwrap();
    assert_eq!(
        second.classification_type, "single_type",
        "cache-hit classify must return the API vocabulary, not the DB 'classified' value"
    );
    assert_eq!(second.frame_type, Some("light".to_owned()));
    assert_eq!(second.content_signature, first.content_signature);
}

/// Spec 058 T035: a folder spanning two frame types reports `unclassified`,
/// not `mixed`.
///
/// The vocabulary is retired, not the behaviour. The breakdown still
/// carries both types — that is what the UI needs to explain why the folder
/// cannot be confirmed as one thing — and the DB result is unchanged, since
/// it stored `unclassified` for this case all along. Only the API label
/// collapses, because `mixed` could only ever be observed on a
/// pre-materialization placeholder and T012 stopped creating those.
#[tokio::test]
async fn classify_multi_type_folder_reports_unclassified() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "dark.fits", "Dark Frame");

    let db = test_db().await;
    let item_id = "item-classify-mixed";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let req = ClassifyRequest {
        inbox_item_id: item_id.to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };

    let resp = classify(db.pool(), req).await.unwrap();
    assert_eq!(resp.classification_type, "unclassified");
    assert!(resp.frame_type.is_none());
    assert_eq!(resp.breakdown.len(), 2);
}

/// Regression (#549): a detected calibration master is extracted into its
/// own `inbox_items` row at scan time, but the file itself is never moved
/// off disk. Classifying the folder PLACEHOLDER (this item, is_master_item
/// = 0) must not re-tally that master into the breakdown or file_count —
/// the placeholder represents only the un-extracted remainder. Before the
/// fix `classify` walked every FITS/XISF file still in the folder, so a
/// folder of 2 un-extracted lights + 1 already-extracted master dark
/// reported "mixed"/3 files instead of "single_type light"/2 files.
#[tokio::test]
async fn classify_excludes_already_extracted_master_from_placeholder_tally() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "light_002.fits", "Light Frame");
    write_fits_with_imagetyp(tmp.path(), "master_dark.fits", "Master Dark");

    let db = test_db().await;
    let item_id = "item-classify-placeholder-with-master";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    assert_eq!(store_scanned_masters(&db, "root-1", tmp.path()).await, ["master_dark.fits"]);
    let req = ClassifyRequest {
        inbox_item_id: item_id.to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };

    let resp = classify(db.pool(), req).await.unwrap();

    assert_eq!(
        resp.classification_type, "single_type",
        "the master must not turn this into a mixed folder: {:?}",
        resp.breakdown
    );
    assert_eq!(resp.breakdown.len(), 1);
    assert_eq!(resp.breakdown[0].kind, "light");
    assert_eq!(
        resp.breakdown[0].count, 2,
        "breakdown must not double-count the already-extracted master (#549)"
    );

    let item = repo::get_inbox_item(db.pool(), item_id).await.unwrap();
    assert_eq!(
        item.file_count, 2,
        "placeholder file_count must be the un-extracted remainder (#549), not the full folder"
    );
}

#[tokio::test]
async fn classify_no_imagetyp_returns_unclassified() {
    let tmp = tempfile::tempdir().unwrap();
    // Write a file with no IMAGETYP card
    let path = tmp.path().join("mystery.fits");
    let mut data = vec![b' '; 2880];
    data[0..3].copy_from_slice(b"END");
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&data).unwrap();

    let db = test_db().await;
    let item_id = "item-unclassified";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let req = ClassifyRequest {
        inbox_item_id: item_id.to_owned(),
        root_absolute_path: tmp.path().to_owned(),
        force_rescan: false,
    };

    let resp = classify(db.pool(), req).await.unwrap();
    assert_eq!(resp.classification_type, "unclassified");
    assert_eq!(resp.unclassified_files.len(), 1);
}

/// spec 041 US2/T016: per-file metadata rows are persisted during classify
/// and carry the parsed header fields (here: OBJECT/FILTER/DATE-OBS).
#[tokio::test]
async fn classify_persists_per_file_metadata() {
    use persistence_inbox::repositories::inbox as inbox_repo;

    let tmp = tempfile::tempdir().unwrap();
    // Reuse the richer FITS writer from the confirm tests to embed headers.
    let path = tmp.path().join("light_001.fits");
    let mut block = vec![b' '; 2880];
    let mut idx = 0usize;
    let mut write_card = |block: &mut Vec<u8>, card: &str| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
        idx += 1;
    };
    write_card(&mut block, &format!("{:<80}", "IMAGETYP= 'Light Frame'"));
    write_card(&mut block, &format!("{:<80}", "OBJECT  = 'M42'"));
    write_card(&mut block, &format!("{:<80}", "FILTER  = 'Ha'"));
    write_card(&mut block, &format!("{:<80}", "DATE-OBS= '2025-10-10T22:00:00'"));
    block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
    std::fs::File::create(&path).unwrap().write_all(&block).unwrap();

    let db = test_db().await;
    let item_id = "item-meta-persist";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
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

    let rows = inbox_repo::list_inbox_file_metadata(db.pool(), item_id).await.unwrap();
    assert_eq!(rows.len(), 1, "one metadata row per classified file");
    assert_eq!(rows[0].relative_file_path, "light_001.fits");
    assert_eq!(rows[0].object.as_deref(), Some("M42"));
    assert_eq!(rows[0].filter.as_deref(), Some("Ha"));
    assert_eq!(rows[0].date_obs.as_deref(), Some("2025-10-10T22:00:00"));
    // File identity is recorded for override-staleness tracking (R-4).
    assert!(rows[0].file_size_bytes.is_some());

    // Re-classify (force) must REPLACE rows, not duplicate them.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();
    let rows2 = inbox_repo::list_inbox_file_metadata(db.pool(), item_id).await.unwrap();
    assert_eq!(rows2.len(), 1, "re-classify replaces, does not duplicate");
}

/// spec 041 US3/T018: the breakdown resolves a `destination_preview` for the
/// light group via the default Naming & Structure pattern.
#[tokio::test]
async fn classify_breakdown_has_destination_preview() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("light_001.fits");
    let mut block = vec![b' '; 2880];
    let mut idx = 0usize;
    let mut write_card = |block: &mut Vec<u8>, card: &str| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
        idx += 1;
    };
    write_card(&mut block, &format!("{:<80}", "IMAGETYP= 'Light Frame'"));
    write_card(&mut block, &format!("{:<80}", "OBJECT  = 'M42'"));
    write_card(&mut block, &format!("{:<80}", "FILTER  = 'Ha'"));
    write_card(&mut block, &format!("{:<80}", "DATE-OBS= '2025-10-10T22:00:00'"));
    block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
    std::fs::File::create(&path).unwrap().write_all(&block).unwrap();

    let db = test_db().await;
    let item_id = "item-dest-preview";
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    let resp = classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: false,
        },
    )
    .await
    .unwrap();

    let light = resp.breakdown.iter().find(|b| b.kind == "light").expect("light group");
    let preview = light.destination_preview.as_deref().expect("destination preview resolved");
    assert!(!preview.is_empty(), "preview path is non-empty: {preview}");
}

/// spec 041 R-4: when a file's size changes between two classify runs AND
/// it had an override set, the second classify must mark override_stale = 1
/// on the freshly-inserted evidence row.
#[tokio::test]
async fn classify_rescan_marks_override_stale_on_changed_file() {
    use persistence_inbox::repositories::inbox as inbox_repo;
    use std::io::Write;

    let tmp = tempfile::tempdir().unwrap();
    let file_path = tmp.path().join("light_001.fits");

    // Write initial file content.
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

    let db = test_db().await;
    let item_id = "item-r4-stale";

    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();

    // First classify: no overrides yet.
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

    // Apply a non-type override.
    inbox_repo::set_overrides(
        db.pool(),
        item_id,
        "light_001.fits",
        None,
        Some("Ha"),
        Some(300.0),
        Some("2x2"),
    )
    .await
    .unwrap();

    // Verify not stale yet.
    let ev_before = inbox_repo::list_evidence(db.pool(), item_id).await.unwrap();
    let ev0 = ev_before.iter().find(|e| e.relative_file_path == "light_001.fits").unwrap();
    assert_eq!(ev0.override_stale, 0, "override freshly set, not yet stale");

    // Mutate the file so its size changes.
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&file_path).unwrap();
        f.write_all(b"extra bytes that change size").unwrap();
    }

    // Second classify (force rescan): should detect size change and mark stale.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    // After rescan, override_stale should be 1 AND the override VALUE must survive.
    let ev_after = inbox_repo::list_evidence(db.pool(), item_id).await.unwrap();
    let ev1 = ev_after.iter().find(|e| e.relative_file_path == "light_001.fits").unwrap();
    assert_eq!(ev1.override_stale, 1, "override_stale must be 1 after file size changed");
    // The override values must survive the rescan even when marked stale.
    assert_eq!(ev1.override_filter.as_deref(), Some("Ha"), "override_filter must survive rescan");
    assert_eq!(ev1.override_exposure_s, Some(300.0), "override_exposure_s must survive rescan");
    assert_eq!(
        ev1.override_binning.as_deref(),
        Some("2x2"),
        "override_binning must survive rescan"
    );
}

/// R-4 negative guard: a force rescan that observes the SAME size/mtime must
/// NOT mark an override stale. Protects against the size/mtime identity being
/// stored and compared in mismatched formats (which would make every rescan
/// falsely report staleness).
#[tokio::test]
async fn classify_rescan_keeps_override_fresh_when_file_unchanged() {
    use persistence_inbox::repositories::inbox as inbox_repo;

    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");

    let db = test_db().await;
    let item_id = "item-r4-fresh";

    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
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

    inbox_repo::set_overrides(
        db.pool(),
        item_id,
        "light_001.fits",
        None,
        Some("Ha"),
        Some(300.0),
        Some("2x2"),
    )
    .await
    .unwrap();

    // Force rescan WITHOUT touching the file.
    classify(
        db.pool(),
        ClassifyRequest {
            inbox_item_id: item_id.to_owned(),
            root_absolute_path: tmp.path().to_owned(),
            force_rescan: true,
        },
    )
    .await
    .unwrap();

    let ev = inbox_repo::list_evidence(db.pool(), item_id).await.unwrap();
    let row = ev.iter().find(|e| e.relative_file_path == "light_001.fits").unwrap();
    assert_eq!(row.override_stale, 0, "unchanged file must not mark the override stale on rescan");
    // The override values must also survive the rescan.
    assert_eq!(row.override_filter.as_deref(), Some("Ha"));
}

/// On macOS and Linux a file named `a\b.fits` sits beside the folder `a`
/// holding `b.fits`. Classification must key each by its own wire path and
/// read the identity of the file it classified (bd astro-plan-3pvvc).
/// Both used to read `a/b.fits`, so a rescan of the root item statted the
/// nested file and marked the untouched file's override stale.
#[cfg(unix)]
#[tokio::test]
async fn backslash_name_is_classified_apart_from_the_nested_path() {
    use persistence_inbox::repositories::inbox as inbox_repo;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let nested_dir = root.join("a");
    std::fs::create_dir_all(&nested_dir).unwrap();
    write_fits_with_imagetyp(root, "a\\b.fits", "Light Frame");
    write_fits_with_imagetyp(&nested_dir, "b.fits", "Dark Frame");
    // A different size, so reading the nested file's identity for the
    // root-level one shows up as a changed file.
    std::fs::OpenOptions::new()
        .append(true)
        .open(nested_dir.join("b.fits"))
        .unwrap()
        .write_all(b"a longer file")
        .unwrap();

    let db = test_db().await;
    let classify_item = |id: &'static str, force_rescan: bool| {
        let req = ClassifyRequest {
            inbox_item_id: id.to_owned(),
            root_absolute_path: root.to_owned(),
            force_rescan,
        };
        classify(db.pool(), req)
    };
    let evidence = |id: &'static str| inbox_repo::list_evidence(db.pool(), id);
    for (id, relative_path) in [("item-root", ""), ("item-nested", "a")] {
        repo::insert_inbox_item(
            db.pool(),
            &InsertInboxItem {
                id,
                root_id: "root-1",
                relative_path,
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();
        classify_item(id, false).await.unwrap();
    }

    let paths_and_types = |rows: Vec<inbox_repo::InboxEvidenceRow>| {
        rows.into_iter().map(|e| (e.relative_file_path, e.frame_type)).collect::<Vec<_>>()
    };
    assert_eq!(
        paths_and_types(evidence("item-root").await.unwrap()),
        [("a\\b.fits".to_owned(), Some("light".to_owned()))]
    );
    assert_eq!(
        paths_and_types(evidence("item-nested").await.unwrap()),
        [("a/b.fits".to_owned(), Some("dark".to_owned()))]
    );

    inbox_repo::set_overrides(db.pool(), "item-root", "a\\b.fits", None, Some("Ha"), None, None)
        .await
        .unwrap();
    classify_item("item-root", true).await.unwrap();

    let rows = evidence("item-root").await.unwrap();
    let [row] = rows.as_slice() else { panic!("one evidence row, got {rows:?}") };
    assert_eq!(row.relative_file_path, "a\\b.fits");
    assert_eq!(row.override_filter.as_deref(), Some("Ha"), "the override survives the rescan");
    assert_eq!(row.override_stale, 0, "the file the override names did not change");
}

/// A classification cached before bd astro-plan-3pvvc stored a macOS or
/// Linux name containing `\` with that `\` turned into `/`. The content
/// signature hashes only each file's name, size, mtime and header bytes,
/// so it still matches after the upgrade, and the cache must not hand such
/// a row back: classify recomputes it under the file's own path. Old text
/// that a component-wise `Path` comparison would accept is covered too:
/// `\b.fits` in folder `p` was stored as `p//b.fits`, and `.\b.fits` in
/// folder `q` as `q/./b.fits`. A cached classification whose evidence
/// names its own files is served from the cache: a folder at the root, a
/// subfolder and a master, before and after a recompute. Recomputing
/// writes new evidence row ids, so unchanged ids prove the cache was used.
#[cfg(unix)]
#[tokio::test]
async fn cached_evidence_from_the_old_backslash_text_is_recomputed() {
    use persistence_inbox::repositories::inbox as inbox_repo;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // (item, item path, folder, file name, current text, old text)
    let legacy = [
        ("item-root", "", "", "a\\b.fits", "a\\b.fits", "a/b.fits"),
        ("item-slash", "p", "p", "\\b.fits", "p/\\b.fits", "p//b.fits"),
        ("item-dot", "q", "q", ".\\b.fits", "q/.\\b.fits", "q/./b.fits"),
    ];
    for (_, _, folder, name, _, _) in legacy {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        write_fits_with_imagetyp(&root.join(folder), name, "Light Frame");
    }
    std::fs::create_dir_all(root.join("plain")).unwrap();
    write_fits_with_imagetyp(&root.join("plain"), "x.fits", "Light Frame");
    std::fs::create_dir_all(root.join("masters")).unwrap();
    write_fits_with_imagetyp(&root.join("masters"), "master_dark.fits", "Dark Frame");

    let db = test_db().await;
    let pool = db.pool();
    let classify_item = |id: &'static str| {
        let req = ClassifyRequest {
            inbox_item_id: id.to_owned(),
            root_absolute_path: root.to_owned(),
            force_rescan: false,
        };
        classify(pool, req)
    };
    let evidence = |id: &'static str| async move {
        let rows = inbox_repo::list_evidence(pool, id).await.unwrap();
        rows.into_iter().map(|e| (e.id, e.relative_file_path)).collect::<Vec<_>>()
    };
    let paths = |rows: Vec<(String, String)>| -> Vec<String> {
        rows.into_iter().map(|(_, path)| path).collect()
    };

    let legacy_ids = legacy.map(|(id, ..)| id);
    let reused = ["item-plain", "item-master"];
    let items = legacy
        .map(|(id, path, ..)| (id, path))
        .into_iter()
        .chain([("item-plain", "plain"), ("item-master", "masters/master_dark.fits")]);
    for (id, relative_path) in items {
        repo::insert_inbox_item(
            pool,
            &InsertInboxItem {
                id,
                root_id: "root-1",
                relative_path,
                file_count: 0,
                content_signature: None,
                lane: "fits",
            },
        )
        .await
        .unwrap();
    }
    sqlx::query("UPDATE inbox_items SET is_master_item = 1 WHERE id = 'item-master'")
        .execute(pool)
        .await
        .unwrap();

    for id in legacy_ids.into_iter().chain(reused) {
        classify_item(id).await.unwrap();
    }
    assert_eq!(paths(evidence("item-plain").await), ["plain/x.fits"]);
    assert_eq!(paths(evidence("item-master").await), ["masters/master_dark.fits"]);

    // Rewrite each legacy row the way the old producer stored it.
    for (id, _, _, _, current, old) in legacy {
        assert_eq!(paths(evidence(id).await), [current], "{id}: current text");
        sqlx::query(
            "UPDATE inbox_classification_evidence SET relative_file_path = ? \
             WHERE inbox_item_id = ?",
        )
        .bind(old)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    }
    let mut before = Vec::new();
    for id in reused {
        before.push(evidence(id).await);
    }

    for id in legacy_ids.into_iter().chain(reused) {
        classify_item(id).await.unwrap();
    }
    let mut recomputed = Vec::new();
    for (id, _, _, _, current, old) in legacy {
        let rows = evidence(id).await;
        assert_eq!(paths(rows.clone()), [current], "{id}: {old} is recomputed");
        recomputed.push(rows);
    }
    for (id, rows) in reused.into_iter().zip(before) {
        assert_eq!(evidence(id).await, rows, "{id}: its own files are served from the cache");
    }

    for id in legacy_ids {
        classify_item(id).await.unwrap();
    }
    for (id, rows) in legacy_ids.into_iter().zip(recomputed) {
        assert_eq!(evidence(id).await, rows, "{id}: recomputed text is served from the cache");
    }
}
