// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Observing-plan IPC (spec 072, PLAN-FR-01..12).
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! beside the other library commands; the legacy `plan`, `plans` and
//! `plan_apply` commands, which name filesystem plans, stay unregistered there.
//! Every mutation names the revisions it expects and returns its record only
//! after its transaction commits. Failures follow the library [`ErrorResponse`]
//! conventions, naming the Target or site. No command reads or writes an image
//! file, opens a network connection or asks for an account.
//!
//! The handlers reach the native save dialog and the platform notification
//! settings through the dialog and opener plugins' Rust APIs, which need no
//! webview grant. The shell's window, labelled `library`, holds only
//! `capabilities/library.json`; the legacy `default.json` names other windows.

use std::sync::Arc;

use persistence_library::{SettingsAttempt, HOME_CRITERIA_ID, REMINDER_LEAD_TIME_ID};
use platevault_core::library::Library;
use platevault_core::observing_plans::PreparedCalendar;
use platevault_core::planning_calendar::{CalendarQuery, PlanningCalendar};
use platevault_core::planning_project::{ProjectGaps, ProjectPlanning, ProjectPlanningQuery};
use platevault_core::tonight::{Tonight, TonightQuery};
use platevault_core::{
    ActivityRetry, CalendarExportOutcome, CalendarExportReview, DefaultSiteSaved, EnableReminders,
    ErrorResponse, ExportSelection, HomeCriteria, LibraryError, PlanCalendarQuery,
    PlanCalendarReview, PlanCriteria, PlanRecord, PlanningSites, ReminderInput, ReminderLeadTime,
    ReminderReview, ReminderStatus, ReminderSubscription, Revision, SiteInput, SiteRemoved,
    SiteSaved, WindowQuery, WindowSet,
};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use time::Date;
use uuid::Uuid;

use super::library::{fail, Reply};
use super::settings_activity::{record_error, ActivityEvents};
use crate::library_notifier::notification_settings_url;

/// Every saved site with its revision, the default site or null, and the
/// settings revision.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn planning_list_sites(library: State<'_, Arc<Library>>) -> Reply<PlanningSites> {
    library.catalog().list_sites().await.map_err(fail(None))
}

/// Create a site at revision 1, or edit one at its expected revision. An edit
/// moves the site's subscriptions to `needs_reconfirmation` and names them.
///
/// # Errors
/// `InvalidInput` for invalid fields or a zone outside the bundled database;
/// `NotFound` for an unknown site; `Conflict` for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn planning_save_site(
    library: State<'_, Arc<Library>>,
    site_id: Option<Uuid>,
    expected_revision: Option<Revision>,
    site: SiteInput,
) -> Reply<SiteSaved> {
    library.save_site(site_id, expected_revision, &site).await.map_err(fail(site_id))
}

/// Set or clear the default site; affected subscriptions need reconfirmation
/// and are named.
///
/// # Errors
/// `Conflict` for a stale settings revision; `NotFound` for an unknown site.
#[tauri::command]
#[specta::specta]
pub async fn planning_set_default_site(
    library: State<'_, Arc<Library>>,
    site_id: Option<Uuid>,
    expected_revision: Revision,
) -> Reply<DefaultSiteSaved> {
    library.set_default_site(site_id, expected_revision).await.map_err(fail(site_id))
}

/// Remove a site at its revision and the settings revision read with it.
/// Removing the default makes the first remaining site by name the default;
/// `expected_next_default_id` is the one the user confirmed.
///
/// # Errors
/// `NotFound` for an unknown site; `Conflict` for a stale revision or a
/// different next default; `InvalidInput` when a reminder names the site.
#[tauri::command]
#[specta::specta]
pub async fn planning_remove_site(
    library: State<'_, Arc<Library>>,
    site_id: Uuid,
    expected_revision: Revision,
    expected_settings_revision: Revision,
    expected_next_default_id: Option<Uuid>,
) -> Reply<SiteRemoved> {
    library
        .remove_site(
            site_id,
            expected_revision,
            expected_settings_revision,
            expected_next_default_id,
        )
        .await
        .map_err(fail(Some(site_id)))
}

