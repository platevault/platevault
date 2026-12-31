// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------
/// PLAN-AC-01: windows at Backyard and then the second site name their site,
/// differ, and change no session, capture site, Target, planning row or
/// Activity operation.
#[tokio::test]
async fn windows_at_either_site_are_read_only_and_name_their_site() {
    let worked = Worked::new().await;
    let (backyard, athens) = worked.sites().await;
    let state = worked.library_state().await;
    let rows = worked.planning_rows().await;
    let operations = worked.operations().await;

    let at_backyard =
        worked.library.compute_windows(&worked.query(&backyard, 7, criteria())).await.unwrap();
    let at_athens =
        worked.library.compute_windows(&worked.query(&athens, 7, criteria())).await.unwrap();
    for (set, site, zone) in
        [(&at_backyard, &backyard, "Europe/Amsterdam"), (&at_athens, &athens, "Europe/Athens")]
    {
        assert_eq!(set.basis.site, site.basis());
        assert_eq!(
            (set.basis.time_zone.as_str(), set.basis.target_id),
            (zone, worked.target.candidate.id)
        );
        assert_eq!(set.nights.len(), 7);
        assert!(set.windows().count() > 0);
        assert!(set.windows().all(|w| w.site_name == site.name && w.time_zone == zone));
    }
    let starts = |set: &WindowSet| set.windows().map(|w| w.start_utc).collect::<Vec<_>>();
    assert_ne!(starts(&at_backyard), starts(&at_athens));

    assert_eq!(worked.library_state().await, state);
    assert_eq!(worked.planning_rows().await, rows);
    assert_eq!(worked.operations().await, operations);
    worked.assert_originals();
}

/// R3: a zone outside the bundled database is refused before the catalog
/// write.
#[tokio::test]
async fn an_unknown_time_zone_stores_no_site() {
    let worked = Worked::new().await;
    let mars = SiteInput { time_zone: "Mars/Olympus".into(), ..backyard_input() };
    let error = worked.library.save_site(None, None, &mars).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("timeZone"), "{error}");
    assert_eq!(
        worked.library.catalog().list_sites().await.unwrap().sites,
        [] as [platevault_core::ObservingSite; 0]
    );
    assert!(worked.planning_rows().await.values().all(|count| *count == 0));
    worked.assert_originals();
}

/// PLAN-AC-04, PLAN-AC-06: reminders need a default site and explicit
/// criteria and lead time; a review names every value and writes nothing.
#[tokio::test]
async fn reminder_review_and_activation_need_a_default_site_and_explicit_values() {
    let worked = Worked::new().await;
    let library = &worked.library;
    library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
    let (backyard, _athens) = worked.sites().await;
    // The first saved site is the default; clear it to test the missing default.
    let current = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(None, current).await.unwrap();
    let rows = worked.planning_rows().await;

    let error = library.review_reminders(&worked.reminder(60)).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("defaultSite"), "{error}");
    let request = EnableReminders {
        reminder: worked.reminder(60),
        site_id: backyard.id,
        site_revision: backyard.revision,
        settings_revision: 0,
        library_revision: 1,
        override_revision: None,
        expected_revision: None,
    };
    let error = library.enable_reminders(&request).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("defaultSite"), "{error}");
    assert_eq!(worked.planning_rows().await, rows, "no default site stores nothing");

    let settings = worked.default_site(&backyard).await;
    let rows = worked.planning_rows().await;
    let target = worked.target.candidate.id;
    for missing in ["leadMinutes", "criteria"] {
        let mut reminder = serde_json::json!({
            "targetId": target, "criteria": criteria(), "leadMinutes": 60
        });
        reminder.as_object_mut().unwrap().remove(missing);
        let enable = serde_json::json!({
            "reminder": reminder, "siteId": backyard.id, "siteRevision": backyard.revision,
            "settingsRevision": settings.revision
        });
        assert!(serde_json::from_value::<EnableReminders>(enable).is_err(), "{missing}");
        assert!(serde_json::from_value::<ReminderInput>(reminder).is_err(), "{missing}");
    }
    assert_eq!(worked.planning_rows().await, rows, "an incomplete request stores nothing");

    let review = library.review_reminders(&worked.reminder(60)).await.unwrap();
    assert_eq!((review.target_id, review.designation.as_str()), (target, "NGC 7000"));
    assert_eq!(review.site, backyard.basis());
    assert_eq!(
        (review.time_zone.as_str(), review.settings_revision),
        ("Europe/Amsterdam", settings.revision)
    );
    let library_criteria = library.catalog().library_plan_criteria().await.unwrap();
    let expected = platevault_core::EffectivePlanCriteria::library(&library_criteria)
        .with_request(&criteria());
    assert_eq!(
        (review.criteria, review.lead_minutes),
        (platevault_core::ReminderCriteria::MoonCurves { criteria: expected }, 60)
    );
    assert_eq!(review.permission, PermissionState::Granted);
    assert_eq!(review.app_closed_delivery, AppClosedDelivery::UNAVAILABLE);
    assert_eq!(review.subscription_revision, None);
    assert_ne!(review.upcoming, [] as [platevault_core::UpcomingReminder; 0]);
    assert!(review.upcoming.iter().all(|reminder| reminder.site_id == backyard.id
        && reminder.site_name == "Backyard"
        && reminder.lead_minutes == 60
        && reminder.start_utc > NOW));
    assert!(review.upcoming.windows(2).all(|pair| pair[0].due_at <= pair[1].due_at));
    assert_eq!(worked.planning_rows().await, rows, "a review writes nothing");
    worked.assert_originals();
}

