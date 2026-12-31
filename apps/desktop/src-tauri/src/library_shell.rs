// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Isolated rebuilt library shell (spec 064): its own Tauri runtime over the
//! clean catalog.
//!
//! It boots only [`Library`] and the library-shell IPC surfaces registered
//! below, with the catalog in its own data directory. The dialog and opener
//! plugins serve the planning handlers' Rust calls, and the platform reminder
//! notifier with the system clock is attached before any command runs. At
//! start the shell also resumes Wrap up through the host Trash (the headless
//! double in an `e2e` build), starts the Output watcher, which Rescan reaches
//! as managed state, and starts [`CaptureWatch`], which counts new captures in
//! every online Captures location (a start-up walk and a live folder watcher
//! each). It manages where the Applies' waits for a tool go, emitted as
//! `project_apply_waiting` (the library runs and cancels each Apply), and
//! the running Closes, which Stop interrupts. It also starts
//! [`DeviceWatch`], which lists the connected removable devices for Import
//! (071 STO-IMP-FR-10) and emits `import_devices` on each change. The
//! watchers stop in the exit step. On
//! Windows the removal notices of each watched volume that is not a network
//! share reach the capture watcher, so the drive can eject, and they end
//! after it stops.
//! The library window is labelled `library`, so it holds
//! `capabilities/library.json` (plus the dev bridge grant with `dev-tools`) and
//! none of the legacy `default.json`. It opens hidden behind the launch splash
//! `library-splash` (spec 057), which holds only `capabilities/library-splash.json`
//! and closes once the frontend announces boot-ready; see [`splash`].
//! Nothing from the legacy composition root runs here: no `AppState`, legacy
//! database, bootstrap job, legacy watcher or legacy command registration. The
//! legacy code stays archivable and is never booted by this binary.
//!
//! A development build (no `custom-protocol`) loads its frontend from `devUrl`,
//! the production frontend in transition: `apps/desktop-ui`, served on
//! `127.0.0.1:5180`. A bundled build embeds `apps/desktop-ui/dist`
//! (`frontendDist` in `library/tauri.conf.json`).
//!
//! In `dev-tools` (debug-only) builds the MCP bridge always starts, bound to IPv4
//! loopback, so an agent can drive that page:
//!
//! ```text
//! pnpm --filter @platevault/desktop-ui dev
//! cargo run -p desktop_shell --features dev-tools --bin platevault-library
//! ```
//!
//! An `e2e` build is the `WebDriver` test host. It embeds the `WebDriver` server
//! and opens only the catalog that [`DATA_DIR_ENV`] names. The webview keeps
//! its data in [`WEBVIEW_SUBDIR`] of that directory on Windows and Linux, and
//! on macOS 14 and later in a data store named after it. A loopback URL in
//! [`FRONTEND_URL_ENV`] replaces `devUrl`. Release builds enable neither
//! `dev-tools` nor `e2e`, so they carry no automation
//! (`scripts/check-dev-surface-absent.sh`).

#[cfg(all(feature = "dev-tools", not(debug_assertions)))]
compile_error!(
    "the library shell's MCP bridge is a debug-only development surface; \
     release builds must not enable `dev-tools`"
);

use std::error::Error;
use std::ffi::OsString;
#[cfg(any(test, feature = "e2e"))]
use std::net::IpAddr;
#[cfg(feature = "dev-tools")]
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;

use contracts_core::captures::NEW_CAPTURES_EVENT;
use desktop_services::captures::NewCapturesFeed;
use desktop_services::jobs::{
    ActivityChangedFeed, ImportHashingFeed, MeasurementProgressFeed, ScanProgressFeed,
};
use desktop_services::locale::ActiveLocale;
use desktop_services::notifications::Notifier;
use desktop_services::update::{LaunchedApp, Updater, UpdaterConfig};
use desktop_services::AppIdentity;
use platevault_core::catalog_owner::CatalogOwner;
use platevault_core::import::devices::DeviceWatch;
use platevault_core::library::Library;
use platevault_core::new_captures::CaptureWatch;
use platevault_core::preferences::{PreferenceStore, PREFERENCES_FILE};
use platevault_core::project_output::OutputWatch;
use platevault_core::targets::SimbadConfig;
use platevault_core::Language;
use tauri::{Manager, RunEvent};

use crate::commands::library as ipc;
use crate::commands::library_dialogs::DataDirectory;
use crate::commands::project_apply::ApplyEvents;
use crate::commands::project_wrap_up::{CleanUpEvents, CloseRuns, WrapUpTrash};
use crate::commands::settings_activity::ActivityEvents;

/// Catalog and settings-store directory override, used verbatim. An `e2e`
/// build requires it, so a test run never opens the catalog or the
/// preferences of the user's library shell.
pub const DATA_DIR_ENV: &str = "PV_LIBRARY_DATA_DIR";
/// Catalog directory under the platform app-data directory by default. That
/// directory follows the config identifier, and `library-dev` has its own, so
/// a `dev-tools` build never opens the shipped library shell's catalog.
pub const DATA_SUBDIR: &str = "library-rebuild";
/// Catalog database file inside the data directory.
pub const CATALOG_FILE: &str = "catalog.sqlite";
/// Webview data directory inside an `e2e` build's data directory.
pub const WEBVIEW_SUBDIR: &str = "webview";
/// Loopback frontend an `e2e` build loads instead of the compiled-in `devUrl`,
/// so each test lane serves its own frontend build on its own port.
pub const FRONTEND_URL_ENV: &str = "PV_LIBRARY_FRONTEND_URL";
/// SIMBAD TAP endpoint. Unset keeps target resolution explicitly offline
/// (`ProviderUnavailable`) while seed and saved target search stay local.
pub const SIMBAD_ENDPOINT_ENV: &str = "PV_LIBRARY_SIMBAD_ENDPOINT";
/// Committed scan snapshots; polling `library_scan_status` stays the durable truth.
pub const SCAN_PROGRESS_EVENT: &str = "library_scan_progress";
/// A saved Activity row changed; reading Activity stays the durable truth.
pub const ACTIVITY_CHANGED_EVENT: &str = "library_activity_changed";
/// Optional IPv4 loopback address for the development bridge.
#[cfg(feature = "dev-tools")]
pub const BRIDGE_BIND_ENV: &str = "PV_MCP_BRIDGE_BIND";
/// Port for the development bridge: unset, `auto` or an exact port; see
/// [`crate::mcp_bridge_endpoint::requested_port`].
#[cfg(feature = "dev-tools")]
pub const BRIDGE_PORT_ENV: &str = crate::mcp_bridge_endpoint::PORT_ENV;

