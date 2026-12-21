// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Remap review and apply helpers: assessing a proposed root, proving every
//! asset byte for byte, and rebinding rows to the new root.

use super::{
    blocking, conflict, current_digest, current_session_of, db_revision, db_size,
    fingerprint_matches, from_json, from_text, hash_contained, issues, kind_text,
    load_associations, load_location, location_assets, now, parse_uuid, path_from_key, path_key,
    recheck_overlap, require_absolute, require_active, require_revision, require_root_identity,
    require_unchanged_contained, revision, same_volume, scoped, search_again, settings_audit,
    to_json, to_text, Asset, Availability, BTreeMap, BTreeSet, Catalog, DigestEvidence,
    FileIdentity, HashMap, LibraryError, Location, NativePath, ObservationFingerprint, Path,
    RemapBlock, RemapBlockReason, RemapItem, RemapReview, Result, Revision, Row, SourceProbe,
    SourceRoot, SqliteConnection, Uuid, VolumeKind,
};

pub fn block(asset_id: Uuid, reason: RemapBlockReason, message: String) -> RemapBlock {
    RemapBlock { asset_id: Some(asset_id), reason, message }
}

/// Registered original root and the proposed candidate root of a remap.
pub struct RemapRoots {
    pub original: SourceRoot,
    pub candidate: SourceRoot,
}

impl RemapRoots {
    pub fn new(
        location: &Location,
        proposed_root: &NativePath,
        proposed_identity: &FileIdentity,
    ) -> Result<Self> {
        let candidate = Location {
            path: proposed_root.clone(),
            identity: proposed_identity.clone(),
            ..location.clone()
        };
        Ok(Self {
            original: SourceRoot::new(location.clone())?,
            candidate: SourceRoot::new(candidate)?,
        })
    }
}

fn root_block(error: &LibraryError) -> RemapBlock {
    RemapBlock {
        asset_id: None,
        reason: RemapBlockReason::IdentityConflict,
        message: error.to_string(),
    }
}

pub fn assess_remap<P: SourceProbe>(
    roots: &RemapRoots,
    assets: &[Asset],
    probe: &P,
) -> (Vec<RemapItem>, Vec<RemapBlock>) {
    if let Err(error) = roots.candidate.verify(probe) {
        return (Vec::new(), vec![root_block(&error)]);
    }
    let online = roots.original.verify(probe).is_ok();
    let mut items = Vec::new();
    let mut blocked = Vec::new();
    for asset in assets {
        match assess_asset(roots, online, asset, probe) {
            Ok(item) => items.push(item),
            Err(refusal) => blocked.push(refusal),
        }
    }
    if let Err(error) = roots.candidate.verify(probe) {
        blocked.push(root_block(&error));
    }
    (items, blocked)
}

pub fn assess_asset<P: SourceProbe>(
    roots: &RemapRoots,
    online: bool,
    asset: &Asset,
    probe: &P,
) -> Result<RemapItem, RemapBlock> {
    let relative = asset
        .relative_path
        .relative_path()
        .map_err(|error| block(asset.id, RemapBlockReason::IdentityConflict, error.to_string()))?;
    let original_digest = original_digest(&roots.original, online, &relative, asset, probe)?;
    let candidate = &roots.candidate;
    let mismatch = |message: String| block(asset.id, RemapBlockReason::Mismatch, message);
    let mut candidate_fingerprint = probe
        .fingerprint(&candidate.path.join(&relative))
        .map_err(|error| mismatch(format!("candidate unavailable: {error}")))?;
    if !same_volume(&candidate_fingerprint.identity.volume, &candidate.location.identity.volume) {
        return Err(block(
            asset.id,
            RemapBlockReason::IdentityConflict,
            "candidate is not on the proposed volume".into(),
        ));
    }
    let candidate_sha256 = hash_contained(
        candidate,
        &relative,
        candidate_fingerprint.size_bytes,
        candidate_fingerprint.modified_ns,
    )
    .map_err(|error| mismatch(format!("candidate could not be hashed: {error}")))?;
    if candidate_sha256 != original_digest.sha256 {
        return Err(mismatch("candidate bytes differ from the original".into()));
    }
    candidate_fingerprint.content_sha256 = Some(candidate_sha256.clone());
    Ok(RemapItem {
        asset_id: asset.id,
        original_digest,
        candidate_path: asset.relative_path.clone(),
        candidate_fingerprint,
        candidate_sha256,
    })
}

