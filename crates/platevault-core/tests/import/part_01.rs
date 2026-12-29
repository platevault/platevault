// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn preview_routes_lights_and_calibration_with_templated_paths() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("lights/NGC7000_Ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("lights/NGC7000_Ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    flat(&card.join("flats/flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    dark(&card.join("darks/dark_300_001.fits"), "2026-04-12T20:00:00");
    untyped(&card.join("untyped_001.fits"), "2026-04-12T23:00:00");
    untyped(&card.join("untyped_002.fits"), "2026-04-12T23:01:00");

    let preview = fixture.preview().await;

    assert_eq!(preview.state, ImportState::Previewed);
    assert_eq!(preview.items.len(), 6, "every source frame is listed");
    // The lights have no pointing, so their session has no Target and OBJECT
    // never names their folder (D-W129, J31 S3): `{target}` is left out with
    // its separator (STO-IMP-FR-07, ruling 2026-12-10).
    for (relative, expected) in [
        ("lights/NGC7000_Ha_001.fits", "Ha/2026-04-12/light/NGC7000_Ha_001.fits"),
        ("lights/NGC7000_Ha_002.fits", "Ha/2026-04-12/light/NGC7000_Ha_002.fits"),
    ] {
        let light = item(&preview, relative);
        assert_eq!(light.phase, ImportItemPhase::Ready, "{relative}");
        assert_eq!(light.classification, Some(NamingFrameType::Light));
        assert_eq!(light.role, Some(LocationRole::Captures));
        assert_eq!(light.destination_location_id, Some(fixture.captures_id));
        assert_eq!(destination_text(light), rel(expected).display(), "lights keep their basename");
        assert_eq!(light.fallbacks, [], "OBJECT never fills {{target}} and no fallback is written");
        assert_eq!(light.omitted, ["target"], "the row names the token it left out");
        assert_eq!(light.sha256.as_deref(), Some(digest(&card.join(relative)).as_str()));
    }
    let flat = item(&preview, "flats/flat_Ha_001.fits");
    assert_eq!(flat.phase, ImportItemPhase::Ready);
    assert_eq!(flat.classification, Some(NamingFrameType::Flat));
    assert_eq!(flat.role, Some(LocationRole::Calibration));
    assert_eq!(flat.destination_location_id, fixture.calibration_id);
    assert_eq!(destination_text(flat), rel("flats/Ha/2026-04-12/flat_Ha_001.fits").display());
    let dark = item(&preview, "darks/dark_300_001.fits");
    assert_eq!(dark.classification, Some(NamingFrameType::Dark));
    assert_eq!(dark.destination_location_id, fixture.calibration_id);
    assert_eq!(destination_text(dark), rel("darks/300/dark_300_001.fits").display());
    for relative in ["untyped_001.fits", "untyped_002.fits"] {
        let held = item(&preview, relative);
        assert_eq!(held.phase, ImportItemPhase::Unclassified, "{relative}");
        assert_eq!(held.classification, None);
        assert!(held.destination_path.is_none(), "an untyped frame has no destination");
    }

    let captures = preview
        .destinations
        .iter()
        .find(|destination| destination.location_id == fixture.captures_id)
        .unwrap();
    let light_bytes: u64 = ["lights/NGC7000_Ha_001.fits", "lights/NGC7000_Ha_002.fits"]
        .iter()
        .map(|relative| fs::metadata(card.join(relative)).unwrap().len())
        .sum();
    assert!(captures.chosen);
    assert_eq!((captures.items, captures.bytes), (2, light_bytes));
    assert!(captures.free_bytes.is_some_and(|free| free > 0), "free space is read");
    assert_eq!(captures.writability, Writability::Writable);
    let calibration = preview
        .destinations
        .iter()
        .find(|destination| Some(destination.location_id) == fixture.calibration_id)
        .unwrap();
    assert_eq!(calibration.items, 2);
    assert_eq!(calibration.writability, Writability::Writable);
    assert_eq!(preview.summary.ready, 4);
    assert_eq!(preview.summary.unclassified, 2);

    assert!(files_below(&fixture.captures).is_empty(), "the preview writes nothing");
    assert!(files_below(&fixture.calibration).is_empty(), "the preview writes nothing");
}

/// A frame the template names no folder for is held, and the row keeps the
/// names of the tokens it left out, also after a reopen (STO-IMP-FR-07).
#[tokio::test]
async fn a_destination_with_every_token_missing_is_held_naming_them() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("light_001.fits"), None, "Ha", "2026-04-12T22:00:00");
    fixture
        .library
        .save_naming_template(NamingFrameType::Light, "{target}_{binning}")
        .await
        .unwrap();
    let preview = fixture.preview().await;
    let check = |operation: &ImportOperation| {
        let held = item(operation, "light_001.fits");
        assert_eq!(held.phase, ImportItemPhase::Blocked, "{held:?}");
        assert_eq!(held.destination_path, None, "nothing to transfer to");
        assert_eq!(held.omitted, ["target", "binning"]);
        match &held.block {
            Some(ImportBlock::Naming { detail }) => {
                assert!(detail.contains("target, binning"), "{detail:?}");
            }
            other => panic!("held by the template, got {other:?}"),
        }
    };
    check(&preview);
    let reopened = Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
    check(&reopened.import_operation(preview.id).await.unwrap());
}

/// A frame whose value the template refuses is held on its own row with the
/// engine's detail; the other frames of the preview still render.
#[tokio::test]
async fn one_refused_frame_is_held_and_the_rest_of_the_preview_renders() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("good.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("bad.fits"), Some("NGC7000"), "CON", "2026-04-12T22:05:00");

    let preview = fixture.preview().await;

    assert_eq!(item(&preview, "good.fits").phase, ImportItemPhase::Ready);
    let bad = item(&preview, "bad.fits");
    assert_eq!(bad.phase, ImportItemPhase::Blocked, "{bad:?}");
    assert_eq!(bad.destination_path, None);
    assert!(matches!(bad.block, Some(ImportBlock::Naming { .. })), "{bad:?}");
}

