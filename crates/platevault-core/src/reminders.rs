// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! In-app reminders (spec 072): the pure due and upcoming rules over computed
//! windows, and the scheduler that runs only while a subscription is enabled.
//! It claims each Target, site and window-start identity durably before it
//! submits a notification, so no identity is ever sent twice, and it never
//! starts a scan, inventory or image operation.
//!
//! A reminder is due from window start minus the lead time until window start,
//! and never after start (research R16). Only an `enabled` subscription has a
//! schedule, and only for windows computed at its subscribed site, site
//! revision and criteria: windows at any other site never become upcoming or
//! due (PLAN-AC-02).
//!
//! Per due window the scheduler reads permission first. A permission that is
//! not granted blocks the subscription with its reason and takes no identity.
//! It then commits the identity as `sending`; an identity that already exists,
//! in any state, suppresses the reminder (R15). Only then does it submit, and
//! it records `submitted` or `failed`. An identity whose outcome was never
//! recorded, because the process stopped or the record failed, stays `sending`
//! and reads `uncertain` after the next catalog open; it is never resubmitted.
//!
//! At start-up ([`ReminderScheduler::start_up`]) a window that ended while
//! `PlateVault` was closed, however long ago, is recorded as missed and
//! notifies nothing, and every window whose lead time has begun and that has
//! not ended, started ones included, is gathered into one notice. Start-up
//! work that could not read or record is retried before each pass until it
//! completes (PLAN-FR-06).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration as StdDuration;

use persistence_library::{Catalog, DeliveryClaim, DeliveryOutcome};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;

use crate::notifier::{Clock, NoticeOpens, Notifier, ReminderNotice, SubmitOutcome};
use crate::planning::{self, night_of};
use crate::targets_list::library_band_curves;
use crate::{
    EffectivePlanCriteria, LibraryError, ObservingSite, ObservingWindow, ReminderCriteria,
    ReminderInput, ReminderSubscription, Revision, SubscriptionState, TargetRecord,
    UpcomingReminder, WindowQuery, WindowSet, MAX_LEAD_MINUTES,
};
use uuid::Uuid;

/// The longest the scheduler goes without re-reading the wall clock, so it
/// catches up after system sleep stalls monotonic timers (R16).
pub const RECHECK_INTERVAL: StdDuration = StdDuration::from_secs(30);

/// Nights scheduled per subscription: the night before the current
/// site-local night, the current one, and as many nights after it as the
/// longest lead time spans, so a window that far ahead is scheduled by the
/// time its reminder is due (R16, PLAN-FR-06).
const SCHEDULED_NIGHTS: u32 = MAX_LEAD_MINUTES.div_ceil(MINUTES_PER_DAY) + 2;
/// Minutes in a day, the unit the horizon counts the lead time in.
const MINUTES_PER_DAY: u32 = 24 * 60;

/// Nights one start-up window request covers at most. A start-up looks back
/// from the latest recorded window, or the activation, however long ago, in
/// requests of at most this many nights (PLAN-FR-06).
pub const STARTUP_BATCH_NIGHTS: u32 = 31;

/// Targets a start-up notice names before "{n} more" (PLAN-FR-06).
const STARTUP_NAMES: usize = 3;

/// Start-up attempts that hold the notice while any subscription's windows
/// cannot be read or recorded, so one notice covers every open window. The
/// last attempt sends for the subscriptions it read (PLAN-FR-06).
///
/// shortcut: a failure that outlasts these attempts splits the notice; make
/// the hold unbounded if a permanent read failure can be told apart.
const STARTUP_HOLDS: u32 = 3;

/// What a start-up finds in one subscription's windows (PLAN-FR-06).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupReminders {
    /// Windows that ended with their reminder due after the activation: they
    /// ended while `PlateVault` was closed, unless their identity is recorded.
    pub missed: Vec<UpcomingReminder>,
    /// Windows whose lead time has begun and that have not ended, started
    /// ones included, by start.
    pub open: Vec<UpcomingReminder>,
}

