// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// CAL-AC-03: confirming a flat suggestion whose optical-train criterion is
/// unknown on session A changes neither the flats' evidence nor session B,
/// which still shows the criterion as unknown.
#[tokio::test]
async fn confirming_a_suggestion_changes_neither_the_flats_evidence_nor_another_session() {
    const SHORT: [&str; 2] = ["2026-10-01/Ha_180s_001.fits", "2026-10-01/Ha_180s_002.fits"];
    let world = world(false).await;
    // Flats with no TELESCOP or FOCALLEN: the optical train is unknown.
    world
        .ingest(
            true,
            &changed(calibration(), |m| {
                m.telescope = None;
                m.focal_length_mm = None;
            }),
        )
        .await;
    let mut all = lights();
    all.extend(frames(&SHORT, "LIGHT", Some("Ha"), 180.0, "2026-10-01"));
    world.ingest(false, &all).await;
    world.library.match_pending_calibration().await.unwrap();
    let a = world.light().await.id;
    let b = session_of(&world, SHORT[0]).await.id;
    assert_ne!(a, b);
    let flats = world.raw_set(FLATS[0]).await;
    let catalog = world.catalog();
    let seen_a =
        catalog.session_calibration(a, InventoryProbe::default()).await.unwrap().calibration;
    let seen_b =
        catalog.session_calibration(b, InventoryProbe::default()).await.unwrap().calibration;
    for seen in [&seen_a, &seen_b] {
        assert_eq!(suggested(&seen.flat), Some(flats), "the lights' rig is not confirmed");
        assert!(unknown(&seen.flat).contains(&CriterionId::OpticalTrain), "{:#?}", seen.flat);
    }
    let evidence = || async {
        let inputs = world.library.calibration_inputs(&InputQuery::default()).await.unwrap();
        let row = inputs.into_iter().find(|row| row.input.input() == Some(flats)).unwrap();
        serde_json::to_value(row).unwrap()
    };
    let before = evidence().await;

    let confirmed = catalog
        .confirm_calibration(a, InputKind::Flat, seen_a.generation, InventoryProbe::default())
        .await
        .unwrap();
    assert_eq!(pinned(&confirmed.flat), Some((flats, PinOrigin::Confirmed)));
    assert_eq!(evidence().await, before, "the flats' evidence is unchanged");
    let after_b =
        catalog.session_calibration(b, InventoryProbe::default()).await.unwrap().calibration;
    assert_eq!(after_b.flat, seen_b.flat, "session B still shows the criterion as unknown");
    assert_eq!(after_b.generation, seen_b.generation, "session B is not touched");
}

/// CAL-AC-14: a flat shot on another optical train is not offered on the
/// session path; the lights' own train's flat is still found beside it.
#[tokio::test]
async fn another_optical_trains_flat_is_not_offered() {
    const OTHER: [&str; 2] =
        ["flats/2026-09-30/Other_Ha_001.fits", "flats/2026-09-30/Other_Ha_002.fits"];
    let world = world(false).await;
    world.ingest(false, &lights()).await;
    let other = changed(frames(&OTHER, "FLAT", Some("Ha"), 2.0, "2026-09-30"), |m| {
        m.telescope = Some("Other 80".into());
        m.focal_length_mm = Some(400.0);
    });
    world.ingest(true, &other).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        world.status().await.calibration.flat,
        PinState::Unresolved,
        "only the other train's flat exists"
    );

    let mut both = other;
    both.extend(frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01"));
    world.ingest(true, &both).await;
    world.library.match_pending_calibration().await.unwrap();
    let own = world.raw_set(FLATS[0]).await;
    assert_eq!(
        pinned(&world.status().await.calibration.flat),
        Some((own, PinOrigin::Automatic)),
        "the lights' own train is pinned, never the other"
    );
}

