// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The site's obstruction floor bounds usable windows (spec 063, FR-044,
//! FR-044-AC-05): at a site whose floor is above the criteria's minimum
//! altitude, every usable window starts at the floor, and the Plan detail,
//! the Targets list, the calendar's night windows and the calendar export
//! agree on those windows.

use platevault_core::calendar::render_ics;
use platevault_core::library::Library;
use platevault_core::planning::{
    compute_windows_fixed, night_spans, night_windows, target_night, NightContext,
};
use platevault_core::{
    Band, CalendarSnapshot, Darkness, MoonAvoidanceCurve, MoonCriterion, NoWindowReason,
    ObservingSite, ObservingWindow, PlanCriteria, PlanCriteriaValues, Provenance, SiteInput,
    SkyCoordinates, TargetCandidate, TargetRecord, WindowQuery, WindowSet,
};
use skymath::{alt_az, moon_position_topocentric, Angle, Equatorial, Location};
use time::macros::{date, datetime};
use time::{Date, Duration, OffsetDateTime};
use uuid::Uuid;

const FIRST_NIGHT: Date = date!(2026 - 10 - 20);
const NIGHTS: u32 = 3;

fn backyard(obstruction_floor_deg: f64) -> ObservingSite {
    ObservingSite {
        id: Uuid::new_v4(),
        name: "Backyard".into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg,
        bortle_class: None,
        sqm_override: None,
        effective_sqm: 20.0,
        sqm_source: platevault_model::SqmSource::Assumed,
        revision: 1,
        created_at: "2026-10-01T10:00:00Z".into(),
        updated_at: "2026-10-01T10:00:00Z".into(),
    }
}

/// NGC 7000 from 52° N: near the zenith at evening transit, about 6° at
/// lower culmination, so a 10° minimum keeps hours below 45°.
fn ngc_7000() -> TargetRecord {
    record(candidate("NGC 7000", 314.75, 44.33))
}

/// A Target on the celestial equator's south side whose upper culmination
/// from 52.09° N is about 35°, near local midnight in late October.
fn low_peak() -> TargetRecord {
    record(candidate("Low peak", 30.0, -2.91))
}

fn candidate(designation: &str, ra_deg: f64, dec_deg: f64) -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: "HII".into(),
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

fn record(candidate: TargetCandidate) -> TargetRecord {
    TargetRecord { candidate, decision_revision: 1 }
}

fn low_criteria() -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 10.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::None,
        min_duration_minutes: 30,
    }
}

fn detail(target: &TargetRecord, site: &ObservingSite) -> WindowSet {
    let query = WindowQuery {
        target_id: target.candidate.id,
        site_id: site.id,
        first_night: FIRST_NIGHT,
        nights: NIGHTS,
        criteria: None,
        project_id: None,
        moon_curves: None,
    };
    compute_windows_fixed(target, site, &query, &low_criteria()).unwrap()
}

fn windows_of(set: &WindowSet) -> Vec<ObservingWindow> {
    set.nights.iter().flat_map(|night| night.windows.clone()).collect()
}

/// The Target's altitude at `at` from `site`, sampled directly with skymath.
fn altitude(target: &TargetRecord, site: &ObservingSite, at: OffsetDateTime) -> f64 {
    let coordinates = target.candidate.coordinates.as_ref().unwrap();
    let position = Equatorial::j2000(
        Angle::from_degrees(coordinates.ra_deg),
        Angle::from_degrees(coordinates.dec_deg),
    )
    .unwrap();
    let location = Location::new(
        Angle::from_degrees(site.latitude_deg),
        Angle::from_degrees(site.longitude_deg),
        site.elevation_m.unwrap_or(0.0),
    )
    .unwrap();
    alt_az(position, at, &location).altitude.degrees()
}

fn lowest_minute(target: &TargetRecord, site: &ObservingSite, windows: &[ObservingWindow]) -> f64 {
    windows
        .iter()
        .flat_map(|window| {
            let minutes = (window.end_utc - window.start_utc).whole_minutes();
            (0..=minutes).map(move |minute| window.start_utc + Duration::minutes(minute))
        })
        .map(|at| altitude(target, site, at))
        .fold(f64::INFINITY, f64::min)
}

/// Control: without a floor the 10° minimum lists minutes below 45°, so the
/// floored assertion below is not met by the Target's geometry alone.
#[test]
fn without_a_floor_the_windows_reach_below_45_degrees() {
    let (target, site) = (ngc_7000(), backyard(0.0));
    let windows = windows_of(&detail(&target, &site));
    assert_ne!(windows.len(), 0);
    assert!(lowest_minute(&target, &site, &windows) < 40.0);
}

