// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Membership ───────────────────────────────────────────────────────────────
/// PRJ-FR-08, VSEL-FR-15, D16, D19: a Ready, settled session joins whole,
/// at its admission basis, with every live capture and each copy's decision
/// revision and observation; its Usable frames are included.
#[tokio::test]
async fn a_ready_settled_session_joins_whole_with_every_capture_and_copy() {
    let world = world().await;
    let session = world.admissible(HA[0]).await;
    let before = desired(&world).await;

    let after = add(&world, &[session.id]).await.unwrap();

    assert_eq!(after.revision, before.revision + 1, "one edit, one revision");
    let admission = world.catalog().session_admission(session.id).await.unwrap();
    let [member] = after.sessions.as_slice() else { panic!("{after:#?}") };
    assert_eq!(
        (member.session_id, member.grouping_revision, member.calibration_generation),
        (session.id, admission.intake.grouping_revision, admission.calibration.generation),
        "the session is held at the basis it was admitted on"
    );
    assert_eq!(member.placement, SessionPlacement::FramingUnknown, "its lights record no pointing");
    let [group] = after.groups.as_slice() else { panic!("{after:#?}") };
    assert_eq!(
        (group.name.as_str(), group.origin, group.rig_id, group.panel),
        ("RedCat 51", GroupOrigin::Framing, world.rig, false),
        "the rig's first group takes the rig's name"
    );
    assert_eq!(member.group_id, group.id);
    let assets = world.catalog().session(session.id).await.unwrap().assets;
    assert_eq!(after.captures.len(), assets.len(), "every frame of the session, none of another");
    for asset in &assets {
        let capture =
            after.captures.iter().find(|capture| capture.capture_key == asset.id).unwrap();
        assert_eq!(capture.session_id, session.id);
        assert_eq!(capture.inclusion, CaptureInclusion::Included { basis: InclusionBasis::Usable });
        assert_eq!(
            capture.copies,
            vec![CopyBasis {
                asset_id: asset.id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint.clone(),
            }]
        );
    }
}

/// PRJ-FR-08/09, LIB-FR-23, D-W113: an add requires Ready and settled
/// calibration, but changed or missing pins remain settled and do not remove
/// a session the Project already holds.
#[tokio::test]
async fn a_settled_drifted_pin_can_join_and_does_not_remove_a_held_session() {
    let world = world().await;
    let ready = world.admissible(HA[0]).await;
    let before = desired(&world).await;

    let unreviewed = world.session_of(&world.captures, OIII[0]).await;
    let error = add(&world, &[ready.id, unreviewed.id]).await.unwrap_err();
    assert!(refusal(&error).contains("needs its review finished"), "{error}");
    assert_eq!(desired(&world).await, before, "the Ready session did not join alone either");

    let oiii = world.admissible(OIII[0]).await;
    world.pin(oiii.id, "flat", &PinState::Unresolved).await;
    let error = add(&world, &[oiii.id]).await.unwrap_err();
    assert!(refusal(&error).contains("calibration is not settled: choose its flat"), "{error}");

    world.pin(oiii.id, "flat", &world.raw_set(OIII_FLATS[0], "2026-10-13").await).await;
    let flat = world.session_of(&world.calibration, OIII_FLATS[0]).await;
    world
        .sql(
            "UPDATE assets SET availability = 'missing' WHERE id IN \
             (SELECT asset_id FROM session_members WHERE session_id = ?1)",
            &[&flat.id.to_string()],
        )
        .await;
    let admission = world.catalog().session_admission(oiii.id).await.unwrap();
    assert!(admission.blockers.is_empty(), "a missing pinned file is settled for membership");
    let added = add(&world, &[oiii.id]).await.unwrap();
    assert_eq!(added.sessions.len(), 1);
    assert_eq!(added.sessions[0].session_id, oiii.id);
    assert!(added.revision > before.revision);

    add(&world, &[ready.id]).await.unwrap();
    let error = add(&world, &[ready.id]).await.unwrap_err();
    assert!(refusal(&error).contains("already in project"), "{error}");
    let still_held = desired(&world).await;
    let mut actual: Vec<Uuid> =
        still_held.sessions.iter().map(|member| member.session_id).collect();
    actual.sort_unstable();
    let mut expected = vec![ready.id, oiii.id];
    expected.sort_unstable();
    assert_eq!(actual, expected, "both the existing and drifted sessions stay held");
}

/// LIB-FR-17, PRJ-FR-08, PRJ-FR-19: a session row's Add to Project and Create
/// Project place the session as Add sessions does and hold it through
/// admission: only a session whose calibration is settled joins, and a
/// refusal writes nothing.
#[tokio::test]
async fn a_session_rows_add_and_create_hold_the_session_through_admission() {
    let world = world().await;
    let before = desired(&world).await;
    let oiii = world.admissible(OIII[0]).await;
    world.pin(oiii.id, "flat", &PinState::Unresolved).await;
    let preview = world.catalog().preview_project_addition(oiii.id, world.project).await.unwrap();
    let error = world
        .library
        .add_session_to_project(
            &row(&oiii),
            world.project,
            before.revision,
            preview.target_id,
            preview.adds_subject,
        )
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("calibration is not settled: choose its flat"), "{error}");
    let mut input = world.catalog().project_prefill(oiii.id).await.unwrap();
    input.name = "NGC 7000 OIII".into();
    let target = input.subjects[0].target_id;
    let error =
        world.library.create_project_from_session(&input, target, &row(&oiii)).await.unwrap_err();
    assert!(refusal(&error).contains("calibration is not settled: choose its flat"), "{error}");
    assert_eq!(desired(&world).await, before, "no refusal wrote anything");
    let projects = world.catalog().list_projects(&ProjectQuery::default()).await.unwrap();
    assert_eq!(projects.len(), 1, "no Project was created");

    let ha = world.admissible(HA[0]).await;
    let preview = world.catalog().preview_project_addition(ha.id, world.project).await.unwrap();
    let added = world
        .library
        .add_session_to_project(
            &row(&ha),
            world.project,
            before.revision,
            preview.target_id,
            preview.adds_subject,
        )
        .await;
    assert_eq!(added.unwrap().project.revision, before.revision + 1, "one Project revision");
    let after = desired(&world).await;
    let ([member], [group]) = (after.sessions.as_slice(), after.groups.as_slice()) else {
        panic!("{after:#?}")
    };
    assert_eq!((member.session_id, member.group_id), (ha.id, group.id));
    assert_eq!(group.name.as_str(), "RedCat 51", "placed as Add sessions places it");

    let gain = world.admissible(HA_GAIN_0).await;
    let mut input = world.catalog().project_prefill(gain.id).await.unwrap();
    input.name = "NGC 7000 gain 0".into();
    let target = input.subjects[0].target_id;
    let project =
        world.library.create_project_from_session(&input, target, &row(&gain)).await.unwrap();
    assert_eq!(project.revision, 1, "created holding the session");
    let created = world.catalog().project_desired(project.id).await.unwrap();
    let ([member], [group]) = (created.sessions.as_slice(), created.groups.as_slice()) else {
        panic!("{created:#?}")
    };
    assert_eq!((member.session_id, member.group_id), (gain.id, group.id));
    assert_eq!((group.name.as_str(), group.rig_id), ("RedCat 51", world.rig));
}

