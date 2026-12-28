// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Whole-image SNR `snr_mean_mrs = (mean - median) / N_mrs` (PIX-FR-20).
//!
//! `N_mrs` is the multiresolution-support noise of Starck and Murtagh: a
//! starlet (B3 spline, a trous) transform of the first 4 layers, k = 3, a
//! Gaussian noise model. It is separate from the pair-difference noise of
//! PIX-FR-19 and never replaces it. A mosaic is measured per phase.
//!
//! The index arithmetic below is bounded by the plane geometry, so the
//! crate-wide slice-index lint is relaxed for this module only.
#![allow(clippy::indexing_slicing)]

use std::sync::atomic::AtomicBool;

use crate::measure::check_canceled;
use crate::stats::{mad_in_place, median, median_in_place};
use crate::{Canceled, Category, Layout, Samples, MAD_TO_SIGMA};

/// Starlet layers used by the noise estimate (PIX-FR-20).
const LAYERS: usize = 4;
/// Significance threshold of the multiresolution support, in layer sigmas.
const SUPPORT_K: f64 = 3.0;
/// Standard deviation of each starlet layer for unit white Gaussian noise
/// (B3 spline); `impulse_response_matches_layer_sigmas` recomputes them.
const LAYER_SIGMA: [f64; LAYERS] = [0.890_796, 0.200_664, 0.085_508, 0.041_217];
/// Most support iterations, and the relative change that ends them.
const MAX_ITERATIONS: usize = 10;
const CONVERGED: f64 = 1e-4;
/// Smallest side of a plane the transform is run on, in samples.
const MIN_SIDE: usize = 16;

/// Lag-1 autocorrelation of the 3x3-median residual above which noise is
/// called correlated (spec; real frames -0.005 to +0.0004, 1.5 px blur 0.52).
pub const CORRELATION_LIMIT: f64 = 0.1;
/// Block-grid 30th-percentile range (p95 minus p5), in noise units, above
/// which a gradient is called strong. A proposal of the spec, not measured.
pub const GRADIENT_LIMIT: f64 = 6.0;
/// Side of a gradient block, in samples. The spec gives no size: assumption.
pub const GRADIENT_BLOCK: usize = 64;
/// Share of the brightest samples clipped by the trail rule.
pub const TRAIL_CLIP_FRACTION: f64 = 0.005;
/// A trail is flagged when the signal exceeds this multiple of the signal of
/// the clipped set. A proposal of the spec, not measured.
pub const TRAIL_RATIO: f64 = 1.5;
/// Signal below this multiple of the noise reads "no signal".
pub const MIN_SIGNAL_NOISE: f64 = 0.1;

/// Why a frame has no whole-image SNR number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnrInvalid {
    /// The 3x3-median residual has lag-1 autocorrelation above
    /// [`CORRELATION_LIMIT`]: resampled, drizzled, stacked or blurred.
    CorrelatedNoise,
    /// The block-grid background spans more than [`GRADIENT_LIMIT`] noises.
    StrongGradient,
    /// The signal is below [`MIN_SIGNAL_NOISE`] noises.
    NoSignal,
    /// Mean minus median drops by more than [`TRAIL_RATIO`] when the
    /// brightest 0.5% of samples is clipped.
    TrailOrBrightArtefact,
}

impl SnrInvalid {
    /// The reason text the UI shows.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::CorrelatedNoise => "correlated noise",
            Self::StrongGradient => "strong gradient",
            Self::NoSignal => "no signal",
            Self::TrailOrBrightArtefact => "trail or bright artefact",
        }
    }
}

/// Whole-image SNR with its stored parts, in the units of the plane
/// (PIX-FR-20). The parts are always stored; `invalid` says whether the
/// number may be shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WholeImageSnr {
    /// Median of all valid samples.
    pub sky: f64,
    /// Multiresolution-support noise `N_mrs`.
    pub noise: f64,
    /// Mean minus median of all valid samples.
    pub signal: f64,
    /// `signal / noise`, dimensionless, per pixel.
    pub snr_mean_mrs: f64,
    /// Why the number must not be shown; `None` when it is valid.
    pub invalid: Option<SnrInvalid>,
}

impl WholeImageSnr {
    /// Whether `snr_mean_mrs` may be shown (`snr_valid`).
    #[must_use]
    pub const fn valid(&self) -> bool {
        self.invalid.is_none()
    }
}

