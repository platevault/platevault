// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Plate-solver abstraction (bead astro_plan-lfi1y).
//!
//! The app reads WCS and sky rotation only from headers; unsolved frames
//! have no sky angle. This module defines the seam a solver backend plugs
//! into. It has no backend and is wired into nothing: import, grouping and
//! coverage are unchanged and stay fail-closed for unsolved frames.
//!
//! # Rotation convention
//!
//! [`SolveSolution::rotation_deg`] is the sky position angle of the image's
//! +Y (up) axis, measured from celestial North towards East, in `[0, 360)`.
//! That is the same quantity as the header-derived `sky_rotation_deg`
//! (`OBJCTROT`, see `target_recommendations`), so a solved value can be used
//! wherever that field is. It is NOT the mechanical rotator angle
//! (`ROTATANG`) used as the flat match key in grouping.

use std::path::PathBuf;
use std::time::Duration;

/// Parity (handedness) of the image relative to the sky.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    /// Standard sky orientation: North up, East left when rotation is 0.
    Normal,
    /// Mirrored image (East right when rotation is 0).
    Flipped,
}

/// One detected star in image pixel coordinates (origin top-left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetectedStar {
    /// Column, pixels.
    pub x: f64,
    /// Row, pixels.
    pub y: f64,
    /// Integrated flux, arbitrary units; larger is brighter.
    pub flux: f64,
}

/// What the solver works from.
#[derive(Debug, Clone, PartialEq)]
pub enum SolveInput {
    /// An image file the backend reads and detects stars in itself.
    ImagePath(PathBuf),
    /// Stars already detected by the caller.
    Stars(Vec<DetectedStar>),
}

/// Optional prior knowledge that narrows the search. All fields are optional.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SolveHints {
    /// Approximate field centre right ascension, degrees (J2000).
    pub ra_deg: Option<f64>,
    /// Approximate field centre declination, degrees (J2000).
    pub dec_deg: Option<f64>,
    /// Search radius around the hinted centre, degrees.
    pub search_radius_deg: Option<f64>,
    /// Lower bound of the pixel scale, arcsec per pixel.
    pub scale_min_arcsec_per_px: Option<f64>,
    /// Upper bound of the pixel scale, arcsec per pixel.
    pub scale_max_arcsec_per_px: Option<f64>,
    /// Best estimate of the pixel scale, arcsec per pixel.
    pub scale_estimate_arcsec_per_px: Option<f64>,
    /// Known parity, when the optical train is known to mirror or not.
    pub parity: Option<Parity>,
}

/// A request to plate-solve one image.
#[derive(Debug, Clone, PartialEq)]
pub struct SolveRequest {
    /// Image path or detected stars.
    pub input: SolveInput,
    /// Image width, pixels.
    pub width_px: u32,
    /// Image height, pixels.
    pub height_px: u32,
    /// Optional search hints.
    pub hints: SolveHints,
    /// Wall-clock budget; a backend returns [`SolveError::Timeout`] past it.
    pub time_budget: Duration,
}

impl SolveRequest {
    /// Reject requests no backend could act on. Backends call this first.
    ///
    /// # Errors
    /// [`SolveError::InvalidInput`] for a zero-sized image, an empty star
    /// list, non-finite or out-of-range hint values, or an inverted scale range.
    pub fn validate(&self) -> Result<(), SolveError> {
        let bad = |m: &str| Err(SolveError::InvalidInput(m.to_owned()));
        if self.width_px == 0 || self.height_px == 0 {
            return bad("image size must be non-zero");
        }
        if matches!(&self.input, SolveInput::Stars(s) if s.is_empty()) {
            return bad("star list is empty");
        }
        let h = &self.hints;
        let finite = |v: Option<f64>| v.is_none_or(f64::is_finite);
        if ![
            h.ra_deg,
            h.dec_deg,
            h.search_radius_deg,
            h.scale_min_arcsec_per_px,
            h.scale_max_arcsec_per_px,
            h.scale_estimate_arcsec_per_px,
        ]
        .into_iter()
        .all(finite)
        {
            return bad("hint values must be finite");
        }
        if h.ra_deg.is_some_and(|v| !(0.0..360.0).contains(&v)) {
            return bad("ra must be in [0, 360)");
        }
        if h.dec_deg.is_some_and(|v| !(-90.0..=90.0).contains(&v)) {
            return bad("dec must be in [-90, 90]");
        }
        if h.search_radius_deg.is_some_and(|v| v <= 0.0) {
            return bad("search radius must be positive");
        }
        if let (Some(lo), Some(hi)) = (h.scale_min_arcsec_per_px, h.scale_max_arcsec_per_px) {
            if lo > hi {
                return bad("scale lower bound exceeds upper bound");
            }
        }
        Ok(())
    }
}

/// A successful solve.
#[derive(Debug, Clone, PartialEq)]
pub struct SolveSolution {
    /// Field centre right ascension, degrees (J2000), `[0, 360)`.
    pub ra_deg: f64,
    /// Field centre declination, degrees (J2000).
    pub dec_deg: f64,
    /// Pixel scale, arcsec per pixel.
    pub pixel_scale_arcsec_per_px: f64,
    /// Sky position angle of image +Y, North through East, `[0, 360)`.
    /// Same convention as `sky_rotation_deg`; see the module docs.
    pub rotation_deg: f64,
    /// Image parity.
    pub parity: Parity,
    /// Field size (width, height) in degrees, when the backend reports it.
    pub field_size_deg: Option<(f64, f64)>,
    /// Backend name, for provenance (e.g. which solver produced the angle).
    pub solver_id: String,
    /// Number of matched stars, when reported.
    pub match_count: Option<u32>,
    /// Backend confidence in `[0, 1]`, when reported.
    pub confidence: Option<f64>,
}

