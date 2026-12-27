// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Local-first library records and lossless application contracts.

// Lets lib unit tests include tests/support/scan.rs using its integration-test crate path.
#[cfg(test)]
extern crate self as platevault_core;

pub mod apply;
pub mod calendar;
pub mod calibration;
pub mod calibration_import;
pub mod calibration_inputs;
pub mod calibration_process;
pub mod catalog_owner;
pub mod custody;
pub mod frame_review;
pub mod frame_type_suggestion;
pub mod goal_grades;
pub mod grouping;
pub mod handoff;
pub mod home;
pub mod import;
pub mod ingest_drain;
pub mod inventory;
pub mod issues;
pub mod layout;
pub mod library;
pub mod link_probe;
pub mod lookup_provider;
pub mod model;
pub mod moon_fit;
pub mod naming;
pub mod new_captures;
pub mod notifier;
pub mod observing_plans;
mod patched_copy;
pub mod planning;
pub mod planning_calendar;
pub mod planning_project;
pub mod plate_solve;
pub mod preferences;
pub mod project_folder;
pub mod project_groups;
pub mod project_output;
pub mod project_picker;
pub mod project_progress;
pub mod projects;
pub mod reminders;
pub mod rig;
#[cfg(test)]
#[path = "../tests/support/scan.rs"]
mod scan_support;
pub mod setup;
pub mod solver;
pub mod storage;
pub mod subframe_csv;
pub mod subject_deadline;
pub mod targets;
pub mod targets_list;
#[cfg(feature = "test-volumes")]
pub mod testing;
pub mod tonight;
mod undo;
pub mod workflow_settings;
pub mod wrap_up;
pub use model::*;

// The model validates preview and sample requests against these limits and the
// pixel crate enforces them; neither crate depends on the other, so core, which
// sees both, fails the build when they drift apart.
const _: () = {
    assert!(platevault_pixels::display::MAX_TILE_SIDE == platevault_model::MAX_TILE_SIDE);
    assert!(platevault_pixels::display::MAX_LEVEL == platevault_model::MAX_TILE_LEVEL);
    assert!(platevault_pixels::display::MAX_SAMPLE_SIDE == platevault_model::MAX_SAMPLE_SIDE);
};
