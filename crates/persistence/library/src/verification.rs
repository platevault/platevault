// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Byte verification of the catalog's assets: the lazy digest of one asset, and
//! the digests of a duplicate scan's candidates, each bound to the observation
//! it was taken from.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use platevault_model::{
    Availability, DigestEvidence, ExpectedAsset, LibraryError, LibraryErrorCode,
    ObservationFingerprint, ScanOperation,
};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{
    blocking, conflict, current_digest, fingerprint_matches, load_asset, load_location,
    load_operation, load_operation_row, measurements, now, record_progress, require_running,
    scoped, to_json, verify_roots, Catalog, Result, SourceProbe, SourceRoot,
};

impl Catalog {
    /// Hash one asset's current source and bind the digest to its observation.
    /// The digest becomes the asset's durable current digest only by a
    /// compare-and-set on the identity epoch read before hashing, so a later
    /// invalidation always wins; a source that differs from its observation
    /// invalidates the identity (PIX-FR-01).
    ///
    /// # Errors
    /// Source access errors; `IdentityConflict` when bytes changed since observation.
    pub async fn verify_digest<P>(&self, asset_id: Uuid, probe: P) -> Result<DigestEvidence>
    where
        P: SourceProbe,
    {
        let (expected, read_epoch) = {
            let mut conn = self.reader().await?;
            let asset = load_asset(&mut conn, asset_id).await?;
            let epoch = measurements::identity(&mut conn, asset_id).await?.epoch;
            let expected = ExpectedAsset {
                asset_id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint,
            };
            (expected, epoch)
        };
        let digests =
            match Box::pin(self.current_digests(std::slice::from_ref(&expected), probe)).await {
                Err(error) if error.code() == LibraryErrorCode::IdentityConflict => {
                    self.invalidate_content(asset_id).await?;
                    return Err(error);
                }
                digests => digests?,
            };
        write_txn!(self, |conn| {
            let asset = load_asset(conn, asset_id).await?;
            let (sha256, hashed) = digests
                .get(&asset_id)
                .cloned()
                .ok_or_else(|| LibraryError::NoByteProof(format!("asset {asset_id}")))?;
            if !fingerprint_matches(&asset.fingerprint, &hashed) {
                // A newer write of the row since the read was itself an
                // observation and already invalidated the identity.
                return Err(conflict(asset.id, asset.decision_revision));
            }
            // A bind only by compare-and-set on the read's own epoch. A lost
            // bind writes no digest; its disagreement, when there is one, is
            // committed before the conflict is returned.
            let bound = measurements::bind_identity(conn, asset_id, read_epoch, &sha256, true)
                .await?
                .is_some();
            if bound {
                sqlx::query("UPDATE assets SET last_verified_at = ?1 WHERE id = ?2")
                    .bind(now()?)
                    .bind(asset_id.to_string())
                    .execute(&mut *conn)
                    .await?;
                let mut fingerprint = asset.fingerprint.clone();
                fingerprint.content_sha256 = Some(sha256.clone());
                Ok(DigestEvidence { sha256, fingerprint })
            } else {
                Err(conflict(asset.id, asset.decision_revision))
            }
        })
    }

    pub(crate) async fn current_digests<P>(
        &self,
        expected: &[ExpectedAsset],
        probe: P,
    ) -> Result<HashMap<Uuid, (String, ObservationFingerprint)>>
    where
        P: SourceProbe,
    {
        let mut conn = self.reader().await?;
        let mut work = Vec::with_capacity(expected.len());
        for item in expected {
            let asset = load_asset(&mut conn, item.asset_id).await?;
            let location = load_location(&mut conn, asset.location_id).await?;
            let relative = asset.relative_path.relative_path()?;
            work.push((asset.id, SourceRoot::new(location)?, relative, asset.fingerprint));
        }
        drop(conn);
        blocking(move || {
            verify_roots(work.iter().map(|(_, root, _, _)| root), &probe)?;
            let digests = work
                .iter()
                .map(|(id, root, relative, fingerprint)| {
                    current_digest(root, relative, fingerprint, &probe)
                        .map(|sha256| (*id, (sha256, fingerprint.clone())))
                        .map_err(|error| scoped(error, root.source(relative), Some(*id)))
                })
                .collect::<Result<HashMap<_, _>>>()?;
            verify_roots(work.iter().map(|(_, root, _, _)| root), &probe)?;
            Ok(digests)
        })
        .await
    }

