// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Seeded synthetic frames and FITS/XISF writers (test-only `fixtures`
//! feature).
//!
//! The generator renders background, Gaussian noise, elliptical Gaussian
//! stars, hot pixels, cosmic-ray streaks, saturated plateaus, clipping, CFA
//! modulation and explicit overrides (NaN, infinities) from a seed, with the
//! same samples on every run. The writers emit every supported FITS BITPIX and
//! XISF sample format, storage, byte order and codec, so decoder tests compare
//! decoded samples with the stored samples that were written.

use std::fmt::Write as _;
use std::io::Write as _;

use crate::{ByteOrder, Codec, PixelError, PixelStorage, SampleFormat, Scaling, StoredSamples};

/// FITS block length.
pub const FITS_BLOCK: usize = 2880;

pub use subframe_metrics::fixtures::{
    CfaModulation, Plateau, SeededRng, Streak, SyntheticFrame, SyntheticStar, FWHM_PER_SIGMA,
};

/// Converts physical values to stored samples: `(value - zero) / scale`,
/// rounded and clamped to the integer range, or narrowed for floats.
/// A NaN stored as an integer becomes 0.
#[must_use]
pub fn quantize(values: &[f64], format: SampleFormat, scaling: Scaling) -> StoredSamples {
    let stored = values.iter().map(|value| (value - scaling.zero) / scaling.scale);
    macro_rules! integers {
        ($variant:ident, $ty:ty) => {
            StoredSamples::$variant(
                stored
                    .map(|value| value.round().clamp(<$ty>::MIN as f64, <$ty>::MAX as f64) as $ty)
                    .collect(),
            )
        };
    }
    match format {
        SampleFormat::U8 => integers!(U8, u8),
        SampleFormat::I16 => integers!(I16, i16),
        SampleFormat::U16 => integers!(U16, u16),
        SampleFormat::I32 => integers!(I32, i32),
        SampleFormat::U32 => integers!(U32, u32),
        SampleFormat::I64 => integers!(I64, i64),
        SampleFormat::F32 => StoredSamples::F32(stored.map(|value| value as f32).collect()),
        SampleFormat::F64 => StoredSamples::F64(stored.collect()),
    }
}

/// Writes one integer stored value, such as a FITS BLANK, at `index`.
/// Float samples are left unchanged and `false` is returned.
pub fn set_integer(samples: &mut StoredSamples, index: usize, stored: i64) -> bool {
    match samples {
        StoredSamples::U8(values) => values[index] = stored as u8,
        StoredSamples::I16(values) => values[index] = stored as i16,
        StoredSamples::U16(values) => values[index] = stored as u16,
        StoredSamples::I32(values) => values[index] = stored as i32,
        StoredSamples::U32(values) => values[index] = stored as u32,
        StoredSamples::I64(values) => values[index] = stored,
        StoredSamples::F32(_) | StoredSamples::F64(_) => return false,
    }
    true
}

fn sample_bytes(samples: &StoredSamples, order: &[usize], byte_order: ByteOrder) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(order.len() * samples.format().bytes());
    macro_rules! encode {
        ($values:expr) => {
            for &index in order {
                let value = $values[index];
                match byte_order {
                    ByteOrder::Big => bytes.extend_from_slice(&value.to_be_bytes()),
                    ByteOrder::Little => bytes.extend_from_slice(&value.to_le_bytes()),
                }
            }
        };
    }
    match samples {
        StoredSamples::U8(values) => encode!(values),
        StoredSamples::I16(values) => encode!(values),
        StoredSamples::U16(values) => encode!(values),
        StoredSamples::I32(values) => encode!(values),
        StoredSamples::U32(values) => encode!(values),
        StoredSamples::I64(values) => encode!(values),
        StoredSamples::F32(values) => encode!(values),
        StoredSamples::F64(values) => encode!(values),
    }
    bytes
}

