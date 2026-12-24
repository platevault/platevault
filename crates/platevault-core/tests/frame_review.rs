// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//! Composed frame review acceptance (spec 067): generated FITS and XISF
//! frames indexed through Library scans, measured, previewed and disclosed
//! through `FrameReview`. Every fixture file is only ever read, its SHA-256
//! manifest is compared after each scenario, and no library record changes.
#![allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::float_cmp
)]

#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use persistence_library::{SessionBrowseQuery, SessionQuery};
use platevault_core::frame_review::FrameReview;
use platevault_core::library::Library;
use platevault_core::*;
use platevault_pixels::fixtures::{
    quantize, set_integer, write_fits, write_xisf, CfaModulation, FitsImage, SyntheticFrame,
    SyntheticStar, XisfImage,
};

use platevault_pixels::{SampleFormat as StoredFormat, Scaling as StoredScaling, StoredSamples};
use tokio::sync::broadcast;
use uuid::Uuid;

/// FITS stores unsigned 16-bit data as signed samples with this BZERO.
const BZERO: StoredScaling = StoredScaling { zero: 32768.0, scale: 1.0 };
const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Capture header cards: one night per `night`, five minutes per `index`.
fn header(filter: &str, night: usize, index: usize) -> Vec<(&'static str, String)> {
    let minutes = 18 * 60 + index * 5;
    vec![
        ("IMAGETYP", "'LIGHT'".into()),
        ("INSTRUME", "'ASI2600MM'".into()),
        ("TELESCOP", "'RedCat 51'".into()),
        ("OBJECT", "'NGC 7000'".into()),
        ("FILTER", format!("'{filter}'")),
        ("EXPTIME", "300".into()),
        (
            "DATE-OBS",
            format!("'2026-09-{:02}T{:02}:{:02}:00'", 10 + night, minutes / 60, minutes % 60),
        ),
        ("SITELAT", "52.0".into()),
        ("SITELONG", "4.5".into()),
    ]
}

