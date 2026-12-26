// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! What the measurement code needs from a plane: a grid of samples with a
//! validity category, and the method's parameters.

/// The validity category of one sample (R6). Masked samples are never
/// replaced; statistics and fits read `Valid` samples only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Category {
    /// A sample statistics and fits may read.
    Valid,
    /// Not a number.
    Nan,
    /// Positive infinity.
    PosInf,
    /// Negative infinity.
    NegInf,
    /// Equal to the integer blank value.
    Blank,
    /// At or above the saturation level.
    Saturated,
}

impl Category {
    /// The display mask code: 0 for a valid sample, 1 to 5 for the masked
    /// categories in declaration order.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Valid => 0,
            Self::Nan => 1,
            Self::PosInf => 2,
            Self::NegInf => 3,
            Self::Blank => 4,
            Self::Saturated => 5,
        }
    }
}

/// Counts of masked samples per category.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MaskCounts {
    /// Samples that are NaN.
    pub nan: u64,
    /// Samples that are positive infinity.
    pub pos_inf: u64,
    /// Samples that are negative infinity.
    pub neg_inf: u64,
    /// Samples equal to the blank value.
    pub blank: u64,
    /// Samples at or above the saturation level.
    pub saturated: u64,
}

impl MaskCounts {
    /// Counts one sample of `category`.
    pub fn add(&mut self, category: Category) {
        match category {
            Category::Valid => {}
            Category::Nan => self.nan += 1,
            Category::PosInf => self.pos_inf += 1,
            Category::NegInf => self.neg_inf += 1,
            Category::Blank => self.blank += 1,
            Category::Saturated => self.saturated += 1,
        }
    }

    /// Total masked samples.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.nan + self.pos_inf + self.neg_inf + self.blank + self.saturated
    }
}

/// Default of `Params::clip_sigma`: Clipping threshold, in noise sigmas.
pub const CLIP_SIGMA: f64 = 3.0;
/// Default of `Params::clip_max_passes`: Most clipping passes.
pub const CLIP_MAX_PASSES: usize = 10;
/// Default of `Params::mad_to_sigma`: Scale from a median absolute deviation to a sigma.
pub const MAD_TO_SIGMA: f64 = 1.4826;
/// Default of `Params::detect_peak_sigma`: Peak threshold above the background, in sigmas.
pub const DETECT_PEAK_SIGMA: f64 = 5.0;
/// Default of `Params::detect_connected_sigma`: Connected-area threshold above the background, in sigmas.
pub const DETECT_CONNECTED_SIGMA: f64 = 3.0;
/// Default of `Params::detect_min_connected`: Fewest connected samples above the area threshold.
pub const DETECT_MIN_CONNECTED: usize = 5;
/// Default of `Params::max_candidates`: Most star candidates kept.
pub const MAX_CANDIDATES: usize = 2000;
/// Default of `Params::box_sigma_multiple`: Fit box half-width, in star sigmas.
pub const BOX_SIGMA_MULTIPLE: f64 = 3.0;
/// Default of `Params::box_radius_min_px`: Smallest fit box radius, in pixels.
pub const BOX_RADIUS_MIN_PX: u32 = 4;
/// Default of `Params::box_radius_max_px`: Largest fit box radius, in pixels.
pub const BOX_RADIUS_MAX_PX: u32 = 15;
/// Longest half-width walk from a peak, in steps.
pub const MAX_HWHM_STEPS: u32 = 64;
/// Default of `Params::max_masked_fraction`: Largest masked fraction of a fit box.
pub const MAX_MASKED_FRACTION: f64 = 0.10;
/// Default of `Params::max_fit_iterations`: Most fit iterations.
pub const MAX_FIT_ITERATIONS: usize = 50;
/// Levenberg-Marquardt damping at the start of a fit.
pub const INITIAL_DAMPING: f64 = 1e-3;
/// Damping divides by this after an accepted step and multiplies by it after
/// a rejected one.
pub const DAMPING_STEP: f64 = 10.0;
/// Default of `Params::min_damping`: Smallest damping.
pub const MIN_DAMPING: f64 = 1e-12;
/// A fit whose damping passes this cannot reduce chi-square further.
pub const MAX_DAMPING: f64 = 1e12;
/// Floor of the normal-matrix diagonal the damping scales.
pub const MIN_CURVATURE: f64 = 1e-12;
/// Smallest pivot the step solver accepts.
pub const MIN_PIVOT: f64 = 1e-300;
/// A fit converges when an accepted step changes chi-square by less than
/// this, relative.
pub const CONVERGED_RELATIVE_CHANGE: f64 = 1e-10;
/// Default of `Params::min_sigma_px`: Smallest accepted star sigma, in pixels.
pub const MIN_SIGMA_PX: f64 = 0.3;
/// Default of `Params::max_center_shift_px`: Largest accepted shift of the fitted center, in pixels.
pub const MAX_CENTER_SHIFT_PX: f64 = 1.5;
/// `2 sqrt(2 ln 2)`.
pub const FWHM_PER_SIGMA: f64 = 2.354_820_045_030_949;

