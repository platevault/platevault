// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// The current digest an import may be checked against: known, with no rehash
/// owed.
pub(super) fn trusted_digest<'a>(asset: &Asset, identity: &'a ContentIdentity) -> Option<&'a str> {
    identity.current_digest.as_deref().filter(|_| !asset.verification_pending)
}

/// The durable identities of `ids`. An asset no observation has touched yet
/// (no row: an upgraded catalog, or a frame indexed since) is at epoch 0 with
/// the digest its asset row last bound, the trust the catalog had before the
/// identity table.
pub async fn identities(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, ContentIdentity>> {
    let rows = sqlx::query(
        "SELECT a.id AS asset_id, COALESCE(i.epoch, 0) AS epoch, \
         CASE WHEN i.asset_id IS NULL THEN a.content_sha256 ELSE i.current_digest END \
         AS current_digest, COALESCE(i.pending, 0) AS pending \
         FROM assets a LEFT JOIN asset_identity i ON i.asset_id = a.id \
         WHERE a.id IN (SELECT value FROM json_each(?1))",
    )
    .bind(json_ids(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                ContentIdentity {
                    epoch: row.try_get("epoch")?,
                    current_digest: row.try_get("current_digest")?,
                    pending: row.try_get::<i64, _>("pending")? == 1,
                },
            ))
        })
        .collect()
}

/// One asset's durable identity.
pub async fn identity(conn: &mut SqliteConnection, id: Uuid) -> Result<ContentIdentity> {
    Ok(identities(conn, &BTreeSet::from([id])).await?.remove(&id).unwrap_or_default())
}

/// An observation that the asset's bytes may have changed: in the caller's
/// one write transaction, bump the epoch and clear the current digest, so any
/// hash that read before it can no longer bind. `pending` records that a hash
/// of the current bytes is owed (Verifying) rather than not planned (Stale).
/// An observation of changed bytes other than an open (a refused read, a
/// watcher event) owes no hash: it reads Stale until a hash binds.
pub async fn invalidate_identity(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    pending: bool,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO asset_identity (asset_id, epoch, current_digest, pending) \
         VALUES (?1, 1, NULL, ?2) ON CONFLICT (asset_id) DO UPDATE SET \
         epoch = epoch + 1, current_digest = NULL, pending = excluded.pending",
    )
    .bind(asset_id.to_string())
    .bind(i64::from(pending))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A writer hashed the asset's bytes but read no epoch (a scan, a quality
/// decision): it cannot bind, but a digest other than the bound current one
/// is an observation that the bound digest is wrong, so the identity takes a
/// new epoch with no digest. The row's own digest may still read the hashed
/// one: it is history, never proof (PIX-FR-01).
pub async fn reconcile_hashed(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    sha256: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE asset_identity SET epoch = epoch + 1, current_digest = NULL \
         WHERE asset_id = ?1 AND current_digest IS NOT NULL AND current_digest <> ?2",
    )
    .bind(asset_id.to_string())
    .bind(sha256)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The asset row's last bound digest (`fingerprint.content_sha256`), which
/// the restore hold, copy linking and import dedupe read: set by each bind, and
/// cleared only when two hashes disagree. Validity never reads it.
pub(super) async fn set_asset_digest(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    sha256: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2), \
         verification_pending = CASE WHEN ?2 IS NULL THEN verification_pending ELSE 0 END \
         WHERE id = ?1",
    )
    .bind(asset_id.to_string())
    .bind(sha256)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Bind `sha256`, hashed from the asset's bytes by a read that began at
/// `read_epoch`, as its current digest, only while the epoch is unchanged:
/// a compare-and-set, so a later invalidation always wins. A bind is itself an
/// observation and bumps the epoch, so of two hashes read at one epoch only
/// the first to commit binds. Settles any owed hash. The new epoch when it
/// bound. Only a verification (`verified`) also writes the asset row's
/// bound digest; preview, thumbnail and measuring reads touch only the
/// identity row.
pub async fn bind_identity(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    read_epoch: i64,
    sha256: &str,
    verified: bool,
) -> Result<Option<i64>> {
    sqlx::query(
        "INSERT OR IGNORE INTO asset_identity (asset_id, epoch, current_digest, pending) \
         VALUES (?1, 0, NULL, 0)",
    )
    .bind(asset_id.to_string())
    .execute(&mut *conn)
    .await?;
    let bound: Option<i64> = sqlx::query_scalar(
        "UPDATE asset_identity SET current_digest = ?3, pending = 0, epoch = epoch + 1 \
         WHERE asset_id = ?1 AND epoch = ?2 RETURNING epoch",
    )
    .bind(asset_id.to_string())
    .bind(read_epoch)
    .bind(sha256)
    .fetch_optional(&mut *conn)
    .await?;
    if bound.is_some() {
        if verified {
            set_asset_digest(conn, asset_id, Some(sha256)).await?;
        }
    } else {
        // Another observation committed since this read. When it bound other
        // bytes' digest, the two hashes disagree about the current bytes: no
        // digest can be trusted, so the identity is invalidated.
        let disagreed = sqlx::query(
            "UPDATE asset_identity SET epoch = epoch + 1, current_digest = NULL \
             WHERE asset_id = ?1 AND current_digest IS NOT NULL AND current_digest <> ?2",
        )
        .bind(asset_id.to_string())
        .bind(sha256)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if disagreed > 0 && verified {
            set_asset_digest(conn, asset_id, None).await?;
        }
    }
    Ok(bound)
}

