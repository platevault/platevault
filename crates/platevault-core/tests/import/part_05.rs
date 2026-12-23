// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// The r5 review, input inventory: a rig version added after Start for the
/// night B shot, on camera A, leaves B's dark and bias offered to that
/// night, running and settled: each light reads the version Start froze.
#[tokio::test]
async fn a_rig_version_added_after_start_keeps_the_frozen_version() {
    let fixture = Fixture::new().await;
    let (rig_id, a, b) = alias_nights(&fixture).await;
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let calibration = seqs(&preview, &["darks/dark_1.fits", "bias/bias_1.fits"]);
    let chosen = library
        .choose_import_camera(preview.id, preview.revision, &calibration, b.id)
        .await
        .unwrap();
    let frozen = item(&chosen, "lights/second.fits").rig.clone().unwrap().version_id;
    assert!(frozen.is_some(), "routing resolves the night's version");
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();
    add_version(&fixture, rig_id, time::macros::date!(2026 - 04 - 14), &a).await;

    let running = library.import_operation(started.id).await.unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    for (view, when) in [(&running, "running"), (&done, "settled")] {
        let second = session_of(view, "lights/second.fits");
        for kind in [InputKind::Dark, InputKind::Bias] {
            assert!(offered(second, kind), "{when}: B's {kind:?} still suit night B");
        }
        assert_eq!(item(view, "lights/second.fits").rig.clone().unwrap().version_id, frozen);
    }
}

/// A rig version added before Start that changes a light's version refuses
/// Start; the review shows the light on the new version first.
#[tokio::test]
async fn a_rig_version_added_before_start_refuses_the_stale_review() {
    let fixture = Fixture::new().await;
    let (rig_id, a, b) = alias_nights(&fixture).await;
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let calibration = seqs(&preview, &["darks/dark_1.fits", "bias/bias_1.fits"]);
    let chosen = library
        .choose_import_camera(preview.id, preview.revision, &calibration, b.id)
        .await
        .unwrap();
    let reviewed = item(&chosen, "lights/second.fits").rig.clone().unwrap().version_id;
    add_version(&fixture, rig_id, time::macros::date!(2026 - 04 - 14), &a).await;
    let refused =
        library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap_err();
    let LibraryError::Conflict { current, .. } = refused else { panic!("{refused:?}") };
    let shown = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(shown.revision, current);
    let now = item(&shown, "lights/second.fits").rig.clone().unwrap().version_id;
    assert_ne!(now, reviewed, "the review shows the new version");
    let second = session_of(&shown, "lights/second.fits");
    assert!(!offered(second, InputKind::Dark), "night B now reads camera A");
}

