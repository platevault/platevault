// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Whole-image SNR `snr_mean_mrs` (PIX-FR-20, PIX-AC-43 to PIX-AC-47). The
//! frames are seeded synthetic frames; the tests check flags and maths within
//! the spec tolerances, never exact floats.
#![allow(
    missing_docs,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::indexing_slicing
)]

use std::sync::atomic::AtomicBool;

use subframe_metrics::fixtures::{Gradient, SeededRng, Streak, SyntheticFrame, SyntheticStar};
use subframe_metrics::{
    measure, whole_image_snr, Category, Layout, Params, Samples, SnrInvalid, WholeImageSnr,
};

const SIDE: u32 = 512;

struct Plane {
    width: u32,
    height: u32,
    values: Vec<f64>,
}

impl Plane {
    fn new(frame: &SyntheticFrame) -> Self {
        Self::from_values(frame.width, frame.height, frame.render())
    }

    fn from_values(width: u32, height: u32, values: Vec<f64>) -> Self {
        Self { width, height, values }
    }
}

impl Samples for Plane {
    fn width(&self) -> u32 {
        self.width
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn layout(&self) -> Layout {
        Layout::Mono
    }
    fn saturation_known(&self) -> bool {
        false
    }
    fn value_at(&self, index: usize) -> (f64, Category) {
        (self.values[index], Category::Valid)
    }
}

fn snr(plane: &Plane) -> WholeImageSnr {
    whole_image_snr(plane, &AtomicBool::new(false)).unwrap().expect("a measurable plane")
}

fn blob(amplitude: f64) -> SyntheticStar {
    SyntheticStar {
        x: 256.0,
        y: 256.0,
        amplitude,
        sigma_major: 60.0,
        sigma_minor: 60.0,
        angle_deg: 0.0,
    }
}

fn frame(sigma: f64, seed: u64) -> SyntheticFrame {
    SyntheticFrame::new(SIDE, SIDE, seed, 1000.0, sigma)
}

fn with_blob(sigma: f64, seed: u64, amplitude: f64) -> SyntheticFrame {
    let mut f = frame(sigma, seed);
    f.stars.push(blob(amplitude));
    f
}

/// Separable Gaussian blur with clamped edges.
fn blur(plane: &Plane, sigma: f64) -> Plane {
    let radius = (4.0 * sigma).ceil() as isize;
    let kernel: Vec<f64> =
        (-radius..=radius).map(|k| (-((k * k) as f64) / (2.0 * sigma * sigma)).exp()).collect();
    let total: f64 = kernel.iter().sum();
    let (w, h) = (plane.width as isize, plane.height as isize);
    let pass = |src: &[f64], dx: isize, dy: isize| -> Vec<f64> {
        (0..h * w)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                kernel
                    .iter()
                    .enumerate()
                    .map(|(k, c)| {
                        let o = k as isize - radius;
                        let xx = (x + dx * o).clamp(0, w - 1);
                        let yy = (y + dy * o).clamp(0, h - 1);
                        c * src[(yy * w + xx) as usize]
                    })
                    .sum::<f64>()
                    / total
            })
            .collect()
    };
    Plane::from_values(plane.width, plane.height, pass(&pass(&plane.values, 1, 0), 0, 1))
}

/// Mean minus median of the rendered frame, from the plain definition and
/// independent of the crate: the signal the SNR must divide by the true sigma.
fn known_signal(values: Vec<f64>) -> f64 {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let mut sorted = values;
    sorted.sort_unstable_by(f64::total_cmp);
    mean - f64::midpoint(sorted[sorted.len() / 2 - 1], sorted[sorted.len() / 2])
}

#[test]
fn flat_sky_reads_its_noise_and_zero_snr() {
    for (sigma, seed) in [(1.0, 1), (10.0, 2), (100.0, 3)] {
        let s = snr(&Plane::new(&frame(sigma, seed)));
        assert!((s.noise / sigma - 1.0).abs() < 0.03, "noise {} for sigma {sigma}", s.noise);
        assert!(s.snr_mean_mrs.abs() < 0.05, "snr {}", s.snr_mean_mrs);
        assert!((s.sky - 1000.0).abs() < 0.1 * sigma + 0.01);
        assert_eq!(s.invalid, Some(SnrInvalid::NoSignal));
    }
}

#[test]
fn a_nebula_blob_reads_the_known_snr() {
    let sigma = 10.0;
    let f = with_blob(sigma, 5, 60.0);
    let expected = known_signal(f.render()) / sigma;
    let s = snr(&Plane::new(&f));
    assert!(s.valid(), "{s:?}");
    assert!((s.snr_mean_mrs / expected - 1.0).abs() < 0.05, "{} vs {expected}", s.snr_mean_mrs);
}

