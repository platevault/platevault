// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for XISF header parsing.
//!
//! Each case parses a container built in memory by `container`: the 16-byte
//! preamble and the XML header, with no pixel data. A run needs no file, no
//! network and no clock. The bytes are built before the measured closure and
//! are never timed.

use std::fmt::Write as _;
use std::path::Path;

use divan::black_box;
use metadata_xisf::XisfExtractor;

/// The `FITSKeyword` entries an imaging program writes for one frame.
fn frame_keywords(image_type: &str) -> Vec<(String, String)> {
    let pairs: [(&str, String); 21] = [
        ("IMAGETYP", image_type.to_owned()),
        ("FILTER", "Ha".to_owned()),
        ("OBJECT", "NGC 7000".to_owned()),
        ("EXPTIME", "300.0".to_owned()),
        ("GAIN", "100".to_owned()),
        ("OFFSET", "50".to_owned()),
        ("XBINNING", "1".to_owned()),
        ("YBINNING", "1".to_owned()),
        ("NAXIS1", "6248".to_owned()),
        ("NAXIS2", "4176".to_owned()),
        ("CCD-TEMP", "-10.0".to_owned()),
        ("INSTRUME", "ASI2600MM Pro".to_owned()),
        ("TELESCOP", "RedCat 51".to_owned()),
        ("FOCALLEN", "250".to_owned()),
        ("XPIXSZ", "3.76".to_owned()),
        ("DATE-OBS", "2026-10-12T21:00:00".to_owned()),
        ("DATE-LOC", "2026-10-12T23:00:00".to_owned()),
        ("RA", "314.6833".to_owned()),
        ("DEC", "44.5333".to_owned()),
        ("SITELAT", "52.3702".to_owned()),
        ("SITELONG", "4.8952".to_owned()),
    ];
    pairs.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()
}

/// An XISF container: signature, XML length, reserved word, then the XML
/// header carrying `keywords` and `properties` on one `<Image>`.
fn container(keywords: &[(String, String)], properties: usize) -> Vec<u8> {
    let mut body = String::new();
    for n in 0..properties {
        let _ = writeln!(
            body,
            "  <Property id=\"Instrument:Setting{n}\" type=\"String\" value=\"value {n}\"/>"
        );
    }
    for (name, value) in keywords {
        let _ =
            writeln!(body, "  <FITSKeyword name=\"{name}\" value=\"{value}\" comment=\"bench\" />");
    }
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\">\n \
         <Image geometry=\"6248:4176:1\" sampleFormat=\"UInt16\">\n{body} </Image>\n</xisf>"
    );
    let length = u32::try_from(xml.len()).expect("bench XML fits in u32");
    let mut out = Vec::with_capacity(16 + xml.len());
    out.extend_from_slice(b"XISF0100");
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(xml.as_bytes());
    out
}

/// Parse `bytes` once, outside any measured closure, and check that the
/// fixture reads as a `expected` frame. A header that fails to parse would
/// otherwise be timed as an error path.
fn check_frame_type(file: &str, bytes: &[u8], expected: &str) {
    let metadata = XisfExtractor
        .extract_from_prefix(Path::new(file), bytes)
        .expect("fixture parses")
        .expect("fixture has metadata");
    assert_eq!(metadata.image_typ.as_deref(), Some(expected));
}

/// A light frame header with FITS keywords only.
#[divan::bench]
fn light_frame_keywords(bencher: divan::Bencher) {
    let bytes = container(&frame_keywords("LIGHT"), 0);
    check_frame_type("light.xisf", &bytes, "LIGHT");
    bencher.bench_local(|| {
        XisfExtractor.extract_from_prefix(black_box(Path::new("light.xisf")), black_box(&bytes))
    });
}

/// A flat frame header with FITS keywords only.
#[divan::bench]
fn flat_frame_keywords(bencher: divan::Bencher) {
    let bytes = container(&frame_keywords("FLAT"), 0);
    check_frame_type("flat.xisf", &bytes, "FLAT");
    bencher.bench_local(|| {
        XisfExtractor.extract_from_prefix(black_box(Path::new("flat.xisf")), black_box(&bytes))
    });
}

/// A light frame header that also carries `properties` `<Property>` elements.
#[divan::bench(args = [50, 400])]
fn light_frame_with_properties(bencher: divan::Bencher, properties: usize) {
    let bytes = container(&frame_keywords("LIGHT"), properties);
    check_frame_type("props.xisf", &bytes, "LIGHT");
    bencher.bench_local(|| {
        XisfExtractor.extract_from_prefix(black_box(Path::new("props.xisf")), black_box(&bytes))
    });
}

fn main() {
    divan::main();
}
