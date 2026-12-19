// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 065 composed acceptance (astro_plan-985as): the Project scenarios of
//! PRJ-AC-12/16/17/27/30/32/40/43/47 and PV-PRJ-SC-05/06, each as one test on
//! the composed library over real FITS files, a real catalog and a stand-in
//! OS Trash. The pieces have their own tests; these drive the stories end to
//! end and assert the spec's outcome and refusal reasons.

#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/cleanup.rs"]
mod cleanup_support;
#[path = "support/home.rs"]
mod home_support;
#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apply_support::{
    catalogued, lights, meta, world, Recorder, World, HA, HA_GAIN_0, OIII, OIII_FLATS, PROJECT,
};
use cleanup_support::ScopedTrash;
use home_support::{default_site, ha_goal, quiet, reviewed, tonight};
use platevault_core::apply::Unattended;
use platevault_core::projects::SessionToAdd;
use platevault_core::*;
use uuid::Uuid;

// ── Shared helpers ───────────────────────────────────────────────────────────

fn bin(world: &World) -> Arc<ScopedTrash> {
    ScopedTrash::new(&world.temp.path().join("bin"))
}

/// Proceed through Clean up with nothing ticked, so the Trash step opens.
async fn past_clean_up(world: &World) {
    let trash = bin(world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: Vec::new(),
    };
    world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
}

fn group(review: &TrashReview, group: TrashGroup) -> &TrashGroupOffer {
    review.groups.iter().find(|offer| offer.group == group).unwrap()
}

/// The goals of `world`'s Project: Ha in time and OIII in frames.
fn ha_oiii(target_id: Uuid) -> [GoalInput; 2] {
    [
        GoalInput {
            target_id,
            group_id: None,
            goal: GoalSpec::Integration {
                channel: Some("Ha".into()),
                goal_seconds: 10 * 3600,
                quality_bars: Vec::new(),
            },
        },
        GoalInput {
            target_id,
            group_id: None,
            goal: GoalSpec::FrameCount {
                channel: Some("OIII".into()),
                goal_frames: 120,
                quality_bars: Vec::new(),
            },
        },
    ]
}

// ── PRJ-AC-32 ────────────────────────────────────────────────────────────────

/// PRJ-AC-32 (D-W90): a Project made with no goal template and two goals
/// typed in directly, Ha 10 h and OIII 120 frames, is created with exactly
/// those two, persisted in order, and each reports in its own unit: seconds
/// for the `Integration` goal and frames for the `FrameCount` goal.
#[tokio::test]
async fn an_untemplated_project_keeps_ha_in_time_and_oiii_in_frames() {
    let world = catalogued(ViewMode::Symlinks).await;
    let catalog = world.catalog();
    let base = catalog.project(world.project).await.unwrap();
    let target_id = base.subjects[0].target_id;

    let created = catalog
        .create_project(&ProjectInput {
            name: "Untemplated".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: ha_oiii(target_id).to_vec(),
        })
        .await
        .unwrap();

    let specs =
        |goals: &[ProjectGoal]| goals.iter().map(|goal| goal.goal.clone()).collect::<Vec<_>>();
    let expected = ha_oiii(target_id).map(|input| input.goal).to_vec();
    assert_eq!(specs(&created.goals), expected, "created with those two goals, in order");
    let persisted = catalog.project(created.id).await.unwrap();
    assert_eq!(specs(&persisted.goals), expected, "persisted as typed");
    assert_eq!(persisted.goals.len(), 2, "no template goal rides along");

    let progress = world.library.project_progress(created.id).await.unwrap();
    let units: Vec<(&str, Option<&str>)> = progress
        .goals
        .iter()
        .map(|goal| (goal.goal.goal.kind_name(), goal.goal.goal.channel()))
        .collect();
    assert_eq!(units, [("integration", Some("Ha")), ("frame_count", Some("OIII"))]);
    let wire: Vec<serde_json::Value> =
        progress.goals.iter().map(|goal| serde_json::to_value(&goal.goal).unwrap()).collect();
    assert_eq!(wire[0]["kind"], "integration");
    assert_eq!(wire[0]["goalSeconds"], 36_000, "Ha is reported in seconds: {wire:#?}");
    assert!(wire[0].get("goalFrames").is_none(), "no frame target on the time goal: {wire:#?}");
    assert_eq!(wire[1]["kind"], "frame_count");
    assert_eq!(wire[1]["goalFrames"], 120, "OIII is reported in frames: {wire:#?}");
    assert!(wire[1].get("goalSeconds").is_none(), "no time target on the frame goal: {wire:#?}");
}

// ── PRJ-AC-40 ────────────────────────────────────────────────────────────────

/// PRJ-AC-40 (D-W96): on an open Project whose View exists, changing a goal
/// changes it at once: no Apply, no pending change, and the View on disk and
/// its installed manifest stay as they were.
#[tokio::test]
async fn a_goal_change_needs_no_apply_and_leaves_the_view_alone() {
    let world = world(ViewMode::Symlinks).await;
    quiet(&world).await;
    world.apply().await;
    let catalog = world.catalog();
    let installed = catalog.apply_inputs(world.project).await.unwrap().installed.unwrap();
    let tree = World::tree(&world.view());
    assert!(!tree.is_empty(), "the View exists");
    assert_eq!(catalog.project_pending_changes(world.project).await.unwrap(), Vec::new());

    ha_goal(&world, 50).await;

    let project = catalog.project(world.project).await.unwrap();
    let [goal] = project.goals.as_slice() else { panic!("{:#?}", project.goals) };
    assert!(matches!(goal.goal, GoalSpec::FrameCount { goal_frames: 50, .. }), "{goal:#?}");
    let progress = world.library.project_progress(world.project).await.unwrap();
    assert_eq!(progress.goals.len(), 1, "the new goal reads at once: {progress:#?}");

    // A second change, to the same goal: still no Apply.
    let target_id = project.subjects[0].target_id;
    let changed = [GoalInput {
        target_id,
        group_id: None,
        goal: GoalSpec::FrameCount {
            channel: Some("Ha".into()),
            goal_frames: 80,
            quality_bars: Vec::new(),
        },
    }];
    let project = catalog.set_project_goals(project.id, project.revision, &changed).await.unwrap();
    assert!(matches!(project.goals[0].goal, GoalSpec::FrameCount { goal_frames: 80, .. }));

    assert_eq!(
        catalog.project_pending_changes(world.project).await.unwrap(),
        Vec::new(),
        "a goal change adds no pending change"
    );
    assert_eq!(World::tree(&world.view()), tree, "the View on disk is unchanged");
    let after = catalog.apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert_eq!(after.generation, installed.generation, "no new View was installed");
    assert_eq!(after.basis, installed.basis, "the installed basis is unchanged");
    let preview = world.library.apply_preview(world.project).await.unwrap();
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
}

// ── PRJ-AC-17 ────────────────────────────────────────────────────────────────

/// Approve Wrap up's rejected-frames row for `world` and move those frames to
/// the stand-in OS Trash.
async fn trash_rejected(world: &World) -> TrashReport {
    past_clean_up(world).await;
    let trash = bin(world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::RejectedFrames],
    };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap()
}