/// PLAN-AC-05, R17: the scheduler exists only while a subscription is enabled
/// and a notifier is attached; enabling starts no scan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_scheduler_runs_only_while_a_subscription_is_enabled() {
    let worked = Worked::new().await;
    let notifier = Recording::granted();
    worked.library.attach_notifier(notifier.clone(), Arc::new(Fixed)).await.unwrap();
    let (backyard, athens) = worked.sites().await;
    worked.default_site(&backyard).await;
    let operations = worked.operations().await;
    let status = worked.status().await;
    assert!(!status.scheduler_running);
    assert_eq!(status.app_closed_delivery, AppClosedDelivery::UNAVAILABLE);
    assert!(status.subscriptions.is_empty() && status.upcoming.is_empty());

    let enabled = worked.enable(&backyard, None).await;
    assert_eq!(
        (enabled.state, enabled.site_id, enabled.lead_minutes),
        (SubscriptionState::Enabled, backyard.id, 60)
    );
    let status = worked.status().await;
    assert!(status.scheduler_running);
    assert_eq!(status.permission, PermissionState::Granted);
    assert_eq!(status.subscriptions, std::slice::from_ref(&enabled));
    assert_ne!(status.upcoming, [] as [platevault_core::UpcomingReminder; 0]);
    // PLAN-AC-02: every upcoming reminder is at Backyard, none at the second site.
    assert!(status.upcoming.iter().all(|r| r.site_id == backyard.id && r.site_id != athens.id));
    assert!(status.upcoming.windows(2).all(|pair| pair[0].due_at <= pair[1].due_at));
    assert_eq!(status.deliveries, [] as [platevault_core::ReminderDelivery; 0]);
    assert_eq!(worked.operations().await, operations, "enabling starts no scan");

    let disabled = worked
        .library
        .disable_reminders(worked.target.candidate.id, enabled.revision)
        .await
        .unwrap();
    assert_eq!(disabled.state, SubscriptionState::Disabled);
    let status = worked.status().await;
    assert!(!status.scheduler_running);
    assert_eq!(status.upcoming, [] as [platevault_core::UpcomingReminder; 0]);

    // A reopened catalog without an enabled subscription starts no scheduler;
    // one with an enabled subscription starts it when the notifier attaches.
    let reopen = |worked: &Worked| {
        let database = worked.database.clone();
        async move {
            let library = Library::open(&database, None).await.unwrap();
            library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
            library
        }
    };
    let reopened = reopen(&worked).await;
    assert!(!reopened.reminder_status(0, 0).await.unwrap().scheduler_running);
    drop(reopened);
    let again = worked.enable(&backyard, Some(disabled.revision)).await;
    assert_eq!(again.state, SubscriptionState::Enabled);
    let reopened = reopen(&worked).await;
    assert!(reopened.reminder_status(0, 0).await.unwrap().scheduler_running);
    assert!(notifier.submissions.lock().is_empty(), "nothing was due at {NOW}");
    assert_eq!(worked.operations().await, operations);
    worked.assert_originals();
}

/// R18, PLAN-FR-07: an undetermined permission is requested first; a denial
/// commits a visible blocked subscription and starts no scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activation_requests_an_undetermined_permission_and_commits_a_denial_as_blocked() {
    let worked = Worked::new().await;
    let (backyard, _athens) = worked.sites().await;
    worked.default_site(&backyard).await;

    let asking = Recording::new(PermissionState::NotDetermined, PermissionState::Denied);
    worked.library.attach_notifier(asking.clone(), Arc::new(Fixed)).await.unwrap();
    let blocked = worked.enable(&backyard, None).await;
    assert_eq!(asking.requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        (blocked.state, blocked.block_reason),
        (SubscriptionState::Blocked, Some(BlockReason::PermissionDenied))
    );
    assert_eq!(blocked.actions, [RecoveryAction::Settings, RecoveryAction::Retry]);
    let status = worked.status().await;
    assert!(!status.scheduler_running);
    assert_eq!(status.permission, PermissionState::Denied);
    assert_eq!(status.subscriptions, std::slice::from_ref(&blocked));

    // Retry repeats activation with the shown values once the user allowed it.
    let allowed = Recording::new(PermissionState::NotDetermined, PermissionState::Granted);
    worked.library.attach_notifier(allowed.clone(), Arc::new(Fixed)).await.unwrap();
    let enabled = worked.enable(&backyard, Some(blocked.revision)).await;
    assert_eq!((enabled.state, enabled.block_reason), (SubscriptionState::Enabled, None));
    assert!(worked.status().await.scheduler_running);
    worked.assert_originals();
}