impl Catalog {
    /// One asset's durable content identity, read before a hash so its
    /// binding can be a compare-and-set on the epoch.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn content_identity(&self, asset: Uuid) -> Result<ContentIdentity> {
        let mut conn = self.reader().await?;
        identity(&mut conn, asset).await
    }

    /// Bind `sha256`, hashed by a read that began at identity epoch
    /// `read_epoch` ([`ContainedRead::epoch`](crate::ContainedRead)), as the
    /// asset's current digest by a compare-and-set: a no-op once a later
    /// observation bumped the epoch. The new epoch when it bound.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unwritable catalog.
    pub async fn bind_content(
        &self,
        asset: Uuid,
        read_epoch: i64,
        sha256: &str,
    ) -> Result<Option<i64>> {
        let bound = write_txn!(self, |conn| {
            bind_identity(conn, asset, read_epoch, sha256, false).await?
        });
        Ok(bound)
    }

    /// Record that the bytes of `asset` may have changed (a preview or
    /// measuring read refused as changed, a watcher event for a known frame,
    /// a re-import): one write that bumps the epoch and clears the digest.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unwritable catalog.
    pub async fn invalidate_content(&self, asset: Uuid) -> Result<()> {
        write_txn!(self, |conn| {
            invalidate_identity(conn, asset, false).await?;
        });
        Ok(())
    }

    /// A live watcher event named these paths below `location` (PIX-FR-01):
    /// each known frame at one may have changed, so its identity is
    /// invalidated in one write. Returns how many frames were invalidated.
    ///
    /// # Errors
    /// `NotFound` for an unknown location; `PersistenceFailure`.
    pub async fn invalidate_content_at(
        &self,
        location: Uuid,
        relative: &[std::path::PathBuf],
    ) -> Result<usize> {
        if relative.is_empty() {
            return Ok(0);
        }
        let named: BTreeSet<&std::path::Path> =
            relative.iter().map(std::path::PathBuf::as_path).collect();
        let mut ids = Vec::new();
        for asset in self.location_assets(location).await? {
            if named.contains(asset.relative_path.relative_path()?.as_path()) {
                ids.push(asset.id);
            }
        }
        if !ids.is_empty() {
            write_txn!(self, |conn| {
                for id in &ids {
                    invalidate_identity(conn, *id, false).await?;
                }
            });
        }
        Ok(ids.len())
    }

    /// Review opened on `shown` (PIX-AC-10): an observation of each, so each
    /// takes its own new epoch with no digest and a hash owed, durably, in one
    /// write. No two opens share an epoch: a hash read for an earlier open can
    /// no longer bind. Returns each frame with the epoch its hasher reads at.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unwritable catalog.
    pub async fn observe_for_review(&self, shown: &[Uuid]) -> Result<Vec<(Uuid, i64)>> {
        let ids: BTreeSet<Uuid> = shown.iter().copied().collect();
        let owed = write_txn!(self, |conn| {
            for id in &ids {
                invalidate_identity(conn, *id, true).await?;
            }
            identities(conn, &ids)
                .await?
                .into_iter()
                .map(|(id, identity)| (id, identity.epoch))
                .collect::<Vec<_>>()
        });
        Ok(owed)
    }
}

pub(super) fn validate_method(method: &MeasurementMethod) -> Result<()> {
    if method.name.trim().is_empty() || method.version == 0 {
        return Err(LibraryError::InvalidInput(
            "a measurement method needs a name and a version above 0".into(),
        ));
    }
    Ok(())
}

