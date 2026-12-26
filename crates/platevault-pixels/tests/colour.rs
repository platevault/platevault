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

/// 16x16 RGGB mosaic, 8x8 cells. Cell k holds `[1000, 1050, 1050, 1100][k % 4]`
/// at all four sites, so each channel has the same values and the pooled
/// statistics are known by hand: 256 samples, 1000 x 64, 1050 x 128, 1100 x 64,
/// median 1050, MAD 25 (deviations 0 x 128 and 50 x 128, the even-count median
/// of the two middle ones), min 1000 and max 1100.
fn neutral_fixture() -> Plane {
    let values = (0..16_u32 * 16)
        .map(|i| {
            let (x, y) = (i % 16, i / 16);
            [1000_u16, 1050, 1050, 1100][((y / 2) * 8 + x / 2) as usize % 4]
        })
        .collect();
    let mut mosaic = plane(16, 16, StoredSamples::U16(values), evidence("RGGB", None, None, None));
    mosaic.saturation.level = Some(65535.0);
    mosaic
}

fn stretched(stretch: &Stretch) -> platevault_pixels::display::ColourTile {
    let mosaic = neutral_fixture();
    let stats = platevault_pixels::display::statistics(&mosaic);
    render_colour_tile(&mosaic, &stats, Region { x: 0, y: 0, width: 8, height: 8 }, 0, stretch)
        .expect("a tile")
}

#[test]
fn auto_stretch_is_linked_and_maps_the_median_to_a_quarter() {
    // Hand computed: sigma = 1.4826 * 25 / 100 = 0.37065 of the range, the
    // shadows -2.8 sigma below the median 0.5 fall under 0 and clamp to 0, and
    // the midtones that send 0.5 to 0.25 are 0.75.
    let tile = stretched(&Stretch::Auto);
    let applied = tile.applied;
    assert_eq!(applied.kind, platevault_pixels::display::StretchKind::Auto);
    assert_eq!((applied.black, applied.white), (1000.0, 1100.0));
    assert!(applied.shadows.abs() < 1e-12 && (applied.midtones - 0.75).abs() < 1e-12);
    assert!((applied.highlights - 1.0).abs() < 1e-12);
    // Cell values 1000, 1050, 1050, 1100: black, the median at 0.25 * 255 = 63.75
    // (one 8-bit step allowed), white. Every pixel is gray, so R = G = B.
    for (k, pixel) in tile.data.as_chunks::<3>().0.iter().enumerate() {
        let expected = [0_u8, 64, 64, 255][k % 4];
        assert!(pixel.iter().all(|&v| v.abs_diff(expected) <= 1), "pixel {k}: {pixel:?}");
        assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2], "pixel {k} is not neutral");
    }
    assert_eq!(tile.masks, None);
}

#[test]
fn linear_and_mtf_modes_work_on_colour() {
    let linear = stretched(&Stretch::Linear { black: 1000.0, white: 1100.0 });
    assert_eq!(&linear.data[..12], [0, 0, 0, 128, 128, 128, 128, 128, 128, 255, 255, 255]);
    let mtf = stretched(&Stretch::Mtf { shadows: 0.0, midtones: 0.5, highlights: 1.0 });
    assert_eq!(&mtf.data[..12], [0, 0, 0, 128, 128, 128, 128, 128, 128, 255, 255, 255]);
}

