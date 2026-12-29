// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Home's planning reads over the library facade (spec 072 PLAN-FR-02,
//! PLAN-FR-11, PLAN-FR-12, PLAN-AC-11/14, PLAN-EQ-FR-02; D-W88, D-W89):
//! Tonight grades every unfinished goal of an open Project for its channel
//! under the band's Moon-avoidance curve, by R10-MOON-MODEL.md §3, with the
//! Plan area's best window under that curve, and says when the goals are
//! next suited; the calendar lists each night's Moon, darkness, the goals it
//! suits and the goals the Moon rules out. Both read Home's stored criteria.

use std::path::Path;
use std::sync::Arc;

use platevault_core::goal_grades::{
    GoalGrade, HomePlanningUnavailable, NextGoodNight, Ungraded, NEXT_GOOD_NIGHT_SEARCH,
};
use platevault_core::library::Library;
use platevault_core::planning::{curve_criterion, NightContext};
use platevault_core::planning_calendar::{CalendarQuery, PlanningCalendar};
use platevault_core::targets::{user_target, ObjectType, UserTargetInput, ICRS_FRAME};
use platevault_core::tonight::{Tonight, TonightQuery};
use platevault_core::*;
use time::macros::date;
use time::{Date, Duration};
use uuid::Uuid;

const BACKYARD: (f64, f64) = (52.09, 5.12);
/// The full Moon of 2026-10-26: up through the whole dark night.
const FULL: Date = date!(2026 - 10 - 26);
/// The Ha curve asks no separation; the OIII curve asks all of it near full.
const LENIENT: MoonAvoidanceCurve = MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 };
const STRICT: MoonAvoidanceCurve = MoonAvoidanceCurve { distance_deg: 180.0, width_days: 30.0 };

async fn open(database: &Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

/// Backyard as the default site, without Home's criteria.
async fn default_site(library: &Library) -> ObservingSite {
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Backyard".into(),
        latitude_deg: BACKYARD.0,
        longitude_deg: BACKYARD.1,
        elevation_m: None,
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    };
    let site = library.save_site(None, None, &input).await.unwrap().site;
    let revision = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(Some(site.id), revision).await.unwrap();
    site
}

/// Backyard as the default site, with Home's criteria set.
async fn home_site(library: &Library) -> ObservingSite {
    let site = default_site(library).await;
    save_criteria(library, &criteria()).await;
    override_every_band(library).await;
    site
}

/// The curve grades every band: this file reads the Moon-avoidance curves.
/// Physics grading, the default, is the `physics_*` tests below.
async fn override_every_band(library: &Library) {
    let mut settings = MoonPenaltySettings::registry_default();
    settings.curve_override = Band::ALL.into_iter().collect();
    library.catalog().save_library_moon_settings(0, &settings).await.unwrap();
}

fn criteria() -> PlanCriteriaValues {
    PlanCriteriaValues { min_duration_minutes: 30, ..PlanCriteriaValues::SEED }
}

/// Save `criteria` as the library criteria, over their current revision.
async fn save_criteria(library: &Library, criteria: &PlanCriteriaValues) {
    let catalog = library.catalog();
    let revision = catalog.library_plan_criteria().await.unwrap().revision;
    catalog.save_library_plan_criteria(revision, criteria).await.unwrap();
}

/// The Ha and OIII curves above as the saved library criteria (D-W175):
/// Tonight and the calendar grade with these, never the workflow settings'.
async fn curves(library: &Library) {
    let mut values = library.catalog().library_plan_criteria().await.unwrap().criteria;
    values.moon.set(Band::Ha, LENIENT);
    values.moon.set(Band::Oiii, STRICT);
    save_library(library, &values).await;
}

async fn save_library(library: &Library, values: &PlanCriteriaValues) {
    let catalog = library.catalog();
    let revision = catalog.library_plan_criteria().await.unwrap().revision;
    catalog.save_library_plan_criteria(revision, values).await.unwrap();
}

