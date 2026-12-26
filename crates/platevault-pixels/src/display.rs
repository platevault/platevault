// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Memory-only display: plane statistics, stretched tiles, comparison
//! regions and sample readout (R15).
//!
//! A [`DisplayTile`] holds 8-bit gray values and mask codes. It has no
//! conversion to a [`Plane`], so a stretched tile cannot reach measurement:
//!
//! ```compile_fail
//! use std::sync::atomic::AtomicBool;
//! use platevault_pixels::display::DisplayTile;
//!
//! fn measure_a_tile(tile: &DisplayTile) {
//!     let _ = platevault_pixels::measure::measure(tile, &AtomicBool::new(false));
//! }
//! ```
//!
//! The preview pipeline is described in `docs/development/preview-pipeline.md`
//! and specified by PIX-FR-24 to PIX-FR-31 of spec 067. In short:
//!
//! - Colour: a CFA mosaic with a recorded pattern renders as a 2x2 super-pixel
//!   debayer, R and B from their sites and G the mean of the two greens. It is
//!   display-only; measurement reads the recorded mosaic.
//! - Masks: a colour output pixel with an invalid member averages its valid
//!   members and carries one code for the worst category, in the order NaN,
//!   infinity, saturated, blank.
//! - Stretch: shadows clip at the median minus 2.8 sigma (MAD times 1.4826) and
//!   the median maps to 0.25. A colour tile uses one shared stretch from the
//!   statistics of the whole mosaic.
//! - Statistics: exact for 16-bit samples. f32 planes of [`STATS_EXACT_BELOW`]
//!   samples or more take the median and MAD from a strided sample, bounded at
//!   0.01 MAD for the median and 2 % for the MAD.
//! - Budget: about 75 ms for u16 and about 130 ms for f32 on the 6248 x 4176
//!   reference frame, with 250 ms the line the benchmark guard flags. These
//!   are targets, not measurements.
//!
//! A [`ColourTile`] (the display-only debayer of a CFA mosaic) has no
//! conversion to a [`Plane`] either:
//!
//! ```compile_fail
//! use std::sync::atomic::AtomicBool;
//! use platevault_pixels::display::ColourTile;
//!
//! fn measure_a_colour_tile(tile: &ColourTile) {
//!     let _ = platevault_pixels::measure::measure(tile, &AtomicBool::new(false));
//! }
//! ```

use crate::measure::MAD_TO_SIGMA;
use crate::stats::{mad_in_place, median_in_place, valid_values};
use crate::{Category, CfaPhase, PixelError, Plane, PlaneKind, Sample, StoredSamples, StoredValue};

/// Largest tile side.
pub const MAX_TILE_SIDE: u32 = 1024;
/// Largest level; level k averages 2^k blocks.
pub const MAX_LEVEL: u8 = 8;
/// Largest sample readout side.
pub const MAX_SAMPLE_SIDE: u32 = 64;
/// Auto stretch: shadows clip at the median plus this many sigma (MAD based).
pub const AUTO_SHADOWS_SIGMA: f64 = -2.8;
/// Auto stretch: the median maps to this fraction of full scale.
pub const AUTO_TARGET_BACKGROUND: f64 = 0.25;
/// Bins of a plane histogram.
pub const HISTOGRAM_BINS: usize = 256;
/// Longest side of a thumbnail, in rendered samples.
pub const THUMBNAIL_SIDE: u32 = 256;

/// A requested display stretch: linear in plane units, or a midtones
/// transfer in normalized units over the plane's valid range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stretch {
    Linear { black: f64, white: f64 },
    Mtf { shadows: f64, midtones: f64, highlights: f64 },
    Auto,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StretchKind {
    Linear,
    Mtf,
    Auto,
}

/// The mapping a tile applied: `x = clamp((v - black) / (white - black))`,
/// then the midtones transfer of `clamp((x - shadows) / (highlights -
/// shadows))`, scaled to 0..=255.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppliedStretch {
    pub kind: StretchKind,
    pub black: f64,
    pub white: f64,
    pub shadows: f64,
    pub midtones: f64,
    pub highlights: f64,
}

/// Valid-sample statistics in plane units; `None` without valid samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneStatistics {
    pub valid: u64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub median: Option<f64>,
    /// Median absolute deviation from the median.
    pub mad: Option<f64>,
}