/// The missed and the open windows of an enabled subscription at start-up.
/// Every other state has none.
#[must_use]
pub fn startup_reminders(
    subscription: &ReminderSubscription,
    windows: &WindowSet,
    now: OffsetDateTime,
) -> StartupReminders {
    let Some(schedule) = Schedule::of(subscription) else {
        return StartupReminders::default();
    };
    if !schedule.covers(windows) {
        return StartupReminders::default();
    }
    let activated = activation(subscription, now);
    let mut found = StartupReminders::default();
    for window in windows.windows() {
        let reminder = schedule.reminder(windows, window);
        if window.end_utc <= now {
            if reminder.due_at >= activated {
                found.missed.push(reminder);
            }
        } else if reminder.due_at <= now {
            found.open.push(reminder);
        }
    }
    found.open.sort_by_key(|reminder| (reminder.start_utc, reminder.window_key));
    found
}

/// The one notice a start-up gives for every open window: at most
/// [`STARTUP_NAMES`] Targets, then "{n} more", opening Targets for tonight.
/// `None` without an open window.
#[must_use]
pub fn startup_notice(open: &[UpcomingReminder]) -> Option<ReminderNotice> {
    let first = open.first()?;
    let mut names: Vec<&str> = Vec::new();
    for reminder in open {
        if !names.contains(&reminder.designation.as_str()) {
            names.push(&reminder.designation);
        }
    }
    let more = names.len().saturating_sub(STARTUP_NAMES);
    names.truncate(STARTUP_NAMES);
    let mut names: Vec<String> = names.into_iter().map(str::to_owned).collect();
    if more > 0 {
        names.push(format!("{more} more"));
    }
    let body = names.join(", ");
    Some(ReminderNotice {
        window: first.window_key,
        title: "Targets for tonight".into(),
        body,
        opens: NoticeOpens::TargetsTonight,
    })
}