/// CAL-AC-31: intake splits one night at 10 and 95 degrees (production
/// grouping). Flats at 10 degrees pin on the first session and are not
/// offered to the second.
#[tokio::test]
async fn flats_at_ten_degrees_pin_on_the_first_split_and_are_not_offered_to_the_second() {
    const AT_95: [&str; 2] = ["2026-10-01/Ha_95_001.fits", "2026-10-01/Ha_95_002.fits"];
    let margins = FramingMargins::default();
    let world = world(false).await;
    let flats = frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01");
    world.ingest_with(true, &flats, Intake(&margins)).await;
    // Pointing is what lets intake split lights by framing.
    let pointed = |m: &mut CaptureMetadata| {
        m.ra_deg = Some(314.7);
        m.dec_deg = Some(44.3);
    };
    let mut all = changed(lights(), pointed);
    all.extend(changed(frames(&AT_95, "LIGHT", Some("Ha"), 300.0, "2026-10-01"), |m| {
        pointed(m);
        m.mechanical_rotation_deg = Some(95.0);
    }));
    world.ingest_with(false, &all, Intake(&margins)).await;
    let first = session_of(&world, LIGHTS[0]).await;
    let second = session_of(&world, AT_95[0]).await;
    assert_ne!(first.id, second.id, "intake split the night by rotation");
    assert_eq!(session_of(&world, LIGHTS[1]).await.id, first.id);
    assert_eq!(session_of(&world, AT_95[1]).await.id, second.id);
    world
        .catalog()
        .confirm_equipment(&[expected_session(&first), expected_session(&second)], world.rig.id)
        .await
        .unwrap();
    world.library.match_pending_calibration().await.unwrap();

    let flats = world.raw_set(FLATS[0]).await;
    let catalog = world.catalog();
    let first = catalog
        .session_calibration(first.id, InventoryProbe::default())
        .await
        .unwrap()
        .calibration
        .flat;
    let second = catalog
        .session_calibration(second.id, InventoryProbe::default())
        .await
        .unwrap()
        .calibration
        .flat;
    assert_eq!(pinned(&first), Some((flats, PinOrigin::Automatic)));
    assert_eq!(second, PinState::Unresolved, "95 degrees from the flats' 10");
}

/// CAL-FR-22: a reassignment replaces the No a camera's Don't use darks
/// settled, and says so with its own origin.
#[tokio::test]
async fn reassign_replaces_a_camera_default_no() {
    let world = world(true).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let status = world.status().await.calibration;
    assert_eq!(status.dark, PinState::Declined { origin: DeclineOrigin::CameraDefault });

    let dark = world.raw_set(DARKS[0]).await;
    let reassigned = world
        .library
        .reassign_calibration(
            world.light().await.id,
            InputKind::Dark,
            dark,
            status.generation,
            None,
        )
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((dark, PinOrigin::Reassigned)));
    assert_eq!(world.status().await.calibration.dark, reassigned.dark);
}

/// A rematch never overrides a reassigned pin. Bias stays unresolved, so a
/// closer dark arriving later does match this light again.
#[tokio::test]
async fn a_rematch_never_overrides_a_reassigned_pin() {
    let world = world(false).await;
    let mut all = frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01");
    all.extend(frames(&DARKS, "DARK", None, 300.0, "2026-09-20"));
    all.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &all).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    let light = world.light().await.id;
    assert_eq!(world.library.match_pending_calibration().await.unwrap(), [light]);
    let matched = world.status().await.calibration;
    assert_eq!(matched.bias, PinState::Unresolved, "no bias yet");
    let farther = world.raw_set(FARTHER_DARKS[0]).await;
    let reassigned = world
        .library
        .reassign_calibration(light, InputKind::Dark, farther, matched.generation, None)
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((farther, PinOrigin::Reassigned)));

    all.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &all).await;
    assert_eq!(
        world.library.match_pending_calibration().await.unwrap(),
        [light],
        "the closer dark matched this light again"
    );
    let dark = world.status().await.calibration.dark;
    assert_eq!(pinned(&dark), Some((farther, PinOrigin::Reassigned)), "the user's choice stays");
    assert_eq!(dark, reassigned.dark, "its target is unchanged");
}