fn fits_file(
    path: &Path,
    frame: &SyntheticFrame,
    samples: &StoredSamples,
    scaling: StoredScaling,
    blank: Option<i64>,
    cards: &[(&str, String)],
) {
    let bytes = write_fits(&FitsImage {
        width: frame.width,
        height: frame.height,
        channels: 1,
        samples,
        scaling,
        blank,
        cards,
    })
    .unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// An unsigned 16-bit FITS frame (signed samples with BZERO 32768).
fn fits_u16(path: &Path, frame: &SyntheticFrame, cards: &[(&str, String)]) {
    let samples = quantize(&frame.render(), StoredFormat::I16, BZERO);
    fits_file(path, frame, &samples, BZERO, None, cards);
}

fn xisf_u16(path: &Path, frame: &SyntheticFrame, cards: &[(&str, String)], cfa: Option<&str>) {
    let samples = quantize(&frame.render(), StoredFormat::U16, StoredScaling::IDENTITY);
    let keywords: Vec<(&str, &str)> =
        cards.iter().map(|(key, value)| (*key, value.as_str())).collect();
    let bytes = write_xisf(&XisfImage {
        cfa_pattern: cfa,
        keywords: &keywords,
        ..XisfImage::new(frame.width, frame.height, 1, &samples)
    })
    .unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn star(x: f64, y: f64, amplitude: f64, sigma_major: f64, sigma_minor: f64) -> SyntheticStar {
    SyntheticStar { x, y, amplitude, sigma_major, sigma_minor, angle_deg: 30.0 }
}

/// A 64×64 frame with two well-exposed stars.
fn star_frame(seed: u64) -> SyntheticFrame {
    SyntheticFrame {
        stars: vec![star(20.3, 21.6, 3000.0, 2.0, 1.8), star(44.7, 40.2, 2000.0, 1.9, 1.9)],
        ..SyntheticFrame::new(64, 64, seed, 1000.0, 10.0)
    }
}

/// `count` frames over nights of 52: FITS on even nights, XISF on odd ones.
fn write_frames(root: &Path, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| {
            let night = index / 52;
            let extension = if night % 2 == 0 { "fits" } else { "xisf" };
            let name = format!("n{night}_{index:03}.{extension}");
            let cards = header("Ha", night, index % 52);
            let frame = star_frame(index as u64 + 1);
            if night % 2 == 0 {
                fits_u16(&root.join(&name), &frame, &cards);
            } else {
                xisf_u16(&root.join(&name), &frame, &cards, None);
            }
            name
        })
        .collect()
}

/// Poll the durable status until the run leaves Running, failing only once no
/// frame has settled for two minutes.
///
/// A loaded runner can outlast any fixed total budget while still settling
/// frame after frame. A frame's contained read probes its volume at most three
/// times (root, file, root), and on Windows a probe is a PowerShell CIM query
/// bounded at 30 s, so a worker settles its frame within 90 s or fails it.
async fn finished(review: &FrameReview, run: Uuid) -> MeasurementRun {
    const STALLED: Duration = Duration::from_secs(120);
    let mut remaining = None;
    let mut deadline = tokio::time::Instant::now() + STALLED;
    loop {
        let status = review.measurement_status(run).await.unwrap();
        if status.state != RunState::Running {
            return status;
        }
        if remaining != Some(status.counters.remaining) {
            remaining = Some(status.counters.remaining);
            deadline = tokio::time::Instant::now() + STALLED;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run must settle: no frame settled for {STALLED:?}: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Wait until `run` publishes a settled frame, allowing more than the 90 s a worker
/// settles a frame in (see `finished`).
async fn settled_frame(progress: &mut broadcast::Receiver<MeasurementProgress>, run: Uuid) {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            match progress.recv().await {
                Ok(event) if event.operation_id == run && event.asset_id.is_some() => {
                    assert!(event.frame_state.is_some(), "a settled frame carries its state");
                    return;
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(error) => panic!("progress closed: {error}"),
            }
        }
    })
    .await
    .expect("a frame must settle");
}

/// Drop the digest and verification time from every record in `value`: a
/// measurement binds the digest it hashed to an asset that held none
/// (PIX-FR-01), and no other field of the library may change.
fn strip_bound_digest(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            fields.remove("contentSha256");
            fields.remove("lastVerifiedAt");
            fields.values_mut().for_each(strip_bound_digest);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_bound_digest),
        _ => {}
    }
}

/// A library over one generated root, with the SHA-256 of every file.
struct Indexed {
    temp: tempfile::TempDir,
    database: PathBuf,
    root: PathBuf,
    library: Option<Arc<Library>>,
    location: Uuid,
    names: Vec<String>,
    ids: BTreeMap<String, Uuid>,
    manifest: BTreeMap<PathBuf, String>,
}

