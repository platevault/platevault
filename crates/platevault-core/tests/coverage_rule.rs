// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The coverage rule (PRJ-FR-31, PLAN-EQ-FR-05) on each caller: the verdict
//! itself, Project placement and intake, over sky angle known or unknown ×
//! rig field known or unknown × {disjoint, 89.9 %, 90.0 %, 90.1 %, straddle,
//! two 4:1 fields crossed at 90°}. The picker's share is checked in
//! `project_picker.rs`.

use platevault_core::grouping::{coverage_certified, Coverage, CoverageSide};
use platevault_core::project_groups::{place_sessions, SessionToPlace};
use platevault_core::*;
use uuid::Uuid;

/// One side of the square field, in degrees; small enough that a shift of
/// `f` sides north leaves `1 - f` of the field covered, within the
/// production tolerance.
const SIDE: f64 = 0.01;

const SQUARE: FieldOfView = FieldOfView { width_deg: SIDE, height_deg: SIDE };
const LONG: FieldOfView = FieldOfView { width_deg: 4.0 * SIDE, height_deg: SIDE };

/// The northward shift, in sides, that leaves `percent` covered.
fn shift(percent: f64) -> f64 {
    1.0 - percent / 100.0
}

fn at(sides: f64, rotator_deg: f64, sky_angle_deg: Option<f64>) -> FramingEvidence {
    // A header field the rule must never read.
    let header = Some(FieldOfView { width_deg: 3.0, height_deg: 3.0 });
    FramingEvidence {
        ra_deg: 100.0,
        dec_deg: sides * SIDE,
        rotator_deg: Some(rotator_deg),
        sky_angle_deg: sky_angle_deg.map(|angle| angle + rotator_deg),
        field: header,
    }
}

/// A case of the matrix: the second framing's shift and rotation, the field.
#[derive(Clone, Copy, Debug)]
struct Case {
    name: &'static str,
    sides: f64,
    turn_deg: f64,
    field: FieldOfView,
}

const CASES: [Case; 5] = [
    Case { name: "disjoint", sides: 2.0, turn_deg: 0.0, field: SQUARE },
    Case { name: "89.9", sides: 0.101, turn_deg: 0.0, field: SQUARE },
    Case { name: "90.0", sides: 0.1, turn_deg: 0.0, field: SQUARE },
    Case { name: "90.1", sides: 0.099, turn_deg: 0.0, field: SQUARE },
    Case { name: "4:1 crossed", sides: 0.0, turn_deg: 90.0, field: LONG },
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Certified,
    Rejected,
    Unknown,
}

fn verdict(case: Case, angle: Option<f64>, rig: bool) -> Verdict {
    let (first, second) = (at(0.0, 0.0, angle), at(case.sides, case.turn_deg, angle));
    let field = rig.then_some(case.field);
    match coverage_certified(
        CoverageSide { framing: &first, rig_field: field },
        CoverageSide { framing: &second, rig_field: field },
        90.0,
    ) {
        Coverage::Certified { percent } => {
            assert!(percent >= 90.0 - 1e-6, "{case:?}: certified at {percent}");
            Verdict::Certified
        }
        Coverage::Rejected => Verdict::Rejected,
        Coverage::Unknown => Verdict::Unknown,
    }
}

/// What each case must read: sky angle known, then unknown (ROTATANG on
/// both), on a known rig field. An unknown rig field is always unknown.
const EXPECTED: [(Verdict, Verdict); 5] = [
    (Verdict::Rejected, Verdict::Rejected),
    (Verdict::Rejected, Verdict::Unknown),
    (Verdict::Certified, Verdict::Unknown),
    (Verdict::Certified, Verdict::Unknown),
    (Verdict::Rejected, Verdict::Unknown),
];

#[test]
fn the_verdict_over_the_matrix() {
    for (case, (known, unknown)) in CASES.into_iter().zip(EXPECTED) {
        assert_eq!(verdict(case, Some(0.0), true), known, "{}: angle known", case.name);
        assert_eq!(verdict(case, None, true), unknown, "{}: angle unknown", case.name);
        for angle in [Some(0.0), None] {
            assert_eq!(verdict(case, angle, false), Verdict::Unknown, "{}: no rig", case.name);
        }
    }
}