/// D08, D-W105: an add checks the basis the user saw and the Project
/// revision; either being stale is a conflict and writes nothing.
#[tokio::test]
async fn a_stale_basis_or_revision_is_a_conflict() {
    let world = world().await;
    let session = world.admissible(HA[0]).await;
    let before = desired(&world).await;
    let admission = world.catalog().session_admission(session.id).await.unwrap();
    let stale = AdmissionBasis {
        grouping_revision: admission.intake.grouping_revision,
        calibration_generation: admission.calibration.generation - 1,
    };
    let adds = [SessionToAdd {
        session_id: session.id,
        expected: Some(stale),
        decision_revision: world
            .catalog()
            .session(session.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world
            .library
            .catalog()
            .session_current_target(session.id)
            .await
            .unwrap()
            .unwrap(),
    }];
    let error =
        world.library.add_project_sessions(world.project, before.revision, &adds, None).await;
    assert!(matches!(error, Err(LibraryError::Conflict { .. })), "{error:?}");
    let adds = [SessionToAdd {
        session_id: session.id,
        expected: None,
        decision_revision: world
            .catalog()
            .session(session.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world
            .library
            .catalog()
            .session_current_target(session.id)
            .await
            .unwrap()
            .unwrap(),
    }];
    let error =
        world.library.add_project_sessions(world.project, before.revision - 1, &adds, None).await;
    assert!(matches!(error, Err(LibraryError::Conflict { .. })), "{error:?}");
    assert_eq!(desired(&world).await, before);
}

/// PRJ-FR-09, VSEL-FR-12, D-W45: a matching session is only suggested,
/// never added; a session that needs review is not suggested; and when the
/// Library regroups a held session, the Project keeps exactly the frames it
/// chose and shows the change as the Library's, never moving to the new
/// frames by itself.
#[tokio::test]
async fn nothing_joins_by_itself_and_a_regroup_never_rekeys_held_frames() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let held = add(&world, &[ha.id]).await.unwrap();
    let keys: Vec<Uuid> = held.captures.iter().map(|capture| capture.capture_key).collect();
    let oiii = world.admissible(OIII[0]).await;
    let new_night = world.session_of(&world.captures, HA_GAIN_0).await;

    let suggestions = world.catalog().project_suggestions(world.project).await.unwrap();
    let suggested: Vec<Uuid> = suggestions.iter().map(|suggestion| suggestion.session_id).collect();
    assert_eq!(suggested, vec![oiii.id], "the Ready match only, never the held or unreviewed one");
    assert!(suggestions[0].blockers.is_empty(), "it is settled, so it can be added");
    assert_ne!(new_night.id, oiii.id);
    assert_eq!(desired(&world).await, held, "a suggestion is never added by itself");

    world.apply().await;
    let root = world.captures.path.to_path_buf().unwrap();
    let mut frames = lights();
    frames.push((
        "2026-10-12/Light_003.fits".into(),
        meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12"),
    ));
    scan(&world.library, &world.captures, &root, &frames).await;
    let grown = world.asset_at(&world.captures, "2026-10-12/Light_003.fits").await;

    let after = desired(&world).await;
    assert_eq!(after.sessions, held.sessions, "the Project still holds the session it chose");
    let after_keys: Vec<Uuid> = after.captures.iter().map(|capture| capture.capture_key).collect();
    assert_eq!(after_keys, keys, "exactly the frames it chose");
    assert!(
        after
            .captures
            .iter()
            .all(|capture| capture.copies.iter().all(|copy| copy.asset_id != grown.id)),
        "the new frame joined no Project"
    );
    let pending = world.catalog().project_pending_changes(world.project).await.unwrap();
    let change = pending
        .iter()
        .find(|change| match change {
            PendingChange::SessionNotReady { session_id, .. }
            | PendingChange::SessionRegrouped { session_id, .. } => *session_id == ha.id,
            _ => false,
        })
        .unwrap_or_else(|| panic!("the regroup shows on the Project: {pending:#?}"));
    assert_eq!(change.source(), ChangeSource::Library);
    assert!(!change.discardable());
    assert!(
        pending.iter().all(|change| change.source() == ChangeSource::Library),
        "the Project itself changed nothing: {pending:#?}"
    );

    // An add takes exactly the sessions the user chose, never the Ready
    // suggestion beside them.
    let gain = world.admissible(HA_GAIN_0).await;
    let chosen = add(&world, &[gain.id]).await.unwrap();
    assert!(chosen.sessions.iter().any(|member| member.session_id == gain.id));
    assert!(
        chosen.sessions.iter().all(|member| member.session_id != oiii.id),
        "the suggestion did not join by itself"
    );
}

/// PRJ-FR-27, PRJ-FR-31, D-W107: sessions group by rig, optics and framing
/// with the intake limits (centre within 5′ whatever the field, rotation
/// within 5°; CF2, owner 2026-10-20), anchors compared non-transitively; a
/// session without pointing joins its rig's group flagged Framing unknown;
/// new groups take the rig's name, then "<Rig> · Framing N".
#[test]
fn sessions_group_by_rig_optics_and_framing_without_chaining() {
    let redcat = (Uuid::from_u128(1), "RedCat");
    let esprit = (Uuid::from_u128(2), "Esprit 100");
    let sessions = [
        to_place(10, redcat, optics(250.0), Some(evidence(100.0, Some(10.0), None))),
        // 3.4′ from the anchor and 3° turned: the same framing, though 5 %
        // of the 3.6° field's diagonal would have been 10.8′.
        to_place(11, redcat, optics(250.0), Some(evidence(100.08, Some(13.0), None))),
        // 6.9′ from the anchor, 3.4′ from the session before: no chain.
        to_place(12, redcat, optics(250.0), Some(evidence(100.16, Some(10.0), None))),
        // Same centre, ROTATANG 8° apart: another framing.
        to_place(13, redcat, optics(250.0), Some(evidence(100.0, Some(18.0), None))),
        // No pointing: the rig's first group of these optics.
        to_place(14, redcat, optics(250.0), None),
        // New optics on the same rig: a new group.
        to_place(15, redcat, optics(400.0), Some(evidence(100.0, Some(10.0), None))),
        // Another rig.
        to_place(16, esprit, optics(250.0), Some(evidence(100.0, Some(10.0), None))),
    ];
    let margins = FramingMargins::default();
    let plan = place_sessions(&[], &sessions, &margins).unwrap();
    let names: Vec<&str> = plan.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(
        names,
        ["RedCat", "RedCat · Framing 2", "RedCat · Framing 3", "RedCat · Framing 4", "Esprit 100"]
    );
    let group_of = |n: u128| {
        let add = plan.adds.iter().find(|add| add.session_id == Uuid::from_u128(n)).unwrap();
        let name = plan.groups.iter().find(|group| group.id == add.group_id).unwrap();
        (name.name.as_str(), add.placement)
    };
    assert_eq!(group_of(10), ("RedCat", SessionPlacement::Framing));
    assert_eq!(group_of(11), ("RedCat", SessionPlacement::Framing));
    assert_eq!(group_of(12), ("RedCat · Framing 2", SessionPlacement::Framing));
    assert_eq!(group_of(13), ("RedCat · Framing 3", SessionPlacement::Framing));
    assert_eq!(group_of(14), ("RedCat", SessionPlacement::FramingUnknown));
    assert_eq!(group_of(15), ("RedCat · Framing 4", SessionPlacement::Framing));
    assert_eq!(group_of(16), ("Esprit 100", SessionPlacement::Framing));
    assert!(plan.groups.iter().all(|group| group.origin == GroupOrigin::Framing));

    // With only the sky angle known, 180° apart is the same framing; a
    // meridian flip leaves ROTATANG alone, so ROTATANG 180° apart is not.
    let flipped = [
        to_place(20, redcat, optics(250.0), Some(evidence(50.0, None, Some(30.0)))),
        to_place(21, redcat, optics(250.0), Some(evidence(50.0, None, Some(210.0)))),
        to_place(22, esprit, optics(250.0), Some(evidence(50.0, Some(30.0), None))),
        to_place(23, esprit, optics(250.0), Some(evidence(50.0, Some(210.0), None))),
    ];
    let plan = place_sessions(&[], &flipped, &margins).unwrap();
    let names: Vec<&str> = plan.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["RedCat", "Esprit 100", "Esprit 100 · Framing 2"]);
}

