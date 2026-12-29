// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Round 2 of the plan-criteria IPC review (spec 063,
//! `contracts/plan-criteria-ipc.md`, "Where Moon limits are reported" and
//! "Altitude: site floor and criteria"): every reply reports the nightly Moon
//! limit of its bands in its one named location, `visible` is physical and
//! independent of the usable window, a mono rig without filters plans with no
//! Moon rule and reports no limit, and the site's obstruction floor and the
//! effective minimum altitude bound a usable minute together.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::notifier::{Clock, Notifier, NotifierFuture, ReminderNotice, SubmitOutcome};
use platevault_core::planning::night_sky;
use platevault_core::planning_calendar::CalendarQuery;
use platevault_core::planning_project::ProjectPlanningQuery;
use platevault_core::targets::{user_target, ObjectType, UserTargetInput, ICRS_FRAME};
use platevault_core::tonight::TonightQuery;
use platevault_core::*;
use time::macros::{date, datetime};
use time::{Date, Duration, OffsetDateTime};
use uuid::Uuid;

const BACKYARD: (f64, f64) = (52.09, 5.12);
const ANDROMEDA: (f64, f64) = (10.684_708, 41.268_75);
const PLEIADES: (f64, f64) = (56.75, 24.116_667);
const BANDS: [Band; 7] = [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii];

async fn open(temp: &tempfile::TempDir) -> Arc<Library> {
    Library::open(&temp.path().join("library.sqlite"), None).await.unwrap()
}

/// Every band graded by its curve instead of the physical model, so a limit
/// is the curve's separation.
async fn curve_every_band(library: &Library) {
    let catalog = library.catalog();
    let mut moon = catalog.library_moon_settings().await.unwrap();
    moon.settings.curve_override.extend(BANDS);
    catalog.save_library_moon_settings(moon.revision, &moon.settings).await.unwrap();
}

/// A saved site at Backyard with the obstruction `floor`; not the default.
async fn site_with_floor(library: &Library, name: &str, floor: Option<f64>) -> Uuid {
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: name.into(),
        latitude_deg: BACKYARD.0,
        longitude_deg: BACKYARD.1,
        elevation_m: None,
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: floor,
    };
    library.save_site(None, None, &input).await.unwrap().site.id
}

/// A saved site at Backyard with no floor, made the default.
async fn default_site(library: &Library) -> Uuid {
    let id = site_with_floor(library, "Backyard", None).await;
    let settings = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(Some(id), settings).await.unwrap();
    id
}

