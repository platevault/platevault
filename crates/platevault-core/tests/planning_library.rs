// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//! Composed planning acceptance (spec 072) over generated FITS/XISF sessions
//! captured at Backyard and the second site and the saved NGC 7000 Target:
//! read-only windows at either site, explicit reminder review and activation
//! against the default site, the scheduler lifecycle, the Planned mark and
//! calendar export of a reviewed snapshot. Every fixture file is only ever
//! read. The Plan area's Target overview with Project gaps is rewritten on the
//! amended Project contract (U24) and is not exercised here.

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use persistence_library::SessionQuery;
use platevault_core::library::Library;
use platevault_core::notifier::{Clock, Notifier, NotifierFuture, ReminderNotice, SubmitOutcome};
use platevault_core::targets::ICRS_FRAME;
use platevault_core::*;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use time::macros::{date, datetime};
use time::OffsetDateTime;
use uuid::Uuid;

const BACKYARD: (f64, f64) = (52.09, 5.12);
const SECOND_SITE: (f64, f64) = (37.98, 23.73);
/// Two nights at Backyard, the last one at the second site.
const NIGHTS: [(&str, (f64, f64)); 3] =
    [("2026-09-18", BACKYARD), ("2026-09-19", BACKYARD), ("2026-09-20", SECOND_SITE)];
const FILTERS: [&str; 2] = ["Ha", "OIII"];
/// Planning tables a planning write can add rows to, children first. The
/// library criteria hold one seeded row from creation and are never added to.
const PLANNING_TABLES: [&str; 6] = [
    "reminder_deliveries",
    "reminder_subscriptions",
    "target_plan_members",
    "target_plan",
    "planning_settings",
    "observing_sites",
];
/// The fixed wall clock: noon UTC, hours before any window or due instant.
const NOW: OffsetDateTime = datetime!(2026-10-21 12:00 UTC);

// ---------------------------------------------------------------------------
// Ports under control
// ---------------------------------------------------------------------------
struct Fixed;

impl Clock for Fixed {
    fn now_utc(&self) -> OffsetDateTime {
        NOW
    }
}

/// Reports `permission`, answers a request with `requested` and records every
/// request and submission.
struct Recording {
    permission: Mutex<PermissionState>,
    requested: PermissionState,
    requests: AtomicUsize,
    submissions: Mutex<Vec<ReminderNotice>>,
}

impl Recording {
    fn new(permission: PermissionState, requested: PermissionState) -> Arc<Self> {
        Arc::new(Self {
            permission: Mutex::new(permission),
            requested,
            requests: AtomicUsize::new(0),
            submissions: Mutex::new(Vec::new()),
        })
    }

    fn granted() -> Arc<Self> {
        Self::new(PermissionState::Granted, PermissionState::Granted)
    }
}

impl Notifier for Recording {
    fn permission(&self) -> NotifierFuture<'_, PermissionState> {
        let permission = *self.permission.lock();
        Box::pin(async move { permission })
    }

    fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let answer = {
            let mut permission = self.permission.lock();
            if *permission == PermissionState::NotDetermined {
                *permission = self.requested;
            }
            *permission
        };
        Box::pin(async move { answer })
    }

    fn submit<'a>(&'a self, notice: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
        self.submissions.lock().push(notice.clone());
        Box::pin(async { SubmitOutcome::Submitted })
    }
}

/// Grants the permission read an activation makes, then reads `denied`, as
/// when the user turns notifications off in System Settings, until `allow`.
struct Revoking {
    reads: AtomicUsize,
    allowed: AtomicBool,
    submissions: Mutex<Vec<ReminderNotice>>,
}

impl Revoking {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            reads: AtomicUsize::new(0),
            allowed: AtomicBool::new(false),
            submissions: Mutex::new(Vec::new()),
        })
    }

    fn allow(&self) {
        self.allowed.store(true, Ordering::SeqCst);
    }
}

