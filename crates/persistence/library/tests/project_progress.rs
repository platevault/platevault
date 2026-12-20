// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project goal progress (spec 065: PRJ-FR-03, PRJ-FR-04, PRJ-FR-21, PRJ-AC-01,
//! PRJ-AC-03, PRJ-AC-07, PRJ-AC-26; root FR-019, FR-023; D-W36, D-W44, D-W94,
//! D-W96). "in project" counts the frames of the sessions the Project holds
//! (`project_sessions`), each content-identical frame once, minus the
//! Project's exclusions, Library rejections, Trashed frames and frames the
//! quality bar does not admit. "captured" adds the frames of its
//! suggestions, Trashed frames aside, so "in project" never exceeds
//! "captured". Sessions join through the membership writer once Ready and
//! settled. Fixture files are real and only read, except where a scenario
//! rewrites or trashes one.
#![cfg(unix)]

#[path = "support/membership.rs"]
mod membership_support;
mod support;

use std::collections::BTreeMap;
use std::path::Path;

use membership_support::{add, admit, hold, remove};
use persistence_library::{
    Catalog, LocationRegistration, ProgressBasis, SessionQuery, SourceProbe, TrashedFrame,
};
use platevault_model::EvidenceItem;
use platevault_model::{
    reasons, Asset, AssociationState, Camera, CaptureKey, CaptureMetadata, ColorKind, DecodedBasis,
    Equipment, FrameChoice, GoalInput, GoalProgress, GoalSpec, GoalTally, GroupingResult,
    ImageFormat, InputBasis, Location, LocationRole, MaskCounts, MeasurementMethod,
    MeasurementOutcome, MeasurementRecord, MetricId, MetricValue, Microseconds, NativePath,
    OpticsSignature, PlaneBasis, Project, ProjectInput, ProjectLifecycle, Provenance, Quality,
    QualityCriterion, RigVersion, RotatorPresence, RunState, SampleFormat, SaturationBasis,
    SaturationSource, Scaling, ScanFile, ScanObservation, ScanProgress, ScanState, Session,
    SessionCandidate, SubjectInput, TargetRecord, Units, VolumeKind,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::*;
use time::macros::date;
use time::Date;
use uuid::Uuid;

const HA: [&str; 4] = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits", "Ha_004.fits"];
const OIII: [&str; 2] = ["OIII_001.fits", "OIII_002.fits"];

/// The built-in method whose valid records a median-FWHM bar reads.
fn method() -> MeasurementMethod {
    MeasurementMethod::new("platevault.stars", 1)
}

fn rig() -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: "RedCat 51".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

/// A confirmed rig of `camera` behind a `focal_mm` telescope named `name`.
fn equipment(name: &str, camera: &str, focal_mm: f64, pixel_um: f64) -> Equipment {
    Equipment {
        name: name.into(),
        camera: Some(camera.into()),
        telescope: Some(name.into()),
        focal_length_mm: Some(focal_mm),
        pixel_size_um: Some(pixel_um),
        ..rig()
    }
}

fn seconds(value: u64) -> Microseconds {
    Microseconds::from_whole_seconds(value).unwrap()
}

/// `frames` light frames of 300 s each with known exposure and image type.
fn frames(frames: u64) -> GoalTally {
    GoalTally { frames, seconds: seconds(frames * 300), ..GoalTally::default() }
}

fn integration(target: Uuid, channel: &str, goal_seconds: u64) -> GoalInput {
    GoalInput {
        target_id: target,
        group_id: None,
        goal: GoalSpec::Integration {
            channel: Some(channel.into()),
            goal_seconds,
            quality_bars: Vec::new(),
        },
    }
}

fn frame_count(target: Uuid, channel: &str, goal_frames: u64) -> GoalInput {
    GoalInput {
        target_id: target,
        group_id: None,
        goal: GoalSpec::FrameCount {
            channel: Some(channel.into()),
            goal_frames,
            quality_bars: Vec::new(),
        },
    }
}

/// `input` with `bars` as its own quality bars.
fn barred(mut input: GoalInput, bars: &[QualityCriterion]) -> GoalInput {
    match &mut input.goal {
        GoalSpec::Integration { quality_bars, .. } | GoalSpec::FrameCount { quality_bars, .. } => {
            *quality_bars = bars.to_vec();
        }
    }
    input
}

struct World {
    fx: Fixture,
    catalog: Catalog,
    location: Location,
    /// A second Captures location holding byte-identical copies, when asked.
    backup: Option<Location>,
    ngc: TargetRecord,
    m81: TargetRecord,
    redcat: Equipment,
}

/// Four Ha and two OIII frames of NGC 7000 on the `RedCat`, one session per
/// filter, both confirmed. `extra` files are written and scanned with them;
/// each of `copies` is copied byte for byte to a NAS location, scanned first.
async fn world(extra: &[(&str, &str)], copies: &[&str]) -> World {
    let fx = Fixture::new();
    let mut names: Vec<&str> = HA.iter().chain(OIII.iter()).copied().collect();
    for name in &names {
        fx.write(name, format!("frame {name}").as_bytes());
    }
    for (name, bytes) in extra {
        fx.write(name, bytes.as_bytes());
        names.push(name);
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let backup = if copies.is_empty() {
        None
    } else {
        let nas = fx.temp.path().join("NAS");
        std::fs::create_dir_all(&nas).unwrap();
        for name in copies {
            std::fs::copy(fx.root.join(name), nas.join(name)).unwrap();
        }
        let backup = register_folder(&catalog, &nas, "NAS").await;
        let files: Vec<_> = copies.iter().map(|name| (*name, metadata_for(name))).collect();
        scan_folder(&catalog, &backup, &nas, &files).await;
        Some(backup)
    };
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let m81 = catalog.save_target(&target("M 81", "m 81"), None).await.unwrap();
    let redcat = catalog.save_equipment(&rig(), None).await.unwrap();
    let world = World { fx, catalog, location, backup, ngc, m81, redcat };
    for name in [HA[0], OIII[0]] {
        world.retarget(name, world.ngc.candidate.id).await;
        let session = world.session(name).await;
        world
            .catalog
            .confirm_equipment(&[expected_session(&session)], world.redcat.id)
            .await
            .unwrap();
    }
    world
}

/// A Captures location on the existing folder `root`.
async fn register_folder(catalog: &Catalog, root: &Path, name: &str) -> Location {
    let registration = LocationRegistration {
        name: name.into(),
        path: NativePath::from_path(root),
        role: LocationRole::Captures,
        identity: folder_identity(root).unwrap(),
        volume_kind: VolumeKind::Local,
    };
    catalog.register_location(&registration).await.unwrap()
}

/// A complete scan of the files in a second location, each with the
/// metadata its header records.
async fn scan_folder(
    catalog: &Catalog,
    location: &Location,
    root: &Path,
    files: &[(&str, CaptureMetadata)],
) {
    scan_folder_grouped(catalog, location, root, files, group).await;
}

/// [`scan_folder`] with the sessions its `grouping` forms.
async fn scan_folder_grouped(
    catalog: &Catalog,
    location: &Location,
    root: &Path,
    files: &[(&str, CaptureMetadata)],
    grouping: fn(&[Asset]) -> GroupingResult,
) {
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let files = files
        .iter()
        .map(|(name, metadata)| ScanFile {
            relative_path: NativePath::from_path(Path::new(name)),
            fingerprint: file_fingerprint(&root.join(name)).unwrap(),
            format: ImageFormat::Fits,
            metadata: metadata.clone(),
        })
        .collect();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: folder_identity(root).unwrap(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            grouping,
        )
        .await
        .unwrap();
}

impl World {
    async fn asset(&self, name: &str) -> Asset {
        by_name(&self.catalog.location_assets(self.location.id).await.unwrap(), name).clone()
    }

    async fn session(&self, name: &str) -> Session {
        session_holding(&self.catalog, self.asset(name).await.id).await
    }

    /// Confirm the Target of the session holding `name`.
    async fn retarget(&self, name: &str, target: Uuid) {
        let session = self.session(name).await;
        self.catalog.associate_target(&[expected_session(&session)], target).await.unwrap();
    }

    async fn project(&self, goals: Vec<GoalInput>) -> Project {
        let input = ProjectInput {
            name: "NGC 7000 HOO".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: self.ngc.candidate.id, name: None }],
            rig_ids: vec![self.redcat.id],
            goals,
        };
        self.catalog.create_project(&input).await.unwrap()
    }

    /// The Project's choice for the frames at `names`, at its current
    /// revision.
    async fn choose(&self, project: Uuid, names: &[&str], choice: FrameChoice) {
        let mut keys = Vec::new();
        for name in names {
            keys.push(self.asset(name).await.id);
        }
        let revision = self.catalog.project_desired(project).await.unwrap().revision;
        self.catalog.set_project_frames(project, revision, &keys, choice).await.unwrap();
    }

    /// Move one frame to the fixture's OS Trash and record it Trashed.
    async fn trash(&self, name: &str) {
        let asset = self.asset(name).await;
        let source = self.fx.root.join(name);
        let sha256 = sha_of(&source);
        let bin = self.fx.temp.path().join("Trash");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::rename(&source, bin.join(name)).unwrap();
        let frame = TrashedFrame { asset_id: asset.id, sha256 };
        self.catalog.record_trashed(Uuid::new_v4(), &[frame]).await.unwrap();
    }

    async fn set_quality(&self, name: &str, quality: Quality) {
        let asset = self.asset(name).await;
        self.catalog.set_quality(&[expected(&asset)], quality, DiskProbe).await.unwrap();
    }

    async fn progress(&self, project: Uuid) -> ProgressBasis {
        self.catalog.project_progress_basis(project, &method()).await.unwrap()
    }
}