/// Without a sky angle the bound still certifies what every orientation
/// covers: one centre and one rotation is the whole field; a 0.05-side
/// shift is at least 1 - 0.05·√2 ≈ 92.9 %. Without ROTATANG, only the
/// inscribed disks are known: π/4 ≈ 78.5 % of one centre, short of 90 %.
#[test]
fn without_a_sky_angle_the_bound_certifies_only_what_every_orientation_covers() {
    let certified = |second: FramingEvidence| {
        let first = at(0.0, 0.0, None);
        coverage_certified(
            CoverageSide { framing: &first, rig_field: Some(SQUARE) },
            CoverageSide { framing: &second, rig_field: Some(SQUARE) },
            90.0,
        )
    };
    assert!(matches!(
        certified(at(0.0, 0.0, None)),
        Coverage::Certified { percent } if (percent - 100.0).abs() < 1e-6
    ));
    assert!(matches!(
        certified(at(0.05, 0.0, None)),
        Coverage::Certified { percent } if (92.9..93.0).contains(&percent)
    ));
    let unrotated = FramingEvidence { rotator_deg: None, ..at(0.0, 0.0, None) };
    let first = FramingEvidence { rotator_deg: None, ..at(0.0, 0.0, None) };
    assert_eq!(
        coverage_certified(
            CoverageSide { framing: &first, rig_field: Some(SQUARE) },
            CoverageSide { framing: &unrotated, rig_field: Some(SQUARE) },
            90.0,
        ),
        Coverage::Unknown
    );
}

/// Break-it r3: near the pole north turns between two close centres, so one
/// ROTATANG is not one orientation: 3° × 2° fields 4.24′ apart at Dec 89.95°
/// and RA 0° / 90° cover only about 67 % of each other.
#[test]
fn near_the_pole_one_rotatang_is_not_one_orientation() {
    let rig = Some(FieldOfView { width_deg: 3.0, height_deg: 2.0 });
    let at = |ra_deg: f64| FramingEvidence {
        ra_deg,
        dec_deg: 89.95,
        rotator_deg: Some(0.0),
        sky_angle_deg: None,
        field: None,
    };
    let (first, second) = (at(0.0), at(90.0));
    let verdict = coverage_certified(
        CoverageSide { framing: &first, rig_field: rig },
        CoverageSide { framing: &second, rig_field: rig },
        90.0,
    );
    assert_eq!(verdict, Coverage::Unknown);
}

fn to_place(index: usize, framing: FramingEvidence, field: Option<FieldOfView>) -> SessionToPlace {
    SessionToPlace {
        session_id: Uuid::from_u128(index as u128 + 1),
        rig_id: Uuid::from_u128(100),
        rig_name: "Rig".into(),
        optics: OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
        framing: Some(framing),
        field,
        expected: None,
        target_id: Uuid::nil(),
    }
}

/// The group, by position, each framing lands in.
fn placed(framings: &[FramingEvidence], field: Option<FieldOfView>) -> Vec<usize> {
    let sessions: Vec<_> = framings
        .iter()
        .enumerate()
        .map(|(index, framing)| to_place(index, *framing, field))
        .collect();
    let plan = place_sessions(&[], &sessions, &FramingMargins::default()).unwrap();
    plan.adds
        .iter()
        .map(|add| plan.groups.iter().position(|group| group.id == add.group_id).unwrap())
        .collect()
}

/// Placement joins exactly the certified pairs: a group of its own for the
/// rejected and the unknown alike.
#[test]
fn placement_joins_only_certified_coverage() {
    for (case, (known, unknown)) in CASES.into_iter().zip(EXPECTED) {
        for (angle, expected) in [(Some(0.0), known), (None, unknown)] {
            for rig in [true, false] {
                let framings = [at(0.0, 0.0, angle), at(case.sides, case.turn_deg, angle)];
                let joined = placed(&framings, rig.then_some(case.field)) == [0, 0];
                let certified = rig && expected == Verdict::Certified;
                assert_eq!(joined, certified, "{} angle {angle:?} rig {rig}", case.name);
            }
        }
    }
}

