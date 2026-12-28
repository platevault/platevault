// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Method `platevault.stars` version 2 (R7-R11).
//!
//! One mono plane, single-threaded and deterministic: clipped background,
//! high-frequency noise from pair differences, 3×3 local-maximum detection, an elliptical Gaussian fit per star
//! and a measured half-flux radius. A CFA mosaic records background, noise
//! and masks only. Every constant is listed in [`PARAMETERS`]; any change
//! increments the version.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::psf::{Gaussian, Shape};
use crate::snr::{whole_image_snr, WholeImageSnr};
use crate::stars::{detect, measure_star};
use crate::stats::mask_counts;
use crate::stats::{clipped_median, median, pair_noise, valid_values, Background};
use crate::{
    Canceled, Category, Layout, MaskCounts, Params, Samples, BOX_RADIUS_MAX_PX, BOX_RADIUS_MIN_PX,
    BOX_SIGMA_MULTIPLE, CLIP_MAX_PASSES, CLIP_SIGMA, CONVERGED_RELATIVE_CHANGE, DAMPING_STEP,
    DETECT_CONNECTED_SIGMA, DETECT_MIN_CONNECTED, DETECT_PEAK_SIGMA, FWHM_PER_SIGMA,
    INITIAL_DAMPING, MAD_TO_SIGMA, MAX_CANDIDATES, MAX_CENTER_SHIFT_PX, MAX_DAMPING,
    MAX_FIT_ITERATIONS, MAX_HWHM_STEPS, MAX_MASKED_FRACTION, MIN_CURVATURE, MIN_DAMPING, MIN_PIVOT,
    MIN_SIGMA_PX,
};

/// A measurement method and version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Method {
    /// Method name.
    pub name: &'static str,
    /// Method version; any numeric change raises it.
    pub version: u32,
}

/// The method this crate implements.
pub const METHOD: Method = Method { name: "platevault.stars", version: 2 };

/// Every constant of the method, by name, in [`Params::entries`] order.
pub const PARAMETERS: &[(&str, f64)] = &[
    ("clip_sigma", CLIP_SIGMA),
    ("clip_max_passes", CLIP_MAX_PASSES as f64),
    ("mad_to_sigma", MAD_TO_SIGMA),
    ("detect_peak_sigma", DETECT_PEAK_SIGMA),
    ("detect_connected_sigma", DETECT_CONNECTED_SIGMA),
    ("detect_min_connected", DETECT_MIN_CONNECTED as f64),
    ("max_candidates", MAX_CANDIDATES as f64),
    ("box_sigma_multiple", BOX_SIGMA_MULTIPLE),
    ("box_radius_min_px", BOX_RADIUS_MIN_PX as f64),
    ("box_radius_max_px", BOX_RADIUS_MAX_PX as f64),
    ("max_hwhm_steps", MAX_HWHM_STEPS as f64),
    ("max_masked_fraction", MAX_MASKED_FRACTION),
    ("max_fit_iterations", MAX_FIT_ITERATIONS as f64),
    ("initial_damping", INITIAL_DAMPING),
    ("damping_step", DAMPING_STEP),
    ("min_damping", MIN_DAMPING),
    ("max_damping", MAX_DAMPING),
    ("min_curvature", MIN_CURVATURE),
    ("min_pivot", MIN_PIVOT),
    ("converged_relative_change", CONVERGED_RELATIVE_CHANGE),
    ("min_sigma_px", MIN_SIGMA_PX),
    ("max_center_shift_px", MAX_CENTER_SHIFT_PX),
    ("fwhm_per_sigma", FWHM_PER_SIGMA),
];

