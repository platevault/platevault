// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Moon-avoidance registry entry (ADR 0012): the one place that holds the
//! per-band default curves, the limits a curve must keep and the Moon-cycle
//! constants. Rust (`MoonAvoidance::DEFAULT`, `validate`) and TypeScript (the
//! generated `MOON_AVOIDANCE_DEFAULTS`, `MOON_AVOIDANCE_RANGES`,
//! `SYNODIC_DAYS`) both read it; specs 047 and 063 point here.
//!
//! The formula is `distance / (1 + (days_from_full / width)^2)`, computed by
//! `skymath`; `docs/research/r10-moon-model.md` is its derivation.

use serde::Serialize;

use crate::Band;

/// One band's default curve: the separation required at full Moon and the
/// half width in days from full Moon.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoonCurveDefault {
    pub band: Band,
    pub distance_deg: f64,
    pub width_days: f64,
}

const fn row(band: Band, distance_deg: f64, width_days: f64) -> MoonCurveDefault {
    MoonCurveDefault { band, distance_deg, width_days }
}

/// The row of [`MOON_AVOIDANCE_DEFAULTS`] that holds `band`. The match has no
/// wildcard, so a new `Band` variant fails to compile here until it has a row.
#[must_use]
pub const fn row_index(band: Band) -> usize {
    match band {
        Band::L => 0,
        Band::R => 1,
        Band::G => 2,
        Band::B => 3,
        Band::Ha => 4,
        Band::Sii => 5,
        Band::Oiii => 6,
    }
}

/// Distance at full Moon in degrees and width in days per band (owner ruling
/// 2026-12-23, spec 047 data-model "Default table"): R 60/10, G and L 100/14,
/// B 160/16, Ha 50/4, SII 55/4, OIII 80/4.
///
/// Researched defaults, tunable, low to medium confidence. Sources:
/// `docs/research/moon-numbers-broadband.md` and
/// `docs/research/moon-numbers-narrowband.md`.
pub const MOON_AVOIDANCE_DEFAULTS: [MoonCurveDefault; 7] = [
    row(Band::L, 100.0, 14.0),
    row(Band::R, 60.0, 10.0),
    row(Band::G, 100.0, 14.0),
    row(Band::B, 160.0, 16.0),
    row(Band::Ha, 50.0, 4.0),
    row(Band::Sii, 55.0, 4.0),
    row(Band::Oiii, 80.0, 4.0),
];

// Each row sits where `row_index` says, so a lookup by band is an index.
const _: () = {
    let mut i = 0;
    while i < MOON_AVOIDANCE_DEFAULTS.len() {
        assert!(row_index(MOON_AVOIDANCE_DEFAULTS[i].band) == i);
        i += 1;
    }
};

/// The default curve of `band`.
#[must_use]
pub const fn default_for(band: Band) -> MoonCurveDefault {
    MOON_AVOIDANCE_DEFAULTS[row_index(band)]
}

/// An inclusive range of values.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Limits {
    pub min: f64,
    pub max: f64,
}

impl Limits {
    #[must_use]
    pub fn contains(&self, value: f64) -> bool {
        (self.min..=self.max).contains(&value)
    }
}

/// What a curve must keep to be valid.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoonAvoidanceRanges {
    pub distance_deg: Limits,
    pub width_days: Limits,
}

pub const MOON_AVOIDANCE_RANGES: MoonAvoidanceRanges = MoonAvoidanceRanges {
    distance_deg: Limits { min: 0.0, max: 180.0 },
    width_days: Limits { min: 0.5, max: 30.0 },
};

/// The mean synodic month, new Moon to new Moon, in days.
pub const SYNODIC_DAYS: f64 = 29.530_589;
/// Days from full Moon to new Moon.
pub const HALF_SYNODIC_DAYS: f64 = SYNODIC_DAYS / 2.0;
/// How far the Moon's phase angle moves in a day.
pub const DEGREES_PER_DAY_FROM_FULL: f64 = 360.0 / SYNODIC_DAYS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_holds_the_ruled_values() {
        let table: Vec<_> = MOON_AVOIDANCE_DEFAULTS
            .iter()
            .map(|d| (d.band, d.distance_deg, d.width_days))
            .collect();
        assert_eq!(
            table,
            [
                (Band::L, 100.0, 14.0),
                (Band::R, 60.0, 10.0),
                (Band::G, 100.0, 14.0),
                (Band::B, 160.0, 16.0),
                (Band::Ha, 50.0, 4.0),
                (Band::Sii, 55.0, 4.0),
                (Band::Oiii, 80.0, 4.0),
            ]
        );
    }

    #[test]
    fn every_default_is_inside_the_ranges() {
        for d in MOON_AVOIDANCE_DEFAULTS {
            assert!(MOON_AVOIDANCE_RANGES.distance_deg.contains(d.distance_deg), "{:?}", d.band);
            assert!(MOON_AVOIDANCE_RANGES.width_days.contains(d.width_days), "{:?}", d.band);
        }
    }

    #[test]
    fn range_ends_are_inclusive() {
        let r = MOON_AVOIDANCE_RANGES;
        assert!(r.distance_deg.contains(0.0) && r.distance_deg.contains(180.0));
        assert!(!r.distance_deg.contains(180.1) && !r.distance_deg.contains(-0.1));
        assert!(r.width_days.contains(0.5) && r.width_days.contains(30.0));
        assert!(!r.width_days.contains(0.49) && !r.width_days.contains(30.1));
    }

    #[test]
    fn the_cycle_constants_agree() {
        assert!((HALF_SYNODIC_DAYS * 2.0 - SYNODIC_DAYS).abs() < 1e-12);
        assert!((DEGREES_PER_DAY_FROM_FULL - 12.190_749).abs() < 1e-5);
    }
}
