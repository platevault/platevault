// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! FITS primary-image decoding.

use std::io::Read;
use std::sync::atomic::AtomicBool;

use fits_header::Header;

use super::{check, data_len, read_exact, samples_from_bytes, type_maximum, Footprint, RawLayout};
use crate::{
    ByteOrder, CfaEvidence, CfaSource, Container, DecodedImage, PixelError, Plane, PlaneKind,
    SampleFormat, Saturation, SaturationSource, Scaling, StructureEvidence,
};

const BLOCK: usize = 2880;
const CARD: usize = 80;
/// Header blocks read before refusing a header without END.
const MAX_HEADER_BLOCKS: usize = 4096;

fn malformed(what: impl Into<String>) -> PixelError {
    PixelError::Malformed(what.into())
}

/// Reads header blocks up to the one holding END and parses the cards; with
/// the header's length in bytes.
fn read_header(
    reader: &mut dyn Read,
    canceled: &AtomicBool,
) -> Result<(Header, usize), PixelError> {
    let mut bytes = Vec::new();
    for _ in 0..MAX_HEADER_BLOCKS {
        check(canceled)?;
        let block = read_exact(reader, BLOCK, canceled, "FITS header")?;
        let end = block
            .chunks(CARD)
            .any(|card| card.starts_with(b"END") && card[3..8].iter().all(|byte| *byte == b' '));
        bytes.extend_from_slice(&block);
        if end {
            let header = Header::parse(&bytes)
                .map_err(|error| malformed(format!("FITS header: {error}")))?;
            return Ok((header, bytes.len()));
        }
    }
    Err(malformed("FITS header without END"))
}

fn integer(header: &Header, key: &str) -> Result<Option<i64>, PixelError> {
    header.get::<i64>(key).map_err(|error| malformed(format!("FITS {key} card: {error}")))
}

fn float(header: &Header, key: &str) -> Result<Option<f64>, PixelError> {
    header.get::<f64>(key).map_err(|error| malformed(format!("FITS {key} card: {error}")))
}

/// A string card as recorded, without trailing blanks; `None` when absent or
/// not a string.
fn text(header: &Header, key: &str) -> Option<String> {
    header.get_str(key).ok().flatten().map(|value| value.trim_end().to_owned())
}

/// Evidence integers stay as recorded: an integral real reads as its integer,
/// anything else as absent.
fn evidence_integer(header: &Header, key: &str) -> Option<i64> {
    match header.get::<i64>(key) {
        Ok(value) => value,
        Err(_) => header
            .get::<f64>(key)
            .ok()
            .flatten()
            .filter(|value| value.fract() == 0.0 && value.abs() < 9.0e15)
            .map(|value| value as i64),
    }
}

/// Names the feature of a primary HDU without an image.
fn extension_feature(reader: &mut dyn Read, canceled: &AtomicBool) -> PixelError {
    match read_header(reader, canceled) {
        Ok((extension, _)) => {
            if extension.get::<bool>("ZIMAGE").ok().flatten() == Some(true) {
                PixelError::Unsupported("FITS tile compression (ZIMAGE binary table)".into())
            } else if text(&extension, "XTENSION").as_deref().map(str::trim) == Some("IMAGE") {
                PixelError::Unsupported("FITS image in an extension HDU".into())
            } else {
                PixelError::Unsupported("FITS file without a primary image".into())
            }
        }
        Err(PixelError::Canceled) => PixelError::Canceled,
        Err(_) => PixelError::Unsupported("FITS file without a primary image".into()),
    }
}

fn axis(header: &Header, key: &str) -> Result<u32, PixelError> {
    let value =
        integer(header, key)?.ok_or_else(|| malformed(format!("FITS {key} card missing")))?;
    if value < 1 {
        return Err(PixelError::Unsupported(format!("FITS empty image ({key} = {value})")));
    }
    u32::try_from(value).map_err(|_| malformed(format!("FITS {key} = {value} out of range")))
}

/// The primary image's geometry, sample type and scaling, checked.
struct Primary {
    naxis: i64,
    format: SampleFormat,
    width: u32,
    height: u32,
    channels: u32,
    scaling: Scaling,
    blank: Option<i64>,
}