/// CAL-AC-32: a saved flat rotation limit of 4° is what the next ingestion
/// matches with. Flats 4.5° away, offered under the 5° default, are not
/// offered; flats 3.5° away still are, with a warning.
#[tokio::test]
async fn the_next_ingestion_matches_flats_with_the_saved_rotation_limit() {
    const TURNED: [&str; 2] = ["2026-10-01/Ha_180s_001.fits", "2026-10-01/Ha_180s_002.fits"];
    let world = world(false).await;
    let catalog = world.catalog();
    let (settings, revision) = catalog.workflow_settings().await.unwrap();
    assert_eq!(settings.flats.offered_within_deg, 5.0, "the default");
    let saved = WorkflowSettings {
        flats: FlatRules { offered_within_deg: 4.0, ..settings.flats },
        ..settings
    };
    catalog.save_workflow_settings(revision, &saved).await.unwrap();
    assert_eq!(catalog.workflow_settings().await.unwrap().0.flats.offered_within_deg, 4.0);

    world.ingest(true, &calibration()).await;
    let mut all = changed(lights(), |m| m.mechanical_rotation_deg = Some(14.5));
    all.extend(changed(frames(&TURNED, "LIGHT", Some("Ha"), 180.0, "2026-10-01"), |m| {
        m.mechanical_rotation_deg = Some(13.5);
    }));
    world.ingest(false, &all).await;
    let far = session_of(&world, LIGHTS[0]).await;
    let near = session_of(&world, TURNED[0]).await;
    catalog
        .confirm_equipment(&[expected_session(&far), expected_session(&near)], world.rig.id)
        .await
        .unwrap();
    world.library.match_pending_calibration().await.unwrap();

    let flats = world.raw_set(FLATS[0]).await;
    let far = catalog
        .session_calibration(far.id, InventoryProbe::default())
        .await
        .unwrap()
        .calibration
        .flat;
    let near = catalog
        .session_calibration(near.id, InventoryProbe::default())
        .await
        .unwrap()
        .calibration
        .flat;
    assert_eq!(far, PinState::Unresolved, "4.5° is past the saved 4° limit");
    assert_eq!(suggested(&near), Some(flats), "3.5° is within it, with a warning");
}