/// One plane of a frame: a mono plane or one phase of a mosaic.
struct Grid {
    width: usize,
    height: usize,
    /// Row-major values; masked samples hold the plane median.
    values: Vec<f32>,
    valid: Vec<bool>,
}

fn extract<S: Samples>(samples: &S, phase: Option<(usize, usize)>) -> Option<Grid> {
    let full_width = samples.width() as usize;
    let (step, (px, py)) = if phase.is_some() { (2, phase.unwrap_or((0, 0))) } else { (1, (0, 0)) };
    let width = (full_width + step - 1 - px) / step;
    let height = (samples.height() as usize + step - 1 - py) / step;
    let mut raw = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            raw.push(samples.value_at((y * step + py) * full_width + x * step + px));
        }
    }
    let mut valid_values: Vec<f64> =
        raw.iter().filter(|(_, c)| *c == Category::Valid).map(|(v, _)| *v).collect();
    let fill = median_in_place(&mut valid_values)? as f32;
    Some(Grid {
        width,
        height,
        values: raw
            .iter()
            .map(|(v, c)| if *c == Category::Valid { *v as f32 } else { fill })
            .collect(),
        valid: raw.iter().map(|(_, c)| *c == Category::Valid).collect(),
    })
}

fn mirror(index: isize, size: usize) -> usize {
    let last = size as isize - 1;
    if last == 0 {
        return 0;
    }
    let mut i = index;
    while i < 0 || i > last {
        i = if i < 0 { -i } else { 2 * last - i };
    }
    i as usize
}

/// One B3-spline smoothing with holes of `step - 1` samples, rows then columns.
fn smooth(src: &[f32], dst: &mut [f32], tmp: &mut [f32], width: usize, height: usize, step: usize) {
    const KERNEL: [f32; 5] = [1.0 / 16.0, 0.25, 0.375, 0.25, 1.0 / 16.0];
    let step = step as isize;
    for y in 0..height {
        let row = &src[y * width..(y + 1) * width];
        for x in 0..width {
            let mut sum = 0.0;
            for (k, weight) in KERNEL.iter().enumerate() {
                sum += weight * row[mirror(x as isize + (k as isize - 2) * step, width)];
            }
            tmp[y * width + x] = sum;
        }
    }
    for y in 0..height {
        for x in 0..width {
            let mut sum = 0.0;
            for (k, weight) in KERNEL.iter().enumerate() {
                let yy = mirror(y as isize + (k as isize - 2) * step, height);
                sum += weight * tmp[yy * width + x];
            }
            dst[y * width + x] = sum;
        }
    }
}

/// The starlet layers 1 to `LAYERS`, each passed to `layer` as
/// `(index, detail)`, using three scratch planes.
fn starlet(
    grid: &Grid,
    canceled: &AtomicBool,
    mut layer: impl FnMut(usize, &[f32]),
) -> Result<(), Canceled> {
    let (width, height) = (grid.width, grid.height);
    let mut previous = grid.values.clone();
    let mut next = vec![0.0_f32; previous.len()];
    let mut tmp = vec![0.0_f32; previous.len()];
    for j in 0..LAYERS {
        check_canceled(canceled)?;
        smooth(&previous, &mut next, &mut tmp, width, height, 1 << j);
        for (detail, (a, b)) in tmp.iter_mut().zip(previous.iter().zip(&next)) {
            *detail = a - b;
        }
        layer(j, &tmp);
        std::mem::swap(&mut previous, &mut next);
    }
    Ok(())
}

