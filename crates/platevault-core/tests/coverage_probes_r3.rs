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
/// 99.9656157735 %; hiding the second sky angle must not certify them at
/// 99.9656356653 %.
#[test]
fn r3_probe_1_hiding_a_sky_angle_never_certifies_a_rejection() {
    let rig = Some(FieldOfView { width_deg: 12.0, height_deg: 3.0 });
    let threshold = 99.965_635_665_3;
    let first = framing(0.0, 0.0, Some(0.0), Some(75.0));
    let second = framing(0.001, 0.0, Some(0.0), Some(75.0));
    assert_eq!(verdict(&first, rig, &second, rig, threshold), Coverage::Rejected);
    let hidden = FramingEvidence { sky_angle_deg: None, ..second };
    assert_eq!(verdict(&first, rig, &hidden, rig, threshold), Coverage::Unknown);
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
/// evidence does not certify, and never at another percentage.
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