/// STO-IMP-AC-11: two same-night darks of one model, answered for different
/// cameras, are two incoming sets. Each night's light is offered only the
/// dark of its own camera, by item id.
#[tokio::test]
async fn same_night_darks_on_different_cameras_are_offered_to_their_own_night() {
    let fixture = Fixture::new().await;
    let rig_id = confirmed_redcat(&fixture).await;
    let (a, b) = two_cameras(&fixture.library).await;
    for (from, camera) in
        [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
    {
        let version = RigVersion {
            id: Uuid::new_v4(),
            rig_id,
            valid_from: from,
            optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
            rotator: RotatorPresence::Absent,
        };
        fixture.library.catalog().add_rig_version(&version).await.unwrap();
    }
    let card = &fixture.card;
    let full = |path: &str, kind: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("EXPTIME", "300"),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
        ];
        if kind == "'LIGHT'" {
            keywords.extend([
                ("FILTER", "'Ha'"),
                ("OBJECT", "'NGC7000'"),
                ("TELESCOP", TELESCOPE),
                ("FOCALLEN", "250"),
                ("ROTATANG", "0.0"),
            ]);
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/first.fits", "LIGHT", "2026-04-12T22:00:00");
    full("lights/second.fits", "LIGHT", "2026-04-14T22:00:00");
    full("darks/dark_a.fits", "DARK", "2026-04-13T12:00:00");
    full("darks/dark_b.fits", "DARK", "2026-04-13T12:10:00");

    let preview = fixture.preview().await;
    let (dark_a, dark_b) =
        (item(&preview, "darks/dark_a.fits").seq, item(&preview, "darks/dark_b.fits").seq);
    let chosen = fixture
        .library
        .choose_import_camera(preview.id, preview.revision, &[dark_a], a.id)
        .await
        .unwrap();
    let chosen = fixture
        .library
        .choose_import_camera(chosen.id, chosen.revision, &[dark_b], b.id)
        .await
        .unwrap();
    let (first, second) =
        (session_of(&chosen, "lights/first.fits"), session_of(&chosen, "lights/second.fits"));
    assert_eq!(offered_items(first, InputKind::Dark), Some(vec![dark_a]), "night A: A's dark");
    assert_eq!(offered_items(second, InputKind::Dark), Some(vec![dark_b]), "night B: B's dark");
}

/// STO-IMP-FR-03: a flat from another folder joins the same import, and a No
/// answered for flats before it stays recorded.
#[tokio::test]
async fn flats_from_another_folder_join_the_same_import() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    assert_eq!(kind_review(&preview.sessions[0], InputKind::Flat).state, ImportKindState::NotFound);
    let seq = preview.sessions[0].items[0];
    let no_flats = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();

    let elsewhere = fixture.temp.path().join("flats-elsewhere");
    flat(&elsewhere.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let stale = fixture
        .library
        .add_import_folder(no_flats.id, preview.revision, native(&elsewhere), CHECK)
        .await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let inside = fixture
        .library
        .add_import_folder(no_flats.id, no_flats.revision, native(&fixture.card), CHECK)
        .await;
    assert!(matches!(inside, Err(LibraryError::InvalidInput(_))), "{inside:?}");
    let added = fixture
        .library
        .add_import_folder(no_flats.id, no_flats.revision, native(&elsewhere), CHECK)
        .await
        .unwrap();
    assert_eq!(added.id, preview.id, "the same import");
    assert!(added.revision > no_flats.revision);
    let flat_seq = item(&added, "flat_Ha_001.fits").seq;
    assert_eq!(item(&added, "flat_Ha_001.fits").phase, ImportItemPhase::Ready);
    match &kind_review(&added.sessions[0], InputKind::Flat).state {
        ImportKindState::Pinned { input } | ImportKindState::Suggested { input, .. } => {
            assert_eq!(input.items, [flat_seq], "the added flat is the matching input");
        }
        other => panic!("the added flat matches: {other:?}"),
    }
    assert_eq!(
        kind_review(&added.sessions[0], InputKind::Flat).choice,
        Some(ImportCalibrationChoice::No),
        "the No for flats is still recorded"
    );

    let rechecked = fixture.library.recheck_import(added.id, added.revision, CHECK).await.unwrap();
    assert_eq!(item(&rechecked, "flat_Ha_001.fits").phase, ImportItemPhase::Ready);
    assert_eq!(item(&rechecked, "flat_Ha_001.fits").block, None, "a recheck keeps it");

    let trash = fixture.trash();
    let done = fixture.run(&rechecked, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let landed = item(&done, "flat_Ha_001.fits");
    assert!(landed.landed && landed.indexed, "{landed:?}");
    assert!(fixture.destination(landed).is_file());
    let (_, calibration) = session_flat(&fixture).await;
    assert!(matches!(calibration.flat, PinState::Declined { .. }), "{:?}", calibration.flat);
}

/// STO-IMP-FR-06: a folder added to the import that goes offline after Start
/// interrupts the import with its items pending, like the source; they land
/// on Retry once it is back.
#[cfg(unix)]
#[tokio::test]
async fn an_added_folder_going_offline_interrupts_the_import_until_it_returns() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let elsewhere = fixture.temp.path().join("flats-elsewhere");
    flat(&elsewhere.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let added = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&elsewhere), CHECK)
        .await
        .unwrap();

    let started =
        fixture.library.start_import(added.id, added.revision, ImportMode::Copy).await.unwrap();
    let gone = fixture.temp.path().join("flats-unmounted");
    fs::rename(&elsewhere, &gone).unwrap();
    let trash = fixture.trash();
    let interrupted = fixture.library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(interrupted.state, ImportState::Interrupted);
    let waiting = item(&interrupted, "flat_Ha_001.fits");
    assert_eq!(waiting.phase, ImportItemPhase::Pending, "{waiting:?}");

    fs::rename(&gone, &elsewhere).unwrap();
    let done = fixture.library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let landed = item(&done, "flat_Ha_001.fits");
    assert!(landed.landed && landed.indexed, "{landed:?}");
}

/// An alias of the source or of an added folder (a path through `..`) is
/// already part of the import, and is refused.
#[tokio::test]
async fn an_alias_of_an_included_folder_is_not_added_again() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let elsewhere = fixture.temp.path().join("flats-elsewhere");
    flat(&elsewhere.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let spare = fixture.temp.path().join("spare");
    fs::create_dir_all(&spare).unwrap();
    let alias = spare.join("..").join("share").join("card");
    let refused = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&alias), CHECK)
        .await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
    let added = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&elsewhere), CHECK)
        .await
        .unwrap();
    let again = spare.join("..").join("flats-elsewhere");
    let refused =
        fixture.library.add_import_folder(added.id, added.revision, native(&again), CHECK).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
}