/// The window requests a start-up covers at `site`, in order, each of at most
/// [`STARTUP_BATCH_NIGHTS`] nights: from the night of the later of the
/// activation and `last_recorded`, the latest window end recorded for the
/// subscription, through the scheduled horizon. Every window that ended since
/// is covered, however long `PlateVault` was closed.
///
/// # Errors
/// `InvalidInput` when the site's zone is not bundled or a night is out of
/// range.
pub fn startup_queries(
    subscription: &ReminderSubscription,
    site: &ObservingSite,
    last_recorded: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> Result<Vec<WindowQuery>, LibraryError> {
    let scheduled = schedule_query(subscription.target_id, site, now)?;
    let from =
        activation(subscription, now).max(last_recorded.unwrap_or(OffsetDateTime::UNIX_EPOCH));
    let mut first_night = night_of(from.min(now), site)?.min(scheduled.first_night);
    let earlier = u32::try_from((scheduled.first_night - first_night).whole_days())
        .map_err(|_| LibraryError::InvalidInput(format!("no night range from {first_night}")))?;
    let mut left = scheduled.nights + earlier;
    let mut queries = Vec::new();
    while left > 0 {
        let nights = left.min(STARTUP_BATCH_NIGHTS);
        queries.push(WindowQuery { first_night, nights, ..scheduled.clone() });
        first_night += Duration::days(i64::from(nights));
        left -= nights;
    }
    Ok(queries)
}

/// When the subscription was activated; `now` when its stamp cannot be read,
/// so no window counts as missed.
fn activation(subscription: &ReminderSubscription, now: OffsetDateTime) -> OffsetDateTime {
    OffsetDateTime::parse(&subscription.activated_at, &Rfc3339).unwrap_or(now)
}

/// The reminders due at `now`: windows of the subscription's schedule whose
/// start minus the lead time is at or before `now` and whose start is after it.
#[must_use]
pub fn due_reminders(
    subscription: &ReminderSubscription,
    windows: &WindowSet,
    now: OffsetDateTime,
) -> Vec<UpcomingReminder> {
    Schedule::of(subscription).map_or_else(Vec::new, |schedule| {
        schedule.due(windows, now).map(|window| schedule.reminder(windows, window)).collect()
    })
}

/// Every reminder of the subscription's schedule whose window has not started
/// at `now`, due ones included, by due instant.
#[must_use]
pub fn upcoming_reminders(
    subscription: &ReminderSubscription,
    windows: &WindowSet,
    now: OffsetDateTime,
) -> Vec<UpcomingReminder> {
    Schedule::of(subscription).map_or_else(Vec::new, |schedule| schedule.upcoming(windows, now))
}

/// The reminders a reviewed activation at `site` would produce, by due
/// instant, under the same rules as an enabled subscription.
#[must_use]
pub fn prospective_reminders(
    input: &ReminderInput,
    criteria: &ReminderCriteria,
    site: &ObservingSite,
    windows: &WindowSet,
    now: OffsetDateTime,
) -> Vec<UpcomingReminder> {
    Schedule {
        target_id: input.target_id,
        site_id: site.id,
        site_revision: site.revision,
        criteria,
        lead_minutes: input.lead_minutes,
    }
    .upcoming(windows, now)
}

/// The window request a schedule at `site` covers at `now`: the night before
/// the current site-local night through [`MAX_LEAD_MINUTES`] (7 days) after it.
///
/// # Errors
/// `InvalidInput` when the site's zone is not bundled or no earlier night
/// exists.
pub fn schedule_query(
    target_id: Uuid,
    site: &ObservingSite,
    now: OffsetDateTime,
) -> Result<WindowQuery, LibraryError> {
    let first_night = night_of(now, site)?.previous_day().ok_or_else(|| {
        LibraryError::InvalidInput(format!("no night before {now} at site {}", site.id))
    })?;
    Ok(WindowQuery {
        target_id,
        site_id: site.id,
        first_night,
        nights: SCHEDULED_NIGHTS,
        criteria: None,
        project_id: None,
        moon_curves: None,
    })
}

/// The windows of `query` under a subscription's stored criteria: a legacy
/// value by the fixed-criterion calculator, a curves value under its stored
/// curves of all seven bands. Nothing reads the library's or a Project's
/// current criteria.
///
/// # Errors
/// As [`planning::compute_windows_under`].
pub fn compute_for(
    target: &TargetRecord,
    site: &ObservingSite,
    query: &WindowQuery,
    criteria: &ReminderCriteria,
) -> Result<WindowSet, LibraryError> {
    match criteria {
        ReminderCriteria::FixedMoon { criteria } => {
            planning::compute_windows_fixed(target, site, query, criteria)
        }
        ReminderCriteria::MoonCurves { criteria } => {
            let curves = library_band_curves(&criteria.values.moon);
            // shortcut: a reminder's basis stores curves, not Moon settings, so it plans every
            // band by its curve; extend the basis with the settings to plan it by physics.
            planning::compute_windows_under(target, site, query, criteria, &curves, None)
                .map(|(set, ..)| set)
        }
    }
}

/// The notification for one window: the Target at the site, the local start
/// and end with their offsets, the zone and the lead time (R19).
#[must_use]
pub fn notice(
    subscription: &ReminderSubscription,
    window: &ObservingWindow,
    designation: &str,
) -> ReminderNotice {
    let unit = if subscription.lead_minutes == 1 { "minute" } else { "minutes" };
    ReminderNotice {
        window: window.key,
        title: format!("{designation} at {}", window.site_name),
        body: format!(
            "Observing window {} to {}, {}. Reminder {} {unit} before the start.",
            local_text(window.start_local),
            local_text(window.end_local),
            window.time_zone,
            subscription.lead_minutes,
        ),
        opens: NoticeOpens::Window,
    }
}

/// The basis criteria a window set computed for `criteria` carries.
fn stored_basis(criteria: &ReminderCriteria) -> EffectivePlanCriteria {
    match criteria {
        ReminderCriteria::MoonCurves { criteria } => *criteria,
        ReminderCriteria::FixedMoon { criteria } => planning::fixed_basis(criteria),
    }
}

/// The values a schedule is computed from.
struct Schedule<'a> {
    target_id: Uuid,
    site_id: Uuid,
    site_revision: Revision,
    criteria: &'a ReminderCriteria,
    lead_minutes: u32,
}

