// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// 23.5 x 15.7 mm APS-C at 400 mm: the per-axis angles and the diagonal come
/// from the one formula, `2 * atan(extent / (2 * focal))`.
#[test]
fn fov_angle_is_the_rectilinear_formula() {
    let width = fov_angle_deg(23.5, 400.0);
    assert!((width - 3.36516).abs() < 1e-4, "{width}");
    // 3000 x 2000 px at 4 um is 12 x 8 mm: diagonal 14.4222 mm.
    let diagonal = fov_diagonal_deg(400.0, 4.0, 3000, 2000).unwrap();
    assert_eq!(diagonal, fov_angle_deg(12.0_f64.hypot(8.0), 400.0));
}

fn id(byte: u8) -> EntityId {
    EntityId::from_uuid(uuid::Uuid::from_bytes([byte; 16]))
}

fn geom(
    byte: u8,
    target: u8,
    optic_train: &str,
    ra: f64,
    dec: f64,
    rotation: f32,
    fov: Option<f64>,
) -> SessionGeometry {
    SessionGeometry {
        session_id: id(byte),
        target_id: Some(id(target)),
        optic_train_key: Some(optic_train.to_owned()),
        pointing: Some(Pointing { ra_deg: ra, dec_deg: dec }),
        rotation_deg: Some(rotation),
        fov_diagonal_deg: fov,
    }
}

fn params() -> ToleranceParams {
    ToleranceParams::defaults()
}

fn assignment_for(result: &ClusteringResult, byte: u8) -> &Assignment {
    &result.assignments.iter().find(|(sid, _)| *sid == id(byte)).expect("session present").1
}

#[test]
fn non_finite_geometry_is_unassigned_rather_than_clustered() {
    // Every tolerance comparison against NaN is false, so an ungated NaN
    // passes the envelope check and reaches the representative rotation.
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", f64::NAN, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 100.0, 20.0, f32::NAN, Some(2.0)),
        geom(3, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(f64::INFINITY)),
    ];
    let result = derive_clustering(&sessions, &[], &params());

    assert_eq!(result.new_framings, [] as [NewFramingGroup; 0]);
    for session in 1..=3 {
        assert!(matches!(
            assignment_for(&result, session),
            Assignment::Unassigned(UnassignedReason::UnusableGeometry)
        ));
    }
}

// ── multi-night/multi-filter collapse ───────────────────────────────────

#[test]
fn multi_night_multi_filter_sessions_collapse_into_one_framing() {
    // Same target/optic-train/pointing/rotation across three "nights"
    // (distinct session ids), well within a 2° FOV's 10% tolerance.
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 100.01, 20.01, 0.5, Some(2.0)),
        geom(3, 10, "scope-a|cam-a", 99.99, 19.99, -0.5, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());

    assert_eq!(result.new_framings.len(), 1);
    let group_idx = match assignment_for(&result, 1) {
        Assignment::NewFraming(idx) => *idx,
        other => panic!("expected NewFraming, got {other:?}"),
    };
    for byte in [1_u8, 2, 3] {
        assert_eq!(*assignment_for(&result, byte), Assignment::NewFraming(group_idx));
    }
    assert_eq!(result.new_framings[group_idx].session_ids.len(), 3);
}

// ── pointing beyond tolerance → split ───────────────────────────────────

#[test]
fn pointing_beyond_tolerance_splits_into_distinct_framings() {
    // 2° FOV, 10% tolerance = 0.2°. 1.0° separation is well beyond it.
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 101.0, 20.0, 0.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());

    assert_eq!(result.new_framings.len(), 2);
    let (a, b) = (assignment_for(&result, 1), assignment_for(&result, 2));
    assert_ne!(a, b);
}

// ── user_adjusted protection ─────────────────────────────────────────────