#[tokio::test]
async fn later_flats_list_the_sessions_they_fill_and_offer_a_no_session_unticked() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let trash = fixture.trash();
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &trash).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    assert_eq!(calibration.flat, PinState::Unresolved);

    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let [set] = second.receiving.as_slice() else { panic!("one incoming flat set") };
    assert_eq!(set.kind, InputKind::Flat);
    let listed: Vec<Uuid> =
        set.used_for.iter().chain(&set.suggested_for).map(|receiver| receiver.session_id).collect();
    assert_eq!(listed, [session_id], "Used for: the waiting session");
    assert!(set.also_use_for.is_empty() && set.better_for.is_empty());

    // Set the session to No flats: the same flats are then only an opt-in.
    fixture
        .library
        .catalog()
        .decline_calibration(&[(session_id, calibration.generation)], InputKind::Flat)
        .await
        .unwrap();
    let declined = fixture.library.recheck_import(second.id, second.revision, CHECK).await.unwrap();
    let [set] = declined.receiving.as_slice() else { panic!("one incoming flat set") };
    assert!(set.used_for.is_empty() && set.suggested_for.is_empty());
    assert_eq!(
        set.also_use_for.iter().map(|receiver| receiver.session_id).collect::<Vec<_>>(),
        [session_id],
        "Also use for these sessions"
    );
    assert!(set.opted_in.is_empty(), "unticked");

    let ticked = fixture
        .library
        .choose_import_repin(declined.id, declined.revision, set.items[0], session_id, true)
        .await
        .unwrap();
    assert_eq!(ticked.receiving[0].opted_in, [session_id]);
    let refused = fixture
        .library
        .choose_import_repin(ticked.id, ticked.revision, set.items[0], Uuid::new_v4(), true)
        .await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");

    let done = fixture.run(&ticked, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(&calibration.flat, PinState::Pinned { origin: PinOrigin::Reassigned, .. }),
        "the ticked session takes the new flats: {:?}",
        calibration.flat
    );
}

/// Import masters shows what a master will do to the library's sessions
/// (LIB-AC-41, J23 S7d): the waiting session under Used for, and a session set
/// to No under the unticked Also use for, each with the generation a repin
/// checks.
#[tokio::test]
async fn a_picked_master_flat_lists_the_sessions_it_will_fill_and_the_one_set_to_no() {
    use platevault_core::calibration_import::MasterImportPick;

    let fixture = Fixture::new().await;
    let trash = fixture.trash();
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &trash).await;
    let (session_id, calibration) = session_flat(&fixture).await;

    let picked = fixture.temp.path().join("masters").join("MasterFlat_Ha.fits");
    frame(
        &picked,
        &[
            ("IMAGETYP", "'FLAT'"),
            ("STACKCNT", "20"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "2"),
            ("DATE-OBS", "'2026-04-12T21:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let pick = MasterImportPick { path: native(&picked), camera_id: None };
    let rows =
        fixture.library.calibration_import_masters_preview(vec![pick.clone()]).await.unwrap();
    let [row] = rows.as_slice() else { panic!("one row") };
    let listed: Vec<(Uuid, u64)> = row
        .receiving
        .used_for
        .iter()
        .chain(&row.receiving.suggested_for)
        .map(|receiver| (receiver.session_id, receiver.generation))
        .collect();
    assert_eq!(listed, [(session_id, calibration.generation)], "Used for: the waiting session");
    assert!(row.receiving.also_use_for.is_empty() && row.receiving.better_for.is_empty());

    fixture
        .library
        .catalog()
        .decline_calibration(&[(session_id, calibration.generation)], InputKind::Flat)
        .await
        .unwrap();
    let rows = fixture.library.calibration_import_masters_preview(vec![pick]).await.unwrap();
    let receiving = &rows[0].receiving;
    assert!(receiving.used_for.is_empty() && receiving.suggested_for.is_empty());
    assert_eq!(
        receiving.also_use_for.iter().map(|receiver| receiver.session_id).collect::<Vec<_>>(),
        [session_id],
        "Also use for these sessions"
    );
}

/// Review 12 (1): matching that runs while an import's dark is landed but
/// not indexed never pins it by its header. A Copy started on A, A's model
/// edited so the header names B, a light of B waiting: the light is never
/// pinned to the dark, which reads A once indexed.
#[tokio::test]
async fn a_dark_matched_before_its_import_indexes_is_never_pinned_by_its_header() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("darks/dark_1.fits"),
        &[
            ("IMAGETYP", "'DARK'"),
            ("EXPTIME", "300"),
            ("GAIN", "100"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    retire_model(library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(library, fixture.captures_id).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Copied);
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0].1, Some(a.id), "the dark reads A");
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
        if !matches!(target.input, InputRef::RawSet { session_id, .. } if session_id == sets[0].0) {
            continue;
        }
        assert!(
            !matches!(status.calibration.dark, PinState::Pinned { .. }),
            "B's light is never pinned to A's dark: {status:?}"
        );
        let camera = target
            .evaluation
            .criteria
            .iter()
            .find(|criterion| criterion.criterion == CriterionId::Camera)
            .expect("a camera check");
        assert_ne!(camera.input_value, Some(b.id.to_string()), "the dark side reads A, never B");
        checked += 1;
    }
    assert_eq!(checked, 1, "the light was matched against the dark");
}