async fn ngc7000(library: &Library) -> Uuid {
    let query = targets::TargetQuery { text: Some("NGC 7000".into()), cone: None, limit: 1 };
    let candidate = library.search_targets(&query).await.unwrap().remove(0).candidate;
    library.catalog().record_seed_target(&candidate).await.unwrap();
    candidate.id
}

/// A saved user Target at `at` (RA, Dec in degrees), or without coordinates.
async fn saved(library: &Library, designation: &str, at: Option<(f64, f64)>) -> Uuid {
    let candidate = user_target(&UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::EmissionNebula,
        coordinates: at.map(|(ra_deg, dec_deg)| SkyCoordinates {
            ra_deg,
            dec_deg,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap();
    candidate.id
}

/// A rig of `color` with filters named by the FILTER value they match, each
/// passing its bands.
async fn rig(library: &Library, color: ColorKind, filters: &[(&str, &[Band])]) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: format!("Esprit 100 + {color:?}"),
        camera: Some("ASI2600".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(color),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let id = library.catalog().save_equipment(&rig, None).await.unwrap().id;
    let filters: Vec<RigFilter> = filters
        .iter()
        .map(|(name, bands)| RigFilter {
            curve_override: false,
            passbands: platevault_model::passband::legacy_passbands(bands),
            id: Uuid::new_v4(),
            name: (*name).into(),
            match_values: vec![(*name).into()],
            bands: bands.to_vec(),
        })
        .collect();
    if !filters.is_empty() {
        library.save_rig_filters(id, &filters, 0).await.unwrap();
    }
    id
}

/// The mono rig with Ha and OIII filters most tests use.
async fn mono(library: &Library) -> Uuid {
    rig(library, ColorKind::Mono, &[("Ha", &[Band::Ha]), ("OIII", &[Band::Oiii])]).await
}

/// An open Project on `target` taken with `rig`, with an integration goal on
/// each of `channels`; `None` is the channel of frames without a FILTER.
async fn project(library: &Library, target: Uuid, rig: Uuid, channels: &[Option<&str>]) -> Project {
    let goals = channels
        .iter()
        .map(|channel| GoalInput {
            target_id: target,
            group_id: None,
            goal: GoalSpec::Integration {
                channel: channel.map(str::to_owned),
                goal_seconds: 36_000,
                quality_bars: Vec::new(),
            },
        })
        .collect();
    let input = ProjectInput {
        name: "Summer nebulae".into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target, name: None }],
        rig_ids: vec![rig],
        goals,
    };
    library.catalog().create_project(&input).await.unwrap()
}

fn goal_id(project: &Project, channel: &str) -> Uuid {
    project.goals.iter().find(|goal| goal.goal.channel() == Some(channel)).unwrap().id
}

fn grade<'a>(grades: &'a [GoalGrade], channel: Option<&str>) -> &'a GoalGrade {
    grades.iter().find(|grade| grade.channel.as_deref() == channel).unwrap()
}

/// The Plan area's best window of `night` under `moon`: the longest, then
/// the highest peak, then the earliest.
async fn plan_area_best(
    library: &Library,
    target: Uuid,
    site: Uuid,
    night: Date,
    moon: MoonCriterion,
) -> Option<ObservingWindow> {
    let query = WindowQuery {
        target_id: target,
        site_id: site,
        first_night: night,
        nights: 1,
        criteria: None,
        project_id: None,
        moon_curves: None,
    };
    // One flat Moon criterion plans the night: the fixed-criterion calculator.
    let target = library.catalog().target(target).await.unwrap();
    let site = library.catalog().site(site).await.unwrap();
    let flat = PlanCriteria { moon, ..criteria().with_moon(MoonCriterion::None) };
    let set = planning::compute_windows_fixed(&target, &site, &query, &flat).unwrap();
    set.windows().cloned().max_by(|first, second| {
        first
            .duration_minutes
            .cmp(&second.duration_minutes)
            .then(first.peak_altitude_deg.total_cmp(&second.peak_altitude_deg))
            .then(second.start_utc.cmp(&first.start_utc))
    })
}

