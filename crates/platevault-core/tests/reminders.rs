// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! In-app reminders (spec 072, PLAN-FR-03/06/07, PLAN-AC-02/05/07) over a
//! file-backed catalog with a controlled wall clock and a recording notifier:
//! the due interval, one claim then one submission per window identity, no
//! reminder for windows at another site, durable suppression across restart,
//! permission re-read before each submission, the 30 s wall-clock re-check and
//! no scan or inventory activity.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration as StdDuration, Instant};

use parking_lot::Mutex;

use persistence_library::{Catalog, SubscriptionWrite};
use platevault_core::notifier::{
    Clock, NoticeOpens, Notifier, NotifierFuture, ReminderNotice, SubmitOutcome,
};
use platevault_core::planning::compute_windows_fixed;
use platevault_core::reminders::{
    due_reminders, notice, scheduled_windows, startup_notice, upcoming_reminders,
    ReminderScheduler, RECHECK_INTERVAL,
};
use platevault_core::{
    BlockReason, Darkness, DeliveryState, MoonCriterion, ObservingSite, ObservingWindow,
    PermissionState, PlanCriteria, Provenance, RecoveryAction, ReminderCriteria,
    ReminderSubscription, SiteInput, SkyCoordinates, SubscriptionState, TargetAlias,
    TargetCandidate, TargetRecord, WindowKey, WindowQuery, WindowSet, MAX_LEAD_MINUTES,
    MIN_LEAD_MINUTES,
};
use time::macros::date;
use time::{Date, Duration, OffsetDateTime};
use uuid::Uuid;

/// The night every scenario plans, by its Backyard evening date.
const NIGHT: Date = date!(2026 - 10 - 21);
/// How long a test waits for one scheduler outcome.
const PATIENCE: StdDuration = StdDuration::from_secs(20);

// ---------------------------------------------------------------------------
// Ports under control
// ---------------------------------------------------------------------------

/// A wall clock the test sets; it never advances on its own.
struct Controlled {
    instant: Mutex<OffsetDateTime>,
}

impl Controlled {
    fn at(instant: OffsetDateTime) -> Arc<Self> {
        Arc::new(Self { instant: Mutex::new(instant) })
    }

    fn set(&self, instant: OffsetDateTime) {
        *self.instant.lock() = instant;
    }
}

impl Clock for Controlled {
    fn now_utc(&self) -> OffsetDateTime {
        *self.instant.lock()
    }
}

/// One wait the scheduler asked its timer for, which ends when the test
/// sends `resume`.
struct SleepRequest {
    delay: StdDuration,
    resume: tokio::sync::oneshot::Sender<()>,
}

/// A [`Controlled`] wall clock whose timer only fires when the test says so,
/// as a monotonic timer stalled by system sleep would.
struct Stepped {
    wall: Arc<Controlled>,
    requests: tokio::sync::mpsc::UnboundedSender<SleepRequest>,
}

impl Stepped {
    fn at(
        instant: OffsetDateTime,
    ) -> (Arc<Self>, tokio::sync::mpsc::UnboundedReceiver<SleepRequest>) {
        let (requests, received) = tokio::sync::mpsc::unbounded_channel();
        (Arc::new(Self { wall: Controlled::at(instant), requests }), received)
    }
}

impl Clock for Stepped {
    fn now_utc(&self) -> OffsetDateTime {
        self.wall.now_utc()
    }

    fn sleep(&self, delay: StdDuration) -> NotifierFuture<'static, ()> {
        let (resume, resumed) = tokio::sync::oneshot::channel();
        let asked = self.requests.send(SleepRequest { delay, resume }).is_ok();
        Box::pin(async move {
            // A wait the test dropped, or nobody could see, never ends.
            if !asked || resumed.await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }
}

/// The scheduler's next wait, which it asks for only after a whole pass.
async fn next_sleep(
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<SleepRequest>,
) -> SleepRequest {
    tokio::time::timeout(PATIENCE, requests.recv())
        .await
        .expect("the scheduler waits after its pass")
        .expect("the scheduler is running")
}

#[derive(Clone, Copy)]
enum Answer {
    Accept,
    Refuse,
    /// The OS never answers, as when the process stops mid-submission.
    Hang,
}

/// What one submission saw: the notice and the delivery state of its identity
/// in the catalog at that moment.
#[derive(Clone, Debug)]
struct Submission {
    notice: ReminderNotice,
    claimed_as: Option<DeliveryState>,
}

/// Records every permission read and submission, answering as configured.
struct Recording {
    permission: Mutex<PermissionState>,
    answer: Answer,
    permission_reads: AtomicUsize,
    submissions: Mutex<Vec<Submission>>,
    catalog: Mutex<Weak<Catalog>>,
}

impl Recording {
    fn new(permission: PermissionState, answer: Answer) -> Arc<Self> {
        Arc::new(Self {
            permission: Mutex::new(permission),
            answer,
            permission_reads: AtomicUsize::new(0),
            submissions: Mutex::new(Vec::new()),
            catalog: Mutex::new(Weak::new()),
        })
    }

    /// Let each submission observe the delivery state of its identity.
    fn observe(&self, catalog: &Arc<Catalog>) {
        *self.catalog.lock() = Arc::downgrade(catalog);
    }

    fn set_permission(&self, permission: PermissionState) {
        *self.permission.lock() = permission;
    }

    fn reads(&self) -> usize {
        self.permission_reads.load(Ordering::SeqCst)
    }

    fn submissions(&self) -> Vec<Submission> {
        self.submissions.lock().clone()
    }
}

impl Notifier for Recording {
    fn permission(&self) -> NotifierFuture<'_, PermissionState> {
        self.permission_reads.fetch_add(1, Ordering::SeqCst);
        let permission = *self.permission.lock();
        Box::pin(async move { permission })
    }

