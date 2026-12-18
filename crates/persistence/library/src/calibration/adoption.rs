// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Master adoption (spec 068, D05, R15, R16): a durable review that hashes the
//! source and checks the destination without writing, then a confirmed
//! operation whose phases each commit before the next file effect. A failure
//! records its last phase and error and registers nothing; opening the catalog
//! turns a Running operation Interrupted, and a retry of the same review resumes
//! only from an installed copy that still holds the recorded identity and digest.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use platevault_model::{
    AdoptedMaster, AdoptionDestination, AdoptionOperation, AdoptionPhase, AdoptionReview,
    AdoptionSource, AdoptionState, Availability, CalibrationRules, CandidateRef, CaptureMetadata,
    Classification, CreatedFile, FileIdentity, ItemReason, LibraryError, LibraryErrorCode,
    Location, LocationLifecycle, LocationRole, MasterOfferState, MasterOrigin, MasterProvenance,
    NativePath, ObservationFingerprint, OfferedSource, OwnCopyTrashOutcome, ProcessingMasterOffer,
    ReasonCode, RetryAction, ReviewState, ReviewedSource, Revision, SourcePlace,
    TransferDestination, VolumeKind, WrittenCopy,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::contained_write::{self, Folder, InstallFailure, Temporary};
use super::{inventory, load_master};
use crate::storage::StoredIdentity;
use crate::{
    blocking, check_expected_assets, conflict, current_digest, db_revision, from_json, from_text,
    load_location, now, parse_uuid, path_from_key, path_key, require_active, require_revision,
    require_unchanged_contained, revision, scoped, to_json, to_text, Catalog, Result, SourceProbe,
    SourceRoot, MAX_PAGE,
};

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
                inventory::list_inputs(&mut snapshot, rules, &self.master_checks()).await?;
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
            require_not_relocating(conn, &review.source).await?;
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

    async fn run<P: SourceProbe>(
        &self,
        attempt: &Arc<Attempt<P>>,
        id: Uuid,
        expected: Revision,
        start: Start,
    ) -> Result<AdoptionOperation> {
        let target = attempt.target.path.join(&attempt.relative);
        let (installed, observed) = match start {
            Start::Resume { installed, observed } => (installed, observed),
            Start::Fresh { stale } => match self.copy(attempt, id, stale).await? {
                Copied::Installed(installed) => *installed,
                Copied::Failed(operation) => return Ok(*operation),
            },
        };
        #[cfg(test)]
        match fire(&[Hook::CorruptInstalled, Hook::InterruptAfterInstalled]) {
            Some(Hook::CorruptInstalled) => corrupt(&target),
            Some(Hook::InterruptAfterInstalled) => return Err(LibraryError::Canceled),
            _ => {}
        }
        let verified = {
            let (attempt, installed, observed) =
                (Arc::clone(attempt), installed.clone(), observed.clone());
            blocking(move || attempt.verify_installed(&installed, &observed)).await
        };
        if let Err(error) = verified {
            return self.fail(id, &error, Some(&target), false).await;
        }
        let source = {
            let attempt = Arc::clone(attempt);
            blocking(move || attempt.verify_source()).await
        };
        if let Err(error) = source {
            return self.fail(id, &error, Some(&target), true).await;
        }
        self.record_phase(id, AdoptionPhase::Verified, None, None).await?;
        let review = &attempt.review;
        let mut fingerprint = observed;
        fingerprint.content_sha256 = Some(review.source.sha256.clone());
        let adopted_at = now()?;
        let master = AdoptedMaster {
            id: Uuid::new_v4(),
            revision: 1,
            kind: review.classification.kind,
            location_id: review.destination.location_id,
            relative_path: review.destination.relative_path.clone(),
            fingerprint,
            classification: review.classification.clone(),
            observed: review.observed.clone(),
            provenance: MasterProvenance {
                review_id: review.id,
                source: review.source.clone(),
                origin: review.origin.clone(),
                adopted_at,
                tool_output: None,
            },
            asset_id: None,
            hidden: false,
            version_of: None,
        };
        #[cfg(test)]
        match fire(&[Hook::FullBeforeRegister, Hook::ChangeSourceBeforeRegister]) {
            Some(Hook::FullBeforeRegister) => {
                self.limit_writer_pages_for_test().await?;
            }
            Some(Hook::ChangeSourceBeforeRegister) => {
                rewrite(&attempt.source.path.join(&attempt.source_relative));
            }
            _ => {}
        }
        #[cfg(test)]
        pause(Point::BeforeRegister).await;
        // D05: immediately before registration the source must still be the
        // reviewed file. A drift settles the operation failed and registers nothing.
        let registered = async {
            Ok::<_, LibraryError>(write_txn!(self, |conn| {
                match attempt.require_source_unchanged() {
                    Ok(()) => Ok(register(conn, review, expected, id, &master).await?),
                    Err(drift) => Err(drift),
                }
            }))
        }
        .await;
        match registered {
            Ok(Ok(operation)) => Ok(operation),
            Ok(Err(drift)) => self.fail(id, &drift, Some(&target), true).await,
            Err(error) => {
                self.fail(id, &error, Some(&target), false).await.ok();
                Err(error)
            }
        }
    }

    /// The fresh-copy phases: temporary file, verified copy and install.
    async fn copy<P: SourceProbe>(
        &self,
        attempt: &Arc<Attempt<P>>,
        id: Uuid,
        stale: Option<CreatedFile>,
    ) -> Result<Copied> {
        if let Some(stale) = stale {
            let attempt = Arc::clone(attempt);
            // An earlier attempt's leftover is removed only while it is provably
            // that file; otherwise it stays named in that attempt's record.
            blocking(move || {
                contained_write::discard_recorded(&attempt.target, &stale, &attempt.probe)
            })
            .await
            .ok();
        }
        let created = {
            let attempt = Arc::clone(attempt);
            blocking(move || {
                let folder = Folder::of(&attempt.target, &attempt.relative)?;
                let name = format!(".pv-adopt-{id}.tmp");
                let temporary = contained_write::create_temporary(
                    &folder,
                    &attempt.relative,
                    &name,
                    &attempt.probe,
                )?;
                Ok((folder, temporary))
            })
            .await
        };
        let (folder, temporary) = match created {
            Ok(created) => created,
            Err(error) => return self.fail(id, &error, None, false).await.map(failed),
        };
        let recorded = temporary.created.clone();
        if let Err(error) =
            self.record_phase(id, AdoptionPhase::TempCreated, Some(&recorded), None).await
        {
            discard(temporary).await;
            return Err(error);
        }
        let copied = {
            let attempt = Arc::clone(attempt);
            blocking(move || {
                let mut temporary = temporary;
                let review = &attempt.review;
                match contained_write::copy_verified(
                    &mut temporary,
                    &attempt.source,
                    &attempt.source_relative,
                    &review.source.fingerprint,
                    &review.source.sha256,
                    &attempt.probe,
                ) {
                    Ok(()) => Ok(Ok(temporary)),
                    Err(error) => Ok(Err((temporary, error))),
                }
            })
            .await?
        };
        let temporary = match copied {
            Ok(temporary) => temporary,
            Err((temporary, error)) => {
                discard(temporary).await;
                let drift = error.code() == LibraryErrorCode::IdentityConflict;
                return self.fail(id, &error, None, drift).await.map(failed);
            }
        };
        if let Err(error) = self.record_phase(id, AdoptionPhase::Copied, None, None).await {
            discard(temporary).await;
            return Err(error);
        }
        let install = {
            let attempt = Arc::clone(attempt);
            blocking(move || {
                Ok(contained_write::install(
                    temporary,
                    &attempt.target,
                    &folder,
                    &attempt.relative,
                    &attempt.probe,
                ))
            })
            .await?
        };
        let target = attempt.target.path.join(&attempt.relative);
        match install {
            Ok((installed, observed)) => {
                self.record_phase(id, AdoptionPhase::Installed, None, Some(&installed)).await?;
                Ok(Copied::Installed(Box::new((installed, observed))))
            }
            Err(InstallFailure::NotInstalled(temporary, error)) => {
                discard(*temporary).await;
                self.fail(id, &error, None, false).await.map(failed)
            }
            Err(InstallFailure::Installed(error)) => {
                self.fail(id, &error, Some(&target), false).await.map(failed)
            }
        }
    }

    async fn record_phase(
        &self,
        id: Uuid,
        phase: AdoptionPhase,
        temporary: Option<&CreatedFile>,
        installed: Option<&CreatedFile>,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let updated = sqlx::query(
                "UPDATE adoption_operations SET phase = ?1, \
                 temporary = COALESCE(?2, temporary), installed = COALESCE(?3, installed) \
                 WHERE id = ?4 AND state = 'running'",
            )
            .bind(to_text(&phase)?)
            .bind(temporary.map(to_json).transpose()?)
            .bind(installed.map(to_json).transpose()?)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?
            .rows_affected();
            require_running(id, updated)?;
        });
        Ok(())
    }

    /// Settle the operation `failed` at its last recorded phase. An installed
    /// copy is the recorded error's scope and is left in place, unregistered;
    /// a drifted source stays named by the review the operation names. A
    /// `spent` failure (the source changed) records `retry: none` and spends
    /// the review in the same transaction: it never starts an operation again.
    async fn fail(
        &self,
        id: Uuid,
        error: &LibraryError,
        installed_at: Option<&Path>,
        spent: bool,
    ) -> Result<AdoptionOperation> {
        let mut response = error.response(None, None);
        if spent {
            response.retry = RetryAction::None;
        }
        if let Some(target) = installed_at {
            response.scope = Some(NativePath::from_path(target));
        }
        Ok(write_txn!(self, |conn| {
            let updated = sqlx::query(
                "UPDATE adoption_operations SET state = 'failed', error = ?1, finished_at = ?2 \
                 WHERE id = ?3 AND state = 'running'",
            )
            .bind(to_json(&response)?)
            .bind(now()?)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?
            .rows_affected();
            require_running(id, updated)?;
            if spent {
                sqlx::query(
                    "UPDATE adoption_reviews SET spent_at = ?1 WHERE spent_at IS NULL \
                     AND id = (SELECT review_id FROM adoption_operations WHERE id = ?2)",
                )
                .bind(now()?)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            }
            load_operation(conn, id).await?
        }))
    }
}

/// Everything one confirmation reads, shared with its blocking file steps.
struct Attempt<P> {
    review: AdoptionReview,
    /// Unregistered verified copies earlier operations left at this review's
    /// destination: what an occupant is recognised against.
    leftovers: Vec<LeftoverCopy>,
    source: SourceRoot,
    source_relative: PathBuf,
    target: SourceRoot,
    relative: PathBuf,
    probe: P,
}

/// How a confirmation starts: a fresh copy, or a resume from an installed copy
/// that still holds the recorded identity and digest.
enum Start {
    Fresh { stale: Option<CreatedFile> },
    Resume { installed: CreatedFile, observed: ObservationFingerprint },
}