fn age(site: &ObservingSite, night: Date) -> f64 {
    NightContext::new(site, night, &criteria().with_moon(MoonCriterion::None))
        .unwrap()
        .moon_age_days()
}

async fn tonight(library: &Library, night: Date) -> Tonight {
    library.tonight(&TonightQuery { night: Some(night) }).await.unwrap()
}

async fn calendar(library: &Library, first: Date, nights: u32) -> PlanningCalendar {
    let query = CalendarQuery { first_night: first, nights };
    library.planning_calendar(&query).await.unwrap()
}

/// Spec 047 FR-022, bead l61p3: a band without a curve override is graded by
/// the physics model, so a window carries the Moon summary; the same night
/// under a curve override carries none, and the override is the only difference.
#[tokio::test]
async fn physics_grades_a_band_unless_its_curve_is_overridden() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    default_site(&library).await;
    save_criteria(&library, &criteria()).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    project(&library, target, rig, &[Some("Ha")]).await;
    let new_moon = FULL + Duration::days(14);

    let physics = tonight(&library, new_moon).await;
    let ha = grade(&physics.goals, Some("Ha"));
    assert!(ha.suits(), "a new Moon leaves the Ha goal a window: {ha:?}");
    assert!(ha.moon.is_some(), "physics grading reports the multiplier and yield");

    override_every_band(&library).await;
    let curve = tonight(&library, new_moon).await;
    let ha = grade(&curve.goals, Some("Ha"));
    assert!(ha.suits());
    assert!(ha.moon.is_none(), "a curve-graded band has no Moon summary");
}

/// Spec 063 FR-044b, spec 047 FR-030 (j6uwh): Tonight grades a goal under its
/// own Project's Moon settings, and by the curve when every filter its channel
/// names has the filter override on.
#[tokio::test]
async fn tonight_grades_under_the_project_override_and_the_filter_override() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    default_site(&library).await;
    save_criteria(&library, &criteria()).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    let ha_project = project(&library, target, rig, &[Some("Ha")]).await;
    let new_moon = FULL + Duration::days(14);
    let summaries = |tonight: &Tonight| grade(&tonight.goals, Some("Ha")).moon.is_some();
    assert!(summaries(&tonight(&library, new_moon).await), "physics by default");

    let catalog = library.catalog();
    let on =
        MoonPenaltyOverride { curve_override: [(Band::Ha, true)].into(), ..Default::default() };
    catalog.save_project_moon_settings(ha_project.id, 0, &on).await.unwrap();
    assert!(
        !summaries(&tonight(&library, new_moon).await),
        "the Project's override grades by curve"
    );
    let off = MoonPenaltyOverride::default();
    catalog.save_project_moon_settings(ha_project.id, 1, &off).await.unwrap();
    assert!(summaries(&tonight(&library, new_moon).await), "an emptied override inherits again");

    let record =
        catalog.filter_records().await.unwrap().into_iter().find(|f| f.name == "Ha").unwrap();
    catalog.save_filter_record(&FilterRecord { curve_override: true, ..record }).await.unwrap();
    assert!(
        !summaries(&tonight(&library, new_moon).await),
        "the filter's override grades by curve"
    );
}

