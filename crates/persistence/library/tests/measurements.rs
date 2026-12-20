// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Measurement runs, cached records, contained reads and reviewed imports in
//! the library catalog (spec 067: PIX-FR-01/06/07/08, PIX-AC-01/04,
//! PV-PIX-SC-03).
#![cfg(unix)]
#![allow(clippy::too_many_lines)]

mod support;

use std::collections::BTreeMap;
use std::io::{Read, Write};

use persistence_library::{Catalog, ImportReviewInput, LocationReferences};
use platevault_model::{
    reasons, Asset, Availability, ColumnClass, DecodedBasis, Drift, ExportLayout, FrameState,
    FrameStateKind, ImageFormat, ImportBasis, ImportCell, ImportColumn, ImportFormat,
    ImportReviewState, ImportRow, ImportSource, ImportVerification, InputBasis, LibraryError,
    Location, LocationLifecycle, MaskCounts, MeasurementFailureCode, MeasurementFailureParameters,
    MeasurementMethod, MeasurementOutcome, MeasurementRecord, MetricId, MetricValue, NativePath,
    PlaneBasis, PreambleEntry, RecordValidity, ReferenceKind, RowMatch, RowResolution, RunIssue,
    RunState, SampleFormat, SaturationBasis, SaturationSource, Scaling, Units, Verification,
};
use sqlx::{Connection, Row};
use support::{kind, scan, sha_of, DiskProbe, Fixture};
use uuid::Uuid;

const FRAMES: [&str; 3] = ["night1/Ha_001.fits", "night1/Ha_002.fits", "night2/OIII_001.fits"];

fn method() -> MeasurementMethod {
    MeasurementMethod::new("platevault.stars", 1)
}

fn bytes_for(index: usize) -> Vec<u8> {
    format!("SIMPLE  =                    T / frame {index}\n").repeat(40 + index).into_bytes()
}

struct Indexed {
    fx: Fixture,
    catalog: Catalog,
    location: Location,
    assets: Vec<Asset>,
}

impl Indexed {
    fn path(&self, index: usize) -> std::path::PathBuf {
        self.fx.root.join(FRAMES[index])
    }
    fn ids(&self) -> Vec<Uuid> {
        self.assets.iter().map(|asset| asset.id).collect()
    }
    async fn refresh(&mut self) {
        self.assets = sorted(self.catalog.location_assets(self.location.id).await.unwrap());
    }
}

fn sorted(mut assets: Vec<Asset>) -> Vec<Asset> {
    assets.sort_by_key(|asset| asset.relative_path.display());
    assets
}

async fn indexed() -> Indexed {
    let fx = Fixture::new();
    for (index, name) in FRAMES.iter().enumerate() {
        fx.write(name, &bytes_for(index));
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &FRAMES).await;
    let assets = sorted(catalog.location_assets(location.id).await.unwrap());
    assert_eq!(assets.len(), 3);
    Indexed { fx, catalog, location, assets }
}

fn record(
    asset: &Asset,
    run: Uuid,
    sequence: u64,
    sha256: &str,
    failed: bool,
) -> MeasurementRecord {
    let method = method();
    let mut fingerprint = asset.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha256.to_owned());
    let outcome = if failed {
        MeasurementOutcome::Failed {
            code: MeasurementFailureCode::UnsupportedFormat,
            parameters: MeasurementFailureParameters::default(),
        }
    } else {
        MeasurementOutcome::Measured {
            metrics: vec![
                MetricValue::measured(MetricId::BackgroundMedian, Units::Dn, 1000.5, &method),
                MetricValue::unavailable(
                    MetricId::FwhmMedian,
                    Units::Px,
                    reasons::NO_FITTED_STARS,
                    &method,
                ),
            ],
            stars: Vec::new(),
            masks: MaskCounts { saturated: 3, ..MaskCounts::default() },
            truncated: false,
        }
    };
    MeasurementRecord {
        id: Uuid::new_v4(),
        asset_id: asset.id,
        run_id: run,
        method,
        dequeue_sequence: sequence,
        basis: InputBasis {
            fingerprint,
            container: ImageFormat::Fits,
            decoded: Some(DecodedBasis {
                plane: PlaneBasis::Mono,
                plane_count: 1,
                sample_format: SampleFormat::Int16,
                scaling: Scaling { zero: 32768.0, scale: 1.0 },
                blank: None,
                width: 8,
                height: 8,
                saturation: SaturationBasis {
                    level: Some(65535.0),
                    source: SaturationSource::TypeMaximum,
                },
            }),
        },
        outcome,
        measured_at: "2026-10-05T10:00:00Z".into(),
    }
}

/// Every non-measurement table as quoted rows, in rowid order.
async fn dump(fx: &Fixture) -> BTreeMap<String, Vec<String>> {
    let url = format!("sqlite://{}?mode=ro", fx.db.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         AND name NOT LIKE 'measurement%' ORDER BY name",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let mut dump = BTreeMap::new();
    for table in tables {
        let columns: Vec<String> =
            sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA table_info({table})")))
                .fetch_all(&mut conn)
                .await
                .unwrap()
                .iter()
                .map(|row| row.get::<String, _>("name"))
                .collect();
        let select = columns
            .iter()
            .map(|column| format!("quote({column})"))
            .collect::<Vec<_>>()
            .join(" || ',' || ");
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {select} FROM {table} ORDER BY rowid"
        )))
        .fetch_all(&mut conn)
        .await
        .unwrap();
        dump.insert(table, rows);
    }
    conn.close().await.unwrap();
    dump
}

/// A dump less `asset_identity` and `assets` (its digest mirror), which every
/// completed or refused contained read may write (PIX-FR-01).
fn without_identity(mut dump: BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
    dump.remove("asset_identity");
    dump.remove("assets");
    dump
}