/// Same 16x16 RGGB layout (8x8 cells, every site of a cell equal), but with
/// outliers so the auto shadows clip is not clamped to 0. Cell k (row-major)
/// holds 100 for k = 0, 1000 for k = 1, else 500 (even k) or 520 (odd k).
/// (Not 0: zero samples are not valid and drop out of the statistics.)
/// Pooled: 4 x 100, 124 x 500, 124 x 520, 4 x 1000 = 256 samples, median
/// (500 + 520) / 2 = 510, deviations 10 x 248, 410 x 4, 490 x 4 so MAD 10,
/// min 100, max 1000, span 900.
fn wide_fixture() -> Plane {
    let values = (0..16_u32 * 16)
        .map(|i| {
            let (x, y) = (i % 16, i / 16);
            match (y / 2) * 8 + x / 2 {
                0 => 100_u16,
                1 => 1000,
                k if k % 2 == 0 => 500,
                _ => 520,
            }
        })
        .collect();
    let mut mosaic = plane(16, 16, StoredSamples::U16(values), evidence("RGGB", None, None, None));
    mosaic.saturation.level = Some(65535.0);
    mosaic
}

fn stretched_wide(stretch: &Stretch) -> platevault_pixels::display::ColourTile {
    let mosaic = wide_fixture();
    let stats = platevault_pixels::display::statistics(&mosaic);
    render_colour_tile(&mosaic, &stats, Region { x: 0, y: 0, width: 8, height: 8 }, 0, stretch)
        .expect("a tile")
}

/// First row of the 8x8 colour tile is cells 0..8: 100, 1000, 500, 520, 500, 520, 500, 520.
fn first_row(tile: &platevault_pixels::display::ColourTile) -> Vec<u8> {
    tile.data.as_chunks::<3>().0.iter().take(8).map(|p| p[0]).collect()
}

#[test]
fn auto_stretch_clips_shadows_below_the_median_and_maps_it_to_a_quarter() {
    // Hand computed, MTF(m, x) = (m - 1) x / ((2m - 1) x - m), span 900:
    //   median (510 - 100) / 900 = 0.455556, sigma = 1.4826 * 10 / 900 = 0.0164733
    //   shadows = 0.455556 - 2.8 * 0.0164733 = 0.4094302 (not clamped)
    //   x0 = (0.455556 - 0.4094302) / (1 - 0.4094302) = 0.0781031
    //   midtones = MTF(0.25, x0) = 0.2026536
    // A cell value v shows MTF(midtones, ((v - 100) / 900 - shadows) / (1 - shadows)):
    //   500 -> x 0.0592889 -> 50.67 -> 51;  520 -> x 0.0969173 -> 75.71 -> 76.
    let applied = stretched_wide(&Stretch::Auto).applied;
    assert_eq!((applied.black, applied.white), (100.0, 1000.0));
    assert!((applied.shadows - 0.409_430_22).abs() < 1e-7, "shadows {}", applied.shadows);
    assert!((applied.midtones - 0.202_653_57).abs() < 1e-7, "midtones {}", applied.midtones);
    assert!((applied.highlights - 1.0).abs() < 1e-12);
    assert_eq!(first_row(&stretched_wide(&Stretch::Auto)), [0, 255, 51, 76, 51, 76, 51, 76]);
}

#[test]
fn mtf_mode_applies_non_identity_midtones_and_the_shadows_clip() {
    // Range 100..1000. shadows 0.1, midtones 0.25, highlights 1:
    //   500 -> x ((500 - 100) / 900 - 0.1) / 0.9 = 0.382716 -> MTF(0.25, x) = 0.650355 -> 165.84 -> 166
    //   520 -> x 0.407407 -> 0.673410 -> 171.73 -> 172
    let tile = stretched_wide(&Stretch::Mtf { shadows: 0.1, midtones: 0.25, highlights: 1.0 });
    assert_eq!(first_row(&tile), [0, 255, 166, 172, 166, 172, 166, 172]);
    // shadows 0.4: 500 -> x 0.074074 -> MTF(0.25, x) = 0.193548 -> 49.35 -> 49;
    //              520 -> x 0.111111 -> 0.272727 -> 69.55 -> 70.
    let tile = stretched_wide(&Stretch::Mtf { shadows: 0.4, midtones: 0.25, highlights: 1.0 });
    assert_eq!(first_row(&tile), [0, 255, 49, 70, 49, 70, 49, 70]);
}
