// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `FrameReview::frame_stars` returns stars only from a valid record: a
//! measured record that went stale keeps its stars in the catalog, yet
//! `frame_stars` must return none.

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::path::Path;
use std::time::Duration;

use platevault_core::frame_review::FrameReview;
use platevault_core::library::Library;
use platevault_core::*;
use platevault_pixels::fixtures::{quantize, write_fits, FitsImage, SyntheticFrame, SyntheticStar};
use platevault_pixels::{SampleFormat as StoredFormat, Scaling as StoredScaling};
use uuid::Uuid;

/// FITS stores unsigned 16-bit data as signed samples with this BZERO.
const BZERO: StoredScaling = StoredScaling { zero: 32768.0, scale: 1.0 };

/// A 64×64 unsigned 16-bit FITS frame with two well-exposed stars; `extra`
/// header cards change the file's size without changing its pixels.
fn write_star_frame(path: &Path, extra: &[(&'static str, String)]) {
    let star = |x, y, amplitude| SyntheticStar {
        x,
        y,
        amplitude,
        sigma_major: 2.0,
        sigma_minor: 1.8,
        angle_deg: 30.0,
    };
    let frame = SyntheticFrame {
        stars: vec![star(20.3, 21.6, 3000.0), star(44.7, 40.2, 2000.0)],
        ..SyntheticFrame::new(64, 64, 7, 1000.0, 10.0)
    };
    let mut cards: Vec<(&str, String)> = vec![
        ("IMAGETYP", "'LIGHT'".into()),
        ("FILTER", "'L'".into()),
        ("EXPTIME", "300".into()),
        ("DATE-OBS", "'2026-09-10T18:00:00'".into()),
    ];
    cards.extend(extra.iter().cloned());
    let samples = quantize(&frame.render(), StoredFormat::I16, BZERO);
    let bytes = write_fits(&FitsImage {
        width: frame.width,
        height: frame.height,
        channels: 1,
        samples: &samples,
        scaling: BZERO,
        blank: None,
        cards: &cards,
    })
    .unwrap();
    std::fs::write(path, bytes).unwrap();
}

async fn finished(review: &FrameReview, run: Uuid) -> MeasurementRun {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let status = review.measurement_status(run).await.unwrap();
            if status.state != RunState::Running {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run must settle")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_measured_record_keeps_its_stars_but_frame_stars_returns_none() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Captures");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("stars.fits");
    write_star_frame(&path, &[]);
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captures".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_support::scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let asset = library.catalog().location_assets(location.id).await.unwrap()[0].id;
    let review = library.frame_review();
    let run = review.start_measurement(&[asset], &[]).await.unwrap();
    assert_eq!(finished(review, run.operation_id).await.state, RunState::Completed);

    let valid = review.frame_stars(asset).await.unwrap();
    assert_eq!(valid.state.state, FrameStateKind::Cached);
    assert!(!valid.stars.is_empty(), "the valid record returns its stars");

    // Same pixels, one more header card: a rescan records a new fingerprint,
    // which makes the record stale without deleting it.
    write_star_frame(&path, &[("OBSERVER", "'Rescan'".into())]);
    assert_eq!(scan_support::scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let method = MeasurementMethod::new("platevault.stars", 1);
    let basis = library.catalog().frame_records(&[asset], &method).await.unwrap().remove(0);
    assert_eq!(basis.validity, RecordValidity::Stale);
    let Some(MeasurementRecord { outcome: MeasurementOutcome::Measured { stars, .. }, .. }) =
        basis.record
    else {
        panic!("the stale record is still a measured record");
    };
    assert_eq!(stars.len(), valid.stars.len(), "the stale record keeps its stars");

    let stale = review.frame_stars(asset).await.unwrap();
    assert_eq!(stale.asset_id, asset);
    assert_eq!(stale.state.state, FrameStateKind::NotMeasured);
    assert_eq!(stale.stars, Vec::new(), "a stale record returns no stars");
}