async fn table_names(path: &std::path::Path) -> Vec<String> {
    let url = format!("sqlite://{}?mode=ro", path.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    let names =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    names
}

#[tokio::test]
async fn measurement_tables_install_at_the_schema_version_and_older_catalogs_are_refused() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    catalog.close().await.unwrap();
    let url = format!("sqlite://{}?mode=ro", fx.db.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!(version, persistence_library::SCHEMA_VERSION);
    let tables = table_names(&fx.db).await;
    for table in [
        "measurement_runs",
        "measurement_records",
        "measurement_imports",
        "measurement_import_values",
    ] {
        assert!(tables.contains(&table.to_owned()), "{table} missing from {tables:?}");
    }

    let older = fx.temp.path().join("older.sqlite");
    let url = format!("sqlite://{}?mode=rwc", older.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query(
        "CREATE TABLE catalog_meta (key TEXT PRIMARY KEY NOT NULL, value INTEGER NOT NULL) STRICT",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("INSERT INTO catalog_meta (key, value) VALUES ('schema_version', ?1)")
        .bind(persistence_library::SCHEMA_VERSION + 1)
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    match Catalog::open(&older).await {
        Err(LibraryError::InvalidInput(message)) => {
            assert!(
                message.contains(&(persistence_library::SCHEMA_VERSION + 1).to_string()),
                "{message}"
            );
        }
        Err(other) => panic!("expected InvalidInput, got {other:?}"),
        Ok(_) => panic!("an older catalog opened"),
    }
    assert_eq!(table_names(&older).await, vec!["catalog_meta".to_owned()], "no DDL ran");
}

#[tokio::test]
async fn contained_reads_hash_exactly_the_consumed_bytes_and_refuse_links_and_changes() {
    let mut ix = indexed().await;
    let before = dump(&ix.fx).await;
    let first = ix.assets[0].clone();
    let read = ix
        .catalog
        .open_contained(first.id, DiskProbe, |reader: &mut dyn Read| {
            let mut head = vec![0; 100];
            reader
                .read_exact(&mut head)
                .map_err(|error| LibraryError::SourceUnavailable(error.to_string()))?;
            Ok(head)
        })
        .await
        .unwrap();
    let bytes = std::fs::read(ix.path(0)).unwrap();
    assert_eq!(read.value, bytes[..100]);
    assert_eq!(read.sha256, sha_of(&ix.path(0)), "the unread remainder is hashed too");
    assert_eq!(read.fingerprint.content_sha256.as_deref(), Some(read.sha256.as_str()));
    assert_eq!(read.fingerprint.size_bytes, bytes.len() as u64);
    assert_eq!(read.asset.id, first.id);
    let whole = ix
        .catalog
        .open_contained(first.id, DiskProbe, |reader: &mut dyn Read| {
            let mut all = Vec::new();
            reader
                .read_to_end(&mut all)
                .map_err(|error| LibraryError::SourceUnavailable(error.to_string()))?;
            Ok(all)
        })
        .await
        .unwrap();
    assert_eq!(whole.value, bytes);
    assert_eq!(whole.sha256, read.sha256);
    assert_eq!(
        without_identity(dump(&ix.fx).await),
        without_identity(before.clone()),
        "a contained read writes no row but the content identity"
    );
    assert!(ix.catalog.asset(first.id).await.unwrap().last_verified_at.is_none());

    std::fs::remove_file(ix.path(1)).unwrap();
    std::os::unix::fs::symlink(ix.path(0), ix.path(1)).unwrap();
    let linked =
        ix.catalog.open_contained(ix.assets[1].id, DiskProbe, |_: &mut dyn Read| Ok(())).await;
    let error = linked.expect_err("a linked leaf is refused");
    assert!(
        ["invalid_input", "identity_conflict", "source_unavailable"]
            .contains(&kind(&error).as_str()),
        "{error:?}"
    );

    let changing = ix.path(2);
    let changed = ix
        .catalog
        .open_contained(ix.assets[2].id, DiskProbe, move |reader: &mut dyn Read| {
            let mut head = [0; 10];
            reader
                .read_exact(&mut head)
                .map_err(|error| LibraryError::SourceUnavailable(error.to_string()))?;
            let mut file = std::fs::OpenOptions::new().append(true).open(&changing).unwrap();
            file.write_all(b"appended while reading").unwrap();
            Ok(head)
        })
        .await;
    assert_eq!(kind(&changed.expect_err("a changed source is refused")), "identity_conflict");
    ix.refresh().await;
    // A refused changed source writes only the identity invalidation.
    assert_eq!(without_identity(dump(&ix.fx).await), without_identity(before));
}

/// Main's D19 rule: a contained read is of the recorded file. A file swapped
/// in at the same path with equal size and nanosecond mtime is a different
/// file and is refused; bytes rewritten in place keep the recorded file and
/// are read with their current digest.
#[tokio::test]
async fn open_contained_refuses_replaced_file_with_equal_stats() {
    let ix = indexed().await;
    let before = dump(&ix.fx).await;
    let read_all = |reader: &mut dyn Read| {
        let mut all = Vec::new();
        reader
            .read_to_end(&mut all)
            .map_err(|error| LibraryError::SourceUnavailable(error.to_string()))?;
        Ok(all)
    };

    let replaced = ix.path(0);
    let original = std::fs::metadata(&replaced).unwrap();
    let mut bytes = std::fs::read(&replaced).unwrap();
    bytes[0] ^= 0x01;
    let staged = replaced.with_extension("staged");
    std::fs::write(&staged, &bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(original.modified().unwrap())
        .unwrap();
    std::fs::rename(&staged, &replaced).unwrap();
    let swapped = std::fs::metadata(&replaced).unwrap();
    assert_eq!(swapped.len(), original.len());
    assert_eq!(swapped.modified().unwrap(), original.modified().unwrap());
    assert_ne!(
        std::os::unix::fs::MetadataExt::ino(&swapped),
        std::os::unix::fs::MetadataExt::ino(&original)
    );
    let refused = ix.catalog.open_contained(ix.assets[0].id, DiskProbe, read_all).await;
    assert_eq!(kind(&refused.expect_err("a replaced file is refused")), "identity_conflict");

    let rewritten = ix.path(1);
    let original = std::fs::metadata(&rewritten).unwrap();
    let mut bytes = std::fs::read(&rewritten).unwrap();
    bytes[0] ^= 0x01;
    std::fs::write(&rewritten, &bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&rewritten)
        .unwrap()
        .set_modified(original.modified().unwrap())
        .unwrap();
    let read = ix.catalog.open_contained(ix.assets[1].id, DiskProbe, read_all).await.unwrap();
    assert_eq!(read.value, bytes, "the recorded file is read as it is now");
    assert_eq!(read.sha256, sha_of(&rewritten));
    assert_eq!(
        without_identity(dump(&ix.fx).await),
        without_identity(before),
        "a contained read writes no row but the content identity"
    );
}

fn state(basis: &persistence_library::FrameRecordBasis) -> FrameState {
    FrameState::derive(
        &basis.asset,
        basis.record.as_ref(),
        basis.validity,
        basis.queued,
        Vec::new(),
    )
}

#[tokio::test]
async fn frame_record_validity_follows_fingerprints_digests_methods_and_availability() {
    let mut ix = indexed().await;
    let ids = ix.ids();
    let run = ix.catalog.begin_measurement_run(&method(), &ids, 0).await.unwrap();
    let pending = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    assert!(pending.iter().all(|basis| basis.queued && basis.validity == RecordValidity::Absent));
    assert!(pending.iter().all(|basis| state(basis).state == FrameStateKind::Pending));
    let wrong = "00".repeat(32);
    for (index, asset) in ix.assets.clone().iter().enumerate() {
        let sha = if index == 1 { wrong.clone() } else { sha_of(&ix.path(index)) };
        ix.catalog
            .record_measurement(
                run.operation_id,
                &record(asset, run.operation_id, index as u64 + 1, &sha, false),
            )
            .await
            .unwrap();
    }
    ix.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
    let before = dump(&ix.fx).await;
    let records = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    assert_eq!(
        dump(&ix.fx).await,
        before,
        "reading frame records starts no hash and writes nothing"
    );
    assert_eq!(records.iter().map(|basis| basis.asset.id).collect::<Vec<_>>(), ids);
    for basis in &records {
        assert_eq!(
            basis.validity,
            RecordValidity::Stale,
            "a record committed with no hash bound reads valid only once the bytes rehash"
        );
        assert!(basis.record.is_some(), "the record stays visible");
        assert!(!basis.queued);
    }

    // Rehashed bytes that match the record's digest read it valid.
    for index in [0, 2] {
        ix.catalog.verify_digest(ix.assets[index].id, DiskProbe).await.unwrap();
    }
    let records = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    for index in [0, 2] {
        let basis = &records[index];
        assert_eq!(basis.validity, RecordValidity::Valid);
        let state = state(basis);
        assert_eq!(state.state, FrameStateKind::Cached);
        assert_eq!(state.verification, Some(Verification::Current));
        assert_eq!(state.values.len(), 2);
    }
    let bumped = ix
        .catalog
        .frame_records(&ids, &MeasurementMethod::new("platevault.stars", 2))
        .await
        .unwrap();
    assert!(bumped.iter().all(|basis| basis.validity == RecordValidity::Stale));
    assert!(bumped.iter().all(|basis| state(basis).state == FrameStateKind::NotMeasured));

    // A rehash of the current bytes binds a digest that is not the record's.
    ix.catalog.verify_digest(ix.assets[1].id, DiskProbe).await.unwrap();
    let records = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Valid);
    assert_eq!(records[1].validity, RecordValidity::Stale);
    assert!(state(&records[1]).values.is_empty(), "a stale record supplies no value");

    // A rescan records a changed fingerprint.
    ix.fx.write(FRAMES[2], b"rewritten with different bytes");
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    ix.refresh().await;
    let records = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    assert_eq!(records[2].validity, RecordValidity::Stale);
    assert_eq!(state(&records[2]).state, FrameStateKind::NotMeasured);

    // An offline copy keeps its valid record, labelled last observed.
    let unplugged = ix.fx.root.with_extension("unplugged");
    std::fs::rename(&ix.fx.root, &unplugged).unwrap();
    let location = ix
        .catalog
        .mark_location_unavailable(ix.location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let records = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    assert_eq!(records[0].asset.availability, Availability::Offline);
    assert_eq!(records[0].validity, RecordValidity::Valid);
    let offline = state(&records[0]);
    assert_eq!(
        (offline.state, offline.verification),
        (FrameStateKind::Cached, Some(Verification::LastObserved))
    );
    let gone = state(&records[2]);
    assert_eq!(
        (gone.state, gone.reason.as_deref()),
        (FrameStateKind::Unavailable, Some("offline"))
    );

    // Retiring the location keeps the records as history; the copies read unavailable.
    let assets = ix.catalog.location_assets(location.id).await.unwrap();
    let references = LocationReferences {
        assets: assets.iter().map(|asset| asset.id).collect(),
        references: Vec::new(),
        consulted: vec![ReferenceKind::Project, ReferenceKind::Calibration],
    };
    let review = ix.catalog.review_retire_location(location.id, &references).await.unwrap();
    let retired = ix
        .catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap();
    assert_eq!(retired.lifecycle, LocationLifecycle::Retired);
    let records = ix.catalog.frame_records(&ids, &method()).await.unwrap();
    for basis in &records {
        assert_eq!(basis.asset.availability, Availability::Retired);
        assert!(basis.record.is_some(), "records stay as history");
        let state = state(basis);
        assert_eq!(
            (state.state, state.reason.as_deref()),
            (FrameStateKind::Unavailable, Some("retired"))
        );
    }
}

#[tokio::test]
async fn one_run_runs_at_a_time_and_counters_issues_and_interruption_are_durable() {
    let mut ix = indexed().await;
    let ids = ix.ids();
    let before = dump(&ix.fx).await;
    let run = ix.catalog.begin_measurement_run(&method(), &ids[..2], 1).await.unwrap();
    assert_eq!((run.state, run.revision), (RunState::Running, 1));
    assert_eq!(
        (run.counters.requested, run.counters.already_cached, run.counters.remaining),
        (3, 1, 2)
    );
    let second = ix.catalog.begin_measurement_run(&method(), &ids[2..], 0).await.unwrap_err();
    assert!(
        matches!(second, LibraryError::Conflict { id, .. } if id == run.operation_id),
        "{second:?}"
    );
    let run = ix.catalog.extend_measurement_run(run.operation_id, &ids[1..], 0).await.unwrap();
    assert_eq!(
        (run.counters.requested, run.counters.remaining, run.revision),
        (4, 3, 2),
        "an asset already queued is not queued twice"
    );
    let measured = record(&ix.assets[0], run.operation_id, 1, &sha_of(&ix.path(0)), false);
    let run = ix.catalog.record_measurement(run.operation_id, &measured).await.unwrap();
    assert_eq!((run.counters.measured, run.counters.remaining, run.revision), (1, 2, 3));
    assert_eq!(ix.catalog.measurement(measured.id).await.unwrap(), measured);
    let issue = RunIssue {
        asset_id: ids[1],
        kind: platevault_model::LibraryErrorCode::SourceUnavailable,
        parameters: BTreeMap::new(),
    };
    let run = ix.catalog.record_run_issue(run.operation_id, &issue).await.unwrap();
    assert_eq!((run.counters.unavailable, run.counters.remaining), (1, 1));
    assert_eq!(run.issues, vec![issue.clone()]);
    assert_eq!(dump(&ix.fx).await, before, "measurement writes touch only measurement tables");

    // The source changed after it was read: an issue instead of a record.
    let stale = record(&ix.assets[2], run.operation_id, 2, &sha_of(&ix.path(2)), false);
    ix.fx.write(FRAMES[2], b"changed after the read");
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    ix.refresh().await;
    let run = ix.catalog.record_measurement(run.operation_id, &stale).await.unwrap();
    assert_eq!(
        (run.counters.measured, run.counters.unavailable, run.counters.remaining),
        (1, 2, 0)
    );
    assert_eq!(run.issues[1].asset_id, ids[2]);
    assert_eq!(run.issues[1].kind, platevault_model::LibraryErrorCode::IdentityConflict);
    assert_eq!(kind(&ix.catalog.measurement(stale.id).await.unwrap_err()), "not_found");
    assert!(ix.catalog.frame_records(&ids[2..], &method()).await.unwrap()[0].record.is_none());

    let refused =
        ix.catalog.finish_measurement_run(run.operation_id, RunState::Running).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input");
    let done =
        ix.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
    assert_eq!(done.state, RunState::Completed);
    assert!(done.finished_at.is_some());
    let late = record(&ix.assets[1], run.operation_id, 3, &sha_of(&ix.path(1)), false);
    assert!(matches!(
        ix.catalog.record_measurement(run.operation_id, &late).await,
        Err(LibraryError::Conflict { .. })
    ));

    let next = ix.catalog.begin_measurement_run(&method(), &ids[1..2], 0).await.unwrap();
    let failed = record(&ix.assets[1], next.operation_id, 1, &sha_of(&ix.path(1)), true);
    let next = ix.catalog.record_measurement(next.operation_id, &failed).await.unwrap();
    assert_eq!((next.counters.failed, next.counters.remaining), (1, 0));
    // A failure reads as one once a rehash proves the bytes it read.
    ix.catalog.verify_digest(ix.assets[1].id, DiskProbe).await.unwrap();
    let failed_state = state(&ix.catalog.frame_records(&ids[1..2], &method()).await.unwrap()[0]);
    assert_eq!(
        (failed_state.state, failed_state.reason.as_deref()),
        (FrameStateKind::Failed, Some("unsupported_format"))
    );
    let open = ix.catalog.begin_measurement_run(&method(), &ids[..1], 0).await;
    assert!(open.is_err(), "the second run is still Running");
    ix.catalog.close().await.unwrap();

    let reopened = Catalog::open(&ix.fx.db).await.unwrap();
    let interrupted = reopened.measurement_run(next.operation_id).await.unwrap();
    assert_eq!(interrupted.state, RunState::Interrupted);
    assert_eq!(interrupted.revision, next.revision + 1);
    let runs = reopened.list_measurement_runs(0, 10).await.unwrap();
    assert_eq!(
        runs.iter().map(|run| run.operation_id).collect::<Vec<_>>(),
        vec![next.operation_id, run.operation_id]
    );
    assert_eq!(reopened.measurement(measured.id).await.unwrap(), measured);
    assert_eq!(reopened.measurement(failed.id).await.unwrap(), failed);
}

fn column(
    header: &str,
    position: u32,
    class: ColumnClass,
    units: Option<Units>,
    reason: Option<&str>,
) -> ImportColumn {
    ImportColumn {
        header: header.into(),
        position,
        class,
        units,
        units_basis: units
            .map(|_| vec![PreambleEntry { key: "Scale Unit".into(), value: "arcsec".into() }])
            .unwrap_or_default(),
        reason: reason.map(str::to_owned),
        warnings: Vec::new(),
    }
}

/// One CSV row; an attached row carries its asset and the SHA-256 it was
/// reviewed against.
fn row(
    line: u64,
    file: &str,
    state: RowMatch,
    candidates: Vec<Uuid>,
    attached: Option<(&Asset, String)>,
    fwhm: &str,
) -> ImportRow {
    ImportRow {
        line,
        index: Some(line - 1),
        file: file.into(),
        match_state: state,
        reason: None,
        candidates,
        asset_id: attached.as_ref().map(|(asset, _)| asset.id),
        basis: attached.map(|(asset, sha256)| ImportBasis {
            fingerprint: asset.fingerprint.clone(),
            sha256: Some(sha256),
        }),
        values: vec![ImportCell {
            position: 2,
            raw: fwhm.into(),
            value: fwhm.parse().ok(),
            reason: None,
        }],
    }
}

/// The SHA-256 of every asset's bytes now, as the caller hashes them before
/// confirming.
fn current(ix: &Indexed) -> std::collections::BTreeMap<Uuid, Option<String>> {
    ix.assets
        .iter()
        .enumerate()
        .map(|(index, asset)| (asset.id, Some(sha_of(&ix.path(index)))))
        .collect()
}

fn review_input(ix: &Indexed) -> ImportReviewInput {
    let [first, second, third] = [&ix.assets[0], &ix.assets[1], &ix.assets[2]];
    ImportReviewInput {
        format: ImportFormat::SubframeSelectorCsv,
        source: ImportSource {
            path: NativePath::from_path(&ix.fx.temp.path().join("measurements.csv")),
            size_bytes: 1234,
            sha256: "ab".repeat(32),
        },
        module_version: Some("1.9.3".into()),
        psf_type: Some("Moffat4".into()),
        preamble: vec![PreambleEntry { key: "Scale Unit".into(), value: "arcsec".into() }],
        layout: ExportLayout::Columns30,
        scope: ix.ids(),
        columns: vec![
            column("Index", 0, ColumnClass::Identity, None, None),
            column("File", 1, ColumnClass::Identity, None, None),
            column("FWHM", 2, ColumnClass::Mapped, Some(Units::Arcsec), None),
            column(
                "Approved",
                3,
                ColumnClass::Excluded,
                None,
                Some(reasons::DECISION_NOT_IMPORTED),
            ),
        ],
        rows: vec![
            row(
                2,
                "/other/machine/night1/Ha_001.fits",
                RowMatch::MatchedPath,
                vec![first.id],
                Some((first, sha_of(&ix.path(0)))),
                "2.50",
            ),
            row(
                3,
                "C:/lights/OIII_001.fits",
                RowMatch::Ambiguous,
                vec![second.id, third.id],
                None,
                "3.10",
            ),
            row(4, "/elsewhere/unknown.fits", RowMatch::Unmatched, Vec::new(), None, "2.90"),
        ],
        bases: [first, second, third]
            .into_iter()
            .enumerate()
            .map(|(index, asset)| {
                let sha256 = Some(sha_of(&ix.path(index)));
                (asset.id, ImportBasis { fingerprint: asset.fingerprint.clone(), sha256 })
            })
            .collect(),
    }
}

#[tokio::test]
async fn reviewed_imports_confirm_once_within_candidates_and_against_unchanged_assets() {
    let mut ix = indexed().await;
    let candidates = ix.catalog.import_candidates(&ix.ids()).await.unwrap();
    assert_eq!(candidates.len(), 3);
    let first = candidates.iter().find(|candidate| candidate.asset_id == ix.assets[0].id).unwrap();
    assert_eq!(first.basename.as_deref(), Some("Ha_001.fits"));
    assert_eq!(first.path, NativePath::from_path(&ix.path(0)));
    assert_eq!(first.path_text.as_deref(), ix.path(0).to_str());
    assert_eq!(first.sha256, None, "no digest is recorded yet");

    let before = dump(&ix.fx).await;
    let review = ix.catalog.create_import_review(&review_input(&ix)).await.unwrap();
    assert_eq!((review.state, review.revision), (ImportReviewState::Reviewed, 1));
    assert_eq!(review.rows.len(), 3);
    assert_eq!(ix.catalog.import_review(review.review_id).await.unwrap(), review);
    assert!(
        ix.catalog.imported_values(&ix.ids()).await.unwrap().is_empty(),
        "a review attaches nothing"
    );

    let outside = [RowResolution { index: 2, asset_id: ix.assets[0].id }];
    let error =
        ix.catalog.confirm_import(review.review_id, &outside, &current(&ix)).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    let not_ambiguous = [RowResolution { index: 1, asset_id: ix.assets[0].id }];
    assert_eq!(
        kind(
            &ix.catalog
                .confirm_import(review.review_id, &not_ambiguous, &current(&ix))
                .await
                .unwrap_err()
        ),
        "invalid_input"
    );
    assert_eq!(
        ix.catalog.import_review(review.review_id).await.unwrap(),
        review,
        "nothing written on refusal"
    );
    assert_eq!(dump(&ix.fx).await, before);

    // The resolved asset changed since review: the whole import is refused.
    ix.fx.write(FRAMES[1], b"changed after review");
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    ix.refresh().await;
    let changed = [RowResolution { index: 2, asset_id: ix.assets[1].id }];
    assert!(matches!(
        ix.catalog.confirm_import(review.review_id, &changed, &current(&ix)).await,
        Err(LibraryError::Conflict { .. })
    ));
    assert_eq!(ix.catalog.import_review(review.review_id).await.unwrap(), review);

    // Imported values match only a known current digest (PIX-FR-01).
    for asset in ix.assets.clone() {
        ix.catalog.verify_digest(asset.id, DiskProbe).await.unwrap();
    }
    ix.refresh().await;
    let before = dump(&ix.fx).await;
    let resolve = [RowResolution { index: 2, asset_id: ix.assets[2].id }];
    let confirmed =
        ix.catalog.confirm_import(review.review_id, &resolve, &current(&ix)).await.unwrap();
    assert_eq!(dump(&ix.fx).await, before, "confirmation writes only import tables");
    assert_eq!(confirmed.review.state, ImportReviewState::Confirmed);
    assert_eq!(confirmed.review.revision, 2);
    assert!(confirmed.review.confirmed_at.is_some());
    assert_eq!(confirmed.attached.iter().map(|row| row.line).collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(confirmed.attached[1].match_state, RowMatch::Resolved);
    assert_eq!(confirmed.attached[1].asset_id, Some(ix.assets[2].id));
    assert_eq!(confirmed.unattached.iter().map(|row| row.line).collect::<Vec<_>>(), vec![4]);
    assert_eq!(confirmed.values.len(), 2);
    for value in &confirmed.values {
        assert_eq!(value.verification, ImportVerification::Unverified);
        assert_eq!(value.drift, Drift::Matches);
        assert_eq!(value.units, Some(Units::Arcsec));
        assert_eq!(value.column, "FWHM");
    }
    let again =
        ix.catalog.confirm_import(review.review_id, &resolve, &current(&ix)).await.unwrap_err();
    assert!(
        matches!(again, LibraryError::Conflict { .. }),
        "confirmation is single-use: {again:?}"
    );

    let ids = ix.ids();
    let values = ix.catalog.imported_values(&ids).await.unwrap();
    assert_eq!(values.len(), 2);
    assert_eq!(
        values.iter().find(|value| value.asset_id == ix.assets[0].id).unwrap().value,
        Some(2.5)
    );
    ix.catalog.close().await.unwrap();
    let reopened = Catalog::open(&ix.fx.db).await.unwrap();
    assert_eq!(reopened.import_review(review.review_id).await.unwrap(), confirmed.review);
    assert_eq!(reopened.imported_values(&ids).await.unwrap(), values);

    // A later change to an attached asset reads as drift, never as a new value.
    ix.fx.write(FRAMES[0], b"rewritten after import");
    scan(&reopened, &ix.fx, &ix.location, &FRAMES).await;
    let drifted = reopened.imported_values(&ids[..1]).await.unwrap();
    assert_eq!(drifted[0].drift, Drift::Differs);
    assert_eq!(drifted[0].value, Some(2.5));

    // Astra n2ikv fix3 repro 5: bytes rewritten under equal stats, then a
    // refused or an unproven identity: drift never reads Matches.
    let other_id = values.iter().find(|v| v.asset_id != ix.assets[0].id).unwrap().asset_id;
    let index = ix.assets.iter().position(|asset| asset.id == other_id).unwrap();
    let other = &[other_id][..];
    let path = ix.fx.root.join(FRAMES[index]);
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    assert_eq!(
        reopened.imported_values(other).await.unwrap()[0].drift,
        Drift::Matches,
        "no observation yet"
    );
    let _ = reopened.verify_digest(other[0], DiskProbe).await;
    assert_eq!(reopened.imported_values(other).await.unwrap()[0].drift, Drift::Unknown);
    reopened.invalidate_content(other[0]).await.unwrap();
    assert_eq!(reopened.imported_values(other).await.unwrap()[0].drift, Drift::Unknown);
}

/// A refused import review names its known field (spec 063 FR-045).
#[tokio::test]
async fn a_refused_import_review_names_its_field() {
    let ix = indexed().await;
    let field = |error: LibraryError| {
        let path = error.field().unwrap_or_else(|| panic!("{error:?} names no field"));
        let wire = error.response(None, None).field.map(|field| field.to_string());
        assert_eq!(wire.as_deref(), Some(path.as_str()), "the wire names the field");
        path.to_string()
    };
    let mut no_scope = review_input(&ix);
    no_scope.scope.clear();
    let error = ix.catalog.create_import_review(&no_scope).await.unwrap_err();
    assert_eq!(field(error), "scope");
    let mut no_digest = review_input(&ix);
    no_digest.source.sha256 = "  ".into();
    let error = ix.catalog.create_import_review(&no_digest).await.unwrap_err();
    assert_eq!(field(error), "source.sha256");
    let mut repeated = review_input(&ix);
    repeated.columns[3].position = 1;
    let error = ix.catalog.create_import_review(&repeated).await.unwrap_err();
    assert_eq!(field(error), "columns.3.position");
    let mut twice = review_input(&ix);
    twice.scope = vec![ix.assets[0].id, ix.assets[1].id, ix.assets[0].id];
    let error = ix.catalog.create_import_review(&twice).await.unwrap_err();
    assert_eq!(field(error), "scope.2");
}

/// Rewrite `index`'s bytes in place and set its mtime back to `modified`.
fn rewrite_keeping_mtime(
    ix: &Indexed,
    index: usize,
    bytes: &[u8],
    modified: std::time::SystemTime,
) {
    let path = ix.path(index);
    std::fs::write(&path, bytes).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
}

/// Measure `index` in a run of its own from its current bytes, as a worker
/// does: the read's epoch first, then the record and its digest by CAS.
async fn measure(ix: &Indexed, index: usize) -> MeasurementRecord {
    let asset = &ix.assets[index];
    let run = ix.catalog.begin_measurement_run(&method(), &[asset.id], 0).await.unwrap();
    let epoch = ix.catalog.content_identity(asset.id).await.unwrap().epoch;
    let measured = record(asset, run.operation_id, 1, &sha_of(&ix.path(index)), false);
    ix.catalog.record_measurement_read(run.operation_id, &measured, epoch).await.unwrap();
    ix.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
    measured
}

/// PIX-FR-01, PIX-FR-06, J22 S15a/S15b: a re-measurement of changed bytes keeps
/// the earlier record as history for the earlier digest, and restoring those
/// bytes reads it valid again. Re-measuring the same bytes replaces it.
#[tokio::test]
async fn earlier_records_stay_history_per_content_digest_and_read_valid_when_bytes_return() {
    let mut ix = indexed().await;
    let original = std::fs::read(ix.path(0)).unwrap();
    let modified = std::fs::metadata(ix.path(0)).unwrap().modified().unwrap();
    let first = measure(&ix, 0).await;

    // Replaced in place with equal size and mtime; the rehash sees other bytes
    // and clears the identity.
    let mut replaced = original.clone();
    replaced[0] ^= 0x01;
    rewrite_keeping_mtime(&ix, 0, &replaced, modified);
    ix.catalog.verify_digest(ix.assets[0].id, DiskProbe).await.unwrap();
    let id = [ix.assets[0].id];
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].identity.current_digest, Some(sha_of(&ix.path(0))));
    assert_eq!(records[0].validity, RecordValidity::Stale, "other bytes never read valid");
    let second = measure(&ix, 0).await;
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&second));
    assert_eq!(records[0].validity, RecordValidity::Valid);
    assert_eq!(
        records[0].earlier,
        vec![first.clone()],
        "the first bytes' record is listed as earlier"
    );
    assert_eq!(
        ix.catalog.measurement(first.id).await.unwrap(),
        first,
        "the earlier record stays as history for the earlier digest"
    );

    // The original bytes come back: a rescan, then the rehash.
    let grown = [original.clone(), b"x".to_vec()].concat();
    ix.fx.write(FRAMES[0], &grown);
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    rewrite_keeping_mtime(&ix, 0, &original, modified);
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    ix.catalog.verify_digest(ix.assets[0].id, DiskProbe).await.unwrap();
    ix.refresh().await;
    assert_eq!(ix.assets[0].fingerprint.content_sha256.as_deref(), first.basis.sha256());
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&first), "the restored bytes read their record");
    assert_eq!(records[0].validity, RecordValidity::Valid);
    assert_eq!(records[0].earlier, vec![second.clone()], "the other bytes' record is history");
    assert_eq!(ix.catalog.measurement(second.id).await.unwrap(), second);

    // Measuring the same bytes again replaces their record.
    let third = measure(&ix, 0).await;
    assert_eq!(kind(&ix.catalog.measurement(first.id).await.unwrap_err()), "not_found");
    assert_eq!(ix.catalog.measurement(second.id).await.unwrap(), second);
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&third));

    // The replaced bytes come back at a new mtime: their digest proves them.
    let later = modified + std::time::Duration::from_secs(60);
    rewrite_keeping_mtime(&ix, 0, &replaced, later);
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    ix.catalog.verify_digest(ix.assets[0].id, DiskProbe).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&second), "the digest picks history");
    assert_eq!(records[0].validity, RecordValidity::Valid, "same bytes, another mtime");

    // Other bytes at the earlier record's size and mtime, with no digest yet:
    // equal stats are no proof, so history is not picked.
    let mut other = original.clone();
    other[1] ^= 0x01;
    rewrite_keeping_mtime(&ix, 0, &other, modified);
    scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    ix.refresh().await;
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].identity.current_digest, None, "the rescan invalidated it");
    assert_eq!(records[0].record.as_ref(), Some(&third), "the latest stays the record");
    assert_ne!(Some(sha_of(&ix.path(0)).as_str()), third.basis.sha256());
    assert_eq!(records[0].validity, RecordValidity::Stale, "equal stats never read valid");
}

