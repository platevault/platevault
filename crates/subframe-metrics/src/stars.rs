// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Star detection and per-star fitting (R7, R8).

use std::sync::atomic::AtomicBool;

use crate::hfr::half_flux_radius;
use crate::measure::{check_canceled, Star, StarReason, StarShape, StarState, StarWarning};
use crate::psf::{fit, FitError, FitSample, Gaussian};
use crate::stats::{median, Background};
use crate::{Canceled, Category, Params, Samples};

/// A 3×3 local maximum that passed the detection thresholds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub x: u32,
    pub y: u32,
    /// Peak height above the frame background.
    pub height: f64,
}

/// The value used for detection: valid and saturated samples keep their
/// value; NaN, infinities and BLANK are absent.
fn detect_value<S: Samples>(plane: &S, x: u32, y: u32) -> Option<f64> {
    match plane.value_at(y as usize * plane.width() as usize + x as usize) {
        (value, Category::Valid | Category::Saturated) => Some(value),
        _ => None,
    }
}

fn neighbours<S: Samples>(plane: &S, x: u32, y: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
    (-1_i64..=1).flat_map(move |dy| {
        (-1_i64..=1).filter_map(move |dx| {
            if dx == 0 && dy == 0 {
                return None;
            }
            let nx = i64::from(x) + dx;
            let ny = i64::from(y) + dy;
            (nx >= 0 && ny >= 0 && nx < i64::from(plane.width()) && ny < i64::from(plane.height()))
                .then_some((nx as u32, ny as u32))
        })
    })
}

/// A plateau yields one maximum: earlier neighbours in raster order must be
/// strictly lower, later ones not higher.
fn is_local_maximum<S: Samples>(plane: &S, x: u32, y: u32, value: f64) -> bool {
    neighbours(plane, x, y).all(|(nx, ny)| match detect_value(plane, nx, ny) {
        None => true,
        Some(other) if (ny, nx) < (y, x) => other < value,
        Some(other) => other <= value,
    })
}

/// Whether at least `min_connected` 8-connected samples, including the peak,
/// are support samples.
fn has_connected_support<S: Samples>(
    plane: &S,
    (x, y): (u32, u32),
    min_connected: usize,
    supports: impl Fn(f64) -> bool,
) -> bool {
    let mut visited = vec![(x, y)];
    let mut next = 0;
    while next < visited.len() && visited.len() < min_connected {
        let Some(&(cx, cy)) = visited.get(next) else { break };
        next += 1;
        for (nx, ny) in neighbours(plane, cx, cy) {
            if visited.len() >= min_connected {
                break;
            }
            if !visited.contains(&(nx, ny)) && detect_value(plane, nx, ny).is_some_and(&supports) {
                visited.push((nx, ny));
            }
        }
    }
    visited.len() >= min_connected
}

/// Candidates brightest first (ties in raster order), at most
/// `max_candidates`, and whether more were found.
pub fn detect<S: Samples>(
    plane: &S,
    background: Background,
    params: &Params,
    canceled: &AtomicBool,
) -> Result<(Vec<Candidate>, bool), Canceled> {
    let peak_threshold = background.median + params.detect_peak_sigma * background.noise;
    let support_threshold = background.median + params.detect_connected_sigma * background.noise;
    // Without noise both thresholds equal the background, so a peak and its
    // support must lie strictly above it.
    let noiseless = background.noise <= 0.0;
    let supports = |value: f64| {
        if noiseless {
            value > background.median
        } else {
            value >= support_threshold
        }
    };
    let mut candidates = Vec::new();
    for y in 0..plane.height() {
        check_canceled(canceled)?;
        for x in 0..plane.width() {
            let Some(value) = detect_value(plane, x, y) else {
                continue;
            };
            if value < peak_threshold || (noiseless && value <= background.median) {
                continue;
            }
            if is_local_maximum(plane, x, y, value)
                && has_connected_support(plane, (x, y), params.detect_min_connected, supports)
            {
                candidates.push(Candidate { x, y, height: value - background.median });
            }
        }
    }
    candidates.sort_by(|a, b| b.height.total_cmp(&a.height).then((a.y, a.x).cmp(&(b.y, b.x))));
    let truncated = candidates.len() > params.max_candidates;
    candidates.truncate(params.max_candidates);
    Ok((candidates, truncated))
}

