// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The pixels wrapper of method `platevault.stars` version 1 on decoded images:
//! units, masks, CFA and multichannel refusal, cancel. The algorithm's own
//! qualification is in `crates/subframe-metrics/tests/measure.rs`.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::too_many_lines
)]

use std::sync::atomic::AtomicBool;

use platevault_pixels::fixtures::{quantize, Plateau, SyntheticFrame, SyntheticStar};
use platevault_pixels::measure::{
    measure, FrameMeasurement, Measurement, PlaneUnits, Star, StarMetrics, StarReason, StarState,
    StarWarning, METHOD,
};
use platevault_pixels::{
    ByteOrder, CfaEvidence, CfaSource, Container, DecodedImage, PixelError, Plane, PlaneKind,
    SampleFormat, Saturation, SaturationSource, Scaling, StructureEvidence,
};

const U16_SATURATION: Saturation =
    Saturation { level: Some(65535.0), source: SaturationSource::TypeMaximum };

fn plane(frame: &SyntheticFrame, format: SampleFormat, saturation: Saturation) -> Plane {
    Plane {
        width: frame.width,
        height: frame.height,
        kind: PlaneKind::Mono,
        samples: quantize(&frame.render(), format, Scaling::IDENTITY),
        scaling: Scaling::IDENTITY,
        blank: None,
        saturation,
    }
}

fn image(planes: Vec<Plane>) -> DecodedImage {
    let first = &planes[0];
    DecodedImage {
        container: Container::Fits,
        evidence: StructureEvidence {
            sample_format: first.samples.format(),
            geometry: vec![u64::from(first.width), u64::from(first.height)],
            byte_order: ByteOrder::Big,
            storage: None,
            compression: None,
            color_space: None,
            bounds: None,
        },
        planes,
    }
}

fn measured(image: &DecodedImage) -> FrameMeasurement {
    match measure(image, &AtomicBool::new(false)).unwrap() {
        Measurement::Measured(measurement) => measurement,
        other @ Measurement::Failed { .. } => panic!("expected a measurement, got {other:?}"),
    }
}

fn star_metrics(
    measurement: &FrameMeasurement,
) -> (u64, u64, Option<f64>, Option<f64>, Option<f64>) {
    match measurement.star_metrics {
        StarMetrics::Measured {
            star_count,
            fitted_star_count,
            fwhm_median,
            eccentricity_median,
            hfr_median,
        } => (star_count, fitted_star_count, fwhm_median, eccentricity_median, hfr_median),
        StarMetrics::Unavailable { reason } => panic!("star metrics unavailable: {reason}"),
    }
}

/// The nearest detected star within `radius` pixels of (x, y).
fn nearest(stars: &[Star], x: f64, y: f64, radius: f64) -> Option<&Star> {
    stars
        .iter()
        .filter(|star| (star.x - x).hypot(star.y - y) <= radius)
        .min_by(|a, b| (a.x - x).hypot(a.y - y).total_cmp(&(b.x - x).hypot(b.y - y)))
}

#[test]
fn masked_samples_are_counted_excluded_and_never_reported() {
    let star = |x, y| SyntheticStar {
        x,
        y,
        amplitude: 0.05,
        sigma_major: 2.0,
        sigma_minor: 1.8,
        angle_deg: 0.0,
    };
    let mut overrides =
        vec![(5, 5, f64::NAN), (6, 5, f64::NAN), (7, 5, f64::INFINITY), (8, 5, f64::NEG_INFINITY)];
    // Two masked samples inside the clean star's box: excluded with a warning.
    overrides.extend([(101, 99, f64::NAN), (99, 102, f64::INFINITY)]);
    // A star buried in NaN: more than 10 percent of its box is masked.
    for y in 192..206 {
        for x in 192..206 {
            if (x + y) % 3 == 0 {
                overrides.push((x, y, f64::NAN));
            }
        }
    }
    let frame = SyntheticFrame {
        stars: vec![star(100.0, 100.0), star(199.0, 199.0)],
        plateaus: vec![Plateau { x: 250, y: 40, width: 6, height: 6, value: 0.9 }],
        overrides,
        ..SyntheticFrame::new(300, 300, 71, 0.1, 0.001)
    };
    let saturation = Saturation { level: Some(0.8), source: SaturationSource::SaturateKeyword };
    let plane = plane(&frame, SampleFormat::F32, saturation);
    let counts = plane.mask_counts();
    let measurement = measured(&image(vec![plane]));
    assert_eq!(measurement.masks, counts);
    assert_eq!(measurement.masks.pos_inf, 2);
    assert_eq!(measurement.masks.neg_inf, 1);
    assert_eq!(measurement.masks.saturated, 36);
    assert!(measurement.masks.nan > 20);
    assert_eq!(measurement.units, PlaneUnits::DataUnit);
    let background = measurement.background_median.unwrap();
    assert!((background - 0.1).abs() < 0.0005, "background {background}");
    let clean = nearest(&measurement.stars, 100.0, 100.0, 1.5).expect("clean star");
    assert_eq!(clean.state, StarState::Fitted);
    assert!(clean.warnings.contains(&StarWarning::MaskedSamplesExcluded));
    let buried = nearest(&measurement.stars, 199.0, 199.0, 2.0).expect("buried star");
    assert_eq!(buried.state, StarState::Failed);
    assert!(buried.reasons.contains(&StarReason::TooManyMaskedSamples));
    let mut reported = vec![background, measurement.background_noise.unwrap()];
    for star in &measurement.stars {
        reported.extend([star.x, star.y, star.peak, star.flux, star.local_background]);
        if let Some(shape) = star.shape {
            reported.extend([
                shape.fwhm,
                shape.fwhm_major,
                shape.fwhm_minor,
                shape.eccentricity,
                shape.position_angle_deg,
                shape.hfr,
            ]);
        }
    }
    let (_, _, fwhm, eccentricity, hfr) = star_metrics(&measurement);
    reported.extend([fwhm, eccentricity, hfr].into_iter().flatten());
    for value in reported {
        assert!(value.is_finite(), "non-finite output {value}");
        assert!((value - 0.9_f32 as f64).abs() > 1e-9, "plateau value reported");
    }
}

