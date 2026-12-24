// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The F4 greenfield schema (astro-plan-sb7v7; D-W94 to D-W116): a fresh
//! catalog records the new schema version and holds the Project, group,
//! membership, calibration-pin, snapshot, View, Apply, Output and operation
//! tables, and their constraints hold against real `SQLite`:
//! - duplicate guards: a session, a capture and a copy once per Project, a
//!   group name once, an Output path and a master digest once;
//! - one active operation per Project, and none on a Closed one;
//! - the admission rule: only a current, Ready, calibration-settled session
//!   on the group's rig joins, at its current basis, through the contract
//!   function and in SQL; a pinned file that changed or went missing leaves
//!   the session settled (D-W113);
//! - Closed for good: no reopen, Close after its snapshot and Wrap up only,
//!   and a locked Project's inputs refuse every edit;
//! - the View and Apply journal: one building, installed and previous View,
//!   entries fixed once built, phases forward only, reviewed leftovers first;
//! - rig versions immutable and never rebound.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
#[path = "support/project_state.rs"]
mod project_state_support;
mod support;

use std::path::Path;

use persistence_library::{
    ApplyRecord, Catalog, InputQuery, SessionBrowseQuery, SessionFilter, SessionQuery,
};
use platevault_model::{
    AdmissionBasis, AdmissionBlocker, ApplyPhase, AssociationState, Availability, EvidenceItem,
    ExpectedAsset, InputKind, LocationRole, NativePath, PinHealth, PinState, ProjectLifecycle,
    ProjectOperationKind, Quality, SessionReadiness,
};
use project_state_support::{ha_frames, world, World};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{expected, kind, DiskProbe};
use uuid::Uuid;

const AT: &str = "2026-10-16T08:00:00Z";
const SHA: &str = "a3f1c2d4e5b6a7980123456789abcdef0123456789abcdef0123456789abcdef";
const OPTICS: &str =
    r#"{"cameraId":null,"telescopeId":null,"focalLengthMm":"250","reducerId":null}"#;

const F4_TABLES: [&str; 24] = [
    "apply_foreign_items",
    "apply_kept_moves",
    "apply_operations",
    "cameras",
    "processing_master_offers",
    "project_capture_copies",
    "project_captures",
    "project_entry_names",
    "project_groups",
    "project_operations",
    "project_outputs",
    "project_sessions",
    "project_snapshots",
    "project_wrap_up_steps",
    "rig_versions",
    "session_calibration",
    "session_calibration_kinds",
    "session_cameras",
    "session_reviews",
    "session_rig_versions",
    "view_drift",
    "view_manifest_entries",
    "view_manifests",
    "view_previous_items",
];

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// Run `sql` with text binds; the database's refusal message on failure.
async fn run(conn: &mut SqliteConnection, sql: &'static str, binds: &[&str]) -> Result<(), String> {
    let mut query = sqlx::query(sql);
    for bind in binds {
        query = query.bind(*bind);
    }
    query.execute(&mut *conn).await.map(|_| ()).map_err(|error| error.to_string())
}

async fn ok(conn: &mut SqliteConnection, sql: &'static str, binds: &[&str]) {
    if let Err(error) = run(conn, sql, binds).await {
        panic!("{sql}: {error}");
    }
}

async fn refused(conn: &mut SqliteConnection, sql: &'static str, binds: &[&str], reason: &str) {
    match run(conn, sql, binds).await {
        Ok(()) => panic!("accepted: {sql} {binds:?}"),
        Err(error) => assert!(error.contains(reason), "{sql}: {error} (expected {reason})"),
    }
}

/// The F4 state of one Project on the world's one session.
struct F4 {
    world: World,
    conn: SqliteConnection,
    project: String,
    group: String,
    session: String,
    rig: String,
}

impl F4 {
    async fn new() -> Self {
        let world = world().await;
        let goals = vec![ha_frames(world.ngc.candidate.id, 10)];
        let project = world.project("NGC 7000", goals).await.id.to_string();
        let session = world.session().await.id.to_string();
        let rig = world.redcat.id.to_string();
        let mut conn = raw(&world.fx.db).await;
        let group = Uuid::new_v4().to_string();
        add_group(&mut conn, &project, &group, &rig, "RedCat", 0).await;
        Self { world, conn, project, group, session, rig }
    }

    /// Every frame Usable, the review finished at the session's revision and
    /// every calibration kind declined: the session can join.
    async fn admissible(&mut self) {
        let detail = self.world.catalog.session(self.session.parse().unwrap()).await.unwrap();
        let assets: Vec<ExpectedAsset> = detail.assets.iter().map(expected).collect();
        self.world.catalog.set_quality(&assets, Quality::Usable, DiskProbe).await.unwrap();
        self.finish_review().await;
        self.settle().await;
    }

    async fn finish_review(&mut self) {
        ok(
            &mut self.conn,
            "INSERT INTO session_reviews (session_id, grouping_revision, finished_at) \
             SELECT id, grouping_revision, ?2 FROM sessions WHERE id = ?1",
            &[&self.session, AT],
        )
        .await;
    }