/// R17, PLAN-FR-07: notifications turned off in System Settings while a
/// reminder is enabled block the only subscription when its window comes due,
/// and the scheduler then ends rather than polling with nothing enabled.
/// Retry once allowed runs a scheduler again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_scheduler_ends_when_a_denial_blocks_the_only_subscription() {
    let worked = Worked::new().await;
    let (backyard, _athens) = worked.sites().await;
    worked.default_site(&backyard).await;
    let revoking = Revoking::new();
    worked.library.attach_notifier(revoking.clone(), Arc::new(Fixed)).await.unwrap();

    // A 1440-minute lead makes the next Backyard window due at NOW.
    let enabled = worked.enable_with_lead(&backyard, 1440, None).await;
    assert_eq!(enabled.state, SubscriptionState::Enabled);
    eventually("the scheduler to end", || async { !worked.status().await.scheduler_running }).await;
    let status = worked.status().await;
    let [blocked] = status.subscriptions.as_slice() else {
        panic!("one subscription: {:?}", status.subscriptions);
    };
    assert_eq!(
        (blocked.state, blocked.block_reason),
        (SubscriptionState::Blocked, Some(BlockReason::PermissionDenied))
    );
    assert_eq!(blocked.revision, enabled.revision + 1);
    assert!(status.upcoming.is_empty() && status.deliveries.is_empty(), "{status:?}");
    assert!(revoking.submissions.lock().is_empty());

    revoking.allow();
    let again = worked.enable_with_lead(&backyard, 1440, Some(blocked.revision)).await;
    assert_eq!(again.state, SubscriptionState::Enabled);
    assert!(worked.status().await.scheduler_running);
    eventually("the due window's submission", || async { !revoking.submissions.lock().is_empty() })
        .await;
    worked.assert_originals();
}

/// R12, R10, R11: a default-site change needs reconfirmation and stops
/// scheduling; the Planned mark changes no Target revision and enables nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_default_site_change_needs_reconfirmation_and_planned_enables_nothing() {
    let worked = Worked::new().await;
    worked.library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
    let (backyard, athens) = worked.sites().await;
    let settings = worked.default_site(&backyard).await;
    let enabled = worked.enable(&backyard, None).await;
    assert!(worked.status().await.scheduler_running);

    let moved = worked.library.set_default_site(Some(athens.id), settings.revision).await.unwrap();
    assert_eq!(moved.settings.default_site_id, Some(athens.id));
    assert_eq!(moved.needs_reconfirmation, [worked.target.candidate.id]);
    let status = worked.status().await;
    assert!(!status.scheduler_running, "a subscription needing reconfirmation schedules nothing");
    assert_eq!(status.upcoming, [] as [platevault_core::UpcomingReminder; 0]);
    assert_eq!(status.subscriptions[0].state, SubscriptionState::NeedsReconfirmation);
    assert_eq!(status.subscriptions[0].revision, enabled.revision + 1);

    let id = worked.target.candidate.id;
    let plan = worked.library.catalog().set_planned(id, true, 0).await.unwrap();
    assert_eq!((plan.targets.clone(), plan.revision), (vec![id], 1));
    let target = worked.library.catalog().target(id).await.unwrap();
    assert_eq!(target.decision_revision, worked.target.decision_revision);
    let plan = worked.library.catalog().plan().await.unwrap();
    assert_eq!((plan.targets, plan.revision), (vec![id], 1));
    let sites = worked.library.catalog().list_sites().await.unwrap();
    assert_eq!(sites.default_site_id, Some(athens.id));
    assert_eq!(sites.sites.len(), 2);
    let subscription = worked.library.catalog().reminder_subscription(id).await.unwrap().unwrap();
    assert_eq!(subscription.state, SubscriptionState::NeedsReconfirmation);
    assert!(!worked.status().await.scheduler_running, "Planned enables nothing");
    worked.assert_originals();
}