#[test]
fn cfa_mosaics_report_background_only_and_multichannel_images_fail() {
    let frame = SyntheticFrame {
        stars: vec![SyntheticStar {
            x: 60.0,
            y: 60.0,
            amplitude: 4000.0,
            sigma_major: 2.0,
            sigma_minor: 2.0,
            angle_deg: 0.0,
        }],
        cfa: Some(platevault_pixels::fixtures::CfaModulation { gains: [1.0, 0.6, 0.6, 0.3] }),
        ..SyntheticFrame::new(128, 128, 81, 1000.0, 10.0)
    };
    let mut mosaic = plane(&frame, SampleFormat::U16, U16_SATURATION);
    mosaic.kind = PlaneKind::CfaMosaic(CfaEvidence {
        pattern: Some("RGGB".into()),
        x_offset: Some(0),
        y_offset: Some(0),
        row_order: None,
        source: CfaSource::BayerpatKeyword,
    });
    let measurement = measured(&image(vec![mosaic]));
    assert!(measurement.background_median.is_some() && measurement.background_noise.is_some());
    assert!(matches!(
        measurement.star_metrics,
        StarMetrics::Unavailable { reason: "cfa_star_metrics_unqualified" }
    ));
    assert_eq!(measurement.stars, [] as [platevault_pixels::measure::Star; 0]);
    assert_eq!(measurement.plane, 0);

    let channels: Vec<Plane> = (0..3)
        .map(|index| {
            let mut channel = plane(
                &SyntheticFrame::new(32, 32, 90 + index, 1000.0, 10.0),
                SampleFormat::U16,
                U16_SATURATION,
            );
            channel.kind = PlaneKind::Channel {
                index: index as u32,
                count: 3,
                color_space: Some("RGB".into()),
            };
            channel
        })
        .collect();
    match measure(&image(channels), &AtomicBool::new(false)).unwrap() {
        Measurement::Failed { reason, .. } => assert_eq!(reason, "multichannel_unqualified"),
        other @ Measurement::Measured(_) => panic!("expected failure, got {other:?}"),
    }
}

#[test]
fn the_wrapper_is_deterministic_cancelable_and_reports_units() {
    let frame = SyntheticFrame {
        stars: vec![SyntheticStar {
            x: 64.0,
            y: 64.0,
            amplitude: 800.0,
            sigma_major: 2.2,
            sigma_minor: 1.6,
            angle_deg: 11.0,
        }],
        ..SyntheticFrame::new(128, 128, 91, 1000.0, 10.0)
    };
    let image = image(vec![plane(&frame, SampleFormat::U16, U16_SATURATION)]);
    let first = measure(&image, &AtomicBool::new(false)).unwrap();
    assert_eq!(first, measure(&image, &AtomicBool::new(false)).unwrap());
    assert!(matches!(measure(&image, &AtomicBool::new(true)), Err(PixelError::Canceled)));
    assert_eq!(measured(&image).units, PlaneUnits::Dn);
    assert_eq!((METHOD.name, METHOD.version), ("platevault.stars", 2));
}
