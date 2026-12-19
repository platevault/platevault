// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The coverage rule (PRJ-FR-31, PLAN-EQ-FR-05): whether two framings cover
//! each other by the Settings coverage, the share of the smaller field the
//! other one covers. Project placement and the Add sessions… picker read
//! this one verdict; intake, which knows no rig, never measures coverage.
//!
//! The verdict fails closed. It is [`Coverage::Certified`] only when the
//! coverage is proven to reach the threshold, [`Coverage::Rejected`] when it
//! is proven not to, and [`Coverage::Unknown`] otherwise. Coverage is measured
//! on the rig's field of view only: a field missing on either side is
//! unknown (PLAN-EQ-FR-05), so the verdict is unknown, whatever field the
//! headers recorded.
//!
//! Geometry, in the gnomonic plane at the first framing's centre, where a
//! field of `w × h` is a rectangle with half-sides `tan(w/2)` and `tan(h/2)`
//! (as `framing_footprint` draws it) and the second framing's centre lies
//! `d = tan(separation)` away:
//!
//! 1. **Disjoint.** A rectangle lies inside its circumscribed disk, of radius
//!    `R` its half-diagonal. When `d ≥ R₁ + R₂` the disks, and so the
//!    rectangles, cannot meet at any rotation or offset direction:
//!    [`Coverage::Rejected`], before any numeric tolerance.
//! 2. **Both sky angles known.** The fields lie as recorded and their overlap
//!    is measured exactly (`compare_footprints`): zero is rejected; otherwise
//!    certified at or above the threshold (within its numeric tolerance),
//!    rejected below it.
//! 3. **A sky angle missing.** The orientation of the pair on the sky, and so
//!    the direction of the offset across the fields, is unknown. The verdict
//!    uses a lower bound `L` on the overlap area that holds for every offset
//!    direction and every relative rotation the evidence allows, and is
//!    certified when `L` reaches the threshold of the smaller area. Otherwise
//!    it is unknown: the true coverage may still reach it.
//!    - *Inscribed disks.* A rectangle contains its inscribed disk, of radius
//!      `r` its shorter half-side, at every rotation. The two disks, `d` apart,
//!      overlap by the lens area `lens(r₁, r₂, d)`, so the rectangles overlap
//!      by at least that, whatever the rotations.
//!    - *Known relative rotation.* With ROTATANG on both sides each field's
//!      position angle is its rotator angle plus one unknown offset, of
//!      either sign (the rig's parity is not recorded). North itself turns
//!      by `γ` between the two centres (parallel transport,
//!      `transport_position_angle`; large near a pole), so the fields are
//!      `θ = γ ± Δrot` apart; the bound takes the smaller of the two. Let
//!      `I = A ∩ B` with both
//!      centred on one point, its area measured exactly. With `B` moved by
//!      any `v`, `|v| = d`: `I ⊆ A` and `I + v ⊆ B + v`, so
//!      `I ∩ (I + v) ⊆ A ∩ (B + v)`. `I` is convex; every line parallel to
//!      `v` meets it in a segment of some length `ℓ`, and `I \ (I + v)` takes
//!      at most `min(ℓ, d) ≤ d` of it. Over the lines crossing `I`, a band at
//!      most `diam(I) ≤ min(2R₁, 2R₂)` wide, `area(I \ (I + v)) ≤ d · diam(I)`.
//!      So the overlap is at least `area(I) - d · min(2R₁, 2R₂)`.
//!
//!    `L` is the larger of the two bounds, never sampled.
//!
//! shortcut: the bound treats the second field as a rectangle in the first
//! field's gnomonic plane; its true projection there differs at second order
//! in the separation (about 1e-6 relative at the default 5′ centre limit,
//! growing with its square). Carry a margin for it if wide centre limits
//! become common.

use target_match::compare_footprints;
use target_match::skymath as sky;
use targeting::matching::PANEL_OVERLAP_TOLERANCE_PERCENT;
use uuid::Uuid;

use crate::project_groups::framing_footprint;
use crate::{FieldOfView, FramingEvidence};

/// The coverage verdict of two framings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coverage {
    /// Proven to reach the threshold: `percent` is the measured coverage when
    /// both sky angles are known, else the proven lower bound.
    Certified { percent: f64 },
    /// Proven not to reach it, or proven not to overlap at all.
    Rejected,
    /// Neither: a field is unknown, or the bound falls short of the threshold.
    Unknown,
}

