// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! - a whole session joins when Ready and calibration-settled at its basis;
//!   a drifted settled pin is allowed; atomically, with exact captures;
//! - nothing joins by itself and nothing is rekeyed;
//! - sessions group by rig, optics and framing with the intake margins, and
//!   the user's groups, splits, moves, names, panels and keywords hold;
//! - goals on panel groups and per-Project counts, with Target totals
//!   counting a session once;
//! - no edit touches the View: each reads as a pending change labelled with
//!   its source, and a Closed Project takes none.

#[path = "support/apply.rs"]
mod apply_support;

use apply_support::{catalogued, lights, meta, scan, World, AT, HA, HA_GAIN_0, OIII, OIII_FLATS};
use platevault_core::library::InventoryProbe;
use platevault_core::project_groups::{
    group_folders, place_sessions, require_distinct_folders, PlacementPlan, SessionToPlace,
};
use platevault_core::projects::SessionToAdd;
use platevault_core::rig::rig_field_of_view;
use platevault_core::*;
use uuid::Uuid;

// ── Fixtures ─────────────────────────────────────────────────────────────────

/// The shared Apply world without its hand-made group: INPUT's writer makes
/// the groups.
async fn world() -> World {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = desired(&world).await.revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    world
}

async fn desired(world: &World) -> ProjectDesired {
    world.catalog().project_desired(world.project).await.unwrap()
}

async fn add_to(
    world: &World,
    project: Uuid,
    sessions: &[Uuid],
) -> Result<ProjectDesired, LibraryError> {
    let revision = world.catalog().project_desired(project).await.unwrap().revision;
    let mut adds = Vec::new();
    for id in sessions {
        let target_id = world.library.catalog().session_current_target(*id).await.unwrap().unwrap();
        adds.push(SessionToAdd {
            session_id: *id,
            expected: None,
            decision_revision: world
                .catalog()
                .session(*id)
                .await
                .unwrap()
                .summary
                .session
                .decision_revision,
            target_id,
        });
    }
    world.library.add_project_sessions(project, revision, &adds, None).await
}

async fn add(world: &World, sessions: &[Uuid]) -> Result<ProjectDesired, LibraryError> {
    add_to(world, world.project, sessions).await
}

