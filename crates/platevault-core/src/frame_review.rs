// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Frame review (spec 067) computes, previews and imports measurements, and
//! supplies the Review step for a session's Target → Rig → Review intake (spec
//! 064 LIB-FR-20, PIX-FR-18; D-W78). Quality marks are durable library decisions;
//! Finish and reopen write the session's grouping-revision-bound intake record.
//!
//! Sources are read only through `Catalog::open_contained`, which hashes every
//! byte it hands out. Measurement/import operations never change source files.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};

use base64::Engine as _;
use persistence_library::{Catalog, ContainedRead, FrameRecordBasis, ImportReviewInput};
use platevault_pixels as px;
use platevault_pixels::display::{self, PlaneStatistics, Region};
use platevault_pixels::measure::{self, FrameMeasurement, Measurement, StarMetrics};
use platevault_pixels::PixelError;
use sha2::{Digest, Sha256};
use subframe_metrics::METHOD;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, Mutex, OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use crate::library::{blocking, InventoryProbe};
use crate::subframe_csv;
use crate::{
    reasons, AppliedStretch, Asset, Availability, CfaEvidence, CfaSource, ConfirmedImport,
    CutoutRequest, DecodedBasis, EarlierMeasurement, FrameDetail, FramePreview, FrameStars,
    FrameState, FrameTiles, FrameZone, ImageFormat, ImportBasis, ImportCandidate, ImportFormat,
    ImportReview, ImportSource, ImportedValue, InputBasis, LibraryError, MaskCounts,
    MeasurementFailureCode, MeasurementFailureParameters, MeasurementMethod, MeasurementOutcome,
    MeasurementProgress, MeasurementRecord, MeasurementRun, MetricId, MetricValue, NativePath,
    ObservationFingerprint, PlaneBasis, PlanePreview, PlaneSummary, PreviewTile, RecordValidity,
    RegionsRequest, RowMatch, RowResolution, RunIssue, RunState, SampleCategory, SampleFormat,
    SampleNumber, SampleRequest, SampleValue, SaturationBasis, SaturationSource, Scaling,
    StarCutouts, StarModel, StarReason, StarRecord, StarState, StarWarning, StoredNumber, Stretch,
    StretchKind, TileRequest, Units, ZoneStar, ZoneSummary,
};

mod review_list;
mod shared;
mod thumbnails;
mod wire;
#[allow(clippy::wildcard_imports)]
use wire::*;

pub use review_list::SessionReviewList;

/// Memory budget of the frames the measurement workers decode and measure at
/// once, in MiB, charged per frame from its header (R14).
const DECODE_BUDGET_MIB: u32 = 1024;
/// Memory cap of decoded frames kept for preview (R15).
const PREVIEW_CACHE_BYTES: usize = 768 << 20;
const PROGRESS_CAPACITY: usize = 256;
const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
/// Preview decoding is never canceled.
static NEVER: AtomicBool = AtomicBool::new(false);

/// The built-in method this build measures with.
fn method() -> MeasurementMethod {
    MeasurementMethod::new(METHOD.name, METHOD.version)
}

/// Measurement runs, previews, thumbnails, star diagnostics and imports for
/// the library's catalog. Dropping it stops the workers without settling their
/// run, as an exit does; the next open marks that run Interrupted.
pub struct FrameReview {
    shared: Arc<Shared>,
    previews: StdMutex<PreviewCache>,
    thumbnails: Arc<thumbnails::ThumbnailWork>,
}

/// State the measurement workers share with the service.
struct Shared {
    catalog: Arc<Catalog>,
    method: MeasurementMethod,
    run: Mutex<Option<ActiveRun>>,
    /// Set by cancel, a failed write or shutdown; decoding and measuring stop
    /// at their next checkpoint.
    abort: AtomicBool,
    shutdown: AtomicBool,
    progress: broadcast::Sender<MeasurementProgress>,
    budget: Arc<Semaphore>,
    workers: usize,
    /// Frames a Review rehash task holds: not queued for another.
    hashing: StdMutex<HashSet<Uuid>>,
    /// Parks a worker between a commit and its next dequeue; tests only.
    #[cfg(test)]
    park: Option<Arc<tests::Park>>,
}

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The in-memory queue of the catalog's Running run.
struct ActiveRun {
    id: Uuid,
    pending: VecDeque<Queued>,
    /// Every asset the run's queue has held.
    held: HashSet<Uuid>,
    /// The state the run ends in once its workers stop, when not Completed.
    end: Option<RunState>,
    dequeued: u64,
    workers: usize,
    /// The run's source probe; its workers' reads share each root's volume
    /// probe.
    probe: InventoryProbe,
}

/// One frame waiting for a worker.
#[derive(Clone, Copy)]
struct Queued {
    asset: Uuid,
    container: Option<px::Container>,
}

impl Queued {
    fn of(basis: &FrameRecordBasis) -> Self {
        Self { asset: basis.asset.id, container: container_of(basis.asset.format) }
    }
}

