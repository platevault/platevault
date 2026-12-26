// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Frame review thumbnails (spec 067 PIX-FR-12, D-W40). A thumbnail cached for
//! a frame's current observation and recorded digest is served from the
//! catalog without reading the source. Any other frame reads Pending while the
//! PIX decoder decodes plane 0 through a verified contained read and renders
//! it under the requested display stretch. Decoding never starts, joins or
//! feeds measurement, and writes nothing but the thumbnail cache.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError};

use base64::Engine as _;
use persistence_library::{Catalog, ContainedRead, StoredThumbnail, ThumbnailBasis};
use platevault_pixels as px;
use platevault_pixels::display;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{applied_stretch, container_of, now, pixel_error, pixel_stretch, FrameReview, BASE64};
use crate::library::{blocking, InventoryProbe};
use crate::{
    availability_reason, Availability, FrameThumbnail, LibraryError, LibraryErrorCode,
    MeasurementFailureParameters, ObservationFingerprint, PreviewTile, Stretch, ThumbnailEntry,
    ThumbnailState, THUMBNAIL_PIPELINE,
};

/// Thumbnails decoded at once; each holds one decoded frame in memory.
const THUMBNAIL_DECODES: usize = 2;

/// Renders kept in memory, across assets and stretches, so that switching the
/// view's stretch back serves the earlier render. The catalog keeps one row
/// per asset's bytes.
// shortcut: a process-local FIFO, lost on restart; move it into the catalog
// if switching back after a restart must skip the decode too.
const RENDERS_KEPT: usize = 256;

/// Background thumbnail decodes and the failures they left.
pub(super) struct ThumbnailWork {
    decodes: Arc<Semaphore>,
    jobs: StdMutex<Jobs>,
    /// Set when frame review is dropped; decoding stops at its next checkpoint.
    stopped: AtomicBool,
}

#[derive(Default)]
struct Jobs {
    in_flight: HashSet<Uuid>,
    /// The last failed decode per asset, kept while the asset's recorded
    /// observation is the one it failed under.
    failed: HashMap<Uuid, Failure>,
    /// Recent renders, oldest first, at most one per asset and stretch.
    renders: VecDeque<StoredThumbnail>,
}

struct Failure {
    fingerprint: ObservationFingerprint,
    code: LibraryErrorCode,
    parameters: MeasurementFailureParameters,
}

impl Default for ThumbnailWork {
    fn default() -> Self {
        Self {
            decodes: Arc::new(Semaphore::new(THUMBNAIL_DECODES)),
            jobs: StdMutex::default(),
            stopped: AtomicBool::new(false),
        }
    }
}

impl ThumbnailWork {
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The render of `current`'s bytes under `stretch`: `current` itself, or
    /// one kept in memory from the same bytes and observation. A hit on
    /// `current` is kept in memory too, so a later render of another stretch
    /// that replaces the catalog row does not lose it.
    fn rendered(
        &self,
        current: Option<StoredThumbnail>,
        stretch: &Stretch,
    ) -> Option<StoredThumbnail> {
        let current = current?;
        if current.stretch.shows(stretch) {
            self.remember(current.clone());
            return Some(current);
        }
        let jobs = self.jobs();
        let kept = jobs
            .renders
            .iter()
            .find(|kept| {
                kept.asset_id == current.asset_id
                    && kept.sha256 == current.sha256
                    && kept.fingerprint == current.fingerprint
                    && kept.stretch.shows(stretch)
            })
            .cloned();
        drop(jobs);
        kept
    }

    /// Keep `render` in memory, replacing an earlier one of its asset and
    /// stretch and dropping the oldest past [`RENDERS_KEPT`].
    fn remember(&self, render: StoredThumbnail) {
        let mut jobs = self.jobs();
        let request = render.stretch.request();
        jobs.renders
            .retain(|kept| kept.asset_id != render.asset_id || !kept.stretch.shows(&request));
        jobs.renders.push_back(render);
        while jobs.renders.len() > RENDERS_KEPT {
            jobs.renders.pop_front();
        }
        drop(jobs);
    }

