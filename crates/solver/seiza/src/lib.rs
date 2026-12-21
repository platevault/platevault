// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Hinted-only plate-solver backend on seiza (bead astro_plan-lfi1y.1).
//!
//! Implements [`platevault_core::solver::Solver`]. It solves only around a
//! caller-supplied centre and scale (`hinted_only` is required) and never
//! builds a blind index. Seiza's header priors are ignored: the caller's
//! hints are the only prior. Grouping stays fail-closed for unsolved frames.
//!
//! The raw seiza WCS is converted to the app's rotation and parity once,
//! in [`convert`], through `platevault_core::solver::orientation_from_cd`.

mod catalog;
mod service;

use std::path::{Path, PathBuf};
use std::time::Duration;

use platevault_core::solver::{
    orientation_from_cd, CancelFlag, DetectedStar, RowOrder, SolveError, SolveInput, SolveRequest,
    SolveSolution, Solver,
};
use seiza::catalog::TileCatalog;
use seiza::image_solve::{detect_on_stretch, refine_on_linear_samples};
use seiza::solve::{solve_with_limits, SolveHint};
use seiza::{image_center, CancelSignal, DetectConfig, SolveLimits, Wcs};

pub use catalog::{
    ensure_catalog, CatalogError, Progress, Source, TYCHO2_LITE_FILE, TYCHO2_LITE_SHA256,
    TYCHO2_LITE_URL,
};
pub use service::{Service, Status};

/// Provenance id stored with a solution.
pub const SOLVER_ID: &str = "seiza-0.73.0";

/// Default search radius when the request gives none, degrees.
const DEFAULT_RADIUS_DEG: f64 = 2.0;
/// Relative scale tolerance around a scale estimate.
const SCALE_TOLERANCE: f64 = 0.25;
/// Stars handed to the solver per frame.
const MAX_STARS: usize = 600;

/// The seiza backend, holding an open (memory-mapped) star catalogue.
pub struct SeizaSolver {
    catalog: TileCatalog,
}

impl SeizaSolver {
    /// Open a star catalogue file such as `stars-lite-tycho2.bin`.
    ///
    /// # Errors
    /// [`SolveError::Unavailable`] when the file is missing or unreadable.
    pub fn open(star_catalog: &Path) -> Result<Self, SolveError> {
        let catalog = TileCatalog::open(star_catalog)
            .map_err(|e| SolveError::Unavailable(format!("{}: {e}", star_catalog.display())))?;
        Ok(Self { catalog })
    }
}

impl Solver for SeizaSolver {
    fn solve(&self, req: &SolveRequest) -> Result<SolveSolution, SolveError> {
        req.validate()?;
        if !req.hinted_only {
            return Err(SolveError::InvalidInput(
                "the seiza backend solves hinted only; set hinted_only".into(),
            ));
        }
        if req.cancel.as_ref().is_some_and(CancelFlag::is_cancelled) {
            return Err(SolveError::Cancelled);
        }
        let limits = limits_for(req);
        let (stars, dims, rows, retry) = load_stars(req)?;
        let hint = hint_for(req);
        let mut last = SolveError::NoSolution;
        for candidate in std::iter::once(&stars).chain(retry.as_ref()) {
            if candidate.len() < 4 {
                // Seiza needs at least 4 stars; skip the search it would fail.
                continue;
            }
            match solve_with_limits(candidate, &self.catalog, &hint, dims, &limits) {
                Ok(s) => {
                    return Ok(convert(
                        &s.wcs,
                        dims,
                        rows,
                        s.matched_stars,
                        s.false_match_probability,
                    ))
                }
                Err(e) => match map_error(&e) {
                    e @ (SolveError::Timeout | SolveError::Cancelled) => return Err(e),
                    e => last = e,
                },
            }
        }
        Err(last)
    }
}

fn limits_for(req: &SolveRequest) -> SolveLimits {
    let mut limits = SolveLimits::within(req.time_budget);
    if let Some(flag) = req.cancel.clone() {
        limits = limits.with_cancel(CancelSignal::new(move || flag.is_cancelled()));
    }
    limits
}

/// Centre and scale come from the request only (validated by the caller).
fn hint_for(req: &SolveRequest) -> SolveHint {
    let h = &req.hints;
    let (scale, tolerance) = match (
        h.scale_estimate_arcsec_per_px,
        h.scale_min_arcsec_per_px,
        h.scale_max_arcsec_per_px,
    ) {
        (Some(s), _, _) => (s, SCALE_TOLERANCE),
        (None, Some(lo), Some(hi)) => {
            let mid = f64::midpoint(lo, hi);
            (mid, ((hi - lo) / 2.0 / mid).max(0.01))
        }
        // validate() guarantees a scale hint under hinted_only.
        _ => (1.0, SCALE_TOLERANCE),
    };
    SolveHint {
        center: (h.ra_deg.unwrap_or(0.0), h.dec_deg.unwrap_or(0.0)),
        radius_deg: h.search_radius_deg.unwrap_or(DEFAULT_RADIUS_DEG),
        scale_arcsec_px: scale,
        scale_tolerance: tolerance,
        sip_order: 0,
    }
}