impl Drop for FrameReview {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.abort.store(true, Ordering::Release);
        self.thumbnails.stop();
    }
}

impl FrameReview {
    #[must_use]
    pub fn new(catalog: Arc<Catalog>) -> Self {
        let (progress, _) = broadcast::channel(PROGRESS_CAPACITY);
        let workers = std::thread::available_parallelism()
            .map_or(1, |cores| cores.get().saturating_sub(1).max(1));
        Self {
            shared: Arc::new(Shared {
                catalog,
                method: method(),
                run: Mutex::new(None),
                abort: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
                progress,
                budget: Arc::new(Semaphore::new(DECODE_BUDGET_MIB as usize)),
                workers,
                hashing: StdMutex::default(),
                #[cfg(test)]
                park: None,
            }),
            previews: StdMutex::new(PreviewCache::default()),
            thumbnails: Arc::default(),
        }
    }

    /// One state per asset in request order, with built-in and imported
    /// values. Starts no run and reads no source; a frame a Review list
    /// showed reads verifying until its rehash finishes (`review_list`).
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `InvalidInput` for an asset listed
    /// twice; `PersistenceFailure` for an unreadable catalog.
    pub async fn frame_states(&self, assets: &[Uuid]) -> Result<Vec<FrameState>, LibraryError> {
        self.shared.frame_states(assets).await
    }

    /// The session's readiness, calibration pins and admission blockers.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; catalog corruption and read errors propagate.
    pub async fn session_intake(
        &self,
        session_id: Uuid,
    ) -> Result<platevault_model::SessionAdmission, LibraryError> {
        self.shared.catalog.session_admission(session_id).await
    }

    /// Finish Review at the grouping revision the caller reviewed.
    ///
    /// # Errors
    /// `Conflict` for a stale grouping revision; `InvalidInput` for remaining
    /// Unreviewed live captures or a superseded session; `NotFound` for an unknown session.
    pub async fn finish_review(
        &self,
        session_id: Uuid,
        expected_grouping_revision: platevault_model::Revision,
    ) -> Result<platevault_model::Revision, LibraryError> {
        self.shared.catalog.finish_session_review(session_id, expected_grouping_revision).await
    }

    /// Reopen Review for a Ready session, deleting only its session review row.
    /// The session must still be at `expected_grouping_revision`. The removed
    /// row is the Undo's to put back (063 FR-029), held by `library`.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `Conflict` for a stale grouping
    /// revision; `InvalidInput` unless the session is Ready.
    pub async fn reopen_review(
        &self,
        session_id: Uuid,
        expected_grouping_revision: platevault_model::Revision,
    ) -> Result<Option<persistence_library::Undo>, LibraryError> {
        self.shared.catalog.reopen_session_review(session_id, expected_grouping_revision).await
    }

