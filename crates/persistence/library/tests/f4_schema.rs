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

/// D-W115: a fresh catalog installs the F4 schema at its own version. There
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
    assert_eq!(version, 43);
    assert_eq!(persistence_library::SCHEMA_VERSION, 43);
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

/// LIB-AC-33, D19: the recorded bytes return as a new file, and before any
/// read hashes it another file with the same size and mtime takes its place.
/// The digest is read from a handle that is not the file the catalog records,
/// so none is kept and the pin stays changed until a scan observes the new
/// file.
#[tokio::test]
async fn a_restored_pin_swapped_for_an_equal_stat_file_keeps_no_digest() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    let session: Uuid = f4.session.parse().unwrap();
    let catalog = &f4.world.catalog;
    let (flats, root) = pin_scanned_flat(&f4).await;
    let path = root.join(FLAT);
    let recorded = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"rewritten in place").unwrap();
    calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
    assert_eq!(
        catalog.session_calibration(session, DiskProbe).await.unwrap().health.flat,
        PinHealth::Changed
    );

    std::fs::remove_file(&path).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&path, &recorded).unwrap();
    calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
    // An equal-stat copy replaces the scanned file: new inode, same size and mtime.
    let scanned = std::fs::metadata(&path).unwrap();
    let swap = root.join("swap.bin");
    std::fs::write(&swap, &recorded).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&swap)
        .unwrap()
        .set_modified(scanned.modified().unwrap())
        .unwrap();
    std::fs::rename(&swap, &path).unwrap();
    let swapped = std::fs::metadata(&path).unwrap();
    assert_eq!(
        (swapped.len(), swapped.modified().unwrap()),
        (scanned.len(), scanned.modified().unwrap())
    );
    #[cfg(unix)]
    assert_ne!(
        std::os::unix::fs::MetadataExt::ino(&swapped),
        std::os::unix::fs::MetadataExt::ino(&scanned),
        "the swap is another file"
    );

    let queue = catalog.needs_calibration(DiskProbe).await.unwrap();
    assert!(queue.iter().any(|row| row.session_id == session), "no digest of the swapped file");
    let status = catalog.session_calibration(session, DiskProbe).await.unwrap();
    assert_eq!(status.health.flat, PinHealth::Changed, "the swapped file proves nothing");

    calibration_support::scan_frames(catalog, &flats, vec![pinned_flat(&root)]).await;
    let queue = catalog.needs_calibration(DiskProbe).await.unwrap();
    assert!(!queue.iter().any(|row| row.session_id == session), "a scan of it lets it be hashed");
    assert_eq!(
        catalog.session_calibration(session, DiskProbe).await.unwrap().health.flat,
        PinHealth::Intact
    );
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
/// D-W124: a version 32 catalog keeps its Suggested rows. Once upgraded, one
/// whose only geometry is the camera field holding the Target's centre
/// (qualified `Coordinates`, no footprint) no longer admits, though the
/// version 32 trigger took it; the user's confirmation still does.
#[tokio::test]
async fn an_upgraded_version_32_suggestion_without_a_footprint_never_admits() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    let mut old =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().in_memory(true)).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v32.sql")).execute(&mut old).await.unwrap();
    let v32_trigger: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'trigger' \
         AND name = 'project_sessions_admit_ready'",
    )
    .fetch_one(&mut old)
    .await
    .unwrap();
    old.close().await.unwrap();
    let evidence = serde_json::to_string(&[
        EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
        EvidenceItem::Coordinates { ra_deg: 314.7, dec_deg: 44.3, qualified: true },
    ])
    .unwrap();
    ok(
        &mut f4.conn,
        "UPDATE associations SET state = 'suggested', evidence = ?2 \
         WHERE session_id = ?1 AND kind = 'target'",
        &[&f4.session, &evidence],
    )
    .await;
    // Roll the catalog back to version 32, with its trigger and columns.
    sqlx::raw_sql(
        "DROP TRIGGER project_sessions_admit_ready; \
         ALTER TABLE targets DROP COLUMN size_major_arcmin; \
         ALTER TABLE targets DROP COLUMN size_minor_arcmin; \
         ALTER TABLE targets DROP COLUMN size_pa_deg; \
         ALTER TABLE associations DROP COLUMN recorded; \
         ALTER TABLE sessions DROP COLUMN name; \
         ALTER TABLE sessions DROP COLUMN notes; \
         ALTER TABLE cameras DROP COLUMN color_kind; \
         ALTER TABLE cameras DROP COLUMN pixel_size_um; \
         ALTER TABLE cameras DROP COLUMN sensor_width_px; \
         ALTER TABLE cameras DROP COLUMN sensor_height_px; \
         ALTER TABLE project_subjects DROP COLUMN deadline; \
         ALTER TABLE goal_templates DROP COLUMN deadline; \
         DROP TABLE target_plan_members; DROP TABLE target_plan; \
         CREATE TABLE night_plans (night TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL, \
         updated_at TEXT NOT NULL) STRICT; \
         CREATE TABLE night_plan_targets (night TEXT NOT NULL, target_id TEXT NOT NULL, \
         position INTEGER NOT NULL, PRIMARY KEY (night, target_id)) STRICT; \
         ALTER TABLE corrections DROP COLUMN confidence; \
         ALTER TABLE corrections DROP COLUMN source; \
         ALTER TABLE adoption_reviews DROP COLUMN spent_at; \
         DROP TABLE own_copy_trash_attempts; \
         ALTER TABLE import_operations DROP COLUMN started_margins; \
         ALTER TABLE projects DROP COLUMN goal_template_id; \
         ALTER TABLE projects DROP COLUMN goal_template_goals; \
         UPDATE catalog_meta SET value = 32 WHERE key = 'schema_version'",
    )
    .execute(&mut f4.conn)
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(v32_trigger)).execute(&mut f4.conn).await.unwrap();

    Catalog::open(&f4.world.fx.db).await.unwrap().close().await.unwrap();
    let session: Uuid = f4.session.parse().unwrap();
    let readiness = f4.world.catalog.session_admission(session).await.unwrap().intake.readiness();
    assert_eq!(readiness, SessionReadiness::NeedsTarget, "the centre in the field never admits");
    ok(
        &mut f4.conn,
        "UPDATE associations SET state = 'confirmed' WHERE session_id = ?1 AND kind = 'target'",
        &[&f4.session],
    )
    .await;
    assert_eq!(f4.add_session().await, Ok(()), "a confirmation is kept and admits");
}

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