#[tokio::test]
async fn unclassified_held_until_typed() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    untyped(&card.join("frame_a.fits"), "2026-04-12T23:00:00");
    untyped(&card.join("frame_b.fits"), "2026-04-12T23:01:00");

    let preview = fixture.preview().await;
    let (a, b) = (item(&preview, "frame_a.fits").clone(), item(&preview, "frame_b.fits").clone());
    assert_eq!((a.phase, b.phase), (ImportItemPhase::Unclassified, ImportItemPhase::Unclassified));

    let typed = fixture
        .library
        .set_import_type(preview.id, preview.revision, a.seq, Some(NamingFrameType::Flat))
        .await
        .unwrap();
    let a = item(&typed, "frame_a.fits");
    assert_eq!(a.user_type, Some(NamingFrameType::Flat));
    assert_eq!(a.phase, ImportItemPhase::Ready, "a typed frame routes and is offered");
    assert_eq!(a.destination_location_id, fixture.calibration_id);
    assert_eq!(destination_text(a), rel("flats/2026-04-12/frame_a.fits").display());
    assert_eq!(a.fallbacks, [], "the missing filter is left out, not written as a fallback");
    assert_eq!(a.omitted, ["filter"], "the stored row names the token it left out");
    assert_eq!(item(&typed, "frame_b.fits").phase, ImportItemPhase::Unclassified);
    let stale = fixture
        .library
        .set_import_type(preview.id, preview.revision, b.seq, Some(NamingFrameType::Dark))
        .await;
    assert!(
        matches!(stale, Err(LibraryError::Conflict { .. })),
        "a choice made against an older preview is refused"
    );

    let trash = fixture.trash();
    let done = fixture.run(&typed, ImportMode::Copy, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "frame_a.fits").phase, ImportItemPhase::Copied);
    assert_eq!(item(&done, "frame_b.fits").phase, ImportItemPhase::Unclassified);
    assert_eq!(done.summary.imported, 2);
    assert_eq!(done.summary.unclassified, 1, "the summary lists the held frame");
    let everywhere: Vec<PathBuf> =
        [files_below(&fixture.captures), files_below(&fixture.calibration)].concat();
    assert!(
        everywhere.iter().all(|path| !path.ends_with("frame_b.fits")),
        "an untyped frame is never imported: {everywhere:?}"
    );
    let calibration =
        fixture.library.catalog().location_assets(fixture.calibration_id.unwrap()).await.unwrap();
    assert_eq!(calibration.len(), 1, "only the typed frame reaches the catalog");
    let typed = &calibration[0];
    assert_eq!(typed.observed.image_type, None, "the header bytes are untouched");
    assert_eq!(
        typed.effective.image_type.as_deref(),
        Some("Flat"),
        "the catalog holds the frame as the type the user gave it"
    );
}

#[tokio::test]
async fn growing_file_waits_to_settle() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let growing = light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    // The file grows at a fixed point between the two observations, from this
    // thread, so no scheduler delay can make it look settled.
    let growing_check = ImportCheck {
        settle_interval: Duration::from_millis(20),
        between_checks: Some(grow),
        after_hash: None,
        before_listing: None,
        change_time: None,
        after_offline: None,
        after_step: None,
        fail_write: None,
    };
    let check = growing_check;

    let preview = fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(card) }, check)
        .await
        .unwrap();
    let held = item(&preview, "light_002.fits");
    assert_eq!(held.phase, ImportItemPhase::Settling, "a file still being written waits");
    assert_eq!(held.sha256, None, "nothing about a growing file is approved");
    assert_eq!(item(&preview, "light_001.fits").phase, ImportItemPhase::Ready);
    assert_eq!(preview.summary.settling, 1);

    grow(card);
    let still = fixture.library.recheck_import(preview.id, preview.revision, check).await.unwrap();
    assert_eq!(item(&still, "light_002.fits").phase, ImportItemPhase::Settling);

    let quiet = ImportCheck { between_checks: None, ..growing_check };
    let settled = fixture.library.recheck_import(still.id, still.revision, quiet).await.unwrap();
    let offered = item(&settled, "light_002.fits");
    assert_eq!(offered.phase, ImportItemPhase::Ready, "offered once unchanged across checks");
    assert_eq!(offered.sha256.as_deref(), Some(digest(&growing).as_str()));
    assert_eq!(files_below(&fixture.captures), [] as [std::path::PathBuf; 0]);
}