/// PRJ-AC-17 (D-W43): once approved trashing completes, a Trashed frame is
/// held only as Trashed and counts in no goal, total or Home figure, and the
/// files sit in the OS Trash, not deleted.
#[tokio::test]
async fn a_trashed_frame_leaves_sessions_goals_totals_and_home() {
    let world = world(ViewMode::Symlinks).await;
    quiet(&world).await;
    let project = world.catalog().project(world.project).await.unwrap();
    let goals = ha_oiii(project.subjects[0].target_id);
    world.catalog().set_project_goals(project.id, project.revision, &goals).await.unwrap();
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let tallies = |progress: &ProjectProgress| {
        let [ha_goal, oiii_goal] = progress.goals.as_slice() else { panic!("{progress:#?}") };
        ((ha_goal.in_project, ha_goal.captured), (oiii_goal.in_project, oiii_goal.captured))
    };
    let before = world.library.project_progress(world.project).await.unwrap();
    let (ha_before, oiii_before) = tallies(&before);
    assert_eq!(
        (ha_before.0.frames, ha_before.1.frames, ha_before.0.seconds),
        (2, 2, Microseconds(600_000_000)),
        "both Ha frames count first: {before:#?}"
    );
    assert_eq!((oiii_before.0.frames, oiii_before.1.frames), (2, 2), "{before:#?}");
    let held_before = world.library.project_inputs(world.project).await.unwrap().held_frames;
    assert_eq!(held_before.len(), 4, "{held_before:#?}");
    let remaining = |detail: &persistence_library::SessionDetail| {
        let mut copies: Vec<Uuid> =
            detail.members.iter().flat_map(|member| member.copies.clone()).collect();
        copies.sort();
        copies
    };
    let ha_detail = world.catalog().session(ha.id).await.unwrap();
    assert_eq!(ha_detail.summary.capture_count, 2, "both Ha frames are the session's first");
    let mut ha_assets: Vec<Uuid> = ha_detail.assets.iter().map(|asset| asset.id).collect();
    ha_assets.sort();
    assert_eq!(remaining(&ha_detail), ha_assets);
    let oiii_detail_before = world.catalog().session(oiii.id).await.unwrap();
    let mut oiii_assets: Vec<Uuid> =
        oiii_detail_before.assets.iter().map(|asset| asset.id).collect();
    oiii_assets.sort();
    assert_eq!(oiii_assets.len(), 2);

    world.mark(&ha, Quality::Unusable).await;
    world.apply().await;
    let report = trash_rejected(&world).await;

    let moved: Vec<PathBuf> = report.moved.iter().map(|path| path.to_path_buf().unwrap()).collect();
    assert_eq!(moved.len(), 2, "{report:#?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    for light in HA {
        assert!(!world.light(light).exists(), "{light} left its place");
        assert!(moved.contains(&world.light(light)), "{light} went to the OS Trash: {report:#?}");
        let asset = world.asset_at(&world.captures, light).await;
        assert_eq!(asset.availability, Availability::Trashed, "{light}");
    }
    assert!(world.light(OIII[0]).exists(), "the OIII frames stay");

    let after = world.library.project_progress(world.project).await.unwrap();
    let (ha_after, oiii_after) = tallies(&after);
    assert_eq!(ha_after.0, GoalTally::default(), "the Trashed frames count in no goal: {after:#?}");
    assert_eq!(ha_after.1, GoalTally::default(), "nor as captured, in frames or seconds");
    assert_eq!(oiii_after, oiii_before, "the surviving OIII frames count as before: {after:#?}");
    // The session reads: the Trashed frames are not among the session's
    // members or its capture total; the surviving session is untouched.
    let ha_detail = world.catalog().session(ha.id).await.unwrap();
    assert!(
        remaining(&ha_detail).iter().all(|id| !ha_assets.contains(id)),
        "no Trashed frame is a visible member: {ha_detail:#?}"
    );
    assert_eq!(ha_detail.summary.capture_count, 0, "the displayed total: {ha_detail:#?}");
    let oiii_detail = world.catalog().session(oiii.id).await.unwrap();
    assert_eq!(remaining(&oiii_detail), oiii_assets, "the OIII session keeps both frames");
    assert_eq!(oiii_detail.summary.capture_count, 2);
    let held = world.library.project_inputs(world.project).await.unwrap();
    let state_of = |id: Uuid| {
        held.held_frames.iter().find(|frame| frame.asset_id == id).map(|frame| frame.state)
    };
    for light in HA {
        let id = world.asset_at(&world.captures, light).await.id;
        assert_eq!(
            state_of(id),
            None,
            "{light} is hidden from the open Project: {:#?}",
            held.held_frames
        );
    }
    for light in OIII {
        let id = world.asset_at(&world.captures, light).await.id;
        assert_eq!(state_of(id), Some(HeldFrameState::Resolved), "{light}");
    }
    let members: Vec<Uuid> = held.desired.sessions.iter().map(|member| member.session_id).collect();
    assert!(members.contains(&oiii.id), "{members:?}");
    let home = world.library.home_dashboard(&tonight()).await.unwrap();
    let [project] = home.projects.as_slice() else { panic!("{:#?}", home.projects) };
    let [ha_home, oiii_home] = project.goals.as_slice() else { panic!("{:#?}", project.goals) };
    assert_eq!(
        (ha_home.in_project, ha_home.captured),
        (GoalTally::default(), GoalTally::default()),
        "Home counts: {ha_home:#?}"
    );
    assert_eq!(
        (oiii_home.in_project, oiii_home.captured),
        oiii_before,
        "Home keeps the surviving frames: {oiii_home:#?}"
    );
    assert!(!home.new_sessions.not_in_project.iter().any(|row| row.session.session.id == ha.id));
}

/// PRJ-AC-17 (D-W43), the frames the open Project lists: `project_inputs`
/// `desired.captures` is what the Sessions tab lists and totals from, and a
/// Trashed frame of an OPEN Project is not among them (only a Closed or
/// Archived Project keeps it, marked).
#[tokio::test]
async fn an_open_projects_listed_frames_omit_a_trashed_frame() {
    let world = world(ViewMode::Symlinks).await;
    quiet(&world).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    world.mark(&ha, Quality::Unusable).await;
    world.apply().await;
    trash_rejected(&world).await;

    let desired = world.library.project_inputs(world.project).await.unwrap().desired;
    assert_eq!(desired.lifecycle, ProjectLifecycle::Open, "the Project is open");
    let listed =
        |session: Uuid| desired.captures.iter().filter(|c| c.session_id == session).count();
    assert_eq!(listed(oiii.id), 2, "both live OIII frames are listed: {desired:#?}");
    assert_eq!(listed(ha.id), 0, "no Trashed Ha frame is listed: {desired:#?}");
}

// ── Membership helpers (PRJ-AC-12, PRJ-AC-47) ────────────────────────────────

/// The shared Apply world without its hand-made group: the membership writer
/// makes the groups.
async fn open_world() -> World {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    world
}

async fn desired_of(world: &World, project: Uuid) -> ProjectDesired {
    world.catalog().project_desired(project).await.unwrap()
}

