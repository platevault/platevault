// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Frame review (spec 067): measurement runs, cached measurement records and
//! reviewed or confirmed `SubframeSelector` imports on the catalog's single
//! serialized writer. Every write is one `BEGIN IMMEDIATE` transaction that
//! touches only the measurement tables. Nothing here reads an image file or
//! changes an asset, digest, quality, session, association, correction, View
//! or Project row.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use platevault_model::{
    Asset, Availability, ColumnClass, ConfirmedImport, Drift, ExportLayout, ImportBasis,
    ImportCandidate, ImportColumn, ImportFormat, ImportReview, ImportReviewState, ImportRow,
    ImportSource, ImportVerification, ImportedValue, LibraryError, LibraryErrorCode, Location,
    MeasurementMethod, MeasurementOutcome, MeasurementRecord, MeasurementRun, NativePath,
    ObservationFingerprint, PreambleEntry, RecordValidity, RowMatch, RowResolution, RunCounters,
    RunIssue, RunState, Units, ValueSource,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{
    conflict, fingerprint_matches, from_json, from_text, json_ids, load_asset, load_assets,
    load_location, now, parse_uuid, require_unchanged_contained, revision, to_json, to_text,
    Catalog, Result, SourceRoot, MAX_PAGE,
};

/// The stable codes of issues the catalog records itself.
const CHANGED_ISSUE: LibraryErrorCode = LibraryErrorCode::IdentityConflict;
const RETIRED_ISSUE: LibraryErrorCode = LibraryErrorCode::SourceUnavailable;

/// The label suffix of every imported value.
const IMPORTED_LABEL: &str = "SubframeSelector";

/// One asset with its latest record for a method name, that record's
/// validity (R12) and whether a Running run still holds it, read in one
/// reader snapshot.
#[derive(Clone, Debug)]
pub struct FrameRecordBasis {
    pub asset: Asset,
    pub record: Option<MeasurementRecord>,
    /// The asset's records of other bytes, newest first (PIX-FR-06).
    pub earlier: Vec<MeasurementRecord>,
    /// The asset's durable content identity the validity was derived from.
    pub identity: ContentIdentity,
    pub validity: RecordValidity,
    /// A Running run holds the asset unsettled in its queue.
    pub queued: bool,
}

/// An asset's durable content identity (`asset_identity`, PIX-FR-01): the
/// digest of its current bytes when known, the epoch every invalidation bumps,
/// and whether a hash of the current bytes is owed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentIdentity {
    pub epoch: i64,
    pub current_digest: Option<String>,
    pub pending: bool,
}

/// A `measurement_records.record`: the asset's latest record for the method
/// name, and the latest earlier record for each other content digest, newest
/// first (PIX-FR-01). A record of the latest's digest is not kept twice, so
/// restoring earlier bytes reads their record again. The latest is flattened,
/// so a row stored before `earlier` existed reads with none.
#[derive(Serialize, Deserialize)]
struct StoredRecord {
    #[serde(flatten)]
    latest: MeasurementRecord,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier: Vec<MeasurementRecord>,
}

impl StoredRecord {
    /// Every record, newest first.
    fn all(self) -> impl Iterator<Item = MeasurementRecord> {
        std::iter::once(self.latest).chain(self.earlier)
    }

    /// The earlier record of the current digest when the latest is of other
    /// bytes, else the latest. Only the durable identity picks history: equal
    /// size and mtime are no proof of equal bytes.
    fn for_digest(self, current: Option<&str>) -> MeasurementRecord {
        self.split(current).0
    }

    /// [`Self::for_digest`]'s record and the others, newest first: the
    /// measurements of other bytes the frame keeps as history (PIX-FR-06).
    fn split(self, current: Option<&str>) -> (MeasurementRecord, Vec<MeasurementRecord>) {
        let mut all: Vec<MeasurementRecord> = self.all().collect();
        let at = current
            .and_then(|sha256| all.iter().position(|record| record.basis.sha256() == Some(sha256)))
            .unwrap_or(0);
        let picked = all.remove(at);
        (picked, all)
    }
}

/// A parsed and matched import, stored as a durable `reviewed` proposal.
#[derive(Clone, Debug)]
pub struct ImportReviewInput {
    pub format: ImportFormat,
    pub source: ImportSource,
    pub module_version: Option<String>,
    pub psf_type: Option<String>,
    pub preamble: Vec<PreambleEntry>,
    pub layout: ExportLayout,
    pub scope: Vec<Uuid>,
    pub columns: Vec<ImportColumn>,
    pub rows: Vec<ImportRow>,
    /// The fingerprint and digest each attached or candidate asset was
    /// reviewed against; every candidate of an ambiguous row needs one.
    pub bases: BTreeMap<Uuid, ImportBasis>,
}

/// The stored part of one confirmed value; its source, basis and drift come
/// from the import and its row at read.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredValue {
    column: String,
    label: String,
    value: Option<f64>,
    raw: String,
    reason: Option<String>,
    units: Option<Units>,
    units_basis: Vec<PreambleEntry>,
    warnings: Vec<String>,
    #[serde(rename = "match")]
    match_state: RowMatch,
}

macro_rules! value_sql {
    ($tail:literal) => {
        concat!(
            "SELECT v.import_id, v.position, v.asset_id, v.body, i.format, i.module_version, ",
            "i.psf_type, i.confirmed_at, json_extract(r.body, '$.basis') AS basis ",
            "FROM measurement_import_values v ",
            "JOIN measurement_imports i ON i.id = v.import_id ",
            "JOIN measurement_import_rows r ON r.import_id = v.import_id AND r.line = v.line ",
            $tail,
            " ORDER BY i.sequence DESC, v.line, v.position"
        )
    };
}

// ---------------------------------------------------------------------------
// Records and runs
// ---------------------------------------------------------------------------

impl Catalog {
    /// Each asset in request order with its latest record for `method.name`,
    /// the record's validity for `method` and whether a Running run holds it,
    /// decided in one reader snapshot. Starts no hash and writes nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `PersistenceFailure` for an unreadable
    /// catalog.
    pub async fn frame_records(
        &self,
        assets: &[Uuid],
        method: &MeasurementMethod,
    ) -> Result<Vec<FrameRecordBasis>> {
        let ids: BTreeSet<Uuid> = assets.iter().copied().collect();
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let loaded = load_assets(&mut snapshot, &ids).await?;
        let mut identities = identities(&mut snapshot, &ids).await?;
        let mut records =
            records_with_earlier(&mut snapshot, &ids, &identities, &method.name).await?;
        let queued = queued_assets(&mut snapshot, &ids).await?;
        snapshot.rollback().await?;
        drop(conn);
        let mut by_id: HashMap<Uuid, Asset> =
            loaded.into_iter().map(|asset| (asset.id, asset)).collect();
        assets
            .iter()
            .map(|id| {
                let asset = by_id.remove(id).ok_or_else(|| {
                    LibraryError::InvalidInput(format!("asset {id} is listed twice"))
                })?;
                let (record, earlier) = records.remove(id).unzip();
                let identity = identities.remove(id).unwrap_or_default();
                let validity = validity(&asset, &identity, record.as_ref(), method);
                Ok(FrameRecordBasis {
                    queued: queued.contains(id),
                    asset,
                    record,
                    earlier: earlier.unwrap_or_default(),
                    identity,
                    validity,
                })
            })
            .collect()
    }

