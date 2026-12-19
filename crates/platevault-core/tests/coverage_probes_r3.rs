// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The PR #2440 r3 review probes (PRJ-FR-31, PLAN-EQ-FR-05) and the rule
//! they break: hiding any input never raises the coverage verdict.

use platevault_core::grouping::{coverage_certified, Coverage, CoverageSide};
use platevault_core::*;

fn framing(ra_deg: f64, dec_deg: f64, rotator: Option<f64>, sky: Option<f64>) -> FramingEvidence {
    FramingEvidence { ra_deg, dec_deg, rotator_deg: rotator, sky_angle_deg: sky, field: None }
}

fn verdict(
    a: &FramingEvidence,
    a_field: Option<FieldOfView>,
    b: &FramingEvidence,
    b_field: Option<FieldOfView>,
    threshold: f64,
) -> Coverage {
    coverage_certified(
        CoverageSide { framing: a, rig_field: a_field },
        CoverageSide { framing: b, rig_field: b_field },
        threshold,
    )
}

/// r3 probe 1: two 12° × 3° fields 0.001° apart on the equator at 75° cover
/// 99.965661492 % on the sphere; just above that, hiding the second sky angle
/// must not certify them.
#[test]
fn r3_probe_1_hiding_a_sky_angle_never_certifies_a_rejection() {
    let rig = Some(FieldOfView { width_deg: 12.0, height_deg: 3.0 });
    let threshold = 99.965_663;
    let first = framing(0.0, 0.0, Some(0.0), Some(75.0));
    let second = framing(0.001, 0.0, Some(0.0), Some(75.0));
    assert_eq!(verdict(&first, rig, &second, rig, threshold), Coverage::Rejected);
    let hidden = FramingEvidence { sky_angle_deg: None, ..second };
    assert_eq!(verdict(&first, rig, &hidden, rig, threshold), Coverage::Unknown);
    // At the r3 threshold, which the plane bound once passed, hiding the
    // angle still certifies nothing.
    assert_eq!(verdict(&first, rig, &hidden, rig, 99.965_635_665_3), Coverage::Unknown);
}

/// r3 probe 2: two 4° squares at 45°, 5.647707933847° apart in RA on the
/// equator, overlap by 0.000146 %: not disjoint, so certified at a
/// 0.0000005 % threshold. Two squares farther apart than their corner caps
/// stay rejected.
#[test]
fn r3_probe_2_overlapping_corners_are_not_disjoint() {
    let rig = Some(FieldOfView { width_deg: 4.0, height_deg: 4.0 });
    let first = framing(0.0, 0.0, None, Some(45.0));
    let second = framing(5.647_707_933_847, 0.0, None, Some(45.0));
    let measured = verdict(&first, rig, &second, rig, 0.000_000_5);
    assert!(
        matches!(measured, Coverage::Certified { percent } if percent > 0.0 && percent < 0.001),
        "{measured:?}"
    );
    // The same pair off the RA wrap measures the same.
    let shifted =
        |framing: FramingEvidence| FramingEvidence { ra_deg: framing.ra_deg + 100.0, ..framing };
    let Coverage::Certified { percent } = measured else { unreachable!() };
    assert!(matches!(
        verdict(&shifted(first), rig, &shifted(second), rig, 0.000_000_5),
        Coverage::Certified { percent: off } if (off - percent).abs() < 1e-9
    ));
    // Corner caps: 2·atan(√2·tan 2°) ≈ 5.655°; beyond them nothing meets.
    let apart = framing(5.66, 0.0, None, Some(45.0));
    assert_eq!(verdict(&first, rig, &apart, rig, 0.000_000_5), Coverage::Rejected);
    assert_eq!(
        verdict(&first, rig, &FramingEvidence { sky_angle_deg: None, ..apart }, rig, 0.000_000_5),
        Coverage::Rejected
    );
}

/// r4 break-it: target-match's coverage is a ratio of gnomonic-plane areas,
/// off on the sphere. The verdict measures solid angles: each pair below lies
/// across its threshold from its plane value. Sphere values from an
/// independent check that clips on the sphere by great-circle half-spaces and
/// takes areas by Girard's theorem (r4 report).
#[test]
fn r4_coverage_is_measured_on_the_sphere() {
    let at = |ra: f64, dec: f64, w: f64, h: f64, angle: f64| {
        (framing(ra, dec, None, Some(angle)), Some(FieldOfView { width_deg: w, height_deg: h }))
    };
    let cases = [
        // plane 93.45468 %, sphere 93.447489109 %
        (
            at(219.2035, -63.4827, 10.4237, 1.4209, 14.69),
            at(215.8494, -62.7264, 0.9373, 3.1549, 105.99),
            93.454,
            93.447_489_109,
            false,
        ),
        // plane 19.278 %, sphere 18.235239385 %
        (
            at(358.7558, -0.5523, 65.24, 12.03, 233.6),
            at(342.5675, 6.0246, 31.01, 7.32, 69.3),
            19.0,
            18.235_239_385,
            false,
        ),
        // plane 54.27 %, sphere 54.745144979 %
        (
            at(341.6414, 3.3586, 11.67, 2.53, 108.5),
            at(337.7250, -2.2041, 12.23, 10.49, 89.87),
            54.5,
            54.745_144_979,
            true,
        ),
    ];
    for ((a, a_field), (b, b_field), threshold, sphere, certified) in cases {
        let found = verdict(&a, a_field, &b, b_field, threshold);
        match found {
            Coverage::Certified { .. } => assert!(certified, "{found:?} at {threshold}"),
            Coverage::Rejected => assert!(!certified, "{found:?} at {threshold}"),
            Coverage::Unknown => panic!("unknown at {threshold}"),
        }
        // The measured value itself, read at a near-zero threshold.
        let Coverage::Certified { percent } = verdict(&a, a_field, &b, b_field, 0.000_000_5) else {
            panic!("no overlap measured");
        };
        assert!((percent - sphere).abs() < 1e-6, "{percent} against {sphere}");
    }
}

