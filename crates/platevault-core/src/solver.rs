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
//! [`SolveSolution::rotation_deg`] is the sky position angle of the
//! *displayed top edge* of the image, measured from celestial North towards
//! East, in `[0, 360)`. "Displayed" means after row-order normalisation: a
//! backend reports pixels in the file's stored order, which is top-down for
//! rasters, XISF and `ROWORDER = TOP-DOWN` FITS (+y points down on screen)
//! and bottom-up for classic FITS (+y points up). A backend's raw angle of
//! the stored +y axis is therefore NOT the answer; [`orientation_from_cd`]
//! converts it once, at this boundary, for both row orders.
//!
//! The result is the same quantity as the header-derived `sky_rotation_deg`
//! (`OBJCTROT`, see `target_recommendations`), so a solved value can be used
//! wherever that field is. It is NOT the mechanical rotator angle
//! (`ROTATANG`) used as the flat match key in grouping.
//!
//! [`Parity`] is likewise relative to the displayed image: `Normal` means that
//! with the top edge at rotation 0 (North up) East is on the left.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Parity (handedness) of the displayed image relative to the sky.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    /// Standard sky orientation in the displayed image: North up, East left
    /// when rotation is 0.
    Normal,
    /// Mirrored displayed image (East right when rotation is 0).
    Flipped,
}

/// One detected star in image pixel coordinates (origin top-left, +y down,
/// that is top-down stored order).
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

/// Shared cancel flag. Clone it into the request, keep a clone, call
/// [`CancelFlag::cancel`] from the job system. Backends poll it and return
/// [`SolveError::Cancelled`]; a backend step that cannot be interrupted
/// (for example a blind index build) is only noticed once it finishes.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    /// A flag that is not cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the running solve to stop.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// True once [`CancelFlag::cancel`] was called on any clone.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl PartialEq for CancelFlag {
    /// Two flags are equal when they are clones of the same flag.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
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
    /// Cooperative cancellation, polled by the backend.
    pub cancel: Option<CancelFlag>,
    /// Never fall back to a blind search or to a header prior the caller did
    /// not pass: solve only around the hinted centre and scale. Needs
    /// `ra_deg`, `dec_deg` and a scale hint, else [`SolveRequest::validate`]
    /// rejects the request. Header priors in an `ImagePath` file are ignored.
    pub hinted_only: bool,
}

impl SolveRequest {
    /// Reject requests no backend could act on. Backends call this first.
    ///
    /// # Errors
    /// [`SolveError::InvalidInput`] for a zero-sized image, an empty star
    /// list, non-finite or out-of-range hint values, an inverted scale range,
    /// or `hinted_only` without a centre and scale hint.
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
        if self.hinted_only {
            let has_scale = h.scale_estimate_arcsec_per_px.is_some()
                || (h.scale_min_arcsec_per_px.is_some() && h.scale_max_arcsec_per_px.is_some());
            if h.ra_deg.is_none() || h.dec_deg.is_none() || !has_scale {
                return bad("hinted_only needs ra, dec and a scale hint");
            }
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
    /// Field centre right ascension, degrees (J2000), `[0, 360)`. The
    /// geometric centre `((w - 1) / 2, (h - 1) / 2)` in pixel coordinates.
    pub ra_deg: f64,
    /// Field centre declination, degrees (J2000).
    pub dec_deg: f64,
    /// Pixel scale, arcsec per pixel.
    pub pixel_scale_arcsec_per_px: f64,
    /// Sky position angle of the displayed top edge, North through East,
    /// `[0, 360)`. Same convention as `sky_rotation_deg`; see the module docs.
    pub rotation_deg: f64,
    /// Parity of the displayed image.
    pub parity: Parity,
    /// Field size (width, height) in degrees, when the backend reports it.
    pub field_size_deg: Option<(f64, f64)>,
    /// Backend name, for provenance (e.g. which solver produced the angle).
    pub solver_id: String,
    /// Number of matched stars, when reported.
    pub match_count: Option<u32>,
    /// Backend confidence in `[0, 1]`, when reported. For a backend that
    /// reports a false-match probability `p` this is `1 - p`.
    pub confidence: Option<f64>,
}

/// Why a solve did not produce a solution.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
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
    /// The request's [`CancelFlag`] was set.
    #[error("solve cancelled")]
    Cancelled,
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

/// Row order of the pixel data a backend reports coordinates in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowOrder {
    /// Row 0 is the displayed top, +y points down. Rasters, XISF, star lists
    /// and `ROWORDER = TOP-DOWN` FITS.
    TopDown,
    /// Row 0 is the displayed bottom, +y points up. Classic FITS.
    BottomUp,
}

