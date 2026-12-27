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
//! verdict into Unknown, never into Certified. One accepted exception
//! (astro_plan-wn8h1, in `framing`): when both frames lack a sky angle and a
//! rotator, they are measured at one assumed angle, so hiding both angles of
//! a solved pair can join it.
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
//! - **Unsolved frames** (a sky angle missing on either side) on one rig
//!   field are Certified when their centres lie within
//!   [`certain_separation`], a proof that holds at any sky angle; beyond it
//!   they stay Unknown. Hiding one angle then keeps a proven pair Certified
//!   and turns a measured one Unknown, so it never joins two frames. The
//!   exception is `framing`'s unrotated rule (both sky angle and rotator
//!   missing on both frames), which measures them at one assumed angle.
//! - **Anything else** (a corner behind
//!   the midpoint's horizon, a degenerate field) is unknown. ROTATANG alone
//!   is not an orientation on the sky (the rig's offset and parity are not
//!   recorded).
//!
//! shortcut: the only lower bound for a pair missing a sky angle is the
//! angle-free one of [`certain_separation`] (about 55% at most on a 4:3
//! field); a stronger one needs a proof on the sphere, not the plane.

use target_match::skymath as sky;
use targeting::matching::PANEL_OVERLAP_TOLERANCE_PERCENT;

use crate::{FieldOfView, FramingEvidence};

/// The coverage verdict of two framings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coverage {
    /// Measured to reach the threshold: `percent` is the measured coverage,
    /// or, when a sky angle is missing, the coverage proven at any angle (a
    /// lower bound of the true one).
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
        // An unsolved frame (no sky angle) is Certified only by the proof
        // that holds at any angle: both on one rig field and closer than
        // `certain_separation`; its percent is that proven lower bound.
        let separation = sky::separation(left, right).degrees().to_radians();
        let proven = a
            .rig_field
            .filter(|_| a.rig_field == b.rig_field)
            .filter(|&field| {
                certain_separation(field, threshold_percent).is_some_and(|c| separation <= c)
            })
            .and_then(|field| angle_free_percent(field, separation));
        return proven.map_or(Coverage::Unknown, |percent| Coverage::Certified { percent });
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

/// A separation, in radians, within which two framings on `field` that both
/// record a sky angle are certain to be [`Coverage::Certified`] at
/// `threshold_percent`, whatever their angles; `None` when no such separation
/// is proven (a threshold above what the bound reaches, or a field too wide
/// to bound).
///
/// Proof: the field holds the gnomonic disc of radius `min(half_x, half_y)`
/// at its centre, which is the spherical cap of radius `r = atan(min)`, at
/// any sky angle. Two such caps whose centres are `s` apart both contain the
/// cap of radius `r - s/2` about the midpoint of their centres (triangle
/// inequality), so the overlap of the fields is at least that cap's area
/// `2π(1 - cos(r - s/2))`. Both fields have the solid angle of `field`, so
/// the covered share of the smaller one is at least that area over it. The
/// bound is kept 1e-3 percentage points above the threshold, far past the
/// error of [`measured_percent`], and `s` is shortened past rounding.
/// `measured_percent` answers for caps up to 0.5 rad; a wider field has no
/// bound here.
///
/// shortcut: the rotation of the fields is ignored, so a threshold above
/// about 55% for a 4:3 field is never bounded and its pairs are measured;
/// add a rotation-aware bound only with the same proof on the sphere.
pub(super) fn certain_separation(field: FieldOfView, threshold_percent: f64) -> Option<f64> {
    let (x, y) = half_sides(field)?;
    let inner = x.min(y).atan();
    let need = threshold_percent.max(0.0) + 1e-3;
    let share = |s: f64| angle_free_percent(field, s).unwrap_or(f64::NAN);
    let widest = share(0.0);
    if widest.is_nan() || widest < need {
        return None;
    }
    // `share` falls as `s` grows on [0, 2 * inner]; bisect for the last `s`
    // that still meets `need`.
    let (mut low, mut high) = (0.0, 2.0 * inner);
    for _ in 0..60 {
        let middle = f64::midpoint(low, high);
        if share(middle) >= need {
            low = middle;
        } else {
            high = middle;
        }
    }
    Some(low * (1.0 - 1e-6) - 1e-9).filter(|s| *s > 0.0)
}