/// The session that holds `asset`.
async fn session_holding(catalog: &Catalog, asset: Uuid) -> Session {
    let summaries = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    summaries.into_iter().map(|s| s.session).find(|s| s.asset_ids.contains(&asset)).unwrap()
}

fn goal<'a>(basis: &'a ProgressBasis, channel: &str) -> &'a GoalProgress {
    basis.goals.iter().find(|progress| progress.goal.goal.channel() == Some(channel)).unwrap()
}

/// FR-023: no goal ever shows "in project" above "captured".
fn assert_never_exceeds(basis: &ProgressBasis) {
    for progress in &basis.goals {
        let (inside, all) = (&progress.in_project, &progress.captured);
        assert!(inside.frames <= all.frames, "{progress:#?}");
        assert!(inside.seconds <= all.seconds, "{progress:#?}");
        assert!(inside.unknown_exposure_frames <= all.unknown_exposure_frames, "{progress:#?}");
        assert!(inside.unknown_image_type_frames <= all.unknown_image_type_frames, "{progress:#?}");
    }
}

/// A measurement record of `asset` on its current bytes: a median FWHM, an
/// unavailable one (`None`), or a failed frame.
fn record(
    asset: &Asset,
    path: &Path,
    run: Uuid,
    sequence: u64,
    fwhm: Option<f64>,
    failed: bool,
) -> MeasurementRecord {
    let method = method();
    let mut fingerprint = asset.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha_of(path));
    let outcome = if failed {
        MeasurementOutcome::Failed {
            code: platevault_model::MeasurementFailureCode::UnsupportedFormat,
            parameters: BTreeMap::new(),
        }
    } else {
        let value = match fwhm {
            Some(value) => MetricValue::measured(MetricId::FwhmMedian, Units::Px, value, &method),
            None => MetricValue::unavailable(
                MetricId::FwhmMedian,
                Units::Px,
                reasons::NO_FITTED_STARS,
                &method,
            ),
        };
        MeasurementOutcome::Measured {
            metrics: vec![value],
            stars: Vec::new(),
            masks: MaskCounts::default(),
            truncated: false,
        }
    };
    MeasurementRecord {
        id: Uuid::new_v4(),
        asset_id: asset.id,
        run_id: run,
        method,
        dequeue_sequence: sequence,
        basis: InputBasis {
            fingerprint,
            container: ImageFormat::Fits,
            decoded: Some(DecodedBasis {
                plane: PlaneBasis::Mono,
                plane_count: 1,
                sample_format: SampleFormat::Int16,
                scaling: Scaling { zero: 32768.0, scale: 1.0 },
                blank: None,
                width: 8,
                height: 8,
                saturation: SaturationBasis {
                    level: Some(65535.0),
                    source: SaturationSource::TypeMaximum,
                },
            }),
        },
        outcome,
        measured_at: "2026-10-07T10:00:00Z".into(),
    }
}