/// Review 12 (2): a landed copy rewritten in place before indexing keeps
/// its identity but not its bytes: it is not the item's frame, so it ends
/// Uncertain with `DestinationChanged` and never reads A.
#[tokio::test]
async fn a_landed_copy_rewritten_before_indexing_never_takes_the_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Move).await;
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let destination = destination.clone();
        trash.after_move = Some(Box::new(move |_| {
            let mut file = fs::OpenOptions::new().write(true).open(&destination).unwrap();
            file.seek(SeekFrom::End(-1)).unwrap();
            file.write_all(b"!").unwrap();
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert!(dark_1.landed && !dark_1.indexed, "{dark_1:?}");
    assert_eq!(dark_1.phase, ImportItemPhase::Uncertain);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::DestinationChanged));
    assert_eq!(raw_set_sessions(library).await[0].1, None, "the changed bytes never read A");
}

/// Review 12 (3): a copy replaced after indexing by other bytes at the
/// same path loses the import's camera: both cameras match its header, so
/// the set needs an answer.
#[tokio::test]
async fn a_copy_replaced_after_indexing_loses_the_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let destination = fixture.destination(item(&done, "darks/dark_1.fits"));
    let old = digest(&destination);
    fs::remove_file(&destination).unwrap();
    dark(&destination, "2026-10-14T12:00:30");
    assert_ne!(digest(&destination), old, "other bytes");

    scan_support::scan_to_end(library, fixture.calibration_id.unwrap()).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0].1, None, "the replacement never reads A");
}

/// Review 12 (4): a set holding a dark Copy brought on A and a scanned dark
/// with no import answer needs an answer: it never falls back to the link
/// by model, which after A's model edit names B.
#[tokio::test]
async fn a_mixed_raw_set_never_falls_back_to_a_link_by_model() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    retire_model(library, &a).await;
    library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);

    dark(&fixture.calibration.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
    scan_support::scan_to_end(library, fixture.calibration_id.unwrap()).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(library.catalog().session(sets[0].0).await.unwrap().assets.len(), 2);
    assert_eq!(sets[0].1, None, "partial import answers need an answer, never B");
}

/// Review 12 (5): a camera an indexed import chose is not deleted: its dark
/// would read B. The set still reads A.
#[tokio::test]
async fn a_camera_an_indexed_import_chose_is_not_deleted() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let started = dark_started_on(&fixture, &a, ImportMode::Copy).await;
    let a = retire_model(library, &a).await;
    library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    refused_for_import(&error, started.id);
    assert_eq!(raw_set_cameras(library).await, [a.id], "still A");
}

/// Review 12 (6): a camera an imported master was chosen on is not deleted
/// before the master is adopted: adoption and matching keep A.
#[tokio::test]
async fn a_camera_an_imported_master_chose_is_not_deleted_before_adoption() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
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
    let done = fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    assert!(item(&done, "masters/master_dark_300s.fits").indexed);

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    refused_for_import(&error, chosen.id);
    assert!(library.catalog().camera(a.id).await.is_ok());
}

