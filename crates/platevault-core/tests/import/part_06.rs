// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// astro_plan-00yon r5 finding 1, under the conductor's 18:15Z rule (c): no
/// record of these bytes chose a camera, so a copy of a master adopted with
/// no camera is adopted with no camera too, and matches by its header model
/// only (LIB-FR-26). The first adoption's row is a handling record that
/// chose none.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_of_a_master_adopted_with_no_camera_is_adopted_with_none() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    scanned_master(&fixture);
    let calibration = fixture.calibration_id.unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let first = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("found/"),
        "adopted/one.fits",
    ))
    .await
    .expect("the master is indexed")
    .unwrap();
    assert_eq!(first.state, AdoptionState::Completed, "{first:#?}");
    fs::create_dir_all(fixture.calibration.join("elsewhere")).unwrap();
    // The first master is adopted where the scan found it (CAL-FR-06).
    let one = first.master.as_ref().expect("the adopted master").relative_path.relative_path();
    fs::copy(
        fixture.calibration.join(one.unwrap()),
        fixture.calibration.join("elsewhere/two.fits"),
    )
    .unwrap();
    let second = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("elsewhere/"),
        "adopted/two.fits",
    ))
    .await
    .expect("the copy is indexed")
    .unwrap();
    assert_eq!(second.state, AdoptionState::Completed, "{second:#?}");
    library.catalog().delete_camera(a.id, a.revision).await.expect("A holds no master");
    library.catalog().delete_camera(b.id, b.revision).await.expect("B holds no master");
}

/// Opus red team r6 B1 (CAL-FR-04/13): Import masters asks no camera where
/// the rigs hold no camera of the header model (and never for a master
/// flat), so no record chose one, and the imported master is adopted with
/// no camera instead of refused for good.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_imported_master_with_no_camera_question_is_adopted_with_none() {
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
            ("INSTRUME", "'QHY 268M'"),
        ],
    );
    let preview = fixture.preview().await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        fixture.calibration_id.unwrap(),
        |path| path.ends_with("master_dark_300s.fits") && !path.contains("adopted/"),
        "adopted/qhy.fits",
    ))
    .await
    .expect("the imported master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    library.catalog().delete_camera(a.id, a.revision).await.expect("A holds no master");
    library.catalog().delete_camera(b.id, b.revision).await.expect("B holds no master");
}

/// The conductor's 18:15Z rule (b), kept by the 18:30Z ruling: records of
/// digest-identical bytes that chose different cameras refuse with a typed
/// conflict. The import chose A; an earlier master row of the same bytes
/// names B.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn records_of_the_same_bytes_on_two_cameras_refuse_with_a_conflict() {
    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::{Connection, SqliteConnection};

    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (_a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    let master_id = adopted.master_id.expect("registered");
    let database = fixture.temp.path().join("catalog.sqlite");
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    let moved = sqlx::query("UPDATE adopted_masters SET camera_id = ?1 WHERE id = ?2")
        .bind(b.id.to_string())
        .bind(master_id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    conn.close().await.unwrap();
    fs::create_dir_all(fixture.calibration.join("elsewhere")).unwrap();
    fs::copy(&original, fixture.calibration.join("elsewhere/copy.fits")).unwrap();
    let error = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("elsewhere/"),
        "adopted/copy.fits",
    ))
    .await
    .expect("the copy is indexed")
    .expect_err("records on A and B conflict");
    assert!(matches!(unscoped(&error), LibraryError::IdentityConflict(_)), "{error:?}");
    assert!(!fixture.calibration.join("adopted/copy.fits").exists());
}

/// astro_plan-00yon r5 finding 2: an Import Move that failed before it read
/// its source wrote nothing, so it is no handling record. Its scanned twin,
/// identical bytes no import wrote, is still adopted (CAL-FR-06).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_move_that_failed_before_writing_leaves_a_scanned_twin_adoptable() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, _b) = two_cameras(&library).await;
    let scanned = scanned_master(&fixture);
    fs::create_dir_all(fixture.card.join("masters")).unwrap();
    let card = fixture.card.join("masters/master_dark_300s.fits");
    fs::copy(&scanned, &card).unwrap();
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    fs::remove_file(&card).unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "masters/master_dark_300s.fits").phase, ImportItemPhase::Failed);
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        fixture.calibration_id.unwrap(),
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the twin is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
}

