// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Observing plans (spec 072) on the [`Library`] facade: saved sites and the
//! default site, read-only windows and night sky, reminder review and
//! activation with the scheduler lifecycle, and calendar export. No planning
//! call reads or writes an image file or starts a scan.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use persistence_library::{
    Catalog, ReadSnapshot, ReviewedCriteria, SettingsAttempt, SubscriptionWrite,
    LIBRARY_CRITERIA_ID,
};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::library::{blocking, Library};
use crate::notifier::{Clock, Notifier, SystemClock};
use crate::reminders::{self, ReminderScheduler};
use crate::targets_list::{curves_of, library_band_curves, strip_bands_in};
use crate::{
    calendar, planning, ActivityOperation, AppClosedDelivery, BandNight, CalendarExportOutcome,
    CalendarExportReview, CalendarFile, CalendarSnapshot, Darkness, DefaultSiteSaved,
    EffectivePlanCriteria, EnableReminders, ExportSelection, LibraryError, NativePath,
    NightMoonLimit, NightSky, ObservingSite, ObservingWindow, PermissionState, PlanCalendarQuery,
    PlanCalendarReview, PlanNight, PlannedBands, PlannedTarget, PlanningSites, ReminderCriteria,
    ReminderInput, ReminderLeadTime, ReminderReview, ReminderStatus, ReminderSubscription,
    Revision, RigSelection, SiteInput, SiteRemoved, SiteSaved, SubscriptionState, TargetRecord,
    UnavailableReason, WindowKey, WindowMoonSeparation, WindowQuery, WindowSet,
};

/// The planning runtime: the attached notification adapter, the wall clock,
/// and the reminder scheduler, which exists only while a notifier is attached
/// and at least one subscription is enabled (R17). A scheduler that ended on
/// its own, because a pass found nothing enabled, is replaced at the next sync
/// that finds a subscription enabled.
pub(crate) struct PlanningRuntime {
    catalog: Arc<Catalog>,
    notifier: Option<Arc<dyn Notifier>>,
    clock: Arc<dyn Clock>,
    scheduler: Option<ReminderScheduler>,
}

impl PlanningRuntime {
    /// No notifier, the system clock and no scheduler.
    pub(crate) fn new(catalog: Arc<Catalog>) -> Self {
        Self { catalog, notifier: None, clock: Arc::new(SystemClock), scheduler: None }
    }

    /// Run, wake or stop the scheduler so it runs exactly while `enabled`.
    async fn sync(&mut self, enabled: bool) {
        match self.scheduler.take() {
            Some(scheduler) if enabled && scheduler.wake() => {
                self.scheduler = Some(scheduler);
            }
            Some(scheduler) => {
                scheduler.stop().await;
                if enabled {
                    self.start();
                }
            }
            None if enabled => self.start(),
            None => {}
        }
    }

    fn start(&mut self) {
        self.launch(ReminderScheduler::spawn);
    }

    /// [`start`](Self::start) at start-up, which reconciles missed and open
    /// windows once before the first pass (PLAN-FR-06).
    fn start_up(&mut self) {
        self.launch(ReminderScheduler::start_up);
    }

    fn launch(
        &mut self,
        spawn: fn(Arc<Catalog>, Arc<dyn Notifier>, Arc<dyn Clock>) -> ReminderScheduler,
    ) {
        if let Some(notifier) = &self.notifier {
            self.scheduler = Some(spawn(
                Arc::clone(&self.catalog),
                Arc::clone(notifier),
                Arc::clone(&self.clock),
            ));
        }
    }
}

/// A reviewed calendar rendered for one export. Only
/// [`Library::prepare_calendar_export`] and
/// [`Library::prepare_plan_calendar_export`] make one, after the snapshot
/// matched its reviewed digest; [`Library::write_calendar_export`] writes it
/// once.
#[derive(Debug)]
pub struct PreparedCalendar {
    suggested_file_name: String,
    window_count: usize,
    bytes: Vec<u8>,
}

impl PreparedCalendar {
    /// The file name the save dialog proposes.
    #[must_use]
    pub fn suggested_file_name(&self) -> &str {
        &self.suggested_file_name
    }
}