/// The measuring read's digest is an observation of the asset's content: in
/// the transaction that commits its record it binds to an asset that holds no
/// digest, replaces another bytes' digest, and finishes a pending rehash.
#[tokio::test]
async fn a_measured_record_observes_its_stream_digest_as_the_asset_identity() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    let sha = sha_of(&ix.path(0));

    // Bound by CAS on the read's epoch: valid at once.
    let run = ix.catalog.begin_measurement_run(&method(), &id, 0).await.unwrap();
    let epoch = ix.catalog.content_identity(id[0]).await.unwrap().epoch;
    let measured = record(&ix.assets[0], run.operation_id, 1, &sha, false);
    ix.catalog.record_measurement_read(run.operation_id, &measured, epoch).await.unwrap();
    ix.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].identity.current_digest.as_deref(), Some(sha.as_str()));
    assert_eq!(records[0].validity, RecordValidity::Valid);

    // A read whose epoch an observation passed binds nothing, and the record
    // it commits reads Stale.
    let run = ix.catalog.begin_measurement_run(&method(), &id, 0).await.unwrap();
    let epoch = ix.catalog.content_identity(id[0]).await.unwrap().epoch;
    ix.catalog.invalidate_content(id[0]).await.unwrap();
    let late = record(&ix.assets[0], run.operation_id, 1, &sha, false);
    ix.catalog.record_measurement_read(run.operation_id, &late, epoch).await.unwrap();
    ix.catalog.finish_measurement_run(run.operation_id, RunState::Completed).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&late));
    assert_eq!(records[0].identity.current_digest, None);
    assert_eq!(records[0].validity, RecordValidity::Stale, "a later invalidation wins");

    // A hash owed for Review is settled by the measuring read.
    let owed = [ix.assets[1].id];
    ix.catalog.observe_for_review(&owed).await.unwrap();
    let run = ix.catalog.begin_measurement_run(&method(), &owed, 0).await.unwrap();
    let epoch = ix.catalog.content_identity(owed[0]).await.unwrap().epoch;
    let sha1 = sha_of(&ix.path(1));
    let other = record(&ix.assets[1], run.operation_id, 1, &sha1, false);
    ix.catalog.record_measurement_read(run.operation_id, &other, epoch).await.unwrap();
    let identity = ix.catalog.content_identity(owed[0]).await.unwrap();
    assert_eq!(identity.current_digest.as_deref(), Some(sha1.as_str()));
    assert!(!identity.pending);
}