/// Reason code `no_fitted_stars`.
pub const REASON_NO_FITTED_STARS: &str = "no_fitted_stars";
/// Reason code `cfa_star_metrics_unqualified`.
pub const REASON_CFA_UNQUALIFIED: &str = "cfa_star_metrics_unqualified";
/// Reason code `multichannel_unqualified`; set by callers that refuse several planes.
pub const REASON_MULTICHANNEL_UNQUALIFIED: &str = "multichannel_unqualified";
/// Reason code `no_valid_samples`.
pub const REASON_NO_VALID_SAMPLES: &str = "no_valid_samples";
/// Reason code `noise_not_measurable`: the plane is constant or noiseless at
/// its resolution, so there is no noise to estimate (PIX-FR-19).
pub const REASON_NOISE_NOT_MEASURABLE: &str = "noise_not_measurable";

pub fn check_canceled(canceled: &AtomicBool) -> Result<(), Canceled> {
    if canceled.load(Ordering::Acquire) {
        Err(Canceled)
    } else {
        Ok(())
    }
}

/// Bytes of the f64 copy of one plane's samples that measuring a plane of
/// this geometry makes. A caller that refuses several planes counts 0 for them.
#[must_use]
pub const fn scratch_bytes(width: u32, height: u32) -> u64 {
    width as u64 * height as u64 * size_of::<f64>() as u64
}

/// Units of plane values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaneUnits {
    /// Integer data.
    Dn,
    /// Float data with recorded bounds [0, 1].
    Normalized,
    /// Float data without recorded [0, 1] bounds.
    DataUnit,
}

/// Whether a star was fitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum StarState {
    /// The Gaussian fit converged and passed its checks.
    Fitted,
    /// The fit ran and was rejected; see [`StarReason`].
    Failed,
    /// No fit was attempted.
    NotFitted,
}

/// Why a star was not fitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum StarReason {
    /// The star box holds a saturated sample.
    Saturated,
    /// More than `max_masked_fraction` of the box is masked.
    TooManyMaskedSamples,
    /// The fit did not converge.
    NoConvergence,
    /// The fitted sigma is outside its limits.
    SigmaOutOfRange,
    /// The fitted centre moved more than `max_center_shift_px`.
    CenterMoved,
    /// The box touches the frame edge.
    NearEdge,
}

/// A caveat on a measured star.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum StarWarning {
    /// The box holds a saturated sample.
    Saturated,
    /// Masked samples in the box were left out of the fit.
    MaskedSamplesExcluded,
    /// The box touches the frame edge.
    NearEdge,
    /// Another candidate lies inside the box.
    Blended,
    /// The saturation level is unknown, so saturation was not checked.
    SaturationUnknown,
}

/// A fitted elliptical Gaussian's shape and measured HFR, in pixels and
/// degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StarShape {
    /// Major-axis FWHM, pixels.
    pub fwhm_major: f64,
    /// Minor-axis FWHM, pixels.
    pub fwhm_minor: f64,
    /// Geometric mean of the major and minor FWHM.
    pub fwhm: f64,
    /// Eccentricity of the fitted ellipse.
    pub eccentricity: f64,
    /// Major axis from +x toward +y in storage coordinates, `[0, 180)`.
    pub position_angle_deg: f64,
    /// Half-flux radius, pixels.
    pub hfr: f64,
}

/// One detected star in 0-based storage pixels. For a fitted star `peak` and
/// `local_background` are the fitted amplitude and constant; otherwise they
/// come from valid box samples only.
#[derive(Clone, Debug, PartialEq)]
pub struct Star {
    /// Index among the detected stars.
    pub index: u32,
    /// Centre x, storage pixels.
    pub x: f64,
    /// Centre y, storage pixels.
    pub y: f64,
    /// Fit state.
    pub state: StarState,
    /// Why the star was not fitted.
    pub reasons: Vec<StarReason>,
    /// Caveats on the measurement.
    pub warnings: Vec<StarWarning>,
    /// Peak amplitude.
    pub peak: f64,
    /// Total flux above the local background.
    pub flux: f64,
    /// Local background level.
    pub local_background: f64,
    /// Half-width of the star box, pixels.
    pub box_radius: u32,
    /// Fitted shape, if any.
    pub shape: Option<StarShape>,
}

