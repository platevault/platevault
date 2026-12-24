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

/// A 6x6 mosaic is 3x3 cells; level 1 bins 2x2 cells, so the right column and
/// bottom row of output pixels are partial blocks. Without the clamp to the
/// cell grid the last block reads past the plane (PIX-FR-25 block mean).
#[test]
fn level_1_partial_edge_blocks_average_only_the_cells_they_hold() {
    let values = (0..36_u16).map(|i| 4 * (i + 1)).collect();
    let mut mosaic = plane(6, 6, StoredSamples::U16(values), evidence("RGGB", None, None, None));
    mosaic.saturation = Saturation { level: None, source: SaturationSource::TypeMaximum };
    assert_eq!(colour_grid(&mosaic, 1), Some((2, 2)));
    let (data, masks) = render(&mosaic, 1);
    // (x, y) holds 4 * (6y + x + 1). Block (0,0) has 4 cells, (1,0) and (0,1)
    // two, (1,1) one: for example R of (1,0) is mean(4*5, 4*17) = 44.
    assert_eq!(data, [32, 46, 60, 44, 58, 72, 104, 118, 132, 116, 130, 144]);
    assert_eq!(masks, None);
}

/// An odd width and height drop the last column and row: 5x5 is 2x2 cells.
#[test]
fn odd_dimensions_render_whole_cells_only() {
    let values = (0..25_u16).map(|i| 2 * (i + 1)).collect();
    let mosaic = plane(5, 5, StoredSamples::U16(values), evidence("RGGB", None, None, None));
    assert_eq!(colour_grid(&mosaic, 0), Some((2, 2)));
    let (data, masks) = render(&mosaic, 0);
    assert_eq!(data, [2, 8, 14, 6, 12, 18, 22, 28, 34, 26, 32, 38]);
    assert_eq!(masks, None);
}

/// Worst category wins whatever the visit order: +inf beats -inf, -inf beats
/// saturated, and a saturated red site (visited first) loses to a NaN blue
/// site (visited last).
#[test]
fn the_worst_category_wins_in_any_visit_order() {
    let mut values: Vec<f32> = (0..16_u8).map(|i| f32::from(2 * (i + 1))).collect();
    values[1] = f32::NEG_INFINITY; // cell 0: -inf green first ...
    values[4] = f32::INFINITY; // ... then +inf green
    values[2] = f32::NEG_INFINITY; // cell 1: -inf red ...
    values[7] = 200.0; // ... and a saturated blue
    values[8] = 200.0; // cell 2: saturated red, visited first ...
    values[13] = f32::NAN; // ... then a NaN blue, visited last
    values[10] = 200.0; // cell 3: saturated red ...
    values[11] = f32::NEG_INFINITY; // ... and -inf green, visited later
    let mosaic = plane(4, 4, StoredSamples::F32(values), evidence("RGGB", None, None, None));
    let (_, masks) = render(&mosaic, 0);
    // Codes: NaN 1, +inf 2, -inf 3, saturated 5.
    assert_eq!(masks, Some(vec![2, 3, 1, 3]));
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

/// 16x8 mosaic (8x4 cells) holding `2 * (16y + x + 1)`, no saturation level.
/// At level 2 the cells form two blocks of 4x4 cells side by side.
fn wide(values: Vec<f32>) -> Plane {
    let mut mosaic = plane(16, 8, StoredSamples::F32(values), evidence("RGGB", None, None, None));
    mosaic.saturation = Saturation { level: None, source: SaturationSource::TypeMaximum };
    mosaic
}

fn wide_ramp() -> Vec<f32> {
    (0..128_u8).map(|i| f32::from(2 * (u16::from(i) + 1))).collect()
}

/// PIX-FR-25: level 2 means each channel over the valid samples of the block.
/// Block 0: R = 104, G (32 sites) = 121, B = 138. Block 1 is 16 higher in
/// every channel (x is 8 further right, times the factor 2).
#[test]
fn level_2_colour_output_equals_hand_computed_block_means() {
    let mosaic = wide(wide_ramp());
    assert_eq!(colour_grid(&mosaic, 2), Some((2, 1)));
    let (data, masks) = render(&mosaic, 2);
    assert_eq!(data, [104, 121, 138, 120, 137, 154]);
    assert_eq!(masks, None);
}

#[test]
fn level_2_block_with_one_nan_averages_the_other_samples() {
    let mut values = wide_ramp();
    values[0] = f32::NAN; // the first red site of block 0, value 2
    let (data, masks) = render(&wide(values), 2);
    // R: (16 * 104 - 2) / 15 = 110.8 -> 111. The other channels and block 1 are untouched.
    assert_eq!(data, [111, 121, 138, 120, 137, 154]);
    assert_eq!(masks, Some(vec![1, 0]));
}

#[test]
fn level_2_all_invalid_block_keeps_its_category_and_renders_zero() {
    for (category, code, value) in [("nan", 1_u8, f32::NAN), ("saturated", 5, 1000.0)] {
        let mut values = wide_ramp();
        for y in 0..8 {
            for x in 8..16 {
                values[y * 16 + x] = value;
            }
        }
        let mut mosaic = wide(values);
        if code == 5 {
            mosaic.saturation =
                Saturation { level: Some(500.0), source: SaturationSource::TypeMaximum };
        }
        let (data, masks) = render(&mosaic, 2);
        assert_eq!(data[3..], [0, 0, 0], "{category}");
        assert_eq!(masks, Some(vec![0, code]), "{category}");
    }
    // Blank: U16 zeros are the BLANK value of `plane`.
    let mut values: Vec<u16> = (0..128_u16).map(|i| 2 * (i + 1)).collect();
    for y in 0..8 {
        for x in 8..16 {
            values[y * 16 + x] = 0;
        }
    }
    let mut mosaic = plane(16, 8, StoredSamples::U16(values), evidence("RGGB", None, None, None));
    mosaic.saturation = Saturation { level: None, source: SaturationSource::TypeMaximum };
    let (data, masks) = render(&mosaic, 2);
    assert_eq!(data[3..], [0, 0, 0]);
    assert_eq!(masks, Some(vec![0, 4]));
}