fn refusal(error: &LibraryError) -> &str {
    match error {
        LibraryError::InvalidInput(message) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Record the session's framing as intake would have split it.
async fn frame(world: &World, session: Uuid, framing: &SessionFraming) {
    world
        .sql(
            "UPDATE sessions SET framing = ?2 WHERE id = ?1",
            &[&session.to_string(), &serde_json::to_string(framing).unwrap()],
        )
        .await;
}

fn framing_at(anchor: Uuid, ra_deg: f64, rotator_deg: f64) -> SessionFraming {
    SessionFraming {
        ordinal: 1,
        anchor_asset_id: anchor,
        ra_deg,
        dec_deg: 44.3,
        rotator_deg: Some(rotator_deg),
        sky_angle_deg: None,
        field: Some(FieldOfView { width_deg: 3.0, height_deg: 2.0 }),
        label: None,
        split_limits: SplitLimits::default(),
    }
}

fn framing_with_sky_angle(
    anchor: Uuid,
    ra_deg: f64,
    rotator_deg: f64,
    sky_angle_deg: f64,
) -> SessionFraming {
    SessionFraming { sky_angle_deg: Some(sky_angle_deg), ..framing_at(anchor, ra_deg, rotator_deg) }
}

async fn subject_target(world: &World, project: Uuid) -> Uuid {
    world.catalog().project(project).await.unwrap().subjects[0].target_id
}

async fn activity(world: &World, target: Uuid) -> TargetActivity {
    world.catalog().target_activity().await.unwrap().get(&target).cloned().unwrap()
}

fn ha_frames(target: Uuid, group: Option<Uuid>, goal_frames: u64) -> GoalInput {
    GoalInput {
        target_id: target,
        group_id: group,
        goal: GoalSpec::FrameCount {
            channel: Some("Ha".into()),
            goal_frames,
            quality_bars: Vec::new(),
        },
    }
}

/// Close the Project as Wrap up does, skipping every step.
async fn close(world: &World, project: Uuid) {
    let id = project.to_string();
    for step in ["clean_up", "trash", "archive"] {
        world
            .sql(
                "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
                 VALUES (?1, ?2, 'skipped', ?3)",
                &[&id, step, AT],
            )
            .await;
    }
    world
        .sql(
            "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
             SELECT ?1, g, json_object('projectId', ?1, 'appliedGeneration', g), ?2 FROM \
             (SELECT max(generation) AS g FROM view_manifests WHERE project_id = ?1 \
             AND state IN ('installed', 'previous', 'retired'))",
            &[&id, AT],
        )
        .await;
    world
        .sql("UPDATE projects SET lifecycle = 'closed', closed_at = ?2 WHERE id = ?1", &[&id, AT])
        .await;
}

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

/// The session as a Sessions row read it.
fn row(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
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

// ── Groups ───────────────────────────────────────────────────────────────────

fn optics(focal_mm: f64) -> OpticsSignature {
    OpticsSignature::new(None, None, Some(focal_mm), None).unwrap()
}

fn evidence(ra_deg: f64, rotator_deg: Option<f64>, sky_angle_deg: Option<f64>) -> FramingEvidence {
    FramingEvidence {
        ra_deg,
        dec_deg: 44.3,
        rotator_deg,
        // A plate solve's sky angle with the rotator's, unless one is given:
        // without a sky angle coverage is unknown and nothing joins.
        sky_angle_deg: sky_angle_deg.or(rotator_deg),
        field: Some(FieldOfView { width_deg: 3.0, height_deg: 2.0 }),
    }
}

fn to_place(
    n: u128,
    rig: (Uuid, &str),
    optics: OpticsSignature,
    framing: Option<FramingEvidence>,
) -> SessionToPlace {
    SessionToPlace {
        session_id: Uuid::from_u128(n),
        rig_id: rig.0,
        rig_name: rig.1.into(),
        optics,
        // The rig's field stands in as the framing's own.
        field: framing.and_then(|framing| framing.field),
        framing,
        expected: None,
        decision_revision: 0,
        target_id: Uuid::nil(),
    }
}

fn empty_project() -> ProjectDesired {
    ProjectDesired {
        project_id: Uuid::from_u128(99),
        revision: 1,
        lifecycle: ProjectLifecycle::Open,
        settings: ProjectViewSettings::default(),
        groups: Vec::new(),
        sessions: Vec::new(),
        captures: Vec::new(),
    }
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
/// A Target the world does not have.
fn m81() -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: "M 81".into(),
        aliases: vec![TargetAlias {
            text: "M 81".into(),
            normalized: "m 81".into(),
            kind: "designation".into(),
            provenance: Provenance::User,
        }],
        common_name: None,
        object_type: "galaxy".into(),
        coordinates: Some(SkyCoordinates { ra_deg: 148.89, dec_deg: 69.07, frame: "ICRS".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

/// Confirm the session at `path` on `target` and the world's rig, admissible
/// to join, framed as every other session when `pointed`.
async fn prepared(world: &World, path: &str, target: Uuid, pointed: bool) -> Session {
    let expected = |session: &Session| ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    let session = world.session_of(&world.captures, path).await;
    world.catalog().associate_target(&[expected(&session)], target).await.unwrap();
    let session = world.session_of(&world.captures, path).await;
    world.catalog().confirm_equipment(&[expected(&session)], world.rig).await.unwrap();
    let session = world.admissible(path).await;
    if pointed {
        frame(world, session.id, &framing_at(session.asset_ids[0], 100.0, 10.0)).await;
    }
    session
}

/// The group `session` is in.
fn group_of(desired: &ProjectDesired, session: Uuid) -> Uuid {
    desired.sessions.iter().find(|member| member.session_id == session).unwrap().group_id
}

/// The Targets `group` holds.
fn subjects_of(desired: &ProjectDesired, group: Uuid) -> Vec<Uuid> {
    desired.groups.iter().find(|held| held.id == group).unwrap().subject_ids.clone()
}

/// A Project of the two Targets on the world's rig.
async fn two_subject_project(world: &World, first: Uuid, second: Uuid) -> Uuid {
    world
        .catalog()
        .create_project(&ProjectInput {
            name: "Two subjects".into(),
            notes: None,
            subjects: vec![
                SubjectInput { target_id: first, name: None },
                SubjectInput { target_id: second, name: None },
            ],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap()
        .id
}

/// Hold the two sessions in groups of their own, then move the second into
/// the first's, as a user can; the group id, read back from the catalog.
async fn make_mixed_group(world: &World, project: Uuid, first: Uuid, second: Uuid) -> Uuid {
    add_to(world, project, &[first]).await.unwrap();
    let held = add_to(world, project, &[second]).await.unwrap();
    assert_eq!(held.groups.len(), 2, "one group per subject");
    let mixed = group_of(&held, first);
    let moved =
        world.catalog().move_project_sessions(project, held.revision, &[second], mixed).await;
    let reloaded = world.catalog().project_desired(project).await.unwrap();
    assert_eq!(reloaded.groups, moved.unwrap().groups);
    assert_eq!(reloaded.groups.len(), 1, "the emptied group went");
    assert_eq!(reloaded.groups[0].subject_ids.len(), 2, "the move made a mixed group");
    mixed
}

/// VSEL-AC-17, PRJ-FR-31: the Project a user's move left with a group of two
/// subjects, read back from the catalog, gives a new session of either
/// subject a group of its own: the mixed group is not reused, with or
/// without pointing, and the user's move stays.
async fn a_moved_in_mixed_group_is_not_reused(pointed: bool) {
    let world = world().await;
    let ngc = subject_target(&world, world.project).await;
    let m81 = world.catalog().save_target(&m81(), None).await.unwrap().candidate.id;
    let project = two_subject_project(&world, ngc, m81).await;
    let extra = "2026-10-15/Ha_001.fits";
    let mut frames = lights();
    frames.push((extra.into(), meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-15")));
    scan(&world.library, &world.captures, &world.captures.path.to_path_buf().unwrap(), &frames)
        .await;
    let first_ngc = prepared(&world, HA[0], ngc, pointed).await;
    let first_m81 = prepared(&world, OIII[0], m81, pointed).await;
    let second_ngc = prepared(&world, HA_GAIN_0, ngc, pointed).await;
    let second_m81 = prepared(&world, extra, m81, pointed).await;
    let mixed = make_mixed_group(&world, project, first_ngc.id, first_m81.id).await;

    let added = add_to(&world, project, &[second_ngc.id, second_m81.id]).await.unwrap();
    let (ngc_group, m81_group) = (group_of(&added, second_ngc.id), group_of(&added, second_m81.id));
    assert_ne!(ngc_group, mixed, "a mixed group takes no automatic add");
    assert_ne!(m81_group, mixed, "a mixed group takes no automatic add");
    assert_ne!(ngc_group, m81_group, "each subject gets its own group");
    assert_eq!(group_of(&added, first_ngc.id), mixed, "memberships stay");
    assert_eq!(group_of(&added, first_m81.id), mixed, "the user's move stays");
    assert_eq!(subjects_of(&added, ngc_group), [ngc]);
    assert_eq!(subjects_of(&added, m81_group), [m81]);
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

// ── Pending changes ──────────────────────────────────────────────────────────

/// PRJ-FR-05, VSEL-FR-12, D-W100, D-W109, LIB-FR-20 and the record's answer
/// on Library changes: once the View exists, no edit touches it; each edit
/// reads as the Project's own pending change, which it can discard, and a
/// Library rejection, a reassigned calibration and a reopened review read as
/// the Library's, which it can't. A Closed Project takes none of them.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario from the first Apply to Close")]
async fn edits_never_touch_the_view_and_read_as_pending_changes_by_source() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let added = add(&world, &[ha.id]).await.unwrap();
    assert!(
        world.catalog().project_pending_changes(world.project).await.unwrap().is_empty(),
        "before the first Apply there is no View to change"
    );
    world.apply().await;
    let tree = World::tree(&world.view());
    let installed = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert_eq!(
        world.catalog().project_pending_changes(world.project).await.unwrap(),
        Vec::<PendingChange>::new()
    );

    let state = desired(&world).await;
    let (excluded, rejected) = (added.captures[0].capture_key, added.captures[1].capture_key);
    let group = state.groups[0].id;
    let state = world
        .catalog()
        .set_project_frames(world.project, state.revision, &[excluded], FrameChoice::Exclude)
        .await
        .unwrap();
    let state = world
        .library
        .rename_project_group(world.project, state.revision, group, "Ha nights")
        .await
        .unwrap();
    let mut settings = state.settings.clone();
    settings.mode = ViewMode::Copies;
    world
        .library
        .set_project_view_settings(world.project, state.revision, &settings)
        .await
        .unwrap();
    let oiii = world.admissible(OIII[0]).await;
    add(&world, &[oiii.id]).await.unwrap();

    let own = world.catalog().project_pending_changes(world.project).await.unwrap();
    let ha_name = GroupName::new("RedCat 51").unwrap();
    let expected = [
        PendingChange::ModeSwitched { from: ViewMode::Symlinks, to: ViewMode::Copies },
        PendingChange::GroupRenamed {
            group_id: group,
            from: ha_name,
            to: GroupName::new("Ha nights").unwrap(),
        },
        PendingChange::FramesExcluded { session_id: ha.id, capture_keys: vec![excluded] },
        PendingChange::SessionAdded { session_id: oiii.id, group_id: group },
    ];
    assert_eq!(own.len(), expected.len(), "{own:#?}");
    for change in &expected {
        assert!(own.contains(change), "missing {change:?} in {own:#?}");
    }
    assert!(own
        .iter()
        .all(|change| change.source() == ChangeSource::Project && change.discardable()));

    let asset = world
        .catalog()
        .session(ha.id)
        .await
        .unwrap()
        .assets
        .into_iter()
        .find(|asset| asset.id == rejected)
        .unwrap();
    let mark = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    world
        .catalog()
        .set_quality(&[mark], Quality::Unusable, InventoryProbe::default())
        .await
        .unwrap();
    world.pin(ha.id, "dark", &PinState::Declined { origin: DeclineOrigin::User }).await;
    let grouping = world.catalog().session(ha.id).await.unwrap().summary.session.grouping_revision;
    world.catalog().reopen_session_review(ha.id, grouping).await.unwrap();

    let all = world.catalog().project_pending_changes(world.project).await.unwrap();
    let library: Vec<&PendingChange> =
        all.iter().filter(|change| change.source() == ChangeSource::Library).collect();
    assert!(
        library.contains(&&PendingChange::LibraryRejected {
            session_id: ha.id,
            capture_keys: vec![rejected]
        }),
        "{all:#?}"
    );
    assert!(
        library.contains(&&PendingChange::SessionNotReady {
            session_id: ha.id,
            readiness: SessionReadiness::NeedsReview,
        }),
        "{all:#?}"
    );
    assert!(
        library.iter().any(|change| matches!(
            change,
            PendingChange::CalibrationChanged {
                session_id,
                kind: InputKind::Dark,
                to: Some(SettledPin::Declined),
                ..
            } if *session_id == ha.id
        )),
        "{all:#?}"
    );
    assert!(
        library.iter().all(|change| !change.discardable()),
        "fixed at its source: {library:#?}"
    );
    for change in &expected {
        assert!(all.contains(change), "the Project's own edits stay: {all:#?}");
    }

    assert_eq!(World::tree(&world.view()), tree, "no edit or Library change touched the View");
    let still = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert_eq!(
        serde_json::to_value(&still).unwrap(),
        serde_json::to_value(&installed).unwrap(),
        "the installed manifest is unchanged"
    );

    close(&world, world.project).await;
    assert!(
        world.catalog().project_pending_changes(world.project).await.unwrap().is_empty(),
        "a Closed Project takes no pending change"
    );
    assert_eq!(
        world.catalog().project_suggestions(world.project).await.unwrap(),
        Vec::<ProjectSuggestion>::new()
    );
    let revision = desired(&world).await.revision;
    let error = world
        .catalog()
        .set_project_frames(world.project, revision, &[excluded], FrameChoice::FollowLibrary)
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("takes no edit"), "{error}");
}

/// PRJ-FR-02, PRJ-AC-38 (D-W94): with a View and held sessions, changing the
/// subject's Target from NGC 7000 to IC 5070 is allowed and changes only the
/// suggestions. The sessions stay, no pending change appears and the View is
/// untouched.
#[tokio::test]
async fn re_pointing_a_subject_with_a_view_keeps_the_sessions() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    add(&world, &[ha.id]).await.unwrap();
    world.admissible(OIII[0]).await;
    world.apply().await;
    let tree = World::tree(&world.view());
    let before = desired(&world).await;
    let suggested = world.catalog().project_suggestions(world.project).await.unwrap();
    assert_ne!(suggested, Vec::new(), "the OIII session is suggested under NGC 7000");

    let ngc = world.catalog().target(subject_target(&world, world.project).await).await.unwrap();
    let mut ic = ngc.candidate.clone();
    ic.id = Uuid::new_v4();
    ic.designation = "IC 5070".into();
    ic.aliases[0].text = "IC 5070".into();
    ic.aliases[0].normalized = "ic 5070".into();
    let ic = world.catalog().save_target(&ic, None).await.unwrap();
    let subjects = [SubjectInput { target_id: ic.candidate.id, name: None }];
    let project = world
        .catalog()
        .set_project_subjects(world.project, before.revision, &subjects)
        .await
        .unwrap();
    assert_eq!(project.subjects[0].target_id, ic.candidate.id);

    let after = desired(&world).await;
    assert_eq!(after.sessions, before.sessions, "the Project's sessions stay");
    assert_eq!(after.captures, before.captures);
    assert_eq!(
        world.catalog().project_suggestions(world.project).await.unwrap(),
        Vec::<ProjectSuggestion>::new(),
        "no session of IC 5070 to suggest"
    );
    assert_eq!(
        world.catalog().project_pending_changes(world.project).await.unwrap(),
        Vec::<PendingChange>::new()
    );
    assert_eq!(World::tree(&world.view()), tree, "the View is untouched");
}

// ── Discard ──────────────────────────────────────────────────────────────────

/// One held session as a discard restores it.
type HeldSession = (Uuid, Uuid, SessionPlacement, Uuid, Revision, Revision);

/// What a discard restores: the View settings, the groups, each held
/// session with its group, placement, joined Target and admission basis,
/// and every capture with its copies, choice and quality when added.
fn shape(
    state: &ProjectDesired,
) -> (ProjectViewSettings, Vec<ProjectGroup>, Vec<HeldSession>, Vec<ProjectCapture>) {
    let mut sessions: Vec<HeldSession> = state
        .sessions
        .iter()
        .map(|member| {
            (
                member.session_id,
                member.group_id,
                member.placement,
                member.target_id,
                member.grouping_revision,
                member.calibration_generation,
            )
        })
        .collect();
    sessions.sort_by_key(|session| session.0);
    (state.settings.clone(), state.groups.clone(), sessions, state.captures.clone())
}

async fn discard(world: &World, revision: Revision) -> Result<ProjectDesired, LibraryError> {
    world.catalog().discard_project_edits(world.project, revision).await
}

/// D-W100, D-W109, VSEL-FR-12, VSEL-AC-33: once the View exists, Discard
/// reverts every edit of the Project's own (a session added and one
/// removed, a split moving a session, a rename and a mosaic mark of the
/// group the removal then emptied, frame choices, the input mode and the
/// keywords) to what the View was built from, in one revision and without
/// touching the View. The Library's changes (a rejected frame, calibration
/// reassigned) stay pending, and a second Discard finds nothing of the
/// Project's own.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario: every own edit, then one discard")]
async fn discard_reverts_only_the_projects_own_edits() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let oiii = world.admissible(OIII[0]).await;
    add(&world, &[ha.id, oiii.id]).await.unwrap();
    world.apply().await;
    let applied = desired(&world).await;
    let tree = World::tree(&world.view());
    let [group] = applied.groups.as_slice() else { panic!("{applied:#?}") };
    let keys = |session: Uuid| -> Vec<Uuid> {
        applied
            .captures
            .iter()
            .filter(|capture| capture.session_id == session)
            .map(|capture| capture.capture_key)
            .collect()
    };
    let (ha_keys, oiii_keys) = (keys(ha.id), keys(oiii.id));

    // The Project's own edits.
    let state = world
        .library
        .split_project_group(world.project, applied.revision, group.id, &[oiii.id], None)
        .await
        .unwrap();
    let state = world
        .library
        .rename_project_group(world.project, state.revision, group.id, "Ha nights")
        .await
        .unwrap();
    let state = world
        .library
        .set_project_group_panel(world.project, state.revision, group.id, true, None)
        .await
        .unwrap();
    let excluded = [ha_keys[0], oiii_keys[0]];
    let state = world
        .catalog()
        .set_project_frames(world.project, state.revision, &excluded, FrameChoice::Exclude)
        .await
        .unwrap();
    let mut settings = state.settings.clone();
    settings.mode = ViewMode::Copies;
    settings.keywords = Some(GroupKeywords::new("SET", "TILE").unwrap());
    let state = world
        .library
        .set_project_view_settings(world.project, state.revision, &settings)
        .await
        .unwrap();
    let state = world
        .catalog()
        .remove_project_sessions(world.project, state.revision, &[ha.id])
        .await
        .unwrap();
    assert!(state.groups.iter().all(|held| held.id != group.id), "the emptied framing group went");
    let gain = world.admissible(HA_GAIN_0).await;
    add(&world, &[gain.id]).await.unwrap();

    // The Library's changes.
    let asset = world
        .catalog()
        .session(oiii.id)
        .await
        .unwrap()
        .assets
        .into_iter()
        .find(|asset| asset.id == oiii_keys[1])
        .unwrap();
    let mark = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    world
        .catalog()
        .set_quality(&[mark], Quality::Unusable, InventoryProbe::default())
        .await
        .unwrap();
    world.pin(oiii.id, "dark", &PinState::Declined { origin: DeclineOrigin::User }).await;

    let pending = world.catalog().project_pending_changes(world.project).await.unwrap();
    let own: Vec<&PendingChange> = pending.iter().filter(|change| change.discardable()).collect();
    for expected in [
        PendingChange::SessionRemoved { session_id: ha.id, group_id: group.id },
        PendingChange::GroupRemoved { group_id: group.id, name: group.name.clone() },
        PendingChange::ModeSwitched { from: ViewMode::Symlinks, to: ViewMode::Copies },
        PendingChange::FramesExcluded { session_id: oiii.id, capture_keys: vec![oiii_keys[0]] },
    ] {
        assert!(own.contains(&&expected), "missing {expected:?} in {pending:#?}");
    }
    assert!(own.iter().any(|change| matches!(
        change,
        PendingChange::SessionAdded { session_id, .. } if *session_id == gain.id
    )));
    assert!(own.iter().any(|change| matches!(change, PendingChange::SessionMoved { .. })));
    assert!(own.iter().any(|change| matches!(change, PendingChange::GroupAdded { .. })));
    assert!(own.iter().any(|change| matches!(change, PendingChange::KeywordsChanged { .. })));
    let library: Vec<PendingChange> =
        pending.iter().filter(|change| !change.discardable()).cloned().collect();
    assert!(
        library.contains(&PendingChange::LibraryRejected {
            session_id: oiii.id,
            capture_keys: vec![oiii_keys[1]],
        }),
        "{pending:#?}"
    );
    assert!(library
        .iter()
        .any(|change| matches!(change, PendingChange::CalibrationChanged { .. })));

    let before = desired(&world).await;
    let after = discard(&world, before.revision).await.unwrap();
    assert_eq!(after.revision, before.revision + 1, "one edit, one revision");
    assert_eq!(
        world.catalog().project_pending_changes(world.project).await.unwrap(),
        library,
        "only the Library's changes stay pending"
    );
    assert_eq!(shape(&after), shape(&applied), "back to what the View was built from");
    assert_eq!(World::tree(&world.view()), tree, "a discard never touches the View");
    let error = discard(&world, after.revision).await.unwrap_err();
    assert!(refusal(&error).contains("no edit of its own"), "{error}");
}

/// D-W100, D-W109, PRJ-FR-25, PRJ-FR-29: Discard needs a View and an edit
/// of the Project's own and the current revision. A removed session the
/// Library no longer lets join stays out until that is fixed at its source,
/// a panel group with goals stays a panel, and a Closed Project takes no
/// discard. A refusal writes nothing.
#[tokio::test]
async fn discard_refuses_what_it_cannot_restore_and_writes_nothing() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let state = add(&world, &[ha.id]).await.unwrap();
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("no View yet"), "{error}");
    world.apply().await;
    let state = desired(&world).await;
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("no edit of its own"), "{error}");

    let state = world
        .catalog()
        .remove_project_sessions(world.project, state.revision, &[ha.id])
        .await
        .unwrap();
    let error = discard(&world, state.revision - 1).await;
    assert!(matches!(error, Err(LibraryError::Conflict { .. })), "{error:?}");
    let grouping = world.catalog().session(ha.id).await.unwrap().summary.session.grouping_revision;
    world.catalog().reopen_session_review(ha.id, grouping).await.unwrap();
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("needs its review finished"), "{error}");
    assert_eq!(desired(&world).await, state, "a refusal writes nothing");

    // Fixed at its source, the removal can be discarded.
    let session = world.catalog().session(ha.id).await.unwrap().summary.session;
    world.catalog().finish_session_review(ha.id, session.grouping_revision).await.unwrap();
    let restored = discard(&world, state.revision).await.unwrap();
    assert!(restored.sessions.iter().any(|member| member.session_id == ha.id));

    let group = restored.groups[0].id;
    let marked = world
        .library
        .set_project_group_panel(world.project, restored.revision, group, true, None)
        .await
        .unwrap();
    let target = subject_target(&world, world.project).await;
    world
        .catalog()
        .set_project_goals(world.project, marked.revision, &[ha_frames(target, Some(group), 4)])
        .await
        .unwrap();
    let state = desired(&world).await;
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("stays a panel"), "{error}");
    assert_eq!(desired(&world).await, state, "a refusal writes nothing");

    close(&world, world.project).await;
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("takes no edit"), "{error}");
}

/// astro-plan-mts3e: a rig and a camera whose only group the Project removed
/// after its View recorded it stay in use, since a Discard brings the group
/// back on them: deleting either is refused and writes nothing, and the
/// Discard still restores the group.
#[tokio::test]
async fn a_group_the_view_recorded_keeps_its_rig_and_camera_in_use() {
    let world = world().await;
    let catalog = world.catalog();
    let ha = world.admissible(HA[0]).await;
    add(&world, &[ha.id]).await.unwrap();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI183MM".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let esprit = Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        camera: Some("ASI183MM".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let esprit = catalog.save_equipment(&esprit, None).await.unwrap();
    let revision = desired(&world).await.revision;
    catalog.set_project_rigs(world.project, revision, &[world.rig, esprit.id]).await.unwrap();
    let group = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: esprit.id,
        name: GroupName::new("Esprit nights").unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(Some(camera.id), None, Some(550.0), None).unwrap(),
        framing: None,
    };
    let revision = desired(&world).await.revision;
    catalog.create_project_group(world.project, revision, &group, &[]).await.unwrap();
    world.apply().await;
    let mut conn = world.conn().await;
    let recorded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM view_manifests m, json_each(m.basis, '$.groups') g \
         WHERE m.state = 'installed' AND json_extract(g.value, '$.id') = ?1",
    )
    .bind(group.id.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(recorded, 1, "the View recorded the empty Esprit group");

    let revision = desired(&world).await.revision;
    catalog.remove_project_group(world.project, revision, group.id).await.unwrap();
    let revision = desired(&world).await.revision;
    catalog.set_project_rigs(world.project, revision, &[world.rig]).await.unwrap();
    let before = desired(&world).await;

    let error = catalog.delete_equipment(esprit.id, esprit.decision_revision).await.unwrap_err();
    assert!(refusal(&error).contains("rig Esprit 100 is used by 1 Project(s)"), "{error}");
    let error = catalog.delete_camera(camera.id, camera.revision).await.unwrap_err();
    assert!(refusal(&error).contains("camera ASI183MM is used by 1 Project(s)"), "{error}");
    assert!(catalog.equipment(esprit.id).await.is_ok() && catalog.camera(camera.id).await.is_ok());
    assert_eq!(desired(&world).await, before, "a refusal writes nothing");

    let restored = discard(&world, before.revision).await.unwrap();
    let back = restored.groups.iter().find(|held| held.id == group.id).expect("restored");
    assert_eq!((back.rig_id, back.optics.camera_id), (esprit.id, Some(camera.id)));
}