    /// The Running run, if any.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn running_run(&self) -> Result<Option<MeasurementRun>, LibraryError> {
        let newest = self.shared.catalog.list_measurement_runs(0, 1).await?;
        Ok(newest.into_iter().find(|run| run.state == RunState::Running))
    }

    /// Queue every asset without a valid record or a current failure, the
    /// `priority` assets first, then request order. While a run is Running
    /// the frames join it and that run is returned. A Trashed frame is never
    /// measured or counted (D-W43), so a request naming one is refused whole.
    ///
    /// # Errors
    /// `InvalidInput` for an empty request, a priority asset outside it, an
    /// asset listed twice or a Trashed frame; `NotFound` for an unknown asset;
    /// `Conflict` while the Running run is being canceled or failed;
    /// `PersistenceFailure`.
    pub async fn start_measurement(
        &self,
        assets: &[Uuid],
        priority: &[Uuid],
    ) -> Result<MeasurementRun, LibraryError> {
        if assets.is_empty() {
            return Err(LibraryError::InvalidInput(
                "a measurement needs at least one asset".into(),
            ));
        }
        let requested: HashSet<Uuid> = assets.iter().copied().collect();
        if let Some(outside) = priority.iter().find(|asset| !requested.contains(asset)) {
            return Err(LibraryError::InvalidInput(format!(
                "priority asset {outside} is not one of the requested assets"
            )));
        }
        let records = self.shared.records(assets).await?;
        if let Some(trashed) =
            records.iter().find(|basis| basis.asset.availability == Availability::Trashed)
        {
            return Err(LibraryError::InvalidInput(format!(
                "asset {} is in the Trash and is never measured",
                trashed.asset.id
            )));
        }
        let by_id: HashMap<Uuid, &FrameRecordBasis> =
            records.iter().map(|basis| (basis.asset.id, basis)).collect();
        let mut seen = HashSet::new();
        let order: Vec<&FrameRecordBasis> = priority
            .iter()
            .chain(assets)
            .filter(|asset| seen.insert(**asset))
            .map(|asset| by_id[asset])
            .collect();
        let mut guard = self.shared.run.lock().await;
        let run = if let Some(active) = guard.as_mut() {
            self.join(active, &order, priority).await?
        } else {
            let (run, active) = self.begin(&order).await?;
            *guard = Some(active);
            run
        };
        drop(guard);
        self.shared.publish(&run, None, None);
        Ok(run)
    }

    async fn begin(
        &self,
        order: &[&FrameRecordBasis],
    ) -> Result<(MeasurementRun, ActiveRun), LibraryError> {
        let (cached, queue): (Vec<&FrameRecordBasis>, Vec<&FrameRecordBasis>) =
            order.iter().partition(|basis| basis.validity == RecordValidity::Valid);
        let ids: Vec<Uuid> = queue.iter().map(|basis| basis.asset.id).collect();
        let run = self
            .shared
            .catalog
            .begin_measurement_run(&self.shared.method, &ids, cached.len() as u64)
            .await?;
        self.shared.abort.store(false, Ordering::Release);
        let mut active = ActiveRun {
            id: run.operation_id,
            pending: queue.iter().map(|basis| Queued::of(basis)).collect(),
            held: ids.into_iter().collect(),
            end: None,
            dequeued: 0,
            workers: 0,
            probe: InventoryProbe::default(),
        };
        // One worker settles an empty run.
        self.spawn_workers(&mut active, 1);
        Ok((run, active))
    }

    async fn join(
        &self,
        active: &mut ActiveRun,
        order: &[&FrameRecordBasis],
        priority: &[Uuid],
    ) -> Result<MeasurementRun, LibraryError> {
        let catalog = &self.shared.catalog;
        if active.end.is_some() {
            return Err(run_conflict(&catalog.measurement_run(active.id).await?));
        }
        // A frame this run already measured or holds is counted by it once,
        // even when restored bytes read an earlier run's record valid.
        let cached = order
            .iter()
            .filter(|basis| {
                basis.validity == RecordValidity::Valid
                    && !active.held.contains(&basis.asset.id)
                    && basis.record.as_ref().is_some_and(|record| record.run_id != active.id)
            })
            .count() as u64;
        let fresh: Vec<Queued> = order
            .iter()
            .filter(|basis| {
                basis.validity != RecordValidity::Valid && !active.held.contains(&basis.asset.id)
            })
            .map(|basis| Queued::of(basis))
            .collect();
        let ids: Vec<Uuid> = fresh.iter().map(|queued| queued.asset).collect();
        let run = catalog.extend_measurement_run(active.id, &ids, cached).await?;
        active.held.extend(ids);
        active.pending.extend(fresh);
        move_to_head(&mut active.pending, priority);
        self.spawn_workers(active, 0);
        Ok(run)
    }

    /// Bring the run's workers up to the pool size for its pending frames,
    /// and to at least `minimum`.
    fn spawn_workers(&self, active: &mut ActiveRun, minimum: usize) {
        let wanted = self.shared.workers.min(active.pending.len()).max(minimum);
        while active.workers < wanted {
            active.workers += 1;
            tokio::spawn(worker(Arc::clone(&self.shared), active.id, active.probe.clone()));
        }
    }

    /// Move those of `assets` still queued in `run` to the head of its queue,
    /// in the order given. Settled and in-flight frames are unaffected.
    ///
    /// # Errors
    /// `NotFound` for an unknown run; `Conflict` when it is not Running;
    /// `PersistenceFailure`.
    pub async fn prioritize(
        &self,
        run: Uuid,
        assets: &[Uuid],
    ) -> Result<MeasurementRun, LibraryError> {
        let mut guard = self.shared.run.lock().await;
        let active = guard.as_mut().filter(|active| active.id == run);
        let held = active.map(|active| move_to_head(&mut active.pending, assets)).is_some();
        drop(guard);
        let status = self.shared.catalog.measurement_run(run).await?;
        if held {
            Ok(status)
        } else {
            Err(run_conflict(&status))
        }
    }

    /// Stop dequeuing and abandon in-flight frames at their next checkpoint;
    /// the run reads Canceled once they settle. Committed records stay.
    ///
    /// # Errors
    /// `NotFound` for an unknown run; `Conflict` when it is not Running;
    /// `PersistenceFailure`.
    pub async fn cancel_measurement(&self, run: Uuid) -> Result<MeasurementRun, LibraryError> {
        let mut guard = self.shared.run.lock().await;
        let held = match guard.as_mut().filter(|active| active.id == run) {
            Some(active) => {
                active.end.get_or_insert(RunState::Canceled);
                self.shared.abort.store(true, Ordering::Release);
                true
            }
            None => false,
        };
        drop(guard);
        let status = self.shared.catalog.measurement_run(run).await?;
        if !held {
            return Err(run_conflict(&status));
        }
        self.shared.publish(&status, None, None);
        Ok(status)
    }

    /// The durable run: state, counters, issues and revision.
    ///
    /// # Errors
    /// `NotFound` for an unknown run; `PersistenceFailure`.
    pub async fn measurement_status(&self, run: Uuid) -> Result<MeasurementRun, LibraryError> {
        self.shared.catalog.measurement_run(run).await
    }

    /// Runs newest first, including Interrupted runs after a restart.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn list_runs(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<MeasurementRun>, LibraryError> {
        self.shared.catalog.list_measurement_runs(offset, limit).await
    }

    /// Snapshots of settled frames and run state changes. Events can be lost;
    /// `measurement_status` and `frame_states` are the durable truth.
    #[must_use]
    pub fn subscribe_measurement_progress(&self) -> broadcast::Receiver<MeasurementProgress> {
        self.shared.progress.subscribe()
    }

    /// Decode the current file through a verified contained read, off the
    /// async threads and never behind measurement.
    ///
    /// # Errors
    /// `SourceUnavailable` for an unavailable asset; `UnsupportedFormat`
    /// naming the feature; `MetadataUnreadable` for malformed pixel data;
    /// `IdentityConflict` for a source that changed while being read.
    pub async fn open_frame(&self, asset: Uuid) -> Result<FramePreview, LibraryError> {
        let decoded = self.read_frame(asset).await?;
        let basis = self.shared.record_basis(asset).await?;
        let matches_record =
            valid_record(&basis).and_then(|record| record.basis.sha256()) == Some(&decoded.sha256);
        Ok(decoded.preview(matches_record))
    }

    /// Render one stretched tile of a decoded plane. Memory-only: the source
    /// and every record are unchanged.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid request or a region outside the plane;
    /// `Conflict` when the current bytes differ from `request.sha256`; the
    /// errors of [`Self::open_frame`].
    pub async fn preview_tile(&self, request: &TileRequest) -> Result<PreviewTile, LibraryError> {
        request.validate()?;
        let decoded = self.decoded(request.asset_id, &request.sha256).await?;
        let region =
            Region { x: request.x, y: request.y, width: request.width, height: request.height };
        let (plane, level, stretch) =
            (request.plane, request.level, pixel_stretch(request.stretch));
        blocking(move || decoded.render(plane, region, level, &stretch)).await
    }

    /// Five full-resolution tiles: center, top-left, top-right, bottom-left
    /// and bottom-right, `size` clamped to the frame.
    ///
    /// # Errors
    /// As [`Self::preview_tile`].
    pub async fn compare_regions(
        &self,
        request: &RegionsRequest,
    ) -> Result<Vec<PreviewTile>, LibraryError> {
        request.validate()?;
        let decoded = self.decoded(request.asset_id, &request.sha256).await?;
        let (plane, size, stretch) = (request.plane, request.size, pixel_stretch(request.stretch));
        blocking(move || {
            let (samples, _) = decoded.plane(plane)?;
            // A colour tile's coordinates are the colour grid's.
            let (width, height) =
                display::colour_grid(samples, 0).unwrap_or((samples.width, samples.height));
            display::comparison_regions(width, height, size)
                .into_iter()
                .map(|region| decoded.render(plane, region, 0, &stretch))
                .collect()
        })
        .await
    }

    /// Up to 64×64 samples as stored, scaled and categorised; masked samples
    /// are never replaced.
    ///
    /// # Errors
    /// As [`Self::preview_tile`].
    pub async fn sample_region(
        &self,
        request: &SampleRequest,
    ) -> Result<Vec<SampleValue>, LibraryError> {
        request.validate()?;
        let decoded = self.decoded(request.asset_id, &request.sha256).await?;
        let (plane, _) = decoded.plane(request.plane)?;
        let region =
            Region { x: request.x, y: request.y, width: request.width, height: request.height };
        let samples = display::sample_region(plane, region).map_err(pixel_error)?;
        let coordinates = (region.y..region.y + region.height)
            .flat_map(|y| (region.x..region.x + region.width).map(move |x| (x, y)));
        Ok(coordinates
            .zip(samples)
            .map(|((x, y), sample)| SampleValue {
                x,
                y,
                stored: stored_number(sample.stored),
                value: sample.value,
                category: sample_category(sample.category),
            })
            .collect())
    }

    /// The stars of the valid record, or none with the frame's state.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `PersistenceFailure`.
    pub async fn frame_stars(&self, asset: Uuid) -> Result<FrameStars, LibraryError> {
        let (basis, imported) = self.shared.record_and_imports(asset).await?;
        let state = state_of(&basis, imported);
        let valid = basis.validity == RecordValidity::Valid;
        let stars = match basis.record.filter(|_| valid).map(|record| record.outcome) {
            Some(MeasurementOutcome::Measured { stars, .. }) => stars,
            _ => Vec::new(),
        };
        Ok(FrameStars { asset_id: asset, measurement_id: state.measurement_id, state, stars })
    }

    /// Per-zone summaries of the valid record's stars (count, medians, mean
    /// angle), computed by `subframe_metrics::tile_summary`. A frame without
    /// a valid record answers every zone with no stars.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `InvalidInput` for more than
    /// `MAX_TILE_ZONES` zones or a zone that is not finite or has no area;
    /// `PersistenceFailure`.
    pub async fn frame_tiles(
        &self,
        asset: Uuid,
        zones: &[FrameZone],
    ) -> Result<FrameTiles, LibraryError> {
        if zones.len() > MAX_TILE_ZONES {
            return Err(LibraryError::invalid_field("zones", "too many zones"));
        }
        let finite = |zone: &FrameZone| {
            [zone.x0, zone.y0, zone.width, zone.height].iter().all(|v| v.is_finite())
                && zone.width > 0.0
                && zone.height > 0.0
        };
        if !zones.iter().all(finite) {
            return Err(LibraryError::invalid_field("zones", "a zone must be finite with an area"));
        }
        let stars = self.frame_stars(asset).await?;
        let measurement = FrameMeasurement {
            plane: 0,
            units: subframe_metrics::PlaneUnits::DataUnit,
            background_median: None,
            background_noise: None,
            phase_noise: None,
            whole_image_snr: None,
            masks: subframe_metrics::MaskCounts::default(),
            star_metrics: StarMetrics::Unavailable {
                reason: subframe_metrics::REASON_NO_VALID_SAMPLES,
            },
            stars: stars.stars.iter().map(pixel_star).collect(),
            truncated: false,
        };
        let crate_zones: Vec<_> = zones
            .iter()
            .map(|z| subframe_metrics::Zone {
                x0: z.x0,
                y0: z.y0,
                width: z.width,
                height: z.height,
            })
            .collect();
        let tiles = subframe_metrics::tile_summary(&measurement, &crate_zones)
            .into_iter()
            .zip(zones)
            .map(|(tile, zone)| zone_summary(&tile, *zone))
            .collect();
        Ok(FrameTiles { asset_id: asset, measurement_id: stars.measurement_id, tiles })
    }

    /// Observed, fitted and residual arrays of one recorded star's box, from
    /// the bytes the record was measured on; observed only for a star without
    /// a fit.
    ///
    /// # Errors
    /// `NotFound` for an unknown record or star; `InvalidInput` for a record
    /// of another asset or without stars; `Conflict` when the decoded digest
    /// differs from `request.sha256` or from the record's basis.
    pub async fn star_cutouts(&self, request: &CutoutRequest) -> Result<StarCutouts, LibraryError> {
        let record = self.shared.catalog.measurement(request.measurement_id).await?;
        if record.asset_id != request.asset_id {
            return Err(LibraryError::InvalidInput(format!(
                "measurement {} belongs to asset {}, not {}",
                record.id, record.asset_id, request.asset_id
            )));
        }
        let MeasurementOutcome::Measured { stars, .. } = &record.outcome else {
            return Err(LibraryError::InvalidInput(format!(
                "measurement {} failed and has no stars",
                record.id
            )));
        };
        let star = stars.iter().find(|star| star.index == request.star).ok_or_else(|| {
            LibraryError::NotFound(format!("star {} of measurement {}", request.star, record.id))
        })?;
        let decoded = self.decoded(request.asset_id, &request.sha256).await?;
        if record.basis.sha256() != Some(&decoded.sha256) {
            return Err(changed(&decoded.asset));
        }
        let (plane, _) = decoded.plane(0)?;
        let cutouts = measure::cutouts(plane, &pixel_star(star));
        Ok(StarCutouts {
            asset_id: request.asset_id,
            measurement_id: record.id,
            star: request.star,
            x: cutouts.x,
            y: cutouts.y,
            width: cutouts.width,
            height: cutouts.height,
            observed: cutouts.observed.into_iter().map(SampleNumber).collect(),
            fitted: cutouts.fitted,
            residual: cutouts.residual.map(|values| values.into_iter().map(SampleNumber).collect()),
        })
    }

    /// Disclosure of one frame: the asset with its header evidence and
    /// fingerprint, its state, the valid built-in record and every imported
    /// value. Read only.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `PersistenceFailure`.
    pub async fn frame_detail(&self, asset: Uuid) -> Result<FrameDetail, LibraryError> {
        let (basis, imported) = self.shared.record_and_imports(asset).await?;
        let record = valid_record(&basis).cloned();
        let state = state_of(&basis, imported.clone());
        Ok(FrameDetail { asset: basis.asset, state, record, imported })
    }

    /// Read a `SubframeSelector` CSV export, classify and match it against
    /// `scope`, record the import basis of every attached or candidate asset
    /// and store the durable `reviewed` proposal. Attaches no value.
    ///
    /// # Errors
    /// Read errors naming the path; `InvalidInput` for a file over the size
    /// limit; `UnsupportedFormat` for a table without Index or File; the
    /// catalog's review validation errors.
    pub async fn review_import(
        &self,
        path: &NativePath,
        scope: &[Uuid],
    ) -> Result<ImportReview, LibraryError> {
        let file = path.to_path_buf()?;
        let (bytes, sha256) = blocking(move || read_export(&file)).await?;
        let export = subframe_csv::parse(&bytes)?;
        let candidates = self.shared.catalog.import_candidates(scope).await?;
        let mut rows = subframe_csv::match_rows(&export, &candidates);
        let needed: BTreeSet<Uuid> = rows
            .iter()
            .flat_map(|row| {
                let candidates = if row.match_state == RowMatch::Ambiguous {
                    row.candidates.as_slice()
                } else {
                    &[]
                };
                row.asset_id.into_iter().chain(candidates.iter().copied())
            })
            .collect();
        let mut bases = BTreeMap::new();
        // One run of reads: the candidates reuse each root's volume probe.
        let probe = InventoryProbe::default();
        for candidate in candidates.iter().filter(|candidate| needed.contains(&candidate.asset_id))
        {
            // The basis is the current bytes, never a cached digest (PIX-AC-11);
            // the fingerprint keeps the digest PlateVault recorded, so a row
            // whose bytes differ from it is held.
            let mut fingerprint = candidate.fingerprint.clone();
            fingerprint.content_sha256.clone_from(&candidate.sha256);
            let sha256 = self.hash(candidate, probe.clone()).await;
            bases.insert(candidate.asset_id, ImportBasis { fingerprint, sha256 });
        }
        for row in &mut rows {
            if let Some(asset) = row.asset_id {
                row.basis = bases.get(&asset).cloned();
            }
        }
        let review = ImportReviewInput {
            format: ImportFormat::SubframeSelectorCsv,
            source: ImportSource { path: path.clone(), size_bytes: bytes.len() as u64, sha256 },
            module_version: export.module_version,
            psf_type: export.psf_type,
            preamble: export.preamble,
            layout: export.layout,
            scope: scope.to_vec(),
            columns: export.columns,
            rows,
            bases,
        };
        self.shared.catalog.create_import_review(&review).await
    }

    /// The SHA-256 of a candidate's current bytes when they are still the
    /// recorded observation; `None` for an unavailable or changed file.
    async fn hash(&self, candidate: &ImportCandidate, probe: InventoryProbe) -> Option<String> {
        let read =
            self.shared.catalog.open_contained(candidate.asset_id, probe, |_| Ok(())).await.ok()?;
        let mut recorded = candidate.fingerprint.clone();
        recorded.content_sha256.clone_from(&read.fingerprint.content_sha256);
        read.fingerprint.equivalent(&recorded).then_some(read.sha256)
    }

    /// The stored review, reviewed or confirmed.
    ///
    /// # Errors
    /// `NotFound` for an unknown review; `PersistenceFailure`.
    pub async fn import_review(&self, id: Uuid) -> Result<ImportReview, LibraryError> {
        self.shared.catalog.import_review(id).await
    }

    /// Confirm a reviewed import once, resolving ambiguous rows to listed
    /// candidates, in one commit. The bytes of every attaching asset are
    /// hashed again first; rows held at review attach nothing.
    ///
    /// # Errors
    /// `Conflict` for a confirmed review or an attached asset whose bytes
    /// changed since review, even with the same size and mtime; `InvalidInput` for a resolution outside a row's candidates;
    /// `NotFound`; `PersistenceFailure`. Nothing is written on refusal.
    pub async fn confirm_import(
        &self,
        id: Uuid,
        resolutions: &[RowResolution],
    ) -> Result<ConfirmedImport, LibraryError> {
        let review = self.shared.catalog.import_review(id).await?;
        let attaching: BTreeSet<Uuid> = review
            .rows
            .iter()
            .filter_map(|row| row.asset_id)
            .chain(resolutions.iter().map(|resolution| resolution.asset_id))
            .collect();
        let probe = InventoryProbe::default();
        let mut current = BTreeMap::new();
        for asset in attaching {
            let read =
                self.shared.catalog.open_contained(asset, probe.clone(), |_| Ok(())).await.ok();
            current.insert(asset, read.map(|read| read.sha256));
        }
        self.shared.catalog.confirm_import(id, resolutions, &current).await
    }

    fn cache(&self) -> MutexGuard<'_, PreviewCache> {
        self.previews.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Decode the asset's current file and keep it for preview.
    async fn read_frame(&self, asset_id: Uuid) -> Result<Arc<Decoded>, LibraryError> {
        let asset = self.shared.catalog.asset(asset_id).await?;
        let container = container_of(asset.format).ok_or_else(|| {
            LibraryError::UnsupportedFormat(format!("asset {asset_id} is not FITS or XISF"))
        })?;
        let probe = self.shared.probe().await;
        let read = self
            .shared
            .catalog
            .open_contained(asset_id, probe, move |reader| {
                px::decode::decode(container, reader, &NEVER).map_err(pixel_error)
            })
            .await?;
        let decoded = Arc::new(blocking(move || Decoded::new(read)).await?);
        self.cache().insert(Arc::clone(&decoded));
        Ok(decoded)
    }

    /// The decoded frame with digest `sha256`, from the cache or a new read.
    async fn decoded(&self, asset: Uuid, sha256: &str) -> Result<Arc<Decoded>, LibraryError> {
        if let Some(decoded) = self.cache().get(asset, sha256) {
            return Ok(decoded);
        }
        let decoded = self.read_frame(asset).await?;
        if decoded.sha256 == sha256 {
            Ok(decoded)
        } else {
            Err(changed(&decoded.asset))
        }
    }
}