/// A saved user Target in My targets.
async fn mine(library: &Library, designation: &str, at: Option<(f64, f64)>) -> Uuid {
    let candidate = user_target(&UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::Galaxy,
        coordinates: at.map(|(ra_deg, dec_deg)| SkyCoordinates {
            ra_deg,
            dec_deg,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap();
    library.catalog().set_favourite(candidate.id, true).await.unwrap();
    candidate.id
}

/// A saved mono rig; it has no filters until some are saved.
fn rig(name: &str) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some(name.into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Mono),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

/// Save the library criteria changed by `change`.
async fn change_criteria(library: &Library, change: impl FnOnce(&mut PlanCriteriaValues)) {
    let catalog = library.catalog();
    let mut saved = catalog.library_plan_criteria().await.unwrap();
    change(&mut saved.criteria);
    catalog.save_library_plan_criteria(saved.revision, &saved.criteria).await.unwrap();
}

fn targets_query(site: Option<Uuid>, night: Option<Date>) -> TargetsQuery {
    TargetsQuery { show: TargetsShow::MyTargets, site_id: site, night, ..TargetsQuery::default() }
}

fn window_query(target: Uuid, site: Uuid, first_night: Date, nights: u32) -> WindowQuery {
    WindowQuery {
        target_id: target,
        site_id: site,
        first_night,
        nights,
        criteria: None,
        project_id: None,
        moon_curves: None,
    }
}

/// The Moon's age at `night`'s midpoint at Backyard, in days from full.
async fn moon_age(library: &Library, site: Uuid, night: Date) -> f64 {
    let site = library.catalog().site(site).await.unwrap();
    night_sky(&site, night, Darkness::Astronomical).unwrap().moon.age_days
}

/// A night whose Moon is about 10 days from full at Backyard.
async fn ten_day_night(library: &Library, site: Uuid) -> Date {
    for offset in 0..40 {
        let night = date!(2026 - 10 - 01) + Duration::days(offset);
        if (moon_age(library, site, night).await - 10.0).abs() < 0.5 {
            return night;
        }
    }
    panic!("no night with a Moon about 10 days from full");
}

/// The criterion a curve asks at `age`, from the contract's formula
/// `distance / (1 + (age / width)^2)`.
fn asked(curve: MoonAvoidanceCurve, age: f64) -> MoonCriterion {
    let separation = curve.distance_deg / (1.0 + (age / curve.width_days).powi(2));
    if separation <= 0.0 {
        MoonCriterion::None
    } else if separation >= 180.0 {
        MoonCriterion::BelowHorizon
    } else {
        MoonCriterion::MinSeparation { min_separation_deg: separation }
    }
}

fn same_criterion(first: MoonCriterion, second: MoonCriterion) -> bool {
    match (first, second) {
        (
            MoonCriterion::MinSeparation { min_separation_deg: a },
            MoonCriterion::MinSeparation { min_separation_deg: b },
        ) => (a - b).abs() < 1e-6,
        (a, b) => a == b,
    }
}

/// `limits` holds exactly one entry per band of `bands` for `night`, in
/// order, each the band's saved curve at the night's Moon age.
fn assert_limits(
    limits: &[NightMoonLimit],
    night: Date,
    bands: &[Band],
    curves: &MoonAvoidance,
    age: f64,
) {
    let named: Vec<(Date, Band)> = limits.iter().map(|limit| (limit.night, limit.band)).collect();
    let expected: Vec<(Date, Band)> = bands.iter().map(|band| (night, *band)).collect();
    assert_eq!(named, expected);
    for limit in limits {
        let want = asked(curves.curve(limit.band), age);
        assert!(
            same_criterion(limit.moon, want),
            "{:?}: {:?} is not {want:?}",
            limit.band,
            limit.moon
        );
    }
}

fn spans(set: &WindowSet) -> Vec<(OffsetDateTime, OffsetDateTime)> {
    set.windows().map(|window| (window.start_utc, window.end_utc)).collect()
}

fn minutes(set: &WindowSet) -> u32 {
    set.windows().map(|window| window.duration_minutes).sum()
}

// ---------------------------------------------------------------------------
// Moon limits per reply
// ---------------------------------------------------------------------------

/// The acceptance case of "Where Moon limits are reported": the seed holds Ha
/// 50 degrees over 4 days and OIII 80 over 4, and a 10-day-old Moon asks
/// them differently. With no rig the Targets page and detail, Tonight and the
/// calendar's night all answer the same Ha and OIII limits. Before this change
/// none of these replies carried a limit, so the fields do not exist there.
#[tokio::test]
async fn ha_and_oiii_limits_differ_at_a_ten_day_moon_in_every_reply() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    let site = default_site(&library).await;
    let target = mine(&library, "Andromeda", Some(ANDROMEDA)).await;
    let curves = library.catalog().library_plan_criteria().await.unwrap().criteria.moon;
    assert_eq!(curves.curve(Band::Ha), MoonAvoidanceCurve { distance_deg: 50.0, width_days: 4.0 });
    assert_eq!(
        curves.curve(Band::Oiii),
        MoonAvoidanceCurve { distance_deg: 80.0, width_days: 4.0 }
    );
    let night = ten_day_night(&library, site).await;
    let age = moon_age(&library, site, night).await;

    let page = library.target_rows(&targets_query(Some(site), Some(night))).await.unwrap();
    assert_eq!(page.bands, BANDS);
    assert_limits(&page.moon_limits, night, &BANDS, &curves, age);
    let limit = |band| page.moon_limits.iter().find(|limit| limit.band == band).unwrap().moon;
    assert!(!same_criterion(limit(Band::Ha), limit(Band::Oiii)), "Ha and OIII differ");
    assert!(matches!(limit(Band::Ha), MoonCriterion::MinSeparation { .. }));
    assert!(matches!(limit(Band::Oiii), MoonCriterion::MinSeparation { .. }));

    let detail =
        library.targets_get(target, &targets_query(Some(site), Some(night))).await.unwrap();
    assert_eq!(detail.moon_limits, page.moon_limits);

    let tonight = library.tonight(&TonightQuery { night: Some(night) }).await.unwrap();
    assert_eq!(tonight.night, Some(night));
    assert_eq!(tonight.moon_limits, page.moon_limits);

    let calendar =
        library.planning_calendar(&CalendarQuery { first_night: night, nights: 2 }).await.unwrap();
    assert_eq!(calendar.nights[0].night, night);
    assert_eq!(calendar.nights[0].moon_limits, page.moon_limits);
    let next = calendar.nights[1].night;
    let next_age = moon_age(&library, site, next).await;
    assert_limits(&calendar.nights[1].moon_limits, next, &BANDS, &curves, next_age);
}

/// A reply without a night, a site or a band in context reports no limit, and
/// a window set reports exactly one per planned night.
#[tokio::test]
async fn limits_are_empty_where_the_table_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    curve_every_band(&library).await;
    let target = mine(&library, "Andromeda", Some(ANDROMEDA)).await;

    // No site: no basis on the page and the detail, no night in Tonight.
    let page =
        library.target_rows(&targets_query(None, Some(date!(2026 - 11 - 09)))).await.unwrap();
    assert!(page.basis.is_none());
    assert_eq!(page.moon_limits, []);
    let detail = library.targets_get(target, &targets_query(None, None)).await.unwrap();
    assert!(detail.basis.is_none());
    assert_eq!(detail.moon_limits, []);
    let tonight =
        library.tonight(&TonightQuery { night: Some(date!(2026 - 11 - 09)) }).await.unwrap();
    assert!(tonight.night.is_none());
    assert_eq!(tonight.moon_limits, []);

    // A site: a limit per band of the page; a window set holds one per night.
    let site = default_site(&library).await;
    let night = date!(2026 - 11 - 09);
    let page = library.target_rows(&targets_query(Some(site), Some(night))).await.unwrap();
    assert_eq!(page.moon_limits.len(), 7);
    let curves = library.catalog().library_plan_criteria().await.unwrap().criteria.moon;
    let set = library.compute_windows(&window_query(target, site, night, 3)).await.unwrap();
    assert_eq!(set.nights.len(), 3);
    let planned: Vec<Date> = set.moon_limits.iter().map(|limit| limit.night).collect();
    assert_eq!(planned, set.nights.iter().map(|plan| plan.night).collect::<Vec<_>>());
    for limit in &set.moon_limits {
        let age = moon_age(&library, site, limit.night).await;
        let want = asked(curves.curve(limit.band), age);
        assert!(same_criterion(limit.moon, want), "{limit:?} is not {want:?}");
    }
}

/// A Project page reports a limit per planned night and band of its goals: a
/// Ha goal on a Ha and OIII rig is Ha alone, and no site reports none.
#[tokio::test]
async fn project_planning_reports_the_bands_of_its_goals() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    let target = mine(&library, "Andromeda", Some(ANDROMEDA)).await;
    let catalog = library.catalog();
    let esprit = catalog.save_equipment(&rig("Esprit 100"), None).await.unwrap().id;
    let filter = |name: &str, band| RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[band]),
        id: Uuid::new_v4(),
        name: name.into(),
        match_values: vec![name.into()],
        bands: vec![band],
    };
    library
        .save_rig_filters(esprit, &[filter("Ha", Band::Ha), filter("OIII", Band::Oiii)], 0)
        .await
        .unwrap();
    let project = catalog
        .create_project(&ProjectInput {
            name: "Ha only".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target, name: None }],
            rig_ids: vec![esprit],
            goals: vec![GoalInput {
                target_id: target,
                group_id: None,
                goal: GoalSpec::Integration {
                    channel: Some("Ha".into()),
                    goal_seconds: 36_000,
                    quality_bars: Vec::new(),
                },
            }],
        })
        .await
        .unwrap();
    let first = date!(2026 - 11 - 09);
    let query = ProjectPlanningQuery {
        project_id: project.id,
        site_id: None,
        first_night: first,
        nights: 3,
        criteria: None,
    };
    let none = library.project_planning(&query).await.unwrap();
    assert_eq!(none.unavailable_reason, Some(PlanningUnknownReason::NoSite));
    assert_eq!(none.moon_limits, []);

    let site = default_site(&library).await;
    let curves = catalog.library_plan_criteria().await.unwrap().criteria.moon;
    let planning = library.project_planning(&query).await.unwrap();
    assert_eq!(planning.moon_limits.len(), 3);
    for (index, limit) in planning.moon_limits.iter().enumerate() {
        let night = first + Duration::days(i64::try_from(index).unwrap());
        let age = moon_age(&library, site, night).await;
        assert_limits(std::slice::from_ref(limit), night, &[Band::Ha], &curves, age);
    }
}

