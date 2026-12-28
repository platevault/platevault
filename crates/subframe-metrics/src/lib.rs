// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Frame measurement over a grid of samples: clipped background and noise,
//! robust order statistics, elliptical Gaussian PSF fitting and a measured
//! half-flux radius.
//!
//! The caller supplies samples through [`Samples`]; the crate reads no files
//! and has no dependencies. Every constant of the method is a field of
//! [`Params`], whose `Default` holds the published values.
//!
//! [`measure`] runs the method on one plane and returns a
//! [`FrameMeasurement`]; [`cutouts`] returns the observed, fitted and
//! residual arrays of one star's box.
//!
//! Outside tests the crate denies `unwrap`, `expect` and slice indexing, except
//! in the fixed-size solver in `psf`. A degenerate plane (empty, one pixel, all
//! NaN, all masked, zero width) gives `None` or an empty result.

#![deny(missing_docs)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing))]
// Sample and coordinate conversions are bounded by validated plane dimensions
// (at most u32 per side), so the numeric casts these lints flag are deliberate.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_lossless
)]

#[cfg(feature = "fixtures")]
pub mod fixtures;
mod hfr;
mod measure;
mod psf;
mod samples;
mod snr;
mod stars;
pub mod stats;
mod tile;

pub use measure::{
    cutouts, measure, scratch_bytes, Cutouts, FrameMeasurement, Method, PlaneUnits, Star,
    StarMetrics, StarReason, StarShape, StarState, StarWarning, METHOD, PARAMETERS,
    REASON_CFA_UNQUALIFIED, REASON_MULTICHANNEL_UNQUALIFIED, REASON_NOISE_NOT_MEASURABLE,
    REASON_NO_FITTED_STARS, REASON_NO_VALID_SAMPLES,
};
pub use samples::*;
pub use snr::{whole_image_snr, SnrInvalid, WholeImageSnr};
pub use tile::{tile_summary, TileSummary, Zone, MIN_ZONE_STARS};