enum Copied {
    Installed(Box<(CreatedFile, ObservationFingerprint)>),
    Failed(Box<AdoptionOperation>),
}

fn failed(operation: AdoptionOperation) -> Copied {
    Copied::Failed(Box::new(operation))
}

impl<P: SourceProbe> Attempt<P> {
    /// Reads only: the destination folder is proven, and an entry at the
    /// destination is resumable only as the recorded installed copy.
    fn start(&self, installed: Option<CreatedFile>, stale: Option<CreatedFile>) -> Result<Start> {
        verify_online(&self.target, &self.probe)?;
        Folder::of(&self.target, &self.relative)?;
        let target = self.target.path.join(&self.relative);
        if !contained_write::entry_exists(&target)? {
            return Ok(Start::Fresh { stale });
        }
        let Some(installed) = installed else {
            return Err(own_copy_refusal(
                &self.target,
                &self.relative,
                &self.probe,
                &self.leftovers,
            )
            .unwrap_or_else(|| contained_write::occupied(&target)));
        };
        let observed = self.probe.fingerprint(&target)?;
        if !observed.identity.is_recorded(&installed.identity) {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the destination holds another file than the recorded installed copy; \
                     nothing is replaced"
                        .into(),
                ),
                NativePath::from_path(&target),
                None,
            ));
        }
        let sha256 = contained_write::rehash_installed(
            &self.target,
            &self.relative,
            &installed,
            &observed,
            &self.probe,
        )?;
        if sha256 != self.review.source.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the installed copy no longer hashes to the reviewed SHA-256; it is left in \
                     place"
                        .into(),
                ),
                NativePath::from_path(&target),
                None,
            ));
        }
        Ok(Start::Resume { installed, observed })
    }

    /// The destination re-read equals the review digest.
    fn verify_installed(
        &self,
        installed: &CreatedFile,
        observed: &ObservationFingerprint,
    ) -> Result<()> {
        let reviewed = &self.review.source;
        let sha256 = contained_write::rehash_installed(
            &self.target,
            &self.relative,
            installed,
            observed,
            &self.probe,
        )?;
        if sha256 != reviewed.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the installed copy does not hash to the reviewed SHA-256".into(),
                ),
                self.target.source(&self.relative),
                None,
            ));
        }
        Ok(())
    }

    /// The source re-hash equals the review digest.
    fn verify_source(&self) -> Result<()> {
        let reviewed = &self.review.source;
        self.source.verify(&self.probe)?;
        let source = current_digest(
            &self.source,
            &self.source_relative,
            &reviewed.fingerprint,
            &self.probe,
        )?;
        if source != reviewed.sha256 {
            return Err(scoped(
                LibraryError::IdentityConflict(
                    "the source no longer hashes to the reviewed SHA-256".into(),
                ),
                self.source.source(&self.source_relative),
                None,
            ));
        }
        self.source.verify(&self.probe)
    }

    /// Immediately before registration the source must still be the reviewed
    /// file: its recorded identity on the opened handle, with the reviewed size
    /// and nanosecond mtime (D05). Hashes nothing; [`Self::verify`] hashed it.
    fn require_source_unchanged(&self) -> Result<()> {
        require_unchanged_contained(
            &self.source,
            &self.source_relative,
            &self.review.source.fingerprint,
        )
    }
}

/// Remove a temporary file this attempt holds; a removal failure leaves it
/// named in the operation record.
async fn discard(temporary: Temporary) {
    blocking(move || contained_write::discard(temporary)).await.ok();
}

/// A destination must be an Active, online Calibration location.
fn require_destination(location: &Location) -> Result<()> {
    let refuse = |error: LibraryError| scoped(error, location.path.clone(), Some(location.id));
    if location.role != LocationRole::Calibration {
        return Err(refuse(LibraryError::InvalidInput(format!(
            "location {:?} is a {} location; masters are adopted into a Calibration location",
            location.name,
            to_text(&location.role)?
        ))));
    }
    require_active(location, "an adoption destination")?;
    if location.availability != Availability::Available {
        return Err(refuse(LibraryError::SourceUnavailable(format!(
            "Calibration location {:?} is {}; adopt into an online location",
            location.name,
            to_text(&location.availability)?
        ))));
    }
    Ok(())
}

/// The destination root must still be the registered, reachable folder.
fn verify_online<P: SourceProbe>(root: &SourceRoot, probe: &P) -> Result<()> {
    root.verify(probe).map_err(|error| {
        if error.code() == LibraryErrorCode::IdentityConflict {
            return error;
        }
        scoped(
            LibraryError::SourceUnavailable(format!(
                "Calibration location {:?} is offline: {error}",
                root.location.name
            )),
            root.location.path.clone(),
            Some(root.location.id),
        )
    })
}

/// A verified copy an earlier adoption installed at a destination and left
/// unregistered, known by its operation's recorded identity and the digest its
/// review recorded (CAL-FR-07).
#[derive(Clone, Debug)]
pub struct LeftoverCopy {
    operation_id: Uuid,
    installed: CreatedFile,
    sha256: String,
}

/// The copies failed or interrupted adoptions of still-open reviews left at
/// `destination`, oldest first.
async fn leftover_copies(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<Vec<LeftoverCopy>> {
    let rows = sqlx::query(
        "SELECT o.id, o.installed, r.source FROM adoption_operations o \
         JOIN adoption_reviews r ON r.id = o.review_id \
         WHERE r.destination_location_id = ?1 AND r.destination_path_key = ?2 \
         AND r.state = 'open' AND o.state IN ('failed', 'interrupted') \
         AND o.installed IS NOT NULL ORDER BY o.rowid",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let source: ReviewedSource = from_json(&row.try_get::<String, _>("source")?)?;
            Ok(LeftoverCopy {
                operation_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                installed: from_json(&row.try_get::<String, _>("installed")?)?,
                sha256: source.sha256,
            })
        })
        .collect()
}

/// The refusal naming the entry at the destination as `PlateVault`'s own copy,
/// when it is one: it holds a leftover's recorded identity and re-hashes to
/// that review's digest. `None` for any other occupant, which stays an
/// ordinary occupied-path refusal.
fn own_copy_refusal<P: SourceProbe>(
    target: &SourceRoot,
    relative: &Path,
    probe: &P,
    leftovers: &[LeftoverCopy],
) -> Option<LibraryError> {
    let path = target.path.join(relative);
    let observed = probe.fingerprint(&path).ok()?;
    leftovers.iter().rev().find_map(|own| {
        if !observed.identity.is_recorded(&own.installed.identity) {
            return None;
        }
        let sha256 =
            contained_write::rehash_installed(target, relative, &own.installed, &observed, probe)
                .ok()?;
        (sha256 == own.sha256).then(|| {
            scoped(
                LibraryError::OwnCopy {
                    operation_id: own.operation_id,
                    detail: "a verified copy an earlier adoption left here, never registered; \
                             move it to the Trash, then adopt again"
                        .into(),
                },
                NativePath::from_path(&path),
                None,
            )
        })
    })
}

/// What a reviewed Move to Trash of `PlateVault`'s own leftover copy relies on.
#[derive(Clone, Debug)]
pub struct OwnCopyBasis {
    pub operation_id: Uuid,
    /// The Calibration location's root folder.
    pub root: NativePath,
    /// The copy's path below `root`: the adoption's destination.
    pub relative: NativePath,
    /// The identity the adoption recorded when it installed the copy.
    pub installed: CreatedFile,
    /// The digest the adoption's review recorded.
    pub sha256: String,
}

impl Catalog {
    /// The leftover copy a failed or interrupted adoption `operation_id`
    /// installed, for reviewing a Move to Trash. Nothing is read from disk
    /// and nothing is held: [`Self::begin_own_copy_trash`] decides again.
    ///
    /// # Errors
    /// `NotFound` for an unknown operation; `InvalidInput` for one that
    /// completed, installed nothing or whose location is not an online
    /// Calibration location; `IdentityConflict` when a master is registered at
    /// that destination.
    pub async fn own_copy_basis(&self, operation_id: Uuid) -> Result<OwnCopyBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = trash_basis(&mut snapshot, operation_id).await?;
        snapshot.rollback().await?;
        basis.map(|(basis, _)| basis).map_err(|(error, _)| error)
    }

    /// Admit one Move to Trash of the copy adoption `operation_id` left, in
    /// the writer: the copy is still unregistered, no adoption runs into its
    /// destination and no other Move to Trash is moving it. Admitted, the
    /// attempt commits `moving`, which holds the destination: no adoption
    /// starts there until [`Self::settle_own_copy_trash`] records how the
    /// move ended (or the next open records it failed). Refused, the attempt
    /// commits `refused` with its reason and the refusal is returned.
    ///
    /// # Errors
    /// `NotFound` for an unknown operation (nothing is recorded); the
    /// refusals of [`Self::own_copy_basis`]; `Conflict` scoped to the copy
    /// while an adoption runs into its destination or another Move to Trash
    /// is moving it.
    pub async fn begin_own_copy_trash(&self, operation_id: Uuid) -> Result<(Uuid, OwnCopyBasis)> {
        let attempt = Uuid::new_v4();
        let admitted = write_txn!(self, |conn| {
            let admitted = match trash_basis(conn, operation_id).await? {
                Err(refused) => Err(refused),
                Ok((basis, destination)) => {
                    let busy = adoption_running(conn, &destination).await?
                        || trash_moving(conn, &destination).await?;
                    if busy {
                        let scope = basis.root.to_path_buf()?.join(basis.relative.relative_path()?);
                        Err((
                            LibraryError::Context {
                                error: Box::new(conflict(operation_id, 0)),
                                scope: Some(NativePath::from_path(&scope)),
                                identity: Some(operation_id),
                            },
                            ItemReason::new(
                                ReasonCode::Protected,
                                "an adoption or another Move to Trash is using this copy; \
                                 nothing moved",
                            ),
                        ))
                    } else {
                        Ok((basis, destination))
                    }
                }
            };
            match admitted {
                Ok((basis, destination)) => {
                    insert_trash_attempt(conn, attempt, operation_id, &destination, None).await?;
                    Ok(basis)
                }
                Err((error, reason)) => {
                    let (location, path) = trash_destination(conn, operation_id).await?;
                    let destination =
                        AdoptionDestination { location_id: location, relative_path: path };
                    let refused = OwnCopyTrashOutcome::Refused { reason };
                    insert_trash_attempt(conn, attempt, operation_id, &destination, Some(&refused))
                        .await?;
                    Err(error)
                }
            }
        });
        admitted.map(|basis| (attempt, basis))
    }

    /// Record how an admitted Move to Trash ended, releasing its destination.
    ///
    /// # Errors
    /// `PersistenceFailure` when the attempt is not moving.
    pub async fn settle_own_copy_trash(
        &self,
        attempt: Uuid,
        outcome: &OwnCopyTrashOutcome,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let updated = sqlx::query(
                "UPDATE own_copy_trash_attempts SET state = ?1, outcome = ?2, finished_at = ?3 \
                 WHERE id = ?4 AND state = 'moving'",
            )
            .bind(trash_state(Some(outcome)))
            .bind(to_json(outcome)?)
            .bind(now()?)
            .bind(attempt.to_string())
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if updated != 1 {
                return Err(LibraryError::PersistenceFailure(format!(
                    "Move to Trash {attempt} is not moving"
                )));
            }
        });
        Ok(())
    }

    /// Every Move to Trash of the copy adoption `operation_id` left, in start
    /// order; `outcome` is `None` while one is moving.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn own_copy_trash_attempts(
        &self,
        operation_id: Uuid,
    ) -> Result<Vec<OwnCopyTrashAttempt>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT id, outcome, started_at, finished_at FROM own_copy_trash_attempts \
             WHERE operation_id = ?1 ORDER BY rowid",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(OwnCopyTrashAttempt {
                    id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    operation_id,
                    outcome: row
                        .try_get::<Option<String>, _>("outcome")?
                        .as_deref()
                        .map(from_json)
                        .transpose()?,
                    started_at: row.try_get("started_at")?,
                    finished_at: row.try_get("finished_at")?,
                })
            })
            .collect()
    }
}

