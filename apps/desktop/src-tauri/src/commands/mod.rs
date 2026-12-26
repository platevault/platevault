// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Tauri command surface.
//!
//! `lifecycle` exposes the spec 002 surface as native Tauri 2 commands wired
//! through tauri-specta for TS binding generation. The legacy envelope-based
//! `OperationCommandDispatcher` boundary in `envelope` is preserved for the
//! contract test suite and any operation that does not yet have a typed
//! Tauri command.
//!
//! Spec 029 stub modules remain for command groups whose persistence layer is
//! not yet wired (`sessions.calendar`/`split`/`merge`, `review.queue`,
//! `preferences.get`/`set`, `scan.start`, `equipment.list`,
//! `projects.create_plan`).
//!
//! Spec 030 modules add equipment CRUD, status, cleanup, calibration
//! tolerances, ingestion settings, tools, inbox scan, and cleanup scan
//! commands.

pub mod appearance;
pub mod archive_destinations;
pub mod artifacts;
pub mod audit;
pub mod calibration;
pub mod calibration_inputs;
pub mod calibration_process;
pub mod calibration_tolerances;
pub mod cleanup;
#[cfg(feature = "dev-tools")]
pub mod dev;
#[cfg(feature = "dev-tools")]
pub mod dev_digest;
#[cfg(feature = "e2e")]
pub mod e2e_window;
pub mod envelope;
pub mod equipment;
pub mod filter_aliases;
pub mod firstrun;
pub mod frame_review;
pub mod frame_type_suggestion;
pub mod home;
pub mod import;
pub mod import_devices;
pub mod inbox;
pub mod ingestion;
pub mod inventory;
pub mod inventory_frame;
pub mod issues;
pub mod library;
pub mod library_cleanup;
pub mod library_dialogs;
pub mod library_update;
pub mod lifecycle;
pub mod log;
pub mod lookup_provider;
pub mod manifests;
pub mod moon_settings;
pub mod naming;
pub mod native;
pub mod observing_plans;
pub mod onboarding;
pub mod patterns;
pub mod plan_apply;
pub mod plan_criteria;
pub mod plans;
pub mod plate_solve;
pub mod preferences;
pub mod prepared_views;
pub mod profiles;
pub mod project_apply;
pub mod project_goals;
pub mod project_inputs;
pub mod project_output;
pub mod project_picker;
pub mod project_progress;
pub mod project_wrap_up;
pub mod projects;
pub mod protection;
pub mod recovery;
pub mod review;
pub mod rigs;
pub mod roots;
pub mod search;
pub mod session_calibration;
pub mod session_filters;
pub mod sessions;
pub mod sessions_archive;
pub mod sessions_browse;
pub mod settings;
pub mod settings_activity;
pub mod setup;
pub mod status;
pub(crate) mod stops;
pub mod target_favourites;
pub mod target_lookup;
pub mod target_management;
pub mod targets_list;
pub mod tools;
pub mod update;
pub mod view_previous;
pub mod workflow_settings;
