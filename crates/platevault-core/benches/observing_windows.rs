// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for observing-window planning
//! (`platevault_core::planning::compute_windows_fixed`), the night scheduler:
//! which minutes of which nights a Target meets the altitude, darkness and
//! Moon criteria at a site.
//!
//! Target, site and criteria are fixed values built before the measured
//! closure. A run needs no file, no database, no network and no clock.

use divan::black_box;
use platevault_core::planning::compute_windows_fixed;
use platevault_core::{
    Darkness, MoonCriterion, ObservingSite, PlanCriteria, Provenance, SkyCoordinates,
    TargetCandidate, TargetRecord, WindowQuery,
};
use time::macros::date;
use uuid::Uuid;

fn site(name: &str, latitude_deg: f64, longitude_deg: f64, zone: &str) -> ObservingSite {
    ObservingSite {
        id: Uuid::from_u128(1),
        name: name.into(),
        latitude_deg,
        longitude_deg,
        elevation_m: Some(5.0),
        time_zone: zone.into(),
        revision: 1,
        created_at: "2026-10-01T10:00:00Z".into(),
        updated_at: "2026-10-01T10:00:00Z".into(),
        obstruction_floor_deg: 0.0,
    }
}

fn target(ra_deg: f64, dec_deg: f64) -> TargetRecord {
    TargetRecord {
        candidate: TargetCandidate {
            id: Uuid::from_u128(2),
            designation: "NGC 7000".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: "HII".into(),
            coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        },
        decision_revision: 1,
    }
}

fn criteria() -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::MinSeparation { min_separation_deg: 30.0 },
        min_duration_minutes: 60,
    }
}

fn query(target: &TargetRecord, site: &ObservingSite, nights: u32) -> WindowQuery {
    WindowQuery {
        target_id: target.candidate.id,
        site_id: site.id,
        first_night: date!(2026 - 10 - 20),
        nights,
        criteria: None,
        project_id: None,
        moon_curves: None,
    }
}

/// Compute the windows once before timing. The first call parses and caches the
/// site's time-zone rules, and a fixture that fails or returns the wrong number
/// of nights would otherwise benchmark an error path.
///
/// # Panics
///
/// Panics when the computation fails or returns fewer nights than requested.
fn warm_up(
    target: &TargetRecord,
    site: &ObservingSite,
    query: &WindowQuery,
    criteria: &PlanCriteria,
) {
    let set = compute_windows_fixed(target, site, query, criteria).expect("warm-up windows");
    assert_eq!(set.nights.len(), query.nights as usize, "warm-up night count");
}

/// Windows over `nights` nights at a mid-latitude site.
#[divan::bench(args = [1, 7, 30])]
fn mid_latitude_site(bencher: divan::Bencher, nights: u32) {
    let site = site("Backyard", 52.09, 5.12, "Europe/Amsterdam");
    let target = target(314.75, 44.33);
    let query = query(&target, &site, nights);
    let criteria = criteria();
    warm_up(&target, &site, &query, &criteria);
    bencher.bench_local(|| {
        compute_windows_fixed(
            black_box(&target),
            black_box(&site),
            black_box(&query),
            black_box(&criteria),
        )
    });
}

/// Windows over a week at a southern site, for a southern Target.
#[divan::bench]
fn southern_site_one_week(bencher: divan::Bencher) {
    let site = site("Paranal", -24.63, -70.4, "America/Santiago");
    let target = target(83.82, -5.39);
    let query = query(&target, &site, 7);
    let criteria = criteria();
    warm_up(&target, &site, &query, &criteria);
    bencher.bench_local(|| {
        compute_windows_fixed(
            black_box(&target),
            black_box(&site),
            black_box(&query),
            black_box(&criteria),
        )
    });
}

fn main() {
    divan::main();
}