// ── Operations ───────────────────────────────────────────────────────────────

/// PREP-FR-19: one `PlateVault` operation per Project at a time; a Closing
/// Project only runs its archive transfer, a Closed one none.
#[tokio::test]
async fn one_active_operation_per_project_and_none_once_closed() {
    let mut f4 = F4::new().await;
    for kind in [
        ProjectOperationKind::Apply,
        ProjectOperationKind::CopyToOutput,
        ProjectOperationKind::CleanUp,
        ProjectOperationKind::Trash,
        ProjectOperationKind::Archive,
    ] {
        let name = serde_json::to_value(kind).unwrap().as_str().unwrap().to_owned();
        let id = f4.reserve(&name).await.unwrap();
        let error = f4.reserve("copy_to_output").await.unwrap_err();
        assert!(error.contains("UNIQUE"), "{error}");
        f4.settle_operation(&id).await;
    }
    let id = f4.reserve("apply").await.unwrap();
    f4.settle_operation(&id).await;
    refused(
        &mut f4.conn,
        "UPDATE project_operations SET state = 'active', settled_at = NULL WHERE id = ?1",
        &[&id],
        "settles once",
    )
    .await;

    for step in ["clean_up", "trash"] {
        f4.wrap_up(step, "skipped").await.unwrap();
    }
    f4.wrap_up("archive", "finished").await.unwrap();
    let error = f4.close("closing").await.unwrap_err();
    assert!(error.contains("snapshot"), "Close records its snapshot first: {error}");
    f4.snapshot().await;
    f4.close("closing").await.unwrap();
    let error = f4.reserve("apply").await.unwrap_err();
    assert!(error.contains("Closed Project takes no operation"), "{error}");
    let archive = f4.reserve("archive").await.unwrap();
    f4.settle_operation(&archive).await;
    f4.close("archived").await.unwrap();
    let error = f4.reserve("archive").await.unwrap_err();
    assert!(error.contains("Closed Project takes no operation"), "{error}");
}