/// `N_mrs`: iterate the multiresolution support. The signal estimate is the
/// smooth plane plus the significant details, the residual the rest, and the
/// next sigma is the residual's standard deviation over the valid samples.
fn mrs_noise(grid: &Grid, canceled: &AtomicBool) -> Result<Option<f64>, Canceled> {
    let mut first = Vec::new();
    starlet(grid, canceled, |j, detail| {
        if j == 0 {
            first = detail
                .iter()
                .zip(&grid.valid)
                .filter(|(_, ok)| **ok)
                .map(|(d, _)| f64::from(*d))
                .collect();
        }
    })?;
    let Some(centre) = median_in_place(&mut first) else { return Ok(None) };
    let Some(mad) = mad_in_place(&mut first, centre) else { return Ok(None) };
    let mut sigma = MAD_TO_SIGMA * mad / LAYER_SIGMA[0];
    if !(sigma.is_finite() && sigma > 0.0) {
        return Ok(None);
    }
    for _ in 0..MAX_ITERATIONS {
        let mut residual = vec![0.0_f32; grid.values.len()];
        starlet(grid, canceled, |j, detail| {
            let limit = (SUPPORT_K * sigma * LAYER_SIGMA[j]) as f32;
            for (r, d) in residual.iter_mut().zip(detail) {
                if d.abs() < limit {
                    *r += *d;
                }
            }
        })?;
        let (mut sum, mut square, mut count) = (0.0_f64, 0.0_f64, 0.0_f64);
        for (r, ok) in residual.iter().zip(&grid.valid) {
            if *ok {
                let r = f64::from(*r);
                sum += r;
                square += r * r;
                count += 1.0;
            }
        }
        if count < 2.0 {
            return Ok(None);
        }
        let mean = sum / count;
        let next = ((square / count - mean * mean).max(0.0)).sqrt() / RESIDUAL_FRACTION;
        if !(next.is_finite() && next > 0.0) {
            return Ok(None);
        }
        let change = (next - sigma).abs() / sigma;
        sigma = next;
        if change < CONVERGED {
            break;
        }
    }
    Ok(Some(sigma))
}

/// Share of white-noise sigma the support residual keeps: the first 4 layers
/// truncated at k = 3 (calibrated on seeded white noise: 0.9773 to 0.9807 over
/// sigma 1 to 100 and 3 seeds, 512x512).
const RESIDUAL_FRACTION: f64 = 0.979;

fn median3(window: &mut [f32; 9]) -> f32 {
    window.sort_unstable_by(f32::total_cmp);
    window[4]
}

/// Lag-1 autocorrelation of `x - median3x3(x)`, the larger of the two axes.
fn residual_correlation(grid: &Grid) -> f64 {
    let (width, height) = (grid.width, grid.height);
    let mut residual = vec![0.0_f32; width * height];
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let mut window = [0.0_f32; 9];
            for (k, slot) in window.iter_mut().enumerate() {
                *slot = grid.values[(y + k / 3 - 1) * width + x + k % 3 - 1];
            }
            residual[y * width + x] = grid.values[y * width + x] - median3(&mut window);
        }
    }
    let interior = |x: usize, y: usize| {
        x >= 1 && y >= 1 && x < width - 1 && y < height - 1 && grid.valid[y * width + x]
    };
    let (mut sum, mut count) = (0.0_f64, 0.0_f64);
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            if interior(x, y) {
                sum += f64::from(residual[y * width + x]);
                count += 1.0;
            }
        }
    }
    if count < 2.0 {
        return 0.0;
    }
    let mean = sum / count;
    let (mut variance, mut across, mut down) = (0.0_f64, 0.0_f64, 0.0_f64);
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            if !interior(x, y) {
                continue;
            }
            let a = f64::from(residual[y * width + x]) - mean;
            variance += a * a;
            if interior(x + 1, y) {
                across += a * (f64::from(residual[y * width + x + 1]) - mean);
            }
            if interior(x, y + 1) {
                down += a * (f64::from(residual[(y + 1) * width + x]) - mean);
            }
        }
    }
    if variance <= 0.0 {
        return 0.0;
    }
    across.max(down) / variance
}

/// p95 minus p5 of the 30th percentile of each full `GRADIENT_BLOCK` block.
fn gradient_range(grid: &Grid) -> f64 {
    let (blocks_x, blocks_y) = (grid.width / GRADIENT_BLOCK, grid.height / GRADIENT_BLOCK);
    let mut levels = Vec::new();
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let mut block = Vec::with_capacity(GRADIENT_BLOCK * GRADIENT_BLOCK);
            for y in by * GRADIENT_BLOCK..(by + 1) * GRADIENT_BLOCK {
                for x in bx * GRADIENT_BLOCK..(bx + 1) * GRADIENT_BLOCK {
                    if grid.valid[y * grid.width + x] {
                        block.push(f64::from(grid.values[y * grid.width + x]));
                    }
                }
            }
            if block.is_empty() {
                continue;
            }
            let rank = ((block.len() as f64 * 0.30) as usize).min(block.len() - 1);
            block.select_nth_unstable_by(rank, f64::total_cmp);
            levels.push(block[rank]);
        }
    }
    if levels.len() < 2 {
        return 0.0;
    }
    levels.sort_unstable_by(f64::total_cmp);
    let at = |share: f64| levels[((levels.len() - 1) as f64 * share).round() as usize];
    at(0.95) - at(0.05)
}