    async fn settle(&mut self) {
        // Ingestion recorded the light session's calibration (CAL); the test
        // settles it by hand.
        ok(
            &mut self.conn,
            "INSERT INTO session_calibration (session_id, generation, matching_pending, updated_at) \
             VALUES (?1, 1, 0, ?2) ON CONFLICT (session_id) DO UPDATE SET matching_pending = 0",
            &[&self.session, AT],
        )
        .await;
        ok(
            &mut self.conn,
            "UPDATE session_calibration_kinds SET state = 'declined', \
             pin = '{\"state\":\"declined\",\"origin\":\"user\"}' WHERE session_id = ?1",
            &[&self.session],
        )
        .await;
    }

    async fn add_session(&mut self) -> Result<(), String> {
        run(
            &mut self.conn,
            "INSERT INTO project_sessions (project_id, session_id, group_id, placement, \
             target_id, grouping_revision, calibration_generation, added_at) \
             SELECT ?1, s.id, ?3, 'framing', (SELECT target_id FROM associations \
             WHERE session_id = s.id AND kind = 'target'), s.grouping_revision, \
             coalesce(c.generation, 1), ?4 FROM sessions s \
             LEFT JOIN session_calibration c ON c.session_id = s.id WHERE s.id = ?2",
            &[&self.project, &self.session, &self.group, AT],
        )
        .await
    }

    async fn reserve(&mut self, kind: &str) -> Result<String, String> {
        let id = Uuid::new_v4().to_string();
        run(
            &mut self.conn,
            "INSERT INTO project_operations (id, project_id, kind, state, reserved_at) \
             VALUES (?1, ?2, ?3, 'active', ?4)",
            &[&id, &self.project, kind, AT],
        )
        .await
        .map(|()| id)
    }

    async fn settle_operation(&mut self, id: &str) {
        ok(
            &mut self.conn,
            "UPDATE project_operations SET state = 'settled', settled_at = ?2 WHERE id = ?1",
            &[id, AT],
        )
        .await;
    }

    async fn close(&mut self, lifecycle: &str) -> Result<(), String> {
        run(
            &mut self.conn,
            "UPDATE projects SET lifecycle = ?2, closed_at = ?3 WHERE id = ?1",
            &[&self.project, lifecycle, AT],
        )
        .await
    }

    async fn snapshot(&mut self) {
        ok(
            &mut self.conn,
            "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
             VALUES (?1, NULL, json_object('projectId', ?1, 'appliedGeneration', NULL), ?2)",
            &[&self.project, AT],
        )
        .await;
    }

    async fn wrap_up(&mut self, step: &str, outcome: &str) -> Result<(), String> {
        run(
            &mut self.conn,
            "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
             VALUES (?1, ?2, ?3, ?4)",
            &[&self.project, step, outcome, AT],
        )
        .await
    }

    /// A building manifest of generation `n` for the active Apply `operation`.
    async fn building(&mut self, operation: &str, n: &str, mode: &str) -> Result<(), String> {
        run(
            &mut self.conn,
            "INSERT INTO view_manifests (project_id, generation, state, operation_id, \
             desired_revision, mode, basis, created_at) \
             VALUES (?1, CAST(?2 AS INTEGER), 'building', ?3, 1, ?4, json_object('mode', ?4), ?5)",
            &[&self.project, n, operation, mode, AT],
        )
        .await
    }

    async fn manifest_state(&mut self, n: &str, state: &str) -> Result<(), String> {
        run(
            &mut self.conn,
            "UPDATE view_manifests SET state = ?3, installed_at = CASE WHEN ?3 IN \
             ('installed', 'previous', 'retired') THEN coalesce(installed_at, ?4) END \
             WHERE project_id = ?1 AND generation = CAST(?2 AS INTEGER)",
            &[&self.project, n, state, AT],
        )
        .await
    }

    async fn entry(&mut self, n: &str, seq: &str, placement: &str) -> Result<(), String> {
        let asset = self.first_asset().await;
        run(
            &mut self.conn,
            "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, input, \
             placement, capture_key, asset_id, source_sha256, entry) \
             VALUES (?1, CAST(?2 AS INTEGER), CAST(?3 AS INTEGER), CAST(?3 AS BLOB), 'light', ?4, \
             ?5, ?5, ?6, json_object('seq', CAST(?3 AS INTEGER), \
             'sourceSha256', ?6, 'placement', json_object('kind', ?4)))",
            &[&self.project, n, seq, placement, &asset, SHA],
        )
        .await
    }

    /// A copy entry carrying a header patch (PREP-FR-03).
    async fn patched_entry(&mut self, n: &str, seq: &str) -> Result<(), String> {
        let asset = self.first_asset().await;
        run(
            &mut self.conn,
            "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, input, \
             placement, capture_key, asset_id, source_sha256, entry) \
             VALUES (?1, CAST(?2 AS INTEGER), CAST(?3 AS INTEGER), CAST(?3 AS BLOB), 'light', \
             'copy', ?4, ?4, ?5, json_object('seq', CAST(?3 AS INTEGER), \
             'sourceSha256', ?5, 'placement', json_object('kind', 'copy'), \
             'headerPatch', json_array(json_object('field', 'object'))))",
            &[&self.project, n, seq, &asset, SHA],
        )
        .await
    }

