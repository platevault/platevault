// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One integration-test binary for this crate. Every other `tests/*.rs` file is
//! a module here, loaded with `#[path]` so it keeps its place and its history.
//! One compile and link step instead of one per file (about 3 CPU-s of link work
//! each, measured on the `app_core` pilot). Each test still runs in its own
//! process under nextest.
//!
//! A new `tests/*.rs` file needs a line here: Cargo no longer discovers it on its
//! own (`autotests = false`), and `scripts/check-test-targets-declared.sh` fails
//! when a file is missing from this list.

#![allow(
    clippy::duplicate_mod,
    reason = "each test file declares its own `mod support;`, as it did when it was its own crate"
)]

#[path = "apply_acceptance_069.rs"]
mod apply_acceptance_069;

#[path = "apply_exfat.rs"]
mod apply_exfat;

#[path = "apply_final_gate.rs"]
mod apply_final_gate;

#[path = "apply_held_ready.rs"]
mod apply_held_ready;

#[path = "apply_noreplace.rs"]
mod apply_noreplace;

#[path = "apply_unresolved.rs"]
mod apply_unresolved;

#[path = "apply_wait.rs"]
mod apply_wait;

#[path = "apply_wait_windows.rs"]
mod apply_wait_windows;

#[path = "archive_destinations.rs"]
mod archive_destinations;

#[path = "calendar.rs"]
mod calendar;

// Its one test is Unix-only: master adoption is unsupported elsewhere.
#[cfg(unix)]
#[path = "calibration_import.rs"]
mod calibration_import;

#[path = "calibration_model.rs"]
mod calibration_model;

#[path = "calibration_process.rs"]
mod calibration_process;

#[path = "calibration_process_library.rs"]
mod calibration_process_library;

#[path = "calibration_rules.rs"]
mod calibration_rules;

#[path = "close_without_result.rs"]
mod close_without_result;

#[path = "content_verify_scan.rs"]
mod content_verify_scan;

#[path = "coverage_probes.rs"]
mod coverage_probes;

#[path = "coverage_probes_r3.rs"]
mod coverage_probes_r3;

#[path = "coverage_rule.rs"]
mod coverage_rule;

#[path = "custody.rs"]
mod custody;

#[path = "custody_smb.rs"]
mod custody_smb;

#[path = "duplicate_scan.rs"]
mod duplicate_scan;

#[path = "f17_load.rs"]
mod f17_load;

#[path = "firstrun_no_criteria.rs"]
mod firstrun_no_criteria;

#[path = "folder_browse.rs"]
mod folder_browse;

#[path = "frame_display.rs"]
mod frame_display;

#[path = "frame_review.rs"]
mod frame_review;

#[path = "frame_review_intake.rs"]
mod frame_review_intake;

#[path = "frame_review_model.rs"]
mod frame_review_model;

#[path = "frame_review_stars.rs"]
mod frame_review_stars;

#[path = "frame_type_apply.rs"]
mod frame_type_apply;

#[path = "grouping_membership_r5.rs"]
mod grouping_membership_r5;

#[path = "home.rs"]
mod home;

#[path = "home_corrupt_criteria.rs"]
mod home_corrupt_criteria;

#[path = "home_criteria.rs"]
mod home_criteria;

#[path = "home_planning.rs"]
mod home_planning;

#[path = "import.rs"]
mod import;

#[path = "import_availability_model.rs"]
mod import_availability_model;

#[path = "import_epochs.rs"]
mod import_epochs;

#[path = "import_tmpfs.rs"]
mod import_tmpfs;

#[path = "index_read_latency.rs"]
mod index_read_latency;

#[path = "inventory.rs"]
mod inventory;

#[path = "issues.rs"]
mod issues;

#[path = "library.rs"]
mod library;

#[path = "library_cleanup.rs"]
mod library_cleanup;

#[path = "library_confirmed_target.rs"]
mod library_confirmed_target;

#[path = "library_targets.rs"]
mod library_targets;

#[path = "lookup_provider.rs"]
mod lookup_provider;

#[path = "measurement_import.rs"]
mod measurement_import;

#[path = "model.rs"]
mod model;

#[path = "moon_defaults_golden.rs"]
mod moon_defaults_golden;

#[path = "moon_osc_fixture.rs"]
mod moon_osc_fixture;

#[path = "moon_penalty.rs"]
mod moon_penalty;

#[path = "moon_limits_r2.rs"]
mod moon_limits_r2;

#[path = "naming.rs"]
mod naming;

#[path = "naming_omission.rs"]
mod naming_omission;

#[path = "network.rs"]
mod network;

#[path = "planning_library.rs"]
mod planning_library;

#[path = "planning_moon_separation.rs"]
mod planning_moon_separation;

#[path = "planning_obstruction_floor.rs"]
mod planning_obstruction_floor;

#[path = "planning_project.rs"]
mod planning_project;

#[path = "planning_seeded_criteria.rs"]
mod planning_seeded_criteria;

#[path = "planning_windows.rs"]
mod planning_windows;

#[path = "preferences.rs"]
mod preferences;

#[path = "profile_corrections.rs"]
mod profile_corrections;

#[path = "project_acceptance.rs"]
mod project_acceptance;

#[path = "project_apply.rs"]
mod project_apply;

#[path = "project_candidates.rs"]
mod project_candidates;

#[path = "project_discard_change.rs"]
mod project_discard_change;

#[path = "project_inputs.rs"]
mod project_inputs;

#[path = "project_no_criteria.rs"]
mod project_no_criteria;

#[path = "project_output.rs"]
mod project_output;

#[path = "project_picker.rs"]
mod project_picker;

#[path = "project_progress.rs"]
mod project_progress;

#[path = "reminder_lead_time.rs"]
mod reminder_lead_time;

#[path = "reminders.rs"]
mod reminders;

#[path = "retire_views.rs"]
mod retire_views;

#[path = "rigs.rs"]
mod rigs;

#[path = "session_calibration.rs"]
mod session_calibration;

#[path = "session_framing.rs"]
mod session_framing;

#[path = "session_matching.rs"]
mod session_matching;

#[path = "source_paths.rs"]
mod source_paths;

#[path = "site_time_zone.rs"]
mod site_time_zone;

#[path = "state_boundaries.rs"]
mod state_boundaries;

#[path = "storage_overview.rs"]
mod storage_overview;

#[path = "subframe_csv.rs"]
mod subframe_csv;

#[path = "subject_deadline.rs"]
mod subject_deadline;

#[path = "target_catalogue.rs"]
mod target_catalogue;

#[path = "targets_fit.rs"]
mod targets_fit;

#[path = "targets_list.rs"]
mod targets_list;

#[path = "tonight.rs"]
mod tonight;

#[path = "trash.rs"]
mod trash;

#[path = "view_layout.rs"]
mod view_layout;

#[path = "view_open.rs"]
mod view_open;

#[path = "worked_example.rs"]
mod worked_example;

#[path = "wrap_up.rs"]
mod wrap_up;

#[path = "wrap_up_trash.rs"]
mod wrap_up_trash;