/// CAL-AC-04: a detected master flat that was never adopted is never pinned
/// or suggested; raw flats arriving beside it are what the session takes.
#[tokio::test]
async fn a_detected_master_that_is_not_adopted_is_never_pinned_or_suggested() {
    const MASTER: &str = "masters/2026-10-01/masterFlat_Ha.fits";
    let world = world(false).await;
    let mut master = frames(&[MASTER], "MASTER FLAT", Some("Ha"), 2.0, "2026-10-01");
    master[0].1.stack_count = Some(30);
    world.ingest(true, &master).await;
    let inputs = world.library.calibration_inputs(&InputQuery::default()).await.unwrap();
    let candidate = world.asset(true, MASTER).await.id;
    let row = inputs.iter().find(|row| row.member_assets.contains(&candidate)).unwrap();
    assert_eq!(row.form, InputForm::Candidate, "detected, not adopted");
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    // The Project's own unadopted Processing offer (CAL-FR-06): a generated
    // Ha master flat of the same night, left offered.
    let target = world
        .catalog()
        .save_target(
            &TargetCandidate {
                id: Uuid::new_v4(),
                designation: "NGC 7000".into(),
                aliases: Vec::new(),
                common_name: None,
                object_type: "nebula".into(),
                coordinates: None,
                provenance: Provenance::User,
                provider_id: None,
                angular_size: None,
                catalogues: Vec::new(),
            },
            None,
        )
        .await
        .unwrap();
    let project = world
        .catalog()
        .create_project(&ProjectInput {
            name: "NGC 7000".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
            rig_ids: vec![world.rig.id],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let classification = Classification {
        kind: InputKind::Flat,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(30),
            detector: "test".into(),
        }),
    };
    let offer = world
        .catalog()
        .offer_processing_master(
            project.id,
            &NativePath::from_path(Path::new("WBPP/master/masterFlat_Ha.xisf")),
            &"cd".repeat(32),
            &classification,
            Some("2026-10-01"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(offer.state, MasterOfferState::Offered);
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(world.status().await.calibration.flat, PinState::Unresolved, "never offered");
    assert_eq!(
        world.catalog().processing_master_offers(project.id).await.unwrap(),
        [offer],
        "the offer is still unadopted"
    );

    let mut both = master;
    both.extend(frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01"));
    world.ingest(true, &both).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        pinned(&world.status().await.calibration.flat),
        Some((world.raw_set(FLATS[0]).await, PinOrigin::Automatic)),
        "the raw flats, never the candidate"
    );
}

/// CAL-FR-14, CAL-AC-16, CAL-FR-16 (astro-plan-1dhpb): Add version on a master
/// flat lists both dated versions with no Latest and moves no pin; a session
/// ingested later pins the version closest to it; a dark takes versions too;
/// a master of another kind, channel, optical train or temperature is
/// refused; Hide and Restore act on every version.
#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn adding_a_dated_version_moves_no_pin_and_hide_takes_the_whole_master() {
    const EARLY: &str = "2026-10-03/Ha_001.fits";
    const LATE: &str = "2026-10-06/Ha_001.fits";

    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let raw_pin = world.status().await.calibration.flat;

    let mut v1_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-02");
    v1_meta.stack_count = Some(30);
    let mut v2_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-06");
    v2_meta.stack_count = Some(30);
    let mut oiii_meta = meta("FLAT", Some("OIII"), 2.0, "2026-10-06");
    oiii_meta.stack_count = Some(30);
    let mut other_train = meta("FLAT", Some("Ha"), 2.0, "2026-10-06");
    other_train.stack_count = Some(30);
    other_train.focal_length_mm = Some(500.0);
    let dark_meta = |temperature: f64, day: &str| {
        let mut dark = meta("DARK", None, 300.0, &format!("2026-{day}"));
        dark.stack_count = Some(30);
        dark.set_temperature_c = Some(temperature);
        dark
    };
    let ids = Box::pin(adopt_masters(
        &world,
        &[
            ("stacks/v1/MasterFlat_Ha.fits", "masters/v1/MasterFlat_Ha.fits", v1_meta),
            ("stacks/v2/MasterFlat_Ha.fits", "masters/v2/MasterFlat_Ha.fits", v2_meta),
            ("stacks/v3/MasterFlat_OIII.fits", "masters/v3/MasterFlat_OIII.fits", oiii_meta),
            ("stacks/v4/MasterFlat_Ha.fits", "masters/v4/MasterFlat_Ha.fits", other_train),
            ("stacks/d1/MasterDark.fits", "masters/d1/MasterDark.fits", dark_meta(-10.0, "09-20")),
            ("stacks/d2/MasterDark.fits", "masters/d2/MasterDark.fits", dark_meta(-10.0, "10-05")),
            ("stacks/d3/MasterDark.fits", "masters/d3/MasterDark.fits", dark_meta(-5.0, "10-05")),
        ],
    ))
    .await;
    let (v1, v2, oiii, train) = (ids[0], ids[1], ids[2], ids[3]);
    let (d1, d2, warm) = (ids[4], ids[5], ids[6]);

    let darks = world.library.add_master_version(d1, d2).await.unwrap();
    let darks: Vec<_> = darks.iter().map(|version| version.id).collect();
    assert_eq!(darks, [d1, d2], "a dark master takes a dated version too");
    let refused = world.library.add_master_version(d1, warm).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::MasterRefused { message, .. } if message.contains("temperature")),
        "a dark of another set temperature is a new master: {refused:?}"
    );

    let mut early_lights = lights();
    early_lights.push((EARLY.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-03")));
    world.ingest(false, &early_lights).await;
    let early = confirmed_session(&world, EARLY).await;
    world.library.match_pending_calibration().await.unwrap();
    let early_flat = || world.flat_of(early.id);
    assert_eq!(pinned_master(&early_flat().await), Some(v1), "3 Oct takes the 2 Oct master");
    let early_pin = early_flat().await;

    let versions = world.library.add_master_version(v1, v2).await.unwrap();
    let v1_ref = InputRef::Master { master_id: v1, revision: versions[0].revision };
    let listed: Vec<_> = versions.iter().map(|version| (version.id, version.version_of)).collect();
    assert_eq!(listed, [(v1, None), (v2, Some(v1))], "both dated versions, in capture order");
    assert_eq!(
        world.library.master_versions(v2).await.unwrap(),
        versions,
        "a version lists the record it belongs to"
    );
    assert_eq!(early_flat().await, early_pin, "adding a version moves no pin");
    assert_eq!(world.status().await.calibration.flat, raw_pin, "nor the raw-flat pin");

    let mut late_lights = early_lights.clone();
    late_lights.push((LATE.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-06")));
    world.ingest(false, &late_lights).await;
    let late = confirmed_session(&world, LATE).await;
    world.library.match_pending_calibration().await.unwrap();
    let late_flat = world.flat_of(late.id).await;
    assert_eq!(pinned_master(&late_flat), Some(v2), "6 Oct takes the version of 6 Oct");
    assert_eq!(early_flat().await, early_pin, "the earlier session keeps v1");

    for (master, version, reason) in [
        (v1, oiii, "filter"),
        (v1, train, "optical train"),
        (v1, warm, "kind"),
        (v1, v2, "already belongs"),
        (v2, oiii, "is a version of"),
        (v1, v1, "itself"),
    ] {
        let refused = world.library.add_master_version(master, version).await.unwrap_err();
        assert!(
            matches!(&refused, LibraryError::MasterRefused { message, .. } if message.contains(reason)),
            "{master} + {version}: {refused:?}"
        );
    }

    let preview = world.catalog().calibration_input_use(&v1_ref).await.unwrap();
    assert_eq!(
        preview.sessions.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        [early.id, late.id].into_iter().collect(),
        "the confirmation for v1 lists the pin on v2 that Hide releases"
    );
    let released = world.library.hide_master(v2).await.unwrap();
    assert_eq!(
        released.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        [early.id, late.id].into_iter().collect(),
        "Hide on a version hides the whole master and releases both sessions"
    );
    let hidden: Vec<_> =
        world.library.master_versions(v1).await.unwrap().iter().map(|v| v.hidden).collect();
    assert_eq!(hidden, [true, true], "every version is hidden");
    world.library.restore_master(v1).await.unwrap();
    let hidden: Vec<_> =
        world.library.master_versions(v1).await.unwrap().iter().map(|v| v.hidden).collect();
    assert_eq!(hidden, [false, false], "Restore brings every version back");
    assert_eq!(pinned_master(&early_flat().await), Some(v1), "3 Oct matches v1 again");

    assert_eq!(pinned_master(&world.flat_of(late.id).await), Some(v2), "6 Oct takes v2 again");
    hide_names_a_project_on_another_version(&world, &v1_ref, v2).await;
}

/// CAL-FR-14, LIB-FR-26 (astro-plan-1dhpb review): Add version refuses
/// settings neither master records (gain on darks, the optical train on
/// flats) and two masters whose camera model names several cameras.
#[cfg(unix)]
#[tokio::test]
async fn a_version_needs_known_settings_and_one_camera() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    let stacked = |kind: &str, filter: Option<&str>, exposure: f64, night: &str| {
        let mut master = meta(kind, filter, exposure, night);
        master.stack_count = Some(30);
        master
    };
    let no_gain =
        |night: &str| CaptureMetadata { gain: None, ..stacked("DARK", None, 300.0, night) };
    let no_train = |night: &str| CaptureMetadata {
        telescope: None,
        focal_length_mm: None,
        ..stacked("FLAT", Some("Ha"), 2.0, night)
    };
    let ids = Box::pin(adopt_masters(
        &world,
        &[
            ("stacks/g1/MasterDark.fits", "masters/g1/MasterDark.fits", no_gain("2026-09-20")),
            ("stacks/g2/MasterDark.fits", "masters/g2/MasterDark.fits", no_gain("2026-10-05")),
            ("stacks/t1/MasterFlat.fits", "masters/t1/MasterFlat.fits", no_train("2026-09-20")),
            ("stacks/t2/MasterFlat.fits", "masters/t2/MasterFlat.fits", no_train("2026-10-05")),
            (
                "stacks/c1/MasterDark.fits",
                "masters/c1/MasterDark.fits",
                stacked("DARK", None, 300.0, "2026-09-20"),
            ),
            (
                "stacks/c2/MasterDark.fits",
                "masters/c2/MasterDark.fits",
                stacked("DARK", None, 300.0, "2026-10-05"),
            ),
        ],
    ))
    .await;
    for (master, version, reason) in [(ids[0], ids[1], "gain"), (ids[2], ids[3], "optical train")] {
        let refused = world.library.add_master_version(master, version).await.unwrap_err();
        assert!(
            matches!(&refused, LibraryError::MasterRefused { message, .. } if message.contains(reason)),
            "a missing {reason} is unknown, not a match: {refused:?}"
        );
    }

    // A second rig camera of the same model: neither master names its camera.
    let twin = Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM".into(),
        alias: Some("Second rig".into()),
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let mut first = world.catalog().cameras().await.unwrap().remove(0);
    first.alias = Some("First rig".into());
    world.catalog().save_cameras(&[first, twin]).await.unwrap();
    let refused = world.library.add_master_version(ids[4], ids[5]).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::MasterRefused { message, .. } if message.contains("several cameras")),
        "two cameras of one model are not one master: {refused:?}"
    );
}

