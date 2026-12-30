// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Ruling 7: a landed copy that is gone when indexing scans its
/// destination is never counted clean: it stays Uncertain with the typed
/// reason `DestinationChanged`, and the import falls short.
#[tokio::test]
async fn a_landed_copy_gone_before_indexing_records_a_typed_reason() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let destination = destination.clone();
        trash.after_move = Some(Box::new(move |_| {
            let _ = fs::remove_file(&destination);
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert!(dark_1.landed && !dark_1.indexed, "{dark_1:?}");
    assert_eq!(dark_1.phase, ImportItemPhase::Uncertain);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::DestinationChanged));
    assert!(done.summary.falls_short(), "{:?}", done.summary);
}

/// Review 10 (3): confirming the camera a session already holds is
/// idempotent, even with a stale revision; only another camera conflicts.
#[tokio::test]
async fn confirming_the_held_camera_again_with_a_stale_revision_succeeds() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    scan_unlinked_dark(&fixture).await;
    let assets: BTreeSet<Uuid> = library
        .catalog()
        .location_assets(fixture.calibration_id.unwrap())
        .await
        .unwrap()
        .into_iter()
        .map(|asset| asset.id)
        .collect();
    let stale = library.catalog().sessions_holding(&assets).await.unwrap();
    let fresh = library.catalog().confirm_session_camera(&stale, a.id).await.unwrap();

    let again = library.catalog().confirm_session_camera(&stale, a.id).await.unwrap();
    let revisions = |sessions: &[ExpectedSession]| -> Vec<(Uuid, u64, u64)> {
        sessions.iter().map(|s| (s.session_id, s.grouping_revision, s.decision_revision)).collect()
    };
    assert_eq!(revisions(&again), revisions(&fresh), "the same camera, the current revisions");
    let other = library.catalog().confirm_session_camera(&stale, b.id).await;
    assert!(matches!(other, Err(LibraryError::Conflict { .. })), "{other:?}");
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// Round 3 (2): a redundant type override keys the frame as indexing
/// does, so two masters of one session given A and B refuse Start.
#[tokio::test]
async fn a_redundant_type_override_does_not_split_a_session_at_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    for (name, start) in
        [("md_1.fits", "'2026-10-14T12:00:00'"), ("md_2.fits", "'2026-10-14T12:10:00'")]
    {
        frame(
            &fixture.card.join("masters").join(name),
            &[
                ("IMAGETYP", "'Dark'"),
                ("NCOMBINE", "20"),
                ("EXPTIME", "300"),
                ("DATE-OBS", start),
                ("INSTRUME", CAMERA),
            ],
        );
    }
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["masters/md_1.fits"]);
    let two = seqs(&preview, &["masters/md_2.fits"]);
    assert_eq!(
        item(&preview, "masters/md_1.fits").classification,
        Some(NamingFrameType::MasterDark)
    );
    let typed = library
        .set_import_type(preview.id, preview.revision, one[0], Some(NamingFrameType::MasterDark))
        .await
        .unwrap();
    let chose = library.choose_import_camera(typed.id, typed.revision, &one, a.id).await.unwrap();
    let split = library.choose_import_camera(chose.id, chose.revision, &two, b.id).await.unwrap();
    let start = library.start_import(split.id, split.revision, ImportMode::Copy).await;
    refused_camera(&start, "md_1.fits");
    refused_camera(&start, "md_2.fits");
}

/// Round 3 (4): an unchanged file keeps its answer and its question across
/// a recheck when only the chosen camera of the model is left; a camera
/// added afterwards does not lose it.
#[tokio::test]
async fn recheck_keeps_the_question_of_an_answered_unchanged_file() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let kept = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("still asked");
    assert_eq!(kept.chosen, Some(a.id));
    library.catalog().save_cameras(&[camera("ZWO ASI2600MM Pro", Some("2600 C"))]).await.unwrap();
    fixture.run(&rechecked, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// Round 3 (3), reversed by the conductor's 18:30Z ruling (astro_plan-00yon
/// r6): digest-identical bytes are the same data, so the camera A an import
/// of these bytes chose is the proof for an external copy of them. The copy
/// is adopted on A, and B holds nothing (LIB-FR-26).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_of_an_imported_master_is_adopted_on_its_recorded_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    fs::create_dir_all(fixture.calibration.join("elsewhere")).unwrap();
    fs::copy(&original, fixture.calibration.join("elsewhere/copy.fits")).unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        library,
        calibration,
        |path| path.contains("elsewhere/"),
        "adopted/copy.fits",
    ))
    .await
    .expect("the copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(library, &a, &b).await;
}