/// PRJ-FR-04, D-W44, root FR-019: the sessions the Project holds count; its
/// exclusion, a Library rejection and a Trashed frame leave "in project",
/// and only the Trashed one leaves "captured". A Ready session it doesn't
/// hold yet is captured only, and progress reads the committed edits.
#[tokio::test]
async fn in_project_counts_held_sessions_minus_exclusions_rejects_trashed() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project = world.project(vec![integration(ngc, "Ha", 3600)]).await;
    let ha = world.session(HA[0]).await.id;
    admit(&world.catalog, ha, Quality::Usable).await;
    let before = world.progress(project.id).await;
    assert_eq!(goal(&before, "Ha").in_project, GoalTally::default(), "a suggestion is not held");
    assert_eq!(goal(&before, "Ha").captured, frames(4), "the suggestion's frames are captured");

    add(&world.catalog, project.id, ha, world.redcat.id).await.unwrap();
    world.choose(project.id, &[HA[0]], FrameChoice::Exclude).await;
    world.set_quality(HA[1], Quality::Unusable).await;
    world.trash(HA[2]).await;
    let progress = world.progress(project.id).await;
    let row = goal(&progress, "Ha");
    assert_eq!(row.in_project, frames(1), "only Ha_004 is left in project");
    assert_eq!(row.captured, frames(3), "the excluded and rejected frames are still captured");
    let committed = world.catalog.project_desired(project.id).await.unwrap().revision;
    assert_eq!((progress.project_id, progress.revision), (project.id, committed));
    world.catalog.close().await.unwrap();
}

/// D-W124: held goal attribution follows an agreeing current Target association,
/// not only a user's explicit confirmation or the Target used when the session joined.
#[tokio::test]
async fn held_session_attribution_ignores_a_stored_suggestion() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let m81 = world.m81.candidate.id;
    let project = world
        .catalog
        .create_project(&ProjectInput {
            name: "Two subjects".into(),
            notes: None,
            subjects: vec![
                SubjectInput { target_id: ngc, name: None },
                SubjectInput { target_id: m81, name: None },
            ],
            rig_ids: vec![world.redcat.id],
            goals: vec![frame_count(ngc, "Ha", 2), frame_count(m81, "Ha", 2)],
        })
        .await
        .unwrap();
    let session = world.session(HA[0]).await;
    hold(&world.catalog, project.id, session.id, world.redcat.id).await;

    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
            .await
            .unwrap();
    let evidence = serde_json::to_string(&[
        EvidenceItem::Alias { normalized: "m 81".into(), agrees: true },
        EvidenceItem::Footprint { overlap: 1.0, qualified: true },
    ])
    .unwrap();
    sqlx::query(
        "UPDATE associations SET target_id = ?1, state = 'suggested', evidence = ?2 \
         WHERE session_id = ?3 AND kind = 'target'",
    )
    .bind(m81.to_string())
    .bind(evidence)
    .bind(session.id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let basis = world.catalog.project_progress_basis(project.id, &method()).await.unwrap();
    let ngc_subject = project.subjects.iter().find(|subject| subject.target_id == ngc).unwrap().id;
    let m81_subject = project.subjects.iter().find(|subject| subject.target_id == m81).unwrap().id;
    let tally = |subject_id| {
        basis
            .goals
            .iter()
            .find(|progress| progress.goal.subject_id == subject_id)
            .unwrap()
            .in_project
            .frames
    };
    // D-W124: a stored row never moves attribution; these frames have no
    // pointing, so they stay on the Target they joined on.
    assert_eq!(tally(ngc_subject), 4, "the joined Target keeps the held frames");
    assert_eq!(tally(m81_subject), 0, "a stored suggestion attributes nothing");
    world.catalog.close().await.unwrap();
}

/// VSEL-AC-17, PRJ-FR-31: a Project of two subjects on one rig holds each
/// subject's session in its own framing group, and each subject's goals
/// count only its own subject's frames.
#[tokio::test]
async fn two_subjects_on_one_rig_hold_separate_groups_with_their_own_goals() {
    let world = world(&[], &[]).await;
    let (ngc, m81) = (world.ngc.candidate.id, world.m81.candidate.id);
    world.retarget(OIII[0], m81).await;
    let project = world
        .catalog
        .create_project(&ProjectInput {
            name: "Two subjects".into(),
            notes: None,
            subjects: vec![
                SubjectInput { target_id: ngc, name: None },
                SubjectInput { target_id: m81, name: None },
            ],
            rig_ids: vec![world.redcat.id],
            goals: vec![
                frame_count(ngc, "Ha", 4),
                frame_count(ngc, "OIII", 2),
                frame_count(m81, "Ha", 4),
                frame_count(m81, "OIII", 2),
            ],
        })
        .await
        .unwrap();
    let (ha, oiii) = (world.session(HA[0]).await.id, world.session(OIII[0]).await.id);
    hold(&world.catalog, project.id, ha, world.redcat.id).await;
    let desired = hold(&world.catalog, project.id, oiii, world.redcat.id).await;

    assert_eq!(desired.groups.len(), 2, "one group per subject");
    let group_of = |session: Uuid| {
        desired.sessions.iter().find(|member| member.session_id == session).unwrap().group_id
    };
    assert_ne!(group_of(ha), group_of(oiii));
    for (session, subject) in [(ha, ngc), (oiii, m81)] {
        let group = desired.groups.iter().find(|group| group.id == group_of(session)).unwrap();
        assert_eq!(group.subject_ids, [subject], "the group reads its session's subject");
    }

    let basis = world.catalog.project_progress_basis(project.id, &method()).await.unwrap();
    let in_project = |subject: Uuid, channel: &str| {
        let subject_id = project
            .subjects
            .iter()
            .find(|subject_row| subject_row.target_id == subject)
            .unwrap()
            .id;
        basis
            .goals
            .iter()
            .find(|progress| {
                progress.goal.subject_id == subject_id
                    && progress.goal.goal.channel() == Some(channel)
            })
            .unwrap()
            .in_project
            .frames
    };
    assert_eq!(in_project(ngc, "Ha"), 4, "NGC counts its own Ha frames");
    assert_eq!(in_project(m81, "OIII"), 2, "M 81 counts its own OIII frames");
    assert_eq!(in_project(ngc, "OIII"), 0, "NGC counts none of M 81's frames");
    assert_eq!(in_project(m81, "Ha"), 0, "M 81 counts none of NGC's frames");
    world.catalog.close().await.unwrap();
}
/// PRJ-FR-04, PRJ-FR-09: "captured" is the frames of the Project's own
/// sessions plus its suggestions'. A session it removes is a suggestion
/// again; one re-confirmed as another Target is neither, until it is
/// confirmed back and added again.
#[tokio::test]
async fn captured_is_suggestions_plus_held_sessions() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project = world.project(vec![frame_count(ngc, "OIII", 2)]).await;
    let oiii = world.session(OIII[0]).await.id;
    admit(&world.catalog, oiii, Quality::Usable).await;
    let tally = |progress: &ProgressBasis| {
        let row = goal(progress, "OIII");
        (row.in_project.frames, row.captured.frames)
    };
    assert_eq!(tally(&world.progress(project.id).await), (0, 2), "a suggestion only is captured");

    add(&world.catalog, project.id, oiii, world.redcat.id).await.unwrap();
    assert_eq!(tally(&world.progress(project.id).await), (2, 2));

    remove(&world.catalog, project.id, oiii).await;
    assert_eq!(tally(&world.progress(project.id).await), (0, 2), "a suggestion again");

    world.retarget(OIII[0], world.m81.candidate.id).await;
    assert_eq!(tally(&world.progress(project.id).await), (0, 0), "neither held nor suggested");

    world.retarget(OIII[0], ngc).await;
    add(&world.catalog, project.id, oiii, world.redcat.id).await.unwrap();
    assert_eq!(tally(&world.progress(project.id).await), (2, 2), "added again, it counts again");
    world.catalog.close().await.unwrap();
}

