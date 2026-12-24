// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One integration-test binary for this crate: every file under `tests/it/` is a
//! module here. One link step instead of one per file. Each test still runs in
//! its own process under nextest.

mod support;

mod attribution_integration;
mod calibration_integration;
mod calibration_missing_flag_integration;
mod confirm_master_integration;
mod first_run_integration;
mod inbox_lifecycle_integration;
mod ingest_sessions_integration;
// Every test in it is Unix-only.
#[cfg(unix)]
mod ingestion_scan_settings_integration;
mod inventory_camera_integration;
mod lifecycle_canonical;
mod locale_settings_gate;
mod onboarding_seed_integration;
mod plan_apply_audit_integration;
mod plan_apply_lifecycle_integration;
mod plan_apply_rollback_integration;
mod plan_crash_recovery_integration;
mod plan_resume_integration;
mod project_source_missing_block;
mod project_source_snapshots;
mod projects_integration;
mod resolution_e2e;
mod root_lookup_error_integration;
mod scan_masters_integration;
mod session_materialization_integration;
mod sessions_integration;
mod settings_logs_integration;
mod simbad_resolution_integration;
mod source_view_generation_us1;
mod source_view_generation_us3_regenerate;
mod source_view_verify_us4;
mod startup_wiring_regression;
mod target_search_seeded;
mod targets_integration;
mod tools_artifacts_integration;
mod transition_apply;
mod us1_coverage_smoke;
mod view_removal_regeneration_e2e;
mod workflow_run_manifest_e2e;
