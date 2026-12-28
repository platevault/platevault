// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use platevault_pixels::fixtures::{quantize, write_fits, FitsImage, SyntheticFrame, SyntheticStar};
use platevault_pixels::{SampleFormat as StoredFormat, Scaling as StoredScaling};
use tokio::sync::Notify;

use super::*;
use crate::library::Library;
use crate::scan_support::scan_to_end;
use crate::{FrameStateKind, LocationRole, ScanState};

/// Holds the first worker that reaches it between its commit and its
/// next dequeue, until the test releases it. Later workers pass.
#[derive(Default)]
pub(super) struct Park {
    armed: AtomicBool,
    parked: Notify,
    release: Notify,
}

impl Park {
    fn armed() -> Arc<Self> {
        Arc::new(Self { armed: AtomicBool::new(true), ..Self::default() })
    }

    pub(super) async fn hold(&self) {
        if self.armed.swap(false, Ordering::AcqRel) {
            self.parked.notify_one();
            self.release.notified().await;
        }
    }
}

/// A 64×64 unsigned 16-bit FITS light with two stars, distinct per `index`.
fn light(path: &Path, index: usize) {
    const BZERO: StoredScaling = StoredScaling { zero: 32768.0, scale: 1.0 };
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
        ..SyntheticFrame::new(64, 64, index as u64 + 1, 1000.0, 10.0)
    };
    let samples = quantize(&frame.render(), StoredFormat::I16, BZERO);
    let cards = [
        ("IMAGETYP", "'LIGHT'".to_owned()),
        ("FILTER", "'Ha'".to_owned()),
        ("EXPTIME", "300".to_owned()),
        ("DATE-OBS", format!("'2026-09-10T22:{index:02}:00'")),
    ];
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

/// A review with one worker that parks after its first commit, over
/// `frames` scanned lights.
async fn parked_review(
    frames: usize,
) -> (tempfile::TempDir, Arc<Library>, Vec<Uuid>, FrameReview, Arc<Park>) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Captures");
    std::fs::create_dir(&root).unwrap();
    for index in 0..frames {
        light(&root.join(format!("light_{index}.fits")), index);
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captures".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let assets: Vec<Uuid> = library
        .catalog()
        .location_assets(location.id)
        .await
        .unwrap()
        .into_iter()
        .map(|asset| asset.id)
        .collect();
    assert_eq!(assets.len(), frames);

    let park = Park::armed();
    let mut review = FrameReview::new(Arc::clone(&library.frame_review().shared.catalog));
    let shared = Arc::get_mut(&mut review.shared).expect("a new review is not shared");
    shared.workers = 1;
    shared.park = Some(Arc::clone(&park));
    (temp, library, assets, review, park)
}