impl<'a> Schedule<'a> {
    /// The schedule of an enabled subscription; every other state has none.
    fn of(subscription: &'a ReminderSubscription) -> Option<Self> {
        (subscription.state == SubscriptionState::Enabled).then_some(Self {
            target_id: subscription.target_id,
            site_id: subscription.site_id,
            site_revision: subscription.site_revision,
            criteria: &subscription.criteria,
            lead_minutes: subscription.lead_minutes,
        })
    }

    /// Whether `windows` were computed for this Target at this site, site
    /// revision and criteria.
    fn covers(&self, windows: &WindowSet) -> bool {
        let basis = &windows.basis;
        windows.unavailable_reason.is_none()
            && basis.target_id == self.target_id
            && basis.site.id == self.site_id
            && basis.site.revision == self.site_revision
            && basis.criteria == stored_basis(self.criteria)
    }

    fn lead(&self) -> Duration {
        Duration::minutes(i64::from(self.lead_minutes))
    }

    fn due<'w>(
        &self,
        windows: &'w WindowSet,
        now: OffsetDateTime,
    ) -> impl Iterator<Item = &'w ObservingWindow> + 'w {
        let lead = self.lead();
        let covered = self.covers(windows);
        windows.windows().filter(move |window| {
            covered && window.start_utc - lead <= now && now < window.start_utc
        })
    }

    fn upcoming(&self, windows: &WindowSet, now: OffsetDateTime) -> Vec<UpcomingReminder> {
        if !self.covers(windows) {
            return Vec::new();
        }
        let mut upcoming: Vec<_> = windows
            .windows()
            .filter(|window| now < window.start_utc)
            .map(|window| self.reminder(windows, window))
            .collect();
        upcoming.sort_by_key(|reminder| (reminder.due_at, reminder.window_key));
        upcoming
    }

    fn reminder(&self, windows: &WindowSet, window: &ObservingWindow) -> UpcomingReminder {
        UpcomingReminder {
            target_id: self.target_id,
            designation: windows.basis.designation.clone(),
            site_id: self.site_id,
            site_name: window.site_name.clone(),
            window_key: window.key,
            due_at: window.start_utc - self.lead(),
            start_utc: window.start_utc,
            end_utc: window.end_utc,
            start_local: window.start_local,
            end_local: window.end_local,
            time_zone: window.time_zone.clone(),
            night: window.night,
            lead_minutes: self.lead_minutes,
        }
    }
}

/// `2026-10-21 20:14 (+02:00)`: a local time with its offset.
fn local_text(instant: OffsetDateTime) -> String {
    let offset = instant.offset();
    let sign = if offset.is_negative() { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} ({sign}{:02}:{:02})",
        instant.year(),
        u8::from(instant.month()),
        instant.day(),
        instant.hour(),
        instant.minute(),
        offset.whole_hours().unsigned_abs(),
        offset.minutes_past_hour().unsigned_abs(),
    )
}

/// [`ReminderScheduler`] lifecycle word: this bit is set once the task ended
/// on its own; the bits above it count wakes.
const ENDED: u64 = 1;
/// One wake in the lifecycle word.
const WAKE: u64 = 2;