/// CAL-AC-20: a master with several version files, pinned only on sessions no
/// Project holds, is reviewed (each file with identity and SHA-256, and the
/// sessions) and confirmed: every file is in the OS Trash, the master is
/// gone and its sessions need calibration again.
#[cfg(unix)]
#[tokio::test]
async fn moving_a_whole_master_to_the_trash_releases_its_sessions() {
    let (world, v1, v2, early, late) = trash_world().await;
    let trash = BinTrash::new(world.db.parent().unwrap(), None);
    let review = world.library.calibration_trash_master_review(v2, trash.clone()).await.unwrap();
    assert_eq!(review.master_id, v1, "a version reviews the whole master");
    let files: Vec<_> = review.files.iter().map(|file| file.master_id).collect();
    assert_eq!(files, [v1, v2]);
    assert!(review.files.iter().all(|file| file.sha256.len() == 64 && file.size_bytes > 0));
    assert_eq!(
        review.sessions.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        [early.id, late.id].into_iter().collect(),
    );
    assert!(master_file(&world, "v1").exists(), "the review moves nothing");

    let report =
        world.library.calibration_trash_master(v2, &review.digest, trash.clone()).await.unwrap();
    assert_eq!(report.moved.len(), 2);
    assert!(report.remaining.is_empty());
    assert!(!master_file(&world, "v1").exists() && !master_file(&world, "v2").exists());
    assert_eq!(trash.moved.lock().unwrap().len(), 2);
    assert!(matches!(
        world.library.master_versions(v1).await.unwrap_err(),
        LibraryError::NotFound(_)
    ));
    for session in [early.id, late.id] {
        assert_eq!(pinned_master(&world.flat_of(session).await), None, "needs calibration again");
    }
}