// ── Lifecycle ────────────────────────────────────────────────────────────────

/// PRJ-FR-14/25, D-W97: Close records its snapshot after every Wrap up step,
/// the closing states only move forward, and a locked Project refuses edits.
/// Whether a Closed Project may reopen is the model's provisional
/// `ClosePolicy` alone (decision record section 2), which refuses it today.
#[tokio::test]
async fn close_needs_its_snapshot_and_wrap_up_and_a_closed_project_is_locked() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    f4.add_session().await.unwrap();
    let error = f4.wrap_up("trash", "skipped").await.unwrap_err();
    assert!(error.contains("Wrap up runs Clean up, Trash, then Archive"), "{error}");
    f4.wrap_up("clean_up", "finished").await.unwrap();
    f4.wrap_up("trash", "skipped").await.unwrap();
    f4.snapshot().await;
    let error = f4.close("closed").await.unwrap_err();
    assert!(error.contains("after every Wrap up step"), "{error}");
    f4.wrap_up("archive", "skipped").await.unwrap();
    let error = f4.close("closing").await.unwrap_err();
    assert!(error.contains("archive transfer"), "Closing runs an archive: {error}");
    f4.close("closed").await.unwrap();

    let error = f4.close("closing").await.unwrap_err();
    assert!(error.contains("closes forward"), "{error}");
    assert!(!ProjectLifecycle::Closed.can_become(ProjectLifecycle::Open), "no Reopen today");
    refused(
        &mut f4.conn,
        "UPDATE projects SET name = 'Renamed' WHERE id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_sessions WHERE project_id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE project_groups SET name = 'Renamed', name_key = 'renamed' WHERE project_id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_goals WHERE project_id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "INSERT INTO project_hidden_goals (id, project_id, target_id, kind, channel, \
         goal_frames, quality_bars, position) \
         VALUES ('hidden', ?1, ?2, 'frame_count', 'Ha', 10, '[]', 0)",
        &[&f4.project, &f4.world.ngc.candidate.id.to_string()],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_wrap_up_steps WHERE project_id = ?1 AND step = 'archive'",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE project_snapshots SET taken_at = 'later' WHERE project_id = ?1",
        &[&f4.project],
        "snapshot is immutable",
    )
    .await;
    let lifecycle: String = sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
        .bind(&f4.project)
        .fetch_one(&mut f4.conn)
        .await
        .unwrap();
    let parsed: ProjectLifecycle = serde_json::from_value(lifecycle.into()).unwrap();
    assert_eq!(parsed, ProjectLifecycle::Closed);
}

// ── View and Apply ───────────────────────────────────────────────────────────