impl Indexed {
    async fn new(write: impl FnOnce(&Path) -> Vec<String>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Captures");
        std::fs::create_dir(&root).unwrap();
        let names = write(&root);
        let manifest =
            names.iter().map(|name| (root.join(name), support::digest(&root.join(name)))).collect();
        let database = temp.path().join("library.sqlite");
        let library = Library::open(&database, None).await.unwrap();
        let location = library
            .register_location(
                NativePath::from_path(&root),
                "Captures".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        assert_eq!(
            scan_support::scan_to_end(&library, location.id).await.state,
            ScanState::Completed
        );
        let ids = library
            .catalog()
            .location_assets(location.id)
            .await
            .unwrap()
            .into_iter()
            .map(|asset| (asset.relative_path.display(), asset.id))
            .collect::<BTreeMap<_, _>>();
        assert!(names.iter().all(|name| ids.contains_key(name)), "every fixture is indexed");
        Self {
            temp,
            database,
            root,
            library: Some(library),
            location: location.id,
            names,
            ids,
            manifest,
        }
    }

    fn library(&self) -> &Arc<Library> {
        self.library.as_ref().expect("library open")
    }

    fn review(&self) -> &FrameReview {
        self.library().frame_review()
    }

    fn id(&self, name: &str) -> Uuid {
        self.ids[name]
    }

    /// Asset ids in fixture order.
    fn assets(&self) -> Vec<Uuid> {
        self.names.iter().map(|name| self.id(name)).collect()
    }

    /// Close the library, as an app exit does, and open it again.
    async fn reopen(&mut self) {
        self.library = None;
        self.library = Some(Library::open(&self.database, None).await.unwrap());
    }

    fn assert_manifest(&self) {
        for (path, digest) in &self.manifest {
            assert_eq!(&support::digest(path), digest, "{} is read-only", path.display());
        }
    }

    /// Every asset and session record with quality, decisions, memberships
    /// and associations, less the digest a measurement binds.
    async fn library_state(&self) -> serde_json::Value {
        let catalog = self.library().catalog();
        let assets =
            serde_json::to_value(catalog.location_assets(self.location).await.unwrap()).unwrap();
        let query = SessionQuery { include_superseded: true, ..SessionQuery::default() };
        let mut sessions = Vec::new();
        for summary in catalog.list_sessions(&query).await.unwrap() {
            // The medians are read from the measurement records, not stored on the session.
            let mut detail =
                serde_json::to_value(catalog.session(summary.session.id).await.unwrap()).unwrap();
            detail["summary"].as_object_mut().unwrap().remove("measurements");
            sessions.push(detail);
        }
        let mut state = serde_json::json!({ "assets": assets, "sessions": sessions });
        strip_bound_digest(&mut state);
        state
    }

    async fn measure_all(&self) -> MeasurementRun {
        let run = self.review().start_measurement(&self.assets(), &[]).await.unwrap();
        let run = finished(self.review(), run.operation_id).await;
        assert_eq!(run.state, RunState::Completed, "{run:?}");
        run
    }
}

fn counters(requested: u64, already_cached: u64, measured: u64, remaining: u64) -> RunCounters {
    RunCounters { requested, already_cached, measured, failed: 0, unavailable: 0, remaining }
}

fn built_in() -> ValueSource {
    ValueSource::BuiltIn { method: "platevault.stars".into(), version: 1 }
}

fn value(values: &[MetricValue], metric: MetricId) -> &MetricValue {
    values.iter().find(|value| value.metric == metric).unwrap_or_else(|| panic!("{metric:?}"))
}

const FRAMES: usize = 208;
const MEASURED: usize = 100;

/// Mark `asset` with `quality`, as a review mark does.
async fn mark(indexed: &Indexed, asset: Uuid, quality: Quality) {
    let catalog = indexed.library().catalog();
    let stored = catalog
        .location_assets(indexed.location)
        .await
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.id == asset)
        .unwrap();
    let expected = ExpectedAsset {
        asset_id: stored.id,
        decision_revision: stored.decision_revision,
        fingerprint: stored.fingerprint.clone(),
    };
    catalog.set_quality(&[expected], quality, library::InventoryProbe::default()).await.unwrap();
}

const SATURATED: (f64, f64) = (40.2, 40.7);
const FITTED: (f64, f64) = (90.4, 88.1);
/// Masked samples of the Float32 defect frame, in readout order.
const DEFECTS: [(u32, u32, f64); 3] =
    [(10, 10, f64::NAN), (11, 10, f64::INFINITY), (12, 10, f64::NEG_INFINITY)];
const BLANK_AT: (u32, u32) = (5, 5);
const CFA_GAINS: [f64; 4] = [1.0, 0.5, 0.5, 0.25];