#[tokio::test]
async fn sha_duplicate_skipped_incl_same_import_and_import_new() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    // A frame already indexed in the library, never hashed by the catalog.
    let indexed = light(
        &fixture.captures.join("existing/NGC7000_Ha_000.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-04-11T22:00:00",
    );
    assert_eq!(
        scan_support::scan_to_end(&fixture.library, fixture.captures_id).await.state,
        ScanState::Completed
    );
    let indexed_id =
        fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap()[0].id;
    fs::copy(&indexed, card.join("copy_of_000.fits")).unwrap();
    let a = light(&card.join("a.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    fs::copy(&a, card.join("b.fits")).unwrap();
    light(&card.join("c.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let source = fixture.library.save_import_source("SD card".into(), native(card)).await.unwrap();

    let first = fixture
        .library
        .preview_import(ImportSourceSpec::Saved { id: source.id }, CHECK)
        .await
        .unwrap();
    assert_eq!(first.source_id, Some(source.id));
    assert_eq!(
        item(&first, "copy_of_000.fits").duplicate,
        Some(ImportDuplicate::IndexedFrame { asset_id: indexed_id }),
        "a file matching an indexed frame is skipped"
    );
    assert_eq!(item(&first, "copy_of_000.fits").phase, ImportItemPhase::Duplicate);
    let a_seq = item(&first, "a.fits").seq;
    assert_eq!(item(&first, "a.fits").phase, ImportItemPhase::Ready);
    assert_eq!(
        item(&first, "b.fits").duplicate,
        Some(ImportDuplicate::SameImport { seq: a_seq, source_path: native(&a) }),
        "only the first copy within an import is imported"
    );
    assert_eq!(first.summary.duplicates, 2);

    let trash = fixture.trash();
    let done = fixture.run(&first, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(done.summary.imported, 2, "a and c");
    assert_eq!(done.summary.duplicates, 2);
    let sources = fixture.library.import_sources().await.unwrap();
    assert!(sources[0].source.last_imported_at.is_some(), "the source records its import");

    // New frames, and an earlier frame copied back under a new name.
    light(&card.join("d.fits"), Some("NGC7000"), "Ha", "2026-04-13T22:00:00");
    light(&card.join("e.fits"), Some("NGC7000"), "Ha", "2026-04-13T22:05:00");
    fs::copy(&a, card.join("a_again.fits")).unwrap();
    let again = fixture
        .library
        .preview_import(ImportSourceSpec::Saved { id: source.id }, CHECK)
        .await
        .unwrap();
    for relative in ["a.fits", "b.fits", "c.fits", "a_again.fits"] {
        assert_eq!(
            item(&again, relative).duplicate,
            Some(ImportDuplicate::SameSource { operation_id: first.id }),
            "{relative} was already imported from this source"
        );
    }
    assert_eq!(item(&again, "d.fits").phase, ImportItemPhase::Ready);
    assert_eq!(item(&again, "e.fits").phase, ImportItemPhase::Ready);

    let done = fixture.run(&again, ImportMode::Copy, &trash).await;
    assert_eq!(done.summary.imported, 2, "Import new imports only the new frames");
    assert_eq!(done.summary.duplicates, 5);
    let copies_of_a = files_below(&fixture.captures)
        .iter()
        .filter(|path| digest(&fixture.captures.join(path)) == digest(&a))
        .count();
    assert_eq!(copies_of_a, 1, "no second copy is created");
}

#[tokio::test]
async fn collision_with_different_bytes_blocks_item() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let one = light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let two = light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    light(&card.join("light_003.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
    let folder = fixture.captures.join("Ha/2026-04-12/light".split('/').collect::<PathBuf>());
    fs::create_dir_all(&folder).unwrap();
    let occupant = folder.join("light_001.fits");
    fs::write(&occupant, b"a different frame that happens to share the name").unwrap();
    let occupant_digest = digest(&occupant);
    fs::copy(&two, folder.join("light_002.fits")).unwrap();

    let preview = fixture.preview().await;
    let blocked = item(&preview, "light_001.fits");
    assert_eq!(blocked.phase, ImportItemPhase::Blocked);
    assert_eq!(blocked.block, Some(ImportBlock::Collision { path: native(&occupant) }));
    let same = item(&preview, "light_002.fits");
    assert_eq!(same.phase, ImportItemPhase::Duplicate, "identical bytes are a duplicate");
    assert!(matches!(same.duplicate, Some(ImportDuplicate::AtDestination { .. })));
    assert_eq!(item(&preview, "light_003.fits").phase, ImportItemPhase::Ready);

    let left_out = fixture
        .library
        .set_import_excluded(preview.id, preview.revision, blocked.seq, true)
        .await
        .unwrap();
    assert_eq!(item(&left_out, "light_001.fits").phase, ImportItemPhase::Excluded);
    let trash = fixture.trash();
    let done = fixture.run(&left_out, ImportMode::Copy, &trash).await;
    assert_eq!(item(&done, "light_003.fits").phase, ImportItemPhase::Copied, "others proceed");
    assert_eq!(item(&done, "light_001.fits").phase, ImportItemPhase::Excluded);
    assert_eq!(digest(&occupant), occupant_digest, "PlateVault never overwrites the file");

    // A changed template routes the blocked frame somewhere free.
    fixture
        .library
        .save_naming_template(NamingFrameType::Light, "{target}/{date}/{filter}/")
        .await
        .unwrap();
    let moved_on = fixture.preview().await;
    let free = item(&moved_on, "light_001.fits");
    assert_eq!(free.phase, ImportItemPhase::Ready);
    assert_eq!(destination_text(free), rel("2026-04-12/Ha/light_001.fits").display());
    assert_eq!(digest(&one), free.sha256.clone().unwrap());
}

#[tokio::test]
async fn copy_verifies_and_leaves_source() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
        flat(&card.join("flat_001.fits"), "Ha", "2026-04-12T21:00:00"),
    ];
    let before: Vec<String> = sources.iter().map(|source| digest(source)).collect();

    let preview = fixture.preview().await;
    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(done.mode, Some(ImportMode::Copy));
    for (source, digest_before) in sources.iter().zip(&before) {
        let relative = source.file_name().unwrap().to_str().unwrap();
        let copied = item(&done, relative);
        assert_eq!(copied.phase, ImportItemPhase::Copied, "{relative}");
        assert!(copied.landed);
        assert_eq!(copied.sha256.as_ref(), Some(digest_before));
        assert_eq!(&digest(&fixture.destination(copied)), digest_before, "re-read matches");
        assert_eq!(&digest(source), digest_before, "the source is unchanged");
    }
    assert!(trash.moved().is_empty(), "Copy never asks the OS Trash for anything");
    assert_eq!(done.summary.imported, 3);
    assert_eq!(done.summary.sources_trashed, 0);
}

#[tokio::test]
async fn a_settled_import_starts_a_duplicate_scan() {
    // LIB-AC-43: a completed Import is followed by a duplicate scan whose
    // outcome Activity records.
    let fixture = Fixture::new().await;
    light(&fixture.card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let scan = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let rows = fixture.library.catalog().activity_operations(None, 0, 100).await.unwrap();
            if let Some(row) = rows
                .into_iter()
                .find(|row| row.kind == ActivityKind::DuplicateScan && row.status.is_terminal())
            {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("a duplicate scan settles after the Import");
    assert_eq!(scan.status, OperationStatus::Succeeded, "{scan:?}");
    assert_eq!(scan.duplicates, Some(DuplicateScanOutcome { copies: 0, bytes: 0 }));
}

#[tokio::test]
async fn a_settled_copy_import_is_one_activity_row_after_reopening() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    // A standalone Copy is its own row.
    let loose = fixture.temp.path().join("loose.fits");
    fs::write(&loose, b"loose frame").unwrap();
    let drafts = vec![StorageItemDraft {
        source: fixture.library.review_storage_entry(native(&loose)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(&fixture.captures),
            relative: native(Path::new("loose/loose.fits")),
        }),
    }];
    let copy = fixture
        .library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    let copied = fixture.library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    assert_eq!(copied.items[0].outcome, Some(ItemOutcome::Copied));

    let reopened = Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
    let rows = reopened.catalog().activity_operations(None, 0, 100).await.unwrap();
    let listed: Vec<(Uuid, ActivityKind)> = rows
        .iter()
        .filter(|row| matches!(row.kind, ActivityKind::Import | ActivityKind::Transfer))
        .map(|row| (row.id, row.kind))
        .collect();
    assert_eq!(listed.len(), 2, "the Import and the standalone Copy, nothing twice: {listed:?}");
    assert!(listed.contains(&(done.id, ActivityKind::Import)));
    assert!(listed.contains(&(copy, ActivityKind::Transfer)));
    let import = rows.iter().find(|row| row.id == done.id).unwrap();
    assert_eq!(import.status, OperationStatus::Succeeded);
}

#[tokio::test]
async fn move_trashes_source_only_after_verify_and_reverify() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
        light(&card.join("light_003.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00"),
    ];
    let snapshot: Vec<String> = sources.iter().map(|source| digest(source)).collect();
    let preview = fixture.preview().await;
    let destinations: Vec<(PathBuf, PathBuf)> = sources
        .iter()
        .map(|source| {
            let relative = source.file_name().unwrap().to_str().unwrap();
            (source.clone(), fixture.destination(item(&preview, relative)))
        })
        .collect();

    // A tool rewrites light_002 in place, keeping its size and modification
    // time, after its copy verified and right before its source would move.
    let drifting = sources[1].clone();
    let verified_at_move = Arc::new(Mutex::new(Vec::new()));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    trash.on_support = Some(Box::new(move |entry| {
        if entry == drifting {
            let modified = fs::metadata(entry).unwrap().modified().unwrap();
            let mut file = fs::OpenOptions::new().write(true).open(entry).unwrap();
            file.seek(SeekFrom::Start(2880)).unwrap();
            file.write_all(&[7; 16]).unwrap();
            file.set_modified(modified).unwrap();
            file.sync_all().unwrap();
        }
    }));
    {
        let (log, destinations, snapshot) =
            (Arc::clone(&verified_at_move), destinations.clone(), snapshot.clone());
        trash.after_move = Some(Box::new(move |entry| {
            let index = destinations.iter().position(|(source, _)| source == entry).unwrap();
            let destination = &destinations[index].1;
            log.lock().push(destination.exists() && digest(destination) == snapshot[index]);
        }));
    }
    let trash = Arc::new(trash);

    let done = fixture.run(&preview, ImportMode::Move, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "light_001.fits").phase, ImportItemPhase::Moved);
    assert_eq!(item(&done, "light_003.fits").phase, ImportItemPhase::Moved);
    let kept = item(&done, "light_002.fits");
    assert_eq!(kept.phase, ImportItemPhase::SourceKept, "a drifted source is kept");
    assert_eq!(reason_code(kept), Some(ReasonCode::SourceDrift), "and the item is named");
    assert!(sources[1].exists(), "the drifted source stays in place");
    assert_ne!(digest(&sources[1]), snapshot[1]);
    assert_eq!(digest(&destinations[1].1), snapshot[1], "both versions are kept");
    assert_eq!(trash.moved(), vec![sources[0].clone(), sources[2].clone()]);
    assert_eq!(
        *verified_at_move.lock(),
        vec![true, true],
        "each source left only once its destination held the verified snapshot"
    );
    assert!(!sources[0].exists() && !sources[2].exists());
    assert_eq!(done.summary.sources_trashed, 2);
    assert_eq!(done.summary.sources_kept, 1);
    assert_eq!(done.summary.failed_verification, 1);
}

#[tokio::test]
async fn no_trash_volume_reports_copied_source_kept() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    trash.support = TrashSupport::Unsupported {
        reason: TrashUnsupported::DeletesImmediately,
        detail: "the smbfs network volume has no Trash: macOS deletes items there immediately"
            .into(),
    };
    let trash = Arc::new(trash);

    let preview = fixture.preview().await;
    let done = fixture.run(&preview, ImportMode::Move, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    for source in &sources {
        let relative = source.file_name().unwrap().to_str().unwrap();
        let kept = item(&done, relative);
        assert_eq!(kept.phase, ImportItemPhase::SourceKept, "copied, source kept");
        assert_eq!(reason_code(kept), Some(ReasonCode::TrashUnsupported));
        assert!(kept.landed);
        assert_eq!(digest(&fixture.destination(kept)), digest(source));
        assert!(source.exists(), "nothing is permanently deleted");
    }
    assert_eq!(trash.moved(), [] as [std::path::PathBuf; 0]);
    assert_eq!(done.summary.sources_kept, 2);
    assert_eq!(done.summary.sources_trashed, 0);
    assert_eq!(done.summary.imported, 2);
}

#[cfg(unix)]
#[tokio::test]
async fn network_source_unmount_resumes() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
        light(&card.join("light_003.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00"),
    ];
    let unmounted = fixture.temp.path().join("share").join("card (unmounted)");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        // The share drops right after the first source reached the OS Trash.
        let (card, unmounted) = (card.clone(), unmounted.clone());
        let dropped = AtomicBool::new(false);
        trash.after_move = Some(Box::new(move |_| {
            if !dropped.swap(true, Ordering::AcqRel) {
                fs::rename(&card, &unmounted).unwrap();
            }
        }));
    }
    let trash = Arc::new(trash);
    let preview = fixture.preview().await;

    let interrupted = fixture.run(&preview, ImportMode::Move, &trash).await;

    assert_eq!(interrupted.state, ImportState::Interrupted);
    assert_eq!(interrupted.source_availability, Availability::Offline);
    let first = item(&interrupted, "light_001.fits");
    assert_eq!(first.phase, ImportItemPhase::Moved, "a verified item keeps its state");
    let first_destination = fixture.destination(first);
    let first_inode = inode(&first_destination);
    for relative in ["light_002.fits", "light_003.fits"] {
        assert_eq!(item(&interrupted, relative).phase, ImportItemPhase::Pending, "{relative}");
    }
    assert_eq!(trash.moved(), vec![sources[0].clone()], "no unverified source is trashed");
    assert_eq!(interrupted.summary.pending, 2);

    fs::rename(&unmounted, &card).unwrap();
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    assert_eq!(resumed.source_availability, Availability::Available);
    for relative in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "{relative}");
    }
    assert_eq!(inode(&first_destination), first_inode, "a verified item is not copied again");
    assert_eq!(trash.moved(), sources.to_vec());
    let landed = files_below(&fixture.captures);
    assert_eq!(landed.len(), 3, "one copy each and no partial copy left behind: {landed:?}");
}

