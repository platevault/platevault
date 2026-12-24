// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Targets list and the `target.moon_opposition.batch` command share
//! `planning::moon_separation_at`. It must be the topocentric Moon against the
//! target precessed to the instant, not a geocentric Moon against J2000.

use platevault_core::planning::moon_separation_at;
use skymath::{lunar_separation, moon_position, separation, Angle, Equatorial, Location};
use time::macros::datetime;

fn m31() -> Equatorial {
    Equatorial::j2000(Angle::from_degrees(10.68), Angle::from_degrees(41.27)).unwrap()
}

#[test]
fn separation_is_skymath_lunar_separation_for_the_site() {
    let site = Location::new(Angle::from_degrees(52.09), Angle::from_degrees(5.12), 5.0).unwrap();
    for day in 0..28 {
        let at = datetime!(2026-12-01 22:00 UTC) + time::Duration::days(day);
        let shared = moon_separation_at(m31(), 52.09, 5.12, Some(5.0), at).unwrap();
        let expected = lunar_separation(m31(), at, &site).degrees();
        assert!((shared - expected).abs() < 1e-9, "day {day}: {shared} vs {expected}");
    }
}

/// The retired batch formula (geocentric of-date Moon against the J2000
/// target) differed from the list by up to 1.15 deg over a month; the shared
/// function must not reproduce it.
#[test]
fn separation_is_not_the_old_geocentric_j2000_formula() {
    let worst = (0..28)
        .map(|day| {
            let at = datetime!(2026-12-01 22:00 UTC) + time::Duration::days(day);
            let shared = moon_separation_at(m31(), 52.09, 5.12, Some(5.0), at).unwrap();
            (shared - separation(moon_position(at), m31()).degrees()).abs()
        })
        .fold(0.0_f64, f64::max);
    assert!(worst > 0.5, "worst difference from the old formula was only {worst} deg");
}

#[test]
fn invalid_observer_has_no_separation() {
    let at = datetime!(2026-12-12 22:00 UTC);
    assert!(moon_separation_at(m31(), 120.0, 5.12, None, at).is_none());
}
