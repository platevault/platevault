// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Moon penalty settings IPC (spec 063 FR-044b, spec 047 FR-026 and FR-030):
//! the library's settings and a Project's override with revision-checked
//! saves, the curve fit export and the curve import.
//!
//! Registered only by the rebuilt shell ([`crate::library_shell`]). Every save
//! validates before anything is stored and returns the committed record.

use std::sync::Arc;

use persistence_library::{LIBRARY_CRITERIA_ID, LIBRARY_MOON_SETTINGS_ID};
use platevault_core::library::Library;
use platevault_core::moon_fit::fit_moon_curves;
use platevault_core::{
    Band, ImportedMoonCurve, LibraryMoonSettings, MoonAvoidanceCurve, MoonCurveFormat,
    MoonFitExport, MoonPenaltyOverride, MoonPenaltySettings, ProjectMoonSettings, Revision,
};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// The library's Moon settings at their revision (0 and the registry defaults
/// before a first save).
///
/// # Errors
/// `PersistenceFailure`.
#[tauri::command]
#[specta::specta]
pub async fn planning_library_moon_settings(
    library: State<'_, Arc<Library>>,
) -> Reply<LibraryMoonSettings> {
    library.catalog().library_moon_settings().await.map_err(fail(Some(LIBRARY_MOON_SETTINGS_ID)))
}

/// Save the library's Moon settings over `expected_revision`.
///
/// # Errors
/// `InvalidInput` naming the field; `Conflict` for a stale revision. Nothing
/// is stored on either.
#[tauri::command]
#[specta::specta]
pub async fn planning_save_library_moon_settings(
    library: State<'_, Arc<Library>>,
    settings: MoonPenaltySettings,
    expected_revision: Revision,
) -> Reply<LibraryMoonSettings> {
    library
        .catalog()
        .save_library_moon_settings(expected_revision, &settings)
        .await
        .map_err(fail(Some(LIBRARY_MOON_SETTINGS_ID)))
}

/// Restore the registry defaults, every curve override off, over
/// `expected_revision`.
///
/// # Errors
/// `Conflict` for a stale revision; nothing is stored.
#[tauri::command]
#[specta::specta]
pub async fn planning_reset_library_moon_settings(
    library: State<'_, Arc<Library>>,
    expected_revision: Revision,
) -> Reply<LibraryMoonSettings> {
    library
        .catalog()
        .reset_library_moon_settings(expected_revision)
        .await
        .map_err(fail(Some(LIBRARY_MOON_SETTINGS_ID)))
}

/// A Project's Moon override, its revision (0 until a first save) and its
/// effective settings with each field's source.
///
/// # Errors
/// `NotFound` for an unknown Project; `PersistenceFailure`.
#[tauri::command]
#[specta::specta]
pub async fn project_moon_settings(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Reply<ProjectMoonSettings> {
    library.catalog().project_moon_settings(project_id).await.map_err(fail(Some(project_id)))
}

/// Replace a Project's whole Moon override over `expected_revision`: a field
/// sent as `null` or left out inherits the library value from then on.
///
/// # Errors
/// `NotFound`; `InvalidInput` naming the field, or `projectId` for a Project
/// that is not Open; `Conflict` for a stale revision. Nothing is stored on
/// failure.
#[tauri::command]
#[specta::specta]
pub async fn project_save_moon_settings(
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
    r#override: MoonPenaltyOverride,
    expected_revision: Revision,
) -> Reply<ProjectMoonSettings> {
    library
        .catalog()
        .save_project_moon_settings(project_id, expected_revision, &r#override)
        .await
        .map_err(fail(Some(project_id)))
}

/// Fit `(distance, width)` per band to the physical model at the red stop for
/// `site_id`'s darkness. The red stop is the Project's effective one when
/// `project_id` is given, else the library's. Stores nothing.
///
/// # Errors
/// `NotFound` for an unknown site or Project; `PersistenceFailure`.
#[tauri::command]
#[specta::specta]
pub async fn planning_export_moon_fit(
    library: State<'_, Arc<Library>>,
    site_id: Uuid,
    project_id: Option<Uuid>,
) -> Reply<MoonFitExport> {
    let catalog = library.catalog();
    let failing = match project_id {
        Some(project) => {
            catalog
                .project_moon_settings(project)
                .await
                .map_err(fail(Some(project)))?
                .effective
                .values
                .failing
        }
        None => {
            catalog
                .library_moon_settings()
                .await
                .map_err(fail(Some(LIBRARY_MOON_SETTINGS_ID)))?
                .settings
                .failing
        }
    };
    let site = catalog.site(site_id).await.map_err(fail(Some(site_id)))?;
    fit_moon_curves(&site, failing).map_err(fail(Some(site_id)))
}

/// Keep an imported curve as `band`'s curve in the library criteria and turn
/// that band's curve override on, and nothing else.
///
/// # Errors
/// `InvalidInput` naming `curve.distanceDeg` or `curve.widthDays`; `Conflict`
/// naming the criteria or the Moon settings for a stale revision. Nothing is
/// stored on failure.
#[tauri::command]
#[specta::specta]
pub async fn planning_import_moon_curve(
    library: State<'_, Arc<Library>>,
    band: Band,
    curve: MoonAvoidanceCurve,
    format: MoonCurveFormat,
    expected_criteria_revision: Revision,
    expected_moon_revision: Revision,
) -> Reply<ImportedMoonCurve> {
    library
        .catalog()
        .import_moon_curve(band, curve, format, expected_criteria_revision, expected_moon_revision)
        .await
        .map_err(fail(Some(LIBRARY_CRITERIA_ID)))
}