pub(super) fn unique(ids: &[Uuid]) -> Result<BTreeSet<Uuid>> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(*id) {
            return Err(LibraryError::InvalidInput(format!("asset {id} is listed twice")));
        }
    }
    Ok(seen)
}

pub(super) fn issue(asset_id: Uuid, kind: LibraryErrorCode) -> RunIssue {
    RunIssue { asset_id, kind, parameters: BTreeMap::new() }
}

pub(super) fn db_count(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| LibraryError::InvalidInput("count out of range".into()))
}

pub(super) fn stored_count(value: i64) -> Result<u64> {
    u64::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt count {value}")))
}

pub(super) const fn require_running(run: &MeasurementRun) -> Result<()> {
    if matches!(run.state, RunState::Running) {
        Ok(())
    } else {
        Err(conflict(run.operation_id, run.revision))
    }
}

pub(super) async fn running_run(conn: &mut SqliteConnection) -> Result<Option<MeasurementRun>> {
    let id: Option<String> =
        sqlx::query_scalar("SELECT id FROM measurement_runs WHERE state = 'running'")
            .fetch_optional(&mut *conn)
            .await?;
    match id {
        Some(id) => Ok(Some(load_run(conn, parse_uuid(&id)?).await?)),
        None => Ok(None),
    }
}

// One run, its counters and issues read in one read transaction, so a commit
// between the reads cannot mix them. `between` runs after the row is read;
// production passes a no-op.
pub(super) async fn read_run<F, Fut>(
    conn: &mut SqliteConnection,
    id: Uuid,
    between: F,
) -> Result<MeasurementRun>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let row = load_run_row(&mut tx, id).await?;
    between().await;
    let run = load_run_issues(&mut tx, id, &row).await?;
    tx.commit().await?;
    Ok(run)
}

// One page of runs, newest first, in one read transaction started before the id
// query (see `read_run`).
pub(super) async fn read_runs<F, Fut>(
    conn: &mut SqliteConnection,
    offset: u32,
    limit: u32,
    mut between: F,
) -> Result<Vec<MeasurementRun>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM measurement_runs ORDER BY sequence DESC LIMIT ?1 OFFSET ?2",
    )
    .bind(i64::from(if limit == 0 { MAX_PAGE } else { limit.min(MAX_PAGE) }))
    .bind(i64::from(offset))
    .fetch_all(&mut *tx)
    .await?;
    let mut runs = Vec::with_capacity(ids.len());
    for id in ids {
        let id = parse_uuid(&id)?;
        let row = load_run_row(&mut tx, id).await?;
        between().await;
        runs.push(load_run_issues(&mut tx, id, &row).await?);
    }
    tx.commit().await?;
    Ok(runs)
}

pub(super) async fn load_run(conn: &mut SqliteConnection, id: Uuid) -> Result<MeasurementRun> {
    let row = load_run_row(conn, id).await?;
    load_run_issues(conn, id, &row).await
}