/// r4 break-it 2: a corner a hair in front of the midpoint's horizon makes
/// the plane coordinates huge and the clip inexact (99.999998822882 % for a
/// true 100 %). Near the horizon nothing is measured: unknown, never
/// rejected or certified.
#[test]
fn r4_a_corner_near_the_midpoint_horizon_is_unknown() {
    let a =
        framing(297.573_306_266_238_1, 43.501_130_564_837_19, None, Some(-11.146_664_302_140_38));
    let b =
        framing(312.372_844_380_448_56, 35.927_261_792_012_05, None, Some(-176.113_059_502_031_83));
    let a_field =
        Some(FieldOfView { width_deg: 85.772_423_418_398_48, height_deg: 73.897_669_249_269_25 });
    let b_field =
        Some(FieldOfView { width_deg: 144.614_928_188_644_3, height_deg: 168.837_255_531_100_03 });
    assert_eq!(verdict(&a, a_field, &b, b_field, 100.0), Coverage::Unknown);
}

/// Every way to hide inputs of a pair: each side's rig field, sky angle and
/// ROTATANG.
const HIDE: usize = 6;

fn hidden(
    mask: usize,
    pair: (FramingEvidence, FieldOfView, FramingEvidence, FieldOfView),
) -> (FramingEvidence, Option<FieldOfView>, FramingEvidence, Option<FieldOfView>) {
    let (mut a, a_field, mut b, b_field) = pair;
    let on = |bit: usize| mask & (1 << bit) == 0;
    if !on(2) {
        a.sky_angle_deg = None;
    }
    if !on(3) {
        b.sky_angle_deg = None;
    }
    if !on(4) {
        a.rotator_deg = None;
    }
    if !on(5) {
        b.rotator_deg = None;
    }
    (a, on(0).then_some(a_field), b, on(1).then_some(b_field))
}

/// Missing data only lowers the verdict: over a grid of fields, centres,
/// orientations and thresholds (the equator, the pole, the RA wrap, the r2
/// and r3 probes), hiding any set of inputs never certifies a pair the full
/// evidence does not certify. A hidden sky angle certifies only by the
/// angle-free bound (astro_plan-vjuxg), never above the measured percentage;
/// any other hidden input certifies at the measured percentage or not at all.
#[test]
fn hiding_any_input_never_raises_the_verdict() {
    let fields = [
        FieldOfView { width_deg: 12.0, height_deg: 3.0 },
        FieldOfView { width_deg: 4.0, height_deg: 4.0 },
        FieldOfView { width_deg: 0.02, height_deg: 0.01 },
        FieldOfView { width_deg: 3.0, height_deg: 2.0 },
    ];
    let centres = [(0.0, 0.0), (359.999, 0.0), (0.0, 89.95), (100.0, -45.0)];
    let offsets = [(0.0, 0.0), (0.001, 0.0), (0.0, 0.000_909), (0.05, 0.02), (90.0, 0.0)];
    let angles = [0.0, 45.0, 75.0, 90.0];
    let thresholds = [0.000_000_5, 50.0, 90.0, 99.965_635_665_3];
    let mut certified = 0;
    for &field in &fields {
        for &(ra, dec) in &centres {
            for &(dra, ddec) in &offsets {
                for &left in &angles {
                    for &right in &angles {
                        let a = framing(ra, dec, Some(0.0), Some(left));
                        let b = framing(
                            (ra + dra).rem_euclid(360.0),
                            (dec + ddec).min(90.0),
                            Some(right - left),
                            Some(right),
                        );
                        for &threshold in &thresholds {
                            let full = verdict(&a, Some(field), &b, Some(field), threshold);
                            certified += usize::from(matches!(full, Coverage::Certified { .. }));
                            for mask in 1..(1 << HIDE) {
                                let (ha, hfa, hb, hfb) = hidden(mask, (a, field, b, field));
                                let partial = verdict(&ha, hfa, &hb, hfb, threshold);
                                let angle_hidden =
                                    ha.sky_angle_deg.is_none() || hb.sky_angle_deg.is_none();
                                if let (
                                    Coverage::Certified { percent: bound },
                                    Coverage::Certified { percent: measured },
                                ) = (partial, full)
                                {
                                    if angle_hidden {
                                        assert!(
                                            bound <= measured + 1e-6,
                                            "hiding {mask:06b}: bound {bound} over {measured}"
                                        );
                                        continue;
                                    }
                                }
                                if let Coverage::Certified { .. } = partial {
                                    assert_eq!(
                                        partial, full,
                                        "hiding {mask:06b} raised {a:?} / {b:?} at {threshold}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(certified > 0, "the grid certifies some pairs");
}
