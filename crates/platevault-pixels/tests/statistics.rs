// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Fast display statistics against the sort-based figures (PIX-FR-27,
//! PIX-AC-37).
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::float_cmp
)]

use platevault_pixels::display::{
    statistics, stats_sample_step, PlaneStatistics, STATS_EXACT_BELOW, STATS_SAMPLE_MIN,
};
use platevault_pixels::{
    Category, Plane, PlaneKind, Saturation, SaturationSource, Scaling, StoredSamples,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Uniform in [0, 1).
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Roughly normal: four uniforms, mean 0, sigma about 1.
    fn noise(&mut self) -> f64 {
        (self.unit() + self.unit() + self.unit() + self.unit() - 2.0) * 1.732
    }
}

fn plane(width: u32, height: u32, samples: StoredSamples) -> Plane {
    Plane {
        width,
        height,
        kind: PlaneKind::Mono,
        samples,
        scaling: Scaling::IDENTITY,
        blank: None,
        saturation: Saturation { level: None, source: SaturationSource::Unknown },
    }
}

/// The sort-based figures every fast path must agree with.
fn reference(plane: &Plane) -> PlaneStatistics {
    let mut values: Vec<f64> = (0..plane.len())
        .filter_map(|index| match plane.value_at(index) {
            (value, Category::Valid) => Some(value),
            _ => None,
        })
        .collect();
    values.sort_by(f64::total_cmp);
    let valid = values.len() as u64;
    if values.is_empty() {
        return PlaneStatistics { valid, min: None, max: None, median: None, mad: None };
    }
    let median_of = |sorted: &[f64]| {
        let n = sorted.len();
        f64::midpoint(sorted[(n - 1) / 2], sorted[n / 2])
    };
    let median = median_of(&values);
    let mut deviations: Vec<f64> = values.iter().map(|value| (value - median).abs()).collect();
    deviations.sort_by(f64::total_cmp);
    PlaneStatistics {
        valid,
        min: values.first().copied(),
        max: values.last().copied(),
        median: Some(median),
        mad: Some(median_of(&deviations)),
    }
}

fn u16_noise(rng: &mut Rng, count: usize) -> Vec<u16> {
    (0..count).map(|_| (1000.0 + 40.0 * rng.noise()) as u16).collect()
}

#[test]
fn u16_equals_the_sort_for_odd_and_even_counts() {
    let mut rng = Rng(7);
    for count in [1_usize, 2, 7, 8, 12_000, 12_001] {
        let mosaic = plane(count as u32, 1, StoredSamples::U16(u16_noise(&mut rng, count)));
        assert_eq!(statistics(&mosaic), reference(&mosaic), "{count} samples");
    }
}

#[test]
fn u16_masks_and_scaling_follow_the_planes_rules() {
    let mut rng = Rng(11);
    let mut values = u16_noise(&mut rng, 20_000);
    for index in (0..values.len()).step_by(97) {
        values[index] = 0; // BLANK
    }
    for index in (5..values.len()).step_by(89) {
        values[index] = 65535; // saturated
    }
    let mut masked = plane(200, 100, StoredSamples::U16(values));
    masked.blank = Some(0);
    masked.saturation = Saturation { level: Some(65535.0), source: SaturationSource::TypeMaximum };
    let stats = statistics(&masked);
    assert_eq!(stats, reference(&masked));
    assert!(stats.valid < 20_000);

    // A negative scale reverses the order of the stored values.
    masked.scaling = Scaling { zero: 70_000.0, scale: -2.0 };
    assert_eq!(statistics(&masked), reference(&masked));
}

#[test]
fn i16_with_bzero_equals_the_sort() {
    let mut rng = Rng(13);
    let values: Vec<i16> = (0..9_999).map(|_| (rng.noise() * 500.0) as i16).collect();
    let mut signed = plane(9_999, 1, StoredSamples::I16(values));
    signed.scaling = Scaling { zero: 32768.0, scale: 1.0 };
    assert_eq!(statistics(&signed), reference(&signed));
    signed.scaling = Scaling::IDENTITY;
    assert_eq!(statistics(&signed), reference(&signed));
}

#[test]
fn a_plane_without_valid_samples_has_no_statistics() {
    let mut blank = plane(4, 1, StoredSamples::U16(vec![0, 0, 0, 0]));
    blank.blank = Some(0);
    assert_eq!(
        statistics(&blank),
        PlaneStatistics { valid: 0, min: None, max: None, median: None, mad: None }
    );
}

