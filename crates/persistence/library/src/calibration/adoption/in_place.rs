// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! In-place adoption (CAL-FR-06; astro_plan-8zmy6): a detected master that
//! already lies inside an active, online Calibration location is registered
//! where it lies. Nothing is copied or moved, so the confirmation that guards
//! a file effect has nothing to guard. A master anywhere else stays a
//! candidate and keeps its reviewed Add to calibration library.

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Register every detected master that lies inside an active, online
    /// Calibration location, in place, and return the registered master ids.
    /// A candidate that cannot be registered now (the file changed, the
    /// location is offline, the camera is in conflict) stays a candidate for
    /// its reviewed Add; its refusal is not an error of this call.
    ///
    /// shortcut: a refused candidate is hashed again on each pass; cache the
    /// refusal per fingerprint when a library holds thousands of them.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read or written.
    pub async fn adopt_masters_in_place<R, P>(&self, rules: &R, probe: P) -> Result<Vec<Uuid>>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe + Clone,
    {
        contained_write::require_supported()?;
        let listed = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let listed =
                Box::pin(inventory::list_inputs(&mut snapshot, rules, &self.master_checks()))
                    .await?;
            snapshot.rollback().await?;
            listed
        };
        let mut adopted = Vec::new();
        for listed in listed {
            let CandidateRef::Candidate { asset_id } = listed.summary.input else { continue };
            match self.adopt_in_place(asset_id, &listed.summary, probe.clone()).await {
                Ok(Some(id)) => adopted.push(id),
                Err(error @ LibraryError::PersistenceFailure(_)) => return Err(error),
                // Not registrable now: it stays a candidate for its reviewed Add.
                Ok(None) | Err(_) => {}
            }
        }
        Ok(adopted)
    }

    async fn adopt_in_place<P: SourceProbe>(
        &self,
        asset_id: Uuid,
        summary: &crate::CalibrationInputSummary,
        probe: P,
    ) -> Result<Option<Uuid>> {
        let (asset, location) = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let ids = std::collections::BTreeSet::from([asset_id]);
            let asset = crate::capture_view::load_assets(&mut snapshot, &ids).await?.pop();
            let location = match &asset {
                Some(asset) => Some(load_location(&mut snapshot, asset.location_id).await?),
                None => None,
            };
            snapshot.rollback().await?;
            let (Some(asset), Some(location)) = (asset, location) else { return Ok(None) };
            (asset, location)
        };
        // Only a master that lies in Calibration is adopted here.
        if require_destination(&location).is_err() || asset.availability != Availability::Available
        {
            return Ok(None);
        }
        let Some(origin) = summary.origin.clone() else { return Ok(None) };
        let classification = Classification { kind: summary.kind, master: summary.master.clone() };
        let root = SourceRoot::new(location.clone())?;
        let relative = asset.relative_path.relative_path()?;
        let reviewed = asset.fingerprint.clone();
        let sha256 = blocking(move || {
            verify_online(&root, &probe)?;
            current_digest(&root, &relative, &reviewed, &probe)
        })
        .await?;
        let mut fingerprint = asset.fingerprint.clone();
        fingerprint.content_sha256 = Some(sha256.clone());
        let at = now()?;
        let source = ReviewedSource {
            asset_id: Some(asset.id),
            location_id: Some(asset.location_id),
            offer: None,
            import: None,
            relative_path: asset.relative_path.clone(),
            fingerprint: fingerprint.clone(),
            sha256,
        };
        let destination = AdoptionDestination {
            location_id: asset.location_id,
            relative_path: asset.relative_path.clone(),
        };
        let review = AdoptionReview {
            id: Uuid::new_v4(),
            revision: 1,
            state: ReviewState::Adopted,
            source: source.clone(),
            classification: classification.clone(),
            observed: asset.observed.clone(),
            origin: origin.clone(),
            destination: destination.clone(),
            created_at: at.clone(),
        };
        let master = AdoptedMaster {
            id: Uuid::new_v4(),
            revision: 1,
            kind: classification.kind,
            location_id: asset.location_id,
            relative_path: asset.relative_path.clone(),
            fingerprint,
            classification,
            observed: asset.observed.clone(),
            provenance: MasterProvenance {
                review_id: review.id,
                source,
                origin,
                adopted_at: at,
                tool_output: None,
            },
            asset_id: Some(asset.id),
            hidden: false,
            version_of: None,
        };
        let expected = platevault_model::ExpectedAsset {
            asset_id: asset.id,
            decision_revision: asset.decision_revision,
            fingerprint: asset.fingerprint.clone(),
        };
        let id = master.id;
        write_txn!(self, |conn| {
            check_expected_assets(conn, std::slice::from_ref(&expected)).await?;
            require_unadopted(conn, asset.id, &asset.relative_path).await?;
            require_destination(&load_location(conn, destination.location_id).await?)?;
            require_unregistered(conn, &destination).await?;
            insert_review(conn, &review).await?;
            let camera = camera::prove(conn, &review.source).await?;
            insert_master(conn, &review, &master, Some(asset.id), camera).await?;
            super::super::master_adopted(conn, &review.source.sha256).await?;
            insert_settled_operation(conn, &review, &master).await?;
        });
        Ok(Some(id))
    }
}

/// The adoption is listed like a confirmed one, settled at once: nothing was
/// installed, so it names no installed copy.
async fn insert_settled_operation(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    master: &AdoptedMaster,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO adoption_operations \
         (id, review_id, state, phase, started_at, finished_at, master_id) \
         VALUES (?1, ?2, 'completed', 'registered', ?3, ?3, ?4)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(review.id.to_string())
    .bind(&master.provenance.adopted_at)
    .bind(master.id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}