/// A measurement worker: dequeue, measure and settle until the queue is
/// empty or the run stops. Its reads go through the run's `probe`.
async fn worker(shared: Arc<Shared>, run: Uuid, probe: InventoryProbe) {
    while let Some((queued, sequence)) = shared.next_frame(run).await {
        if shared.settle(run, queued, sequence, probe.clone()).await.is_err() && !shared.stopping()
        {
            shared.fail(run).await;
        }
        #[cfg(test)]
        if let Some(park) = &shared.park {
            park.hold().await;
        }
    }
}

/// Wait on the decoding thread for the frame's share of the decode budget:
/// its decode and measurement peak in MiB, rounded up. A frame above the
/// whole budget takes all of it and is measured alone.
fn admit(
    budget: &Arc<Semaphore>,
    runtime: &Handle,
    footprint: px::decode::Footprint,
) -> Result<OwnedSemaphorePermit, PixelError> {
    let permits = u32::try_from(footprint.peak_bytes().div_ceil(1 << 20))
        .unwrap_or(DECODE_BUDGET_MIB)
        .clamp(1, DECODE_BUDGET_MIB);
    // The budget is never closed; a closed one would leave nothing to wait for.
    runtime
        .block_on(Arc::clone(budget).acquire_many_owned(permits))
        .map_err(|_| PixelError::Canceled)
}