    /// Points every frame of the session at NGC 7000's centre and gives the
    /// Target a 30' footprint, so a recompute finds it the sole container.
    async fn contain(&mut self) {
        ok(
            &mut self.conn,
            "UPDATE assets SET effective = json_set(effective, '$.raDeg', 314.75, \
             '$.decDeg', 44.33) WHERE id IN \
             (SELECT asset_id FROM session_members WHERE session_id = ?1)",
            &[&self.session],
        )
        .await;
        ok(
            &mut self.conn,
            "UPDATE targets SET frame = 'icrs', ra_deg = 314.75, dec_deg = 44.33, \
             size_major_arcmin = 30.0, size_minor_arcmin = 30.0 WHERE id = ?1",
            &[&self.world.ngc.candidate.id.to_string()],
        )
        .await;
    }

    async fn first_asset(&mut self) -> String {
        sqlx::query_scalar(
            "SELECT asset_id FROM session_members WHERE session_id = ?1 ORDER BY asset_id",
        )
        .bind(&self.session)
        .fetch_one(&mut self.conn)
        .await
        .unwrap()
    }
}

async fn add_group(
    conn: &mut SqliteConnection,
    project: &str,
    group: &str,
    rig: &str,
    name: &str,
    panel: i64,
) {
    let key = name.to_lowercase();
    let panel = panel.to_string();
    ok(
        conn,
        "INSERT INTO project_groups (id, project_id, rig_id, name, name_key, panel, origin, \
         optics, framing, position, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, CAST(?6 AS INTEGER), 'framing', ?7, NULL, 0, ?8)",
        &[group, project, rig, name, &key, &panel, OPTICS, AT],
    )
    .await;
}

// ── Greenfield schema ────────────────────────────────────────────────────────

/// A fresh catalog installs the schema at version 1, the pre-release baseline. There
/// is no migration: an earlier catalog is refused before any DDL (catalog.rs
/// `schema_version_mismatch_is_refused`).
#[tokio::test]
async fn a_fresh_catalog_records_the_f4_schema_version_and_tables() {
    let fx = support::Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(version, 1);
    assert_eq!(persistence_library::SCHEMA_VERSION, 1);
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    for table in F4_TABLES {
        assert!(tables.iter().any(|name| name == table), "{table} missing from {tables:?}");
    }
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('projects')")
        .fetch_all(&mut conn)
        .await
        .unwrap();
    for column in ["lifecycle", "closed_at", "view_mode", "group_keyword", "panel_keyword"] {
        assert!(columns.iter().any(|name| name == column), "projects.{column}");
    }
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('cameras')")
        .fetch_all(&mut conn)
        .await
        .unwrap();
    for column in ["color_kind", "pixel_size_um", "sensor_width_px", "sensor_height_px"] {
        assert!(columns.iter().any(|name| name == column), "cameras.{column}");
    }
    // PRJ-FR-03, D-W90: each goal carries its own quality bars; the
    // per-subject quality-bar goal kind is gone.
    for (table, sql) in [
        ("project_goals", "SELECT name FROM pragma_table_info('project_goals')"),
        ("project_hidden_goals", "SELECT name FROM pragma_table_info('project_hidden_goals')"),
    ] {
        let columns: Vec<String> = sqlx::query_scalar(sql).fetch_all(&mut conn).await.unwrap();
        assert!(columns.iter().any(|name| name == "quality_bars"), "{table}.quality_bars");
        assert!(!columns.iter().any(|name| name == "criterion"), "{table}.criterion is gone");
    }
    let goals_sql: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'project_goals'",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert!(!goals_sql.contains("'quality_bar'"), "no quality_bar goal kind: {goals_sql}");
}

// ── Admission ────────────────────────────────────────────────────────────────

/// PRJ-FR-08/09, LIB-FR-20/23, D-W105: the contract function names every
/// blocker, and only a Ready, settled session on the group's rig is admitted,
/// at its current basis.
#[tokio::test]
async fn the_admission_contract_reports_readiness_calibration_and_basis() {
    let mut f4 = F4::new().await;
    let session: Uuid = f4.session.parse().unwrap();
    let project: Uuid = f4.project.parse().unwrap();
    let group: Uuid = f4.group.parse().unwrap();
    let catalog = &f4.world.catalog;

    let admission = catalog.session_admission(session).await.unwrap();
    assert_eq!(admission.intake.readiness(), SessionReadiness::NeedsReview);
    assert_eq!(admission.intake.unreviewed_frames, 2);
    assert_eq!(admission.calibration.generation, 1, "ingestion recorded it, every kind unresolved");
    assert_eq!(
        admission.blockers,
        [
            AdmissionBlocker::NotReady { readiness: SessionReadiness::NeedsReview },
            AdmissionBlocker::CalibrationUnsettled {
                kinds: vec![InputKind::Bias, InputKind::Dark, InputKind::Flat]
            },
        ]
    );
    let error = catalog.check_admission(project, group, session, None).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");

    f4.admissible().await;
    let catalog = &f4.world.catalog;
    let admission = catalog.session_admission(session).await.unwrap();
    assert_eq!(admission.blockers, Vec::<AdmissionBlocker>::new());
    assert!(matches!(admission.calibration.bias, PinState::Declined { .. }));
    let basis = catalog.check_admission(project, group, session, None).await.unwrap();
    assert_eq!(
        basis.calibration_generation, 5,
        "the pending flag and every kind change advanced the generation"
    );
    let same = catalog.check_admission(project, group, session, Some(&basis)).await.unwrap();
    assert_eq!(same, basis);
    let stale = AdmissionBasis { calibration_generation: 1, ..basis };
    let error = catalog.check_admission(project, group, session, Some(&stale)).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");

    let other = Uuid::new_v4().to_string();
    let mut rig = f4.world.redcat.clone();
    rig.id = Uuid::new_v4();
    rig.name = "Other".into();
    let rig = f4.world.catalog.save_equipment(&rig, None).await.unwrap();
    add_group(&mut f4.conn, &f4.project, &other, &rig.id.to_string(), "Other", 0).await;
    let error = f4
        .world
        .catalog
        .check_admission(project, other.parse().unwrap(), session, None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("rig"), "{error}");
}