/// PLAN-AC-11, PLAN-FR-11: on the full Moon, NGC 7000's Ha goal is good
/// with the Plan area's best window under the Ha curve, and its OIII goal
/// poor under the OIII curve with no window; each names its Project, goal,
/// subject and channel, best first. A channel no rig filter names is
/// ungraded, last.
#[tokio::test]
async fn tonight_grades_each_unfinished_goal_under_its_band_curve() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    let summer = project(&library, target, rig, &[Some("Ha"), Some("OIII"), Some("Lum")]).await;
    assert!(age(&site, FULL) < 1.0, "the night is the full Moon's");

    let tonight = tonight(&library, FULL).await;
    let channels: Vec<_> = tonight.goals.iter().map(|grade| grade.channel.as_deref()).collect();
    assert_eq!(channels, [Some("Ha"), Some("OIII"), Some("Lum")], "best first");
    let subject = summer.subjects[0].id;
    for (channel, band, expected, ungraded) in [
        ("Ha", Some(Band::Ha), Some(BandGrade::Good), None),
        ("OIII", Some(Band::Oiii), Some(BandGrade::Poor), None),
        ("Lum", None, None, Some(Ungraded::NoBand)),
    ] {
        let graded = grade(&tonight.goals, Some(channel));
        assert_eq!(graded.project_id, summer.id);
        assert_eq!(graded.project_name, "Summer nebulae");
        assert_eq!(graded.goal_id, goal_id(&summer, channel));
        assert_eq!(graded.subject_id, subject);
        assert_eq!(graded.target_id, target);
        assert_eq!((graded.band, graded.grade, graded.ungraded), (band, expected, ungraded));
    }
    let ha = grade(&tonight.goals, Some("Ha"));
    let moon = curve_criterion(LENIENT, age(&site, FULL));
    let best = plan_area_best(&library, target, site.id, FULL, moon).await;
    assert!(best.is_some());
    assert_eq!(ha.window, best);
    assert_eq!(ha.window.as_ref().unwrap().site_name, "Backyard");
    assert_eq!(grade(&tonight.goals, Some("OIII")).window, None);
    assert!(
        plan_area_best(&library, target, site.id, FULL, MoonCriterion::None).await.is_some(),
        "only the Moon keeps OIII poor"
    );
    assert_eq!(tonight.next_good_night, Some(NextGoodNight::Tonight), "the Ha goal suits");
}

/// PLAN-FR-11: a marginal goal keeps a window shorter than three quarters
/// of the Moon-free one; a good goal at least that.
#[tokio::test]
async fn grades_follow_the_three_quarter_rule() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = home_site(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    project(&library, target, rig, &[Some("Ha"), Some("OIII")]).await;
    // Wide curves (the narrowband defaults are too narrow to ever grade
    // Marginal over this month), two weeks either side of the full Moon.
    let mut values = library.catalog().library_plan_criteria().await.unwrap().criteria;
    values.moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 60.0, width_days: 7.0 });
    values.moon.set(Band::Oiii, MoonAvoidanceCurve { distance_deg: 110.0, width_days: 10.0 });
    save_library(&library, &values).await;
    let avoidance = values.moon;
    let mut seen = Vec::new();
    for offset in -14..=14 {
        let night = FULL + Duration::days(offset);
        let tonight = tonight(&library, night).await;
        let free = plan_area_best(&library, target, site.id, night, MoonCriterion::None).await;
        for graded in &tonight.goals {
            let band = graded.band.unwrap();
            let moon = curve_criterion(avoidance.curve(band), age(&site, night));
            let curved = plan_area_best(&library, target, site.id, night, moon).await;
            let expected = match (&curved, &free) {
                (None, _) => BandGrade::Poor,
                (Some(curved), Some(free))
                    if 4 * curved.duration_minutes < 3 * free.duration_minutes =>
                {
                    BandGrade::Marginal
                }
                (Some(_), _) => BandGrade::Good,
            };
            assert_eq!(graded.grade, Some(expected), "{night} {band:?}");
            assert_eq!(graded.window, curved, "{night} {band:?}");
            seen.push(expected);
        }
    }
    for level in [BandGrade::Good, BandGrade::Marginal, BandGrade::Poor] {
        assert!(seen.contains(&level), "the month shows {level:?}");
    }
}