/// PLAN-AC-03: export writes exactly the reviewed windows; a site edit makes
/// the reviewed digest stale; the written file never changes afterwards.
#[tokio::test]
async fn calendar_export_writes_exactly_the_reviewed_snapshot() {
    let worked = Worked::new().await;
    let library = &worked.library;
    library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
    let (backyard, _athens) = worked.sites().await;
    let query = worked.query(&backyard, 7, criteria());
    let set = library.compute_windows(&query).await.unwrap();
    let all: Vec<ObservingWindow> = set.windows().cloned().collect();
    assert!(all.len() >= 3, "{}", all.len());
    let chosen = [all[2].clone(), all[0].clone()];
    let selection = ExportSelection {
        query: query.clone(),
        window_keys: chosen.iter().map(|w| w.key).collect(),
    };
    let rows = worked.planning_rows().await;

    let review = library.review_calendar_export(&selection).await.unwrap();
    let snapshot = &review.snapshot;
    assert_eq!(
        snapshot.windows,
        [all[0].clone(), all[2].clone()],
        "selected windows in time order"
    );
    assert_eq!(
        (snapshot.target_id, snapshot.target_revision),
        (worked.target.candidate.id, worked.target.decision_revision)
    );
    assert_eq!(
        (snapshot.site.clone(), snapshot.time_zone.as_str()),
        (backyard.basis(), "Europe/Amsterdam")
    );
    assert_eq!(
        (snapshot.first_night, snapshot.last_night),
        (date!(2026 - 10 - 21), date!(2026 - 10 - 27))
    );
    assert_eq!(snapshot.criteria.values, criteria());
    assert_eq!(review.snapshot_digest, calendar::snapshot_digest(snapshot).unwrap());
    assert_eq!(review.suggested_file_name, "NGC-7000-Backyard-2026-10-21-to-2026-10-27.ics");
    assert_eq!(worked.planning_rows().await, rows, "a review writes nothing");

    let path = worked.temp.path().join("ngc-7000.ics");
    let prepared =
        library.prepare_calendar_export(&selection, &review.snapshot_digest).await.unwrap();
    let outcome = library.write_calendar_export(prepared, path.clone()).await.unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let file = outcome.file.clone().unwrap();
    assert!(outcome.saved);
    assert_eq!(file.path, NativePath::from_path(&path));
    assert_eq!((file.window_count, file.byte_count), (2, bytes.len() as u64));
    assert_eq!(file.sha256, sha256(&bytes));
    let text = String::from_utf8(bytes).unwrap().replace("\r\n ", "");
    assert_eq!(text.matches("BEGIN:VEVENT").count(), 2);
    let uids: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("UID:")).collect();
    let expected: Vec<String> = [&all[0], &all[2]]
        .iter()
        .map(|window| {
            let start = window.key.start_utc();
            format!(
                "{}-{}-{:04}{:02}{:02}T{:02}{:02}Z@platevault",
                window.key.target_id(),
                window.key.site_id(),
                start.year(),
                u8::from(start.month()),
                start.day(),
                start.hour(),
                start.minute()
            )
        })
        .collect();
    assert_eq!(uids, expected, "exactly the selected windows, in time order");
    assert!(text.contains("LOCATION:Backyard") && text.contains("X-WR-TIMEZONE:Europe/Amsterdam"));
    let written = sha256(&std::fs::read(&path).unwrap());

    // Editing the site makes the reviewed digest stale.
    let moved = SiteInput { latitude_deg: 52.5, ..backyard_input() };
    let edited =
        library.save_site(Some(backyard.id), Some(backyard.revision), &moved).await.unwrap();
    assert_eq!(edited.site.revision, backyard.revision + 1);
    let error =
        library.prepare_calendar_export(&selection, &review.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");

    // New criteria give another snapshot; the written file stays as it was.
    let wider = PlanCriteriaValues { min_altitude_deg: 20.0, ..criteria() };
    let recomputed = library.compute_windows(&worked.query(&edited.site, 7, wider)).await.unwrap();
    let first = recomputed.windows().next().unwrap().key;
    let other =
        ExportSelection { query: worked.query(&edited.site, 7, wider), window_keys: vec![first] };
    let other_review = library.review_calendar_export(&other).await.unwrap();
    assert_ne!(other_review.snapshot_digest, review.snapshot_digest);
    assert_eq!(sha256(&std::fs::read(&path).unwrap()), written);
    worked.assert_originals();
}

/// PLAN-FR-04, J29 S9: the Planned view's export holds every window of every
/// Planned Target across its nights in one `.ics`, in time order, and no
/// window of a Target that is not Planned.
#[tokio::test]
async fn a_plan_calendar_export_holds_every_planned_targets_windows_in_one_file() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let m31 = library.catalog().save_target(&galaxy("M 31", 10.68, 41.27), None).await.unwrap();
    let m33 = library.catalog().save_target(&galaxy("M 33", 23.46, 30.66), None).await.unwrap();
    let query = PlanCalendarQuery {
        site_id: backyard.id,
        first_night: date!(2026 - 10 - 21),
        nights: 2,
        criteria: Some(criteria()),
        moon_curves: None,
    };
    let planned = [worked.target.candidate.id, m31.candidate.id];
    let mut expected = Vec::new();
    for id in planned {
        let windows: Vec<ObservingWindow> = library
            .compute_windows(&query.for_target(id))
            .await
            .unwrap()
            .windows()
            .cloned()
            .collect();
        assert!(!windows.is_empty(), "a window for {id}");
        expected.extend(windows);
    }
    assert!(
        library
            .compute_windows(&query.for_target(m33.candidate.id))
            .await
            .unwrap()
            .windows()
            .next()
            .is_some(),
        "M 33 has windows but is not Planned"
    );
    expected.sort_by_key(|window| (window.start_utc, window.key));
    let nights: std::collections::BTreeSet<_> = expected.iter().map(|w| w.night).collect();
    assert_eq!(nights.len(), 2, "windows on both nights");

    // Nothing Planned: nothing to review and nothing to export.
    let empty = library.review_plan_calendar_export(&query).await.unwrap();
    assert_eq!(empty.snapshots, [] as [CalendarSnapshot; 0]);
    let error =
        library.prepare_plan_calendar_export(&query, &empty.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");

    // Both Targets in the plan, which holds them on every night.
    for (revision, id) in planned.iter().enumerate() {
        let expected = u64::try_from(revision).unwrap();
        library.catalog().set_planned(*id, true, expected).await.unwrap();
    }
    let rows = worked.planning_rows().await;
    let review = library.review_plan_calendar_export(&query).await.unwrap();
    let mut reviewed: Vec<Uuid> = review.snapshots.iter().map(|s| s.target_id).collect();
    let mut want_ids = planned.to_vec();
    reviewed.sort();
    want_ids.sort();
    assert_eq!(reviewed, want_ids, "every Planned Target, and only those");
    let mut listed: Vec<Uuid> = review.planned.iter().map(|p| p.target_id).collect();
    listed.sort();
    assert_eq!(listed, want_ids);
    assert_eq!(review.suggested_file_name, "Plan-Backyard-2026-10-21-to-2026-10-22.ics");
    assert_nights_and_moon(&review, &nights);
    assert_eq!(worked.planning_rows().await, rows, "a review writes nothing");

    let path = worked.temp.path().join("plan.ics");
    let prepared =
        library.prepare_plan_calendar_export(&query, &review.snapshot_digest).await.unwrap();
    assert_eq!(prepared.suggested_file_name(), review.suggested_file_name);
    let outcome = library.write_calendar_export(prepared, path.clone()).await.unwrap();
    let file = outcome.file.unwrap();
    assert_eq!(file.window_count as usize, expected.len());
    let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap().replace("\r\n ", "");
    assert_eq!(text.matches("BEGIN:VCALENDAR").count(), 1, "one calendar");
    let starts: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("DTSTART:")).collect();
    let want: Vec<String> = expected.iter().map(|w| ics_utc(w.start_utc)).collect();
    assert_eq!(starts, want, "every window of both Planned Targets, in time order");
    assert!(text.contains("SUMMARY:NGC 7000 observing window"));
    assert!(text.contains("SUMMARY:M 31 observing window"));
    assert!(!text.contains("M 33"), "no window of a Target that is not Planned");
    assert!(text.contains("X-WR-CALNAME:Observing plan from Backyard"));

    // A changed plan makes the reviewed digest stale.
    library.catalog().set_planned(m31.candidate.id, false, 2).await.unwrap();
    let error =
        library.prepare_plan_calendar_export(&query, &review.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    worked.assert_originals();
}