/// #2407 r8 (R19), from the subagent's path: the share drops mid-Move and the
/// run's next step looks and finds it gone; the share is back before that
/// look's stop is recorded. The loss that look saw still reaches another
/// preview of the folder, which then holds its digests.
#[cfg(unix)]
#[tokio::test]
async fn a_loss_the_runs_journal_step_saw_is_recorded() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    for (name, at) in [("light_001", "22:00"), ("light_002", "22:05"), ("light_003", "22:10")] {
        light(
            &card.join(format!("{name}.fits")),
            Some("NGC7000"),
            "Ha",
            &format!("2026-04-12T{at}:00"),
        );
    }
    let unmounted = card.with_file_name("card (unmounted)");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (card, unmounted) = (card.clone(), unmounted.clone());
        let dropped = AtomicBool::new(false);
        trash.after_move = Some(Box::new(move |_| {
            if !dropped.swap(true, Ordering::AcqRel) {
                fs::rename(&card, &unmounted).unwrap();
            }
        }));
    }
    let trash = Arc::new(trash);
    let preview = fixture.preview().await;
    let other = fixture.preview().await;
    let started =
        fixture.library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let returning = ImportCheck { after_offline: Some(return_card), ..CHECK };

    let ran =
        fixture.library.run_import_checked(started.id, as_dyn(&trash), returning).await.unwrap();

    assert!(!unmounted.exists(), "the share is back");
    assert_eq!(ran.state, ImportState::Interrupted, "stopped on the look that saw it gone");
    let shown = fixture.library.import_operation(other.id).await.unwrap();
    for relative in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        assert_eq!(
            item(&shown, relative).block,
            Some(ImportBlock::SourceMissing),
            "{relative}: the loss the run saw is recorded"
        );
    }
    let resumed = fixture.library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(resumed.state, ImportState::Settled, "{:?}", resumed.summary);
}

