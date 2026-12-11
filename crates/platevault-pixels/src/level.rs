// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Sampled background level for frame-type suggestion (spec 053, research 078 §6).
//!
//! Small patches on a jittered grid over the inner 80% of the first plane are
//! read with positioned reads and pooled; the result is their median, never the
//! mean, and the sampled range. The data unit is never read whole, and nothing
//! is written.

use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::decode::{layout, run_samples, RawLayout};
use crate::{Container, PixelError, StoredValue};

/// How many patches to read and how large each is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SampleGrid {
    pub patches_x: u32,
    pub patches_y: u32,
    /// Side of one square patch in samples.
    pub patch: u32,
}

impl SampleGrid {
    /// 64 patches of 8x8 samples, about 4k samples (research 078 §6.1).
    pub const DEFAULT: Self = Self { patches_x: 8, patches_y: 8, patch: 8 };
}

impl Default for SampleGrid {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The measured level of one frame's first plane, in physical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelSample {
    /// Median of every pooled valid sample.
    pub median: f64,
    pub min: f64,
    pub max: f64,
    /// Valid samples pooled.
    pub samples: usize,
    /// The largest scaled physical value the stored type holds; `None` for
    /// float data.
    pub full_scale: Option<f64>,
}

/// A frame whose plane has fewer than this many samples per sampled one is
/// too small to sample: the pass would read most of it.
const MIN_SAMPLES_PER_SAMPLED: u64 = 16;

/// Fewest valid samples a measurement needs, whatever the grid: a handful of
/// pixels is no background, even when they are half of a tiny grid (FR-002).
pub const MIN_VALID_SAMPLES: usize = 64;

/// Fewest at-least-half-valid patches a measurement needs, whatever the
/// grid: one region is no spatially distributed background (FR-002).
pub const MIN_COVERED_PATCHES: usize = 4;

/// Fixed seed, so a frame always samples the same places.
const SEED: u64 = 0x5EED_0053_F7A7_0001;