#[test]
fn user_adjusted_framing_membership_is_never_modified() {
    let framing_id = id(50);
    let existing = vec![ExistingFraming {
        id: framing_id,
        target_id: Some(id(10)),
        optic_train_key: "scope-a|cam-a".to_owned(),
        clustering: Clustering::UserAdjusted,
        member_session_ids: vec![id(1)],
    }];
    // session 1 is a protected member; session 2 has geometry that would
    // otherwise match session 1's location closely.
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &existing, &params());

    assert_eq!(*assignment_for(&result, 1), Assignment::JoinExisting(framing_id));
    // Session 2 must NOT be attributed to the protected framing — it
    // forms its own new suggested group instead.
    assert!(matches!(assignment_for(&result, 2), Assignment::NewFraming(_)));
    assert!(result.new_framings.iter().all(|g| !g.session_ids.contains(&id(1))));
}

// ── regression: seeded existing framings must not be displaced ──────────

#[test]
fn unrelated_new_session_does_not_displace_or_orphan_seeded_existing_framings() {
    // Reviewer repro: two populated existing framings (B near RA 200,
    // C near RA 50) plus an unrelated new session at RA 125 — roughly
    // equidistant, but far beyond tolerance from both. Before the fix,
    // unseeded accumulators trivially auto-matched whichever session was
    // processed first, letting the RA-125 newcomer "claim" framing B and
    // orphan its real member.
    let framing_b = id(60);
    let framing_c = id(61);
    let existing = vec![
        ExistingFraming {
            id: framing_b,
            target_id: Some(id(10)),
            optic_train_key: "scope-a|cam-a".to_owned(),
            clustering: Clustering::Suggested,
            member_session_ids: vec![id(2)],
        },
        ExistingFraming {
            id: framing_c,
            target_id: Some(id(10)),
            optic_train_key: "scope-a|cam-a".to_owned(),
            clustering: Clustering::Suggested,
            member_session_ids: vec![id(3)],
        },
    ];
    let sessions = vec![
        geom(2, 10, "scope-a|cam-a", 200.0, 20.0, 0.0, Some(2.0)), // framing B's real member
        geom(3, 10, "scope-a|cam-a", 50.0, 20.0, 0.0, Some(2.0)),  // framing C's real member
        geom(1, 10, "scope-a|cam-a", 125.0, 20.0, 0.0, Some(2.0)), // unrelated newcomer
    ];

    let result = derive_clustering(&sessions, &existing, &params());
    assert_eq!(*assignment_for(&result, 2), Assignment::JoinExisting(framing_b));
    assert_eq!(*assignment_for(&result, 3), Assignment::JoinExisting(framing_c));
    assert!(matches!(assignment_for(&result, 1), Assignment::NewFraming(_)));

    // Order independence: same outcome regardless of input session order.
    let shuffled = vec![sessions[2].clone(), sessions[0].clone(), sessions[1].clone()];
    let reshuffled_result = derive_clustering(&shuffled, &existing, &params());
    let mut expected = result.assignments.clone();
    let mut actual = reshuffled_result.assignments.clone();
    expected.sort_by_key(|(session_id, _)| *session_id);
    actual.sort_by_key(|(session_id, _)| *session_id);
    assert_eq!(expected, actual);
    assert_eq!(result.new_framings, reshuffled_result.new_framings);
}

// ── NULL-geometry exclusion ──────────────────────────────────────────────

#[test]
fn null_geometry_sessions_are_excluded_not_zero_defaulted() {
    let mut missing_pointing = geom(1, 10, "scope-a|cam-a", 0.0, 0.0, 0.0, Some(2.0));
    missing_pointing.pointing = None;
    let mut missing_rotation = geom(2, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0));
    missing_rotation.rotation_deg = None;
    let mut missing_optic_train = geom(3, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0));
    missing_optic_train.optic_train_key = None;
    let mut missing_target = geom(4, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0));
    missing_target.target_id = None;
    let sessions = vec![missing_pointing, missing_rotation, missing_optic_train, missing_target];

    let result = derive_clustering(&sessions, &[], &params());

    assert_eq!(
        *assignment_for(&result, 1),
        Assignment::Unassigned(UnassignedReason::MissingPointing)
    );
    assert_eq!(
        *assignment_for(&result, 2),
        Assignment::Unassigned(UnassignedReason::MissingRotation)
    );
    assert_eq!(
        *assignment_for(&result, 3),
        Assignment::Unassigned(UnassignedReason::MissingOpticTrain)
    );
    assert_eq!(
        *assignment_for(&result, 4),
        Assignment::Unassigned(UnassignedReason::MissingTarget)
    );
    assert_eq!(result.new_framings, [] as [NewFramingGroup; 0]);
}