async fn add_to(world: &World, project: Uuid, sessions: &[Uuid]) -> ProjectDesired {
    let revision = desired_of(world, project).await.revision;
    let mut adds = Vec::new();
    for id in sessions {
        let target_id = world.catalog().session_current_target(*id).await.unwrap().unwrap();
        let decision_revision =
            world.catalog().session(*id).await.unwrap().summary.session.decision_revision;
        adds.push(SessionToAdd { session_id: *id, expected: None, decision_revision, target_id });
    }
    world.library.add_project_sessions(project, revision, &adds, None).await.unwrap()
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

fn framing_at(anchor: Uuid, ra_deg: f64, dec_deg: f64, ordinal: u32) -> SessionFraming {
    SessionFraming {
        ordinal,
        anchor_asset_id: anchor,
        ra_deg,
        dec_deg,
        rotator_deg: Some(10.0),
        // A measured sky angle: without one coverage is unknown and never joins.
        sky_angle_deg: Some(10.0),
        field: Some(FieldOfView { width_deg: 3.0, height_deg: 2.0 }),
        label: None,
        split_limits: SplitLimits::default(),
    }
}

/// Confirm the session at `path` on `target` and the world's rig, admissible
/// to join: its framing is whatever intake recorded.
async fn confirmed(world: &World, path: &str, target: Uuid) -> Session {
    let expected = |session: &Session| ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    let session = world.session_of(&world.captures, path).await;
    world.catalog().associate_target(&[expected(&session)], target).await.unwrap();
    let session = world.session_of(&world.captures, path).await;
    world.catalog().confirm_equipment(&[expected(&session)], world.rig).await.unwrap();
    world.admissible(path).await
}

/// [`confirmed`], framed at (`ra_deg`, `dec_deg`) as intake framing `ordinal`.
async fn prepared(world: &World, path: &str, target: Uuid, pointing: (f64, f64, u32)) -> Session {
    let session = confirmed(world, path, target).await;
    let (ra_deg, dec_deg, ordinal) = pointing;
    frame(world, session.id, &framing_at(session.asset_ids[0], ra_deg, dec_deg, ordinal)).await;
    session
}

fn group_of(desired: &ProjectDesired, session: Uuid) -> Uuid {
    desired.sessions.iter().find(|member| member.session_id == session).unwrap().group_id
}

fn subjects_of(desired: &ProjectDesired, group: Uuid) -> Vec<Uuid> {
    desired.groups.iter().find(|held| held.id == group).unwrap().subject_ids.clone()
}

/// The capture keys a session holds in `desired`.
fn captures_of(desired: &ProjectDesired, session: Uuid) -> Vec<Uuid> {
    let mut keys: Vec<Uuid> = desired
        .captures
        .iter()
        .filter(|capture| capture.session_id == session)
        .map(|capture| capture.capture_key)
        .collect();
    keys.sort();
    keys
}

/// A galaxy the world does not have, with `aliases` besides its designation.
fn galaxy(designation: &str, aliases: &[&str], ra_deg: f64, dec_deg: f64) -> TargetCandidate {
    let alias = |text: &str, kind: &str| TargetAlias {
        text: text.into(),
        normalized: text.to_lowercase(),
        kind: kind.into(),
        provenance: Provenance::User,
    };
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: designation.into(),
        aliases: std::iter::once(alias(designation, "designation"))
            .chain(aliases.iter().map(|text| alias(text, "alias")))
            .collect(),
        common_name: None,
        object_type: "galaxy".into(),
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "ICRS".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

// ── PRJ-AC-47 ────────────────────────────────────────────────────────────────

/// A real FITS light of the night of 12 October, `minute` after 19:00 UTC,
/// pointed at (`ra_deg`, 44.31) with the same filter, exposure and gain as
/// every other: only the pointing tells two of them apart.
fn intake_light(path: &Path, minute: u32, ra_deg: f64) {
    intake_light_at(path, minute, ra_deg, None);
}

/// [`intake_light`], with the sky angle `OBJCTROT` records when given.
fn intake_light_at(path: &Path, minute: u32, ra_deg: f64, sky_angle_deg: Option<f64>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (hour, minute) = (19 + minute / 60, minute % 60);
    let mut cards = vec![
        ("IMAGETYP", "'LIGHT'".to_owned()),
        ("FILTER", "'Ha'".to_owned()),
        ("EXPTIME", "300".to_owned()),
        ("GAIN", "100".to_owned()),
        ("OFFSET", "50".to_owned()),
        ("INSTRUME", "'ASI2600MM'".to_owned()),
        ("TELESCOP", "'RedCat 51'".to_owned()),
        ("FOCALLEN", "250".to_owned()),
        ("XPIXSZ", "3.76".to_owned()),
        ("OBJECT", "'NGC 7000'".to_owned()),
        ("DATE-OBS", format!("'2026-10-12T{hour:02}:{minute:02}:00'")),
        ("DATE-LOC", format!("'2026-10-12T{:02}:{minute:02}:00'", hour + 2)),
        ("RA", format!("{ra_deg:.7}")),
        ("DEC", "44.310000000".to_owned()),
        ("ROTATANG", "12.400".to_owned()),
    ];
    if let Some(angle) = sky_angle_deg {
        cards.push(("OBJCTROT", format!("{angle:.3}")));
    }
    let cards: Vec<(&str, &str)> =
        cards.iter().map(|(key, value)| (*key, value.as_str())).collect();
    support::fits(path, &cards).unwrap();
}

/// PRJ-AC-47 (D-W95, D-W107): one night of NGC 7000 Ha shot at two pointings
/// is split by intake itself into two sessions; added to a Project, each
/// joins the group of its own framing as a whole session; moving one between
/// groups moves every frame of it, and the move names sessions only, so no
/// frame goes alone.
#[tokio::test]
async fn intake_split_sessions_join_their_framing_groups_whole() {
    let world = open_world().await;
    // A second Captures location, so the real scan never touches the world's.
    let root = world.temp.path().join("Captures-intake");
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&root),
            "Captures-intake".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    let night = |name: &str| format!("2026-10-12/{name}.fits");
    let (north_1, north_2) = (night("Ha_A_001"), night("Ha_A_002"));
    let (east_1, east_2) = (night("Ha_B_001"), night("Ha_B_002"));
    for (path, minute, ra_deg) in
        [(&north_1, 0, 314.68), (&north_2, 5, 314.68), (&east_1, 10, 316.68), (&east_2, 15, 316.68)]
    {
        intake_light(&root.join(path), minute, ra_deg);
    }
    let scanned = scan_support::scan_to_end(&world.library, location.id).await;
    assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");

    let intake = World {
        temp: tempfile::tempdir().unwrap(),
        db: world.db.clone(),
        library: Arc::clone(&world.library),
        captures: location,
        calibration: world.calibration.clone(),
        parent: world.parent.clone(),
        project: world.project,
        group: world.group,
        rig: world.rig,
    };
    let (framing_1, framing_1_other) = (
        intake.session_of(&intake.captures, &north_1).await,
        intake.session_of(&intake.captures, &north_2).await,
    );
    let (framing_2, framing_2_other) = (
        intake.session_of(&intake.captures, &east_1).await,
        intake.session_of(&intake.captures, &east_2).await,
    );
    assert_eq!(framing_1.id, framing_1_other.id, "one pointing, one session");
    assert_eq!(framing_2.id, framing_2_other.id, "the other pointing, one session");
    assert_ne!(framing_1.id, framing_2.id, "one night, two sessions: intake split them");
    let ordinals: Vec<u32> = [&framing_1, &framing_2]
        .iter()
        .map(|session| session.framing.as_ref().expect("intake recorded the framing").ordinal)
        .collect();
    assert_eq!(ordinals.iter().copied().collect::<std::collections::BTreeSet<_>>().len(), 2);
    assert_eq!(framing_1.asset_ids.len(), 2, "{framing_1:#?}");
    assert_eq!(framing_2.asset_ids.len(), 2, "the split session holds both its frames");
    let ngc = world.catalog().project(world.project).await.unwrap().subjects[0].target_id;
    let framing_1 = confirmed(&intake, &north_1, ngc).await;
    let framing_2 = confirmed(&intake, &east_1, ngc).await;

    let added = add_to(&world, world.project, &[framing_1.id, framing_2.id]).await;

    let (first_group, second_group) =
        (group_of(&added, framing_1.id), group_of(&added, framing_2.id));
    assert_ne!(first_group, second_group, "each framing has its own group");
    assert_eq!(added.groups.len(), 2, "{:#?}", added.groups);
    for session in [&framing_1, &framing_2] {
        assert_eq!(
            captures_of(&added, session.id).len(),
            session.asset_ids.len(),
            "the session joined whole: {:#?}",
            added.captures
        );
    }

    let moved = world
        .catalog()
        .move_project_sessions(world.project, added.revision, &[framing_2.id], first_group)
        .await
        .unwrap();
    assert_eq!(group_of(&moved, framing_2.id), first_group);
    assert_eq!(group_of(&moved, framing_1.id), first_group);
    assert_eq!(
        captures_of(&moved, framing_2.id),
        captures_of(&added, framing_2.id),
        "every frame of the session moved with it"
    );
    assert_eq!(captures_of(&moved, framing_1.id), captures_of(&added, framing_1.id));
    assert!(
        moved.captures.iter().all(|capture| moved.sessions.iter().any(|member| {
            member.session_id == capture.session_id && member.group_id == first_group
        })),
        "a frame is in the group of its session and no other: {:#?}",
        moved.captures
    );
    assert_eq!(moved.groups.len(), 1, "the emptied framing group went");
}

/// PR #2440 r3 finding 3 (PRJ-FR-31, PLAN-EQ-FR-05): intake knows no rig, so
/// two lights 0.86′ apart, inside the 5′ and 5° limits, form one session.
/// Confirming a rig whose 0.52′ field they do not share splits them without
/// a rescan; a rig whose field covers both, or whose field is unknown, keeps
/// them together.
#[tokio::test]
async fn confirming_a_rig_splits_frames_its_field_does_not_cover() {
    for (name, focal_mm, sensor_px, split) in [
        ("narrow", Some(5000.0), Some(200), true),
        ("wide", Some(250.0), Some(6248), false),
        ("unknown field", Some(5000.0), None, false),
    ] {
        let world = open_world().await;
        let root = world.temp.path().join("Captures-rig");
        fs::create_dir_all(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let location = world
            .library
            .register_location(
                NativePath::from_path(&root),
                "Captures-rig".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        let (first, second) = ("2026-10-12/Ha_001.fits", "2026-10-12/Ha_002.fits");
        intake_light_at(&root.join(first), 0, 314.68, Some(12.4));
        intake_light_at(&root.join(second), 5, 314.70, Some(12.4));
        let scanned = scan_support::scan_to_end(&world.library, location.id).await;
        assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");
        let session_of = |path: &'static str| world.session_of(&location, path);
        let intake = session_of(first).await;
        assert_eq!(intake.id, session_of(second).await.id, "{name}: intake joins them");

        let rig = world
            .catalog()
            .save_equipment(
                &Equipment {
                    id: Uuid::new_v4(),
                    name: format!("Rig {name}"),
                    camera: None,
                    telescope: None,
                    focal_length_mm: focal_mm,
                    pixel_size_um: Some(3.76),
                    sensor_width_px: sensor_px,
                    sensor_height_px: sensor_px,
                    color_kind: None,
                    decision_revision: 0,
                    state: AssociationState::Confirmed,
                    provenance: Provenance::User,
                },
                None,
            )
            .await
            .unwrap();
        let expected = ExpectedSession {
            session_id: intake.id,
            grouping_revision: intake.grouping_revision,
            decision_revision: intake.decision_revision,
        };
        world.library.confirm_equipment(&[expected], rig.id).await.unwrap();

        let (after_first, after_second) = (session_of(first).await, session_of(second).await);
        assert_eq!(after_first.id != after_second.id, split, "{name}");
        if split {
            assert_eq!(after_first.asset_ids.len(), 1, "{name}: {after_first:#?}");
            assert_eq!(after_second.asset_ids.len(), 1, "{name}: {after_second:#?}");
            for session in [&after_first, &after_second] {
                let detail = world.catalog().session(session.id).await.unwrap();
                let equipment = detail
                    .associations
                    .iter()
                    .find(|association| association.kind == AssociationKind::Equipment)
                    .expect("the successor keeps the confirmed rig");
                assert_eq!(equipment.subject_id, Some(rig.id), "{name}");
                assert_eq!(equipment.state, AssociationState::Confirmed, "{name}");
            }
        } else {
            assert_eq!(after_first.id, intake.id, "{name}: the session stands");
        }
    }
}

/// PR #2440 r4 finding 2: once the narrow rig has split the two lights, a
/// third at RA 314.74°, 1.72′ from the second and outside both fields, is
/// scanned in: it joins neither confirmed session.
#[tokio::test]
async fn r4_probe_2_a_later_scan_keeps_a_disjoint_frame_out_of_a_rig_session() {
    let world = open_world().await;
    let root = world.temp.path().join("Captures-rig");
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&root),
            "Captures-rig".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    let (first, second, third) =
        ("2026-10-12/Ha_001.fits", "2026-10-12/Ha_002.fits", "2026-10-12/Ha_003.fits");
    intake_light_at(&root.join(first), 0, 314.68, Some(12.4));
    intake_light_at(&root.join(second), 5, 314.70, Some(12.4));
    let scanned = scan_support::scan_to_end(&world.library, location.id).await;
    assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");
    let session_of = |path: &'static str| world.session_of(&location, path);
    let intake = session_of(first).await;
    let rig = world
        .catalog()
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "Rig narrow".into(),
                camera: None,
                telescope: None,
                focal_length_mm: Some(5000.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(200),
                sensor_height_px: Some(200),
                color_kind: None,
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let expected = ExpectedSession {
        session_id: intake.id,
        grouping_revision: intake.grouping_revision,
        decision_revision: intake.decision_revision,
    };
    world.library.confirm_equipment(&[expected], rig.id).await.unwrap();
    assert_ne!(session_of(first).await.id, session_of(second).await.id, "the rig splits them");

    intake_light_at(&root.join(third), 10, 314.74, Some(12.4));
    let scanned = scan_support::scan_to_end(&world.library, location.id).await;
    assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");
    let (second_session, third_session) = (session_of(second).await, session_of(third).await);
    assert_ne!(second_session.id, third_session.id, "{second_session:#?} {third_session:#?}");
    assert_eq!(second_session.asset_ids.len(), 1, "{second_session:#?}");
    assert_eq!(third_session.asset_ids.len(), 1, "{third_session:#?}");

    // Every member rewritten (new bytes, same pointing), with two new frames
    // in the same scan: no session stands, the old frames keep their rig's
    // field, and the new ones take it from them, so every split holds.
    intake_light_at(&root.join(first), 1, 314.68, Some(12.4));
    intake_light_at(&root.join(second), 6, 314.70, Some(12.4));
    intake_light_at(&root.join(third), 11, 314.74, Some(12.4));
    let (fourth, fifth) = ("2026-10-12/Ha_004.fits", "2026-10-12/Ha_005.fits");
    intake_light_at(&root.join(fourth), 15, 314.76, Some(12.4));
    intake_light_at(&root.join(fifth), 20, 314.78, Some(12.4));
    let scanned = scan_support::scan_to_end(&world.library, location.id).await;
    assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");
    for path in [first, second, third, fourth, fifth] {
        let session = session_of(path).await;
        assert_eq!(session.asset_ids.len(), 1, "{path} after a full rescan: {session:#?}");
    }
}

/// A scan of one location groups a frame against a confirmed rig session of
/// the same capture key at another location on that rig's field: a pair the
/// rig rejects stays apart.
#[tokio::test]
async fn a_scan_keeps_a_rejected_frame_out_of_a_rig_session_at_another_location() {
    let world = open_world().await;
    let mut locations = Vec::new();
    for name in ["Captures-m", "Captures-l"] {
        let root = world.temp.path().join(name);
        fs::create_dir_all(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let location = world
            .library
            .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
            .await
            .unwrap();
        locations.push((root, location));
    }
    let (path, other) = ("2026-10-12/Ha_001.fits", "2026-10-12/Ha_002.fits");
    intake_light_at(&locations[0].0.join(path), 0, 314.68, Some(12.4));
    let scanned = scan_support::scan_to_end(&world.library, locations[0].1.id).await;
    assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");
    let first = world.session_of(&locations[0].1, path).await;
    let rig = world
        .catalog()
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "Rig narrow".into(),
                camera: None,
                telescope: None,
                focal_length_mm: Some(5000.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(200),
                sensor_height_px: Some(200),
                color_kind: None,
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let expected = ExpectedSession {
        session_id: first.id,
        grouping_revision: first.grouping_revision,
        decision_revision: first.decision_revision,
    };
    world.library.confirm_equipment(&[expected], rig.id).await.unwrap();

    intake_light_at(&locations[1].0.join(other), 5, 314.70, Some(12.4));
    let scanned = scan_support::scan_to_end(&world.library, locations[1].1.id).await;
    assert_eq!(scanned.state, ScanState::Completed, "{scanned:#?}");
    let (a, b) = (
        world.session_of(&locations[0].1, path).await,
        world.session_of(&locations[1].1, other).await,
    );
    assert_ne!(a.id, b.id, "{a:#?} {b:#?}");
}

// ── PRJ-AC-12 ────────────────────────────────────────────────────────────────

/// PRJ-AC-12 (D-W9, D-W95): a Project of NGC 7000 and M 81, far apart, with
/// M 82 held as an alias of the M 81 Target: each subject has its own goals
/// per channel, the two subjects' sessions sit in different groups, and the
/// sessions confirmed as M 81 count under M 81 and nowhere else. Subject-
/// specific framing comes from astro_plan-9jz97 (#2433).
#[tokio::test]
async fn two_far_apart_subjects_keep_their_own_goals_groups_and_sessions() {
    let world = open_world().await;
    let catalog = world.catalog();
    let ngc = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let m81 = catalog
        .save_target(&galaxy("M 81", &["M 82"], 148.89, 69.07), None)
        .await
        .unwrap()
        .candidate;
    assert!(
        m81.aliases.iter().any(|alias| alias.text == "M 82"),
        "M 82 is recorded on the M 81 Target; no separate record exists: {:#?}",
        m81.aliases
    );
    let m81 = m81.id;
    let ngc_ha = prepared(&world, HA[0], ngc, (314.0, 44.3, 1)).await;
    let m81_oiii = prepared(&world, OIII[0], m81, (148.89, 69.07, 1)).await;
    let m81_ha = prepared(&world, HA_GAIN_0, m81, (148.89, 69.07, 1)).await;
    let project = catalog
        .create_project(&ProjectInput {
            name: "Two subjects".into(),
            notes: None,
            subjects: vec![
                SubjectInput { target_id: ngc, name: None },
                SubjectInput { target_id: m81, name: None },
            ],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let frames = |target_id: Uuid, channel: &str, goal_frames: u64| GoalInput {
        target_id,
        group_id: None,
        goal: GoalSpec::FrameCount {
            channel: Some(channel.into()),
            goal_frames,
            quality_bars: Vec::new(),
        },
    };
    let goals = [frames(ngc, "Ha", 50), frames(m81, "OIII", 20), frames(m81, "Ha", 10)];
    catalog.set_project_goals(project.id, project.revision, &goals).await.unwrap();

    let held = add_to(&world, project.id, &[ngc_ha.id, m81_oiii.id, m81_ha.id]).await;

    let (ngc_group, m81_group) = (group_of(&held, ngc_ha.id), group_of(&held, m81_oiii.id));
    assert_ne!(ngc_group, m81_group, "far-apart subjects sit in different groups");
    assert_eq!(group_of(&held, m81_ha.id), m81_group, "M 81's sessions share its group");
    assert_eq!(subjects_of(&held, ngc_group), [ngc]);
    assert_eq!(subjects_of(&held, m81_group), [m81]);

    let progress = world.library.project_progress(project.id).await.unwrap();
    let tally = |subject: Uuid, channel: &str| {
        let goal = progress
            .goals
            .iter()
            .find(|goal| {
                goal.goal.subject_id == subject_id_of(&project, subject)
                    && goal.goal.goal.channel() == Some(channel)
            })
            .unwrap_or_else(|| panic!("no {channel} goal for {subject}: {progress:#?}"));
        (goal.in_project.frames, goal.captured.frames)
    };
    assert_eq!(progress.goals.len(), 3, "each subject keeps its own goals: {progress:#?}");
    assert_eq!(tally(ngc, "Ha"), (2, 2), "NGC 7000's Ha counts its own session only");
    assert_eq!(tally(m81, "OIII"), (2, 2), "the M 81 sessions count under M 81");
    assert_eq!(tally(m81, "Ha"), (1, 1), "M 81's Ha is not NGC 7000's");
}

/// The subject id of `target` in `project`.
fn subject_id_of(project: &Project, target: Uuid) -> Uuid {
    project
        .subjects
        .iter()
        .find(|subject| subject.target_id == target)
        .unwrap_or_else(|| panic!("no subject on {target}: {project:#?}"))
        .id
}

// ── Wrap up fixtures (PRJ-AC-16, PV-PRJ-SC-06) ───────────────────────────────

/// A second open Project on `world`'s library with its target, rig and
/// processing location, as its own [`World`], holding `light`'s session and
/// Applied, so its View places that session's frames.
async fn other_project(world: &World, name: &str, light: &str) -> World {
    other_project_in(world, name, light, ViewMode::Copies).await
}

/// [`other_project`] with its View in `mode`.
async fn other_project_in(world: &World, name: &str, light: &str, mode: ViewMode) -> World {
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let other = catalog
        .create_project(&ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let parent = serde_json::to_string(&NativePath::from_path(&world.parent)).unwrap();
    let mode = serde_json::to_value(mode).unwrap().as_str().unwrap().to_owned();
    world
        .sql(
            "UPDATE projects SET processing_parent = ?2, view_mode = ?3 WHERE id = ?1",
            &[&other.id.to_string(), &parent, &mode],
        )
        .await;
    let session = world.session_of(&world.captures, light).await.id;
    let expected = catalog.project_desired(other.id).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: session,
        expected: None,
        decision_revision: catalog
            .session(session)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: catalog.session_current_target(session).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.id, expected, &adds, None).await.unwrap();
    let other = World {
        temp: tempfile::tempdir().unwrap(),
        db: world.db.clone(),
        library: Arc::clone(&world.library),
        captures: world.captures.clone(),
        calibration: world.calibration.clone(),
        parent: world.parent.clone(),
        project: other.id,
        group: Uuid::new_v4(),
        rig: world.rig,
    };
    let preview = other.preview().await;
    other.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    other
}

/// Pass `world`'s Clean up and an empty Trash step.
async fn skip_trash(world: &World) {
    past_clean_up(world).await;
    let trash = bin(world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
}

/// Close `world`'s Project without archiving.
async fn close(world: &World) {
    skip_trash(world).await;
    let desired_revision =
        world.library.wrap_up_status(world.project).await.unwrap().desired_revision;
    let request = CloseRequest { project_id: world.project, desired_revision, archive: None };
    let report = world.library.close_project(&request, bin(world).dyn_trash(), &Unattended).await;
    assert_eq!(report.unwrap().lifecycle, ProjectLifecycle::Closed);
}

/// Close `world`'s Project with Archive to a new Captures location, moving
/// its sessions there and repointing its kept View; the location's root.
async fn archive(world: &World) -> PathBuf {
    archive_selecting(world, |_| true).await.1
}

/// [`archive`] moving only the offered sessions `select` accepts; the
/// location and its root.
async fn archive_selecting(
    world: &World,
    select: impl Fn(&ArchiveSessionOffer) -> bool,
) -> (Location, PathBuf) {
    skip_trash(world).await;
    let root = world.temp.path().join("Archive-T7");
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&root),
            "Archive-T7".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    let review = world.library.wrap_up_archive_review(world.project, location.id).await.unwrap();
    let sessions: Vec<Uuid> = review
        .sessions
        .iter()
        .filter(|offer| select(offer))
        .map(|offer| offer.session_id)
        .collect();
    let desired_revision =
        world.library.wrap_up_status(world.project).await.unwrap().desired_revision;
    let request = CloseRequest {
        project_id: world.project,
        desired_revision,
        archive: Some(ArchiveSelection {
            destination: location.id,
            sessions,
            digest: review.digest,
            originals: ArchiveOriginals::Trash,
        }),
    };
    let report = world.library.close_project(&request, bin(world).dyn_trash(), &Unattended).await;
    assert_eq!(report.unwrap().lifecycle, ProjectLifecycle::Archived);
    (location, root)
}

/// PRJ-AC-16's world at the Trash step: `world`'s Project holds the HA,
/// OIII and gain 0 sessions, all library-Unusable. An open Project "Sadr
/// region" has the HA frames in its View, "Pelican" is Closed with the gain 0
/// frame in its kept View and "Veil" is Archived with the OIII frames.
struct RejectedFixture {
    world: World,
    archive_root: PathBuf,
    /// Held so the Archive location's directory outlives the fixture.
    _archived: World,
}

#[allow(clippy::cognitive_complexity, reason = "one scenario: four Projects around the Trash step")]
async fn rejected_fixture() -> RejectedFixture {
    let world = world(ViewMode::Symlinks).await;
    world.hold(HA_GAIN_0).await;
    world.apply().await;
    let _open = other_project(&world, "Sadr region", HA[0]).await;
    let closed = other_project(&world, "Pelican", HA_GAIN_0).await;
    close(&closed).await;
    // Archive moves only sessions no open Project holds: this Project lets go
    // of the OIII session while Veil archives it, then takes it back.
    let ha = world.session_of(&world.captures, HA[0]).await;
    let gain = world.session_of(&world.captures, HA_GAIN_0).await;
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let archived = other_project(&world, "Veil", OIII[0]).await;
    let ids = [world.project.to_string(), oiii.id.to_string()];
    for sql in [
        "DELETE FROM project_capture_copies WHERE project_id = ?1 AND capture_key IN \
         (SELECT capture_key FROM project_captures WHERE project_id = ?1 AND session_id = ?2)",
        "DELETE FROM project_captures WHERE project_id = ?1 AND session_id = ?2",
        "DELETE FROM project_sessions WHERE project_id = ?1 AND session_id = ?2",
    ] {
        world.sql(sql, &[&ids[0], &ids[1]]).await;
    }
    world.bump().await;
    world.apply().await;
    let archive_root = archive(&archived).await;
    let expected = world.catalog().project_desired(world.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: oiii.id,
        expected: None,
        decision_revision: world
            .catalog()
            .session(oiii.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.catalog().session_current_target(oiii.id).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(world.project, expected, &adds, None).await.unwrap();
    for session in [&ha, &oiii, &gain] {
        world.mark(session, Quality::Unusable).await;
    }
    world.apply().await;
    past_clean_up(&world).await;
    RejectedFixture { world, archive_root, _archived: archived }
}

// ── PRJ-AC-16 ────────────────────────────────────────────────────────────────

/// PRJ-AC-16 (D-W43, D-W79, D-W80, D-W97): the rejected-frames offer counts
/// the remaining library-Unusable frames, including those of the Closed and
/// the Archived Project (the archive's copies), and lists each frame an open
/// Project's View places as not selectable, naming that Project alone.
#[tokio::test]
async fn the_rejected_frames_offer_spans_closed_and_archived_and_refuses_an_open_view() {
    let RejectedFixture { world, archive_root, _archived } = Box::pin(rejected_fixture()).await;

    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();

    let rejected = group(&review, TrashGroup::RejectedFrames);
    assert_eq!(
        rejected.items.len(),
        3,
        "N = 3 offered frames, as the dialog counts them: {rejected:#?}"
    );
    for item in &rejected.items {
        assert_eq!(item.files.len(), 1, "each offered frame is one candidate: {item:#?}");
    }
    let mut offered: Vec<PathBuf> =
        rejected.items.iter().map(|item| item.files[0].to_path_buf().unwrap()).collect();
    offered.sort();
    let closed_frame = world.light(HA_GAIN_0);
    let mut expected_offer = vec![
        closed_frame,
        archive_root.join("NGC 7000/OIII/2026-10-13/light/Light_001.fits"),
        archive_root.join("NGC 7000/OIII/2026-10-13/light/Light_002.fits"),
    ];
    expected_offer.sort();
    assert_eq!(
        offered, expected_offer,
        "the Closed Project's frame and the Archived Project's two, at their archive paths: {rejected:#?}"
    );
    let size: u64 = offered.iter().map(|path| fs::metadata(path).unwrap().len()).sum();
    assert_eq!(rejected.size_bytes, size, "the size is the three frames: {rejected:#?}");
    assert!(!rejected.preselected, "a rejected frame is never preselected");

    assert_eq!(rejected.refused.len(), 2, "{rejected:#?}");
    let mut refused: Vec<PathBuf> =
        rejected.refused.iter().map(|refusal| refusal.path.to_path_buf().unwrap()).collect();
    refused.sort();
    let mut expected: Vec<PathBuf> = HA.iter().map(|light| world.light(light)).collect();
    expected.sort();
    assert_eq!(refused, expected, "the open Project's frames are not selectable");
    for refusal in &rejected.refused {
        assert_eq!(refusal.reason.code, ReasonCode::InProjectView, "{refusal:#?}");
        assert!(refusal.reason.detail.contains("Sadr region"), "{refusal:#?}");
        assert!(!refusal.reason.detail.contains("Pelican"), "{refusal:#?}");
        assert!(!refusal.reason.detail.contains("Veil"), "{refusal:#?}");
    }
}

// ── PV-PRJ-SC-06 ─────────────────────────────────────────────────────────────

/// Every file below `root`, relative, sorted.
fn files_below(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let kind = fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// PV-PRJ-SC-06 (D-W43): in the trash fixture, approving the rejected
/// frames sends zero refused frames to the OS Trash and permanently deletes
/// no file: every frame ends in its place or in the bin, and the bin holds
/// exactly the offered ones.
#[tokio::test]
async fn approved_trashing_moves_no_refused_frame_and_deletes_nothing() {
    let RejectedFixture { world, _archived: archived, .. } = Box::pin(rejected_fixture()).await;
    let trash = bin(&world);
    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let rejected = group(&review, TrashGroup::RejectedFrames);
    let offered: Vec<PathBuf> = rejected
        .items
        .iter()
        .flat_map(|item| &item.files)
        .map(|path| path.to_path_buf().unwrap())
        .collect();
    let refused: Vec<PathBuf> =
        rejected.refused.iter().map(|refusal| refusal.path.to_path_buf().unwrap()).collect();
    assert_eq!((offered.len(), refused.len()), (3, 2), "{rejected:#?}");
    let roots =
        [world.temp.path(), archived.temp.path()].map(|root| fs::canonicalize(root).unwrap());
    let tree = || roots.iter().flat_map(|root| files_below(root)).collect::<Vec<PathBuf>>();
    let before = tree();

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::RejectedFrames],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();

    let mut moved: Vec<PathBuf> =
        report.moved.iter().map(|path| path.to_path_buf().unwrap()).collect();
    moved.sort();
    let mut expected = offered.clone();
    expected.sort();
    assert_eq!(moved, expected, "exactly the offered frames moved: {report:#?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    let mut in_bin = trash.moved();
    in_bin.sort();
    assert_eq!(in_bin, expected, "the OS Trash took what the report names");
    for path in &refused {
        assert!(path.exists(), "{} stayed in place", path.display());
        assert!(!in_bin.contains(path), "{} never reached the OS Trash", path.display());
        let asset = world
            .asset_at(
                &world.captures,
                &path
                    .strip_prefix(world.captures.path.to_path_buf().unwrap())
                    .unwrap()
                    .to_string_lossy(),
            )
            .await;
        assert_eq!(asset.availability, Availability::Available, "{}", path.display());
    }
    let after = tree();
    let lost: Vec<&PathBuf> = before.iter().filter(|path| !after.contains(path)).collect();
    assert_eq!(lost.len(), expected.len(), "only the moved frames left their place: {lost:#?}");
    for path in lost {
        assert!(expected.contains(path), "{} was deleted outright", path.display());
    }
    assert_eq!(
        after.len(),
        before.len(),
        "every moved frame is in the bin, so no file is gone for good"
    );
}

// ── PRJ-AC-43 ────────────────────────────────────────────────────────────────

/// The flat each session of `basis` is calibrated with, by session.
fn flats(basis: &ProjectBasis) -> BTreeMap<Uuid, SettledPin> {
    basis
        .groups
        .iter()
        .flat_map(|group| &group.sessions)
        .map(|session| (session.session_id, session.calibration.flat.clone()))
        .collect()
}

/// Each held session's group name and placement, by session.
fn placements(desired: &ProjectDesired) -> BTreeMap<Uuid, (String, SessionPlacement)> {
    desired
        .sessions
        .iter()
        .map(|member| {
            let group = desired.groups.iter().find(|group| group.id == member.group_id).unwrap();
            (member.session_id, (group.name.as_str().to_owned(), member.placement))
        })
        .collect()
}

/// PRJ-AC-43 (D-W96, D-W97, D-W112): Duplicate of a Closed Project with two
/// groups, goals, notes and settings, every item ticked, makes a new open
/// Project with the same sessions in the same groups, goals, notes and
/// settings; it has no View and copies no file, uses the flats a session was
/// reassigned after Close while P's snapshot keeps the old ones, shows no
/// "Duplicated from" note, and editing it never changes P.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario: Close, reassign, Duplicate, edit")]
async fn duplicating_a_closed_project_keeps_its_shape_and_uses_the_new_flats() {
    let world = world(ViewMode::Symlinks).await;
    let catalog = world.catalog();
    let ha = world.session_of(&world.captures, HA[0]).await;
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let project = catalog.project(world.project).await.unwrap();
    let project = catalog
        .update_project(project.id, project.revision, PROJECT, Some("season 1"))
        .await
        .unwrap();
    let goals = [ha_oiii(project.subjects[0].target_id)];
    let project = catalog.set_project_goals(project.id, project.revision, &goals[0]).await.unwrap();
    let desired = catalog.project_desired(project.id).await.unwrap();
    let mut settings = desired.settings.clone();
    settings.keywords = Some(GroupKeywords::new("SET", "TILE").unwrap());
    let desired = world
        .library
        .set_project_view_settings(project.id, desired.revision, &settings)
        .await
        .unwrap();
    let split = world
        .library
        .split_project_group(project.id, desired.revision, world.group, &[oiii.id], None)
        .await
        .unwrap();
    assert_eq!(split.groups.len(), 2, "P has two groups: {:#?}", split.groups);
    // A real override: one Ha frame the user excluded from P alone.
    let excluded_key = world.asset_at(&world.captures, HA[1]).await.id;
    catalog
        .set_project_frames(project.id, split.revision, &[excluded_key], FrameChoice::Exclude)
        .await
        .unwrap();
    world.apply().await;
    close(&world).await;

    let snapshot = world.library.closed_snapshot(world.project).await.unwrap().unwrap();
    let old_flats = flats(&snapshot.basis);
    let new_pin = world.raw_set(OIII_FLATS[0], "2026-10-13").await;
    world.pin(ha.id, "flat", &new_pin).await;
    let roots = [world.temp.path()].map(|root| fs::canonicalize(root).unwrap());
    let tree = || roots.iter().flat_map(|root| files_below(root)).collect::<Vec<PathBuf>>();
    let files_before = tree();
    let source = catalog.project_desired(world.project).await.unwrap();
    let source_project = catalog.project(world.project).await.unwrap();

    let request = DuplicateRequest {
        project_id: world.project,
        name: "NGC 7000 · 2".into(),
        sessions: vec![ha.id, oiii.id],
        goals: true,
        notes: true,
        settings: true,
    };
    let duplicate = world.library.duplicate_project(&request).await.unwrap();

    assert_ne!(duplicate.id, world.project);
    assert_eq!(duplicate.lifecycle, ProjectLifecycle::Open);
    assert_eq!(duplicate.notes, source_project.notes, "the notes carry over as they are");
    assert!(
        !duplicate.notes.as_deref().unwrap_or_default().contains("Duplicated from"),
        "no provenance note: {duplicate:#?}"
    );
    let specs =
        |goals: &[ProjectGoal]| goals.iter().map(|goal| goal.goal.clone()).collect::<Vec<_>>();
    assert_eq!(specs(&duplicate.goals), specs(&source_project.goals), "the same goals");
    let copied = catalog.project_desired(duplicate.id).await.unwrap();
    assert_eq!(copied.lifecycle, ProjectLifecycle::Open);
    assert_eq!(copied.settings, source.settings, "the same settings");
    assert_eq!(copied.groups.len(), 2, "{:#?}", copied.groups);
    assert_eq!(placements(&copied), placements(&source), "the same sessions in the same groups");
    assert!(
        copied.groups.iter().all(|group| source.groups.iter().all(|held| held.id != group.id)),
        "fresh group ids, no link to P"
    );
    assert_eq!(copied.captures.len(), source.captures.len(), "the same captures");
    let inclusions = |desired: &ProjectDesired| {
        let mut held: Vec<(Uuid, Uuid, CaptureInclusion)> = desired
            .captures
            .iter()
            .map(|capture| (capture.capture_key, capture.session_id, capture.inclusion))
            .collect();
        held.sort_by_key(|(key, _, _)| *key);
        held
    };
    assert_eq!(inclusions(&copied), inclusions(&source), "the same overrides on the same captures");
    assert_eq!(
        copied
            .captures
            .iter()
            .find(|capture| capture.capture_key == excluded_key)
            .map(|c| c.inclusion),
        Some(CaptureInclusion::Excluded { basis: ExclusionBasis::User }),
        "the user's exclusion carries over: {:#?}",
        copied.captures
    );
    assert!(
        catalog.apply_inputs(duplicate.id).await.unwrap().installed.is_none(),
        "no View until its first Apply"
    );
    assert!(!world.parent.join("NGC 7000 · 2").exists(), "no Project folder yet");
    assert_eq!(tree(), files_before, "no file was copied or moved");

    let now = flats(&catalog.apply_inputs(duplicate.id).await.unwrap().basis);
    let expected_flat = new_pin.target().expect("the reassigned flat is pinned");
    let used_flat = now[&ha.id].target().expect("the duplicate pins Ha's flat");
    assert_eq!(used_flat.input, expected_flat.input, "the duplicate uses the reassigned flat set");
    assert_eq!(used_flat.files, expected_flat.files, "with exactly its files");
    assert_ne!(now[&ha.id], old_flats[&ha.id], "not the flat P closed with");
    assert_eq!(now[&oiii.id], old_flats[&oiii.id], "an untouched session keeps its flats");
    let still = world.library.closed_snapshot(world.project).await.unwrap().unwrap();
    assert_eq!(flats(&still.basis), old_flats, "P's snapshot keeps the old flats");

    // Editing the duplicate never changes P.
    let copy = catalog.project(duplicate.id).await.unwrap();
    let edited = catalog
        .update_project(copy.id, copy.revision, "NGC 7000 · 2 (edited)", Some("season 2"))
        .await
        .unwrap();
    catalog.set_project_goals(edited.id, edited.revision, &[]).await.unwrap();
    let desired = catalog.project_desired(duplicate.id).await.unwrap();
    world
        .library
        .rename_project_group(duplicate.id, desired.revision, desired.groups[0].id, "Renamed")
        .await
        .unwrap();
    assert_eq!(catalog.project(world.project).await.unwrap(), source_project, "P is unchanged");
    assert_eq!(catalog.project_desired(world.project).await.unwrap(), source);
    assert_eq!(world.library.closed_snapshot(world.project).await.unwrap().unwrap(), still);
}

// ── PRJ-AC-27 ────────────────────────────────────────────────────────────────

/// PRJ-AC-27 (D-W69, D-W97, D-W100): a Project whose Archive moved S1 and S3
/// (S2 stays where an open Project holds it) reads Archived and takes no
/// edit or Reopen. Duplicate makes an open Project holding S1 and S3 at their
/// archive paths, and its first Apply needs the archive location online.
#[tokio::test]
async fn an_archived_project_duplicates_onto_its_archive_paths_and_needs_them_online() {
    let world = world(ViewMode::Symlinks).await;
    world.hold(HA_GAIN_0).await;
    world.apply().await;
    let s1 = world.session_of(&world.captures, HA[0]).await.id;
    let s2 = world.session_of(&world.captures, OIII[0]).await.id;
    let s3 = world.session_of(&world.captures, HA_GAIN_0).await.id;
    let _holder = other_project(&world, "Holds S2", OIII[0]).await;

    let (archive, archive_root) = archive_selecting(&world, |offer| offer.kept_by.is_empty()).await;

    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived, "it reads Archived");
    let reopen =
        world.library.reopen_wrap_up_step(world.project, WrapUpStep::Archive).await.unwrap_err();
    assert!(matches!(reopen, LibraryError::InvalidInput(_)), "no Reopen: {reopen}");
    let project = world.catalog().project(world.project).await.unwrap();
    let edit = world.catalog().update_project(project.id, project.revision, "Renamed", None).await;
    assert!(edit.is_err(), "an Archived Project takes no edit");
    let archived: Vec<Uuid> = world
        .catalog()
        .location_assets(archive.id)
        .await
        .unwrap()
        .iter()
        .map(|asset| asset.id)
        .collect();
    assert_eq!(archived.len(), 3, "S1's two frames and S3's one moved: {archived:#?}");

    let request = DuplicateRequest {
        project_id: world.project,
        name: "NGC 7000 · 2".into(),
        sessions: vec![s1, s3],
        goals: true,
        notes: true,
        settings: true,
    };
    let duplicate = world.library.duplicate_project(&request).await.unwrap();
    assert_eq!(duplicate.lifecycle, ProjectLifecycle::Open);
    let copy = world.library.project_inputs(duplicate.id).await.unwrap();
    let members: Vec<Uuid> = copy.desired.sessions.iter().map(|member| member.session_id).collect();
    assert!(
        members.contains(&s1) && members.contains(&s3) && !members.contains(&s2),
        "{members:?}"
    );
    assert_eq!(copy.held_frames.len(), 3, "{:#?}", copy.held_frames);
    for frame in &copy.held_frames {
        assert!(archived.contains(&frame.asset_id), "held at its archive path: {frame:#?}");
    }

    let online = world.library.apply_preview(duplicate.id).await.unwrap();
    assert!(
        !online
            .blockers
            .iter()
            .any(|blocker| matches!(blocker, ApplyBlocker::OriginalOffline { .. })),
        "with the archive online nothing is offline: {:#?}",
        online.blockers
    );
    let away = archive_root.with_file_name("Archive-T7 (unmounted)");
    fs::rename(&archive_root, &away).unwrap();
    world
        .catalog()
        .mark_location_unavailable(archive.id, Availability::Offline, "the archive drive is gone")
        .await
        .unwrap();

    let preview = world.library.apply_preview(duplicate.id).await.unwrap();
    let offline: Vec<Uuid> = preview
        .blockers
        .iter()
        .filter_map(|blocker| match blocker {
            ApplyBlocker::OriginalOffline { location_id, .. } => Some(*location_id),
            _ => None,
        })
        .collect();
    assert_eq!(offline, vec![archive.id; 3], "{:#?}", preview.blockers);
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains("offline")),
        "{refused}"
    );
    assert!(
        world.catalog().apply_inputs(duplicate.id).await.unwrap().installed.is_none(),
        "the first Apply changed nothing"
    );
}

// ── PV-PRJ-SC-05 ─────────────────────────────────────────────────────────────

/// The Apply world's one Project as Home and the Projects list carry it: the
/// two must agree on its Next action.
async fn next_of(world: &World) -> NextAction {
    let mut home = world.library.home_dashboard(&tonight()).await.unwrap();
    assert_eq!(home.projects.len(), 1, "{:#?}", home.projects);
    let project = home.projects.remove(0);
    let rows = world.library.project_rows(&ProjectQuery::default()).await.unwrap();
    let [row] = rows.as_slice() else { panic!("one Projects list row: {rows:#?}") };
    assert_eq!(
        row.work,
        Some(ProjectWork { pending_changes: project.pending_changes, next: project.next.clone() }),
        "the list and Home agree"
    );
    project.next
}

/// PV-PRJ-SC-05 (D-W35): across Home fixtures for each Next state, the Next
/// action is the first applicable rule of PRJ-FR-18 every time. One Project
/// starts with every rule true and satisfies them in order, so each state is
/// read while every later rule still applies.
#[tokio::test]
async fn home_next_is_the_first_applicable_rule_in_every_state() {
    let world = world(ViewMode::Symlinks).await;
    default_site(&world.library).await;
    ha_goal(&world, 50).await;
    let target = world.catalog().project(world.project).await.unwrap().subjects[0].target_id;
    let canceled = Recorder::default();
    canceled.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &canceled).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled));
    world
        .sql(
            "UPDATE projects SET view_mode = 'copies' WHERE id = ?1",
            &[&world.project.to_string()],
        )
        .await;
    world.bump().await;
    let unfinished = ProjectWait::ApplyNotFinished {
        operation_id: report.operation_id,
        outcome: ApplyOutcome::Canceled,
    };

    // Rules 1 to 4 all hold: a candidate session has an Unreviewed frame, the
    // Apply was canceled, the goal is unmet with a window tonight, and
    // changes are pending. Rule 1 wins.
    assert_eq!(
        next_of(&world).await,
        NextAction::ReviewNewFrames {
            sessions: 1,
            context: ReviewContext::ProjectCandidates { project_id: world.project },
            filter: ReviewFilter::Unreviewed,
        },
        "rule 1"
    );

    reviewed(&world).await;
    assert_eq!(
        next_of(&world).await,
        NextAction::WaitsOnUser { step: ProjectStep::View, waits: vec![unfinished] },
        "rule 2 beats rules 3 and 4"
    );

    world.apply().await;
    assert_eq!(
        next_of(&world).await,
        NextAction::PlanTonight { target_ids: vec![target] },
        "rule 3 beats rule 4"
    );

    // The goal met, the View installed and nothing pending: rule 4, open.
    ha_goal(&world, 1).await;
    assert_eq!(next_of(&world).await, NextAction::OpenView, "rule 4 once the View exists");

    world
        .sql(
            "UPDATE projects SET view_mode = 'symlinks' WHERE id = ?1",
            &[&world.project.to_string()],
        )
        .await;
    world.bump().await;
    let home = world.library.home_dashboard(&tonight()).await.unwrap();
    let changes = home.projects[0].pending_changes;
    assert!(changes > 0, "the mode switch is pending");
    assert_eq!(next_of(&world).await, NextAction::ApplyChanges { changes }, "rule 4, apply");

    // Before the first Apply nothing is pending and no View exists.
    let fresh = apply_support::world(ViewMode::Symlinks).await;
    reviewed(&fresh).await;
    assert_eq!(next_of(&fresh).await, NextAction::AddSessions, "rule 4, add sessions");
}

/// PRJ-FR-18 rule 1 (D-W27, D-W35): "N sessions need review" counts the
/// matching sessions that still need review, not their frames: one session
/// holding two Unreviewed frames reads N = 1.
#[tokio::test]
async fn home_next_rule_1_counts_sessions_not_frames() {
    let world = world(ViewMode::Symlinks).await;
    default_site(&world.library).await;
    ha_goal(&world, 50).await;
    let second = "2026-10-14/Ha_002.fits";
    let cards = ["IMAGETYP= 'LIGHT   '", "FILTER  = 'Ha      '"];
    world
        .add_lights(&[(
            second.into(),
            meta("LIGHT", Some("Ha"), 300.0, 0.0, "2026-10-14"),
            apply_support::frame(second, false, &cards),
        )])
        .await;
    let candidate = world.session_of(&world.captures, HA_GAIN_0).await;
    assert_eq!(candidate.asset_ids.len(), 2, "one session, two Unreviewed frames: {candidate:#?}");
    assert_eq!(world.session_of(&world.captures, second).await.id, candidate.id);

    assert_eq!(
        next_of(&world).await,
        NextAction::ReviewNewFrames {
            sessions: 1,
            context: ReviewContext::ProjectCandidates { project_id: world.project },
            filter: ReviewFilter::Unreviewed,
        },
        "one matching session needs review, so N = 1"
    );
}

// ── PRJ-AC-30 ────────────────────────────────────────────────────────────────

/// A location of `role` named `name` holding byte-identical copies of
/// `lights`, registered after the world's and scanned in before the world's
/// sessions are held; its root.
async fn copy_location(
    world: &World,
    name: &str,
    role: LocationRole,
    lights: &[&str],
) -> (Location, PathBuf) {
    let root = world.temp.path().join(name);
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(NativePath::from_path(&root), name.into(), role)
        .await
        .unwrap();
    let metadata: BTreeMap<String, CaptureMetadata> = lights_metadata();
    let files: Vec<(String, CaptureMetadata, Vec<u8>)> = lights
        .iter()
        .map(|light| {
            ((*light).to_owned(), metadata[*light].clone(), fs::read(world.light(light)).unwrap())
        })
        .collect();
    apply_support::scan_files(&world.library, &location, &root, &files).await;
    (location, root)
}

fn lights_metadata() -> BTreeMap<String, CaptureMetadata> {
    lights().into_iter().collect()
}

/// What a frame's record holds: its applicable quality, the Projects and
/// sessions its copies belong to, and how many copies are online.
#[derive(Debug, PartialEq)]
struct FrameRecord {
    quality: ApplicableQuality,
    memberships: Vec<Uuid>,
    available: usize,
}

/// The ids of every copy of the frame whose original is the Captures copy
/// at `light`, as the Trash basis lists them now.
async fn copy_ids(world: &World, light: &str) -> Vec<Uuid> {
    let original = world.asset_at(&world.captures, light).await.id;
    let basis = world.catalog().trash_basis(world.project).await.unwrap();
    let frame = basis
        .frames
        .iter()
        .find(|frame| frame.copies.iter().any(|copy| copy.id == original))
        .unwrap_or_else(|| panic!("{light} has no frame: {:#?}", basis.frames));
    frame.copies.iter().map(|copy| copy.id).collect()
}

/// The record of the frame whose original is the Captures copy at `light`:
/// its memberships are the Projects among `holders` that hold any of its
/// `copies` (read before trashing, so a Trashed copy still names its holder),
/// and the session.
async fn frame_record(
    world: &World,
    light: &str,
    holders: &[Uuid],
    copies: &[Uuid],
) -> FrameRecord {
    let original = world.asset_at(&world.captures, light).await.id;
    let basis = world.catalog().trash_basis(world.project).await.unwrap();
    let frame = basis
        .frames
        .iter()
        .find(|frame| frame.copies.iter().any(|copy| copy.id == original))
        .unwrap_or_else(|| panic!("{light} has no frame: {:#?}", basis.frames));
    let session = world.session_of(&world.captures, light).await.id;
    let mut memberships = vec![session];
    for holder in holders {
        let (_, held) = world.catalog().project_desired_and_held_frames(*holder).await.unwrap();
        if held.iter().any(|held| copies.contains(&held.asset_id)) {
            memberships.push(*holder);
        }
    }
    memberships.sort();
    FrameRecord {
        quality: frame.quality,
        memberships,
        available: frame
            .copies
            .iter()
            .filter(|copy| copy.availability == Availability::Available)
            .count(),
    }
}

/// Make `other`'s View place the `location` copy of the frame at `light`
/// instead of the copy it holds, then Apply: its links read that file.
async fn repoint_to_copy(other: &World, location: &Location, light: &str) {
    let original = other.asset_at(&other.captures, light).await;
    let copy = other.asset_at(location, light).await;
    let project = other.project.to_string();
    let (old, new) = (original.id.to_string(), copy.id.to_string());
    // A capture is keyed by its smallest copy, so the frame is held anew under
    // the other copy's key, with only that copy.
    for (sql, binds) in [
        (
            "INSERT INTO project_captures (project_id, capture_key, session_id, inclusion, \
             basis, quality_when_added, updated_at) SELECT project_id, ?3, session_id, \
             inclusion, basis, quality_when_added, updated_at FROM project_captures \
             WHERE project_id = ?1 AND capture_key = ?2",
            vec![project.clone(), old.clone(), new.clone()],
        ),
        (
            "DELETE FROM project_capture_copies WHERE project_id = ?1 AND asset_id = ?2",
            vec![project.clone(), new.clone()],
        ),
        (
            "INSERT INTO project_capture_copies (project_id, capture_key, asset_id, \
             decision_revision, fingerprint) VALUES (?1, ?2, ?2, CAST(?3 AS INTEGER), ?4)",
            vec![
                project.clone(),
                new,
                copy.decision_revision.to_string(),
                serde_json::to_string(&copy.fingerprint).unwrap(),
            ],
        ),
        (
            "DELETE FROM project_capture_copies WHERE project_id = ?1 AND capture_key = ?2",
            vec![project.clone(), old.clone()],
        ),
        (
            "DELETE FROM project_captures WHERE project_id = ?1 AND capture_key = ?2",
            vec![project, old],
        ),
    ] {
        let binds: Vec<&str> = binds.iter().map(String::as_str).collect();
        other.sql(sql, &binds).await;
    }
    other.bump().await;
    other.apply().await;
}

/// PRJ-AC-30 (D-W43, D-W74, D-W80): four frames with byte-identical extra
/// copies. F1 has one in a Results location. F2, F3 and F4 have one in
/// Captures-B, registered later; F3's B copy is the source of a link in the
/// View of another open Project, F4's the source of a link in the kept View
/// of an Archived Project: only an open Project's View protects a copy. That
/// Project, Veil, holds F4's session and a second session of its own that
/// the Archive moves, so Veil reads Archived while its kept View still
/// links F4's B copy.
///
/// The Trash step offers the Results copy of F1 and the B copies of F2 and
/// F4, each naming the kept A copy, and lists F3's B copy as not selectable;
/// every frame keeps its record, quality and memberships.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario: five Projects and a Trash step")]
async fn duplicate_copies_are_offered_but_one_an_open_view_links_is_not_selectable() {
    let world = catalogued(ViewMode::Symlinks).await;
    let (f1, f2, f3, f4) = (HA[0], HA_GAIN_0, OIII[0], HA[1]);
    let spare = "2026-10-15/Ha_001.fits";
    world
        .add_lights(&[(
            spare.into(),
            meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-15"),
            apply_support::frame(spare, false, &["IMAGETYP= 'LIGHT   '", "FILTER  = 'Ha      '"]),
        )])
        .await;
    let (b, b_root) =
        copy_location(&world, "Captures-B", LocationRole::Captures, &[f2, f3, f4]).await;
    let (_, results_root) = copy_location(&world, "Results", LocationRole::Results, &[f1]).await;
    world.hold(HA[0]).await;
    world.hold(OIII[0]).await;
    world.hold(HA_GAIN_0).await;
    let open = other_project_in(&world, "Sadr region", f3, ViewMode::Symlinks).await;
    repoint_to_copy(&open, &b, f3).await;
    let archived = other_project_in(&world, "Veil", f4, ViewMode::Symlinks).await;
    repoint_to_copy(&archived, &b, f4).await;
    // Veil's second session, which no other Project holds: the Archive moves
    // that one and leaves F4's session, which the open Project holds, in place.
    let ngc = world.catalog().project(world.project).await.unwrap().subjects[0].target_id;
    let veil_own = confirmed(&world, spare, ngc).await;
    add_to(&world, archived.project, &[veil_own.id]).await;
    archived.apply().await;
    archive_selecting(&archived, |offer| offer.kept_by.is_empty()).await;
    let veil = world.library.wrap_up_status(archived.project).await.unwrap();
    assert_eq!(veil.lifecycle, ProjectLifecycle::Archived, "Veil reads Archived, not Closed");
    let b_copy_f4 = b_root.join(f4);
    let kept_links: Vec<PathBuf> = files_below(&archived.parent.join("Veil"))
        .into_iter()
        .filter(|path| fs::read_link(path).is_ok_and(|target| target == b_copy_f4))
        .collect();
    assert_eq!(kept_links.len(), 1, "Veil's kept View links F4's B copy: {kept_links:#?}");
    assert!(kept_links[0].exists(), "and that link resolves");
    world.apply().await;
    past_clean_up(&world).await;
    let trash = bin(&world);
    let holders = [world.project, open.project, archived.project];
    let copies = [
        copy_ids(&world, f1).await,
        copy_ids(&world, f2).await,
        copy_ids(&world, f3).await,
        copy_ids(&world, f4).await,
    ];
    let before = [
        frame_record(&world, f1, &holders, &copies[0]).await,
        frame_record(&world, f2, &holders, &copies[1]).await,
        frame_record(&world, f3, &holders, &copies[2]).await,
        frame_record(&world, f4, &holders, &copies[3]).await,
    ];
    let held_by = |record: &FrameRecord| {
        holders.iter().filter(|holder| record.memberships.contains(holder)).count()
    };
    assert_eq!(
        before.iter().map(held_by).collect::<Vec<_>>(),
        [2, 1, 2, 2],
        "F1 and F4 share a session Veil holds, F3 is also held by the open Project: {before:#?}"
    );
    assert!(before[2].memberships.contains(&open.project), "{before:#?}");
    assert!(before[3].memberships.contains(&archived.project), "{before:#?}");

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();

    let duplicates = group(&review, TrashGroup::DuplicateCopies);
    let extra = |root: &Path, light: &str| NativePath::from_path(&root.join(light));
    let mut offered: Vec<(NativePath, Option<NativePath>)> =
        duplicates.items.iter().map(|item| (item.files[0].clone(), item.kept.clone())).collect();
    offered.sort_by_key(|(path, _)| path.display());
    let mut expected = vec![
        (extra(&results_root, f1), Some(NativePath::from_path(&world.light(f1)))),
        (extra(&b_root, f2), Some(NativePath::from_path(&world.light(f2)))),
        (extra(&b_root, f4), Some(NativePath::from_path(&world.light(f4)))),
    ];
    expected.sort_by_key(|(path, _)| path.display());
    assert_eq!(
        offered, expected,
        "3 duplicate copies, each naming its kept A copy: {duplicates:#?}"
    );
    let size: u64 = expected
        .iter()
        .map(|(path, _)| fs::metadata(path.to_path_buf().unwrap()).unwrap().len())
        .sum();
    assert_eq!(duplicates.size_bytes, size, "{duplicates:#?}");
    let [refusal] = duplicates.refused.as_slice() else { panic!("{duplicates:#?}") };
    assert_eq!(refusal.path, extra(&b_root, f3), "F3's B copy is not selectable");
    assert_eq!(refusal.reason.code, ReasonCode::InProjectView, "{refusal:#?}");
    assert!(refusal.reason.detail.contains("Sadr region"), "{refusal:#?}");
    assert!(!refusal.reason.detail.contains("Veil"), "{refusal:#?}");

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest,
        ticked: vec![TrashGroup::DuplicateCopies],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(report.moved.len(), 3, "{report:#?}");
    assert!(report.refused.is_empty(), "{report:#?}");
    assert!(extra(&b_root, f3).to_path_buf().unwrap().exists(), "F3's B copy stays");
    let after = [
        frame_record(&world, f1, &holders, &copies[0]).await,
        frame_record(&world, f2, &holders, &copies[1]).await,
        frame_record(&world, f3, &holders, &copies[2]).await,
        frame_record(&world, f4, &holders, &copies[3]).await,
    ];
    for (index, (before, after)) in before.iter().zip(&after).enumerate() {
        let one_fewer = usize::from(index != 2);
        assert_eq!(after.quality, before.quality, "F{} keeps its quality", index + 1);
        assert_eq!(after.memberships, before.memberships, "F{} keeps its memberships", index + 1);
        assert_eq!(after.available, before.available - one_fewer, "F{}: {after:#?}", index + 1);
    }
}