impl Notifier for Revoking {
    fn permission(&self) -> NotifierFuture<'_, PermissionState> {
        let first = self.reads.fetch_add(1, Ordering::SeqCst) == 0;
        let permission = if first || self.allowed.load(Ordering::SeqCst) {
            PermissionState::Granted
        } else {
            PermissionState::Denied
        };
        Box::pin(async move { permission })
    }

    fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
        self.permission()
    }

    fn submit<'a>(&'a self, notice: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
        self.submissions.lock().push(notice.clone());
        Box::pin(async { SubmitOutcome::Submitted })
    }
}

// ---------------------------------------------------------------------------
// Worked library
// ---------------------------------------------------------------------------
fn frame_name(night: usize, filter: &str, index: usize) -> String {
    let extension = if filter == "Ha" { "fits" } else { "xisf" };
    format!("n{night}_{filter}_{index}.{extension}")
}

/// Two 300 s light frames per night and filter, each with its capture site.
fn write_frames(root: &Path) -> Vec<(PathBuf, String)> {
    let mut originals = Vec::new();
    for (night, (date, (latitude, longitude))) in NIGHTS.iter().enumerate() {
        for (hour, filter) in FILTERS.iter().enumerate() {
            for index in 0..2 {
                let fields = [
                    ("IMAGETYP", "'LIGHT'".to_owned()),
                    ("INSTRUME", "'ASI2600MM'".into()),
                    ("TELESCOP", "'RedCat 51'".into()),
                    ("OBJECT", "'NGC 7000'".into()),
                    ("FILTER", format!("'{filter}'")),
                    ("EXPTIME", "300".into()),
                    ("DATE-OBS", format!("'{date}T2{}:0{}:00'", hour + 1, index * 5)),
                    ("SITELAT", format!("{latitude:.2}")),
                    ("SITELONG", format!("{longitude:.2}")),
                ];
                let fields: Vec<(&str, &str)> =
                    fields.iter().map(|(key, value)| (*key, value.as_str())).collect();
                let path = root.join(frame_name(night, filter, index));
                if *filter == "Ha" {
                    support::fits(&path, &fields).unwrap();
                } else {
                    support::xisf(&path, &fields).unwrap();
                }
                originals.push((path.clone(), support::digest(&path)));
            }
        }
    }
    originals
}

fn backyard_input() -> SiteInput {
    SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Backyard".into(),
        latitude_deg: BACKYARD.0,
        longitude_deg: BACKYARD.1,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    }
}

fn athens_input() -> SiteInput {
    SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Athens".into(),
        latitude_deg: SECOND_SITE.0,
        longitude_deg: SECOND_SITE.1,
        elevation_m: Some(100.0),
        time_zone: "Europe/Athens".into(),
        obstruction_floor_deg: None,
    }
}

/// The seed's scalars under one lenient curve for every band (30° at full
/// Moon, a narrow window), so the Moon seldom limits a night.
fn criteria() -> PlanCriteriaValues {
    let mut values = PlanCriteriaValues::SEED;
    for band in [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii] {
        values.moon.set(band, MoonAvoidanceCurve { distance_deg: 30.0, width_days: 0.5 });
    }
    values
}

/// The indexed worked subset with NGC 7000 saved and the HOO Project.
struct Worked {
    temp: tempfile::TempDir,
    database: PathBuf,
    library: Arc<Library>,
    location: Uuid,
    target: TargetRecord,
    originals: Vec<(PathBuf, String)>,
}