/// Mark `asset` rehash pending, as a rehash run does, keeping its digest.
async fn set_pending(ix: &Indexed, asset: Uuid, pending: bool) {
    let url = format!("sqlite://{}", ix.fx.db.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query("UPDATE assets SET verification_pending = ?1 WHERE id = ?2")
        .bind(i64::from(pending))
        .bind(asset.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
}

/// PIX-FR-01, PIX-FR-06: a rehash owed for an asset's digest makes a matching
/// record Verifying, never Valid, and gives an import candidate no digest; the
/// record stays visible. With no identity at all it reads Stale.
#[tokio::test]
async fn a_pending_rehash_proves_no_digest_for_validity_or_import() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    let candidate = |candidates: Vec<platevault_model::ImportCandidate>| {
        candidates.into_iter().find(|c| c.asset_id == id[0]).unwrap().sha256
    };

    // A record of the asset with no identity: Stale, and no import digest.
    let run = ix.catalog.begin_measurement_run(&method(), &id, 0).await.unwrap();
    let measured = record(&ix.assets[0], run.operation_id, 1, &sha_of(&ix.path(0)), false);
    store_without_observing(&ix, &measured).await;
    ix.catalog.finish_measurement_run(run.operation_id, RunState::Failed).await.unwrap();
    let digest = measured.basis.sha256().map(str::to_owned);
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].asset.fingerprint.content_sha256, None);
    assert_eq!(records[0].record.as_ref(), Some(&measured), "the record stays visible");
    assert_eq!(records[0].validity, RecordValidity::Stale, "no identity never reads valid");
    assert_eq!(candidate(ix.catalog.import_candidates(&id).await.unwrap()), None);

    // A completed rehash matching the record proves it.
    ix.catalog.verify_digest(id[0], DiskProbe).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].asset.fingerprint.content_sha256, digest);
    assert_eq!(records[0].validity, RecordValidity::Valid);
    assert_eq!(candidate(ix.catalog.import_candidates(&id).await.unwrap()), digest);

    // The stored digest while a rehash is pending: Verifying, never Valid.
    set_pending(&ix, id[0], true).await;
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].asset.fingerprint.content_sha256, digest);
    assert_eq!(records[0].record.as_ref(), Some(&measured), "kept as history");
    assert_eq!(records[0].validity, RecordValidity::Verifying);
    assert_eq!(candidate(ix.catalog.import_candidates(&id).await.unwrap()), None);

    // A hash owed for Review: Verifying with no digest, and no import digest;
    // the Review read binds the current bytes again.
    set_pending(&ix, id[0], false).await;
    ix.catalog.observe_for_review(&id).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].identity.current_digest, None);
    assert_eq!(records[0].validity, RecordValidity::Verifying);
    assert_eq!(candidate(ix.catalog.import_candidates(&id).await.unwrap()), None);
    ix.catalog.open_contained(id[0], DiskProbe, |_| Ok(())).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Valid);
}