const FLAT: &str = "flats/Flat_Ha_001.fits";

/// The scan record of the flat the drift tests pin; writes its bytes when absent.
fn pinned_flat(root: &Path) -> platevault_model::ScanFile {
    let metadata = calibration_support::calibration_frame("FLAT", Some("Ha"), 2.0, "2026-09-12");
    calibration_support::frame(root, FLAT, metadata)
}

/// Scan the Calibration flat into the catalog and pin it as the session's
/// flat. Returns the flats location and its root.
async fn pin_scanned_flat(f4: &F4) -> (platevault_model::Location, std::path::PathBuf) {
    let session: Uuid = f4.session.parse().unwrap();
    let catalog = &f4.world.catalog;
    let (flats, root) = calibration_support::location_at(
        catalog,
        &f4.world.fx,
        "Astro-T7/Calibration",
        LocationRole::Calibration,
    )
    .await;
    calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
    let rules = calibration_support::TestRules;
    let inputs = catalog.calibration_inputs(&InputQuery::default(), &rules).await.unwrap();
    let input = inputs
        .iter()
        .find(|row| row.kind == InputKind::Flat)
        .and_then(|row| row.input.input())
        .expect("the scanned flat is an input");
    let generation =
        catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
    catalog
        .reassign_calibration(session, InputKind::Flat, input, generation, None, &rules, DiskProbe)
        .await
        .unwrap();
    (flats, root)
}

/// A pinned flat on an unplugged drive reads intact for health and is named
/// offline beside it, so the diagram can show Offline instead of Pinned.
#[tokio::test]
async fn a_pinned_flat_on_an_offline_drive_is_named_offline() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    let session: Uuid = f4.session.parse().unwrap();
    let catalog = &f4.world.catalog;
    let (flats, _root) = pin_scanned_flat(&f4).await;
    let before = catalog.session_admission(session).await.unwrap();
    assert!(before.offline.is_empty(), "an online pin is not offline");
    catalog.mark_location_unavailable(flats.id, Availability::Offline, "unplugged").await.unwrap();
    let admission = catalog.session_admission(session).await.unwrap();
    assert!(matches!(admission.calibration.flat, PinState::Pinned { .. }), "the pin stays");
    assert_eq!(admission.health.flat, PinHealth::Intact);
    assert_eq!(admission.offline, vec![InputKind::Flat]);
}

/// Health and offline come from one observation of each pin: while a scan
/// flips the pinned flat between offline and missing, admission reads either
/// Offline or Missing, never an intact pin that is not offline (Pinned).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_and_offline_are_one_observation_of_the_pin() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    let session: Uuid = f4.session.parse().unwrap();
    let (flats, _root) = pin_scanned_flat(&f4).await;
    let mut writer = raw(&f4.world.fx.db).await;
    let location = flats.id.to_string();
    ok(
        &mut writer,
        "UPDATE assets SET availability = 'offline' WHERE location_id = ?1",
        &[&location],
    )
    .await;
    let flips = tokio::spawn(async move {
        for _ in 0..400 {
            ok(
                &mut writer,
                "UPDATE assets SET availability = CASE availability \
                 WHEN 'offline' THEN 'missing' ELSE 'offline' END WHERE location_id = ?1",
                &[&location],
            )
            .await;
            tokio::task::yield_now().await;
        }
    });
    let catalog = &f4.world.catalog;
    while !flips.is_finished() {
        let admission = catalog.session_admission(session).await.unwrap();
        assert!(
            admission.health.flat != PinHealth::Intact || admission.offline == [InputKind::Flat],
            "an intact flat that is not offline reads Pinned: {:?} {:?}",
            admission.health.flat,
            admission.offline
        );
    }
    flips.await.unwrap();
}