/// A review whose nights' plans are all cleared before export is stale, not
/// an empty export: prepare answers `conflict` so the dialog refreshes.
#[tokio::test]
async fn clearing_every_reviewed_plan_is_a_conflict_not_an_empty_export() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let m31 = library.catalog().save_target(&galaxy("M 31", 10.68, 41.27), None).await.unwrap();
    let first = date!(2026 - 10 - 23);
    let query = PlanCalendarQuery {
        site_id: backyard.id,
        first_night: first,
        nights: 2,
        criteria: Some(criteria()),
        moon_curves: None,
    };
    let target = worked.target.candidate.id;
    library.catalog().set_planned(m31.candidate.id, true, 0).await.unwrap();
    library.catalog().set_planned(target, true, 1).await.unwrap();
    let review = library.review_plan_calendar_export(&query).await.unwrap();
    assert!(!review.snapshots.is_empty(), "the review has windows");

    library.catalog().set_planned(m31.candidate.id, false, 2).await.unwrap();
    library.catalog().set_planned(target, false, 3).await.unwrap();
    let error =
        library.prepare_plan_calendar_export(&query, &review.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    // An emptied batch names the library criteria and their revision.
    assert!(
        matches!(error, LibraryError::Conflict { id, current, .. }
            if id == persistence_library::LIBRARY_CRITERIA_ID && current == review.criteria.library_revision),
        "{error:?}"
    );

    // Re-reviewed, the empty plans' own digest is still refused as empty.
    let empty = library.review_plan_calendar_export(&query).await.unwrap();
    assert_eq!(empty.snapshots, [] as [CalendarSnapshot; 0]);
    let error =
        library.prepare_plan_calendar_export(&query, &empty.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    worked.assert_originals();
}

/// contracts/planning.md: a selected key absent from the recomputed set, as
/// after a site edit shifted a window, is a Conflict naming that key and the
/// site with the Target's current revision, at review and at export.
#[tokio::test]
async fn a_selected_key_absent_from_the_recomputed_set_is_a_conflict_naming_it() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let query = worked.query(&backyard, 7, criteria());
    let set = library.compute_windows(&query).await.unwrap();
    let present = set.windows().next().unwrap().clone();
    let reviewed = ExportSelection { query: query.clone(), window_keys: vec![present.key] };
    let digest = library.review_calendar_export(&reviewed).await.unwrap().snapshot_digest;
    let rows = worked.planning_rows().await;

    let absent = WindowKey::new(
        worked.target.candidate.id,
        backyard.id,
        present.start_utc + time::Duration::minutes(1),
    )
    .unwrap();
    let stale = ExportSelection { query, window_keys: vec![present.key, absent] };
    let refused = library.review_calendar_export(&stale).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::WindowConflict { site, .. } if site.contains("Backyard")),
        "{refused}"
    );
    let review = refused.response(None, None);
    assert_eq!(review.code.as_str(), "conflict", "{refused}");
    assert_eq!(
        (review.identity, review.current_revision, review.window.as_deref().copied()),
        (Some(worked.target.candidate.id), Some(worked.target.decision_revision), Some(absent))
    );
    let export = library.prepare_calendar_export(&stale, &digest).await.unwrap_err();
    assert_eq!(export.to_string(), refused.to_string());
    assert_eq!(worked.planning_rows().await, rows, "nothing written");
}

/// PLAN-FR-11: the night sky at a saved site names that site and level and
/// writes nothing; an unknown site is `not_found`.
#[tokio::test]
async fn the_night_sky_at_a_saved_site_is_read_only() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let rows = worked.planning_rows().await;
    let state = worked.library_state().await;
    let sky = library
        .night_sky(backyard.id, date!(2026 - 10 - 21), Darkness::Astronomical)
        .await
        .unwrap();
    assert_eq!((sky.site.id, sky.site.name.as_str()), (backyard.id, "Backyard"));
    assert_eq!((sky.night, sky.level), (date!(2026 - 10 - 21), Darkness::Astronomical));
    assert!(sky.darkness.is_some() && (0.0..=1.0).contains(&sky.moon.illumination), "{sky:?}");
    let unknown = library
        .night_sky(Uuid::new_v4(), date!(2026 - 10 - 21), Darkness::Astronomical)
        .await
        .unwrap_err();
    assert_eq!(kind(&unknown), "not_found", "{unknown}");
    assert_eq!(worked.planning_rows().await, rows, "the night sky writes nothing");
    assert_eq!(worked.library_state().await, state);
    worked.assert_originals();
}

