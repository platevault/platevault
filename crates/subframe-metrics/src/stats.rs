// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Order statistics and clipped background estimation (R7).

use crate::{Category, MaskCounts, Params, Samples};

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

/// Clipped background of valid samples: `median` and `noise` (1.4826 MAD).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Background {
    /// The median of the clipped set.
    pub median: f64,
    /// The scaled median absolute deviation of the clipped set.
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
/// `clip_max_passes`, then the median and scaled MAD of the clipped set.
#[must_use]
pub fn clipped_background(mut values: Vec<f64>, params: &Params) -> Option<Background> {
    for _ in 0..params.clip_max_passes {
        let center = median_in_place(&mut values)?;
        let sigma = params.mad_to_sigma * mad_in_place(&mut values, center)?;
        let before = values.len();
        values.retain(|value| (value - center).abs() <= params.clip_sigma * sigma);
        if values.len() == before || values.is_empty() {
            break;
        }
    }
    let median = median_in_place(&mut values)?;
    let noise = params.mad_to_sigma * mad_in_place(&mut values, median)?;
    Some(Background { median, noise })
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
