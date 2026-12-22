// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Scan lifecycle: begin, batch, finish and abort of a scan operation.

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Record a Running scan of the location (or a relative subtree).
    ///
    /// # Errors
    /// `InvalidInput` for an escaping scope, a retired location or when a scan is
    /// already running.
    pub async fn begin_scan(
        &self,
        location_id: Uuid,
        scope: Option<NativePath>,
    ) -> Result<ScanOperation> {
        let id = Uuid::new_v4();
        let operation = write_txn!(self, |conn| {
            let location = load_location(conn, location_id).await?;
            require_active(&location, "rescanned")?;
            let scope = scope.unwrap_or_else(|| root_scope(&location.path));
            scope
                .relative_path()
                .map_err(|error| scoped(error, scope.clone(), Some(location_id)))?;
            if running_operation(conn, location_id).await?.is_some() {
                return Err(LibraryError::InvalidInput(
                    "a scan is already running for this location".into(),
                ));
            }
            insert_operation(conn, id, &location, &scope).await?;
            load_operation(conn, id).await?
        });
        Ok(operation)
    }

    /// Record a Running scan that also rehashes every asset holding a bound digest.
    ///
    /// A scan hashes only decided, aliased and Trashed frames: stats that equal the
    /// recorded ones keep any other frame's digest, so a rewrite that restores size,
    /// mtime and file id leaves it bound to bytes that are gone. This scan hashes
    /// those frames too, and a digest that differs replaces the bound one through
    /// the usual refresh, which records the observation, links the copies that
    /// shared the old bytes and invalidates inferences made on them. Its progress
    /// counts every frame it reads. An interruption leaves the unread frames marked
    /// pending, and the next scan resumes them: a frame already verified since the
    /// run began is kept unless a scan found it Missing or Unreadable since, one
    /// verified earlier is read again, and a verification begun after a scan of the
    /// whole location ended the run reads every frame afresh. The mark lives only
    /// for this operation.
    ///
    /// The frames it will read are marked pending, and the run begun, in the
    /// transaction that follows the begin, before any file is read: a scan lost
    /// before its first batch commits still leaves them owed to the next one. A
    /// location that is not available is armed by its first readable pass instead.
    ///
    /// # Errors
    /// As [`Self::begin_scan`].
    pub async fn begin_content_verify_scan(
        &self,
        location_id: Uuid,
        scope: Option<NativePath>,
    ) -> Result<ScanOperation> {
        let operation = self.begin_scan(location_id, scope).await?;
        self.marks().entry(operation.id).or_default().verify_content = true;
        match self.arm_verify_scan(operation.id, location_id).await {
            Ok(armed) => Ok(armed),
            Err(error) => {
                let _ = self.abort_scan(operation.id, ScanState::Failed, &error.to_string()).await;
                self.end_scan_marks(operation.id);
                Err(error)
            }
        }
    }

    async fn arm_verify_scan(
        &self,
        operation_id: Uuid,
        location_id: Uuid,
    ) -> Result<ScanOperation> {
        Ok(write_txn!(self, |conn| {
            let location = load_location(conn, location_id).await?;
            if location.availability == Availability::Available {
                let op = load_operation_row(conn, operation_id).await?;
                if let Some(counts) = arm_verification(conn, &op, true).await? {
                    self.record_counts(op.id, counts);
                }
            }
            load_operation(conn, operation_id).await?
        }))
    }

    /// Let the operation's content hashing stop between files once `canceled` is
    /// set, so a cancellation does not wait for the rest of a batch to be read.
    /// The binding ends with the operation.
    pub fn watch_cancel(&self, operation_id: Uuid, canceled: Arc<AtomicBool>) {
        self.marks().entry(operation_id).or_default().canceled = Some(canceled);
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, ScanMarks>> {
        self.content_verify.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn verifies_content(&self, operation_id: Uuid) -> bool {
        self.marks().get(&operation_id).is_some_and(|marks| marks.verify_content)
    }

    fn cancel_flag(&self, operation_id: Uuid) -> Option<Arc<AtomicBool>> {
        self.marks().get(&operation_id).and_then(|marks| marks.canceled.clone())
    }

    /// The frames the operation's progress counts. An arm or batch whose
    /// transaction rolls back leaves them as they were; the arm then runs again.
    fn record_counts(&self, operation_id: Uuid, counts: RunCounts) {
        self.marks().entry(operation_id).or_default().counts = counts;
    }

    /// shortcut: held in memory with the other scan marks, so a catalog reopened
    /// mid-scan revokes no keep and may count a return twice (never another
    /// frame's keep); persist it if a scan ever outlives its catalog.
    fn run_counts(&self, operation_id: Uuid) -> RunCounts {
        self.marks().get(&operation_id).map(|marks| marks.counts.clone()).unwrap_or_default()
    }

    /// The operation reached a terminal state: its marks end.
    fn end_scan_marks(&self, operation_id: Uuid) {
        self.marks().remove(&operation_id);
    }

    /// Record a new scan of a failed scope; uncertain scopes never imply Missing.
    /// The root is a valid scope: a full scan a restart stopped retries it whole
    /// (spec 063 FR-039).
    ///
    /// # Errors
    /// As [`Self::begin_scan`]: `InvalidInput` for an escaping path or a running scan.
    pub async fn retry_scope(&self, location_id: Uuid, scope: NativePath) -> Result<ScanOperation> {
        self.begin_scan(location_id, Some(scope)).await
    }

    /// Persist one progressive scan batch and regroup the touched assets.
    ///
    /// `root_identity` is observed immediately before this call; it is compared in
    /// the transaction with the location record and the scan's begin snapshot, and
    /// never written back. A mismatch commits only the downgrade (incomplete scope,
    /// issue, location availability) and refuses the batch.
    ///
    /// # Errors
    /// `IdentityConflict`/`SourceUnavailable` with location context on a root mismatch;
    /// `InvalidInput` for files outside the operation scope or invalid issues.
    pub async fn apply_scan_batch<G>(
        &self,
        operation_id: Uuid,
        root_identity: &FileIdentity,
        batch: &ScanBatch,
        mut grouping: G,
    ) -> Result<ScanOperation>
    where
        G: Grouping,
    {
        let files: Vec<&ScanFile> = batch.files.iter().collect();
        let issues: Vec<&ScanIssue> = batch.issues.iter().collect();
        let digests = self.decided_digests(operation_id, &files).await?;
        let mut writer = self.writer().await?;
        let mut txn = writer.begin_with("BEGIN IMMEDIATE").await?;
        let op = load_operation_row(&mut txn, operation_id).await?;
        require_running(&op)?;
        let location = load_location(&mut txn, op.location_id).await?;
        if let Err(error) = verify_root(&location, &op, root_identity) {
            downgrade(&mut txn, &op, &location, &error).await?;
            txn.commit().await?;
            drop(writer);
            return Err(scoped(error, location.path, Some(location.id)));
        }
        let mut counts = match arm_verification(&mut txn, &op, self.verifies_content(op.id)).await?
        {
            Some(armed) => armed,
            None => self.run_counts(op.id),
        };
        let changed =
            observe_batch(&mut txn, &op, &location, &files, &issues, &digests, &mut counts).await?;
        let recorded = load_operation_row(&mut txn, op.id).await?.progress;
        record_progress(&mut txn, op.id, &walked_progress(&recorded, &batch.progress)).await?;
        regroup(&mut txn, &changed.regroup, &changed.before, &mut grouping, Cause::Scan(op.id))
            .await?;
        invalidate_inferences(&mut txn, &changed.evidence).await?;
        mark_location_observed(&mut txn, location.id).await?;
        let status = load_operation(&mut txn, op.id).await?;
        txn.commit().await?;
        drop(writer);
        self.record_counts(op.id, counts);
        Ok(status)
    }

    /// Persist the terminal observation and reconcile provable absence.
    ///
    /// `root_check` revalidates the root inside this transaction. Missing is recorded
    /// only for Completed/Partial observations whose identity was verified for every
    /// batch, under a complete scope and outside every incomplete or issue scope.
    /// Files and issues this operation's batches already applied are not read,
    /// hashed or recorded again; the batch proof stands for this scan.
    ///
    /// # Errors
    /// Root mismatch errors after committing the downgrade; `InvalidInput` for a
    /// Running observation or another location's observation.
    pub async fn finish_scan<R, G>(
        &self,
        operation_id: Uuid,
        observation: &ScanObservation,
        mut root_check: R,
        mut grouping: G,
    ) -> Result<ScanOperation>
    where
        R: FnMut(&Location) -> Result<FileIdentity>,
        G: Grouping,
    {
        if observation.state == ScanState::Running {
            return Err(LibraryError::InvalidInput("final observation must be terminal".into()));
        }
        let pending = self.unapplied(operation_id, observation).await?;
        let digests = self.decided_digests(operation_id, &pending.files).await?;
        let mut writer = self.writer().await?;
        let mut txn = writer.begin_with("BEGIN IMMEDIATE").await?;
        let op = load_operation_row(&mut txn, operation_id).await?;
        require_running(&op)?;
        if observation.location_id != op.location_id {
            return Err(LibraryError::InvalidInput(
                "observation belongs to another location".into(),
            ));
        }
        let location = load_location(&mut txn, op.location_id).await?;
        let verified = root_check(&location).and_then(|current| {
            verify_root(&location, &op, &current)?;
            verify_root(&location, &op, &observation.root_identity)?;
            Ok(root_proven(&location.identity, &current)
                && root_proven(&location.identity, &observation.root_identity))
        });
        let outcome = match verified {
            Ok(proven) => {
                let finish = FinishInput {
                    observation,
                    pending: &pending,
                    digests: &digests,
                    verify_content: self.verifies_content(op.id),
                    counts: self.run_counts(op.id),
                    proven,
                };
                finish_verified(&mut txn, &op, &location, finish, &mut grouping).await?;
                Ok(())
            }
            Err(error) => {
                downgrade(&mut txn, &op, &location, &error).await?;
                finish_unverified(&mut txn, &op, observation, &self.run_counts(op.id)).await?;
                Err(scoped(error, location.path.clone(), Some(location.id)))
            }
        };
        let status = load_operation(&mut txn, op.id).await?;
        txn.commit().await?;
        drop(writer);
        self.end_scan_marks(op.id);
        outcome.map(|()| status)
    }

    /// Terminate a Running scan as Failed or Canceled with a durable reason.
    ///
    /// The reason is recorded on the operation scope only; the location and its
    /// assets keep their state. A Failed scope on an available location reads as
    /// Unreadable, a known location failure (Offline, `IdentityConflict`) is kept,
    /// and a cancellation makes no availability claim about its scope.
    ///
    /// # Errors
    /// `InvalidInput` for another state, an empty reason or a finished scan.
    pub async fn abort_scan(
        &self,
        operation_id: Uuid,
        state: ScanState,
        reason: &str,
    ) -> Result<ScanOperation> {
        if !matches!(state, ScanState::Failed | ScanState::Canceled) {
            return Err(LibraryError::InvalidInput(
                "abort state must be Failed or Canceled".into(),
            ));
        }
        let reason = valid_reason(reason)?;
        let counts = self.run_counts(operation_id);
        let operation = write_txn!(self, |conn| {
            let op = load_operation_row(conn, operation_id).await?;
            require_running(&op)?;
            let location = load_location(conn, op.location_id).await?;
            let availability = match (state, location.availability) {
                (ScanState::Failed, Availability::Available) => Availability::Unreadable,
                (_, availability) => availability,
            };
            add_issue(conn, op.id, &op.scope, reason, availability, ScanIssueKind::Note).await?;
            let mut incomplete = op.incomplete.clone();
            push_unique(&mut incomplete, op.scope.clone());
            let progress = uncount_departed(conn, &counts, op.progress.clone()).await?;
            finalize_operation(conn, op.id, state, &progress, &[], &incomplete).await?;
            load_operation(conn, op.id).await?
        });
        self.end_scan_marks(operation_id);
        Ok(operation)
    }

    /// # Errors
    /// `NotFound` for an unknown operation.
    pub async fn scan_status(&self, operation_id: Uuid) -> Result<ScanOperation> {
        let mut conn = self.reader().await?;
        read_operation(&mut conn, operation_id, || async {}).await
    }

    /// Durable Activity operations, newest first, including interrupted scans.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_operations(
        &self,
        location_id: Option<Uuid>,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ScanOperation>> {
        let mut conn = self.reader().await?;
        read_operations(&mut conn, location_id, offset, limit, || async {}).await
    }

    /// Hash reviewed frames of a batch off the writer lock, bound to their observation,
    /// plus Unreviewed copies whose recorded digest carries a decided copy's decision
    /// in another location (D16): their bytes decide whether that decision applies.
    /// A file at a Trashed frame's recorded path is hashed too: only its digest can
    /// return the frame (LIB-FR-18).
    ///
    /// The reviewed asset is found exactly as the transaction will find it, including
    /// a single case/normalization variant on insensitive volumes; the live observed
    /// path is hashed. Ambiguous variants are refused in the transaction instead.
    /// A rehash the location's unfinished run already completed is kept while the
    /// observation is unchanged, so a resumed scan hashes only the remaining files
    /// (LIB-FR-19).
    async fn decided_digests(&self, operation_id: Uuid, files: &[&ScanFile]) -> Result<DigestMap> {
        let mut conn = self.reader().await?;
        let op = load_operation_row(&mut conn, operation_id).await?;
        let location = load_location(&mut conn, op.location_id).await?;
        let run = rehash_run(&mut conn, &op).await?;
        let verify = self.verifies_content(operation_id);
        let mut work = Vec::new();
        for file in files.iter().copied() {
            let matched =
                find_asset(&mut conn, &location, &file.relative_path, &file.fingerprint, op.id)
                    .await?;
            let AssetMatch::Existing(asset) = &matched else {
                continue;
            };
            // Another volume is a recorded issue of the observation, not a read.
            if !same_volume(&file.fingerprint.identity.volume, &location.identity.volume) {
                continue;
            }
            let trashed = asset.availability == Availability::Trashed;
            let returning = restore_needs_read(asset);
            let rehash = !trashed
                && (asset.quality != Quality::Unreviewed
                    || asset.verification_pending
                    || (verify && asset.fingerprint.content_sha256.is_some())
                    || aliased_copy(&mut conn, asset).await?);
            if trashed
                || returning
                || (rehash && !(rehash_kept(asset, run) && unchanged_observation(asset, file)))
            {
                let key = path_key(&file.relative_path);
                work.push((key, file.relative_path.clone(), file.fingerprint.clone()));
            }
        }
        drop(conn);
        if work.is_empty() {
            return Ok(HashMap::new());
        }
        let root = SourceRoot::new(location)?;
        let canceled = self.cancel_flag(operation_id);
        blocking(move || {
            let mut digests = HashMap::with_capacity(work.len());
            for (key, relative, fingerprint) in work {
                // Between files: the rest of a batch on a slow share is not read for a
                // scan that was canceled. A file left unread records no digest, as an
                // unreadable one does.
                if canceled.as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                    break;
                }
                let digest = relative
                    .relative_path()
                    .and_then(|relative| hash_observed(&root, &relative, &fingerprint));
                digests.insert(key, digest);
            }
            Ok(digests)
        })
        .await
    }

    /// The part of a terminal observation this operation's batches have not
    /// applied. A file is applied when its asset holds this operation's observation
    /// with the same fingerprint, format and metadata, or when the operation already
    /// recorded an issue at its exact path; an issue is applied when the operation
    /// already recorded it.
    async fn unapplied<'a>(
        &self,
        operation_id: Uuid,
        observation: &'a ScanObservation,
    ) -> Result<Pending<'a>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(asset_sql!("WHERE a.last_operation_id = ?1"))
            .bind(operation_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
        let mut applied = HashMap::with_capacity(rows.len());
        for row in &rows {
            let asset = asset_from_row(row)?;
            applied.insert(path_key(&asset.relative_path), asset);
        }
        let recorded = sqlx::query(
            "SELECT path_key, reason, availability FROM scan_issues WHERE operation_id = ?1",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        drop(conn);
        let mut issue_paths = HashSet::with_capacity(recorded.len());
        let mut recorded_issues = HashSet::with_capacity(recorded.len());
        for row in &recorded {
            let key: Vec<u8> = row.try_get("path_key")?;
            let reason: String = row.try_get("reason")?;
            let availability: String = row.try_get("availability")?;
            recorded_issues.insert((key.clone(), reason, availability));
            issue_paths.insert(key);
        }
        let files = observation
            .files
            .iter()
            .filter(|file| {
                let key = path_key(&file.relative_path);
                let proven = applied.get(&key).is_some_and(|asset| {
                    asset.format == file.format
                        && asset.observed == file.metadata
                        && fingerprint_matches(&asset.fingerprint, &file.fingerprint)
                });
                !proven && !issue_paths.contains(&key)
            })
            .collect();
        let mut issues = Vec::new();
        for issue in &observation.issues {
            let recorded = (
                path_key(&issue.relative_path),
                issue.reason.clone(),
                to_text(&issue.availability)?,
            );
            if !recorded_issues.contains(&recorded) {
                issues.push(issue);
            }
        }
        Ok(Pending { files, issues })
    }
}
