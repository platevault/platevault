// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Background noise of method `platevault.stars` version 2 (PIX-FR-19,
//! PIX-AC-23 to PIX-AC-25, PIX-AC-27): the pair-difference estimator stays
//! correct on integer data, gradients and constant planes.
#![allow(clippy::cast_precision_loss)]

use std::sync::atomic::AtomicBool;

use subframe_metrics::fixtures::{CfaModulation, Gradient, SyntheticFrame};
use subframe_metrics::stats::{mad_in_place, median_in_place, valid_values};
use subframe_metrics::{measure, Category, Layout, Params, Samples, MAD_TO_SIGMA};

struct Plane {
    width: u32,
    height: u32,
    layout: Layout,
    values: Vec<(f64, Category)>,
}

impl Plane {
    fn new(frame: &SyntheticFrame, quantise: impl Fn(f64) -> f64) -> Self {
        let values =
            frame.render().into_iter().map(|value| (quantise(value), Category::Valid)).collect();
        Self { width: frame.width, height: frame.height, layout: Layout::Mono, values }
    }

    /// Float samples, as rendered.
    fn float(frame: &SyntheticFrame) -> Self {
        Self::new(frame, |value| value)
    }

    /// Unsigned 16-bit integers, as a camera stores them.
    fn u16(frame: &SyntheticFrame) -> Self {
        Self::new(frame, |value| value.round().clamp(0.0, 65535.0))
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
        self.layout
    }
    fn saturation_known(&self) -> bool {
        false
    }
    fn value_at(&self, index: usize) -> (f64, Category) {
        self.values[index]
    }
}

fn noise(plane: &Plane) -> Option<f64> {
    measure(plane, &Params::default(), &AtomicBool::new(false)).unwrap().background_noise
}

#[test]
fn a_mosaic_reports_the_noise_of_each_phase_and_their_median() {
    // PIX-AC-26: the fixture applies each gain to signal and noise.
    let frame = SyntheticFrame {
        cfa: Some(CfaModulation { gains: [1.0, 1.3, 1.3, 0.8] }),
        ..SyntheticFrame::new(512, 512, 38, 1000.0, 10.0)
    };
    let mut plane = Plane::float(&frame);
    plane.layout = Layout::Mosaic2x2;
    let measurement = measure(&plane, &Params::default(), &AtomicBool::new(false)).unwrap();
    let phases = measurement.phase_noise.expect("a mosaic records its phases");
    for (phase, (measured, expected)) in phases.iter().zip([10.0, 13.0, 13.0, 8.0]).enumerate() {
        assert_within(Some(*measured), expected, 0.03, &format!("phase {phase}"));
    }
    let mut sorted = phases;
    sorted.sort_by(f64::total_cmp);
    let median = f64::midpoint(sorted[1], sorted[2]);
    assert_eq!(measurement.background_noise, Some(median));
    assert_within(Some(median), 11.5, 0.03, "frame noise");
    // A mono plane records no phases.
    assert_eq!(
        measure(&Plane::float(&frame), &Params::default(), &AtomicBool::new(false))
            .unwrap()
            .phase_noise,
        None
    );
}

fn assert_within(actual: Option<f64>, expected: f64, tolerance: f64, what: &str) {
    let actual = actual.unwrap_or_else(|| panic!("{what}: noise not measured"));
    assert!(
        (actual - expected).abs() <= tolerance * expected,
        "{what}: {actual} is not within {tolerance} of {expected}"
    );
}

#[test]
fn float_noise_is_within_1_percent_of_sigma() {
    for sigma in [0.3, 1.0, 10.0, 100.0] {
        let frame = SyntheticFrame::new(512, 512, 31, 1000.0, sigma);
        assert_within(noise(&Plane::float(&frame)), sigma, 0.01, &format!("float sigma {sigma}"));
    }
}

#[test]
fn integer_noise_is_within_3_percent_and_never_zero() {
    // PIX-AC-24: 3% from sigma 0.5 up. Rounding to integers adds 1/12 to the
    // variance and bends the density inside a bin, so the plain interpolated
    // median reads 8% high at sigma 1 and 14% at 0.7; the estimator inverts a
    // model of the rounding above a median of 0.75 steps. Below that the
    // background's position between two integers decides what the median
    // reads, so sigma 0.3 keeps the loose bound.
    for (sigma, tolerance) in
        [(0.3, 0.10), (0.5, 0.03), (0.7, 0.03), (1.0, 0.03), (2.0, 0.03), (3.0, 0.03), (10.0, 0.03)]
    {
        let frame = SyntheticFrame::new(512, 512, 32, 1000.0, sigma);
        let measured = noise(&Plane::u16(&frame));
        assert!(measured.is_some_and(|noise| noise > 0.0), "u16 sigma {sigma}: {measured:?}");
        assert_within(measured, sigma, tolerance, &format!("u16 sigma {sigma}"));
    }
    // 12-bit data scaled by 16: raw sigma 2 is 32 DN, on a lattice of step 16.
    let frame = SyntheticFrame::new(512, 512, 33, 16000.0, 32.0);
    let scaled = Plane::new(&frame, |value| (value / 16.0).round() * 16.0);
    assert_within(noise(&scaled), 32.0, 0.03, "12-bit scaled by 16");
}

#[test]
fn a_gradient_does_not_inflate_the_noise_and_the_whole_frame_mad_does() {
    let frame = SyntheticFrame {
        gradient: Some(Gradient { across_x: 100.0, across_y: 0.0 }),
        ..SyntheticFrame::new(512, 512, 34, 1000.0, 10.0)
    };
    let plane = Plane::float(&frame);
    assert_within(noise(&plane), 10.0, 0.03, "gradient");
    // The estimator this one replaces: the MAD of every sample, as in version 1.
    let mut values = valid_values(&plane);
    let center = median_in_place(&mut values).unwrap();
    let whole_frame = MAD_TO_SIGMA * mad_in_place(&mut values, center).unwrap();
    assert!((whole_frame - 10.0).abs() > 0.03 * 10.0, "whole-frame MAD {whole_frame}");
}

#[test]
fn constant_and_fully_masked_planes_have_no_noise() {
    let flat = SyntheticFrame::new(64, 64, 35, 500.0, 0.0);
    assert_eq!(noise(&Plane::float(&flat)), None);
    assert_eq!(noise(&Plane::u16(&flat)), None);
    let mut masked = Plane::float(&SyntheticFrame::new(64, 64, 36, 500.0, 10.0));
    masked.values.iter_mut().for_each(|value| value.1 = Category::Saturated);
    assert_eq!(noise(&masked), None);
}

#[test]
fn the_same_bytes_give_the_same_noise() {
    let frame = SyntheticFrame::new(128, 128, 37, 1000.0, 1.0);
    assert_eq!(noise(&Plane::u16(&frame)), noise(&Plane::u16(&frame)));
}