/// A rectangle in the coordinates of some level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A rendered tile: row-major gray values and, when any block is fully
/// masked, its mask codes (`Category::code`).
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayTile {
    pub level: u8,
    /// The rendered region in level coordinates, clamped to the level grid.
    pub region: Region,
    pub applied: AppliedStretch,
    pub gray: Vec<u8>,
    pub mask: Option<Vec<u8>>,
}

/// A rendered colour tile (PIX-FR-30): interleaved RGB bytes and one mask code
/// per output pixel, absent when every code is 0. Display-only like
/// [`DisplayTile`]: it has no conversion to a [`Plane`].
#[derive(Clone, Debug, PartialEq)]
pub struct ColourTile {
    pub level: u8,
    /// The rendered region in level coordinates, clamped to the level grid.
    pub region: Region,
    pub applied: AppliedStretch,
    /// Always 3.
    pub channels: u8,
    /// `region.width * region.height * 3` bytes, R, G, B per pixel.
    pub data: Vec<u8>,
    pub masks: Option<Vec<u8>>,
}

/// An f32 plane under this many samples takes its median and MAD from every
/// sample (PIX-FR-27).
pub const STATS_EXACT_BELOW: usize = 1_000_000;
/// A sampled f32 median and MAD read at least this many valid samples; fewer
/// fall back to every sample.
pub const STATS_SAMPLE_MIN: usize = 500_000;

/// The stride of the f32 sample: odd, so it is not a multiple of the CFA
/// period of 2, and not a multiple of the row length, so it does not lock onto
/// one column. Aims at 600000 samples, 20 % over [`STATS_SAMPLE_MIN`].
#[must_use]
pub fn stats_sample_step(width: u32, len: usize) -> usize {
    let mut step = (len / 600_000).max(1) | 1;
    while step > 1 && (width as usize).is_multiple_of(step) {
        step -= 2;
    }
    step
}

/// Statistics of the plane's valid samples. For 16-bit integer samples the
/// values come from one histogram pass and equal a sort. For f32 planes of
/// [`STATS_EXACT_BELOW`] samples or more, the minimum, maximum and valid count
/// are exact and the median and MAD come from a strided sample
/// ([`stats_sample_step`]); every other plane reads every sample.
#[must_use]
pub fn statistics(plane: &Plane) -> PlaneStatistics {
    match &plane.samples {
        StoredSamples::U16(values) => {
            let mut counts = vec![0_u64; 1 << 16];
            for value in values {
                counts[usize::from(*value)] += 1;
            }
            histogram_statistics(plane, &counts, |index| StoredValue::Int(index as i64))
        }
        StoredSamples::I16(values) => {
            let mut counts = vec![0_u64; 1 << 16];
            for value in values {
                counts[(i32::from(*value) + 32768) as usize] += 1;
            }
            histogram_statistics(plane, &counts, |index| StoredValue::Int(index as i64 - 32768))
        }
        StoredSamples::F32(values) if values.len() >= STATS_EXACT_BELOW => {
            sampled_statistics(plane, values)
        }
        _ => exact_statistics(plane),
    }
}

/// The value at 0-based `rank` of `entries`, sorted by value with counts.
fn value_at_rank(entries: &[(f64, u64)], rank: u64) -> f64 {
    let mut seen = 0_u64;
    for (value, count) in entries {
        seen += count;
        if rank < seen {
            return *value;
        }
    }
    entries.last().map_or(f64::NAN, |entry| entry.0)
}

/// The median of `entries` (sorted, `total` samples), averaging the two
/// middle values of an even count as `median_in_place` does.
fn weighted_median(entries: &[(f64, u64)], total: u64) -> f64 {
    f64::midpoint(value_at_rank(entries, (total - 1) / 2), value_at_rank(entries, total / 2))
}

/// Exact statistics from a 65536-bin count of the stored values. Each value is
/// classified once through the plane's own rules.
fn histogram_statistics(
    plane: &Plane,
    counts: &[u64],
    stored: impl Fn(usize) -> StoredValue,
) -> PlaneStatistics {
    let mut entries: Vec<(f64, u64)> = counts
        .iter()
        .enumerate()
        .filter(|(_, count)| **count > 0)
        .filter_map(|(index, count)| match plane.classify(stored(index)) {
            (value, Category::Valid) => Some((value, *count)),
            _ => None,
        })
        .collect();
    entries.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let valid: u64 = entries.iter().map(|entry| entry.1).sum();
    let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
        return PlaneStatistics { valid: 0, min: None, max: None, median: None, mad: None };
    };
    let (min, max) = (first.0, last.0);
    let median = weighted_median(&entries, valid);
    let mut deviations: Vec<(f64, u64)> =
        entries.iter().map(|(value, count)| ((value - median).abs(), *count)).collect();
    deviations.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    PlaneStatistics {
        valid,
        min: Some(min),
        max: Some(max),
        median: Some(median),
        mad: Some(weighted_median(&deviations, valid)),
    }
}

