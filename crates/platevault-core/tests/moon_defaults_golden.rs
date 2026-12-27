// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 047's default Moon table (data-model "Default table", owner ruling
//! 2026-12-23), checked against golden separations rather than the formula it
//! is computed with, so a swapped constant fails.

use platevault_core::*;

/// Days from full Moon, then the required separation for R, G, L, B, Ha, SII
/// and OIII in degrees.
const GOLDEN: [(f64, [f64; 7]); 5] = [
    (0.0, [60.00, 100.00, 100.00, 160.00, 50.00, 55.00, 80.00]),
    (3.7, [52.78, 93.47, 93.47, 151.88, 26.95, 29.64, 43.11]),
    (7.4, [38.77, 78.16, 78.16, 131.81, 11.31, 12.44, 18.09]),
    (11.1, [26.88, 61.40, 61.40, 108.01, 5.75, 6.32, 9.19]),
    (14.77, [18.86, 47.33, 47.33, 86.39, 3.42, 3.76, 5.47]),
];

const BANDS: [Band; 7] = [Band::R, Band::G, Band::L, Band::B, Band::Ha, Band::Sii, Band::Oiii];

#[test]
fn defaults_match_the_golden_table_at_five_ages() {
    let moon = MoonAvoidance::default();
    for (age, want) in GOLDEN {
        for (band, want) in BANDS.into_iter().zip(want) {
            let got = moon.curve(band).min_separation_deg(age);
            assert!((got - want).abs() <= 0.01, "{band:?} at {age} d: {got} is not {want}");
        }
    }
}

/// The first age (days from full, 0.01 steps) at which `band` accepts a
/// target `separation` degrees from the Moon.
fn first_viable_age(moon: &MoonAvoidance, band: Band, separation: f64) -> Option<f64> {
    (0..=1477)
        .map(|hundredths| f64::from(hundredths) / 100.0)
        .find(|age| moon.curve(band).min_separation_deg(*age) <= separation)
}

/// The Crab case: 12 degrees from a full Moon passes no band, and passes the
/// narrowband ones only from 7.12, 7.57 and 9.52 days from full.
#[test]
fn a_target_twelve_degrees_from_the_moon_is_viable_only_in_narrowband_later() {
    let moon = MoonAvoidance::default();
    for band in BANDS {
        assert!(moon.curve(band).min_separation_deg(0.0) > 12.0, "{band:?} at full Moon");
    }
    for (band, from) in [(Band::Ha, 7.12), (Band::Sii, 7.57), (Band::Oiii, 9.52)] {
        let age = first_viable_age(&moon, band, 12.0).unwrap();
        assert!((age - from).abs() <= 0.01, "{band:?} passes from {age} d, not {from}");
    }
    for band in [Band::R, Band::G, Band::L, Band::B] {
        assert_eq!(first_viable_age(&moon, band, 12.0), None, "{band:?} is never viable");
    }
}