/// CAL-AC-20: a Project that uses any version refuses the whole master and is
/// named, at review and at commit; nothing moves.
#[cfg(unix)]
#[tokio::test]
async fn moving_a_master_a_project_uses_is_refused_naming_the_project() {
    use sqlx::Connection as _;
    let (world, v1, v2, _, _) = trash_world().await;
    let trash = BinTrash::new(world.db.parent().unwrap(), None);
    let review = world.library.calibration_trash_master_review(v1, trash.clone()).await.unwrap();

    let project = Uuid::new_v4();
    let snapshot = serde_json::json!({
        "projectId": project,
        "appliedGeneration": null,
        "sessions": [{ "flat": { "masterId": v2 } }],
    });
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at) \
         VALUES (?1, 'Late Ha', 1, '2026-10-20', '2026-10-20')",
    )
    .bind(project.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
         VALUES (?1, NULL, ?2, '2026-10-20')",
    )
    .bind(project.to_string())
    .bind(snapshot.to_string())
    .execute(&mut conn)
    .await
    .unwrap();

    let refused = world.library.calibration_trash_master_review(v1, trash.clone()).await;
    assert!(
        matches!(&refused, Err(LibraryError::MasterRefused { refusal, .. })
            if refusal.projects == ["Late Ha"]),
        "{refused:?}"
    );
    let refused = world.library.calibration_trash_master(v1, &review.digest, trash.clone()).await;
    assert!(matches!(&refused, Err(LibraryError::MasterRefused { .. })), "{refused:?}");
    assert!(master_file(&world, "v1").exists() && master_file(&world, "v2").exists());
    assert!(trash.moved.lock().unwrap().is_empty());
}