// PR-justified: a run cut off at any step (power cut, crash) must reopen as a normal return does; nightly is too late for a step boundary that loses an import.
/// #2407 r8 review: a run stopped at any step boundary of `advance_import`
/// (k = 1..N), then the catalog opened again by a new `Library`, reads as a
/// run that returned normally does (k = 0): Interrupted, so Retry is
/// offered; every item of the sibling preview held; and Retry then moves
/// each file once. The run is the journal-loss Move: the share drops after
/// the first Trash move and is back before the run records it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_stopped_at_any_step_reopens_as_a_normal_return_does() {
    const FILES: [&str; 3] = ["light_001.fits", "light_002.fits", "light_003.fits"];
    let mut steps = None;
    let mut k = 0;
    while steps.is_none_or(|steps| k <= steps) {
        // k = 0, the run that returns normally, always runs; the sampled
        // lane stops at a spread of the other step boundaries.
        if let Some(total) = steps {
            if !support::sampled(k, total) {
                k += 1;
                continue;
            }
        }
        let fixture = Fixture::new().await;
        let card = fixture.card.clone();
        for (name, at) in FILES.iter().zip(["22:00", "22:05", "22:10"]) {
            light(&card.join(name), Some("NGC7000"), "Ha", &format!("2026-04-12T{at}:00"));
        }
        let unmounted = card.with_file_name("card (unmounted)");
        let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
        {
            let (card, unmounted) = (card.clone(), unmounted.clone());
            let dropped = AtomicBool::new(false);
            trash.after_move = Some(Box::new(move |_| {
                if !dropped.swap(true, Ordering::AcqRel) {
                    fs::rename(&card, &unmounted).unwrap();
                }
            }));
        }
        let trash = Arc::new(trash);
        let preview = fixture.preview().await;
        let other = fixture.preview().await;
        let started = fixture
            .library
            .start_import(preview.id, preview.revision, ImportMode::Move)
            .await
            .unwrap();
        let check = ImportCheck {
            after_offline: Some(return_card),
            after_step: Some(crash_after_step),
            ..CHECK
        };
        STEPS.store(0, Ordering::Release);
        CRASH_AT.store(k, Ordering::Release);
        let library = Arc::clone(&fixture.library);
        let dyn_trash = as_dyn(&trash);
        let ran =
            tokio::spawn(
                async move { library.run_import_checked(started.id, dyn_trash, check).await },
            )
            .await;
        match (k, ran) {
            (0, Ok(Ok(ran))) => {
                assert_eq!(ran.state, ImportState::Interrupted);
                steps = Some(STEPS.load(Ordering::Acquire));
            }
            (0, other) => panic!("the normal run: {other:?}"),
            (_, Err(stopped)) => assert!(stopped.is_panic(), "k {k}: {stopped:?}"),
            (_, Ok(ran)) => panic!("k {k}: the run did not stop: {:?}", ran.map(|ran| ran.state)),
        }
        // The share is mounted when the app starts again.
        return_card(&card);
        let reopened =
            Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
        let shown = reopened.import_operation(started.id).await.unwrap();
        assert_eq!(shown.state, ImportState::Interrupted, "k {k}: Retry is offered");
        let sibling = reopened.import_operation(other.id).await.unwrap();
        for relative in FILES {
            assert_eq!(
                item(&sibling, relative).block,
                Some(ImportBlock::SourceMissing),
                "k {k}: {relative} held"
            );
        }
        let retry = Arc::new(FakeTrash::new(&fixture.temp.path().join("bin-retry")));
        let resumed = reopened.run_import(started.id, as_dyn(&retry)).await.unwrap();
        assert_eq!(resumed.state, ImportState::Settled, "k {k}: {:?}", resumed.summary);
        for relative in FILES {
            assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "k {k}: {relative}");
        }
        assert_eq!(trash.moved().len() + retry.moved().len(), 3, "k {k}: each source trashed once");
        let landed = files_below(&fixture.captures);
        assert_eq!(landed.len(), 3, "k {k}: one copy each: {landed:?}");
        k += 1;
    }
    assert!(steps.is_some_and(|steps| steps >= 4), "the run has its steps: {steps:?}");
}