/// The library-shell IPC command list, spliced into `$mac![…]`.
///
/// The single list both `tauri::generate_handler!` (in [`run`]) and
/// `collect_commands!` (in [`library_specta_builder`]) consume, so the
/// registered handlers and the generated `library-index.ts` cannot drift.
/// The callback takes the macro by name because neither consumer accepts a
/// nested macro invocation as its token list.
///
/// One labelled block per feature. A feature adds its handlers under its own
/// label only, by full path (`crate::commands::<feature>::<handler>`), so
/// features register without touching each other's lines or the imports.
macro_rules! library_commands {
    ($mac:ident) => {
        $mac![
            // library (064)
            ipc::library_register_location,
            ipc::library_list_locations,
            ipc::library_start_scan,
            ipc::library_start_content_verify_scan,
            ipc::library_scan_status,
            ipc::library_cancel_scan,
            ipc::library_list_sessions,
            ipc::library_trashed_assets,
            ipc::library_session,
            ipc::library_session_duplicates,
            ipc::library_session_update,
            ipc::library_preview_metadata,
            ipc::library_confirm_metadata,
            ipc::library_set_quality,
            ipc::library_search_targets,
            ipc::library_resolve_target,
            ipc::library_save_target,
            ipc::library_associate_target,
            ipc::library_save_equipment,
            ipc::library_list_unlinked_rigs,
            ipc::library_list_equipment,
            ipc::library_delete_equipment,
            ipc::library_confirm_equipment,
            ipc::library_target_coverage,
            ipc::library_review_remap,
            ipc::library_apply_remap,
            ipc::library_update_location,
            ipc::library_retry_scope,
            ipc::library_reselect_location,
            ipc::library_review_retire_location,
            ipc::library_retire_location,
            ipc::library_list_operations,
            ipc::library_location_footprints,
            ipc::library_retired_results_notices,
            ipc::library_dismiss_retired_results_notice,
            ipc::library_unread_scopes,
            ipc::activity_list_operations,
            ipc::activity_running_operations,
            ipc::activity_record,
            ipc::library_new_captures,
            // Shell data directory and Windows Developer Mode settings.
            crate::commands::library_dialogs::library_data_location,
            crate::build_identity::library_build_identity,
            crate::commands::library_dialogs::library_open_developer_settings,
            crate::commands::library_dialogs::activity_export,
            crate::commands::library_dialogs::library_developer_mode,
            // session filters (064 LIB-FR-17, 065 PRJ-FR-19)
            crate::commands::session_filters::library_session_filter_counts,
            crate::commands::sessions_browse::library_sessions_browse,
            crate::commands::session_filters::project_prefill_from_session,
            crate::commands::session_filters::project_create_from_session,
            crate::commands::session_filters::project_preview_session_addition,
            crate::commands::session_filters::project_add_session,
            // projects
            crate::commands::project_goals::project_create,
            crate::commands::project_goals::project_get,
            crate::commands::project_goals::project_update,
            crate::commands::project_goals::project_set_subjects,
            crate::commands::project_goals::project_set_rigs,
            crate::commands::project_goals::project_set_goals,
            crate::commands::project_goals::project_apply_goal_template,
            crate::commands::project_goals::project_set_subject_deadline,
            crate::commands::project_goals::project_set_balance_band,
            crate::commands::project_goals::target_season_window,
            crate::commands::project_goals::project_list,
            crate::commands::project_goals::project_rows,
            crate::commands::project_goals::project_candidates,
            crate::commands::project_goals::goal_template_list,
            crate::commands::project_goals::goal_template_save,
            crate::commands::project_goals::goal_template_delete,
            // plan criteria (D-W175)
            crate::commands::plan_criteria::planning_library_criteria,
            crate::commands::plan_criteria::planning_save_library_criteria,
            crate::commands::plan_criteria::planning_reset_library_criteria,
            crate::commands::plan_criteria::project_plan_criteria,
            crate::commands::plan_criteria::project_save_plan_criteria,
            // Moon penalty settings, curve export and import (FR-044b, 047 FR-030)
            crate::commands::moon_settings::planning_library_moon_settings,
            crate::commands::moon_settings::planning_save_library_moon_settings,
            crate::commands::moon_settings::planning_reset_library_moon_settings,
            crate::commands::moon_settings::project_moon_settings,
            crate::commands::moon_settings::project_save_moon_settings,
            crate::commands::moon_settings::planning_export_moon_fit,
            crate::commands::moon_settings::planning_import_moon_curve,
            crate::commands::project_progress::project_progress,
            // project inputs (065 PRJ-FR-07/08/27/29/31, 066 VSEL-FR-02/10/15)
            crate::commands::project_inputs::project_inputs,
            crate::commands::project_inputs::project_holding_session,
            crate::commands::project_picker::project_session_picker,
            crate::commands::project_picker::project_confirm_and_add_sessions,
            crate::commands::project_inputs::project_add_sessions,
            crate::commands::project_inputs::project_remove_sessions,
            crate::commands::project_inputs::project_move_sessions,
            crate::commands::project_inputs::project_discard_change,
            crate::commands::project_inputs::project_create_group,
            crate::commands::project_inputs::project_split_group,
            crate::commands::project_inputs::project_rename_group,
            crate::commands::project_inputs::project_group_name_keys,
            crate::commands::project_inputs::project_set_group_panel,
            crate::commands::project_inputs::project_set_frames,
            crate::commands::project_inputs::project_remove_group,
            crate::commands::project_inputs::project_set_view_settings,
            crate::commands::project_inputs::project_folder_default,
            crate::commands::project_inputs::project_folder_check,
            crate::commands::project_inputs::project_folder_link_recommendation,
            crate::commands::project_inputs::project_folder_link_report,
            // apply (066 VSEL-FR-14, 069 PREP-FR-18)
            crate::commands::project_apply::project_apply_preview,
            crate::commands::project_apply::project_apply,
            crate::commands::project_apply::project_apply_status,
            crate::commands::project_apply::project_apply_cancel,
            crate::commands::project_apply::library_check_symlinks,
            // output (070 RES-FR-01/02, RES-AC-24)
            crate::commands::project_output::project_copy_to_output,
            crate::commands::project_output::project_output_list,
            crate::commands::project_output::project_output_rescan,
            crate::commands::project_output::project_output_set_details,
            crate::commands::project_output::project_processing_masters_list,
            crate::commands::project_output::project_dismiss_processing_master,
            crate::commands::project_output::project_restore_processing_master,
            // wrap up (065 PRJ-FR-14/25/30, 071)
            crate::commands::project_wrap_up::project_wrap_up_status,
            crate::commands::project_wrap_up::project_close_status,
            crate::commands::project_wrap_up::project_close,
            crate::commands::project_wrap_up::project_close_stop,
            crate::commands::project_wrap_up::project_duplicate,
            crate::commands::project_wrap_up::project_reopen_wrap_up_step,
            crate::commands::project_wrap_up::project_closed_snapshot,
            crate::commands::project_wrap_up::project_clean_up_review,
            crate::commands::project_wrap_up::project_clean_up,
            crate::commands::project_wrap_up::project_trash_review,
            crate::commands::project_wrap_up::project_wrap_up_trash,
            crate::commands::project_wrap_up::project_wrap_up_archive_review,
            // archive destinations and the Default (071 STO-FR-06, J28 S1a)
            crate::commands::archive_destinations::archive_destinations,
            crate::commands::archive_destinations::archive_default_set,
            crate::commands::archive_destinations::archive_default_make,
            // sessions archive (064 LIB-FR-17, 071 STO-FR-13)
            crate::commands::sessions_archive::sessions_archive_review,
            crate::commands::sessions_archive::sessions_archive,
            crate::commands::sessions_archive::archive_retry,
            // library clean-ups (071 STO-FR-18, D-W156)
            crate::commands::library_cleanup::library_cleanup_review,
            crate::commands::library_cleanup::library_cleanup,
            // view previous (066, 071 STO-FR-10; D-W110)
            crate::commands::view_previous::project_previous_items,
            crate::commands::view_previous::project_review_previous_item,
            // frame review
            crate::commands::frame_review::pix_review_frames,
            crate::commands::frame_review::pix_start_measurement,
            crate::commands::frame_review::pix_prioritize_measurement,
            crate::commands::frame_review::pix_measurement_status,
            crate::commands::frame_review::pix_cancel_measurement,
            crate::commands::frame_review::pix_list_measurement_runs,
            crate::commands::frame_review::pix_open_frame,
            crate::commands::frame_review::pix_preview_tile,
            crate::commands::frame_review::pix_compare_regions,
            crate::commands::frame_review::pix_sample_region,
            crate::commands::frame_review::pix_frame_stars,
            crate::commands::frame_review::pix_frame_tiles,
            crate::commands::frame_review::pix_star_cutouts,
            crate::commands::frame_review::pix_frame_detail,
            crate::commands::frame_review::pix_review_import,
            crate::commands::frame_review::pix_import_review,
            crate::commands::frame_review::pix_confirm_import,
            crate::commands::frame_review::pix_thumbnails,
            crate::commands::frame_review::pix_review_list,
            crate::commands::frame_review::pix_display_names,
            crate::commands::frame_review::pix_review_mark,
            // session intake (064 LIB-FR-04/24)
            crate::commands::frame_review::pix_session_intake,
            crate::commands::frame_review::pix_session_review_list,
            crate::commands::frame_review::pix_open_session_review,
            crate::commands::frame_review::pix_session_review_mark,
            crate::commands::frame_review::pix_finish_review,
            crate::commands::frame_review::pix_reopen_review,
            // calibration
            crate::commands::calibration_inputs::calibration_list_inputs,
            crate::commands::calibration_inputs::calibration_input,
            crate::commands::calibration_inputs::calibration_review_adoption,
            crate::commands::calibration_inputs::calibration_adopt,
            crate::commands::calibration_inputs::calibration_import_masters_preview,
            crate::commands::calibration_inputs::calibration_import_masters_confirm,
            crate::commands::library_dialogs::calibration_import_masters_pick,
            crate::commands::calibration_inputs::calibration_review_own_copy_trash,
            crate::commands::calibration_inputs::calibration_trash_master_review,
            crate::commands::calibration_inputs::calibration_trash_master,
            crate::commands::calibration_inputs::calibration_trash_own_copy,
            crate::commands::calibration_inputs::calibration_list_adoptions,
            crate::commands::calibration_inputs::calibration_custody_facts,
            crate::commands::session_calibration::calibration_needs,
            crate::commands::session_calibration::calibration_reassign,
            crate::commands::session_calibration::calibration_unassign,
            crate::commands::session_calibration::calibration_confirm,
            crate::commands::session_calibration::calibration_decline,
            crate::commands::session_calibration::calibration_hide_master,
            crate::commands::session_calibration::calibration_better_matches,
            crate::commands::session_calibration::calibration_candidates,
            crate::commands::session_calibration::calibration_restore_master,
            crate::commands::session_calibration::calibration_resolve_master_camera,
            crate::commands::session_calibration::calibration_add_master_version,
            crate::commands::session_calibration::calibration_master_versions,
            crate::commands::session_calibration::calibration_master_use,
            // calibration process (J36 P-CAL3, PRJ-FR-17 §3)
            crate::commands::calibration_process::calibration_processes,
            crate::commands::calibration_process::calibration_open_work,
            crate::commands::calibration_process::calibration_stack,
            crate::commands::calibration_process::calibration_detect_now,
            crate::commands::calibration_process::calibration_cancel_stack,
            crate::commands::calibration_process::calibration_retry,
            crate::commands::calibration_process::calibration_raws_retirement,
            crate::commands::calibration_process::calibration_trash_raws,
            // frame-type suggestion (053)
            crate::commands::frame_type_suggestion::suggest_frame_type,
            crate::commands::frame_type_suggestion::apply_frame_type_suggestion,
            // profiles
            crate::commands::profiles::prepare_profiles,
            crate::commands::profiles::prepare_profile_create,
            crate::commands::profiles::prepare_profile_update,
            crate::commands::profiles::prepare_profile_delete,
            crate::commands::profiles::prepare_profile_check,
            crate::commands::profiles::prepare_profile_detect,
            crate::commands::profiles::project_view_open,
            crate::commands::profiles::project_view_status,
            crate::commands::profiles::project_apply_latest,
            crate::commands::profiles::project_view_reveal,
            // import
            crate::commands::naming::naming_get,
            crate::commands::naming::naming_save,
            crate::commands::naming::naming_use_default,
            crate::commands::naming::naming_restore_defaults,
            crate::commands::naming::naming_preview,
            crate::commands::import::import_sources_list,
            crate::commands::import::import_source_save,
            crate::commands::import::import_preview,
            crate::commands::import::import_recheck,
            crate::commands::import::import_add_folder,
            crate::commands::import::import_set_type,
            crate::commands::import::import_set_excluded,
            crate::commands::import::import_choose_location,
            crate::commands::import::import_start,
            crate::commands::import::import_retry,
            crate::commands::import::import_status,
            crate::commands::import::import_list,
            crate::commands::import::import_dismiss,
            crate::commands::import::import_abandon,
            crate::commands::import::import_merge_sessions,
            crate::commands::import::import_resplit_session,
            crate::commands::import::import_split_preview,
            crate::commands::import::import_set_split_limits,
            crate::commands::import::import_use_settings_split,
            crate::commands::import::import_choose_target,
            crate::commands::import::import_choose_calibration,
            crate::commands::import::import_retry_answer,
            crate::commands::import::import_choose_repin,
            crate::commands::import::import_choose_camera,
            // removable import devices (071 STO-IMP-FR-10)
            crate::commands::import_devices::import_devices_list,
            // plate solving (z463y)
            crate::commands::plate_solve::plate_solve_status,
            crate::commands::plate_solve::plate_solve_prepare,
            crate::commands::plate_solve::plate_solve_cancel,
            crate::commands::plate_solve::plate_solve_frames,
            // planning
            crate::commands::rigs::rig_filters_get,
            crate::commands::rigs::rig_filters_save,
            crate::commands::rigs::rig_unknown_filters,
            crate::commands::filter_aliases::library_list_built_in_filters,
            crate::commands::filter_aliases::library_add_built_in_alias,
            crate::commands::filter_aliases::library_remove_built_in_alias,
            crate::commands::filter_aliases::library_reset_built_in_aliases,
            crate::commands::filter_aliases::library_unmapped_filter_values,
            crate::commands::rigs::rig_hidden_filters,
            crate::commands::rigs::rig_filter_set_hidden,
            crate::commands::rigs::rig_filters_set_hidden,
            crate::commands::rigs::library_list_rig_filters,
            crate::commands::rigs::library_list_cameras,
            crate::commands::rigs::library_save_camera,
            crate::commands::rigs::library_delete_camera,
            crate::commands::rigs::library_list_rig_versions,
            crate::commands::rigs::library_add_rig_version,
            crate::commands::rigs::library_list_telescopes,
            crate::commands::rigs::library_save_telescope,
            crate::commands::rigs::library_delete_telescope,
            crate::commands::rigs::library_list_reducers,
            crate::commands::rigs::library_save_reducer,
            crate::commands::rigs::library_delete_reducer,
            crate::commands::rigs::library_list_filters,
            crate::commands::rigs::library_normalize_filter_values,
            crate::commands::rigs::library_save_filter,
            crate::commands::rigs::library_delete_filter,
            crate::commands::observing_plans::planning_list_sites,
            crate::commands::observing_plans::planning_save_site,
            crate::commands::observing_plans::planning_set_default_site,
            crate::commands::observing_plans::planning_remove_site,
            crate::commands::observing_plans::planning_reminder_lead_time,
            crate::commands::observing_plans::planning_save_reminder_lead_time,
            crate::commands::observing_plans::planning_compute_windows,
            crate::commands::observing_plans::planning_plan,
            crate::commands::observing_plans::planning_set_planned,
            crate::commands::observing_plans::planning_delete_plan,
            crate::commands::observing_plans::planning_review_reminders,
            crate::commands::observing_plans::planning_enable_reminders,
            crate::commands::observing_plans::planning_disable_reminders,
            crate::commands::observing_plans::planning_reminder_status,
            crate::commands::observing_plans::planning_open_notification_settings,
            crate::commands::observing_plans::planning_review_calendar_export,
            crate::commands::observing_plans::planning_export_calendar,
            crate::commands::observing_plans::planning_review_plan_calendar_export,
            crate::commands::observing_plans::planning_export_plan_calendar,
            crate::commands::observing_plans::planning_tonight,
            crate::commands::observing_plans::planning_calendar,
            crate::commands::observing_plans::planning_project_windows,
            crate::commands::observing_plans::planning_target_gaps,
            // targets
            crate::commands::targets_list::targets_get,
            crate::commands::targets_list::planning_target_rows,
            crate::commands::targets_list::targets_search,
            crate::commands::targets_list::targets_search_result_action,
            crate::commands::targets_list::targets_set_favourite,
            crate::commands::targets_list::targets_presets_list,
            crate::commands::targets_list::targets_preset_save,
            crate::commands::targets_list::targets_preset_rename,
            crate::commands::targets_list::targets_preset_delete,
            // home
            crate::commands::home::home_dashboard,
            // issues on rows (063 FR-032, D-W92, D-W158)
            crate::commands::issues::library_issues,
            crate::commands::issues::library_dismiss_issue,
            crate::commands::issues::library_restore_issue,
            // appearance: theme, language, single-key shortcuts (064 LIB-FR-21, D-W166)
            crate::commands::appearance::library_preferences,
            crate::commands::appearance::library_change_preference,
            crate::commands::appearance::library_restore_default_preferences,
            crate::commands::appearance::library_undo,
            // first-run setup state: the shell's route guard (064 LIB-FR-01, LIB-FR-27)
            crate::commands::setup::library_setup_state,
            crate::commands::setup::library_leave_setup,
            // workflow settings: matching, View mode, calibration, Moon curves
            // (D-W114; 068 CAL-FR-15/20/21, J36 S8, 072 PLAN-FR-02)
            crate::commands::workflow_settings::workflow_settings_get,
            crate::commands::workflow_settings::workflow_settings_save,
            crate::commands::workflow_settings::workflow_settings_save_undoable,
            // Target lookup provider (064 LIB-FR-13)
            crate::commands::lookup_provider::lookup_provider_get,
            crate::commands::lookup_provider::lookup_provider_save,
            // native shell (menu bar, tray, OS pickers)
            crate::commands::library_dialogs::library_browse_roots,
            crate::commands::library_dialogs::library_browse_folder,
            crate::commands::library_dialogs::library_pick_folder,
            crate::commands::library_dialogs::library_pick_file,
            crate::commands::library_dialogs::library_pick_file_in,
            crate::commands::library_dialogs::library_reveal,
            crate::native_shell_surfaces::library_native_menu_set_labels,
            crate::native_shell_surfaces::library_native_quit_answer,
            // reminder clicks (072 PLAN-FR-06)
            crate::library_notifier::library_reminder_open_take,
            // updates (spec 051 US10): the check at start, a manual check, and the offer
            crate::commands::library_update::library_update_status,
            crate::commands::library_update::library_update_offer,
            crate::commands::library_update::library_update_check_on_startup,
            crate::commands::library_update::library_update_check,
            crate::commands::library_update::library_update_install_now,
            crate::commands::library_update::library_update_install_on_quit,
        ]
    };
}

