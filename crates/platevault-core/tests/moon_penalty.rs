// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Moon exposure penalty (spec 047 FR-022, FR-026): golden multipliers
//! from the spec's data-model rows, monotonicity of the multiplier and of the
//! hard stop in Moon age and SQM, limits read from the argument and not from a
//! constant, and the per-sample series against an independent recomputation.

use platevault_core::planning::{
    moon_penalty, moon_penalty_series, moon_penalty_wire_series, MoonSample, NightContext,
};
use platevault_core::{
    Darkness, MoonCriterion, ObservingSite, PlanCriteria, Provenance, SkyCoordinates,
    TargetCandidate, TargetRecord, ALTITUDE_SAMPLES,
};
use platevault_model::passband::Passband;
use platevault_model::registry::moon_penalty::{MoonPenaltyThresholds, MOON_PENALTY_THRESHOLDS};
use platevault_model::SqmSource;
use skymath::{alt_az, moon_position_topocentric, Angle, Location};
use time::macros::date;
use uuid::Uuid;

const FLOOR: f64 = 10.0;
const HA_7: [Passband; 1] = [Passband { centre_nm: 656.28, fwhm_nm: 7.0 }];

/// Moon and Target at 45 degrees altitude, as the golden rows are.
fn sample(separation_deg: f64, days_from_full: f64) -> MoonSample {
    MoonSample {
        separation_deg,
        phase_angle_deg: 12.19 * days_from_full,
        moon_altitude_deg: 45.0,
        target_altitude_deg: 45.0,
    }
}

fn multiplier(bands: &[Passband], rho: f64, days: f64, sqm: f64) -> f64 {
    let t = MOON_PENALTY_THRESHOLDS;
    moon_penalty(bands, sqm, SqmSource::Override, &sample(rho, days), FLOOR, &t).unwrap().multiplier
}

/// Spec 047 data-model golden rows (surge off): five ages and darknesses.
/// (bands, separation, days from full, SQM, M)
#[test]
fn golden_multipliers_match_the_spec_within_five_percent() {
    let ha3 = [Passband { centre_nm: 656.28, fwhm_nm: 3.0 }];
    let ha12 = [Passband { centre_nm: 656.28, fwhm_nm: 12.0 }];
    let rows: [(&[Passband], f64, f64, f64, f64); 5] = [
        (&HA_7, 12.0, 0.0, 21.0, 25.87),
        (&HA_7, 12.0, 3.7, 21.0, 9.32),
        (&HA_7, 12.0, 7.4, 19.9, 1.82),
        (&ha3, 30.0, 3.7, 19.9, 2.23),
        (&ha12, 60.0, 7.4, 21.0, 1.57),
    ];
    for (bands, rho, days, sqm, want) in rows {
        let got = multiplier(bands, rho, days, sqm);
        assert!(
            (got / want - 1.0).abs() < 0.05,
            "{rho} deg, {days} d, SQM {sqm}: {got} is not {want}"
        );
    }
}

#[test]
fn multiplier_and_hard_stop_fall_with_moon_age_and_with_darker_skies_never_rise() {
    let t = MOON_PENALTY_THRESHOLDS;
    let penalty = |days: f64, sqm: f64| {
        moon_penalty(&HA_7, sqm, SqmSource::Override, &sample(12.0, days), FLOOR, &t).unwrap()
    };
    // Age: a fuller Moon never costs less, and a hard stop never returns once cleared.
    for tenths in [190, 200, 210] {
        let sqm = f64::from(tenths) / 10.0;
        let series: Vec<_> = (0..=148).map(|tenth| penalty(f64::from(tenth) / 10.0, sqm)).collect();
        assert!(series.windows(2).all(|w| w[1].multiplier <= w[0].multiplier), "age, SQM {sqm}");
        assert!(
            series.windows(2).all(|w| !w[1].hard_stop || w[0].hard_stop),
            "age stop, SQM {sqm}"
        );
        if tenths == 210 {
            assert!(series[0].hard_stop && !series[148].hard_stop, "the sweep crosses the limit");
        }
    }
    // SQM: a brighter sky (smaller SQM) hides the Moon, so M falls with the SQM number going down.
    for days in [0.0, 3.7, 7.4] {
        let series: Vec<_> = (160..=225).map(|t10| penalty(days, f64::from(t10) / 10.0)).collect();
        assert!(series.windows(2).all(|w| w[1].multiplier >= w[0].multiplier), "SQM, {days} d");
        assert!(series.windows(2).all(|w| !w[0].hard_stop || w[1].hard_stop), "SQM stop, {days} d");
    }
}

#[test]
fn limits_come_from_the_argument() {
    let at = sample(12.0, 3.7); // M about 9.3
    let with = |t: &MoonPenaltyThresholds| {
        moon_penalty(&HA_7, 21.0, SqmSource::Override, &at, FLOOR, t).unwrap().hard_stop
    };
    let t = MOON_PENALTY_THRESHOLDS;
    assert!(!with(&t));
    assert!(with(&MoonPenaltyThresholds { not_possible: 5.0, ..t }));
    assert!(with(&MoonPenaltyThresholds { not_possible_separation_deg: 13.0, ..t }));
    assert!(!with(&MoonPenaltyThresholds {
        not_possible: 100.0,
        not_possible_separation_deg: 1.0,
        ..t
    }));
}