/// Round 4 (A): adoption keys the answer by the source asset, which a
/// verified remap keeps: the master adopted after the remap names A, and B
/// holds nothing.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_remapped_master_is_adopted_on_its_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let moved = fixture.temp.path().join("calibration-moved");
    copy_tree(&fixture.calibration, &moved);
    let location = library.catalog().location(calibration).await.unwrap();
    let remap = library
        .review_remap(calibration, location.decision_revision, NativePath::from_path(&moved))
        .await
        .unwrap();
    assert!(remap.blocked.is_empty(), "{remap:#?}");
    library.apply_remap(remap.id, remap.expected_revision).await.unwrap();

    let asset = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master keeps its asset");
    fs::create_dir_all(moved.join("adopted")).unwrap();
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: calibration,
                relative_path: rel("adopted/master_dark_300s.fits"),
            },
        )
        .await
        .unwrap();
    let adopted = library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("1 calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon: a master adopted while the Move that imports it is in
/// flight (landed and indexed by a scan, its import item not yet indexed) is
/// refused with a typed reason; it is never registered without the camera its
/// bytes were imported with. Once the Move settles it is adopted on that camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_master_adopted_during_its_move_is_refused_or_keeps_its_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let calibration = fixture.calibration_id.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    // While the Move runs, the landed copy is scanned and adoption is tried.
    let attempt: Arc<Mutex<Option<Result<AdoptionOperation, LibraryError>>>> = Arc::default();
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, attempt) = (Arc::clone(&library), Arc::clone(&attempt));
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    *attempt.lock() =
                        Some(Box::pin(adopt_master_file(&library, calibration)).await);
                });
            });
        }));
    }
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);

    let attempted = attempt.lock().take().expect("the hook tried to adopt");
    if let Err(error) = attempted {
        assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");
    } else {
        // Registered under the Move: it must hold the imported camera.
        let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
        assert!(error.to_string().contains("calibration master(s)"), "{error}");
        panic!("adoption under an in-flight Move must be refused");
    }

    // The Move settled: the same adoption now registers on the imported camera.
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon round 4 (r3 finding 1): a hard link to the copy an
/// Import Move landed, made under another name while the item is not
/// indexed. One inode under two paths is one file: adopting the link is
/// refused while the Import runs, and once it settles the link adopts on A,
/// never with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_hard_link_to_a_landing_import_waits_then_keeps_its_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let calibration = fixture.calibration_id.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    fs::create_dir_all(fixture.calibration.join("alias")).unwrap();

    let attempt: Arc<Mutex<Option<Option<Result<AdoptionOperation, LibraryError>>>>> =
        Arc::default();
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, attempt) = (Arc::clone(&library), Arc::clone(&attempt));
        let root = fixture.calibration.clone();
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            let landed = find_named(&root, "master_dark_300s.fits").expect("the copy landed");
            fs::hard_link(&landed, root.join("alias/linked.fits")).unwrap();
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    *attempt.lock() = Some(
                        Box::pin(adopt_file_where(
                            &library,
                            calibration,
                            |path| path.contains("alias/"),
                            "adopted/linked_early.fits",
                        ))
                        .await,
                    );
                });
            });
        }));
    }
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);

    let attempted = attempt.lock().take().expect("the hook ran").expect("the link is indexed");
    let error = attempted.expect_err("adopting a link to an unindexed landing must refuse");
    assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");

    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("alias/"),
        "adopted/linked.fits",
    ))
    .await
    .expect("the link is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

/// astro_plan-00yon round 2: an independent custody Move of an indexed master
/// on camera A. At every step before it settles, adopting the destination or
/// the original is refused with a typed reason; once it settles the destination
/// adopts on A, never on B and never with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_master_adopted_during_a_custody_move_is_refused_then_keeps_its_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    let drafts = vec![StorageItemDraft {
        source: library.review_storage_entry(native(&original)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(&fixture.calibration),
            relative: native(Path::new("moved/master_dark_300s.fits")),
        }),
    }];
    let moving = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Move, &drafts)
        .await
        .unwrap()
        .id;
    let trash = fixture.trash();
    let mut phases = BTreeSet::new();
    let mut refusals = 0;
    loop {
        let operation = library.step_storage_operation(moving, as_dyn(&trash)).await.unwrap();
        if operation.state == StorageOperationState::Settled {
            break;
        }
        phases.insert(format!("{:?}", operation.items[0].phase));
        for (moved, into) in
            [(true, "adopted/from_moved.fits"), (false, "adopted/from_original.fits")]
        {
            if !moved && !original.exists() {
                continue;
            }
            let attempt = Box::pin(adopt_file_where(
                &library,
                calibration,
                |path| {
                    path.ends_with("master_dark_300s.fits")
                        && !path.contains("adopted/")
                        && path.contains("moved/") == moved
                },
                into,
            ))
            .await;
            match attempt {
                None => {}
                Some(Ok(done)) => panic!("adopted under an open Move: {done:#?}"),
                Some(Err(error)) => {
                    assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");
                    refusals += 1;
                }
            }
        }
    }
    assert!(phases.contains("DestinationVerified"), "the Move was observed: {phases:?}");
    assert!(refusals > 0, "at least one adoption was tried and refused");

    // Settled: the Move's copy adopts on the camera its bytes were imported with.
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("moved/"),
        "adopted/from_moved.fits",
    ))
    .await
    .expect("the moved master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon: a copy of a copy of an imported master adopts on the
/// camera its bytes were imported with, through two settled storage Copies.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_of_a_copy_of_an_imported_master_keeps_the_imported_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let mut from = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    let trash = fixture.trash();
    for hop in ["hop1", "hop2"] {
        let relative = format!("{hop}/master_dark_300s.fits");
        let drafts = vec![StorageItemDraft {
            source: library.review_storage_entry(native(&from)).await.unwrap(),
            relied_on: Vec::new(),
            destination: Some(TransferDestination {
                root: native(&fixture.calibration),
                relative: native(Path::new(&relative)),
            }),
        }];
        let copy = library
            .catalog()
            .record_storage_operation(StorageOperationKind::Copy, &drafts)
            .await
            .unwrap()
            .id;
        let done = library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
        assert_eq!(done.items[0].outcome, Some(ItemOutcome::Copied));
        from = fixture.calibration.join(&relative);
    }
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop2/"),
        "adopted/from_hop2.fits",
    ))
    .await
    .expect("the second copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_root_reselected_while_a_move_is_installed_still_refuses_adoption() {
    Box::pin(a_root_reselected_during_a_move_still_refuses(ItemPhase::Installed)).await;
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_root_reselected_while_a_move_is_verified_still_refuses_adoption() {
    Box::pin(a_root_reselected_during_a_move_still_refuses(ItemPhase::DestinationVerified)).await;
}

/// astro_plan-00yon round 3: a reselect between two settled Copies leaves the
/// second copy's lineage intact; it adopts on camera A, never with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_root_reselected_between_two_copies_keeps_the_imported_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
    let trash = fixture.trash();
    let first = transfer_draft(&library, &original, &fixture.calibration, "hop1/m.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &first)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();

    let moved = fixture.temp.path().join("Astro-T7").join("Calibration-moved");
    reselect_location_at(&library, calibration, &fixture.calibration, &moved).await;
    let second = transfer_draft(&library, &moved.join("hop1/m.fits"), &moved, "hop2/m.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &second)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();

    fs::create_dir_all(moved.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop2/"),
        "adopted/from_hop2.fits",
    ))
    .await
    .expect("the second copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

/// astro_plan-00yon round 3, reversed by the conductor's 19:56Z ruling (r7,
/// Astra r6 finding 2): a file at a path that differs only in case from a
/// managed copy holds the same bytes, so it has the same digest and the same
/// camera. No path comparison decides a camera: both copies adopt on A.
// Needs a case-sensitive volume: APFS folds `HOP2` and `hop2`.
#[cfg(target_os = "linux")]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_case_distinct_path_with_the_same_bytes_adopts_on_the_same_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
    let trash = fixture.trash();
    let drafts = transfer_draft(&library, &original, &fixture.calibration, "hop2/m.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    fs::create_dir_all(fixture.calibration.join("HOP2")).unwrap();
    fs::copy(&original, fixture.calibration.join("HOP2/m.fits")).unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    let upper = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("HOP2/"),
        "adopted/from_upper.fits",
    ))
    .await
    .expect("the upper-case copy is indexed")
    .unwrap();
    assert_eq!(upper.state, AdoptionState::Completed, "{upper:#?}");
    assert_eq!(stored_camera(&fixture, upper.master_id.unwrap()).await, Some(a.id));

    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop2/"),
        "adopted/from_lower.fits",
    ))
    .await
    .expect("the managed copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

/// astro_plan-00yon round 3, reversed by the 18:30Z and 19:56Z rulings: a
/// Copy that was only reviewed wrote nothing and decides nothing. Y holds
/// the bytes A's import landed, so it adopts on A by their digest.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test(flavor = "multi_thread")]
async fn a_reviewed_only_copy_decides_nothing_and_the_digest_names_a() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
    let trash = fixture.trash();
    fs::create_dir_all(fixture.calibration.join("ext")).unwrap();
    let external = fixture.calibration.join("ext/x.fits");
    fs::copy(&original, &external).unwrap();
    let reviewed = transfer_draft(&library, &original, &fixture.calibration, "ext/x.fits").await;
    library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &reviewed)
        .await
        .unwrap();
    let second = transfer_draft(&library, &external, &fixture.calibration, "hop/y.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &second)
        .await
        .unwrap()
        .id;
    library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();

    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("hop/"),
        "adopted/from_y.fits",
    ))
    .await
    .expect("the copy is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

#[tokio::test]
async fn a_split_preview_recalculates_for_each_limit_without_writing_anything() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    assert_eq!(preview.split_limits, limits(5.0, 5.0), "the Settings default");
    assert_eq!(sizes(&preview.sessions), [3, 1], "5′: the 7′ light is a second framing");

    let split = |centre, rotation| async move {
        sizes(&library.preview_import_split(preview.id, &limits(centre, rotation)).await.unwrap())
    };
    assert_eq!(split(2.0, 5.0).await, [2, 1, 1], "2′: 3′ away is another framing");
    assert_eq!(split(5.0, 5.0).await, [3, 1]);
    assert_eq!(split(10.0, 5.0).await, [4], "10′ holds all four");
    assert_eq!(split(5.0, 3.0).await, [2, 1, 1], "3°: the light turned 4° splits");
    assert_eq!(split(2.0, 3.0).await, [1, 1, 1, 1], "both limits move together");
    let invalid = library.preview_import_split(preview.id, &limits(0.0, 5.0)).await.unwrap_err();
    assert_eq!(
        invalid.field().map(FieldPath::as_str),
        Some("maxCentreOffsetArcmin"),
        "{invalid:?}"
    );

    let unchanged = library.import_operation(preview.id).await.unwrap();
    assert_eq!(unchanged.revision, preview.revision, "a split preview saves nothing");
    assert_eq!(unchanged.sessions, preview.sessions);
    assert!(!unchanged.split_overridden);
    assert!(files_below(&fixture.captures).is_empty(), "and writes nothing");
}