/// Estimated sigma from the largest half-width at half maximum over eight
/// directions, and the fit box radius: `box_sigma_multiple` sigma clamped to
/// the radius limits.
pub fn box_radius<S: Samples>(
    plane: &S,
    candidate: Candidate,
    background: f64,
    params: &Params,
) -> (f64, u32) {
    let hwhm_per_sigma = params.fwhm_per_sigma / 2.0;
    let half = background + candidate.height / 2.0;
    let directions: [(i64, i64); 8] =
        [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];
    let mut widest: f64 = 0.0;
    for (dx, dy) in directions {
        let step_length = ((dx * dx + dy * dy) as f64).sqrt();
        let mut previous = background + candidate.height;
        let mut hwhm = None;
        for step in 1..=i64::from(params.max_hwhm_steps) {
            let x = i64::from(candidate.x) + dx * step;
            let y = i64::from(candidate.y) + dy * step;
            if x < 0 || y < 0 || x >= i64::from(plane.width()) || y >= i64::from(plane.height()) {
                hwhm = Some((step - 1) as f64 * step_length);
                break;
            }
            let Some(value) = detect_value(plane, x as u32, y as u32) else {
                continue;
            };
            if value < half {
                let fraction =
                    if previous > value { (previous - half) / (previous - value) } else { 1.0 };
                hwhm = Some(((step - 1) as f64 + fraction.clamp(0.0, 1.0)) * step_length);
                break;
            }
            previous = value;
        }
        widest = widest.max(hwhm.unwrap_or_else(|| f64::from(params.max_hwhm_steps) * step_length));
    }
    let sigma = (widest / hwhm_per_sigma).max(params.min_sigma_px);
    let radius = (params.box_sigma_multiple * sigma)
        .ceil()
        .clamp(f64::from(params.box_radius_min_px), f64::from(params.box_radius_max_px));
    (sigma, radius as u32)
}

/// Samples of the box clipped to the plane: valid samples for the fit and
/// counts of masked and saturated samples.
struct BoxSamples {
    valid: Vec<FitSample>,
    border: Vec<f64>,
    masked: usize,
    saturated: usize,
    total: usize,
}

fn box_samples<S: Samples>(plane: &S, cx: u32, cy: u32, radius: u32) -> BoxSamples {
    let x0 = cx.saturating_sub(radius);
    let y0 = cy.saturating_sub(radius);
    let x1 = (cx + radius).min(plane.width() - 1);
    let y1 = (cy + radius).min(plane.height() - 1);
    let mut samples =
        BoxSamples { valid: Vec::new(), border: Vec::new(), masked: 0, saturated: 0, total: 0 };
    for y in y0..=y1 {
        for x in x0..=x1 {
            samples.total += 1;
            match plane.value_at(y as usize * plane.width() as usize + x as usize) {
                (value, Category::Valid) => {
                    samples.valid.push(FitSample { x: f64::from(x), y: f64::from(y), value });
                    if x == x0 || x == x1 || y == y0 || y == y1 {
                        samples.border.push(value);
                    }
                }
                (_, Category::Saturated) => samples.saturated += 1,
                _ => samples.masked += 1,
            }
        }
    }
    samples
}

fn push_unique<T: PartialEq>(values: &mut Vec<T>, value: T) {
    if !values.contains(&value) {
        values.push(value);
    }
}

