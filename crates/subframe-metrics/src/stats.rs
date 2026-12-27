// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Order statistics, clipped background and pair-difference noise (R7).

use crate::{Category, Layout, MaskCounts, Params, Samples};

/// The median of `values`, reordering them. Even counts average the two
/// middle values.
pub fn median_in_place(values: &mut [f64]) -> Option<f64> {
    median_by_key(values, |value| value)
}

/// The median of `key(value)` over `values`, reordering them.
fn median_by_key(values: &mut [f64], key: impl Fn(f64) -> f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let odd = values.len() % 2 == 1;
    let middle = values.len() / 2;
    let (lower, upper, _) =
        values.select_nth_unstable_by(middle, |a, b| key(*a).total_cmp(&key(*b)));
    let upper = key(*upper);
    if odd {
        return Some(upper);
    }
    let below = lower.iter().map(|value| key(*value)).max_by(f64::total_cmp).unwrap_or(upper);
    Some(f64::midpoint(below, upper))
}

/// The median absolute deviation from `center`, reordering `values`.
pub fn mad_in_place(values: &mut [f64], center: f64) -> Option<f64> {
    median_by_key(values, |value| (value - center).abs())
}

/// The median of a copy of `values`.
#[must_use]
pub fn median(values: &[f64]) -> Option<f64> {
    median_in_place(&mut values.to_vec())
}

/// Background level and noise of a plane, as star detection reads them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Background {
    /// The median of the clipped set.
    pub median: f64,
    /// High-frequency noise, sigma; 0 when the plane is noiseless.
    pub noise: f64,
}

/// Every valid sample value (masked and saturated samples excluded), in a
/// buffer of exactly one f64 per sample, as `measure::scratch_bytes` counts.
pub fn valid_values<S: Samples>(samples: &S) -> Vec<f64> {
    let count = len(samples);
    let mut values = Vec::with_capacity(count);
    values.extend((0..count).filter_map(|index| match samples.value_at(index) {
        (value, Category::Valid) => Some(value),
        _ => None,
    }));
    values
}

/// The number of samples, `width * height`.
pub fn len<S: Samples>(samples: &S) -> usize {
    samples.width() as usize * samples.height() as usize
}

/// Counts of every masked category over the whole grid.
pub fn mask_counts<S: Samples>(samples: &S) -> MaskCounts {
    let mut counts = MaskCounts::default();
    for index in 0..len(samples) {
        counts.add(samples.value_at(index).1);
    }
    counts
}

/// Iterative sigma clipping until the set is stable or after
/// `clip_max_passes`, then the median of the clipped set.
#[must_use]
pub fn clipped_median(mut values: Vec<f64>, params: &Params) -> Option<f64> {
    for _ in 0..params.clip_max_passes {
        let center = median_in_place(&mut values)?;
        let sigma = params.mad_to_sigma * mad_in_place(&mut values, center)?;
        let before = values.len();
        values.retain(|value| (value - center).abs() <= params.clip_sigma * sigma);
        if values.len() == before || values.is_empty() {
            break;
        }
    }
    median_in_place(&mut values)
}

/// Fraction of zero pair differences above which a plane is noiseless at its
/// lattice resolution and noise reads Not measured (PIX-FR-19).
const NOISELESS_ZERO_FRACTION: f64 = 0.95;
/// A difference lies on the lattice when `|d / h - round(d / h)|` is within this.
const LATTICE_TOLERANCE: f64 = 1e-6;

/// What one direction of pair differences says about noise.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spread {
    /// No valid pair.
    Empty,
    /// Over 95% zero differences, or an estimate of 0.
    Noiseless,
    /// Median absolute pair difference.
    Median(f64),
}