/// Home's stored criteria at their revision, for the criteria dialogs: none
/// at revision 0 until the user sets them, because no criterion has a
/// default, and none at the row's own revision when the recorded criteria are
/// not valid, so the dialog can save over them.
///
/// # Errors
/// `PersistenceFailure` when the catalog can't be read.
#[tauri::command]
#[specta::specta]
pub async fn planning_home_criteria(library: State<'_, Arc<Library>>) -> Reply<HomeCriteria> {
    library.editable_home_criteria().await.map_err(fail(Some(HOME_CRITERIA_ID)))
}

/// Save Home's criteria over `expected_revision` (0 when never saved).
///
/// # Errors
/// `InvalidInput` naming an invalid criterion and `Conflict` for a stale
/// revision; nothing is stored on either.
#[tauri::command]
#[specta::specta]
pub async fn planning_save_home_criteria(
    library: State<'_, Arc<Library>>,
    criteria: PlanCriteria,
    expected_revision: Revision,
) -> Reply<HomeCriteria> {
    library
        .save_home_criteria(expected_revision, &criteria)
        .await
        .map_err(fail(Some(HOME_CRITERIA_ID)))
}

/// The default reminder lead time a new reminder starts from, at its
/// revision: 12 hours at revision 0 until the user changes it.
///
/// # Errors
/// `PersistenceFailure` when the catalog can't be read.
#[tauri::command]
#[specta::specta]
pub async fn planning_reminder_lead_time(
    library: State<'_, Arc<Library>>,
) -> Reply<ReminderLeadTime> {
    library.reminder_lead_time().await.map_err(fail(Some(REMINDER_LEAD_TIME_ID)))
}

/// Save the default reminder lead time, in minutes, over `expected_revision`
/// (0 when never saved). Existing reminders keep their own lead times.
///
/// # Errors
/// `InvalidInput` naming `leadMinutes` for 30 minutes or less, or more than
/// 7 days, and `Conflict` for a stale revision; nothing is stored on either.
#[tauri::command]
#[specta::specta]
pub async fn planning_save_reminder_lead_time(
    library: State<'_, Arc<Library>>,
    events: State<'_, ActivityEvents>,
    lead_minutes: u32,
    expected_revision: Revision,
) -> Reply<ReminderLeadTime> {
    let attempt = SettingsAttempt {
        action: "planning_save_reminder_lead_time".into(),
        subject_id: Some(REMINDER_LEAD_TIME_ID),
        label: "Reminder lead time".into(),
        retry: Some(ActivityRetry {
            command: "planning_save_reminder_lead_time".into(),
            payload: serde_json::json!({
                "leadMinutes": lead_minutes,
                "expectedRevision": expected_revision,
            })
            .to_string(),
        }),
    };
    match library.save_reminder_lead_time_recorded(expected_revision, lead_minutes, &attempt).await
    {
        Ok((saved, row)) => {
            // Announced after the commit that holds the row.
            if let Some(row) = row {
                events.announce(&row);
            }
            Ok(saved)
        }
        Err(error) => {
            record_error(&library, &events, &attempt, &error).await;
            Err(fail(Some(REMINDER_LEAD_TIME_ID))(error))
        }
    }
}

/// The window set with its basis and one entry per night. Read-only: writes
/// nothing and starts nothing.
///
/// # Errors
/// `InvalidInput` for an invalid query; `NotFound` for an unknown Target or
/// site.
#[tauri::command]
#[specta::specta]
pub async fn planning_compute_windows(
    library: State<'_, Arc<Library>>,
    query: WindowQuery,
) -> Reply<WindowSet> {
    library.compute_windows(&query).await.map_err(fail(Some(query.target_id)))
}

/// A night's plan (D-W151): its Targets in schedule order and its revision,
/// which the next write expects. A night with no plan reads empty at
/// revision 0. `night` is the site-local evening date, `YYYY-MM-DD`.
///
/// # Errors
/// `InvalidInput` naming `night` when it is not a date.
#[tauri::command]
#[specta::specta]
pub async fn planning_plan(library: State<'_, Arc<Library>>, night: String) -> Reply<PlanRecord> {
    let night = plan_night(&night).map_err(fail(None))?;
    library.catalog().night_plan(night).await.map_err(fail(None))
}