/// A saturated and a well-exposed star, defect frames and CFA mosaics.
fn write_pixel_frames(root: &Path) -> Vec<String> {
    let stars = SyntheticFrame {
        stars: vec![
            SyntheticStar {
                x: SATURATED.0,
                y: SATURATED.1,
                amplitude: 90000.0,
                sigma_major: 2.2,
                sigma_minor: 2.0,
                angle_deg: 0.0,
            },
            SyntheticStar {
                x: FITTED.0,
                y: FITTED.1,
                amplitude: 3000.0,
                sigma_major: 2.0,
                sigma_minor: 1.7,
                angle_deg: 60.0,
            },
        ],
        clip: Some(65535.0),
        ..SyntheticFrame::new(128, 128, 61, 1000.0, 10.0)
    };
    fits_u16(&root.join("stars.fits"), &stars, &header("L", 0, 0));

    let defects = SyntheticFrame {
        overrides: DEFECTS.to_vec(),
        ..SyntheticFrame::new(64, 64, 71, 1000.0, 10.0)
    };
    let samples = quantize(&defects.render(), StoredFormat::F32, StoredScaling::IDENTITY);
    fits_file(
        &root.join("defects.fits"),
        &defects,
        &samples,
        StoredScaling::IDENTITY,
        None,
        &header("L", 0, 1),
    );

    let blank = SyntheticFrame::new(64, 64, 72, 1000.0, 10.0);
    let mut samples = quantize(&blank.render(), StoredFormat::I16, BZERO);
    assert!(set_integer(&mut samples, (BLANK_AT.1 * 64 + BLANK_AT.0) as usize, -32768));
    fits_file(&root.join("blank.fits"), &blank, &samples, BZERO, Some(-32768), &header("L", 0, 2));

    let mosaic = SyntheticFrame {
        cfa: Some(CfaModulation { gains: CFA_GAINS }),
        ..SyntheticFrame::new(64, 64, 73, 1000.0, 2.0)
    };
    let mut cards = header("L", 0, 3);
    cards.push(("BAYERPAT", "'RGGB'".into()));
    fits_u16(&root.join("cfa.fits"), &mosaic, &cards);
    xisf_u16(&root.join("cfa.xisf"), &mosaic, &header("L", 0, 4), Some("RGGB"));
    ["stars.fits", "defects.fits", "blank.fits", "cfa.fits", "cfa.xisf"].map(str::to_owned).to_vec()
}

fn nearest(stars: &[StarRecord], (x, y): (f64, f64)) -> &StarRecord {
    stars
        .iter()
        .find(|star| (star.x - x).hypot(star.y - y) < 2.0)
        .unwrap_or_else(|| panic!("no star near ({x}, {y}) in {stars:?}"))
}

fn tile_request(
    asset: Uuid,
    sha256: &str,
    region: (u32, u32, u32, u32),
    level: u8,
    stretch: Stretch,
) -> TileRequest {
    let (x, y, width, height) = region;
    TileRequest {
        asset_id: asset,
        sha256: sha256.to_owned(),
        plane: 0,
        level,
        x,
        y,
        width,
        height,
        stretch,
    }
}

/// Metric values and star positions, bit for bit.
type Bits = (Vec<(MetricId, Option<u64>)>, Vec<(u64, u64, StarState)>);

/// The metric values and stars of a measured record.
fn bits(record: &MeasurementRecord) -> Bits {
    let MeasurementOutcome::Measured { metrics, stars, .. } = &record.outcome else {
        panic!("measured outcome expected: {record:?}");
    };
    (
        metrics.iter().map(|metric| (metric.metric, metric.value.map(f64::to_bits))).collect(),
        stars.iter().map(|star| (star.x.to_bits(), star.y.to_bits(), star.state)).collect(),
    )
}

/// Change `name`'s last byte in place, keeping its size; `same_stats` keeps
/// its mtime too.
fn change_bytes(root: &Path, name: &str, same_stats: bool) {
    let path = root.join(name);
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    let mtime = if same_stats { modified } else { modified + Duration::from_secs(60) };
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(mtime).unwrap();
}

/// Wait until no frame reads verifying, returning their states.
async fn verified(review: &FrameReview, assets: &[Uuid]) -> Vec<FrameState> {
    for _ in 0..2000 {
        let states = review.frame_states(assets).await.unwrap();
        if states.iter().all(|state| state.state != FrameStateKind::Verifying) {
            return states;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the Review rehash must finish");
}

fn support_probe() -> platevault_core::library::InventoryProbe {
    platevault_core::library::InventoryProbe::default()
}

#[path = "frame_review/part_01.rs"]
mod part_01;
