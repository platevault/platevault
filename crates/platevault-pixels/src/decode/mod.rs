// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! FITS and XISF sample decoding (R4-R6).
//!
//! Supported: FITS primary-HDU images with BITPIX 8, 16, 32, 64, -32 or -64,
//! BZERO, BSCALE and BLANK, NAXIS 2 or 3; XISF monolithic files with one
//! `<Image>` in an attachment block, UInt8/UInt16/UInt32/Float32/Float64,
//! Planar or Normal storage, either byte order, uncompressed, zlib, lz4 or
//! lz4hc, shuffled or not. Every other recognised feature is `Unsupported`
//! naming it; truncated or inconsistent data is `Malformed`.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{
    measure, ByteOrder, Container, DecodedImage, PixelError, SampleFormat, Saturation,
    SaturationSource, Scaling, StoredSamples,
};

mod fits;
mod xisf;

/// Read granularity between cancel checks.
const CHUNK: usize = 4 << 20;

/// The memory one image holds while it is decoded and measured, known from
/// its header before any sample is read (R14). Parsed header structures and
/// per-star working sets are not counted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Footprint {
    /// Every plane's stored samples once decoded.
    pub decoded_bytes: u64,
    /// The most the decode holds at once: the header as read, the data as
    /// read and any inflated, unshuffled or deinterleaved copy of it, and
    /// the samples.
    pub decode_bytes: u64,
    /// The f64 copy of one plane's samples that measuring makes.
    pub scratch_bytes: u64,
}

impl Footprint {
    fn new(width: u32, height: u32, channels: u32, decoded: usize, decode_bytes: u64) -> Self {
        Self {
            decoded_bytes: decoded as u64,
            decode_bytes,
            scratch_bytes: measure::scratch_bytes(width, height, channels),
        }
    }

    /// The most bytes decoding and then measuring the image hold at once.
    #[must_use]
    pub const fn peak_bytes(self) -> u64 {
        let measuring = self.decoded_bytes.saturating_add(self.scratch_bytes);
        if self.decode_bytes > measuring {
            self.decode_bytes
        } else {
            measuring
        }
    }
}

/// Decodes every plane of the single image in `reader`. Reads only what the
/// image needs; the caller hashes any remainder.
///
/// # Errors
///
/// `Unsupported` naming an unsupported feature, `Malformed` naming the
/// truncated or inconsistent structure, `Io` for read failures and
/// `Canceled` once `canceled` is set.
pub fn decode(
    container: Container,
    reader: &mut dyn Read,
    canceled: &AtomicBool,
) -> Result<DecodedImage, PixelError> {
    decode_admitted(container, reader, canceled, |_| Ok(())).map(|(image, ())| image)
}

/// Decodes like [`decode`], calling `admit` once with the image's
/// [`Footprint`] after its header is read and checked and before any sample
/// is read. The decode stops with the error `admit` returns, and yields the
/// value it returns with the image.
///
/// # Errors
///
/// As [`decode`], and any error `admit` returns.
pub fn decode_admitted<G>(
    container: Container,
    reader: &mut dyn Read,
    canceled: &AtomicBool,
    admit: impl FnOnce(Footprint) -> Result<G, PixelError>,
) -> Result<(DecodedImage, G), PixelError> {
    check(canceled)?;
    match container {
        Container::Fits => fits::decode(reader, canceled, admit),
        Container::Xisf => xisf::decode(reader, canceled, admit),
    }
}

/// Where the first plane's stored samples sit in a file, read from its
/// header alone, so a sampler can read a few positions without the whole data
/// unit (spec 053 FR-011).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RawLayout {
    /// Byte offset of the first plane's first sample.
    pub offset: u64,
    /// Bytes of the whole data unit or attachment from `offset`.
    pub data_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub format: SampleFormat,
    pub order: ByteOrder,
    /// Bytes from one sample of the first plane to the next in a row.
    pub sample_stride: u64,
    pub scaling: Scaling,
    pub blank: Option<i64>,
}

impl RawLayout {
    /// The largest physical value the stored integer type can hold: the
    /// scaled maximum, or the scaled minimum when BSCALE is negative. `None`
    /// for floats.
    pub(crate) fn full_scale(&self) -> Option<f64> {
        let maximum = self.format.integer_maximum()? as f64;
        let minimum = match self.format {
            SampleFormat::I16 => f64::from(i16::MIN),
            SampleFormat::I32 => f64::from(i32::MIN),
            SampleFormat::I64 => i64::MIN as f64,
            _ => 0.0,
        };
        Some(self.scaling.apply(maximum).max(self.scaling.apply(minimum)))
    }
}