/// A Discard that brings back a group whose telescope and reducer records are
/// gone is refused whole. The delete guard counts the installed View's groups,
/// so the records are removed under it, as a catalog an older build wrote
/// could hold them; the restore reads both records in its transaction.
#[tokio::test]
async fn discard_refuses_a_group_whose_telescope_and_reducer_are_gone() {
    let world = world().await;
    let catalog = world.catalog();
    let ha = world.admissible(HA[0]).await;
    add(&world, &[ha.id]).await.unwrap();
    let telescope = Telescope {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        focal_length_mm: Some(550.0),
        revision: 0,
    };
    let telescope = catalog.save_telescope(&telescope).await.unwrap();
    let reducer = Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let reducer = catalog.save_reducer(&reducer).await.unwrap();
    let group = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: world.rig,
        name: GroupName::new("Esprit nights").unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(None, Some(telescope.id), Some(550.0), Some(reducer.id))
            .unwrap(),
        framing: None,
    };
    let revision = desired(&world).await.revision;
    catalog.create_project_group(world.project, revision, &group, &[]).await.unwrap();
    world.apply().await;
    let revision = desired(&world).await.revision;
    catalog.remove_project_group(world.project, revision, group.id).await.unwrap();
    let mut conn = world.conn().await;
    for sql in ["DELETE FROM telescopes WHERE id = ?1", "DELETE FROM reducers WHERE id = ?1"] {
        let id = if sql.contains("telescopes") { telescope.id } else { reducer.id };
        sqlx::query(sql).bind(id.to_string()).execute(&mut conn).await.unwrap();
    }
    let before = desired(&world).await;

    let error = discard(&world, before.revision).await.unwrap_err();
    assert!(matches!(error, LibraryError::NotFound(_)), "{error:?}");
    assert_eq!(desired(&world).await, before, "a refused Discard writes nothing");
}