/// STO-IMP-FR-06, plan task 5: hashing a source reports each file as it is
/// kept, and a share dropped mid-hash resumes after the remount without
/// rehashing finished files: the cut-off file is read, and a finished file is
/// read again only when its change time moved (here: rewritten while away,
/// size and mtime kept).
#[cfg(unix)]
#[tokio::test]
async fn network_source_unmount_mid_hash_resumes_and_rereads_only_changed_files() {
    let reread = unmount_mid_hash(drop_share_after_second_hash, true).await;
    assert_eq!(reread, ["light_001.fits", "light_003.fits"], "the changed and the cut-off file");
}

/// The same, with the share back unchanged: only the cut-off file is read.
#[cfg(unix)]
#[tokio::test]
async fn network_source_unmount_mid_hash_resumes_without_rehashing_finished_files() {
    let reread = unmount_mid_hash(drop_identical_share_after_second_hash, false).await;
    assert_eq!(reread, ["light_003.fits"], "only the cut-off file");
}

/// Review r1 of #2407 replayed: the share drops mid-hash, a kept file is
/// rewritten with its stats kept while it is gone, and the share returns.
#[cfg(unix)]
#[tokio::test]
async fn r1_probe_mid_hash_drop_then_rewrite_rereads() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let unmounted = card.with_file_name("card (unmounted)");
    for (name, start) in [
        ("light_001.fits", "2026-04-12T22:00:00"),
        ("light_002.fits", "2026-04-12T22:05:00"),
        ("light_003.fits", "2026-04-12T22:10:00"),
    ] {
        light(&card.join(name), Some("NGC7000"), "Ha", start);
    }
    let dropping = ImportCheck { after_hash: Some(drop_share_at_second), ..CHECK };
    let preview = fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(&card) }, dropping)
        .await
        .unwrap();
    rewrite_keeping_size_and_mtime(&unmounted.join("light_001.fits"));
    fs::rename(&unmounted, &card).unwrap();
    let current = fixture.library.import_operation(preview.id).await.unwrap();
    let resumed =
        fixture.library.recheck_import(preview.id, current.revision, CHECK).await.unwrap();
    for name in ["light_001.fits", "light_002.fits", "light_003.fits"] {
        let now = item(&resumed, name);
        let bytes = support::digest(&card.join(name));
        assert_eq!(now.sha256.as_deref(), Some(bytes.as_str()), "{name}: {now:?}");
    }
}

/// Review r2 of #2407, finding 1, replayed: a completed preview, a recheck
/// refused offline, `light_001` rewritten with its stats kept, the remount.
#[cfg(unix)]
#[tokio::test]
async fn r2_probe_offline_recheck_then_rewrite_rereads() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let unmounted = card.with_file_name("card (unmounted)");
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let preview = fixture.preview().await;
    fs::rename(&card, &unmounted).unwrap();
    let offline = fixture.library.recheck_import(preview.id, preview.revision, CHECK).await;
    assert!(offline.is_err(), "{offline:?}");
    rewrite_keeping_size_and_mtime(&unmounted.join("light_001.fits"));
    fs::rename(&unmounted, &card).unwrap();
    let current = fixture.library.import_operation(preview.id).await.unwrap();
    let resumed =
        fixture.library.recheck_import(preview.id, current.revision, CHECK).await.unwrap();
    assert_eq!(
        item(&resumed, "light_001.fits").sha256.as_deref(),
        Some(support::digest(&card.join("light_001.fits")).as_str())
    );
}