#[tokio::test]
async fn the_import_override_changes_only_that_import() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let other = fixture.temp.path().join("share").join("card-2");
    spread_night(&other, 15);
    let library = &fixture.library;
    let preview = fixture.preview().await;

    let stale = library.set_import_split_limits(preview.id, 0, Some(limits(10.0, 5.0))).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let wide = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    assert!(wide.revision > preview.revision);
    assert_eq!((wide.split_limits, wide.split_overridden), (limits(10.0, 5.0), true));
    assert_eq!(sizes(&wide.sessions), [4]);
    assert_eq!(library.framing_margins().await.unwrap().split, limits(5.0, 5.0), "Settings keep");
    let second = library
        .preview_import(ImportSourceSpec::Folder { path: native(&other) }, CHECK)
        .await
        .unwrap();
    assert_eq!(second.split_limits, limits(5.0, 5.0), "another import keeps the default");
    assert_eq!(sizes(&second.sessions), [3, 1]);

    fixture.run(&wide, ImportMode::Copy, &fixture.trash()).await;
    fixture.run(&second, ImportMode::Copy, &fixture.trash()).await;
    let mut shape: Vec<(String, usize)> = Vec::new();
    for session in light_sessions(&fixture).await {
        let detail = library.catalog().session(session.id).await.unwrap();
        let night = detail.assets[0].effective.date_obs.clone().unwrap_or_default();
        shape.push((night[..10].to_owned(), session.asset_ids.len()));
    }
    shape.sort();
    assert_eq!(
        shape,
        [("2026-10-14".into(), 4), ("2026-10-15".into(), 1), ("2026-10-15".into(), 3)],
        "intake splits each import with its own limits"
    );
}