// ── Capture site per session ─────────────────────────────────────────────────

async fn save_site(world: &World, name: &str, latitude_deg: f64, longitude_deg: f64) -> Uuid {
    let input = SiteInput {
        name: name.into(),
        latitude_deg,
        longitude_deg,
        elevation_m: None,
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    };
    world.library.save_site(None, None, &input).await.unwrap().site.id
}

/// Record the coordinates a frame's header carried, as the scan would have.
async fn record_site(world: &World, path: &str, latitude: &'static str, longitude: &'static str) {
    world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.siteLatitudeDeg', \
             json(?2), '$.siteLongitudeDeg', json(?3)) WHERE instr(path_key, CAST(?1 AS BLOB)) > 0",
            &[path, latitude, longitude],
        )
        .await;
}

/// PRJ-AC-04, PRJ-FR-06: each held session reads its own capture site; the
/// Project has none. No evidence reads unknown and frames that disagree read
/// conflicting, never a default.
#[tokio::test]
async fn each_held_session_reads_its_own_capture_site() {
    let world = world().await;
    let backyard = save_site(&world, "Backyard", 52.09, 5.12).await;
    let dark = save_site(&world, "Dark site", 48.5, 2.0).await;
    let (ha, oiii, gain0) = (
        world.admissible(HA[0]).await,
        world.admissible(OIII[0]).await,
        world.admissible(HA_GAIN_0).await,
    );
    for path in HA {
        record_site(&world, path, "52.0903", "5.1204").await;
    }
    record_site(&world, OIII[0], "48.5", "2.0").await;
    record_site(&world, OIII[1], "52.09", "5.12").await;
    let held = add(&world, &[ha.id, oiii.id, gain0.id]).await.unwrap();
    let site = |id: Uuid| held.sessions.iter().find(|m| m.session_id == id).unwrap().site.clone();
    assert_eq!(site(ha.id), SessionSite::Site { site_id: backyard, name: "Backyard".into() });
    assert_eq!(site(oiii.id), SessionSite::Conflicting, "two sites in one session");
    assert_eq!(site(gain0.id), SessionSite::Unknown, "no coordinates, no default");

    record_site(&world, OIII[1], "48.5", "2.0").await;
    let held = desired(&world).await;
    let oiii_site = held.sessions.iter().find(|m| m.session_id == oiii.id).unwrap().site.clone();
    assert_eq!(oiii_site, SessionSite::Site { site_id: dark, name: "Dark site".into() });

    record_site(&world, HA_GAIN_0, "10.0", "10.0").await;
    let held = desired(&world).await;
    let gain0_site = held.sessions.iter().find(|m| m.session_id == gain0.id).unwrap().site.clone();
    assert_eq!(gain0_site, SessionSite::Unmatched, "recorded, but at no saved site");
}