impl Worked {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("RedCat");
        std::fs::create_dir(&root).unwrap();
        let originals = write_frames(&root);
        let database = temp.path().join("library.sqlite");
        let library = Library::open(&database, None).await.unwrap();
        let location = library
            .register_location(
                NativePath::from_path(&root),
                "RedCat".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        assert_eq!(
            scan_support::scan_to_end(&library, location.id).await.state,
            ScanState::Completed
        );
        let target = TargetCandidate {
            id: Uuid::new_v4(),
            designation: "NGC 7000".into(),
            aliases: Vec::new(),
            common_name: Some("North America Nebula".into()),
            object_type: "nebula".into(),
            coordinates: Some(SkyCoordinates {
                ra_deg: 314.75,
                dec_deg: 44.33,
                frame: ICRS_FRAME.into(),
            }),
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        };
        let target = library.catalog().save_target(&target, None).await.unwrap();
        Self { temp, database, library, location: location.id, target, originals }
    }

    async fn sites(&self) -> (ObservingSite, ObservingSite) {
        let backyard = self.library.save_site(None, None, &backyard_input()).await.unwrap();
        let athens = self.library.save_site(None, None, &athens_input()).await.unwrap();
        (backyard.site, athens.site)
    }

    async fn default_site(&self, site: &ObservingSite) -> PlanningSettings {
        let current = self.library.catalog().list_sites().await.unwrap().settings_revision;
        self.library.set_default_site(Some(site.id), current).await.unwrap().settings
    }

    fn reminder(&self, lead_minutes: u32) -> ReminderInput {
        ReminderInput {
            target_id: self.target.candidate.id,
            project_id: None,
            criteria: criteria(),
            lead_minutes,
        }
    }

    async fn enable(
        &self,
        site: &ObservingSite,
        expected: Option<Revision>,
    ) -> ReminderSubscription {
        self.enable_with_lead(site, 60, expected).await
    }

    async fn enable_with_lead(
        &self,
        site: &ObservingSite,
        lead_minutes: u32,
        expected: Option<Revision>,
    ) -> ReminderSubscription {
        let settings = self.library.catalog().list_sites().await.unwrap().settings_revision;
        let library_revision =
            self.library.catalog().library_plan_criteria().await.unwrap().revision;
        self.library
            .enable_reminders(&EnableReminders {
                reminder: self.reminder(lead_minutes),
                site_id: site.id,
                site_revision: site.revision,
                settings_revision: settings,
                library_revision,
                override_revision: None,
                expected_revision: expected,
            })
            .await
            .unwrap()
    }

    fn query(
        &self,
        site: &ObservingSite,
        nights: u32,
        criteria: PlanCriteriaValues,
    ) -> WindowQuery {
        WindowQuery {
            target_id: self.target.candidate.id,
            site_id: site.id,
            first_night: date!(2026 - 10 - 21),
            nights,
            criteria: Some(criteria),
            project_id: None,
            moon_curves: None,
        }
    }

    async fn planning_rows(&self) -> BTreeMap<&'static str, i64> {
        let options = SqliteConnectOptions::new().filename(&self.database).read_only(true);
        let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
        let mut counts = BTreeMap::new();
        for table in PLANNING_TABLES {
            let count: i64 =
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                    .fetch_one(&mut conn)
                    .await
                    .unwrap();
            counts.insert(table, count);
        }
        conn.close().await.unwrap();
        counts
    }

    async fn operations(&self) -> serde_json::Value {
        serde_json::to_value(self.library.catalog().list_operations(None, 0, 100).await.unwrap())
            .unwrap()
    }

    /// Every session with its capture site, the Target record and its coverage.
    async fn library_state(&self) -> serde_json::Value {
        let catalog = self.library.catalog();
        let query = SessionQuery { include_superseded: true, ..SessionQuery::default() };
        let mut sessions = Vec::new();
        for summary in catalog.list_sessions(&query).await.unwrap() {
            sessions.push(catalog.session(summary.session.id).await.unwrap());
        }
        serde_json::json!({
            "sessions": sessions,
            "assets": catalog.location_assets(self.location).await.unwrap(),
            "target": catalog.target(self.target.candidate.id).await.unwrap(),
            "coverage": catalog.target_coverage(self.target.candidate.id).await.unwrap(),
        })
    }

    async fn status(&self) -> ReminderStatus {
        self.library.reminder_status(0, 0).await.unwrap()
    }

    /// PV-PLAN-SC-03: every source image is byte-identical.
    fn assert_originals(&self) {
        for (path, digest) in &self.originals {
            assert_eq!(&support::digest(path), digest, "{} is read-only", path.display());
        }
    }
}