/// One recorded Move to Trash of an adoption's own copy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnCopyTrashAttempt {
    pub id: Uuid,
    pub operation_id: Uuid,
    /// How it ended; `None` while it is moving.
    pub outcome: Option<OwnCopyTrashOutcome>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

/// What a Move to Trash of `operation_id`'s copy relies on, read in `conn`:
/// the outer error is the catalog's (an unknown operation included), the
/// inner one a refusal with the reason an attempt records.
async fn trash_basis(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<Result<(OwnCopyBasis, AdoptionDestination), (LibraryError, ItemReason)>> {
    let operation = load_operation(conn, operation_id).await?;
    let review = load_review(conn, operation.review_id).await?;
    let location = load_location(conn, review.destination.location_id).await?;
    if let Err(error) = require_unregistered(conn, &review.destination).await {
        let reason = ItemReason::new(ReasonCode::Protected, error.to_string());
        return Ok(Err((error, reason)));
    }
    let installed = operation.installed.filter(|_| {
        matches!(operation.state, AdoptionState::Failed | AdoptionState::Interrupted)
            && review.state == ReviewState::Open
    });
    let Some(installed) = installed else {
        let error = LibraryError::InvalidInput(format!(
            "adoption {operation_id} left no unregistered copy"
        ));
        let reason = ItemReason::new(ReasonCode::SourceUnavailable, error.to_string());
        return Ok(Err((error, reason)));
    };
    if let Err(error) = require_destination(&location) {
        let reason = ItemReason::new(ReasonCode::SourceUnavailable, error.to_string());
        return Ok(Err((error, reason)));
    }
    let basis = OwnCopyBasis {
        operation_id,
        root: location.path,
        relative: review.destination.relative_path.clone(),
        installed,
        sha256: review.source.sha256,
    };
    Ok(Ok((basis, review.destination)))
}

/// The destination of `operation_id`'s review.
async fn trash_destination(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<(Uuid, NativePath)> {
    let operation = load_operation(conn, operation_id).await?;
    let review = load_review(conn, operation.review_id).await?;
    Ok((review.destination.location_id, review.destination.relative_path))
}

fn trash_state(outcome: Option<&OwnCopyTrashOutcome>) -> &'static str {
    match outcome {
        None => "moving",
        Some(OwnCopyTrashOutcome::Moved) => "moved",
        Some(OwnCopyTrashOutcome::Refused { .. }) => "refused",
        Some(OwnCopyTrashOutcome::Failed { .. }) => "failed",
    }
}

async fn insert_trash_attempt(
    conn: &mut SqliteConnection,
    id: Uuid,
    operation_id: Uuid,
    destination: &AdoptionDestination,
    outcome: Option<&OwnCopyTrashOutcome>,
) -> Result<()> {
    let started = now()?;
    sqlx::query(
        "INSERT INTO own_copy_trash_attempts \
         (id, operation_id, location_id, path_key, state, outcome, started_at, finished_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(id.to_string())
    .bind(operation_id.to_string())
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .bind(trash_state(outcome))
    .bind(outcome.map(to_json).transpose()?)
    .bind(&started)
    .bind(outcome.map(|_| started.clone()))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

fn require_open(review: &AdoptionReview, expected: Revision) -> Result<()> {
    require_revision(review.id, review.revision, expected)?;
    if review.state == ReviewState::Adopted {
        return Err(conflict(review.id, review.revision));
    }
    Ok(())
}

fn require_running(id: Uuid, updated: u64) -> Result<()> {
    if updated == 1 {
        Ok(())
    } else {
        Err(LibraryError::PersistenceFailure(format!("adoption operation {id} is not running")))
    }
}

/// What the caller read of an offered Processing master, once: the
/// `Processing/` folder and its identity, and the file below it with the
/// fingerprint and digest of that read and the header classified from the
/// same bytes (CAL-FR-06/07).
#[derive(Clone, Debug)]
pub struct OfferRead {
    pub offer_id: Uuid,
    /// The absolute `Processing/` folder of the offer's Project.
    pub folder: PathBuf,
    pub folder_identity: FileIdentity,
    /// The offered file, below `folder`.
    pub relative_path: NativePath,
    pub fingerprint: ObservationFingerprint,
    pub sha256: String,
    pub classification: Classification,
    pub observed: CaptureMetadata,
}

/// A Project's `Processing/` folder as a root to read below: never a
/// registered location, only its path and the identity recorded at review.
fn processing_location(folder: &Path, project_id: Uuid, identity: FileIdentity) -> Location {
    Location {
        id: project_id,
        name: "Processing".into(),
        path: NativePath::from_path(folder),
        role: LocationRole::Results,
        identity,
        decision_revision: 0,
        availability: Availability::Available,
        free_bytes: None,
        used_bytes: None,
        low_space: None,
        last_observed_at: None,
        lifecycle: LocationLifecycle::Active,
        volume_kind: VolumeKind::Local,
    }
}

/// The offer is still offered or hidden, with the digest the caller saw; an
/// adopted offer is never reviewed again.
async fn require_offer_open(
    conn: &mut SqliteConnection,
    offer_id: Uuid,
    sha256: &str,
) -> Result<ProcessingMasterOffer> {
    let offer: Option<String> =
        sqlx::query_scalar("SELECT offer FROM processing_master_offers WHERE id = ?1")
            .bind(offer_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let offer: ProcessingMasterOffer = from_json(
        &offer.ok_or_else(|| LibraryError::NotFound(format!("master offer {offer_id}")))?,
    )?;
    if offer.sha256 != sha256 {
        return Err(LibraryError::InvalidInput(format!(
            "offer {offer_id} names other bytes; refresh the offer"
        )));
    }
    if offer.state == MasterOfferState::Adopted {
        return Err(LibraryError::InvalidInput(format!("offer {offer_id} was already adopted")));
    }
    Ok(offer)
}

/// A source adopted once is a retained generated source, never a new candidate.
async fn require_unadopted(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    path: &NativePath,
) -> Result<()> {
    let adopted: Option<String> =
        sqlx::query_scalar("SELECT id FROM adopted_masters WHERE source_asset_id = ?1")
            .bind(asset_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    match adopted {
        None => Ok(()),
        Some(master) => Err(scoped(
            LibraryError::InvalidInput(format!(
                "asset {asset_id} was already adopted as master {master}"
            )),
            path.clone(),
            Some(asset_id),
        )),
    }
}

/// A registered master already owns this destination path.
async fn require_unregistered(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<()> {
    let master: Option<String> = sqlx::query_scalar(
        "SELECT id FROM adopted_masters WHERE location_id = ?1 AND path_key = ?2",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_optional(&mut *conn)
    .await?;
    match master {
        None => Ok(()),
        Some(master) => Err(scoped(
            LibraryError::IdentityConflict(format!(
                "master {master} is registered at the destination; nothing is replaced"
            )),
            destination.relative_path.clone(),
            Some(destination.location_id),
        )),
    }
}

async fn insert_review(conn: &mut SqliteConnection, review: &AdoptionReview) -> Result<()> {
    sqlx::query(
        "INSERT INTO adoption_reviews (id, revision, state, source_asset_id, source, \
         classification, observed, origin, destination_location_id, destination_path_key, \
         created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .bind(review.id.to_string())
    .bind(db_revision(review.revision)?)
    .bind(to_text(&review.state)?)
    .bind(review.source.asset_id.map(|id| id.to_string()))
    .bind(to_json(&review.source)?)
    .bind(to_json(&review.classification)?)
    .bind(to_json(&review.observed)?)
    .bind(to_json(&review.origin)?)
    .bind(review.destination.location_id.to_string())
    .bind(path_key(&review.destination.relative_path))
    .bind(&review.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Start the operation in the writer: the review is still open at
/// `expected`, not spent, has no operation running and no Move to Trash is
/// moving a copy at its destination. Each is decided here, so a confirmation
/// admitted on an earlier read cannot start after another one spent the
/// review, or while its destination's copy is being trashed.
async fn start_operation(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    expected: Revision,
    id: Uuid,
    start: &Start,
    scope: &NativePath,
) -> Result<()> {
    let current = load_review(conn, review.id).await?;
    require_open(&current, expected)?;
    require_not_relocating(conn, &review.source).await?;
    if review_spent(conn, review.id).await? {
        return Err(spent_refusal(&current, scope));
    }
    if trash_moving(conn, &review.destination).await? {
        return Err(LibraryError::Context {
            error: Box::new(conflict(review.id, current.revision)),
            scope: Some(scope.clone()),
            identity: None,
        });
    }
    let running: Option<String> = sqlx::query_scalar(
        "SELECT id FROM adoption_operations WHERE review_id = ?1 AND state = 'running'",
    )
    .bind(review.id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    if running.is_some() {
        return Err(conflict(review.id, review.revision));
    }
    let (phase, installed) = match start {
        Start::Fresh { .. } => (AdoptionPhase::Intent, None),
        Start::Resume { installed, .. } => (AdoptionPhase::Installed, Some(installed)),
    };
    sqlx::query(
        "INSERT INTO adoption_operations (id, review_id, state, phase, installed, started_at) \
         VALUES (?1, ?2, 'running', ?3, ?4, ?5)",
    )
    .bind(id.to_string())
    .bind(review.id.to_string())
    .bind(to_text(&phase)?)
    .bind(installed.map(to_json).transpose()?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Register the master, mark the review adopted and complete the operation in
/// one transaction.
async fn register(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    expected: Revision,
    id: Uuid,
    master: &AdoptedMaster,
) -> Result<AdoptionOperation> {
    require_open(&load_review(conn, review.id).await?, expected)?;
    // Another review of the same offer may have registered since this one was
    // confirmed: the offer is rechecked inside the writer, before the insert.
    if let Some(offered) = &review.source.offer {
        require_offer_open(conn, offered.offer_id, &review.source.sha256).await?;
    }
    // The camera is read in this writer, so no operation can start relocating
    // the file between the check and the read (astro_plan-00yon).
    require_not_relocating(conn, &review.source).await?;
    let camera_id = camera_evidence(conn, &review.source).await?.resolve(&review.source)?;
    sqlx::query(
        "INSERT INTO adopted_masters (id, revision, kind, location_id, path_key, fingerprint, \
         content_sha256, classification, observed, review_id, source_asset_id, provenance, \
         adopted_at, camera_id, camera_basis) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )
    .bind(master.id.to_string())
    .bind(db_revision(master.revision)?)
    .bind(master.kind.as_str())
    .bind(master.location_id.to_string())
    .bind(path_key(&master.relative_path))
    .bind(to_json(&master.fingerprint)?)
    .bind(&review.source.sha256)
    .bind(to_json(&master.classification)?)
    .bind(to_json(&master.observed)?)
    .bind(review.id.to_string())
    .bind(review.source.asset_id.map(|id| id.to_string()))
    .bind(to_json(&master.provenance)?)
    .bind(&master.provenance.adopted_at)
    .bind(camera_id.map(|id| id.to_string()))
    .bind(camera_id.map(|_| "confirmed"))
    .execute(&mut *conn)
    .await?;
    verify_stored_camera(conn, master.id, &review.source).await?;
    sqlx::query(
        "UPDATE adoption_reviews SET state = 'adopted', revision = revision + 1 \
         WHERE id = ?1 AND state = 'open'",
    )
    .bind(review.id.to_string())
    .execute(&mut *conn)
    .await?;
    // Processing offers of these bytes read adopted, and sessions still
    // waiting are matched again (CAL-FR-06, LIB-FR-25).
    super::master_adopted(conn, &review.source.sha256).await?;
    let updated = sqlx::query(
        "UPDATE adoption_operations SET state = 'completed', phase = 'registered', \
         finished_at = ?1, master_id = ?2 WHERE id = ?3 AND state = 'running'",
    )
    .bind(&master.provenance.adopted_at)
    .bind(master.id.to_string())
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    require_running(id, updated)?;
    load_operation(conn, id).await
}

/// Refuse while an Import is still moving the reviewed file in: an approved
/// item for the asset's path that Import has not indexed yet. The file can sit
/// at the path before the item records it landed, so the item's phase decides,
/// not its landed flag. Its camera answer is not readable until indexing
/// records it, so adopting now would register the master on its header model
/// instead of the camera its bytes were imported with (the same wait
/// `load_import_camera` reads as `NeedsAnswer`). A failed or uncertain item is
/// never indexed and does not wait. Retry once the Import settles. Offers
/// carry no asset and never wait. The item is keyed by its destination
/// location ID, so reselecting a root cannot escape it, and the relative path
/// is compared case-folded: a wait costs a retry, a miss costs a camera.
async fn require_no_import_in_flight(
    conn: &mut SqliteConnection,
    source: &ReviewedSource,
) -> Result<()> {
    let (Some(asset_id), Some(location_id)) = (source.asset_id, source.location_id) else {
        return Ok(());
    };
    let items: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT i.op_id, i.destination_path FROM import_items i \
         WHERE i.destination_location_id = ?1 AND i.destination_path IS NOT NULL \
         AND COALESCE(json_extract(i.detail, '$.indexed'), 0) = 0 \
         AND i.phase IN ('pending', 'landed', 'copied', 'moved', 'source_kept')",
    )
    .bind(location_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let wanted = folded(&source.relative_path.to_path_buf()?);
    for (import, destination) in items {
        if folded(&path_from_key(&destination)?.to_path_buf()?) == wanted {
            return Err(scoped(
                LibraryError::SourceUnavailable(format!(
                    "import {import} is still moving this master in; adopt it once the import \
                     settles"
                )),
                source.relative_path.clone(),
                Some(asset_id),
            ));
        }
    }
    Ok(())
}

/// Refuse while any non-terminal operation relocates the reviewed file, as
/// its source or destination: an Import still moving it in, a storage
/// operation (Move, Copy, Trash; Copy to Output and archives run on one), or an
/// archive move that has not settled. The camera answer of such a file is not
/// bound yet or is about to change place, so adopting now would register it
/// without the camera its bytes were imported with (astro_plan-00yon). The
/// file is named by its identity (volume and file ID) as well as its path, so
/// reselecting the root or a path that differs only in case cannot escape the
/// wait. A copy chain that cannot be followed exactly refuses too. Called
/// inside the writer that reviews, starts or registers, so no operation can
/// start between the check and the write. Offers carry no asset and never wait.
async fn require_not_relocating(
    conn: &mut SqliteConnection,
    source: &ReviewedSource,
) -> Result<()> {
    require_no_import_in_flight(conn, source).await?;
    let Some(file) = reviewed_file(conn, source).await? else { return Ok(()) };
    let in_flight = |what: String| {
        scoped(
            LibraryError::SourceUnavailable(format!(
                "{what} is still relocating this master; adopt it once the operation settles"
            )),
            source.relative_path.clone(),
            source.asset_id,
        )
    };
    for item in storage_relocations(conn, &source.sha256).await? {
        let touches = item.source.touches(&file)
            || item.destination.as_ref().is_some_and(|d| d.touches(&file));
        if item.open && touches {
            return Err(in_flight(format!("storage operation {}", item.op_id)));
        }
    }
    if let Some(asset_id) = source.asset_id {
        let archive: Option<String> = sqlx::query_scalar(
            "SELECT storage_operation_id FROM archive_moves \
             WHERE asset_id = ?1 AND outcome IS NULL LIMIT 1",
        )
        .bind(asset_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(operation) = archive {
            return Err(in_flight(format!("archive {operation}")));
        }
    }
    let imports: Vec<(String, Vec<u8>, Option<String>)> = sqlx::query_as(
        "SELECT i.op_id, i.source_path, \
         json_extract(i.detail, '$.evidence.fingerprint.identity') \
         FROM import_items i WHERE i.phase IN ('pending', 'landed')",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (import, path, identity) in imports {
        let reading = FileRef {
            identity: identity.as_deref().map(from_json).transpose()?,
            path: path_from_key(&path)?.to_path_buf()?,
            tail: None,
        };
        if reading.touches(&file) {
            return Err(in_flight(format!("import {import}")));
        }
    }
    // The files this one was copied from: one still being written, or whose
    // chain cannot be followed exactly, holds the camera answer back too.
    match camera_evidence(conn, source).await?.held {
        None => Ok(()),
        Some(reason) => Err(scoped(
            LibraryError::SourceUnavailable(reason),
            source.relative_path.clone(),
            source.asset_id,
        )),
    }
}

/// The reviewed file as the records name it; `None` for an offer, which
/// names no asset.
async fn reviewed_file(
    conn: &mut SqliteConnection,
    source: &ReviewedSource,
) -> Result<Option<FileRef>> {
    let (Some(_), Some(location_id)) = (source.asset_id, source.location_id) else {
        return Ok(None);
    };
    let location = load_location(conn, location_id).await?;
    let relative = source.relative_path.to_path_buf()?;
    Ok(Some(FileRef {
        identity: Some(source.fingerprint.identity.clone()),
        path: location.path.to_path_buf()?.join(&relative),
        tail: Some(relative),
    }))
}

/// A path folded for a conservative comparison.
fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// One file as a record names it: its identity where the record holds one,
/// the absolute path the record names, and the path below the recorded root.
/// The path string alone cannot name a file: a reselected root moves every
/// recorded path, and two paths that differ only in case are two files on a
/// case-sensitive volume and one on another.
#[derive(Clone, Debug)]
struct FileRef {
    identity: Option<FileIdentity>,
    path: PathBuf,
    tail: Option<PathBuf>,
}

impl FileRef {
    /// The identity, when its volume's file IDs can tell files apart.
    fn stable(&self) -> Option<&FileIdentity> {
        self.identity
            .as_ref()
            .filter(|identity| identity.volume.file_ids_stable && identity.file_id.is_some())
    }

    /// Both records name one file, exactly: the same volume and file ID, or
    /// where either record has no stable ID, the same path to the byte. A
    /// path that differs only in case is not proof.
    fn is(&self, other: &Self) -> bool {
        match (self.stable(), other.stable()) {
            (Some(a), Some(b)) => a.is_recorded(b),
            _ => self.path == other.path,
        }
    }

    /// The records may name one file: [`Self::is`], or a conservative match
    /// that proves nothing (a path that differs only in case, or the same
    /// path below a recorded root where no file ID tells files apart). Used
    /// to wait or refuse, never to assign a camera. Stable IDs that differ
    /// at the same exact path are a replaced file, not a match.
    fn touches(&self, other: &Self) -> bool {
        match (self.stable(), other.stable()) {
            (Some(a), Some(b)) => {
                a.is_recorded(b)
                    || (self.path != other.path && folded(&self.path) == folded(&other.path))
            }
            _ => {
                self.path == other.path
                    || folded(&self.path) == folded(&other.path)
                    || matches!((&self.tail, &other.tail),
                        (Some(a), Some(b)) if folded(a) == folded(b))
            }
        }
    }
}

/// One item of a storage operation, as the files it names.
struct StorageRelocation {
    op_id: String,
    /// Its operation has not settled.
    open: bool,
    outcome: Option<String>,
    /// Its destination re-read as the source's bytes (`storage_verified_copies`),
    /// even when the item then settled blocked or uncertain.
    verified: bool,
    source: FileRef,
    /// The destination, by the identity of the copy the item wrote once it has.
    destination: Option<FileRef>,
}

impl StorageRelocation {
    /// The item wrote a copy of its source at its destination. An item that
    /// is only reviewed, or has not installed anything, reserves its
    /// destination (the waits above) but proves nothing about a file there.
    fn wrote(&self) -> bool {
        self.verified || matches!(self.outcome.as_deref(), Some("copied" | "moved" | "source_kept"))
    }
}

/// The items of every unsettled storage operation, and of any operation whose
/// item carried `sha256`.
async fn storage_relocations(
    conn: &mut SqliteConnection,
    sha256: &str,
) -> Result<Vec<StorageRelocation>> {
    let rows = sqlx::query(
        "SELECT i.op_id, o.state, i.outcome, i.path, i.root, i.identity, i.destination, \
         i.written, \
         EXISTS (SELECT 1 FROM storage_verified_copies v \
                 WHERE v.op_id = i.op_id AND v.seq = i.seq) AS verified \
         FROM storage_items i \
         JOIN storage_operations o ON o.id = i.op_id \
         WHERE o.state <> 'settled' OR i.sha256 = ?1",
    )
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let path = path_from_key(&row.try_get::<Vec<u8>, _>("path")?)?.to_path_buf()?;
            let root: Option<Vec<u8>> = row.try_get("root")?;
            let root = root.map(|key| path_from_key(&key)?.to_path_buf()).transpose()?;
            let stored: StoredIdentity = from_json(&row.try_get::<String, _>("identity")?)?;
            let written: Option<String> = row.try_get("written")?;
            let written: Option<WrittenCopy> = written.as_deref().map(from_json).transpose()?;
            let destination: Option<String> = row.try_get("destination")?;
            let destination = destination
                .map(|text| {
                    let destination: TransferDestination = from_json(&text)?;
                    let relative = destination.relative.to_path_buf()?;
                    Ok::<_, LibraryError>(FileRef {
                        identity: written.map(|copy| copy.identity),
                        path: destination.root.to_path_buf()?.join(&relative),
                        tail: Some(relative),
                    })
                })
                .transpose()?;
            Ok(StorageRelocation {
                op_id: row.try_get("op_id")?,
                open: row.try_get::<String, _>("state")? != "settled",
                outcome: row.try_get("outcome")?,
                verified: row.try_get("verified")?,
                source: FileRef {
                    identity: Some(stored.fingerprint.identity),
                    tail: root.and_then(|root| path.strip_prefix(root).ok().map(Path::to_path_buf)),
                    path,
                },
                destination,
            })
        })
        .collect()
}

/// The files a file was copied from, and why a walk back could not finish.
#[derive(Default)]
struct Lineage {
    origins: Vec<FileRef>,
    /// A storage operation that has not settled names one of the files.
    unsettled: Option<String>,
    /// A copy record names a file that may be one of them, and cannot prove it.
    ambiguous: Option<String>,
}

/// Walk back from `file` through every storage item that wrote it, so a copy
/// of a copy reaches the file the import landed. Only an item that wrote
/// counts as evidence, and only exact identity binds it; an item that is open
/// or may name the file but cannot prove it is reported, never followed.
fn trace_lineage(file: &FileRef, relocations: &[StorageRelocation]) -> Lineage {
    let mut lineage = Lineage::default();
    let mut frontier = vec![file.clone()];
    while let Some(target) = frontier.pop() {
        for item in relocations {
            let Some(destination) = &item.destination else { continue };
            if !destination.touches(&target) {
                continue;
            }
            if item.open {
                lineage.unsettled.get_or_insert_with(|| {
                    format!(
                        "storage operation {} is still relocating this master or a file it was \
                         copied from; adopt it once the operation settles",
                        item.op_id
                    )
                });
            } else if !item.wrote() {
                // Reviewed or blocked before installing: it reserved a path
                // and proves nothing about a file there.
            } else if !destination.is(&target) {
                lineage.ambiguous.get_or_insert_with(|| {
                    format!(
                        "storage operation {} copied to a path that may be this master or a file \
                         it was copied from, and its identity cannot tell them apart",
                        item.op_id
                    )
                });
            } else if !file.is(&item.source)
                && !lineage.origins.iter().any(|seen| seen.is(&item.source))
            {
                lineage.origins.push(item.source.clone());
                frontier.push(item.source.clone());
            }
        }
    }
    lineage
}

/// What the records prove about the camera of the file under review.
#[derive(Debug, Default)]
struct CameraEvidence {
    /// The cameras its bytes were imported with, by exact identity.
    cameras: BTreeSet<Uuid>,
    /// Why the answer is not readable yet or not exact (a wait or refusal).
    held: Option<String>,
    /// Why the answer is contradictory.
    conflict: Option<String>,
}

impl CameraEvidence {
    /// The one proven camera, or a typed refusal. Adoption never registers a
    /// master without a camera while its records name one or cannot rule one
    /// out; `None` is the answer only for a file whose records prove none.
    fn resolve(&self, source: &ReviewedSource) -> Result<Option<Uuid>> {
        let refuse = |reason: &String| {
            scoped(
                LibraryError::SourceUnavailable(reason.clone()),
                source.relative_path.clone(),
                source.asset_id,
            )
        };
        if let Some(reason) = self.held.as_ref().or(self.conflict.as_ref()) {
            return Err(refuse(reason));
        }
        let mut cameras = self.cameras.iter();
        match (cameras.next(), cameras.next()) {
            (None, _) => Ok(None),
            (Some(one), None) => Ok(Some(*one)),
            (Some(_), Some(_)) => {
                Err(refuse(&"the imports of this master chose different cameras".to_owned()))
            }
        }
    }

    /// The invariant of the store write: the camera stored is the one proven,
    /// and a master with no camera has no record that names or could name one.
    fn require_stored(&self, stored: Option<Uuid>) -> std::result::Result<(), String> {
        let proven = self.held.is_none()
            && self.conflict.is_none()
            && self.cameras.len() <= 1
            && self.cameras.iter().next().copied() == stored;
        if proven {
            Ok(())
        } else {
            Err(format!(
                "adoption would store camera {stored:?} where the records prove {:?} (held: {:?}, \
                 conflict: {:?})",
                self.cameras, self.held, self.conflict
            ))
        }
    }
}

/// Read the camera of the file under review from the import records, keyed by
/// the asset ID (a verified remap or a case-only rename keeps the answer),
/// and failing that by exact file identity through the storage copies that
/// wrote the file. The SHA-256 must agree too, as evidence only. Another
/// scanned copy of these bytes is another file and borrows no answer. No
/// proof leaves the master matching by its header model.
async fn camera_evidence(
    conn: &mut SqliteConnection,
    source: &ReviewedSource,
) -> Result<CameraEvidence> {
    let mut evidence = CameraEvidence::default();
    let Some(asset_id) = source.asset_id else { return Ok(evidence) };
    let direct: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT json_extract(i.detail, '$.camera.chosen') FROM import_items i \
         WHERE json_extract(i.detail, '$.indexedAsset') = ?1 AND i.sha256 = ?2 \
         AND json_extract(i.detail, '$.indexed') = 1 \
         AND json_extract(i.detail, '$.camera.chosen') IS NOT NULL \
         AND EXISTS (SELECT 1 FROM cameras c \
                     WHERE c.id = json_extract(i.detail, '$.camera.chosen'))",
    )
    .bind(asset_id.to_string())
    .bind(&source.sha256)
    .fetch_all(&mut *conn)
    .await?;
    if !direct.is_empty() {
        for camera in &direct {
            evidence.cameras.insert(parse_uuid(camera)?);
        }
        return Ok(evidence);
    }
    let Some(file) = reviewed_file(conn, source).await? else { return Ok(evidence) };
    let relocations = storage_relocations(conn, &source.sha256).await?;
    let lineage = trace_lineage(&file, &relocations);
    evidence.held = lineage.unsettled.or(lineage.ambiguous);
    // The imports that landed a file with a camera answer; each is the file or
    // an origin only by the identity of the copy it landed. The file itself is
    // compared too: an import may have landed these very bytes under another
    // asset ID (a location registered again over the same folder).
    let rows: Vec<(String, Option<String>, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT json_extract(i.detail, '$.camera.chosen'), \
         json_extract(i.detail, '$.written'), l.path_key, i.destination_path \
         FROM import_items i JOIN locations l ON l.id = i.destination_location_id \
         WHERE i.sha256 = ?1 AND json_extract(i.detail, '$.indexed') = 1 \
         AND json_extract(i.detail, '$.camera.chosen') IS NOT NULL \
         AND EXISTS (SELECT 1 FROM cameras c \
                     WHERE c.id = json_extract(i.detail, '$.camera.chosen'))",
    )
    .bind(&source.sha256)
    .fetch_all(&mut *conn)
    .await?;
    for (camera, written, root, relative) in rows {
        let relative = path_from_key(&relative)?.to_path_buf()?;
        let landed = FileRef {
            identity: written.as_deref().map(from_json).transpose()?,
            path: path_from_key(&root)?.to_path_buf()?.join(&relative),
            tail: Some(relative),
        };
        for origin in std::iter::once(&file).chain(&lineage.origins) {
            if origin.is(&landed) {
                evidence.cameras.insert(parse_uuid(&camera)?);
            } else if origin.touches(&landed) {
                evidence.held.get_or_insert_with(|| {
                    "an import landed a file that may be the one this master was copied from, \
                     and its identity cannot tell them apart"
                        .to_owned()
                });
            }
        }
    }
    if evidence.cameras.len() > 1 {
        evidence.conflict =
            Some("the imports this master was copied from chose different cameras".into());
    }
    Ok(evidence)
}

/// Re-read the stored camera of the master just inserted and require it to be
/// the one the records prove, from fresh reads inside the same writer. A
/// violation is a defect, not a user error: it fails the adoption (rolling the
/// transaction back) and trips a debug assertion.
async fn verify_stored_camera(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    source: &ReviewedSource,
) -> Result<()> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT camera_id FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let stored = stored.as_deref().map(parse_uuid).transpose()?;
    let verdict = camera_evidence(conn, source).await?.require_stored(stored);
    debug_assert!(verdict.is_ok(), "{verdict:?}");
    verdict.map_err(LibraryError::PersistenceFailure)
}

/// Register the master a calibration process stored (J36 Register; D-W93):
/// one adopted review and one adopted master in one transaction, its
/// provenance naming the stored file and no raw inputs. Processing offers of
/// these bytes read adopted and sessions still waiting match again.
///
/// # Errors
/// `InvalidInput` for a destination that is not a Calibration location or
/// already holds a registered master; a persistence failure.
pub async fn register_stored(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    master: &AdoptedMaster,
) -> Result<()> {
    require_destination(&load_location(conn, review.destination.location_id).await?)?;
    require_unregistered(conn, &review.destination).await?;
    insert_review(conn, review).await?;
    sqlx::query(
        "INSERT INTO adopted_masters (id, revision, kind, location_id, path_key, fingerprint, \
         content_sha256, classification, observed, review_id, source_asset_id, provenance, \
         adopted_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, ?12)",
    )
    .bind(master.id.to_string())
    .bind(db_revision(master.revision)?)
    .bind(master.kind.as_str())
    .bind(master.location_id.to_string())
    .bind(path_key(&master.relative_path))
    .bind(to_json(&master.fingerprint)?)
    .bind(&review.source.sha256)
    .bind(to_json(&master.classification)?)
    .bind(to_json(&master.observed)?)
    .bind(review.id.to_string())
    .bind(to_json(&master.provenance)?)
    .bind(&master.provenance.adopted_at)
    .execute(&mut *conn)
    .await?;
    super::master_adopted(conn, &review.source.sha256).await?;
    Ok(())
}

/// Opening the catalog turns every Running adoption Interrupted, and settles
/// every Move to Trash still moving failed: the process ended between asking
/// the OS Trash and recording what it did, so where the copy is is unproven.
pub async fn recover_adoptions(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "UPDATE adoption_operations SET state = 'interrupted', finished_at = ?1 \
         WHERE state = 'running'",
    )
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    let interrupted = OwnCopyTrashOutcome::Failed {
        reason: ItemReason::new(
            ReasonCode::Interrupted,
            "the library closed while the copy was being moved to the Trash; review it again",
        ),
    };
    sqlx::query(
        "UPDATE own_copy_trash_attempts SET state = 'failed', outcome = ?1, finished_at = ?2 \
         WHERE state = 'moving'",
    )
    .bind(to_json(&interrupted)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Upgrade a version 37 catalog: reviews get `spent_at`, unset, so every
/// review in flight (open, with no operation, or a running, interrupted or
/// otherwise failed one) can still be confirmed or resumed. The one
/// exception is conservative: version 37 recorded a source drift as an
/// ordinary `identity_conflict` failure with `retry: review`, so an open
/// review with any failed `identity_conflict` operation is spent, at that
/// failure's time. An interruption or a registration write failure
/// (`persistence_failure`) stays retryable. `own_copy_trash_attempts` is
/// created by the schema that runs after the upgrade.
///
/// # Errors
/// A persistence failure.
pub async fn upgrade_from_37(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("ALTER TABLE adoption_reviews ADD COLUMN spent_at TEXT")
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE adoption_reviews SET spent_at = (\
             SELECT max(o.finished_at) FROM adoption_operations o \
             WHERE o.review_id = adoption_reviews.id AND o.state = 'failed' \
             AND json_extract(o.error, '$.code') = 'identity_conflict') \
         WHERE state = 'open'",
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Whether the review is spent (CAL-AC-09).
async fn review_spent(conn: &mut SqliteConnection, id: Uuid) -> Result<bool> {
    let spent: Option<Option<String>> =
        sqlx::query_scalar("SELECT spent_at FROM adoption_reviews WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(spent.flatten().is_some())
}

/// A spent review's refusal: `conflict`, scoped to the destination entry.
fn spent_refusal(review: &AdoptionReview, scope: &NativePath) -> LibraryError {
    LibraryError::Context {
        error: Box::new(conflict(review.id, review.revision)),
        scope: Some(scope.clone()),
        identity: Some(review.id),
    }
}

/// Whether a Move to Trash is moving a copy at `destination` right now.
async fn trash_moving(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<bool> {
    let moving: Option<String> = sqlx::query_scalar(
        "SELECT id FROM own_copy_trash_attempts \
         WHERE location_id = ?1 AND path_key = ?2 AND state = 'moving'",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(moving.is_some())
}

/// Whether any adoption is running into `destination` right now.
async fn adoption_running(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<bool> {
    let running: Option<String> = sqlx::query_scalar(
        "SELECT o.id FROM adoption_operations o \
         JOIN adoption_reviews r ON r.id = o.review_id \
         WHERE r.destination_location_id = ?1 AND r.destination_path_key = ?2 \
         AND o.state = 'running'",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(running.is_some())
}

async fn load_review(conn: &mut SqliteConnection, id: Uuid) -> Result<AdoptionReview> {
    let row = sqlx::query("SELECT * FROM adoption_reviews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("adoption review {id}")))?;
    Ok(AdoptionReview {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        revision: revision(row.try_get("revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        source: from_json(&row.try_get::<String, _>("source")?)?,
        classification: from_json(&row.try_get::<String, _>("classification")?)?,
        observed: from_json(&row.try_get::<String, _>("observed")?)?,
        origin: from_json(&row.try_get::<String, _>("origin")?)?,
        destination: AdoptionDestination {
            location_id: parse_uuid(&row.try_get::<String, _>("destination_location_id")?)?,
            relative_path: path_from_key(&row.try_get::<Vec<u8>, _>("destination_path_key")?)?,
        },
        created_at: row.try_get("created_at")?,
    })
}

async fn review_operations(
    conn: &mut SqliteConnection,
    review_id: Uuid,
) -> Result<Vec<AdoptionOperation>> {
    let rows = sqlx::query("SELECT * FROM adoption_operations WHERE review_id = ?1 ORDER BY rowid")
        .bind(review_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(operation_from_row).collect()
}

async fn load_operation(conn: &mut SqliteConnection, id: Uuid) -> Result<AdoptionOperation> {
    let row = sqlx::query("SELECT * FROM adoption_operations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("adoption operation {id}")))?;
    with_master(conn, operation_from_row(&row)?).await
}

async fn with_master(
    conn: &mut SqliteConnection,
    mut operation: AdoptionOperation,
) -> Result<AdoptionOperation> {
    if let Some(master) = operation.master_id {
        operation.master = Some(load_master(conn, master).await?);
    }
    Ok(operation)
}

fn operation_from_row(row: &SqliteRow) -> Result<AdoptionOperation> {
    fn json<T: serde::de::DeserializeOwned>(row: &SqliteRow, column: &str) -> Result<Option<T>> {
        row.try_get::<Option<String>, _>(column)?.as_deref().map(from_json).transpose()
    }
    Ok(AdoptionOperation {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        review_id: parse_uuid(&row.try_get::<String, _>("review_id")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        phase: from_text(&row.try_get::<String, _>("phase")?)?,
        temporary: json(row, "temporary")?,
        installed: json(row, "installed")?,
        error: json(row, "error")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
        master_id: row
            .try_get::<Option<String>, _>("master_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        master: None,
    })
}

// ---------------------------------------------------------------------------
// Test hooks
// ---------------------------------------------------------------------------

/// Faults a catalog unit test injects into the next adoption on its thread.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hook {
    /// Overwrite the installed copy's first bytes before it is re-read.
    CorruptInstalled,
    /// Stop after `installed` committed, as if the process ended there.
    InterruptAfterInstalled,
    /// Limit the writer's pages so registration hits `SQLITE_FULL`.
    FullBeforeRegister,
    /// Rewrite the source with other bytes after the copy verified, just before
    /// registration.
    ChangeSourceBeforeRegister,
}

#[cfg(test)]
thread_local! {
    static HOOK: std::cell::Cell<Option<Hook>> = const { std::cell::Cell::new(None) };
    static GATE: std::cell::RefCell<Option<Arc<Gate>>> = const { std::cell::RefCell::new(None) };
}

/// Where a confirmation can be held by a [`Gate`]: outside any transaction.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Point {
    /// After the reads and the destination check, before the writer starts
    /// the operation.
    BeforeStart,
    /// After the copy verified, before the writer registers the master.
    BeforeRegister,
}

/// Holds the first confirmation on its thread that reaches `point` until the
/// test releases it: a deterministic interleaving of two calls.
#[cfg(test)]
pub struct Gate {
    point: Point,
    pub reached: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}

#[cfg(test)]
pub fn set_gate(point: Point) -> Arc<Gate> {
    let gate = Arc::new(Gate {
        point,
        reached: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    GATE.with(|slot| *slot.borrow_mut() = Some(Arc::clone(&gate)));
    gate
}

#[cfg(test)]
async fn pause(point: Point) {
    let gate = GATE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|gate| gate.point == point) {
            slot.take()
        } else {
            None
        }
    });
    if let Some(gate) = gate {
        gate.reached.notify_one();
        gate.release.notified().await;
    }
}

#[cfg(test)]
pub fn set_hook(hook: Hook) {
    HOOK.with(|slot| slot.set(Some(hook)));
}

#[cfg(test)]
fn fire(points: &[Hook]) -> Option<Hook> {
    HOOK.with(|slot| {
        let hook = slot.get().filter(|hook| points.contains(hook));
        if hook.is_some() {
            slot.set(None);
        }
        hook
    })
}

#[cfg(test)]
fn corrupt(path: &Path) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(b"corrupted").unwrap();
    file.sync_all().unwrap();
}

#[cfg(test)]
fn rewrite(path: &Path) {
    std::fs::write(path, b"re-stacked between copy and registration").unwrap();
}

#[cfg(all(test, unix))]
mod tests {
    //! Faults only a unit test can inject: a corrupted install, an interruption
    //! after `installed` and `SQLITE_FULL` before registration. Each scenario
    //! uses real files below a temporary folder and a real no-follow probe.

    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::time::UNIX_EPOCH;

    use platevault_model::{
        AdoptionDestination, AdoptionPhase, AdoptionSource, AdoptionState, Asset, CalibrationRules,
        CaptureKey, CaptureMetadata, Classification, Evaluation, ExpectedAsset, FileIdentity,
        GroupingResult, ImageFormat, InputEvidence, InputForm, InputKind, LibraryError,
        LibraryErrorCode, LightEvidence, Location, LocationRole, MasterBasis, MasterEvidence,
        NativePath, ObservationFingerprint, OwnCopyTrashOutcome, PathSensitivity, ReasonCode,
        ScanBatch, ScanFile, ScanObservation, ScanProgress, ScanState, SessionCandidate,
        VolumeIdentity,
    };
    use sha2::{Digest, Sha256};
    use uuid::Uuid;

    use super::{set_gate, set_hook, Hook, Point};
    use crate::{Catalog, InputQuery, LocationRegistration, SourceProbe};

    fn volume() -> VolumeIdentity {
        VolumeIdentity {
            filesystem: "apfs".into(),
            stable_id: Some("adoption-test-volume".into()),
            file_ids_stable: true,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
        }
    }

    fn io(path: &Path, error: &std::io::Error) -> LibraryError {
        LibraryError::from_io(path, error)
    }

    /// The identity the product's probe records: the inode number and, on
    /// Linux, the kernel file handle.
    fn identity(path: &Path) -> Result<FileIdentity, LibraryError> {
        let metadata = std::fs::symlink_metadata(path).map_err(|error| io(path, &error))?;
        let handle = fs_file_handle_linux::of_path(path).map_err(|error| io(path, &error))?;
        let file_id = FileIdentity::unix_file_id(metadata.ino(), handle.as_deref());
        Ok(FileIdentity { volume: volume(), file_id: Some(file_id) })
    }

    /// A real no-follow probe of the temporary volume.
    struct Probe;

    impl SourceProbe for Probe {
        fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
            let metadata = std::fs::symlink_metadata(path).map_err(|error| io(path, &error))?;
            if !metadata.is_file() {
                return Err(LibraryError::InvalidInput("not a regular file".into()));
            }
            let modified = metadata.modified().map_err(|error| io(path, &error))?;
            Ok(ObservationFingerprint {
                identity: identity(path)?,
                size_bytes: metadata.len(),
                modified_ns: i128::try_from(
                    modified.duration_since(UNIX_EPOCH).unwrap().as_nanos(),
                )
                .unwrap(),
                content_sha256: None,
            })
        }
        fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
            identity(&location.path.to_path_buf()?)
        }
    }

    /// Classification only: a stack count above 1 on a flat is a master flat.
    /// Adoption never evaluates or matches, so those calls fail the test.
    struct Rules;

    impl CalibrationRules for Rules {
        fn classify(
            &self,
            effective: &CaptureMetadata,
            _relative_path: &NativePath,
        ) -> Option<Classification> {
            let flat = effective.image_type.as_deref()?.eq_ignore_ascii_case("flat");
            let count = effective.stack_count.filter(|count| *count > 1);
            flat.then(|| Classification {
                kind: InputKind::Flat,
                master: count.map(|count| MasterEvidence {
                    basis: MasterBasis::HeaderStackCount,
                    stack_count: Some(count),
                    detector: "unit".into(),
                }),
            })
        }
        fn evaluate(&self, _: InputKind, _: &LightEvidence, _: &InputEvidence) -> Evaluation {
            unreachable!("adoption evaluates no criterion")
        }
        fn match_session(
            &self,
            _: InputKind,
            _: &platevault_model::SessionLight,
            _: &[platevault_model::SessionInput],
            _: &platevault_model::WorkflowSettings,
        ) -> platevault_model::KindMatch {
            unreachable!("adoption matches no session")
        }
    }

    fn one_session(assets: &[Asset]) -> GroupingResult {
        let mut ids: Vec<Uuid> = assets.iter().map(|asset| asset.id).collect();
        ids.sort_unstable();
        GroupingResult {
            sessions: vec![SessionCandidate {
                key: CaptureKey("capture-v1|type=flat|night=2026-09-20@date-loc-noon".into()),
                asset_ids: ids,
                provisional: Vec::new(),
                date_basis: Some("date-loc-noon".into()),
                framing: None,
            }],
        }
    }

    struct Lib {
        dir: tempfile::TempDir,
        catalog: Catalog,
        calibration_root: PathBuf,
        calibration: Location,
        master: Asset,
    }

    async fn location(catalog: &Catalog, root: &Path, role: LocationRole) -> Location {
        std::fs::create_dir_all(root).unwrap();
        catalog
            .register_location(&LocationRegistration {
                name: root.file_name().unwrap().to_string_lossy().into_owned(),
                path: NativePath::from_path(root),
                role,
                identity: identity(root).unwrap(),
                volume_kind: platevault_model::VolumeKind::Local,
            })
            .await
            .unwrap()
    }

    /// A Results location with one Siril master flat whose observed header
    /// carries `history` bytes, and a Calibration location with `masters/`.
    async fn library(history: usize) -> Lib {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let results_root = dir.path().join("Processing");
        let results = location(&catalog, &results_root, LocationRole::Results).await;
        let relative = "NGC7000/output/master_flat_Ha.fit";
        let path = results_root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"SIMPLE  = T / Siril master flat, 30 frames").unwrap();
        let metadata = CaptureMetadata {
            raw: BTreeMap::from([("HISTORY".to_owned(), "x".repeat(history))]),
            image_type: Some("Flat".into()),
            filter: Some("Ha".into()),
            stack_count: Some(30),
            ..CaptureMetadata::default()
        };
        let file = ScanFile {
            relative_path: NativePath::from_path(Path::new(relative)),
            fingerprint: Probe.fingerprint(&path).unwrap(),
            format: ImageFormat::Fits,
            metadata,
        };
        let operation = catalog.begin_scan(results.id, None).await.unwrap();
        let root = Probe.root_identity(&results).unwrap();
        let progress = ScanProgress { discovered: 1, metadata_read: 1, ..ScanProgress::default() };
        let batch =
            ScanBatch { files: vec![file.clone()], issues: Vec::new(), progress: progress.clone() };
        catalog.apply_scan_batch(operation.id, &root, &batch, one_session).await.unwrap();
        let observation = ScanObservation {
            location_id: results.id,
            root_identity: root,
            files: vec![file],
            issues: Vec::new(),
            complete_scopes: vec![NativePath::UnixBytes(Vec::new())],
            incomplete_scopes: Vec::new(),
            progress,
            state: ScanState::Completed,
        };
        catalog
            .finish_scan(
                operation.id,
                &observation,
                |location| Probe.root_identity(location),
                one_session,
            )
            .await
            .unwrap();
        let calibration_root = dir.path().join("Calibration");
        let calibration = location(&catalog, &calibration_root, LocationRole::Calibration).await;
        std::fs::create_dir_all(calibration_root.join("masters")).unwrap();
        let master = catalog.location_assets(results.id).await.unwrap().remove(0);
        Lib { dir, catalog, calibration_root, calibration, master }
    }

    fn source(asset: &Asset) -> AdoptionSource {
        AdoptionSource::Asset {
            asset_id: asset.id,
            expected: ExpectedAsset {
                asset_id: asset.id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint.clone(),
            },
        }
    }

    fn into(lib: &Lib, name: &str) -> AdoptionDestination {
        AdoptionDestination {
            location_id: lib.calibration.id,
            relative_path: NativePath::from_path(&Path::new("masters").join(name)),
        }
    }

    fn sha_of(path: &Path) -> String {
        hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
    }

    async fn masters(catalog: &Catalog) -> usize {
        let operations =
            catalog.list_adoptions(Some(AdoptionState::Completed), 0, 0).await.unwrap();
        operations.iter().filter(|operation| operation.master.is_some()).count()
    }

    async fn reopen(lib: Lib) -> Lib {
        let Lib { dir, catalog, calibration_root, calibration, master } = lib;
        catalog.close().await.unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        Lib { dir, catalog, calibration_root, calibration, master }
    }

    #[tokio::test]
    async fn a_corrupted_install_fails_names_the_copy_and_blocks_a_retry() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::CorruptInstalled);
        let operation = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();

        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        assert_eq!(
            (operation.state, operation.phase),
            (AdoptionState::Failed, AdoptionPhase::Installed)
        );
        assert!(operation.master.is_none() && operation.master_id.is_none());
        let error = operation.error.clone().unwrap();
        assert_eq!(error.code, LibraryErrorCode::IdentityConflict, "{error:?}");
        assert_eq!(error.scope, Some(NativePath::from_path(&copy)), "the installed copy is named");
        assert!(operation.installed.is_some(), "the installed copy is recorded");
        assert!(copy.exists(), "the installed copy is left in place");
        assert_eq!(masters(&lib.catalog).await, 0, "nothing is registered");

        let corrupted = std::fs::read(&copy).unwrap();
        let retry = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(retry.code(), LibraryErrorCode::IdentityConflict, "{retry}");
        assert!(retry.to_string().contains("no longer hashes"), "{retry}");
        assert_eq!(std::fs::read(&copy).unwrap(), corrupted, "the retry replaced nothing");
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    #[tokio::test]
    async fn an_interrupted_adoption_resumes_by_recorded_identity_and_registers_once() {
        let lib = library(16).await;
        let source_sha =
            sha_of(&lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit"));
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::InterruptAfterInstalled);
        let stopped =
            lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert!(matches!(stopped, LibraryError::Canceled), "{stopped}");

        let lib = reopen(lib).await;
        let interrupted =
            lib.catalog.list_adoptions(Some(AdoptionState::Interrupted), 0, 0).await.unwrap();
        assert_eq!(interrupted.len(), 1, "opening the catalog interrupts the running adoption");
        assert_eq!(interrupted[0].phase, AdoptionPhase::Installed);
        let installed =
            interrupted[0].installed.clone().expect("the installed identity is recorded");
        assert!(interrupted[0].finished_at.is_some());

        let operation = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(
            (operation.state, operation.phase),
            (AdoptionState::Completed, AdoptionPhase::Registered)
        );
        assert_eq!(
            operation.installed.as_ref(),
            Some(&installed),
            "resumed by the recorded identity"
        );
        assert!(operation.temporary.is_none(), "the resume copied nothing");
        let master = operation.master.unwrap();
        assert_eq!(master.fingerprint.identity, installed.identity);
        assert_eq!(master.fingerprint.content_sha256.as_deref(), Some(source_sha.as_str()));
        assert_eq!(masters(&lib.catalog).await, 1, "registered exactly once");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_destination_replaced_after_an_interruption_is_refused() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::InterruptAfterInstalled);
        lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        let lib = reopen(lib).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let bytes = std::fs::read(&copy).unwrap();
        // The deleted copy stays open so ext4/XFS cannot hand its inode to the
        // replacement; that reuse is a documented residual not covered here.
        let _held = std::fs::File::open(&copy).unwrap();
        std::fs::remove_file(&copy).unwrap();
        std::fs::write(&copy, &bytes).unwrap();

        let error = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::IdentityConflict, "{error}");
        assert_eq!(error.response(None, None).scope, Some(NativePath::from_path(&copy)));
        assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the other file is left as it was");
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// The observed header is large enough that the master row needs new pages.
    #[tokio::test]
    async fn sqlite_full_before_registration_records_failure_and_registers_nothing() {
        let lib = library(400_000).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::FullBeforeRegister);
        let error = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::PersistenceFailure, "{error}");

        let lib = reopen(lib).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let failed = lib.catalog.list_adoptions(Some(AdoptionState::Failed), 0, 0).await.unwrap();
        assert_eq!(failed.len(), 1, "the operation reads failed after reopen");
        assert_eq!(failed[0].phase, AdoptionPhase::Verified);
        assert_eq!(failed[0].error.as_ref().unwrap().scope, Some(NativePath::from_path(&copy)));
        assert!(copy.exists(), "the installed copy is left in place");
        assert_eq!(masters(&lib.catalog).await, 0, "no master row after reopen");

        let retried = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(
            retried.state,
            AdoptionState::Completed,
            "an unlimited retry resumes and registers"
        );
        assert_eq!(masters(&lib.catalog).await, 1);
    }

    /// CAL-AC-09: source bytes that change after the copy verified but before
    /// registration block adoption. The drifted source and the verified copy are
    /// named, the copy stays unregistered and is offered nowhere, and the review
    /// never registers while the source differs from its reviewed digest.
    #[tokio::test]
    async fn source_drift_between_copy_and_registration_registers_nothing() {
        let lib = library(16).await;
        let source_path = lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit");
        let reviewed_sha = sha_of(&source_path);
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::ChangeSourceBeforeRegister);
        let operation = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(
            (operation.state, operation.phase),
            (AdoptionState::Failed, AdoptionPhase::Verified),
            "{operation:?}"
        );
        assert!(operation.master.is_none());
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let error = operation.error.expect("the drift is recorded");
        assert_eq!(error.code, LibraryErrorCode::IdentityConflict, "{error:?}");
        assert_eq!(error.scope, Some(NativePath::from_path(&copy)), "the copy is named");
        assert_eq!(operation.review_id, review.id, "the review names the drifted source");
        assert!(operation.installed.is_some(), "the verified copy is recorded, not registered");
        assert_eq!(sha_of(&copy), reviewed_sha, "the verified copy stays in place");
        assert_eq!(masters(&lib.catalog).await, 0, "nothing is registered");
        let query = InputQuery { form: Some(InputForm::Master), ..InputQuery::default() };
        assert!(
            lib.catalog.calibration_inputs(&query, &Rules).await.unwrap().is_empty(),
            "no copy is offered for reuse"
        );

        let retried =
            lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(
            retried.code(),
            LibraryErrorCode::Conflict,
            "a new review is required: {retried}"
        );
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// CAL-AC-09: restoring the source bytes after a drift failure does not
    /// revive the review. The retry is refused as spent, naming the leftover
    /// copy, and registers nothing. A new review of the destination is refused
    /// naming the copy as `PlateVault`'s own (CAL-AC-08); once the copy is gone,
    /// that review copies, verifies and registers.
    #[tokio::test]
    async fn restoring_the_source_after_drift_does_not_revive_the_review() {
        let lib = library(16).await;
        let source_path = lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit");
        let original = std::fs::read(&source_path).unwrap();
        let modified = std::fs::metadata(&source_path).unwrap().modified().unwrap();
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::ChangeSourceBeforeRegister);
        let failed = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(failed.state, AdoptionState::Failed, "{failed:?}");
        std::fs::write(&source_path, &original).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source_path)
            .unwrap()
            .set_modified(modified)
            .unwrap();

        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let retry = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(retry.code(), LibraryErrorCode::Conflict, "{retry}");
        assert_eq!(retry.response(None, None).scope, Some(NativePath::from_path(&copy)));
        assert_eq!(masters(&lib.catalog).await, 0, "nothing is registered");
        let query = InputQuery { form: Some(InputForm::Master), ..InputQuery::default() };
        assert!(lib.catalog.calibration_inputs(&query, &Rules).await.unwrap().is_empty());
        assert_eq!(sha_of(&copy), sha_of(&source_path), "the copy stays, unregistered");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 1);

        let own = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap_err();
        assert_eq!(own.code(), LibraryErrorCode::OwnCopy, "{own}");
        let response = own.response(None, None);
        assert_eq!(response.identity, Some(failed.id), "the operation that left it");
        assert_eq!(response.scope, Some(NativePath::from_path(&copy)));
        let basis = lib.catalog.own_copy_basis(failed.id).await.unwrap();
        assert_eq!(basis.installed, failed.installed.clone().unwrap());
        assert_eq!(basis.sha256, review.source.sha256);

        std::fs::remove_file(&copy).unwrap();
        let fresh = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        let adopted = lib.catalog.adopt_master(fresh.id, fresh.revision, Probe).await.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:?}");
        assert_eq!(masters(&lib.catalog).await, 1);
        assert_eq!(sha_of(&copy), sha_of(&source_path));
        let gone = lib.catalog.own_copy_basis(failed.id).await.unwrap_err();
        assert_eq!(gone.code(), LibraryErrorCode::IdentityConflict, "{gone}");
    }

    /// CAL-AC-08: a review taken while the destination was free is refused at
    /// confirmation when `PlateVault`'s own copy has since taken the path, and
    /// an unrelated file there stays an ordinary occupant.
    #[tokio::test]
    async fn confirming_over_an_own_copy_is_refused_as_such_and_replaces_nothing() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let first = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        let second = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::ChangeSourceBeforeRegister);
        let failed = lib.catalog.adopt_master(first.id, first.revision, Probe).await.unwrap();
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let bytes = std::fs::read(&copy).unwrap();

        let refused =
            lib.catalog.adopt_master(second.id, second.revision, Probe).await.unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::OwnCopy, "{refused}");
        assert_eq!(refused.response(None, None).identity, Some(failed.id));
        assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy is never overwritten");
        assert_eq!(masters(&lib.catalog).await, 0);

        std::fs::remove_file(&copy).unwrap();
        std::fs::write(&copy, b"someone else's master").unwrap();
        let other = lib.catalog.adopt_master(second.id, second.revision, Probe).await.unwrap_err();
        assert_eq!(other.code(), LibraryErrorCode::IdentityConflict, "{other}");
        assert_eq!(std::fs::read(&copy).unwrap(), b"someone else's master");
    }

    /// Hold `call` at its gate: it is polled until it reaches the gate's point
    /// and then waits there, outside any transaction, for `gate.release`.
    async fn hold<F: std::future::Future + Unpin>(gate: &super::Gate, call: &mut F)
    where
        F::Output: std::fmt::Debug,
    {
        tokio::select! {
            biased;
            () = gate.reached.notified() => {}
            done = call => panic!("the call finished before its gate: {done:?}"),
        }
    }

    /// An interrupted adoption with its installed copy at the destination,
    /// after a reopen: what both a resume and a Move to Trash may act on.
    async fn interrupted(lib: Lib) -> (Lib, platevault_model::AdoptionReview, Uuid) {
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        set_hook(Hook::InterruptAfterInstalled);
        lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        let lib = reopen(lib).await;
        let operation =
            lib.catalog.list_adoptions(Some(AdoptionState::Interrupted), 0, 0).await.unwrap();
        assert_eq!(operation.len(), 1);
        let id = operation[0].id;
        (lib, review, id)
    }

    fn reason_code(outcome: Option<&OwnCopyTrashOutcome>) -> Option<ReasonCode> {
        match outcome? {
            OwnCopyTrashOutcome::Moved => None,
            OwnCopyTrashOutcome::Refused { reason } | OwnCopyTrashOutcome::Failed { reason } => {
                Some(reason.code)
            }
        }
    }

    /// CAL-AC-09: two confirmations of one review overlap. The later one read
    /// the review before the earlier one recorded a source drift; it is held
    /// after its reads until that drift is committed, and the writer then
    /// refuses it as spent: it starts no operation.
    #[tokio::test]
    async fn a_confirmation_admitted_before_a_drift_cannot_start_after_it() {
        let lib = library(16).await;
        let destination = into(&lib, "master_flat_Ha.fit");
        let review = lib
            .catalog
            .review_adoption(&source(&lib.master), &destination, &Rules, Probe)
            .await
            .unwrap();
        let gate = set_gate(Point::BeforeStart);
        let mut late = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe));
        hold(&gate, &mut late).await;

        set_hook(Hook::ChangeSourceBeforeRegister);
        let drifted = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(drifted.state, AdoptionState::Failed, "{drifted:?}");

        gate.release.notify_one();
        let refused = late.await.unwrap_err();
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        assert_eq!(refused.code(), LibraryErrorCode::Conflict, "{refused}");
        assert_eq!(refused.response(None, None).scope, Some(NativePath::from_path(&copy)));
        let operations = lib.catalog.list_adoptions(None, 0, 0).await.unwrap();
        assert_eq!(operations.len(), 1, "the held confirmation started no operation");
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// CAL-AC-09 across restarts: a restart mid-adoption leaves the review
    /// resumable, a drift on that resume spends it, and the review stays spent
    /// after the next restart, with the source bytes restored.
    #[tokio::test]
    async fn a_review_spent_after_a_restart_stays_spent_after_the_next() {
        let lib = library(16).await;
        let source_path = lib.dir.path().join("Processing/NGC7000/output/master_flat_Ha.fit");
        let original = std::fs::read(&source_path).unwrap();
        let modified = std::fs::metadata(&source_path).unwrap().modified().unwrap();
        let (lib, review, _) = Box::pin(interrupted(lib)).await;

        set_hook(Hook::ChangeSourceBeforeRegister);
        let resumed = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(resumed.state, AdoptionState::Failed, "the resume ran, then drift: {resumed:?}");
        assert!(resumed.temporary.is_none(), "it resumed the installed copy");

        let lib = reopen(lib).await;
        std::fs::write(&source_path, &original).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&source_path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let retry = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(retry.code(), LibraryErrorCode::Conflict, "{retry}");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 2);
        assert_eq!(masters(&lib.catalog).await, 0);
    }

    /// CAL-FR-07: a Move to Trash admitted first holds the copy's destination.
    /// The interrupted adoption's resume is refused and starts no operation,
    /// as is a second Move to Trash, which records its refusal. Once the move
    /// is recorded, the resume copies afresh and registers a file that exists.
    #[tokio::test]
    async fn a_move_to_trash_in_flight_refuses_the_resume_it_races() {
        let (lib, review, operation) = Box::pin(interrupted(library(16).await)).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let (attempt, basis) = lib.catalog.begin_own_copy_trash(operation).await.unwrap();
        assert_eq!(basis.operation_id, operation);

        let resume = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap_err();
        assert_eq!(resume.code(), LibraryErrorCode::Conflict, "{resume}");
        assert_eq!(lib.catalog.list_adoptions(None, 0, 0).await.unwrap().len(), 1);
        let second = lib.catalog.begin_own_copy_trash(operation).await.unwrap_err();
        assert_eq!(second.code(), LibraryErrorCode::Conflict, "{second}");

        std::fs::remove_file(&copy).unwrap();
        lib.catalog.settle_own_copy_trash(attempt, &OwnCopyTrashOutcome::Moved).await.unwrap();
        let attempts = lib.catalog.own_copy_trash_attempts(operation).await.unwrap();
        assert_eq!(attempts.len(), 2, "{attempts:?}");
        assert_eq!(attempts[0].outcome, Some(OwnCopyTrashOutcome::Moved));
        assert_eq!(reason_code(attempts[1].outcome.as_ref()), Some(ReasonCode::Protected));
        assert!(attempts.iter().all(|attempt| attempt.finished_at.is_some()));

        let adopted = lib.catalog.adopt_master(review.id, review.revision, Probe).await.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:?}");
        assert!(adopted.temporary.is_some(), "copied afresh, not resumed");
        assert_eq!(sha_of(&copy), review.source.sha256, "the registered file exists");
    }

    /// CAL-FR-07: an adoption admitted first holds the destination. A Move to
    /// Trash asked while it registers the copy is refused and recorded; the
    /// copy registers in place, and a later Move to Trash is refused as a
    /// registered master's.
    #[tokio::test]
    async fn a_move_to_trash_is_refused_while_the_resume_registers_the_copy() {
        let (lib, review, operation) = Box::pin(interrupted(library(16).await)).await;
        let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
        let gate = set_gate(Point::BeforeRegister);
        let mut resume = Box::pin(lib.catalog.adopt_master(review.id, review.revision, Probe));
        hold(&gate, &mut resume).await;

        let refused = lib.catalog.begin_own_copy_trash(operation).await.unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::Conflict, "{refused}");
        assert_eq!(refused.response(None, None).scope, Some(NativePath::from_path(&copy)));

        gate.release.notify_one();
        let adopted = resume.await.unwrap();
        assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:?}");
        assert!(copy.exists(), "the registered master's file is in place");
        let late = lib.catalog.begin_own_copy_trash(operation).await.unwrap_err();
        assert_eq!(late.code(), LibraryErrorCode::IdentityConflict, "{late}");
        let attempts = lib.catalog.own_copy_trash_attempts(operation).await.unwrap();
        assert_eq!(attempts.len(), 2, "{attempts:?}");
        assert!(attempts
            .iter()
            .all(|attempt| reason_code(attempt.outcome.as_ref()) == Some(ReasonCode::Protected)));
    }

    /// STO-FR-05: a restart between asking the OS Trash and recording its
    /// outcome records the attempt failed, interrupted, and frees the copy's
    /// destination for a new attempt.
    #[tokio::test]
    async fn a_move_to_trash_cut_by_a_restart_reads_failed_and_frees_the_copy() {
        let (lib, _, operation) = Box::pin(interrupted(library(16).await)).await;
        lib.catalog.begin_own_copy_trash(operation).await.unwrap();
        let lib = reopen(lib).await;
        let attempts = lib.catalog.own_copy_trash_attempts(operation).await.unwrap();
        assert_eq!(attempts.len(), 1);
        assert!(
            matches!(&attempts[0].outcome, Some(OwnCopyTrashOutcome::Failed { reason })
                if reason.code == ReasonCode::Interrupted),
            "{attempts:?}"
        );
        lib.catalog.begin_own_copy_trash(operation).await.unwrap();
    }
}
