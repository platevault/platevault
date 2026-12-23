// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    pub(super) async fn run<P: SourceProbe>(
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
    pub(super) async fn copy<P: SourceProbe>(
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

    pub(super) async fn record_phase(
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
    pub(super) async fn fail(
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