#[test]
fn a_45_degree_floor_bounds_every_usable_window_above_a_10_degree_minimum() {
    let (target, site) = (ngc_7000(), backyard(45.0));
    let set = detail(&target, &site);
    let windows = windows_of(&set);
    assert_ne!(windows.len(), 0, "the Target clears 45° in darkness");
    let lowest = lowest_minute(&target, &site, &windows);
    assert!(lowest >= 45.0, "lowest listed minute at {lowest}°");
    // The floor, not darkness, ends a window as the Target sinks through 45°.
    assert!(
        windows.iter().any(|window| (altitude(&target, &site, window.end_utc) - 45.0).abs() < 1.0),
        "no window ends at the floor"
    );
    // The basis keeps the criteria the caller asked for.
    assert!((set.basis.criteria.values.min_altitude_deg - 10.0).abs() < f64::EPSILON);
    assert!((set.basis.site.obstruction_floor_deg - 45.0).abs() < f64::EPSILON);
}

#[test]
fn list_calendar_and_export_agree_with_the_floored_detail() {
    let (target, site) = (ngc_7000(), backyard(45.0));
    let set = detail(&target, &site);
    for plan in &set.nights {
        let context = NightContext::new(&site, plan.night, &low_criteria()).unwrap();
        let listed = target_night(&context, &target, &site).unwrap().unwrap();
        assert_eq!(listed.plan.windows, plan.windows, "Targets list, night {}", plan.night);
        let minutes: u32 = plan.windows.iter().map(|window| window.duration_minutes).sum();
        assert_eq!(listed.img_time_minutes, minutes, "Img time, night {}", plan.night);
        let calendar = night_windows(&context, &target, &site).unwrap().unwrap();
        assert_eq!(calendar, plan.windows, "calendar, night {}", plan.night);
    }

    let windows = windows_of(&set);
    let snapshot = CalendarSnapshot {
        target_id: target.candidate.id,
        target_revision: target.decision_revision,
        designation: target.candidate.designation,
        site: set.basis.site.clone(),
        time_zone: set.basis.time_zone.clone(),
        first_night: FIRST_NIGHT,
        last_night: set.nights.last().unwrap().night,
        criteria: set.basis.criteria,
        windows: windows.clone(),
        moon_limits: Vec::new(),
    };
    let ics = render_ics(&snapshot, datetime!(2026-10-19 09:00 UTC)).replace("\r\n ", "");
    let starts: Vec<&str> =
        ics.split("\r\n").filter_map(|line| line.strip_prefix("DTSTART:")).collect();
    let expected: Vec<String> = windows
        .iter()
        .map(|window| {
            let at = window.start_utc;
            format!(
                "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
                at.year(),
                u8::from(at.month()),
                at.day(),
                at.hour(),
                at.minute(),
                at.second()
            )
        })
        .collect();
    assert_eq!(starts, expected, "export");
}

fn plan(
    target: &TargetRecord,
    site: &ObservingSite,
    first_night: Date,
    nights: u32,
    criteria: PlanCriteria,
) -> WindowSet {
    let query = WindowQuery {
        target_id: target.candidate.id,
        site_id: site.id,
        first_night,
        nights,
        criteria: None,
        project_id: None,
        moon_curves: None,
    };
    compute_windows_fixed(target, site, &query, &criteria).unwrap()
}

fn location(site: &ObservingSite) -> Location {
    Location::new(
        Angle::from_degrees(site.latitude_deg),
        Angle::from_degrees(site.longitude_deg),
        site.elevation_m.unwrap_or(0.0),
    )
    .unwrap()
}

fn moon_altitude(site: &ObservingSite, at: OffsetDateTime) -> f64 {
    let location = location(site);
    alt_az(moon_position_topocentric(at, &location), at, &location).altitude.degrees()
}

/// The seed's scalars with no Moon limit on any band, so only the altitude can bind.
fn open_moon() -> PlanCriteriaValues {
    let mut values = PlanCriteriaValues::SEED;
    for band in [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii] {
        values.moon.set(band, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 0.5 });
    }
    values
}

fn minimum(min_altitude_deg: f64) -> PlanCriteria {
    PlanCriteria { min_altitude_deg, moon: MoonCriterion::None, ..low_criteria() }
}

