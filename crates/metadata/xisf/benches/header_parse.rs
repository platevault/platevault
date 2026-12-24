// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for XISF header extraction.
//!
//! The container bytes are built outside the measured closure and parsed
//! through [`XisfExtractor::extract_from_prefix`], which does no I/O. No
//! benchmark asserts a time.

use std::fmt::Write as _;
use std::path::Path;

use divan::black_box;
use metadata_xisf::XisfExtractor;

/// Filler keywords on top of the light-frame keywords.
const EXTRA_KEYWORDS: usize = 100;

fn main() {
    divan::main();
}

const KEYWORDS: &[(&str, &str)] = &[
    ("IMAGETYP", "Light Frame"),
    ("OBJECT", "NGC 7000"),
    ("FILTER", "Ha"),
    ("DATE-OBS", "2026-09-14T22:41:07.123"),
    ("EXPTIME", "300.0"),
    ("GAIN", "100.0"),
    ("XBINNING", "1"),
    ("YBINNING", "1"),
    ("CCD-TEMP", "-10.0"),
    ("INSTRUME", "ZWO ASI2600MM Pro"),
    ("TELESCOP", "Esprit 100"),
    ("FOCALLEN", "550"),
    ("XPIXSZ", "3.76"),
    ("RA", "314.683333"),
    ("DEC", "44.516667"),
    ("ROTATANG", "12.5"),
    ("SWCREATE", "PixInsight 1.9"),
];

/// A monolithic XISF header: signature, XML length, reserved bytes, XML with
/// one `Image` carrying `KEYWORDS` plus `extra` filler keywords.
fn container(extra: usize) -> Vec<u8> {
    let mut keywords = String::new();
    for (name, value) in KEYWORDS {
        let _ =
            writeln!(keywords, "  <FITSKeyword name=\"{name}\" value=\"{value}\" comment=\"\" />");
    }
    for i in 0..extra {
        let _ = writeln!(
            keywords,
            "  <FITSKeyword name=\"HISTORY\" value=\"\" comment=\"step {i:04} of the chain\" />"
        );
    }
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<xisf version="1.0" xmlns="http://www.pixinsight.com/xisf">
 <Image geometry="4144:2822:1" sampleFormat="UInt16" colorSpace="Gray">
{keywords} </Image>
</xisf>"#
    );
    let mut out = Vec::with_capacity(16 + xml.len());
    out.extend_from_slice(b"XISF0100");
    out.extend_from_slice(&u32::try_from(xml.len()).expect("XML fits u32").to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(xml.as_bytes());
    out
}

/// Parse once during setup so a malformed fixture fails loudly instead of
/// benchmarking the error path.
fn checked(bytes: Vec<u8>) -> Vec<u8> {
    let parsed = XisfExtractor.extract_from_prefix(Path::new("fixture.xisf"), &bytes);
    assert!(matches!(parsed, Ok(Some(_))), "the XISF fixture must parse");
    bytes
}

#[divan::bench]
fn light_frame_header(bencher: divan::Bencher) {
    bencher.with_inputs(|| checked(container(EXTRA_KEYWORDS))).bench_refs(|bytes| {
        XisfExtractor.extract_from_prefix(Path::new("light.xisf"), black_box(bytes))
    });
}