/// Review r2 of #2407, finding 2, replayed: both files of a preview change
/// their mtime, and Check again counts both before it hashes either.
#[cfg(unix)]
#[tokio::test]
async fn r2_probe_recheck_counts_changed_files_up_front() {
    let fixture = Fixture::new().await;
    let card = fixture.card.clone();
    let files = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let preview = fixture.preview().await;
    for path in &files {
        let modified = fs::metadata(path).unwrap().modified().unwrap() + Duration::from_secs(5);
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
    }
    let mut hashing = fixture.library.subscribe_import_hashing();
    fixture.library.recheck_import(preview.id, preview.revision, CHECK).await.unwrap();
    let events = progress_of(&mut hashing);
    let counts: Vec<_> = events.iter().map(|event| (event.hashed, event.total)).collect();
    assert_eq!(counts, [(1, 2), (2, 2)], "{events:?}");
    assert_eq!(events[0].total_bytes, events[1].hashed_bytes, "{events:?}");
}

#[tokio::test]
async fn imported_lights_appear_in_sessions_without_inbox() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("NGC7000_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("NGC7000_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    light(&card.join("mystery_001.fits"), None, "OIII", "2026-04-12T23:00:00");
    light(&card.join("mystery_002.fits"), None, "OIII", "2026-04-12T23:05:00");
    flat(&card.join("flat_001.fits"), "Ha", "2026-04-12T21:00:00");
    dark(&card.join("dark_001.fits"), "2026-04-12T20:00:00");

    let preview = fixture.preview().await;
    let mystery = item(&preview, "mystery_001.fits");
    assert_eq!(destination_text(mystery), rel("OIII/2026-04-12/light/mystery_001.fits").display());
    assert_eq!(mystery.fallbacks, [], "the missing Target is left out, not a fallback");
    assert_eq!(mystery.omitted, ["target"]);

    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;

    assert_eq!(done.state, ImportState::Settled);
    assert!(done.items.iter().all(|item| item.indexed), "indexed as landed: {:?}", done.items);
    let sessions = fixture.library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2, "the lights appear in Sessions with no confirm step");
    assert_eq!(sessions.iter().map(|summary| summary.asset_count).sum::<u64>(), 4);
    assert!(sessions.iter().all(|summary| summary.location_ids == vec![fixture.captures_id]));
    let calibration =
        fixture.library.catalog().location_assets(fixture.calibration_id.unwrap()).await.unwrap();
    assert_eq!(calibration.len(), 2, "calibration frames land in the Calibration library");
    let mut mystery_session = None;
    for summary in &sessions {
        let detail = fixture.library.catalog().session(summary.session.id).await.unwrap();
        assert!(
            detail.assets.iter().all(|asset| calibration.iter().all(|frame| frame.id != asset.id)),
            "no calibration frame appears in Sessions"
        );
        if detail.assets.iter().all(|asset| asset.effective.object.is_none()) {
            mystery_session = Some(summary.session.id);
        }
    }
    let mystery_session = mystery_session.expect("a session holds the lights with no OBJECT");
    let associations = fixture.library.catalog().associations(mystery_session).await.unwrap();
    assert!(
        !associations.iter().any(|association| association.kind == AssociationKind::Target
            && association.state == AssociationState::Confirmed),
        "import confirms no Target: the session needs one"
    );
}

#[tokio::test]
async fn missing_calibration_role_blocks_only_calibration_items() {
    let fixture = Fixture::with_calibration(false).await;
    let card = &fixture.card;
    light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    flat(&card.join("flat_001.fits"), "Ha", "2026-04-12T21:00:00");
    dark(&card.join("dark_001.fits"), "2026-04-12T20:00:00");

    let preview = fixture.preview().await;
    for relative in ["flat_001.fits", "dark_001.fits"] {
        let held = item(&preview, relative);
        assert_eq!(held.phase, ImportItemPhase::Blocked, "{relative}");
        assert_eq!(held.block, Some(ImportBlock::MissingRole { role: LocationRole::Calibration }));
    }
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&preview, relative).phase, ImportItemPhase::Ready, "{relative}");
    }

    let trash = fixture.trash();
    let done = fixture.run(&preview, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(done.summary.imported, 2, "the lights import");
    assert_eq!(done.summary.blocked, 2, "only the calibration items are held");
    assert_eq!(item(&done, "flat_001.fits").phase, ImportItemPhase::Blocked);
}

