// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for FITS header parsing.
//!
//! Each case parses header bytes built in memory by `fixture`, so a run needs
//! no file, no network and no clock. The bytes are built before the measured
//! closure and are never timed.

use std::path::Path;

use divan::black_box;
use metadata_fits::FitsExtractor;

const BLOCK: usize = 2880;
const CARD: usize = 80;

/// One 80-byte card: `KEYWORD = value / comment`, space padded.
fn card(keyword: &str, value: &str, comment: &str) -> [u8; CARD] {
    let text = format!("{keyword:<8}= {value:>20} / {comment}");
    let mut out = [b' '; CARD];
    let n = text.len().min(CARD);
    out[..n].copy_from_slice(&text.as_bytes()[..n]);
    out
}

/// A free-text card (`COMMENT`, `HISTORY`) with no value indicator.
fn note(keyword: &str, text: &str) -> [u8; CARD] {
    let text = format!("{keyword:<8}{text}");
    let mut out = [b' '; CARD];
    let n = text.len().min(CARD);
    out[..n].copy_from_slice(&text.as_bytes()[..n]);
    out
}

/// The cards an imaging program writes for one frame of `image_type`.
fn frame_cards(image_type: &str) -> Vec<[u8; CARD]> {
    vec![
        card("SIMPLE", "T", "conforms to FITS standard"),
        card("BITPIX", "16", "array data type"),
        card("NAXIS", "2", "number of array dimensions"),
        card("NAXIS1", "6248", "image width"),
        card("NAXIS2", "4176", "image height"),
        card("BZERO", "32768", "offset data range to that of unsigned short"),
        card("BSCALE", "1", "default scaling factor"),
        card("IMAGETYP", &format!("'{image_type}'"), "frame type"),
        card("FILTER", "'Ha'", "filter name"),
        card("OBJECT", "'NGC 7000'", "target"),
        card("EXPTIME", "300.0", "exposure time in seconds"),
        card("GAIN", "100", "sensor gain"),
        card("OFFSET", "50", "sensor offset"),
        card("XBINNING", "1", "horizontal binning"),
        card("YBINNING", "1", "vertical binning"),
        card("CCD-TEMP", "-10.0", "sensor temperature in C"),
        card("INSTRUME", "'ASI2600MM Pro'", "camera"),
        card("TELESCOP", "'RedCat 51'", "optical train"),
        card("FOCALLEN", "250", "focal length in mm"),
        card("XPIXSZ", "3.76", "pixel size in microns"),
        card("DATE-OBS", "'2026-10-12T21:00:00'", "UTC start of exposure"),
        card("DATE-LOC", "'2026-10-12T23:00:00'", "local start of exposure"),
        card("RA", "314.6833", "right ascension in degrees"),
        card("DEC", "44.5333", "declination in degrees"),
        card("SITELAT", "52.3702", "site latitude"),
        card("SITELONG", "4.8952", "site longitude"),
        card("SWCREATE", "'N.I.N.A. 3.1'", "capture software"),
    ]
}

/// Header bytes: `cards`, then `END`, padded to a whole number of blocks.
fn fixture(cards: &[[u8; CARD]]) -> Vec<u8> {
    let mut bytes: Vec<u8> = cards.iter().flatten().copied().collect();
    let mut end = [b' '; CARD];
    end[..3].copy_from_slice(b"END");
    bytes.extend_from_slice(&end);
    bytes.resize(bytes.len().div_ceil(BLOCK) * BLOCK, b' ');
    bytes
}

/// Parse `bytes` once, outside any measured closure, and check that the
/// fixture reads as a `expected` frame. A header that fails to parse would
/// otherwise be timed as an error path.
fn check_frame_type(file: &str, bytes: &[u8], expected: &str) {
    let metadata = FitsExtractor
        .extract_from_prefix(Path::new(file), bytes)
        .expect("fixture parses")
        .expect("fixture has metadata");
    assert_eq!(metadata.image_typ.as_deref(), Some(expected));
}

/// A light frame header in one 2880-byte block.
#[divan::bench]
fn light_frame_one_block(bencher: divan::Bencher) {
    let bytes = fixture(&frame_cards("LIGHT"));
    check_frame_type("light.fits", &bytes, "LIGHT");
    bencher.bench_local(|| {
        FitsExtractor.extract_from_prefix(black_box(Path::new("light.fits")), black_box(&bytes))
    });
}

/// A flat frame header in one block.
#[divan::bench]
fn flat_frame_one_block(bencher: divan::Bencher) {
    let bytes = fixture(&frame_cards("FLAT"));
    check_frame_type("flat.fits", &bytes, "FLAT");
    bencher.bench_local(|| {
        FitsExtractor.extract_from_prefix(black_box(Path::new("flat.fits")), black_box(&bytes))
    });
}

/// A header with `history` extra `HISTORY` cards, spanning several blocks.
#[divan::bench(args = [72, 180])]
fn light_frame_with_history(bencher: divan::Bencher, history: usize) {
    let mut cards = frame_cards("LIGHT");
    cards.extend((0..history).map(|n| note("HISTORY", &format!("calibration step {n} applied"))));
    let bytes = fixture(&cards);
    check_frame_type("history.fits", &bytes, "LIGHT");
    bencher.bench_local(|| {
        FitsExtractor.extract_from_prefix(black_box(Path::new("history.fits")), black_box(&bytes))
    });
}

fn main() {
    divan::main();
}