/// FR-023, PRJ-FR-21: whatever the Project holds, excludes or removes and
/// whatever the Library rejects, re-confirms or Trashes, with a bar, no goal
/// shows "in project" above "captured".
#[tokio::test]
async fn in_project_never_exceeds_captured() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project = world
        .project(vec![
            barred(integration(ngc, "Ha", 3600), &[QualityCriterion::UsableOnly]),
            barred(frame_count(ngc, "OIII", 10), &[QualityCriterion::UsableOnly]),
        ])
        .await;
    assert_never_exceeds(&world.progress(project.id).await);
    let (ha, oiii) = (world.session(HA[0]).await.id, world.session(OIII[0]).await.id);
    hold(&world.catalog, project.id, ha, world.redcat.id).await;
    admit(&world.catalog, oiii, Quality::Usable).await;
    assert_never_exceeds(&world.progress(project.id).await);
    add(&world.catalog, project.id, oiii, world.redcat.id).await.unwrap();
    world.choose(project.id, &[HA[1]], FrameChoice::Exclude).await;
    world.set_quality(HA[0], Quality::Unusable).await;
    world.set_quality(OIII[0], Quality::Unusable).await;
    assert_never_exceeds(&world.progress(project.id).await);
    world.retarget(OIII[0], world.m81.candidate.id).await;
    assert_never_exceeds(&world.progress(project.id).await);
    world.trash(HA[2]).await;
    remove(&world.catalog, project.id, ha).await;
    let progress = world.progress(project.id).await;
    assert_never_exceeds(&progress);
    assert_eq!(goal(&progress, "OIII").in_project.frames, 1, "the Usable OIII frame it holds");
    world.catalog.close().await.unwrap();
}

/// PRJ-AC-26, D-W94, D-W96: a session the Project holds whose Target is
/// re-confirmed as another Target keeps counting toward the joined subject.
#[tokio::test]
async fn reconfirmed_held_session_counts_in_both() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let m81 = world.m81.candidate.id;
    let project = world.project(vec![integration(ngc, "Ha", 3600)]).await;
    let ha = world.session(HA[0]).await.id;
    hold(&world.catalog, project.id, ha, world.redcat.id).await;
    world.retarget(HA[0], m81).await;
    let candidates = world.catalog.project_candidates(project.id).await.unwrap();
    assert!(candidates.iter().all(|c| c.session_id != ha), "no longer a candidate");
    let desired = world.catalog.project_desired(project.id).await.unwrap();
    assert!(desired.sessions.iter().any(|member| member.session_id == ha), "it stays held");
    let progress = world.progress(project.id).await;
    assert_eq!(goal(&progress, "Ha").in_project, frames(4));
    assert_eq!(goal(&progress, "Ha").captured, frames(4));
    assert_never_exceeds(&progress);
    world.catalog.close().await.unwrap();
}