/// The r4 review: a Settings default changed after Start neither merges the
/// sessions the import reviewed nor carries one session's No to the other,
/// and a change after settlement leaves the view as the catalog holds it.
#[tokio::test]
async fn frozen_plan_library_default_split_limits() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [3, 1]);
    let alone = preview.sessions[1].items[0];
    let chosen = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            alone,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();

    save_margins(library, FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() })
        .await;
    let view = library.import_operation(started.id).await.unwrap();
    assert_eq!(view.split_limits, limits(5.0, 5.0), "the limits Start recorded");
    assert_eq!(sizes(&view.sessions), [3, 1], "10′ after Start merges nothing");

    let trash = fixture.trash();
    let done = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(sizes(&done.sessions), [3, 1]);
    assert_eq!(
        catalog_flats(&fixture).await,
        [(1, true), (3, false)],
        "No flats on the one light only, in the sessions review showed"
    );

    save_margins(library, FramingMargins { split: limits(2.0, 3.0), ..FramingMargins::default() })
        .await;
    let settled = library.import_operation(started.id).await.unwrap();
    assert_eq!(settled.split_limits, limits(5.0, 5.0));
    assert_eq!(sizes(&settled.sessions), [3, 1], "the view keeps the catalog's sessions");
    let mut catalog: Vec<usize> =
        light_sessions(&fixture).await.iter().map(|session| session.asset_ids.len()).collect();
    catalog.sort_unstable();
    assert_eq!(catalog, [1, 3]);
}