    fn request_permission(&self) -> NotifierFuture<'_, PermissionState> {
        let permission = *self.permission.lock();
        Box::pin(async move { permission })
    }

    fn submit<'a>(&'a self, notice: &'a ReminderNotice) -> NotifierFuture<'a, SubmitOutcome> {
        Box::pin(async move {
            let catalog = self.catalog.lock().upgrade();
            let claimed_as = match catalog {
                Some(catalog) => catalog
                    .reminder_deliveries(0, 0)
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|delivery| delivery.window_key == notice.window)
                    .map(|delivery| delivery.state),
                None => None,
            };
            self.submissions.lock().push(Submission { notice: notice.clone(), claimed_as });
            match self.answer {
                Answer::Accept => SubmitOutcome::Submitted,
                Answer::Refuse => SubmitOutcome::Failed { reason: "request refused".into() },
                Answer::Hang => std::future::pending().await,
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Catalog fixture
// ---------------------------------------------------------------------------

fn criteria() -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::MinSeparation { min_separation_deg: 30.0 },
        min_duration_minutes: 60,
    }
}

fn backyard_input() -> SiteInput {
    SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Backyard".into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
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
        latitude_deg: 37.98,
        longitude_deg: 23.73,
        elevation_m: Some(100.0),
        time_zone: "Europe/Athens".into(),
        obstruction_floor_deg: None,
    }
}

fn candidate(designation: &str, ra_deg: f64, dec_deg: f64) -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: designation.into(),
        aliases: vec![TargetAlias {
            text: designation.into(),
            normalized: designation.to_lowercase(),
            kind: "designation".into(),
            provenance: Provenance::User,
        }],
        common_name: None,
        object_type: "nebula".into(),
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

/// A file-backed catalog holding NGC 7000, Backyard as the default site and
/// the second site.
struct Planning {
    /// Holds the catalog file for the test's lifetime.
    dir: tempfile::TempDir,
    db: PathBuf,
    catalog: Arc<Catalog>,
    ngc: TargetRecord,
    backyard: ObservingSite,
    athens: ObservingSite,
    settings_revision: u64,
}

impl Planning {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let catalog = Arc::new(Catalog::open(&db).await.unwrap());
        let ngc = catalog.save_target(&candidate("NGC 7000", 314.75, 44.33), None).await.unwrap();
        let backyard = catalog.save_site(None, None, &backyard_input()).await.unwrap().site;
        let athens = catalog.save_site(None, None, &athens_input()).await.unwrap().site;
        // The first saved site is already the default.
        let settings = catalog.list_sites().await.unwrap();
        Self {
            dir,
            db,
            catalog,
            ngc,
            backyard,
            athens,
            settings_revision: settings.settings_revision,
        }
    }

    async fn save_target(&self, designation: &str, ra_deg: f64, dec_deg: f64) -> TargetRecord {
        self.catalog.save_target(&candidate(designation, ra_deg, dec_deg), None).await.unwrap()
    }

    /// Activate reminders for `target` at Backyard, as granted activation does.
    async fn subscribe(
        &self,
        target: &TargetRecord,
        criteria: PlanCriteria,
        lead_minutes: u32,
    ) -> ReminderSubscription {
        self.catalog
            .put_reminder_subscription(&SubscriptionWrite {
                target_id: target.candidate.id,
                site_id: self.backyard.id,
                site_revision: self.backyard.revision,
                settings_revision: self.settings_revision,
                criteria: ReminderCriteria::FixedMoon { criteria },
                lead_minutes,
                expected: None,
                state: SubscriptionState::Enabled,
                block_reason: None,
                reviewed: None,
            })
            .await
            .unwrap()
    }

    /// Stamp `target`'s activation the day before `night`, `order` seconds
    /// after midnight, as an activation ahead of the closure the scenario
    /// simulates. Passes visit subscriptions in activation order.
    async fn activated_before(&self, target: &TargetRecord, night: Date, order: i64) {
        let at = night.previous_day().unwrap().midnight().assume_utc() + Duration::seconds(order);
        self.catalog.set_subscription_activated_for_test(target.candidate.id, at).await.unwrap();
    }

    /// Close the catalog, which a stopped scheduler must have released, and
    /// open it again as a restart does.
    async fn reopen(self) -> Self {
        let Self { dir, db, catalog, ngc, backyard, athens, settings_revision } = self;
        let Ok(catalog) = Arc::try_unwrap(catalog) else {
            panic!("the scheduler still holds the catalog after stop");
        };
        catalog.close().await.unwrap();
        let catalog = Arc::new(open(&db).await);
        Self { dir, db, catalog, ngc, backyard, athens, settings_revision }
    }

    async fn operations(&self) -> String {
        serde_json::to_string(&self.catalog.list_operations(None, 0, 100).await.unwrap()).unwrap()
    }
}

async fn open(db: &Path) -> Catalog {
    Catalog::open(db).await.unwrap()
}

fn windows_at(
    target: &TargetRecord,
    site: &ObservingSite,
    criteria: PlanCriteria,
    first_night: Date,
    nights: u32,
) -> WindowSet {
    let query = WindowQuery {
        target_id: target.candidate.id,
        site_id: site.id,
        first_night,
        nights,
        criteria: None,
        project_id: None,
        moon_curves: None,
    };
    compute_windows_fixed(target, site, &query, &criteria).unwrap()
}

/// The first window of `night`, or of the first night after it that has one.
fn first_window(set: &WindowSet, night: Date) -> ObservingWindow {
    set.windows().find(|window| window.night >= night).cloned().expect("a window on the night")
}

fn due_at(window: &ObservingWindow, lead_minutes: u32) -> OffsetDateTime {
    window.start_utc - Duration::minutes(i64::from(lead_minutes))
}