#[test]
fn the_mean_of_four_noise_draws_reads_twice_the_snr() {
    // A bright blob keeps the median's noise smear small against the signal.
    let draws: Vec<Vec<f64>> = (10..14).map(|seed| with_blob(10.0, seed, 600.0).render()).collect();
    let mean: Vec<f64> =
        (0..draws[0].len()).map(|i| draws.iter().map(|d| d[i]).sum::<f64>() / 4.0).collect();
    let single = snr(&Plane::from_values(SIDE, SIDE, draws[0].clone()));
    let stacked = snr(&Plane::from_values(SIDE, SIDE, mean));
    let ratio = stacked.snr_mean_mrs / single.snr_mean_mrs;
    assert!((ratio / 2.0 - 1.0).abs() < 0.1, "{ratio}");
}

/// Poisson-like frame: sky and blob counts with variance equal to the mean.
fn counts(seed: u64) -> Vec<f64> {
    let mut f = frame(0.0, seed);
    f.background = 100.0;
    f.stars.push(blob(600.0));
    let mut rng = SeededRng::new(seed);
    f.render().iter().map(|lambda| lambda + lambda.sqrt() * rng.gaussian()).collect()
}

#[test]
fn thinning_to_seventy_percent_scales_snr_by_the_square_root() {
    let full = counts(21);
    let mut rng = SeededRng::new(99);
    let thin: Vec<f64> =
        full.iter().map(|x| 0.7 * x + (0.7 * 0.3 * x).sqrt() * rng.gaussian()).collect();
    let a = snr(&Plane::from_values(SIDE, SIDE, full));
    let b = snr(&Plane::from_values(SIDE, SIDE, thin));
    let ratio = b.snr_mean_mrs / a.snr_mean_mrs;
    assert!((ratio - 0.84).abs() < 0.03, "ratio {ratio}");
}

#[test]
fn added_noise_scales_snr_with_the_noise_ratio() {
    let base = with_blob(2.0, 31, 3000.0).render();
    let with_extra = |extra: f64| {
        let mut rng = SeededRng::new(77);
        let draw: Vec<f64> = base.iter().map(|_| rng.gaussian()).collect();
        let values: Vec<f64> = base.iter().zip(&draw).map(|(v, g)| v + extra * g).collect();
        let signal = known_signal(values.clone());
        (snr(&Plane::from_values(SIDE, SIDE, values)), signal)
    };
    let ((small, small_signal), (large, large_signal)) = (with_extra(20.0), with_extra(40.0));
    // SNR over signal is 1/noise, so small over large is large noise over small noise.
    let noise_ratio = (small.snr_mean_mrs / small_signal) / (large.snr_mean_mrs / large_signal);
    let expected =
        (2.0_f64.powi(2) + 40.0_f64.powi(2)).sqrt() / (2.0_f64.powi(2) + 20.0_f64.powi(2)).sqrt();
    assert!((noise_ratio / expected - 1.0).abs() < 0.02, "{noise_ratio} vs {expected}");
}

#[test]
fn the_parts_are_stored_and_a_signal_below_a_tenth_of_noise_is_invalid() {
    let s = snr(&Plane::new(&with_blob(10.0, 5, 60.0)));
    assert!((s.snr_mean_mrs - s.signal / s.noise).abs() < 1e-12);
    assert!(s.sky > 990.0 && s.noise > 9.0 && s.signal > 0.0);
    let flat = snr(&Plane::new(&frame(10.0, 5)));
    assert_eq!(flat.invalid.map(SnrInvalid::reason), Some("no signal"));
}

#[test]
fn a_strong_gradient_is_invalid_and_a_weak_one_is_not() {
    let gradient = |units: f64| {
        let mut f = with_blob(10.0, 5, 60.0);
        f.gradient = Some(Gradient { across_x: units * 10.0, across_y: 0.0 });
        snr(&Plane::new(&f))
    };
    assert!(gradient(0.0).valid());
    assert!(gradient(2.0).valid(), "{:?}", gradient(2.0));
    assert_eq!(gradient(10.0).invalid.map(SnrInvalid::reason), Some("strong gradient"));
}

#[test]
fn blurred_noise_is_correlated_and_unblurred_noise_is_not() {
    let plane = Plane::new(&with_blob(10.0, 5, 60.0));
    assert!(snr(&plane).valid());
    assert_eq!(snr(&blur(&plane, 1.5)).invalid.map(SnrInvalid::reason), Some("correlated noise"));
}

#[test]
fn a_bright_trail_over_a_third_of_a_percent_is_invalid() {
    let mut f = frame(10.0, 5);
    // Two rows of 400 samples: 0.305% of 512 x 512.
    for y in [100, 101] {
        f.streaks.push(Streak { x: 50, y, length: 400, horizontal: true, value: 2000.0 });
    }
    let s = snr(&Plane::new(&f));
    assert_eq!(s.invalid.map(SnrInvalid::reason), Some("trail or bright artefact"), "{s:?}");
}

#[test]
fn the_frame_measurement_carries_the_snr() {
    let plane = Plane::new(&with_blob(10.0, 5, 60.0));
    let m = measure(&plane, &Params::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(m.whole_image_snr, Some(snr(&plane)));
}