impl Library {
    /// Attach the OS notification adapter and the wall clock, replacing any
    /// earlier ones, and start the scheduler only when a persisted
    /// subscription is enabled. Attaching is `PlateVault`'s start-up: the
    /// scheduler first reconciles windows missed while it was closed and the
    /// windows open now (PLAN-FR-06).
    ///
    /// # Errors
    /// `PersistenceFailure` when the subscriptions cannot be read; the
    /// notifier stays attached and the next planning write starts the
    /// scheduler.
    pub async fn attach_notifier(
        &self,
        notifier: Arc<dyn Notifier>,
        clock: Arc<dyn Clock>,
    ) -> Result<(), LibraryError> {
        let mut runtime = self.planning.lock().await;
        if let Some(scheduler) = runtime.scheduler.take() {
            scheduler.stop().await;
        }
        runtime.notifier = Some(notifier);
        runtime.clock = clock;
        let enabled = self.any_enabled().await?;
        if enabled {
            runtime.start_up();
        }
        drop(runtime);
        Ok(())
    }

    /// Create or edit a saved site. The zone must be in the bundled database.
    /// An edit moves the site's subscriptions to `needs_reconfirmation` and
    /// names them; the scheduler follows.
    ///
    /// # Errors
    /// `InvalidInput` for invalid fields or an unknown zone, before anything is
    /// written; otherwise see [`Catalog::save_site`].
    pub async fn save_site(
        &self,
        id: Option<Uuid>,
        expected: Option<Revision>,
        input: &SiteInput,
    ) -> Result<SiteSaved, LibraryError> {
        input.validate()?;
        planning::validate_time_zone(&input.time_zone)?;
        let saved = self.catalog().save_site(id, expected, input).await?;
        self.sync_reminders().await;
        Ok(saved)
    }

    /// Set or clear the default site; subscriptions on another site, or every
    /// subscription when it is cleared, need reconfirmation.
    ///
    /// # Errors
    /// See [`Catalog::set_default_site`].
    pub async fn set_default_site(
        &self,
        site: Option<Uuid>,
        expected: Revision,
    ) -> Result<DefaultSiteSaved, LibraryError> {
        let saved = self.catalog().set_default_site(site, expected).await?;
        self.sync_reminders().await;
        Ok(saved)
    }

    /// Remove a site; removing the default makes the first remaining site by
    /// name the default.
    ///
    /// # Errors
    /// See [`Catalog::remove_site`].
    pub async fn remove_site(
        &self,
        id: Uuid,
        expected: Revision,
        expected_settings: Revision,
        expected_next_default: Option<Uuid>,
    ) -> Result<SiteRemoved, LibraryError> {
        let removed = self
            .catalog()
            .remove_site(id, expected, expected_settings, expected_next_default)
            .await?;
        self.sync_reminders().await;
        Ok(removed)
    }

    /// The default reminder lead time (PLAN-FR-06) a new reminder starts
    /// from; 12 hours at revision 0 until the user changes it.
    ///
    /// # Errors
    /// See [`Catalog::reminder_lead_time`].
    pub async fn reminder_lead_time(&self) -> Result<ReminderLeadTime, LibraryError> {
        self.catalog().reminder_lead_time().await
    }

    /// Save the default reminder lead time over revision `expected` (0 when
    /// never saved). Existing subscriptions keep their own lead times.
    ///
    /// # Errors
    /// See [`Catalog::save_reminder_lead_time`].
    pub async fn save_reminder_lead_time(
        &self,
        expected: Revision,
        lead_minutes: u32,
    ) -> Result<ReminderLeadTime, LibraryError> {
        self.catalog().save_reminder_lead_time(expected, lead_minutes).await
    }

    /// [`Self::save_reminder_lead_time`] that also records the edit for
    /// Activity in the same transaction. The row is returned for the caller
    /// to announce after the commit.
    ///
    /// # Errors
    /// As [`Catalog::save_reminder_lead_time_recorded`].
    pub async fn save_reminder_lead_time_recorded(
        &self,
        expected: Revision,
        lead_minutes: u32,
        attempt: &SettingsAttempt,
    ) -> Result<(ReminderLeadTime, Option<ActivityOperation>), LibraryError> {
        self.catalog().save_reminder_lead_time_recorded(expected, lead_minutes, attempt).await
    }

