// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for FITS header extraction.
//!
//! The header bytes are built once per measurement outside the measured
//! closure and parsed through [`FitsExtractor::extract_from_prefix`], which
//! does no I/O. No benchmark asserts a time.

use std::path::Path;

use divan::black_box;
use metadata_fits::FitsExtractor;

const BLOCK: usize = 2880;
const CARD: usize = 80;

fn main() {
    divan::main();
}

/// Cards a capture program writes for one light frame.
const LIGHT_CARDS: &[&str] = &[
    "SIMPLE  =                    T / file conforms to FITS standard",
    "BITPIX  =                   16 / bits per data value",
    "NAXIS   =                    2 / number of axes",
    "NAXIS1  =                 4144 / width",
    "NAXIS2  =                 2822 / height",
    "IMAGETYP= 'Light Frame'        / frame type",
    "OBJECT  = 'NGC 7000'           / target",
    "FILTER  = 'Ha      '           / filter",
    "DATE-OBS= '2026-09-14T22:41:07.123' / start of exposure",
    "EXPTIME =                300.0 / seconds",
    "GAIN    =                100.0 / camera gain",
    "OFFSET  =                   30 / camera offset",
    "XBINNING=                    1 / binning",
    "YBINNING=                    1 / binning",
    "CCD-TEMP=                -10.0 / sensor temperature",
    "INSTRUME= 'ZWO ASI2600MM Pro'  / camera",
    "TELESCOP= 'Esprit 100'         / telescope",
    "FOCALLEN=                  550 / focal length mm",
    "XPIXSZ  =                 3.76 / pixel size um",
    "RA      =           314.683333 / pointing RA deg",
    "DEC     =            44.516667 / pointing Dec deg",
    "OBJCTRA = '20 58 44'           / target RA",
    "OBJCTDEC= '+44 31 00'          / target Dec",
    "ROTATANG=                 12.5 / rotator angle",
    "SITELAT =              52.3702 / site latitude",
    "SITELONG=               4.8952 / site longitude",
    "SWCREATE= 'N.I.N.A. 3.1'       / capture software",
];

fn pad(card: &str) -> [u8; CARD] {
    let mut out = [b' '; CARD];
    out[..card.len()].copy_from_slice(card.as_bytes());
    out
}

/// The cards, `END`, then space padding to a whole number of blocks.
fn header_bytes(cards: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for card in cards {
        bytes.extend_from_slice(&pad(card));
    }
    bytes.extend_from_slice(&pad("END"));
    bytes.resize(bytes.len().div_ceil(BLOCK) * BLOCK, b' ');
    bytes
}

/// Parse once during setup so a malformed fixture fails loudly instead of
/// benchmarking the error path.
fn checked(bytes: Vec<u8>) -> Vec<u8> {
    let parsed = FitsExtractor.extract_from_prefix(Path::new("fixture.fits"), &bytes);
    assert!(matches!(parsed, Ok(Some(_))), "the FITS fixture must parse");
    bytes
}

fn light_cards() -> Vec<String> {
    LIGHT_CARDS.iter().map(|c| (*c).to_owned()).collect()
}

#[divan::bench]
fn light_frame_one_block(bencher: divan::Bencher) {
    bencher.with_inputs(|| checked(header_bytes(&light_cards()))).bench_refs(|bytes| {
        FitsExtractor.extract_from_prefix(Path::new("light.fits"), black_box(bytes))
    });
}