/// astro_plan-00yon r6: a managed Copy stopped between installing its copy
/// and recording the verified destination is still running on these bytes,
/// so adoption waits. Once it settles, no record of the bytes chose a camera
/// (a Copy records none), so they are adopted with no camera (18:15Z (c)).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_copy_stopped_before_it_verified_waits_then_adopts_with_none() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    two_cameras(&library).await;
    let scanned = scanned_master(&fixture);
    let calibration = fixture.calibration_id.unwrap();
    let drafts = transfer_draft(&library, &scanned, &fixture.calibration, "hop/y.fits").await;
    let copy = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &drafts)
        .await
        .unwrap()
        .id;
    let trash = fixture.trash();
    let mut phase = ItemPhase::Pending;
    while phase != ItemPhase::Installed {
        let operation = library.step_storage_operation(copy, as_dyn(&trash)).await.unwrap();
        assert_ne!(operation.state, StorageOperationState::Settled);
        phase = operation.items[0].phase;
    }
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let waiting = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the master is indexed")
    .expect_err("a copy of these bytes is still running");
    assert_eq!(waiting.code(), LibraryErrorCode::SourceUnavailable, "{waiting}");
    let done = library.run_storage_operation(copy, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.items[0].outcome, Some(ItemOutcome::Copied), "{done:#?}");
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
}

/// LIB-FR-26 with astro_plan-00yon round 5: a master stored with no camera
/// by earlier data, whose bytes an import chose A for, is never matched by
/// its header model. After A's model changes so the header names only B, a
/// light of B is never matched to it on B.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_master_with_no_camera_whose_bytes_were_imported_on_a_never_matches_b() {
    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::{Connection, SqliteConnection};

    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, _) = Box::pin(imported_master_on_a(&fixture)).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    let master_id = adopted.master_id.expect("registered");
    // Earlier data: the same master stored with no camera.
    let database = fixture.temp.path().join("catalog.sqlite");
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    let cleared = sqlx::query(
        "UPDATE adopted_masters SET camera_id = NULL, camera_basis = NULL WHERE id = ?1",
    )
    .bind(master_id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(cleared.rows_affected(), 1);
    conn.close().await.unwrap();
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let mut checked = 0;
    for light in light_sessions(&fixture).await {
        let status = library
            .catalog()
            .session_calibration(light.id, InventoryProbe::default())
            .await
            .unwrap();
        let (PinState::Pinned { target, .. } | PinState::Suggested { target, .. }) =
            &status.calibration.dark
        else {
            continue;
        };
        if !matches!(target.input, InputRef::Master { master_id: id, .. } if id == master_id) {
            continue;
        }
        assert!(
            !matches!(status.calibration.dark, PinState::Pinned { .. }),
            "B's light is never pinned to A's master: {status:?}"
        );
        let camera = target
            .evaluation
            .criteria
            .iter()
            .find(|criterion| criterion.criterion == CriterionId::Camera)
            .expect("a camera check");
        assert_ne!(camera.input_value, Some(b.id.to_string()), "the master never reads B");
        checked += 1;
    }
    // r7: the import's choice names the master A by its digest, so a light of
    // B may not be matched against it at all.
    assert!(checked <= 1, "the light was matched at most once");
}

#[tokio::test]
async fn a_no_flats_never_reaches_a_light_indexed_after_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started =
        library.start_import(answered.id, answered.revision, ImportMode::Copy).await.unwrap();
    light_joins_after_start(&fixture, &started, "ha_001.fits").await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(2, false)], "the two-light session is untouched");
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

#[tokio::test]
async fn a_target_never_reaches_a_light_indexed_after_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let target = saved_target_north(library, "Zeta Near", 1.0).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let chosen = library
        .choose_import_target(preview.id, preview.revision, seq, Some(target.id))
        .await
        .unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();
    light_joins_after_start(&fixture, &started, "ha_001.fits").await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let confirmed = confirmed_targets(&fixture).await;
    assert!(confirmed.iter().all(|(_, id)| *id != Some(target.id)), "{confirmed:?}");
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [ImportDecisionKind::Target]);
}

#[tokio::test]
async fn a_repin_never_reaches_a_receiver_that_gained_a_light_after_start() {
    let fixture = Fixture::new().await;
    let (session_id, first, started) = Box::pin(repin_started(&fixture)).await;
    let landed = fixture.destination(item(&first, "ha_001.fits"));
    light(&landed.with_file_name("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    assert_eq!((sessions[0].id, sessions[0].asset_ids.len()), (session_id, 2), "it gained one");

    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "{:?}", calibration.flat);
    let kind = ImportDecisionKind::Repin { session_id };
    assert_eq!(unapplied(&fixture, done.id, "flat_Ha_001.fits").await, [kind]);
}

#[tokio::test]
async fn a_repin_reaches_its_frozen_receiver() {
    let fixture = Fixture::new().await;
    let (_, _, started) = Box::pin(repin_started(&fixture)).await;
    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Pinned { .. }), "{:?}", calibration.flat);
    assert_eq!(unapplied(&fixture, done.id, "flat_Ha_001.fits").await, []);
}