/// PREP-FR-06/09, STO-FR-10, D-W81, D-W100, D-W110: one building, installed
/// and previous View per Project; entries are fixed once installed; links
/// only in Symlinks mode and never a hard link, so each Copies entry is its
/// own file; the journal moves forward; unreviewed leftovers hold the next
/// Apply.
#[tokio::test]
async fn manifests_entries_and_the_apply_journal_hold_their_invariants() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "copies").await.unwrap();
    let error = f4.building(&apply, "2", "copies").await.unwrap_err();
    assert!(error.contains("UNIQUE"), "one building View: {error}");
    f4.entry("1", "0", "copy").await.unwrap();
    f4.entry("1", "1", "clone").await.unwrap();
    let error = f4.entry("1", "2", "symlink").await.unwrap_err();
    assert!(error.contains("Symlinks mode"), "{error}");
    let error = f4.entry("1", "3", "hardlink").await.unwrap_err();
    assert!(error.contains("placement IN ('symlink', 'copy', 'clone')"), "{error}");
    let linking: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM pragma_table_info('view_manifest_entries') \
         WHERE name = 'linked_seq') + (SELECT count(*) FROM sqlite_master \
         WHERE type = 'trigger' AND sql LIKE '%hard link%')",
    )
    .fetch_one(&mut f4.conn)
    .await
    .unwrap();
    assert_eq!(linking, 0, "no column or trigger places a hard link");

    let insert_journal = "INSERT INTO apply_operations (operation_id, project_id, generation, \
         phase, expected, updated_at) VALUES (?1, ?2, 1, 'reserved', '{}', ?3)";
    ok(&mut f4.conn, insert_journal, &[&apply, &f4.project, AT]).await;
    for phase in ApplyPhase::ORDER.iter().skip(1).take(7) {
        let name = serde_json::to_value(phase).unwrap().as_str().unwrap().to_owned();
        ok(
            &mut f4.conn,
            "UPDATE apply_operations SET phase = ?2 WHERE operation_id = ?1",
            &[&apply, &name],
        )
        .await;
    }
    refused(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'building' WHERE operation_id = ?1",
        &[&apply],
        "moves forward",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE project_operations SET state = 'settled', settled_at = ?2 WHERE id = ?1",
        &[&apply, AT],
        "settles its journal first",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'settled', outcome = 'canceled', \
         settled_from = phase WHERE operation_id = ?1",
        &[&apply],
        "CHECK",
    )
    .await;
    f4.manifest_state("1", "installed").await.unwrap();
    let error = f4.entry("1", "4", "copy").await.unwrap_err();
    assert!(error.contains("fixed once built"), "{error}");
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'settled', outcome = 'applied', \
         settled_from = phase, report = '{}' WHERE operation_id = ?1",
        &[&apply],
    )
    .await;
    f4.settle_operation(&apply).await;

    ok(
        &mut f4.conn,
        "INSERT INTO view_previous_items (project_id, path_key, reason, evidence, review, \
         operation_id, recorded_at) VALUES (?1, X'01', 'unticked_file', '{}', 'pending', ?2, ?3)",
        &[&f4.project, &apply, AT],
    )
    .await;
    let error = f4.reserve("apply").await.unwrap_err();
    assert!(error.contains("View (previous)/"), "{error}");
    let other = f4.reserve("copy_to_output").await.unwrap();
    f4.settle_operation(&other).await;
    ok(
        &mut f4.conn,
        "UPDATE view_previous_items SET review = 'kept', reviewed_at = ?2 WHERE project_id = ?1",
        &[&f4.project, AT],
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE view_previous_items SET review = 'pending', reviewed_at = NULL WHERE project_id = ?1",
        &[&f4.project],
        "not asked about again",
    )
    .await;
    let second = f4.reserve("apply").await.unwrap();
    let error = f4.building(&second, "1", "symlinks").await.unwrap_err();
    assert!(error.contains("generation"), "generations only grow: {error}");
    f4.building(&second, "2", "symlinks").await.unwrap();
    f4.manifest_state("1", "previous").await.unwrap();
    f4.manifest_state("2", "installed").await.unwrap();
    let error = f4.manifest_state("1", "installed").await.unwrap_err();
    assert!(error.contains("View state"), "{error}");
}