/// An f32 plane: exact minimum, maximum and valid count, sampled median and
/// MAD. A sample with fewer than [`STATS_SAMPLE_MIN`] valid values (a heavily
/// masked plane) falls back to every sample.
fn sampled_statistics(plane: &Plane, values: &[f32]) -> PlaneStatistics {
    let mut valid = 0_u64;
    let (mut min, mut max) = (f64::NAN, f64::NAN);
    for stored in values {
        if let (value, Category::Valid) = plane.classify(StoredValue::Float(f64::from(*stored))) {
            if valid == 0 || value.total_cmp(&min).is_lt() {
                min = value;
            }
            if valid == 0 || value.total_cmp(&max).is_gt() {
                max = value;
            }
            valid += 1;
        }
    }
    if valid == 0 {
        return PlaneStatistics { valid: 0, min: None, max: None, median: None, mad: None };
    }
    let step = stats_sample_step(plane.width, values.len());
    let mut sample: Vec<f64> = values
        .iter()
        .step_by(step)
        .filter_map(|stored| match plane.classify(StoredValue::Float(f64::from(*stored))) {
            (value, Category::Valid) => Some(value),
            _ => None,
        })
        .collect();
    if sample.len() < STATS_SAMPLE_MIN {
        return exact_statistics(plane);
    }
    let median = median_in_place(&mut sample);
    let mad = median.and_then(|median| mad_in_place(&mut sample, median));
    PlaneStatistics { valid, min: Some(min), max: Some(max), median, mad }
}

/// Every valid sample, sorted: the reference for the faster paths.
fn exact_statistics(plane: &Plane) -> PlaneStatistics {
    let mut values = valid_values(plane);
    let min = values.iter().copied().min_by(f64::total_cmp);
    let max = values.iter().copied().max_by(f64::total_cmp);
    let median = median_in_place(&mut values);
    let mad = median.and_then(|median| mad_in_place(&mut values, median));
    PlaneStatistics { valid: values.len() as u64, min, max, median, mad }
}

/// Counts of the valid samples [`statistics`] reads, in [`HISTOGRAM_BINS`]
/// equal bins over `[min, max]` in plane units. The last bin holds `max`, a
/// constant plane counts in bin 0 and a plane without valid samples has an
/// empty histogram. Only the linear samples are read: no stretch is an input.
#[must_use]
pub fn histogram(plane: &Plane, stats: &PlaneStatistics) -> Vec<u32> {
    let (Some(min), Some(max)) = (stats.min, stats.max) else {
        return Vec::new();
    };
    let span = max - min;
    let mut bins = vec![0_u32; HISTOGRAM_BINS];
    for index in 0..plane.len() {
        if let (value, Category::Valid) = plane.value_at(index) {
            let bin = if span > 0.0 {
                ((value - min) / span * HISTOGRAM_BINS as f64) as usize
            } else {
                0
            };
            let count = &mut bins[bin.min(HISTOGRAM_BINS - 1)];
            *count = count.saturating_add(1);
        }
    }
    bins
}

/// The whole plane at the smallest level whose grid fits [`THUMBNAIL_SIDE`]
/// on both axes, rendered under `stretch` as a [`DisplayTile`]: display-only,
/// with no conversion back to a plane.
///
/// # Errors
///
/// `InvalidRegion` for a plane whose level-8 grid exceeds a tile side.
pub fn render_thumbnail(
    plane: &Plane,
    stats: &PlaneStatistics,
    stretch: &Stretch,
) -> Result<DisplayTile, PixelError> {
    let grid = |level: u8| {
        let block = 1_u32 << level;
        (plane.width.div_ceil(block), plane.height.div_ceil(block))
    };
    let level = (0..=MAX_LEVEL)
        .find(|level| {
            let (width, height) = grid(*level);
            width <= THUMBNAIL_SIDE && height <= THUMBNAIL_SIDE
        })
        .unwrap_or(MAX_LEVEL);
    let (width, height) = grid(level);
    render_tile(plane, stats, Region { x: 0, y: 0, width, height }, level, stretch)
}