#[tokio::test]
async fn a_library_write_on_a_session_a_started_job_holds_conflicts_until_it_ends() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let (_, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    for kind in [InputKind::Flat, InputKind::Dark] {
        let refused = library.catalog().decline_calibration(&at, kind).await.map(drop);
        assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    }
    let (_, unchanged) = session_flat(&fixture).await;
    assert_eq!(unchanged.generation, calibration.generation, "nothing changed");

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, after) = session_flat(&fixture).await;
    let declined = library
        .catalog()
        .decline_calibration(&[(session_id, after.generation)], InputKind::Dark)
        .await;
    assert!(declined.is_ok(), "writes work again once the job ended: {declined:?}");
}

#[tokio::test]
async fn a_stale_repin_is_a_conflict() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let seen = fixture.preview().await;
    let lead = seen.receiving[0].items[0];
    // Another editor leaves the flat out after this one saw its offer.
    library.set_import_excluded(seen.id, seen.revision, lead, true).await.unwrap();
    let ticked = library.choose_import_repin(seen.id, seen.revision, lead, session_id, true).await;
    let ticked = ticked.map(|view| view.revision);
    assert!(matches!(ticked, Err(LibraryError::Conflict { .. })), "{ticked:?}");
}

// The r11 red team's findings, each failing on d6d45969c.
/// Hide or Move to Trash of an input a held session is pinned to is the
/// user's write: Conflict while the job runs, the pin kept.
#[tokio::test]
async fn releasing_an_input_of_a_session_a_started_job_holds_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    dark(&fixture.captures.join("darks/D1_001.fits"), "2026-04-12T23:00:00");
    index_captures(&fixture).await;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let input = match calibration.dark.clone() {
        PinState::Suggested { target, .. } => {
            library
                .catalog()
                .confirm_calibration(
                    session_id,
                    InputKind::Dark,
                    calibration.generation,
                    InventoryProbe::default(),
                )
                .await
                .unwrap();
            target.input
        }
        PinState::Pinned { target, .. } => target.input,
        other => panic!("premise: the dark is suggested or pinned: {other:?}"),
    };
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.dark, PinState::Pinned { .. }), "premise: dark pinned");
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked =
        library.choose_import_repin(second.id, second.revision, lead, session_id, true).await;
    let ticked = ticked.unwrap();
    library.start_import(ticked.id, ticked.revision, ImportMode::Move).await.unwrap();

    let released = library.catalog().release_calibration_input(&input).await;
    assert!(matches!(released, Err(LibraryError::Conflict { .. })), "{released:?}");
    let (_, after) = session_flat(&fixture).await;
    assert!(matches!(after.dark, PinState::Pinned { .. }), "the pin stays: {:?}", after.dark);
}

/// An Accept whose suggestion moved after Start is not applied, and the
/// job records it so.
#[tokio::test]
async fn an_accept_execution_could_not_apply_is_recorded_unapplied() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let ImportKindState::Suggested { input, .. } =
        &kind_review(&preview.sessions[0], InputKind::Flat).state
    else {
        panic!("F1 is suggested: {:?}", preview.sessions[0].calibration)
    };
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(input),
        )
        .await
        .unwrap();
    let started = fixture
        .library
        .start_import(accepted.id, accepted.revision, ImportMode::Copy)
        .await
        .unwrap();
    // Better flats reach the library after Start.
    flat(&fixture.captures.join("flats/F2_001.fits"), "Ha", "2026-04-10T21:00:00");
    index_captures(&fixture).await;
    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Suggested { .. }), "{:?}", calibration.flat);
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

/// An edit of a started job is Conflict before any of its arguments is
/// checked.
#[tokio::test]
async fn an_edit_of_a_started_job_is_a_conflict_before_its_arguments() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let started =
        library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap();
    let accept = Some(ImportCalibrationChoice::Accept);
    let edit = library
        .choose_import_calibration(started.id, preview.revision, seq, InputKind::Flat, accept, None)
        .await
        .map(|view| view.revision);
    assert!(matches!(edit, Err(LibraryError::Conflict { .. })), "calibration: {edit:?}");
    let camera = library
        .choose_import_camera(started.id, preview.revision, &[], Uuid::nil())
        .await
        .map(|view| view.revision);
    assert!(matches!(camera, Err(LibraryError::Conflict { .. })), "camera: {camera:?}");
    let limits = Some(limits(-1.0, 0.0));
    let split = library
        .set_import_split_limits(started.id, started.revision, limits)
        .await
        .map(|view| view.revision);
    assert!(matches!(split, Err(LibraryError::Conflict { .. })), "split: {split:?}");
}

