// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Durably review adopting one detected master into a Calibration location.
    ///
    /// The source is hashed off the writer lock against its expected
    /// observation; the destination folder must be a chain of real directories
    /// in an Active, online Calibration location with nothing at the target
    /// path. No file is written and no library row changes.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid destination path, a source that is not a
    /// listed master candidate (a raw frame, an adopted source or a Retired
    /// copy), or a destination that is not a Calibration location; `Conflict`
    /// for a stale source; `NotFound` for a missing folder; `SourceUnavailable`
    /// for an offline location; `IdentityConflict` scoped to an existing
    /// destination entry or a source that changed.
    #[allow(clippy::too_many_lines)]
    pub async fn review_adoption<R, P>(
        &self,
        source: &AdoptionSource,
        destination: &AdoptionDestination,
        rules: &R,
        probe: P,
    ) -> Result<AdoptionReview>
    where
        R: CalibrationRules + ?Sized,
        P: SourceProbe,
    {
        contained_write::require_supported()?;
        let relative = destination.validate()?;
        let (asset_id, expected) = match source {
            AdoptionSource::Asset { asset_id, expected } => (asset_id, expected),
            AdoptionSource::Offer { offer_id, .. } => {
                return Err(LibraryError::InvalidInput(format!(
                    "offer {offer_id} is a Processing offer, not an asset; review it with \
                     review_offer_adoption"
                )));
            }
        };
        if expected.asset_id != *asset_id {
            return Err(LibraryError::InvalidInput(format!(
                "expected names another asset than source {asset_id}"
            )));
        }
        let (asset, listed, source_location, target, leftovers) = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let asset = check_expected_assets(&mut snapshot, std::slice::from_ref(expected))
                .await?
                .remove(0);
            require_unadopted(&mut snapshot, asset.id, &asset.relative_path).await?;
            let listed =
                Box::pin(inventory::list_inputs(&mut snapshot, rules, &self.master_checks()))
                    .await?;
            let source_location = load_location(&mut snapshot, asset.location_id).await?;
            let target = load_location(&mut snapshot, destination.location_id).await?;
            let leftovers = leftover_copies(&mut snapshot, destination).await?;
            snapshot.rollback().await?;
            (asset, listed, source_location, target, leftovers)
        };
        let wanted = CandidateRef::Candidate { asset_id: asset.id };
        let Some(candidate) = listed.into_iter().find(|listed| listed.summary.input == wanted)
        else {
            return Err(scoped(
                LibraryError::InvalidInput(format!(
                    "asset {} is not a detected master candidate; only masters are adopted",
                    asset.id
                )),
                asset.relative_path.clone(),
                Some(asset.id),
            ));
        };
        let summary = candidate.summary;
        let classification = Classification { kind: summary.kind, master: summary.master };
        let origin = summary.origin.ok_or_else(|| {
            LibraryError::PersistenceFailure(format!("candidate {} lists no origin", asset.id))
        })?;
        require_destination(&target)?;
        let source_root = SourceRoot::new(source_location)?;
        let source_relative = asset.relative_path.relative_path()?;
        let target_root = SourceRoot::new(target)?;
        let reviewed = asset.fingerprint.clone();
        let asset_id = asset.id;
        let sha256 = blocking(move || {
            verify_online(&target_root, &probe)?;
            contained_write::require_vacant(&target_root, &relative).map_err(|occupied| {
                own_copy_refusal(&target_root, &relative, &probe, &leftovers).unwrap_or(occupied)
            })?;
            source_root.verify(&probe)?;
            let sha256 = current_digest(&source_root, &source_relative, &reviewed, &probe)
                .map_err(|error| {
                    scoped(error, source_root.source(&source_relative), Some(asset_id))
                })?;
            source_root.verify(&probe)?;
            Ok(sha256)
        })
        .await?;
        let mut fingerprint = asset.fingerprint.clone();
        fingerprint.content_sha256 = Some(sha256.clone());
        let review = AdoptionReview {
            id: Uuid::new_v4(),
            revision: 1,
            state: ReviewState::Open,
            source: ReviewedSource {
                asset_id: Some(asset.id),
                location_id: Some(asset.location_id),
                offer: None,
                import: None,
                relative_path: asset.relative_path.clone(),
                fingerprint,
                sha256,
            },
            classification,
            observed: asset.observed.clone(),
            origin,
            destination: destination.clone(),
            created_at: now()?,
        };
        write_txn!(self, |conn| {
            check_expected_assets(conn, std::slice::from_ref(expected)).await?;
            require_unadopted(conn, asset.id, &asset.relative_path).await?;
            require_destination(&load_location(conn, destination.location_id).await?)?;
            require_unregistered(conn, destination).await?;
            camera::prove(conn, &review.source).await?;
            insert_review(conn, &review).await?;
        });
        Ok(review)
    }

    /// Durably review adopting a generated master a Project's `Processing/`
    /// offered (CAL-FR-06/07), as itself: never through an asset. The caller
    /// resolved the folder and read the offered file once, hashing it and
    /// classifying its header from the same bytes (`read`). Here the folder's
    /// identity is recorded and the file is re-hashed through it at the read
    /// fingerprint, so the review binds the folder, the file's identity and
    /// its SHA-256. The destination must be vacant. No file is written.
    ///
    /// # Errors
    /// `NotFound` for an unknown offer; `InvalidInput` for an adopted offer, a
    /// read whose digest is not the offer's, a file that is not a master, or a
    /// destination that is not a Calibration location; `IdentityConflict`
    /// scoped to a source that changed since it was read or an occupied
    /// destination; `SourceUnavailable` for an offline destination.
    pub async fn review_offer_adoption<P: SourceProbe>(
        &self,
        read: &OfferRead,
        destination: &AdoptionDestination,
        probe: P,
    ) -> Result<AdoptionReview> {
        contained_write::require_supported()?;
        let relative = destination.validate()?;
        if read.classification.master.is_none() {
            return Err(scoped(
                LibraryError::InvalidInput("only masters are adopted".into()),
                read.relative_path.clone(),
                None,
            ));
        }
        let (offer, project_name, target, leftovers) = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let offer = require_offer_open(&mut snapshot, read.offer_id, &read.sha256).await?;
            let name: String = sqlx::query_scalar("SELECT name FROM projects WHERE id = ?1")
                .bind(offer.project_id.to_string())
                .fetch_one(&mut *snapshot)
                .await?;
            let target = load_location(&mut snapshot, destination.location_id).await?;
            let leftovers = leftover_copies(&mut snapshot, destination).await?;
            snapshot.rollback().await?;
            (offer, name, target, leftovers)
        };
        if read.relative_path != offer.path {
            return Err(LibraryError::InvalidInput(format!(
                "offer {} names another file than the one read; refresh the offer",
                offer.id
            )));
        }
        require_destination(&target)?;
        let source_relative = read.relative_path.relative_path()?;
        let target_root = SourceRoot::new(target)?;
        let (folder, fingerprint, sha256) =
            (read.folder.clone(), read.fingerprint.clone(), read.sha256.clone());
        let identity = read.folder_identity.clone();
        let project_id = offer.project_id;
        blocking(move || {
            verify_online(&target_root, &probe)?;
            contained_write::require_vacant(&target_root, &relative).map_err(|occupied| {
                own_copy_refusal(&target_root, &relative, &probe, &leftovers).unwrap_or(occupied)
            })?;
            let root = SourceRoot::new(processing_location(&folder, project_id, identity))?;
            root.verify(&probe)?;
            let now = current_digest(&root, &source_relative, &fingerprint, &probe)
                .map_err(|error| scoped(error, root.source(&source_relative), None))?;
            root.verify(&probe)?;
            if now != sha256 {
                return Err(scoped(
                    LibraryError::IdentityConflict(
                        "the offered master changed since it was read".into(),
                    ),
                    root.source(&source_relative),
                    None,
                ));
            }
            Ok(())
        })
        .await?;
        let mut fingerprint = read.fingerprint.clone();
        fingerprint.content_sha256 = Some(read.sha256.clone());
        let review = AdoptionReview {
            id: Uuid::new_v4(),
            revision: 1,
            state: ReviewState::Open,
            source: ReviewedSource {
                asset_id: None,
                location_id: None,
                offer: Some(OfferedSource {
                    offer_id: offer.id,
                    project_id: offer.project_id,
                    folder: NativePath::from_path(&read.folder),
                    folder_identity: read.folder_identity.clone(),
                }),
                import: None,
                relative_path: offer.path.clone(),
                fingerprint,
                sha256: read.sha256.clone(),
            },
            classification: read.classification.clone(),
            observed: read.observed.clone(),
            origin: MasterOrigin::Processing {
                project_id: offer.project_id,
                project_name,
                offer_id: offer.id,
                relative_path: offer.path.clone(),
            },
            destination: destination.clone(),
            created_at: now()?,
        };
        write_txn!(self, |conn| {
            require_offer_open(conn, read.offer_id, &read.sha256).await?;
            require_destination(&load_location(conn, destination.location_id).await?)?;
            require_unregistered(conn, destination).await?;
            insert_review(conn, &review).await?;
        });
        Ok(review)
    }

    /// Durably review importing a master file the user picked outside the
    /// library (CAL-FR-13), as itself: never through an asset. The caller
    /// read the file once (`read`), hashing it and classifying its header
    /// from the same bytes. Here the folder's identity is recorded and the
    /// file is re-hashed through it at the read fingerprint, so the review
    /// binds the folder, the file's identity and its SHA-256. The destination
    /// must be vacant. No file is written.
    ///
    /// # Errors
    /// `InvalidInput` for a file that is not a master or a destination that is
    /// not a Calibration location; `IdentityConflict` scoped to a source that
    /// changed since it was read or an occupied destination;
    /// `SourceUnavailable` for an offline destination.
    pub async fn review_import_adoption<P: SourceProbe>(
        &self,
        read: &ImportRead,
        destination: &AdoptionDestination,
        probe: P,
    ) -> Result<AdoptionReview> {
        contained_write::require_supported()?;
        let relative = destination.validate()?;
        if read.classification.master.is_none() {
            return Err(scoped(
                LibraryError::InvalidInput("only masters are imported".into()),
                read.relative_path.clone(),
                None,
            ));
        }
        let (target, leftovers) = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let target = load_location(&mut snapshot, destination.location_id).await?;
            let leftovers = leftover_copies(&mut snapshot, destination).await?;
            snapshot.rollback().await?;
            (target, leftovers)
        };
        require_destination(&target)?;
        let source_relative = read.relative_path.relative_path()?;
        let target_root = SourceRoot::new(target)?;
        let (folder, fingerprint, sha256) =
            (read.folder.clone(), read.fingerprint.clone(), read.sha256.clone());
        let identity = read.folder_identity.clone();
        blocking(move || {
            verify_online(&target_root, &probe)?;
            contained_write::require_vacant(&target_root, &relative).map_err(|occupied| {
                own_copy_refusal(&target_root, &relative, &probe, &leftovers).unwrap_or(occupied)
            })?;
            let root = SourceRoot::new(processing_location(&folder, Uuid::nil(), identity))?;
            root.verify(&probe)?;
            let now = current_digest(&root, &source_relative, &fingerprint, &probe)
                .map_err(|error| scoped(error, root.source(&source_relative), None))?;
            root.verify(&probe)?;
            if now != sha256 {
                return Err(scoped(
                    LibraryError::IdentityConflict(
                        "the picked master changed since it was read".into(),
                    ),
                    root.source(&source_relative),
                    None,
                ));
            }
            Ok(())
        })
        .await?;
        let mut fingerprint = read.fingerprint.clone();
        fingerprint.content_sha256 = Some(read.sha256.clone());
        let review = AdoptionReview {
            id: Uuid::new_v4(),
            revision: 1,
            state: ReviewState::Open,
            source: ReviewedSource {
                asset_id: None,
                location_id: None,
                offer: None,
                import: Some(ImportedSource {
                    folder: NativePath::from_path(&read.folder),
                    folder_identity: read.folder_identity.clone(),
                }),
                relative_path: read.relative_path.clone(),
                fingerprint,
                sha256: read.sha256.clone(),
            },
            classification: read.classification.clone(),
            observed: read.observed.clone(),
            origin: MasterOrigin::Import {
                folder: NativePath::from_path(&read.folder),
                relative_path: read.relative_path.clone(),
            },
            destination: destination.clone(),
            created_at: now()?,
        };
        write_txn!(self, |conn| {
            require_destination(&load_location(conn, destination.location_id).await?)?;
            require_unregistered(conn, destination).await?;
            insert_review(conn, &review).await?;
        });
        Ok(review)
    }

    /// Every adopted master, versions included, hidden ones too: what an
    /// import preview compares a picked file against (CAL-FR-13).
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn library_masters(&self) -> Result<Vec<AdoptedMaster>> {
        let mut conn = self.reader().await?;
        super::super::load_masters(&mut conn).await
    }

    /// Record that the bytes `sha256` were taken with `camera`, before an
    /// import adopts them (CAL-FR-13, LIB-FR-26): a decision that answers no
    /// earlier record, so a master of these bytes registers on that camera.
    ///
    /// # Errors
    /// `NotFound` for a camera no rig holds; `PersistenceFailure`.
    pub async fn choose_import_camera(&self, sha256: &str, camera: Uuid) -> Result<()> {
        write_txn!(self, |conn| {
            let known: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM cameras WHERE id = ?1)")
                    .bind(camera.to_string())
                    .fetch_one(&mut *conn)
                    .await?;
            if !known {
                return Err(LibraryError::NotFound(format!("camera {camera}")));
            }
            sqlx::query(
                "INSERT INTO master_camera_decisions (content_sha256, camera_id, answered, decided_at) \
                 VALUES (?1, ?2, '[]', ?3)",
            )
            .bind(sha256)
            .bind(camera.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }

    /// Confirm a review: copy, install, re-read and register the master.
    ///
    /// The Running intent commits before any file effect and every later phase
    /// commits before the next one. A file failure returns the settled `failed`
    /// operation with its last phase and error: a temporary file still holding
    /// its recorded identity is removed, an installed copy is left in place and
    /// named, and nothing is registered. A retry of a failed or interrupted
    /// review resumes from `installed` only when the destination still holds the
    /// recorded identity and the reviewed digest.
    ///
    /// # Errors
    /// `NotFound` for an unknown review; `Conflict` for a stale or adopted
    /// review or one already running; `InvalidInput`, `SourceUnavailable` or
    /// `NotFound` for a destination that stopped being an adoptable folder;
    /// `IdentityConflict` scoped to a destination entry that is not the recorded
    /// installed copy, which is never replaced; `PersistenceFailure` when a
    /// phase cannot be committed, with the operation recorded failed when the
    /// writer still allows it.
    pub async fn adopt_master<P: SourceProbe>(
        &self,
        review_id: Uuid,
        expected: Revision,
        probe: P,
    ) -> Result<AdoptionOperation> {
        contained_write::require_supported()?;
        let (review, operations, spent, source_root, target, leftovers) = {
            let mut conn = self.reader().await?;
            let mut snapshot = conn.begin().await?;
            let review = load_review(&mut snapshot, review_id).await?;
            let operations = review_operations(&mut snapshot, review_id).await?;
            let spent = review_spent(&mut snapshot, review_id).await?;
            let leftovers = leftover_copies(&mut snapshot, &review.destination).await?;
            let source_root = match review.source.place()? {
                SourcePlace::Location(id) => {
                    SourceRoot::new(load_location(&mut snapshot, id).await?)?
                }
                SourcePlace::Offer(offered) => {
                    if review.state == ReviewState::Open {
                        require_offer_open(&mut snapshot, offered.offer_id, &review.source.sha256)
                            .await?;
                    }
                    SourceRoot::new(processing_location(
                        &offered.folder.to_path_buf()?,
                        offered.project_id,
                        offered.folder_identity.clone(),
                    ))?
                }
                SourcePlace::Import(picked) => SourceRoot::new(processing_location(
                    &picked.folder.to_path_buf()?,
                    Uuid::nil(),
                    picked.folder_identity.clone(),
                ))?,
            };
            let target = load_location(&mut snapshot, review.destination.location_id).await?;
            snapshot.rollback().await?;
            (review, operations, spent, source_root, target, leftovers)
        };
        require_open(&review, expected)?;
        if operations.iter().any(|operation| operation.state == AdoptionState::Running) {
            return Err(conflict(review.id, review.revision));
        }
        require_destination(&target)?;
        let relative = review.destination.validate()?;
        // A review an operation of which failed because the source changed is
        // spent (CAL-AC-09): restoring the bytes must not revive it, or the
        // leftover copy it names would register. A new review is required;
        // the copy stays, unregistered, and that review's destination check
        // names it (CAL-AC-08). This read refuses early; `start_operation`
        // decides, in the writer.
        let scope = NativePath::from_path(&target.path.to_path_buf()?.join(&relative));
        if spent {
            return Err(spent_refusal(&review, &scope));
        }
        let attempt = Arc::new(Attempt {
            relative,
            source_relative: review.source.relative_path.relative_path()?,
            source: source_root,
            target: SourceRoot::new(target)?,
            review,
            leftovers,
            probe,
        });
        let installed = operations.iter().rev().find_map(|operation| operation.installed.clone());
        let stale = operations.last().and_then(|operation| operation.temporary.clone());
        let start = {
            let attempt = Arc::clone(&attempt);
            blocking(move || attempt.start(installed, stale)).await?
        };
        let id = Uuid::new_v4();
        #[cfg(test)]
        pause(Point::BeforeStart).await;
        write_txn!(self, |conn| start_operation(
            conn,
            &attempt.review,
            expected,
            id,
            &start,
            &scope
        )
        .await?);
        self.run(&attempt, id, expected, start).await
    }

    /// Durable adoption operations in start order, Interrupted ones included.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_adoptions(
        &self,
        state: Option<AdoptionState>,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<AdoptionOperation>> {
        let limit = if limit == 0 { MAX_PAGE } else { limit.min(MAX_PAGE) };
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let rows = sqlx::query(
            "SELECT * FROM adoption_operations WHERE ?1 IS NULL OR state = ?1 \
             ORDER BY started_at, rowid LIMIT ?2 OFFSET ?3",
        )
        .bind(state.map(|state| to_text(&state)).transpose()?)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *snapshot)
        .await?;
        let mut operations = Vec::with_capacity(rows.len());
        for row in &rows {
            operations.push(with_master(&mut snapshot, operation_from_row(row)?).await?);
        }
        snapshot.rollback().await?;
        Ok(operations)
    }
}