/// PRJ-AC-03, D-W36: a goal is met from "in project" only; captured frames
/// never meet it, and a met goal leaves the Project open.
#[tokio::test]
async fn goal_met_uses_in_project_only() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project =
        world.project(vec![integration(ngc, "Ha", 1200), frame_count(ngc, "OIII", 2)]).await;
    let (ha, oiii) = (world.session(HA[0]).await.id, world.session(OIII[0]).await.id);
    admit(&world.catalog, ha, Quality::Usable).await;
    admit(&world.catalog, oiii, Quality::Usable).await;
    let progress = world.progress(project.id).await;
    let row = goal(&progress, "Ha");
    assert_eq!(row.captured, frames(4), "the captured frames would meet it");
    assert!(!row.met && !goal(&progress, "OIII").met);

    add(&world.catalog, project.id, ha, world.redcat.id).await.unwrap();
    add(&world.catalog, project.id, oiii, world.redcat.id).await.unwrap();
    world.choose(project.id, &[HA[0]], FrameChoice::Exclude).await;
    let progress = world.progress(project.id).await;
    let row = goal(&progress, "Ha");
    assert_eq!((row.in_project.seconds, row.captured.seconds), (seconds(900), seconds(1200)));
    assert!(!row.met, "900 s in project of 1200 s");
    assert!(goal(&progress, "OIII").met);

    world.choose(project.id, &[HA[0]], FrameChoice::FollowLibrary).await;
    let progress = world.progress(project.id).await;
    assert!(goal(&progress, "Ha").met, "1200 s in project");
    let desired = world.catalog.project_desired(project.id).await.unwrap();
    assert_eq!(desired.lifecycle, ProjectLifecycle::Open, "met goals never close the Project");
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-03, PRJ-AC-07: a Usable-only bar admits only Usable frames, even
/// ones the Project includes explicitly. Captured stays.
#[tokio::test]
async fn quality_bar_usable_only_admits_only_usable_frames() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project = world
        .project(vec![barred(integration(ngc, "Ha", 3600), &[QualityCriterion::UsableOnly])])
        .await;
    let ha = world.session(HA[0]).await.id;
    world.set_quality(HA[0], Quality::Usable).await;
    admit(&world.catalog, ha, Quality::Unusable).await;
    add(&world.catalog, project.id, ha, world.redcat.id).await.unwrap();
    world.choose(project.id, &HA[1..], FrameChoice::Include).await;
    let progress = world.progress(project.id).await;
    let row = goal(&progress, "Ha");
    assert_eq!(row.quality_bars, [QualityCriterion::UsableOnly]);
    assert_eq!((row.in_project, row.captured, row.unknown_for_bar), (frames(1), frames(4), 0));
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-03, D-W90: a quality bar belongs to its goal. Two goals on the same
/// subject and channel, one with a Usable-only bar and one without, count the
/// same held frames differently: the bar limits only its own goal.
#[tokio::test]
async fn quality_bar_limits_only_its_own_goal() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project = world
        .project(vec![
            barred(integration(ngc, "Ha", 3600), &[QualityCriterion::UsableOnly]),
            frame_count(ngc, "Ha", 10),
        ])
        .await;
    let ha = world.session(HA[0]).await.id;
    world.set_quality(HA[0], Quality::Usable).await;
    admit(&world.catalog, ha, Quality::Unusable).await;
    add(&world.catalog, project.id, ha, world.redcat.id).await.unwrap();
    world.choose(project.id, &HA[1..], FrameChoice::Include).await;
    let progress = world.progress(project.id).await;
    let of_kind =
        |kind: &str| progress.goals.iter().find(|row| row.goal.goal.kind_name() == kind).unwrap();
    let (barred_goal, plain) = (of_kind("integration"), of_kind("frame_count"));
    assert_eq!(barred_goal.quality_bars, [QualityCriterion::UsableOnly]);
    assert_eq!(barred_goal.in_project, frames(1), "only the Usable frame passes its bar");
    assert_eq!(plain.quality_bars, [], "the plain goal has no bar");
    assert_eq!(plain.in_project, frames(4), "the other goal's bar does not limit it");
    world.catalog.close().await.unwrap();
}

// --- Median-FWHM bar in arcseconds (PRJ-FR-03) ------------------------------

/// An Ha light on `camera` whose header records FOCALLEN `focal_mm`, XPIXSZ
/// `pixel_um` (the binned pixel, as `MaxIm DL` and N.I.N.A. write it),
/// XBINNING/YBINNING `binning` and the binned frame size.
fn light_with_optics(
    name: &str,
    camera: &str,
    focal_mm: Option<f64>,
    pixel_um: f64,
    binning: u32,
) -> CaptureMetadata {
    CaptureMetadata {
        camera: Some(camera.into()),
        focal_length_mm: focal_mm,
        pixel_size_um: Some(pixel_um),
        binning_x: Some(binning),
        binning_y: Some(binning),
        width: Some(6248 / binning),
        height: Some(4176 / binning),
        ..metadata_for(name)
    }
}

/// The median FWHM in pixels that reads `arcsec` at `focal_mm` and
/// `pixel_um`, written out here rather than through the code under test.
fn fwhm_px(arcsec: f64, focal_mm: f64, pixel_um: f64) -> f64 {
    arcsec / (pixel_um / 1000.0 / focal_mm * 206_264.806)
}