/// How samples repeat across the grid.
///
/// `Mosaic2x2` means a 2×2 phase pattern; the phase of (x, y) is
/// `(y % 2) * 2 + x % 2`. Per-phase noise needs only this grouping, not
/// colours or offsets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// One plane of samples.
    Mono,
    /// A 2×2 repeating pattern, such as a colour filter array.
    Mosaic2x2,
}

/// The measurement was canceled; no partial result exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Canceled;

/// A row-major grid of samples, each with a validity category. Implementors
/// return a value and `Category::Valid` only for samples that statistics and
/// fits may read.
pub trait Samples {
    /// Samples per row.
    fn width(&self) -> u32;
    /// Rows.
    fn height(&self) -> u32;
    /// How samples repeat across the grid.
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
    /// Clipping threshold, in noise sigmas.
    pub clip_sigma: f64,
    /// Most clipping passes.
    pub clip_max_passes: usize,
    /// Scale from a median absolute deviation to a sigma.
    pub mad_to_sigma: f64,
    /// Peak threshold above the background, in sigmas.
    pub detect_peak_sigma: f64,
    /// Connected-area threshold above the background, in sigmas.
    pub detect_connected_sigma: f64,
    /// Fewest connected samples above the area threshold.
    pub detect_min_connected: usize,
    /// Most star candidates kept.
    pub max_candidates: usize,
    /// Fit box half-width, in star sigmas.
    pub box_sigma_multiple: f64,
    /// Smallest fit box radius, in pixels.
    pub box_radius_min_px: u32,
    /// Largest fit box radius, in pixels.
    pub box_radius_max_px: u32,
    /// Longest half-width walk from a peak, in steps.
    pub max_hwhm_steps: u32,
    /// Largest masked fraction of a fit box.
    pub max_masked_fraction: f64,
    /// Most fit iterations.
    pub max_fit_iterations: usize,
    /// Levenberg-Marquardt damping at the start of a fit.
    pub initial_damping: f64,
    /// Factor the damping changes by after each step.
    pub damping_step: f64,
    /// Smallest damping.
    pub min_damping: f64,
    /// A fit whose damping passes this cannot reduce chi-square further.
    pub max_damping: f64,
    /// Floor of the normal-matrix diagonal the damping scales.
    pub min_curvature: f64,
    /// Smallest pivot the step solver accepts.
    pub min_pivot: f64,
    /// Relative chi-square change below which a fit converges.
    pub converged_relative_change: f64,
    /// Smallest accepted star sigma, in pixels.
    pub min_sigma_px: f64,
    /// Largest accepted shift of the fitted center, in pixels.
    pub max_center_shift_px: f64,
    /// `2 sqrt(2 ln 2)`: FWHM per sigma.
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
