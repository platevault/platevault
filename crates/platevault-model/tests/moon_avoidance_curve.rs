// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Moon-avoidance curve is skymath's Lorentzian, with a negative age
//! clamped to full Moon (skymath alone would take its absolute value).

use platevault_model::MoonAvoidanceCurve;

const CURVE: MoonAvoidanceCurve = MoonAvoidanceCurve { distance_deg: 60.0, width_days: 7.0 };

#[test]
fn curve_is_full_distance_at_full_and_half_at_the_width() {
    assert!((CURVE.min_separation_deg(0.0) - 60.0).abs() < 1e-12);
    assert!((CURVE.min_separation_deg(7.0) - 30.0).abs() < 1e-12);
}

#[test]
fn negative_age_reads_as_full_not_as_its_absolute_value() {
    assert!((CURVE.min_separation_deg(-7.0) - 60.0).abs() < 1e-12);
    assert!((CURVE.min_separation_deg(-0.5) - 60.0).abs() < 1e-12);
}