/// Reminder review reports the window set's limit for the nights its upcoming
/// reminders cover.
#[tokio::test]
async fn reminder_review_reports_the_limits_of_its_upcoming_nights() {
    struct Granted;
    impl Notifier for Granted {
        fn permission(&self) -> NotifierFuture<'_, PermissionState> {
            Box::pin(async { PermissionState::Granted })
        }
        fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
            Box::pin(async { PermissionState::Granted })
        }
        fn submit<'a>(&'a self, _: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
            Box::pin(async { SubmitOutcome::Submitted })
        }
    }
    struct Fixed;
    impl Clock for Fixed {
        fn now_utc(&self) -> OffsetDateTime {
            datetime!(2026-10-21 12:00 UTC)
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    curve_every_band(&library).await;
    library.attach_notifier(Arc::new(Granted), Arc::new(Fixed)).await.unwrap();
    let site = default_site(&library).await;
    let target = mine(&library, "NGC 7000", Some((314.7, 44.5))).await;
    let criteria = PlanCriteriaValues { min_duration_minutes: 30, ..PlanCriteriaValues::SEED };
    let review = library
        .review_reminders(&ReminderInput {
            target_id: target,
            project_id: None,
            criteria,
            lead_minutes: 60,
        })
        .await
        .unwrap();
    assert!(!review.upcoming.is_empty(), "the review must produce reminders");
    let nights: BTreeSet<Date> = review.upcoming.iter().map(|reminder| reminder.night).collect();
    let limited: BTreeSet<Date> = review.moon_limits.iter().map(|limit| limit.night).collect();
    assert_eq!(limited, nights);
    assert_eq!(review.moon_limits.len(), nights.len(), "one limit per night");

    let first = *nights.first().unwrap();
    let span = u32::try_from((*nights.last().unwrap() - first).whole_days() + 1).unwrap();
    let mut query = window_query(target, site, first, span);
    query.criteria = Some(criteria);
    let set = library.compute_windows(&query).await.unwrap();
    let by_night: BTreeMap<Date, NightMoonLimit> =
        set.moon_limits.iter().map(|limit| (limit.night, *limit)).collect();
    for limit in &review.moon_limits {
        let known = by_night[&limit.night];
        assert_eq!(limit.band, known.band);
        assert!(same_criterion(limit.moon, known.moon));
    }
}

// ---------------------------------------------------------------------------
// A mono rig without filters
// ---------------------------------------------------------------------------

/// A selected mono rig with no filters has no strip band: `bands: []`,
/// `moonLimits: []`, an Img time above the no-rig row's, and a window set for
/// that rig with the same windows and no limit. With no rig the page holds
/// seven limits.
#[tokio::test]
async fn a_filterless_rig_plans_with_no_moon_rule_and_reports_no_limit() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    let site = default_site(&library).await;
    let andromeda = mine(&library, "Andromeda", Some(ANDROMEDA)).await;
    let pleiades = mine(&library, "Pleiades", Some(PLEIADES)).await;
    change_criteria(&library, |criteria| {
        criteria.min_duration_minutes = 30;
        for band in BANDS {
            criteria.moon.set(band, MoonAvoidanceCurve { distance_deg: 170.0, width_days: 30.0 });
        }
    })
    .await;
    let equipment_id = library.catalog().save_equipment(&rig("Esprit 100"), None).await.unwrap().id;
    let mut exceeded = false;
    for offset in 0..14 {
        let night = date!(2026 - 10 - 20) + Duration::days(offset);
        let bare = library.target_rows(&targets_query(Some(site), Some(night))).await.unwrap();
        assert_eq!(bare.moon_limits.len(), 7, "{night}");
        let mut with_rig = targets_query(Some(site), Some(night));
        with_rig.rigs = RigSelection::Rig { equipment_id };
        let rigged = library.target_rows(&with_rig).await.unwrap();
        assert!(rigged.bands.is_empty(), "{night}");
        assert_eq!(rigged.moon_limits, [], "{night}");
        for id in [andromeda, pleiades] {
            let without = bare.rows.iter().find(|row| row.target.id == id).unwrap();
            let with = rigged.rows.iter().find(|row| row.target.id == id).unwrap();
            let (without_minutes, with_minutes) =
                (without.img_time_minutes.unwrap(), with.img_time_minutes.unwrap());
            assert!(with_minutes >= without_minutes, "{night} {id}");
            exceeded |= with_minutes > without_minutes;

            let mut request = window_query(id, site, night, 1);
            request.moon_curves = Some(RigSelection::Rig { equipment_id });
            let set = library.compute_windows(&request).await.unwrap();
            assert_eq!(set.moon_limits, [], "{night} {id}");
            assert_eq!(minutes(&set), with_minutes, "{night} {id}: the row's windows");
            let detail = library.targets_get(id, &with_rig).await.unwrap();
            assert_eq!(detail.moon_limits, [], "{night} {id}");
        }
    }
    assert!(exceeded, "a night must have the Moon cut a no-rig row");
}