/// Why a solve did not produce a solution.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SolveError {
    /// The backend is not installed or cannot be reached.
    #[error("solver unavailable: {0}")]
    Unavailable(String),
    /// The backend ran and found no match.
    #[error("no solution found")]
    NoSolution,
    /// The time budget ran out.
    #[error("solve timed out")]
    Timeout,
    /// The request was malformed; see [`SolveRequest::validate`].
    #[error("invalid solve input: {0}")]
    InvalidInput(String),
    /// Any other backend failure.
    #[error("solver backend error: {0}")]
    Backend(String),
}

/// A plate-solver backend. Object-safe: hold it as `Box<dyn Solver>` or
/// `Arc<dyn Solver>` to swap backends at runtime.
pub trait Solver: Send + Sync {
    /// Solve one image, blocking until a result or the request's time budget.
    ///
    /// # Errors
    /// See [`SolveError`].
    fn solve(&self, req: &SolveRequest) -> Result<SolveSolution, SolveError>;
}

/// Normalise a rotation in degrees into `[0, 360)`.
#[must_use]
pub fn normalize_rotation_deg(deg: f64) -> f64 {
    let r = deg.rem_euclid(360.0);
    // rem_euclid can return 360.0 for tiny negative inputs after rounding.
    if r >= 360.0 {
        0.0
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test double: echoes hinted pointing, or returns a canned error.
    struct Fake(Result<(), SolveError>);

    impl Solver for Fake {
        fn solve(&self, req: &SolveRequest) -> Result<SolveSolution, SolveError> {
            req.validate()?;
            self.0.clone()?;
            Ok(SolveSolution {
                ra_deg: req.hints.ra_deg.unwrap_or(0.0),
                dec_deg: req.hints.dec_deg.unwrap_or(0.0),
                pixel_scale_arcsec_per_px: req.hints.scale_estimate_arcsec_per_px.unwrap_or(1.0),
                rotation_deg: normalize_rotation_deg(-90.0),
                parity: req.hints.parity.unwrap_or(Parity::Normal),
                field_size_deg: None,
                solver_id: "fake".into(),
                match_count: Some(12),
                confidence: None,
            })
        }
    }

    fn request() -> SolveRequest {
        SolveRequest {
            input: SolveInput::Stars(vec![DetectedStar { x: 1.0, y: 2.0, flux: 3.0 }]),
            width_px: 4000,
            height_px: 3000,
            hints: SolveHints {
                ra_deg: Some(83.82),
                dec_deg: Some(-5.39),
                search_radius_deg: Some(2.0),
                scale_estimate_arcsec_per_px: Some(1.5),
                parity: Some(Parity::Flipped),
                ..SolveHints::default()
            },
            time_budget: Duration::from_secs(30),
        }
    }

    #[test]
    fn hinted_request_round_trips_through_dyn_solver() {
        let solver: Box<dyn Solver> = Box::new(Fake(Ok(())));
        let sol = solver.solve(&request()).expect("solves");
        assert_eq!(sol.ra_deg, 83.82);
        assert_eq!(sol.dec_deg, -5.39);
        assert_eq!(sol.pixel_scale_arcsec_per_px, 1.5);
        assert_eq!(sol.parity, Parity::Flipped);
        assert_eq!(sol.solver_id, "fake");
        assert_eq!(sol.match_count, Some(12));
    }

    #[test]
    fn backend_errors_pass_through_unchanged() {
        for e in [
            SolveError::Unavailable("not installed".into()),
            SolveError::NoSolution,
            SolveError::Timeout,
            SolveError::Backend("boom".into()),
        ] {
            assert_eq!(Fake(Err(e.clone())).solve(&request()), Err(e));
        }
    }

    #[test]
    fn invalid_requests_map_to_invalid_input() {
        let ok = Fake(Ok(()));
        let mut zero = request();
        zero.width_px = 0;
        let mut empty = request();
        empty.input = SolveInput::Stars(vec![]);
        let mut dec = request();
        dec.hints.dec_deg = Some(91.0);
        let mut nan = request();
        nan.hints.ra_deg = Some(f64::NAN);
        let mut scale = request();
        scale.hints.scale_min_arcsec_per_px = Some(3.0);
        scale.hints.scale_max_arcsec_per_px = Some(1.0);
        let mut radius = request();
        radius.hints.search_radius_deg = Some(0.0);
        for r in [zero, empty, dec, nan, scale, radius] {
            assert!(matches!(ok.solve(&r), Err(SolveError::InvalidInput(_))), "{r:?}");
        }
    }

    #[test]
    fn image_path_input_validates() {
        let mut r = request();
        r.input = SolveInput::ImagePath(PathBuf::from("frame.fits"));
        assert_eq!(r.validate(), Ok(()));
    }

    #[test]
    fn rotation_is_normalised_to_north_through_east_0_360() {
        assert_eq!(normalize_rotation_deg(-90.0), 270.0);
        assert_eq!(normalize_rotation_deg(360.0), 0.0);
        assert_eq!(normalize_rotation_deg(450.0), 90.0);
        assert_eq!(normalize_rotation_deg(12.43), 12.43);
        let sol = Fake(Ok(())).solve(&request()).expect("solves");
        assert!((0.0..360.0).contains(&sol.rotation_deg));
    }
}