/// D-W113, LIB-FR-23: a settled session whose pinned flat changed or went
/// missing still joins, through the contract function and in SQL; Apply,
/// not admission, waits for the pin.
#[tokio::test]
async fn a_settled_session_whose_pinned_flat_drifted_still_joins() {
    for drift in [PinHealth::Changed, PinHealth::Missing] {
        let mut f4 = F4::new().await;
        f4.admissible().await;
        let session: Uuid = f4.session.parse().unwrap();
        let catalog = &f4.world.catalog;
        let (flats, root) = pin_scanned_flat(&f4).await;
        if drift == PinHealth::Changed {
            std::fs::write(root.join(FLAT), b"rewritten in place").unwrap();
            calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
        } else {
            std::fs::remove_file(root.join(FLAT)).unwrap();
            calibration_support::scan_frames(catalog, &flats, Vec::new()).await;
        }

        let admission = catalog.session_admission(session).await.unwrap();
        assert!(matches!(admission.calibration.flat, PinState::Pinned { .. }), "the pin stays");
        assert_eq!(admission.health.flat, drift);
        assert_eq!(admission.blockers, Vec::<AdmissionBlocker>::new(), "{drift:?} pin");
        let group: Uuid = f4.group.parse().unwrap();
        catalog.check_admission(f4.project.parse().unwrap(), group, session, None).await.unwrap();
        f4.add_session().await.unwrap_or_else(|error| panic!("{drift:?} pin: {error}"));
    }
}

/// Whether the Sessions browse lists `session` under Needs calibration, and
/// that facet's count.
async fn browse_calibration(catalog: &Catalog, session: Uuid) -> (bool, u64) {
    let query = SessionBrowseQuery {
        status: Some(SessionFilter::NeedsCalibration),
        limit: 100,
        ..Default::default()
    };
    let browse = catalog.sessions_browse_hashed(&query, DiskProbe).await.unwrap();
    let rowed = browse.rows.iter().any(|row| row.session.id == session);
    (rowed, browse.facets.status.needs_calibration)
}

/// LIB-AC-33, LIB-FR-17: a session waits in Needs calibration, in the queue,
/// its rows and its count, while its pinned flat is changed or missing, with
/// the pin kept, and leaves all three once the recorded bytes return and a
/// re-index sees them.
#[tokio::test]
async fn a_session_leaves_needs_calibration_when_its_pinned_bytes_return() {
    // Which read loads first after the restore: each must resolve the pin
    // itself, without another read warming the digest.
    for (drift, lead) in [
        (PinHealth::Changed, "queue"),
        (PinHealth::Missing, "count"),
        (PinHealth::Changed, "rows"),
        (PinHealth::Changed, "browse"),
    ] {
        let mut f4 = F4::new().await;
        f4.admissible().await;
        let session: Uuid = f4.session.parse().unwrap();
        let catalog = &f4.world.catalog;
        let (flats, root) = pin_scanned_flat(&f4).await;
        let queued = || async {
            let queue = catalog.needs_calibration(DiskProbe).await.unwrap();
            let count = catalog.session_filter_counts(DiskProbe).await.unwrap().needs_calibration;
            assert_eq!(count, queue.len() as u64, "{drift:?}: count matches the queue");
            (queue.iter().any(|row| row.session_id == session), count)
        };
        let modified = std::fs::metadata(root.join(FLAT)).unwrap().modified().unwrap();
        let original_copy = root.join("recorded-copy.bin");
        std::fs::copy(root.join(FLAT), &original_copy).unwrap();
        let pinned_before =
            catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.flat;
        assert!(matches!(pinned_before, PinState::Pinned { .. }));
        let (listed, settled_count) = queued().await;
        assert!(!listed, "{drift:?}: a settled session with a healthy pin is not queued");

        if drift == PinHealth::Changed {
            std::fs::write(root.join(FLAT), b"rewritten in place").unwrap();
            calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
        } else {
            std::fs::rename(root.join(FLAT), root.join("away.fits")).unwrap();
            calibration_support::scan_frames(catalog, &flats, Vec::new()).await;
        }
        let status = catalog.session_calibration(session, DiskProbe).await.unwrap();
        assert_eq!(status.calibration.flat, pinned_before, "{drift:?}: the same flat stays pinned");
        assert_eq!(status.health.flat, drift);
        let (listed, count) = queued().await;
        assert!(listed, "{drift:?}: a drifted pin queues the session");
        assert_eq!(count, settled_count + 1, "{drift:?}: the count includes it");

        // The recorded bytes return as a NEW file: new inode, new mtime.
        let recorded = std::fs::read(&original_copy).unwrap();
        std::fs::remove_file(root.join(FLAT)).ok();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.join(FLAT), &recorded).unwrap();
        let restored = std::fs::metadata(root.join(FLAT)).unwrap().modified().unwrap();
        assert_ne!(restored, modified, "{drift:?}: the restore has a new mtime");
        calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
        // The queue and its count resolve the restored pin themselves, before
        // anything reads the session's details; each one leads in one case.
        let in_queue = || async {
            catalog
                .needs_calibration(DiskProbe)
                .await
                .unwrap()
                .iter()
                .any(|row| row.session_id == session)
        };
        let count =
            || async { catalog.session_filter_counts(DiskProbe).await.unwrap().needs_calibration };
        let in_rows = || async {
            let query = SessionQuery {
                filter: Some(SessionFilter::NeedsCalibration),
                ..Default::default()
            };
            let rows = catalog.list_sessions_hashed(&query, DiskProbe).await.unwrap();
            rows.iter().any(|row| row.session.id == session)
        };
        let browsed =
            if lead == "browse" { Some(browse_calibration(catalog, session).await) } else { None };
        let (listed, counted, rowed) = match lead {
            "queue" => {
                let listed = in_queue().await;
                (listed, count().await, in_rows().await)
            }
            "count" => {
                let counted = count().await;
                (in_queue().await, counted, in_rows().await)
            }
            _ => {
                let rowed = in_rows().await;
                (in_queue().await, count().await, rowed)
            }
        };
        let (browse_rowed, browse_count) = match browsed {
            Some(first) => first,
            None => browse_calibration(catalog, session).await,
        };
        assert!(!browse_rowed, "{drift:?}, {lead} first: the session leaves the browse rows");
        assert_eq!(browse_count, settled_count, "{drift:?}, {lead} first: and its browse count");
        assert!(!rowed, "{drift:?}, {lead} first: the session leaves the rows");
        assert!(!listed, "{drift:?}, {lead} first: the session leaves the queue");
        assert_eq!(counted, settled_count, "{drift:?}, {lead} first: and its count");
        let status = catalog.session_calibration(session, DiskProbe).await.unwrap();
        assert_eq!(
            status.calibration.flat, pinned_before,
            "{drift:?}: the original flat is pinned"
        );
        assert_eq!(status.health.flat, PinHealth::Intact, "{drift:?}: the bytes are back");
        let (listed, count) = queued().await;
        assert!(!listed, "{drift:?}: the session stays out of the queue");
        assert_eq!(count, settled_count, "{drift:?}: and its count");
    }
}