/// The least coverage, in percent, two framings on `field` reach when their
/// centres lie `separation` radians apart and their sky angles differ by at
/// most `rotation_deg`, at any absolute angle and in any direction of the
/// offset: what two unsolved lights that both record ROTATANG are known to
/// cover (a rotator turns the field by the angle it reads). `None` for a
/// field with no measurement.
///
/// shortcut: the least is taken over a grid (6° of offset direction, 5
/// rotations), less 1 percentage point for what lies between the grid
/// points, so it is a sampled bound, not a proof; refine the grid when a
/// pair this close to the threshold matters.
pub(super) fn rotator_percent(
    field: FieldOfView,
    separation: f64,
    rotation_deg: f64,
) -> Option<f64> {
    let half = half_sides(field)?;
    let centre = unit_at(0.0, 0.0);
    let mut least = f64::INFINITY;
    for step in 0..60 {
        let bearing = f64::from(step) * 6.0_f64.to_radians();
        let other = unit_at(separation * bearing.cos(), separation * bearing.sin());
        for turn in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let angle = (rotation_deg * turn).to_radians();
            least = least.min(measured_percent((centre, half, 0.0), (other, half, angle))?);
        }
    }
    Some(least - 1.0)
}

/// The share of `field` that two framings on it whose centres lie
/// `separation` radians apart are proven to cover at any sky angle (the
/// bound of [`certain_separation`]), shortened past rounding; `None` for a
/// field with no bound.
fn angle_free_percent(field: FieldOfView, separation: f64) -> Option<f64> {
    let (x, y) = half_sides(field)?;
    if x.hypot(y).atan() > 0.5 {
        return None;
    }
    let inner = x.min(y).atan();
    let smaller = solid_angle(&corners(unit_at(0.0, 0.0), (x, y), 0.0)?) * (1.0 + 1e-9);
    let radius = (inner - separation / 2.0).max(0.0);
    Some(100.0 * std::f64::consts::TAU * (1.0 - radius.cos()) / smaller)
}

fn unit_at(ra: f64, dec: f64) -> Vec3 {
    [dec.cos() * ra.cos(), dec.cos() * ra.sin(), dec.sin()]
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

    /// Every pair of framings closer than `certain_separation`, at any sky
    /// angles, is Certified by the exact rule: on the equator, across the RA
    /// wrap and at the poles, for several fields and thresholds, with the
    /// pair placed on the very edge of the separation.
    #[test]
    fn pairs_within_the_certain_separation_are_certified() {
        let mut state = 7_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            f64::from(u32::try_from(state >> 32).unwrap()) / 4_294_967_296.0
        };
        let mut bounded = 0;
        for (width, height) in [(2.0, 1.5), (0.5, 0.4), (4.0, 4.0), (6.0, 1.0)] {
            let field = FieldOfView { width_deg: width, height_deg: height };
            for threshold in [0.0, 10.0, 30.0, 50.0] {
                let Some(reach) = certain_separation(field, threshold) else { continue };
                bounded += 1;
                for (ra0, dec0) in
                    [(100.0, 0.0), (359.99, 10.0), (0.0, 89.9), (200.0, -89.95), (45.0, 60.0)]
                {
                    for _ in 0..200 {
                        // A random bearing and a separation from 0 to the bound.
                        let (bearing, distance) =
                            (next() * std::f64::consts::TAU, reach * next().powf(0.3));
                        let dec = (dec0_f(dec0) + distance * bearing.cos()).clamp(-1.57, 1.57);
                        let ra =
                            f64::to_radians(ra0) + distance * bearing.sin() / dec.cos().max(1e-3);
                        let mut side = |ra: f64, dec: f64| FramingEvidence {
                            ra_deg: ra.to_degrees().rem_euclid(360.0),
                            dec_deg: dec.to_degrees(),
                            rotator_deg: None,
                            sky_angle_deg: Some(next() * 180.0),
                            field: None,
                        };
                        let (a, b) = (side(f64::to_radians(ra0), dec0_f(dec0)), side(ra, dec));
                        let verdict = coverage_certified(
                            CoverageSide { framing: &a, rig_field: Some(field) },
                            CoverageSide { framing: &b, rig_field: Some(field) },
                            threshold,
                        );
                        let apart = sky::separation(centre(&a).unwrap(), centre(&b).unwrap())
                            .degrees()
                            .to_radians();
                        if apart <= reach {
                            assert!(
                                matches!(verdict, Coverage::Certified { .. }),
                                "{width}x{height} at {threshold}%: {verdict:?} {apart} <= {reach}"
                            );
                        }
                    }
                }
            }
        }
        assert!(bounded >= 8, "the bound applies to most fields and thresholds: {bounded}");
        assert_eq!(certain_separation(FieldOfView { width_deg: 2.0, height_deg: 1.5 }, 99.0), None);
        assert_eq!(
            certain_separation(FieldOfView { width_deg: 80.0, height_deg: 60.0 }, 10.0),
            None
        );
    }

    fn dec0_f(degrees: f64) -> f64 {
        degrees.to_radians()
    }

    #[test]
    fn one_field_on_itself_covers_all_of_it() {
        let field = ((1.5_f64).to_radians().tan(), (1.0_f64).to_radians().tan());
        let at = [0.3, 0.4, (1.0_f64 - 0.25).sqrt()];
        let percent = measured_percent((at, field, 0.2), (at, field, 0.2)).unwrap();
        assert!((percent - 100.0).abs() < 1e-9, "{percent}");
    }
}