/// The tauri-specta builder over the library-shell command list; its export
/// is `apps/desktop-ui/src/api/generated/library-index.ts` (`examples/library_bindings.rs`).
#[must_use]
pub fn library_specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    use tauri_specta::collect_commands;
    let builder = tauri_specta::Builder::<tauri::Wry>::new()
        // As in the legacy builder: `serde_json::Value` is registered as a
        // named type so its self-referential shape is emitted once rather than
        // inlined forever, and 64-bit integers (sizes, counts, revisions) are
        // JSON numbers on this wire, so they export as `number`.
        .dangerously_cast_bigints_to_number()
        .typ::<serde_json::Value>()
        // Events are named by Rust constants, not tauri-specta events. Each
        // name is exported as a constant beside its payload type, so the client
        // takes both from the generated file and writes neither by hand.
        .constant("SCAN_PROGRESS_EVENT", SCAN_PROGRESS_EVENT)
        .constant("ACTIVITY_CHANGED_EVENT", ACTIVITY_CHANGED_EVENT)
        .typ::<desktop_services::jobs::ScanProgressEvent>()
        .constant(
            "MEASUREMENT_PROGRESS_EVENT",
            crate::commands::frame_review::MEASUREMENT_PROGRESS_EVENT,
        )
        .typ::<platevault_core::MeasurementProgress>()
        .constant("IMPORT_HASHING_EVENT", crate::commands::import::IMPORT_HASHING_EVENT)
        .typ::<platevault_core::ImportHashProgress>()
        .constant("NEW_CAPTURES_EVENT", NEW_CAPTURES_EVENT)
        .typ::<contracts_core::captures::NewCaptures>()
        .constant(
            "CLEAN_UP_PROGRESS_EVENT",
            crate::commands::project_wrap_up::CLEAN_UP_PROGRESS_EVENT,
        )
        .typ::<crate::commands::project_wrap_up::CleanUpProgress>()
        .constant("APPLY_WAITING_EVENT", crate::commands::project_apply::APPLY_WAITING_EVENT)
        .typ::<crate::commands::project_apply::ApplyWaiting>()
        .constant(
            "ACTIVITY_RECORDED_EVENT",
            crate::commands::settings_activity::ACTIVITY_RECORDED_EVENT,
        )
        .typ::<platevault_core::ActivityOperation>()
        .constant(
            "NATIVE_QUIT_CONFIRM_EVENT",
            crate::native_shell_surfaces::NATIVE_QUIT_CONFIRM_EVENT,
        )
        .typ::<crate::native_shell_surfaces::NativeQuitRequest>()
        .constant("IMPORT_DEVICES_EVENT", crate::commands::import_devices::IMPORT_DEVICES_EVENT)
        .constant("REMINDER_OPEN_EVENT", crate::library_notifier::REMINDER_OPEN_EVENT)
        .constant("STARTUP_STATUS_EVENT", splash::STARTUP_STATUS_EVENT)
        .constant("STARTUP_STATUS_REQUEST_EVENT", splash::STARTUP_STATUS_REQUEST_EVENT)
        .constant("BOOT_READY_EVENT", splash::BOOT_READY_EVENT)
        // PIX-FR-30: the preview limits the tile IPC enforces, so the webview
        // asks for nothing outside them.
        .constant("PREVIEW_MAX_TILE_SIDE", platevault_core::MAX_TILE_SIDE)
        .constant("PREVIEW_MAX_TILE_LEVEL", platevault_core::MAX_TILE_LEVEL)
        .constant("PREVIEW_THUMBNAIL_SIDE", platevault_core::THUMBNAIL_SIDE)
        .constant("UPDATE_STATUS_EVENT", crate::updater::UPDATE_STATUS_EVENT)
        .constant("UPDATE_OFFER_EVENT", crate::updater::UPDATE_OFFER_EVENT)
        .constant("MIN_LEAD_MINUTES", platevault_core::MIN_LEAD_MINUTES)
        .constant("MAX_LEAD_MINUTES", platevault_core::MAX_LEAD_MINUTES)
        .constant("MAX_TILE_SIDE", platevault_core::MAX_TILE_SIDE)
        .constant("MAX_TILE_LEVEL", platevault_core::MAX_TILE_LEVEL)
        .constant("MAX_SAMPLE_SIDE", platevault_core::MAX_SAMPLE_SIDE)
        .constant(
            "DEFAULT_SPLIT_CENTRE_OFFSET_ARCMIN",
            platevault_core::DEFAULT_SPLIT_CENTRE_OFFSET_ARCMIN,
        )
        .constant("DEFAULT_SPLIT_ROTATION_DEG", platevault_core::DEFAULT_SPLIT_ROTATION_DEG)
        .typ::<splash::StartupStage>()
        .typ::<platevault_model::passband::Passband>()
        .typ::<platevault_model::passband::PassbandEdges>()
        .typ::<platevault_model::passband::StandardLine>()
        .typ::<platevault_model::passband::NamedPassband>()
        .typ::<platevault_model::passband::StandardFilter>()
        .typ::<platevault_model::camera_response::BayerChannel>();
    // Registry constants (ADR 0012): the values live in `platevault_model::registry`.
    let builder = platevault_model::registry::exports()
        .into_iter()
        .fold(builder, |builder, (name, value)| builder.constant(name, value));
    builder.commands(library_commands!(collect_commands))
}