/// A settled Failed or Canceled journal records one of the `ApplyStop` codes,
/// `canceled` exactly when the outcome is Canceled; an unknown code, a stop
/// without a code and a code that disagrees with the outcome are refused.
/// A wait for a tool is recorded only at `build_verified`, with when it
/// began, and a journal settles only with its report.
#[tokio::test]
async fn an_apply_journal_stops_with_a_known_code_that_agrees_with_its_outcome() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "copies").await.unwrap();
    ok(
        &mut f4.conn,
        "INSERT INTO apply_operations (operation_id, project_id, generation, phase, expected, \
         updated_at) VALUES (?1, ?2, 1, 'reserved', '{}', ?3)",
        &[&apply, &f4.project, AT],
    )
    .await;
    let wait = "UPDATE apply_operations SET waiting_held = ?2, waiting_since = ?3 \
         WHERE operation_id = ?1";
    let held = r#"{"unix":"/p/View"}"#;
    refused(&mut f4.conn, wait, &[&apply, held, AT], "CHECK").await;
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'build_verified' WHERE operation_id = ?1",
        &[&apply],
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE apply_operations SET waiting_held = ?2 WHERE operation_id = ?1",
        &[&apply, held],
        "CHECK",
    )
    .await;
    ok(&mut f4.conn, wait, &[&apply, held, AT]).await;
    let settle = "UPDATE apply_operations SET phase = 'settled', settled_from = phase, \
         outcome = ?2, stop = ?3, report = '{}', waiting_held = NULL, waiting_since = NULL \
         WHERE operation_id = ?1";
    for (outcome, stop) in [
        ("failed", r#"{"code":"made_up"}"#),
        ("failed", r#"{"count":2}"#),
        ("failed", r#"{"code":"canceled"}"#),
        ("canceled", r#"{"code":"catalog_moved"}"#),
    ] {
        refused(&mut f4.conn, settle, &[&apply, outcome, stop], "CHECK").await;
    }
    let unreported = "UPDATE apply_operations SET phase = 'settled', settled_from = phase, \
         outcome = 'failed', stop = ?2, waiting_held = NULL, waiting_since = NULL \
         WHERE operation_id = ?1";
    refused(
        &mut f4.conn,
        unreported,
        &[&apply, r#"{"code":"view_unreadable","count":2}"#],
        "CHECK",
    )
    .await;
    ok(&mut f4.conn, settle, &[&apply, "failed", r#"{"code":"view_unreadable","count":2}"#]).await;
}

/// PREP-FR-18 (astro_plan-b5497): the wait names the application Windows
/// Restart Manager found holding the View, and a wait recorded before the
/// holder was stored, a bare `NativePath`, reads as naming none.
#[tokio::test]
async fn the_recorded_wait_names_its_holder_and_an_older_wait_names_none() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "copies").await.unwrap();
    ok(
        &mut f4.conn,
        "INSERT INTO apply_operations (operation_id, project_id, generation, phase, expected, \
         updated_at) VALUES (?1, ?2, 1, 'reserved', '{}', ?3)",
        &[&apply, &f4.project, AT],
    )
    .await;
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'build_verified' WHERE operation_id = ?1",
        &[&apply],
    )
    .await;
    let operation: Uuid = apply.parse().unwrap();
    let held = NativePath::from_path(Path::new("/p/NGC 7000/View"));
    let catalog = &f4.world.catalog;
    let wait = catalog.record_apply_wait(operation, &held, Some("PixInsight")).await.unwrap();
    assert_eq!(wait.holder.as_deref(), Some("PixInsight"));
    let ApplyRecord::Unsettled(progress) = catalog.apply_record(operation).await.unwrap() else {
        panic!("unsettled")
    };
    assert_eq!(progress.waiting, Some(wait), "the status read names the holder");

    let bare = serde_json::to_string(&held).unwrap();
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET waiting_held = ?2 WHERE operation_id = ?1",
        &[&apply, &bare],
    )
    .await;
    let ApplyRecord::Unsettled(progress) = catalog.apply_record(operation).await.unwrap() else {
        panic!("unsettled")
    };
    let waiting = progress.waiting.unwrap();
    assert_eq!((waiting.held, waiting.holder), (held, None));
}

/// PREP-FR-03/04: a Symlinks View places links and, for a corrected frame,
/// its isolated patched copy, never a plain copy or a clone.
#[tokio::test]
async fn a_symlinks_view_holds_links_and_patched_copies_only() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "symlinks").await.unwrap();
    f4.entry("1", "0", "symlink").await.unwrap();
    let error = f4.entry("1", "1", "copy").await.unwrap_err();
    assert!(error.contains("patched copies"), "a plain copy in Symlinks mode: {error}");
    let error = f4.entry("1", "2", "clone").await.unwrap_err();
    assert!(error.contains("patched copies"), "a clone in Symlinks mode: {error}");
    f4.patched_entry("1", "3").await.unwrap();
}