/// PRJ-FR-31, PV-PRJ-SC-07: within the 5′ and 5° limits, two sessions share a
/// group only when their fields cover each other by the Settings coverage;
/// no group mixes rigs, and a swapped telescope of the same focal length is
/// the same optics.
#[test]
fn sessions_group_by_the_coverage_setting() {
    let redcat = (Uuid::from_u128(1), "RedCat");
    let esprit = (Uuid::from_u128(2), "Esprit 100");
    // A 25′ square field: a 4.9′ northward shift covers 80 %, 1.25′ covers 95 %.
    let small = |shift_arcmin: f64| FramingEvidence {
        ra_deg: 100.0,
        dec_deg: 44.3 + shift_arcmin / 60.0,
        rotator_deg: None,
        sky_angle_deg: Some(0.0),
        field: Some(FieldOfView { width_deg: 25.0 / 60.0, height_deg: 25.0 / 60.0 }),
    };
    let pair = |shift: f64| {
        [
            to_place(10, redcat, optics(250.0), Some(small(0.0))),
            to_place(11, redcat, optics(250.0), Some(small(shift))),
        ]
    };
    let groups = |sessions: &[SessionToPlace], margins: &FramingMargins| {
        place_sessions(&[], sessions, margins).unwrap().groups.len()
    };
    let coverage = |min_overlap_percent: f64| FramingMargins {
        min_overlap_percent,
        ..FramingMargins::default()
    };

    assert_eq!(groups(&pair(4.9), &coverage(90.0)), 2, "80 % is under 90 %");
    assert_eq!(groups(&pair(1.25), &coverage(90.0)), 1, "95 % is over 90 %");
    assert_eq!(groups(&pair(4.9), &coverage(70.0)), 1, "a 70 % setting merges the 80 % pair");
    assert_eq!(groups(&pair(1.25), &coverage(97.0)), 2, "a 97 % setting splits the 95 % pair");

    // Without a sky angle nothing is measured: coverage is unknown and never
    // joins, whatever the shift, with ROTATANG or without.
    let unoriented = |shift: f64| FramingEvidence {
        sky_angle_deg: None,
        rotator_deg: Some(12.4),
        ..small(shift)
    };
    let pair_unoriented = |shift: f64| {
        [
            to_place(12, redcat, optics(250.0), Some(unoriented(0.0))),
            to_place(13, redcat, optics(250.0), Some(unoriented(shift))),
        ]
    };
    assert_eq!(groups(&pair_unoriented(4.9), &coverage(90.0)), 2, "not measured");
    assert_eq!(groups(&pair_unoriented(1.25), &coverage(90.0)), 2, "not measured");
    let unrotated = |shift: f64| FramingEvidence { rotator_deg: None, ..unoriented(shift) };
    let sessions = [
        to_place(24, redcat, optics(250.0), Some(unrotated(0.0))),
        to_place(25, redcat, optics(250.0), Some(unrotated(0.0))),
    ];
    assert_eq!(groups(&sessions, &coverage(90.0)), 2, "one centre, rotation unknown");

    // Fields that cannot overlap at any orientation never join: two 0.6′
    // squares 1.2′ apart, one rotation.
    let tiny = |shift_arcmin: f64| FramingEvidence {
        dec_deg: 44.3 + shift_arcmin / 60.0,
        rotator_deg: Some(12.4),
        sky_angle_deg: None,
        field: Some(FieldOfView { width_deg: 0.6 / 60.0, height_deg: 0.6 / 60.0 }),
        ..small(0.0)
    };
    let sessions = [
        to_place(20, redcat, optics(250.0), Some(tiny(0.0))),
        to_place(21, redcat, optics(250.0), Some(tiny(1.2))),
    ];
    assert_eq!(groups(&sessions, &coverage(90.0)), 2, "no overlap at any orientation");

    // Coverage is measured on the rig's field, not the one the framing
    // recorded from its headers: a header reporting 3° would cover 98 % of
    // the 4.9′ shift, the rig's 25′ field covers 80 %.
    let header_field = |shift: f64| FramingEvidence {
        field: Some(FieldOfView { width_deg: 3.0, height_deg: 3.0 }),
        ..small(shift)
    };
    let rig_field = Some(FieldOfView { width_deg: 25.0 / 60.0, height_deg: 25.0 / 60.0 });
    let sessions = [
        SessionToPlace {
            field: rig_field,
            ..to_place(22, redcat, optics(250.0), Some(header_field(0.0)))
        },
        SessionToPlace {
            field: rig_field,
            ..to_place(23, redcat, optics(250.0), Some(header_field(4.9)))
        },
    ];
    assert_eq!(groups(&sessions, &coverage(90.0)), 2, "the rig's field decides");

    // A session without pointing stays "Framing unknown" in its rig's group.
    let sessions = [
        to_place(14, redcat, optics(250.0), Some(small(0.0))),
        to_place(15, redcat, optics(250.0), None),
    ];
    let plan = place_sessions(&[], &sessions, &coverage(90.0)).unwrap();
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(plan.adds[1].placement, SessionPlacement::FramingUnknown);

    // Rigs never mix, whatever the coverage.
    let sessions = [
        to_place(16, redcat, optics(250.0), Some(small(0.0))),
        to_place(17, esprit, optics(250.0), Some(small(0.0))),
    ];
    let plan = place_sessions(&[], &sessions, &coverage(1.0)).unwrap();
    assert_ne!(plan.adds[0].group_id, plan.adds[1].group_id);

    // Camera, reducer or focal length starts a group; the telescope does not.
    let telescope = |id: u128| {
        OpticsSignature::new(None, Some(Uuid::from_u128(id)), Some(250.0), None).unwrap()
    };
    let sessions = [
        to_place(18, redcat, telescope(1), Some(small(0.0))),
        to_place(19, redcat, telescope(2), Some(small(0.0))),
    ];
    assert_eq!(groups(&sessions, &coverage(90.0)), 1);
}