/// Every framing margin Start recorded holds: overlap and panel range too,
/// and an import's own limits, whatever Settings say after Start.
#[tokio::test]
async fn frozen_plan_every_library_margin() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let wide = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    assert_eq!(sizes(&wide.sessions), [4]);
    let started = library.start_import(wide.id, wide.revision, ImportMode::Copy).await.unwrap();
    let shifted = FramingMargins {
        min_overlap_percent: 99.0,
        split: limits(1.0, 1.0),
        panel_overlap_percent: (1.0, 2.0),
    };
    save_margins(library, shifted).await;
    let view = library.import_operation(started.id).await.unwrap();
    assert_eq!((view.split_limits, view.split_overridden), (limits(10.0, 5.0), true));
    assert_eq!(sizes(&view.sessions), [4]);
    let split = library.preview_import_split(started.id, &limits(10.0, 5.0)).await.unwrap();
    assert_eq!(sizes(&split), [4], "the recorded overlap, not 99%");

    let trash = fixture.trash();
    let done = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(sizes(&done.sessions), [4]);
    let sessions = light_sessions(&fixture).await;
    let shape: Vec<usize> = sessions.iter().map(|session| session.asset_ids.len()).collect();
    assert_eq!(shape, [4], "the catalog holds what the view shows");
    let recorded = sessions[0].framing.as_ref().unwrap().split_limits;
    assert_eq!(recorded, limits(10.0, 5.0));
}

#[tokio::test]
async fn bound_answer_light_0() {
    Box::pin(bound_row(0, false)).await;
}

#[tokio::test]
async fn bound_answer_light_1() {
    Box::pin(bound_row(1, false)).await;
}

#[tokio::test]
async fn bound_answer_light_2() {
    Box::pin(bound_row(2, false)).await;
}

#[tokio::test]
async fn bound_answer_light_3() {
    Box::pin(bound_row(3, false)).await;
}

#[tokio::test]
async fn bound_answer_light_0_widened_before_start() {
    Box::pin(bound_row(0, true)).await;
}

#[tokio::test]
async fn bound_answer_light_3_widened_before_start() {
    Box::pin(bound_row(3, true)).await;
}

