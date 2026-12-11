// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The site's obstruction floor bounds usable windows (spec 063, FR-044,
//! FR-044-AC-05): at a site whose floor is above the criteria's minimum
//! altitude, every usable window starts at the floor, and the Plan detail,
//! the Targets list, the calendar's night windows and the calendar export
//! agree on those windows.

use platevault_core::calendar::render_ics;
use platevault_core::planning::{compute_windows, night_windows, target_night, NightContext};
use platevault_core::{
    CalendarSnapshot, Darkness, MoonCriterion, ObservingSite, ObservingWindow, PlanCriteria,
    Provenance, SkyCoordinates, TargetCandidate, TargetRecord, WindowQuery, WindowSet,
};
use skymath::{alt_az, Angle, Equatorial, Location};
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
        revision: 1,
        created_at: "2026-10-01T10:00:00Z".into(),
        updated_at: "2026-10-01T10:00:00Z".into(),
    }
}

/// NGC 7000 from 52° N: near the zenith at evening transit, about 6° at
/// lower culmination, so a 10° minimum keeps hours below 45°.
fn ngc_7000() -> TargetRecord {
    TargetRecord {
        candidate: TargetCandidate {
            id: Uuid::new_v4(),
            designation: "NGC 7000".into(),
            aliases: Vec::new(),
            common_name: Some("North America Nebula".into()),
            object_type: "HII".into(),
            coordinates: Some(SkyCoordinates {
                ra_deg: 314.75,
                dec_deg: 44.33,
                frame: "icrs".into(),
            }),
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        },
        decision_revision: 1,
    }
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
        criteria: low_criteria(),
        moon_curves: None,
    };
    compute_windows(target, site, &query).unwrap()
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
    assert!((set.basis.criteria.min_altitude_deg - 10.0).abs() < f64::EPSILON);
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