/// One framing with the field of view of the rig it was captured on.
#[derive(Clone, Copy, Debug)]
pub struct CoverageSide<'a> {
    /// The framing; its own `field`, read from headers, is never used.
    pub framing: &'a FramingEvidence,
    /// The rig's field of view (PLAN-EQ-FR-05); `None` when unknown.
    pub rig_field: Option<FieldOfView>,
}

/// Whether `a` and `b` cover each other by `threshold_percent` of the smaller
/// field (module docs).
#[must_use]
pub fn coverage_certified(
    a: CoverageSide<'_>,
    b: CoverageSide<'_>,
    threshold_percent: f64,
) -> Coverage {
    let (Some(first), Some(second)) =
        (a.rig_field.and_then(Rect::of), b.rig_field.and_then(Rect::of))
    else {
        return Coverage::Unknown;
    };
    let (Some(left), Some(right)) = (centre(a.framing), centre(b.framing)) else {
        return Coverage::Unknown;
    };
    let separation = sky::separation(left, right).degrees().to_radians();
    if separation >= std::f64::consts::FRAC_PI_2 {
        return Coverage::Unknown;
    }
    let d = separation.tan();
    if d >= first.circumradius() + second.circumradius() {
        return Coverage::Rejected;
    }
    let meets = |percent: f64| percent + PANEL_OVERLAP_TOLERANCE_PERCENT >= threshold_percent;
    if a.framing.sky_angle_deg.is_some() && b.framing.sky_angle_deg.is_some() {
        let footprint = |id: u128, side: CoverageSide<'_>| {
            framing_footprint(
                Uuid::from_u128(id),
                &FramingEvidence { field: side.rig_field, ..*side.framing },
            )
        };
        let Some(comparison) = footprint(0, a)
            .zip(footprint(1, b))
            .and_then(|(left, right)| compare_footprints(&left, &right).ok())
        else {
            return Coverage::Unknown;
        };
        let percent = comparison.normalized_coverage * 100.0;
        return if percent > 0.0 && meets(percent) {
            Coverage::Certified { percent }
        } else {
            Coverage::Rejected
        };
    }
    let mut bound = lens(first.inradius(), second.inradius(), d);
    if let (Some(left_rotator), Some(right_rotator), Some(convergence)) = (
        a.framing.rotator_deg,
        b.framing.rotator_deg,
        sky::transport_position_angle(left, right, sky::Angle::from_degrees(0.0)),
    ) {
        // Either sign of rotator against sky, turned by the convergence of
        // north between the two centres.
        let (difference, convergence) =
            ((left_rotator - right_rotator).to_radians(), convergence.degrees().to_radians());
        let concentric = concentric_overlap(first, second, convergence + difference)
            .min(concentric_overlap(first, second, convergence - difference));
        let diameter = 2.0 * first.circumradius().min(second.circumradius());
        bound = bound.max(concentric - d * diameter);
    }
    let percent = (bound / first.area().min(second.area())).clamp(0.0, 1.0) * 100.0;
    if percent > 0.0 && meets(percent) {
        Coverage::Certified { percent }
    } else {
        Coverage::Unknown
    }
}

fn centre(framing: &FramingEvidence) -> Option<sky::Equatorial> {
    sky::Equatorial::j2000(
        sky::Angle::from_degrees(framing.ra_deg),
        sky::Angle::from_degrees(framing.dec_deg),
    )
    .ok()
}

/// A field as a centred rectangle of half-sides in the gnomonic plane.
#[derive(Clone, Copy)]
struct Rect {
    half_x: f64,
    half_y: f64,
}

impl Rect {
    fn of(field: FieldOfView) -> Option<Self> {
        let half = |side_deg: f64| (side_deg / 2.0).to_radians().tan();
        let (half_x, half_y) = (half(field.width_deg), half(field.height_deg));
        (half_x.is_finite() && half_y.is_finite() && half_x > 0.0 && half_y > 0.0)
            .then_some(Self { half_x, half_y })
    }

    fn area(self) -> f64 {
        4.0 * self.half_x * self.half_y
    }