// ── circular-mean wraparound at RA 0/360 ─────────────────────────────────

#[test]
fn circular_mean_wraps_correctly_across_the_ra_zero_boundary() {
    // Naive arithmetic mean of 359 and 1 is 180 (exactly wrong side of
    // the sky); the circular mean must land near 0.
    let mean = circular_mean_deg([359.0, 1.0]);
    assert!(!(1.0..=359.0).contains(&mean), "expected near-0 wraparound mean, got {mean}");
}

#[test]
fn circular_mean_empty_returns_zero() {
    assert!((circular_mean_deg(std::iter::empty::<f64>()) - 0.0).abs() < 1e-9);
}

#[test]
fn circular_mean_single_value_is_identity() {
    let mean = circular_mean_deg([47.3_f64]);
    assert!((mean - 47.3).abs() < 1e-9, "single-value mean must equal the input, got {mean}");
}

#[test]
fn circular_mean_symmetric_cluster_near_zero() {
    // Symmetric cluster spanning the 0/360 seam: midpoint must be near 0.
    let mean = circular_mean_deg([358.0, 359.0, 0.0, 1.0, 2.0_f64]);
    assert!(!(1.0..=359.0).contains(&mean), "cluster midpoint near 0, got {mean}");
}

// ── angular_separation_deg equivalence / NaN boundary ────────────────────

#[test]
fn separation_nan_on_non_finite_inputs() {
    let good = Pointing { ra_deg: 10.0, dec_deg: 20.0 };
    assert!(angular_separation_deg(Pointing { ra_deg: f64::NAN, dec_deg: 0.0 }, good).is_nan());
    assert!(angular_separation_deg(Pointing { ra_deg: 0.0, dec_deg: f64::INFINITY }, good).is_nan());
    assert!(angular_separation_deg(good, Pointing { ra_deg: f64::NAN, dec_deg: 0.0 }).is_nan());
}

#[test]
fn separation_out_of_domain_ra_is_normalized() {
    // RA=370 wraps to 10; the two pointings are identical so sep is 0.
    let a = Pointing { ra_deg: 10.0, dec_deg: 20.0 };
    let b = Pointing { ra_deg: 370.0, dec_deg: 20.0 };
    assert!(angular_separation_deg(a, b) < 1e-9, "RA 370 normalises to 10, same point");
}

#[test]
fn ra_wraparound_sessions_still_collapse_into_one_framing() {
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 359.9, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 0.1, 20.0, 0.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 1);
}

// ── dec-pole sanity ───────────────────────────────────────────────────────

#[test]
fn angular_separation_near_pole_is_small_despite_large_ra_difference() {
    // At dec=89.9, points 180deg apart in RA are only ~0.2deg apart on
    // the sphere; a naive Euclidean RA/Dec distance would report ~180deg.
    let a = Pointing { ra_deg: 10.0, dec_deg: 89.9 };
    let b = Pointing { ra_deg: 190.0, dec_deg: 89.9 };
    let separation = angular_separation_deg(a, b);
    assert!(separation < 0.3, "expected small polar separation, got {separation}");
}

#[test]
fn near_pole_sessions_collapse_into_one_framing_via_great_circle_distance() {
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 10.0, 89.9, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 190.0, 89.9, 0.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 1);
}

// ── rotation tolerance boundary ──────────────────────────────────────────

#[test]
fn rotation_exactly_at_tolerance_boundary_joins() {
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 100.0, 20.0, 3.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 1);
}

#[test]
fn rotation_just_beyond_tolerance_boundary_splits() {
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 100.0, 20.0, 3.01, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 2);
}