/// break-it 4b N3: a catalog from before the identity table keeps the trust
/// it had: an asset no observation touched reads its row's bound digest, so
/// its record stays Valid after the upgrade, until an observation.
#[tokio::test]
async fn an_upgraded_catalog_keeps_its_bound_digests_until_an_observation() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    let run = ix.catalog.begin_measurement_run(&method(), &id, 0).await.unwrap();
    let sha = sha_of(&ix.path(0));
    let measured = record(&ix.assets[0], run.operation_id, 1, &sha, false);
    store_without_observing(&ix, &measured).await;
    let url = format!("sqlite://{}", ix.fx.db.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    // A catalog from before the identity table had no trigger either.
    sqlx::query("DROP TRIGGER asset_identity_observes_fingerprint")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?1) WHERE id = ?2")
        .bind(&sha)
        .bind(id[0].to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Valid, "the pre-upgrade trust stands");
    ix.catalog.invalidate_content(id[0]).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Stale, "an observation ends it");
}

/// Store `record` as a record committed before the measuring read observed
/// the asset's content (a catalog of an earlier release), so no identity is set.
async fn store_without_observing(ix: &Indexed, record: &MeasurementRecord) {
    let url = format!("sqlite://{}", ix.fx.db.display());
    let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query(
        "INSERT INTO measurement_records (id, asset_id, run_id, method_name, method_version, \
         outcome, content_sha256, record, measured_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, 'measured', ?6, ?7, ?8)",
    )
    .bind(record.id.to_string())
    .bind(record.asset_id.to_string())
    .bind(record.run_id.to_string())
    .bind(&record.method.name)
    .bind(i64::from(record.method.version))
    .bind(record.basis.sha256())
    .bind(serde_json::to_string(record).unwrap())
    .bind(&record.measured_at)
    .execute(&mut conn)
    .await
    .unwrap();
}

