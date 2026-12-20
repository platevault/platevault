// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Duplicates filter and each session's extra copies (LIB-FR-22,
//! LIB-AC-24): only live copies in registered locations whose digest is known
//! count, and reading them moves nothing. Fixture files are real and only read.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use calibration_support::{
    calibration_frame, frame, group_by_night, location_at, raw, scan_frames,
};
use persistence_library::{
    Catalog, SessionBrowse, SessionBrowseQuery, SessionDuplicates, SessionFilter, SessionQuery,
    SessionSort, SessionSortColumn, SourceProbe,
};
use platevault_model::{
    DecodedBasis, ImageFormat, InputBasis, LocationRole, MaskCounts, MeasurementMethod,
    MeasurementOutcome, MeasurementRecord, MetricId, MetricValue, PlaneBasis, Quality,
    SampleFormat, SaturationBasis, SaturationSource, Scaling, ScanBatch, ScanObservation,
    ScanProgress, ScanState, Units,
};
use support::*;
use uuid::Uuid;

const S_FRAMES: [&str; 2] = ["n1/M-1.fits", "n1/M-2.fits"];
const T_FRAME: &str = "n2/M-3.fits";

/// Session S (night 1, frames M-1 and M-2) and T (night 2) on Captures.
/// Captures 2 holds byte-identical copies of S's frames, so S holds its
/// copies in both locations. The second scan stays running until `hash`.
struct World {
    fx: Fixture,
    catalog: Catalog,
    second: platevault_model::Location,
    root2: std::path::PathBuf,
    operation: Uuid,
    s: Uuid,
    t: Uuid,
    frame_bytes: u64,
}

async fn world() -> World {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let first = catalog.register_location(&fx.registration()).await.unwrap();
    let light = |root: &std::path::Path, path: &str, night: &str| {
        frame(root, path, calibration_frame("LIGHT", Some("Ha"), 300.0, night))
    };
    let mut files: Vec<_> = S_FRAMES.iter().map(|p| light(&fx.root, p, "2026-09-01")).collect();
    files.push(light(&fx.root, T_FRAME, "2026-09-02"));
    scan_frames(&catalog, &first, files).await;

    let (second, root2) = location_at(&catalog, &fx, "Captures-2", LocationRole::Captures).await;
    let copies = S_FRAMES.iter().map(|p| light(&root2, p, "2026-09-01")).collect();
    let operation = catalog.begin_scan(second.id, None).await.unwrap().id;
    let root = DiskProbe.root_identity(&second).unwrap();
    let batch = ScanBatch { files: copies, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation, &root, &batch, group_by_night).await.unwrap();

    let listed = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let find =
        |night: &str| listed.iter().find(|s| s.session.key.0.contains(night)).unwrap().session.id;
    World {
        s: find("night=2026-09-01"),
        t: find("night=2026-09-02"),
        frame_bytes: std::fs::metadata(fx.root.join(S_FRAMES[0])).unwrap().len(),
        fx,
        catalog,
        second,
        root2,
        operation,
    }
}

impl World {
    /// Hash the duplicate candidates and finish the second scan.
    async fn hash(&self) {
        let work = self.catalog.duplicate_verification_work(self.operation).await.unwrap();
        assert_eq!(work.len(), 4, "both copies of each of S's frames");
        let clear = Arc::new(AtomicBool::new(false));
        self.catalog
            .verify_duplicate_candidates(self.operation, &work, DiskProbe, clear)
            .await
            .unwrap();
        let files = S_FRAMES.iter().map(|p| file_at(&self.root2, p)).collect();
        let observation = ScanObservation {
            location_id: self.second.id,
            root_identity: DiskProbe.root_identity(&self.second).unwrap(),
            incomplete_scopes: Vec::new(),
            files,
            issues: Vec::new(),
            complete_scopes: vec![root_scope()],
            progress: ScanProgress::default(),
            state: ScanState::Completed,
        };
        self.catalog
            .finish_scan(
                self.operation,
                &observation,
                |location| DiskProbe.root_identity(location),
                group_by_night,
            )
            .await
            .unwrap();
    }