/// Rehash a readable original; an unavailable one needs a fingerprint-bound digest.
pub fn original_digest<P: SourceProbe>(
    root: &SourceRoot,
    online: bool,
    relative: &Path,
    asset: &Asset,
    probe: &P,
) -> Result<DigestEvidence, RemapBlock> {
    if !online || probe.fingerprint(&root.path.join(relative)).is_err() {
        return asset
            .fingerprint
            .content_sha256
            .clone()
            .map(|sha256| DigestEvidence { sha256, fingerprint: asset.fingerprint.clone() })
            .ok_or_else(|| {
                block(
                    asset.id,
                    RemapBlockReason::NoByteProof,
                    "original is unavailable and has no fingerprint-bound digest".into(),
                )
            });
    }
    let sha256 = current_digest(root, relative, &asset.fingerprint, probe)
        .map_err(|error| block(asset.id, RemapBlockReason::Drift, error.to_string()))?;
    let mut fingerprint = asset.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha256.clone());
    Ok(DigestEvidence { sha256, fingerprint })
}

pub fn verify_remap<P: SourceProbe>(
    roots: &RemapRoots,
    items: &[RemapItem],
    assets: &[Asset],
    probe: &P,
) -> Result<()> {
    roots.candidate.verify(probe)?;
    let online = roots.original.verify(probe).is_ok();
    let by_id: HashMap<Uuid, &Asset> = assets.iter().map(|asset| (asset.id, asset)).collect();
    for item in items {
        let asset = by_id
            .get(&item.asset_id)
            .ok_or_else(|| LibraryError::NotFound(format!("asset {}", item.asset_id)))?;
        let relative = asset.relative_path.relative_path()?;
        let original = original_digest(&roots.original, online, &relative, asset, probe)
            .map_err(|refusal| remap_refusal(&refusal))?;
        if original.sha256 != item.original_digest.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict("original bytes changed since review".into()),
                asset.relative_path.clone(),
                Some(asset.id),
            ));
        }
        let candidate = &roots.candidate;
        let current = probe.fingerprint(&candidate.path.join(&relative))?;
        if !fingerprint_matches(&item.candidate_fingerprint, &current)
            || hash_contained(candidate, &relative, current.size_bytes, current.modified_ns)?
                != item.candidate_sha256
        {
            return Err(scoped(
                LibraryError::IdentityConflict("candidate changed since review".into()),
                item.candidate_path.clone(),
                Some(asset.id),
            ));
        }
    }
    roots.candidate.verify(probe)
}

fn remap_refusal(refusal: &RemapBlock) -> LibraryError {
    match refusal.reason {
        RemapBlockReason::NoByteProof => LibraryError::NoByteProof(refusal.message.clone()),
        _ => LibraryError::IdentityConflict(refusal.message.clone()),
    }
}

pub fn blocked_error(review: &RemapReview) -> LibraryError {
    let messages: Vec<&str> = review.blocked.iter().map(|item| item.message.as_str()).collect();
    let message = format!("remap review {} is blocked: {}", review.id, messages.join("; "));
    if review.blocked.iter().any(|item| item.reason == RemapBlockReason::NoByteProof) {
        LibraryError::NoByteProof(message)
    } else {
        LibraryError::IdentityConflict(message)
    }
}