/// A rig selection names bands only: criteria come from `projectId`, or the
/// library's. Windows and the plan export used to infer the criteria Project
/// from `moonCurves`, so Targets and Windows disagreed for one input.
#[tokio::test]
async fn criteria_come_from_the_project_id_and_never_from_the_rig_selection() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let project = overriding_project(&worked, 50.0).await;
    let mut query = worked.query(&backyard, 2, criteria());
    query.criteria = None;
    query.moon_curves = Some(RigSelection::Project { project_id: project });

    let by_rig = library.compute_windows(&query).await.unwrap();
    assert_eq!(by_rig.basis.criteria.values.min_altitude_deg, 30.0, "the library's");
    assert_eq!(by_rig.basis.criteria.project_id, None);
    query.project_id = Some(project);
    let by_project = library.compute_windows(&query).await.unwrap();
    assert_eq!(by_project.basis.criteria.values.min_altitude_deg, 50.0, "the Project's");
    assert_eq!(by_project.basis.criteria.project_id, Some(project));

    // The batch header and every snapshot name the same criteria.
    let first = date!(2026 - 10 - 21);
    let plan = PlanCalendarQuery {
        site_id: backyard.id,
        first_night: first,
        nights: 2,
        criteria: None,
        moon_curves: Some(RigSelection::Project { project_id: project }),
    };
    library.catalog().set_planned(worked.target.candidate.id, true, 0).await.unwrap();
    let review = library.review_plan_calendar_export(&plan).await.unwrap();
    assert!(!review.snapshots.is_empty(), "a window at the library's minimum altitude");
    assert_eq!(review.criteria.values.min_altitude_deg, 30.0);
    for snapshot in &review.snapshots {
        assert_eq!(snapshot.criteria, review.criteria, "header and snapshots agree");
    }
}

/// The export digest covers `{criteria, snapshots}`: a Target with no window
/// added to a night's plan after review leaves the review valid.
#[tokio::test]
async fn a_planned_target_without_windows_does_not_stale_the_export_review() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let south = library.catalog().save_target(&galaxy("Octans", 90.0, -85.0), None).await.unwrap();
    let first = date!(2026 - 10 - 21);
    let query = PlanCalendarQuery {
        site_id: backyard.id,
        first_night: first,
        nights: 2,
        criteria: Some(criteria()),
        moon_curves: None,
    };
    let target = worked.target.candidate.id;
    library.catalog().set_planned(target, true, 0).await.unwrap();
    let review = library.review_plan_calendar_export(&query).await.unwrap();
    assert_eq!(review.snapshots.len(), 1);
    assert_eq!(review.planned.len(), 1);

    library.catalog().set_planned(south.candidate.id, true, 1).await.unwrap();
    let after = library.review_plan_calendar_export(&query).await.unwrap();
    assert_eq!(after.snapshots.len(), 1, "the circumpolar-south Target has no window");
    assert_eq!(after.planned.len(), 2);
    let prepared = library.prepare_plan_calendar_export(&query, &review.snapshot_digest).await;
    assert!(prepared.is_ok(), "{:?}", prepared.err());

    // The criteria are part of the digest: a library save makes it stale.
    let saved = library.catalog().library_plan_criteria().await.unwrap();
    let changed = PlanCriteriaValues { min_duration_minutes: 90, ..saved.criteria };
    library.catalog().save_library_plan_criteria(saved.revision, &changed).await.unwrap();
    let query = PlanCalendarQuery { criteria: None, ..query };
    let error =
        library.prepare_plan_calendar_export(&query, &review.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    worked.assert_originals();
}

/// A batch review is one criteria revision. The review is parked at its read
/// of the second Target (id order) and a library save commits then: the
/// header and every snapshot still carry the revision the batch started on,
/// and exporting that review is refused as stale.
#[tokio::test]
async fn a_library_save_during_a_batch_review_leaves_the_batch_at_one_revision() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let m31 = library.catalog().save_target(&galaxy("M 31", 10.68, 41.27), None).await.unwrap();
    let night = date!(2026 - 10 - 21);
    let query = PlanCalendarQuery {
        site_id: backyard.id,
        first_night: night,
        nights: 1,
        criteria: None,
        moon_curves: None,
    };
    let mut planned = [worked.target.candidate.id, m31.candidate.id];
    for (expected, id) in planned.iter().enumerate() {
        let expected = u64::try_from(expected).unwrap();
        library.catalog().set_planned(*id, true, expected).await.unwrap();
    }
    planned.sort();
    let before = library.catalog().library_plan_criteria().await.unwrap();
    let (parked, resume) =
        persistence_library::Catalog::pause_next_target_read_for_test(planned[1]);
    let saving = async {
        parked.await.unwrap();
        let changed = PlanCriteriaValues {
            min_duration_minutes: before.criteria.min_duration_minutes + 1,
            ..before.criteria
        };
        library.catalog().save_library_plan_criteria(before.revision, &changed).await.unwrap();
        resume.send(()).unwrap();
    };
    let (review, ()) = tokio::join!(library.review_plan_calendar_export(&query), saving);
    let review = review.unwrap();
    assert_eq!(review.snapshots.len(), 2, "both Targets have windows");
    assert_eq!(review.criteria.library_revision, before.revision);
    for snapshot in &review.snapshots {
        assert_eq!(snapshot.criteria, review.criteria, "{}", snapshot.designation);
    }
    let error =
        library.prepare_plan_calendar_export(&query, &review.snapshot_digest).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    worked.assert_originals();
}