fn move_to_head(pending: &mut VecDeque<Queued>, assets: &[Uuid]) {
    let mut head = Vec::new();
    for asset in assets {
        if let Some(at) = pending.iter().position(|queued| queued.asset == *asset) {
            head.extend(pending.remove(at));
        }
    }
    for queued in head.into_iter().rev() {
        pending.push_front(queued);
    }
}

fn run_conflict(run: &MeasurementRun) -> LibraryError {
    LibraryError::Conflict { id: run.operation_id, current: run.revision, successors: Vec::new() }
}

/// The bytes differ from the digest the caller or the record names; the
/// caller reopens the frame.
fn changed(asset: &Asset) -> LibraryError {
    LibraryError::Conflict {
        id: asset.id,
        current: asset.observation_revision,
        successors: Vec::new(),
    }
}

fn valid_record(basis: &FrameRecordBasis) -> Option<&MeasurementRecord> {
    basis.record.as_ref().filter(|_| basis.validity == RecordValidity::Valid)
}

fn state_of(basis: &FrameRecordBasis, imported: Vec<ImportedValue>) -> FrameState {
    let mut state = FrameState::derive(
        &basis.asset,
        basis.record.as_ref(),
        basis.validity,
        basis.queued,
        imported,
    );
    state.earlier = basis
        .earlier
        .iter()
        .map(|record| EarlierMeasurement {
            measurement_id: record.id,
            measured_at: record.measured_at.clone(),
            sha256: record.basis.sha256().map(str::to_owned),
        })
        .collect();
    state
}