/// The colour counterpart of [`render_thumbnail`]: the whole colour grid of a
/// CFA mosaic at the smallest level that fits [`THUMBNAIL_SIDE`].
///
/// # Errors
///
/// As [`render_colour_tile`].
pub fn render_colour_thumbnail(
    plane: &Plane,
    stats: &PlaneStatistics,
    stretch: &Stretch,
) -> Result<ColourTile, PixelError> {
    let level = (0..=MAX_LEVEL)
        .find(|level| {
            colour_grid(plane, *level)
                .is_some_and(|(width, height)| width <= THUMBNAIL_SIDE && height <= THUMBNAIL_SIDE)
        })
        .unwrap_or(MAX_LEVEL);
    let (width, height) = colour_grid(plane, level).ok_or_else(|| {
        PixelError::Unsupported("colour tile without a recorded CFA pattern".into())
    })?;
    render_colour_tile(plane, stats, Region { x: 0, y: 0, width, height }, level, stretch)
}

/// The midtones transfer function `((m - 1) x) / ((2m - 1) x - m)`.
fn mtf(midtones: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    ((midtones - 1.0) * x) / ((2.0 * midtones - 1.0) * x - midtones)
}

fn range(stats: &PlaneStatistics) -> (f64, f64) {
    match (stats.min, stats.max) {
        (Some(min), Some(max)) if max > min => (min, max),
        (Some(min), _) => (min, min + 1.0),
        _ => (0.0, 1.0),
    }
}

/// Resolves a stretch against the plane statistics.
#[must_use]
pub fn apply(stretch: &Stretch, stats: &PlaneStatistics) -> AppliedStretch {
    match *stretch {
        Stretch::Linear { black, white } => AppliedStretch {
            kind: StretchKind::Linear,
            black,
            white,
            shadows: 0.0,
            midtones: 0.5,
            highlights: 1.0,
        },
        Stretch::Mtf { shadows, midtones, highlights } => {
            let (black, white) = range(stats);
            AppliedStretch { kind: StretchKind::Mtf, black, white, shadows, midtones, highlights }
        }
        Stretch::Auto => {
            let (black, white) = range(stats);
            let span = white - black;
            let (shadows, midtones) = match (stats.median, stats.mad) {
                (Some(median), Some(mad)) => {
                    let median = ((median - black) / span).clamp(0.0, 1.0);
                    let sigma = MAD_TO_SIGMA * mad / span;
                    let shadows =
                        (median + AUTO_SHADOWS_SIGMA * sigma).clamp(0.0, 1.0 - f64::EPSILON);
                    let x0 = (median - shadows) / (1.0 - shadows);
                    let midtones = if x0 > 0.0 && x0 < 1.0 {
                        mtf(AUTO_TARGET_BACKGROUND, x0).clamp(f64::EPSILON, 1.0 - f64::EPSILON)
                    } else {
                        0.5
                    };
                    (shadows, midtones)
                }
                _ => (0.0, 0.5),
            };
            AppliedStretch {
                kind: StretchKind::Auto,
                black,
                white,
                shadows,
                midtones,
                highlights: 1.0,
            }
        }
    }
}

fn gray(value: f64, applied: &AppliedStretch) -> u8 {
    let span = applied.white - applied.black;
    // Linear multiplies before dividing so exact plane values land on exact
    // gray levels.
    let level = if applied.kind == StretchKind::Linear {
        ((value - applied.black) * 255.0 / span).round()
    } else {
        let x = ((value - applied.black) / span).clamp(0.0, 1.0);
        let x = ((x - applied.shadows) / (applied.highlights - applied.shadows)).clamp(0.0, 1.0);
        (mtf(applied.midtones, x) * 255.0).round()
    };
    level.clamp(0.0, 255.0) as u8
}