    fn inradius(self) -> f64 {
        self.half_x.min(self.half_y)
    }

    fn circumradius(self) -> f64 {
        self.half_x.hypot(self.half_y)
    }
}

/// The area two disks of radii `r1` and `r2`, `d` apart, share.
fn lens(r1: f64, r2: f64, d: f64) -> f64 {
    if d >= r1 + r2 {
        return 0.0;
    }
    if d <= (r1 - r2).abs() {
        return std::f64::consts::PI * r1.min(r2).powi(2);
    }
    let part = |r: f64, other: f64| {
        r * r * ((d * d + r * r - other * other) / (2.0 * d * r)).clamp(-1.0, 1.0).acos()
    };
    let kite = ((-d + r1 + r2) * (d + r1 - r2) * (d - r1 + r2) * (d + r1 + r2)).max(0.0).sqrt();
    part(r1, r2) + part(r2, r1) - kite / 2.0
}

/// The area `a` and `b` share on one centre, `b` turned `theta` radians:
/// `b`'s corners clipped to `a`'s four sides (Sutherland–Hodgman), then the
/// shoelace area.
fn concentric_overlap(a: Rect, b: Rect, theta: f64) -> f64 {
    let (sin, cos) = theta.sin_cos();
    let mut polygon: Vec<(f64, f64)> = [
        (-b.half_x, -b.half_y),
        (b.half_x, -b.half_y),
        (b.half_x, b.half_y),
        (-b.half_x, b.half_y),
    ]
    .into_iter()
    .map(|(x, y)| (x * cos - y * sin, x * sin + y * cos))
    .collect();
    // Each side as (axis, sign, limit): keep points where sign * coordinate <= limit.
    for (axis, sign, limit) in
        [(0, 1.0, a.half_x), (0, -1.0, a.half_x), (1, 1.0, a.half_y), (1, -1.0, a.half_y)]
    {
        let value = |point: (f64, f64)| sign * if axis == 0 { point.0 } else { point.1 } - limit;
        let mut clipped = Vec::with_capacity(polygon.len() + 1);
        for (index, &current) in polygon.iter().enumerate() {
            let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
            let (now, before) = (value(current), value(previous));
            if (now <= 0.0) != (before <= 0.0) {
                let t = before / (before - now);
                clipped.push((
                    previous.0 + t * (current.0 - previous.0),
                    previous.1 + t * (current.1 - previous.1),
                ));
            }
            if now <= 0.0 {
                clipped.push(current);
            }
        }
        polygon = clipped;
        if polygon.is_empty() {
            return 0.0;
        }
    }
    let twice: f64 = polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .map(|(p, q)| p.0 * q.1 - q.0 * p.1)
        .sum();
    twice.abs() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: Rect = Rect { half_x: 1.0, half_y: 1.0 };

    #[test]
    fn concentric_overlap_is_exact_for_known_shapes() {
        assert!((concentric_overlap(SQUARE, SQUARE, 0.0) - 4.0).abs() < 1e-12);
        // Two unit squares 45° apart share a regular octagon: 8(√2 - 1).
        let octagon = 8.0 * (std::f64::consts::SQRT_2 - 1.0);
        let turned = concentric_overlap(SQUARE, SQUARE, std::f64::consts::FRAC_PI_4);
        assert!((turned - octagon).abs() < 1e-12, "{turned}");
        // A 4:1 field across itself at 90°: the central 1×1 of 4×1, 25 %.
        let long = Rect { half_x: 2.0, half_y: 0.5 };
        let crossed = concentric_overlap(long, long, std::f64::consts::FRAC_PI_2);
        assert!((crossed / long.area() - 0.25).abs() < 1e-12, "{crossed}");
    }

    #[test]
    fn lens_matches_its_limits() {
        assert_eq!(lens(1.0, 1.0, 2.0), 0.0);
        assert!((lens(1.0, 2.0, 0.5) - std::f64::consts::PI).abs() < 1e-12);
        // Two unit disks one radius apart: 2π/3 - √3/2.
        let expected = 2.0 * std::f64::consts::PI / 3.0 - 3f64.sqrt() / 2.0;
        assert!((lens(1.0, 1.0, 1.0) - expected).abs() < 1e-12);
    }
}