/// FR-044-AC-05 through the site commands: a 10° floor saved and read back,
/// a 45° minimum and a Target peaking at 35° in darkness. The Target is
/// visible with no usable window (`BelowMinimumAltitude`, never
/// `TargetNeverAbove`); its rise and set are its 10° crossings under either
/// minimum; under the library's 30° its windows start at its 30° crossing.
#[tokio::test]
async fn a_visible_target_below_the_minimum_has_no_usable_window_and_keeps_its_rise_and_set() {
    let temp = tempfile::tempdir().unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Backyard".into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: Some(10.0),
    };
    library.save_site(None, None, &input).await.unwrap();
    let site = library.catalog().list_sites().await.unwrap().sites.remove(0);
    assert!((site.obstruction_floor_deg - 10.0).abs() < f64::EPSILON);
    let target = library.catalog().save_target(&low_peak().candidate, None).await.unwrap();

    let query = |min_altitude_deg| WindowQuery {
        target_id: target.candidate.id,
        site_id: site.id,
        first_night: FIRST_NIGHT,
        nights: NIGHTS,
        criteria: Some(PlanCriteriaValues { min_altitude_deg, ..open_moon() }),
        project_id: None,
        moon_curves: None,
    };
    let high = library.compute_windows(&query(45.0)).await.unwrap();
    let library_minimum = library.compute_windows(&query(30.0)).await.unwrap();
    for (strict, loose) in high.nights.iter().zip(&library_minimum.nights) {
        let night = strict.night;
        assert_eq!(strict.windows, [] as [ObservingWindow; 0], "night {night}");
        assert_eq!(
            strict.no_window_reason,
            Some(NoWindowReason::BelowMinimumAltitude),
            "night {night}"
        );
        let context = NightContext::new(&site, night, &minimum(45.0)).unwrap();
        let listed = target_night(&context, &target, &site).unwrap().unwrap();
        assert_eq!(listed.img_time_minutes, 0, "Targets list, night {night}");
        assert_eq!(listed.plan, *strict, "Targets list, night {night}");
        let peak = listed.peak_dark_altitude_deg.unwrap();
        assert!((30.0..45.0).contains(&peak), "peak in darkness {peak}°, night {night}");

        assert_ne!(loose.windows.len(), 0, "a window at 30°, night {night}");
        assert!(
            loose
                .windows
                .iter()
                .any(|w| (altitude(&target, &site, w.start_utc) - 30.0).abs() < 1.0),
            "no window starts at the 30° crossing, night {night}"
        );

        // Rise and set: the 10° floor crossings, whatever the minimum.
        let visible = night_spans(&target, &site, night, &minimum(45.0)).unwrap().visible;
        let same = night_spans(&target, &site, night, &minimum(30.0)).unwrap().visible;
        assert_eq!(visible, same, "rise and set move with the minimum, night {night}");
        assert_ne!(visible.len(), 0, "visible, night {night}");
        for span in &visible {
            for edge in [span.start, span.end] {
                let at = altitude(&target, &site, edge);
                assert!((at - 10.0).abs() < 0.5, "rise or set at {at}°, night {night}");
            }
        }
    }
}

/// Moon-up is bounded by the site's floor (plan-criteria IPC, "Altitude: site
/// floor and criteria"): with a 45° floor and the Moon below the Horizon
/// rule, a minute with the Moon under 45° is not excluded by the Moon, in the
/// Plan detail and in the Targets list.
#[test]
fn the_moon_below_the_floor_does_not_exclude_a_usable_minute() {
    let (target, site) = (ngc_7000(), backyard(45.0));
    let first = date!(2026 - 10 - 15);
    let nights = 14;
    let below = PlanCriteria { moon: MoonCriterion::BelowHorizon, ..low_criteria() };
    let free = plan(&target, &site, first, nights, low_criteria());
    let ruled = plan(&target, &site, first, nights, below);
    let ruled_windows = windows_of(&ruled);
    let listed = |at: OffsetDateTime| {
        ruled_windows.iter().any(|window| window.start_utc <= at && at <= window.end_utc)
    };
    let mut low_moon_minutes = 0;
    for window in windows_of(&free) {
        let minutes = (window.end_utc - window.start_utc).whole_minutes();
        for minute in 2..=minutes - 2 {
            let at = window.start_utc + Duration::minutes(minute);
            let moon = moon_altitude(&site, at);
            if moon < 44.5 {
                assert!(listed(at), "{at}: Moon at {moon}° excludes a usable minute");
                if moon > 0.5 {
                    low_moon_minutes += 1;
                }
            }
        }
    }
    assert!(low_moon_minutes >= 60, "only {low_moon_minutes} minutes with the Moon up below 45°");
    for window in &ruled_windows {
        for at in [window.start_utc, window.end_utc] {
            assert!(moon_altitude(&site, at) < 45.5, "{at}: listed with the Moon over the floor");
        }
    }
    for night in &ruled.nights {
        let context = NightContext::new(&site, night.night, &below).unwrap();
        let row = target_night(&context, &target, &site).unwrap().unwrap();
        assert_eq!(row.plan, *night, "Targets list, night {}", night.night);
    }
}
