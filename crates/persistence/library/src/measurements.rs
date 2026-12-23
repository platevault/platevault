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

mod identity_runs;
pub use identity_runs::*;
mod import_review;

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
