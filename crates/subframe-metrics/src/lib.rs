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
//! Star detection and the full-frame measurement join this crate in later
//! releases. Until then `stats`, `psf` and `hfr` are the building blocks they
//! use.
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

pub mod hfr;
pub mod psf;
mod samples;
pub mod stats;

pub use samples::*;
