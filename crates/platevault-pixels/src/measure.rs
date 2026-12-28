// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The pixels side of method `platevault.stars`: maps a decoded image to the
//! `subframe-metrics` crate, which holds the algorithm and result types.
//!
//! One mono plane is measured; a multi-channel image is refused here, because
//! the crate measures one plane.

use std::sync::atomic::{AtomicBool, Ordering};

use subframe_metrics::{scratch_bytes as plane_scratch_bytes, Canceled};

pub use subframe_metrics::measure as measure_samples;
pub use subframe_metrics::{
    cutouts, FrameMeasurement, Method, PlaneUnits, Star, StarMetrics, StarReason, StarShape,
    StarState, StarWarning, METHOD, PARAMETERS, REASON_CFA_UNQUALIFIED,
    REASON_MULTICHANNEL_UNQUALIFIED, REASON_NO_FITTED_STARS, REASON_NO_VALID_SAMPLES,
};
pub use subframe_metrics::{
    BOX_RADIUS_MAX_PX, BOX_RADIUS_MIN_PX, BOX_SIGMA_MULTIPLE, CLIP_MAX_PASSES, CLIP_SIGMA,
    CONVERGED_RELATIVE_CHANGE, DAMPING_STEP, DETECT_CONNECTED_SIGMA, DETECT_MIN_CONNECTED,
    DETECT_PEAK_SIGMA, FWHM_PER_SIGMA, INITIAL_DAMPING, MAD_TO_SIGMA, MAX_CANDIDATES,
    MAX_CENTER_SHIFT_PX, MAX_DAMPING, MAX_FIT_ITERATIONS, MAX_HWHM_STEPS, MAX_MASKED_FRACTION,
    MIN_CURVATURE, MIN_DAMPING, MIN_PIVOT, MIN_SIGMA_PX,
};

use crate::{DecodedImage, Params, PixelError, PlaneKind};

/// Bytes of the f64 copy of one plane's samples that measuring an image of
/// this geometry makes; an image of several planes is refused before any
/// copy.
#[must_use]
pub const fn scratch_bytes(width: u32, height: u32, planes: u32) -> u64 {
    if planes == 1 {
        plane_scratch_bytes(width, height)
    } else {
        0
    }
}

/// The outcome of the method on one image.
#[derive(Clone, Debug, PartialEq)]
// shortcut: one value per image, built once, so the size gap costs nothing; box it if it is ever stored in bulk.
#[allow(clippy::large_enum_variant)]
pub enum Measurement {
    Measured(FrameMeasurement),
    /// The method's reason for the whole frame.
    Failed {
        reason: &'static str,
        message: String,
    },
}

fn units(image: &DecodedImage) -> PlaneUnits {
    if !image.evidence.sample_format.is_float() {
        PlaneUnits::Dn
    } else if image.evidence.bounds == Some((0.0, 1.0)) {
        PlaneUnits::Normalized
    } else {
        PlaneUnits::DataUnit
    }
}

fn check_canceled(canceled: &AtomicBool) -> Result<(), Canceled> {
    if canceled.load(Ordering::Acquire) {
        Err(Canceled)
    } else {
        Ok(())
    }
}

/// Measures `image` with method version 2. Checks `canceled` between stages
/// and returns no partial result.
///
/// # Errors
///
/// `Canceled` once `canceled` is set.
pub fn measure(image: &DecodedImage, canceled: &AtomicBool) -> Result<Measurement, PixelError> {
    check_canceled(canceled)?;
    let [plane] = image.planes.as_slice() else {
        return Ok(Measurement::Failed {
            reason: REASON_MULTICHANNEL_UNQUALIFIED,
            message: format!("{} channels; no metric is qualified per channel", image.planes.len()),
        });
    };
    let mut measurement = measure_samples(plane, &Params::default(), canceled)?;
    measurement.units = units(image);
    if matches!(plane.kind, PlaneKind::Channel { .. }) {
        // A lone channel plane keeps background and masks but no star metrics.
        measurement.star_metrics =
            StarMetrics::Unavailable { reason: REASON_MULTICHANNEL_UNQUALIFIED };
        measurement.stars.clear();
        measurement.truncated = false;
    }
    Ok(Measurement::Measured(measurement))
}