// The r11 red team's second pass: each failed on b24ad8089.
/// A review session of two lights whose second copy is gone at indexing:
/// the library session holds one light, not the two the review showed, so
/// the No flats must not reach it and is recorded unapplied.
#[tokio::test]
async fn a_decision_never_reaches_a_subset_of_the_reviewed_lights() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&fixture.card.join("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let preview = fixture.preview().await;
    assert_eq!(preview.sessions.len(), 1, "premise: one review session of two lights");
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started =
        library.start_import(answered.id, answered.revision, ImportMode::Move).await.unwrap();
    let gone = fixture.destination(item(&started, "ha_002.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    trash.after_move = Some(Box::new(move |_| {
        let _ = fs::remove_file(&gone);
    }));
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert!(!item(&done, "ha_002.fits").indexed, "premise: the second copy is not indexed");
    assert_eq!(catalog_flats(&fixture).await, [(1, false)], "the one-light session is untouched");
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

/// A metadata correction of a light in a session a started job holds is the
/// user's write: it regroups the session (its successors start their
/// calibration afresh), so it must be Conflict while the job runs.
#[tokio::test]
async fn a_correction_of_a_held_sessions_light_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, _started) = Box::pin(repin_started(&fixture)).await;
    let (_, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    let refused = library.catalog().decline_calibration(&at, InputKind::Dark).await.map(drop);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "premise: held {refused:?}");
    let detail = library.catalog().session(session_id).await.unwrap();
    let asset = &detail.assets[0];
    let expected = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    let correction = CorrectionInput {
        asset_id: asset.id,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    };
    let preview = library.preview_correction(std::slice::from_ref(&expected), &[correction]).await;
    let confirmed = match preview {
        Ok(preview) => library.confirm_correction(preview.id, &[expected]).await.map(drop),
        Err(error) => Err(error),
    };
    let sessions = light_sessions(&fixture).await;
    let ids: Vec<Uuid> = sessions.iter().map(|session| session.id).collect();
    assert!(
        matches!(confirmed, Err(LibraryError::Conflict { .. })),
        "a held session was regrouped while the job runs: {confirmed:?} sessions={ids:?} held={session_id}"
    );
}

/// Adding a rig version is the user's write: a held session confirmed to
/// the rig records the version, and the camera's "Don't use darks" must not
/// write No darks on it while the job runs.
#[tokio::test]
async fn a_rig_version_never_declines_darks_of_a_held_session() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let redcat = library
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
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = &sessions[0].session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    library.catalog().confirm_equipment(&[expected], redcat.id).await.unwrap();
    let (session_id, calibration) = session_flat(&fixture).await;
    assert!(!matches!(calibration.dark, PinState::Declined { .. }), "premise: darks waiting");
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked = library
        .choose_import_repin(second.id, second.revision, lead, session_id, true)
        .await
        .unwrap();
    library.start_import(ticked.id, ticked.revision, ImportMode::Move).await.unwrap();
    let (_, held) = session_flat(&fixture).await;

    let mut no_darks = camera("ZWO ASI2600MM Pro", Some("main"));
    no_darks.no_darks = true;
    let saved = library.catalog().save_cameras(&[no_darks]).await.unwrap();
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id: redcat.id,
        valid_from: time::macros::date!(2026 - 01 - 01),
        optics: OpticsSignature::new(Some(saved[0].id), None, Some(250.0), None).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    let added = library.catalog().add_rig_version(&version).await.map(drop);
    let (_, after) = session_flat(&fixture).await;
    assert_eq!(
        (after.generation, &after.dark),
        (held.generation, &held.dark),
        "a held session's darks changed while the job runs: add_rig_version={added:?}"
    );
}

/// Repro 1: a second same-session flat indexed at the destination after
/// Start joins the raw set; the repin pins only the files the review showed.
#[tokio::test]
async fn a_repin_never_pins_a_raw_set_holding_a_flat_the_review_never_showed() {
    let fixture = Fixture::new().await;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let landing = fixture.destination(item(&started, "flat_Ha_001.fits"));
    flat(&landing.with_file_name("flat_Ha_002.fits"), "Ha", "2026-04-12T21:00:05");
    scan_support::scan_to_end(&fixture.library, fixture.calibration_id.unwrap()).await;

    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "{:?}", calibration.flat);
    let kind = ImportDecisionKind::Repin { session_id };
    assert_eq!(unapplied(&fixture, done.id, "flat_Ha_001.fits").await, [kind]);
}