fn check_len(
    samples: &StoredSamples,
    width: u32,
    height: u32,
    channels: u32,
) -> Result<(), PixelError> {
    let expected = width as usize * height as usize * channels as usize;
    if channels == 0 || samples.len() != expected {
        return Err(PixelError::Malformed(format!(
            "{} samples for a {width}x{height}x{channels} image",
            samples.len()
        )));
    }
    Ok(())
}

/// A FITS primary image to write. `samples` hold every channel plane after
/// plane, as NAXIS3 orders them.
#[derive(Clone, Debug)]
pub struct FitsImage<'a> {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub samples: &'a StoredSamples,
    pub scaling: Scaling,
    pub blank: Option<i64>,
    /// Extra cards as `(keyword, value text)`; string values carry their
    /// quotes, such as `'RGGB'`.
    pub cards: &'a [(&'a str, String)],
}

fn card(text: &str) -> [u8; 80] {
    let mut card = [b' '; 80];
    let bytes = text.as_bytes();
    let len = bytes.len().min(80);
    card[..len].copy_from_slice(&bytes[..len]);
    card
}

fn value_card(keyword: &str, value: &str) -> [u8; 80] {
    if value.starts_with('\'') {
        card(&format!("{keyword:<8}= {value}"))
    } else {
        card(&format!("{keyword:<8}= {value:>20}"))
    }
}

/// Writes a single-HDU FITS file: header blocks up to END, then the
/// big-endian data unit padded with zeros to the block length.
///
/// # Errors
///
/// `Unsupported` for unsigned 16- and 32-bit samples, which FITS stores as
/// signed values with BZERO; `Malformed` when the sample count does not match
/// the geometry.
pub fn write_fits(image: &FitsImage<'_>) -> Result<Vec<u8>, PixelError> {
    check_len(image.samples, image.width, image.height, image.channels)?;
    let bitpix = match image.samples.format() {
        SampleFormat::U8 => 8,
        SampleFormat::I16 => 16,
        SampleFormat::I32 => 32,
        SampleFormat::I64 => 64,
        SampleFormat::F32 => -32,
        SampleFormat::F64 => -64,
        format @ (SampleFormat::U16 | SampleFormat::U32) => {
            return Err(PixelError::Unsupported(format!(
                "FITS has no {format:?} BITPIX; store signed samples with BZERO"
            )))
        }
    };
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&value_card("SIMPLE", "T"));
    bytes.extend_from_slice(&value_card("BITPIX", &bitpix.to_string()));
    let naxis = if image.channels > 1 { 3 } else { 2 };
    bytes.extend_from_slice(&value_card("NAXIS", &naxis.to_string()));
    bytes.extend_from_slice(&value_card("NAXIS1", &image.width.to_string()));
    bytes.extend_from_slice(&value_card("NAXIS2", &image.height.to_string()));
    if naxis == 3 {
        bytes.extend_from_slice(&value_card("NAXIS3", &image.channels.to_string()));
    }
    if image.scaling.zero != 0.0 {
        bytes.extend_from_slice(&value_card("BZERO", &format!("{:?}", image.scaling.zero)));
    }
    if (image.scaling.scale - 1.0).abs() > 0.0 {
        bytes.extend_from_slice(&value_card("BSCALE", &format!("{:?}", image.scaling.scale)));
    }
    if let Some(blank) = image.blank {
        bytes.extend_from_slice(&value_card("BLANK", &blank.to_string()));
    }
    for (keyword, value) in image.cards {
        bytes.extend_from_slice(&value_card(keyword, value));
    }
    bytes.extend_from_slice(&card("END"));
    bytes.resize(bytes.len().div_ceil(FITS_BLOCK) * FITS_BLOCK, b' ');
    let order: Vec<usize> = (0..image.samples.len()).collect();
    bytes.extend(sample_bytes(image.samples, &order, ByteOrder::Big));
    bytes.resize(bytes.len().div_ceil(FITS_BLOCK) * FITS_BLOCK, 0);
    Ok(bytes)
}