/// The state matrix of the one validity rule over byte changes and catalog
/// observations (PIX-AC-10, PIX-FR-01; n2ikv fix4). The rule never reads the
/// disk: it compares the record's digest with the asset's durable identity
/// (`asset_identity`), which each observation that the bytes may have changed
/// invalidates (epoch bump, digest NULL) and each completed hash binds by a
/// compare-and-set on its read epoch. Without an observation the identity
/// stands: the one accepted cell.
#[tokio::test]
async fn validity_matrix_over_byte_changes_and_observations() {
    #[derive(Clone, Copy, Debug)]
    enum Bytes {
        Unchanged,
        SameStats,
        OtherStats,
    }
    #[derive(Clone, Copy, Debug)]
    enum Seen {
        Nothing,
        Verify,
        Rescan,
        Preview,
        Review,
    }
    use Bytes::{OtherStats, SameStats, Unchanged};
    use RecordValidity::{Stale, Valid};
    use Seen::{Nothing, Preview, Rescan, Review, Verify};
    let cells = [
        (Unchanged, Nothing, Valid),
        (Unchanged, Verify, Valid),
        (Unchanged, Rescan, Valid),
        (Unchanged, Preview, Valid),
        (Unchanged, Review, Valid),
        // No observation: the identity stands (accepted).
        (SameStats, Nothing, Valid),
        (SameStats, Verify, Stale),
        // A rescan sees equal stats and hashes nothing: no observation.
        (SameStats, Rescan, Valid),
        (SameStats, Preview, Stale),
        (SameStats, Review, Stale),
        (OtherStats, Nothing, Valid),
        (OtherStats, Verify, Stale),
        (OtherStats, Rescan, Stale),
        (OtherStats, Preview, Stale),
        (OtherStats, Review, Stale),
    ];
    for (bytes, seen, expected) in cells {
        let mut ix = indexed().await;
        let id = [ix.assets[0].id];
        let measured = measure(&ix, 0).await;
        let original = std::fs::read(ix.path(0)).unwrap();
        let modified = std::fs::metadata(ix.path(0)).unwrap().modified().unwrap();
        let mut changed = original.clone();
        changed[0] ^= 0x01;
        match bytes {
            Unchanged => {}
            SameStats => rewrite_keeping_mtime(&ix, 0, &changed, modified),
            OtherStats => {
                changed.push(b' ');
                let later = modified + std::time::Duration::from_secs(60);
                rewrite_keeping_mtime(&ix, 0, &changed, later);
            }
        }
        let cell = format!("{bytes:?} x {seen:?}");
        match seen {
            Nothing => {}
            Verify => {
                let _ = ix.catalog.verify_digest(id[0], DiskProbe).await;
            }
            Rescan => {
                scan(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
            }
            Preview => {
                let _ = ix.catalog.open_contained(id[0], DiskProbe, |_| Ok(())).await;
            }
            Review => {
                let owed = ix.catalog.observe_for_review(&id).await.unwrap();
                assert_eq!(owed.len(), 1, "{cell}: a hash is owed");
                let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
                assert_eq!(records[0].validity, RecordValidity::Verifying, "{cell}");
                let _ = ix.catalog.open_contained(id[0], DiskProbe, |_| Ok(())).await;
            }
        }
        ix.refresh().await;
        let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
        assert_eq!(records[0].record.as_ref(), Some(&measured), "{cell}: kept as history");
        assert_eq!(records[0].validity, expected, "{cell}");
    }
}

/// Astra fix3 repro 1: a verifier paused after hashing the original bytes
/// resumes after the bytes changed under equal stats and another verifier
/// saw them. The late digest never binds: a later observation always wins.
#[tokio::test]
async fn a_late_verifier_never_restores_a_rejected_digest() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    let measured = measure(&ix, 0).await;
    // Verifier A: its epoch and hash of the original bytes.
    let a = ix.catalog.content_identity(id[0]).await.unwrap();
    let original_sha = sha_of(&ix.path(0));
    let modified = std::fs::metadata(ix.path(0)).unwrap().modified().unwrap();
    let mut changed = std::fs::read(ix.path(0)).unwrap();
    changed[0] ^= 0x01;
    rewrite_keeping_mtime(&ix, 0, &changed, modified);
    // Verifier B sees the new bytes.
    let _ = ix.catalog.verify_digest(id[0], DiskProbe).await;
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Stale);
    // A resumes and tries to bind the digest it hashed before the change.
    let bound = ix.catalog.bind_content(id[0], a.epoch, &original_sha).await.unwrap();
    assert_eq!(bound, None, "a late verifier is a no-op");
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&measured));
    assert_eq!(records[0].validity, RecordValidity::Stale, "changed bytes never read valid");

    // The other order: A commits first, then B's hash of other bytes fails its
    // compare-and-set. The two hashes disagree: no digest stands.
    let ix = indexed().await;
    let measured = measure(&ix, 1).await;
    let id = [ix.assets[1].id];
    let start = ix.catalog.content_identity(id[0]).await.unwrap();
    let other = "ab".repeat(32);
    let first = ix.catalog.bind_content(id[0], start.epoch, measured.basis.sha256().unwrap());
    assert!(first.await.unwrap().is_some());
    let second = ix.catalog.bind_content(id[0], start.epoch, &other).await.unwrap();
    assert_eq!(second, None);
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].identity.current_digest, None);
    assert_eq!(records[0].validity, RecordValidity::Stale);
}