    /// The entry for one asset; queues a decode when none is current under
    /// `stretch`. A source that cannot be read serves only a render under
    /// `stretch`, and reads Unavailable without one.
    fn entry(
        &self,
        basis: ThumbnailBasis,
        stretch: Stretch,
        queue: &mut Vec<Decode>,
    ) -> ThumbnailEntry {
        let ThumbnailBasis { asset, thumbnail } = basis;
        let rendered = self.rendered(thumbnail, &stretch);
        let asset_id = asset.id;
        let unavailable = |availability| ThumbnailState::Unavailable {
            reason: availability_reason(availability).into(),
        };
        let state = if matches!(asset.availability, Availability::Retired | Availability::Trashed) {
            unavailable(asset.availability)
        } else if let Some(stored) = rendered {
            ThumbnailState::Ready { thumbnail: Box::new(frame_thumbnail(stored)) }
        } else if asset.availability != Availability::Available {
            unavailable(asset.availability)
        } else if let Some(container) = container_of(asset.format) {
            let (state, queued) = self.claim(asset_id, &asset.fingerprint);
            if queued {
                queue.push(Decode { asset_id, container, recorded: asset.fingerprint, stretch });
            }
            state
        } else {
            ThumbnailState::Unreadable {
                code: LibraryErrorCode::UnsupportedFormat,
                parameters: MeasurementFailureParameters::default(),
            }
        };
        ThumbnailEntry { asset_id, state }
    }

    /// Unreadable while the last failure was under `recorded`; otherwise
    /// Pending, with whether this request starts the asset's decode.
    fn claim(&self, asset_id: Uuid, recorded: &ObservationFingerprint) -> (ThumbnailState, bool) {
        let mut jobs = self.jobs();
        if let Some(failure) =
            jobs.failed.get(&asset_id).filter(|failure| failure.fingerprint == *recorded)
        {
            let state = ThumbnailState::Unreadable {
                code: failure.code,
                parameters: failure.parameters.clone(),
            };
            drop(jobs);
            return (state, false);
        }
        let queued = jobs.in_flight.insert(asset_id);
        drop(jobs);
        (ThumbnailState::Pending, queued)
    }

    /// Clear the decode; remember a failure under the observation it was
    /// requested for. A canceled decode leaves nothing behind.
    fn settle(&self, decode: &Decode, outcome: Result<(), LibraryError>) {
        let mut jobs = self.jobs();
        jobs.in_flight.remove(&decode.asset_id);
        match outcome {
            Ok(()) => {
                jobs.failed.remove(&decode.asset_id);
            }
            Err(LibraryError::Canceled) => {}
            Err(error) => {
                let code = error.code();
                tracing::warn!(%error, error_code = code.as_str(), asset = %decode.asset_id, "thumbnail decode failed");
                jobs.failed.insert(
                    decode.asset_id,
                    Failure {
                        fingerprint: decode.recorded.clone(),
                        code,
                        parameters: MeasurementFailureParameters::default(),
                    },
                );
            }
        }
    }
}

/// One queued decode.
struct Decode {
    asset_id: Uuid,
    container: px::Container,
    /// The asset's recorded observation when it was queued.
    recorded: ObservationFingerprint,
    /// The display stretch the request named.
    stretch: Stretch,
}

impl FrameReview {
    /// One thumbnail state per asset in request order (PIX-FR-12), rendered
    /// under `stretch`, the view's display stretch. A thumbnail cached for the
    /// frame's current observation and recorded digest under that stretch
    /// reads Ready without reading the source, so a frame whose bytes changed
    /// under a new observation or a new recorded digest decodes again and
    /// replaces its cached thumbnail. A stretch rendered earlier for the same
    /// bytes is served from memory; any other stretch decodes again. Other frames
    /// read Pending while they decode in the background; the next request
    /// reads them Ready, or Unreadable with the failure until the frame's
    /// observation changes. Retired and Trashed frames, and unavailable copies
    /// without a cached thumbnail, read Unavailable. No measurement run starts
    /// and no record other than the thumbnail cache changes.
    ///
    /// # Errors
    /// `InvalidField` naming the stretch field for an invalid stretch;
    /// `InvalidInput` for an asset listed twice; `NotFound` for an unknown
    /// asset; `PersistenceFailure` for an unreadable catalog.
    pub async fn thumbnails(
        &self,
        assets: &[Uuid],
        stretch: &Stretch,
    ) -> Result<Vec<ThumbnailEntry>, LibraryError> {
        stretch.validate().map_err(|error| error.within_field("stretch"))?;
        let bases = self.shared.catalog.thumbnail_bases(assets).await?;
        let mut queue = Vec::new();
        let entries = bases
            .into_iter()
            .map(|basis| self.thumbnails.entry(basis, *stretch, &mut queue))
            .collect();
        // One run of reads: the batch's decodes reuse each root's volume probe.
        let probe = InventoryProbe::default();
        for decode in queue {
            let work = Arc::clone(&self.thumbnails);
            let catalog = Arc::clone(&self.shared.catalog);
            let probe = probe.clone();
            tokio::spawn(async move {
                let outcome = decode_thumbnail(&work, &catalog, &decode, probe).await;
                work.settle(&decode, outcome);
            });
        }
        Ok(entries)
    }
}