    /// Observing windows of a saved Target at a saved site, computed off the
    /// async workers. Read-only: it writes nothing and starts nothing.
    ///
    /// Each night's Moon limit comes from the effective Moon-avoidance curves
    /// of that rig selection's Filters strip bands (all seven without
    /// `moon_curves`), as the Targets list's Img time does (PLAN-FR-02). The
    /// criteria are the query's, else the effective criteria of
    /// `project_id` (never the rig selection's Project), else the library's.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid query; `NotFound` for an unknown Target,
    /// site, rig or Project.
    pub async fn compute_windows(&self, query: &WindowQuery) -> Result<WindowSet, LibraryError> {
        Ok(self.compute_windows_limited(query).await?.0)
    }

    /// [`Self::compute_windows`] with the Moon limit each night was planned
    /// under, one per night with `moon_curves`, none without, and each
    /// band's own windows per night.
    async fn compute_windows_limited(
        &self,
        query: &WindowQuery,
    ) -> Result<(WindowSet, Vec<NightMoonLimit>, Vec<BandNight>), LibraryError> {
        query.validate()?;
        let target = self.catalog().target(query.target_id).await?;
        let site = self.catalog().site(query.site_id).await?;
        let mut snapshot = self.catalog().read_snapshot().await?;
        let context = window_context(&mut snapshot, query).await;
        snapshot.release().await?;
        let (criteria, bands) = context?;
        let curves = curves_of(&criteria.values.moon, &bands);
        let moon = self
            .plan_moon(query.project_id, query.moon_curves.unwrap_or(RigSelection::None))
            .await?;
        let query = query.clone();
        blocking(move || {
            planning::compute_windows_under(&target, &site, &query, &criteria, &curves, Some(&moon))
        })
        .await
    }

    /// The Moon and the darkness window of one night at a saved site, the
    /// darkness at `level`. Read-only: it writes nothing and starts nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown site; `InvalidInput` for an unbundled zone,
    /// an invalid site position or a night outside the supported calendar.
    pub async fn night_sky(
        &self,
        site: Uuid,
        night: Date,
        level: Darkness,
    ) -> Result<NightSky, LibraryError> {
        let site = self.catalog().site(site).await?;
        blocking(move || planning::night_sky(&site, night, level)).await
    }

    /// Review reminder activation for a Target against the current default
    /// site: its revision and zone, the criteria, the lead time, the settings
    /// revision, the permission, app-closed delivery and the reminders these
    /// values would produce. Writes nothing.
    ///
    /// # Errors
    /// `InvalidInput` for invalid criteria or lead time, or naming
    /// `defaultSite` when none is set; `NotFound` for an unknown Target.
    pub async fn review_reminders(
        &self,
        input: &ReminderInput,
    ) -> Result<ReminderReview, LibraryError> {
        input.validate()?;
        let target = self.catalog().target(input.target_id).await?;
        let sites = self.catalog().list_sites().await?;
        let site = default_site(&sites)?;
        let subscription = self.catalog().reminder_subscription(input.target_id).await?;
        let permission = self.permission().await;
        let now = self.now().await;
        let designation = target.candidate.designation.clone();
        let criteria =
            self.catalog().effective_plan_criteria(input.project_id, Some(&input.criteria)).await?;
        let reminder_criteria = ReminderCriteria::MoonCurves { criteria };
        let query = reminders::schedule_query(input.target_id, &site, now)?;
        let windows = {
            let site = site.clone();
            blocking(move || reminders::compute_for(&target, &site, &query, &reminder_criteria))
                .await?
        };
        let upcoming =
            reminders::prospective_reminders(input, &reminder_criteria, &site, &windows, now);
        let moon_limits = windows
            .moon_limits
            .into_iter()
            .filter(|limit| upcoming.iter().any(|reminder| reminder.night == limit.night))
            .collect();
        Ok(ReminderReview {
            target_id: input.target_id,
            designation,
            site: site.basis(),
            time_zone: site.time_zone.clone(),
            settings_revision: sites.settings_revision,
            criteria: reminder_criteria,
            lead_minutes: input.lead_minutes,
            permission,
            app_closed_delivery: AppClosedDelivery::UNAVAILABLE,
            subscription_revision: subscription.map(|subscription| subscription.revision),
            upcoming,
            moon_limits,
        })
    }