fn next(state: &mut u64) -> u64 {
    // xorshift64*
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    state.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

/// Top-left corners of the patches on a `width` x `height` plane, with the
/// patch side used (smaller than `grid.patch` when the cells are).
///
/// # Errors
///
/// `Malformed` when the grid has fewer than [`MIN_COVERED_PATCHES`] patches
/// or reads fewer than [`MIN_VALID_SAMPLES`] samples, when the inner 80%
/// cannot hold one sample per cell, or when the patches would cover more
/// than 1/16 of the plane.
pub fn patch_origins(
    width: u32,
    height: u32,
    grid: SampleGrid,
) -> Result<(Vec<(u32, u32)>, u32), PixelError> {
    let patches = u64::from(grid.patches_x) * u64::from(grid.patches_y);
    if patches < MIN_COVERED_PATCHES as u64 {
        return Err(PixelError::Malformed(format!(
            "a grid of {patches} patches is below the {MIN_COVERED_PATCHES} a measurement needs"
        )));
    }
    let (x0, span_x) = (width / 10, width - 2 * (width / 10));
    let (y0, span_y) = (height / 10, height - 2 * (height / 10));
    let cell_x = span_x / grid.patches_x.max(1);
    let cell_y = span_y / grid.patches_y.max(1);
    let patch = grid.patch.min(cell_x).min(cell_y);
    let sampled = patches * u64::from(patch).pow(2);
    let plane = u64::from(width) * u64::from(height);
    if patch == 0 || sampled.saturating_mul(MIN_SAMPLES_PER_SAMPLED) > plane {
        return Err(PixelError::Malformed(format!(
            "frame {width}x{height} is too small to sample"
        )));
    }
    if sampled < MIN_VALID_SAMPLES as u64 {
        return Err(PixelError::Malformed(format!(
            "a grid reading {sampled} samples is below the {MIN_VALID_SAMPLES} a measurement needs"
        )));
    }
    let mut state = SEED;
    let mut origins = Vec::with_capacity((grid.patches_x * grid.patches_y) as usize);
    for row in 0..grid.patches_y {
        for column in 0..grid.patches_x {
            let jitter_x = (next(&mut state) % u64::from(cell_x - patch + 1)) as u32;
            let jitter_y = (next(&mut state) % u64::from(cell_y - patch + 1)) as u32;
            origins.push((x0 + column * cell_x + jitter_x, y0 + row * cell_y + jitter_y));
        }
    }
    Ok((origins, patch))
}

/// Samples the first plane of the image in `reader` (research 078 §6).
///
/// # Errors
///
/// `Unsupported` for a file layout the sampler cannot read in place (such as
/// compressed XISF), `Malformed` for a truncated or too-small frame, `Io`,
/// and `Canceled`.
pub fn sample_level<R: Read + Seek>(
    container: Container,
    reader: &mut R,
    grid: SampleGrid,
    canceled: &AtomicBool,
) -> Result<LevelSample, PixelError> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let layout = layout(container, reader, canceled)?;
    let end = layout.offset.checked_add(layout.data_bytes);
    if end.is_none_or(|end| end > file_len) {
        return Err(PixelError::Malformed(format!(
            "data of {} bytes at offset {} runs past the {file_len}-byte file",
            layout.data_bytes, layout.offset
        )));
    }
    let (origins, patch) = patch_origins(layout.width, layout.height, grid)?;
    let per_patch = (patch * patch) as usize;
    let read = origins.len() * per_patch;
    let mut values = Vec::with_capacity(read);
    let mut covered_patches = 0;
    for &(x, y) in &origins {
        if canceled.load(Ordering::Acquire) {
            return Err(PixelError::Canceled);
        }
        let before = values.len();
        for row in y..y + patch {
            read_run(reader, &layout, x, row, patch, &mut values)?;
        }
        if 2 * (values.len() - before) >= per_patch {
            covered_patches += 1;
        }
    }
    // At least half the sampled pixels valid, and at least half the patches
    // each at least half valid: a few surviving pixels, or valid data in one
    // region, is no spatially distributed background (FR-002). Half is the
    // loosest bar that still keeps the median a majority of the frame. The
    // absolute floors hold whatever grid the caller asked for.
    let samples = values.len();
    if 2 * samples < read
        || 2 * covered_patches < origins.len()
        || samples < MIN_VALID_SAMPLES
        || covered_patches < MIN_COVERED_PATCHES
    {
        return Err(PixelError::Malformed(format!(
            "{samples} of {read} sampled pixels valid, {covered_patches} of {} patches covered: \
             too few to measure the background",
            origins.len()
        )));
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let median = crate::stats::median_in_place(&mut values)
        .ok_or_else(|| PixelError::Malformed("no valid sample in the sampled patches".into()))?;
    Ok(LevelSample { median, min, max, samples, full_scale: layout.full_scale() })
}

/// Reads `count` samples of row `y` from column `x`, keeping the valid ones.
fn read_run<R: Read + Seek>(
    reader: &mut R,
    layout: &RawLayout,
    x: u32,
    y: u32,
    count: u32,
    values: &mut Vec<f64>,
) -> Result<(), PixelError> {
    let item = layout.format.bytes();
    let stride = layout.sample_stride as usize;
    let start = layout.offset
        + (u64::from(y) * u64::from(layout.width) + u64::from(x)) * layout.sample_stride;
    let len = (count as usize - 1) * stride + item;
    let mut bytes = vec![0; len];
    reader.seek(SeekFrom::Start(start))?;
    reader.read_exact(&mut bytes).map_err(|error| match error.kind() {
        std::io::ErrorKind::UnexpectedEof => {
            PixelError::Malformed("data unit truncated before a sampled patch".into())
        }
        _ => error.into(),
    })?;
    let packed: Vec<u8> = if stride == item {
        bytes
    } else {
        bytes.chunks(stride).flat_map(|chunk| chunk[..item].iter().copied()).collect()
    };
    let stored = run_samples(&packed, layout.format, layout.order);
    for index in 0..stored.len() {
        let value = stored.stored(index);
        if let (Some(blank), StoredValue::Int(raw)) = (layout.blank, value) {
            if raw == blank {
                continue;
            }
        }
        let physical = layout.scaling.apply(value.as_f64());
        if physical.is_finite() {
            values.push(physical);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::fixtures::{quantize, write_fits, write_xisf, FitsImage, XisfImage};
    use crate::{Codec, PixelStorage, SampleFormat, Scaling, StoredSamples};

    static NOT_CANCELED: AtomicBool = AtomicBool::new(false);

    /// A U16-as-I16+BZERO FITS frame of a flat `level` with a bright centre.
    fn fits_u16(width: u32, height: u32, level: f64, centre: f64) -> Vec<u8> {
        let mut values = vec![level; (width * height) as usize];
        let (cx, cy) = (width / 2, height / 2);
        for y in cy.saturating_sub(40)..cy + 40 {
            for x in cx.saturating_sub(40)..cx + 40 {
                values[(y * width + x) as usize] = centre;
            }
        }
        let scaling = Scaling { zero: 32768.0, scale: 1.0 };
        let samples = quantize(&values, SampleFormat::I16, scaling);
        write_fits(&FitsImage {
            width,
            height,
            channels: 1,
            samples: &samples,
            scaling,
            blank: None,
            cards: &[],
        })
        .unwrap()
    }

    /// Counts the bytes read through it.
    struct Counting<R> {
        inner: R,
        read: usize,
    }

    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let read = self.inner.read(buf)?;
            self.read += read;
            Ok(read)
        }
    }

    impl<R: Seek> Seek for Counting<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    #[test]
    fn patches_stay_inside_the_inner_80_percent_and_repeat() {
        let (first, patch) = patch_origins(1000, 800, SampleGrid::DEFAULT).unwrap();
        let (second, _) = patch_origins(1000, 800, SampleGrid::DEFAULT).unwrap();
        assert_eq!(first, second, "placement is deterministic");
        assert_eq!(first.len(), 64);
        assert_eq!(patch, 8);
        for (x, y) in first {
            assert!((100..900 - 8 + 1).contains(&x), "x={x}");
            assert!((80..720 - 8 + 1).contains(&y), "y={y}");
        }
    }

    #[test]
    fn a_frame_too_small_to_sample_is_refused() {
        for (width, height) in [(4, 4), (8, 8), (100, 100)] {
            let error = patch_origins(width, height, SampleGrid::DEFAULT).unwrap_err();
            assert!(matches!(error, PixelError::Malformed(_)), "{width}x{height}: {error}");
        }
        assert!(patch_origins(400, 300, SampleGrid::DEFAULT).is_ok());
    }

    /// A value that differs at every coordinate of a 400x300 plane.
    fn ramp(x: u32, y: u32) -> f64 {
        f64::from(y * 400 + x) / 4.0 + 100.0
    }

    /// Min, median and max of `value` over exactly the sampled positions.
    fn expected_at_patches(value: impl Fn(u32, u32) -> f64) -> (f64, f64, f64) {
        let (origins, patch) = patch_origins(400, 300, SampleGrid::DEFAULT).unwrap();
        let mut values: Vec<f64> = origins
            .iter()
            .flat_map(|&(x, y)| {
                (y..y + patch).flat_map(move |row| (x..x + patch).map(move |column| (column, row)))
            })
            .map(|(x, y)| value(x, y))
            .collect();
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (min, crate::stats::median_in_place(&mut values).unwrap(), max)
    }

    fn assert_samples_the_ramp(level: &LevelSample) {
        let (min, median, max) = expected_at_patches(ramp);
        assert_eq!((level.min, level.median, level.max), (min, median, max));
    }

    #[test]
    fn fits_samples_are_read_at_their_coordinates() {
        let values: Vec<f64> = (0..300).flat_map(|y| (0..400).map(move |x| ramp(x, y))).collect();
        // Quarter steps stored exactly as I32 with BSCALE 0.25 and a BZERO.
        let scaling = Scaling { zero: -1000.0, scale: 0.25 };
        let samples = quantize(&values, SampleFormat::I32, scaling);
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let level = sample(Container::Fits, bytes);
        assert_samples_the_ramp(&level);
    }

    #[test]
    fn fits_blank_samples_are_left_out() {
        let mut values = vec![500.0; 400 * 300];
        let (origins, _) = patch_origins(400, 300, SampleGrid::DEFAULT).unwrap();
        let (x, y) = origins[0];
        values[(y * 400 + x) as usize] = 1.0;
        let scaling = Scaling { zero: 32768.0, scale: 1.0 };
        let mut samples = quantize(&values, SampleFormat::I16, scaling);
        let blank_stored = (1.0 - scaling.zero) as i64;
        assert!(crate::fixtures::set_integer(&mut samples, (y * 400 + x) as usize, blank_stored));
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling,
            blank: Some(blank_stored),
            cards: &[],
        })
        .unwrap();
        let level = sample(Container::Fits, bytes);
        assert_eq!(level.samples, 64 * 64 - 1);
        assert_eq!(level.min, 500.0);
    }

    /// The ramp on channel 0 of a three-channel XISF; the others far brighter.
    fn xisf_three_channels(storage: PixelStorage) -> Vec<u8> {
        let mut values: Vec<f64> =
            (0..300).flat_map(|y| (0..400).map(move |x| ramp(x, y))).collect();
        values.extend(vec![60000.0; 400 * 300 * 2]);
        let samples = quantize(&values, SampleFormat::F32, Scaling::IDENTITY);
        let mut image = XisfImage::new(400, 300, 3, &samples);
        image.storage = storage;
        write_xisf(&image).unwrap()
    }

    #[test]
    fn xisf_planar_samples_the_first_channel_at_its_coordinates() {
        let level = sample(Container::Xisf, xisf_three_channels(PixelStorage::Planar));
        assert_samples_the_ramp(&level);
    }

    #[test]
    fn xisf_normal_samples_the_first_channel_at_its_coordinates() {
        let level = sample(Container::Xisf, xisf_three_channels(PixelStorage::Normal));
        assert_samples_the_ramp(&level);
    }

    #[test]
    fn fits_flat_level_is_the_scaled_median_with_a_16_bit_full_scale() {
        let bytes = fits_u16(400, 300, 33000.0, 33000.0);
        let level = sample_level(
            Container::Fits,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap();
        assert!((level.median - 33000.0).abs() < 0.5, "median={}", level.median);
        assert_eq!(level.full_scale, Some(65535.0));
        assert_eq!(level.samples, 64 * 64);
    }

    fn sample(container: Container, bytes: Vec<u8>) -> LevelSample {
        sample_level(container, &mut Cursor::new(bytes), SampleGrid::DEFAULT, &NOT_CANCELED)
            .unwrap()
    }

    /// A 512x512 Float64 FITS frame: NaN everywhere except the sampled
    /// pixels, where the `index`-th one in sampling order holds `value(index)`.
    fn fits_f64_at_patches(value: impl Fn(usize) -> f64) -> Vec<u8> {
        let (origins, patch) = patch_origins(512, 512, SampleGrid::DEFAULT).unwrap();
        let mut values = vec![f64::NAN; 512 * 512];
        let mut index = 0;
        for (x, y) in origins {
            for row in y..y + patch {
                for column in x..x + patch {
                    values[(row * 512 + column) as usize] = value(index);
                    index += 1;
                }
            }
        }
        let samples = quantize(&values, SampleFormat::F64, Scaling::IDENTITY);
        write_fits(&FitsImage {
            width: 512,
            height: 512,
            channels: 1,
            samples: &samples,
            scaling: Scaling::IDENTITY,
            blank: None,
            cards: &[],
        })
        .unwrap()
    }

    fn sample_result(bytes: Vec<u8>) -> Result<LevelSample, PixelError> {
        sample_level(Container::Fits, &mut Cursor::new(bytes), SampleGrid::DEFAULT, &NOT_CANCELED)
    }

    #[test]
    fn one_valid_pixel_among_nans_is_not_a_measurement() {
        let bytes = fits_f64_at_patches(|index| if index == 0 { 65535.0 } else { f64::NAN });
        let error = sample_result(bytes).unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
    }

    #[test]
    fn too_few_valid_samples_is_not_a_measurement() {
        // Just under half the sampled pixels valid, spread over every patch.
        let bytes = fits_f64_at_patches(|index| if index % 64 < 31 { 500.0 } else { f64::NAN });
        let error = sample_result(bytes).unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
    }

    #[test]
    fn valid_samples_in_too_few_patches_is_not_a_measurement() {
        // Every pixel of the first 31 of 64 patches valid and two in each of
        // the rest: 2,050 of 4,096 pixels pass, only 31 patches are covered.
        let bytes =
            fits_f64_at_patches(
                |index| {
                    if index < 31 * 64 || index % 64 < 2 {
                        500.0
                    } else {
                        f64::NAN
                    }
                },
            );
        let error = sample_result(bytes).unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
    }

    #[test]
    fn a_one_pixel_grid_is_refused() {
        let grid = SampleGrid { patches_x: 1, patches_y: 1, patch: 1 };
        let error = patch_origins(512, 512, grid).unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
    }

    #[test]
    fn grids_below_the_absolute_floors_are_refused() {
        // Enough patches but too few samples, and enough samples in too few patches.
        for grid in [
            SampleGrid { patches_x: 4, patches_y: 4, patch: 1 },
            SampleGrid { patches_x: 1, patches_y: 2, patch: 16 },
        ] {
            let error = patch_origins(2000, 2000, grid).unwrap_err();
            assert!(matches!(error, PixelError::Malformed(_)), "{grid:?}: {error}");
        }
        assert!(
            patch_origins(2000, 2000, SampleGrid { patches_x: 2, patches_y: 2, patch: 4 }).is_ok()
        );
    }

    #[test]
    fn half_the_samples_valid_in_every_patch_is_a_measurement() {
        let bytes = fits_f64_at_patches(|index| if index % 2 == 0 { 500.0 } else { f64::NAN });
        let level = sample_result(bytes).unwrap();
        assert_eq!((level.samples, level.median), (64 * 32, 500.0));
    }

    #[test]
    fn opposite_extreme_samples_have_a_zero_median() {
        let bytes = fits_f64_at_patches(|index| if index % 2 == 0 { -f64::MAX } else { f64::MAX });
        let level = sample_result(bytes).unwrap();
        assert_eq!(level.median, 0.0);
    }

    #[test]
    fn a_negative_bscale_takes_the_full_scale_from_the_stored_minimum() {
        let scaling = Scaling { zero: 32767.0, scale: -10.0 };
        let samples = quantize(&vec![32767.0; 400 * 300], SampleFormat::I16, scaling);
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let level = sample(Container::Fits, bytes);
        assert_eq!(level.full_scale, Some(32767.0 + 10.0 * 32768.0));
    }

    #[test]
    fn a_saturated_centre_does_not_move_the_median() {
        let bytes = fits_u16(400, 300, 200.0, 65535.0);
        let level = sample_level(
            Container::Fits,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap();
        assert_eq!(level.max, 65535.0, "the centre was sampled");
        assert!((level.median - 200.0).abs() < 0.5, "median={}", level.median);
    }

    #[test]
    fn sampling_a_file_on_disk_reads_about_the_sampled_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.fits");
        std::fs::write(&path, fits_u16(2000, 1500, 500.0, 500.0)).unwrap();
        let mut reader = Counting { inner: std::fs::File::open(&path).unwrap(), read: 0 };
        let level =
            sample_level(Container::Fits, &mut reader, SampleGrid::DEFAULT, &NOT_CANCELED).unwrap();
        // One 2880-byte header block plus 2 bytes per sampled value.
        assert_eq!(reader.read, 2880 + 2 * level.samples, "bytes read");
    }

    #[test]
    fn sampling_reads_a_small_part_of_the_file() {
        let bytes = fits_u16(2000, 1500, 500.0, 500.0);
        let size = bytes.len();
        let mut reader = Counting { inner: Cursor::new(bytes), read: 0 };
        sample_level(Container::Fits, &mut reader, SampleGrid::DEFAULT, &NOT_CANCELED).unwrap();
        assert!(reader.read * 50 < size, "read {} of {size} bytes", reader.read);
    }

    #[test]
    fn normalized_float_data_keeps_its_range_and_has_no_full_scale() {
        let values = vec![0.035; 400 * 300];
        let samples = quantize(&values, SampleFormat::F32, Scaling::IDENTITY);
        let bytes = write_fits(&FitsImage {
            width: 400,
            height: 300,
            channels: 1,
            samples: &samples,
            scaling: Scaling::IDENTITY,
            blank: None,
            cards: &[],
        })
        .unwrap();
        let level = sample_level(
            Container::Fits,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap();
        assert!(level.max <= 1.5, "max={}", level.max);
        assert_eq!(level.full_scale, None);
    }

    #[test]
    fn compressed_xisf_is_not_sampled() {
        let samples = StoredSamples::U16(vec![1000; 400 * 300]);
        let mut image = XisfImage::new(400, 300, 1, &samples);
        image.codec = Some(Codec::Zlib);
        let bytes = write_xisf(&image).unwrap();
        let error = sample_level(
            Container::Xisf,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap_err();
        assert!(matches!(error, PixelError::Unsupported(_)), "{error}");
    }

    #[test]
    fn a_truncated_data_unit_is_malformed() {
        let mut bytes = fits_u16(400, 300, 500.0, 500.0);
        bytes.truncate(2880 + 1000);
        let error = sample_level(
            Container::Fits,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
    }

    #[test]
    fn a_data_unit_missing_only_unsampled_rows_is_malformed() {
        let mut bytes = fits_u16(400, 300, 500.0, 500.0);
        // The last 10 rows lie outside the inner 80%, so no patch reads them.
        bytes.truncate(2880 + 400 * 290 * 2);
        let error = sample_level(
            Container::Fits,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
    }

    #[test]
    fn cancellation_stops_the_pass() {
        let bytes = fits_u16(400, 300, 500.0, 500.0);
        let canceled = AtomicBool::new(true);
        let error =
            sample_level(Container::Fits, &mut Cursor::new(bytes), SampleGrid::DEFAULT, &canceled)
                .unwrap_err();
        assert!(matches!(error, PixelError::Canceled));
    }
}
