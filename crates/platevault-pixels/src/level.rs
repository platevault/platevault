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
    /// The stored type's maximum after scaling; `None` for float data.
    pub full_scale: Option<f64>,
}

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
/// `Malformed` when the inner 80% cannot hold one sample per cell.
pub fn patch_origins(
    width: u32,
    height: u32,
    grid: SampleGrid,
) -> Result<(Vec<(u32, u32)>, u32), PixelError> {
    let (x0, span_x) = (width / 10, width - 2 * (width / 10));
    let (y0, span_y) = (height / 10, height - 2 * (height / 10));
    let cell_x = span_x / grid.patches_x.max(1);
    let cell_y = span_y / grid.patches_y.max(1);
    let patch = grid.patch.min(cell_x).min(cell_y);
    if patch == 0 {
        return Err(PixelError::Malformed(format!(
            "frame {width}x{height} is too small to sample"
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
    reader.seek(SeekFrom::Start(0))?;
    let layout = layout(container, reader, canceled)?;
    let (origins, patch) = patch_origins(layout.width, layout.height, grid)?;
    let mut values = Vec::with_capacity(origins.len() * (patch * patch) as usize);
    for (x, y) in origins {
        if canceled.load(Ordering::Acquire) {
            return Err(PixelError::Canceled);
        }
        for row in y..y + patch {
            read_run(reader, &layout, x, row, patch, &mut values)?;
        }
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let samples = values.len();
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
        for y in cy.saturating_sub(3)..cy + 3 {
            for x in cx.saturating_sub(3)..cx + 3 {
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
        let error = patch_origins(4, 4, SampleGrid::DEFAULT).unwrap_err();
        assert!(matches!(error, PixelError::Malformed(_)), "{error}");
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
        assert!((level.median - 200.0).abs() < 0.5, "median={}", level.median);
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
        let values = vec![0.035; 200 * 200];
        let samples = quantize(&values, SampleFormat::F32, Scaling::IDENTITY);
        let bytes = write_fits(&FitsImage {
            width: 200,
            height: 200,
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
    fn xisf_normal_storage_samples_the_first_channel() {
        let plane = 200 * 200;
        let mut values = vec![1000.0; plane];
        values.extend(vec![60000.0; plane * 2]);
        let samples = quantize(&values, SampleFormat::U16, Scaling::IDENTITY);
        let mut image = XisfImage::new(200, 200, 3, &samples);
        image.storage = PixelStorage::Normal;
        let bytes = write_xisf(&image).unwrap();
        let level = sample_level(
            Container::Xisf,
            &mut Cursor::new(bytes),
            SampleGrid::DEFAULT,
            &NOT_CANCELED,
        )
        .unwrap();
        assert!((level.median - 1000.0).abs() < 0.5, "median={}", level.median);
        assert_eq!(level.full_scale, Some(65535.0));
    }

    #[test]
    fn compressed_xisf_is_not_sampled() {
        let samples = StoredSamples::U16(vec![1000; 200 * 200]);
        let mut image = XisfImage::new(200, 200, 1, &samples);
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
    fn cancellation_stops_the_pass() {
        let bytes = fits_u16(400, 300, 500.0, 500.0);
        let canceled = AtomicBool::new(true);
        let error =
            sample_level(Container::Fits, &mut Cursor::new(bytes), SampleGrid::DEFAULT, &canceled)
                .unwrap_err();
        assert!(matches!(error, PixelError::Canceled));
    }
}