/// An XISF monolithic image to write. `samples` hold every channel plane
/// after plane; Normal storage interleaves them on write.
#[derive(Clone, Debug)]
pub struct XisfImage<'a> {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub samples: &'a StoredSamples,
    pub storage: PixelStorage,
    pub byte_order: ByteOrder,
    pub codec: Option<Codec>,
    pub shuffle: bool,
    /// Uncompressed bytes per compressed subblock; `None` compresses the
    /// block whole.
    pub subblock_size: Option<usize>,
    pub color_space: Option<&'a str>,
    pub bounds: Option<(f64, f64)>,
    pub cfa_pattern: Option<&'a str>,
    /// FITS keywords as `(name, value text)`.
    pub keywords: &'a [(&'a str, &'a str)],
}

impl<'a> XisfImage<'a> {
    /// A Planar, little-endian, uncompressed image.
    #[must_use]
    pub const fn new(width: u32, height: u32, channels: u32, samples: &'a StoredSamples) -> Self {
        Self {
            width,
            height,
            channels,
            samples,
            storage: PixelStorage::Planar,
            byte_order: ByteOrder::Little,
            codec: None,
            shuffle: false,
            subblock_size: None,
            color_space: None,
            bounds: None,
            cfa_pattern: None,
            keywords: &[],
        }
    }
}

fn xml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Byte shuffling as XISF defines it: every item's first byte, then every
/// second byte, and so on; a trailing partial item is copied unchanged.
#[must_use]
pub fn shuffle(bytes: &[u8], item_size: usize) -> Vec<u8> {
    let items = bytes.len() / item_size;
    let mut out = Vec::with_capacity(bytes.len());
    for byte in 0..item_size {
        for item in 0..items {
            out.push(bytes[item * item_size + byte]);
        }
    }
    out.extend_from_slice(&bytes[items * item_size..]);
    out
}