/// PRJ-FR-31, PLAN-EQ-FR-05: a rig's field comes from its camera's sensor at
/// the telescope's focal length times the reducer's factor, and is unknown
/// when any of them is.
#[test]
fn the_rig_field_is_the_sensor_at_the_effective_focal_length() {
    let camera = Camera {
        id: Uuid::from_u128(5),
        model: "ASI2600MM".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        revision: 0,
    };
    let reducer = Reducer { id: Uuid::from_u128(6), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let plain = OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap();
    let stepped_down =
        OpticsSignature::new(Some(camera.id), None, Some(250.0), Some(reducer.id)).unwrap();

    let bare = rig_field_of_view(&plain, Some(&camera), None).unwrap();
    let wide = rig_field_of_view(&stepped_down, Some(&camera), Some(&reducer)).unwrap();
    let at_200 = rig_field_of_view(
        &OpticsSignature::new(Some(camera.id), None, Some(200.0), None).unwrap(),
        Some(&camera),
        None,
    )
    .unwrap();
    assert!((wide.width_deg - at_200.width_deg).abs() < 1e-9, "250 mm x 0.8 is 200 mm");
    assert!(wide.width_deg > bare.width_deg, "a reducer widens the field");
    assert!(
        rig_field_of_view(&stepped_down, Some(&camera), None).is_none(),
        "a named reducer is needed"
    );
    assert!(rig_field_of_view(&plain, None, None).is_none(), "no camera, no field");
    let unsized_camera = Camera { sensor_width_px: None, ..camera };
    assert!(rig_field_of_view(&plain, Some(&unsized_camera), None).is_none());
}

/// VSEL-AC-17, PRJ-FR-31: a Project of two subjects on one rig and optics
/// keeps each subject's sessions in their own framing groups, with and
/// without pointing, whether the groups are planned in one add or already
/// held, and a group that holds nothing takes no session.
#[test]
fn each_subjects_sessions_get_their_own_framing_groups() {
    let redcat = (Uuid::from_u128(1), "RedCat");
    let ngc = Uuid::from_u128(0x6a);
    let m81 = Uuid::from_u128(0x81);
    let of = |n: u128, subject: Uuid, framing: Option<FramingEvidence>| SessionToPlace {
        target_id: subject,
        ..to_place(n, redcat, optics(250.0), framing)
    };
    let margins = FramingMargins::default();
    let group_of = |plan: &PlacementPlan, n: u128| {
        plan.adds.iter().find(|add| add.session_id == Uuid::from_u128(n)).unwrap().group_id
    };

    // Pointing: the same framing under two subjects is two groups.
    let pointed = [
        of(10, ngc, Some(evidence(100.0, Some(10.0), None))),
        of(11, m81, Some(evidence(100.0, Some(10.0), None))),
        of(12, ngc, Some(evidence(100.0, Some(10.0), None))),
    ];
    let plan = place_sessions(&[], &pointed, &margins).unwrap();
    assert_eq!(plan.groups.len(), 2);
    assert_ne!(group_of(&plan, 10), group_of(&plan, 11));
    assert_eq!(group_of(&plan, 10), group_of(&plan, 12), "a subject keeps its group");

    // No pointing: each subject's first group of these optics.
    let unpointed = [of(20, ngc, None), of(21, m81, None), of(22, m81, None)];
    let plan = place_sessions(&[], &unpointed, &margins).unwrap();
    assert_eq!(plan.groups.len(), 2);
    assert_ne!(group_of(&plan, 20), group_of(&plan, 21));
    assert_eq!(group_of(&plan, 21), group_of(&plan, 22));
    assert!(plan.adds.iter().all(|add| add.placement == SessionPlacement::FramingUnknown));

    // Groups the Project already holds, each with its subject.
    let first = place_sessions(
        &[],
        &[of(30, ngc, Some(evidence(100.0, Some(10.0), None))), of(31, m81, None)],
        &margins,
    )
    .unwrap();
    let held: Vec<ProjectGroup> = first
        .groups
        .iter()
        .zip([ngc, m81])
        .enumerate()
        .map(|(position, (new, subject))| ProjectGroup {
            id: new.id,
            rig_id: new.rig_id,
            name: new.name.clone(),
            panel: false,
            origin: new.origin,
            optics: new.optics.clone(),
            framing: new.framing,
            position: u32::try_from(position).unwrap(),
            subject_ids: vec![subject],
        })
        .collect();
    let later = [
        of(32, m81, Some(evidence(100.0, Some(10.0), None))),
        of(33, ngc, None),
        of(34, m81, None),
    ];
    let plan = place_sessions(&held, &later, &margins).unwrap();
    // M81's pointed session cannot join NGC's anchor; it gets a group of its
    // own, and the unpointed ones join their own subject's first group.
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(group_of(&plan, 33), held[0].id);
    assert_eq!(group_of(&plan, 34), held[1].id);
    assert_ne!(group_of(&plan, 32), held[0].id);

    // A group that holds nothing (its sessions removed, the removal pending)
    // takes no session, so a discard cannot leave two subjects in it.
    let empty = ProjectGroup { subject_ids: Vec::new(), ..held[0].clone() };
    let plan = place_sessions(
        std::slice::from_ref(&empty),
        &[of(40, m81, None), of(41, ngc, None)],
        &margins,
    )
    .unwrap();
    assert_ne!(group_of(&plan, 40), empty.id);
    assert_ne!(group_of(&plan, 41), empty.id);
    assert_ne!(group_of(&plan, 40), group_of(&plan, 41));
}

/// VSEL-AC-17, PRJ-FR-31: a group that holds no Target or several is never
/// chosen automatically, by a pointed or an unpointed session, whichever of
/// its Targets the session has; only a group of exactly the session's one
/// Target is reused.
#[test]
fn only_a_group_of_exactly_the_sessions_one_subject_is_reused() {
    let redcat = (Uuid::from_u128(1), "RedCat");
    let (ngc, m81) = (Uuid::from_u128(0x6a), Uuid::from_u128(0x81));
    let margins = FramingMargins::default();
    let anchor = || Some(evidence(100.0, Some(10.0), None));
    let of = |n: u128, subject: Uuid, framing: Option<FramingEvidence>| SessionToPlace {
        target_id: subject,
        ..to_place(n, redcat, optics(250.0), framing)
    };
    let held = |id: u128, subjects: &[Uuid]| ProjectGroup {
        id: Uuid::from_u128(id),
        rig_id: redcat.0,
        name: GroupName::new(&format!("Group {id}")).unwrap(),
        panel: false,
        origin: GroupOrigin::Framing,
        optics: optics(250.0),
        framing: Some(evidence(100.0, Some(10.0), None)),
        position: 0,
        subject_ids: subjects.to_vec(),
    };
    let joined = |groups: &[ProjectGroup], session: SessionToPlace| {
        let plan = place_sessions(groups, &[session], &margins).unwrap();
        let group_id = plan.adds[0].group_id;
        (groups.iter().any(|group| group.id == group_id), plan.groups.len())
    };

    // A mixed group, as a user's move or an older placement leaves it: both
    // of its Targets get a group of their own, pointed or not.
    let mixed = [held(100, &[ngc, m81])];
    for subject in [ngc, m81] {
        assert_eq!(joined(&mixed, of(1, subject, anchor())), (false, 1), "pointed {subject}");
        assert_eq!(joined(&mixed, of(2, subject, None)), (false, 1), "unpointed {subject}");
    }
    // Two new sessions of the two Targets share neither the mixed group nor
    // each other's.
    let plan = place_sessions(&mixed, &[of(3, ngc, None), of(4, m81, None)], &margins).unwrap();
    assert_eq!(plan.groups.len(), 2);
    assert!(plan.adds.iter().all(|add| add.group_id != mixed[0].id));
    assert_ne!(plan.adds[0].group_id, plan.adds[1].group_id);

    // A group that holds nothing takes nothing.
    let empty = [held(101, &[])];
    assert_eq!(joined(&empty, of(5, ngc, anchor())), (false, 1));
    assert_eq!(joined(&empty, of(6, ngc, None)), (false, 1));

    // A group of exactly the session's Target is reused; another's is not.
    let single = [held(102, &[ngc])];
    assert_eq!(joined(&single, of(7, ngc, anchor())), (true, 0));
    assert_eq!(joined(&single, of(8, ngc, None)), (true, 0));
    assert_eq!(joined(&single, of(9, m81, anchor())), (false, 1));

    // Subjects merged into one: groups that held the two now hold one Target
    // and both are reusable, the nearer first; the mixed group beside them
    // stays out.
    let merged = [held(103, &[ngc]), held(104, &[ngc]), held(105, &[ngc, m81])];
    let plan = place_sessions(&merged, &[of(10, ngc, anchor())], &margins).unwrap();
    assert_eq!(plan.groups.len(), 0);
    assert_eq!(plan.adds[0].group_id, merged[0].id, "the earlier group on a tie");
    let duplicated = [held(106, &[ngc, ngc])];
    assert_eq!(joined(&duplicated, of(11, ngc, None)), (true, 0), "one distinct Target");
}

/// D-W114, PRJ-FR-27/28: names that would share a folder are refused, a
/// one-group Project has no group folder, and several groups get GROUP_ or,
/// for a panel, only PANEL_ folders with hyphenated names.
#[test]
fn group_folders_are_distinct_hyphenated_and_only_with_several_groups() {
    let split = GroupName::new("RedCat 51 · 2").unwrap();
    let clash = GroupName::new("RedCat 51: 2").unwrap();
    let error = require_distinct_folders([&split, &clash]).unwrap_err();
    assert!(refusal(&error).contains("would share one folder"), "{error}");

    let group = |name: &str, panel: bool, position: u32| ProjectGroup {
        id: Uuid::from_u128(u128::from(position) + 1),
        rig_id: Uuid::from_u128(1),
        name: GroupName::new(name).unwrap(),
        panel,
        origin: GroupOrigin::Framing,
        optics: optics(250.0),
        framing: None,
        position,
        subject_ids: Vec::new(),
    };
    let mut project = empty_project();
    project.groups.push(group("Panel 1", true, 0));
    let keywords = GroupKeywords::default();
    assert_eq!(group_folders(&project, &keywords).unwrap(), vec![(Uuid::from_u128(1), None)]);
    project.groups.push(group("RedCat 51 · Framing 2", false, 1));
    let folders: Vec<Option<String>> =
        group_folders(&project, &keywords).unwrap().into_iter().map(|(_, f)| f).collect();
    assert_eq!(folders, [Some("PANEL_Panel-1".into()), Some("GROUP_RedCat-51-Framing-2".into())]);
}

/// PRJ-FR-29, D-W114: qualifying framing pairs appear as adjustable mosaic
/// suggestions in `ProjectInputs` and never become panels without user action.
#[tokio::test]
async fn project_inputs_offer_overlapping_framings_without_marking_panels() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let oiii = world.admissible(OIII[0]).await;
    frame(&world, ha.id, &framing_with_sky_angle(ha.asset_ids[0], 100.0, 10.0, 0.0)).await;
    frame(&world, oiii.id, &framing_with_sky_angle(oiii.asset_ids[0], 103.5, 10.0, 0.0)).await;

    let added = add(&world, &[ha.id, oiii.id]).await.unwrap();
    assert_eq!(added.groups.len(), 2);
    assert!(added.groups.iter().all(|group| !group.panel));
    let inputs = world.library.project_inputs(world.project).await.unwrap();
    assert_eq!(inputs.panel_offers.len(), 1);
    assert_eq!(
        (inputs.panel_offers[0].left_group_id, inputs.panel_offers[0].right_group_id),
        (added.groups[0].id, added.groups[1].id),
    );
    assert!(added.groups.iter().all(|group| !group.panel), "reading offers does not mark panels");

    let (mut settings, revision) = world.catalog().workflow_settings().await.unwrap();
    settings.framing.panel_overlap_percent = (20.0, 30.0);
    world.catalog().save_workflow_settings(revision, &settings).await.unwrap();
    assert!(
        world.library.project_inputs(world.project).await.unwrap().panel_offers.is_empty(),
        "the Settings range controls ProjectInputs offers",
    );
    assert!(desired(&world).await.groups.iter().all(|group| !group.panel));
}