/// Convert a backend WCS into the app's rotation and parity, once.
///
/// `cd` is the FITS CD matrix in degrees per pixel, row 1 then row 2
/// (`CD1_1`, `CD1_2` / `CD2_1`, `CD2_2`), mapping stored pixel offsets to (East, North) offsets
/// on the tangent plane (the form of `seiza::Wcs::cd`). Returns the sky
/// position angle of the displayed top edge in `[0, 360)` and the parity of
/// the displayed image.
#[must_use]
pub fn orientation_from_cd(cd: [[f64; 2]; 2], rows: RowOrder) -> (f64, Parity) {
    // Position angle (North through East) of the stored +y axis.
    let pa_y = cd[0][1].atan2(cd[1][1]).to_degrees();
    let pa_top = match rows {
        RowOrder::BottomUp => pa_y,
        RowOrder::TopDown => pa_y + 180.0,
    };
    let det = cd[0][0] * cd[1][1] - cd[0][1] * cd[1][0];
    // With +y up, a normal sky (East left, North up) has det < 0.
    // A top-down store has +y down, which flips the sign.
    let det_displayed = match rows {
        RowOrder::BottomUp => det,
        RowOrder::TopDown => -det,
    };
    let parity = if det_displayed < 0.0 { Parity::Normal } else { Parity::Flipped };
    (normalize_rotation_deg(pa_top), parity)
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
            cancel: None,
            hinted_only: false,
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
            SolveError::Cancelled,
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
        let mut no_hint = request();
        no_hint.hinted_only = true;
        no_hint.hints = SolveHints::default();
        let bad_ra = [-1.0, 360.0, 400.0].map(|ra| {
            let mut r = request();
            r.hints.ra_deg = Some(ra);
            r
        });
        for r in [zero, empty, dec, nan, scale, radius, no_hint].into_iter().chain(bad_ra) {
            assert!(matches!(ok.solve(&r), Err(SolveError::InvalidInput(_))), "{r:?}");
        }
    }

    #[test]
    fn ra_edges_are_accepted() {
        for ra in [0.0, 359.999] {
            let mut r = request();
            r.hints.ra_deg = Some(ra);
            assert_eq!(r.validate(), Ok(()), "ra {ra}");
        }
    }

    #[test]
    fn hinted_only_needs_centre_and_a_scale() {
        let mut r = request();
        r.hinted_only = true;
        assert_eq!(r.validate(), Ok(()));
        r.hints.scale_estimate_arcsec_per_px = None;
        assert!(r.validate().is_err());
        r.hints.scale_min_arcsec_per_px = Some(1.0);
        r.hints.scale_max_arcsec_per_px = Some(2.0);
        assert_eq!(r.validate(), Ok(()));
    }

    #[test]
    fn cancel_flag_is_shared_between_clones() {
        let a = CancelFlag::new();
        let b = a.clone();
        assert!(!b.is_cancelled());
        a.cancel();
        assert!(b.is_cancelled());
        assert_eq!(a, b);
        assert_ne!(a, CancelFlag::new());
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

    /// Golden values derived by hand, one per row order. CD columns are the
    /// (East, North) offsets of stored +x and +y.
    #[test]
    fn orientation_golden_values() {
        let s = 0.001;
        // Top-down, North up, East left: +x is West, +y (down) is South.
        let (rot, par) = orientation_from_cd([[-s, 0.0], [0.0, -s]], RowOrder::TopDown);
        assert!(rot.abs() < 1e-9, "{rot}");
        assert_eq!(par, Parity::Normal);
        // Bottom-up, North up, East left: +x is West, +y (up) is North.
        let (rot, par) = orientation_from_cd([[-s, 0.0], [0.0, s]], RowOrder::BottomUp);
        assert!(rot.abs() < 1e-9, "{rot}");
        assert_eq!(par, Parity::Normal);
        // The same matrix read as top-down: the top edge points South, mirrored.
        let (rot, par) = orientation_from_cd([[-s, 0.0], [0.0, s]], RowOrder::TopDown);
        assert!((rot - 180.0).abs() < 1e-9, "{rot}");
        assert_eq!(par, Parity::Flipped);
        // Top-down, top edge toward East (PA 90): +x (right) is North, +y
        // (down) is West. Rotating a normal view 90 deg clockwise does this.
        let (rot, par) = orientation_from_cd([[0.0, -s], [s, 0.0]], RowOrder::TopDown);
        assert!((rot - 90.0).abs() < 1e-9, "{rot}");
        assert_eq!(par, Parity::Normal);
    }

    /// CD matrix for a displayed orientation, built from sky basis vectors
    /// and not from `orientation_from_cd`, so it checks it independently.
    fn cd_for(pa_top_deg: f64, normal: bool, rows: RowOrder) -> [[f64; 2]; 2] {
        let s = 0.001;
        let t = pa_top_deg.to_radians();
        // Sky (East, North) direction of the displayed up axis.
        let up = (t.sin(), t.cos());
        // Displayed right: up turned 90 degrees counter-clockwise on the sky
        // when East is on the left (normal), clockwise when mirrored.
        let right = if normal { (-up.1, up.0) } else { (up.1, -up.0) };
        // Stored +y is displayed up (bottom-up) or down (top-down).
        let y = match rows {
            RowOrder::BottomUp => up,
            RowOrder::TopDown => (-up.0, -up.1),
        };
        [[right.0 * s, y.0 * s], [right.1 * s, y.1 * s]]
    }

    #[test]
    fn orientation_round_trips_both_row_orders_and_parities() {
        for rows in [RowOrder::TopDown, RowOrder::BottomUp] {
            for normal in [true, false] {
                for pa in [0.0, 30.0, 90.0, 150.0, 180.0, 240.0, 359.0] {
                    let (rot, par) = orientation_from_cd(cd_for(pa, normal, rows), rows);
                    let d = (rot - pa).rem_euclid(360.0);
                    assert!(
                        d < 1e-9 || 360.0 - d < 1e-9,
                        "{rows:?} normal={normal} pa={pa} got {rot}"
                    );
                    let want = if normal { Parity::Normal } else { Parity::Flipped };
                    assert_eq!(par, want, "{rows:?} pa={pa}");
                    assert!((0.0..360.0).contains(&rot));
                }
            }
        }
    }
}