/// PREP-FR-19, D-W114: an entry's name is fixed for life.
#[tokio::test]
async fn entry_names_are_reserved_for_life() {
    let mut f4 = F4::new().await;
    let insert = "INSERT INTO project_entry_names (project_id, input, input_id, basename, \
         reserved_at) VALUES (?1, 'capture', ?2, ?3, ?4)";
    let input = Uuid::new_v4().to_string();
    ok(&mut f4.conn, insert, &[&f4.project, &input, "Ha_001.fits", AT]).await;
    refused(&mut f4.conn, insert, &[&f4.project, &input, "Ha_001-2.fits", AT], "UNIQUE").await;
    refused(&mut f4.conn, insert, &[&f4.project, &Uuid::new_v4().to_string(), "a/b", AT], "CHECK")
        .await;
    refused(
        &mut f4.conn,
        "UPDATE project_entry_names SET basename = 'other.fits' WHERE project_id = ?1",
        &[&f4.project],
        "fixed for life",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_entry_names WHERE project_id = ?1",
        &[&f4.project],
        "fixed for life",
    )
    .await;
}

// ── Calibration pins ─────────────────────────────────────────────────────────

/// LIB-FR-23, D-W105, D-W113: a calibration record holds every kind, a pin
/// names its input in columns and JSON alike, and every kind change advances
/// the generation a CAS compares.
#[tokio::test]
async fn a_calibration_record_holds_every_kind_and_pins_agree_with_their_columns() {
    let mut f4 = F4::new().await;
    // Ingestion recorded the light session with matching pending (CAL).
    let recorded: (i64, i64) = sqlx::query_as(
        "SELECT generation, matching_pending FROM session_calibration WHERE session_id = ?1",
    )
    .bind(&f4.session)
    .fetch_one(&mut f4.conn)
    .await
    .unwrap();
    assert_eq!(recorded, (1, 1));
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM session_calibration_kinds WHERE session_id = ?1 AND state = 'unresolved' \
         ORDER BY kind",
    )
    .bind(&f4.session)
    .fetch_all(&mut f4.conn)
    .await
    .unwrap();
    assert_eq!(kinds, ["bias", "dark", "flat"]);
    refused(
        &mut f4.conn,
        "DELETE FROM session_calibration_kinds WHERE session_id = ?1 AND kind = 'dark'",
        &[&f4.session],
        "every calibration kind",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'pinned', \
         pin = '{\"state\":\"pinned\"}' WHERE session_id = ?1 AND kind = 'dark'",
        &[&f4.session],
        "CHECK",
    )
    .await;
    let raw = Uuid::new_v4().to_string();
    refused(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'pinned', input_session_id = ?2, \
         input_revision = 3, pin = json_object('state', 'pinned', 'target', json_object('input', \
         json_object('form', 'raw_set', 'sessionId', ?3, 'groupingRevision', 3))) \
         WHERE session_id = ?1 AND kind = 'flat'",
        &[&f4.session, &f4.session, &raw],
        "CHECK",
    )
    .await;
    ok(
        &mut f4.conn,
        "UPDATE session_calibration SET matching_pending = 0 WHERE session_id = ?1",
        &[&f4.session],
    )
    .await;
    ok(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'declined', \
         pin = '{\"state\":\"declined\",\"origin\":\"camera_default\"}' \
         WHERE session_id = ?1 AND kind = 'bias'",
        &[&f4.session],
    )
    .await;
    let generation: i64 =
        sqlx::query_scalar("SELECT generation FROM session_calibration WHERE session_id = ?1")
            .bind(&f4.session)
            .fetch_one(&mut f4.conn)
            .await
            .unwrap();
    assert_eq!(generation, 3, "the pending flag and the kind change each advanced it");
    let admission = f4.world.catalog.session_admission(f4.session.parse().unwrap()).await.unwrap();
    assert_eq!(admission.calibration.generation, 3);
    assert!(matches!(admission.calibration.bias, PinState::Declined { .. }));
    assert_eq!(admission.calibration.unsettled_kinds(), [InputKind::Dark, InputKind::Flat]);
}

