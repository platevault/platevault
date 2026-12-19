// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The coverage rule (PRJ-FR-31, PLAN-EQ-FR-05): whether two framings cover
//! each other by the Settings coverage, the share of the smaller field the
//! other one covers. Project placement, the Add sessions… picker and the
//! regroup on a confirmed rig read this one verdict.
//!
//! One rule, fail closed: the verdict is [`Coverage::Certified`] only when the
//! spherical overlap is measured exactly and reaches the threshold;
//! [`Coverage::Rejected`] only when it is measured, or proven zero, below it;
//! [`Coverage::Unknown`] in every other case. Unknown never joins. So missing
//! evidence can only lower the verdict: hiding an input turns a measured
//! verdict into Unknown, never into Certified.
//!
//! - **Fields.** Coverage uses the rig's field of view only; a field missing
//!   on either side is unknown (PLAN-EQ-FR-05), whatever the headers say.
//! - **Disjoint.** A field of `w × h` is the gnomonic rectangle of half-sides
//!   `tan(w/2)`, `tan(h/2)` at its own centre (`framing_footprint`). Every
//!   point of it lies within the angle `ρ = atan(√(tan²(w/2) + tan²(h/2)))`
//!   of that centre, and the spherical cap of radius `ρ` is convex, so two
//!   fields whose centres lie at least `ρ₁ + ρ₂` apart on the sky share no
//!   area at any orientation: rejected, before any tolerance.
//! - **Measured.** With both sky angles known the fields lie as recorded;
//!   their edges are great circles, so `compare_footprints` measures the
//!   spherical overlap exactly: certified at or above the threshold (within
//!   its numeric tolerance), rejected below it.
//! - **Anything else** (a sky angle missing on either side, a centre or a
//!   comparison that cannot be computed) is unknown. ROTATANG alone is not an
//!   orientation on the sky (the rig's offset and parity are not recorded).
//!
//! shortcut: no lower bound is kept for a pair missing a sky angle, so such a
//! pair never joins; add one only with a proof on the sphere, not the plane.

use target_match::compare_footprints;
use target_match::skymath as sky;
use targeting::matching::PANEL_OVERLAP_TOLERANCE_PERCENT;
use uuid::Uuid;

use crate::project_groups::framing_footprint;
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
        (a.rig_field.and_then(cap_radius), b.rig_field.and_then(cap_radius))
    else {
        return Coverage::Unknown;
    };
    let (Some(left), Some(right)) = (centre(a.framing), centre(b.framing)) else {
        return Coverage::Unknown;
    };
    if sky::separation(left, right).degrees().to_radians() >= first + second {
        return Coverage::Rejected;
    }
    if a.framing.sky_angle_deg.is_none() || b.framing.sky_angle_deg.is_none() {
        return Coverage::Unknown;
    }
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
    if percent > 0.0 && percent + PANEL_OVERLAP_TOLERANCE_PERCENT >= threshold_percent {
        Coverage::Certified { percent }
    } else {
        Coverage::Rejected
    }
}

fn centre(framing: &FramingEvidence) -> Option<sky::Equatorial> {
    sky::Equatorial::j2000(
        sky::Angle::from_degrees(framing.ra_deg),
        sky::Angle::from_degrees(framing.dec_deg),
    )
    .ok()
}

/// The angular radius, in radians, of the smallest cap on the field's centre
/// that holds the whole field: the angle to a corner.
fn cap_radius(field: FieldOfView) -> Option<f64> {
    let half = |side_deg: f64| (side_deg / 2.0).to_radians().tan();
    let (half_x, half_y) = (half(field.width_deg), half(field.height_deg));
    (half_x.is_finite() && half_y.is_finite() && half_x > 0.0 && half_y > 0.0)
        .then(|| half_x.hypot(half_y).atan())
}
