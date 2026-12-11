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
    Asset, ImageFormat, InputBasis, MeasurementMethod, MeasurementOutcome, MeasurementRecord,
    MetricId, MetricValue, Quality, RunState, Units,
};
use support::{expected, scan, DiskProbe, Fixture};
use uuid::Uuid;

/// Two Ha frames of night 1 (one session) and one OIII frame of night 2.
const FRAMES: [&str; 3] = ["night1/Ha_001.fits", "night1/Ha_002.fits", "night2/OIII_001.fits"];

struct World {
    catalog: Catalog,
    assets: Vec<Asset>,
    _fx: Fixture,
}

async fn world() -> World {
    let fx = Fixture::new();
    for (index, name) in FRAMES.iter().enumerate() {
        fx.write(name, format!("frame {index}\n").repeat(40 + index).as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &FRAMES).await;
    let mut assets = catalog.location_assets(location.id).await.unwrap();
    assets.sort_by_key(|asset| asset.relative_path.display());
    World { catalog, assets, _fx: fx }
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
        let run = self.catalog.begin_measurement_run(&method, &ids, 0).await.unwrap();
        let record = MeasurementRecord {
            id: Uuid::new_v4(),
            asset_id: asset.id,
            run_id: run.operation_id,
            method: method.clone(),
            dequeue_sequence: 1,
            basis: InputBasis {
                fingerprint: asset.fingerprint.clone(),
                container: ImageFormat::Fits,
                decoded: None,
            },
            outcome: MeasurementOutcome::Measured {
                metrics: vec![MetricValue::measured(MetricId::FwhmMedian, units, fwhm, &method)],
                stars: Vec::new(),
                masks: platevault_model::MaskCounts::default(),
                truncated: false,
            },
            measured_at: "2026-10-05T10:00:00Z".into(),
        };
        self.catalog.record_measurement(run.operation_id, &record).await.unwrap();
        self.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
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