/// Reads the header of `reader` and locates the first plane's samples.
///
/// # Errors
///
/// As [`decode`]; `Unsupported` also for compressed XISF data.
pub(crate) fn layout(
    container: Container,
    reader: &mut dyn Read,
    canceled: &AtomicBool,
) -> Result<RawLayout, PixelError> {
    check(canceled)?;
    match container {
        Container::Fits => fits::layout(reader, canceled),
        Container::Xisf => xisf::layout(reader, canceled),
    }
}

/// Converts stored bytes of one sample run to stored samples.
pub(crate) fn run_samples(bytes: &[u8], format: SampleFormat, order: ByteOrder) -> StoredSamples {
    samples_from_bytes(bytes, format, order)
}

fn check(canceled: &AtomicBool) -> Result<(), PixelError> {
    if canceled.load(Ordering::Acquire) {
        Err(PixelError::Canceled)
    } else {
        Ok(())
    }
}

/// Reads exactly `len` bytes in cancelable chunks.
fn read_exact(
    reader: &mut dyn Read,
    len: usize,
    canceled: &AtomicBool,
    what: &str,
) -> Result<Vec<u8>, PixelError> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(len).map_err(|_| {
        PixelError::Malformed(format!("{what} of {len} bytes does not fit in memory"))
    })?;
    while buffer.len() < len {
        check(canceled)?;
        let start = buffer.len();
        let end = (start + CHUNK).min(len);
        buffer.resize(end, 0);
        let mut filled = start;
        while filled < end {
            match reader.read(&mut buffer[filled..end]) {
                Ok(0) => {
                    return Err(PixelError::Malformed(format!(
                        "{what} truncated after {filled} of {len} bytes"
                    )));
                }
                Ok(read) => filled += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(buffer)
}

/// Reads and discards `len` bytes in cancelable chunks.
fn skip(
    reader: &mut dyn Read,
    len: u64,
    canceled: &AtomicBool,
    what: &str,
) -> Result<(), PixelError> {
    let mut remaining = len;
    while remaining > 0 {
        check(canceled)?;
        let step = remaining.min(CHUNK as u64);
        let copied = std::io::copy(&mut reader.take(step), &mut std::io::sink())?;
        if copied < step {
            return Err(PixelError::Malformed(format!("{what} truncated")));
        }
        remaining -= step;
    }
    Ok(())
}

/// Converts stored bytes in `order` to samples of `format`.
fn samples_from_bytes(bytes: &[u8], format: SampleFormat, order: ByteOrder) -> StoredSamples {
    macro_rules! convert {
        ($variant:ident, $ty:ty, $n:literal) => {
            StoredSamples::$variant(
                bytes
                    .as_chunks::<$n>()
                    .0
                    .iter()
                    .map(|chunk| match order {
                        ByteOrder::Big => <$ty>::from_be_bytes(*chunk),
                        ByteOrder::Little => <$ty>::from_le_bytes(*chunk),
                    })
                    .collect(),
            )
        };
    }
    match format {
        SampleFormat::U8 => StoredSamples::U8(bytes.to_vec()),
        SampleFormat::I16 => convert!(I16, i16, 2),
        SampleFormat::U16 => convert!(U16, u16, 2),
        SampleFormat::I32 => convert!(I32, i32, 4),
        SampleFormat::U32 => convert!(U32, u32, 4),
        SampleFormat::I64 => convert!(I64, i64, 8),
        SampleFormat::F32 => convert!(F32, f32, 4),
        SampleFormat::F64 => convert!(F64, f64, 8),
    }
}

/// The stored type's maximum after scaling for integer data (R6).
fn type_maximum(format: SampleFormat, scaling: Scaling) -> Saturation {
    match format.integer_maximum() {
        Some(maximum) if scaling.scale > 0.0 => Saturation {
            level: Some(scaling.apply(maximum as f64)),
            source: SaturationSource::TypeMaximum,
        },
        _ => Saturation::UNKNOWN,
    }
}

/// Bytes for `width * height * channels` samples, refusing overflow.
fn data_len(
    width: u64,
    height: u64,
    channels: u64,
    format: SampleFormat,
    what: &str,
) -> Result<usize, PixelError> {
    width
        .checked_mul(height)
        .and_then(|samples| samples.checked_mul(channels))
        .and_then(|samples| samples.checked_mul(format.bytes() as u64))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| {
            PixelError::Malformed(format!("{what} geometry {width}x{height}x{channels} overflows"))
        })
}