/// The in-app scheduler task. It holds only planning catalog operations, the
/// notifier and the clock, so it cannot start a scan or image work (R17).
/// Dropping it without [`ReminderScheduler::stop`] stops the task as well.
///
/// The task ends on its own when a pass finds no enabled subscription, as
/// after it blocked the last one (R17). It ends only if no wake arrived since
/// that pass read the subscriptions, and a wake counts only before it ended,
/// so a subscription enabled during that last pass either keeps the task
/// going or makes [`wake`](Self::wake) report the end.
pub struct ReminderScheduler {
    wake: Arc<Notify>,
    lifecycle: Arc<AtomicU64>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl ReminderScheduler {
    /// Start the scheduler on the current Tokio runtime. Its first pass runs
    /// immediately; later passes follow the next due instant, a
    /// [`wake`](Self::wake), or [`RECHECK_INTERVAL`], whichever comes first.
    #[must_use]
    pub fn spawn(
        catalog: Arc<Catalog>,
        notifier: Arc<dyn Notifier>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self::launch(catalog, notifier, clock, false)
    }

    /// [`spawn`](Self::spawn) at `PlateVault`'s start-up: before its first pass
    /// it records each window that ended while `PlateVault` was closed as missed,
    /// notifying nothing, and gathers every window whose lead time has begun
    /// and that has not ended, started ones included, into one notice. Every
    /// identity either covers is recorded, so normal delivery resumes after it
    /// (PLAN-FR-06).
    #[must_use]
    pub fn start_up(
        catalog: Arc<Catalog>,
        notifier: Arc<dyn Notifier>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self::launch(catalog, notifier, clock, true)
    }

    fn launch(
        catalog: Arc<Catalog>,
        notifier: Arc<dyn Notifier>,
        clock: Arc<dyn Clock>,
        startup: bool,
    ) -> Self {
        let wake = Arc::new(Notify::new());
        let lifecycle = Arc::new(AtomicU64::new(0));
        let (stop, stopped) = watch::channel(false);
        let run = Run {
            catalog,
            notifier,
            clock,
            wake: Arc::clone(&wake),
            lifecycle: Arc::clone(&lifecycle),
        };
        let task = tokio::spawn(run.until_stopped(stopped, startup));
        Self { wake, lifecycle, stop, task }
    }

    /// Run a pass now: a subscription, site or permission changed. A wake
    /// during a pass runs another pass right after it. False once the task
    /// has ended, on its own or by a panic; only a new scheduler runs passes
    /// then.
    #[must_use]
    pub fn wake(&self) -> bool {
        let counted = self
            .lifecycle
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |state| {
                (state & ENDED == 0).then(|| state.wrapping_add(WAKE))
            })
            .is_ok();
        self.wake.notify_one();
        counted && !self.task.is_finished()
    }

    /// Whether the task is still running: it has not ended on its own, been
    /// stopped or panicked.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.lifecycle.load(Ordering::SeqCst) & ENDED == 0 && !self.task.is_finished()
    }

    /// Stop the task and wait for it. A catalog write in progress completes; a
    /// submission the OS has not answered is abandoned, and its identity stays
    /// taken.
    pub async fn stop(self) {
        self.stop.send_replace(true);
        if let Err(error) = self.task.await {
            if error.is_panic() {
                std::panic::resume_unwind(error.into_panic());
            }
        }
    }
}

/// A subscription's windows around the current site-local night, at its
/// subscribed site with its criteria, computed off the async workers.
///
/// # Errors
/// `NotFound` for a Target or site that no longer exists; `InvalidInput` for an
/// unbundled zone; `PersistenceFailure` when the catalog cannot be read.
pub async fn scheduled_windows(
    catalog: &Catalog,
    subscription: &ReminderSubscription,
    now: OffsetDateTime,
) -> Result<WindowSet, LibraryError> {
    let target = catalog.target(subscription.target_id).await?;
    let site = catalog.site(subscription.site_id).await?;
    let query = schedule_query(subscription.target_id, &site, now)?;
    let criteria = subscription.criteria;
    tokio::task::spawn_blocking(move || compute_for(&target, &site, &query, &criteria))
        .await
        .map_err(|error| {
            LibraryError::SourceUnavailable(format!("reminder schedule interrupted: {error}"))
        })?
}

/// A subscription's windows for its start-up reconciliation, one set per
/// [`startup_queries`] request, at its subscribed site with its criteria,
/// computed off the async workers.
///
/// # Errors
/// As [`scheduled_windows`].
pub async fn startup_windows(
    catalog: &Catalog,
    subscription: &ReminderSubscription,
    now: OffsetDateTime,
) -> Result<Vec<WindowSet>, LibraryError> {
    let target = catalog.target(subscription.target_id).await?;
    let site = catalog.site(subscription.site_id).await?;
    let last =
        catalog.last_reminder_window_end(subscription.target_id, subscription.site_id).await?;
    let queries = startup_queries(subscription, &site, last, now)?;
    let criteria = subscription.criteria;
    tokio::task::spawn_blocking(move || {
        queries.iter().map(|query| compute_for(&target, &site, query, &criteria)).collect()
    })
    .await
    .map_err(|error| {
        LibraryError::SourceUnavailable(format!("reminder start-up interrupted: {error}"))
    })?
}