/// Add a saved Target to a night's plan (Add to plan) or remove it (Remove
/// from plan) at the plan's revision. The Target record and its decision
/// revision stay unchanged, and no reminder is enabled.
///
/// # Errors
/// `InvalidInput` naming `night` when it is not a date; `NotFound` for an
/// unknown Target; `Conflict` naming the night's plan for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn planning_set_planned(
    library: State<'_, Arc<Library>>,
    target_id: Uuid,
    night: String,
    planned: bool,
    expected_revision: Revision,
) -> Reply<PlanRecord> {
    let night = plan_night(&night).map_err(fail(Some(target_id)))?;
    library
        .catalog()
        .set_night_planned(target_id, night, planned, expected_revision)
        .await
        .map_err(fail(Some(target_id)))
}

/// Clear a night's plan at its revision; the plan keeps its moved revision.
///
/// # Errors
/// `InvalidInput` naming `night` when it is not a date; `Conflict` naming
/// the night's plan for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn planning_delete_plan(
    library: State<'_, Arc<Library>>,
    night: String,
    expected_revision: Revision,
) -> Reply<PlanRecord> {
    let night = plan_night(&night).map_err(fail(None))?;
    library.catalog().delete_night_plan(night, expected_revision).await.map_err(fail(None))
}

fn plan_night(night: &str) -> Result<Date, LibraryError> {
    let invalid = || {
        LibraryError::invalid_field("night", format!("night {night:?} is not a YYYY-MM-DD date"))
    };
    // The parser accepts a signed year such as `-0001`, which the catalog's
    // night key refuses; only four plain digits make a year here.
    if !night.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return Err(invalid());
    }
    Date::parse(night, time::macros::format_description!("[year]-[month]-[day]"))
        .map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::plan_night;

    #[test]
    fn a_night_is_a_plain_four_digit_year_date() {
        assert_eq!(plan_night("2026-10-24").unwrap(), time::macros::date!(2026 - 10 - 24));
        for night in ["-0001-01-01", "+2026-10-24", "2026-13-01", "tonight", ""] {
            let error = plan_night(night).unwrap_err();
            assert_eq!(error.code().as_str(), "invalid_input", "{night:?}: {error}");
            assert!(error.to_string().contains("night"), "{night:?}: {error}");
        }
    }
}

/// Review reminder activation against the default site. Writes nothing.
///
/// # Errors
/// `InvalidInput` for invalid criteria or lead time, or naming `defaultSite`
/// when none is set; `NotFound` for an unknown Target.
#[tauri::command]
#[specta::specta]
pub async fn planning_review_reminders(
    library: State<'_, Arc<Library>>,
    reminder: ReminderInput,
) -> Reply<ReminderReview> {
    library.review_reminders(&reminder).await.map_err(fail(Some(reminder.target_id)))
}

/// Activate reminders with the reviewed values: an undecided permission is
/// requested first, then the subscription commits `enabled` or `blocked`.
/// Starts no indexing.
///
/// # Errors
/// `InvalidInput` for invalid values or naming `defaultSite` when none is set;
/// `Conflict` when the site is not the default or a revision moved.
#[tauri::command]
#[specta::specta]
pub async fn planning_enable_reminders(
    library: State<'_, Arc<Library>>,
    reminder: ReminderInput,
    site_id: Uuid,
    site_revision: Revision,
    settings_revision: Revision,
    expected_revision: Option<Revision>,
) -> Reply<ReminderSubscription> {
    let target = reminder.target_id;
    let request =
        EnableReminders { reminder, site_id, site_revision, settings_revision, expected_revision };
    library.enable_reminders(&request).await.map_err(fail(Some(target)))
}

