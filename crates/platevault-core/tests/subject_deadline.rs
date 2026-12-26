// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A subject's deadline over the library facade (spec 065 PRJ-FR-23,
//! PRJ-AC-33; D-W89, D-W90): progress says how many nights are left, Home's
//! Open work and Tonight rank a subject whose date is near above one with no
//! date, and a season window is read from the Target's visibility, with none
//! for a Target visible all year. A "Season" template sets it on apply.

use std::path::Path;
use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::planning;
use platevault_core::targets::{user_target, ObjectType, UserTargetInput, ICRS_FRAME};
use platevault_core::tonight::TonightQuery;
use platevault_core::*;
use time::macros::date;
use time::{Date, Duration, OffsetDateTime};
use uuid::Uuid;

/// A site far enough south for astronomical darkness on every night.
const SOUTHERN: (f64, f64) = (40.0, 5.12);
/// The full Moon of 2026-10-26.
const FULL: Date = date!(2026 - 10 - 26);

async fn open(database: &Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

async fn default_site(library: &Library) -> ObservingSite {
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "South".into(),
        latitude_deg: SOUTHERN.0,
        longitude_deg: SOUTHERN.1,
        elevation_m: None,
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    };
    let site = library.save_site(None, None, &input).await.unwrap().site;
    let revision = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(Some(site.id), revision).await.unwrap();
    let mut criteria = PlanCriteriaValues::SEED;
    criteria.min_duration_minutes = 30;
    library
        .catalog()
        .save_library_plan_criteria(
            library.catalog().library_plan_criteria().await.unwrap().revision,
            &criteria,
        )
        .await
        .unwrap();
    site
}

/// A saved user Target at RA, Dec in degrees.
async fn target(library: &Library, designation: &str, ra_deg: f64, dec_deg: f64) -> Uuid {
    let candidate = user_target(&UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::EmissionNebula,
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: ICRS_FRAME.into() }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap();
    candidate.id
}

async fn rig(library: &Library) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        camera: Some("ASI2600".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Osc),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    library.catalog().save_equipment(&rig, None).await.unwrap().id
}

/// An open Project `name` on `target` with one unfiltered integration goal.
async fn project(library: &Library, name: &str, target: Uuid, rig: Uuid) -> Project {
    let input = ProjectInput {
        name: name.into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target, name: None }],
        rig_ids: vec![rig],
        goals: vec![GoalInput {
            target_id: target,
            group_id: None,
            goal: GoalSpec::Integration {
                channel: None,
                goal_seconds: 36_000,
                quality_bars: Vec::new(),
            },
        }],
    };
    library.catalog().create_project(&input).await.unwrap()
}

async fn finish_by(library: &Library, project: &Project, target: Uuid, night: Date) -> Project {
    let deadline = SubjectDeadline::FinishBy { night };
    let catalog = library.catalog();
    catalog
        .set_subject_deadline(project.id, project.revision, target, Some(deadline))
        .await
        .unwrap()
}

/// The night that holds now at `site`, as progress and Home count from it.
fn tonight(site: &ObservingSite) -> Date {
    planning::night_of(OffsetDateTime::now_utc(), site).unwrap()
}

/// PRJ-AC-33: a subject whose last night is 12 nights from tonight reads
/// "12 nights left" in progress, and Home's Open work ranks its Project above
/// one with no date, though name order puts it last, naming the subject and
/// its deadline.
#[tokio::test]
async fn a_near_deadline_counts_nights_left_and_ranks_first_on_home() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = default_site(&library).await;
    let ngc = target(&library, "NGC 7000", 314.75, 44.3).await;
    let rig = rig(&library).await;
    project(&library, "Alpha", ngc, rig).await;
    let zeta = project(&library, "Zeta", ngc, rig).await;
    let due = tonight(&site) + Duration::days(12);
    let zeta = finish_by(&library, &zeta, ngc, due).await;

    let progress = library.project_progress(zeta.id).await.unwrap();
    let deadlines: Vec<_> = progress
        .deadlines
        .iter()
        .map(|entry| (entry.subject_id, entry.progress.state, entry.progress.nights_left))
        .collect();
    assert_eq!(deadlines, [(zeta.subjects[0].id, DeadlineState::Open, 12)], "12 nights left");

    let home = library.home_dashboard(&TonightQuery::default()).await.unwrap();
    let open_work: Vec<_> = home
        .projects
        .iter()
        .map(|project| (project.project.name.as_str(), project.nights_left))
        .collect();
    assert_eq!(open_work, [("Zeta", Some(12)), ("Alpha", None)]);
    let row = home.projects[0].deadline.expect("Zeta's subject and deadline");
    assert_eq!(row.subject_id, zeta.subjects[0].id);
    assert_eq!(row.progress.deadline, SubjectDeadline::FinishBy { night: due });
    assert_eq!((row.progress.state, row.progress.nights_left), (DeadlineState::Open, 12));
    assert_eq!(home.projects[1].deadline, None, "no date");
}