/// Build the shell, open its catalog and run the event loop.
///
/// # Errors
/// Every startup failure: a refused bridge address, invalid provider
/// configuration, an `e2e` build without its data directory or with a refused
/// frontend URL, an unusable data directory, a catalog that cannot be opened
/// (including a foreign or legacy database), reminder subscriptions that
/// cannot be read when the notifier attaches, or the Tauri runtime itself.
/// A removal notice window that Windows refuses is logged, not returned.
#[allow(clippy::too_many_lines)]
pub fn run(launched: LaunchedApp) -> Result<(), Box<dyn Error>> {
    let provider = provider_config()?;
    #[cfg_attr(not(feature = "e2e"), allow(unused_mut))]
    let mut context = context();
    // One app per catalog, claimed before any window, webview or SQLite
    // handle exists: a second instance shows the refusal and stops here,
    // before Wrap up recovery, Open or Clean up can touch the library.
    // The lock lives until the process exits.
    let probe = StartupProbe::from_env();
    let (data_dir, owner) = claim_startup(&context.config().identifier, |message| {
        probe.refuse(message, native_refusal);
    })?;
    // The `e2e` host opens its own window with this key (`test_host`).
    #[cfg(all(target_os = "macos", not(feature = "e2e")))]
    let keyed_library = match library_store_id(
        &data_dir,
        std::env::var_os(DATA_DIR_ENV).is_some_and(|dir| !dir.is_empty()),
    )? {
        Some(store) => Some((defer_library_window(context.config_mut())?, store)),
        None => None,
    };
    #[cfg(feature = "e2e")]
    let test_window = test_host::configure(&mut context, std::env::var_os(FRONTEND_URL_ENV))?;
    let builder = shell_builder()?;

    // Windows are created when the event loop starts, so the catalog is open
    // and managed before any webview can invoke a command. It opens only once
    // the GUI is built: opening installs the schema and runs recovery, which a
    // launch that fails before then (no display, a refused bridge address or
    // frontend URL) must not do.
    let app = build_host(builder, context, launched, Updater::new)?;
    let catalog = data_dir.join(CATALOG_FILE);
    let library = tauri::async_runtime::block_on(Library::open(&catalog, provider.as_ref()))
        .map_err(|error| format!("cannot open library catalog {}: {error}", catalog.display()))?;
    tracing::info!(
        catalog = %catalog.display(),
        online_provider = provider.is_some(),
        "library catalog opened"
    );
    if probe.hold_after_catalog_open() {
        return Ok(());
    }
    app.manage(managed_data_directory(&data_dir));
    // Managed state holds the lock until the app exits.
    app.manage(owner);
    // A reminder click opens a page (PLAN-FR-06); its answer is in place
    // before the notifier, so a click that relaunched the app is kept.
    app.manage(crate::library_notifier::ReminderOpens::default());
    let handle = app.handle().clone();
    let notifier = crate::library_notifier::platform_notifier(Arc::new(move |open| {
        crate::library_notifier::open_reminder(&handle, open);
    }));
    let clock = Arc::new(platevault_core::notifier::SystemClock);
    tauri::async_runtime::block_on(library.attach_notifier(notifier, clock))
        .map_err(|error| format!("cannot attach the reminder notifier: {error}"))?;
    forward_progress(&app, &library);
    // CLOSE (071): settle what a stop left of Wrap up (an interrupted Clean
    // up, a Trash step, every unsettled archive) through the host Trash (the
    // headless double in an `e2e` build). It can move whole archives, so it
    // runs beside the event loop; until it settles them, a Closing Project
    // stays locked and its operation reserved.
    let trash = WrapUpTrash::host();
    tauri::async_runtime::spawn({
        let library = Arc::clone(&library);
        let trash = trash.get();
        async move {
            match library.recover_wrap_up(trash).await {
                Ok(settled) => tracing::info!(archives = settled.len(), "wrap up recovered"),
                Err(error) => {
                    tracing::error!(%error, "wrap up recovery stopped; the next start resumes it");
                }
            }
        }
    });
    // STO-FR-18: finish a library clean-up a stop interrupted.
    tauri::async_runtime::spawn({
        let library = Arc::clone(&library);
        let trash = trash.get();
        async move {
            if let Err(error) = library.recover_library_cleanups(trash).await {
                tracing::error!(%error, "library clean-up recovery stopped; the next start resumes it");
            }
        }
    });
    // J36 P-CAL3: resume calibration processes a stop left and watch each
    // stacking output folder while the app runs.
    tauri::async_runtime::spawn(crate::commands::calibration_process::watch(Arc::clone(&library)));
    // J38 S5 (F-32): a root that goes away reads Offline, and one that
    // returns reads Available again, with no action from the user.
    tauri::async_runtime::spawn(Arc::clone(&library).watch_location_availability());
    // OUTPUT (RES-FR-01): follow every open Project's `Output/` and
    // `Processing/` while the app runs; its first pass finishes interrupted
    // Copy to Output. It spawns on the runtime, so it starts inside it; Rescan
    // reaches it as managed state, and the exit step below stops it.
    let output_watch = tauri::async_runtime::block_on(async { OutputWatch::start(&library) });
    // New captures in every online Captures location: a start-up walk and a
    // live watcher each (astro-plan-ef440). The task runs on the async
    // runtime, so it starts inside it; the exit step below stops it.
    let captures = tauri::async_runtime::block_on(async { CaptureWatch::start(&library) });
    tauri::async_runtime::spawn(crate::bootstrap::feeds::forward(
        app.handle().clone(),
        NEW_CAPTURES_EVENT,
        NewCapturesFeed::subscribe(&captures),
        |_, error| tracing::error!(%error, "new captures event not delivered"),
    ));
    // Removable import devices (071 STO-IMP-FR-10): a poll of the OS mount
    // table on the async runtime, so it starts inside it; each change of the
    // list is emitted, and the exit step below stops it.
    let devices = tauri::async_runtime::block_on(async { DeviceWatch::start() });
    tauri::async_runtime::spawn(crate::bootstrap::feeds::forward(
        app.handle().clone(),
        crate::commands::import_devices::IMPORT_DEVICES_EVENT,
        desktop_services::channels::Latest::new(devices.subscribe()),
        |_, error| tracing::error!(%error, "import devices event not delivered"),
    ));
    // Every audited settings save announces its Activity row after its commit,
    // whichever command or core path made it.
    let activity_events = ActivityEvents::emitting(app.handle().clone());
    library.catalog().on_settings_edit(activity_events.sink());
    // Plate solving (z463y): the star catalogue downloads on first use, which
    // is this start while the automatic solve is on (the default). An `e2e`
    // build never reaches the network.
    let plate_solve = {
        let installed = Arc::clone(&library);
        let service = platevault_solver_seiza::Service::new(
            data_dir.join("plate-solve"),
            Box::new(move |solver| installed.set_plate_solver(Some(solver))),
        );
        let auto = tauri::async_runtime::block_on(library.workflow_settings())
            .map_or(true, |record| record.settings.plate_solve.auto);
        if auto && !cfg!(feature = "e2e") {
            service.prepare();
        }
        service
    };
    app.manage(plate_solve);
    app.manage(library);
    app.manage(trash);
    app.manage(output_watch);
    app.manage(captures);
    app.manage(devices);
    // Apply's waiting event and Close's Stop (069 PREP-FR-18, 071 STO-FR-08).
    app.manage(ApplyEvents::emitting(app.handle().clone()));
    app.manage(CleanUpEvents::emitting(app.handle().clone()));
    app.manage(CloseRuns::default());
    app.manage(activity_events);
    // The menu bar and tray; Quit asks first while work runs (D-W157).
    crate::native_shell_surfaces::install(app.handle())?;
    // The launch splash's stages and its dismissal on boot-ready (057).
    splash::install(&app);
    // Windows ejects a Captures drive only once discovery's watcher lets go
    // of it (astro-plan-ef440). Without the notices, which `start` logs, the
    // app still starts; only that release is lost.
    #[cfg(windows)]
    let mut eject = crate::eject::EjectNotices::start(app.handle());
    app.run(move |handle, event| {
        // A staged Install on quit holds the quit while it installs.
        crate::updater::on_run_event(handle, &event);
        // Tauri has opened the splash; a keyed library window is built here,
        // before the splash looks for it.
        #[cfg(all(target_os = "macos", not(feature = "e2e")))]
        if let (RunEvent::Ready, Some((window, store))) = (&event, &keyed_library) {
            if let Err(error) = open_library_window(handle, window, *store) {
                tracing::error!(%error, "the library window did not open");
                handle.exit(1);
            }
        }
        if let RunEvent::Ready = event {
            splash::opened(handle);
        }
        // As Tauri opens a configured window once the loop runs, with the
        // webview's data beside the run's catalog.
        #[cfg(feature = "e2e")]
        if let RunEvent::Ready = event {
            if let Err(error) = test_window.open(handle, &data_dir) {
                tracing::error!(%error, "the test host window did not open");
                handle.exit(1);
            }
        }
        // No watcher outlives the app: every OS watch is released before exit.
        if let RunEvent::Exit = event {
            tauri::async_runtime::block_on(handle.state::<OutputWatch>().shutdown());
            tauri::async_runtime::block_on(handle.state::<CaptureWatch>().shutdown());
            tauri::async_runtime::block_on(handle.state::<DeviceWatch>().shutdown());
            // Once discovery is stopping, a removal request that waited on it
            // has returned, so dropping the notices never waits on one.
            #[cfg(windows)]
            drop(eject.take());
        }
    });
    Ok(())
}

/// Build the app from `builder` and `context`, then manage the settings store
/// and start the updates; `run` gets its app only from here, and `build` makes
/// the updater (see [`crate::updater::register`]).
///
/// # Errors
///
/// The Tauri runtime refuses to build, or the settings store's directory
/// cannot be found.
pub fn build_host<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    context: tauri::Context<R>,
    launched: LaunchedApp,
    build: impl FnOnce(
        UpdaterConfig,
        crate::updater::TauriHost<R>,
        ActiveLocale,
    ) -> Result<Updater, desktop_services::update::UpdateError>,
) -> Result<tauri::App<R>, Box<dyn Error>> {
    let app = builder.build(context)?;
    // Appearance (D-W166): PlateVault's per-user settings store, outside every
    // library. It is managed before any window opens, and each window's first
    // frame paints with it (`FirstFrame`). It is only read here; the catalog
    // opens after.
    let preferences = PreferenceStore::open(preferences_path(&app)?);
    start_updates(app.handle(), preferences.view().preferences.language, launched, build);
    app.manage(Arc::new(preferences));
    Ok(app)
}

/// Start the signed updater and its offer as the legacy shell does
/// (`plugins.updater` in this shell's config); without a usable feed the
/// update commands answer `provider_unavailable`. Its text follows the
/// `language` stored at start.
// shortcut: a language change takes effect for update text at the next start;
// pass the active locale here once the library host keeps one.
fn start_updates<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    language: Language,
    launched: LaunchedApp,
    build: impl FnOnce(
        UpdaterConfig,
        crate::updater::TauriHost<R>,
        ActiveLocale,
    ) -> Result<Updater, desktop_services::update::UpdateError>,
) {
    let locale = ActiveLocale::new();
    locale.set_locale(language.as_str());
    let identity =
        AppIdentity { identifier: app.config().identifier.clone(), development: tauri::is_dev() };
    let notifier = Notifier::new(&identity, locale.clone());
    crate::updater::register(app, notifier, locale, &identity, launched, build);
}

/// Forward scan, measurement and import hashing progress from `library` to the
/// webview as events; a delivery failure is logged, not returned.
fn forward_progress(app: &tauri::App, library: &Arc<Library>) {
    tauri::async_runtime::spawn(crate::bootstrap::feeds::forward(
        app.handle().clone(),
        SCAN_PROGRESS_EVENT,
        ScanProgressFeed::subscribe(Arc::clone(library)),
        |event, error| {
            tracing::error!(
                operation = %event.operation_id(),
                %error,
                "scan progress event not delivered"
            );
        },
    ));
    tauri::async_runtime::spawn(crate::bootstrap::feeds::forward(
        app.handle().clone(),
        ACTIVITY_CHANGED_EVENT,
        ActivityChangedFeed::subscribe(library),
        |id, error| tracing::error!(%id, %error, "activity changed event not delivered"),
    ));
    tauri::async_runtime::spawn(crate::bootstrap::feeds::forward(
        app.handle().clone(),
        crate::commands::frame_review::MEASUREMENT_PROGRESS_EVENT,
        MeasurementProgressFeed::subscribe(Arc::clone(library)),
        |progress, error| {
            tracing::error!(
                run = %progress.operation_id,
                %error,
                "measurement progress event not delivered"
            );
        },
    ));
    tauri::async_runtime::spawn(crate::bootstrap::feeds::forward(
        app.handle().clone(),
        crate::commands::import::IMPORT_HASHING_EVENT,
        ImportHashingFeed::subscribe(library),
        |progress, error| {
            tracing::error!(
                import = ?progress.import_id,
                %error,
                "import hashing event not delivered"
            );
        },
    ));
}