/// Astra fix3 repro 3 (persistence half): the hash Review owes survives the
/// process: a reopened catalog still reads the frame Verifying, never Valid,
/// and Sessions and Projects leave its value out.
#[tokio::test]
async fn a_review_owed_hash_survives_a_reopen() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    measure(&ix, 0).await;
    ix.catalog.observe_for_review(&id).await.unwrap();
    ix.catalog.close().await.unwrap();
    let reopened = Catalog::open(&ix.fx.db).await.unwrap();
    let records = reopened.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Verifying);
    assert!(records[0].identity.pending);
}

/// A probe that runs `hook` once, at its first file fingerprint: between a
/// hasher's epoch read and its hash.
struct HookProbe(std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>);

impl persistence_library::SourceProbe for HookProbe {
    fn fingerprint(
        &self,
        path: &std::path::Path,
    ) -> Result<platevault_model::ObservationFingerprint, LibraryError> {
        if let Some(hook) = self.0.lock().unwrap().take() {
            hook();
        }
        DiskProbe.fingerprint(path)
    }
    fn root_identity(
        &self,
        location: &Location,
    ) -> Result<platevault_model::FileIdentity, LibraryError> {
        DiskProbe.root_identity(location)
    }
}

async fn raw(ix: &Indexed) -> sqlx::SqliteConnection {
    let url = format!("sqlite://{}", ix.fx.db.display());
    sqlx::SqliteConnection::connect(&url).await.unwrap()
}

