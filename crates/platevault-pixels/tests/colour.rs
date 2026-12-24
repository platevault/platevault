// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The display-only colour tile: 2x2 super-pixel debayer of a CFA mosaic
//! (PIX-FR-24, PIX-FR-25, PIX-AC-35, PIX-AC-36).

use platevault_pixels::display::{
    colour_grid, render_colour_tile, PlaneStatistics, Region, Stretch,
};
use platevault_pixels::{
    CfaChannel, CfaEvidence, CfaSource, PixelError, Plane, PlaneKind, Saturation, SaturationSource,
    Scaling, StoredSamples,
};

const LINEAR: Stretch = Stretch::Linear { black: 0.0, white: 255.0 };
const NO_STATS: PlaneStatistics =
    PlaneStatistics { valid: 0, min: None, max: None, median: None, mad: None };

fn evidence(pattern: &str, x: Option<i64>, y: Option<i64>, order: Option<&str>) -> CfaEvidence {
    CfaEvidence {
        pattern: Some(pattern.into()),
        x_offset: x,
        y_offset: y,
        row_order: order.map(Into::into),
        source: CfaSource::BayerpatKeyword,
    }
}

fn plane(width: u32, height: u32, samples: StoredSamples, cfa: CfaEvidence) -> Plane {
    Plane {
        width,
        height,
        kind: PlaneKind::CfaMosaic(cfa),
        samples,
        scaling: Scaling::IDENTITY,
        blank: Some(0),
        saturation: Saturation { level: Some(100.0), source: SaturationSource::TypeMaximum },
    }
}

/// 4x4 mosaic with the value `2 * (4y + x + 1)` at (x, y).
fn ramp(cfa: CfaEvidence) -> Plane {
    let values = (0..16_u16).map(|i| 2 * (i + 1)).collect();
    plane(4, 4, StoredSamples::U16(values), cfa)
}

fn render(plane: &Plane, level: u8) -> (Vec<u8>, Option<Vec<u8>>) {
    let (width, height) = colour_grid(plane, level).expect("a colour grid");
    let tile =
        render_colour_tile(plane, &NO_STATS, Region { x: 0, y: 0, width, height }, level, &LINEAR)
            .expect("a tile");
    assert_eq!(tile.channels, 3);
    assert_eq!(tile.data.len(), width as usize * height as usize * 3);
    (tile.data, tile.masks)
}

#[test]
fn each_pattern_gives_hand_computed_rgb_at_level_0() {
    // Cell top-left values are 2, 6, 18, 22; a cell holds a, a+2 / a+8, a+10.
    let cases: [(&str, [u8; 12]); 4] = [
        ("RGGB", [2, 7, 12, 6, 11, 16, 18, 23, 28, 22, 27, 32]),
        ("BGGR", [12, 7, 2, 16, 11, 6, 28, 23, 18, 32, 27, 22]),
        ("GRBG", [4, 7, 10, 8, 11, 14, 20, 23, 26, 24, 27, 30]),
        ("GBRG", [10, 7, 4, 14, 11, 8, 26, 23, 20, 30, 27, 24]),
    ];
    for (pattern, expected) in cases {
        let (data, masks) = render(&ramp(evidence(pattern, None, None, None)), 0);
        assert_eq!(data, expected, "{pattern}");
        assert_eq!(masks, None, "{pattern}");
    }
}

#[test]
fn offsets_and_row_order_shift_the_cells() {
    let rggb = |x, y, order| render(&ramp(evidence("RGGB", x, y, order)), 0).0;
    assert_eq!(rggb(Some(1), Some(0), None), [4, 9, 14, 20, 25, 30]);
    assert_eq!(rggb(Some(0), Some(1), None), [10, 15, 20, 14, 19, 24]);
    assert_eq!(rggb(Some(1), Some(1), None), [12, 17, 22]);
    // A bottom-up ROWORDER flips the row phase.
    assert_eq!(rggb(None, None, Some("BOTTOM-UP")), rggb(None, Some(1), None));
    assert_eq!(rggb(None, Some(1), Some(" bottom-up ")), rggb(None, None, None));
    assert_eq!(rggb(None, None, Some("TOP-DOWN")), rggb(None, None, None));
}

#[test]
fn hostile_offsets_reduce_modulo_two() {
    let rggb = |x, y| render(&ramp(evidence("RGGB", Some(x), Some(y), None)), 0).0;
    assert_eq!(rggb(i64::MIN, i64::MAX), rggb(0, 1));
    assert_eq!(rggb(-1, -2), rggb(1, 0));
}