#[tokio::test]
async fn a_mixed_group_a_move_made_is_not_reused_for_unpointed_sessions() {
    a_moved_in_mixed_group_is_not_reused(false).await;
}

#[tokio::test]
async fn a_mixed_group_a_move_made_is_not_reused_for_pointed_sessions() {
    a_moved_in_mixed_group_is_not_reused(true).await;
}

/// PRJ-FR-27/28/29/31: sessions with two framings form two named groups;
/// the user's split, rename, move, panel mark and keyword names hold, and a
/// later add only ever joins framing groups.
#[tokio::test]
async fn manual_groups_names_panels_and_keywords_hold() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let oiii = world.admissible(OIII[0]).await;
    let anchor = |session: &Session| session.asset_ids[0];
    frame(&world, ha.id, &framing_at(anchor(&ha), 314.0, 10.0)).await;
    frame(&world, oiii.id, &framing_with_sky_angle(anchor(&oiii), 316.5, 10.0, 37.0)).await;

    let added = add(&world, &[ha.id, oiii.id]).await.unwrap();
    let names: Vec<&str> = added.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["RedCat 51", "RedCat 51 · Framing 2"]);
    let (first, second) = (added.groups[0].id, added.groups[1].id);
    let inputs = world.library.project_inputs(world.project).await.unwrap();
    let folders: Vec<Option<&str>> =
        inputs.folders.iter().map(|folder| folder.folder.as_deref()).collect();
    assert_eq!(folders, [Some("GROUP_RedCat-51"), Some("GROUP_RedCat-51-Framing-2")]);

    let marked = world
        .library
        .set_project_group_panel(world.project, added.revision, second, true, None)
        .await
        .unwrap();
    let panel = marked.groups.iter().find(|group| group.id == second).unwrap();
    assert_eq!((panel.name.as_str(), panel.panel), ("Panel 1", true), "a mosaic panel's default");
    let mut settings = marked.settings.clone();
    settings.keywords = Some(GroupKeywords::new("SET", "TILE").unwrap());
    let keyed = world
        .library
        .set_project_view_settings(world.project, marked.revision, &settings)
        .await
        .unwrap();
    let inputs = world.library.project_inputs(world.project).await.unwrap();
    let folders: Vec<Option<&str>> =
        inputs.folders.iter().map(|folder| folder.folder.as_deref()).collect();
    assert_eq!(folders, [Some("SET_RedCat-51"), Some("TILE_Panel-1")], "the Project's keywords");
    assert_eq!(inputs.panels.len(), 1, "known panel framing has a map outline");
    assert_eq!(inputs.panels[0].group_id, second);
    assert_eq!(inputs.panels[0].corners.len(), 4);
    assert!((inputs.panels[0].sky_angle_deg - 37.0).abs() < 0.01);
    let split = world
        .library
        .split_project_group(world.project, keyed.revision, first, &[ha.id], None)
        .await
        .unwrap();
    let names: Vec<&str> = split.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["Panel 1", "RedCat 51 · 2"], "the emptied framing group went");
    let user = split.groups.iter().find(|group| group.name.as_str() == "RedCat 51 · 2").unwrap();
    assert_eq!(user.origin, GroupOrigin::User);
    let member = split.sessions.iter().find(|member| member.session_id == ha.id).unwrap();
    assert_eq!((member.group_id, member.placement), (user.id, SessionPlacement::User));

    let error = world
        .library
        .rename_project_group(world.project, split.revision, second, "RedCat 51: 2")
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("would share one folder"), "{error}");
    let renamed = world
        .library
        .rename_project_group(world.project, split.revision, user.id, "Ha night one")
        .await
        .unwrap();
    assert!(renamed.groups.iter().any(|group| group.name.as_str() == "Ha night one"));

    // A later session without pointing joins a framing group, never the
    // user's group.
    let gain = world.admissible(HA_GAIN_0).await;
    let later = add(&world, &[gain.id]).await.unwrap();
    let member = later.sessions.iter().find(|member| member.session_id == gain.id).unwrap();
    assert_eq!((member.group_id, member.placement), (second, SessionPlacement::FramingUnknown));
    let member = later.sessions.iter().find(|member| member.session_id == ha.id).unwrap();
    assert_eq!(member.group_id, user.id, "the user's move survives");

    let moved = world
        .catalog()
        .move_project_sessions(world.project, later.revision, &[gain.id], user.id)
        .await
        .unwrap();
    let member = moved.sessions.iter().find(|member| member.session_id == gain.id).unwrap();
    assert_eq!((member.group_id, member.placement), (user.id, SessionPlacement::User));
}