fn same_stats_rewrite(ix: &Indexed, index: usize) -> (Vec<u8>, std::time::SystemTime) {
    let original = std::fs::read(ix.path(index)).unwrap();
    let modified = std::fs::metadata(ix.path(index)).unwrap().modified().unwrap();
    let mut other = original.clone();
    other[0] ^= 0x01;
    rewrite_keeping_mtime(ix, index, &other, modified);
    (original, modified)
}

/// break-it 5 #1: Review's rehash is a verification, so it settles a rehash a
/// scan owes too, and the frame never stays Verifying after it.
#[tokio::test]
async fn a_review_rehash_settles_a_scan_owed_rehash() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    measure(&ix, 0).await;
    ix.catalog.verify_digest(id[0], DiskProbe).await.unwrap();
    set_pending(&ix, id[0], true).await;
    ix.catalog.observe_for_review(&id).await.unwrap();
    ix.catalog.verify_digest(id[0], DiskProbe).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert!(!records[0].asset.verification_pending);
    assert!(!records[0].identity.pending);
    assert_eq!(records[0].validity, RecordValidity::Valid);
}

/// Astra fix4 repro 1: two Review opens never share an epoch. The first open's
/// hasher read A; the bytes became B under equal stats; a second open came. The
/// first hash binds nothing, and the frame stays Verifying until B is hashed.
#[tokio::test]
async fn a_second_open_rejects_the_first_opens_hash() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    let measured = measure(&ix, 0).await;
    let first = ix.catalog.observe_for_review(&id).await.unwrap();
    let read_a = sha_of(&ix.path(0));
    same_stats_rewrite(&ix, 0);
    let second = ix.catalog.observe_for_review(&id).await.unwrap();
    assert_ne!(first[0].1, second[0].1, "each open takes its own epoch");
    assert_eq!(ix.catalog.bind_content(id[0], first[0].1, &read_a).await.unwrap(), None);
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&measured));
    assert_eq!(records[0].validity, RecordValidity::Verifying, "the stale hash bound nothing");
    ix.catalog.open_contained(id[0], DiskProbe, |_| Ok(())).await.unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Stale, "the newest open hashed B");
}

/// Astra fix4 repro 2: a verifier that read epoch E hashes B while a competing
/// bind commits A at E. Its compare-and-set fails and the two digests disagree:
/// the invalidation commits with the conflict, so A never reads Valid.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verifier_conflict_commits_its_invalidation() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    let measured = measure(&ix, 0).await;
    let sha_a = sha_of(&ix.path(0));
    same_stats_rewrite(&ix, 0);
    let epoch = ix.catalog.content_identity(id[0]).await.unwrap().epoch;
    let handle = tokio::runtime::Handle::current();
    let db = ix.fx.db.clone();
    let asset = id[0].to_string();
    let probe = HookProbe(std::sync::Mutex::new(Some(Box::new(move || {
        handle.block_on(async move {
            let url = format!("sqlite://{}", db.display());
            let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
            // The competing bind of A at E, as `bind_content` writes it.
            let bound = sqlx::query(
                "UPDATE asset_identity SET current_digest = ?3, pending = 0, epoch = epoch + 1 \
                 WHERE asset_id = ?1 AND epoch = ?2",
            )
            .bind(&asset)
            .bind(epoch)
            .bind(&sha_a)
            .execute(&mut conn)
            .await
            .unwrap()
            .rows_affected();
            assert_eq!(bound, 1);
        });
    }))));
    let error = ix.catalog.verify_digest(id[0], probe).await.unwrap_err();
    assert_eq!(kind(&error), "conflict");
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&measured));
    assert_eq!(records[0].identity.current_digest, None, "the disagreement committed");
    assert_eq!(records[0].validity, RecordValidity::Stale);
}

/// Astra fix4 repro 3: a content-verifying scan that hashes restored bytes A
/// while the identity holds B is an observation: B's measurement stops being
/// Valid, though the row's recorded digest never changed.
#[tokio::test]
async fn a_hashing_scan_of_restored_bytes_revokes_the_other_measurement() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    measure(&ix, 0).await;
    ix.catalog.verify_digest(id[0], DiskProbe).await.unwrap();
    let (original, modified) = same_stats_rewrite(&ix, 0);
    ix.catalog.open_contained(id[0], DiskProbe, |_| Ok(())).await.unwrap();
    let measured_b = measure(&ix, 0).await;
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].validity, RecordValidity::Valid);
    rewrite_keeping_mtime(&ix, 0, &original, modified);
    support::scan_hashed(&ix.catalog, &ix.fx, &ix.location, &FRAMES).await;
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_ne!(records[0].identity.current_digest.as_deref(), measured_b.basis.sha256());
    assert_ne!(records[0].validity, RecordValidity::Valid, "B's record after A was hashed");
}

/// Astra fix4 repro 3 (dedupe): after an invalidation, a frame's recorded
/// digest is history, not proof that it still holds those bytes.
#[tokio::test]
async fn an_invalidated_frame_is_no_proven_import_copy() {
    let ix = indexed().await;
    let asset = &ix.assets[0];
    ix.catalog.verify_digest(asset.id, DiskProbe).await.unwrap();
    let sha_a = sha_of(&ix.path(0));
    same_stats_rewrite(&ix, 0);
    ix.catalog.invalidate_content(asset.id).await.unwrap();
    let size = asset.fingerprint.size_bytes;
    let date = asset.observed.date_obs.as_deref();
    let candidates = ix.catalog.content_candidates(&sha_a, size, date).await.unwrap();
    let mine: Vec<_> = candidates.iter().filter(|(id, _)| *id == asset.id).collect();
    assert_eq!(mine.len(), 1, "still a candidate, to be hashed");
    assert_eq!(mine[0].1, None, "its recorded digest proves nothing");
}

/// Astra fix4 schema probe: a binary from before the identity table writes
/// the asset row but not the identity. Its writes are observations too: a
/// verification of other bytes, and a rehash whose digest is not the bound one.
#[tokio::test]
async fn writes_by_an_older_binary_revoke_the_identity() {
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    measure(&ix, 0).await;
    same_stats_rewrite(&ix, 0);
    let sha_b = sha_of(&ix.path(0));
    let mut conn = raw(&ix).await;
    sqlx::query(
        "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?1), \
         last_verified_at = '2026-12-19T00:00:00Z' WHERE id = ?2",
    )
    .bind(&sha_b)
    .bind(id[0].to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].identity.current_digest, None);
    assert_eq!(records[0].validity, RecordValidity::Stale, "an old verifier of B");

    // The identity holds B by a contained read, the row still A; the old binary
    // rehashes A and records only the verification time.
    let ix = indexed().await;
    let id = [ix.assets[0].id];
    measure(&ix, 0).await;
    ix.catalog.verify_digest(id[0], DiskProbe).await.unwrap();
    let (original, modified) = same_stats_rewrite(&ix, 0);
    ix.catalog.open_contained(id[0], DiskProbe, |_| Ok(())).await.unwrap();
    let measured_b = measure(&ix, 0).await;
    rewrite_keeping_mtime(&ix, 0, &original, modified);
    let mut conn = raw(&ix).await;
    sqlx::query("UPDATE assets SET last_verified_at = '2026-12-19T00:00:01Z' WHERE id = ?1")
        .bind(id[0].to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    let records = ix.catalog.frame_records(&id, &method()).await.unwrap();
    assert_eq!(records[0].record.as_ref(), Some(&measured_b));
    assert_eq!(records[0].validity, RecordValidity::Stale, "an old rehash of A");
}