/// Measures one candidate: not fitted near an edge, failed with its reasons,
/// or fitted with shape and HFR.
#[allow(clippy::too_many_lines)]
pub fn measure_star<S: Samples>(
    plane: &S,
    index: u32,
    candidate: Candidate,
    candidates: &[Candidate],
    background: Background,
    params: &Params,
) -> Star {
    let (sigma, radius) = box_radius(plane, candidate, background.median, params);
    let samples = box_samples(plane, candidate.x, candidate.y, radius);
    let local_background = median(&samples.border).unwrap_or(background.median);
    let peak = samples
        .valid
        .iter()
        .map(|sample| sample.value)
        .max_by(f64::total_cmp)
        .map_or(0.0, |value| value - local_background);
    let flux_around =
        |level: f64| samples.valid.iter().map(|sample| sample.value - level).sum::<f64>();
    let mut star = Star {
        index,
        x: f64::from(candidate.x),
        y: f64::from(candidate.y),
        state: StarState::Failed,
        reasons: Vec::new(),
        warnings: Vec::new(),
        peak,
        flux: flux_around(local_background),
        local_background,
        box_radius: radius,
        shape: None,
    };
    if !plane.saturation_known() {
        star.warnings.push(StarWarning::SaturationUnknown);
    }
    let r = i64::from(radius);
    let blended = candidates.iter().any(|other| {
        (other.x, other.y) != (candidate.x, candidate.y)
            && (i64::from(other.x) - i64::from(candidate.x)).abs() <= r
            && (i64::from(other.y) - i64::from(candidate.y)).abs() <= r
    });
    if blended {
        star.warnings.push(StarWarning::Blended);
    }
    if candidate.x < radius
        || candidate.y < radius
        || candidate.x + radius >= plane.width()
        || candidate.y + radius >= plane.height()
    {
        star.state = StarState::NotFitted;
        star.reasons.push(StarReason::NearEdge);
        star.warnings.push(StarWarning::NearEdge);
        return star;
    }
    if samples.saturated > 0 {
        star.reasons.push(StarReason::Saturated);
        push_unique(&mut star.warnings, StarWarning::Saturated);
    }
    if samples.masked as f64 > params.max_masked_fraction * samples.total as f64 {
        star.reasons.push(StarReason::TooManyMaskedSamples);
    } else if samples.masked > 0 {
        star.warnings.push(StarWarning::MaskedSamplesExcluded);
    }
    if !star.reasons.is_empty() {
        return star;
    }
    let width = 1.0 / (2.0 * sigma * sigma);
    let initial = Gaussian {
        amplitude: peak.max(f64::MIN_POSITIVE),
        x: f64::from(candidate.x),
        y: f64::from(candidate.y),
        a: width,
        b: 0.0,
        c: width,
        background: local_background,
    };
    let model = match fit(&samples.valid, initial, params) {
        Ok(model) => model,
        Err(FitError::NoConvergence) => {
            star.reasons.push(StarReason::NoConvergence);
            return star;
        }
        Err(FitError::Degenerate) => {
            star.reasons.push(StarReason::SigmaOutOfRange);
            return star;
        }
    };
    let Some(shape) = model.shape() else {
        star.reasons.push(StarReason::SigmaOutOfRange);
        return star;
    };
    if shape.sigma_minor < params.min_sigma_px || shape.sigma_major > f64::from(radius) {
        star.reasons.push(StarReason::SigmaOutOfRange);
    }
    if (model.x - f64::from(candidate.x)).hypot(model.y - f64::from(candidate.y))
        > params.max_center_shift_px
    {
        star.reasons.push(StarReason::CenterMoved);
    }
    if !star.reasons.is_empty() {
        return star;
    }
    let Some(hfr) =
        half_flux_radius(&samples.valid, model.x, model.y, model.background, f64::from(radius))
    else {
        star.reasons.push(StarReason::NoConvergence);
        return star;
    };
    let fwhm_major = params.fwhm_per_sigma * shape.sigma_major;
    let fwhm_minor = params.fwhm_per_sigma * shape.sigma_minor;
    let ratio = shape.sigma_minor / shape.sigma_major;
    star.state = StarState::Fitted;
    star.x = model.x;
    star.y = model.y;
    star.peak = model.amplitude;
    star.local_background = model.background;
    star.flux = flux_around(model.background);
    star.shape = Some(StarShape {
        fwhm_major,
        fwhm_minor,
        fwhm: (fwhm_major * fwhm_minor).sqrt(),
        eccentricity: (1.0 - ratio * ratio).max(0.0).sqrt(),
        position_angle_deg: shape.angle_deg,
        hfr,
    });
    star
}