fn now() -> Result<String, LibraryError> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

/// Read a CSV export read-only, bounded by the parser's size limit.
fn read_export(path: &Path) -> Result<(Vec<u8>, String), LibraryError> {
    let io = |error: std::io::Error| LibraryError::from_io(path, &error);
    let file = std::fs::File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(LibraryError::InvalidInput(format!("{} is not a file", path.display())));
    }
    let limit = subframe_csv::MAX_EXPORT_BYTES;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() > limit {
        return Err(LibraryError::InvalidInput(format!(
            "{} is larger than the {limit}-byte export limit",
            path.display()
        )));
    }
    let sha256 = hex::encode(Sha256::digest(&bytes));
    Ok((bytes, sha256))
}

// ---------------------------------------------------------------------------
// Preview cache
// ---------------------------------------------------------------------------

/// A decoded frame with the statistics, mask counts and linear histogram of
/// every plane.
struct Decoded {
    asset: Asset,
    sha256: String,
    fingerprint: ObservationFingerprint,
    image: px::DecodedImage,
    statistics: Vec<(PlaneStatistics, px::MaskCounts)>,
    histograms: Vec<Vec<u32>>,
    bytes: usize,
}

impl Decoded {
    fn new(read: ContainedRead<px::DecodedImage>) -> Result<Self, LibraryError> {
        let ContainedRead { value: image, asset, sha256, fingerprint, .. } = read;
        if image.planes.is_empty() {
            return Err(LibraryError::MetadataUnreadable("the image has no plane".into()));
        }
        let statistics: Vec<_> = image
            .planes
            .iter()
            .map(|plane| (display::statistics(plane), plane.mask_counts()))
            .collect();
        let histograms = image
            .planes
            .iter()
            .zip(&statistics)
            .map(|(plane, (stats, _))| display::histogram(plane, stats))
            .collect();
        let bytes = image
            .planes
            .iter()
            .map(|plane| plane.samples.len() * plane.samples.format().bytes())
            .sum();
        Ok(Self { asset, sha256, fingerprint, image, statistics, histograms, bytes })
    }

