// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The coverage rule (PRJ-FR-31, PLAN-EQ-FR-05): whether two framings cover
//! each other by the Settings coverage, the share of the smaller field the
//! other one covers. Project placement, the Add sessions… picker and the
//! regroup on a confirmed rig read this one verdict.
//!
//! One rule, fail closed: the verdict is [`Coverage::Certified`] only when the
//! overlap is measured on the sphere and reaches the threshold;
//! [`Coverage::Rejected`] only when it is measured, or proven zero, below it;
//! [`Coverage::Unknown`] in every other case. Unknown never joins. So missing
//! evidence can only lower the verdict: hiding an input turns a measured
//! verdict into Unknown, never into Certified.
//!
//! - **Fields.** Coverage uses the rig's field of view only; a field missing
//!   on either side is unknown (PLAN-EQ-FR-05), whatever the headers say.
//!   A field of `w × h` at sky angle `θ` is the rectangle of half-sides
//!   `tan(w/2)`, `tan(h/2)` turned by `θ` in the gnomonic plane at its own
//!   centre (as `framing_footprint` draws it): a spherical quadrilateral
//!   whose edges are great circles.
//! - **Disjoint.** Every point of a field lies within the angle
//!   `ρ = atan(√(tan²(w/2) + tan²(h/2)))` of its centre, and the spherical cap
//!   of radius `ρ < 90°` is convex, so two fields whose centres lie at least
//!   `ρ₁ + ρ₂` apart on the sky share no area at any orientation: rejected,
//!   before any tolerance.
//! - **Measured.** With both sky angles known, both quadrilaterals are
//!   projected onto the gnomonic plane at the midpoint of their centres.
//!   Great circles project to straight lines there, so clipping one convex
//!   polygon by the other gives the exact shape of the overlap. Its vertices
//!   are mapped back to the sphere and every area is the spherical excess
//!   (solid angle), never a plane area: rejected below the threshold by more
//!   than its error bound; certified at or above it (within the bound) only
//!   when the area is also proven positive, more than the bound above zero;
//!   a zero-area contact at a threshold inside the bound is unknown.
//! - **Anything else** (a sky angle missing on either side, a corner behind
//!   the midpoint's horizon, a degenerate field) is unknown. ROTATANG alone
//!   is not an orientation on the sky (the rig's offset and parity are not
//!   recorded).
//!
//! shortcut: no lower bound is kept for a pair missing a sky angle, so such a
//! pair never joins; add one only with a proof on the sphere, not the plane.

use target_match::skymath as sky;
use targeting::matching::PANEL_OVERLAP_TOLERANCE_PERCENT;

use crate::{FieldOfView, FramingEvidence};