    async fn duplicates(&self) -> SessionBrowse {
        let query = SessionBrowseQuery {
            status: Some(SessionFilter::Duplicates),
            ..SessionBrowseQuery::default()
        };
        self.catalog.sessions_browse(&query).await.unwrap()
    }
}

fn file_at(root: &std::path::Path, relative: &str) -> platevault_model::ScanFile {
    frame(root, relative, calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-01"))
}

/// LIB-FR-22: a frame whose digest is not yet known never counts.
#[tokio::test]
async fn unhashed_copies_are_no_duplicates() {
    let w = world().await;
    let browse = w.duplicates().await;
    assert!(browse.rows.is_empty(), "{:#?}", browse.rows);
    assert_eq!(browse.facets.status.duplicates, 0);
    assert_eq!(w.catalog.session(w.s).await.unwrap().summary.duplicates, None);
}

/// LIB-AC-24: once hashed, the Duplicates filter lists S reading two extra
/// copies and their bytes, and not T; reading moves no file.
#[tokio::test]
async fn the_duplicates_filter_lists_sessions_with_extra_hashed_copies() {
    let w = world().await;
    w.hash().await;
    let before = (tree(&w.fx.root), tree(&w.root2));
    let two = SessionDuplicates { copies: 2, bytes: 2 * w.frame_bytes };

    let browse = w.duplicates().await;
    let listed: Vec<Uuid> = browse.rows.iter().map(|row| row.session.id).collect();
    assert_eq!(listed, [w.s]);
    assert_eq!(browse.rows[0].duplicates, Some(two));
    assert_eq!(browse.facets.status.duplicates, 1);

    let all = w.catalog.sessions_browse(&SessionBrowseQuery::default()).await.unwrap();
    assert_eq!(all.facets.status.duplicates, 1);
    let t = all.rows.iter().find(|row| row.session.id == w.t).unwrap();
    assert_eq!(t.duplicates, None);

    let query = SessionQuery { filter: Some(SessionFilter::Duplicates), ..SessionQuery::default() };
    let filtered: BTreeSet<Uuid> =
        w.catalog.list_sessions(&query).await.unwrap().iter().map(|s| s.session.id).collect();
    assert_eq!(filtered, BTreeSet::from([w.s]));
    assert_eq!(w.catalog.session_filter_counts(DiskProbe).await.unwrap().duplicates, 1);

    assert_eq!(w.catalog.session(w.s).await.unwrap().summary.duplicates, Some(two));
    assert_eq!(w.catalog.session(w.t).await.unwrap().summary.duplicates, None);
    assert_eq!((tree(&w.fx.root), tree(&w.root2)), before, "reading moves nothing");
}

/// The listing reads only the copies whose quality can differ from Unreviewed in
/// full (astro-plan-lywhx). The session detail reads every copy in full, so each
/// listed summary must equal the detail's, for copies across locations, a decided
/// frame, and a frame in the second location alone.
#[tokio::test]
async fn the_listing_equals_the_session_detail_for_each_session() {
    let w = world().await;
    w.hash().await;
    let all = w.catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(all.len(), 2);
    let assets = w.catalog.location_assets(w.second.id).await.unwrap();
    let copy = assets.first().expect("a copy in the second location");
    w.catalog.set_quality(&[expected(copy)], Quality::Usable, DiskProbe).await.unwrap();

    let listed = w.catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(listed.len(), 2);
    for summary in &listed {
        let detail = w.catalog.session(summary.session.id).await.unwrap().summary;
        assert_eq!(
            serde_json::to_value(summary).unwrap(),
            serde_json::to_value(&detail).unwrap(),
            "session {}",
            summary.session.id
        );
    }
    let s = listed.iter().find(|row| row.session.id == w.s).unwrap();
    assert_eq!(s.quality_counts.usable, 1, "the decided copy speaks for its capture");
    assert_eq!(s.capture_count, 2);
    assert_eq!(s.asset_count, 4);
}

/// The listed row of session `id`, which must equal the session detail's summary.
async fn assert_listing_equals_detail(w: &World, id: Uuid) -> persistence_library::SessionSummary {
    let listed = w.catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let row = listed.into_iter().find(|row| row.session.id == id).unwrap();
    let detail = w.catalog.session(id).await.unwrap().summary;
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        serde_json::to_value(&detail).unwrap(),
        "session {id}"
    );
    row
}