/// PRJ-FR-23: an Open work row whose subject's season opens later keeps that
/// subject and its deadline, though it has no nights left to sort by yet.
#[tokio::test]
async fn open_work_names_an_upcoming_season_without_ranking_it() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = default_site(&library).await;
    let ngc = target(&library, "NGC 7000", 314.75, 44.3).await;
    let rig = rig(&library).await;
    let alpha = project(&library, "Alpha", ngc, rig).await;
    let first = tonight(&site);
    let season = SubjectDeadline::Season {
        from: first + Duration::days(30),
        to: first + Duration::days(60),
    };
    library
        .catalog()
        .set_subject_deadline(alpha.id, alpha.revision, ngc, Some(season))
        .await
        .unwrap();

    let home = library.home_dashboard(&TonightQuery::default()).await.unwrap();
    let [row] = home.projects.as_slice() else { panic!("{:?}", home.projects) };
    assert_eq!(row.nights_left, None, "an upcoming season does not rank");
    let deadline = row.deadline.expect("the subject and its season");
    assert_eq!(deadline.subject_id, alpha.subjects[0].id);
    assert_eq!(deadline.progress.deadline, season);
    assert_eq!(
        (deadline.progress.state, deadline.progress.opens_in),
        (DeadlineState::Upcoming, 30)
    );
}

/// PRJ-FR-23: of two goals Tonight grades alike, the one whose subject's
/// deadline is nearer comes first, though name order puts it last.
#[tokio::test]
async fn tonight_ranks_a_near_deadline_above_no_date() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    default_site(&library).await;
    let ngc = target(&library, "NGC 7000", 314.75, 44.3).await;
    let rig = rig(&library).await;
    project(&library, "Alpha", ngc, rig).await;
    let zeta = project(&library, "Zeta", ngc, rig).await;
    finish_by(&library, &zeta, ngc, FULL + Duration::days(12)).await;

    let tonight = library.tonight(&TonightQuery { night: Some(FULL) }).await.unwrap();
    let goals: Vec<_> = tonight
        .goals
        .iter()
        .map(|goal| (goal.project_name.as_str(), goal.deadline.map(|d| d.nights_left)))
        .collect();
    assert_eq!(goals, [("Zeta", Some(12)), ("Alpha", None)]);
    assert_eq!(tonight.goals[0].grade, tonight.goals[1].grade, "graded alike");
}

/// PRJ-AC-33, D-W89: a Target up for part of the year has a season window,
/// which a "Season" template sets on its subject; one visible every night
/// has none, and the template clears the subject's date.
#[tokio::test]
async fn a_season_window_comes_from_visibility_and_none_all_year() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = default_site(&library).await;
    let ngc = target(&library, "NGC 7000", 314.75, 44.3).await;
    let polar = target(&library, "Near the pole", 37.95, 89.26).await;

    let season = library.season_window(ngc).await.unwrap();
    let Some(SubjectDeadline::Season { from, to }) = season else {
        panic!("NGC 7000 has a season: {season:?}");
    };
    let first = tonight(&site);
    assert!(first <= from && from <= to && to < first + Duration::days(366), "{from}..{to}");
    assert_eq!(library.season_window(polar).await.unwrap(), None, "visible all year");

    let template = GoalTemplateInput {
        balance_band_percent: None,
        id: None,
        name: "In season".into(),
        goals: vec![GoalSpec::Integration {
            channel: None,
            goal_seconds: 3_600,
            quality_bars: Vec::new(),
        }],
        deadline: Some(DeadlineRule::Season),
    };
    let template = library.catalog().save_goal_template(&template, None).await.unwrap();
    let rig = rig(&library).await;
    let input = ProjectInput {
        name: "Both".into(),
        notes: None,
        subjects: vec![
            SubjectInput { target_id: ngc, name: None },
            SubjectInput { target_id: polar, name: None },
        ],
        rig_ids: vec![rig],
        goals: Vec::new(),
    };
    let both = library.catalog().create_project(&input).await.unwrap();
    let both = finish_by(&library, &both, polar, FULL).await;
    let both = library.apply_goal_template(both.id, 2, template.id, ngc, None).await.unwrap();
    let both = library.apply_goal_template(both.id, 3, template.id, polar, None).await.unwrap();
    let deadlines: Vec<_> = both.subjects.iter().map(|subject| subject.deadline).collect();
    assert_eq!(deadlines, [season, None]);
}