/// Reads the primary image's parameters; `None` when NAXIS is 0.
fn primary(header: &Header) -> Result<Option<Primary>, PixelError> {
    match header.get::<bool>("SIMPLE") {
        Ok(Some(true)) => {}
        _ => return Err(malformed("FITS SIMPLE card is not T")),
    }
    let naxis = integer(header, "NAXIS")?.ok_or_else(|| malformed("FITS NAXIS card missing"))?;
    if naxis == 0 {
        return Ok(None);
    }
    if !(2..=3).contains(&naxis) {
        return Err(PixelError::Unsupported(format!("FITS NAXIS = {naxis}")));
    }
    let bitpix = integer(header, "BITPIX")?.ok_or_else(|| malformed("FITS BITPIX card missing"))?;
    let format = match bitpix {
        8 => SampleFormat::U8,
        16 => SampleFormat::I16,
        32 => SampleFormat::I32,
        64 => SampleFormat::I64,
        -32 => SampleFormat::F32,
        -64 => SampleFormat::F64,
        other => return Err(malformed(format!("FITS BITPIX = {other}"))),
    };
    let width = axis(header, "NAXIS1")?;
    let height = axis(header, "NAXIS2")?;
    let channels = if naxis == 3 { axis(header, "NAXIS3")? } else { 1 };
    let scaling = Scaling {
        zero: float(header, "BZERO")?.unwrap_or(0.0),
        scale: float(header, "BSCALE")?.unwrap_or(1.0),
    };
    if !scaling.zero.is_finite() || !scaling.scale.is_finite() || scaling.scale == 0.0 {
        return Err(malformed(format!("FITS BZERO/BSCALE = {}/{}", scaling.zero, scaling.scale)));
    }
    let blank = if format.is_float() { None } else { integer(header, "BLANK")? };
    Ok(Some(Primary { naxis, format, width, height, channels, scaling, blank }))
}

/// Where the first plane's samples sit, from the header alone (spec 053).
pub(super) fn layout(
    reader: &mut dyn Read,
    canceled: &AtomicBool,
) -> Result<RawLayout, PixelError> {
    let (header, header_len) = read_header(reader, canceled)?;
    let Some(image) = primary(&header)? else {
        return Err(PixelError::Unsupported("FITS file without a primary image".into()));
    };
    let data_bytes = data_len(
        u64::from(image.width),
        u64::from(image.height),
        u64::from(image.channels),
        image.format,
        "FITS",
    )? as u64;
    Ok(RawLayout {
        offset: header_len as u64,
        data_bytes,
        width: image.width,
        height: image.height,
        format: image.format,
        order: ByteOrder::Big,
        sample_stride: image.format.bytes() as u64,
        scaling: image.scaling,
        blank: image.blank,
    })
}

pub(super) fn decode<G>(
    reader: &mut dyn Read,
    canceled: &AtomicBool,
    admit: impl FnOnce(Footprint) -> Result<G, PixelError>,
) -> Result<(DecodedImage, G), PixelError> {
    let (header, header_len) = read_header(reader, canceled)?;
    let Some(Primary { naxis, format, width, height, channels, scaling, blank }) =
        primary(&header)?
    else {
        return Err(extension_feature(reader, canceled));
    };
    let saturation = match float(&header, "SATURATE")? {
        Some(level) if level.is_finite() => {
            Saturation { level: Some(level), source: SaturationSource::SaturateKeyword }
        }
        _ if format.is_float() => Saturation::UNKNOWN,
        _ => type_maximum(format, scaling),
    };
    let len = data_len(u64::from(width), u64::from(height), u64::from(channels), format, "FITS")?;
    // The parsed header, the data unit as read and the samples converted
    // from it coexist.
    let decode_bytes = (len as u64).saturating_mul(2).saturating_add(header_len as u64);
    let admitted = admit(Footprint::new(width, height, channels, len, decode_bytes))?;
    let bytes = read_exact(reader, len, canceled, "FITS data unit")?;
    check(canceled)?;
    let plane_bytes = len / channels as usize;
    let cfa = text(&header, "BAYERPAT").map(|pattern| CfaEvidence {
        pattern: Some(pattern.trim().to_owned()),
        x_offset: evidence_integer(&header, "XBAYROFF"),
        y_offset: evidence_integer(&header, "YBAYROFF"),
        row_order: text(&header, "ROWORDER").map(|order| order.trim().to_owned()),
        source: CfaSource::BayerpatKeyword,
    });
    let planes = (0..channels)
        .map(|index| {
            let start = index as usize * plane_bytes;
            let kind = match (&cfa, channels) {
                (Some(evidence), 1) => PlaneKind::CfaMosaic(evidence.clone()),
                (_, 1) => PlaneKind::Mono,
                _ => PlaneKind::Channel { index, count: channels, color_space: None },
            };
            Plane {
                width,
                height,
                kind,
                samples: samples_from_bytes(
                    &bytes[start..start + plane_bytes],
                    format,
                    ByteOrder::Big,
                ),
                scaling,
                blank,
                saturation,
            }
        })
        .collect();
    let mut geometry = vec![u64::from(width), u64::from(height)];
    if naxis == 3 {
        geometry.push(u64::from(channels));
    }
    let image = DecodedImage {
        container: Container::Fits,
        planes,
        evidence: StructureEvidence {
            sample_format: format,
            geometry,
            byte_order: ByteOrder::Big,
            storage: None,
            compression: None,
            color_space: None,
            bounds: None,
        },
    };
    Ok((image, admitted))
}