    /// Activate reminders with the reviewed values. A permission that was
    /// never decided is requested first; the subscription then commits as
    /// `enabled`, or `blocked` with the reason. Starts or wakes the scheduler,
    /// and never a scan.
    ///
    /// # Errors
    /// `InvalidInput` for invalid criteria or lead time, or naming
    /// `defaultSite` when none is set, before the OS is asked anything;
    /// `Conflict` when the site is not the default or a reviewed revision
    /// moved; see [`Catalog::put_reminder_subscription`]. Nothing is stored on
    /// failure.
    pub async fn enable_reminders(
        &self,
        request: &EnableReminders,
    ) -> Result<ReminderSubscription, LibraryError> {
        request.reminder.validate().map_err(|error| error.within_field("reminder"))?;
        default_site(&self.catalog().list_sites().await?)?;
        // The reviewed criteria must still be the current ones: the library
        // first, then the Project's override. Nothing is stored otherwise.
        let criteria = self
            .catalog()
            .effective_plan_criteria(request.reminder.project_id, Some(&request.reminder.criteria))
            .await?;
        if criteria.library_revision != request.library_revision {
            return Err(LibraryError::Conflict {
                id: LIBRARY_CRITERIA_ID,
                current: criteria.library_revision,
                successors: Vec::new(),
            });
        }
        if let Some((project, current)) =
            request.reminder.project_id.zip(criteria.override_revision)
        {
            if request.override_revision != Some(current) {
                return Err(LibraryError::Conflict {
                    id: project,
                    current,
                    successors: Vec::new(),
                });
            }
        }
        let permission = self.activation_permission().await;
        let (state, block_reason) = match permission.block_reason() {
            None => (SubscriptionState::Enabled, None),
            Some(reason) => (SubscriptionState::Blocked, Some(reason)),
        };
        let subscription = self
            .catalog()
            .put_reminder_subscription(&SubscriptionWrite {
                target_id: request.reminder.target_id,
                site_id: request.site_id,
                site_revision: request.site_revision,
                settings_revision: request.settings_revision,
                criteria: ReminderCriteria::MoonCurves { criteria },
                lead_minutes: request.reminder.lead_minutes,
                expected: request.expected_revision,
                state,
                block_reason,
                reviewed: Some(ReviewedCriteria {
                    library_revision: request.library_revision,
                    project: request.reminder.project_id.zip(request.override_revision),
                }),
            })
            .await?;
        self.sync_reminders().await;
        Ok(subscription)
    }

    /// Disable a Target's reminders; the scheduler stops when no subscription
    /// stays enabled.
    ///
    /// # Errors
    /// See [`Catalog::set_subscription_state`].
    pub async fn disable_reminders(
        &self,
        target: Uuid,
        expected: Revision,
    ) -> Result<ReminderSubscription, LibraryError> {
        let subscription = self
            .catalog()
            .set_subscription_state(target, expected, SubscriptionState::Disabled, None)
            .await?;
        self.sync_reminders().await;
        Ok(subscription)
    }