/// The identity record of one reminder's window.
fn claim_of(reminder: &UpcomingReminder) -> DeliveryClaim {
    DeliveryClaim {
        key: reminder.window_key,
        window_end_utc: reminder.end_utc,
        night: reminder.night,
        due_at: reminder.due_at,
    }
}

/// Resolves once a stop was requested or the scheduler handle was dropped.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    // An error means the sender is gone, which is a stop as well.
    let _ = stop.wait_for(|stop| *stop).await;
}

/// A stop arrived while waiting on the notifier.
struct Stopped;

/// The start-up reconciliation still to do (PLAN-FR-06).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Startup {
    /// Every enabled subscription, as when they could not be read.
    Every,
    /// The subscriptions of these Targets, whose windows could not be read or
    /// recorded.
    Targets(Vec<Uuid>),
    /// Nothing.
    Done,
}

impl Startup {
    /// What is left after an attempt that could not finish `failed`.
    fn left(failed: Vec<Uuid>) -> Self {
        if failed.is_empty() {
            Self::Done
        } else {
            Self::Targets(failed)
        }
    }

    fn includes(&self, subscription: &ReminderSubscription) -> bool {
        match self {
            Self::Every => true,
            Self::Targets(targets) => targets.contains(&subscription.target_id),
            Self::Done => false,
        }
    }
}

/// What a pass found.
enum Pass {
    /// No subscription is enabled.
    Idle,
    /// The pass blocked a subscription; the next one runs at once, so the
    /// task ends promptly when nothing stays enabled.
    Blocked,
    /// Wait for this due instant, a wake or [`RECHECK_INTERVAL`].
    Wait(Option<OffsetDateTime>),
}

struct Run {
    catalog: Arc<Catalog>,
    notifier: Arc<dyn Notifier>,
    clock: Arc<dyn Clock>,
    wake: Arc<Notify>,
    lifecycle: Arc<AtomicU64>,
}

impl Run {
    async fn until_stopped(self, mut stop: watch::Receiver<bool>, startup: bool) {
        let mut startup = if startup { Startup::Every } else { Startup::Done };
        let mut attempts: u32 = 0;
        loop {
            // Unfinished start-up work is retried before each pass.
            if startup != Startup::Done {
                attempts = attempts.saturating_add(1);
                match self.start_up(&startup, attempts >= STARTUP_HOLDS, &mut stop).await {
                    Ok(left) => startup = left,
                    Err(Stopped) => return,
                }
            }
            // Read before the pass reads the subscriptions.
            let seen = self.lifecycle.load(Ordering::SeqCst);
            let next_due = match self.pass(&startup, &mut stop).await {
                Err(Stopped) => return,
                Ok(Pass::Wait(next_due)) => next_due,
                Ok(Pass::Blocked) => continue,
                // A wake since `seen` may follow a newly enabled subscription,
                // so the task ends only without one, and looks again after one.
                Ok(Pass::Idle) => {
                    let ended = seen | ENDED;
                    if self
                        .lifecycle
                        .compare_exchange(seen, ended, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        return;
                    }
                    continue;
                }
            };
            let delay = next_due
                .and_then(|due| StdDuration::try_from(due - self.clock.now_utc()).ok())
                .map_or(RECHECK_INTERVAL, |until| until.min(RECHECK_INTERVAL));
            tokio::select! {
                () = self.clock.sleep(delay) => {}
                () = self.wake.notified() => {}
                () = stopped(&mut stop) => return,
            }
        }
    }