fn measure_grid(grid: &Grid, canceled: &AtomicBool) -> Result<Option<WholeImageSnr>, Canceled> {
    if grid.width < MIN_SIDE || grid.height < MIN_SIDE {
        return Ok(None);
    }
    let Some(noise) = mrs_noise(grid, canceled)? else { return Ok(None) };
    check_canceled(canceled)?;
    let mut sorted: Vec<f64> = grid
        .values
        .iter()
        .zip(&grid.valid)
        .filter(|(_, ok)| **ok)
        .map(|(v, _)| f64::from(*v))
        .collect();
    let count = sorted.len();
    if count == 0 {
        return Ok(None);
    }
    sorted.sort_unstable_by(f64::total_cmp);
    let middle = |s: &[f64]| median(s).unwrap_or(0.0);
    let sky = middle(&sorted);
    let signal = sorted.iter().sum::<f64>() / count as f64 - sky;
    let kept = count - (count as f64 * TRAIL_CLIP_FRACTION) as usize;
    let kept_set = sorted.get(..kept).unwrap_or(&sorted);
    let kept_signal =
        kept_set.iter().sum::<f64>() / kept_set.len().max(1) as f64 - middle(kept_set);
    check_canceled(canceled)?;
    let invalid = if residual_correlation(grid) > CORRELATION_LIMIT {
        Some(SnrInvalid::CorrelatedNoise)
    } else if gradient_range(grid) / noise > GRADIENT_LIMIT {
        Some(SnrInvalid::StrongGradient)
    } else if signal < MIN_SIGNAL_NOISE * noise {
        Some(SnrInvalid::NoSignal)
    } else if signal > TRAIL_RATIO * kept_signal {
        Some(SnrInvalid::TrailOrBrightArtefact)
    } else {
        None
    };
    Ok(Some(WholeImageSnr { sky, noise, signal, snr_mean_mrs: signal / noise, invalid }))
}

/// The whole-image SNR of a plane, or `None` when there is no valid sample,
/// the plane is smaller than 16 samples a side, or it has no noise. A 2x2
/// mosaic is measured per phase; the frame parts are the medians of the
/// four, and the frame is invalid with the first invalid phase's reason.
///
/// # Errors
///
/// `Canceled` once `canceled` is set.
pub fn whole_image_snr<S: Samples>(
    samples: &S,
    canceled: &AtomicBool,
) -> Result<Option<WholeImageSnr>, Canceled> {
    if samples.layout() == Layout::Mono {
        let Some(grid) = extract(samples, None) else { return Ok(None) };
        return measure_grid(&grid, canceled);
    }
    let mut phases = Vec::with_capacity(4);
    for phase in 0..4 {
        let Some(grid) = extract(samples, Some((phase % 2, phase / 2))) else { return Ok(None) };
        let Some(one) = measure_grid(&grid, canceled)? else { return Ok(None) };
        phases.push(one);
    }
    let part = |f: fn(&WholeImageSnr) -> f64| {
        median(&phases.iter().map(f).collect::<Vec<_>>()).unwrap_or(0.0)
    };
    let (sky, noise, signal) = (part(|p| p.sky), part(|p| p.noise), part(|p| p.signal));
    Ok(Some(WholeImageSnr {
        sky,
        noise,
        signal,
        snr_mean_mrs: signal / noise,
        invalid: phases.iter().find_map(|p| p.invalid),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulse_response_matches_layer_sigmas() {
        let side = 129;
        let mut values = vec![0.0_f32; side * side];
        values[side * side / 2] = 1.0;
        let grid = Grid { width: side, height: side, values, valid: vec![true; side * side] };
        let mut sigmas = [0.0_f64; LAYERS];
        starlet(&grid, &AtomicBool::new(false), |j, detail| {
            sigmas[j] = detail.iter().map(|d| f64::from(*d).powi(2)).sum::<f64>().sqrt();
        })
        .unwrap();
        for (got, want) in sigmas.iter().zip(LAYER_SIGMA) {
            assert!((got - want).abs() < 1e-4, "{got} vs {want}");
        }
    }
}