/// A drive without stable file ids (exFAT): every file and the root report
/// the volume named `0`, and no file id binds a handle to its file.
#[derive(Clone)]
struct ExfatDrive(&'static str);

impl ExfatDrive {
    fn volume(&self) -> platevault_model::VolumeIdentity {
        platevault_model::VolumeIdentity {
            filesystem: "exfat".into(),
            stable_id: Some(self.0.into()),
            file_ids_stable: false,
            ..support::volume()
        }
    }

    fn file(&self, mut file: platevault_model::ScanFile) -> platevault_model::ScanFile {
        file.fingerprint.identity.volume = self.volume();
        file
    }
}

impl persistence_library::SourceProbe for ExfatDrive {
    fn fingerprint(
        &self,
        path: &Path,
    ) -> Result<platevault_model::ObservationFingerprint, platevault_model::LibraryError> {
        let mut fingerprint = support::file_fingerprint(path)?;
        fingerprint.identity.volume = self.volume();
        Ok(fingerprint)
    }
    fn root_identity(
        &self,
        location: &platevault_model::Location,
    ) -> Result<platevault_model::FileIdentity, platevault_model::LibraryError> {
        let mut identity = support::folder_identity(&location.path.to_path_buf()?)?;
        identity.volume = self.volume();
        Ok(identity)
    }
}

/// One completed scan of `files` on `drive`.
async fn scan_on(
    catalog: &Catalog,
    location: &platevault_model::Location,
    files: Vec<platevault_model::ScanFile>,
    drive: &ExfatDrive,
) {
    use persistence_library::SourceProbe as _;
    let files: Vec<_> = files.into_iter().map(|file| drive.file(file)).collect();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = drive.root_identity(location).unwrap();
    let progress = platevault_model::ScanProgress {
        discovered: files.len() as u64,
        metadata_read: files.len() as u64,
        ..platevault_model::ScanProgress::default()
    };
    let batch = platevault_model::ScanBatch {
        files: files.clone(),
        issues: Vec::new(),
        progress: progress.clone(),
    };
    let grouping = calibration_support::group_by_night;
    catalog.apply_scan_batch(operation.id, &root, &batch, grouping).await.unwrap();
    let observation = platevault_model::ScanObservation {
        location_id: location.id,
        root_identity: root,
        incomplete_scopes: Vec::new(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![support::root_scope()],
        progress,
        state: platevault_model::ScanState::Completed,
    };
    catalog
        .finish_scan(operation.id, &observation, |location| drive.root_identity(location), grouping)
        .await
        .unwrap();
}

/// LIB-AC-33, D19: the pinned flat lives on a drive without stable file ids.
/// Its recorded bytes return as a new file, and before any read hashes it
/// another drive with the same folders, names, sizes and mtimes but another
/// volume id is mounted at the root. The handle checks cannot tell the two
/// drives apart, so the live root is checked around the read: no digest is
/// kept and the pin stays queued until the recorded drive is back.
#[tokio::test]
async fn a_restored_pin_read_from_another_drive_keeps_no_digest() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    let session: Uuid = f4.session.parse().unwrap();
    let catalog = &f4.world.catalog;
    let recorded_drive = ExfatDrive("0A1B-RECORDED");
    let root = f4.world.fx.temp.path().join("Backup/Calibration");
    std::fs::create_dir_all(&root).unwrap();
    let mut identity = support::folder_identity(&root).unwrap();
    identity.volume = recorded_drive.volume();
    let flats = catalog
        .register_location(&persistence_library::LocationRegistration {
            name: "Backup/Calibration".into(),
            path: platevault_model::NativePath::from_path(&root),
            role: LocationRole::Calibration,
            identity,
            volume_kind: platevault_model::VolumeKind::Local,
        })
        .await
        .unwrap();
    scan_on(catalog, &flats, vec![pinned_flat(&root)], &recorded_drive).await;
    let rules = calibration_support::TestRules;
    let inputs = catalog.calibration_inputs(&InputQuery::default(), &rules).await.unwrap();
    let input = inputs
        .iter()
        .find(|row| row.kind == InputKind::Flat)
        .and_then(|row| row.input.input())
        .expect("the scanned flat is an input");
    let generation = catalog
        .session_calibration(session, recorded_drive.clone())
        .await
        .unwrap()
        .calibration
        .generation;
    catalog
        .reassign_calibration(
            session,
            InputKind::Flat,
            input,
            generation,
            None,
            &rules,
            recorded_drive.clone(),
        )
        .await
        .unwrap();

    let path = root.join(FLAT);
    let recorded = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"rewritten in place").unwrap();
    scan_on(catalog, &flats, vec![pinned_flat(&root)], &recorded_drive).await;
    std::fs::remove_file(&path).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&path, &recorded).unwrap();
    scan_on(catalog, &flats, vec![pinned_flat(&root)], &recorded_drive).await;

    let digest_unset = || async {
        let mut conn = calibration_support::raw(&f4.world.fx.db).await;
        let unset: Vec<bool> = sqlx::query_scalar(
            "SELECT json_extract(fingerprint, '$.contentSha256') IS NULL \
             FROM assets WHERE location_id = ?1",
        )
        .bind(flats.id.to_string())
        .fetch_all(&mut conn)
        .await
        .unwrap();
        conn.close().await.unwrap();
        assert_eq!(unset.len(), 1, "one flat on the drive");
        unset[0]
    };
    assert!(digest_unset().await, "the restored file is not hashed yet");

    // Another drive is mounted at the root: same files, stats and paths.
    let other_drive = ExfatDrive("9F8E-OTHER");
    let queue = catalog.needs_calibration(other_drive.clone()).await.unwrap();
    assert!(queue.iter().any(|row| row.session_id == session), "the pin stays queued");
    assert!(digest_unset().await, "no digest is read from the other drive");
    let count = catalog.session_filter_counts(other_drive.clone()).await.unwrap();
    assert_eq!(count.needs_calibration, queue.len() as u64);
    let status = catalog.session_calibration(session, other_drive).await.unwrap();
    assert_eq!(status.health.flat, PinHealth::Changed, "the other drive proves nothing");
    assert!(digest_unset().await, "nor through the session's details");

    // The recorded drive is back: its bytes are hashed and the pin is intact.
    let queue = catalog.needs_calibration(recorded_drive.clone()).await.unwrap();
    assert!(!queue.iter().any(|row| row.session_id == session), "the pin leaves the queue");
    assert!(!digest_unset().await, "the recorded drive's bytes are hashed");
    assert_eq!(
        catalog.session_calibration(session, recorded_drive).await.unwrap().health.flat,
        PinHealth::Intact
    );
}