/// Writes a monolithic XISF file with one attached image.
///
/// # Errors
///
/// `Unsupported` for signed integer samples, which XISF images do not store;
/// `Malformed` when the sample count does not match the geometry.
#[allow(clippy::too_many_lines)]
pub fn write_xisf(image: &XisfImage<'_>) -> Result<Vec<u8>, PixelError> {
    check_len(image.samples, image.width, image.height, image.channels)?;
    let format = image.samples.format();
    let format_name = match format {
        SampleFormat::U8 => "UInt8",
        SampleFormat::U16 => "UInt16",
        SampleFormat::U32 => "UInt32",
        SampleFormat::F32 => "Float32",
        SampleFormat::F64 => "Float64",
        other => {
            return Err(PixelError::Unsupported(format!("XISF image sample format {other:?}")))
        }
    };
    let plane = image.width as usize * image.height as usize;
    let order: Vec<usize> = match image.storage {
        PixelStorage::Planar => (0..image.samples.len()).collect(),
        PixelStorage::Normal => (0..plane)
            .flat_map(|pixel| {
                (0..image.channels as usize).map(move |channel| channel * plane + pixel)
            })
            .collect(),
    };
    let raw = sample_bytes(image.samples, &order, image.byte_order);
    let (block, compression, subblocks) = match image.codec {
        None => (raw, None, None),
        Some(codec) => {
            let input = if image.shuffle { shuffle(&raw, format.bytes()) } else { raw.clone() };
            let compress = |part: &[u8]| -> Result<Vec<u8>, PixelError> {
                Ok(match codec {
                    Codec::Zlib => {
                        let mut encoder = flate2::write::ZlibEncoder::new(
                            Vec::new(),
                            flate2::Compression::default(),
                        );
                        encoder.write_all(part)?;
                        encoder.finish()?
                    }
                    Codec::Lz4 | Codec::Lz4Hc => lz4_flex::block::compress(part),
                })
            };
            let (compressed, subblocks) = match image.subblock_size {
                None => (compress(&input)?, None),
                Some(size) => {
                    let mut compressed = Vec::new();
                    let mut sizes = Vec::new();
                    for part in input.chunks(size.max(1)) {
                        let packed = compress(part)?;
                        sizes.push(format!("{},{}", packed.len(), part.len()));
                        compressed.extend(packed);
                    }
                    (compressed, Some(sizes.join(":")))
                }
            };
            let name = match codec {
                Codec::Zlib => "zlib",
                Codec::Lz4 => "lz4",
                Codec::Lz4Hc => "lz4hc",
            };
            let attribute = if image.shuffle {
                format!("{name}+sh:{}:{}", raw.len(), format.bytes())
            } else {
                format!("{name}:{}", raw.len())
            };
            (compressed, Some(attribute), subblocks)
        }
    };
    let color_space = image.color_space.unwrap_or(if image.channels == 1 { "Gray" } else { "RGB" });
    let mut children = String::new();
    for (name, value) in image.keywords {
        let _ = write!(
            children,
            "<FITSKeyword name=\"{}\" value=\"{}\" comment=\"\"/>",
            xml_escape(name),
            xml_escape(value)
        );
    }
    if let Some(pattern) = image.cfa_pattern {
        let _ = write!(
            children,
            "<ColorFilterArray pattern=\"{}\" width=\"2\" height=\"2\"/>",
            xml_escape(pattern)
        );
    }
    let xml_for = |position: usize| {
        let mut attributes = format!(
            "geometry=\"{}:{}:{}\" sampleFormat=\"{format_name}\" colorSpace=\"{}\" location=\"attachment:{position}:{}\"",
            image.width,
            image.height,
            image.channels,
            xml_escape(color_space),
            block.len()
        );
        attributes.push_str(match image.storage {
            PixelStorage::Planar => " pixelStorage=\"Planar\"",
            PixelStorage::Normal => " pixelStorage=\"Normal\"",
        });
        if image.byte_order == ByteOrder::Big {
            attributes.push_str(" byteOrder=\"big\"");
        }
        if let Some(compression) = &compression {
            let _ = write!(attributes, " compression=\"{compression}\"");
        }
        if let Some(subblocks) = &subblocks {
            let _ = write!(attributes, " subblocks=\"{subblocks}\"");
        }
        if let Some((low, high)) = image.bounds {
            let _ = write!(attributes, " bounds=\"{low:?}:{high:?}\"");
        }
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\"><Image {attributes}>{children}</Image></xisf>"
        )
    };
    let mut position = 4096;
    let mut xml = xml_for(position);
    while 16 + xml.len() > position {
        position = (16 + xml.len()).div_ceil(4096) * 4096;
        xml = xml_for(position);
    }
    let mut bytes = Vec::with_capacity(position + block.len());
    bytes.extend_from_slice(b"XISF0100");
    bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(xml.as_bytes());
    bytes.resize(position, 0);
    bytes.extend_from_slice(&block);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seed: u64) -> SyntheticFrame {
        SyntheticFrame {
            stars: vec![SyntheticStar {
                x: 20.3,
                y: 17.8,
                amplitude: 4000.0,
                sigma_major: 2.0,
                sigma_minor: 1.5,
                angle_deg: 30.0,
            }],
            hot_pixels: vec![(3, 4, 30000.0)],
            ..SyntheticFrame::new(48, 40, seed, 1000.0, 10.0)
        }
    }

    #[test]
    fn the_same_seed_renders_identical_samples_and_another_seed_differs() {
        let first = frame(7).render();
        let second = frame(7).render();
        assert_eq!(first.len(), 48 * 40);
        let bits = |values: &[f64]| values.iter().map(|value| value.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&first), bits(&second));
        assert_ne!(bits(&first), bits(&frame(8).render()));
    }
}