    /// Start the catalog's one Running run with `queued` in queue order;
    /// `requested` counts the queued and the already cached frames.
    ///
    /// # Errors
    /// `Conflict` naming the Running run; `InvalidInput` for an asset listed
    /// twice or an invalid method; `NotFound` for an unknown asset.
    pub async fn begin_measurement_run(
        &self,
        method: &MeasurementMethod,
        queued: &[Uuid],
        already_cached: u64,
    ) -> Result<MeasurementRun> {
        validate_method(method)?;
        let ids = unique(queued)?;
        let requested = (queued.len() as u64)
            .checked_add(already_cached)
            .ok_or_else(|| LibraryError::InvalidInput("requested count out of range".into()))?;
        let run = write_txn!(self, |conn| {
            if let Some(running) = running_run(conn).await? {
                return Err(conflict(running.operation_id, running.revision));
            }
            load_assets(conn, &ids).await?;
            let id = Uuid::new_v4();
            let sequence: i64 =
                sqlx::query_scalar("SELECT COALESCE(MAX(sequence), 0) + 1 FROM measurement_runs")
                    .fetch_one(&mut *conn)
                    .await?;
            sqlx::query(
                "INSERT INTO measurement_runs (id, sequence, method_name, method_version, state, \
                 revision, requested, already_cached, started_at) \
                 VALUES (?1, ?2, ?3, ?4, 'running', 1, ?5, ?6, ?7)",
            )
            .bind(id.to_string())
            .bind(sequence)
            .bind(&method.name)
            .bind(i64::from(method.version))
            .bind(db_count(requested)?)
            .bind(db_count(already_cached)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            enqueue(conn, id, queued).await?;
            load_run(conn, id).await?
        });
        Ok(run)
    }

    /// Join more frames to the Running run; assets it already holds are not
    /// queued twice.
    ///
    /// # Errors
    /// `Conflict` when the run is not Running; `InvalidInput` for an asset
    /// listed twice; `NotFound` for an unknown run or asset.
    pub async fn extend_measurement_run(
        &self,
        run: Uuid,
        queued: &[Uuid],
        already_cached: u64,
    ) -> Result<MeasurementRun> {
        let ids = unique(queued)?;
        let run = write_txn!(self, |conn| {
            require_running(&load_run(conn, run).await?)?;
            load_assets(conn, &ids).await?;
            let held = run_assets(conn, run).await?;
            let fresh: Vec<Uuid> = queued.iter().copied().filter(|id| !held.contains(id)).collect();
            enqueue(conn, run, &fresh).await?;
            let added = (fresh.len() as u64)
                .checked_add(already_cached)
                .ok_or_else(|| LibraryError::InvalidInput("requested count out of range".into()))?;
            sqlx::query(
                "UPDATE measurement_runs SET requested = requested + ?2, \
                 already_cached = already_cached + ?3, revision = revision + 1 WHERE id = ?1",
            )
            .bind(run.to_string())
            .bind(db_count(added)?)
            .bind(db_count(already_cached)?)
            .execute(&mut *conn)
            .await?;
            load_run(conn, run).await?
        });
        Ok(run)
    }

    /// Settle one queued frame with its record, replacing the asset's previous
    /// record for the method name. Binds no content identity: the record reads
    /// Valid only once a hasher binds its digest ([`Self::record_measurement_read`]
    /// or a verification). When the asset is Retired or the catalog observed
    /// other file stats since the read, no record is stored and an issue is
    /// recorded instead. Counters and revision move with it.
    ///
    /// # Errors
    /// `Conflict` when the run is not Running or the frame is already settled;
    /// `InvalidInput` for a record of another run or method, or an asset the
    /// run does not hold; `NotFound` for an unknown run or asset.
    pub async fn record_measurement(
        &self,
        run: Uuid,
        record: &MeasurementRecord,
    ) -> Result<MeasurementRun> {
        self.settle_record(run, record, None).await
    }

    /// [`Self::record_measurement`] for a measuring read that began at identity
    /// epoch `read_epoch` ([`Self::content_identity`], read before the read).
    /// Its digest, hashed from the bytes it decoded, binds as the asset's
    /// current digest only while the epoch is still `read_epoch`: a later
    /// invalidation always wins. A file that no longer matches its observation
    /// at commit invalidates the identity instead.
    ///
    /// # Errors
    /// As [`Self::record_measurement`].
    pub async fn record_measurement_read(
        &self,
        run: Uuid,
        record: &MeasurementRecord,
        read_epoch: i64,
    ) -> Result<MeasurementRun> {
        self.settle_record(run, record, Some(read_epoch)).await
    }

    async fn settle_record(
        &self,
        run: Uuid,
        record: &MeasurementRecord,
        read_epoch: Option<i64>,
    ) -> Result<MeasurementRun> {
        if record.run_id != run {
            return Err(LibraryError::InvalidInput(format!(
                "measurement {} belongs to run {}, not {run}",
                record.id, record.run_id
            )));
        }
        let run = write_txn!(self, |conn| {
            let current = load_run(conn, run).await?;
            require_running(&current)?;
            if record.method != current.method {
                return Err(LibraryError::InvalidInput(format!(
                    "measurement method {} v{} differs from the run's {} v{}",
                    record.method.name,
                    record.method.version,
                    current.method.name,
                    current.method.version
                )));
            }
            require_unsettled(conn, &current, record.asset_id).await?;
            let asset = load_asset(conn, record.asset_id).await?;
            if asset.availability == Availability::Retired {
                add_issue(conn, run, &issue(asset.id, RETIRED_ISSUE)).await?;
            } else if same_observation(&asset.fingerprint, &record.basis.fingerprint) {
                store_record(conn, record).await?;
                if let Some(read_epoch) = read_epoch {
                    bind_measured(conn, &asset, record, read_epoch).await?;
                }
            } else {
                // The catalog observed the file again since the read; its
                // newer observation stands.
                add_issue(conn, run, &issue(asset.id, CHANGED_ISSUE)).await?;
            }
            settle(conn, run, record.asset_id).await?;
            load_run(conn, run).await?
        });
        Ok(run)
    }

    /// Settle one queued frame with an issue: a source that was offline,
    /// unreadable, retired or changed while being read.
    ///
    /// # Errors
    /// `Conflict` when the run is not Running or the frame is already settled;
    /// `InvalidInput` for an empty kind or an asset the run does not hold;
    /// `NotFound` for an unknown run.
    pub async fn record_run_issue(&self, run: Uuid, issue: &RunIssue) -> Result<MeasurementRun> {
        if issue.kind.as_str().is_empty() {
            return Err(LibraryError::InvalidInput("a run issue needs a kind".into()));
        }
        let run = write_txn!(self, |conn| {
            let current = load_run(conn, run).await?;
            require_running(&current)?;
            require_unsettled(conn, &current, issue.asset_id).await?;
            add_issue(conn, run, issue).await?;
            settle(conn, run, issue.asset_id).await?;
            load_run(conn, run).await?
        });
        Ok(run)
    }

    /// End the Running run as Completed, Canceled or Failed.
    ///
    /// # Errors
    /// `InvalidInput` for another target state or for Completed while frames
    /// remain; `Conflict` when the run is not Running; `NotFound` for an
    /// unknown run.
    pub async fn finish_measurement_run(
        &self,
        run: Uuid,
        state: RunState,
    ) -> Result<MeasurementRun> {
        if !matches!(state, RunState::Completed | RunState::Canceled | RunState::Failed) {
            return Err(LibraryError::InvalidInput(format!(
                "a run finishes as completed, canceled or failed, not {}",
                to_text(&state)?
            )));
        }
        let run = write_txn!(self, |conn| {
            let current = load_run(conn, run).await?;
            require_running(&current)?;
            if state == RunState::Completed && current.counters.remaining > 0 {
                return Err(LibraryError::InvalidInput(format!(
                    "run {run} still has {} unsettled frames",
                    current.counters.remaining
                )));
            }
            sqlx::query(
                "UPDATE measurement_runs SET state = ?2, finished_at = ?3, revision = revision + 1 \
                 WHERE id = ?1",
            )
            .bind(run.to_string())
            .bind(to_text(&state)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            load_run(conn, run).await?
        });
        Ok(run)
    }

    /// # Errors
    /// `NotFound` for an unknown run.
    pub async fn measurement_run(&self, run: Uuid) -> Result<MeasurementRun> {
        let mut conn = self.reader().await?;
        read_run(&mut conn, run, || async {}).await
    }

    /// Runs newest first, including Interrupted runs after restart.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn list_measurement_runs(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<MeasurementRun>> {
        let mut conn = self.reader().await?;
        read_runs(&mut conn, offset, limit, || async {}).await
    }

    /// A latest or earlier record by id.
    ///
    /// # Errors
    /// `NotFound` for an unknown or replaced record.
    pub async fn measurement(&self, id: Uuid) -> Result<MeasurementRecord> {
        let mut conn = self.reader().await?;
        let mut stored: Option<String> =
            sqlx::query_scalar("SELECT record FROM measurement_records WHERE id = ?1")
                .bind(id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        if stored.is_none() {
            stored = sqlx::query_scalar(
                "SELECT record FROM measurement_records WHERE EXISTS (SELECT 1 FROM \
                 json_each(record, '$.earlier') WHERE json_extract(value, '$.id') = ?1)",
            )
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
        }
        let not_found = || LibraryError::NotFound(format!("measurement {id}"));
        let stored: StoredRecord = from_json(&stored.ok_or_else(not_found)?)?;
        stored.all().find(|record| record.id == id).ok_or_else(not_found)
    }
}

/// Mark every Running run Interrupted; called once at open after scan recovery.
pub async fn recover_interrupted(conn: &mut SqliteConnection) -> Result<()> {
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE measurement_runs SET state = 'interrupted', revision = revision + 1, \
         finished_at = ?1 WHERE state = 'running'",
    )
    .bind(now()?)
    .execute(&mut *txn)
    .await?;
    txn.commit().await?;
    Ok(())
}

/// The one validity rule, derived on read from the asset's durable content
/// identity and never stored (PIX-FR-01):
/// - `Absent`: no record;
/// - `Stale`: Retired, another method, or a known current digest that is not
///   the record's, or no digest and no hash owed;
/// - `Verifying`: no digest and a hash owed (`identity.pending`), or the
///   record's digest while a scan owes a rehash (`verification_pending`);
/// - `Valid`: the current digest is the record's and no rehash is owed.
///
/// Equal size and mtime are never proof of equal bytes.
#[must_use]
pub fn validity(
    asset: &Asset,
    identity: &ContentIdentity,
    record: Option<&MeasurementRecord>,
    method: &MeasurementMethod,
) -> RecordValidity {
    let Some(record) = record else {
        return RecordValidity::Absent;
    };
    if asset.availability == Availability::Retired || record.method != *method {
        return RecordValidity::Stale;
    }
    match identity.current_digest.as_deref() {
        Some(current) if Some(current) == record.basis.sha256() => {
            if asset.verification_pending {
                RecordValidity::Verifying
            } else {
                RecordValidity::Valid
            }
        }
        None if identity.pending => RecordValidity::Verifying,
        _ => RecordValidity::Stale,
    }
}

/// The current digest an import may be checked against: known, with no rehash
/// owed.
fn trusted_digest<'a>(asset: &Asset, identity: &'a ContentIdentity) -> Option<&'a str> {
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
async fn set_asset_digest(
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

fn validate_method(method: &MeasurementMethod) -> Result<()> {
    if method.name.trim().is_empty() || method.version == 0 {
        return Err(LibraryError::InvalidInput(
            "a measurement method needs a name and a version above 0".into(),
        ));
    }
    Ok(())
}

fn unique(ids: &[Uuid]) -> Result<BTreeSet<Uuid>> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(*id) {
            return Err(LibraryError::InvalidInput(format!("asset {id} is listed twice")));
        }
    }
    Ok(seen)
}

