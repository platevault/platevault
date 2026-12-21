// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for capture grouping (`platevault_core::grouping`).
//!
//! The catalog is synthetic: assets are built in memory from FITS header bytes
//! and then copied with their own id, name and pointing. A run needs no file,
//! no database, no network and no clock. Setup runs before the measured
//! closure and is never timed.

use std::path::Path;

use divan::black_box;
use metadata_fits::FitsExtractor;
use platevault_core::grouping::regroup_assets;
use platevault_core::{
    Asset, Availability, CaptureMetadata, FileIdentity, FramingMargins, ImageFormat, NativePath,
    ObservationFingerprint, PathSensitivity, Quality, StandingSession, VolumeIdentity,
};
use uuid::Uuid;

const BLOCK: usize = 2880;
const CARD: usize = 80;

/// The capture setups of one imaging run: a light filter, or a calibration
/// frame type, on a night.
const SETUPS: [(&str, &str, &str); 6] = [
    ("LIGHT", "Ha", "2026-10-12T23:00:00"),
    ("LIGHT", "OIII", "2026-10-12T23:00:00"),
    ("LIGHT", "Ha", "2026-10-13T23:00:00"),
    ("LIGHT", "OIII", "2026-10-13T23:00:00"),
    ("DARK", "Ha", "2026-10-13T23:00:00"),
    ("FLAT", "Ha", "2026-10-13T23:00:00"),
];

/// One `KEYWORD = value` card, space padded to 80 bytes.
fn card(keyword: &str, value: &str) -> [u8; CARD] {
    let text = format!("{keyword:<8}= {value:>20}");
    let mut out = [b' '; CARD];
    out[..text.len()].copy_from_slice(text.as_bytes());
    out
}

/// The capture metadata a header with these keywords yields.
fn metadata(image_type: &str, filter: &str, date_loc: &str) -> CaptureMetadata {
    let cards = [
        card("IMAGETYP", &format!("'{image_type}'")),
        card("FILTER", &format!("'{filter}'")),
        card("EXPTIME", "300"),
        card("GAIN", "100"),
        card("OFFSET", "50"),
        card("INSTRUME", "'ASI2600MM'"),
        card("TELESCOP", "'RedCat 51'"),
        card("FOCALLEN", "250"),
        card("XPIXSZ", "3.76"),
        card("OBJECT", "'NGC 7000'"),
        card("DATE-OBS", &format!("'{date_loc}'")),
        card("DATE-LOC", &format!("'{date_loc}'")),
        card("RA", "314.7"),
        card("DEC", "44.3"),
    ];
    let mut bytes: Vec<u8> = cards.iter().flatten().copied().collect();
    let mut end = [b' '; CARD];
    end[..3].copy_from_slice(b"END");
    bytes.extend_from_slice(&end);
    bytes.resize(BLOCK, b' ');
    let raw = FitsExtractor
        .extract_from_prefix(Path::new("bench.fits"), &bytes)
        .expect("bench header parses")
        .expect("fits extension is supported");
    CaptureMetadata::from(&raw)
}

/// An asset holding `metadata`, named and identified by `index`.
fn asset(index: u128, metadata: &CaptureMetadata) -> Asset {
    let mut effective = metadata.clone();
    // A dither of a few arcminutes around the nominal pointing.
    let dither = f64::from(u32::try_from(index % 17).expect("below 17")) * 0.004;
    effective.ra_deg = Some(314.7 + dither);
    effective.dec_deg = Some(44.3 - dither);
    effective.wcs_ra_deg = None;
    effective.wcs_dec_deg = None;
    effective.mechanical_rotation_deg = None;
    effective.sky_rotation_deg = None;
    Asset {
        id: Uuid::from_u128(index + 1),
        location_id: Uuid::nil(),
        relative_path: NativePath::from_path(Path::new(&format!("frames/F_{index:05}.fits"))),
        fingerprint: ObservationFingerprint {
            identity: FileIdentity {
                volume: VolumeIdentity {
                    filesystem: "apfs".into(),
                    stable_id: Some("VOLUME".into()),
                    file_ids_stable: false,
                    case: PathSensitivity::Unknown,
                    normalization: PathSensitivity::Unknown,
                },
                file_id: None,
            },
            size_bytes: 5760,
            modified_ns: 1,
            content_sha256: None,
        },
        observation_revision: 1,
        decision_revision: 1,
        format: ImageFormat::Fits,
        availability: Availability::Available,
        observed: metadata.clone(),
        effective,
        quality: Quality::Unreviewed,
        quality_basis: None,
        verification_pending: false,
        last_observed_at: "2026-10-15T00:00:00Z".into(),
        last_verified_at: None,
    }
}

/// `count` assets spread evenly over the capture setups.
fn catalog(count: u128) -> Vec<Asset> {
    let metadata: Vec<CaptureMetadata> =
        SETUPS.iter().map(|(kind, filter, night)| metadata(kind, filter, night)).collect();
    (0..count)
        .map(|index| asset(index, &metadata[usize::try_from(index).unwrap() % SETUPS.len()]))
        .collect()
}

/// Group a catalog with no standing sessions: every frame is new.
#[divan::bench(args = [60, 600])]
fn regroup_new_frames(bencher: divan::Bencher, frames: u128) {
    let assets = catalog(frames);
    let margins = FramingMargins::default();
    bencher.bench_local(|| regroup_assets(black_box(&assets), black_box(&[]), black_box(&margins)));
}

/// Group a catalog whose sessions already stand, plus a tenth more frames.
#[divan::bench(args = [60, 600])]
fn regroup_with_standing_sessions(bencher: divan::Bencher, frames: u128) {
    let margins = FramingMargins::default();
    let assets = catalog(frames + frames / 10);
    let standing: Vec<StandingSession> =
        regroup_assets(&assets[..usize::try_from(frames).unwrap()], &[], &margins)
            .sessions
            .into_iter()
            .map(|session| StandingSession {
                key: session.key,
                asset_ids: session.asset_ids,
                framing: session.framing,
            })
            .collect();
    bencher.bench_local(|| {
        regroup_assets(black_box(&assets), black_box(&standing), black_box(&margins))
    });
}

fn main() {
    divan::main();
}