/// Decode plane 0 through a verified contained read, render it under the
/// decode's stretch and cache it, unless the asset already holds a current
/// thumbnail under that stretch.
async fn decode_thumbnail(
    work: &Arc<ThumbnailWork>,
    catalog: &Catalog,
    decode: &Decode,
    probe: InventoryProbe,
) -> Result<(), LibraryError> {
    let _permit =
        Arc::clone(&work.decodes).acquire_owned().await.map_err(|_| LibraryError::Canceled)?;
    if work.stopped.load(Ordering::Acquire) {
        return Err(LibraryError::Canceled);
    }
    // The request that queued this decode read the catalog before it claimed
    // the asset, so a decode that settled in between may already have stored
    // the current thumbnail. Re-read under the claim: a frame and digest are
    // decoded once.
    let bases = catalog.thumbnail_bases(&[decode.asset_id]).await?;
    let stretch = decode.stretch;
    if bases.into_iter().any(|basis| work.rendered(basis.thumbnail, &stretch).is_some()) {
        return Ok(());
    }
    let container = decode.container;
    let canceled = Arc::clone(work);
    let read = catalog
        .open_contained(decode.asset_id, probe, move |reader| {
            px::decode::decode(container, reader, &canceled.stopped).map_err(pixel_error)
        })
        .await?;
    let ContainedRead { value: image, sha256, fingerprint, .. } = read;
    let tile = blocking(move || {
        let plane = image
            .planes
            .first()
            .ok_or_else(|| LibraryError::MetadataUnreadable("the image has no plane".into()))?;
        let statistics = display::statistics(plane);
        let stretch = pixel_stretch(stretch);
        // A CFA mosaic with a recorded pattern is cached as the colour tile.
        if display::colour_grid(plane, 0).is_some() {
            let tile = display::render_colour_thumbnail(plane, &statistics, &stretch)
                .map_err(pixel_error)?;
            return Ok((
                tile.applied,
                tile.level,
                tile.region,
                tile.channels,
                tile.data,
                tile.masks,
            ));
        }
        let tile = display::render_thumbnail(plane, &statistics, &stretch).map_err(pixel_error)?;
        Ok((tile.applied, tile.level, tile.region, 1, tile.gray, tile.mask))
    })
    .await?;
    let (applied, level, region, channels, data, masks) = tile;
    let thumbnail = StoredThumbnail {
        asset_id: decode.asset_id,
        sha256,
        fingerprint,
        stretch: applied_stretch(applied),
        plane: 0,
        level,
        width: region.width,
        height: region.height,
        channels,
        data,
        masks,
        pipeline: THUMBNAIL_PIPELINE,
        decoded_at: now()?,
    };
    // A source that changed after the read stores nothing; the next request
    // queues a decode of the bytes the catalog then records.
    if catalog.store_thumbnail(&thumbnail).await? {
        work.remember(thumbnail);
    }
    Ok(())
}

fn frame_thumbnail(stored: StoredThumbnail) -> FrameThumbnail {
    FrameThumbnail {
        asset_id: stored.asset_id,
        sha256: stored.sha256,
        fingerprint: stored.fingerprint,
        image: PreviewTile {
            plane: stored.plane,
            level: stored.level,
            x: 0,
            y: 0,
            width: stored.width,
            height: stored.height,
            applied_stretch: stored.stretch,
            channels: stored.channels,
            data: BASE64.encode(&stored.data),
            masks: stored.masks.map(|masks| BASE64.encode(masks)),
        },
        decoded_at: stored.decoded_at,
    }
}