/// The r1 boundary and straddle checks: each session joins the nearest
/// certified anchor; anchors never chain.
#[test]
fn placement_boundary_and_straddle() {
    let line = |sides: &[f64], angle: Option<f64>| -> Vec<FramingEvidence> {
        sides.iter().map(|&sides| at(sides, 0.0, angle)).collect()
    };
    for (percent, expected) in [(89.9, 1), (90.0, 0), (90.1, 0)] {
        assert_eq!(
            placed(&line(&[0.0, shift(percent)], Some(0.0)), Some(SQUARE)),
            [0, expected],
            "coverage {percent}"
        );
    }
    let straddle = [0.0, 0.2, 0.101, 0.1];
    for _ in 0..3 {
        assert_eq!(placed(&line(&straddle, Some(0.0)), Some(SQUARE)), [0, 1, 1, 0]);
    }
    // Without an angle only pairs the bound certifies join: 0.101 and 0.1
    // sides are 0.001 apart, at least 99.7 %; 0.1 sides apart is not proven.
    assert_eq!(placed(&line(&straddle, None), Some(SQUARE)), [0, 1, 2, 2], "no angle");
    assert_eq!(placed(&line(&straddle, Some(0.0)), None), [0, 1, 2, 3], "no rig field");
}

fn light(index: usize, sides: f64, angle: Option<f64>, header: bool) -> Asset {
    let metadata = CaptureMetadata {
        image_type: Some("LIGHT".into()),
        date_obs: Some(format!("2026-10-14T19:{index:02}:00")),
        filter: Some("Ha".into()),
        exposure_seconds: Some(300.0),
        ra_deg: Some(100.0),
        dec_deg: Some(sides * SIDE),
        mechanical_rotation_deg: Some(0.0),
        sky_rotation_deg: angle,
        focal_length_mm: header.then_some(250.0),
        width: Some(4),
        height: Some(4),
        // 4 pixels of this size behind 250 mm span one SIDE.
        pixel_size_um: header.then(|| 250_000.0 * 2.0 * (SIDE.to_radians() / 2.0).tan() / 4.0),
        ..Default::default()
    };
    Asset {
        id: Uuid::from_u128(index as u128 + 1),
        location_id: Uuid::nil(),
        relative_path: NativePath::from_path(std::path::Path::new(&format!("{index}.fits"))),
        fingerprint: ObservationFingerprint {
            identity: FileIdentity {
                volume: VolumeIdentity {
                    filesystem: "apfs".into(),
                    stable_id: None,
                    file_ids_stable: false,
                    case: PathSensitivity::Unknown,
                    normalization: PathSensitivity::Unknown,
                },
                file_id: None,
            },
            size_bytes: 5760,
            modified_ns: 1,
            content_sha256: None,
        },
        observation_revision: 1,
        decision_revision: 1,
        format: ImageFormat::Fits,
        availability: Availability::Available,
        observed: metadata.clone(),
        effective: metadata,
        quality: Quality::Unreviewed,
        quality_basis: None,
        verification_pending: false,
        last_observed_at: "2026-10-15T00:00:00Z".into(),
        last_verified_at: None,
    }
}

/// The session, by position, each light lands in.
fn intake(sides: &[f64], angle: Option<f64>, header: bool) -> Vec<usize> {
    let assets: Vec<_> = sides
        .iter()
        .enumerate()
        .map(|(index, &sides)| light(index, sides, angle, header))
        .collect();
    let grouped = grouping::regroup_assets(&assets, &[], &FramingMargins::default());
    assets
        .iter()
        .map(|asset| grouped.sessions.iter().position(|s| s.asset_ids.contains(&asset.id)).unwrap())
        .collect()
}

/// Intake knows no rig, so coverage is unknown there and it defers it to
/// placement: the centre and rotation limits alone split a night, and a
/// header field changes nothing, on every case of the matrix.
#[test]
fn intake_defers_coverage_and_never_reads_the_header_field() {
    for case in CASES.into_iter().filter(|case| case.turn_deg == 0.0) {
        for angle in [Some(0.0), None] {
            let with_header = intake(&[0.0, case.sides], angle, true);
            assert_eq!(with_header, intake(&[0.0, case.sides], angle, false), "{}", case.name);
            // Every case lies within the 5′ centre limit.
            assert_eq!(with_header, [0, 0], "{} angle {angle:?}", case.name);
        }
    }
    let straddle = [0.0, 0.2, 0.101, 0.1];
    assert_eq!(intake(&straddle, Some(0.0), true), [0, 0, 0, 0]);
}