// ── Rig versions ─────────────────────────────────────────────────────────────

/// LIB-FR-26, D-W104: rig versions are immutable and dated; a session keeps
/// the version of its confirmed rig it was captured with.
#[tokio::test]
async fn rig_versions_are_immutable_and_a_session_keeps_its_version() {
    let mut f4 = F4::new().await;
    let insert = "INSERT INTO rig_versions (id, equipment_id, valid_from, camera_id, optics, \
         rotator, created_at) VALUES (?1, ?2, ?3, NULL, ?4, 'absent', ?5)";
    let first = Uuid::new_v4().to_string();
    let second = Uuid::new_v4().to_string();
    ok(&mut f4.conn, insert, &[&first, &f4.rig, "2026-01-01", OPTICS, AT]).await;
    ok(&mut f4.conn, insert, &[&second, &f4.rig, "2026-06-01", OPTICS, AT]).await;
    refused(
        &mut f4.conn,
        insert,
        &[&Uuid::new_v4().to_string(), &f4.rig, "2026-06-01", OPTICS, AT],
        "UNIQUE",
    )
    .await;
    refused(
        &mut f4.conn,
        insert,
        &[&Uuid::new_v4().to_string(), &f4.rig, "June", OPTICS, AT],
        "CHECK",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE rig_versions SET rotator = 'present' WHERE id = ?1",
        &[&first],
        "rig version is immutable",
    )
    .await;
    ok(
        &mut f4.conn,
        "INSERT INTO session_rig_versions (session_id, rig_version_id, recorded_at) VALUES (?1, ?2, ?3)",
        &[&f4.session, &first, AT],
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE session_rig_versions SET rig_version_id = ?2 WHERE session_id = ?1",
        &[&f4.session, &second],
        "keeps the rig version it was captured with",
    )
    .await;
    let camera = Uuid::new_v4().to_string();
    let insert_camera = "INSERT INTO cameras (id, model, model_key, alias, alias_key, no_darks, \
         no_bias, revision, updated_at) VALUES (?1, 'ASI2600MM', 'asi2600mm', ?2, ?3, 0, 1, 1, ?4)";
    ok(&mut f4.conn, insert_camera, &[&camera, "Mono A", "mono a", AT]).await;
    refused(
        &mut f4.conn,
        insert_camera,
        &[&Uuid::new_v4().to_string(), "MONO A", "mono a", AT],
        "UNIQUE",
    )
    .await;
}

// ── Output ───────────────────────────────────────────────────────────────────