    /// Reminder state in one read: whether the scheduler runs, the permission,
    /// app-closed delivery, every subscription, the upcoming reminders of the
    /// enabled ones by due instant, and a page of delivery records, newest
    /// first. Writes nothing.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read; `NotFound` when an
    /// enabled subscription's Target or site is gone.
    pub async fn reminder_status(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<ReminderStatus, LibraryError> {
        let (scheduler_running, now) = {
            let runtime = self.planning.lock().await;
            let running = runtime.scheduler.as_ref().is_some_and(ReminderScheduler::is_running);
            (running, runtime.clock.now_utc())
        };
        let permission = self.permission().await;
        let subscriptions = self.catalog().reminder_subscriptions(None).await?;
        let mut upcoming = Vec::new();
        for subscription in &subscriptions {
            if subscription.state == SubscriptionState::Enabled {
                let windows =
                    reminders::scheduled_windows(self.catalog(), subscription, now).await?;
                upcoming.extend(reminders::upcoming_reminders(subscription, &windows, now));
            }
        }
        upcoming.sort_by_key(|reminder| (reminder.due_at, reminder.window_key));
        let deliveries = self.catalog().reminder_deliveries(offset, limit).await?;
        Ok(ReminderStatus {
            scheduler_running,
            permission,
            app_closed_delivery: AppClosedDelivery::UNAVAILABLE,
            subscriptions,
            upcoming,
            deliveries,
        })
    }

    /// Review a calendar export: recompute the windows, keep the selected
    /// ones in time order, and name the site, zone, night range, snapshot
    /// digest and a suggested file name. Writes nothing.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid selection; `WindowConflict` naming the
    /// key and the site, with the Target's current revision, when a selected
    /// key is not in the recomputed set; `NotFound` for an unknown Target or
    /// site.
    pub async fn review_calendar_export(
        &self,
        selection: &ExportSelection,
    ) -> Result<CalendarExportReview, LibraryError> {
        selection.validate()?;
        let (set, limits, _) = self.compute_windows_limited(&selection.query).await?;
        let snapshot = snapshot_of(&set, limits, &selection.query, &selection.window_keys)?;
        let snapshot_digest = calendar::snapshot_digest(&snapshot)?;
        let suggested_file_name = suggested_file_name(&snapshot);
        Ok(CalendarExportReview { snapshot, snapshot_digest, suggested_file_name })
    }

    /// Recompute the reviewed snapshot and render it, before the save dialog
    /// opens.
    ///
    /// # Errors
    /// `Conflict` naming the Target with its current revision when the
    /// recomputed snapshot no longer has `digest`; see
    /// [`Self::review_calendar_export`].
    pub async fn prepare_calendar_export(
        &self,
        selection: &ExportSelection,
        digest: &str,
    ) -> Result<PreparedCalendar, LibraryError> {
        let review = self.review_calendar_export(selection).await?;
        if review.snapshot_digest != digest {
            return Err(LibraryError::Conflict {
                id: review.snapshot.target_id,
                current: review.snapshot.target_revision,
                successors: Vec::new(),
            });
        }
        let stamp = self.now().await;
        let bytes = calendar::render_ics(&review.snapshot, stamp).into_bytes();
        Ok(PreparedCalendar {
            window_count: review.snapshot.windows.len(),
            suggested_file_name: review.suggested_file_name,
            bytes,
        })
    }

    /// Review the Planned view's export (PLAN-FR-04): each night's plan at
    /// the query's site and nights, as [`Self::review_calendar_export`]
    /// reviews one Target's. A Target gets the windows of the nights whose
    /// plan holds it, no others; one with no such window has no snapshot.
    /// The batch is one criteria revision: the plan, the criteria, the site,
    /// the strip bands and every Target are read in one read transaction, the
    /// criteria are resolved once, and every Target's windows and snapshot
    /// are computed under that one [`EffectivePlanCriteria`]; a save committed
    /// meanwhile is not seen. The digest ([`calendar::plan_digest`]) binds
    /// that revision, so export, which recomputes, refuses the review once a
    /// save moved it. A plan changed after review that leaves the snapshots
    /// equal keeps the review valid. Writes nothing.
    ///
    /// # Errors
    /// `InvalidInput` for a night range outside the supported calendar; the
    /// errors of [`Self::compute_windows`] and [`Self::review_calendar_export`]
    /// for each planned Target.
    pub async fn review_plan_calendar_export(
        &self,
        query: &PlanCalendarQuery,
    ) -> Result<PlanCalendarReview, LibraryError> {
        let last = query
            .first_night
            .checked_add(time::Duration::days(i64::from(query.nights.max(1)) - 1))
            .ok_or_else(|| LibraryError::invalid_field("nights", "nights: past the calendar"))?;
        let mut snapshot = self.catalog().read_snapshot().await?;
        let read = plan_batch_in(&mut snapshot, query, last).await;
        snapshot.release().await?;
        let PlanBatch { criteria, site: site_record, members, bands: strip } = read?;
        let curves = curves_of(&criteria.values.moon, &strip);
        let moon = self.plan_moon(None, query.moon_curves.unwrap_or(RigSelection::None)).await?;
        let mut snapshots: Vec<CalendarSnapshot> = Vec::new();
        let mut planned = Vec::new();
        let mut bands = Vec::new();
        let mut kept = Vec::new();
        for (target, nights) in members {
            planned.push(PlannedTarget {
                target_id: target.candidate.id,
                designation: target.candidate.designation.clone(),
            });
            let mut windows = query.for_target(target.candidate.id);
            windows.criteria = Some(criteria.values);
            windows.validate()?;
            let computed = blocking_windows(
                target.clone(),
                site_record.clone(),
                windows.clone(),
                criteria,
                (curves.clone(), moon.clone()),
            )
            .await?;
            let (set, limits, banded) = computed;
            let keys: Vec<_> = set
                .nights
                .iter()
                .filter(|night| nights.contains(&night.night))
                .flat_map(|night| night.windows.iter().map(|window| window.key))
                .collect();
            if keys.is_empty() {
                continue;
            }
            let banded: Vec<_> =
                banded.into_iter().filter(|band| nights.contains(&band.night)).collect();
            if !banded.is_empty() {
                bands.push(PlannedBands { target_id: target.candidate.id, nights: banded });
            }
            snapshots.push(snapshot_of(&set, limits, &windows, &keys)?);
            kept.push(target);
        }
        let snapshot_digest = calendar::plan_digest(&criteria, &snapshots)?;
        let mut moon_separations = Vec::new();
        for (snapshot, target) in snapshots.iter().zip(&kept) {
            for window in &snapshot.windows {
                let middle = window.start_utc + (window.end_utc - window.start_utc) / 2;
                if let Some(deg) = planning::moon_separation_deg(target, &site_record, middle)? {
                    moon_separations
                        .push(WindowMoonSeparation { key: window.key, moon_separation_deg: deg });
                }
            }
        }
        let (first_night, count, level) =
            (query.first_night, query.nights, criteria.values.darkness);
        let night_site = site_record.clone();
        let nights = blocking(move || {
            let mut listed = Vec::new();
            let mut night = first_night;
            for index in 0..count {
                if index > 0 {
                    night = night.next_day().ok_or_else(|| {
                        LibraryError::InvalidInput(format!(
                            "night after {night} is outside the supported calendar"
                        ))
                    })?;
                }
                let darkness = planning::night_sky(&night_site, night, level)?.darkness;
                listed.push(PlanNight { night, darkness });
            }
            Ok(listed)
        })
        .await?;
        let site = site_record.name;
        let suggested_file_name =
            format!("Plan-{}-{}-to-{}.ics", slug(&site), query.first_night, last);
        Ok(PlanCalendarReview {
            criteria,
            planned,
            snapshots,
            snapshot_digest,
            suggested_file_name,
            nights,
            moon_separations,
            bands,
        })
    }

    /// Recompute the reviewed plan export and render it as one calendar,
    /// before the save dialog opens.
    ///
    /// # Errors
    /// `Conflict` naming the first Target when the recomputed snapshots no
    /// longer have `digest`; see [`Self::review_plan_calendar_export`].
    pub async fn prepare_plan_calendar_export(
        &self,
        query: &PlanCalendarQuery,
        digest: &str,
    ) -> Result<PreparedCalendar, LibraryError> {
        let review = self.review_plan_calendar_export(query).await?;
        // The digest first: a plan cleared after review is a stale review,
        // so the dialog refreshes, not a refused export.
        if review.snapshot_digest != digest {
            // An empty recomputed batch names the library criteria, whose
            // save may be what emptied it.
            let (id, current) = review
                .snapshots
                .first()
                .map_or((LIBRARY_CRITERIA_ID, review.criteria.library_revision), |first| {
                    (first.target_id, first.target_revision)
                });
            return Err(LibraryError::Conflict { id, current, successors: Vec::new() });
        }
        if review.snapshots.is_empty() {
            return Err(LibraryError::invalid_field(
                "query",
                "query: no Planned Target has a window in these nights",
            ));
        }
        let stamp = self.now().await;
        let first = &review.snapshots[0];
        let name = format!("Observing plan from {}", first.site.name);
        let bytes = calendar::render_calendar(&name, &first.time_zone, &review.snapshots, stamp)
            .into_bytes();
        Ok(PreparedCalendar {
            window_count: review.snapshots.iter().map(|snapshot| snapshot.windows.len()).sum(),
            suggested_file_name: review.suggested_file_name,
            bytes,
        })
    }

    /// Write a prepared calendar to the path the user chose in the save
    /// dialog, atomically and synced. The library keeps no copy and never
    /// rewrites the file.
    ///
    /// # Errors
    /// See [`calendar::write_snapshot`]; a failed write leaves any existing
    /// file unchanged.
    #[allow(
        clippy::unused_self,
        reason = "the shell writes calendars only through the Library it holds"
    )]
    pub async fn write_calendar_export(
        &self,
        prepared: PreparedCalendar,
        path: PathBuf,
    ) -> Result<CalendarExportOutcome, LibraryError> {
        let window_count = u32::try_from(prepared.window_count)
            .map_err(|_| LibraryError::InvalidInput("too many calendar windows".into()))?;
        let native = NativePath::from_path(&path);
        let saved = blocking(move || calendar::write_snapshot(&path, &prepared.bytes)).await?;
        Ok(CalendarExportOutcome::saved(CalendarFile {
            path: native,
            byte_count: saved.byte_count,
            sha256: saved.sha256,
            window_count,
        }))
    }

    async fn any_enabled(&self) -> Result<bool, LibraryError> {
        Ok(!self
            .catalog()
            .reminder_subscriptions(Some(SubscriptionState::Enabled))
            .await?
            .is_empty())
    }

    /// Bring the scheduler in line with the committed subscriptions. When they
    /// cannot be read the scheduler stays as it is: a running one re-reads
    /// the enabled subscriptions on every pass.
    async fn sync_reminders(&self) {
        let mut runtime = self.planning.lock().await;
        if runtime.notifier.is_none() {
            return;
        }
        let enabled = match self.any_enabled().await {
            Ok(enabled) => enabled,
            Err(_) => runtime.scheduler.is_some(),
        };
        runtime.sync(enabled).await;
        drop(runtime);
    }

    async fn notifier(&self) -> Option<Arc<dyn Notifier>> {
        self.planning.lock().await.notifier.clone()
    }

    async fn now(&self) -> OffsetDateTime {
        self.planning.lock().await.clock.now_utc()
    }

    /// The current permission, without prompting.
    async fn permission(&self) -> PermissionState {
        match self.notifier().await {
            Some(notifier) => notifier.permission().await,
            None => NOT_ATTACHED,
        }
    }

    /// The permission an activation commits with: one that was never decided
    /// is requested first.
    async fn activation_permission(&self) -> PermissionState {
        let Some(notifier) = self.notifier().await else {
            return NOT_ATTACHED;
        };
        match notifier.permission().await {
            PermissionState::NotDetermined => notifier.request_permission().await,
            permission => permission,
        }
    }
}