/// The batch digest is SHA-256 over the canonical JSON of the object
/// `{criteria, snapshots}` (keys in byte order at every depth), computed here
/// independently of the library; never the tuple or array form.
#[tokio::test]
async fn the_batch_digest_hashes_the_canonical_criteria_and_snapshots_object() {
    let worked = Worked::new().await;
    let review = one_target_plan_review(&worked).await;
    let object = serde_json::json!({ "criteria": review.criteria, "snapshots": review.snapshots });
    let canonical = calendar::canonical_json(&object).unwrap();
    assert!(canonical.starts_with(b"{\"criteria\":{\"libraryRevision\":"), "sorted keys");
    assert_eq!(review.snapshot_digest, sha256(&canonical));
    let tuple = serde_json::to_vec(&(&review.criteria, &review.snapshots)).unwrap();
    assert_ne!(review.snapshot_digest, sha256(&tuple), "not the array form");
    // The same values as JSON text with every key order reversed: decoded,
    // they give the same digest.
    let shuffled = reversed_text(&object);
    assert_ne!(shuffled.as_bytes(), canonical.as_slice(), "the reversal changed the order");
    let input: DigestInput = serde_json::from_str(&shuffled).unwrap();
    assert_eq!(
        calendar::plan_digest(&input.criteria, &input.snapshots).unwrap(),
        review.snapshot_digest
    );
    // An empty batch still binds its criteria.
    let empty = calendar::plan_digest(&review.criteria, &[]).unwrap();
    let empty_object = serde_json::json!({ "criteria": review.criteria, "snapshots": [] });
    assert_eq!(empty, sha256(&calendar::canonical_json(&empty_object).unwrap()));
    worked.assert_originals();
}

/// Every field of the batch digest input moves the digest: each leaf of
/// `{criteria, snapshots}` is changed to another value of its type that still
/// decodes, and the digest of the decoded input differs.
#[tokio::test]
async fn every_field_of_the_batch_digest_input_changes_the_digest() {
    let worked = Worked::new().await;
    let review = one_target_plan_review(&worked).await;
    let object = serde_json::json!({ "criteria": review.criteria, "snapshots": review.snapshots });
    let mut paths = Vec::new();
    leaves(&object, "", &mut paths);
    assert!(paths.len() > 40, "{} leaves", paths.len());
    let mut uncovered = Vec::new();
    for path in &paths {
        let leaf = object.pointer(path).unwrap();
        let mut covered = false;
        for candidate in mutations(leaf) {
            let mut changed = object.clone();
            *changed.pointer_mut(path).unwrap() = candidate;
            let decoded =
                serde_json::from_value::<EffectivePlanCriteria>(changed["criteria"].clone())
                    .and_then(|c| {
                        serde_json::from_value::<Vec<CalendarSnapshot>>(
                            changed["snapshots"].clone(),
                        )
                        .map(|s| (c, s))
                    });
            let Ok((criteria, snapshots)) = decoded else { continue };
            // A change the types normalise away (for example 30 and 30.0) is not a change.
            if serde_json::to_value(criteria).unwrap() == object["criteria"]
                && serde_json::to_value(&snapshots).unwrap() == object["snapshots"]
            {
                continue;
            }
            let digest = calendar::plan_digest(&criteria, &snapshots).unwrap();
            assert_ne!(digest, review.snapshot_digest, "{path}");
            covered = true;
            break;
        }
        if !covered {
            uncovered.push(path.clone());
        }
    }
    assert_eq!(uncovered, [] as [String; 0], "leaves no valid change reached");
    worked.assert_originals();
}

/// A criteria save during the OS permission prompt moves a reviewed
/// revision: the activation is a Conflict and stores no subscription.
#[tokio::test]
async fn a_criteria_save_during_the_permission_prompt_refuses_the_activation() {
    for project in [false, true] {
        let worked = Worked::new().await;
        let library = &worked.library;
        let (backyard, _athens) = worked.sites().await;
        let settings = worked.default_site(&backyard).await;
        let project_id = if project { Some(overriding_project(&worked, 50.0).await) } else { None };
        let saves = project_id.map_or(SavesDuringPrompt::Library, SavesDuringPrompt::Override);
        let catalog = library.catalog_shared();
        library
            .attach_notifier(Arc::new(Prompting { catalog, saves }), Arc::new(Fixed))
            .await
            .unwrap();
        let reviewed = library.catalog().effective_plan_criteria(project_id, None).await.unwrap();
        let mut reminder = worked.reminder(60);
        reminder.project_id = project_id;
        let rows = worked.planning_rows().await;
        let error = library
            .enable_reminders(&EnableReminders {
                reminder,
                site_id: backyard.id,
                site_revision: backyard.revision,
                settings_revision: settings.revision,
                library_revision: reviewed.library_revision,
                override_revision: reviewed.override_revision,
                expected_revision: None,
            })
            .await
            .unwrap_err();
        let expected_id = project_id.unwrap_or(persistence_library::LIBRARY_CRITERIA_ID);
        assert!(
            matches!(&error, LibraryError::Conflict { id, .. } if *id == expected_id),
            "project={project}: {error:?}"
        );
        assert_eq!(worked.planning_rows().await, rows, "project={project}: nothing stored");
    }
}