/// The launch splash (spec 057 FR-003, FR-006, FR-009).
///
/// Tauri opens [`SPLASH_WINDOW`] and the hidden [`LIBRARY_WINDOW`] when the
/// event loop starts. The splash shows the startup stage it is at, as
/// [`STARTUP_STATUS_EVENT`]; a stage only moves forward, and the splash asks
/// for the current one with [`STARTUP_STATUS_REQUEST_EVENT`] once it listens,
/// so a stage emitted before it loaded still reaches it. When desktop-ui
/// emits [`BOOT_READY_EVENT`] after its first frame, the library window shows
/// and the splash closes, with no minimum display time (astro-plan-kyo7.33).
/// A boot-ready that never comes shows the library window after
/// [`FALLBACK`], so the user is never left behind the splash.
///
/// [`SPLASH_WINDOW`]: splash::SPLASH_WINDOW
/// [`LIBRARY_WINDOW`]: splash::LIBRARY_WINDOW
/// [`STARTUP_STATUS_EVENT`]: splash::STARTUP_STATUS_EVENT
/// [`STARTUP_STATUS_REQUEST_EVENT`]: splash::STARTUP_STATUS_REQUEST_EVENT
/// [`BOOT_READY_EVENT`]: splash::BOOT_READY_EVENT
/// [`FALLBACK`]: splash::FALLBACK
pub mod splash {
    use std::ffi::OsStr;
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    use serde::Serialize;
    use tauri::webview::{PageLoadEvent, PageLoadPayload};
    use tauri::{AppHandle, Emitter, Listener, Manager, Runtime, Webview, Wry};

    /// The splash window's label (`library/tauri.conf.json`).
    pub const SPLASH_WINDOW: &str = "library-splash";
    /// The library window's label.
    pub const LIBRARY_WINDOW: &str = "library";
    /// The startup stage, emitted to the splash; the payload is a [`StartupStage`].
    pub const STARTUP_STATUS_EVENT: &str = "library_startup_status";
    /// The splash asks for the current stage once it listens.
    pub const STARTUP_STATUS_REQUEST_EVENT: &str = "library_startup_status_request";
    /// desktop-ui has painted its first frame: show it and close the splash.
    pub const BOOT_READY_EVENT: &str = "library_boot_ready";
    /// How long after the windows open the splash waits for boot-ready.
    pub const FALLBACK: Duration = Duration::from_secs(15);
    /// Test override of [`FALLBACK`] in milliseconds, read only in debug builds.
    pub const FALLBACK_ENV: &str = "PV_SPLASH_FALLBACK_MS";

    /// A real startup stage, in the order they happen.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, specta::Type)]
    #[serde(rename_all = "snake_case")]
    pub enum StartupStage {
        /// The library is open; its window is being created.
        OpeningWindow,
        /// The library window is starting up.
        LoadingInterface,
        /// The interface has loaded and is drawing its first page.
        StartingInterface,
    }

    /// Where the splash is: the latest stage, and whether it was dismissed.
    #[derive(Debug, Default)]
    struct Progress {
        stage: Option<StartupStage>,
        dismissed: bool,
    }

    impl Progress {
        /// Move to `stage`; false when it is not later than the current one or
        /// the splash is gone, so a stage never repeats or goes back.
        fn advance(&mut self, stage: StartupStage) -> bool {
            if self.dismissed || self.stage >= Some(stage) {
                return false;
            }
            self.stage = Some(stage);
            true
        }

        /// True only for the first dismissal.
        fn dismiss(&mut self) -> bool {
            !std::mem::replace(&mut self.dismissed, true)
        }
    }

    #[derive(Default)]
    struct Splash(Mutex<Progress>);

    impl Splash {
        fn with<T>(&self, f: impl FnOnce(&mut Progress) -> T) -> T {
            f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
        }
    }

    /// [`FALLBACK_ENV`]'s delay; unset, empty or not a whole number of
    /// milliseconds is [`FALLBACK`].
    #[must_use]
    pub fn fallback_after(raw: Option<&OsStr>) -> Duration {
        raw.and_then(OsStr::to_str)
            .and_then(|ms| ms.trim().parse::<u64>().ok())
            .map_or(FALLBACK, Duration::from_millis)
    }

    /// Manage the splash's state and listen for boot-ready and the splash's
    /// request for the current stage. Call before the event loop starts.
    pub fn install<R: Runtime>(app: &tauri::App<R>) {
        app.manage(Splash::default());
        let handle = app.handle().clone();
        app.listen_any(BOOT_READY_EVENT, move |_| {
            dismiss(&handle);
        });
        let handle = app.handle().clone();
        app.listen_any(STARTUP_STATUS_REQUEST_EVENT, move |_| {
            let current = handle
                .try_state::<Splash>()
                .and_then(|splash| splash.with(|p| p.stage.filter(|_| !p.dismissed)));
            if let Some(stage) = current {
                emit(&handle, stage);
            }
        });
    }

    /// The windows are open: report the stage and arm the fallback.
    pub fn opened<R: Runtime>(handle: &AppHandle<R>) {
        advance(handle, StartupStage::OpeningWindow);
        let wait = if cfg!(debug_assertions) {
            fallback_after(std::env::var_os(FALLBACK_ENV).as_deref())
        } else {
            FALLBACK
        };
        arm_fallback(handle, wait);
    }