fn kind(error: &LibraryError) -> String {
    error.code().as_str().into()
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Poll `condition` for up to 20 s.
async fn eventually<F, Fut>(what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A user galaxy at the given coordinates.
fn galaxy(designation: &str, ra_deg: f64, dec_deg: f64) -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: "galaxy".into(),
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: ICRS_FRAME.into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

/// An instant as an iCalendar UTC `DATE-TIME`.
fn ics_utc(at: OffsetDateTime) -> String {
    let s = at.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        s.year(),
        u8::from(s.month()),
        s.day(),
        s.hour(),
        s.minute(),
        s.second()
    )
}

// Each night with its darkness, and every window's Moon separation, each
// window inside its night's dark period.
fn assert_nights_and_moon(
    review: &PlanCalendarReview,
    nights: &std::collections::BTreeSet<time::Date>,
) {
    assert_eq!(
        review.nights.iter().map(|n| n.night).collect::<Vec<_>>(),
        nights.iter().copied().collect::<Vec<_>>()
    );
    let windows: Vec<_> = review.snapshots.iter().flat_map(|s| s.windows.iter()).collect();
    for window in &windows {
        let night = review.nights.iter().find(|n| n.night == window.night).unwrap();
        let dark = night.darkness.as_ref().expect("a window's night is dark");
        assert!(
            dark.start_utc <= window.start_utc && window.end_utc <= dark.end_utc,
            "{window:?} inside {dark:?}"
        );
        let separation = review
            .moon_separations
            .iter()
            .find(|s| s.key == window.key)
            .expect("a separation per window");
        assert!((0.0..=180.0).contains(&separation.moon_separation_deg));
    }
    assert_eq!(review.moon_separations.len(), windows.len());
}

// ---------------------------------------------------------------------------
// Review round 2 of #2412 (x12sk)
// ---------------------------------------------------------------------------
/// An open Project holding NGC 7000, no rigs, and a 50 degree minimum
/// altitude override over the library's.
async fn overriding_project(worked: &Worked, min_altitude_deg: f64) -> Uuid {
    let catalog = worked.library.catalog();
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let rig = catalog.save_equipment(&rig, None).await.unwrap().id;
    let project = catalog
        .create_project(&ProjectInput {
            name: "Override".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: worked.target.candidate.id, name: None }],
            rig_ids: vec![rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let override_ =
        PlanCriteriaOverride { min_altitude_deg: Some(min_altitude_deg), ..Default::default() };
    catalog.save_project_plan_criteria(project.id, 0, &override_).await.unwrap();
    project.id
}

/// A planned batch with one Target and its windows, and its review.
async fn one_target_plan_review(worked: &Worked) -> PlanCalendarReview {
    let (backyard, _athens) = worked.sites().await;
    let night = date!(2026 - 10 - 21);
    let target = worked.target.candidate.id;
    worked.library.catalog().set_planned(target, true, 0).await.unwrap();
    let query = PlanCalendarQuery {
        site_id: backyard.id,
        first_night: night,
        nights: 1,
        criteria: None,
        moon_curves: None,
    };
    let review = worked.library.review_plan_calendar_export(&query).await.unwrap();
    assert_eq!(review.snapshots.len(), 1);
    review
}

/// `value` as JSON text with every object's keys in reverse byte order.
fn reversed_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| b.cmp(a));
            let body: Vec<String> = entries
                .into_iter()
                .map(|(k, v)| format!("{}:{}", serde_json::to_string(k).unwrap(), reversed_text(v)))
                .collect();
            format!("{{{}}}", body.join(","))
        }
        serde_json::Value::Array(items) => {
            format!("[{}]", items.iter().map(reversed_text).collect::<Vec<_>>().join(","))
        }
        leaf => serde_json::to_string(leaf).unwrap(),
    }
}