/// STO-IMP-FR-03: another folder now at an added folder's path is not the
/// folder the import approved, and selecting it again is refused.
#[tokio::test]
async fn a_replaced_added_folder_is_not_listed_again() {
    let fixture = Fixture::new().await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let added = fixture.temp.path().join("flats-elsewhere");
    flat(&added.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let shown = fixture
        .library
        .add_import_folder(preview.id, preview.revision, native(&added), CHECK)
        .await
        .unwrap();
    fs::rename(&added, fixture.temp.path().join("flats-old")).unwrap();
    flat(&added.join("flat_Ha_002.fits"), "Ha", "2026-04-12T21:10:00");
    let refused =
        fixture.library.add_import_folder(shown.id, shown.revision, native(&added), CHECK).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
}

// ── Review answers against the reference model (astro_plan-c3vln r7) ───────────
/// The r6 review, finding 1: "No flats" on an M31 Ha light, which is then
/// replaced at its path by an M42 OIII light of another night. Recheck shows
/// the replacement unanswered, and the catalog records no decline.
#[tokio::test]
async fn a_light_replaced_at_its_path_is_asked_again() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let path = fixture.card.join("lights/one.fits");
    light(&path, Some("M31"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    assert_eq!(kind_review(&answered.sessions[0], InputKind::Flat).choice, no);
    let before = answered.items[0].sha256.clone();

    light(&path, Some("M42"), "OIII", "2026-04-14T22:00:00");
    let rechecked = library.recheck_import(answered.id, answered.revision, CHECK).await.unwrap();
    assert_ne!(rechecked.items[0].sha256, before, "another file at the path");
    assert_eq!(rechecked.sessions[0].items, [seq], "the same item");
    assert_eq!(kind_review(&rechecked.sessions[0], InputKind::Flat).choice, None);
    assert!(rechecked.items[0].calibration_choice.is_empty(), "the answer is taken back");

    let done = fixture.run(&rechecked, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(kind_review(&done.sessions[0], InputKind::Flat).choice, None);
    assert_eq!(catalog_flats(&fixture).await, [(1, false)], "no decline in the catalog");
}

/// The r7 review, finding 1: Accept on a suggested incoming flat, which is
/// then replaced at its path by another exposure of the same night. Recheck
/// takes the Accept back, and the catalog never confirms bytes the user did
/// not review.
#[tokio::test]
async fn an_accepted_incoming_flat_replaced_at_its_path_is_asked_again() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let flat_path = card.join("flats/ha_flat_001.fits");
    flat(&flat_path, "Ha", "2026-04-09T21:00:00");
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let input = suggested_flat(&preview.sessions[0]);
    assert_eq!(input.input_id, None, "the premise: the import's own flat is suggested");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&input),
        )
        .await
        .unwrap();
    assert_eq!(kind_review(&accepted.sessions[0], InputKind::Flat).choice, accept);

    frame(
        &flat_path,
        &[
            ("IMAGETYP", "'FLAT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "3"),
            ("DATE-OBS", "'2026-04-09T21:05:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let rechecked = fixture.library.recheck_import(accepted.id, accepted.revision, CHECK).await;
    let rechecked = rechecked.unwrap();
    assert_eq!(kind_review(&rechecked.sessions[0], InputKind::Flat).choice, None);
    assert!(
        rechecked.items.iter().all(|item| item.calibration_choice.is_empty()),
        "the Accept is taken back"
    );

    let done = fixture.run(&rechecked, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        !matches!(calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the replaced flat was never reviewed: {:?}",
        calibration.flat
    );
}

/// The r7 review, finding 3: a light left out, then replaced at its path.
/// The replacement is held, never imported unasked, until the user answers
/// for it.
#[tokio::test]
async fn a_light_left_out_and_replaced_is_held_until_answered() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let path = fixture.card.join("lights/one.fits");
    light(&path, Some("M31"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.items[0].seq;
    let left = library.set_import_excluded(preview.id, preview.revision, seq, true).await.unwrap();
    assert_eq!(left.items[0].phase, ImportItemPhase::Excluded);

    light(&path, Some("M42"), "OIII", "2026-04-14T22:00:00");
    let rechecked = library.recheck_import(left.id, left.revision, CHECK).await.unwrap();
    assert_eq!(rechecked.items[0].phase, ImportItemPhase::Blocked);
    assert_eq!(rechecked.items[0].block, Some(ImportBlock::ChangedSinceLeftOut));
    assert!(rechecked.sessions.is_empty(), "the replacement joins no session");

    let again = library.set_import_excluded(left.id, rechecked.revision, seq, true).await.unwrap();
    assert_eq!(again.items[0].phase, ImportItemPhase::Excluded, "left out as it is now");
    let taken = library.set_import_excluded(left.id, again.revision, seq, false).await.unwrap();
    assert_eq!(taken.items[0].phase, ImportItemPhase::Ready, "taken in as it is now");
}

/// The r8 review, finding 1: "No flats" answered from a read whose sessions
/// the Settings then put back as the last revision recorded them. The
/// answer was for the three lights the user saw, and reaches no fourth.
#[tokio::test]
async fn an_answer_from_a_read_reaches_only_the_lights_it_showed() {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let wide = FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() };
    save_margins(library, wide).await;
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [4], "the premise: one four-light session");

    save_margins(library, FramingMargins::default()).await;
    let read = library.import_operation(preview.id).await.unwrap();
    let mut shown = sizes(&read.sessions);
    shown.sort_unstable();
    assert_eq!(shown, [1, 3], "the read shows the sessions of now");
    save_margins(library, wide).await;

    let three = read.sessions.iter().find(|session| session.items.len() == 3).unwrap();
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(
            read.id,
            read.revision,
            three.items[0],
            InputKind::Flat,
            no,
            None,
        )
        .await;
    let answered = answered.map(|view| view.revision);
    assert!(matches!(answered, Err(LibraryError::Conflict { .. })), "{answered:?}");

    let current = library.import_operation(preview.id).await.unwrap();
    assert_eq!(sizes(&current.sessions), [4]);
    let done = fixture.run(&current, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(4, false)], "no flats declined for four");
}

/// The r8 review, finding 2: a Target chosen from a review shown before
/// another matching Target was saved is refused; the review shows both.
#[tokio::test]
async fn a_target_chosen_from_a_review_before_another_target_was_saved_conflicts() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let near = saved_target_north(library, "Zeta Near", 1.0).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    saved_target_north(library, "Alpha Far", 4.0).await;

    let chosen =
        library.choose_import_target(preview.id, preview.revision, seq, Some(near.id)).await;
    let chosen = chosen.map(|view| view.revision);
    assert!(matches!(chosen, Err(LibraryError::Conflict { .. })), "{chosen:?}");
    let current = library.import_operation(preview.id).await.unwrap();
    assert!(current.revision > preview.revision);
    assert!(current.items.iter().all(|item| item.target_choice.is_none()), "nothing recorded");
    let chosen = library.choose_import_target(current.id, current.revision, seq, Some(near.id));
    let chosen = chosen.await.unwrap();
    assert_eq!(chosen.sessions[0].target.as_ref().map(|target| target.id), Some(near.id));
}

/// The r8 review, finding 3: a light left out, then the same bytes renamed
/// over it from another file. The new file is held until answered.
#[cfg(unix)]
#[tokio::test]
async fn a_light_left_out_and_relinked_with_the_same_bytes_is_held() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let path = fixture.card.join("lights/one.fits");
    light(&path, Some("M31"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.items[0].seq;
    let left = library.set_import_excluded(preview.id, preview.revision, seq, true).await.unwrap();
    assert_eq!(left.items[0].phase, ImportItemPhase::Excluded);

    relink(&path);
    let rechecked = library.recheck_import(left.id, left.revision, CHECK).await.unwrap();
    assert_eq!(rechecked.items[0].sha256, left.items[0].sha256, "the premise: same bytes");
    assert_eq!(rechecked.items[0].phase, ImportItemPhase::Blocked);
    assert_eq!(rechecked.items[0].block, Some(ImportBlock::ChangedSinceLeftOut));
    let again = library.set_import_excluded(left.id, rechecked.revision, seq, true).await.unwrap();
    assert_eq!(again.items[0].phase, ImportItemPhase::Excluded, "left out as it is now");
}

/// The r9 probe: an "Also use for" tick from a review shown before the
/// library session it is offered to gained a light is refused; the tick
/// would reach a light the review never showed.
#[tokio::test]
async fn a_repin_tick_from_a_review_before_its_session_gained_a_light_conflicts() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let library = &fixture.library;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    let done = fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();

    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let set = &second.receiving[0];
    let offered: Vec<Uuid> = set.also_use_for.iter().map(|receiver| receiver.session_id).collect();
    assert_eq!(offered, [session_id], "the premise: the session is offered");

    let landed = fixture.destination(item(&done, "ha_001.fits"));
    light(&landed.with_file_name("ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    index_captures(&fixture).await;
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the premise: one session");
    assert_eq!((sessions[0].id, sessions[0].asset_ids.len()), (session_id, 2), "it gained one");

    let ticked = library
        .choose_import_repin(second.id, second.revision, set.items[0], session_id, true)
        .await
        .map(|view| view.revision);
    assert!(matches!(ticked, Err(LibraryError::Conflict { .. })), "{ticked:?}");
    let current = library.import_operation(second.id).await.unwrap();
    assert!(current.items.iter().all(|item| item.repin_opt_ins.is_empty()), "nothing recorded");
}

/// The r9 review's repro: Settings change between the preview's one read
/// of its inputs and its response (a catalog trigger switches 10′ to 5′ when
/// the preview row is inserted). The response shows what its revision
/// recorded, four lights, never the 3+1 of the new Settings; "No flats"
/// answered from it after 10′ is restored reaches the four it showed.
#[tokio::test]
async fn a_preview_response_shows_what_its_revision_recorded() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let wide = FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() };
    save_margins(library, FramingMargins::default()).await;
    let db = fixture.temp.path().join("catalog.sqlite");
    let mut conn =
        sqlx::SqliteConnection::connect(&format!("sqlite://{}", db.display())).await.unwrap();
    let narrow: String = sqlx::query_scalar("SELECT settings FROM workflow_settings")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    save_margins(library, wide).await;
    let quoted = narrow.replace('\'', "''");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER switch_margins AFTER INSERT ON import_operations BEGIN \
         UPDATE workflow_settings SET settings = '{quoted}'; END"
    )))
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [4], "the response is the revision's view");
    save_margins(library, wide).await;
    let no = Some(ImportCalibrationChoice::No);
    let seq = preview.sessions[0].items[0];
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let done = fixture.run(&answered, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, [(4, true)], "declined for the four it showed");
}