/// The windows the scheduler computes for `subscription` at `now`, with the
/// due and the upcoming reminders' window identities over them.
async fn scheduled_keys(
    planning: &Planning,
    subscription: &ReminderSubscription,
    now: OffsetDateTime,
) -> (Vec<WindowKey>, Vec<WindowKey>) {
    let windows = scheduled_windows(&planning.catalog, subscription, now).await.unwrap();
    let keys = |reminders: Vec<platevault_core::UpcomingReminder>| {
        reminders.into_iter().map(|reminder| reminder.window_key).collect()
    };
    (
        keys(due_reminders(subscription, &windows, now)),
        keys(upcoming_reminders(subscription, &windows, now)),
    )
}

/// Poll `condition` until it holds or [`PATIENCE`] runs out.
async fn eventually<F, Fut>(what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + PATIENCE;
    while !condition().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(StdDuration::from_millis(20)).await;
    }
}

/// Wait until the scheduler finished at least one whole pass over the due
/// reminders after this call. Each due reminder reads permission first, so a
/// read after a second wake proves the pass the first wake ran was fully
/// handled.
async fn settle(scheduler: &ReminderScheduler, notifier: &Recording) {
    for _ in 0..2 {
        let seen = notifier.reads();
        assert!(scheduler.wake(), "the scheduler is running");
        eventually("a pass after a wake", || async { notifier.reads() > seen }).await;
    }
}

// ---------------------------------------------------------------------------
// Pure due rules
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_reminder_is_due_from_start_minus_lead_until_start_and_names_its_site() {
    let planning = Planning::new().await;
    let subscription = planning.subscribe(&planning.ngc, criteria(), 60).await;
    let set = windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 2);
    let window = first_window(&set, NIGHT);
    let due = due_at(&window, 60);

    assert_eq!(
        due_reminders(&subscription, &set, due - Duration::seconds(1)),
        [] as [platevault_core::UpcomingReminder; 0]
    );
    let at_due = due_reminders(&subscription, &set, due);
    assert_eq!(at_due.iter().map(|reminder| reminder.window_key).collect::<Vec<_>>(), [window.key]);
    let reminder = &at_due[0];
    assert_eq!(
        (reminder.target_id, reminder.designation.as_str(), reminder.site_id),
        (planning.ngc.candidate.id, "NGC 7000", planning.backyard.id)
    );
    assert_eq!(
        (reminder.site_name.as_str(), reminder.time_zone.as_str()),
        ("Backyard", "Europe/Amsterdam")
    );
    assert_eq!(
        (reminder.due_at, reminder.start_utc, reminder.end_utc),
        (due, window.start_utc, window.end_utc)
    );
    assert_eq!((reminder.start_local, reminder.end_local), (window.start_local, window.end_local));
    assert_eq!((reminder.night, reminder.lead_minutes), (window.night, 60));
    assert_ne!(
        due_reminders(&subscription, &set, window.start_utc - Duration::seconds(1)),
        [] as [platevault_core::UpcomingReminder; 0]
    );
    assert_eq!(
        due_reminders(&subscription, &set, window.start_utc),
        [] as [platevault_core::UpcomingReminder; 0]
    );

    // Upcoming lists every window that has not started, by due instant.
    let upcoming = upcoming_reminders(&subscription, &set, due - Duration::seconds(1));
    assert_eq!(upcoming.first().map(|reminder| reminder.window_key), Some(window.key));
    assert!(upcoming.windows(2).all(|pair| pair[0].due_at <= pair[1].due_at));
    assert_eq!(upcoming.len(), set.windows().filter(|w| w.start_utc >= window.start_utc).count());
    let started = upcoming_reminders(&subscription, &set, window.start_utc);
    assert!(started.iter().all(|reminder| reminder.window_key != window.key));
    assert!(started.iter().all(|reminder| reminder.start_utc > window.start_utc));

    // The notice names the Target, the site, the local start and end with the
    // zone, and the lead time.
    let text = notice(&subscription, &window, "NGC 7000");
    assert_eq!(text.window, window.key);
    assert_eq!(text.title, "NGC 7000 at Backyard");
    let local = |instant: OffsetDateTime| {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            instant.year(),
            u8::from(instant.month()),
            instant.day(),
            instant.hour(),
            instant.minute()
        )
    };
    for expected in [
        local(window.start_local),
        local(window.end_local),
        "Europe/Amsterdam".to_owned(),
        "+02:00".to_owned(),
        "60 minutes".to_owned(),
    ] {
        assert!(text.body.contains(&expected), "{expected:?} missing from {:?}", text.body);
    }
}

/// The longest lead time (7 days, PLAN-FR-06) holds through the scheduler's
/// own window horizon: at window start minus 7 days the scheduled windows
/// already reach the window and its reminder is due; a minute earlier it is
/// upcoming, not due.
#[tokio::test]
async fn a_seven_day_lead_is_due_seven_days_before_its_window_and_not_before() {
    let planning = Planning::new().await;
    let subscription = planning.subscribe(&planning.ngc, criteria(), MAX_LEAD_MINUTES).await;
    let window =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let due = due_at(&window, MAX_LEAD_MINUTES);
    assert_eq!(due, window.start_utc - Duration::days(7));

    let (due_now, upcoming) = scheduled_keys(&planning, &subscription, due).await;
    assert!(due_now.contains(&window.key), "{due_now:?} at {due}");
    assert!(upcoming.contains(&window.key), "{upcoming:?} at {due}");

    let early = due - Duration::minutes(1);
    let (due_early, upcoming_early) = scheduled_keys(&planning, &subscription, early).await;
    assert!(!due_early.contains(&window.key), "{due_early:?} at {early}");
    assert!(upcoming_early.contains(&window.key), "{upcoming_early:?} at {early}");
}