#[tokio::test]
async fn unknown_filter_prompt_holds_nothing_back() {
    let fixture = Fixture::new().await;
    // An indexed session from this camera and telescope, confirmed to RedCat.
    light(
        &fixture.captures.join("earlier/NGC7000_OIII_000.fits"),
        Some("NGC7000"),
        "OIII",
        "2026-04-01T22:00:00",
    );
    assert_eq!(
        scan_support::scan_to_end(&fixture.library, fixture.captures_id).await.state,
        ScanState::Completed
    );
    let redcat = fixture
        .library
        .catalog()
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "RedCat".into(),
                camera: Some("ZWO ASI2600MM Pro".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: Some(ColorKind::Mono),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let oiii = RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Oiii]),
        id: Uuid::new_v4(),
        name: "OIII".into(),
        match_values: vec!["OIII".into()],
        bands: vec![Band::Oiii],
    };
    let listed = fixture.library.save_rig_filters(redcat.id, &[oiii], 0).await.unwrap();
    let sessions = fixture.library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = &sessions[0].session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    fixture.library.catalog().confirm_equipment(&[expected], redcat.id).await.unwrap();
    let card = &fixture.card;
    light(&card.join("Ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("OIII_001.fits"), Some("NGC7000"), "OIII", "2026-04-12T23:00:00");

    let preview = fixture.preview().await;

    let unknown = item(&preview, "Ha_001.fits");
    assert_eq!(
        unknown.rig,
        Some(ImportRig { equipment_id: redcat.id, name: "RedCat".into(), version_id: None })
    );
    assert_eq!(
        unknown.unknown_filter,
        Some(UnknownFilter {
            equipment_id: redcat.id,
            rig_name: "RedCat".into(),
            value: "Ha".into(),
        }),
        "the preview offers Add Ha to RedCat"
    );
    assert_eq!(unknown.phase, ImportItemPhase::Ready, "the prompt holds nothing back");
    let known = item(&preview, "OIII_001.fits");
    assert_eq!(known.unknown_filter, None);
    assert_eq!(known.phase, ImportItemPhase::Ready);
    assert_eq!(
        fixture.library.rig(redcat.id).await.unwrap().filters,
        listed.filters,
        "previewing changes no rig"
    );
}

#[tokio::test]
async fn untyped_master_names_held_unclassified() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    untyped(&card.join("masterDark_300s.fits"), "2026-04-12T23:00:00");
    frame(
        &card.join("darks/stack_001.fits"),
        &[
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-04-12T23:05:00'"),
            ("INSTRUME", CAMERA),
        ],
    );

    let preview = fixture.preview().await;

    for relative in ["masterDark_300s.fits", "darks/stack_001.fits"] {
        let held = item(&preview, relative);
        assert_eq!(
            (held.classification, held.phase),
            (None, ImportItemPhase::Unclassified),
            "{relative}: a name never stands in for a frame-type header"
        );
        assert_eq!(held.destination_location_id, None, "{relative}");
    }
}

#[tokio::test]
async fn replaced_destination_folder_interrupts_with_nothing_written() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let preview = fixture.preview().await;
    let started =
        fixture.library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let original = replace_folder(&fixture.captures);
    let trash = fixture.trash();

    let outcome = fixture.library.run_import(started.id, as_dyn(&trash)).await;

    assert!(trash.moved().is_empty(), "no source is trashed");
    let written = files_below(&fixture.captures);
    assert!(written.is_empty(), "nothing is written into the other folder: {written:?}");
    let interrupted = outcome.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted);
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&interrupted, relative).phase, ImportItemPhase::Pending, "{relative}");
    }
    assert!(sources.iter().all(|source| source.exists()), "every source stays in place");

    restore_folder(&fixture.captures, &original);
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "{relative}");
    }
    assert_eq!(files_below(&fixture.captures).len(), 2);
}

#[tokio::test]
async fn replaced_source_folder_interrupts_until_it_returns() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let sources = [
        light(&card.join("light_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00"),
        light(&card.join("light_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00"),
    ];
    let preview = fixture.preview().await;
    let started =
        fixture.library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let original = replace_folder(card);
    let trash = fixture.trash();

    let outcome = fixture.library.run_import(started.id, as_dyn(&trash)).await;

    assert!(trash.moved().is_empty(), "no source is trashed");
    assert!(files_below(&fixture.captures).is_empty(), "nothing is copied");
    let interrupted = outcome.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted);
    assert_ne!(
        interrupted.source_availability,
        Availability::Available,
        "another folder at the source path is not the previewed source"
    );
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&interrupted, relative).phase, ImportItemPhase::Pending, "{relative}");
    }

    restore_folder(card, &original);
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    assert_eq!(resumed.source_availability, Availability::Available);
    for relative in ["light_001.fits", "light_002.fits"] {
        assert_eq!(item(&resumed, relative).phase, ImportItemPhase::Moved, "{relative}");
    }
    assert_eq!(trash.moved(), sources.to_vec());
}

#[tokio::test]
async fn destination_offline_before_indexing_interrupts_until_indexed() {
    let fixture = Fixture::new().await;
    untyped(&fixture.card.join("frame_a.fits"), "2026-04-12T23:00:00");
    let unmounted = fixture.calibration.with_extension("unmounted");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        // The Calibration volume drops right after the last source reached the
        // OS Trash, before its landed copy is indexed.
        let (calibration, unmounted) = (fixture.calibration.clone(), unmounted.clone());
        trash.after_move = Some(Box::new(move |_| fs::rename(&calibration, &unmounted).unwrap()));
    }
    let trash = Arc::new(trash);
    let preview = fixture.preview().await;
    let seq = item(&preview, "frame_a.fits").seq;
    let typed = fixture
        .library
        .set_import_type(preview.id, preview.revision, seq, Some(NamingFrameType::Flat))
        .await
        .unwrap();

    let interrupted = fixture.run(&typed, ImportMode::Move, &trash).await;

    assert_eq!(interrupted.state, ImportState::Interrupted, "the landed copy is not indexed yet");
    let moved = item(&interrupted, "frame_a.fits");
    assert_eq!(moved.phase, ImportItemPhase::Moved, "a verified item keeps its state");
    assert!(!moved.indexed);

    fs::rename(&unmounted, &fixture.calibration).unwrap();
    let resumed = fixture.library.run_import(interrupted.id, as_dyn(&trash)).await.unwrap();

    assert_eq!(resumed.state, ImportState::Settled);
    assert!(item(&resumed, "frame_a.fits").indexed, "Retry indexes the landed copy");
    let calibration =
        fixture.library.catalog().location_assets(fixture.calibration_id.unwrap()).await.unwrap();
    assert_eq!(calibration.len(), 1);
    assert_eq!(
        calibration[0].effective.image_type.as_deref(),
        Some("Flat"),
        "the type the user set is recorded"
    );
}