    fn plane(&self, index: u32) -> Result<(&px::Plane, &PlaneStatistics), LibraryError> {
        let at = index as usize;
        match (self.image.planes.get(at), self.statistics.get(at)) {
            (Some(plane), Some((statistics, _))) => Ok((plane, statistics)),
            _ => Err(LibraryError::InvalidInput(format!(
                "plane {index} outside the frame's {} planes",
                self.image.planes.len()
            ))),
        }
    }

    fn render(
        &self,
        plane: u32,
        region: Region,
        level: u8,
        stretch: &display::Stretch,
    ) -> Result<PreviewTile, LibraryError> {
        let (samples, statistics) = self.plane(plane)?;
        // A CFA mosaic with a recorded pattern renders as the display-only
        // colour tile (PIX-FR-24); every other plane stays gray.
        if display::colour_grid(samples, 0).is_some() {
            let tile = display::render_colour_tile(samples, statistics, region, level, stretch)
                .map_err(pixel_error)?;
            return Ok(PreviewTile {
                plane,
                level: tile.level,
                x: tile.region.x,
                y: tile.region.y,
                width: tile.region.width,
                height: tile.region.height,
                applied_stretch: applied_stretch(tile.applied),
                channels: tile.channels,
                data: BASE64.encode(&tile.data),
                masks: tile.masks.map(|masks| BASE64.encode(masks)),
            });
        }
        let tile = display::render_tile(samples, statistics, region, level, stretch)
            .map_err(pixel_error)?;
        Ok(PreviewTile {
            plane,
            level: tile.level,
            x: tile.region.x,
            y: tile.region.y,
            width: tile.region.width,
            height: tile.region.height,
            applied_stretch: applied_stretch(tile.applied),
            channels: 1,
            data: BASE64.encode(&tile.gray),
            masks: tile.mask.map(|mask| BASE64.encode(mask)),
        })
    }