#[tokio::test]
async fn windows_at_the_second_site_never_become_upcoming_or_due() {
    let planning = Planning::new().await;
    let subscription = planning.subscribe(&planning.ngc, criteria(), 180).await;
    let athens = windows_at(&planning.ngc, &planning.athens, criteria(), NIGHT, 3);
    assert!(athens.windows().count() > 0, "the second site has windows to ignore");
    for window in athens.windows() {
        for now in [due_at(window, 180), window.start_utc - Duration::minutes(1)] {
            assert_eq!(
                due_reminders(&subscription, &athens, now),
                [] as [platevault_core::UpcomingReminder; 0]
            );
            assert_eq!(
                upcoming_reminders(&subscription, &athens, now),
                [] as [platevault_core::UpcomingReminder; 0]
            );
        }
    }
    // Windows computed with other criteria than the subscribed ones are not
    // this subscription's schedule either.
    let other = PlanCriteria { min_altitude_deg: 35.0, ..criteria() };
    let backyard = windows_at(&planning.ngc, &planning.backyard, other, NIGHT, 1);
    let window = first_window(&backyard, NIGHT);
    assert_eq!(
        due_reminders(&subscription, &backyard, due_at(&window, 180)),
        [] as [platevault_core::UpcomingReminder; 0]
    );
}