    /// Dismiss the splash after `wait` if boot-ready has not.
    fn arm_fallback<R: Runtime>(handle: &AppHandle<R>, wait: Duration) {
        let handle = handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            if dismiss(&handle) {
                tracing::warn!(?wait, "no boot-ready from the interface; the splash closed anyway");
            }
        });
    }

    /// The library window's page load is a startup stage.
    pub fn on_page_load(webview: &Webview<Wry>, payload: &PageLoadPayload<'_>) {
        if webview.label() != LIBRARY_WINDOW {
            return;
        }
        let stage = match payload.event() {
            PageLoadEvent::Started => StartupStage::LoadingInterface,
            PageLoadEvent::Finished => StartupStage::StartingInterface,
        };
        advance(webview.app_handle(), stage);
    }

    fn advance<R: Runtime>(handle: &AppHandle<R>, stage: StartupStage) {
        let moved =
            handle.try_state::<Splash>().is_some_and(|splash| splash.with(|p| p.advance(stage)));
        if moved {
            emit(handle, stage);
        }
    }

    fn emit<R: Runtime>(handle: &AppHandle<R>, stage: StartupStage) {
        if let Err(error) = handle.emit_to(SPLASH_WINDOW, STARTUP_STATUS_EVENT, stage) {
            tracing::error!(%error, ?stage, "startup status not delivered to the splash");
        }
    }

    /// Show the library window and close the splash, once; true the first time.
    fn dismiss<R: Runtime>(handle: &AppHandle<R>) -> bool {
        let first =
            handle.try_state::<Splash>().is_some_and(|splash| splash.with(Progress::dismiss));
        if !first {
            return false;
        }
        show_library(handle);
        close_splash(handle);
        true
    }

    fn show_library<R: Runtime>(handle: &AppHandle<R>) {
        let Some(library) = handle.get_webview_window(LIBRARY_WINDOW) else {
            return;
        };
        #[cfg(test)]
        tests::record(handle, |seen| seen.shown = true);
        for result in [library.show(), library.set_focus()] {
            if let Err(error) = result {
                tracing::error!(%error, "the library window could not be shown");
            }
        }
    }

    /// `destroy`, not `close`: a close request asks to quit the app.
    fn close_splash<R: Runtime>(handle: &AppHandle<R>) {
        if let Some(splash) = handle.get_webview_window(SPLASH_WINDOW) {
            #[cfg(test)]
            tests::record(handle, |seen| seen.closed = true);
            if let Err(error) = splash.destroy() {
                tracing::error!(%error, "the splash window could not be closed");
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use std::ffi::OsStr;
        use std::time::Duration;

        use super::{
            arm_fallback, fallback_after, install, Progress, StartupStage, BOOT_READY_EVENT,
            FALLBACK, LIBRARY_WINDOW, SPLASH_WINDOW,
        };
        use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
        use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

        /// The window actions the hand-over took. The mock runtime's `show`
        /// and `destroy` change nothing a test can read, so the shell notes
        /// each call here.
        #[derive(Default)]
        pub(super) struct Seen {
            pub shown: bool,
            pub closed: bool,
        }

        pub(super) fn record<R: tauri::Runtime>(
            handle: &tauri::AppHandle<R>,
            note: impl FnOnce(&mut Seen),
        ) {
            if let Some(seen) = handle.try_state::<std::sync::Mutex<Seen>>() {
                note(&mut seen.lock().expect("seen lock"));
            }
        }

        /// A mock app with the visible splash and the hidden library window.
        fn app_with_windows() -> tauri::App<MockRuntime> {
            let app = mock_builder().build(mock_context(noop_assets())).expect("mock app");
            install(&app);
            app.manage(std::sync::Mutex::new(Seen::default()));
            for (label, visible) in [(SPLASH_WINDOW, true), (LIBRARY_WINDOW, false)] {
                WebviewWindowBuilder::new(&app, label, WebviewUrl::App("index.html".into()))
                    .visible(visible)
                    .build()
                    .expect("window");
            }
            app
        }

        /// Wait up to two seconds for `done`; the mock runtime applies window
        /// changes on its own thread.
        fn eventually(mut done: impl FnMut() -> bool) -> bool {
            for _ in 0..200 {
                if done() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            done()
        }

        /// The hand-over ran: the library window was shown and the splash
        /// closed. Skipping `show_library` or `close_splash` fails this.
        fn handed_over(app: &tauri::App<MockRuntime>) -> bool {
            eventually(|| {
                let seen = app.state::<std::sync::Mutex<Seen>>();
                let seen = seen.lock().expect("seen lock");
                seen.shown && seen.closed
            })
        }

        /// Boot-ready closes the splash and keeps the library window.
        #[test]
        fn boot_ready_closes_the_splash() {
            let app = app_with_windows();
            assert!(!app.state::<super::Splash>().with(|p| p.dismissed), "dismissed at start");
            app.handle().emit(BOOT_READY_EVENT, ()).expect("emit");
            assert!(handed_over(&app), "boot-ready did not hand over");
        }

        /// With no boot-ready the fallback does the same hand-over.
        #[test]
        fn the_fallback_hands_over_when_no_boot_ready_comes() {
            let app = app_with_windows();
            arm_fallback(app.handle(), Duration::from_millis(50));
            assert!(handed_over(&app), "the fallback did not hand over");
        }

        /// Stages only move forward, and none follows the dismissal.
        #[test]
        fn a_stage_moves_forward_once_and_stops_at_dismissal() {
            let mut progress = Progress::default();
            assert!(progress.advance(StartupStage::OpeningWindow));
            assert!(progress.advance(StartupStage::LoadingInterface));
            assert!(!progress.advance(StartupStage::LoadingInterface), "a stage repeats");
            assert!(!progress.advance(StartupStage::OpeningWindow), "a stage went back");
            assert_eq!(progress.stage, Some(StartupStage::LoadingInterface));
            assert!(progress.dismiss());
            assert!(!progress.dismiss(), "dismissed twice");
            assert!(!progress.advance(StartupStage::StartingInterface), "a stage after dismissal");
        }

        /// The stage names the splash reads.
        #[test]
        fn stages_serialise_in_snake_case() {
            let names = [
                StartupStage::OpeningWindow,
                StartupStage::LoadingInterface,
                StartupStage::StartingInterface,
            ]
            .map(|stage| serde_json::to_string(&stage).expect("serialise"));
            assert_eq!(
                names,
                ["\"opening_window\"", "\"loading_interface\"", "\"starting_interface\""]
            );
        }

        /// The test override shortens the fallback; anything else keeps it.
        #[test]
        fn the_override_sets_the_fallback_in_milliseconds() {
            assert_eq!(fallback_after(Some(OsStr::new("250"))), Duration::from_millis(250));
            assert_eq!(fallback_after(Some(OsStr::new(" 0 "))), Duration::ZERO);
            for kept in [None, Some(""), Some("soon"), Some("-5"), Some("1.5")] {
                assert_eq!(fallback_after(kept.map(OsStr::new)), FALLBACK, "{kept:?}");
            }
        }
    }
}

/// The shell's commands, native menu routing and plugins.
///
/// # Errors
/// A refused bridge address or base port (`dev-tools` only).
#[cfg_attr(not(feature = "dev-tools"), allow(clippy::unnecessary_wraps))] // only the dev bridge can fail
fn shell_builder() -> Result<tauri::Builder<tauri::Wry>, String> {
    use tauri::generate_handler;
    // `generate_handler!` expands to a non-capturing closure; the fn type fixes its runtime.
    let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = library_commands!(generate_handler);
    #[cfg(feature = "e2e")]
    let handler = crate::commands::e2e_window::with_e2e_commands(handler);
    let builder = tauri::Builder::default()
        .invoke_handler(handler)
        .on_menu_event(|app, event| {
            crate::native_shell_surfaces::on_menu(app, event.id().as_ref());
        })
        .on_window_event(crate::native_shell_surfaces::on_window_event)
        .on_page_load(splash::on_page_load);
    // The planning handlers call these through their Rust APIs, which need no
    // grant; window `library` holds only `capabilities/library.json`.
    let builder = builder.plugin(tauri_plugin_dialog::init()).plugin(tauri_plugin_opener::init());
    // The stored appearance, handed to each webview before its page loads.
    let builder = builder.plugin(crate::commands::appearance::FirstFrame::new());
    #[cfg(feature = "dev-tools")]
    let builder = {
        let [bridge, endpoint] = dev_bridge(
            std::env::var(BRIDGE_BIND_ENV).ok().as_deref(),
            std::env::var(BRIDGE_PORT_ENV).ok().as_deref(),
        )?;
        builder.plugin(bridge).plugin(endpoint)
    };
    // The WebDriver server the tauri-webdriver proxy drives. It binds loopback
    // (`TAURI_WEBDRIVER_PORT`, default 4445) and needs no capability grant.
    #[cfg(feature = "e2e")]
    let builder = builder.plugin(tauri_plugin_webdriver::init());
    Ok(builder)
}

// Tauri reads only a canonically named config: given `tauri.library.conf.json`
// it silently embedded the sibling legacy `tauri.conf.json`, splash window
// included. Each shell config therefore lives in its own directory.
// `test = true` only skips the dev-mode macOS `Info.plist` embed. That embed
// defines the global `_EMBED_INFO_PLIST` symbol, and the legacy context in this
// crate already defines it, so a second embed fails to link.
#[cfg(feature = "dev-tools")]
fn context() -> tauri::Context {
    tauri::generate_context!("library-dev/tauri.conf.json", test = true)
}

#[cfg(not(feature = "dev-tools"))]
fn context() -> tauri::Context {
    tauri::generate_context!("library/tauri.conf.json", test = true)
}

/// Resolve the data directory and claim its catalog, before any GUI exists.
/// `refuse` shows the refusal to the user and runs only when another app
/// already owns the catalog.
///
/// # Errors
/// The data directory cannot be resolved or created, another app owns the
/// catalog (the message `refuse` was given), or the lock cannot be taken.
pub fn claim_startup(
    identifier: &str,
    refuse: impl FnOnce(&str),
) -> Result<(PathBuf, CatalogOwner), Box<dyn Error>> {
    let dir = data_dir(identifier)?;
    match CatalogOwner::claim(&dir) {
        Ok(owner) => Ok((dir, owner)),
        Err(message) => {
            refuse(&message);
            Err(message.into())
        }
    }
}

/// The user-facing refusal: a native message box, which needs no event loop
/// and works where the Windows release hides the console. Without a display
/// it shows nothing and returns; `run` then logs the refusal and the process
/// exits non-zero.
fn native_refusal(message: &str) {
    #[cfg(target_os = "linux")]
    {
        if gtk::init().is_err() {
            tracing::error!(%message, "no display for the refusal message");
            return;
        }
        let dialog = refusal_dialog(message);
        gtk::prelude::DialogExt::run(&dialog);
        gtk::prelude::WidgetExt::hide(&dialog);
    }
    #[cfg(any(target_os = "macos", windows))]
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("PlateVault")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    tracing::error!(%message, "no native refusal message on this platform");
}

/// The Linux refusal box. gtk-rs passes `message` through a fixed `"%s"`
/// format, so a `%` in the catalog path shows as written. Needs `gtk::init`.
#[cfg(target_os = "linux")]
fn refusal_dialog(message: &str) -> gtk::MessageDialog {
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Error,
        gtk::ButtonsType::Ok,
        message,
    );
    gtk::prelude::GtkWindowExt::set_title(&dialog, "PlateVault");
    dialog
}

/// Test seam of the two-process startup test, read only in debug builds.
/// With `PV_STARTUP_PROBE=<dir>` set, `run` writes the refusal to
/// `<dir>/refused-<pid>` instead of showing it, and once the GUI is built and
/// the catalog open writes `<dir>/opened-<pid>`, waits until `<dir>/release`
/// exists (at most two minutes) and returns before the event loop starts.
/// The catalog open itself is recorded by the catalog
/// (`persistence_library::CATALOG_OPEN_PROBE_ENV`), not here.
struct StartupProbe(Option<PathBuf>);

/// The probe's environment variable; see [`StartupProbe`].
pub const STARTUP_PROBE_ENV: &str = "PV_STARTUP_PROBE";

impl StartupProbe {
    fn from_env() -> Self {
        if cfg!(debug_assertions) {
            Self(std::env::var_os(STARTUP_PROBE_ENV).filter(|v| !v.is_empty()).map(PathBuf::from))
        } else {
            Self(None)
        }
    }

    fn mark(&self, name: &str, text: &str) -> Option<PathBuf> {
        let dir = self.0.as_ref()?;
        let path = dir.join(format!("{name}-{}", std::process::id()));
        if let Err(error) = std::fs::write(&path, text) {
            tracing::error!(%error, path = %path.display(), "cannot write the startup probe");
        }
        Some(path)
    }

    fn refuse(&self, message: &str, show: impl FnOnce(&str)) {
        if self.mark("refused", message).is_none() {
            show(message);
        }
    }

    fn hold_after_catalog_open(&self) -> bool {
        let Some(dir) = self.0.as_ref() else { return false };
        self.mark("opened", "");
        let release = dir.join("release");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !release.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        true
    }
}

/// [`DATA_DIR_ENV`] verbatim, else `<user data>/<identifier>/library-rebuild`
/// (where Tauri's `app_data_dir` points), created if absent.
fn data_dir(identifier: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = match data_dir_override(std::env::var_os(DATA_DIR_ENV))? {
        Some(dir) => dir,
        None => dirs::data_dir()
            .ok_or("cannot find the user data directory")?
            .join(identifier)
            .join(DATA_SUBDIR),
    };
    std::fs::create_dir_all(&dir).map_err(|error| {
        format!("cannot create library data directory {}: {error}", dir.display())
    })?;
    Ok(dir)
}

/// The data directory state `run` manages for `library_data_location`; the
/// IPC tests manage the same value.
#[must_use]
pub fn managed_data_directory(path: &std::path::Path) -> DataDirectory {
    DataDirectory::from_path(path)
}

/// The settings store's file: beside the catalog when [`DATA_DIR_ENV`]
/// isolates a run, else in the per-user config directory, which no library
/// shares.
fn preferences_path<R: tauri::Runtime>(app: &tauri::App<R>) -> Result<PathBuf, Box<dyn Error>> {
    let dir = match data_dir_override(std::env::var_os(DATA_DIR_ENV))? {
        Some(dir) => dir,
        None => app.path().app_config_dir()?,
    };
    Ok(dir.join(PREFERENCES_FILE))
}

/// The directory [`DATA_DIR_ENV`] names; unset or empty is none. An `e2e`
/// build has no default: it seeds and resets its catalog, and without
/// `dev-tools` it shares the shipped identifier, so its default would be the
/// catalog of the user's library shell.
fn data_dir_override(raw: Option<OsString>) -> Result<Option<PathBuf>, String> {
    match raw.filter(|dir| !dir.is_empty()) {
        Some(dir) => Ok(Some(PathBuf::from(dir))),
        None if cfg!(feature = "e2e") => {
            Err(format!("an `e2e` build opens only an isolated catalog; set {DATA_DIR_ENV}"))
        }
        None => Ok(None),
    }
}

/// [`FRONTEND_URL_ENV`]'s URL; unset or blank is none. Anything else must be
/// an `http` or `https` URL on `localhost` or a loopback address: the window's
/// grants follow the page it loads, so a remote page would reach every
/// command handler.
#[cfg(any(test, feature = "e2e"))]
fn loopback_frontend(raw: Option<OsString>) -> Result<Option<tauri::Url>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.into_string().map_err(|_| format!("{FRONTEND_URL_ENV} is not valid UTF-8"))?;
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let refused = |why: String| {
        format!("{FRONTEND_URL_ENV}={raw:?} {why}; the test host loads a loopback frontend only")
    };
    let url = tauri::Url::parse(raw).map_err(|error| refused(format!("is not a URL ({error})")))?;
    let loopback = match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    if matches!(url.scheme(), "http" | "https") && loopback {
        Ok(Some(url))
    } else {
        Err(refused("is not an http(s) loopback URL".to_owned()))
    }
}