/// Disable a Target's reminders; the scheduler stops when none stays enabled.
///
/// # Errors
/// `NotFound` for no subscription; `Conflict` for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn planning_disable_reminders(
    library: State<'_, Arc<Library>>,
    target_id: Uuid,
    expected_revision: Revision,
) -> Reply<ReminderSubscription> {
    library.disable_reminders(target_id, expected_revision).await.map_err(fail(Some(target_id)))
}

/// Whether the scheduler runs, the permission, app-closed delivery, the
/// subscriptions, upcoming reminders and delivery records, newest first.
/// Read-only.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn planning_reminder_status(
    library: State<'_, Arc<Library>>,
    offset: u32,
    limit: u32,
) -> Reply<ReminderStatus> {
    library.reminder_status(offset, limit).await.map_err(fail(None))
}

/// `planning_open_notification_settings` result.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct SettingsOpened {
    pub opened: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

/// Open the platform notification settings. Changes no record.
///
/// # Errors
/// `SourceUnavailable` when the platform refuses to open its settings.
#[tauri::command]
#[specta::specta]
pub async fn planning_open_notification_settings(app: AppHandle) -> Reply<SettingsOpened> {
    let Some(url) = notification_settings_url() else {
        return Ok(SettingsOpened { opened: false, reason: Some("no_settings_target") });
    };
    app.opener().open_url(url, None::<&str>).map_err(|error| {
        unavailable(format!("cannot open the notification settings: {error}"), None)
    })?;
    Ok(SettingsOpened { opened: true, reason: None })
}

/// Review a calendar export: the site, zone, night range, selected windows in
/// time order, snapshot digest and a suggested file name. Writes nothing.
///
/// # Errors
/// `InvalidInput` for an invalid selection; `Conflict` naming the Target when a
/// selected key is not in the recomputed set.
#[tauri::command]
#[specta::specta]
pub async fn planning_review_calendar_export(
    library: State<'_, Arc<Library>>,
    selection: ExportSelection,
) -> Reply<CalendarExportReview> {
    let target = selection.query.target_id;
    library.review_calendar_export(&selection).await.map_err(fail(Some(target)))
}

/// Recompute the reviewed snapshot, refuse a different digest before any
/// dialog opens, then ask for the file in the native save dialog and write it.
/// A canceled dialog writes nothing.
///
/// # Errors
/// `Conflict` naming the Target for a stale digest; the write failures of
/// [`Library::write_calendar_export`], naming the path.
#[tauri::command]
#[specta::specta]
pub async fn planning_export_calendar(
    app: AppHandle,
    library: State<'_, Arc<Library>>,
    selection: ExportSelection,
    snapshot_digest: String,
) -> Reply<CalendarExportOutcome> {
    let target = Some(selection.query.target_id);
    let prepared = library
        .prepare_calendar_export(&selection, &snapshot_digest)
        .await
        .map_err(fail(target))?;
    save_calendar(&app, &library, prepared, target).await
}

/// Ask for the `.ics` file in the native save dialog and write the prepared
/// calendar there; a canceled dialog writes nothing.
async fn save_calendar(
    app: &AppHandle,
    library: &Library,
    prepared: PreparedCalendar,
    target: Option<Uuid>,
) -> Reply<CalendarExportOutcome> {
    let dialog = app
        .dialog()
        .file()
        .set_title("Export observing windows")
        .set_file_name(prepared.suggested_file_name())
        .add_filter("Calendar", &["ics"]);
    // The panel blocks its caller until it closes, so it never runs on an
    // async worker.
    let chosen =
        tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file()).await.map_err(
            |error| unavailable(format!("the save dialog was interrupted: {error}"), target),
        )?;
    let Some(chosen) = chosen else {
        return Ok(CalendarExportOutcome::canceled());
    };
    let path = chosen.into_path().map_err(|error| {
        fail(target)(LibraryError::InvalidInput(format!(
            "the save dialog returned no file path: {error}"
        )))
    })?;
    library.write_calendar_export(prepared, path).await.map_err(fail(target))
}