    fn preview(&self, matches_record: bool) -> FramePreview {
        let first = &self.image.planes[0];
        let planes = self
            .image
            .planes
            .iter()
            .zip(&self.statistics)
            .zip(&self.histograms)
            .enumerate()
            .map(|(index, ((plane, (statistics, masks)), histogram))| PlanePreview {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                basis: plane_basis(&plane.kind),
                masks: mask_counts(*masks),
                statistics: PlaneSummary {
                    valid: statistics.valid,
                    min: statistics.min,
                    max: statistics.max,
                    median: statistics.median,
                    mad: statistics.mad,
                    histogram: histogram.clone(),
                },
            })
            .collect();
        FramePreview {
            asset_id: self.asset.id,
            sha256: self.sha256.clone(),
            fingerprint: self.fingerprint.clone(),
            container: self.asset.format,
            width: first.width,
            height: first.height,
            sample_format: sample_format(self.image.evidence.sample_format),
            scaling: scaling(first.scaling),
            blank: first.blank,
            saturation: saturation(first.saturation),
            planes,
            matches_record,
        }
    }
}

/// Decoded frames by recency, the latest bytes of each asset only, within
/// `PREVIEW_CACHE_BYTES`.
#[derive(Default)]
struct PreviewCache {
    entries: VecDeque<Arc<Decoded>>,
}

impl PreviewCache {
    fn get(&mut self, asset: Uuid, sha256: &str) -> Option<Arc<Decoded>> {
        let at = self
            .entries
            .iter()
            .position(|entry| entry.asset.id == asset && entry.sha256 == sha256)?;
        let entry = self.entries.remove(at)?;
        self.entries.push_back(Arc::clone(&entry));
        Some(entry)
    }

    fn insert(&mut self, decoded: Arc<Decoded>) {
        self.entries.retain(|entry| entry.asset.id != decoded.asset.id);
        self.entries.push_back(decoded);
        let mut bytes: usize = self.entries.iter().map(|entry| entry.bytes).sum();
        while bytes > PREVIEW_CACHE_BYTES && self.entries.len() > 1 {
            if let Some(evicted) = self.entries.pop_front() {
                bytes -= evicted.bytes;
            }
        }
    }
}

#[cfg(test)]
mod tests;