/// T's one copy is the only copy of its capture, so the listing reaches it
/// through the decided-assets read alone, never through `copies.len() > 1`.
/// A decided copy must still speak for its capture.
#[tokio::test]
async fn a_decided_single_copy_capture_lists_as_the_detail_does() {
    let w = world().await;
    w.hash().await;
    let only = w.catalog.session(w.t).await.unwrap().assets.remove(0);
    w.catalog.set_quality(&[expected(&only)], Quality::Usable, DiskProbe).await.unwrap();

    let t = assert_listing_equals_detail(&w, w.t).await;
    assert_eq!(t.quality_counts.usable, 1, "the decided copy counts without a second copy");
    assert_eq!(t.capture_count, 1);
}

/// An undecided single copy that only carries a measurement record is reached
/// through the `measurement_records` half of the decided read.
#[tokio::test]
async fn a_measured_single_copy_capture_lists_as_the_detail_does() {
    let w = world().await;
    w.hash().await;
    let only = w.catalog.session(w.t).await.unwrap().assets.remove(0);
    let method = MeasurementMethod::new("platevault.stars", 1);
    let run = w.catalog.begin_measurement_run(&method, &[only.id], 0).await.unwrap();
    let mut fingerprint = only.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha_of(&w.fx.root.join(T_FRAME)));
    let record = MeasurementRecord {
        id: Uuid::new_v4(),
        asset_id: only.id,
        run_id: run.operation_id,
        method: method.clone(),
        dequeue_sequence: 1,
        basis: InputBasis {
            fingerprint,
            container: ImageFormat::Fits,
            decoded: Some(DecodedBasis {
                plane: PlaneBasis::Mono,
                plane_count: 1,
                sample_format: SampleFormat::Int16,
                scaling: Scaling { zero: 32768.0, scale: 1.0 },
                blank: None,
                width: 8,
                height: 8,
                saturation: SaturationBasis {
                    level: Some(65535.0),
                    source: SaturationSource::TypeMaximum,
                },
            }),
        },
        outcome: MeasurementOutcome::Measured {
            metrics: vec![MetricValue::measured(MetricId::FwhmMedian, Units::Px, 2.5, &method)],
            stars: Vec::new(),
            masks: MaskCounts::default(),
            truncated: false,
        },
        measured_at: "2026-10-05T10:00:00Z".into(),
    };
    let epoch = w.catalog.content_identity(only.id).await.unwrap().epoch;
    w.catalog.record_measurement_read(run.operation_id, &record, epoch).await.unwrap();

    let t = assert_listing_equals_detail(&w, w.t).await;
    let s = assert_listing_equals_detail(&w, w.s).await;
    assert_ne!(
        serde_json::to_value(&t.measurements).unwrap(),
        serde_json::to_value(&s.measurements).unwrap(),
        "the record alone puts T's measurements in the listing"
    );
}