/// Review the Planned view's export: every window of every Planned Target at
/// one site over one night range, for one `.ics`. Writes nothing.
///
/// # Errors
/// `NotFound` for an unknown site; the errors of
/// `planning_review_calendar_export` for each Planned Target.
#[tauri::command]
#[specta::specta]
pub async fn planning_review_plan_calendar_export(
    library: State<'_, Arc<Library>>,
    query: PlanCalendarQuery,
) -> Reply<PlanCalendarReview> {
    library.review_plan_calendar_export(&query).await.map_err(fail(None))
}

/// Recompute the reviewed plan export, refuse a different digest before any
/// dialog opens, then ask for the file in the native save dialog and write
/// one calendar. A canceled dialog writes nothing.
///
/// # Errors
/// `InvalidInput` naming `query` when no Planned Target has a window;
/// `Conflict` naming a Target for a stale digest; the write failures of
/// [`Library::write_calendar_export`], naming the path.
#[tauri::command]
#[specta::specta]
pub async fn planning_export_plan_calendar(
    app: AppHandle,
    library: State<'_, Arc<Library>>,
    query: PlanCalendarQuery,
    snapshot_digest: String,
) -> Reply<CalendarExportOutcome> {
    let prepared =
        library.prepare_plan_calendar_export(&query, &snapshot_digest).await.map_err(fail(None))?;
    save_calendar(&app, &library, prepared, None).await
}

// ---------------------------------------------------------------------------
// Tonight, the calendar and Project planning (PLAN-FR-02/09/10/11/12)
// ---------------------------------------------------------------------------

/// Home's Tonight at the default site under Home's stored criteria: every
/// unfinished goal of an open Project graded for tonight under its band's
/// Moon-avoidance curve, best first, with when they are next suited; the
/// best window tonight of each Target in My targets that has one; the Moon
/// and the darkness window, each naming the site and time zone. Without a
/// default site it computes nothing and names the reason (`no_site`);
/// unreadable library criteria fail the read. Read-only.
///
/// # Errors
/// `InvalidInput` for a night outside the supported calendar;
/// `PersistenceFailure` when Home's recorded criteria cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn planning_tonight(
    library: State<'_, Arc<Library>>,
    query: TonightQuery,
) -> Reply<Tonight> {
    library.tonight(&query).await.map_err(fail(None))
}

/// Home's calendar: `query.nights` nights from `query.firstNight` at the
/// default site under Home's stored criteria, each with the Moon, its
/// darkness and dark seconds, the unfinished goals it suits and the goals
/// the Moon rules out. Without a default site or Home's criteria it lists
/// no night and names the reason. Read-only.
///
/// # Errors
/// `InvalidInput` for `nights` outside 1 to 366 or a night outside the
/// supported calendar.
#[tauri::command]
#[specta::specta]
pub async fn planning_calendar(
    library: State<'_, Arc<Library>>,
    query: CalendarQuery,
) -> Reply<PlanningCalendar> {
    library.planning_calendar(&query).await.map_err(fail(None))
}

/// A Project page's planning: the windows of its own subjects at the planning
/// site, each subject's and mosaic panel's goal gaps, and the "Open in
/// Planner" context. Read-only.
///
/// # Errors
/// `InvalidInput` for an invalid query; `NotFound` for an unknown Project or
/// site; `Conflict` when the Project changed between its reads.
#[tauri::command]
#[specta::specta]
pub async fn planning_project_windows(
    library: State<'_, Arc<Library>>,
    query: ProjectPlanningQuery,
) -> Reply<ProjectPlanning> {
    library.project_planning(&query).await.map_err(fail(Some(query.project_id)))
}

/// The goal gaps a Target's Plan area shows for each open Project that has the
/// Target as a subject. Read-only.
///
/// # Errors
/// `NotFound` for an unknown Target; `Conflict` when a Project changed between
/// its reads.
#[tauri::command]
#[specta::specta]
pub async fn planning_target_gaps(
    library: State<'_, Arc<Library>>,
    target_id: Uuid,
) -> Reply<Vec<ProjectGaps>> {
    library.target_project_gaps(target_id).await.map_err(fail(Some(target_id)))
}

fn unavailable(message: String, identity: Option<Uuid>) -> ErrorResponse {
    fail(identity)(LibraryError::SourceUnavailable(message))
}