/// PRJ-FR-03, PRJ-AC-07: the median-FWHM bar is set and read in arcseconds.
/// Each frame's pixel median converts through its own pixel scale (FOCALLEN
/// and XPIXSZ, which already includes binning), so a 2.5″ bar admits 2.4″ and
/// refuses 2.6″ on two rigs of different scale, and a bin-2 frame is not
/// doubled. A frame without FOCALLEN, a failed frame and an unmeasured one
/// read unknown and count toward no goal; another method version is no
/// evidence. Captured stays.
#[tokio::test]
async fn fwhm_bar_in_arcseconds_converts_through_each_frames_pixel_scale() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let limit = QualityCriterion::MaxFwhmMedian { max_arcsec: 2.5 };
    assert_eq!(
        serde_json::to_value(&limit).unwrap(),
        serde_json::json!({ "criterion": "max_fwhm_median", "maxArcsec": 2.5 }),
        "the bar crosses IPC in arcseconds",
    );
    let project = world
        .project(vec![barred(integration(ngc, "Ha", 3600), std::slice::from_ref(&limit))])
        .await;

    // Esprit 100 at 550 mm on an ASI6200MM (3.76 µm, 1.41″/px), at bin 1 and
    // bin 2 (XPIXSZ 7.52 µm); FRA400 at 400 mm on an ASI183MM (2.4 µm,
    // 1.24″/px).
    let (esprit, fra) = ("ASI6200MM", "ASI183MM");
    let lights: [(&str, CaptureMetadata, Option<f64>, bool); 8] = [
        (
            "E_24.fits",
            light_with_optics("E_24", esprit, Some(550.0), 3.76, 1),
            Some(fwhm_px(2.4, 550.0, 3.76)),
            false,
        ),
        (
            "E_26.fits",
            light_with_optics("E_26", esprit, Some(550.0), 3.76, 1),
            Some(fwhm_px(2.6, 550.0, 3.76)),
            false,
        ),
        (
            "E_bin2_24.fits",
            light_with_optics("E_bin2", esprit, Some(550.0), 7.52, 2),
            Some(fwhm_px(2.4, 550.0, 7.52)),
            false,
        ),
        ("E_failed.fits", light_with_optics("E_failed", esprit, Some(550.0), 3.76, 1), None, true),
        (
            "E_unmeasured.fits",
            light_with_optics("E_unmeasured", esprit, Some(550.0), 3.76, 1),
            None,
            false,
        ),
        (
            "F_24.fits",
            light_with_optics("F_24", fra, Some(400.0), 2.4, 1),
            Some(fwhm_px(2.4, 400.0, 2.4)),
            false,
        ),
        (
            "F_26.fits",
            light_with_optics("F_26", fra, Some(400.0), 2.4, 1),
            Some(fwhm_px(2.6, 400.0, 2.4)),
            false,
        ),
        ("F_no_focal.fits", light_with_optics("F_no_focal", fra, None, 2.4, 1), Some(1.0), false),
    ];
    let root = world.fx.temp.path().join("Rigs");
    std::fs::create_dir_all(&root).unwrap();
    for (name, ..) in &lights {
        std::fs::write(root.join(name), format!("light {name}")).unwrap();
    }
    let rigs = register_folder(&world.catalog, &root, "Rigs").await;
    let files: Vec<_> = lights.iter().map(|(name, meta, ..)| (*name, meta.clone())).collect();
    scan_folder(&world.catalog, &rigs, &root, &files).await;
    let assets = world.catalog.location_assets(rigs.id).await.unwrap();

    for (first, rig) in [
        ("E_24.fits", equipment("Esprit 100", esprit, 550.0, 3.76)),
        ("F_24.fits", equipment("FRA400", fra, 400.0, 2.4)),
    ] {
        let rig = world.catalog.save_equipment(&rig, None).await.unwrap();
        let session = session_holding(&world.catalog, by_name(&assets, first).id).await;
        world.catalog.associate_target(&[expected_session(&session)], ngc).await.unwrap();
        let session = session_holding(&world.catalog, by_name(&assets, first).id).await;
        world.catalog.confirm_equipment(&[expected_session(&session)], rig.id).await.unwrap();
        hold(&world.catalog, project.id, session.id, rig.id).await;
    }

    let ids: Vec<Uuid> = lights.iter().map(|(name, ..)| by_name(&assets, name).id).collect();
    let run = world.catalog.begin_measurement_run(&method(), &ids, 0).await.unwrap();
    for (sequence, (name, _, fwhm, failed)) in lights.iter().enumerate() {
        let asset = by_name(&assets, name);
        let record =
            record(asset, &root.join(name), run.operation_id, sequence as u64 + 1, *fwhm, *failed);
        let epoch = world.catalog.content_identity(asset.id).await.unwrap().epoch;
        world.catalog.record_measurement_read(run.operation_id, &record, epoch).await.unwrap();
    }
    world.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();

    let progress = world.progress(project.id).await;
    let row = goal(&progress, "Ha");
    assert_eq!(row.quality_bars, [limit], "the bar is stored in arcseconds");
    assert_eq!(row.in_project, frames(3), "2.4″ on each rig and at bin 2 count; 2.6″ does not");
    assert_eq!(
        row.unknown_for_bar, 3,
        "no FOCALLEN, a failed and an unmeasured frame read unknown"
    );
    assert_eq!(row.captured, frames(8), "every held frame is captured, whatever the bar");
    assert_eq!(
        row.below_bar.frames, 2,
        "the 2.6″ frames are below bar; unmeasured ones are unknown, not below"
    );

    // Another method version's record is not valid evidence.
    let other = MeasurementMethod::new("platevault.stars", 2);
    let stale = world.catalog.project_progress_basis(project.id, &other).await.unwrap();
    assert_eq!((goal(&stale, "Ha").in_project.frames, goal(&stale, "Ha").unknown_for_bar), (0, 8));
    assert_eq!(goal(&stale, "Ha").below_bar.frames, 0);
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-04: a byte-identical copy in another location and a byte-identical
/// duplicate file count once, suggested or held.
#[tokio::test]
async fn content_identical_frame_counts_once() {
    let world = world(&[("Ha_dup.fits", "frame Ha_001.fits")], &[HA[1]]).await;
    let backup = world.backup.as_ref().unwrap().id;
    let copy = world.catalog.location_assets(backup).await.unwrap().remove(0);
    for id in [
        world.asset(HA[0]).await.id,
        world.asset("Ha_dup.fits").await.id,
        world.asset(HA[1]).await.id,
        copy.id,
    ] {
        world.catalog.verify_digest(id, DiskProbe).await.unwrap();
    }
    let ngc = world.ngc.candidate.id;
    let project = world.project(vec![integration(ngc, "Ha", 3600)]).await;
    let ha = world.session(HA[0]).await.id;
    admit(&world.catalog, ha, Quality::Usable).await;
    let before = world.progress(project.id).await;
    assert_eq!(goal(&before, "Ha").captured, frames(4), "six Ha files, four frames");

    add(&world.catalog, project.id, ha, world.redcat.id).await.unwrap();
    let progress = world.progress(project.id).await;
    assert_eq!(goal(&progress, "Ha").in_project, frames(4));
    assert_eq!(goal(&progress, "Ha").captured, frames(4));
    world.catalog.close().await.unwrap();
}