/// The permission a Library without a notification adapter reports.
const NOT_ATTACHED: PermissionState =
    PermissionState::Unavailable { reason: UnavailableReason::NotifierNotAttached };

/// The default site reminders use.
fn default_site(sites: &PlanningSites) -> Result<ObservingSite, LibraryError> {
    let id = sites.default_site_id.ok_or_else(|| {
        LibraryError::InvalidInput(
            "defaultSite: no default site is set; reminders use the default site".into(),
        )
    })?;
    sites
        .sites
        .iter()
        .find(|site| site.id == id)
        .cloned()
        .ok_or_else(|| LibraryError::NotFound(format!("default site {id}")))
}

/// `NGC-7000-Backyard-2026-10-21-to-2026-10-27.ics`: letters and digits of
/// the designation and site, with the night range.
fn slug(text: &str) -> String {
    let mut slug = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_alphanumeric() {
            slug.push(character);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

fn suggested_file_name(snapshot: &CalendarSnapshot) -> String {
    format!(
        "{}-{}-{}-to-{}.ics",
        slug(&snapshot.designation),
        slug(&snapshot.site.name),
        snapshot.first_night,
        snapshot.last_night
    )
}

/// The effective criteria and the Filters strip bands a window query is
/// planned under, read in `snapshot`: the query's criteria over the
/// effective criteria of `query.project_id` alone, else over the library's;
/// the strip's bands, or all seven without a rig selection. The rig
/// selection names bands only, never a criteria Project.
async fn window_context(
    snapshot: &mut ReadSnapshot,
    query: &WindowQuery,
) -> Result<(EffectivePlanCriteria, Vec<crate::Band>), LibraryError> {
    let criteria =
        snapshot.effective_plan_criteria(query.project_id, query.criteria.as_ref()).await?;
    let bands = match query.moon_curves {
        Some(selection) => strip_bands_in(snapshot, selection).await?,
        None => {
            library_band_curves(&criteria.values.moon).into_iter().map(|(band, _)| band).collect()
        }
    };
    Ok((criteria, bands))
}

/// [`planning::compute_windows_under`] for `target`, off the async executor.
async fn blocking_windows(
    target: TargetRecord,
    site: ObservingSite,
    query: WindowQuery,
    criteria: EffectivePlanCriteria,
    (curves, moon): (
        Vec<(crate::Band, crate::MoonAvoidanceCurve)>,
        platevault_model::MoonPenaltySettings,
    ),
) -> Result<(WindowSet, Vec<NightMoonLimit>, Vec<BandNight>), LibraryError> {
    blocking(move || {
        planning::compute_windows_under(&target, &site, &query, &criteria, &curves, Some(&moon))
    })
    .await
}

/// Everything a batch export review reads, from one read transaction.
struct PlanBatch {
    criteria: EffectivePlanCriteria,
    site: ObservingSite,
    /// Each planned Target with the nights it has windows on, in id order.
    members: Vec<(TargetRecord, BTreeSet<Date>)>,
    bands: Vec<crate::Band>,
}

/// Read a batch export review's inputs in `snapshot`: the plans from
/// `query.first_night` to `last`, the batch criteria (the query's over the
/// library's), the site, the strip bands and every planned Target.
async fn plan_batch_in(
    snapshot: &mut ReadSnapshot,
    query: &PlanCalendarQuery,
    last: Date,
) -> Result<PlanBatch, LibraryError> {
    let plans = snapshot.planned_targets(query.first_night, last).await?;
    let mut nights_of: BTreeMap<Uuid, BTreeSet<Date>> = BTreeMap::new();
    for (night, targets) in &plans {
        for target in targets {
            nights_of.entry(*target).or_default().insert(*night);
        }
    }
    let criteria = snapshot.effective_plan_criteria(None, query.criteria.as_ref()).await?;
    let site = snapshot.site(query.site_id).await?;
    let bands = match query.moon_curves {
        Some(selection) => strip_bands_in(snapshot, selection).await?,
        None => {
            library_band_curves(&criteria.values.moon).into_iter().map(|(band, _)| band).collect()
        }
    };
    let mut members = Vec::with_capacity(nights_of.len());
    for (id, nights) in nights_of {
        members.push((snapshot.target(id).await?, nights));
    }
    Ok(PlanBatch { criteria, site, members, bands })
}

/// The calendar snapshot of `keys` in `set`: those windows in time order,
/// each once, with the Moon limits of their nights and `set`'s basis.
///
/// # Errors
/// `WindowConflict` naming the key, the site and the Target's revision when a
/// key is not in `set`; `InvalidInput` when the night range leaves the
/// calendar.
fn snapshot_of(
    set: &WindowSet,
    limits: Vec<NightMoonLimit>,
    query: &WindowQuery,
    keys: &[WindowKey],
) -> Result<CalendarSnapshot, LibraryError> {
    let basis = &set.basis;
    let mut windows: Vec<ObservingWindow> = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(window) = set.windows().find(|window| window.key == *key) else {
            return Err(LibraryError::WindowConflict {
                key: *key,
                site: basis.site.name.clone(),
                current: basis.target_revision,
            });
        };
        if !windows.iter().any(|selected| selected.key == *key) {
            windows.push(window.clone());
        }
    }
    windows.sort_by_key(|window| (window.start_utc, window.key));
    let first_night = query.first_night;
    let last_night =
        first_night.checked_add(time::Duration::days(i64::from(query.nights) - 1)).ok_or_else(
            || LibraryError::InvalidInput(format!("nights after {first_night} are out of range")),
        )?;
    let moon_limits = limits
        .into_iter()
        .filter(|limit| windows.iter().any(|window| window.night == limit.night))
        .collect();
    Ok(CalendarSnapshot {
        target_id: basis.target_id,
        target_revision: basis.target_revision,
        designation: basis.designation.clone(),
        site: basis.site.clone(),
        time_zone: basis.time_zone.clone(),
        first_night,
        last_night,
        criteria: basis.criteria,
        windows,
        moon_limits,
    })
}
