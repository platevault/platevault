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

#[path = "activity_feed.rs"]
mod activity_feed;

#[path = "calibration_adoption.rs"]
mod calibration_adoption;

#[path = "calibration_custody.rs"]
mod calibration_custody;

#[path = "calibration_in_place.rs"]
mod calibration_in_place;

#[path = "calibration_inventory.rs"]
mod calibration_inventory;

#[path = "camera_geometry.rs"]
mod camera_geometry;

#[path = "catalog.rs"]
mod catalog;

#[path = "content_verify.rs"]
mod content_verify;

#[path = "content_verify_model.rs"]
mod content_verify_model;

#[path = "correction_fields.rs"]
mod correction_fields;

#[path = "equipment_inventory.rs"]
mod equipment_inventory;

#[path = "equipment_records.rs"]
mod equipment_records;
#[path = "filter_aliases.rs"]
mod filter_aliases;

#[path = "equipment_submissions.rs"]
mod equipment_submissions;

#[path = "f4_schema.rs"]
mod f4_schema;

#[path = "keep_unknown.rs"]
mod keep_unknown;

#[path = "location_inventory.rs"]
mod location_inventory;

#[path = "measurements.rs"]
mod measurements;

#[path = "naming.rs"]
mod naming;

#[path = "network.rs"]
mod network;

#[path = "pass_through.rs"]
mod pass_through;

#[path = "moon_settings.rs"]
mod moon_settings;
#[path = "plan_criteria.rs"]
mod plan_criteria;

#[path = "planning.rs"]
mod planning;

#[path = "project_holders.rs"]
mod project_holders;

#[path = "project_input_fields.rs"]
mod project_input_fields;

#[path = "project_progress.rs"]
mod project_progress;

#[path = "project_state.rs"]
mod project_state;

#[path = "projects.rs"]
mod projects;

#[path = "reader_load.rs"]
mod reader_load;

#[path = "results_retired.rs"]
mod results_retired;

#[path = "results_retired_notice.rs"]
mod results_retired_notice;

#[path = "rig_parts.rs"]
mod rig_parts;

#[path = "rig_versions.rs"]
mod rig_versions;

#[path = "rigs.rs"]
mod rigs;

#[path = "session_duplicates.rs"]
mod session_duplicates;

#[path = "session_edit.rs"]
mod session_edit;

#[path = "session_filters.rs"]
mod session_filters;

#[path = "session_framing.rs"]
mod session_framing;

#[path = "session_list_scale.rs"]
mod session_list_scale;

#[path = "session_quality.rs"]
mod session_quality;

#[path = "session_reviews.rs"]
mod session_reviews;

#[path = "sessions_browse.rs"]
mod sessions_browse;

#[path = "settings_activity.rs"]
mod settings_activity;

#[path = "settings_audit.rs"]
mod settings_audit;

#[path = "site_darkness.rs"]
mod site_darkness;

#[path = "setup_state.rs"]
mod setup_state;

#[path = "storage.rs"]
mod storage;

#[path = "targets_list.rs"]
mod targets_list;

#[path = "trash.rs"]
mod trash;

#[path = "workflow_settings.rs"]
mod workflow_settings;
