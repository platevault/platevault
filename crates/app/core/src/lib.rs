// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Application use-case orchestration boundary.
#![allow(clippy::doc_markdown)] // spec/domain terminology not appropriate for backticks

// ── Per-domain crate split (spec 042 / T252–T253) ───────────────────────
//
// Six domain crates plus the `errors` leaf kernel were extracted into their own
// sibling crates under `crates/app/`. They are re-exported below under their
// original crate-root names so that `app_core::<domain>` paths remain
// byte-identical for `desktop_shell` and every other consumer. Every other
// module stays in-crate as a `pub mod` (file layout under `src/`), keeping the
// crate split per-domain rather than per-module.

// `calibration` was extracted into its own leaf crate. Re-export it under the
// original `app_core::calibration` path so consumers keep the byte-identical
// surface.
pub use app_core_calibration as calibration;
// `errors` was extracted into its own leaf crate (zero `crate::` refs). The
// folded-back in-crate modules reference it as `crate::errors::*`, which resolves
// through this re-export, so every consumer path stays byte-identical.
pub use app_core_errors as errors;
// `inbox` was extracted into its own domain crate. Re-export it under the
// original `app_core::inbox` path.
pub use app_core_inbox as inbox;
// `lifecycle` was extracted into its own domain crate. Re-export it under the
// original `app_core::lifecycle` path; the per-module re-exports below keep
// `app_core::<module>` byte-identical.
pub use app_core_lifecycle as lifecycle;
// `projects` was extracted into its own domain crate. Re-export it under the
// original `app_core::projects` path; the per-module re-exports below keep
// `app_core::<module>` byte-identical.
pub use app_core_projects as projects;
// `settings` was extracted into its own domain crate. Re-export it under the
// original `app_core::settings` path.
pub use app_core_settings as settings;
// `targets` was extracted into its own domain crate. Re-export it under the
// original `app_core::targets` path; the per-module re-exports below keep
// `app_core::<module>` byte-identical.
pub use app_core_targets as targets;

// Re-export grouped modules under their original crate-root paths.
// `equipment` historically resolved to `app_core::equipment`; it now lives in
// the extracted `app_core_calibration` crate and is re-exported here.
pub use calibration::equipment;
pub use lifecycle::{
    artifact, ledger_use_case, lifecycle_use_case, provenance_use_case, transition_use_case,
};
pub use projects::{
    prepared_views, project_health, project_manifests, project_notes, project_setup,
    source_view_generate, source_view_verify,
};
pub use targets::{
    ingest_resolution, ingest_sessions, resolver_settings, target_dto, target_favourites,
    target_management, target_resolve, target_search,
};

// In-crate modules (file layout under `src/`). These live in `app_core` itself
// and may reference the extracted domain crates as `crate::errors`,
// `crate::lifecycle`, etc. via the re-exports above.
pub mod archive_generator;
/// Deterministic `entity_id` derivation for audit rows keyed by a plain
/// string (source id, attempted path) rather than a real UUID (T123/T125).
mod audit_ids;
/// Process-global in-memory cache statics for `app_core`-owned domain types
/// (in-memory caching layer, F0 foundation): `library_root` path lookups and
/// `source_protection_state`/defaults. See each accessor's doc comment for
/// its owning write-site invalidation calls.
pub mod caches;
/// #886 calibration master archive plan generator (mirrors
/// [`archive_generator`] for a single master instead of a whole project).
pub mod calibration_archive_generator;
pub mod cleanup_generator;
#[cfg(feature = "dev-tools")]
pub mod dev_contracts;
/// `entity.names` — batch display-name lookup (GF-7 / DS-14).
pub mod entity_names;
pub mod first_run;
/// Per-frame inventory use cases (spec 048): `inventory.frame.list` and the
/// on-demand `inventory.reconcile.run` pass.
pub mod frame_inventory;
/// `framing.list` / `framing.merge` / `framing.split` / `framing.reassign`
/// use cases (spec 008 Q27, F-Framing-3).
pub mod framing;
/// Inbox plan use-cases (spec 041). Lives in `app_core` (not `app_core_inbox`)
/// because it orchestrates `plans` + `plan_apply`, which are `app_core` modules.
pub mod inbox_plan;
/// Resolves scan traversal options from persisted ingestion settings.
pub mod inbox_scan;
pub mod inventory;
pub mod log_stream;
pub mod native;
/// Onboarding use cases and item registry (spec 056) — successor to the
/// removed spec-010 first-project coach.
pub mod onboarding;
/// Path-set overlap comparison for the cross-plan concurrency guard
/// (spec 025 FR-017 / R-Concur-1). Pure, camino-only helper consumed by
/// [`plan_apply`]; relocated here after the vestigial `fs/planner` crate was
/// removed (task #26 / #402).
pub mod path_set;
pub mod patterns;
pub mod plan_apply;
/// `plans.free_space_estimate` (issue #876) — split out of `plans.rs` to stay
/// clear of the in-flight #979 split on that file; depends only on
/// `plans::get_plan`.
pub mod plan_free_space;
pub mod plans;
/// Project-create orchestration (create + mkdir-only scaffolding auto-apply,
/// user decision 2026-07-04). Lives in `app_core` (not `app_core_projects`)
/// because it orchestrates `plans` + `plan_apply`, which are `app_core` modules.
pub mod project_create;
pub mod protection;
pub mod search;
pub mod sessions;
pub mod tool_launch;

use std::sync::Arc;

// ── Unified per-instance cache state ─────────────────────────────────────────

/// All per-instance app-layer caches bundled into one `Arc`-shareable struct.
///
/// Thread a single `Arc<AppCaches>` alongside `SqlitePool`/`EventBus` instead
/// of passing per-crate cache structs separately. Tests construct a fresh
/// `AppCaches::new()` per test to eliminate cross-contamination from
/// process-global statics.
pub struct AppCaches {
    pub core: caches::CoreCaches,
    pub settings: app_core_settings::caches::SettingsCaches,
    pub targets: app_core_targets::caches::TargetsCaches,
    pub calibration: app_core_calibration::caches::CalibrationCaches,
    pub protection_defaults: app_core_cache::ProtectionDefaultsCaches,
}

impl AppCaches {
    /// Construct a fresh, empty set of caches (all slots start as misses).
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: caches::CoreCaches::new(),
            settings: app_core_settings::caches::SettingsCaches::new(),
            targets: app_core_targets::caches::TargetsCaches::new(),
            calibration: app_core_calibration::caches::CalibrationCaches::new(),
            protection_defaults: app_core_cache::ProtectionDefaultsCaches::new(),
        }
    }

    /// Wrap in an `Arc` for sharing across async tasks and Tauri state.
    #[must_use]
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }
}

impl Default for AppCaches {
    fn default() -> Self {
        Self::new()
    }
}