/// The Planned view enables each Target over the one reviewed revision. A
/// library save between two Targets refuses the second as a Conflict inside
/// its write, so every stored subscription of the batch carries the reviewed
/// revision and the batch never spans two.
#[tokio::test]
async fn a_library_save_inside_a_batch_enable_refuses_the_rest_of_the_batch() {
    let worked = Worked::new().await;
    let library = &worked.library;
    let (backyard, _athens) = worked.sites().await;
    let settings = worked.default_site(&backyard).await;
    library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
    let m31 = library.catalog().save_target(&galaxy("M 31", 10.68, 41.27), None).await.unwrap();
    let reviewed = library.catalog().effective_plan_criteria(None, None).await.unwrap();
    let enable = |target_id| EnableReminders {
        reminder: ReminderInput { target_id, ..worked.reminder(60) },
        site_id: backyard.id,
        site_revision: backyard.revision,
        settings_revision: settings.revision,
        library_revision: reviewed.library_revision,
        override_revision: None,
        expected_revision: None,
    };
    let first = library.enable_reminders(&enable(worked.target.candidate.id)).await.unwrap();
    assert_eq!(first.state, SubscriptionState::Enabled);
    let saved = library.catalog().library_plan_criteria().await.unwrap();
    let changed = PlanCriteriaValues { min_duration_minutes: 45, ..saved.criteria };
    library.catalog().save_library_plan_criteria(saved.revision, &changed).await.unwrap();
    let rows = worked.planning_rows().await;
    let error = library.enable_reminders(&enable(m31.candidate.id)).await.unwrap_err();
    assert!(
        matches!(&error, LibraryError::Conflict { id, .. } if *id == persistence_library::LIBRARY_CRITERIA_ID),
        "{error:?}"
    );
    assert_eq!(worked.planning_rows().await, rows, "nothing stored for the refused Target");
    let status = library.reminder_status(0, 100).await.unwrap();
    assert_eq!(status.subscriptions.len(), 1);
    let ReminderCriteria::MoonCurves { criteria } = status.subscriptions[0].criteria else {
        panic!("a new activation stores moon_curves");
    };
    assert_eq!(criteria.library_revision, reviewed.library_revision);
}

/// A legacy subscription keeps the Moon separation it was activated with:
/// status plans it under that separation, whatever the library's curves say.
#[tokio::test]
async fn a_legacy_fixed_moon_subscription_is_planned_under_its_stored_separation() {
    let worked = Worked::new().await;
    let library = &worked.library;
    library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
    let (backyard, _athens) = worked.sites().await;
    let settings = worked.default_site(&backyard).await;
    let put = |separation: f64, expected| {
        let write = persistence_library::SubscriptionWrite {
            target_id: worked.target.candidate.id,
            site_id: backyard.id,
            site_revision: backyard.revision,
            settings_revision: settings.revision,
            criteria: ReminderCriteria::FixedMoon { criteria: fixed_criteria(separation) },
            lead_minutes: 60,
            expected,
            state: SubscriptionState::Enabled,
            block_reason: None,
            reviewed: None,
        };
        async move { library.catalog().put_reminder_subscription(&write).await.unwrap() }
    };
    let open = put(1.0, None).await;
    let status = worked.status().await;
    assert_ne!(status.upcoming, [] as [UpcomingReminder; 0], "no Moon limit leaves windows");
    assert_eq!(
        status.subscriptions[0].criteria,
        ReminderCriteria::FixedMoon { criteria: fixed_criteria(1.0) }
    );
    put(179.0, Some(open.revision)).await;
    let status = worked.status().await;
    assert_eq!(
        status.upcoming,
        [] as [UpcomingReminder; 0],
        "a 179 degree separation leaves no window, under any library curve"
    );
    assert_eq!(
        status.subscriptions[0].criteria,
        ReminderCriteria::FixedMoon { criteria: fixed_criteria(179.0) }
    );
}

/// A curves subscription keeps the sources and revisions the user reviewed:
/// a later library save changes neither them nor its upcoming reminders.
#[tokio::test]
async fn a_reminder_subscription_keeps_its_reviewed_criteria_after_a_library_save() {
    let worked = Worked::new().await;
    let library = &worked.library;
    library.attach_notifier(Recording::granted(), Arc::new(Fixed)).await.unwrap();
    let (backyard, _athens) = worked.sites().await;
    worked.default_site(&backyard).await;
    worked.enable(&backyard, None).await;
    let before = worked.status().await;
    assert_ne!(before.upcoming, [] as [UpcomingReminder; 0]);

    let saved = library.catalog().library_plan_criteria().await.unwrap();
    let changed = PlanCriteriaValues { min_duration_minutes: 1_440, ..saved.criteria };
    library.catalog().save_library_plan_criteria(saved.revision, &changed).await.unwrap();
    let after = worked.status().await;
    assert_eq!(after.subscriptions[0].criteria, before.subscriptions[0].criteria);
    assert_eq!(after.upcoming, before.upcoming, "planned under the stored criteria");
}