type Loaded = (Vec<seiza::DetectedStar>, (u32, u32), RowOrder, Option<Vec<seiza::DetectedStar>>);

/// Stars sorted brightest first, image size, row order, optional second
/// detection (linear refinement) to retry with.
fn load_stars(req: &SolveRequest) -> Result<Loaded, SolveError> {
    let cfg = DetectConfig { max_stars: MAX_STARS, ..Default::default() };
    match &req.input {
        SolveInput::Stars(stars) => {
            let mut v: Vec<seiza::DetectedStar> = stars.iter().map(to_seiza_star).collect();
            v.sort_by(|a, b| b.flux.total_cmp(&a.flux));
            Ok((v, (req.width_px, req.height_px), RowOrder::TopDown, None))
        }
        SolveInput::ImagePath(path) => {
            let (stars, dims, rows, retry) = if is_astronomy(path) {
                let read = seiza_image_io::read_astronomy(path)
                    .map_err(|e| SolveError::InvalidInput(e.to_string()))?;
                let image = read.image;
                let too_big = || SolveError::InvalidInput("image dimensions exceed u32".into());
                let dims = (
                    u32::try_from(image.width).map_err(|_| too_big())?,
                    u32::try_from(image.height).map_err(|_| too_big())?,
                );
                let first = detect_on_stretch(&image, &cfg);
                let second = refine_on_linear_samples(
                    &image,
                    seiza::detect_stars_luma_f32(&image.to_luma_f32(), dims.0, dims.1, &cfg),
                );
                (first, dims, row_order_of(path), Some(second))
            } else {
                let img = seiza_image_io::open_raster(path)
                    .map_err(|e| SolveError::InvalidInput(e.to_string()))?
                    .pixels;
                let dims = (img.width(), img.height());
                (seiza::detect_stars(&img, &cfg), dims, RowOrder::TopDown, None)
            };
            Ok((stars, dims, rows, retry))
        }
    }
}

fn to_seiza_star(s: &DetectedStar) -> seiza::DetectedStar {
    seiza::DetectedStar { x: s.x, y: s.y, flux: s.flux, peak: 0.0, area: 0 }
}

fn is_astronomy(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some("fit" | "fits" | "fts" | "xisf")
    )
}

/// Row order of a FITS or XISF file. XISF is always top-down. FITS is
/// bottom-up unless the header says `ROWORDER = TOP-DOWN`.
fn row_order_of(path: &Path) -> RowOrder {
    let is_xisf =
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xisf"));
    if is_xisf || fits_roworder_is_top_down(path) {
        RowOrder::TopDown
    } else {
        RowOrder::BottomUp
    }
}

/// Scan the primary FITS header (2880-byte blocks of 80-byte cards) for
/// `ROWORDER`. Reads at most 64 blocks.
fn fits_roworder_is_top_down(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut block = [0u8; 2880];
    for _ in 0..64 {
        if f.read_exact(&mut block).is_err() {
            return false;
        }
        for card in block.as_chunks::<80>().0 {
            if card.starts_with(b"END     ") {
                return false;
            }
            if card.starts_with(b"ROWORDER") {
                let text = String::from_utf8_lossy(card).to_ascii_uppercase();
                return text.contains("TOP-DOWN");
            }
        }
    }
    false
}

fn map_error(e: &seiza::Error) -> SolveError {
    match e {
        seiza::Error::TimedOut => SolveError::Timeout,
        seiza::Error::Cancelled => SolveError::Cancelled,
        seiza::Error::Catalog(m) => SolveError::Backend(m.clone()),
        _ => SolveError::NoSolution,
    }
}

/// The one place seiza's WCS becomes the app's solution.
fn convert(
    wcs: &Wcs,
    dims: (u32, u32),
    rows: RowOrder,
    matches: usize,
    false_match_probability: f64,
) -> SolveSolution {
    let (cx, cy) = image_center(dims.0, dims.1);
    let (ra, dec) = wcs.pixel_to_world(cx, cy);
    let (rotation_deg, parity) = orientation_from_cd(wcs.cd, rows);
    let scale = wcs.scale_arcsec_per_px();
    SolveSolution {
        ra_deg: ra.rem_euclid(360.0),
        dec_deg: dec,
        pixel_scale_arcsec_per_px: scale,
        rotation_deg,
        parity,
        field_size_deg: Some((
            f64::from(dims.0) * scale / 3600.0,
            f64::from(dims.1) * scale / 3600.0,
        )),
        solver_id: SOLVER_ID.to_owned(),
        match_count: u32::try_from(matches).ok(),
        confidence: Some((1.0 - false_match_probability).clamp(0.0, 1.0)),
    }
}

/// Where the catalogue lives inside the data directory.
#[must_use]
pub fn catalog_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TYCHO2_LITE_FILE)
}

/// Budget helper for callers that want the documented default.
pub const DEFAULT_TIME_BUDGET: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests;
