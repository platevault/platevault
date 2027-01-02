// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Golden record of method `platevault.stars` version 2 on seeded fixture
//! frames (ADR 0011). Each block of `tests/golden/measure-v2.txt` is a frame
//! name and the `{:?}` text of its `FrameMeasurement`; `f64` Debug text
//! round-trips, so equality is exact. Only a change of numeric output, with a
//! method version rise, may regenerate the file (`UPDATE_GOLDEN=1`).
#![allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::fmt::Write as _;
use std::sync::atomic::AtomicBool;

use platevault_pixels::fixtures::{
    quantize, CfaModulation, Plateau, SyntheticFrame, SyntheticStar,
};
use platevault_pixels::measure::{measure, Measurement};
use platevault_pixels::{
    ByteOrder, CfaEvidence, CfaSource, Container, DecodedImage, Plane, PlaneKind, SampleFormat,
    Saturation, SaturationSource, Scaling, StructureEvidence,
};

const GOLDEN: &str = "tests/golden/measure-v2.txt";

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

fn image(plane: Plane) -> DecodedImage {
    DecodedImage {
        container: Container::Fits,
        evidence: StructureEvidence {
            sample_format: plane.samples.format(),
            geometry: vec![u64::from(plane.width), u64::from(plane.height)],
            byte_order: ByteOrder::Big,
            storage: None,
            compression: None,
            color_space: None,
            bounds: None,
        },
        planes: vec![plane],
    }
}

fn star(
    x: f64,
    y: f64,
    amplitude: f64,
    sigma_major: f64,
    sigma_minor: f64,
    angle: f64,
) -> SyntheticStar {
    SyntheticStar { x, y, amplitude, sigma_major, sigma_minor, angle_deg: angle }
}

fn star_field(count: usize) -> Vec<SyntheticStar> {
    (0..count)
        .map(|i| {
            let column = (i % 4) as f64;
            let row = (i / 4) as f64;
            let jitter = ((i * 7919) % 100) as f64 / 100.0;
            star(
                32.0 + column * 64.0 + jitter,
                32.0 + row * 64.0 + 0.4 - jitter * 0.5,
                2000.0 + 1500.0 * i as f64,
                1.6 + (i % 5) as f64 * 0.25,
                1.4 + (i % 3) as f64 * 0.2,
                17.0 * i as f64,
            )
        })
        .collect()
}

fn frames() -> Vec<(&'static str, DecodedImage)> {
    let u16_saturation = Saturation { level: Some(65535.0), source: SaturationSource::TypeMaximum };
    let unknown = Saturation { level: None, source: SaturationSource::TypeMaximum };
    let mut out = Vec::new();

    let stars = SyntheticFrame {
        stars: star_field(12),
        hot_pixels: vec![(10, 10, 30000.0), (150, 90, 25000.0)],
        ..SyntheticFrame::new(256, 192, 21, 1000.0, 10.0)
    };
    out.push(("u16-star-field", image(plane(&stars, SampleFormat::U16, u16_saturation))));

    let clipped = SyntheticFrame {
        stars: vec![
            star(40.0, 40.0, 70000.0, 2.0, 2.0, 0.0),
            star(100.0, 60.0, 5000.0, 2.0, 1.8, 30.0),
        ],
        clip: Some(65535.0),
        ..SyntheticFrame::new(160, 128, 22, 1000.0, 10.0)
    };
    out.push(("u16-clipped-star", image(plane(&clipped, SampleFormat::U16, u16_saturation))));

    let noiseless = SyntheticFrame {
        stars: vec![star(50.0, 50.0, 3000.0, 2.0, 2.0, 0.0)],
        ..SyntheticFrame::new(100, 100, 23, 500.0, 0.0)
    };
    out.push(("u16-noiseless", image(plane(&noiseless, SampleFormat::U16, unknown))));

    let mut overrides = vec![(5, 5, f64::NAN), (6, 5, f64::INFINITY), (7, 5, f64::NEG_INFINITY)];
    overrides.extend([(101, 99, f64::NAN), (99, 102, f64::INFINITY)]);
    let masked = SyntheticFrame {
        stars: vec![
            star(100.0, 100.0, 0.05, 2.0, 1.8, 0.0),
            star(199.0, 199.0, 0.05, 2.0, 1.8, 0.0),
        ],
        plateaus: vec![Plateau { x: 250, y: 40, width: 6, height: 6, value: 0.9 }],
        overrides,
        ..SyntheticFrame::new(300, 300, 71, 0.1, 0.001)
    };
    let f32_saturation = Saturation { level: Some(0.8), source: SaturationSource::SaturateKeyword };
    out.push(("f32-masked", image(plane(&masked, SampleFormat::F32, f32_saturation))));

    let cfa = SyntheticFrame {
        stars: vec![star(60.0, 60.0, 4000.0, 2.0, 2.0, 0.0)],
        cfa: Some(CfaModulation { gains: [1.0, 0.6, 0.6, 0.3] }),
        ..SyntheticFrame::new(128, 128, 81, 1000.0, 10.0)
    };
    let mut mosaic = plane(&cfa, SampleFormat::U16, u16_saturation);
    mosaic.kind = PlaneKind::CfaMosaic(CfaEvidence {
        pattern: Some("RGGB".into()),
        x_offset: Some(0),
        y_offset: Some(0),
        row_order: None,
        source: CfaSource::BayerpatKeyword,
    });
    out.push(("u16-cfa-mosaic", image(mosaic)));
    out
}