/// Renders `region` (level coordinates) of `plane` at `level`. Each output
/// sample averages the valid samples of its 2^level block; a block without
/// valid samples renders gray 0 with its most frequent mask code.
///
/// # Errors
///
/// `InvalidRegion` for a level above 8, a side above 1024 or a region
/// outside the level grid.
pub fn render_tile(
    plane: &Plane,
    stats: &PlaneStatistics,
    region: Region,
    level: u8,
    stretch: &Stretch,
) -> Result<DisplayTile, PixelError> {
    if level > MAX_LEVEL
        || region.width == 0
        || region.height == 0
        || region.width > MAX_TILE_SIDE
        || region.height > MAX_TILE_SIDE
    {
        return Err(PixelError::InvalidRegion(format!("tile {region:?} at level {level}")));
    }
    let block = 1_u32 << level;
    let grid_width = plane.width.div_ceil(block);
    let grid_height = plane.height.div_ceil(block);
    if region.x >= grid_width || region.y >= grid_height {
        return Err(PixelError::InvalidRegion(format!(
            "tile {region:?} outside the {grid_width}x{grid_height} grid of level {level}"
        )));
    }
    let region = Region {
        width: region.width.min(grid_width - region.x),
        height: region.height.min(grid_height - region.y),
        ..region
    };
    let applied = apply(stretch, stats);
    let mut gray_values = Vec::with_capacity(region.width as usize * region.height as usize);
    let mut mask = Vec::with_capacity(gray_values.capacity());
    for ty in region.y..region.y + region.height {
        for tx in region.x..region.x + region.width {
            let mut sum = 0.0;
            let mut count = 0_u64;
            let mut masked = [0_u64; 6];
            for y in ty * block..((ty + 1) * block).min(plane.height) {
                for x in tx * block..((tx + 1) * block).min(plane.width) {
                    match plane.value_at(y as usize * plane.width as usize + x as usize) {
                        (value, Category::Valid) => {
                            sum += value;
                            count += 1;
                        }
                        (_, category) => masked[usize::from(category.code())] += 1,
                    }
                }
            }
            if count > 0 {
                gray_values.push(gray(sum / count as f64, &applied));
                mask.push(0);
            } else {
                let code = (1..masked.len())
                    .max_by(|a, b| masked[*a].cmp(&masked[*b]).then(b.cmp(a)))
                    .unwrap_or(1);
                gray_values.push(0);
                mask.push(code as u8);
            }
        }
    }
    Ok(DisplayTile {
        level,
        region,
        applied,
        gray: gray_values,
        mask: mask.iter().any(|code| *code != 0).then_some(mask),
    })
}

/// Worst invalid category first, as PIX-FR-25 orders them: NaN, +inf, -inf,
/// saturated, blank.
const fn invalid_rank(category: Category) -> u8 {
    match category {
        Category::Nan => 0,
        Category::PosInf => 1,
        Category::NegInf => 2,
        Category::Saturated => 3,
        Category::Blank => 4,
        Category::Valid => 5,
    }
}

/// The recorded phase of a CFA mosaic and the number of whole 2x2 cells per
/// axis, or `None` for any other plane (it stays gray as stored).
fn cell_grid(plane: &Plane) -> Option<(CfaPhase, u32, u32)> {
    let PlaneKind::CfaMosaic(evidence) = &plane.kind else {
        return None;
    };
    let phase = evidence.phase()?;
    Some((
        phase,
        plane.width.saturating_sub(phase.origin_x) / 2,
        plane.height.saturating_sub(phase.origin_y) / 2,
    ))
}

/// The grid of a colour tile at `level`, in output pixels: the whole 2x2
/// cells of the mosaic, binned by 2^level cells per axis. `None` for a plane
/// that is not a CFA mosaic with a recorded pattern, or a level above 8.
#[must_use]
pub fn colour_grid(plane: &Plane, level: u8) -> Option<(u32, u32)> {
    if level > MAX_LEVEL {
        return None;
    }
    let (_, cells_x, cells_y) = cell_grid(plane)?;
    let block = 1_u32 << level;
    Some((cells_x.div_ceil(block), cells_y.div_ceil(block)))
}