/// LIB-FR-22: a Trashed copy neither counts nor lists. Trashing one of the
/// second location's two copies leaves one extra copy; trashing both leaves
/// none, so S drops off the filter and its count.
#[tokio::test]
async fn a_trashed_copy_counts_no_duplicate() {
    let w = world().await;
    w.hash().await;
    let mut conn = raw(&w.fx.db).await;
    // The second location's copies are the two newest asset rows.
    let trash = |newest: i64| {
        sqlx::query(
            "UPDATE assets SET availability = 'trashed' \
             WHERE rowid IN (SELECT rowid FROM assets ORDER BY rowid DESC LIMIT ?1)",
        )
        .bind(newest)
    };

    assert_eq!(trash(1).execute(&mut conn).await.unwrap().rows_affected(), 1);
    let one = SessionDuplicates { copies: 1, bytes: w.frame_bytes };
    assert_eq!(w.catalog.session(w.s).await.unwrap().summary.duplicates, Some(one));
    assert_eq!(w.duplicates().await.rows[0].duplicates, Some(one));
    assert_eq!(w.catalog.session_filter_counts(DiskProbe).await.unwrap().duplicates, 1);

    assert_eq!(trash(2).execute(&mut conn).await.unwrap().rows_affected(), 2);
    assert_eq!(w.catalog.session(w.s).await.unwrap().summary.duplicates, None);
    let browse = w.duplicates().await;
    assert!(browse.rows.is_empty(), "{:#?}", browse.rows);
    assert_eq!(browse.facets.status.duplicates, 0);
    assert_eq!(w.catalog.session_filter_counts(DiskProbe).await.unwrap().duplicates, 0);
}

/// LIB-FR-22: a session whose only copy of a content is Missing or Retired
/// takes no badge from another session's live copies of it; each session
/// counts only over its own live copies.
#[tokio::test]
async fn a_session_without_a_live_copy_takes_no_badge_from_another_session() {
    for availability in ["missing", "retired"] {
        let w = world().await;
        w.hash().await;
        let mut conn = raw(&w.fx.db).await;
        sqlx::query(
            "UPDATE assets SET availability = ?1, fingerprint = json_set(fingerprint, \
                 '$.contentSha256', (SELECT a.content_sha256 FROM assets a \
                 JOIN session_members m ON m.asset_id = a.id \
                 WHERE m.session_id = ?2 AND a.content_sha256 IS NOT NULL LIMIT 1)) \
             WHERE id IN (SELECT asset_id FROM session_members WHERE session_id = ?3)",
        )
        .bind(availability)
        .bind(w.s.to_string())
        .bind(w.t.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
        let two = SessionDuplicates { copies: 2, bytes: 2 * w.frame_bytes };

        let browse = w.duplicates().await;
        let listed: Vec<Uuid> = browse.rows.iter().map(|row| row.session.id).collect();
        assert_eq!(listed, [w.s], "{availability}");
        assert_eq!(browse.rows[0].duplicates, Some(two), "{availability}");
        assert_eq!(browse.facets.status.duplicates, 1, "{availability}");
        let all = w.catalog.sessions_browse(&SessionBrowseQuery::default()).await.unwrap();
        let t = all.rows.iter().find(|row| row.session.id == w.t).unwrap();
        assert_eq!(t.duplicates, None, "{availability}");
        let t = w.catalog.session(w.t).await.unwrap();
        assert_eq!(t.summary.duplicates, None, "{availability}");
        assert_eq!(w.catalog.session(w.s).await.unwrap().summary.duplicates, Some(two));
    }
}

/// The Duplicates column orders by copy count on the library's keyset: S
/// holds two extra copies and T none, so descending reads S then T and
/// ascending T then S, one row a page, each across the page boundary.
#[tokio::test]
async fn the_copy_count_sort_orders_across_a_page_boundary() {
    let w = world().await;
    w.hash().await;
    for (descending, expected) in [(true, [w.s, w.t]), (false, [w.t, w.s])] {
        let sort = SessionSort { column: SessionSortColumn::Duplicates, descending };
        let mut walked = Vec::new();
        let mut after = None;
        loop {
            let query =
                SessionBrowseQuery { sort, limit: 1, after: after.clone(), ..Default::default() };
            let page = w.catalog.sessions_browse(&query).await.unwrap();
            assert_eq!(page.rows.len(), 1, "descending {descending}");
            walked.push(page.rows[0].session.id);
            if page.next.is_none() {
                break;
            }
            after = page.next;
        }
        assert_eq!(walked, expected, "descending {descending}");
    }
}