/// The same rule in SQL: each refusal while one condition is missing, then
/// the admitted row, once.
#[tokio::test]
async fn sql_admits_only_ready_settled_sessions_at_their_current_basis_once() {
    let mut f4 = F4::new().await;
    let detail = f4.world.catalog.session(f4.session.parse().unwrap()).await.unwrap();
    let assets: Vec<ExpectedAsset> = detail.assets.iter().map(expected).collect();
    f4.world.catalog.set_quality(&assets, Quality::Usable, DiskProbe).await.unwrap();
    f4.settle().await;
    let error = f4.add_session().await.unwrap_err();
    assert!(error.contains("only a Ready session"), "{error}");
    f4.finish_review().await;
    ok(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'unresolved', pin = '{\"state\":\"unresolved\"}' \
         WHERE session_id = ?1 AND kind = 'flat'",
        &[&f4.session],
    )
    .await;
    let error = f4.add_session().await.unwrap_err();
    assert!(error.contains("settled calibration"), "{error}");
    ok(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'declined', \
         pin = '{\"state\":\"declined\",\"origin\":\"user\"}' WHERE session_id = ?1 AND kind = 'flat'",
        &[&f4.session],
    )
    .await;
    refused(
        &mut f4.conn,
        "INSERT INTO project_sessions (project_id, session_id, group_id, placement, target_id, \
         grouping_revision, calibration_generation, added_at) \
         SELECT ?1, s.id, ?3, 'framing', (SELECT target_id FROM associations \
         WHERE session_id = s.id AND kind = 'target'), s.grouping_revision, 1, ?4 \
         FROM sessions s WHERE s.id = ?2",
        &[&f4.project, &f4.session, &f4.group, AT],
        "admission basis is stale",
    )
    .await;
    f4.add_session().await.unwrap();
    let error = f4.add_session().await.unwrap_err();
    assert!(error.contains("UNIQUE"), "a session joins a Project once: {error}");
}