/// PRJ-FR-28, PREP-FR-06 (astro-plan-27zo7): the View step refuses a relative
/// processing location where the user chose it, naming it, and stores
/// nothing; an absolute one saves.
#[tokio::test]
async fn a_relative_processing_location_is_refused_and_an_absolute_one_saves() {
    let world = world().await;
    let before = desired(&world).await;
    let mut settings = before.settings.clone();
    settings.parent = Some(NativePath::from_path(std::path::Path::new("Work/Elsewhere")));
    let error = world
        .library
        .set_project_view_settings(world.project, before.revision, &settings)
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("processing location Work/Elsewhere"), "{error}");
    let after = desired(&world).await;
    assert_eq!(after.revision, before.revision, "a refusal commits no revision");
    assert_eq!(after.settings, before.settings, "and stores nothing");

    let elsewhere = world.temp.path().join("Elsewhere");
    settings.parent = Some(NativePath::from_path(&elsewhere));
    let saved = world
        .library
        .set_project_view_settings(world.project, before.revision, &settings)
        .await
        .unwrap();
    assert_eq!(saved.revision, before.revision + 1);
    assert_eq!(desired(&world).await.settings, settings, "the absolute location is stored");
}

/// PREP-FR-22, PREP-AC-42 (astro_plan-sgc7c): a parent inside, equal to or
/// containing a registered location, of either role, is refused at save
/// naming that location, and nothing is stored; a sibling folder saves.
#[tokio::test]
async fn a_processing_location_overlapping_a_registered_location_is_refused() {
    let world = world().await;
    let before = desired(&world).await;
    let captures = world.captures.path.to_path_buf().unwrap();
    let calibration = world.calibration.path.to_path_buf().unwrap();
    let overlapping = [
        (captures.join("Projects"), &world.captures.name),
        (captures.clone(), &world.captures.name),
        (captures.parent().unwrap().to_path_buf(), &world.captures.name),
        (calibration, &world.calibration.name),
    ];
    for (parent, named) in overlapping {
        let mut settings = before.settings.clone();
        settings.parent = Some(NativePath::from_path(&parent));
        let error = world
            .library
            .set_project_view_settings(world.project, before.revision, &settings)
            .await
            .unwrap_err();
        let LibraryError::InvalidField { field, message } = &error else {
            panic!("{}: expected a field refusal, got {error:?}", parent.display());
        };
        assert_eq!(field.as_str(), "parent");
        assert!(message.contains(named.as_str()), "{}: {message}", parent.display());
        assert_eq!(desired(&world).await.revision, before.revision, "nothing is stored");
    }
    let mut settings = before.settings.clone();
    settings.parent = Some(NativePath::from_path(&world.parent));
    world
        .library
        .set_project_view_settings(world.project, before.revision, &settings)
        .await
        .unwrap();
}