fn record() -> String {
    let mut text = String::new();
    for (name, image) in frames() {
        let result = measure(&image, &AtomicBool::new(false)).expect("not canceled");
        let Measurement::Measured(measurement) = result else {
            panic!("{name}: expected a measurement");
        };
        writeln!(text, "== {name}\n{measurement:?}").expect("write to String");
    }
    text
}

/// The first difference between `actual` and the golden `expected`, or `None`
/// when they match. The record was written on Linux, where it must match byte
/// for byte. The fixtures and the star fit call `exp`, `sin`, `cos` and
/// `atan2` of the platform's libm, whose last digits differ on macOS and
/// Windows, so there every non-number token must match exactly and every
/// number to 1e-9 of the larger of both values and 1.0.
fn first_difference(actual: &str, expected: &str) -> Option<String> {
    if cfg!(target_os = "linux") {
        return (actual != expected).then(|| "bytes differ on Linux".to_owned());
    }
    let (a_tokens, e_tokens) = (tokens(actual), tokens(expected));
    for (index, (a, e)) in a_tokens.iter().zip(&e_tokens).enumerate() {
        // Equal text first: `nan` parses to NaN, which is never within a bound.
        let same = a == e
            || match (a.parse::<f64>(), e.parse::<f64>()) {
                (Ok(a), Ok(e)) => (a - e).abs() <= 1e-9 * a.abs().max(e.abs()).max(1.0),
                _ => a == e,
            };
        if !same {
            return Some(format!("token {index}: actual {a:?}, expected {e:?}"));
        }
    }
    (a_tokens.len() != e_tokens.len()).then(|| {
        format!("token counts differ: actual {}, expected {}", a_tokens.len(), e_tokens.len())
    })
}

/// `text` cut into words and the single delimiter characters between them.
fn tokens(text: &str) -> Vec<&str> {
    let is_delimiter = |c: char| " ,:{}[]()\n".contains(c);
    let mut out = Vec::new();
    let mut start = 0;
    for (at, c) in text.char_indices() {
        if is_delimiter(c) {
            if start < at {
                out.push(&text[start..at]);
            }
            out.push(&text[at..at + c.len_utf8()]);
            start = at + c.len_utf8();
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

#[test]
fn measurements_equal_the_golden_record_byte_for_byte() {
    let actual = record();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(GOLDEN, &actual).expect("write golden record");
    }
    // A Windows checkout may turn the record's line ends into CRLF.
    let expected =
        std::fs::read_to_string(GOLDEN).expect("golden record present").replace("\r\n", "\n");
    if let Some(difference) = first_difference(&actual, &expected) {
        panic!("measurement differs from {GOLDEN}: {difference}");
    }
    // The record is only evidence when it holds fitted stars.
    assert!(expected.contains("state: Fitted"), "golden record has no fitted star");
}