/// Prioritize lands while the one worker is parked with every other frame
/// queued, so the frame it moves cannot have been dequeued yet: it is the
/// next dequeue after the committed one, not the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prioritize_moves_a_queued_frame_ahead_of_the_rest() {
    let (_temp, _library, assets, review, park) = parked_review(4).await;
    let run = review.start_measurement(&assets, &[]).await.unwrap().operation_id;
    tokio::time::timeout(Duration::from_secs(120), park.parked.notified())
        .await
        .expect("the worker commits its first frame");
    let moved = assets[3];
    let prioritized = review.prioritize(run, &[moved]).await.unwrap();
    assert_eq!(prioritized.operation_id, run);
    park.release.notify_one();

    tokio::time::timeout(Duration::from_secs(120), async {
        while review.measurement_status(run).await.unwrap().state == RunState::Running {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run settles");
    let records =
        review.shared.catalog.frame_records(&assets, &review.shared.method).await.unwrap();
    let sequence = |asset: Uuid| {
        let basis = records.iter().find(|basis| basis.asset.id == asset).unwrap();
        basis.record.as_ref().expect("measured").dequeue_sequence
    };
    let order: Vec<u64> = assets.iter().map(|asset| sequence(*asset)).collect();
    assert_eq!(order, [1, 3, 4, 2]);
}

/// Preview, tile and frame state of a queued frame are served while the
/// run is Running. The one worker stays parked after its first commit
/// until the last read, so the previewed frame cannot be measured yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_frame_previews_while_the_run_is_parked() {
    let (_temp, _library, assets, review, park) = parked_review(3).await;
    let run = review.start_measurement(&assets, &[]).await.unwrap().operation_id;
    tokio::time::timeout(Duration::from_secs(120), park.parked.notified())
        .await
        .expect("the worker commits its first frame");
    assert_eq!(review.measurement_status(run).await.unwrap().state, RunState::Running);
    assert!(review.open_frame(assets[0]).await.unwrap().matches_record, "committed frame");

    let previewed = assets[2];
    let preview = review.open_frame(previewed).await.unwrap();
    assert_eq!((preview.width, preview.height), (64, 64));
    assert!(!preview.matches_record);
    let tile = review
        .preview_tile(&TileRequest {
            asset_id: previewed,
            sha256: preview.sha256.clone(),
            plane: 0,
            level: 1,
            x: 0,
            y: 0,
            width: 32,
            height: 32,
            stretch: Stretch::Auto,
        })
        .await
        .unwrap();
    assert_eq!((tile.level, tile.width, tile.height), (1, 32, 32));
    assert_eq!(BASE64.decode(&tile.data).unwrap().len(), 32 * 32);
    let state = &review.frame_states(&[previewed]).await.unwrap()[0];
    assert_eq!(state.state, FrameStateKind::Pending, "the previewed frame is still queued");
    park.release.notify_one();

    tokio::time::timeout(Duration::from_secs(120), async {
        while review.measurement_status(run).await.unwrap().state == RunState::Running {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run settles");
    assert_eq!(review.measurement_status(run).await.unwrap().state, RunState::Completed);
}

/// Cancel lands while work remains: the one worker is parked after its
/// first commit with two frames still queued. The run must end Canceled
/// with that record and leave the rest unmeasured; a cancel that answers
/// Ok without stopping the run lets the worker measure them and fails here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_with_work_remaining_stops_after_the_committed_frame() {
    let (_temp, _library, assets, review, park) = parked_review(3).await;
    let run = review.start_measurement(&assets, &[]).await.unwrap().operation_id;
    tokio::time::timeout(Duration::from_secs(120), park.parked.notified())
        .await
        .expect("the worker commits its first frame");
    let requested =
        review.cancel_measurement(run).await.expect("cancel takes the run while work remains");
    assert_eq!(requested.state, RunState::Running);
    assert_eq!(requested.counters.measured, 1);
    park.release.notify_one();

    let ended = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let status = review.measurement_status(run).await.unwrap();
            if status.state != RunState::Running {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the canceled run settles");
    assert_eq!(ended.state, RunState::Canceled);
    assert!(ended.finished_at.is_some());
    assert_eq!(ended.counters.measured, 1);
    assert_eq!(ended.counters.remaining, 2);

    let records =
        review.shared.catalog.frame_records(&assets, &review.shared.method).await.unwrap();
    let record =
        |asset: Uuid| records.iter().find(|basis| basis.asset.id == asset).unwrap().record.as_ref();
    let committed = record(assets[0]).expect("the committed record stays");
    assert_eq!(committed.run_id, run);
    assert_eq!(committed.dequeue_sequence, 1);
    let states = review.frame_states(&assets).await.unwrap();
    assert_eq!(states[0].state, FrameStateKind::Cached);
    for (asset, state) in assets[1..].iter().zip(&states[1..]) {
        assert!(record(*asset).is_none(), "frame {asset} was not measured");
        assert_eq!(state.state, FrameStateKind::NotMeasured);
    }
}

/// The detector keeps at most 2,000 candidates, so a capped frame's star
/// count is a floor; the wire says so on that metric only.
#[test]
fn a_capped_star_count_is_marked_and_a_complete_one_is_not() {
    let frame = |truncated| FrameMeasurement {
        plane: 0,
        units: measure::PlaneUnits::DataUnit,
        background_median: Some(100.0),
        background_noise: Some(2.0),
        phase_noise: None,
        whole_image_snr: None,
        masks: px::MaskCounts::default(),
        star_metrics: StarMetrics::Measured {
            star_count: 2000,
            fitted_star_count: 1900,
            fwhm_median: Some(3.0),
            eccentricity_median: Some(0.2),
            hfr_median: Some(1.5),
        },
        stars: Vec::new(),
        truncated,
    };
    let method = MeasurementMethod::new(METHOD.name, METHOD.version);
    let reason = |truncated, metric| {
        wire::metrics(&frame(truncated), &method)
            .into_iter()
            .find(|value| value.metric == metric)
            .and_then(|value| value.reason)
    };
    assert_eq!(reason(true, MetricId::StarCount).as_deref(), Some(reasons::STARS_CAPPED));
    assert_eq!(reason(true, MetricId::FittedStarCount), None);
    assert_eq!(reason(false, MetricId::StarCount), None);
}

fn snr_frame(snr: Option<subframe_metrics::WholeImageSnr>) -> FrameMeasurement {
    FrameMeasurement {
        plane: 0,
        units: measure::PlaneUnits::Dn,
        background_median: Some(100.0),
        background_noise: Some(2.0),
        phase_noise: None,
        whole_image_snr: snr,
        masks: px::MaskCounts::default(),
        star_metrics: StarMetrics::Unavailable {
            reason: subframe_metrics::REASON_NO_VALID_SAMPLES,
        },
        stars: Vec::new(),
        truncated: false,
    }
}

/// PIX-AC-45: the three parts are stored with the number, in the plane's
/// units, and an invalid frame keeps its parts but has no number.
#[test]
fn snr_parts_are_stored_and_an_invalid_flag_removes_only_the_number() {
    use subframe_metrics::{SnrInvalid, WholeImageSnr};
    let method = MeasurementMethod::new(METHOD.name, METHOD.version);
    let parts = |invalid| WholeImageSnr {
        sky: 1790.0,
        noise: 117.0,
        signal: 84.0,
        snr_mean_mrs: 0.72,
        invalid,
    };
    let get = |frame: &FrameMeasurement, id| {
        wire::metrics(frame, &method).into_iter().find(|v| v.metric == id).unwrap()
    };

    let valid = snr_frame(Some(parts(None)));
    let number = get(&valid, MetricId::SnrMeanMrs);
    assert_eq!(
        (number.state, number.value, number.units),
        (platevault_model::MetricState::Measured, Some(0.72), Units::Dimensionless)
    );
    assert_eq!(get(&valid, MetricId::SnrSky).value, Some(1790.0));
    assert_eq!(get(&valid, MetricId::SnrNoise).value, Some(117.0));
    let signal = get(&valid, MetricId::SnrSignal);
    assert_eq!((signal.value, signal.units), (Some(84.0), Units::Dn));

    for (why, code) in [
        (SnrInvalid::CorrelatedNoise, reasons::SNR_CORRELATED_NOISE),
        (SnrInvalid::StrongGradient, reasons::SNR_STRONG_GRADIENT),
        (SnrInvalid::NoSignal, reasons::SNR_NO_SIGNAL),
        (SnrInvalid::TrailOrBrightArtefact, reasons::SNR_TRAIL_OR_BRIGHT_ARTEFACT),
    ] {
        let frame = snr_frame(Some(parts(Some(why))));
        let number = get(&frame, MetricId::SnrMeanMrs);
        assert_eq!(
            (number.state, number.value, number.reason.as_deref()),
            (platevault_model::MetricState::Unavailable, None, Some(code))
        );
        assert_eq!(get(&frame, MetricId::SnrSignal).value, Some(84.0), "{code} keeps its parts");
    }

    let none = snr_frame(None);
    for id in [MetricId::SnrMeanMrs, MetricId::SnrSky, MetricId::SnrNoise, MetricId::SnrSignal] {
        assert_eq!(get(&none, id).state, platevault_model::MetricState::Unavailable);
    }
}