#[derive(serde::Deserialize)]
struct DigestInput {
    criteria: EffectivePlanCriteria,
    snapshots: Vec<CalendarSnapshot>,
}

/// The leaves of `value` with their JSON pointer paths.
fn leaves(value: &serde_json::Value, path: &str, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                leaves(child, &format!("{path}/{key}"), out);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                leaves(child, &format!("{path}/{index}"), out);
            }
        }
        _ => out.push(path.to_owned()),
    }
}

/// Values of the same JSON type as `leaf` that differ from it, most likely
/// valid first.
fn mutations(leaf: &serde_json::Value) -> Vec<serde_json::Value> {
    use serde_json::Value;
    match leaf {
        Value::Bool(b) => vec![Value::Bool(!b)],
        Value::Number(n) => {
            let f = n.as_f64().unwrap();
            let mut out: Vec<Value> = Vec::new();
            if let Some(u) = n.as_u64() {
                out.extend([u + 1, u.saturating_sub(1), u * 2].map(Value::from));
            }
            out.extend([f + 1.0, f - 1.0, f / 2.0, f + 0.5].map(Value::from));
            out.retain(|v| v != leaf);
            out
        }
        Value::String(s) => {
            let mut out: Vec<Value> = [
                "civil",
                "nautical",
                "astronomical",
                "library",
                "project",
                "request",
                "skymath",
                "override",
                "bortle",
                "L",
                "R",
                "G",
                "B",
                "Ha",
                "SII",
                "OIII",
                "none",
                "below_horizon",
                "min_separation",
            ]
            .map(Value::from)
            .to_vec();
            // The last digit changed: ids, nights and instants stay well formed.
            if let Some(at) = s.rfind(|c: char| c.is_ascii_digit() && c != '0') {
                let mut changed = s.clone();
                changed.replace_range(at..=at, "0");
                out.push(Value::from(changed));
            }
            out.push(Value::from(format!("{s}x")));
            out.retain(|v| v != leaf);
            out
        }
        Value::Null => vec![Value::from(Uuid::new_v4().to_string()), Value::from(1)],
        _ => Vec::new(),
    }
}

/// What the notification adapter saves while its permission prompt is open.
enum SavesDuringPrompt {
    Library,
    Override(Uuid),
}

struct Prompting {
    catalog: Arc<persistence_library::Catalog>,
    saves: SavesDuringPrompt,
}

impl Notifier for Prompting {
    fn permission(&self) -> NotifierFuture<'_, PermissionState> {
        Box::pin(async { PermissionState::NotDetermined })
    }

    fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
        Box::pin(async move {
            match self.saves {
                SavesDuringPrompt::Library => {
                    let saved = self.catalog.library_plan_criteria().await.unwrap();
                    let changed = PlanCriteriaValues { min_duration_minutes: 45, ..saved.criteria };
                    self.catalog
                        .save_library_plan_criteria(saved.revision, &changed)
                        .await
                        .unwrap();
                }
                SavesDuringPrompt::Override(project) => {
                    let saved = self.catalog.project_plan_criteria(project).await.unwrap();
                    let override_ =
                        PlanCriteriaOverride { min_altitude_deg: Some(55.0), ..Default::default() };
                    self.catalog
                        .save_project_plan_criteria(project, saved.revision, &override_)
                        .await
                        .unwrap();
                }
            }
            PermissionState::Granted
        })
    }

    fn submit<'a>(&'a self, _notice: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
        Box::pin(async { SubmitOutcome::Submitted })
    }
}

fn fixed_criteria(min_separation_deg: f64) -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::MinSeparation { min_separation_deg },
        min_duration_minutes: 30,
    }
}

#[path = "planning_library/part_01.rs"]
mod part_01;