/// PLAN-AC-11: when no goal suits tonight, Tonight names the first later
/// night whose curve leaves the goal a window.
#[tokio::test]
async fn tonight_names_next_good_night_when_none_suits() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    project(&library, target, rig, &[Some("OIII")]).await;

    let tonight = tonight(&library, FULL).await;
    assert!(tonight.goals.iter().all(|grade| !grade.suits()));
    let Some(NextGoodNight::Night { night: next }) = tonight.next_good_night else {
        panic!("a later night suits the OIII goal: {:?}", tonight.next_good_night);
    };
    assert!(next > FULL);
    let mut night = FULL + Duration::days(1);
    while night <= next {
        let moon = curve_criterion(STRICT, age(&site, night));
        let window = plan_area_best(&library, target, site.id, night, moon).await;
        assert_eq!(window.is_some(), night == next, "{night}");
        night += Duration::days(1);
    }
}

/// PLAN-FR-11: a Target that never clears the altitude at Backyard suits no
/// night: none of the next 35 suits its goal, and the Moon rules out none.
#[tokio::test]
async fn next_good_night_names_none_within_the_search() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    let southern = saved(&library, "Southern", Some((150.0, -60.0))).await;
    let rig = mono(&library).await;
    project(&library, southern, rig, &[Some("Ha")]).await;

    let tonight = tonight(&library, FULL).await;
    assert_eq!(grade(&tonight.goals, Some("Ha")).grade, Some(BandGrade::Poor));
    assert_eq!(
        tonight.next_good_night,
        Some(NextGoodNight::NoneWithin { nights: NEXT_GOOD_NIGHT_SEARCH })
    );
    for night in calendar(&library, FULL, 7).await.nights {
        assert_eq!(night.moon_ruled_out_goals, [], "{}", night.night);
    }
}

/// PLAN-FR-11: without an unfinished goal there is nothing to grade.
#[tokio::test]
async fn tonight_without_goals_has_no_gradable_goal() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    let tonight = tonight(&library, FULL).await;
    assert_eq!(tonight.goals, []);
    assert_eq!(tonight.next_good_night, Some(NextGoodNight::NoGradableGoal));
}

/// PLAN-EQ-FR-02: frames without a FILTER capture R, G and B on a
/// one-shot-colour rig, graded under the strictest of them, and nothing on a
/// mono rig, whose goal is ungraded.
#[tokio::test]
async fn no_filter_goal_grades_as_rgb_only_on_a_one_shot_colour_rig() {
    for (color, band) in [(ColorKind::Osc, Some(Band::B)), (ColorKind::Mono, None)] {
        let temp = tempfile::tempdir().unwrap();
        let library = open(&temp.path().join("library.sqlite")).await;
        home_site(&library).await;
        let target = ngc7000(&library).await;
        let rig = rig(&library, color, &[]).await;
        project(&library, target, rig, &[None]).await;

        let tonight = tonight(&library, FULL).await;
        let graded = grade(&tonight.goals, None);
        assert_eq!(graded.band, band, "{color:?}");
        assert_eq!(graded.grade.is_some(), band.is_some(), "{color:?}");
        let ungraded = band.is_none().then_some(Ungraded::NoBand);
        assert_eq!(graded.ungraded, ungraded, "{color:?}");
        if band.is_none() {
            assert_eq!(tonight.next_good_night, Some(NextGoodNight::NoGradableGoal));
        }
    }
}

/// PLAN-FR-02: a filter passing several bands is graded under the one that
/// needs the most separation that night: a Ha and OIII filter grades as
/// OIII, poor on the full Moon.
#[tokio::test]
async fn multi_band_filter_takes_the_strictest_band() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = rig(&library, ColorKind::Mono, &[("Duo", &[Band::Ha, Band::Oiii])]).await;
    project(&library, target, rig, &[Some("Duo")]).await;

    let tonight = tonight(&library, FULL).await;
    let duo = grade(&tonight.goals, Some("Duo"));
    assert_eq!((duo.band, duo.grade), (Some(Band::Oiii), Some(BandGrade::Poor)));
}