/// Frame star metrics, or why there are none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StarMetrics {
    /// Stars were detected.
    Measured {
        /// Detected stars.
        star_count: u64,
        /// Stars with a fit.
        fitted_star_count: u64,
        /// Median FWHM of fitted stars.
        fwhm_median: Option<f64>,
        /// Median eccentricity of fitted stars.
        eccentricity_median: Option<f64>,
        /// Median half-flux radius of fitted stars.
        hfr_median: Option<f64>,
    },
    /// No star metrics, with the reason code.
    Unavailable {
        /// One of the `REASON_*` codes.
        reason: &'static str,
    },
}

/// The measurement of one plane.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameMeasurement {
    /// Index of the measured plane.
    pub plane: u32,
    /// Units of the plane values.
    pub units: PlaneUnits,
    /// Clipped background median.
    pub background_median: Option<f64>,
    /// High-frequency noise, sigma, from neighbour differences (PIX-FR-19);
    /// `None` for a constant, noiseless or fully masked plane.
    pub background_noise: Option<f64>,
    /// Noise of each phase `(y % 2) * 2 + x % 2` of a 2x2 mosaic; the frame
    /// noise is their median. `None` for a mono plane.
    pub phase_noise: Option<[f64; 4]>,
    /// Whole-image SNR and its parts (PIX-FR-20); `None` for a plane with no
    /// valid sample, no noise, or a side under 16 samples.
    pub whole_image_snr: Option<WholeImageSnr>,
    /// Counts of masked samples.
    pub masks: MaskCounts,
    /// Frame star metrics.
    pub star_metrics: StarMetrics,
    /// Detected stars.
    pub stars: Vec<Star>,
    /// More than `MAX_CANDIDATES` candidates were found.
    pub truncated: bool,
}

impl FrameMeasurement {
    /// Why the star medians are null although stars were measured.
    #[must_use]
    pub const fn no_fitted_reason(&self) -> Option<&'static str> {
        match self.star_metrics {
            StarMetrics::Measured { fitted_star_count: 0, .. } => Some(REASON_NO_FITTED_STARS),
            _ => None,
        }
    }

    /// Why background and noise are null.
    #[must_use]
    pub const fn background_reason(&self) -> Option<&'static str> {
        if self.background_median.is_none() {
            Some(REASON_NO_VALID_SAMPLES)
        } else {
            None
        }
    }

    /// Why noise is null: no valid samples, or a plane without noise.
    #[must_use]
    pub const fn noise_reason(&self) -> Option<&'static str> {
        if self.background_noise.is_some() {
            None
        } else if self.background_median.is_none() {
            Some(REASON_NO_VALID_SAMPLES)
        } else {
            Some(REASON_NOISE_NOT_MEASURABLE)
        }
    }
}

