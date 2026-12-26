// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmark of the colour preview pipeline (PIX-FR-29, PIX-AC-40):
//! statistics, then the fused super-pixel debayer, bin and stretch of a seeded
//! u16 RGGB frame to its level 1 tile.
//!
//! The plane is 2048 x 1365, the single-thread kernel size PIX-FR-29 names for
//! simulation mode, so the run stays short under instruction counting. The
//! reference 6248 x 4176 frame (1562 x 1044 tile) is the same code at three
//! times the side. The benchmark counts instructions and asserts no time; the
//! 250 ms flag of PIX-FR-29 is checked on a recorded run, not here.

use divan::black_box;
use platevault_pixels::display::{render_colour_tile, statistics, Region, Stretch};
use platevault_pixels::{
    CfaEvidence, CfaSource, Plane, PlaneKind, Saturation, SaturationSource, Scaling, StoredSamples,
};

fn main() {
    divan::main();
}

const WIDTH: u32 = 2048;
const HEIGHT: u32 = 1365;
/// Cells per axis, halved once more by level 1.
const TILE: Region = Region { x: 0, y: 0, width: 512, height: 341 };

/// A seeded RGGB frame: a smooth gradient plus a linear-congruential noise,
/// below the saturation level, with no blank sample.
fn frame() -> Plane {
    let mut state = 0x2545_F491_u32;
    let samples = (0..WIDTH * HEIGHT)
        .map(|i| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let gradient = (i % WIDTH) / 4 + (i / WIDTH) / 4;
            u16::try_from(1000 + gradient + (state >> 24)).expect("below 65536")
        })
        .collect();
    Plane {
        width: WIDTH,
        height: HEIGHT,
        kind: PlaneKind::CfaMosaic(CfaEvidence {
            pattern: Some("RGGB".into()),
            x_offset: None,
            y_offset: None,
            row_order: None,
            source: CfaSource::BayerpatKeyword,
        }),
        samples: StoredSamples::U16(samples),
        scaling: Scaling::IDENTITY,
        blank: Some(0),
        saturation: Saturation { level: Some(65535.0), source: SaturationSource::TypeMaximum },
    }
}

#[divan::bench]
fn colour_preview_statistics_debayer_bin_stretch(bencher: divan::Bencher) {
    bencher.with_inputs(frame).bench_values(|plane| {
        let stats = statistics(&plane);
        render_colour_tile(black_box(&plane), &stats, TILE, 1, &Stretch::Auto)
            .expect("a colour tile")
    });
}