fn issue(asset_id: Uuid, kind: LibraryErrorCode) -> RunIssue {
    RunIssue { asset_id, kind, parameters: BTreeMap::new() }
}

fn db_count(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| LibraryError::InvalidInput("count out of range".into()))
}

fn stored_count(value: i64) -> Result<u64> {
    u64::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt count {value}")))
}

const fn require_running(run: &MeasurementRun) -> Result<()> {
    if matches!(run.state, RunState::Running) {
        Ok(())
    } else {
        Err(conflict(run.operation_id, run.revision))
    }
}

async fn running_run(conn: &mut SqliteConnection) -> Result<Option<MeasurementRun>> {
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
async fn read_run<F, Fut>(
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
async fn read_runs<F, Fut>(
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

async fn load_run(conn: &mut SqliteConnection, id: Uuid) -> Result<MeasurementRun> {
    let row = load_run_row(conn, id).await?;
    load_run_issues(conn, id, &row).await
}

async fn load_run_row(conn: &mut SqliteConnection, id: Uuid) -> Result<SqliteRow> {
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
async fn load_run_issues(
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
async fn enqueue(conn: &mut SqliteConnection, run: Uuid, assets: &[Uuid]) -> Result<()> {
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

async fn run_assets(conn: &mut SqliteConnection, run: Uuid) -> Result<BTreeSet<Uuid>> {
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT asset_id FROM measurement_run_queue WHERE run_id = ?1")
            .bind(run.to_string())
            .fetch_all(&mut *conn)
            .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

async fn require_unsettled(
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
async fn settle(conn: &mut SqliteConnection, run: Uuid, asset: Uuid) -> Result<()> {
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

async fn add_issue(conn: &mut SqliteConnection, run: Uuid, issue: &RunIssue) -> Result<()> {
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
fn same_observation(recorded: &ObservationFingerprint, read: &ObservationFingerprint) -> bool {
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
async fn bind_measured(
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
async fn store_record(conn: &mut SqliteConnection, record: &MeasurementRecord) -> Result<()> {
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
async fn records_with_earlier(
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

async fn queued_assets(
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

impl Catalog {
    /// Each non-Retired scope asset in scope order with its absolute native
    /// path, path text, basename, fingerprint and its content identity: the
    /// SHA-256 last observed of its current bytes.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `InvalidInput` for a path of another
    /// operating system.
    pub async fn import_candidates(&self, scope: &[Uuid]) -> Result<Vec<ImportCandidate>> {
        let ids: BTreeSet<Uuid> = scope.iter().copied().collect();
        let mut conn = self.reader().await?;
        let assets: HashMap<Uuid, Asset> = load_assets(&mut conn, &ids)
            .await?
            .into_iter()
            .map(|asset| (asset.id, asset))
            .collect();
        let identities = identities(&mut conn, &ids).await?;
        let mut locations: HashMap<Uuid, Location> = HashMap::new();
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::with_capacity(ids.len());
        for id in scope {
            let asset = &assets[id];
            if !seen.insert(*id) || asset.availability == Availability::Retired {
                continue;
            }
            if let Entry::Vacant(slot) = locations.entry(asset.location_id) {
                slot.insert(load_location(&mut conn, asset.location_id).await?);
            }
            let root = locations[&asset.location_id].path.to_path_buf()?;
            let path = root.join(asset.relative_path.relative_path()?);
            // The asset's durable current digest; none while unknown or a
            // rehash is owed, and the row is held for review (PIX-FR-01).
            let identity = identities.get(id).cloned().unwrap_or_default();
            let sha256 = trusted_digest(asset, &identity).map(str::to_owned);
            candidates.push(ImportCandidate {
                asset_id: *id,
                path: NativePath::from_path(&path),
                path_text: path.to_str().map(str::to_owned),
                basename: path.file_name().and_then(|name| name.to_str()).map(str::to_owned),
                fingerprint: asset.fingerprint.clone(),
                sha256,
            });
        }
        Ok(candidates)
    }

    /// Store a parsed and matched import as a durable `reviewed` proposal at
    /// revision 1. Attaches no value.
    ///
    /// # Errors
    /// `InvalidInput` for an inconsistent review: an empty or repeated scope,
    /// a candidate outside the scope, a matched row without its asset and
    /// basis, an unmatched row with one, a resolved row, a repeated line or
    /// index, a cell outside the columns or a non-finite value; `NotFound` for
    /// an unknown scope asset.
    pub async fn create_import_review(&self, review: &ImportReviewInput) -> Result<ImportReview> {
        let scope = validate_review(review)?;
        let stored = write_txn!(self, |conn| {
            load_assets(conn, &scope).await?;
            let id = Uuid::new_v4();
            let sequence: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(sequence), 0) + 1 FROM measurement_imports",
            )
            .fetch_one(&mut *conn)
            .await?;
            sqlx::query(
                "INSERT INTO measurement_imports (id, sequence, format, state, revision, source, \
                 module_version, psf_type, preamble, layout, scope, reviewed_at) \
                 VALUES (?1, ?2, ?3, 'reviewed', 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .bind(id.to_string())
            .bind(sequence)
            .bind(to_text(&review.format)?)
            .bind(to_json(&review.source)?)
            .bind(&review.module_version)
            .bind(&review.psf_type)
            .bind(to_json(&review.preamble)?)
            .bind(to_text(&review.layout)?)
            .bind(to_json(&review.scope)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            for column in &review.columns {
                sqlx::query(
                    "INSERT INTO measurement_import_columns (import_id, position, body) \
                     VALUES (?1, ?2, ?3)",
                )
                .bind(id.to_string())
                .bind(i64::from(column.position))
                .bind(to_json(column)?)
                .execute(&mut *conn)
                .await?;
            }
            for row in &review.rows {
                write_row(conn, id, row, true).await?;
            }
            for (asset, basis) in &review.bases {
                sqlx::query(
                    "INSERT INTO measurement_import_bases (import_id, asset_id, basis) \
                     VALUES (?1, ?2, ?3)",
                )
                .bind(id.to_string())
                .bind(asset.to_string())
                .bind(to_json(basis)?)
                .execute(&mut *conn)
                .await?;
            }
            load_review(conn, id).await?
        });
        Ok(stored)
    }

    /// # Errors
    /// `NotFound` for an unknown review.
    pub async fn import_review(&self, id: Uuid) -> Result<ImportReview> {
        let mut conn = self.reader().await?;
        load_review(&mut conn, id).await
    }

    /// Confirm a reviewed import once: resolve ambiguous rows to listed
    /// candidates, require every attached asset to still match its review
    /// basis, then commit the state, the resolutions and the values of mapped
    /// columns together. Nothing is written on refusal.
    ///
    /// `current` is the SHA-256 of each attaching asset's bytes, hashed by the
    /// caller just before confirming (`None` when unreadable). A matched row
    /// held at review (its basis has no digest, or its current bytes differed
    /// from the digest `PlateVault` recorded) attaches nothing and is returned
    /// unattached; the other rows still attach.
    ///
    /// # Errors
    /// `Conflict` naming the review when it is already confirmed, or naming
    /// an attached asset that changed or was retired since review, whose
    /// `current` digest differs from its basis, or a resolved candidate that
    /// was held at review;
    /// `InvalidInput` for a resolution of a row that is not ambiguous, an asset
    /// outside the row's candidates, a row resolved twice or one asset on two
    /// rows; `NotFound` for an unknown review.
    pub async fn confirm_import(
        &self,
        id: Uuid,
        resolutions: &[RowResolution],
        current: &BTreeMap<Uuid, Option<String>>,
    ) -> Result<ConfirmedImport> {
        let confirmed = write_txn!(self, |conn| {
            let review = load_review(conn, id).await?;
            if review.state == ImportReviewState::Confirmed {
                return Err(conflict(id, review.revision));
            }
            let reviewed_bases = load_bases(conn, id).await?;
            let rows = resolve_rows(&review.rows, &reviewed_bases, resolutions)?;
            let attached: BTreeSet<Uuid> = rows.iter().filter_map(|row| row.asset_id).collect();
            let assets: HashMap<Uuid, Asset> = load_assets(conn, &attached)
                .await?
                .into_iter()
                .map(|asset| (asset.id, asset))
                .collect();
            let mut held = BTreeSet::new();
            for row in &rows {
                let (Some(asset_id), Some(basis)) = (row.asset_id, row.basis.as_ref()) else {
                    continue;
                };
                let asset = &assets[&asset_id];
                if held_at_review(basis) && row.match_state != RowMatch::Resolved {
                    held.insert(row.line);
                    continue;
                }
                if held_at_review(basis)
                    || asset.availability == Availability::Retired
                    || !fingerprint_matches(&asset.fingerprint, &reviewed_fingerprint(basis))
                    || current.get(&asset_id).cloned().flatten() != basis.sha256
                {
                    return Err(conflict(asset.id, asset.observation_revision));
                }
            }
            let mapped: BTreeMap<u32, &ImportColumn> = review
                .columns
                .iter()
                .filter(|column| column.class == ColumnClass::Mapped)
                .map(|column| (column.position, column))
                .collect();
            for (row, reviewed) in rows.iter().zip(&review.rows) {
                if row.match_state != reviewed.match_state {
                    write_row(conn, id, row, false).await?;
                }
                let Some(asset_id) = row.asset_id.filter(|_| !held.contains(&row.line)) else {
                    continue;
                };
                for cell in &row.values {
                    let Some(column) = mapped.get(&cell.position) else { continue };
                    let stored = StoredValue {
                        column: column.header.clone(),
                        label: format!("{} ({IMPORTED_LABEL})", column.header),
                        value: cell.value,
                        raw: cell.raw.clone(),
                        reason: cell.reason.clone(),
                        units: column.units,
                        units_basis: column.units_basis.clone(),
                        warnings: column.warnings.clone(),
                        match_state: row.match_state,
                    };
                    sqlx::query(
                        "INSERT INTO measurement_import_values \
                         (import_id, line, position, asset_id, body) VALUES (?1, ?2, ?3, ?4, ?5)",
                    )
                    .bind(id.to_string())
                    .bind(db_count(row.line)?)
                    .bind(i64::from(cell.position))
                    .bind(asset_id.to_string())
                    .bind(to_json(&stored)?)
                    .execute(&mut *conn)
                    .await?;
                }
            }
            sqlx::query(
                "UPDATE measurement_imports SET state = 'confirmed', confirmed_at = ?2, \
                 revision = revision + 1 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            let review = load_review(conn, id).await?;
            let rows = sqlx::query(value_sql!("WHERE v.import_id = ?1"))
                .bind(id.to_string())
                .fetch_all(&mut *conn)
                .await?;
            let values = imported_rows(&rows, &assets, &identities(conn, &attached).await?)?;
            let (attached, unattached) = review
                .rows
                .iter()
                .cloned()
                .partition(|row| row.asset_id.is_some() && !held.contains(&row.line));
            ConfirmedImport { review, attached, unattached, values }
        });
        Ok(confirmed)
    }

    /// Confirmed imported values of `assets`, newest import first. Each reads
    /// `unverified`; its drift is derived from the asset's current evidence
    /// against the import basis without rehashing.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset.
    pub async fn imported_values(&self, assets: &[Uuid]) -> Result<Vec<ImportedValue>> {
        let ids: BTreeSet<Uuid> = assets.iter().copied().collect();
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let loaded: HashMap<Uuid, Asset> = load_assets(&mut snapshot, &ids)
            .await?
            .into_iter()
            .map(|asset| (asset.id, asset))
            .collect();
        let rows = sqlx::query(value_sql!("WHERE v.asset_id IN (SELECT value FROM json_each(?1))"))
            .bind(json_ids(&ids)?)
            .fetch_all(&mut *snapshot)
            .await?;
        let identities = identities(&mut snapshot, &ids).await?;
        snapshot.rollback().await?;
        imported_rows(&rows, &loaded, &identities)
    }
}

fn validate_review(review: &ImportReviewInput) -> Result<BTreeSet<Uuid>> {
    let invalid = |message: String| Err(LibraryError::InvalidInput(message));
    if review.scope.is_empty() {
        return Err(LibraryError::invalid_field("scope", "an import review needs a scope"));
    }
    super::project_inputs::require_distinct(review.scope.iter().copied(), "asset", "scope")?;
    let scope: BTreeSet<Uuid> = review.scope.iter().copied().collect();
    if review.source.sha256.trim().is_empty() {
        return Err(LibraryError::invalid_field(
            "source.sha256",
            "the import source needs its SHA-256",
        ));
    }
    let mut positions = BTreeSet::new();
    for (index, column) in review.columns.iter().enumerate() {
        if !positions.insert(column.position) {
            return Err(LibraryError::invalid_field(
                &format!("columns.{index}.position"),
                format!("column position {} is listed twice", column.position),
            ));
        }
    }
    for asset in review.bases.keys() {
        if !scope.contains(asset) {
            return invalid(format!("basis asset {asset} is outside the import scope"));
        }
    }
    let mut lines = BTreeSet::new();
    let mut indexes = BTreeSet::new();
    for row in &review.rows {
        if !lines.insert(row.line) {
            return invalid(format!("line {} is listed twice", row.line));
        }
        if let Some(index) = row.index {
            if !indexes.insert(index) {
                return invalid(format!("row index {index} is listed twice"));
            }
        }
        validate_row(row, &scope, &review.bases, &positions)?;
    }
    Ok(scope)
}

fn validate_row(
    row: &ImportRow,
    scope: &BTreeSet<Uuid>,
    bases: &BTreeMap<Uuid, ImportBasis>,
    positions: &BTreeSet<u32>,
) -> Result<()> {
    let line = row.line;
    let invalid = |message: String| Err(LibraryError::InvalidInput(message));
    if let Some(outside) = row.candidates.iter().find(|candidate| !scope.contains(candidate)) {
        return invalid(format!("line {line} lists candidate {outside} outside the import scope"));
    }
    match row.match_state {
        RowMatch::MatchedPath | RowMatch::MatchedName => {
            let attached = row.asset_id.filter(|asset| row.candidates.contains(asset));
            if attached.is_none() || row.basis.is_none() {
                return invalid(format!("matched line {line} needs its candidate asset and basis"));
            }
        }
        RowMatch::Ambiguous | RowMatch::Unmatched | RowMatch::Unparsed => {
            if row.asset_id.is_some() || row.basis.is_some() {
                return invalid(format!("line {line} is not matched and attaches no asset"));
            }
            if let Some(missing) = row.candidates.iter().find(|candidate| {
                row.match_state == RowMatch::Ambiguous && !bases.contains_key(candidate)
            }) {
                return invalid(format!("candidate {missing} of line {line} has no review basis"));
            }
        }
        RowMatch::Resolved => {
            return invalid(format!("line {line} cannot be resolved before confirmation"));
        }
    }
    for cell in &row.values {
        if !positions.contains(&cell.position) {
            return invalid(format!("line {line} has a cell at unknown column {}", cell.position));
        }
        if cell.value.is_some_and(|value| !value.is_finite()) {
            return invalid(format!("line {line} column {} is not a finite number", cell.position));
        }
    }
    Ok(())
}

/// Apply the resolutions to a review's rows; one asset per row.
fn resolve_rows(
    reviewed: &[ImportRow],
    review_bases: &BTreeMap<Uuid, ImportBasis>,
    resolutions: &[RowResolution],
) -> Result<Vec<ImportRow>> {
    let mut rows = reviewed.to_vec();
    let mut resolved = BTreeSet::new();
    for resolution in resolutions {
        let index = resolution.index;
        if !resolved.insert(index) {
            return Err(LibraryError::InvalidInput(format!("row index {index} is resolved twice")));
        }
        let row = rows
            .iter_mut()
            .find(|row| row.index == Some(index))
            .ok_or_else(|| LibraryError::InvalidInput(format!("no row has index {index}")))?;
        if row.match_state != RowMatch::Ambiguous {
            return Err(LibraryError::InvalidInput(format!(
                "row index {index} is {}; only an ambiguous row is resolved",
                to_text(&row.match_state)?
            )));
        }
        if !row.candidates.contains(&resolution.asset_id) {
            return Err(LibraryError::InvalidInput(format!(
                "asset {} is not a listed candidate of row index {index}",
                resolution.asset_id
            )));
        }
        let basis = review_bases.get(&resolution.asset_id).cloned().ok_or_else(|| {
            LibraryError::InvalidInput(format!("asset {} has no review basis", resolution.asset_id))
        })?;
        row.match_state = RowMatch::Resolved;
        row.asset_id = Some(resolution.asset_id);
        row.basis = Some(basis);
    }
    let mut attached = BTreeSet::new();
    for row in &rows {
        if let Some(asset) = row.asset_id {
            if !attached.insert(asset) {
                return Err(LibraryError::InvalidInput(format!(
                    "asset {asset} would be attached to more than one row"
                )));
            }
        }
    }
    Ok(rows)
}

/// A row whose frame bytes could not be hashed at review, or hashed to other
/// bytes than the digest `PlateVault` recorded for that frame, never attaches.
fn held_at_review(basis: &ImportBasis) -> bool {
    match (&basis.sha256, &basis.fingerprint.content_sha256) {
        (None, _) => true,
        (Some(current), Some(recorded)) => current != recorded,
        (Some(_), None) => false,
    }
}

/// The reviewed fingerprint with the review's digest when it records none.
fn reviewed_fingerprint(basis: &ImportBasis) -> ObservationFingerprint {
    let mut fingerprint = basis.fingerprint.clone();
    if fingerprint.content_sha256.is_none() {
        fingerprint.content_sha256.clone_from(&basis.sha256);
    }
    fingerprint
}

/// `matches` only when the import's reviewed digest and the asset's known
/// current digest (no rehash owed) are both present and equal; `differs` when
/// the recorded stats differ; every other case, an unavailable asset too, is
/// `unknown` (PIX-FR-01).
fn drift(asset: &Asset, identity: &ContentIdentity, basis: Option<&ImportBasis>) -> Drift {
    let Some(basis) = basis else { return Drift::Unknown };
    if asset.availability != Availability::Available {
        return Drift::Unknown;
    }
    let reviewed = reviewed_fingerprint(basis);
    let mut stats = reviewed.clone();
    stats.content_sha256 = None;
    if !fingerprint_matches(&asset.fingerprint, &stats) {
        return Drift::Differs;
    }
    match (reviewed.content_sha256.as_deref(), trusted_digest(asset, identity)) {
        (Some(reviewed), Some(current)) if reviewed == current => Drift::Matches,
        _ => Drift::Unknown,
    }
}

async fn write_row(
    conn: &mut SqliteConnection,
    import: Uuid,
    row: &ImportRow,
    insert: bool,
) -> Result<()> {
    let sql = if insert {
        "INSERT INTO measurement_import_rows (import_id, line, match_state, asset_id, body) \
         VALUES (?1, ?2, ?3, ?4, ?5)"
    } else {
        "UPDATE measurement_import_rows SET match_state = ?3, asset_id = ?4, body = ?5 \
         WHERE import_id = ?1 AND line = ?2"
    };
    sqlx::query(sql)
        .bind(import.to_string())
        .bind(db_count(row.line)?)
        .bind(to_text(&row.match_state)?)
        .bind(row.asset_id.map(|id| id.to_string()))
        .bind(to_json(row)?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn load_review(conn: &mut SqliteConnection, id: Uuid) -> Result<ImportReview> {
    let row = sqlx::query(
        "SELECT state, revision, format, source, module_version, psf_type, preamble, layout, \
         scope, reviewed_at, confirmed_at FROM measurement_imports WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("import review {id}")))?;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM measurement_import_columns WHERE import_id = ?1 ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM measurement_import_rows WHERE import_id = ?1 ORDER BY line",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    Ok(ImportReview {
        review_id: id,
        revision: revision(row.try_get("revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        format: from_text(&row.try_get::<String, _>("format")?)?,
        source: from_json(&row.try_get::<String, _>("source")?)?,
        module_version: row.try_get("module_version")?,
        psf_type: row.try_get("psf_type")?,
        preamble: from_json(&row.try_get::<String, _>("preamble")?)?,
        layout: from_text(&row.try_get::<String, _>("layout")?)?,
        scope: from_json(&row.try_get::<String, _>("scope")?)?,
        columns: columns.iter().map(|body| from_json(body)).collect::<Result<_>>()?,
        rows: rows.iter().map(|body| from_json(body)).collect::<Result<_>>()?,
        reviewed_at: row.try_get("reviewed_at")?,
        confirmed_at: row.try_get("confirmed_at")?,
    })
}

async fn load_bases(conn: &mut SqliteConnection, id: Uuid) -> Result<BTreeMap<Uuid, ImportBasis>> {
    sqlx::query("SELECT asset_id, basis FROM measurement_import_bases WHERE import_id = ?1")
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| {
            Ok((
                parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                from_json(&row.try_get::<String, _>("basis")?)?,
            ))
        })
        .collect()
}

fn imported_rows(
    rows: &[SqliteRow],
    assets: &HashMap<Uuid, Asset>,
    identities: &HashMap<Uuid, ContentIdentity>,
) -> Result<Vec<ImportedValue>> {
    rows.iter()
        .map(|row| {
            let asset_id = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
            let stored: StoredValue = from_json(&row.try_get::<String, _>("body")?)?;
            let basis: Option<ImportBasis> =
                row.try_get::<Option<String>, _>("basis")?.as_deref().map(from_json).transpose()?;
            let asset = assets.get(&asset_id).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!(
                    "imported value of unloaded asset {asset_id}"
                ))
            })?;
            let position: i64 = row.try_get("position")?;
            Ok(ImportedValue {
                import_id: parse_uuid(&row.try_get::<String, _>("import_id")?)?,
                asset_id,
                column: stored.column,
                position: u32::try_from(position).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt column position {position}"))
                })?,
                label: stored.label,
                value: stored.value,
                raw: stored.raw,
                reason: stored.reason,
                units: stored.units,
                units_basis: stored.units_basis,
                warnings: stored.warnings,
                source: ValueSource::Imported {
                    format: from_text(&row.try_get::<String, _>("format")?)?,
                    module_version: row.try_get("module_version")?,
                    psf_type: row.try_get("psf_type")?,
                },
                match_state: stored.match_state,
                verification: ImportVerification::Unverified,
                drift: drift(
                    asset,
                    &identities.get(&asset_id).cloned().unwrap_or_default(),
                    basis.as_ref(),
                ),
                imported_at: row.try_get::<Option<String>, _>("confirmed_at")?.ok_or_else(
                    || {
                        LibraryError::PersistenceFailure(format!(
                            "imported value of asset {asset_id} has an unconfirmed import"
                        ))
                    },
                )?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use platevault_model::{
        CaptureKey, CaptureMetadata, DecodedBasis, FileIdentity, GroupingResult, ImageFormat,
        ImportCell, InputBasis, LocationRole, MaskCounts, MetricId, MetricValue, PathSensitivity,
        PlaneBasis, SampleFormat, SaturationBasis, SaturationSource, Scaling, ScanBatch, ScanFile,
        SessionCandidate, StarModel, StarRecord, StarState, VolumeIdentity,
    };

    use super::*;
    use crate::LocationRegistration;

    const FRAMES: u32 = 300;
    const MAPPED: u32 = 10;

    fn method() -> MeasurementMethod {
        MeasurementMethod::new("platevault.stars", 1)
    }

    /// One location with `FRAMES` scanned light frames on a synthetic volume.
    async fn indexed(dir: &Path) -> (Catalog, Vec<Asset>) {
        let catalog = Catalog::open(&dir.join("catalog.sqlite")).await.unwrap();
        let root = dir.join("root");
        std::fs::create_dir(&root).unwrap();
        let identity = FileIdentity {
            volume: VolumeIdentity {
                filesystem: "apfs".into(),
                stable_id: Some("vol-measurements".into()),
                file_ids_stable: false,
                case: PathSensitivity::Sensitive,
                normalization: PathSensitivity::Sensitive,
            },
            file_id: None,
        };
        let location = catalog
            .register_location(&LocationRegistration {
                name: "root".into(),
                path: NativePath::from_path(&root),
                role: LocationRole::Captures,
                identity: identity.clone(),
                volume_kind: platevault_model::VolumeKind::Local,
            })
            .await
            .unwrap();
        let files = (0..FRAMES)
            .map(|frame| ScanFile {
                relative_path: NativePath::from_path(Path::new(&format!("f{frame:03}.fits"))),
                fingerprint: ObservationFingerprint {
                    identity: identity.clone(),
                    size_bytes: 2880,
                    modified_ns: i128::from(frame) + 1,
                    content_sha256: None,
                },
                format: ImageFormat::Fits,
                metadata: CaptureMetadata {
                    image_type: Some("LIGHT".into()),
                    filter: Some("Ha".into()),
                    exposure_seconds: Some(60.0),
                    ..CaptureMetadata::default()
                },
            })
            .collect();
        let operation = catalog.begin_scan(location.id, None).await.unwrap();
        let batch = ScanBatch { files, ..ScanBatch::default() };
        catalog
            .apply_scan_batch(operation.id, &identity, &batch, |assets: &[Asset]| GroupingResult {
                sessions: vec![SessionCandidate {
                    key: CaptureKey("Ha".into()),
                    asset_ids: assets.iter().map(|asset| asset.id).collect(),
                    provisional: Vec::new(),
                    date_basis: None,
                    framing: None,
                }],
            })
            .await
            .unwrap();
        let assets = catalog.location_assets(location.id).await.unwrap();
        (catalog, assets)
    }

    /// A run's counters and issues must come from one snapshot: an issue that
    /// commits between the two reads must not show without its count.
    #[tokio::test]
    async fn measurement_run_reads_one_snapshot_across_a_concurrent_issue() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, assets) = indexed(dir.path()).await;
        let ids: Vec<Uuid> = assets.iter().take(2).map(|asset| asset.id).collect();
        let run = catalog.begin_measurement_run(&method(), &ids, 0).await.unwrap();
        let issue = RunIssue {
            asset_id: ids[0],
            kind: platevault_model::LibraryErrorCode::SourceUnavailable,
            parameters: BTreeMap::new(),
        };
        let mut conn = catalog.reader().await.unwrap();
        let single = read_run(&mut conn, run.operation_id, || async {
            catalog.record_run_issue(run.operation_id, &issue).await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(
            single.issues.len() as u64,
            single.counters.unavailable,
            "issues and unavailable count must agree: {single:?}"
        );
        drop(conn);

        let issue = RunIssue { asset_id: ids[1], ..issue };
        let mut conn = catalog.reader().await.unwrap();
        let listed = read_runs(&mut conn, 0, 10, || async {
            catalog.record_run_issue(run.operation_id, &issue).await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(
            listed[0].issues.len() as u64,
            listed[0].counters.unavailable,
            "issues and unavailable count must agree: {:?}",
            listed[0]
        );
        drop(conn);
        catalog.close().await.unwrap();
    }

    /// A measured record with 2000 fitted stars.
    fn large_record(asset: &Asset, run: Uuid) -> MeasurementRecord {
        let method = method();
        let mut fingerprint = asset.fingerprint.clone();
        fingerprint.content_sha256 = Some("ab".repeat(32));
        let stars = (0..2000_u32)
            .map(|index| StarRecord {
                index,
                x: f64::from(index % 100) + 0.25,
                y: f64::from(index / 100) + 0.75,
                state: StarState::Fitted,
                reasons: Vec::new(),
                warnings: Vec::new(),
                peak: 1200.5,
                flux: 15_000.25,
                local_background: 1000.125,
                box_radius: 8,
                model: Some(StarModel::EllipticalGaussian),
                fwhm_major_px: Some(3.25),
                fwhm_minor_px: Some(3.0),
                fwhm_px: Some(3.122),
                eccentricity: Some(0.384),
                position_angle_deg: Some(42.5),
                hfr_px: Some(1.875),
            })
            .collect();
        MeasurementRecord {
            id: Uuid::new_v4(),
            asset_id: asset.id,
            run_id: run,
            method: method.clone(),
            dequeue_sequence: 1,
            basis: InputBasis {
                fingerprint,
                container: ImageFormat::Fits,
                decoded: Some(DecodedBasis {
                    plane: PlaneBasis::Mono,
                    plane_count: 1,
                    sample_format: SampleFormat::Uint16,
                    scaling: Scaling { zero: 0.0, scale: 1.0 },
                    blank: None,
                    width: 1000,
                    height: 1000,
                    saturation: SaturationBasis {
                        level: Some(65535.0),
                        source: SaturationSource::TypeMaximum,
                    },
                }),
            },
            outcome: MeasurementOutcome::Measured {
                metrics: vec![MetricValue::measured(MetricId::FwhmMedian, Units::Px, 3.1, &method)],
                stars,
                masks: MaskCounts::default(),
                truncated: true,
            },
            measured_at: "2026-10-05T10:00:00Z".into(),
        }
    }

    const DIGEST: &str = "5ab3c4e1b0d6f2a79e88c0d1f3a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6";

    /// The bytes of every asset still hash to the reviewed digest.
    fn unchanged(assets: &[Asset]) -> BTreeMap<Uuid, Option<String>> {
        assets.iter().map(|asset| (asset.id, Some(DIGEST.to_owned()))).collect()
    }

    /// Every asset matched by path with `MAPPED` mapped cells: 3000 values.
    fn review(assets: &[Asset]) -> ImportReviewInput {
        let mut columns = vec![identity_column("Index", 0), identity_column("File", 1)];
        columns.extend((0..MAPPED).map(|offset| ImportColumn {
            header: format!("Metric {offset}"),
            position: offset + 2,
            class: ColumnClass::Mapped,
            units: Some(Units::Px),
            units_basis: vec![PreambleEntry { key: "Scale Unit".into(), value: "px".into() }],
            reason: None,
            warnings: Vec::new(),
        }));
        let rows = (1_u64..)
            .zip(assets)
            .map(|(index, asset)| ImportRow {
                line: index + 1,
                index: Some(index),
                file: format!("/elsewhere/{}", asset.relative_path.display()),
                match_state: RowMatch::MatchedName,
                reason: None,
                candidates: vec![asset.id],
                asset_id: Some(asset.id),
                basis: Some(ImportBasis {
                    fingerprint: asset.fingerprint.clone(),
                    sha256: Some(DIGEST.into()),
                }),
                values: (0..MAPPED)
                    .map(|offset| ImportCell {
                        position: offset + 2,
                        raw: format!("{offset}.5"),
                        value: Some(f64::from(offset) + 0.5),
                        reason: None,
                    })
                    .collect(),
            })
            .collect();
        ImportReviewInput {
            format: ImportFormat::SubframeSelectorCsv,
            source: ImportSource {
                path: NativePath::from_path(Path::new("/elsewhere/measurements.csv")),
                size_bytes: 4096,
                sha256: "cd".repeat(32),
            },
            module_version: Some("1.9.3".into()),
            psf_type: Some("Moffat4".into()),
            preamble: vec![PreambleEntry { key: "Scale Unit".into(), value: "px".into() }],
            layout: ExportLayout::Columns30,
            scope: assets.iter().map(|asset| asset.id).collect(),
            columns,
            rows,
            bases: BTreeMap::new(),
        }
    }

    fn identity_column(header: &str, position: u32) -> ImportColumn {
        ImportColumn {
            header: header.into(),
            position,
            class: ColumnClass::Identity,
            units: None,
            units_basis: Vec::new(),
            reason: None,
            warnings: Vec::new(),
        }
    }

    fn kind(error: &LibraryError) -> String {
        error.code().as_str().into()
    }

    /// A disposable `max_page_count` catalog: each write reports
    /// `PersistenceFailure` for `SQLITE_FULL`, nothing persists after reopen
    /// and an unlimited retry succeeds. Each write runs on its own limited
    /// open: `SQLite` may roll an `SQLITE_FULL` transaction back itself, and
    /// the writer then refuses further transactions until it is reopened.
    #[tokio::test]
    async fn sqlite_full_fails_measurement_and_confirmation_writes_with_nothing_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let (catalog, assets) = indexed(dir.path()).await;
        let ids: Vec<Uuid> = assets.iter().map(|asset| asset.id).collect();
        let run = catalog.begin_measurement_run(&method(), &ids[..1], 0).await.unwrap();
        let reviewed = catalog.create_import_review(&review(&assets)).await.unwrap();
        let record = large_record(&assets[0], run.operation_id);
        catalog.limit_writer_pages_for_test().await.unwrap();
        let error = catalog.record_measurement(run.operation_id, &record).await.unwrap_err();
        assert_eq!(kind(&error), "persistence_failure", "{error}");
        assert!(error.to_string().contains("full"), "{error}");
        let running = catalog.measurement_run(run.operation_id).await.unwrap();
        assert_eq!((running.state, running.revision), (RunState::Running, run.revision));
        assert_eq!(running.counters.remaining, 1);
        catalog.close().await.unwrap();

        let limited = Catalog::open(&path).await.unwrap();
        limited.limit_writer_pages_for_test().await.unwrap();
        let error =
            limited.confirm_import(reviewed.review_id, &[], &unchanged(&assets)).await.unwrap_err();
        assert_eq!(kind(&error), "persistence_failure", "{error}");
        assert!(error.to_string().contains("full"), "{error}");
        assert_eq!(limited.import_review(reviewed.review_id).await.unwrap(), reviewed);
        limited.close().await.unwrap();

        let reopened = Catalog::open(&path).await.unwrap();
        assert_eq!(kind(&reopened.measurement(record.id).await.unwrap_err()), "not_found");
        let interrupted = reopened.measurement_run(run.operation_id).await.unwrap();
        assert_eq!(interrupted.state, RunState::Interrupted);
        assert_eq!(interrupted.counters.measured, 0);
        assert_eq!(reopened.import_review(reviewed.review_id).await.unwrap(), reviewed);
        assert_eq!(
            reopened.imported_values(&ids).await.unwrap(),
            [] as [platevault_model::ImportedValue; 0]
        );
        let records = reopened.frame_records(&ids[..1], &method()).await.unwrap();
        assert!(records[0].record.is_none());

        let retry = reopened.begin_measurement_run(&method(), &ids[..1], 0).await.unwrap();
        let record = large_record(&assets[0], retry.operation_id);
        let retried = reopened.record_measurement(retry.operation_id, &record).await.unwrap();
        assert_eq!((retried.counters.measured, retried.counters.remaining), (1, 0));
        assert_eq!(reopened.measurement(record.id).await.unwrap(), record);
        let confirmed =
            reopened.confirm_import(reviewed.review_id, &[], &unchanged(&assets)).await.unwrap();
        assert_eq!(confirmed.review.state, ImportReviewState::Confirmed);
        assert_eq!(confirmed.values.len(), (FRAMES * MAPPED) as usize);
    }
}
