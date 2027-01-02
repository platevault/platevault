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
        temp: apply_support::home_tempdir(),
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

#[path = "project_acceptance/part_01.rs"]
mod part_01;

#[path = "project_acceptance/part_02.rs"]
mod part_02;