/// Repro 2: a second job for a receiver another started job holds is a
/// Conflict at Start; only one holder per receiver.
#[tokio::test]
async fn a_second_job_for_a_held_receiver_conflicts_at_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, first) = Box::pin(repin_started(&fixture)).await;
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked = library
        .choose_import_repin(second.id, second.revision, lead, session_id, true)
        .await
        .unwrap();
    let started = library.start_import(ticked.id, ticked.revision, ImportMode::Copy).await;
    let started = started.map(|view| view.state);
    assert!(matches!(started, Err(LibraryError::Conflict { .. })), "{started:?}");
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "nothing changed");
    let done = library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
}

/// Repro 3: camera confirmation on a held session is refused and advances
/// nothing.
#[tokio::test]
async fn a_camera_confirmation_on_a_held_session_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, _started) = Box::pin(repin_started(&fixture)).await;
    let saved =
        library.catalog().save_cameras(&[camera("ZWO ASI2600MM Pro", Some("main"))]).await.unwrap();
    let expected = expected_session(&fixture, session_id).await;
    let confirmed = library
        .catalog()
        .confirm_session_camera(std::slice::from_ref(&expected), saved[0].id)
        .await;
    let confirmed = confirmed.map(drop);
    assert!(matches!(confirmed, Err(LibraryError::Conflict { .. })), "{confirmed:?}");
    let after = expected_session(&fixture, session_id).await;
    assert_eq!(after.decision_revision, expected.decision_revision, "nothing advanced");
}

/// Repro 4: the hold is visible in the transaction that makes the import's
/// session visible, before indexing records its asset: a user decision on
/// it then is a Conflict.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_held_from_the_scan_that_makes_it_visible() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let started = library.start_import(preview.id, preview.revision, ImportMode::Move).await;
    let started = started.unwrap();
    let refused = Arc::new(Mutex::new(None));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, captures, refused) =
            (Arc::clone(&library), fixture.captures_id, Arc::clone(&refused));
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    scan_support::scan_to_end(&library, captures).await;
                    let sessions =
                        library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
                    let session = &sessions[0].session;
                    let status = library
                        .catalog()
                        .session_calibration(session.id, InventoryProbe::default())
                        .await
                        .unwrap();
                    let at = [(session.id, status.calibration.generation)];
                    let declined = library.catalog().decline_calibration(&at, InputKind::Flat);
                    *refused.lock() = Some(declined.await.map(drop));
                });
            });
        }));
    }
    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let refused = refused.lock().take().expect("the hook ran");
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    let (session_id, calibration) = session_flat(&fixture).await;
    assert!(!matches!(calibration.flat, PinState::Declined { .. }), "nothing changed");
    let at = [(session_id, calibration.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Flat).await;
    assert!(declined.is_ok(), "released once the job settled: {declined:?}");
}

/// Repro 5: a crash after the indexed checkpoint, before No flats was
/// applied. Reopening turns the ownerless Running job Interrupted, still
/// holding its session; Retry replays the pending No on the indexed item.
#[tokio::test]
async fn a_crash_after_the_indexed_checkpoint_recovers_and_retry_replays_the_decision() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let done = fixture.run(&answered, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let (session_id, applied) = session_flat(&fixture).await;
    assert!(matches!(applied.flat, PinState::Declined { .. }), "premise: applied once");

    // The state a crash right after the checkpoint leaves: indexed, the No
    // not applied nor settled, the job Running and holding its session.
    let mut conn = raw_catalog(&fixture).await;
    let id = done.id.to_string();
    let session = session_id.to_string();
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = 'unresolved', input_session_id = NULL, \
         input_master_id = NULL, input_revision = NULL, pin = '{\"state\":\"unresolved\"}' \
         WHERE session_id = ?1 AND kind = 'flat'",
    )
    .bind(&session)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("UPDATE import_items SET detail = json_set(detail, '$.decided', json('false')) WHERE op_id = ?1")
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    // The answer log has no outcome for the No yet (#2407): the open below
    // recreates the append-only trigger.
    sqlx::query("DROP TRIGGER import_answer_outcomes_never_removed")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM import_answer_outcomes WHERE answer_seq IN \
         (SELECT seq FROM import_answers WHERE op_id = ?1)",
    )
    .bind(&id)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("UPDATE import_operations SET state = 'running', settled_at = NULL WHERE id = ?1")
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO session_holds (session_id, op_id) VALUES (?1, ?2)")
        .bind(&session)
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let db = fixture.temp.path().join("catalog.sqlite");
    persistence_library::Catalog::open(&db).await.unwrap().close().await.unwrap();
    let reopened = library.import_operation(done.id).await.unwrap();
    assert_eq!(reopened.state, ImportState::Interrupted, "no owner is alive: Retry is offered");
    let (_, crashed) = session_flat(&fixture).await;
    assert!(matches!(crashed.flat, PinState::Unresolved), "premise: {:?}", crashed.flat);
    let at = [(session_id, crashed.generation)];
    let refused = library.catalog().decline_calibration(&at, InputKind::Dark).await.map(drop);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "still held: {refused:?}");

    let retried = library.run_import(done.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(retried.state, ImportState::Settled);
    let (_, replayed) = session_flat(&fixture).await;
    assert!(matches!(replayed.flat, PinState::Declined { .. }), "{:?}", replayed.flat);
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, []);
    let at = [(session_id, replayed.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Dark).await;
    assert!(declined.is_ok(), "released once settled: {declined:?}");
}