/// A graded goal's window carries the Moon's separation from its Target at
/// the window's middle, the number the Plan area's calendar review gives;
/// a goal without a window has none.
#[tokio::test]
async fn tonight_goal_window_carries_the_moon_separation() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    project(&library, target, rig, &[Some("Ha"), Some("OIII")]).await;

    let tonight = tonight(&library, FULL).await;
    let ha = grade(&tonight.goals, Some("Ha"));
    let window = ha.window.as_ref().unwrap();
    let middle = window.start_utc + (window.end_utc - window.start_utc) / 2;
    let record = library.catalog().target(target).await.unwrap();
    let expected = planning::moon_separation_deg(&record, &site, middle).unwrap().unwrap();
    assert_eq!(ha.moon_separation_deg, Some(expected));
    assert_eq!(grade(&tonight.goals, Some("OIII")).moon_separation_deg, None);
}

/// PLAN-FR-11: a subject Target without coordinates has no window, so its
/// goal is ungraded with the reason, never counts as ruled out by the Moon
/// and leaves no goal to search a next good night for.
#[tokio::test]
async fn target_without_coordinates_is_ungraded() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    let unknown = saved(&library, "Unknown", None).await;
    let rig = mono(&library).await;
    project(&library, unknown, rig, &[Some("Ha")]).await;

    let tonight = tonight(&library, FULL).await;
    let ha = grade(&tonight.goals, Some("Ha"));
    assert_eq!((ha.band, ha.grade, &ha.window), (None, None, &None));
    assert_eq!(
        ha.ungraded,
        Some(Ungraded::NoPosition { reason: WindowUnavailableReason::TargetCoordinatesUnknown })
    );
    assert_eq!(tonight.next_good_night, Some(NextGoodNight::NoGradableGoal));
    let calendar = calendar(&library, FULL, 3).await;
    for night in &calendar.nights {
        assert_eq!(night.suited_goals, []);
        assert_eq!(night.moon_ruled_out_goals, []);
    }
}

/// PLAN-FR-12: the calendar needs the default site; it names it when missing
/// and lists no night. Home's criteria are the library criteria, seeded on
/// creation, so a default site alone lists nights. Zero nights is refused.
#[tokio::test]
async fn calendar_names_missing_site_or_criteria() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    save_criteria(&library, &criteria()).await;
    let none = calendar(&library, FULL, 35).await;
    assert_eq!(none.unavailable_reason, Some(HomePlanningUnavailable::NoSite));
    assert!(none.nights.is_empty() && none.site.is_none());

    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    default_site(&library).await;
    let seeded = calendar(&library, FULL, 35).await;
    assert_eq!(seeded.unavailable_reason, None);
    assert!(seeded.criteria.values == PlanCriteriaValues::SEED && seeded.nights.len() == 35);

    let zero = CalendarQuery { first_night: FULL, nights: 0 };
    let error = library.planning_calendar(&zero).await.unwrap_err();
    assert_eq!(error.field().map(FieldPath::as_str), Some("nights"), "{error:?}");
}

/// D-W175, astro_plan-9vpwc: the saved library Moon curves grade Tonight's
/// goals, its next good night and the calendar.
#[tokio::test]
async fn tonight_and_the_calendar_grade_with_the_library_curves() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    project(&library, target, rig, &[Some("Ha"), Some("OIII")]).await;

    let tonight = tonight(&library, FULL).await;
    assert_eq!(grade(&tonight.goals, Some("Ha")).grade, Some(BandGrade::Good));
    assert!(grade(&tonight.goals, Some("Ha")).window.is_some());
    assert_eq!(grade(&tonight.goals, Some("OIII")).grade, Some(BandGrade::Poor));
    assert_eq!(tonight.next_good_night, Some(NextGoodNight::Tonight));

    let calendar = calendar(&library, FULL, 1).await;
    let full = &calendar.nights[0];
    let channels: Vec<_> = full.suited_goals.iter().map(|g| g.channel.as_deref()).collect();
    assert_eq!(channels, [Some("Ha")]);
    let ruled_out: Vec<_> =
        full.moon_ruled_out_goals.iter().map(|g| g.channel.as_deref()).collect();
    assert_eq!(ruled_out, [Some("OIII")]);
}