/// Measures one grid of samples with `params`. Checks `canceled` between
/// stages and returns no partial result. `plane` is 0 and `units` is
/// `DataUnit`; a caller that knows the image overwrites both.
///
/// # Errors
///
/// `Canceled` once `canceled` is set.
pub fn measure<S: Samples>(
    plane: &S,
    params: &Params,
    canceled: &AtomicBool,
) -> Result<FrameMeasurement, Canceled> {
    check_canceled(canceled)?;
    let masks = mask_counts(plane);
    check_canceled(canceled)?;
    let level = clipped_median(valid_values(plane), params);
    check_canceled(canceled)?;
    let noise = level.and_then(|_| pair_noise(plane, params));
    check_canceled(canceled)?;
    let whole_image_snr = whole_image_snr(plane, canceled)?;
    // Detection treats a plane without a noise estimate as noiseless.
    let background =
        level.map(|median| Background { median, noise: noise.map_or(0.0, |noise| noise.frame) });
    let mut measurement = FrameMeasurement {
        plane: 0,
        units: PlaneUnits::DataUnit,
        background_median: background.map(|background| background.median),
        background_noise: noise.map(|noise| noise.frame),
        phase_noise: noise.and_then(|noise| noise.phases),
        whole_image_snr,
        masks,
        star_metrics: StarMetrics::Unavailable { reason: REASON_NO_VALID_SAMPLES },
        stars: Vec::new(),
        truncated: false,
    };
    match (plane.layout(), background) {
        (Layout::Mosaic2x2, _) => {
            measurement.star_metrics = StarMetrics::Unavailable { reason: REASON_CFA_UNQUALIFIED };
        }
        (Layout::Mono, None) => {}
        (Layout::Mono, Some(background)) => {
            let (candidates, truncated) = detect(plane, background, params, canceled)?;
            let mut stars = Vec::with_capacity(candidates.len());
            for (index, candidate) in candidates.iter().enumerate() {
                if index % 64 == 0 {
                    check_canceled(canceled)?;
                }
                stars.push(measure_star(
                    plane,
                    index as u32,
                    *candidate,
                    &candidates,
                    background,
                    params,
                ));
            }
            let shapes: Vec<StarShape> = stars.iter().filter_map(|star| star.shape).collect();
            let medians = |value: fn(&StarShape) -> f64| {
                median(&shapes.iter().map(value).collect::<Vec<_>>())
            };
            measurement.star_metrics = StarMetrics::Measured {
                star_count: stars.len() as u64,
                fitted_star_count: shapes.len() as u64,
                fwhm_median: medians(|shape| shape.fwhm),
                eccentricity_median: medians(|shape| shape.eccentricity),
                hfr_median: medians(|shape| shape.hfr),
            };
            measurement.stars = stars;
            measurement.truncated = truncated;
        }
    }
    check_canceled(canceled)?;
    Ok(measurement)
}

/// Observed, fitted and residual arrays of a star's box, row-major. Masked
/// samples keep their value in `observed` and have a NaN residual.
#[derive(Clone, Debug, PartialEq)]
pub struct Cutouts {
    /// Left column of the box.
    pub x: u32,
    /// Top row of the box.
    pub y: u32,
    /// Box width.
    pub width: u32,
    /// Box height.
    pub height: u32,
    /// Observed values.
    pub observed: Vec<f64>,
    /// Fitted model values.
    pub fitted: Option<Vec<f64>>,
    /// Observed minus fitted.
    pub residual: Option<Vec<f64>>,
}

/// The cutouts of `star` on `plane`: observed only for a star without a fit.
#[must_use]
pub fn cutouts<S: Samples>(plane: &S, star: &Star) -> Cutouts {
    let radius = i64::from(star.box_radius);
    let clamp = |center: f64, size: u32| {
        let center = center.round() as i64;
        let low = (center - radius).clamp(0, i64::from(size) - 1) as u32;
        let high = (center + radius).clamp(0, i64::from(size) - 1) as u32;
        (low, high)
    };
    let (x0, x1) = clamp(star.x, plane.width());
    let (y0, y1) = clamp(star.y, plane.height());
    let model = star.shape.map(|shape| {
        Gaussian::from_shape(
            star.peak,
            star.x,
            star.y,
            Shape {
                sigma_major: shape.fwhm_major / FWHM_PER_SIGMA,
                sigma_minor: shape.fwhm_minor / FWHM_PER_SIGMA,
                angle_deg: shape.position_angle_deg,
            },
            star.local_background,
        )
    });
    let mut observed = Vec::new();
    let mut fitted = Vec::new();
    let mut residual = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (value, category) =
                plane.value_at(y as usize * plane.width() as usize + x as usize);
            observed.push(value);
            if let Some(model) = &model {
                let expected = model.evaluate(f64::from(x), f64::from(y));
                fitted.push(expected);
                residual.push(if category == Category::Valid {
                    value - expected
                } else {
                    f64::NAN
                });
            }
        }
    }
    Cutouts {
        x: x0,
        y: y0,
        width: x1 - x0 + 1,
        height: y1 - y0 + 1,
        observed,
        fitted: model.map(|_| fitted),
        residual: model.map(|_| residual),
    }
}