// ---------------------------------------------------------------------------
// Visible
// ---------------------------------------------------------------------------

/// A Target above the site's floor in the darkness is visible whatever the
/// criteria leave usable: a minimum duration no window reaches, or a minimum
/// altitude above its peak, give no minute and `visible: true`; a floor above
/// its peak, or a Target that never rises, gives `visible: false`. The row
/// agrees, and a Target without coordinates has no `visible`.
#[tokio::test]
async fn visible_is_physical_and_independent_of_the_usable_window() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    let site = default_site(&library).await;
    let andromeda = mine(&library, "Andromeda", Some(ANDROMEDA)).await;
    let southern = mine(&library, "Southern", Some((10.0, -80.0))).await;
    let nowhere = mine(&library, "Nowhere", None).await;
    let night = date!(2026 - 11 - 09);

    let usable = PlanCriteriaValues { min_duration_minutes: 30, ..PlanCriteriaValues::SEED };
    let mut request = window_query(andromeda, site, night, 1);
    request.criteria = Some(usable);
    let set = library.compute_windows(&request).await.unwrap();
    assert!(minutes(&set) > 0);
    assert!(set.nights[0].visible);

    let too_long = PlanCriteriaValues { min_duration_minutes: 1440, ..usable };
    request.criteria = Some(too_long);
    let set = library.compute_windows(&request).await.unwrap();
    assert_eq!(set.nights[0].windows, []);
    assert!(set.nights[0].visible, "visible with no usable window");
    // An edited minimum duration in the query would filter the zero-minute
    // row out of the page, so the library holds it.
    change_criteria(&library, |criteria| criteria.min_duration_minutes = 1440).await;
    let page = library.target_rows(&targets_query(Some(site), Some(night))).await.unwrap();
    let row = |id| {
        let found = page.rows.iter().find(|row| row.target.id == id);
        found.unwrap_or_else(|| panic!("{id} is not listed: {:?}", page.rows.len()))
    };
    assert_eq!((row(andromeda).visible, row(andromeda).img_time_minutes), (Some(true), Some(0)));

    let too_high = PlanCriteriaValues { min_altitude_deg: 85.0, ..usable };
    request.criteria = Some(too_high);
    let set = library.compute_windows(&request).await.unwrap();
    assert_eq!(set.nights[0].windows, []);
    assert_eq!(set.nights[0].no_window_reason, Some(NoWindowReason::BelowMinimumAltitude));
    assert!(set.nights[0].visible);

    assert_eq!(row(southern).visible, Some(false), "never above the horizon");
    assert_eq!(row(nowhere).visible, None);
    assert!(row(nowhere).unknown_reason.is_some());
    let mut never = window_query(southern, site, night, 1);
    never.criteria = Some(usable);
    let set = library.compute_windows(&never).await.unwrap();
    assert_eq!(set.nights[0].no_window_reason, Some(NoWindowReason::TargetNeverAbove));
    assert!(!set.nights[0].visible);

    // Andromeda peaks near 79 degrees: a floor of 80 hides it.
    let walled = site_with_floor(&library, "Walled", Some(80.0)).await;
    let mut request = window_query(andromeda, walled, night, 1);
    request.criteria = Some(usable);
    let set = library.compute_windows(&request).await.unwrap();
    assert!(!set.nights[0].visible);
    assert_eq!(set.nights[0].no_window_reason, Some(NoWindowReason::TargetNeverAbove));
    let page = library.target_rows(&targets_query(Some(walled), Some(night))).await.unwrap();
    assert_eq!(row_of(&page, andromeda).visible, Some(false));
}

