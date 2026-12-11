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
    ThumbnailState,
};

/// Thumbnails decoded at once; each holds one decoded frame in memory.
const THUMBNAIL_DECODES: usize = 2;

/// Renders kept in memory beside the catalog's one row per asset and digest.
/// shortcut: at most 128 KiB each, so 32 MiB at most; dropped oldest first and
/// on restart. Upgrade to a stretch column if returning to an earlier stretch
/// after a restart or across a large grid must not decode again.
const KEPT_RENDERS: usize = 256;

/// Background thumbnail decodes and the failures they left.
pub(super) struct ThumbnailWork {
    decodes: Arc<Semaphore>,
    jobs: StdMutex<Jobs>,
    /// Renders of an asset's current bytes under other stretches than the
    /// catalog row, oldest first: switching back to a stretch reads no source.
    renders: StdMutex<VecDeque<StoredThumbnail>>,
    /// Set when frame review is dropped; decoding stops at its next checkpoint.
    stopped: AtomicBool,
}

#[derive(Default)]
struct Jobs {
    in_flight: HashSet<Uuid>,
    /// The last failed decode per asset, kept while the asset's recorded
    /// observation is the one it failed under.
    failed: HashMap<Uuid, Failure>,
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
            renders: StdMutex::default(),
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

    fn renders(&self) -> MutexGuard<'_, VecDeque<StoredThumbnail>> {
        self.renders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The render of the asset's current bytes under exactly `stretch`: the
    /// catalog row, or a kept render of the same bytes and observation.
    fn cached(&self, row: Option<StoredThumbnail>, stretch: Stretch) -> Option<StoredThumbnail> {
        let row = row?;
        if row.stretch.shows(&stretch) {
            return Some(row);
        }
        self.renders()
            .iter()
            .find(|kept| same_bytes(kept, &row) && kept.stretch.shows(&stretch))
            .cloned()
    }

    /// Keep a render of current bytes; it replaces the asset's render under
    /// the same stretch and drops the asset's renders of other bytes.
    fn keep(&self, thumbnail: StoredThumbnail) {
        let mut renders = self.renders();
        let stretch = thumbnail.stretch.requested();
        renders.retain(|kept| {
            kept.asset_id != thumbnail.asset_id
                || (same_bytes(kept, &thumbnail) && !kept.stretch.shows(&stretch))
        });
        renders.push_back(thumbnail);
        while renders.len() > KEPT_RENDERS {
            renders.pop_front();
        }
    }

    /// The entry for one asset; queues a decode when none is current under
    /// `stretch`. A source that cannot be read serves only a render under
    /// exactly `stretch`, and is Unavailable otherwise.
    fn entry(
        &self,
        basis: ThumbnailBasis,
        stretch: Stretch,
        queue: &mut Vec<Decode>,
    ) -> ThumbnailEntry {
        let ThumbnailBasis { asset, thumbnail } = basis;
        let rendered = self.cached(thumbnail, stretch);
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
    /// frame's current observation and recorded digest under that stretch,
    /// or rendered for those bytes under it earlier in this session, reads
    /// Ready without reading the source. A frame whose bytes changed under a
    /// new observation or a new recorded digest, or one not yet rendered under
    /// the stretch, decodes again; its cached row takes the new render. Other frames
    /// read Pending while they decode in the background; the next request
    /// reads them Ready, or Unreadable with the failure until the frame's
    /// observation changes. Retired and Trashed frames, and unavailable copies
    /// without a render under the stretch, read Unavailable. No measurement run starts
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
    let current = bases.into_iter().next().and_then(|basis| basis.thumbnail);
    if work.cached(current.clone(), stretch).is_some() {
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
        display::render_thumbnail(plane, &statistics, &pixel_stretch(stretch)).map_err(pixel_error)
    })
    .await?;
    let thumbnail = StoredThumbnail {
        asset_id: decode.asset_id,
        sha256,
        fingerprint,
        stretch: applied_stretch(tile.applied),
        plane: 0,
        level: tile.level,
        width: tile.region.width,
        height: tile.region.height,
        gray: tile.gray,
        mask: tile.mask,
        decoded_at: now()?,
    };
    // A source that changed after the read stores nothing; the next request
    // queues a decode of the bytes the catalog then records. The catalog keeps
    // one row per digest, so the render it replaces stays in memory.
    if catalog.store_thumbnail(&thumbnail).await? {
        if let Some(replaced) = current {
            work.keep(replaced);
        }
        work.keep(thumbnail);
    }
    Ok(())
}

/// Two renders of the same bytes read under the same observation.
fn same_bytes(a: &StoredThumbnail, b: &StoredThumbnail) -> bool {
    a.asset_id == b.asset_id && a.sha256 == b.sha256 && a.fingerprint == b.fingerprint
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
            gray: BASE64.encode(&stored.gray),
            mask: stored.mask.map(|mask| BASE64.encode(mask)),
        },
        decoded_at: stored.decoded_at,
    }
}