fn f32_frame(width: u32, height: u32, nan_every: usize) -> Plane {
    let mut rng = Rng(99);
    let values = (0..width as usize * height as usize)
        .map(|index| {
            if nan_every > 0 && index.is_multiple_of(nan_every) {
                f32::NAN
            } else {
                // Sky with a slow gradient and a few bright stars.
                let gradient = (index % width as usize) as f64 * 0.01;
                let star =
                    if rng.next().is_multiple_of(5_000) { 8_000.0 * rng.unit() } else { 0.0 };
                (1000.0 + gradient + 20.0 * rng.noise() + star) as f32
            }
        })
        .collect();
    plane(width, height, StoredSamples::F32(values))
}

#[test]
fn f32_under_the_threshold_is_exact() {
    let small = f32_frame(900, 1100, 31);
    assert!(small.len() < STATS_EXACT_BELOW);
    assert_eq!(statistics(&small), reference(&small));
}

#[test]
fn f32_sampled_median_and_mad_stay_in_the_bound() {
    let big = f32_frame(2000, 2000, 1009);
    let (fast, exact) = (statistics(&big), reference(&big));
    assert_eq!((fast.valid, fast.min, fast.max), (exact.valid, exact.min, exact.max));
    let (mad, median) = (exact.mad.unwrap(), exact.median.unwrap());
    assert!((fast.median.unwrap() - median).abs() <= 0.01 * mad, "{fast:?} vs {exact:?}");
    assert!((fast.mad.unwrap() - mad).abs() <= 0.02 * mad, "{fast:?} vs {exact:?}");
}

/// A planted frame: the strided sample reads only 1.0, every other sample is
/// 2.0. The exact median is 2.0 (the sample is under half the frame), the
/// sampled median is 1.0, so a result of 1.0 proves the sampled path ran. With
/// the sampling branch disabled the median is 2.0 and this test is red.
#[test]
fn f32_large_planes_take_the_sampled_path() {
    let (width, height) = (2000_u32, 2000_u32);
    let len = width as usize * height as usize;
    let step = stats_sample_step(width, len);
    assert!(step >= 3, "the sample must be a minority for the planting to hold");
    let values = (0..len).map(|index| if index % step == 0 { 1.0_f32 } else { 2.0 }).collect();
    let stats = statistics(&plane(width, height, StoredSamples::F32(values)));
    assert_eq!((stats.valid, stats.min, stats.max), (len as u64, Some(1.0), Some(2.0)));
    assert_eq!((stats.median, stats.mad), (Some(1.0), Some(0.0)));
}

#[test]
fn a_heavily_masked_f32_plane_falls_back_to_every_sample() {
    // One valid sample in 3 leaves under STATS_SAMPLE_MIN in the sample.
    let mut sparse = f32_frame(1200, 1000, 0);
    let StoredSamples::F32(values) = &mut sparse.samples else { unreachable!() };
    for (index, value) in values.iter_mut().enumerate() {
        if !index.is_multiple_of(3) {
            *value = f32::NAN;
        }
    }
    assert!(sparse.len() >= STATS_EXACT_BELOW);
    let stats = statistics(&sparse);
    assert!(stats.valid < 2 * STATS_SAMPLE_MIN as u64);
    assert_eq!(stats, reference(&sparse));
}

#[test]
fn the_sample_step_is_odd_off_the_row_length_and_reads_enough() {
    for (width, len) in
        [(6248_u32, 26_092_000_usize), (2000, 4_000_000), (1000, 1_000_000), (3, 3_000_000)]
    {
        let step = stats_sample_step(width, len);
        assert_eq!(step % 2, 1, "{width} {len}");
        assert!(step == 1 || !(width as usize).is_multiple_of(step), "{width} {len} {step}");
        assert!(len.div_ceil(step) >= STATS_SAMPLE_MIN, "{width} {len} {step}");
    }
    // A width equal to the natural step is moved off it.
    assert_ne!(stats_sample_step(43, 26_092_000), 43);
}

/// Release-mode timing on the 6248 x 4176 reference frame: `cargo test
/// --release -p platevault_pixels --test statistics -- --ignored`.
#[test]
#[ignore = "timing: run in release on a quiet host"]
fn reference_frame_u16_statistics_run_within_60_ms() {
    let mut rng = Rng(5);
    let count = 6248 * 4176;
    let frame = plane(6248, 4176, StoredSamples::U16(u16_noise(&mut rng, count)));
    let started = std::time::Instant::now();
    let stats = statistics(&frame);
    let elapsed = started.elapsed();
    eprintln!("statistics on the reference frame: {elapsed:?}");
    assert_eq!(stats.valid, count as u64);
    assert!(elapsed.as_millis() <= 60, "{elapsed:?}");
}