// One test per kind, so the harness runs the 28 cells side by side.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_frame_type() {
    matrix_kind(Kind::FrameType).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_leave_out() {
    matrix_kind(Kind::LeaveOut).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_merge() {
    matrix_kind(Kind::Merge).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_camera() {
    matrix_kind(Kind::Camera).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_target() {
    matrix_kind(Kind::Target).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_calibration() {
    matrix_kind(Kind::Calibration).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_repin() {
    matrix_kind(Kind::Repin).await;
}

#[tokio::test]
async fn phases_frame_type() {
    Box::pin(phase_cells(Kind::FrameType)).await;
}

#[tokio::test]
async fn phases_leave_out() {
    Box::pin(phase_cells(Kind::LeaveOut)).await;
}

#[tokio::test]
async fn phases_merge() {
    Box::pin(phase_cells(Kind::Merge)).await;
}

#[tokio::test]
async fn phases_camera() {
    Box::pin(phase_cells(Kind::Camera)).await;
}

#[tokio::test]
async fn phases_target() {
    Box::pin(phase_cells(Kind::Target)).await;
}

#[tokio::test]
async fn phases_calibration() {
    Box::pin(phase_cells(Kind::Calibration)).await;
}

#[tokio::test]
async fn phases_repin() {
    Box::pin(phase_cells(Kind::Repin)).await;
}

#[test]
fn the_matrix_covers_every_decision_kind() {
    let covered = [
        ImportDecisionKind::FrameType,
        ImportDecisionKind::LeaveOut,
        ImportDecisionKind::Merge,
        ImportDecisionKind::Camera,
        ImportDecisionKind::Target,
        ImportDecisionKind::Calibration { input: InputKind::Flat },
        ImportDecisionKind::Repin { session_id: Uuid::nil() },
    ];
    let kinds: Vec<String> =
        covered.iter().map(|kind| format!("{:?}", matrix_kind_of(kind))).collect();
    let all: Vec<String> = KINDS.iter().map(|kind| format!("{kind:?}")).collect();
    assert_eq!(kinds, all);
}
//
// The model (slot-c3vln-r7.md) is written from the specs alone: a session
// answer binds to the session's lights as reviewed (each light and the
// revision of its content), a Target choice also to the saved Targets it was
// made with. An import revision (an answer, a Recheck, Start's Conflict)
// takes back every answer that no longer binds; a Settings or Target change
// outside the import is read at the next view and refused at Start. The
// sequences below run the code and the model side by side.

/// The review cases each r1-r6 finding turned on, and the r6 one exactly: a
/// light replaced at its path after "No flats" is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn model_named_sequences() {
    let named = vec![
        vec![Step::NoFlats(0), Step::Replace(0)],
        vec![Step::NoFlats(3), Step::Replace(0)],
        vec![Step::Margins(true), Step::NoFlats(0), Step::Replace(2)],
        vec![Step::NoFlats(0), Step::Margins(false)],
        vec![Step::Margins(true), Step::NoFlats(3), Step::Margins(false), Step::Margins(true)],
        vec![Step::Unclassified(0), Step::SaveTarget],
        vec![Step::NoFlats(0), Step::Add],
        vec![Step::NoFlats(3), Step::Remove],
        vec![Step::NoFlats(0), Step::Margins(false), Step::Replace(2)],
        // r7 finding 2: "No flats" from the 3-light review after Settings
        // widened it to 4 lights, before and after a read.
        vec![Step::MarginsUnread(false), Step::NoFlats(0)],
        vec![Step::Margins(false), Step::NoFlats(0)],
        // r7 finding 3: a light left out, then replaced at its path.
        vec![Step::LeaveOut(2), Step::Replace(2)],
        vec![Step::NoFlats(0), Step::LeaveOut(3), Step::Margins(false)],
        vec![Step::Margins(true), Step::NoFlats(3), Step::LeaveOut(2), Step::Replace(2)],
        // r8 finding 1: a read shows 2′ sessions, the Settings go back to
        // the 10′ the last revision recorded, and "No flats" answers the
        // read: it reaches none of the lights it did not show.
        vec![
            Step::Margins(false),
            Step::NoFlats(3),
            Step::Margins(true),
            Step::MarginsUnread(false),
            Step::NoFlats(0),
        ],
        // r8 finding 2: a Target choice from a review the saved Targets
        // moved under.
        vec![Step::SaveTargetUnread, Step::Unclassified(0)],
        vec![Step::Unclassified(0), Step::SaveTargetUnread],
        // r8 finding 3: the same bytes renamed over a light from another
        // file.
        vec![Step::LeaveOut(2), Step::Relink(2)],
        vec![Step::Margins(false), Step::NoFlats(0), Step::Relink(2)],
    ];
    check_all(named).await;
}

// PR-justified: the import model must agree with the catalog on a fixed sample of depth 3 and 4 sequences; nightly is too late for a diverging transition.
/// A fixed sample of the depth-3 and depth-4 sequences.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn model_sampled_sequences() {
    // 30 of the 69,632 sequences of depth 3 and 4 under PV_EXHAUSTIVE, 8 otherwise.
    let (stride, count) = if support::exhaustive() { (2399, 30) } else { (8999, 8) };
    assert_eq!(check_all(sampled(stride, 11)).await, count);
}

/// Every depth-3 sequence and every 21st of depth 4. Long: `cargo test --
/// --ignored model_every_sequence`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "long: about 5,800 sequences"]
async fn model_every_sequence() {
    let mut all = sequences(3);
    all.extend(sequences(4).into_iter().step_by(21));
    check_all(all).await;
}

/// p7qxg: an ordinary scan keeps the camera an import chose for a frame even
/// after the file was rewritten with its size, mtime and file id restored; a
/// content-verify scan reads the new bytes, so the answer no longer holds.
#[cfg(unix)]
#[tokio::test]
async fn a_content_verify_scan_drops_the_import_camera_of_a_stat_preserving_rewrite() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let done = fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let landed = fixture.destination(item(&done, "darks/dark_1.fits"));
    assert_eq!(raw_set_cameras(library).await, [a.id], "the import's answer holds");

    let modified = fs::metadata(&landed).unwrap().modified().unwrap();
    let mut bytes = fs::read(&landed).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    fs::write(&landed, &bytes).unwrap();
    fs::OpenOptions::new().write(true).open(&landed).unwrap().set_modified(modified).unwrap();
    let calibration = fixture.calibration_id.unwrap();

    scan_support::scan_to_end(library, calibration).await;
    assert_eq!(raw_set_cameras(library).await, [a.id], "stats alone keep the stale answer");
    scan_support::verify_to_end(library, calibration).await;
    assert_eq!(raw_set_cameras(library).await, Vec::<Uuid>::new(), "the rewritten bytes lose it");
}

/// r7 F1 and F2 (PR #2428 r8): every item write is a patch over the stored
/// row. Use Settings and its Undo keep a column this build doesn't name on
/// every item, and a Copy import's progress keeps a `detail` member it
/// doesn't know, byte for byte.
#[tokio::test]
async fn item_writes_keep_extra_columns_and_unknown_detail() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    // A newer build's column, added before any statement reads the table.
    {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query("ALTER TABLE import_items ADD COLUMN future TEXT")
            .execute(&mut conn)
            .await
            .unwrap();
    }
    let preview = fixture.preview().await;
    let op = library
        .choose_import_location(
            preview.id,
            preview.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    let op = library
        .set_import_split_limits(preview.id, op.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query(
            "UPDATE import_items SET future = '{\"v\": 1.2300e2}', \
             detail = substr(detail, 1, length(detail) - 1) || ',\"future\":  1.70e1}' \
             WHERE op_id = ?1",
        )
        .bind(preview.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = || {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query_as::<_, (Option<String>, String)>(
                "SELECT future, detail FROM import_items WHERE op_id = ?1 ORDER BY seq",
            )
            .bind(preview.id.to_string())
            .fetch_all(&mut conn)
            .await
            .unwrap()
        }
    };
    let kept = |rows: &[(Option<String>, String)]| {
        !rows.is_empty()
            && rows.iter().all(|(future, detail)| {
                future.as_deref() == Some("{\"v\": 1.2300e2}")
                    && detail.contains(",\"future\":  1.70e1}")
            })
    };
    let seeded = rows().await;
    assert!(kept(&seeded), "{seeded:?}");

    let token = library.use_settings_split(preview.id, op.revision).await.unwrap().unwrap();
    let after = rows().await;
    assert!(kept(&after), "Use Settings kept every extra column: {after:?}");
    library.undo(&token).await.unwrap();
    assert_eq!(rows().await, seeded, "its Undo wrote every row back exactly");

    let op = library.import_operation(preview.id).await.unwrap();
    let trash = fixture.trash();
    let done = fixture.run(&op, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let settled = rows().await;
    assert!(kept(&settled), "Copy progress kept the unknown detail: {settled:?}");
}

/// Red-team r5 M1 (CAL-FR-06): an Import only previewed and a Copy only
/// reviewed handled nothing, so a scanned master no import ever wrote is
/// still adopted, with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_previewed_import_or_reviewed_copy_leaves_a_scanned_master_adoptable() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    two_cameras(&library).await;
    let keywords = [
        ("IMAGETYP", "'Master Dark'"),
        ("NCOMBINE", "20"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-10-14T12:00:00'"),
        ("INSTRUME", CAMERA),
    ];
    let scanned = fixture.calibration.join("found/master_dark_300s.fits");
    frame(&scanned, &keywords);
    fs::create_dir_all(fixture.card.join("masters")).unwrap();
    let card = fixture.card.join("masters/master_dark_300s.fits");
    fs::copy(&scanned, &card).unwrap();
    fixture.preview().await;
    // Of the same bytes at another file: a reviewed Copy of F itself would
    // wait (state model row 2).
    let reviewed = transfer_draft(&library, &card, &fixture.calibration, "ext/x.fits").await;
    library
        .catalog()
        .record_storage_operation(StorageOperationKind::Copy, &reviewed)
        .await
        .unwrap();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        fixture.calibration_id.unwrap(),
        |path| path.contains("found/"),
        "adopted/found.fits",
    ))
    .await
    .expect("the master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
}