pub(super) async fn load_run_row(conn: &mut SqliteConnection, id: Uuid) -> Result<SqliteRow> {
    sqlx::query(
        "SELECT r.method_name, r.method_version, r.state, r.revision, r.requested, \
         r.already_cached, r.measured, r.failed, r.unavailable, r.started_at, r.finished_at, \
         (SELECT COUNT(*) FROM measurement_run_queue q WHERE q.run_id = r.id AND q.settled = 0) \
         AS remaining FROM measurement_runs r WHERE r.id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("measurement run {id}")))
}

// The issue half of `load_run`, for a row already read.
pub(super) async fn load_run_issues(
    conn: &mut SqliteConnection,
    id: Uuid,
    row: &SqliteRow,
) -> Result<MeasurementRun> {
    let issues = sqlx::query(
        "SELECT asset_id, kind, parameters FROM measurement_run_issues WHERE run_id = ?1 \
         ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| {
        Ok(RunIssue {
            asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
            kind: from_text(&row.try_get::<String, _>("kind")?)?,
            parameters: serde_json::from_str(&row.try_get::<String, _>("parameters")?)?,
        })
    })
    .collect::<Result<Vec<_>>>()?;
    let version: i64 = row.try_get("method_version")?;
    Ok(MeasurementRun {
        operation_id: id,
        revision: revision(row.try_get("revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        method: MeasurementMethod {
            name: row.try_get("method_name")?,
            version: u32::try_from(version).map_err(|_| {
                LibraryError::PersistenceFailure(format!("corrupt method version {version}"))
            })?,
        },
        counters: RunCounters {
            requested: stored_count(row.try_get("requested")?)?,
            already_cached: stored_count(row.try_get("already_cached")?)?,
            measured: stored_count(row.try_get("measured")?)?,
            failed: stored_count(row.try_get("failed")?)?,
            unavailable: stored_count(row.try_get("unavailable")?)?,
            remaining: stored_count(row.try_get("remaining")?)?,
        },
        issues,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
    })
}

/// Append `assets` to the run's queue after its last position.
pub(super) async fn enqueue(conn: &mut SqliteConnection, run: Uuid, assets: &[Uuid]) -> Result<()> {
    let last: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) FROM measurement_run_queue WHERE run_id = ?1",
    )
    .bind(run.to_string())
    .fetch_one(&mut *conn)
    .await?;
    for (offset, asset) in (1_i64..).zip(assets) {
        sqlx::query(
            "INSERT INTO measurement_run_queue (run_id, asset_id, position) VALUES (?1, ?2, ?3)",
        )
        .bind(run.to_string())
        .bind(asset.to_string())
        .bind(last + offset)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub(super) async fn run_assets(conn: &mut SqliteConnection, run: Uuid) -> Result<BTreeSet<Uuid>> {
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT asset_id FROM measurement_run_queue WHERE run_id = ?1")
            .bind(run.to_string())
            .fetch_all(&mut *conn)
            .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

pub(super) async fn require_unsettled(
    conn: &mut SqliteConnection,
    run: &MeasurementRun,
    asset: Uuid,
) -> Result<()> {
    let settled: Option<i64> = sqlx::query_scalar(
        "SELECT settled FROM measurement_run_queue WHERE run_id = ?1 AND asset_id = ?2",
    )
    .bind(run.operation_id.to_string())
    .bind(asset.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    match settled {
        None => Err(LibraryError::InvalidInput(format!(
            "run {} does not hold asset {asset}",
            run.operation_id
        ))),
        Some(0) => Ok(()),
        Some(_) => Err(conflict(run.operation_id, run.revision)),
    }
}

/// Settle the frame and add one to the run's revision.
pub(super) async fn settle(conn: &mut SqliteConnection, run: Uuid, asset: Uuid) -> Result<()> {
    sqlx::query("UPDATE measurement_run_queue SET settled = 1 WHERE run_id = ?1 AND asset_id = ?2")
        .bind(run.to_string())
        .bind(asset.to_string())
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE measurement_runs SET revision = revision + 1 WHERE id = ?1")
        .bind(run.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub(super) async fn add_issue(
    conn: &mut SqliteConnection,
    run: Uuid,
    issue: &RunIssue,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO measurement_run_issues (run_id, position, asset_id, kind, parameters) \
         VALUES (?1, (SELECT COALESCE(MAX(position), 0) + 1 FROM measurement_run_issues \
         WHERE run_id = ?1), ?2, ?3, ?4)",
    )
    .bind(run.to_string())
    .bind(issue.asset_id.to_string())
    .bind(issue.kind.as_str())
    .bind(to_json(&issue.parameters)?)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE measurement_runs SET unavailable = unavailable + 1 WHERE id = ?1")
        .bind(run.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Whether `recorded` and the measuring read's `read` observe one file state:
/// the same stats and file identity. Their digests are left out: the read's
/// digest is a new observation of the content, not a precondition on it.
pub(super) fn same_observation(
    recorded: &ObservationFingerprint,
    read: &ObservationFingerprint,
) -> bool {
    let mut stats = recorded.clone();
    stats.content_sha256 = None;
    fingerprint_matches(&stats, read)
}

/// The measuring read hashed the bytes it decoded: in the transaction that
/// commits the record its digest binds as the asset's current digest by a
/// compare-and-set on the epoch the read began at (PIX-FR-01), so an earlier
/// read never overwrites a later observation. A file that no longer matches
/// its observation at commit may have changed since: that invalidates the
/// identity instead. Any other source error binds nothing.
pub(super) async fn bind_measured(
    conn: &mut SqliteConnection,
    asset: &Asset,
    record: &MeasurementRecord,
    read_epoch: i64,
) -> Result<()> {
    let Some(sha256) = record.basis.sha256() else {
        return Ok(());
    };
    let root = SourceRoot::new(load_location(conn, asset.location_id).await?)?;
    let mut stats = asset.fingerprint.clone();
    stats.content_sha256 = None;
    match require_unchanged_contained(&root, &asset.relative_path.relative_path()?, &stats) {
        Ok(()) => bind_identity(conn, asset.id, read_epoch, sha256, false).await.map(drop),
        Err(error) if error.code() == LibraryErrorCode::IdentityConflict => {
            invalidate_identity(conn, asset.id, false).await
        }
        Err(_) => Ok(()),
    }
}

/// Make `record` the asset's latest for the method name, keep the previous
/// records of other digests as earlier ones, and count its outcome. A record
/// with no digest is not kept as an earlier one: it names no content.
pub(super) async fn store_record(
    conn: &mut SqliteConnection,
    record: &MeasurementRecord,
) -> Result<()> {
    let previous: Option<String> = sqlx::query_scalar(
        "DELETE FROM measurement_records WHERE asset_id = ?1 AND method_name = ?2 \
         RETURNING record",
    )
    .bind(record.asset_id.to_string())
    .bind(&record.method.name)
    .fetch_optional(&mut *conn)
    .await?;
    let earlier = match previous {
        Some(previous) => from_json::<StoredRecord>(&previous)?
            .all()
            .filter(|old| old.basis.sha256().is_some_and(|sha| Some(sha) != record.basis.sha256()))
            .collect(),
        None => Vec::new(),
    };
    let stored = StoredRecord { latest: record.clone(), earlier };
    let outcome = match record.outcome {
        MeasurementOutcome::Measured { .. } => "measured",
        MeasurementOutcome::Failed { .. } => "failed",
    };
    sqlx::query(
        "INSERT INTO measurement_records (id, asset_id, run_id, method_name, method_version, \
         outcome, content_sha256, record, measured_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(record.id.to_string())
    .bind(record.asset_id.to_string())
    .bind(record.run_id.to_string())
    .bind(&record.method.name)
    .bind(i64::from(record.method.version))
    .bind(outcome)
    .bind(record.basis.sha256())
    .bind(to_json(&stored)?)
    .bind(&record.measured_at)
    .execute(&mut *conn)
    .await?;
    let counted = match record.outcome {
        MeasurementOutcome::Measured { .. } => {
            "UPDATE measurement_runs SET measured = measured + 1 WHERE id = ?1"
        }
        MeasurementOutcome::Failed { .. } => {
            "UPDATE measurement_runs SET failed = failed + 1 WHERE id = ?1"
        }
    };
    sqlx::query(counted).bind(record.run_id.to_string()).execute(&mut *conn).await?;
    Ok(())
}

/// Each asset's record for `method_name` that measured its current bytes,
/// latest or earlier, else its latest record.
pub async fn current_records(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
    identities: &HashMap<Uuid, ContentIdentity>,
    method_name: &str,
) -> Result<HashMap<Uuid, MeasurementRecord>> {
    Ok(records_with_earlier(conn, ids, identities, method_name)
        .await?
        .into_iter()
        .map(|(id, (record, _))| (id, record))
        .collect())
}

/// [`current_records`] with each asset's other records, newest first.
pub(super) async fn records_with_earlier(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
    identities: &HashMap<Uuid, ContentIdentity>,
    method_name: &str,
) -> Result<HashMap<Uuid, (MeasurementRecord, Vec<MeasurementRecord>)>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT record FROM measurement_records WHERE method_name = ?1 \
         AND asset_id IN (SELECT value FROM json_each(?2))",
    )
    .bind(method_name)
    .bind(json_ids(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|text| {
            let stored = from_json::<StoredRecord>(text)?;
            let current = identities
                .get(&stored.latest.asset_id)
                .and_then(|identity| identity.current_digest.as_deref());
            let (record, earlier) = stored.split(current);
            Ok((record.asset_id, (record, earlier)))
        })
        .collect()
}

/// One stored `measurement_records.record`: the record of its asset's current
/// digest (latest or earlier), else its latest. Every reader picks a record
/// through this, then judges it by [`validity`], so restoring bytes brings
/// their own record back (PIX-FR-01).
pub fn record_for(
    text: &str,
    identities: &HashMap<Uuid, ContentIdentity>,
) -> Result<MeasurementRecord> {
    let stored = from_json::<StoredRecord>(text)?;
    let current = identities
        .get(&stored.latest.asset_id)
        .and_then(|identity| identity.current_digest.as_deref());
    Ok(stored.for_digest(current))
}

pub(super) async fn queued_assets(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
) -> Result<BTreeSet<Uuid>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT q.asset_id FROM measurement_run_queue q \
         JOIN measurement_runs r ON r.id = q.run_id \
         WHERE r.state = 'running' AND q.settled = 0 \
         AND q.asset_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(json_ids(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter().map(|id| parse_uuid(id)).collect()
}

// ---------------------------------------------------------------------------
// Imports
// ---------------------------------------------------------------------------