/// The median of the absolute pair differences `diffs` (reordered). On
/// integer data the differences lie on a lattice of step `h` and the median
/// is interpolated inside its bin, so it does not step at low noise.
fn pair_median(diffs: &mut [f64], mad_to_sigma: f64) -> Spread {
    let count = diffs.len();
    if count == 0 {
        return Spread::Empty;
    }
    let zeros = diffs.iter().filter(|diff| **diff == 0.0).count();
    let step = diffs.iter().copied().filter(|diff| *diff > 0.0).min_by(f64::total_cmp);
    let Some(step) = step.filter(|_| zeros as f64 <= NOISELESS_ZERO_FRACTION * count as f64) else {
        return Spread::Noiseless;
    };
    let bin = |diff: f64| (diff / step).round();
    let lattice = diffs.iter().all(|diff| (diff / step - bin(*diff)).abs() <= LATTICE_TOLERANCE);
    let half = count as f64 / 2.0;
    let (_, middle, _) = diffs.select_nth_unstable_by(count / 2, f64::total_cmp);
    let middle = *middle;
    let estimate = if lattice {
        let level = bin(middle);
        let below = diffs.iter().filter(|diff| bin(**diff).total_cmp(&level).is_lt()).count();
        let equal = diffs.iter().filter(|diff| bin(**diff).total_cmp(&level).is_eq()).count();
        let (below, equal) = (below as f64, equal as f64);
        let low = (middle - step / 2.0).max(0.0);
        let high = middle + step / 2.0;
        let median = low + (high - low) * (half - below) / equal;
        deconvolve_rounding(median / step, mad_to_sigma).map_or(median, |m| m * step)
    } else {
        // No lattice (float data): the plain median.
        median_in_place(diffs).unwrap_or(0.0)
    };
    if estimate > 0.0 {
        Spread::Median(estimate)
    } else {
        Spread::Noiseless
    }
}

/// Below this interpolated median (in lattice steps) the rounding hides the
/// noise: the median depends on where the background sits between two lattice
/// values, so no single correction holds and the raw median stays.
const DECONVOLVE_FROM: f64 = 0.75;
/// Above this the rounding bias is under 0.5% and the model is not worth its cost.
const DECONVOLVE_TO: f64 = 6.0;
/// Phases of the background inside one lattice step that the model averages.
const MODEL_PHASES: usize = 16;

/// The standard normal CDF, Abramowitz and Stegun 7.1.26 (error under 1.5e-7).
fn normal_cdf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs() / std::f64::consts::SQRT_2);
    let poly = t
        * (0.254_829_592
            + t * (-0.284_496_736
                + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let tail = 0.5 * poly * (-x * x / 2.0).exp();
    if x >= 0.0 {
        1.0 - tail
    } else {
        tail
    }
}

/// The interpolated median (PIX-FR-19) of `|a - b|` for two samples of
/// Gaussian noise `sigma`, each rounded to a lattice of step 1, averaged over
/// where the background sits inside a step.
fn rounded_pair_median(sigma: f64) -> f64 {
    let reach = (6.0 * sigma).ceil() as i64 + 2;
    let mut mass = vec![0.0; 2 * reach as usize + 2];
    for phase in 0..MODEL_PHASES {
        let offset = (phase as f64 + 0.5) / MODEL_PHASES as f64 - 0.5;
        let cell: Vec<f64> = (-reach..=reach)
            .map(|j| {
                let j = j as f64;
                normal_cdf((j + 0.5 - offset) / sigma) - normal_cdf((j - 0.5 - offset) / sigma)
            })
            .collect();
        for (a, pa) in cell.iter().enumerate() {
            for (b, pb) in cell.iter().enumerate() {
                if let Some(slot) = mass.get_mut(a.abs_diff(b)) {
                    *slot += pa * pb / MODEL_PHASES as f64;
                }
            }
        }
    }
    let mut below = 0.0;
    for (level, p) in mass.iter().enumerate() {
        if below + p >= 0.5 {
            let low = (level as f64 - 0.5).max(0.0);
            return low + (level as f64 + 0.5 - low) * (0.5 - below) / p;
        }
        below += p;
    }
    f64::INFINITY
}

/// Rounding to a lattice adds variance and bends the bin density, so the
/// interpolated median of integer data reads high (+8% at sigma 1 on a step
/// of 1). This returns the median of the continuous differences that gives
/// the observed one, found by inverting `rounded_pair_median`, in lattice
/// steps. `None` outside the range where that inversion is well posed.
fn deconvolve_rounding(median: f64, mad_to_sigma: f64) -> Option<f64> {
    if !(DECONVOLVE_FROM..=DECONVOLVE_TO).contains(&median) {
        return None;
    }
    let (mut low, mut high) = (0.3, DECONVOLVE_TO + 1.0);
    for _ in 0..30 {
        let middle = f64::midpoint(low, high);
        if rounded_pair_median(middle) < median {
            low = middle;
        } else {
            high = middle;
        }
    }
    // The median of |difference| of two samples of noise sigma.
    Some(f64::midpoint(low, high) * std::f64::consts::SQRT_2 / mad_to_sigma)
}

/// Background noise: one value for the frame and, for a 2x2 mosaic, one per
/// phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noise {
    /// The noise of a mono plane, or the median of the four phases of a mosaic.
    pub frame: f64,
    /// A mosaic's noise per phase `(y % 2) * 2 + x % 2`.
    pub phases: Option<[f64; 4]>,
}

