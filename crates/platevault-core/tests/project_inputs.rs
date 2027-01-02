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

/// The session as a Sessions row read it.
fn row(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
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

// ── Capture site per session ─────────────────────────────────────────────────
async fn save_site(world: &World, name: &str, latitude_deg: f64, longitude_deg: f64) -> Uuid {
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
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
    // Keyed by asset id: `path_key` is UTF-16 on Windows, so no text matches it.
    let id = world.asset_at(&world.captures, path).await.id.to_string();
    world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.siteLatitudeDeg', \
             json(?2), '$.siteLongitudeDeg', json(?3)) WHERE id = ?1",
            &[&id, latitude, longitude],
        )
        .await;
}

#[path = "project_inputs/part_01.rs"]
mod part_01;

#[path = "project_inputs/part_02.rs"]
mod part_02;