/// Renders `region` of the colour view of a CFA mosaic: a 2x2 super-pixel
/// debayer (R and B from their sites, G the mean of its two sites), then a
/// per-channel mean of the valid samples over 2^level cells per axis. The
/// three channels share one stretch (`stats` pooled by the caller). An output
/// pixel with an invalid member averages its valid members and carries the
/// worst category (PIX-FR-25); a channel with no valid member renders 0.
///
/// # Errors
///
/// `Unsupported` for a plane without one of the four recorded patterns,
/// `Malformed` when the sample count does not match the dimensions,
/// `InvalidRegion` for a level above 8, a side above 1024 or a region outside
/// the level grid.
pub fn render_colour_tile(
    plane: &Plane,
    stats: &PlaneStatistics,
    region: Region,
    level: u8,
    stretch: &Stretch,
) -> Result<ColourTile, PixelError> {
    let Some((phase, cells_x, cells_y)) = cell_grid(plane) else {
        return Err(PixelError::Unsupported("colour tile without a recorded CFA pattern".into()));
    };
    if plane.len() as u64 != u64::from(plane.width) * u64::from(plane.height) {
        return Err(PixelError::Malformed("sample count does not match the plane size".into()));
    }
    if level > MAX_LEVEL
        || region.width == 0
        || region.height == 0
        || region.width > MAX_TILE_SIDE
        || region.height > MAX_TILE_SIDE
    {
        return Err(PixelError::InvalidRegion(format!("tile {region:?} at level {level}")));
    }
    let block = 1_u32 << level;
    let grid_width = cells_x.div_ceil(block);
    let grid_height = cells_y.div_ceil(block);
    if region.x >= grid_width || region.y >= grid_height {
        return Err(PixelError::InvalidRegion(format!(
            "tile {region:?} outside the {grid_width}x{grid_height} colour grid of level {level}"
        )));
    }
    let region = Region {
        width: region.width.min(grid_width - region.x),
        height: region.height.min(grid_height - region.y),
        ..region
    };
    let applied = apply(stretch, stats);
    let pixels = region.width as usize * region.height as usize;
    let mut data = Vec::with_capacity(pixels * 3);
    let mut masks = Vec::with_capacity(pixels);
    let stride = plane.width as usize;
    for ty in region.y..region.y + region.height {
        for tx in region.x..region.x + region.width {
            let mut sums = [0.0_f64; 3];
            let mut counts = [0_u64; 3];
            let mut worst: Option<Category> = None;
            for cy in ty * block..((ty + 1) * block).min(cells_y) {
                for cx in tx * block..((tx + 1) * block).min(cells_x) {
                    for (site, channel) in phase.sites.iter().enumerate() {
                        let x = (phase.origin_x + cx * 2) as usize + site % 2;
                        let y = (phase.origin_y + cy * 2) as usize + site / 2;
                        let slot = *channel as usize;
                        match plane.value_at(y * stride + x) {
                            (value, Category::Valid) => {
                                sums[slot] += value;
                                counts[slot] += 1;
                            }
                            (_, category) => {
                                if worst.is_none_or(|w| invalid_rank(category) < invalid_rank(w)) {
                                    worst = Some(category);
                                }
                            }
                        }
                    }
                }
            }
            for slot in 0..3 {
                data.push(if counts[slot] > 0 {
                    gray(sums[slot] / counts[slot] as f64, &applied)
                } else {
                    0
                });
            }
            masks.push(worst.map_or(0, Category::code));
        }
    }
    Ok(ColourTile {
        level,
        region,
        applied,
        channels: 3,
        data,
        masks: masks.iter().any(|code| *code != 0).then_some(masks),
    })
}

/// Five full-resolution regions of side `size`, clamped to the frame: the
/// center, top-left, top-right, bottom-left and bottom-right.
#[must_use]
pub fn comparison_regions(width: u32, height: u32, size: u32) -> [Region; 5] {
    let w = size.min(width);
    let h = size.min(height);
    let region = |x, y| Region { x, y, width: w, height: h };
    [
        region((width - w) / 2, (height - h) / 2),
        region(0, 0),
        region(width - w, 0),
        region(0, height - h),
        region(width - w, height - h),
    ]
}

/// Up to 64×64 samples at full resolution, row-major, as stored.
///
/// # Errors
///
/// `InvalidRegion` for an empty region, a side above 64 or a region outside
/// the plane.
pub fn sample_region(plane: &Plane, region: Region) -> Result<Vec<Sample>, PixelError> {
    let inside = u64::from(region.x) + u64::from(region.width) <= u64::from(plane.width)
        && u64::from(region.y) + u64::from(region.height) <= u64::from(plane.height);
    if region.width == 0
        || region.height == 0
        || region.width > MAX_SAMPLE_SIDE
        || region.height > MAX_SAMPLE_SIDE
        || !inside
    {
        return Err(PixelError::InvalidRegion(format!(
            "sample region {region:?} on a {}x{} plane",
            plane.width, plane.height
        )));
    }
    Ok((region.y..region.y + region.height)
        .flat_map(|y| (region.x..region.x + region.width).map(move |x| (x, y)))
        .map(|(x, y)| plane.sample(x, y))
        .collect())
}