    /// The start-up reconciliation (PLAN-FR-06). Missed windows are recorded
    /// without permission, since nothing is sent. Open windows read permission
    /// once: one that is not granted blocks each of their subscriptions and
    /// takes no identity. Otherwise each open identity is claimed, one notice
    /// covers those this run claimed, and each records its outcome. Returns
    /// what is left: the subscriptions whose windows could not be read,
    /// recorded or claimed, or every one when the subscriptions could not be
    /// read. The next attempt runs before the next pass, so a started window
    /// still gets its notice; a recorded identity is never sent again. Unless
    /// it is the `last` attempt, one that could not read every subscription
    /// claims and sends nothing and leaves all of `todo`, so one notice later
    /// covers every open window.
    async fn start_up(
        &self,
        todo: &Startup,
        last: bool,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Startup, Stopped> {
        let Ok(subscriptions) =
            self.catalog.reminder_subscriptions(Some(SubscriptionState::Enabled)).await
        else {
            return Ok(todo.clone());
        };
        let now = self.clock.now_utc();
        let mut failed: Vec<Uuid> = Vec::new();
        let mut open: Vec<(&ReminderSubscription, UpcomingReminder)> = Vec::new();
        for subscription in subscriptions.iter().filter(|subscription| todo.includes(subscription))
        {
            if *stop.borrow() {
                return Err(Stopped);
            }
            match self.reconcile(subscription, now).await {
                Some(found) => {
                    open.extend(found.into_iter().map(|reminder| (subscription, reminder)));
                }
                None => failed.push(subscription.target_id),
            }
        }
        if open.is_empty() {
            return Ok(Startup::left(failed));
        }
        if !failed.is_empty() && !last {
            return Ok(todo.clone());
        }
        let permission = tokio::select! {
            permission = self.notifier.permission() => permission,
            () = stopped(stop) => return Err(Stopped),
        };
        if let Some(reason) = permission.block_reason() {
            let mut blocked: Vec<Uuid> = Vec::new();
            for (subscription, _) in &open {
                if blocked.contains(&subscription.target_id) {
                    continue;
                }
                blocked.push(subscription.target_id);
                let _ = self
                    .catalog
                    .set_subscription_state(
                        subscription.target_id,
                        subscription.revision,
                        SubscriptionState::Blocked,
                        Some(reason),
                    )
                    .await;
            }
            return Ok(Startup::left(failed));
        }
        open.sort_by_key(|(_, reminder)| (reminder.start_utc, reminder.window_key));
        let mut claimed = Vec::new();
        for (subscription, reminder) in open {
            // False: recorded before, as a delivered or missed reminder.
            match self.catalog.claim_reminder_delivery(&claim_of(&reminder)).await {
                Ok(true) => claimed.push(reminder),
                Ok(false) => {}
                Err(_) => {
                    if !failed.contains(&subscription.target_id) {
                        failed.push(subscription.target_id);
                    }
                }
            }
        }
        let Some(notice) = startup_notice(&claimed) else {
            return Ok(Startup::left(failed));
        };
        let outcome = tokio::select! {
            outcome = self.notifier.submit(&notice) => outcome,
            () = stopped(stop) => return Err(Stopped),
        };
        let outcome = match outcome {
            SubmitOutcome::Submitted => DeliveryOutcome::Submitted,
            SubmitOutcome::Failed { reason } => DeliveryOutcome::Failed { reason },
        };
        for reminder in &claimed {
            // As in `remind`: a record that fails leaves the identity `sending`.
            let _ = self.catalog.finish_reminder_delivery(&reminder.window_key, &outcome).await;
        }
        Ok(Startup::left(failed))
    }

    /// Remind every due window of every enabled subscription, and return the
    /// next due instant still ahead. A subscription whose Target, site or
    /// windows cannot be read, or a pass whose subscriptions cannot be read,
    /// is retried at the next pass. A subscription whose start-up is still to
    /// do waits for it, so its open windows share the start-up notice.
    async fn pass(
        &self,
        startup: &Startup,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Pass, Stopped> {
        let Ok(subscriptions) =
            self.catalog.reminder_subscriptions(Some(SubscriptionState::Enabled)).await
        else {
            return Ok(Pass::Wait(None));
        };
        if subscriptions.is_empty() {
            return Ok(Pass::Idle);
        }
        let mut next_due: Option<OffsetDateTime> = None;
        let mut blocked = false;
        for subscription in subscriptions {
            if *stop.borrow() {
                return Err(Stopped);
            }
            if startup.includes(&subscription) {
                continue;
            }
            let now = self.clock.now_utc();
            let Ok(windows) = scheduled_windows(&self.catalog, &subscription, now).await else {
                continue;
            };
            blocked |= self.remind(&subscription, &windows, now, stop).await?;
            let now = self.clock.now_utc();
            let ahead = upcoming_reminders(&subscription, &windows, now)
                .into_iter()
                .map(|reminder| reminder.due_at)
                .find(|due| *due > now);
            next_due = next_due.into_iter().chain(ahead).min();
        }
        Ok(if blocked { Pass::Blocked } else { Pass::Wait(next_due) })
    }

    /// One subscription's start-up windows: each ended one is recorded as
    /// missed, oldest first, and the open ones are returned. `None` when its
    /// windows could not be read or a miss could not be recorded. Recording
    /// stops at the first miss that fails, so the latest recorded window end,
    /// where the next start-up looks back from, never passes it.
    async fn reconcile(
        &self,
        subscription: &ReminderSubscription,
        now: OffsetDateTime,
    ) -> Option<Vec<UpcomingReminder>> {
        let sets = startup_windows(&self.catalog, subscription, now).await.ok()?;
        let mut open = Vec::new();
        let mut missed = Vec::new();
        for windows in &sets {
            let found = startup_reminders(subscription, windows, now);
            missed.extend(found.missed);
            open.extend(found.open);
        }
        missed.sort_by_key(|reminder| (reminder.end_utc, reminder.window_key));
        for reminder in &missed {
            self.catalog.record_missed_reminder(&claim_of(reminder)).await.ok()?;
        }
        Some(open)
    }

    /// Permission, claim, submission and outcome for each due window, in that
    /// order. True when a permission that is not granted blocked the
    /// subscription.
    async fn remind(
        &self,
        subscription: &ReminderSubscription,
        windows: &WindowSet,
        now: OffsetDateTime,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<bool, Stopped> {
        let Some(schedule) = Schedule::of(subscription) else {
            return Ok(false);
        };
        for window in schedule.due(windows, now) {
            let permission = tokio::select! {
                permission = self.notifier.permission() => permission,
                () = stopped(stop) => return Err(Stopped),
            };
            if let Some(reason) = permission.block_reason() {
                // Blocked at the revision this pass read; a concurrent change
                // to the subscription wins, and it schedules again only if it
                // stays enabled.
                let blocked = self
                    .catalog
                    .set_subscription_state(
                        subscription.target_id,
                        subscription.revision,
                        SubscriptionState::Blocked,
                        Some(reason),
                    )
                    .await
                    .is_ok();
                return Ok(blocked);
            }
            // Never after window start, even when this pass ran long.
            if self.clock.now_utc() >= window.start_utc {
                continue;
            }
            let claim = DeliveryClaim {
                key: window.key,
                window_end_utc: window.end_utc,
                night: window.night,
                due_at: window.start_utc - schedule.lead(),
            };
            // False: the identity was taken before, or the subscription is no
            // longer enabled at this site. A failed claim is retried next pass.
            if !matches!(self.catalog.claim_reminder_delivery(&claim).await, Ok(true)) {
                continue;
            }
            let notice = notice(subscription, window, &windows.basis.designation);
            let outcome = tokio::select! {
                outcome = self.notifier.submit(&notice) => outcome,
                () = stopped(stop) => return Err(Stopped),
            };
            let outcome = match outcome {
                SubmitOutcome::Submitted => DeliveryOutcome::Submitted,
                SubmitOutcome::Failed { reason } => DeliveryOutcome::Failed { reason },
            };
            // A record that fails leaves the identity `sending`: never resent,
            // and `uncertain` after the next catalog open.
            let _ = self.catalog.finish_reminder_delivery(&window.key, &outcome).await;
        }
        Ok(false)
    }
}