/// D-W124, LIB-FR-05, LIB-FR-20: a stored inferred Target row never gates.
/// Whatever its state or evidence, the session is Ready while the one
/// current Target's footprint holds its pointing, and needs a Target once
/// none does; only the user's confirmation stands without geometry. The SQL
/// trigger leaves the Target to that rule and admits each case.
#[tokio::test]
async fn a_stored_inferred_target_row_never_gates_admission() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    f4.contain().await;
    let session: Uuid = f4.session.parse().unwrap();
    let alias = EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true };
    let pointing = EvidenceItem::Coordinates { ra_deg: 314.7, dec_deg: 44.3, qualified: true };
    let footprint = EvidenceItem::Footprint { overlap: 1.0, qualified: true };
    let conflict =
        EvidenceItem::Conflict { field: "object".into(), values: vec!["NGC 7000".into()] };
    let cases = [
        ("confirmed", AssociationState::Confirmed, vec![]),
        ("by footprint", AssociationState::Suggested, vec![alias.clone(), footprint.clone()]),
        ("centre in field", AssociationState::Suggested, vec![alias.clone(), pointing]),
        ("conflict", AssociationState::Suggested, vec![footprint.clone(), conflict]),
        ("needs review", AssociationState::NeedsReview, vec![alias.clone()]),
        ("unresolved", AssociationState::Unresolved, vec![alias, footprint]),
    ];
    for (case, state, evidence) in &cases {
        let state_text = serde_json::to_value(state).unwrap();
        let evidence_text = serde_json::to_string(evidence).unwrap();
        ok(
            &mut f4.conn,
            "UPDATE associations SET state = ?2, evidence = ?3 \
             WHERE session_id = ?1 AND kind = 'target'",
            &[&f4.session, state_text.as_str().unwrap(), &evidence_text],
        )
        .await;
        assert_eq!(
            f4.world.catalog.session_admission(session).await.unwrap().intake.readiness(),
            SessionReadiness::Ready,
            "{case}: the pointing decides"
        );
        assert_eq!(f4.add_session().await, Ok(()), "{case}: the trigger leaves it to Rust");
        ok(
            &mut f4.conn,
            "DELETE FROM project_sessions WHERE project_id = ?1 AND session_id = ?2",
            &[&f4.project, &f4.session],
        )
        .await;
    }
    // Move the Target off the pointing: only the confirmation still stands.
    ok(&mut f4.conn, "UPDATE targets SET ra_deg = 10.0, dec_deg = 41.0", &[]).await;
    for (case, state, evidence) in &cases {
        let state_text = serde_json::to_value(state).unwrap();
        let evidence_text = serde_json::to_string(evidence).unwrap();
        ok(
            &mut f4.conn,
            "UPDATE associations SET state = ?2, evidence = ?3 \
             WHERE session_id = ?1 AND kind = 'target'",
            &[&f4.session, state_text.as_str().unwrap(), &evidence_text],
        )
        .await;
        let expected = if *state == AssociationState::Confirmed {
            SessionReadiness::Ready
        } else {
            SessionReadiness::NeedsTarget
        };
        assert_eq!(
            f4.world.catalog.session_admission(session).await.unwrap().intake.readiness(),
            expected,
            "{case}: no Target holds the pointing"
        );
    }
}

// ── Duplicate guards ─────────────────────────────────────────────────────────

/// One allocation per capture and copy per Project, one name per group.
#[tokio::test]
async fn captures_copies_and_group_names_are_held_once_per_project() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    f4.add_session().await.unwrap();
    let asset = f4.first_asset().await;
    let insert_capture = "INSERT INTO project_captures (project_id, capture_key, session_id, \
         inclusion, basis, quality_when_added, updated_at) \
         VALUES (?1, ?2, ?3, 'included', 'usable', '\"usable\"', ?4)";
    ok(&mut f4.conn, insert_capture, &[&f4.project, &asset, &f4.session, AT]).await;
    refused(&mut f4.conn, insert_capture, &[&f4.project, &asset, &f4.session, AT], "UNIQUE").await;
    let insert_copy = "INSERT INTO project_capture_copies (project_id, capture_key, asset_id, \
         decision_revision, fingerprint) VALUES (?1, ?2, ?3, 1, '{}')";
    ok(&mut f4.conn, insert_copy, &[&f4.project, &asset, &asset]).await;
    refused(&mut f4.conn, insert_copy, &[&f4.project, &asset, &asset], "UNIQUE").await;
    refused(
        &mut f4.conn,
        "INSERT INTO project_captures (project_id, capture_key, session_id, inclusion, basis, \
         quality_when_added, updated_at) VALUES (?1, ?2, ?3, 'included', 'user', '\"usable\"', ?4)",
        &[&f4.project, &Uuid::new_v4().to_string(), &f4.session, AT],
        "CHECK",
    )
    .await;
    refused(
        &mut f4.conn,
        "INSERT INTO project_groups (id, project_id, rig_id, name, name_key, panel, origin, \
         optics, position, created_at) VALUES (?1, ?2, ?3, 'Redcat', 'redcat', 0, 'user', ?4, 1, ?5)",
        &[&Uuid::new_v4().to_string(), &f4.project, &f4.rig, OPTICS, AT],
        "UNIQUE",
    )
    .await;
    // Removing the session from the Project takes its captures with it.
    ok(
        &mut f4.conn,
        "DELETE FROM project_sessions WHERE project_id = ?1 AND session_id = ?2",
        &[&f4.project, &f4.session],
    )
    .await;
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM project_capture_copies")
        .fetch_one(&mut f4.conn)
        .await
        .unwrap();
    assert_eq!(held, 0);
}

#[path = "f4_schema/operations_views.rs"]
mod operations_views;