/// One unfiltered 300 s light, its session confirmed on a rig of `kind` and
/// header camera `header`; `other` also selects a second rig of that kind on
/// the same camera name. Returns the filterless goal's captured and in-project
/// tallies.
async fn unfiltered_light(
    kind: Option<ColorKind>,
    header: Option<&str>,
    other: Option<ColorKind>,
) -> (GoalTally, GoalTally) {
    let fx = Fixture::new();
    fx.write("Light_001.fits", b"unfiltered light");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = register_folder(&catalog, &fx.root, "Captures").await;
    let metadata = CaptureMetadata {
        image_type: Some("LIGHT".into()),
        exposure_seconds: Some(300.0),
        camera: header.map(Into::into),
        date_local: Some("2026-09-12T23:00:00".into()),
        ..CaptureMetadata::default()
    };
    scan_folder(&catalog, &location, &fx.root, &[("Light_001.fits", metadata)]).await;
    let target = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let confirmed =
        Equipment { color_kind: kind, ..equipment("Confirmed", "CommonCam", 250.0, 3.76) };
    let confirmed = catalog.save_equipment(&confirmed, None).await.unwrap();
    let mut rig_ids = vec![confirmed.id];
    if let Some(other) = other {
        let second =
            Equipment { color_kind: Some(other), ..equipment("Other", "CommonCam", 250.0, 3.76) };
        rig_ids.push(catalog.save_equipment(&second, None).await.unwrap().id);
    }
    let assets = catalog.location_assets(location.id).await.unwrap();
    let session = session_holding(&catalog, by_name(&assets, "Light_001.fits").id).await;
    catalog.associate_target(&[expected_session(&session)], target.candidate.id).await.unwrap();
    let session = session_holding(&catalog, by_name(&assets, "Light_001.fits").id).await;
    catalog.confirm_equipment(&[expected_session(&session)], confirmed.id).await.unwrap();
    let goal = GoalInput {
        target_id: target.candidate.id,
        group_id: None,
        goal: GoalSpec::Integration { channel: None, goal_seconds: 3600, quality_bars: Vec::new() },
    };
    let input = ProjectInput {
        name: "OSC".into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
        rig_ids,
        goals: vec![goal],
    };
    let project = catalog.create_project(&input).await.unwrap();
    hold(&catalog, project.id, session.id, confirmed.id).await;
    let basis = catalog.project_progress_basis(project.id, &method()).await.unwrap();
    catalog.close().await.unwrap();
    (basis.goals[0].captured, basis.goals[0].in_project)
}

/// Camera-aware matching reads the rig confirmed on the frame's own session:
/// a mono rig drops a filterless light whatever the header says, an OSC rig
/// keeps it even when another project rig shares its camera name, and a session
/// with no resolvable rig kind keeps counting.
#[tokio::test]
async fn a_filterless_light_counts_by_its_sessions_confirmed_rig_kind() {
    let none = GoalTally::default();
    let mono = Some(ColorKind::Mono);
    let osc = Some(ColorKind::Osc);
    let cases = [
        ("mono rig, header camera", mono, Some("CommonCam"), None, none),
        ("mono rig, no header camera", mono, None, None, none),
        ("osc rig", osc, Some("CommonCam"), None, frames(1)),
        ("osc rig, mono rig with the same camera name", osc, Some("CommonCam"), mono, frames(1)),
        ("mono rig, osc rig with the same camera name", mono, Some("CommonCam"), osc, none),
        ("rig without a kind", None, Some("CommonCam"), None, frames(1)),
    ];
    for (name, kind, header, other, expected) in cases {
        let (captured, in_project) = unfiltered_light(kind, header, other).await;
        assert_eq!((captured, in_project), (expected, expected), "{name}");
    }
}

/// Grouping in the `capture-v1` key shape: frame type, observing night,
/// filter and camera, so each night is its own session.
fn night_group(assets: &[Asset]) -> GroupingResult {
    let mut sessions: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for asset in assets {
        let meta = &asset.effective;
        let night = meta.date_local.as_deref().map_or_else(
            || "night?".to_owned(),
            |text| format!("night={}@date-loc-noon", &text[..10]),
        );
        let key = format!(
            "capture-v1|type={}|{night}|filter={}|camera={}",
            meta.image_type.as_deref().unwrap_or_default(),
            meta.filter.as_deref().unwrap_or_default(),
            meta.camera.as_deref().unwrap_or_default(),
        );
        sessions.entry(key).or_default().push(asset.id);
    }
    GroupingResult {
        sessions: sessions
            .into_iter()
            .map(|(key, mut asset_ids)| {
                asset_ids.sort_unstable();
                SessionCandidate {
                    key: CaptureKey(key),
                    asset_ids,
                    provisional: Vec::new(),
                    date_basis: Some("date-loc-noon".into()),
                    framing: None,
                }
            })
            .collect(),
    }
}

/// A rig whose camera changes over time, with one filterless 300 s light per
/// night, each confirmed to the rig, held by one Project and counted by the
/// Project's filterless goal.
struct History {
    fx: Fixture,
    catalog: Catalog,
    location: Location,
    target: TargetRecord,
    rig: Equipment,
    project: Project,
    lights: Vec<(String, CaptureMetadata)>,
}

impl History {
    /// A rig with no camera version and `kind` as its own stored kind.
    async fn new(kind: Option<ColorKind>) -> Self {
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let location = register_folder(&catalog, &fx.root, "Captures").await;
        let target = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
        let rig = Equipment { color_kind: kind, ..equipment("Swap", "ASI", 250.0, 3.76) };
        let rig = catalog.save_equipment(&rig, None).await.unwrap();
        let input = ProjectInput {
            name: "Swap".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
            rig_ids: vec![rig.id],
            goals: vec![GoalInput {
                target_id: target.candidate.id,
                group_id: None,
                goal: GoalSpec::Integration {
                    channel: None,
                    goal_seconds: 3600,
                    quality_bars: Vec::new(),
                },
            }],
        };
        let project = catalog.create_project(&input).await.unwrap();
        Self { fx, catalog, location, target, rig, project, lights: Vec::new() }
    }

    async fn camera(&self, model: &str, kind: Option<ColorKind>) -> Camera {
        let camera = Camera {
            id: Uuid::new_v4(),
            model: model.into(),
            alias: None,
            no_darks: false,
            no_bias: false,
            color_kind: kind,
            pixel_size_um: None,
            sensor_width_px: None,
            sensor_height_px: None,
            revision: 0,
        };
        self.catalog.save_cameras(&[camera]).await.unwrap().remove(0)
    }

    /// Mount `camera` on the rig from `from`.
    async fn mount(&self, camera: &Camera, from: Date) {
        let version = RigVersion {
            id: Uuid::new_v4(),
            rig_id: self.rig.id,
            valid_from: from,
            optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
            rotator: RotatorPresence::Absent,
        };
        self.catalog.add_rig_version(&version).await.unwrap();
    }

