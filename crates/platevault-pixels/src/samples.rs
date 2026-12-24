// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! What the measurement code needs from a plane (ADR 0011): a grid of samples
//! with a validity category, and the method's parameters.
//!
//! This module has no decoder types, so it moves to the standalone
//! `subframe-metrics` crate unchanged.

use crate::measure::{
    BOX_RADIUS_MAX_PX, BOX_RADIUS_MIN_PX, BOX_SIGMA_MULTIPLE, CLIP_MAX_PASSES, CLIP_SIGMA,
    CONVERGED_RELATIVE_CHANGE, DAMPING_STEP, DETECT_CONNECTED_SIGMA, DETECT_MIN_CONNECTED,
    DETECT_PEAK_SIGMA, FWHM_PER_SIGMA, INITIAL_DAMPING, MAD_TO_SIGMA, MAX_CANDIDATES,
    MAX_CENTER_SHIFT_PX, MAX_DAMPING, MAX_FIT_ITERATIONS, MAX_HWHM_STEPS, MAX_MASKED_FRACTION,
    MIN_CURVATURE, MIN_DAMPING, MIN_PIVOT, MIN_SIGMA_PX,
};
use crate::Category;

/// How samples repeat across the grid.
///
/// `Mosaic2x2` means a 2×2 phase pattern; the phase of (x, y) is
/// `(y % 2) * 2 + x % 2`. Per-phase noise needs only this grouping, not
/// colours or offsets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Mono,
    Mosaic2x2,
}

/// The measurement was canceled; no partial result exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Canceled;

/// A row-major grid of samples, each with a validity category. Implementors
/// return a value and `Category::Valid` only for samples that statistics and
/// fits may read.
pub trait Samples {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn layout(&self) -> Layout;
    /// Whether a saturation level is known; without one no sample is
    /// categorised `Saturated` and stars carry `SaturationUnknown`.
    fn saturation_known(&self) -> bool;
    /// The value and category at a row-major index below `width * height`.
    fn value_at(&self, index: usize) -> (f64, Category);
}

/// Every constant of method `platevault.stars` version 1. `Default` holds the
/// published values, so a default run is bit-identical to the constants; the
/// algorithms read these fields only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub clip_sigma: f64,
    pub clip_max_passes: usize,
    pub mad_to_sigma: f64,
    pub detect_peak_sigma: f64,
    pub detect_connected_sigma: f64,
    pub detect_min_connected: usize,
    pub max_candidates: usize,
    pub box_sigma_multiple: f64,
    pub box_radius_min_px: u32,
    pub box_radius_max_px: u32,
    pub max_hwhm_steps: u32,
    pub max_masked_fraction: f64,
    pub max_fit_iterations: usize,
    pub initial_damping: f64,
    pub damping_step: f64,
    pub min_damping: f64,
    pub max_damping: f64,
    pub min_curvature: f64,
    pub min_pivot: f64,
    pub converged_relative_change: f64,
    pub min_sigma_px: f64,
    pub max_center_shift_px: f64,
    pub fwhm_per_sigma: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            clip_sigma: CLIP_SIGMA,
            clip_max_passes: CLIP_MAX_PASSES,
            mad_to_sigma: MAD_TO_SIGMA,
            detect_peak_sigma: DETECT_PEAK_SIGMA,
            detect_connected_sigma: DETECT_CONNECTED_SIGMA,
            detect_min_connected: DETECT_MIN_CONNECTED,
            max_candidates: MAX_CANDIDATES,
            box_sigma_multiple: BOX_SIGMA_MULTIPLE,
            box_radius_min_px: BOX_RADIUS_MIN_PX,
            box_radius_max_px: BOX_RADIUS_MAX_PX,
            max_hwhm_steps: MAX_HWHM_STEPS,
            max_masked_fraction: MAX_MASKED_FRACTION,
            max_fit_iterations: MAX_FIT_ITERATIONS,
            initial_damping: INITIAL_DAMPING,
            damping_step: DAMPING_STEP,
            min_damping: MIN_DAMPING,
            max_damping: MAX_DAMPING,
            min_curvature: MIN_CURVATURE,
            min_pivot: MIN_PIVOT,
            converged_relative_change: CONVERGED_RELATIVE_CHANGE,
            min_sigma_px: MIN_SIGMA_PX,
            max_center_shift_px: MAX_CENTER_SHIFT_PX,
            fwhm_per_sigma: FWHM_PER_SIGMA,
        }
    }
}

impl Params {
    /// The parameters as (name, value) pairs, in `PARAMETERS` order.
    #[must_use]
    pub fn entries(&self) -> [(&'static str, f64); 23] {
        [
            ("clip_sigma", self.clip_sigma),
            ("clip_max_passes", self.clip_max_passes as f64),
            ("mad_to_sigma", self.mad_to_sigma),
            ("detect_peak_sigma", self.detect_peak_sigma),
            ("detect_connected_sigma", self.detect_connected_sigma),
            ("detect_min_connected", self.detect_min_connected as f64),
            ("max_candidates", self.max_candidates as f64),
            ("box_sigma_multiple", self.box_sigma_multiple),
            ("box_radius_min_px", f64::from(self.box_radius_min_px)),
            ("box_radius_max_px", f64::from(self.box_radius_max_px)),
            ("max_hwhm_steps", f64::from(self.max_hwhm_steps)),
            ("max_masked_fraction", self.max_masked_fraction),
            ("max_fit_iterations", self.max_fit_iterations as f64),
            ("initial_damping", self.initial_damping),
            ("damping_step", self.damping_step),
            ("min_damping", self.min_damping),
            ("max_damping", self.max_damping),
            ("min_curvature", self.min_curvature),
            ("min_pivot", self.min_pivot),
            ("converged_relative_change", self.converged_relative_change),
            ("min_sigma_px", self.min_sigma_px),
            ("max_center_shift_px", self.max_center_shift_px),
            ("fwhm_per_sigma", self.fwhm_per_sigma),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::PARAMETERS;

    #[test]
    fn default_params_equal_the_published_parameter_list() {
        assert_eq!(Params::default().entries().as_slice(), PARAMETERS);
    }
}