pub fn require_reviewed(state: &str) -> Result<()> {
    if state == "reviewed" {
        Ok(())
    } else {
        Err(LibraryError::InvalidInput("remap review was already applied".into()))
    }
}

pub fn require_same_assets(review: &RemapReview, assets: &[Asset]) -> Result<()> {
    let reviewed: BTreeMap<Uuid, &RemapItem> =
        review.items.iter().map(|item| (item.asset_id, item)).collect();
    let unchanged = reviewed.len() == assets.len()
        && assets.iter().all(|asset| {
            reviewed.get(&asset.id).is_some_and(|item| {
                fingerprint_matches(&asset.fingerprint, &item.original_digest.fingerprint)
            })
        });
    if unchanged {
        Ok(())
    } else {
        Err(conflict(review.location_id, review.expected_revision))
    }
}

pub async fn insert_review(conn: &mut SqliteConnection, review: &RemapReview) -> Result<()> {
    sqlx::query(
        "INSERT INTO remap_reviews (id, location_id, expected_revision, proposed_root, \
         proposed_identity, proposed_volume_kind, items, blocked, state, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'reviewed', ?9)",
    )
    .bind(review.id.to_string())
    .bind(review.location_id.to_string())
    .bind(db_revision(review.expected_revision)?)
    .bind(path_key(&review.proposed_root))
    .bind(to_json(&review.proposed_identity)?)
    .bind(to_text(&review.proposed_volume_kind)?)
    .bind(to_json(&review.items)?)
    .bind(to_json(&review.blocked)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn load_review(conn: &mut SqliteConnection, id: Uuid) -> Result<(RemapReview, String)> {
    let row = sqlx::query("SELECT * FROM remap_reviews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("remap review {id}")))?;
    let review = RemapReview {
        id,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        expected_revision: revision(row.try_get("expected_revision")?)?,
        proposed_root: path_from_key(&row.try_get::<Vec<u8>, _>("proposed_root")?)?,
        proposed_identity: from_json(&row.try_get::<String, _>("proposed_identity")?)?,
        proposed_volume_kind: from_text(&row.try_get::<String, _>("proposed_volume_kind")?)?,
        items: from_json(&row.try_get::<String, _>("items")?)?,
        blocked: from_json(&row.try_get::<String, _>("blocked")?)?,
    };
    Ok((review, row.try_get("state")?))
}

pub async fn apply_remap_rows(
    conn: &mut SqliteConnection,
    review: &RemapReview,
    assets: &[Asset],
    new_root: &SourceRoot,
) -> Result<()> {
    let by_id: HashMap<Uuid, &Asset> = assets.iter().map(|asset| (asset.id, asset)).collect();
    for item in &review.items {
        let relative = item.candidate_path.relative_path()?;
        require_unchanged_contained(new_root, &relative, &item.candidate_fingerprint)?;
    }
    issues::end_availability_issue(conn, review.location_id, Availability::Available).await?;
    sqlx::query(
        "UPDATE locations SET path_key = ?1, identity = ?2, volume_filesystem = ?3, \
         volume_stable_id = ?4, volume_kind = ?5, availability = 'available', \
         unavailable_reason = NULL, unavailable_at = NULL, \
         decision_revision = decision_revision + 1 WHERE id = ?6",
    )
    .bind(path_key(&review.proposed_root))
    .bind(to_json(&review.proposed_identity)?)
    .bind(review.proposed_identity.volume.filesystem.as_str())
    .bind(review.proposed_identity.volume.stable_id.as_deref())
    .bind(to_text(&review.proposed_volume_kind)?)
    .bind(review.location_id.to_string())
    .execute(&mut *conn)
    .await?;
    let mut rebound = HashMap::new();
    // Every asset was rehashed against its reviewed digest just before this commit.
    let verified_at = now()?;
    for item in &review.items {
        let asset = by_id
            .get(&item.asset_id)
            .ok_or_else(|| LibraryError::NotFound(format!("asset {}", item.asset_id)))?;
        let fingerprint = item.candidate_fingerprint.clone();
        let basis = asset.quality_basis.as_ref().map(|basis| {
            if basis.equivalent(&item.original_digest.fingerprint)
                || basis.equivalent(&asset.fingerprint)
            {
                fingerprint.clone()
            } else {
                basis.clone()
            }
        });
        sqlx::query(
            "UPDATE assets SET fingerprint = ?1, size_bytes = ?2, modified_ns = ?3, \
             availability = 'available', quality_basis = ?4, last_verified_at = ?5 WHERE id = ?6",
        )
        .bind(to_json(&fingerprint)?)
        .bind(db_size(fingerprint.size_bytes)?)
        .bind(fingerprint.modified_ns.to_string())
        .bind(basis.as_ref().map(to_json).transpose()?)
        .bind(&verified_at)
        .bind(asset.id.to_string())
        .execute(&mut *conn)
        .await?;
        rebound.insert(asset.id, (asset.fingerprint.clone(), fingerprint));
    }
    rebind_association_bases(conn, &rebound).await?;
    sqlx::query("UPDATE remap_reviews SET state = 'applied', applied_at = ?1 WHERE id = ?2")
        .bind(now()?)
        .bind(review.id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn rebind_association_bases(
    conn: &mut SqliteConnection,
    rebound: &HashMap<Uuid, (ObservationFingerprint, ObservationFingerprint)>,
) -> Result<()> {
    let ids: BTreeSet<Uuid> = rebound.keys().copied().collect();
    let sessions: BTreeSet<Uuid> = current_session_of(conn, &ids).await?.into_values().collect();
    for session in sessions {
        for mut association in load_associations(conn, session).await? {
            let mut touched = false;
            for (asset, basis) in &mut association.observation_basis {
                if let Some((old, new)) = rebound.get(asset) {
                    if fingerprint_matches(old, basis) {
                        *basis = new.clone();
                        touched = true;
                    }
                }
            }
            if touched {
                sqlx::query(
                    "UPDATE associations SET observation_basis = ?1 WHERE session_id = ?2 AND kind = ?3",
                )
                .bind(to_json(&association.observation_basis)?)
                .bind(session.to_string())
                .bind(kind_text(association.kind))
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(())
}

impl Catalog {
    /// Durably review moving a location to another verified copy. Writes no images.
    ///
    /// Readable originals and candidates are hashed; an offline original uses its
    /// fingerprint-bound digest or is blocked with `NoByteProof`.
    ///
    /// # Errors
    /// `Conflict` for a stale location revision; `InvalidInput` for a relative root
    /// or a retired location.
    pub async fn review_remap<P>(
        &self,
        location_id: Uuid,
        expected_revision: Revision,
        proposed_root: &NativePath,
        proposed_identity: &FileIdentity,
        proposed_volume_kind: VolumeKind,
        probe: P,
    ) -> Result<RemapReview>
    where
        P: SourceProbe,
    {
        require_absolute(proposed_root)?;
        let (location, assets) = {
            let mut conn = self.reader().await?;
            let location = load_location(&mut conn, location_id).await?;
            require_active(&location, "remapped")?;
            require_revision(location_id, location.decision_revision, expected_revision)?;
            let assets = location_assets(&mut conn, location_id).await?;
            (location, assets)
        };
        let mut blocked = self.remap_root_blocks(&location, proposed_root, proposed_identity).await;
        let roots = RemapRoots::new(&location, proposed_root, proposed_identity)?;
        let (items, asset_blocks) =
            blocking(move || Ok(assess_remap(&roots, &assets, &probe))).await?;
        blocked.extend(asset_blocks);
        let review = RemapReview {
            id: Uuid::new_v4(),
            location_id,
            expected_revision,
            proposed_root: proposed_root.clone(),
            proposed_identity: proposed_identity.clone(),
            proposed_volume_kind,
            items,
            blocked,
        };
        write_txn!(self, |conn| insert_review(conn, &review).await?);
        Ok(review)
    }

    /// # Errors
    /// `NotFound` for an unknown review.
    pub async fn remap_review(&self, id: Uuid) -> Result<RemapReview> {
        let mut conn = self.reader().await?;
        Ok(load_review(&mut conn, id).await?.0)
    }

    /// Apply a clean review atomically: every asset is rehashed and revalidated, then
    /// the root and all fingerprints change together. Any refusal changes nothing.
    ///
    /// # Errors
    /// `NoByteProof`/`IdentityConflict` for blocked or drifted items; `Conflict` for a
    /// stale revision or changed asset set; `InvalidInput` for an applied review or a
    /// retired location.
    pub async fn apply_remap<P>(
        &self,
        review_id: Uuid,
        expected_revision: Revision,
        probe: P,
    ) -> Result<Location>
    where
        P: SourceProbe,
    {
        let (review, location, assets) = {
            let mut conn = self.reader().await?;
            let (review, state) = load_review(&mut conn, review_id).await?;
            require_reviewed(&state)?;
            let location = load_location(&mut conn, review.location_id).await?;
            require_active(&location, "remapped")?;
            let assets = location_assets(&mut conn, review.location_id).await?;
            (review, location, assets)
        };
        if !review.blocked.is_empty() {
            return Err(blocked_error(&review));
        }
        require_revision(location.id, review.expected_revision, expected_revision)?;
        require_revision(location.id, location.decision_revision, expected_revision)?;
        require_same_assets(&review, &assets)?;
        let roots = RemapRoots::new(&location, &review.proposed_root, &review.proposed_identity)?;
        let checked = review.items.clone();
        blocking(move || verify_remap(&roots, &checked, &assets, &probe)).await?;
        let new_root =
            RemapRoots::new(&location, &review.proposed_root, &review.proposed_identity)?.candidate;
        let mut attempt = 1;
        loop {
            let searched = self
                .search_stale_roots(
                    Some(location.id),
                    &review.proposed_root,
                    &review.proposed_identity,
                )
                .await?;
            let applied = audited_write!(
                self,
                &settings_audit::LOCATIONS,
                settings_audit::locations_snapshot,
                |conn| {
                    let current = load_location(conn, location.id).await?;
                    require_active(&current, "remapped")?;
                    require_revision(current.id, current.decision_revision, expected_revision)?;
                    require_reviewed(&load_review(conn, review_id).await?.1)?;
                    let assets = location_assets(conn, location.id).await?;
                    require_same_assets(&review, &assets)?;
                    if let Some(stale) = recheck_overlap(
                        conn,
                        Some(location.id),
                        &review.proposed_root,
                        &review.proposed_identity,
                        &searched,
                    )
                    .await?
                    {
                        Err(stale)
                    } else {
                        apply_remap_rows(conn, &review, &assets, &new_root).await?;
                        Ok(load_location(conn, location.id).await?)
                    }
                }
            );
            match applied {
                Ok(location) => return Ok(location),
                Err(stale) => search_again(&mut attempt, &stale)?,
            }
        }
    }

    /// Blocks on the proposed root itself: an unqualified identity, or overlap with
    /// another registered root, stale roots searched for off the writer lock.
    async fn remap_root_blocks(
        &self,
        location: &Location,
        proposed_root: &NativePath,
        proposed_identity: &FileIdentity,
    ) -> Vec<RemapBlock> {
        let (reason, error) = if let Err(error) = require_root_identity(proposed_identity) {
            (RemapBlockReason::IdentityConflict, error)
        } else if let Err(error) =
            self.search_stale_roots(Some(location.id), proposed_root, proposed_identity).await
        {
            (RemapBlockReason::Collision, error)
        } else {
            return Vec::new();
        };
        vec![RemapBlock { asset_id: None, reason, message: error.to_string() }]
    }
}
