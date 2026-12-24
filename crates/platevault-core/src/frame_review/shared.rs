// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Shared {
    /// The Running run's source probe, so a read made during the run, such as
    /// a preview, shares the probe of each root's volume and costs no more
    /// than one of its frames; a fresh probe when no run is Running.
    pub(super) async fn probe(&self) -> InventoryProbe {
        self.run
            .lock()
            .await
            .as_ref()
            .map_or_else(InventoryProbe::default, |active| active.probe.clone())
    }

    /// The catalog's frame records; each validity is derived by the one rule
    /// from the asset's durable identity (`persistence_library::validity`).
    pub(super) async fn records(
        &self,
        assets: &[Uuid],
    ) -> Result<Vec<FrameRecordBasis>, LibraryError> {
        self.catalog.frame_records(assets, &self.method).await
    }

    /// Opening Review on frames is an observation of them (PIX-AC-10): one
    /// durable write gives each its own new epoch with a hash owed
    /// (`Catalog::observe_for_review`), so it reads Verifying, across a
    /// restart too. A background task then hashes each owed frame's current
    /// bytes, one at a time (`Catalog::open_contained`, which binds the digest
    /// by a compare-and-set on the epoch its read began at, or invalidates on a
    /// changed source). A hash that lost to a newer open is not proof: the
    /// worker hashes again at the newest owed epoch. Any other failure leaves
    /// the hash owed for the next open. Listing frames observes nothing.
    pub(super) async fn mark_for_review(
        shared: &Arc<Self>,
        assets: &[Uuid],
    ) -> Result<(), LibraryError> {
        let owed = shared.catalog.observe_for_review(assets).await?;
        let fresh: Vec<Uuid> = {
            let mut hashing = lock(&shared.hashing);
            owed.into_iter().map(|(id, _)| id).filter(|id| hashing.insert(*id)).collect()
        };
        if fresh.is_empty() {
            return Ok(());
        }
        let shared = Arc::clone(shared);
        tokio::spawn(async move {
            for id in fresh {
                shared.service(id).await;
            }
        });
        Ok(())
    }

    /// Hash `id` until no hash is owed at its newest epoch, or a read fails.
    /// The frame leaves the worker set before its identity is read again, so an
    /// open that lands meanwhile either finds it gone and spawns its own worker,
    /// or its epoch is seen here and hashed (no open is stranded).
    pub(super) async fn service(&self, id: Uuid) {
        // shortcut: a frame rewritten faster than it hashes keeps losing; the
        // cap leaves it owed (Verifying) for the next open.
        for _ in 0..8 {
            if self.shutdown.load(Ordering::Acquire) {
                break;
            }
            let before = match self.catalog.content_identity(id).await {
                Ok(identity) if identity.pending => identity.epoch,
                _ => break,
            };
            self.rehash(id).await;
            lock(&self.hashing).remove(&id);
            // A newer open passed this hash (a lost compare-and-set reads as a
            // failure): its epoch is serviced here, so no open is stranded.
            match self.catalog.content_identity(id).await {
                Ok(identity) if identity.pending && identity.epoch != before => {
                    if !lock(&self.hashing).insert(id) {
                        return;
                    }
                }
                _ => return,
            }
        }
        lock(&self.hashing).remove(&id);
    }

    /// Hash one owed frame's current bytes for Review, as a verification: its
    /// digest binds by a compare-and-set on the epoch the hash began at and
    /// settles a rehash a scan owes too, or a changed source invalidates the
    /// identity. A failure leaves the hash owed.
    pub(super) async fn rehash(&self, id: Uuid) {
        let probe = self.probe().await;
        if let Err(error) = self.catalog.verify_digest(id, probe).await {
            tracing::debug!(%error, asset = %id, "review rehash left the hash owed");
        }
    }

    pub(super) async fn frame_states(
        &self,
        assets: &[Uuid],
    ) -> Result<Vec<FrameState>, LibraryError> {
        let records = self.records(assets).await?;
        let mut imported = self.imported(assets).await?;
        Ok(records
            .iter()
            .map(|basis| state_of(basis, imported.remove(&basis.asset.id).unwrap_or_default()))
            .collect())
    }

    pub(super) async fn imported(
        &self,
        assets: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<ImportedValue>>, LibraryError> {
        let mut grouped: HashMap<Uuid, Vec<ImportedValue>> = HashMap::new();
        for value in self.catalog.imported_values(assets).await? {
            grouped.entry(value.asset_id).or_default().push(value);
        }
        Ok(grouped)
    }

    pub(super) async fn record_basis(&self, asset: Uuid) -> Result<FrameRecordBasis, LibraryError> {
        self.records(&[asset])
            .await?
            .pop()
            .ok_or_else(|| LibraryError::NotFound(format!("asset {asset}")))
    }

    pub(super) async fn record_and_imports(
        &self,
        asset: Uuid,
    ) -> Result<(FrameRecordBasis, Vec<ImportedValue>), LibraryError> {
        let basis = self.record_basis(asset).await?;
        let imported = self.catalog.imported_values(&[asset]).await?;
        Ok((basis, imported))
    }

    pub(super) fn publish(
        &self,
        run: &MeasurementRun,
        asset_id: Option<Uuid>,
        frame_state: Option<FrameState>,
    ) {
        // No subscriber is not an error: polling is the durable truth.
        let _ = self.progress.send(MeasurementProgress {
            operation_id: run.operation_id,
            revision: run.revision,
            state: run.state,
            counters: run.counters,
            asset_id,
            frame_state,
        });
    }

    pub(super) fn stopping(&self) -> bool {
        self.abort.load(Ordering::Acquire)
    }

    /// The next queued frame with its dequeue sequence. A worker without one
    /// leaves; the last one settles the run.
    pub(super) async fn next_frame(&self, run: Uuid) -> Option<(Queued, u64)> {
        let mut guard = self.run.lock().await;
        let active = guard.as_mut().filter(|active| active.id == run)?;
        if self.shutdown.load(Ordering::Acquire) {
            return None;
        }
        if active.end.is_none() {
            if let Some(queued) = active.pending.pop_front() {
                active.dequeued += 1;
                return Some((queued, active.dequeued));
            }
        }
        active.workers -= 1;
        if active.workers > 0 {
            return None;
        }
        let state = active.end.unwrap_or(RunState::Completed);
        let finished = match self.catalog.finish_measurement_run(run, state).await {
            Err(_) if state != RunState::Failed => {
                self.catalog.finish_measurement_run(run, RunState::Failed).await
            }
            finished => finished,
        };
        *guard = None;
        drop(guard);
        // A run whose finish could not be written stays Running in the
        // catalog until the next open marks it Interrupted.
        if let Ok(finished) = finished {
            self.publish(&finished, None, None);
        }
        None
    }

    /// Measure one frame and settle it with its record, or with an issue for
    /// a source that could not be read. Abandons the frame without a write
    /// once the run is stopping.
    pub(super) async fn settle(
        self: &Arc<Self>,
        run: Uuid,
        queued: Queued,
        sequence: u64,
        probe: InventoryProbe,
    ) -> Result<(), LibraryError> {
        let measured = self.measure(queued, probe).await;
        if self.stopping() {
            return Ok(());
        }
        let settled = match measured {
            Ok((basis, outcome, epoch)) => {
                let record = MeasurementRecord {
                    id: Uuid::new_v4(),
                    asset_id: queued.asset,
                    run_id: run,
                    method: self.method.clone(),
                    dequeue_sequence: sequence,
                    basis,
                    outcome,
                    measured_at: now()?,
                };
                self.catalog.record_measurement_read(run, &record, epoch).await?
            }
            Err(error) => {
                let code = error.code();
                tracing::warn!(%error, error_code = code.as_str(), asset = %queued.asset, "frame measurement settled with an issue");
                let issue = RunIssue {
                    asset_id: queued.asset,
                    kind: code,
                    parameters: MeasurementFailureParameters::default(),
                };
                self.catalog.record_run_issue(run, &issue).await?
            }
        };
        let state =
            self.frame_states(&[queued.asset]).await.ok().and_then(|mut states| states.pop());
        self.publish(&settled, Some(queued.asset), state);
        Ok(())
    }

    /// Decode through a contained read and measure, holding the frame's
    /// share of the decode budget from its header to the end of the
    /// measurement. An unsupported or malformed encoding is the method's
    /// failed outcome for these bytes.
    pub(super) async fn measure(
        self: &Arc<Self>,
        queued: Queued,
        probe: InventoryProbe,
    ) -> Result<(InputBasis, MeasurementOutcome, i64), LibraryError> {
        let shared = Arc::clone(self);
        let runtime = Handle::current();
        let read = self
            .catalog
            .open_contained(queued.asset, probe, move |reader| {
                let Some(container) = queued.container else {
                    return Ok(Err(PixelError::Unsupported(
                        "an image format other than FITS or XISF".into(),
                    )));
                };
                let admit = |footprint| admit(&shared.budget, &runtime, footprint);
                match px::decode::decode_admitted(container, reader, &shared.abort, admit) {
                    Ok(admitted) => Ok(Ok(admitted)),
                    Err(error @ (PixelError::Unsupported(_) | PixelError::Malformed(_))) => {
                        Ok(Err(error))
                    }
                    Err(error) => Err(pixel_error(error)),
                }
            })
            .await?;
        // The identity epoch the read began at: its digest binds only while
        // no later observation bumped it.
        let epoch = read.epoch;
        let container = format_of(queued.container);
        let (image, budget) = match read.value {
            Ok(admitted) => admitted,
            Err(error) => {
                let basis = InputBasis { fingerprint: read.fingerprint, container, decoded: None };
                return Ok((basis, failed_outcome(&error), epoch));
            }
        };
        let decoded = decoded_basis(&image)?;
        let basis = InputBasis { fingerprint: read.fingerprint, container, decoded: Some(decoded) };
        let shared = Arc::clone(self);
        let measurement = blocking(move || {
            let measurement = measure::measure(&image, &shared.abort).map_err(pixel_error);
            drop(image);
            drop(budget);
            measurement
        })
        .await?;
        Ok((basis, outcome(measurement, &self.method), epoch))
    }

    /// Mark the run Failed after a catalog write failed and stop its workers.
    pub(super) async fn fail(&self, run: Uuid) {
        let mut guard = self.run.lock().await;
        if let Some(active) = guard.as_mut().filter(|active| active.id == run) {
            active.end = Some(RunState::Failed);
        }
        drop(guard);
        self.abort.store(true, Ordering::Release);
    }
}
