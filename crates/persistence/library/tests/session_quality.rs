// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions quality-state filter, the counts per quality state on each
//! row and the measurement columns (spec 066 VSEL-FR-05).
#![cfg(unix)]

mod support;

use persistence_library::{
    Catalog, MeasurementColumn, QualityCounts, QualityFacet, SessionBrowse, SessionBrowseQuery,
    SessionFilter,
};
use platevault_model::{
    Asset, ImageFormat, InputBasis, Location, MeasurementMethod, MeasurementOutcome,
    MeasurementRecord, MetricId, MetricValue, Quality, RunState, Units,
};
use support::{expected, scan, sha_of, DiskProbe, Fixture};
use uuid::Uuid;

/// Two Ha frames of night 1 (one session) and one OIII frame of night 2.
const FRAMES: [&str; 3] = ["night1/Ha_001.fits", "night1/Ha_002.fits", "night2/OIII_001.fits"];

struct World {
    catalog: Catalog,
    assets: Vec<Asset>,
    location: Location,
    fx: Fixture,
}

async fn world() -> World {
    world_of(|index| format!("frame {index}\n").repeat(40 + index)).await
}

/// The three frames with `contents(index)` as each file's bytes.
async fn world_of(contents: impl Fn(usize) -> String) -> World {
    let fx = Fixture::new();
    for (index, name) in FRAMES.iter().enumerate() {
        fx.write(name, contents(index).as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &FRAMES).await;
    let mut assets = catalog.location_assets(location.id).await.unwrap();
    assets.sort_by_key(|asset| asset.relative_path.display());
    World { catalog, assets, location, fx }
}

impl World {
    async fn mark(&self, index: usize, quality: Quality) {
        let asset = &self.assets[index];
        self.catalog.set_quality(&[expected(asset)], quality, DiskProbe).await.unwrap();
    }

    /// Records a measured FWHM in `units` for frame `index`.
    async fn measure(&self, index: usize, fwhm: f64, units: Units) {
        let method = MeasurementMethod::new("platevault.stars", 1);
        let asset = &self.assets[index];
        let ids = [asset.id].into_iter().collect::<Vec<_>>();
        // The measuring read's digest of the current bytes, as a worker's.
        let mut read = asset.fingerprint.clone();
        read.content_sha256 = Some(sha_of(&self.fx.root.join(FRAMES[index])));
        let run = self.catalog.begin_measurement_run(&method, &ids, 0).await.unwrap();
        let record = MeasurementRecord {
            id: Uuid::new_v4(),
            asset_id: asset.id,
            run_id: run.operation_id,
            method: method.clone(),
            dequeue_sequence: 1,
            basis: InputBasis { fingerprint: read, container: ImageFormat::Fits, decoded: None },
            outcome: MeasurementOutcome::Measured {
                metrics: vec![MetricValue::measured(MetricId::FwhmMedian, units, fwhm, &method)],
                stars: Vec::new(),
                masks: platevault_model::MaskCounts::default(),
                truncated: false,
            },
            measured_at: "2026-10-05T10:00:00Z".into(),
        };
        let epoch = self.catalog.content_identity(asset.id).await.unwrap().epoch;
        self.catalog.record_measurement_read(run.operation_id, &record, epoch).await.unwrap();
        self.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
    }

    /// Gives frame `index` new bytes and rescans the location.
    async fn change(&self, index: usize) {
        self.fx.write(FRAMES[index], b"changed bytes of another length\n");
        scan(&self.catalog, &self.fx, &self.location, &FRAMES).await;
    }

    async fn browse(&self, quality: Option<Quality>) -> SessionBrowse {
        let query = SessionBrowseQuery { quality, ..Default::default() };
        self.catalog.sessions_browse(&query).await.unwrap()
    }
}

fn night_one(browse: &SessionBrowse) -> &persistence_library::SessionSummary {
    browse.rows.iter().find(|row| row.asset_count == 2).expect("the two-frame session")
}

fn night_two(browse: &SessionBrowse) -> &persistence_library::SessionSummary {
    browse.rows.iter().find(|row| row.asset_count == 1).expect("the one-frame session")
}

#[tokio::test]
async fn the_quality_filter_lists_sessions_holding_that_state_and_the_facet_counts_each() {
    let w = world().await;
    w.mark(0, Quality::Usable).await;
    w.mark(1, Quality::Unusable).await;
    let all = w.browse(None).await;
    assert_eq!(all.total, 2);
    assert_eq!(
        all.facets.quality,
        QualityFacet { unreviewed: 1, usable: 1, unusable: 1 },
        "the facet counts sessions, night 1 holding a Usable and an Unusable frame"
    );
    let usable = w.browse(Some(Quality::Usable)).await;
    assert_eq!((usable.total, usable.rows.len()), (1, 1));
    assert_eq!(usable.rows[0].asset_count, 2);
    let unreviewed = w.browse(Some(Quality::Unreviewed)).await;
    assert_eq!((unreviewed.total, unreviewed.rows[0].asset_count), (1, 1));
    // A filter leaves its own facet whole and narrows the others' view of it.
    assert_eq!(usable.facets.quality, all.facets.quality);
    assert_eq!(usable.facets.status.all, 1);
}

#[tokio::test]
async fn a_quality_filter_that_matches_nothing_lists_nothing() {
    let w = world().await;
    let none = w.browse(Some(Quality::Unusable)).await;
    assert_eq!((none.total, none.rows.len()), (0, 0));
}

#[tokio::test]
async fn a_row_counts_its_captures_in_each_quality_state() {
    let w = world().await;
    w.mark(0, Quality::Usable).await;
    w.mark(1, Quality::Unusable).await;
    let browse = w.browse(None).await;
    assert_eq!(
        night_one(&browse).quality_counts,
        QualityCounts { unreviewed: 0, usable: 1, unusable: 1 }
    );
    assert_eq!(
        night_two(&browse).quality_counts,
        QualityCounts { unreviewed: 1, usable: 0, unusable: 0 }
    );
}

#[tokio::test]
async fn measurement_columns_are_the_median_of_measured_frames_and_empty_otherwise() {
    let w = world().await;
    w.measure(0, 3.0, Units::Px).await;
    w.measure(1, 5.0, Units::Px).await;
    let browse = w.browse(None).await;
    assert_eq!(
        night_one(&browse).measurements.fwhm,
        MeasurementColumn { median: Some(4.0), units: Some(Units::Px), frames: 2 }
    );
    assert_eq!(
        night_two(&browse).measurements.fwhm,
        MeasurementColumn::default(),
        "no measured frame reads Not measured"
    );
    assert_eq!(night_one(&browse).measurements.hfr.median, None);
}

#[tokio::test]
async fn trashed_listing_reads_the_trashed_copies_quality() {
    let w = world().await;
    w.mark(0, Quality::Usable).await;
    let query = SessionBrowseQuery {
        status: Some(SessionFilter::Trashed),
        quality: Some(Quality::Usable),
        ..Default::default()
    };
    let browse = w.catalog.sessions_browse(&query).await.unwrap();
    assert_eq!(browse.total, 0, "no frame is Trashed, so no session holds a Trashed Usable one");
}

#[tokio::test]
async fn a_frame_whose_bytes_changed_no_longer_counts_as_usable() {
    let w = world().await;
    w.mark(0, Quality::Usable).await;
    w.change(0).await;
    let usable = w.browse(Some(Quality::Usable)).await;
    assert_eq!(usable.total, 0, "a decision on other bytes does not speak for these");
    let all = w.browse(None).await;
    assert_eq!(all.facets.quality.usable, 0);
    assert_eq!(
        night_one(&all).quality_counts,
        QualityCounts { unreviewed: 2, usable: 0, unusable: 0 },
        "the changed frame needs review again"
    );
}

#[tokio::test]
async fn a_measurement_of_bytes_that_changed_is_not_counted() {
    let w = world().await;
    w.measure(0, 3.0, Units::Px).await;
    w.change(0).await;
    let browse = w.browse(None).await;
    assert_eq!(night_one(&browse).measurements.fwhm, MeasurementColumn::default());
}

#[tokio::test]
async fn quality_counts_count_every_member_of_the_row() {
    // Night 1's two frames have the same bytes: two captures in one location.
    let w = world_of(|index| format!("frame {}\n", index / 2).repeat(40)).await;
    for asset in &w.assets {
        w.catalog.verify_digest(asset.id, DiskProbe).await.unwrap();
    }
    let browse = w.browse(None).await;
    let row = night_one(&browse);
    assert_eq!(row.capture_count, 2);
    assert_eq!(row.quality_counts, QualityCounts { unreviewed: 2, usable: 0, unusable: 0 });
}

#[tokio::test]
async fn the_trashed_listing_counts_live_sessions_for_all() {
    let w = world().await;
    w.mark(0, Quality::Usable).await;
    let query = SessionBrowseQuery {
        status: Some(SessionFilter::Trashed),
        quality: Some(Quality::Usable),
        ..Default::default()
    };
    let browse = w.catalog.sessions_browse(&query).await.unwrap();
    assert_eq!(browse.facets.status.all, 1, "night 1 holds a live Usable frame");
    assert_eq!(browse.facets.status.trashed, 0);
}

#[tokio::test]
async fn the_session_detail_reads_the_same_counts_and_measurements_as_the_row() {
    let w = world().await;
    w.mark(0, Quality::Usable).await;
    w.measure(1, 5.0, Units::Px).await;
    let browse = w.browse(None).await;
    let row = night_one(&browse);
    let detail = w.catalog.session(row.session.id).await.unwrap();
    assert_eq!(detail.summary.quality_counts, row.quality_counts);
    assert_eq!(detail.summary.quality_counts.usable, 1);
    assert_eq!(detail.summary.measurements, row.measurements);
    assert_eq!(detail.summary.measurements.fwhm.median, Some(5.0));
}

#[tokio::test]
async fn a_units_tie_always_picks_the_same_units() {
    let w = world().await;
    w.measure(0, 3.0, Units::Px).await;
    w.measure(1, 9.0, Units::Arcsec).await;
    for _ in 0..64 {
        let browse = w.browse(None).await;
        assert_eq!(
            night_one(&browse).measurements.fwhm,
            MeasurementColumn { median: Some(3.0), units: Some(Units::Px), frames: 1 },
            "a tie takes the units declared first"
        );
    }
}

/// Astra fix4 repro 4: restoring bytes brings back their own measurement in
/// Sessions too. A measured at 4 px, B at 8 px, then A restored and its digest
/// bound: the session detail reads 4 px, as Review does.
#[tokio::test]
async fn sessions_read_the_record_of_restored_bytes() {
    let w = world().await;
    let path = w.fx.root.join(FRAMES[2]);
    let original = std::fs::read(&path).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let rewrite = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    };
    let id = w.assets[2].id;
    w.measure(2, 4.0, Units::Px).await;
    let mut other = original.clone();
    other[0] ^= 0x01;
    rewrite(&other);
    w.catalog.open_contained(id, DiskProbe, |_| Ok(())).await.unwrap();
    w.measure(2, 8.0, Units::Px).await;
    assert_eq!(night_two(&w.browse(None).await).measurements.fwhm.median, Some(8.0));
    rewrite(&original);
    w.catalog.open_contained(id, DiskProbe, |_| Ok(())).await.unwrap();
    let browse = w.browse(None).await;
    let row = night_two(&browse);
    assert_eq!(row.measurements.fwhm.median, Some(4.0), "the restored bytes' record");
    let detail = w.catalog.session(row.session.id).await.unwrap();
    assert_eq!(detail.summary.measurements.fwhm.median, Some(4.0));
}
