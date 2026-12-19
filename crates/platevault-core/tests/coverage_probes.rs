// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Replays of the four PR #2440 r2 review probes (PRJ-FR-31, PLAN-EQ-FR-05)
//! through the placement and intake entry points.

use platevault_core::project_groups::{place_sessions, SessionToPlace};
use platevault_core::*;
use uuid::Uuid;

fn session(index: u128, framing: FramingEvidence, field: Option<FieldOfView>) -> SessionToPlace {
    SessionToPlace {
        session_id: Uuid::from_u128(index + 1),
        rig_id: Uuid::from_u128(100),
        rig_name: "Rig".into(),
        optics: OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
        framing: Some(framing),
        field,
        expected: None,
        decision_revision: 0,
        target_id: Uuid::nil(),
    }
}

fn groups(sessions: &[SessionToPlace], margins: &FramingMargins) -> usize {
    place_sessions(&[], sessions, margins).unwrap().groups.len()
}

fn at(dec_deg: f64, rotator_deg: Option<f64>, sky_angle_deg: Option<f64>) -> FramingEvidence {
    FramingEvidence { ra_deg: 100.0, dec_deg, rotator_deg, sky_angle_deg, field: None }
}

const fn field(width_deg: f64, height_deg: f64) -> FieldOfView {
    FieldOfView { width_deg, height_deg }
}

/// Probe 1: a missing sky angle never turns a rejection into a match.
#[test]
fn probe_1_a_missing_sky_angle_never_joins_what_its_angle_would_split() {
    let rig = Some(field(0.02, 0.01));
    let offset = 0.000_908_98;
    let pair = |angle: Option<f64>| {
        [
            session(0, at(0.0, Some(30.0), angle), rig),
            session(1, at(offset, Some(30.0), angle), rig),
        ]
    };
    assert_eq!(groups(&pair(Some(25.0)), &FramingMargins::default()), 2, "both angles 25°");
    assert_eq!(groups(&pair(None), &FramingMargins::default()), 2, "both angles absent");

    // Two concentric 4:1 fields, neither angle nor ROTATANG: at 90° relative
    // rotation they cover 25 % of each other.
    let long = Some(field(0.04, 0.01));
    let concentric = [session(2, at(0.0, None, None), long), session(3, at(0.0, None, None), long)];
    assert_eq!(groups(&concentric, &FramingMargins::default()), 2);
}

/// Probe 2: an unknown rig field is not a match, whatever the headers say.
#[test]
fn probe_2_an_unknown_rig_field_never_joins() {
    let header = |dec_deg: f64| FramingEvidence {
        field: Some(field(3.0, 3.0)),
        ..at(dec_deg, Some(10.0), None)
    };
    let sessions = [session(0, header(0.0), None), session(1, header(1.2 / 60.0), None)];
    assert_eq!(groups(&sessions, &FramingMargins::default()), 2, "two pointed sessions 1.2′ apart");
}

/// Probe 4: proven zero overlap is rejected before any tolerance.
#[test]
fn probe_4_disjoint_fields_never_join_at_any_threshold() {
    let tiny = Some(field(0.6 / 60.0, 0.6 / 60.0));
    let margins = FramingMargins { min_overlap_percent: 0.000_000_5, ..FramingMargins::default() };
    for angle in [Some(0.0), None] {
        let sessions = [
            session(0, at(0.0, Some(12.4), angle), tiny),
            session(1, at(1.2 / 60.0, Some(12.4), angle), tiny),
        ];
        assert_eq!(groups(&sessions, &margins), 2, "sky angle {angle:?}");
    }
}