fn row_of(page: &TargetsPage, id: Uuid) -> &TargetRow {
    page.rows.iter().find(|row| row.target.id == id).unwrap()
}

// ---------------------------------------------------------------------------
// Site obstruction floor versus minimum altitude
// ---------------------------------------------------------------------------

/// A usable minute is at or above the higher of the site's floor and the
/// effective minimum altitude, saved through `save_site`. A floor of 40
/// degrees over a minimum of 10 plans as a minimum of 40 does; a minimum of
/// 40 over a floor of 10 plans as a minimum of 40 with no floor. The windows
/// and the Targets rows agree.
#[tokio::test]
async fn the_higher_of_floor_and_minimum_altitude_bounds_the_windows_and_rows() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp).await;
    let andromeda = mine(&library, "Andromeda", Some(ANDROMEDA)).await;
    let flat = site_with_floor(&library, "Flat", None).await;
    let high = site_with_floor(&library, "High floor", Some(40.0)).await;
    let low = site_with_floor(&library, "Low floor", Some(10.0)).await;
    for (site, floor) in [(flat, 0.0), (high, 40.0), (low, 10.0)] {
        let listed = library.catalog().list_sites().await.unwrap();
        let saved = listed.sites.iter().find(|saved| saved.id == site).unwrap();
        assert_eq!(saved.obstruction_floor_deg, floor);
    }
    let night = date!(2026 - 11 - 09);
    // The rows' Img time is the best band's clear time: the same as the
    // windows' under every band's own curve, which a new Moon barely limits.
    let read = |site| {
        let library = library.clone();
        async move {
            let set = library
                .compute_windows(&WindowQuery {
                    moon_curves: Some(RigSelection::None),
                    ..window_query(andromeda, site, night, 1)
                })
                .await
                .unwrap();
            let page = library.target_rows(&targets_query(Some(site), Some(night))).await.unwrap();
            let row = row_of(&page, andromeda);
            assert_eq!(row.img_time_minutes, Some(minutes(&set)), "rows follow windows");
            assert_eq!(row.visible, Some(true));
            (spans(&set), minutes(&set))
        }
    };

    change_criteria(&library, |criteria| {
        criteria.min_altitude_deg = 10.0;
        criteria.min_duration_minutes = 30;
    })
    .await;
    let (open_sky, open_minutes) = read(flat).await;
    let (floored, floored_minutes) = read(high).await;
    assert!(floored_minutes < open_minutes, "the 40 degree floor wins over a 10 degree minimum");
    assert_ne!(floored, open_sky, "the floor moves a window edge");

    change_criteria(&library, |criteria| criteria.min_altitude_deg = 40.0).await;
    let (minimum, minimum_minutes) = read(flat).await;
    assert_eq!(
        (floored, floored_minutes),
        (minimum.clone(), minimum_minutes),
        "floor 40 = minimum 40"
    );
    let (under_minimum, _) = read(low).await;
    assert_eq!(under_minimum, minimum, "a 40 degree minimum wins over a 10 degree floor");
    let (still_floored, _) = read(high).await;
    assert_eq!(still_floored, minimum, "equal limits change nothing");
}