#[test]
fn moon_below_the_floor_costs_nothing_even_at_zero_separation() {
    let t = MOON_PENALTY_THRESHOLDS;
    let down =
        MoonSample { moon_altitude_deg: FLOOR - 0.1, separation_deg: 1.0, ..sample(1.0, 0.0) };
    let got = moon_penalty(&HA_7, 21.0, SqmSource::Override, &down, FLOOR, &t).unwrap();
    assert_eq!((got.multiplier, got.hard_stop), (1.0, false));
    let up = MoonSample { moon_altitude_deg: FLOOR, ..down };
    let got = moon_penalty(&HA_7, 21.0, SqmSource::Override, &up, FLOOR, &t).unwrap();
    assert!(got.multiplier > 1.0 && got.hard_stop, "{got:?}");
}

#[test]
fn assumed_follows_the_darkness_source_and_a_bad_filter_is_an_error() {
    let t = MOON_PENALTY_THRESHOLDS;
    let flag =
        |source| moon_penalty(&HA_7, 20.0, source, &sample(40.0, 7.4), FLOOR, &t).unwrap().assumed;
    assert!(flag(SqmSource::Assumed));
    assert!(!flag(SqmSource::Bortle) && !flag(SqmSource::Override));
    let down = MoonSample { moon_altitude_deg: -30.0, ..sample(40.0, 7.4) };
    assert!(moon_penalty(&[], 20.0, SqmSource::Bortle, &down, FLOOR, &t).is_err());
}

fn site(floor: f64) -> ObservingSite {
    ObservingSite {
        id: Uuid::new_v4(),
        name: "Backyard".into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: floor,
        bortle_class: Some(4),
        sqm_override: None,
        effective_sqm: 20.8,
        sqm_source: SqmSource::Bortle,
        revision: 1,
        created_at: "2026-10-01T10:00:00Z".into(),
        updated_at: "2026-10-01T10:00:00Z".into(),
    }
}

fn crab() -> TargetRecord {
    TargetRecord {
        candidate: TargetCandidate {
            id: Uuid::new_v4(),
            designation: "M1".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: "SNR".into(),
            coordinates: Some(SkyCoordinates {
                ra_deg: 83.63,
                dec_deg: 22.01,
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

/// A night the Moon rises during: the series holds the Moon-down samples at
/// exactly 1 and every Moon-up sample above it, and it has both.
#[test]
fn series_reads_the_topocentric_moon_at_each_altitude_sample() {
    let site = site(FLOOR);
    let criteria = PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::None,
        min_duration_minutes: 30,
    };
    let context = NightContext::new(&site, date!(2026 - 12 - 22), &criteria).unwrap();
    let t = MOON_PENALTY_THRESHOLDS;
    let series = moon_penalty_series(&context, &crab(), &site, &HA_7, &t).unwrap().unwrap();
    assert_eq!(series.len(), ALTITUDE_SAMPLES);

    let location =
        Location::new(Angle::from_degrees(52.09), Angle::from_degrees(5.12), 5.0).unwrap();
    let bounds = context.bounds();
    let last = i32::try_from(ALTITUDE_SAMPLES - 1).unwrap();
    let mut up = 0;
    for (index, got) in series.iter().enumerate() {
        let at = bounds.start + (bounds.end - bounds.start) * i32::try_from(index).unwrap() / last;
        let moon =
            alt_az(moon_position_topocentric(at, &location), at, &location).altitude.degrees();
        if moon < FLOOR {
            assert_eq!(got.multiplier, 1.0, "sample {index}, Moon {moon:.1} deg");
        } else {
            up += 1;
            assert!(got.multiplier > 1.0, "sample {index}, Moon {moon:.1} deg");
        }
        assert!(!got.assumed);
    }
    assert!(0 < up && up < ALTITUDE_SAMPLES, "{up} Moon-up samples");
}

/// The wire series carries each penalty with its instant's separation and
/// altitude, over the night's span, and agrees with the plain series.
#[test]
fn wire_series_matches_the_series_and_spans_the_night() {
    let site = site(FLOOR);
    let criteria = PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::None,
        min_duration_minutes: 30,
    };
    let context = NightContext::new(&site, date!(2026 - 12 - 22), &criteria).unwrap();
    let t = MOON_PENALTY_THRESHOLDS;
    let plain = moon_penalty_series(&context, &crab(), &site, &HA_7, &t).unwrap().unwrap();
    let wire = moon_penalty_wire_series(&context, &crab(), &site, &HA_7, &t).unwrap().unwrap();
    assert_eq!(wire.night_start_utc, context.bounds().start);
    assert_eq!(wire.night_end_utc, context.bounds().end);
    assert_eq!(wire.samples.len(), plain.len());
    for (sample, penalty) in wire.samples.iter().zip(&plain) {
        assert_eq!(sample.multiplier, penalty.multiplier);
        assert_eq!(sample.hard_stop, penalty.hard_stop);
        assert!(sample.separation_deg.is_some_and(|s| (0.0..=180.0).contains(&s)));
        assert!(sample.altitude_deg.is_some_and(|a| (-90.0..=90.0).contains(&a)));
    }
}