/// PREP-FR-22 (astro_plan-sgc7c): a `..` path, and a link to a registered
/// location, are judged by where they lead, not by their text.
#[tokio::test]
async fn a_dot_dot_path_or_a_link_into_a_registered_location_is_refused() {
    let world = world().await;
    let before = desired(&world).await;
    let captures = world.captures.path.to_path_buf().unwrap();
    let tries = vec![
        captures.join("Projects").join("..").join("Deeper"),
        captures.parent().unwrap().join("nowhere").join("..").join(captures.file_name().unwrap()),
    ];
    // Only unix adds the link, so the vec is `mut` only there.
    #[cfg(unix)]
    let tries = {
        let mut tries = tries;
        let link = world.temp.path().join("link-to-captures");
        std::os::unix::fs::symlink(&captures, &link).unwrap();
        tries.push(link);
        tries
    };
    for parent in tries {
        let mut settings = before.settings.clone();
        settings.parent = Some(NativePath::from_path(&parent));
        let result = world
            .library
            .set_project_view_settings(world.project, before.revision, &settings)
            .await;
        let error = result.expect_err(&parent.display().to_string());
        let LibraryError::InvalidField { message, .. } = &error else {
            panic!("{}: expected a field refusal, got {error:?}", parent.display());
        };
        assert!(message.contains(world.captures.name.as_str()), "{}: {message}", parent.display());
    }
    assert_eq!(desired(&world).await.revision, before.revision, "nothing is stored");
}