/// The audit: every table holding a decision a frozen job applies refuses a
/// write on a held session (insert, update, delete) from any transaction
/// but the holding job's worker's; that one passes. Calibration defaults,
/// suggestions, withdrawal and reconciliation write `session_calibration_kinds`;
/// Target and rig confirmation, association suggestions, assessment and
/// invalidation write `associations`; camera confirmation `session_cameras`;
/// rig versions `session_rig_versions`.
#[tokio::test]
async fn every_decision_table_refuses_a_write_on_a_held_session() {
    let fixture = Fixture::new().await;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let session = session_id.to_string();
    let mut conn = raw_catalog(&fixture).await;
    let writes = [
        "UPDATE session_calibration_kinds SET decided_at = decided_at WHERE session_id = ?1",
        "DELETE FROM session_calibration_kinds WHERE session_id = ?1",
        "INSERT INTO session_calibration_kinds (session_id, kind, state, pin, decided_at) \
         VALUES (?1, 'flat', 'unresolved', '{\"state\":\"unresolved\"}', 'x')",
        "INSERT INTO associations (session_id, kind, state, evidence, provenance, \
         observation_basis, decision_revision, updated_at) \
         VALUES (?1, 'target', 'suggested', '[]', '{}', '{}', 1, 'x')",
        "INSERT INTO associations (session_id, kind, state, evidence, provenance, \
         observation_basis, decision_revision, updated_at) \
         VALUES (?1, 'equipment', 'suggested', '[]', '{}', '{}', 1, 'x')",
        "INSERT INTO session_cameras (session_id, camera_id, basis, recorded_at) \
         VALUES (?1, 'c', 'confirmed', 'x')",
        "INSERT INTO session_rig_versions (session_id, rig_version_id, recorded_at) \
         VALUES (?1, 'v', 'x')",
    ];
    for write in writes {
        let refused = sqlx::query(write).bind(&session).execute(&mut conn).await;
        let message = refused.map(drop).map_err(|error| error.to_string());
        assert!(
            message.as_ref().is_err_and(|text| text.contains(SESSION_HELD)),
            "{write}: {message:?}"
        );
    }
    // The holding job's worker passes the hold (and rolls back here).
    let mut txn = sqlx::Connection::begin(&mut conn).await.unwrap();
    sqlx::query("INSERT INTO session_hold_owner (id, op_id) VALUES (1, ?1)")
        .bind(started.id.to_string())
        .execute(&mut *txn)
        .await
        .unwrap();
    let owned = sqlx::query(writes[0]).bind(&session).execute(&mut *txn).await;
    assert!(owned.is_ok(), "{owned:?}");
    txn.rollback().await.unwrap();
    // Another job's worker does not.
    let mut txn = sqlx::Connection::begin(&mut conn).await.unwrap();
    sqlx::query("INSERT INTO session_hold_owner (id, op_id) VALUES (1, ?1)")
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *txn)
        .await
        .unwrap();
    let other = sqlx::query(writes[0]).bind(&session).execute(&mut *txn).await;
    assert!(other.is_err(), "another job's worker is refused");
    txn.rollback().await.unwrap();
}