/// The r5 review, finding 1: reviewed at 5′ as [3,1] with No flats on the
/// one light, the default moved to 10′ before Start. Start refuses the stale
/// review; the review shows [4] with no answer, and no light declines flats.
#[tokio::test]
async fn a_default_changed_before_start_refuses_the_stale_review() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [3, 1]);
    let alone = preview.sessions[1].items[0];
    let chosen = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            alone,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    save_margins(library, FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() })
        .await;
    let stale = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(sizes(&stale.sessions), [4]);
    assert!(flat_answers(&stale).iter().all(|(_, choice)| choice.is_none()));
    let refused =
        library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { current, .. } if current > chosen.revision));
    let shown = library.import_operation(chosen.id).await.unwrap();
    let done = fixture.run(&shown, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(4, false)]);
}

/// The r5 review, finding 2: a Target saved after Start that the pointing
/// also matches leaves the started session on the Target it was filed
/// under, running and settled.
#[tokio::test]
async fn a_target_saved_after_start_keeps_the_filed_target() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let pelican = saved_target_at_the_pointing(library).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }
    let preview = fixture.preview().await;
    let filed = |view: &ImportOperation| view.sessions[0].target.as_ref().map(|target| target.id);
    assert_eq!(filed(&preview), Some(pelican.id));
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap();
    saved_target_north(library, "Zeta Near", 1.0).await;
    let running = library.import_operation(started.id).await.unwrap();
    assert_eq!(filed(&running), Some(pelican.id), "running: the filed Target");
    assert_eq!(running.sessions[0].recommended, None);
    assert!(running.items.iter().all(|item| item.target_id == Some(pelican.id)));
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(filed(&done), Some(pelican.id), "settled: the filed Target");
    assert!(done.items.iter().all(|item| item.target_id == Some(pelican.id)));
}

/// A Target saved before Start that changes what the session files under
/// refuses Start; the review shows the new Target state first.
#[tokio::test]
async fn a_target_saved_before_start_refuses_the_stale_review() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let pelican = saved_target_at_the_pointing(library).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }
    let preview = fixture.preview().await;
    assert_eq!(preview.sessions[0].target.as_ref().map(|target| target.id), Some(pelican.id));
    saved_target_north(library, "Zeta Near", 1.0).await;
    let refused =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap_err();
    let LibraryError::Conflict { current, .. } = refused else { panic!("{refused:?}") };
    let shown = library.import_operation(preview.id).await.unwrap();
    assert_eq!(shown.revision, current);
    assert_eq!(shown.sessions[0].target, None, "two matches: Unclassified");
    assert!(shown.items.iter().all(|item| item.target_id.is_none()));
    let done = fixture.run(&shown, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert!(done.items.iter().all(|item| item.target_id.is_none()));
}

/// Every review answer is the import's own input: after Start each edit is
/// refused, and the view and the catalog keep the sessions review showed.
#[tokio::test]
async fn frozen_plan_review_answers_after_start() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap();
    let (id, revision) = (started.id, started.revision);
    let seq = started.sessions[0].items[0];
    let seqs = started.sessions.iter().map(|session| session.items[0]).collect::<Vec<_>>();
    // A started job is frozen: every edit is a typed Conflict (r11).
    let refused = |result: Result<ImportOperation, LibraryError>, what: &str| {
        assert!(matches!(result, Err(LibraryError::Conflict { .. })), "{what}: {result:?}");
    };
    refused(library.set_import_type(id, revision, seq, Some(NamingFrameType::Flat)).await, "type");
    refused(library.set_import_excluded(id, revision, seq, true).await, "exclude");
    refused(library.choose_import_target(id, revision, seq, None).await, "target");
    let no = Some(ImportCalibrationChoice::No);
    refused(
        library.choose_import_calibration(id, revision, seq, InputKind::Flat, no, None).await,
        "calibration",
    );
    refused(library.choose_import_repin(id, revision, seq, Uuid::new_v4(), true).await, "repin");
    refused(library.choose_import_camera(id, revision, &[seq], Uuid::new_v4()).await, "camera");
    refused(
        library
            .choose_import_location(id, revision, LocationRole::Captures, fixture.captures_id)
            .await,
        "location",
    );
    refused(library.set_import_split_limits(id, revision, Some(limits(10.0, 5.0))).await, "limits");
    refused(library.merge_import_sessions(id, revision, &seqs).await, "merge");
    refused(library.resplit_import_session(id, revision, seq).await, "resplit");
    refused(library.recheck_import(id, revision, CHECK).await, "recheck");

    let view = library.import_operation(id).await.unwrap();
    assert_eq!((view.revision, sizes(&view.sessions)), (revision, vec![3, 1]));
    let trash = fixture.trash();
    let done = library.run_import(id, as_dyn(&trash)).await.unwrap();
    assert_eq!(sizes(&done.sessions), [3, 1]);
    let mut catalog: Vec<usize> =
        light_sessions(&fixture).await.iter().map(|session| session.asset_ids.len()).collect();
    catalog.sort_unstable();
    assert_eq!(catalog, [1, 3]);
}