/// The name space of [`webview_store_id`]'s name-based UUIDs.
#[cfg(any(test, target_os = "macos"))]
const WEBVIEW_STORE_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x8c3e_6a1f_2b4d_4e7a_9f10_3c5b_7d2e_0a61);

/// The macOS webview data store of the data directory `data_dir`: a
/// name-based UUID of its canonical path. Each test run's directory gets its
/// own store, and one directory always gets the same store.
///
/// # Errors
/// `data_dir` cannot be resolved to a canonical path.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn webview_store_id(data_dir: &std::path::Path) -> std::io::Result<[u8; 16]> {
    let canonical = std::fs::canonicalize(data_dir)?;
    Ok(uuid::Uuid::new_v5(&WEBVIEW_STORE_NAMESPACE, canonical.as_os_str().as_encoded_bytes())
        .into_bytes())
}

/// The macOS webview store for the library window: the one
/// [`webview_store_id`] names for `data_dir`, only when [`DATA_DIR_ENV`] names
/// the catalog (`overridden`). `WKWebView` keeps one default store per app
/// identifier, so without a key a fresh data directory still reads the last
/// run's UI state (`localStorage`: walk state, language, appearance;
/// astro_plan-5gykq). With no override, which is every real user, the default
/// store stays, so saved preferences need no migration. macOS before 14 has no
/// named stores and keeps using the default one.
///
/// # Errors
/// `data_dir` cannot be resolved to a canonical path.
#[cfg(any(test, all(target_os = "macos", not(feature = "e2e"))))]
fn library_store_id(
    data_dir: &std::path::Path,
    overridden: bool,
) -> std::io::Result<Option<[u8; 16]>> {
    if overridden {
        webview_store_id(data_dir).map(Some)
    } else {
        Ok(None)
    }
}

/// Take the library window out of Tauri's config-driven creation and return
/// its config. tauri-runtime 2.12.1 builds config-declared windows from
/// `WindowConfig` without reading `data_store_identifier`, so the store key
/// only applies when the window is built in code ([`open_library_window`]).
///
/// # Errors
/// The config declares no library window.
#[cfg(any(test, all(target_os = "macos", not(feature = "e2e"))))]
fn defer_library_window(
    config: &mut tauri::utils::config::Config,
) -> Result<tauri::utils::config::WindowConfig, String> {
    let window = config
        .app
        .windows
        .iter_mut()
        .find(|w| w.label == splash::LIBRARY_WINDOW)
        .ok_or("the library shell config declares no library window")?;
    window.create = false;
    Ok(window.clone())
}

/// Build the deferred library window with its webview in `store`. Call it on
/// [`RunEvent::Ready`], before the splash looks for the window.
#[cfg(all(target_os = "macos", not(feature = "e2e")))]
fn open_library_window(
    handle: &tauri::AppHandle,
    window: &tauri::utils::config::WindowConfig,
    store: [u8; 16],
) -> tauri::Result<()> {
    tauri::WebviewWindowBuilder::from_config(handle, window)?
        .data_store_identifier(store)
        .build()?;
    Ok(())
}

/// The `e2e` test host's frontend and window.
#[cfg(feature = "e2e")]
mod test_host {
    use std::ffi::OsString;
    use std::path::Path;

    use tauri::utils::config::WindowConfig;
    use tauri::WebviewWindowBuilder;

    use super::{loopback_frontend, FRONTEND_URL_ENV, WEBVIEW_SUBDIR};

    /// The library window, held back from Tauri's own start-up creation.
    pub(super) struct TestWindow(WindowConfig);

    /// Load [`FRONTEND_URL_ENV`]'s frontend, if set, instead of `devUrl`, and
    /// hold the library window back so [`TestWindow::open`] chooses its data.
    /// The test host opens no splash: the `WebDriver` session attaches to the
    /// first window it finds, which must be the library window, shown at once.
    pub(super) fn configure(
        context: &mut tauri::Context,
        frontend: Option<OsString>,
    ) -> Result<TestWindow, String> {
        let config = context.config_mut();
        if let Some(url) = loopback_frontend(frontend)? {
            // A bundled build embeds its frontend and never reads `devUrl`, so
            // it would ignore the override and test another frontend.
            if !tauri::is_dev() {
                return Err(format!(
                    "{FRONTEND_URL_ENV} needs a development build; this build embeds its frontend"
                ));
            }
            config.build.dev_url = Some(url);
        }
        config.app.windows.retain(|window| window.label != super::splash::SPLASH_WINDOW);
        let [window] = config.app.windows.as_mut_slice() else {
            return Err(
                "the library shell config must declare one window besides the splash".to_owned()
            );
        };
        window.create = false;
        window.visible = true;
        Ok(TestWindow(window.clone()))
    }

    impl TestWindow {
        /// Open the window from its config with the webview's data kept by
        /// the run's data directory `data_dir`. `WebView2` and `WebKitGTK`
        /// keep it in [`WEBVIEW_SUBDIR`]. The macOS webview takes no
        /// directory, so it gets the data store [`super::webview_store_id`]
        /// names; macOS before 14 has no such stores and falls back to the
        /// default one under `HOME`.
        pub(super) fn open(&self, handle: &tauri::AppHandle, data_dir: &Path) -> tauri::Result<()> {
            let builder = WebviewWindowBuilder::from_config(handle, &self.0)?
                .data_directory(data_dir.join(WEBVIEW_SUBDIR));
            #[cfg(target_os = "macos")]
            let builder = builder.data_store_identifier(super::webview_store_id(data_dir)?);
            builder.build()?;
            Ok(())
        }
    }
}

/// Online provider only when an endpoint is configured; no configuration is
/// the explicit offline state, not a startup error.
fn provider_config() -> Result<Option<SimbadConfig>, String> {
    match std::env::var(SIMBAD_ENDPOINT_ENV) {
        Ok(endpoint) if !endpoint.trim().is_empty() => Ok(Some(SimbadConfig {
            endpoint: endpoint.trim().to_owned(),
            ..SimbadConfig::default()
        })),
        Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(format!("{SIMBAD_ENDPOINT_ENV} is not valid UTF-8"))
        }
    }
}

/// The unauthenticated MCP bridge reaches every command handler, so it binds
/// loopback whatever the environment says. [`BRIDGE_PORT_ENV`] picks its port
/// (see [`crate::mcp_bridge_endpoint::requested_port`]). The second plugin
/// proves which port this process serves before it reports it, and exits
/// nonzero when none does.
#[cfg(feature = "dev-tools")]
fn dev_bridge(
    requested_bind: Option<&str>,
    requested_port: Option<&str>,
) -> Result<[tauri::plugin::TauriPlugin<tauri::Wry>; 2], String> {
    let bind = loopback_bind(requested_bind)?;
    let port = crate::mcp_bridge_endpoint::requested_port(requested_port, bind)?;
    let mut config = tauri_plugin_mcp_bridge::Config::new(&bind.to_string());
    config.base_port = port.base();
    tracing::info!(%bind, ?port, "MCP bridge starting (library shell, loopback only)");
    Ok([
        tauri_plugin_mcp_bridge::init_with_config(config),
        crate::mcp_bridge_endpoint::plugin(
            crate::mcp_bridge_endpoint::Addresses { local: bind, remote: None },
            port,
        ),
    ])
}

/// Unset or blank means `127.0.0.1`; anything else must be an IPv4 loopback
/// literal. IPv6 is refused because the plugin binds `"{addr}:{port}"`, which
/// cannot spell an IPv6 socket address.
#[cfg(feature = "dev-tools")]
fn loopback_bind(requested: Option<&str>) -> Result<Ipv4Addr, String> {
    let Some(raw) = requested.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(Ipv4Addr::LOCALHOST);
    };
    match raw.parse::<Ipv4Addr>() {
        Ok(addr) if addr.is_loopback() => Ok(addr),
        _ => Err(format!(
            "{BRIDGE_BIND_ENV}={raw:?} is not an IPv4 loopback address; the library shell \
             binds its development bridge to loopback only"
        )),
    }
}

#[cfg(all(test, feature = "dev-tools"))]
mod tests {
    use std::net::Ipv4Addr;

    use super::loopback_bind;

    /// Only IPv4 loopback literals pass. Unspecified, private, IPv6 (including
    /// `::1` and v4-mapped loopback), hostnames and socket addresses are refused.
    #[test]
    fn bridge_binds_ipv4_loopback_only() {
        for unset in [None, Some(""), Some("   ")] {
            assert_eq!(loopback_bind(unset), Ok(Ipv4Addr::LOCALHOST), "{unset:?}");
        }
        assert_eq!(loopback_bind(Some(" 127.0.0.2 ")), Ok(Ipv4Addr::new(127, 0, 0, 2)));
        for refused in [
            "0.0.0.0",
            "192.168.1.20",
            "::1",
            "::ffff:127.0.0.1",
            "localhost",
            "127.0.0.1:9223",
            "127.000.000.001",
        ] {
            assert!(loopback_bind(Some(refused)).is_err(), "{refused} must be refused");
        }
    }
}

/// The generated client calls only what [`run`] registers: each
/// `__TAURI_INVOKE` name in the export is a handler of `library_commands!`,
/// and each handler has its call. A `#[specta::specta(rename = …)]` would give
/// the client a name Tauri never registered.
#[cfg(test)]
mod registry {
    use std::collections::BTreeSet;

    macro_rules! handler_paths {
        ($($handler:path),* $(,)?) => {
            [$(stringify!($handler)),*]
        };
    }

    #[test]
    fn generated_calls_reach_only_registered_handlers() {
        let registered: BTreeSet<&str> = library_commands!(handler_paths)
            .into_iter()
            .map(|path| path.rsplit("::").next().unwrap_or(path).trim())
            .collect();
        // The committed export: `task check-generated` regenerates it from
        // `library_specta_builder` and fails when it differs, so this test
        // only compares it with the registry.
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../desktop-ui/src/api/generated/library-index.ts"
        ))
        .expect("read the committed library-shell bindings");
        // `__TAURI_INVOKE("name"…)`, or `__TAURI_INVOKE<T>("name")` for a
        // command that cannot fail; the import line names no command.
        let invoked: BTreeSet<&str> = source
            .split("__TAURI_INVOKE")
            .filter_map(|call| {
                let call = match call.strip_prefix('<') {
                    Some(generic) => &generic[generic.find(">(\"")? + 1..],
                    None => call,
                };
                call.strip_prefix("(\"")?.split('"').next()
            })
            .collect();
        assert!(!registered.is_empty(), "the registry lists no handler");
        let unregistered: Vec<_> = invoked.difference(&registered).collect();
        let uncalled: Vec<_> = registered.difference(&invoked).collect();
        assert!(
            unregistered.is_empty() && uncalled.is_empty(),
            "the client invokes unregistered {unregistered:?}; no client call for {uncalled:?}"
        );
        for exposed in [
            "library_reveal",
            "project_dismiss_processing_master",
            "project_processing_masters_list",
            "project_restore_processing_master",
            "library_update_check",
            "library_update_check_on_startup",
            "library_update_install_now",
            "library_update_install_on_quit",
            "library_update_offer",
            "library_update_status",
        ] {
            assert!(registered.contains(exposed), "the library client lacks {exposed}");
        }
    }
}