/// PREP-FR-22, PREP-AC-41 (astro_plan-3ctla): the parent saved for a Project
/// becomes the library's Project folder default; a refused save sets none; a
/// default that is gone, or that a registered location now overlaps, reads
/// unavailable and no other folder takes its place.
#[tokio::test]
async fn the_last_saved_parent_is_the_project_folder_default() {
    use platevault_core::{DefaultUnavailable, LocationRole, ProjectFolderDefault};
    let world = world().await;
    let library = &world.library;
    assert_eq!(library.project_folder_default().await.unwrap(), ProjectFolderDefault::NotSet);

    let before = desired(&world).await;
    let mut settings = before.settings.clone();
    settings.parent = Some(NativePath::from_path(&world.captures.path.to_path_buf().unwrap()));
    library.set_project_view_settings(world.project, before.revision, &settings).await.unwrap_err();
    assert_eq!(library.project_folder_default().await.unwrap(), ProjectFolderDefault::NotSet);

    let first = world.temp.path().join("First");
    let second = world.temp.path().join("Second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let mut revision = before.revision;
    for parent in [&first, &second] {
        settings.parent = Some(NativePath::from_path(parent));
        revision = library
            .set_project_view_settings(world.project, revision, &settings)
            .await
            .unwrap()
            .revision;
        let expected = ProjectFolderDefault::Available { parent: NativePath::from_path(parent) };
        assert_eq!(library.project_folder_default().await.unwrap(), expected, "the latest save");
    }

    let parent = NativePath::from_path(&second);
    library
        .register_location(parent.clone(), "Second".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(
        library.project_folder_default().await.unwrap(),
        ProjectFolderDefault::Unavailable {
            parent: parent.clone(),
            cause: DefaultUnavailable::Refused {
                refusal: platevault_core::ProjectFolderRefusal::OverlapsLocation {
                    location: "Second".into()
                }
            }
        }
    );
    std::fs::remove_dir(&second).unwrap();
    assert_eq!(
        library.project_folder_default().await.unwrap(),
        ProjectFolderDefault::Unavailable { parent, cause: DefaultUnavailable::Missing },
        "gone, and not replaced by the earlier folder"
    );
}

/// PREP-FR-22, PREP-FR-23 (astro_plan-i2ktc): the field reads the guard's
/// reason as a tag, a refused parent is never probed (the probe writes in
/// the folder), and an accepted one gets a recommendation with no file left.
#[tokio::test]
async fn the_picker_reads_the_guard_reason_and_probes_only_an_accepted_parent() {
    use platevault_core::{LinkChip, ProjectFolderRefusal};
    let world = world().await;
    let library = &world.library;
    let inside = NativePath::from_path(&world.captures.path.to_path_buf().unwrap());
    let refusal = library.project_parent_refusal(&inside).await.unwrap();
    assert!(matches!(refusal, Some(ProjectFolderRefusal::OverlapsLocation { .. })), "{refusal:?}");
    let captures = world.captures.path.to_path_buf().unwrap();
    let before = std::fs::read_dir(&captures).unwrap().count();
    let error = library.project_link_recommendation(None, &inside, false).await.unwrap_err();
    assert!(matches!(error, LibraryError::InvalidField { .. }), "{error:?}");
    assert_eq!(
        std::fs::read_dir(&captures).unwrap().count(),
        before,
        "a refused parent is not written to"
    );

    let ok = world.temp.path().join("Picked");
    std::fs::create_dir_all(&ok).unwrap();
    let ok = NativePath::from_path(&ok);
    assert_eq!(library.project_parent_refusal(&ok).await.unwrap(), None);
    let recommendation = library.project_link_recommendation(None, &ok, false).await.unwrap();
    assert_eq!(recommendation.chip, LinkChip::Ready);
    let left: Vec<_> = std::fs::read_dir(ok.to_path_buf().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "no probe left: {left:?}");
}

/// STO-IMP-FR-09, STO-IMP-AC-12 (astro_plan-fwlbz): a Project's own keywords
/// are refused at save, naming the field and WBPP, when WBPP would read one
/// in the other; MOSAIC-PANEL saves.
#[tokio::test]
async fn project_keywords_wbpp_would_misread_are_refused_naming_the_field() {
    let world = world().await;
    let before = desired(&world).await;
    let mut settings = before.settings.clone();
    settings.keywords = Some(
        serde_json::from_str(r#"{"group":"MOSAIC-PANEL","panel":"SET-MOSAIC-PANEL"}"#).unwrap(),
    );
    let error = world
        .library
        .set_project_view_settings(world.project, before.revision, &settings)
        .await
        .unwrap_err();
    assert_eq!(error.field().map(FieldPath::as_str), Some("keywords.panel"), "{error:?}");
    assert!(error.to_string().contains("WBPP"), "{error}");
    assert_eq!(desired(&world).await.revision, before.revision, "nothing is stored");

    // STO-IMP-AC-12: an underscore reaches the save and is named there.
    for (json, field) in [
        (r#"{"group":"GROUP","panel":"MOSAIC_PANEL"}"#, "keywords.panel"),
        (r#"{"group":"MOSAIC_PANEL","panel":"PANEL"}"#, "keywords.group"),
    ] {
        settings.keywords = Some(serde_json::from_str(json).unwrap());
        let error = world
            .library
            .set_project_view_settings(world.project, before.revision, &settings)
            .await
            .unwrap_err();
        assert_eq!(error.field().map(FieldPath::as_str), Some(field), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("MOSAIC_PANEL") && message.contains("WBPP"), "{message}");
        assert_eq!(desired(&world).await.revision, before.revision, "nothing is stored");
    }

    settings.keywords = Some(GroupKeywords::new("GROUP", "MOSAIC-PANEL").unwrap());
    world
        .library
        .set_project_view_settings(world.project, before.revision, &settings)
        .await
        .unwrap();
}

// ── Goals and counts ─────────────────────────────────────────────────────────
/// PRJ-FR-03/04/29, D-W96: each Project counts its own sessions, so a session
/// two Projects hold counts in each, while the Target's totals count it once;
/// a Project's exclusion counts only there; a suggestion is captured, not in
/// project; a panel group's goal counts that group only.
#[tokio::test]
async fn each_project_counts_its_own_sessions_and_the_target_counts_them_once() {
    let world = world().await;
    let target = subject_target(&world, world.project).await;
    let before = activity(&world, target).await;
    let other = world
        .catalog()
        .create_project(&ProjectInput {
            name: "NGC 7000 again".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target, name: None }],
            rig_ids: vec![world.rig],
            goals: vec![ha_frames(target, None, 10)],
        })
        .await
        .unwrap();
    let ha = world.admissible(HA[0]).await;
    let one = add(&world, &[ha.id]).await.unwrap();
    let two = add_to(&world, other.id, &[ha.id]).await.unwrap();
    let goals = vec![ha_frames(target, None, 10)];
    world.catalog().set_project_goals(world.project, one.revision, &goals).await.unwrap();

    let ha_goal = |progress: &ProjectProgress| progress.goals[0].clone();
    let first = ha_goal(&world.library.project_progress(world.project).await.unwrap());
    let second = ha_goal(&world.library.project_progress(other.id).await.unwrap());
    assert_eq!((first.in_project.frames, second.in_project.frames), (2, 2), "counted in each");
    assert_eq!(activity(&world, target).await, before, "the Target's totals count it once");

    let excluded = two.captures[0].capture_key;
    world
        .catalog()
        .set_project_frames(other.id, two.revision, &[excluded], FrameChoice::Exclude)
        .await
        .unwrap();
    let second = ha_goal(&world.library.project_progress(other.id).await.unwrap());
    assert_eq!(
        (second.in_project.frames, second.captured.frames),
        (1, 2),
        "excluded, still captured"
    );
    let first = ha_goal(&world.library.project_progress(world.project).await.unwrap());
    assert_eq!(first.in_project.frames, 2, "an exclusion is this Project's only");

    // A Ready match the Project doesn't hold is captured, never in project.
    world.admissible(OIII[0]).await;
    let revision = desired(&world).await.revision;
    let oiii_goal = GoalInput {
        target_id: target,
        group_id: None,
        goal: GoalSpec::FrameCount {
            channel: Some("OIII".into()),
            goal_frames: 10,
            quality_bars: Vec::new(),
        },
    };
    world
        .catalog()
        .set_project_goals(
            world.project,
            revision,
            &[ha_frames(target, None, 10), oiii_goal.clone()],
        )
        .await
        .unwrap();
    let progress = world.library.project_progress(world.project).await.unwrap();
    let oiii = &progress.goals[1];
    assert_eq!((oiii.in_project.frames, oiii.captured.frames), (0, 2), "a suggestion is captured");

    // A goal belongs to a mosaic panel group, and counts that group only.
    let state = desired(&world).await;
    let group = state.groups[0].id;
    let error = world
        .catalog()
        .set_project_goals(world.project, state.revision, &[ha_frames(target, Some(group), 4)])
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("not a mosaic panel"), "{error}");
    let marked = world
        .library
        .set_project_group_panel(world.project, state.revision, group, true, None)
        .await
        .unwrap();
    world
        .catalog()
        .set_project_goals(world.project, marked.revision, &[ha_frames(target, Some(group), 4)])
        .await
        .unwrap();
    let panel = &world.library.project_progress(world.project).await.unwrap().goals[0];
    assert_eq!((panel.goal.group_id, panel.in_project.frames), (Some(group), 2));
    let revision = desired(&world).await.revision;
    let error = world
        .catalog()
        .set_project_group_panel(world.project, revision, group, false, None)
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("stays a panel"), "{error}");
}