/// The coverage verdict of two framings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coverage {
    /// Measured to reach the threshold: `percent` is the measured coverage.
    Certified { percent: f64 },
    /// Measured below the threshold, or proven not to overlap at all.
    Rejected,
    /// Neither measured nor proven disjoint.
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
        (a.rig_field.and_then(half_sides), b.rig_field.and_then(half_sides))
    else {
        return Coverage::Unknown;
    };
    let (Some(left), Some(right)) = (centre(a.framing), centre(b.framing)) else {
        return Coverage::Unknown;
    };
    let cap = |(x, y): (f64, f64)| x.hypot(y).atan();
    if sky::separation(left, right).degrees().to_radians() >= cap(first) + cap(second) {
        return Coverage::Rejected;
    }
    let (Some(left_angle), Some(right_angle)) = (a.framing.sky_angle_deg, b.framing.sky_angle_deg)
    else {
        return Coverage::Unknown;
    };
    let Some(percent) = measured_percent(
        (unit(left), first, left_angle.to_radians()),
        (unit(right), second, right_angle.to_radians()),
    ) else {
        return Coverage::Unknown;
    };
    if percent + PANEL_OVERLAP_TOLERANCE_PERCENT < threshold_percent {
        return Coverage::Rejected;
    }
    // The area must be proven positive on its own, beyond the error bound:
    // a clipping residual of touching edges is never certified, whatever
    // the threshold. Inside the bound it is neither certified nor rejected.
    if percent - PANEL_OVERLAP_TOLERANCE_PERCENT > 0.0 {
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

/// The field's half-sides in its own gnomonic plane.
fn half_sides(field: FieldOfView) -> Option<(f64, f64)> {
    let half = |side_deg: f64| (side_deg / 2.0).to_radians().tan();
    let (x, y) = (half(field.width_deg), half(field.height_deg));
    (x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0).then_some((x, y))
}

/// The angle, in radians, within which every point of `field` lies of its
/// centre (the cap radius `ρ` of the module docs); `None` for a field that
/// is not a measurable rectangle. Two framings on `field` whose centres lie
/// at least twice this apart are [`Coverage::Rejected`] by
/// [`coverage_certified`], whatever their sky angles.
pub(super) fn field_cap(field: FieldOfView) -> Option<f64> {
    half_sides(field).map(|(x, y)| x.hypot(y).atan())
}

type Vec3 = [f64; 3];

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn normalized(a: Vec3) -> Option<Vec3> {
    let norm = dot(a, a).sqrt();
    (norm.is_finite() && norm > 0.0).then(|| [a[0] / norm, a[1] / norm, a[2] / norm])
}

fn unit(point: sky::Equatorial) -> Vec3 {
    let (ra, dec) = (point.ra().radians(), point.dec().radians());
    [dec.cos() * ra.cos(), dec.cos() * ra.sin(), dec.sin()]
}

/// The gnomonic plane at `centre`: its east and north axes, as skymath draws
/// them (east toward increasing RA).
struct Plane {
    centre: Vec3,
    east: Vec3,
    north: Vec3,
}

impl Plane {
    fn at(centre: Vec3) -> Self {
        let ra = centre[1].atan2(centre[0]);
        let dec = centre[2].clamp(-1.0, 1.0).asin();
        Self {
            centre,
            east: [-ra.sin(), ra.cos(), 0.0],
            north: [-dec.sin() * ra.cos(), -dec.sin() * ra.sin(), dec.cos()],
        }
    }

    /// The sky point at plane coordinates `(x, y)`.
    fn unproject(&self, (x, y): (f64, f64)) -> Option<Vec3> {
        normalized([
            self.centre[0] + x * self.east[0] + y * self.north[0],
            self.centre[1] + x * self.east[1] + y * self.north[1],
            self.centre[2] + x * self.east[2] + y * self.north[2],
        ])
    }

    /// The plane coordinates of `point`; `None` at or near the horizon, where
    /// the coordinates grow past what the clip keeps exact (a depth of 1e-6 is
    /// 89.99994° from the centre).
    fn project(&self, point: Vec3) -> Option<(f64, f64)> {
        let depth = dot(point, self.centre);
        (depth > 1e-6).then(|| (dot(point, self.east) / depth, dot(point, self.north) / depth))
    }
}

/// A field's four corners on the sky, as `framing_footprint` draws them.
fn corners(centre: Vec3, (half_x, half_y): (f64, f64), angle: f64) -> Option<Vec<Vec3>> {
    let plane = Plane::at(centre);
    let (sin, cos) = angle.sin_cos();
    [(-half_x, -half_y), (half_x, -half_y), (half_x, half_y), (-half_x, half_y)]
        .into_iter()
        .map(|(x, y)| plane.unproject((x * cos + y * sin, -x * sin + y * cos)))
        .collect()
}

/// The solid angle of a convex spherical polygon (great-circle edges), by
/// spherical excess over a fan of triangles from its first vertex.
fn solid_angle(polygon: &[Vec3]) -> f64 {
    let Some((&first, rest)) = polygon.split_first() else {
        return 0.0;
    };
    rest.windows(2)
        .map(|pair| {
            let (b, c) = (pair[0], pair[1]);
            // The triple product on edge vectors keeps precision for small fields.
            let volume = dot(first, cross(sub(b, first), sub(c, first)));
            let denominator = 1.0 + dot(first, b) + dot(b, c) + dot(c, first);
            2.0 * volume.abs().atan2(denominator)
        })
        .sum()
}

/// The shoelace area of a plane polygon, positive when counter-clockwise.
fn signed_area(polygon: &[(f64, f64)]) -> f64 {
    polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .map(|(p, q)| p.0 * q.1 - q.0 * p.1)
        .sum::<f64>()
        / 2.0
}

/// `subject` clipped to the convex `clip`, both counter-clockwise
/// (Sutherland–Hodgman).
fn clipped(subject: Vec<(f64, f64)>, clip: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut polygon = subject;
    for (index, &start) in clip.iter().enumerate() {
        let end = clip[(index + 1) % clip.len()];
        let side = |p: (f64, f64)| {
            (end.0 - start.0) * (p.1 - start.1) - (end.1 - start.1) * (p.0 - start.0)
        };
        let mut next = Vec::with_capacity(polygon.len() + 1);
        for (position, &current) in polygon.iter().enumerate() {
            let previous = polygon[(position + polygon.len() - 1) % polygon.len()];
            let (now, before) = (side(current), side(previous));
            if (now >= 0.0) != (before >= 0.0) {
                let t = before / (before - now);
                next.push((
                    previous.0 + t * (current.0 - previous.0),
                    previous.1 + t * (current.1 - previous.1),
                ));
            }
            if now >= 0.0 {
                next.push(current);
            }
        }
        polygon = next;
        if polygon.len() < 3 {
            return Vec::new();
        }
    }
    polygon
}

/// The share, in percent, of the smaller field the other covers, measured on
/// the sphere; `None` when a corner lies beyond the midpoint's horizon.
fn measured_percent(
    (left, left_half, left_angle): (Vec3, (f64, f64), f64),
    (right, right_half, right_angle): (Vec3, (f64, f64), f64),
) -> Option<f64> {
    let left_corners = corners(left, left_half, left_angle)?;
    let right_corners = corners(right, right_half, right_angle)?;
    let plane =
        Plane::at(normalized([left[0] + right[0], left[1] + right[1], left[2] + right[2]])?);
    let flat = |corners: &[Vec3]| -> Option<Vec<(f64, f64)>> {
        let mut points: Vec<(f64, f64)> =
            corners.iter().map(|&corner| plane.project(corner)).collect::<Option<_>>()?;
        if signed_area(&points) < 0.0 {
            points.reverse();
        }
        Some(points)
    };
    let (left_flat, right_flat) = (flat(&left_corners)?, flat(&right_corners)?);
    let overlap: Vec<Vec3> = clipped(right_flat, &left_flat)
        .into_iter()
        .map(|point| plane.unproject(point))
        .collect::<Option<_>>()?;
    let smaller = solid_angle(&left_corners).min(solid_angle(&right_corners));
    (smaller.is_finite() && smaller > 0.0)
        .then(|| (solid_angle(&overlap) / smaller).clamp(0.0, 1.0) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field's corners give the solid angle of a w × h gnomonic rectangle:
    /// 4·asin(sin(w/2)·sin(h/2)) for a rectangle of sides w, h through its
    /// centre (a spherical rectangle whose edge midpoints are w/2, h/2 away).
    #[test]
    fn solid_angle_of_a_field_matches_the_closed_form() {
        for (w, h) in [(0.01_f64, 0.01_f64), (3.0, 2.0), (12.0, 3.0), (60.0, 40.0)] {
            let (w, h) = (w.to_radians(), h.to_radians());
            let field = corners([1.0, 0.0, 0.0], ((w / 2.0).tan(), (h / 2.0).tan()), 0.3).unwrap();
            let expected = 4.0 * ((w / 2.0).sin() * (h / 2.0).sin()).asin();
            let measured = solid_angle(&field);
            assert!((measured / expected - 1.0).abs() < 1e-9, "{w} {h}: {measured} {expected}");
        }
    }

    #[test]
    fn one_field_on_itself_covers_all_of_it() {
        let field = ((1.5_f64).to_radians().tan(), (1.0_f64).to_radians().tan());
        let at = [0.3, 0.4, (1.0_f64 - 0.25).sqrt()];
        let percent = measured_percent((at, field, 0.2), (at, field, 0.2)).unwrap();
        assert!((percent - 100.0).abs() < 1e-9, "{percent}");
    }
}