// ---------------------------------------------------------------------------
// Scheduler
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_due_backyard_identity_is_claimed_then_submitted_exactly_once() {
    let planning = Planning::new().await;
    planning.subscribe(&planning.ngc, criteria(), 180).await;
    let backyard =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let athens =
        first_window(&windows_at(&planning.ngc, &planning.athens, criteria(), NIGHT, 1), NIGHT);
    let now = due_at(&backyard, 180);
    // At this instant an Athens window would be due as well, had it been
    // scheduled (PLAN-AC-02).
    assert!(due_at(&athens, 180) <= now && now < athens.start_utc, "{now} {athens:?}");
    let operations = planning.operations().await;

    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    notifier.observe(&planning.catalog);
    let scheduler = ReminderScheduler::spawn(
        Arc::clone(&planning.catalog),
        notifier.clone(),
        Controlled::at(now),
    );
    assert!(scheduler.is_running());
    eventually("one submission", || async { !notifier.submissions().is_empty() }).await;
    for _ in 0..3 {
        settle(&scheduler, &notifier).await;
    }
    scheduler.stop().await;

    let submissions = notifier.submissions();
    assert_eq!(submissions.len(), 1, "{submissions:?}");
    let submission = &submissions[0];
    assert_eq!(submission.notice.window, backyard.key);
    assert_eq!(submission.claimed_as, Some(DeliveryState::Sending), "claimed before submission");
    assert_eq!(submission.notice.title, "NGC 7000 at Backyard");
    assert!(submission.notice.body.contains("180 minutes"), "{}", submission.notice.body);

    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    let delivery = &deliveries[0];
    assert_eq!((delivery.window_key, delivery.site_id), (backyard.key, planning.backyard.id));
    assert_eq!((delivery.state, delivery.reason.as_deref()), (DeliveryState::Submitted, None));
    assert_eq!((delivery.due_at, delivery.window_end_utc), (now, backyard.end_utc));
    assert_eq!(delivery.night, backyard.night);
    // The scheduler started no scan, inventory or other Activity operation.
    assert_eq!(planning.operations().await, operations);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restarting_inside_the_due_interval_submits_nothing_again() {
    let planning = Planning::new().await;
    planning.subscribe(&planning.ngc, criteria(), 60).await;
    let window =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let clock = Controlled::at(due_at(&window, 60) + Duration::minutes(10));

    let first = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler =
        ReminderScheduler::spawn(Arc::clone(&planning.catalog), first.clone(), clock.clone());
    eventually("one submission", || async { !first.submissions().is_empty() }).await;
    settle(&scheduler, &first).await;
    scheduler.stop().await;
    let planning = planning.reopen().await;

    clock.set(due_at(&window, 60) + Duration::minutes(20));
    let second = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler = ReminderScheduler::spawn(Arc::clone(&planning.catalog), second.clone(), clock);
    settle(&scheduler, &second).await;
    scheduler.stop().await;

    assert_eq!(first.submissions().len(), 1);
    assert!(second.submissions().is_empty(), "{:?}", second.submissions());
    let states: Vec<_> = planning
        .catalog
        .reminder_deliveries(0, 0)
        .await
        .unwrap()
        .into_iter()
        .map(|delivery| (delivery.window_key, delivery.state))
        .collect();
    assert_eq!(states, [(window.key, DeliveryState::Submitted)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_submission_becomes_uncertain_and_is_never_resubmitted() {
    let planning = Planning::new().await;
    planning.subscribe(&planning.ngc, criteria(), 60).await;
    let window =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let clock = Controlled::at(due_at(&window, 60));

    let hanging = Recording::new(PermissionState::Granted, Answer::Hang);
    let scheduler =
        ReminderScheduler::spawn(Arc::clone(&planning.catalog), hanging.clone(), clock.clone());
    eventually("a submission in flight", || async { !hanging.submissions().is_empty() }).await;
    // Stop returns although the OS never answered; the identity stays taken.
    tokio::time::timeout(PATIENCE, scheduler.stop()).await.expect("stop is not held by the OS");
    let state = |planning: &Planning| {
        let catalog = Arc::clone(&planning.catalog);
        async move {
            catalog
                .reminder_deliveries(0, 0)
                .await
                .unwrap()
                .into_iter()
                .map(|d| d.state)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(state(&planning).await, [DeliveryState::Sending]);

    let planning = planning.reopen().await;
    assert_eq!(state(&planning).await, [DeliveryState::Uncertain]);
    let fresh = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler = ReminderScheduler::spawn(Arc::clone(&planning.catalog), fresh.clone(), clock);
    settle(&scheduler, &fresh).await;
    scheduler.stop().await;
    assert!(fresh.submissions().is_empty(), "{:?}", fresh.submissions());
    assert_eq!(state(&planning).await, [DeliveryState::Uncertain]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_identity_is_recorded_and_never_retried() {
    let planning = Planning::new().await;
    planning.subscribe(&planning.ngc, criteria(), 60).await;
    let window =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let refusing = Recording::new(PermissionState::Granted, Answer::Refuse);
    let scheduler = ReminderScheduler::spawn(
        Arc::clone(&planning.catalog),
        refusing.clone(),
        Controlled::at(due_at(&window, 60)),
    );
    eventually("one submission", || async { !refusing.submissions().is_empty() }).await;
    for _ in 0..3 {
        settle(&scheduler, &refusing).await;
    }
    scheduler.stop().await;
    assert_eq!(refusing.submissions().len(), 1);
    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    let recorded: Vec<_> =
        deliveries.iter().map(|d| (d.window_key, d.state, d.reason.as_deref())).collect();
    assert_eq!(recorded, [(window.key, DeliveryState::Failed, Some("request refused"))]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permission_denied_before_submission_blocks_the_subscription_and_submits_nothing() {
    let planning = Planning::new().await;
    let enabled = planning.subscribe(&planning.ngc, criteria(), 60).await;
    let window =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    // The user turned notifications off after activation.
    notifier.set_permission(PermissionState::Denied);
    let scheduler = ReminderScheduler::spawn(
        Arc::clone(&planning.catalog),
        notifier.clone(),
        Controlled::at(due_at(&window, 60)),
    );
    let catalog = Arc::clone(&planning.catalog);
    let target = planning.ngc.candidate.id;
    eventually("the subscription to block", || {
        let catalog = Arc::clone(&catalog);
        async move {
            catalog.reminder_subscription(target).await.unwrap().unwrap().state
                == SubscriptionState::Blocked
        }
    })
    .await;
    // Nothing is enabled any more, so the task ends on its own, and a wake
    // reports that it ended.
    eventually("the scheduler to end", || async { !scheduler.is_running() }).await;
    assert!(!scheduler.wake());
    scheduler.stop().await;

    let blocked = planning.catalog.reminder_subscription(target).await.unwrap().unwrap();
    assert_eq!(blocked.block_reason, Some(BlockReason::PermissionDenied));
    assert_eq!(blocked.actions, [RecoveryAction::Settings, RecoveryAction::Retry]);
    assert_eq!(blocked.revision, enabled.revision + 1);
    assert_eq!((blocked.criteria, blocked.lead_minutes), (enabled.criteria, 60));
    assert!(notifier.submissions().is_empty(), "{:?}", notifier.submissions());
    assert_eq!(
        planning.catalog.reminder_deliveries(0, 0).await.unwrap(),
        [] as [platevault_core::ReminderDelivery; 0]
    );
}

/// System sleep stalls monotonic timers while the wall clock moves on. The
/// scheduler waits at most [`RECHECK_INTERVAL`] before it re-reads the wall
/// clock, even when the next reminder is an hour away, so a reminder whose
/// due instant passed during the stall is submitted at the next re-check
/// while its window has not started, and a window that started meanwhile
/// never is. The test's timer fires only when told, so no runner speed
/// decides the outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wall_clock_jump_is_caught_within_one_recheck_and_never_after_window_start() {
    let planning = Planning::new().await;
    let pleiades = planning.save_target("M 45", 56.75, 24.12).await;
    let open_sky = PlanCriteria { moon: MoonCriterion::None, ..criteria() };
    // NGC 7000 first, so its reminders are handled before the Pleiades' ones
    // in every pass.
    planning.subscribe(&planning.ngc, criteria(), 60).await;
    let ngc =
        first_window(&windows_at(&planning.ngc, &planning.backyard, criteria(), NIGHT, 1), NIGHT);
    let jump = ngc.start_utc + Duration::minutes(15);
    let later = windows_at(&pleiades, &planning.backyard, open_sky, NIGHT, 1);
    let rising = later.windows().find(|w| w.start_utc > jump).cloned().expect("a later window");
    let lead =
        u32::try_from((rising.start_utc - (ngc.start_utc + Duration::minutes(5))).whole_minutes())
            .unwrap();
    assert!((MIN_LEAD_MINUTES..=MAX_LEAD_MINUTES).contains(&lead), "{lead}");
    planning.subscribe(&pleiades, open_sky, lead).await;
    assert!(due_at(&rising, lead) <= jump && jump < rising.start_utc);

    let (clock, mut sleeps) = Stepped::at(due_at(&ngc, 60) - Duration::hours(1));
    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler =
        ReminderScheduler::spawn(Arc::clone(&planning.catalog), notifier.clone(), clock.clone());
    let first = next_sleep(&mut sleeps).await;
    assert!(notifier.submissions().is_empty(), "nothing is due an hour early");
    assert!(
        first.delay <= RECHECK_INTERVAL,
        "the scheduler waits {:?} for a reminder an hour away; it must re-check within {RECHECK_INTERVAL:?}",
        first.delay
    );

    // The stall ends: the wall clock has jumped and the timer fires.
    clock.wall.set(jump);
    first.resume.send(()).expect("the scheduler is waiting");
    eventually("a submission after the re-check", || async { !notifier.submissions().is_empty() })
        .await;
    settle(&scheduler, &notifier).await;
    scheduler.stop().await;

    let keys: Vec<WindowKey> = notifier.submissions().iter().map(|s| s.notice.window).collect();
    assert_eq!(keys, [rising.key], "the started NGC 7000 window is never reminded");
    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    assert!(deliveries.iter().all(|d| d.target_id == pleiades.candidate.id), "{deliveries:?}");
}

// ---------------------------------------------------------------------------
// Start-up reconciliation (PLAN-FR-06, PLAN-AC-15)
// ---------------------------------------------------------------------------

/// October 21 at least a month after today. Activation stamps the real time,
/// so a window counts as missed only when it was due after it.
fn night_ahead() -> Date {
    let soon = OffsetDateTime::now_utc().date() + Duration::days(30);
    let this_year = Date::from_calendar_date(soon.year(), time::Month::October, 21).unwrap();
    if this_year >= soon {
        this_year
    } else {
        Date::from_calendar_date(soon.year() + 1, time::Month::October, 21).unwrap()
    }
}

fn open_sky() -> PlanCriteria {
    PlanCriteria { moon: MoonCriterion::None, ..criteria() }
}

/// Five Targets with Backyard windows in October evenings.
async fn five_targets(planning: &Planning) -> Vec<TargetRecord> {
    let mut targets = vec![planning.ngc.clone()];
    for (designation, ra, dec) in [
        ("M 31", 10.68, 41.27),
        ("M 33", 23.46, 30.66),
        ("NGC 869", 34.75, 57.13),
        ("M 52", 351.2, 61.6),
    ] {
        targets.push(planning.save_target(designation, ra, dec).await);
    }
    targets
}

/// Each window's Target designation, first occurrence only, in window order.
fn designations_by_start(targets: &[TargetRecord], windows: &[&ObservingWindow]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for window in windows {
        let target = targets.iter().find(|t| t.candidate.id == window.key.target_id()).unwrap();
        if !names.contains(&target.candidate.designation) {
            names.push(target.candidate.designation.clone());
        }
    }
    names
}

#[test]
fn a_startup_notice_names_three_targets_then_how_many_more() {
    let reminder = |designation: &str| platevault_core::UpcomingReminder {
        target_id: Uuid::new_v4(),
        designation: designation.into(),
        site_id: Uuid::new_v4(),
        site_name: "Backyard".into(),
        window_key: WindowKey::new(Uuid::new_v4(), Uuid::new_v4(), OffsetDateTime::UNIX_EPOCH)
            .unwrap(),
        due_at: OffsetDateTime::UNIX_EPOCH,
        start_utc: OffsetDateTime::UNIX_EPOCH,
        end_utc: OffsetDateTime::UNIX_EPOCH,
        start_local: OffsetDateTime::UNIX_EPOCH,
        end_local: OffsetDateTime::UNIX_EPOCH,
        time_zone: "UTC".into(),
        night: NIGHT,
        lead_minutes: 60,
    };
    assert_eq!(startup_notice(&[]), None);
    let three = [reminder("NGC 7000"), reminder("M 31"), reminder("NGC 7000"), reminder("M 45")];
    let notice = startup_notice(&three).unwrap();
    assert_eq!(notice.window, three[0].window_key);
    assert_eq!(notice.body, "NGC 7000, M 31, M 45");
    assert_eq!(notice.opens, NoticeOpens::TargetsTonight);
    let four = [reminder("NGC 7000"), reminder("M 31"), reminder("M 45"), reminder("M 33")];
    assert_eq!(startup_notice(&four).unwrap().body, "NGC 7000, M 31, M 45, 1 more");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_records_missed_windows_and_gathers_open_ones_into_one_notice() {
    const LEAD: u32 = 12 * 60;
    let planning = Planning::new().await;
    let night = night_ahead();
    let targets = five_targets(&planning).await;
    for (order, target) in (0..).zip(&targets) {
        planning.subscribe(target, open_sky(), LEAD).await;
        planning.activated_before(target, night, order).await;
    }
    let tonight = night.next_day().unwrap();
    let sets: Vec<WindowSet> = targets
        .iter()
        .map(|target| windows_at(target, &planning.backyard, open_sky(), night, 3))
        .collect();
    // Start-up a few minutes into NGC 7000's window on the second night: that
    // window has started, the others of that night are inside their lead time,
    // and every window of the first night has ended.
    let started = first_window(&sets[0], tonight);
    let now = started.start_utc + Duration::minutes(5);
    let open: Vec<&ObservingWindow> = sets
        .iter()
        .flat_map(WindowSet::windows)
        .filter(|w| due_at(w, LEAD) <= now && now < w.end_utc)
        .collect();
    let ended: Vec<&ObservingWindow> = sets
        .iter()
        .flat_map(WindowSet::windows)
        .filter(|w| w.night == night && w.end_utc <= now)
        .collect();
    assert!(open.iter().any(|w| w.key == started.key && w.start_utc <= now), "{open:?}");
    assert_eq!(
        open.iter().map(|w| w.key.target_id()).collect::<std::collections::BTreeSet<_>>().len(),
        5,
        "each Target has an open window: {open:?}"
    );
    assert_eq!(ended.len(), 5, "each Target has a window that ended: {ended:?}");

    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    notifier.observe(&planning.catalog);
    // Every open window may have started, so no pass reads permission: wait
    // for whole passes on a stepped timer instead.
    let (clock, mut sleeps) = Stepped::at(now);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), notifier.clone(), clock.clone());
    for _ in 0..3 {
        next_sleep(&mut sleeps).await.resume.send(()).expect("the scheduler is waiting");
    }
    scheduler.stop().await;
    while sleeps.try_recv().is_ok() {}

    let submissions = notifier.submissions();
    assert_eq!(submissions.len(), 1, "one notice for every open window: {submissions:?}");
    let notice = &submissions[0].notice;
    assert_eq!(notice.opens, NoticeOpens::TargetsTonight);
    assert_eq!(submissions[0].claimed_as, Some(DeliveryState::Sending));
    let mut by_start = open.clone();
    by_start.sort_by_key(|w| (w.start_utc, w.key));
    let names = designations_by_start(&targets, &by_start);
    assert_eq!(notice.window, by_start[0].key);
    assert_eq!(notice.body, format!("{}, 2 more", names[..3].join(", ")));

    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    let state_of = |key: WindowKey| {
        deliveries.iter().find(|d| d.window_key == key).map(|d| (d.state, d.reason.clone()))
    };
    for window in &open {
        assert_eq!(state_of(window.key), Some((DeliveryState::Submitted, None)), "{window:?}");
    }
    for window in &ended {
        assert_eq!(state_of(window.key), Some((DeliveryState::Missed, None)), "{window:?}");
    }
    assert!(
        deliveries.iter().all(|d| d.state == DeliveryState::Submitted
            || (d.state == DeliveryState::Missed && d.window_end_utc <= now)),
        "{deliveries:?}"
    );

    // A second start-up sends and records nothing more.
    let recorded = deliveries.len();
    let planning = planning.reopen().await;
    clock.wall.set(now + Duration::minutes(1));
    let again = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), again.clone(), clock.clone());
    for _ in 0..2 {
        next_sleep(&mut sleeps).await.resume.send(()).expect("the scheduler is waiting");
    }
    scheduler.stop().await;
    assert!(again.submissions().is_empty(), "{:?}", again.submissions());
    assert_eq!(planning.catalog.reminder_deliveries(0, 0).await.unwrap().len(), recorded);

    // The next window that enters its lead time notifies on its own.
    let next = first_window(&sets[0], tonight.next_day().unwrap());
    let clock = Controlled::at(due_at(&next, LEAD));
    let later = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler = ReminderScheduler::spawn(Arc::clone(&planning.catalog), later.clone(), clock);
    eventually("the next reminder", || async { !later.submissions().is_empty() }).await;
    settle(&scheduler, &later).await;
    scheduler.stop().await;
    let sent = later.submissions();
    assert!(
        sent.iter().any(|s| s.notice.window == next.key && s.notice.opens == NoticeOpens::Window),
        "{sent:?}"
    );
    assert!(sent.iter().all(|s| open.iter().all(|w| w.key != s.notice.window)), "{sent:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_without_permission_blocks_and_still_records_missed_windows() {
    const LEAD: u32 = 12 * 60;
    let planning = Planning::new().await;
    let night = night_ahead();
    planning.subscribe(&planning.ngc, open_sky(), LEAD).await;
    planning.activated_before(&planning.ngc, night, 0).await;
    let set = windows_at(&planning.ngc, &planning.backyard, open_sky(), night, 2);
    let ended = first_window(&set, night);
    let open = first_window(&set, night.next_day().unwrap());
    let now = due_at(&open, LEAD);
    assert!(ended.end_utc <= now);

    let notifier = Recording::new(PermissionState::Denied, Answer::Accept);
    let scheduler = ReminderScheduler::start_up(
        Arc::clone(&planning.catalog),
        notifier.clone(),
        Controlled::at(now),
    );
    eventually("the scheduler to end", || async { !scheduler.is_running() }).await;
    scheduler.stop().await;

    let target = planning.ngc.candidate.id;
    let blocked = planning.catalog.reminder_subscription(target).await.unwrap().unwrap();
    assert_eq!(
        (blocked.state, blocked.block_reason),
        (SubscriptionState::Blocked, Some(BlockReason::PermissionDenied))
    );
    assert!(notifier.submissions().is_empty(), "{:?}", notifier.submissions());
    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    assert!(deliveries.iter().all(|d| d.state == DeliveryState::Missed), "{deliveries:?}");
    assert!(deliveries.iter().any(|d| d.window_key == ended.key), "{deliveries:?}");
    assert!(deliveries.iter().all(|d| d.window_key != open.key), "{deliveries:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_after_a_thirty_night_closure_records_every_missed_window_once() {
    const LEAD: u32 = 60;
    const CLOSED_NIGHTS: i64 = 30;
    let planning = Planning::new().await;
    let night = night_ahead();
    planning.subscribe(&planning.ngc, open_sky(), LEAD).await;
    planning.activated_before(&planning.ngc, night, 0).await;
    let last_night = night + Duration::days(CLOSED_NIGHTS - 1);
    let set = windows_at(&planning.ngc, &planning.backyard, open_sky(), night, 31);
    // Start-up a minute after the last closed night's window ended, before the
    // next one is due: nothing is open, so nothing may be sent.
    let last = set.windows().filter(|w| w.night == last_night).last().cloned().expect("a window");
    let now = last.end_utc + Duration::minutes(1);
    assert!(set.windows().all(|w| w.end_utc <= now || due_at(w, LEAD) > now), "nothing is open");
    let ended: Vec<&ObservingWindow> = set.windows().filter(|w| w.end_utc <= now).collect();
    let oldest = ended.first().copied().expect("an ended window");
    assert_eq!(oldest.night, night, "the oldest miss is {CLOSED_NIGHTS} nights back");

    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    let (clock, mut sleeps) = Stepped::at(now);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), notifier.clone(), clock.clone());
    next_sleep(&mut sleeps).await.resume.send(()).expect("the scheduler is waiting");
    next_sleep(&mut sleeps).await;
    scheduler.stop().await;
    assert!(notifier.submissions().is_empty(), "{:?}", notifier.submissions());

    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    for window in &ended {
        let recorded: Vec<_> = deliveries.iter().filter(|d| d.window_key == window.key).collect();
        assert_eq!(recorded.len(), 1, "{window:?}");
        assert_eq!(recorded[0].state, DeliveryState::Missed, "{window:?}");
    }
    assert!(deliveries.iter().all(|d| d.state == DeliveryState::Missed), "{deliveries:?}");

    // Started again later, nothing is recorded twice and nothing is sent.
    let recorded = deliveries.len();
    let planning = planning.reopen().await;
    clock.wall.set(now + Duration::minutes(1));
    let again = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), again.clone(), clock.clone());
    next_sleep(&mut sleeps).await;
    scheduler.stop().await;
    assert!(again.submissions().is_empty(), "{:?}", again.submissions());
    assert_eq!(planning.catalog.reminder_deliveries(0, 0).await.unwrap().len(), recorded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_startup_read_is_retried_and_the_started_window_still_gets_its_notice() {
    const LEAD: u32 = 12 * 60;
    let planning = Planning::new().await;
    let night = night_ahead();
    planning.subscribe(&planning.ngc, open_sky(), LEAD).await;
    planning.activated_before(&planning.ngc, night, 0).await;
    let set = windows_at(&planning.ngc, &planning.backyard, open_sky(), night, 2);
    let started = first_window(&set, night);
    let now = started.start_utc + Duration::minutes(5);
    assert!(now < started.end_utc);

    // The first start-up read of the site fails.
    Catalog::fail_site_reads_for_test(planning.backyard.id, 1);
    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    notifier.observe(&planning.catalog);
    let (clock, mut sleeps) = Stepped::at(now);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), notifier.clone(), clock);
    for _ in 0..2 {
        next_sleep(&mut sleeps).await.resume.send(()).expect("the scheduler is waiting");
    }
    next_sleep(&mut sleeps).await;
    scheduler.stop().await;

    let submissions = notifier.submissions();
    assert_eq!(submissions.len(), 1, "{submissions:?}");
    assert_eq!(submissions[0].notice.window, started.key);
    assert_eq!(submissions[0].notice.opens, NoticeOpens::TargetsTonight);
    assert_eq!(submissions[0].claimed_as, Some(DeliveryState::Sending));
    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    let delivered = deliveries.iter().find(|d| d.window_key == started.key).expect("recorded");
    assert_eq!(delivered.state, DeliveryState::Submitted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_missed_record_is_not_skipped_by_the_next_start_up() {
    const LEAD: u32 = 60;
    const CLOSED_NIGHTS: i64 = 30;
    let planning = Planning::new().await;
    let night = night_ahead();
    planning.subscribe(&planning.ngc, open_sky(), LEAD).await;
    planning.activated_before(&planning.ngc, night, 0).await;
    let last_night = night + Duration::days(CLOSED_NIGHTS - 1);
    let set = windows_at(&planning.ngc, &planning.backyard, open_sky(), night, 31);
    let last = set.windows().filter(|w| w.night == last_night).last().cloned().expect("a window");
    let now = last.end_utc + Duration::minutes(1);
    let ended: Vec<&ObservingWindow> = set.windows().filter(|w| w.end_utc <= now).collect();
    let oldest = ended.first().copied().expect("an ended window");
    assert_eq!(oldest.night, night, "the oldest miss is {CLOSED_NIGHTS} nights back");

    // Only the oldest night's record fails, once; the run stops before any retry.
    Catalog::fail_missed_records_for_test(oldest.key, 1);
    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    let (clock, mut sleeps) = Stepped::at(now);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), notifier.clone(), clock.clone());
    next_sleep(&mut sleeps).await;
    scheduler.stop().await;

    // Started again, the oldest window is recorded with every other one.
    let planning = planning.reopen().await;
    clock.wall.set(now + Duration::minutes(1));
    let again = Recording::new(PermissionState::Granted, Answer::Accept);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), again.clone(), clock.clone());
    next_sleep(&mut sleeps).await;
    scheduler.stop().await;
    assert!(notifier.submissions().is_empty() && again.submissions().is_empty());
    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    for window in &ended {
        let recorded: Vec<_> = deliveries.iter().filter(|d| d.window_key == window.key).collect();
        assert_eq!(recorded.len(), 1, "{window:?}");
        assert_eq!(recorded[0].state, DeliveryState::Missed, "{window:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_startup_read_still_gives_one_notice_for_every_open_window() {
    const LEAD: u32 = 12 * 60;
    let planning = Planning::new().await;
    let night = night_ahead();
    let targets = five_targets(&planning).await;
    for (order, target) in (0..).zip(&targets) {
        planning.subscribe(target, open_sky(), LEAD).await;
        planning.activated_before(target, night, order).await;
    }
    let tonight = night.next_day().unwrap();
    let sets: Vec<WindowSet> = targets
        .iter()
        .map(|target| windows_at(target, &planning.backyard, open_sky(), night, 3))
        .collect();
    let started = first_window(&sets[0], tonight);
    let now = started.start_utc + Duration::minutes(5);
    let mut open: Vec<&ObservingWindow> = sets
        .iter()
        .flat_map(WindowSet::windows)
        .filter(|w| due_at(w, LEAD) <= now && now < w.end_utc)
        .collect();
    open.sort_by_key(|w| (w.start_utc, w.key));
    let names = designations_by_start(&targets, &open);
    assert_eq!(names.len(), 5, "each Target has an open window: {open:?}");

    // One of the five start-up site reads fails.
    Catalog::fail_site_reads_for_test(planning.backyard.id, 1);
    let notifier = Recording::new(PermissionState::Granted, Answer::Accept);
    notifier.observe(&planning.catalog);
    let (clock, mut sleeps) = Stepped::at(now);
    let scheduler =
        ReminderScheduler::start_up(Arc::clone(&planning.catalog), notifier.clone(), clock);
    for _ in 0..2 {
        next_sleep(&mut sleeps).await.resume.send(()).expect("the scheduler is waiting");
    }
    next_sleep(&mut sleeps).await;
    scheduler.stop().await;

    let submissions = notifier.submissions();
    assert_eq!(submissions.len(), 1, "one notice for every open window: {submissions:?}");
    assert_eq!(submissions[0].notice.window, open[0].key);
    assert_eq!(submissions[0].notice.body, format!("{}, 2 more", names[..3].join(", ")));
    let deliveries = planning.catalog.reminder_deliveries(0, 0).await.unwrap();
    for window in &open {
        let delivered = deliveries.iter().find(|d| d.window_key == window.key).expect("recorded");
        assert_eq!(delivered.state, DeliveryState::Submitted, "{window:?}");
    }
}