    /// A light taken on `night` (`YYYY-MM-DD`), with no camera in its header,
    /// confirmed to the rig as it stands now and held by the Project.
    async fn capture(&mut self, night: &str) {
        let name = format!("Light_{night}.fits");
        self.fx.write(&name, name.as_bytes());
        let metadata = CaptureMetadata {
            image_type: Some("LIGHT".into()),
            exposure_seconds: Some(300.0),
            date_local: Some(format!("{night}T23:00:00")),
            ..CaptureMetadata::default()
        };
        self.lights.push((name.clone(), metadata));
        let files: Vec<(&str, CaptureMetadata)> =
            self.lights.iter().map(|(name, metadata)| (name.as_str(), metadata.clone())).collect();
        scan_folder_grouped(&self.catalog, &self.location, &self.fx.root, &files, night_group)
            .await;
        let assets = self.catalog.location_assets(self.location.id).await.unwrap();
        let asset = by_name(&assets, &name).id;
        let session = session_holding(&self.catalog, asset).await;
        let target = self.target.candidate.id;
        self.catalog.associate_target(&[expected_session(&session)], target).await.unwrap();
        let session = session_holding(&self.catalog, asset).await;
        self.catalog.confirm_equipment(&[expected_session(&session)], self.rig.id).await.unwrap();
        hold(&self.catalog, self.project.id, session.id, self.rig.id).await;
    }

    /// The filterless goal's tally; captured and in project always agree.
    async fn tally(&self) -> GoalTally {
        let basis = self.catalog.project_progress_basis(self.project.id, &method()).await.unwrap();
        let goal = &basis.goals[0];
        assert_eq!(goal.captured, goal.in_project);
        goal.in_project
    }
}

/// A later camera swap never reclassifies an earlier capture: each light is
/// judged by the camera its own session was taken with, not by the rig's
/// latest version.
#[tokio::test]
async fn a_later_camera_swap_leaves_earlier_captures_on_their_own_camera() {
    let mono = Some(ColorKind::Mono);
    let osc = Some(ColorKind::Osc);
    let mut history = History::new(None).await;
    let (a, b) = (history.camera("CamA", mono).await, history.camera("CamB", osc).await);
    history.mount(&a, date!(2026 - 01 - 01)).await;
    history.capture("2026-09-12").await;
    assert_eq!(history.tally().await, GoalTally::default(), "mono capture");

    history.mount(&b, date!(2026 - 09 - 20)).await;
    assert_eq!(history.tally().await, GoalTally::default(), "after the swap to osc");
    history.capture("2026-09-25").await;
    assert_eq!(history.tally().await, frames(1), "the osc capture counts, the mono one still not");

    history.mount(&a, date!(2026 - 10 - 05)).await;
    assert_eq!(history.tally().await, frames(1), "after the swap back to mono");
    history.capture("2026-10-10").await;
    assert_eq!(history.tally().await, frames(1), "the second mono capture adds nothing");
    history.catalog.close().await.unwrap();
}

/// The reverse swap: an OSC capture keeps counting after the rig moves to a
/// mono camera, and a new mono capture does not.
#[tokio::test]
async fn a_swap_to_mono_leaves_an_osc_capture_counting() {
    let mut history = History::new(None).await;
    let osc = history.camera("CamB", Some(ColorKind::Osc)).await;
    let mono = history.camera("CamA", Some(ColorKind::Mono)).await;
    history.mount(&osc, date!(2026 - 01 - 01)).await;
    history.capture("2026-09-12").await;
    history.mount(&mono, date!(2026 - 09 - 20)).await;
    history.capture("2026-09-25").await;
    assert_eq!(history.tally().await, frames(1));
    history.catalog.close().await.unwrap();
}

/// Renaming the camera (model and alias) changes no kind, so no tally moves.
#[tokio::test]
async fn renaming_a_camera_changes_no_tally() {
    let mut history = History::new(None).await;
    let mono = history.camera("CamA", Some(ColorKind::Mono)).await;
    let osc = history.camera("CamB", Some(ColorKind::Osc)).await;
    history.mount(&mono, date!(2026 - 01 - 01)).await;
    history.capture("2026-09-12").await;
    history.mount(&osc, date!(2026 - 09 - 20)).await;
    history.capture("2026-09-25").await;
    let before = history.tally().await;
    assert_eq!(before, frames(1));
    let renamed = Camera { model: "CamA 2".into(), alias: Some("Old mono".into()), ..mono };
    history.catalog.save_cameras(&[renamed]).await.unwrap();
    let renamed = Camera { model: "CamB 2".into(), alias: Some("Colour".into()), ..osc };
    history.catalog.save_cameras(&[renamed]).await.unwrap();
    assert_eq!(history.tally().await, before);
    history.catalog.close().await.unwrap();
}

/// A capture with no camera recorded (the rig has no version) reads the
/// rig's own stored kind.
#[tokio::test]
async fn a_capture_with_no_camera_recorded_reads_the_rigs_own_kind() {
    for (kind, expected) in [
        (Some(ColorKind::Mono), GoalTally::default()),
        (Some(ColorKind::Osc), frames(1)),
        (None, frames(1)),
    ] {
        let mut history = History::new(kind).await;
        history.capture("2026-09-12").await;
        assert_eq!(history.tally().await, expected, "{kind:?}");
        history.catalog.close().await.unwrap();
    }
}

/// R16, D19: a held frame whose bytes changed since the Project chose it
/// leaves "in project" and stays "captured".
#[tokio::test]
async fn drifted_frame_leaves_in_project() {
    let world = world(&[], &[]).await;
    let ngc = world.ngc.candidate.id;
    let project = world.project(vec![integration(ngc, "Ha", 3600)]).await;
    let ha = world.session(HA[0]).await.id;
    hold(&world.catalog, project.id, ha, world.redcat.id).await;
    assert_eq!(goal(&world.progress(project.id).await, "Ha").in_project, frames(4));

    world.fx.write(HA[1], b"frame Ha_002.fits, rewritten by another tool");
    let names: Vec<&str> = HA.iter().chain(OIII.iter()).copied().collect();
    scan(&world.catalog, &world.fx, &world.location, &names).await;
    let progress = world.progress(project.id).await;
    assert_eq!(goal(&progress, "Ha").in_project, frames(3));
    assert_eq!(goal(&progress, "Ha").captured, frames(4));
    world.catalog.close().await.unwrap();
}