/// RES-FR-01/02/08/11: an Output path once per Project, a panel only of a
/// panel group, Copy to Output with its digest, a master digest offered once.
#[tokio::test]
async fn output_paths_panels_and_master_offers_hold_once() {
    let mut f4 = F4::new().await;
    let panel = Uuid::new_v4().to_string();
    add_group(&mut f4.conn, &f4.project, &panel, &f4.rig, "Panel 1", 1).await;
    let insert = "INSERT INTO project_outputs (project_id, path_key, observation, state, origin, \
         panel_group_id, sha256, first_seen_at, last_observed_at) \
         VALUES (?1, CAST(?2 AS BLOB), json_object('state', 'settled', 'origin', ?3, \
         'panelGroupId', nullif(?4, ''), 'sha256', nullif(?5, '')), 'settled', ?3, \
         nullif(?4, ''), nullif(?5, ''), ?6, ?6)";
    ok(&mut f4.conn, insert, &[&f4.project, "Panels/Panel-1/a.xisf", "observed", &panel, "", AT])
        .await;
    refused(
        &mut f4.conn,
        insert,
        &[&f4.project, "Panels/Panel-1/a.xisf", "observed", &panel, "", AT],
        "UNIQUE",
    )
    .await;
    let error = run(&mut f4.conn, insert, &[&f4.project, "b.xisf", "observed", &f4.group, "", AT])
        .await
        .unwrap_err();
    assert!(error.contains("panel group"), "{error}");
    refused(&mut f4.conn, insert, &[&f4.project, "c.xisf", "copied", "", "", AT], "CHECK").await;
    ok(&mut f4.conn, insert, &[&f4.project, "c.xisf", "copied", "", SHA, AT]).await;

    let offer = "INSERT INTO processing_master_offers (id, project_id, path_key, sha256, kind, \
         offer, state, offered_at) VALUES (?1, ?2, CAST(?3 AS BLOB), ?4, 'flat', '{}', 'offered', ?5)";
    ok(&mut f4.conn, offer, &[&Uuid::new_v4().to_string(), &f4.project, "WBPP/a.xisf", SHA, AT])
        .await;
    refused(
        &mut f4.conn,
        offer,
        &[&Uuid::new_v4().to_string(), &f4.project, "WBPP/b.xisf", SHA, AT],
        "UNIQUE",
    )
    .await;
}
/// The Output catalog read remains available for a closed Project and a missing
/// Output folder and returns records sorted by their relative path.
#[tokio::test]
async fn project_outputs_reads_recorded_rows_after_close_without_walking() {
    use platevault_model::{NativePath, OutputObservation, OutputOrigin, OutputState};

    let mut f4 = F4::new().await;
    let make = |name: &str| OutputObservation {
        path: NativePath::from_path(Path::new(name)),
        kind: None,
        channel: None,
        panel_group_id: None,
        state: OutputState::Settled,
        size_bytes: 0,
        fingerprint: None,
        sha256: None,
        origin: OutputOrigin::Observed,
    };
    let z = make("z.fit");
    let a = make("a.fit");
    for observation in [&z, &a] {
        let mut key = vec![0];
        key.extend_from_slice(observation.path.display().as_bytes());
        sqlx::query(
            "INSERT INTO project_outputs (project_id, path_key, observation, state, origin, \
             panel_group_id, sha256, first_seen_at, last_observed_at) \
             VALUES (?1, ?2, ?3, 'settled', 'observed', NULL, NULL, ?4, ?4)",
        )
        .bind(&f4.project)
        .bind(key)
        .bind(serde_json::to_string(observation).unwrap())
        .bind(AT)
        .execute(&mut f4.conn)
        .await
        .unwrap();
    }
    let id = f4.project.parse().unwrap();
    for step in ["clean_up", "trash", "archive"] {
        f4.wrap_up(step, "skipped").await.unwrap();
    }
    f4.snapshot().await;
    f4.close("closed").await.unwrap();
    let listed = f4.world.catalog.project_outputs(id).await.unwrap();
    assert_eq!(listed, [a, z]);
    f4.conn.close().await.unwrap();
}