#[test]
fn rotation_distance_wraps_at_the_seam() {
    // 359 and 1 degrees are 2deg apart, not ~358.
    assert!((rotation_axial_distance_deg(359.0, 1.0) - 2.0).abs() < 1e-9);
    // A 180deg half-turn is the SAME image axis (identical sensor
    // footprint) — spec 062 FR-025.
    assert!(rotation_axial_distance_deg(0.0, 180.0).abs() < 1e-9);
}

#[test]
fn rotation_distance_treats_half_turn_as_equivalent() {
    // 45 and 295 axes: doubled to 90 and 230, circular distance 140,
    // halved to 70 — via the axial seam, not the naive |a-b| = 250 nor
    // the full-circle 110.
    assert!((rotation_axial_distance_deg(45.0, 295.0) - 70.0).abs() < 1e-9);
    // Meridian-flip-style offsets vanish regardless of base angle.
    assert!(rotation_axial_distance_deg(10.0, 190.0).abs() < 1e-9);
    // Perpendicular axes are maximally distant.
    assert!((rotation_axial_distance_deg(0.0, 90.0) - 90.0).abs() < 1e-9);
}

#[test]
fn rotation_distance_property_bounded_and_correct() {
    // Axial shortest-arc: any pair of angles must land in [0, 90] and
    // match the double-angle reference formula.
    let angles: [f32; 9] = [0.0, 0.1, 45.0, 90.0, 180.0, 270.0, 295.0, 359.0, 359.9];
    for &a in &angles {
        for &b in &angles {
            let d = rotation_axial_distance_deg(a, b);
            assert!((0.0..=90.0).contains(&d), "distance {d} out of [0,90] for ({a}, {b})");
            let raw = (f64::from(a) - f64::from(b)).abs().rem_euclid(180.0);
            let expected = raw.min(180.0 - raw);
            assert!((d - expected).abs() < 1e-9, "({a}, {b}): got {d}, expected {expected}");
        }
    }
}

#[test]
fn sessions_180_degrees_apart_collapse_into_one_framing() {
    // Same footprint captured in different sessions with the camera a
    // half-turn apart (meridian flip, rotator re-park, or coincidence)
    // must cluster together — spec 062 FR-025.
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 1.0, Some(2.0)),
        geom(2, 10, "scope-a|cam-a", 100.0, 20.0, 181.5, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 1);
}

// ── FOV fallback path ────────────────────────────────────────────────────

#[test]
fn no_fov_data_uses_fixed_fallback_tolerance() {
    // No FOV → fixed 0.2deg fallback (not 10% of anything).
    let inside = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, None),
        geom(2, 10, "scope-a|cam-a", 100.15, 20.0, 0.0, None),
    ];
    let result = derive_clustering(&inside, &[], &params());
    assert_eq!(result.new_framings.len(), 1);
    assert!(result.new_framings[0].tolerance_is_fallback);

    let outside = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, None),
        geom(2, 10, "scope-a|cam-a", 100.25, 20.0, 0.0, None),
    ];
    let result = derive_clustering(&outside, &[], &params());
    assert_eq!(result.new_framings.len(), 2);
}

#[test]
fn different_optic_trains_never_share_a_framing() {
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 10, "scope-b|cam-b", 100.0, 20.0, 0.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 2);
}

#[test]
fn different_targets_never_share_a_framing() {
    let sessions = vec![
        geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
        geom(2, 11, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0)),
    ];
    let result = derive_clustering(&sessions, &[], &params());
    assert_eq!(result.new_framings.len(), 2);
}

#[test]
fn new_session_joins_existing_suggested_framing_within_tolerance() {
    let framing_id = id(50);
    let existing = vec![ExistingFraming {
        id: framing_id,
        target_id: Some(id(10)),
        optic_train_key: "scope-a|cam-a".to_owned(),
        clustering: Clustering::Suggested,
        member_session_ids: vec![],
    }];
    let sessions = vec![geom(1, 10, "scope-a|cam-a", 100.0, 20.0, 0.0, Some(2.0))];
    let result = derive_clustering(&sessions, &existing, &params());
    assert_eq!(*assignment_for(&result, 1), Assignment::JoinExisting(framing_id));
    assert_eq!(result.new_framings, [] as [NewFramingGroup; 0]);
}