/// The `e2e` test host's inputs: its data directory, its macOS webview data
/// store and its frontend URL.
#[cfg(test)]
mod test_host_inputs {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::{
        context, data_dir_override, defer_library_window, library_store_id, loopback_frontend,
        webview_store_id,
    };
    use crate::library_shell::splash::{LIBRARY_WINDOW, SPLASH_WINDOW};

    /// With a data directory named, the library window's store is that
    /// directory's and no other; with none, the default store stays.
    #[test]
    fn a_named_data_directory_keys_the_library_windows_store() {
        let run = tempfile::tempdir().expect("run directory");
        let other = tempfile::tempdir().expect("other run directory");
        let keyed = library_store_id(run.path(), true).expect("keyed");
        assert_eq!(keyed, Some(webview_store_id(run.path()).expect("the run's store")));
        assert_ne!(library_store_id(other.path(), true).expect("keyed"), keyed);
        assert_eq!(library_store_id(run.path(), false).expect("unkeyed"), None);
    }

    /// The library window is taken out of config-driven creation (where the
    /// store key is dropped) and the splash is left alone.
    #[test]
    fn the_library_window_is_deferred_and_the_splash_is_not() {
        let mut context = context();
        let window = defer_library_window(context.config_mut()).expect("a library window");
        assert_eq!(window.label, LIBRARY_WINDOW);
        for config in &context.config().app.windows {
            assert_eq!(config.create, config.label == SPLASH_WINDOW, "{}", config.label);
        }
    }

    /// One directory names one store however its path is spelt; another
    /// directory names another, and a missing one names none.
    #[test]
    fn each_data_directory_names_its_own_webview_store() {
        let run = tempfile::tempdir().expect("run directory");
        let other = tempfile::tempdir().expect("other run directory");
        std::fs::create_dir(run.path().join("webview")).expect("webview directory");
        let store = webview_store_id(run.path()).expect("the run's store");
        assert_eq!(webview_store_id(&run.path().join("webview").join("..")).ok(), Some(store));
        assert_ne!(webview_store_id(other.path()).ok(), Some(store));
        assert!(webview_store_id(&run.path().join("missing")).is_err());
    }

    /// Pins the namespace and derivation. The e2e harness asserts the same
    /// literal (`keyed_store_uuid_is_pinned_for_a_fixed_data_dir`).
    #[test]
    #[cfg(unix)] // `/` canonicalizes to a drive-letter path on Windows; the store is macOS-only.
    fn webview_store_id_is_pinned_for_a_fixed_data_dir() {
        let id = webview_store_id(std::path::Path::new("/")).expect("root store");
        assert_eq!(uuid::Uuid::from_bytes(id).to_string(), "ce90c542-9e57-57e9-802d-0b8b1c6b3536");
    }

    /// A named directory is used verbatim. Without one an `e2e` build refuses
    /// to start, and any other build takes the platform default.
    #[test]
    fn only_an_e2e_build_requires_its_data_directory() {
        assert_eq!(
            data_dir_override(Some(OsString::from("/tmp/run"))),
            Ok(Some(PathBuf::from("/tmp/run")))
        );
        for unset in [None, Some(OsString::new())] {
            let resolved = data_dir_override(unset);
            if cfg!(feature = "e2e") {
                assert!(resolved.is_err(), "an e2e build must refuse {resolved:?}");
            } else {
                assert_eq!(resolved, Ok(None));
            }
        }
    }

    /// Unset or blank keeps `devUrl`. Only `http(s)` on `localhost` or a
    /// loopback address passes; private, unspecified, v4-mapped and remote
    /// hosts, other schemes and non-URLs are refused.
    #[test]
    fn the_frontend_override_accepts_loopback_http_only() {
        for unset in [None, Some(""), Some("   ")] {
            assert_eq!(loopback_frontend(unset.map(OsString::from)), Ok(None), "{unset:?}");
        }
        for accepted in [
            "http://127.0.0.1:5180",
            " http://localhost:5180/ ",
            "http://[::1]:5180",
            "https://127.0.0.2:8443/index.html",
        ] {
            let url = loopback_frontend(Some(accepted.into()));
            assert!(matches!(url, Ok(Some(_))), "{accepted} must pass: {url:?}");
        }
        for refused in [
            "http://192.168.1.20:5180",
            "http://0.0.0.0:5180",
            "http://example.com",
            "http://localhost.example.com:5180",
            "http://[::ffff:127.0.0.1]:5180",
            "file:///tmp/dist/index.html",
            "tauri://localhost",
            "127.0.0.1:5180",
            "not a url",
        ] {
            assert!(loopback_frontend(Some(refused.into())).is_err(), "{refused} must be refused");
        }
    }
}

/// The window each library context creates holds `capabilities/library.json`
/// and, with `dev-tools`, the dev bridge. The legacy `default.json` grants its
/// windows more, and none of that reaches the library window.
#[cfg(test)]
mod window_grants {
    use tauri::ipc::Origin;

    use super::context;
    use super::splash::{LIBRARY_WINDOW, SPLASH_WINDOW};

    /// `capabilities/library.json`: the core defaults.
    const LIBRARY: [&str; 1] = ["plugin:event|listen"];
    /// `capabilities/library-splash.json`: the splash listens and asks.
    const SPLASH: [&str; 3] = ["plugin:event|listen", "plugin:event|unlisten", "plugin:event|emit"];
    /// Core defaults the splash does not hold.
    const NOT_SPLASH: [&str; 2] = ["plugin:app|version", "plugin:path|resolve"];
    /// `capabilities/dev/mcp-bridge.json`, compiled in only with `dev-tools`.
    const DEV_BRIDGE: [&str; 3] = [
        "plugin:mcp-bridge|execute_js",
        "plugin:mcp-bridge|execute_command",
        "plugin:mcp-bridge|start_ipc_monitor",
    ];
    /// Granted to the legacy `main` window by `default.json` only.
    const LEGACY_ONLY: [&str; 11] = [
        "plugin:dialog|open",
        "plugin:dialog|save",
        "plugin:dialog|message",
        "plugin:opener|open_path",
        "plugin:opener|reveal_item_in_dir",
        "plugin:webview|create_webview_window",
        "plugin:webview|set_webview_zoom",
        "plugin:window|close",
        "plugin:window|show",
        "plugin:window|set_focus",
        "plugin:window-state|restore_state",
    ];

    #[test]
    fn the_library_window_holds_only_the_library_grants() {
        let mut context = context();
        let windows = &context.config().app.windows;
        let labels: Vec<_> = windows.iter().map(|window| window.label.as_str()).collect();
        assert_eq!(labels, [SPLASH_WINDOW, LIBRARY_WINDOW], "the splash, then the library");
        let label = LIBRARY_WINDOW.to_owned();
        let authority = context.runtime_authority_mut();
        let granted = |command: &str, window: &str| {
            authority.resolve_access(command, window, window, &Origin::Local).is_some()
        };
        for command in SPLASH {
            assert!(granted(command, SPLASH_WINDOW), "the splash must hold {command}");
        }
        for command in NOT_SPLASH.iter().chain(&DEV_BRIDGE).chain(&LEGACY_ONLY) {
            assert!(!granted(command, SPLASH_WINDOW), "the splash must not hold {command}");
        }
        for command in LIBRARY {
            assert!(granted(command, &label), "window {label} must hold {command}");
        }
        for command in DEV_BRIDGE {
            assert_eq!(
                granted(command, &label),
                cfg!(feature = "dev-tools"),
                "window {label}: {command}"
            );
        }
        for command in LEGACY_ONLY {
            assert!(granted(command, "main"), "default.json grants window main {command}");
            assert!(!granted(command, &label), "window {label} must not hold {command}");
        }
    }

    /// The splash opens at once, frameless, from desktop-ui's `splash.html`;
    /// the library window opens hidden and shows on boot-ready (057 FR-001, FR-003).
    #[test]
    fn the_splash_opens_before_the_hidden_library_window() {
        let context = context();
        let windows = &context.config().app.windows;
        let splash = windows.iter().find(|w| w.label == SPLASH_WINDOW).expect("a splash window");
        assert!(splash.create && splash.visible, "the splash must show at launch");
        assert!(!splash.decorations && !splash.resizable, "the splash is a fixed frameless window");
        assert_eq!(splash.url.to_string(), "splash.html");
        let library = windows.iter().find(|w| w.label == LIBRARY_WINDOW).expect("a library window");
        assert!(library.create && !library.visible, "the library window opens hidden");
    }

    /// Both shell configs bundle desktop-ui's build, whose pages announce
    /// `library_boot_ready`; the legacy bundle announces `app:boot-ready`,
    /// which the library host never hears, so a bundled launch would wait out
    /// the fallback.
    #[test]
    fn bundled_launches_load_the_desktop_ui_build() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for config in ["library/tauri.conf.json", "library-dev/tauri.conf.json"] {
            let path = root.join(config);
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("config"))
                    .expect("json");
            let dist = json["build"]["frontendDist"].as_str().expect("frontendDist");
            let dir = path.parent().expect("config directory").join(dist);
            assert!(
                dir.ends_with("../../../desktop-ui/dist"),
                "{config} bundles {dist}, not desktop-ui's build"
            );
            let splash = json["app"]["windows"][0]["url"].as_str().expect("splash url");
            let page = root.join("../../desktop-ui").join(splash);
            assert!(page.is_file(), "{config}: desktop-ui has no {splash}");
        }
    }

    /// The automation host opens the library window alone, shown at once, so
    /// no splash waits on a boot-ready the test frontend never sends.
    #[cfg(feature = "e2e")]
    #[test]
    fn the_automation_host_opens_the_library_alone() {
        let mut context = context();
        super::test_host::configure(&mut context, None).expect("configure");
        let labels: Vec<_> = context.config().app.windows.iter().map(|w| w.label.clone()).collect();
        assert_eq!(labels, [LIBRARY_WINDOW]);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod refusal_tests {
    /// A `%` in the catalog path is shown as written: rfd's GTK backend used
    /// the text as its printf format, so `%s` misprinted and `%n` could
    /// crash. Needs a display; without one it reports the skip, unless
    /// `PV_REQUIRE_DISPLAY` is set (the CI Xvfb step).
    #[test]
    fn a_percent_in_the_path_shows_verbatim() {
        if gtk::init().is_err() {
            assert!(
                std::env::var_os("PV_REQUIRE_DISPLAY").is_none_or(|value| value.is_empty()),
                "PV_REQUIRE_DISPLAY is set but GTK has no display"
            );
            eprintln!("skipped: no display for GTK");
            return;
        }
        let message = "PlateVault is already open for /tmp/a%s%n%d%%/library-rebuild";
        let dialog = super::refusal_dialog(message);
        let shown = gtk::prelude::MessageDialogExt::text(&dialog);
        assert_eq!(shown.as_deref(), Some(message));
    }
}