/// The noise of the plane, `1.4826 * MAD(x[i,j] - x[i,j+1]) / sqrt(2)` on
/// valid pairs, taken horizontally and vertically (the lower value), or
/// `None` when the plane is constant, noiseless at its resolution or has no
/// valid pair (PIX-FR-19). A star or hot pixel touches a few pairs, which the
/// median ignores, and a gradient adds a constant to every difference. A 2x2
/// mosaic pairs samples 2 apart, so both share a phase, and reports the noise
/// of each phase and their median; `None` unless all four phases have one.
#[must_use]
pub fn pair_noise<S: Samples>(samples: &S, params: &Params) -> Option<Noise> {
    let width = samples.width() as usize;
    let height = samples.height() as usize;
    let mosaic = samples.layout() == Layout::Mosaic2x2;
    let step = if mosaic { 2 } else { 1 };
    let mut groups = vec![Vec::new(); if mosaic { 4 } else { 1 }];
    let mut spreads = [[Spread::Empty; 2]; 4];
    for vertical in 0..2 {
        let (across, down) = if vertical == 1 { (0, step) } else { (step, 0) };
        groups.iter_mut().for_each(Vec::clear);
        for y in 0..height.saturating_sub(down) {
            for x in 0..width.saturating_sub(across) {
                let phase = if mosaic { (y % 2) * 2 + x % 2 } else { 0 };
                let first = samples.value_at(y * width + x);
                let second = samples.value_at((y + down) * width + x + across);
                if let ((a, Category::Valid), (b, Category::Valid)) = (first, second) {
                    if let Some(group) = groups.get_mut(phase) {
                        group.push((a - b).abs());
                    }
                }
            }
        }
        for (group, spread) in groups.iter_mut().zip(&mut spreads) {
            let [by_row, by_column] = spread;
            *(if vertical == 1 { by_column } else { by_row }) =
                pair_median(group, params.mad_to_sigma);
        }
    }
    let mut sigmas = [0.0; 4];
    for (sigma, spread) in sigmas.iter_mut().zip(&spreads).take(groups.len()) {
        let lowest = match *spread {
            [Spread::Noiseless, _] | [_, Spread::Noiseless] | [Spread::Empty, Spread::Empty] => {
                return None
            }
            [Spread::Median(a), Spread::Median(b)] => a.min(b),
            [Spread::Median(value), Spread::Empty] | [Spread::Empty, Spread::Median(value)] => {
                value
            }
        };
        *sigma = params.mad_to_sigma * lowest / std::f64::consts::SQRT_2;
    }
    if mosaic {
        Some(Noise { frame: median(&sigmas)?, phases: Some(sigmas) })
    } else {
        Some(Noise { frame: sigmas.first().copied()?, phases: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_even_median_of_opposite_extremes_is_finite() {
        assert_eq!(median(&[-f64::MAX, f64::MAX]), Some(0.0));
        assert_eq!(median(&[f64::MAX, f64::MAX]), Some(f64::MAX));
        assert_eq!(median(&[-f64::MAX, -f64::MAX]), Some(-f64::MAX));
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), Some(2.5));
    }
}