/// D-W175, astro_plan-9vpwc: Tonight's windows use the saved library Moon
/// curves. Every band strict: NGC 7000 has no window on the full Moon;
/// every band lenient, it has one.
#[tokio::test]
async fn tonight_windows_follow_the_library_curves() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    let target = ngc7000(&library).await;
    library.catalog().set_favourite(target, true).await.unwrap();
    let base = library.catalog().library_plan_criteria().await.unwrap().criteria;
    let every = |curve: MoonAvoidanceCurve| {
        let mut values = base;
        for band in [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii] {
            values.moon.set(band, curve);
        }
        values
    };
    save_library(&library, &every(STRICT)).await;
    assert!(!tonight(&library, FULL).await.has_window(target), "strict library curves");

    save_library(&library, &every(LENIENT)).await;
    assert!(tonight(&library, FULL).await.has_window(target), "lenient library curves");
}

/// PLAN-AC-14, PLAN-FR-12: five weeks of nights from the first, each with
/// the night sky's Moon and darkness, its dark seconds, the goals it suits
/// best first and the goals the Moon rules out, graded as Tonight grades
/// them under Home's stored criteria.
#[tokio::test]
async fn calendar_lists_each_night_under_home_criteria() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let site = home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    project(&library, target, rig, &[Some("Ha"), Some("OIII")]).await;
    let first = FULL - Duration::days(3);

    let calendar = calendar(&library, first, 35).await;
    assert_eq!(calendar.unavailable_reason, None);
    assert_eq!(calendar.site.as_ref().map(|site| site.name.as_str()), Some("Backyard"));
    assert_eq!(calendar.time_zone.as_deref(), Some("Europe/Amsterdam"));
    // The saved scalars; `curves` saved the Moon's.
    let values = calendar.criteria.values;
    assert_eq!(
        (values.min_altitude_deg.to_bits(), values.darkness, values.min_duration_minutes),
        (
            criteria().min_altitude_deg.to_bits(),
            criteria().darkness,
            criteria().min_duration_minutes
        )
    );
    assert_eq!(calendar.nights.len(), 35);
    for (index, entry) in calendar.nights.iter().enumerate() {
        let night = first + Duration::days(i64::try_from(index).unwrap());
        assert_eq!(entry.night, night);
        let sky = library.night_sky(site.id, night, Darkness::Astronomical).await.unwrap();
        assert_eq!(entry.moon, sky.moon);
        assert_eq!(entry.darkness, sky.darkness);
        let dark =
            sky.darkness.as_ref().map_or(0, |dark| (dark.end_utc - dark.start_utc).whole_seconds());
        assert_eq!(i64::from(entry.dark_seconds), dark, "{night}");
        let graded = tonight(&library, night).await.goals;
        // The calendar leaves the Moon penalty series to Tonight.
        let suited: Vec<_> = graded
            .iter()
            .filter(|grade| grade.suits())
            .cloned()
            .map(|grade| GoalGrade { moon_penalty: None, ..grade })
            .collect();
        assert_eq!(entry.suited_goals, suited, "{night}");
        for ruled_out in &entry.moon_ruled_out_goals {
            assert_eq!(ruled_out.grade, Some(BandGrade::Poor));
        }
    }
    let full = &calendar.nights[3];
    assert_eq!(full.night, FULL);
    let channels = |grades: &[GoalGrade]| -> Vec<Option<String>> {
        grades.iter().map(|grade| grade.channel.clone()).collect()
    };
    assert_eq!(channels(&full.suited_goals), [Some("Ha".to_owned())]);
    assert_eq!(channels(&full.moon_ruled_out_goals), [Some("OIII".to_owned())]);
}