    /// Hash these duplicate candidates read-only and off the writer lock, stopping
    /// before the next file once `canceled` is set. Each digest is then bound to the
    /// exact observation it was taken from (CAS) and counted in the scan's progress,
    /// so completed work survives a later cancel or crash. A copy that cannot be
    /// read stays a candidate and keeps its totals provisional.
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn verify_duplicate_candidates<P: SourceProbe>(
        &self,
        operation_id: Uuid,
        assets: &[Uuid],
        probe: P,
        canceled: Arc<AtomicBool>,
    ) -> Result<ScanOperation> {
        let (_, hashed) = self.hash_unbound(assets, probe, canceled).await?;
        let status = write_txn!(self, |conn| {
            let op = load_operation_row(conn, operation_id).await?;
            require_running(&op)?;
            let bound = bind_digests(conn, &hashed).await?;
            let mut progress = op.progress.clone();
            progress.duplicates_verified += bound;
            record_progress(conn, op.id, &progress).await?;
            load_operation(conn, op.id).await?
        });
        Ok(status)
    }

    /// Hash those of `assets` that are still unhashed and Available, read-only
    /// and off the writer lock, stopping before the next file once `canceled`
    /// is set. Returns how many it set out to hash and the digests it took,
    /// each with the observation it was taken from.
    pub(crate) async fn hash_unbound<P: SourceProbe>(
        &self,
        assets: &[Uuid],
        probe: P,
        canceled: Arc<AtomicBool>,
    ) -> Result<(usize, Vec<(Uuid, String, ObservationFingerprint)>)> {
        let mut conn = self.reader().await?;
        let mut work = Vec::with_capacity(assets.len());
        for id in assets {
            let asset = load_asset(&mut conn, *id).await?;
            if asset.fingerprint.content_sha256.is_none()
                && asset.availability == Availability::Available
            {
                let root = SourceRoot::new(load_location(&mut conn, asset.location_id).await?)?;
                work.push((
                    asset.id,
                    root,
                    asset.relative_path.relative_path()?,
                    asset.fingerprint,
                ));
            }
        }
        drop(conn);
        let attempted = work.len();
        let hashed = blocking(move || {
            let mut hashed = Vec::with_capacity(work.len());
            for (id, root, relative, fingerprint) in work {
                if canceled.load(Ordering::Acquire) {
                    break;
                }
                if root.verify(&probe).is_err() {
                    continue;
                }
                if let Ok(sha256) = current_digest(&root, &relative, &fingerprint, &probe) {
                    hashed.push((id, sha256, fingerprint));
                }
            }
            Ok(hashed)
        })
        .await?;
        Ok((attempted, hashed))
    }
}

/// Bind each digest to the exact observation it was taken from (CAS): an asset
/// hashed or changed since is left alone. Returns how many were bound.
pub async fn bind_digests(
    conn: &mut SqliteConnection,
    hashed: &[(Uuid, String, ObservationFingerprint)],
) -> Result<u64> {
    let mut bound = 0_u64;
    let verified_at = now()?;
    for (id, sha256, observed) in hashed {
        let asset = load_asset(conn, *id).await?;
        if asset.fingerprint.content_sha256.is_none()
            && fingerprint_matches(&asset.fingerprint, observed)
        {
            let mut fingerprint = asset.fingerprint.clone();
            fingerprint.content_sha256 = Some(sha256.clone());
            sqlx::query("UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 WHERE id = ?3")
                .bind(to_json(&fingerprint)?)
                .bind(&verified_at)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            bound += 1;
        }
    }
    Ok(bound)
}