#[test]
fn a_nan_or_saturated_member_flags_its_pixel() {
    let mut values: Vec<f32> = (0..16_u8).map(|i| f32::from(2 * (i + 1))).collect();
    values[1] = f32::NAN; // cell 0, a green site
    values[7] = 200.0; // cell 1, the blue site: saturated at 100
    values[10] = f32::NAN; // cell 3, the red site
    values[15] = 200.0; // cell 3, the blue site: NaN outranks saturated
    let mosaic = plane(4, 4, StoredSamples::F32(values), evidence("RGGB", None, None, None));
    let (data, masks) = render(&mosaic, 0);
    // The NaN green drops out of the mean; an all-invalid channel renders 0.
    assert_eq!(data, [2, 10, 12, 6, 11, 0, 18, 23, 28, 0, 27, 0]);
    assert_eq!(masks, Some(vec![1, 5, 0, 1]));
}

#[test]
fn a_blank_cell_shows_masked_with_the_blank_code() {
    let mut values: Vec<u16> = (0..16_u16).map(|i| 2 * (i + 1)).collect();
    for index in [8, 9, 12, 13] {
        values[index] = 0; // the BLANK value
    }
    let mosaic = plane(4, 4, StoredSamples::U16(values), evidence("RGGB", None, None, None));
    let (data, masks) = render(&mosaic, 0);
    assert_eq!(data[6..9], [0, 0, 0]);
    assert_eq!(masks, Some(vec![0, 0, 4, 0]));
}

#[test]
fn level_1_means_each_channel_over_the_valid_cells() {
    let (data, masks) = render(&ramp(evidence("RGGB", None, None, None)), 1);
    assert_eq!(data, [12, 17, 22]);
    assert_eq!(masks, None);
}

#[test]
fn the_reference_frame_renders_to_1562_by_1044() {
    // Only the geometry is read: no samples are decoded.
    let reference =
        plane(6248, 4176, StoredSamples::U8(Vec::new()), evidence("RGGB", None, None, None));
    assert_eq!(colour_grid(&reference, 0), Some((3124, 2088)));
    assert_eq!(colour_grid(&reference, 1), Some((1562, 1044)));
}

#[test]
fn a_plane_without_a_supported_pattern_stays_gray() {
    let region = Region { x: 0, y: 0, width: 1, height: 1 };
    for pattern in ["XXXX", "RGB", "", "RGGBB"] {
        let mosaic = ramp(evidence(pattern, None, None, None));
        assert_eq!(colour_grid(&mosaic, 0), None, "{pattern:?}");
        assert!(matches!(
            render_colour_tile(&mosaic, &NO_STATS, region, 0, &LINEAR),
            Err(PixelError::Unsupported(_))
        ));
    }
    let mut mono = ramp(evidence("RGGB", None, None, None));
    mono.kind = PlaneKind::Mono;
    assert_eq!(colour_grid(&mono, 0), None);
}

#[test]
fn hostile_dimensions_are_errors_not_panics() {
    let region = Region { x: 0, y: 0, width: 1024, height: 1024 };
    let huge = plane(
        u32::MAX,
        u32::MAX,
        StoredSamples::U16(Vec::new()),
        evidence("RGGB", Some(i64::MIN), Some(i64::MAX), None),
    );
    assert!(matches!(
        render_colour_tile(&huge, &NO_STATS, region, 0, &LINEAR),
        Err(PixelError::Malformed(_))
    ));
    let tiny = plane(1, 1, StoredSamples::U16(vec![1]), evidence("RGGB", None, None, None));
    assert_eq!(colour_grid(&tiny, 0), Some((0, 0)));
    assert!(matches!(
        render_colour_tile(&tiny, &NO_STATS, region, 0, &LINEAR),
        Err(PixelError::InvalidRegion(_))
    ));
    let mosaic = ramp(evidence("RGGB", None, None, None));
    for (level, region) in [
        (9, Region { x: 0, y: 0, width: 1, height: 1 }),
        (0, Region { x: 2, y: 0, width: 1, height: 1 }),
        (0, Region { x: 0, y: 0, width: 0, height: 1 }),
        (0, Region { x: 0, y: 0, width: 1025, height: 1 }),
    ] {
        assert!(matches!(
            render_colour_tile(&mosaic, &NO_STATS, region, level, &LINEAR),
            Err(PixelError::InvalidRegion(_))
        ));
    }
}

#[test]
fn the_phase_names_the_site_colours() {
    let phase = evidence("grbg", None, None, None).phase().expect("a phase");
    assert_eq!(
        phase.sites,
        [CfaChannel::Green, CfaChannel::Red, CfaChannel::Blue, CfaChannel::Green]
    );
}