// ── Imports rejoining sessions already in the catalog (D-W107) ──────────────
/// Use Settings' Undo (063 FR-029): the limits it dropped, as recorded at the
/// revision it checked, come back while the import is still at the revision it
/// left; a later write, a used token or a restart refuse it and change nothing.
#[tokio::test]
async fn use_settings_undo_restores_the_dropped_limits_only_at_the_revision_it_left() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let own = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let token = library.use_settings_split(preview.id, own.revision).await.unwrap().unwrap();
    let dropped = library.import_operation(preview.id).await.unwrap();
    assert!(!dropped.split_overridden);
    assert_eq!(token.after_version, dropped.revision);
    // Clean Undo, then double Undo.
    library.undo(&token).await.unwrap();
    let back = library.import_operation(preview.id).await.unwrap();
    assert_eq!((back.split_limits, back.split_overridden), (limits(10.0, 5.0), true));
    assert!(matches!(library.undo(&token).await, Err(LibraryError::Conflict { .. })));
    // Nothing to drop: no Undo.
    let token = library.use_settings_split(preview.id, back.revision).await.unwrap().unwrap();
    let none = library.import_operation(preview.id).await.unwrap();
    assert!(library.use_settings_split(preview.id, none.revision).await.unwrap().is_none());
    // Stale: the import was written since (the refused write above moved nothing, the empty one did).
    assert!(matches!(library.undo(&token).await, Err(LibraryError::Conflict { .. })));
    let still = library.import_operation(preview.id).await.unwrap();
    assert!(!still.split_overridden, "the later write stands");
}

/// r4 finding 2: a failed read must never leave Use Settings or its Undo
/// reported as failed over a committed write. Nothing reads after the commit
/// (`revise_record`); a read that fails before it refuses with nothing written,
/// and the Undo's token then stays good.
#[tokio::test]
async fn use_settings_and_its_undo_never_fail_after_they_commit() {
    use sqlx::{Connection, Executor};
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let own = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
    raw.execute("ALTER TABLE cameras RENAME TO cameras_away").await.unwrap();
    let revision = || async {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        let row: i64 = sqlx::query_scalar("SELECT revision FROM import_operations WHERE id = ?1")
            .bind(preview.id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
        u64::try_from(row).unwrap()
    };
    let forward = library.use_settings_split(preview.id, own.revision).await;
    // This fixture's routing reads cameras before the write, so the forward
    // write is refused before it commits and must leave the revision as it was.
    assert!(forward.is_err(), "{forward:?}");
    assert_eq!(revision().await, own.revision, "a refused write moved nothing");
    raw.execute("ALTER TABLE cameras_away RENAME TO cameras").await.unwrap();
    let token = library.use_settings_split(preview.id, own.revision).await.unwrap().unwrap();
    let moved = revision().await;
    assert_eq!(token.after_version, moved);
    // The Undo fails before it commits (it writes the item rows back): nothing
    // committed, so the token stays good.
    raw.execute("ALTER TABLE import_items RENAME TO import_items_away").await.unwrap();
    let failed = library.undo(&token).await;
    assert!(matches!(failed, Err(LibraryError::PersistenceFailure(_))), "{failed:?}");
    assert_eq!(revision().await, moved, "a failed Undo moved nothing");
    raw.execute("ALTER TABLE import_items_away RENAME TO import_items").await.unwrap();
    library.undo(&token).await.unwrap();
    assert_eq!(revision().await, moved + 1);
    let back = library.import_operation(preview.id).await.unwrap();
    assert_eq!((back.split_limits, back.split_overridden), (limits(10.0, 5.0), true));
}