/// D19: a file that changed after the review refuses the commit with nothing
/// moved, and the master stays.
#[cfg(unix)]
#[tokio::test]
async fn a_master_file_changed_after_the_review_moves_nothing() {
    let (world, v1, _, _, _) = trash_world().await;
    let trash = BinTrash::new(world.db.parent().unwrap(), None);
    let review = world.library.calibration_trash_master_review(v1, trash.clone()).await.unwrap();
    let path = master_file(&world, "v2");
    let size = std::fs::metadata(&path).unwrap().len();
    std::fs::write(&path, vec![b'x'; usize::try_from(size).unwrap()]).unwrap();

    let refused = world.library.calibration_trash_master(v1, &review.digest, trash.clone()).await;
    assert!(matches!(&refused, Err(LibraryError::IdentityConflict(_))), "{refused:?}");
    assert!(master_file(&world, "v1").exists() && path.exists());
    assert!(trash.moved.lock().unwrap().is_empty());
    assert_eq!(world.library.master_versions(v1).await.unwrap().len(), 2);
}

/// A file the OS Trash refuses stays with its record and its pins; the files
/// that moved lose theirs, and the report names the one that remains.
#[cfg(unix)]
#[tokio::test]
async fn a_partial_trash_failure_keeps_the_record_and_the_pins_of_the_file_left() {
    let (world, v1, v2, early, late) = trash_world().await;
    let trash = BinTrash::new(world.db.parent().unwrap(), Some("/v1/"));
    let review = world.library.calibration_trash_master_review(v1, trash.clone()).await.unwrap();
    let report = world.library.calibration_trash_master(v1, &review.digest, trash).await.unwrap();
    assert_eq!(report.moved.len(), 1);
    let remaining: Vec<_> = report.remaining.iter().map(|file| file.master_id).collect();
    assert_eq!(remaining, [v1]);
    assert!(master_file(&world, "v1").exists() && !master_file(&world, "v2").exists());
    let versions: Vec<_> =
        world.library.master_versions(v1).await.unwrap().iter().map(|v| v.id).collect();
    assert_eq!(versions, [v1], "v2 is gone, the record stays");
    assert!(matches!(
        world.library.master_versions(v2).await.unwrap_err(),
        LibraryError::NotFound(_)
    ));
    assert_eq!(pinned_master(&world.flat_of(early.id).await), Some(v1), "its pin stays");
    assert_ne!(pinned_master(&world.flat_of(late.id).await), Some(v2), "the moved file's pin goes");
}

/// Two dark versions captured the same day hours apart: the one closer in
/// time to the lights pins; before capture time reached the ranker they tied
/// on the date and only suggested (CAL-FR-21).
#[tokio::test]
async fn two_darks_on_the_lights_day_pin_the_one_closer_in_time() {
    let world = world(false).await;
    let pair = |set: &str, date_obs: &str| -> Vec<(String, CaptureMetadata)> {
        (1..=2)
            .map(|n| {
                (
                    format!("darks/same-day/{set}/Dark_300s_00{n}.fits"),
                    meta_at("DARK", "2026-10-01", date_obs),
                )
            })
            .collect()
    };
    let mut darks = pair("am", "2026-10-01T02:00:00");
    darks.extend(pair("pm", "2026-10-01T18:00:00"));
    world.ingest(true, &darks).await;
    let lights: Vec<_> = LIGHTS
        .iter()
        .map(|path| ((*path).to_owned(), meta_at("LIGHT", "2026-10-01", "2026-10-01T20:00:00")))
        .collect();
    world.ingest(false, &lights).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let evening = world.raw_set("darks/same-day/pm/Dark_300s_001.fits").await;
    let dark = world.status().await.calibration.dark;
    assert_eq!(pinned(&dark).map(|(input, _)| input), Some(evening), "{dark:#?}");
}