/// PLAN-FR-12, PLAN-TGT-FR-18: every calendar night lists the same plan, in
/// schedule order, whatever the night; a cleared plan lists none.
#[tokio::test]
async fn calendar_lists_the_saved_plan_on_every_night() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    let ngc = ngc7000(&library).await;
    let m31 = saved(&library, "M 31", Some((10.68, 41.27))).await;
    let first = FULL - Duration::days(1);
    let catalog = library.catalog();
    catalog.set_planned(m31, true, 0).await.unwrap();
    catalog.set_planned(ngc, true, 1).await.unwrap();

    let listed = calendar(&library, first, 3).await;
    let planned: Vec<Vec<Uuid>> =
        listed.nights.iter().map(|night| night.planned_targets.clone()).collect();
    assert_eq!(planned, [vec![m31, ngc], vec![m31, ngc], vec![m31, ngc]]);

    catalog.delete_plan(2).await.unwrap();
    let cleared = calendar(&library, first, 3).await;
    assert!(cleared.nights.iter().all(|night| night.planned_targets.is_empty()));
}

/// Tonight, the calendar and a Target's Project gaps read every open
/// Project, not one page: with 1,000 open Projects named before it, Late's
/// suited goal is still graded and its gaps still listed.
#[tokio::test]
async fn a_suited_goal_past_the_first_thousand_projects_still_counts() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    home_site(&library).await;
    curves(&library).await;
    let target = ngc7000(&library).await;
    let rig = mono(&library).await;
    let input = |name: String| ProjectInput {
        name,
        notes: None,
        subjects: vec![SubjectInput { target_id: target, name: None }],
        rig_ids: vec![rig],
        goals: vec![GoalInput {
            target_id: target,
            group_id: None,
            goal: GoalSpec::Integration {
                channel: Some("Ha".into()),
                goal_seconds: 36_000,
                quality_bars: Vec::new(),
            },
        }],
    };
    for index in 0..1_000 {
        library.catalog().create_project(&input(format!("Early {index:04}"))).await.unwrap();
    }
    let late = library.catalog().create_project(&input("Late".into())).await.unwrap();
    let graded = |grades: &[GoalGrade]| grades.iter().filter(|g| g.project_id == late.id).count();

    let tonight = tonight(&library, FULL).await;
    assert_eq!(tonight.goals.len(), 1_001, "every open Project's goal");
    assert_eq!(graded(&tonight.goals), 1, "Late's goal is graded");
    let night = calendar(&library, FULL, 1).await.nights.remove(0);
    assert_eq!(graded(&night.suited_goals), 1, "Late's goal suits the full Moon in Ha");
    let gaps = library.target_project_gaps(target).await.unwrap();
    assert_eq!(gaps.len(), 1_001, "every open Project with the Target");
    assert!(gaps.iter().any(|gap| gap.project_id == late.id), "Late's gaps are listed");
}

/// Tonight checks the site before Home's criteria: without a default site,
/// a malformed criteria row is never read and Tonight names `NoSite`; with a
/// site the malformed row is still an error.
#[tokio::test]
async fn tonight_without_a_site_ignores_malformed_criteria() {
    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::{Connection, SqliteConnection};

    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = open(&database).await;
    save_criteria(&library, &criteria()).await;
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    sqlx::query("UPDATE library_plan_criteria SET moon = '\"not curves\"' WHERE id = 1")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let none = library.tonight(&TonightQuery { night: Some(FULL) }).await.unwrap();
    assert_eq!(none.unavailable_reason, Some(HomePlanningUnavailable::NoSite));

    default_site(&library).await;
    let error = library.tonight(&TonightQuery { night: Some(FULL) }).await.unwrap_err();
    assert_eq!(error.code().as_str(), "persistence_failure", "{error}");
}