/// The audit through the library's own writes: Target and rig confirmation
/// are Conflict on a held session, and matching leaves it pending until the
/// job settles.
#[tokio::test]
async fn associations_and_matching_obey_the_hold() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let target = saved_target_north(library, "Zeta Near", 1.0).await;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let expected = expected_session(&fixture, session_id).await;
    let associated =
        library.catalog().associate_target(std::slice::from_ref(&expected), target.id).await;
    let associated = associated.map(drop);
    assert!(matches!(associated, Err(LibraryError::Conflict { .. })), "{associated:?}");

    let mut conn = raw_catalog(&fixture).await;
    sqlx::query("UPDATE session_calibration SET matching_pending = 1 WHERE session_id = ?1")
        .bind(session_id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    library.match_pending_calibration().await.unwrap();
    assert_eq!(matching_pending(&mut conn, session_id).await, 1, "a held session is not matched");
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    library.match_pending_calibration().await.unwrap();
    assert_eq!(matching_pending(&mut conn, session_id).await, 0, "matched once released");
}

// ── redteam r12 ──────────────────────────────────────────────────────────────
/// A Library scan of a location holding a session an import holds: the
/// post-scan Target assessment writes `associations` for the held session
/// outside any owner, the trigger aborts, and `scan_location` returns before
/// `match_calibration_after_commit`: an unrelated new session in that
/// location is never matched.
#[tokio::test]
async fn redteam_a_scan_beside_a_held_session_still_matches_new_sessions() {
    let fixture = Fixture::new().await;
    let (held, _, _started) = Box::pin(repin_started(&fixture)).await;
    light(&fixture.captures.join("other_001.fits"), Some("M31"), "L", "2026-05-20T22:00:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    let other = sessions.iter().find(|s| s.id != held).expect("the new session").id;
    let mut conn = raw_catalog(&fixture).await;
    assert_eq!(matching_pending(&mut conn, other).await, 0, "the unheld session is matched");
}

/// Control: the same scan once the job settled matches the new session.
#[tokio::test]
async fn redteam_control_a_scan_without_a_hold_matches_new_sessions() {
    let fixture = Fixture::new().await;
    let (held, _, started) = Box::pin(repin_started(&fixture)).await;
    let done = fixture.library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    light(&fixture.captures.join("other_001.fits"), Some("M31"), "L", "2026-05-20T22:00:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    let other = sessions.iter().find(|s| s.id != held).expect("the new session").id;
    let mut conn = raw_catalog(&fixture).await;
    assert_eq!(matching_pending(&mut conn, other).await, 0, "the unheld session is matched");
}

/// An Interrupted job whose source never returns holds its receiver for
/// good: it can't be dismissed, and nothing else releases the hold.
#[tokio::test]
async fn redteam_an_interrupted_job_whose_source_is_gone_can_release_its_holds() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (session_id, _, started) = Box::pin(repin_started(&fixture)).await;
    let _gone = replace_folder(&fixture.card);
    let interrupted = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted, "premise");
    let again = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(again.state, ImportState::Interrupted, "premise: Retry can't finish it");
    let dismissed = library.import_dismiss(started.id).await;
    assert!(dismissed.is_err(), "Dismiss still refuses an interrupted import");
    let blocked = {
        let (_, calibration) = session_flat(&fixture).await;
        let at = [(session_id, calibration.generation)];
        library.catalog().decline_calibration(&at, InputKind::Dark).await
    };
    assert!(blocked.is_err(), "premise: the interrupted job still holds the session");
    let abandoned = library.import_abandon(started.id).await;
    assert!(abandoned.is_ok(), "the user can give the job up: {abandoned:?}");
    let settled = library.import_operation(started.id).await.unwrap();
    assert_eq!(settled.state, ImportState::Settled, "abandon settles the job");
    let again = library.import_abandon(started.id).await;
    assert!(again.is_err(), "a settled import can't be abandoned: {again:?}");
    let (_, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Dark).await;
    assert!(declined.is_ok(), "released: {declined:?}");
}

/// The import's own index scan assesses Targets for the whole destination
/// location; its own landed session is held, so the assessment aborts.
/// Compare with a plain scan of the same light (control below).
#[tokio::test]
async fn redteam_an_imported_session_gets_its_target_suggestion() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let _target = saved_target_north(library, "Zeta Near", 1.0).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let done = fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let rows = target_rows(&fixture).await;
    assert_eq!(rows, [(AssociationState::Unresolved, None)], "assessed like a scan: {rows:?}");
}

#[tokio::test]
async fn redteam_control_a_rescan_after_settle_assesses_the_imported_session() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let done = fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    index_captures(&fixture).await;
    let rows = target_rows(&fixture).await;
    assert_eq!(rows, [(AssociationState::Unresolved, None)], "{rows:?}");
}

#[tokio::test]
async fn redteam_control_a_scanned_session_gets_its_target_suggestion() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let _target = saved_target_north(library, "Zeta Near", 1.0).await;
    light(&fixture.captures.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    index_captures(&fixture).await;
    let rows = target_rows(&fixture).await;
    assert_eq!(rows, [(AssociationState::Unresolved, None)], "{rows:?}");
}

/// Repro 1: two jobs whose lights land in one library session each hold it.
/// Settling one leaves the other's hold: a user decision is a Conflict until
/// the last holder settles.
#[tokio::test]
async fn a_session_two_jobs_landed_in_stays_held_until_the_last_settles() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let second_card = fixture.temp.path().join("share").join("card2");
    fs::create_dir_all(&second_card).unwrap();
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&second_card.join("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    let a = fixture.preview().await;
    let b = preview_of(&fixture, &second_card).await;
    let a = library.start_import(a.id, a.revision, ImportMode::Move).await.unwrap();
    let b = library.start_import(b.id, b.revision, ImportMode::Move).await.unwrap();
    // B lands, then its destination drops before indexing: Interrupted.
    let b_trash = trash_dropping(&fixture, "bin-b", &fixture.captures, 1);
    let b = library.run_import(b.id, as_dyn(&b_trash)).await.unwrap();
    assert_eq!(b.state, ImportState::Interrupted, "premise: B landed, not indexed");
    fs::rename(fixture.captures.with_extension("unmounted"), &fixture.captures).unwrap();

    // A's scan indexes both landed lights into one session, and A settles.
    let a = library.run_import(a.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(a.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    assert_eq!((sessions.len(), sessions[0].asset_ids.len()), (1, 2), "premise: one session");
    let (session_id, calibration) = session_flat(&fixture).await;
    let at = [(session_id, calibration.generation)];
    let refused = library.catalog().decline_calibration(&at, InputKind::Flat).await.map(drop);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "B still holds: {refused:?}");

    let b = library.run_import(b.id, as_dyn(&b_trash)).await.unwrap();
    assert_eq!(b.state, ImportState::Settled);
    let (_, after) = session_flat(&fixture).await;
    let at = [(session_id, after.generation)];
    let declined = library.catalog().decline_calibration(&at, InputKind::Flat).await;
    assert!(declined.is_ok(), "released once the last holder settled: {declined:?}");
}

/// Repro 2: an ordinary Accept of a library raw set that gained a flat after
/// Start is not confirmed: the set holds files the review never showed. The
/// drift is recorded unapplied.
#[tokio::test]
async fn an_accept_never_confirms_a_raw_set_that_gained_a_flat_after_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let shown = suggested_flat(&preview.sessions[0]);
    let f1 = shown.input_id.expect("premise: a library raw set");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&shown),
        )
        .await
        .unwrap();
    let started =
        library.start_import(accepted.id, accepted.revision, ImportMode::Copy).await.unwrap();
    // A second flat of the same night joins F1 after Start.
    flat(&fixture.captures.join("flats/F1_002.fits"), "Ha", "2026-04-09T21:00:05");
    index_captures(&fixture).await;
    let set = library.catalog().session(f1).await.unwrap();
    assert_eq!(set.assets.len(), 2, "premise: F1 gained the flat and kept its id");

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        !matches!(calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "F1 now holds a flat the review never showed: {:?}",
        calibration.flat
    );
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, [kind]);
}

/// Repro 3: the incoming flat is indexed on the first pass while the lights'
/// destination is offline; Retry still confirms the Accept of the raw set it
/// formed, because the job's frozen decisions resolve from all its items.
#[tokio::test]
async fn retry_applies_an_accept_of_a_raw_set_indexed_on_an_earlier_pass() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.card.join("flat_Ha_001.fits"), "Ha", "2026-04-09T21:00:00");
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let session = preview.sessions.iter().find(|s| !s.calibration.is_empty()).unwrap();
    let seq = session.items[0];
    let shown = suggested_flat(session);
    assert!(shown.input_id.is_none(), "premise: the import's own raw set");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&shown),
        )
        .await
        .unwrap();
    let started =
        library.start_import(accepted.id, accepted.revision, ImportMode::Move).await.unwrap();
    let trash = trash_dropping(&fixture, "bin-r3", &fixture.captures, 2);
    let interrupted = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted, "premise: the light waits");
    assert!(item(&interrupted, "flat_Ha_001.fits").indexed, "premise: the flat is indexed");
    assert!(!item(&interrupted, "ha_001.fits").indexed, "premise: the light is not");
    fs::rename(fixture.captures.with_extension("unmounted"), &fixture.captures).unwrap();

    let done = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(calibration.flat, PinState::Pinned { .. }),
        "the accepted raw set is pinned: {:?}",
        calibration.flat
    );
    assert_eq!(unapplied(&fixture, done.id, "ha_001.fits").await, []);
}
