// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings > Naming IPC (spec 071 STO-IMP-FR-07): read, save and restore the
//! per-frame-type naming templates, preview an unsaved one, and read and save
//! the left-out token set.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`]).
//! Every template is validated by [`Library`] before it is previewed or saved;
//! a refusal is an `invalid_input` [`platevault_core::ErrorResponse`], which
//! the editor words from the catalogue. No command touches an image file.

use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{NamingFrameType, NamingMetadata, NamingResolution, NamingTemplate};
use tauri::State;

use super::library::{fail, Reply};

/// Every frame type's effective template beside its default.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn naming_get(library: State<'_, Arc<Library>>) -> Reply<Vec<NamingTemplate>> {
    library.naming_templates().await.map_err(fail(None))
}

/// Validate and save a frame type's template; saving the default stores nothing.
///
/// # Errors
/// `InvalidInput` for an empty or overlong template, an unknown token, path
/// traversal or a reserved name; nothing is stored.
#[tauri::command]
#[specta::specta]
pub async fn naming_save(
    library: State<'_, Arc<Library>>,
    frame_type: NamingFrameType,
    template: String,
) -> Reply<NamingTemplate> {
    library.save_naming_template(frame_type, &template).await.map_err(fail(None))
}

/// Delete every override and return the per-type defaults.
///
/// # Errors
/// `PersistenceFailure` when the write cannot commit.
#[tauri::command]
#[specta::specta]
pub async fn naming_restore_defaults(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<NamingTemplate>> {
    library.restore_naming_defaults().await.map_err(fail(None))
}

/// Live preview of an unsaved template against `sample`, or the frame type's
/// built-in sample, with the stored left-out tokens applied, naming every
/// fallback token used and every token left out. Stores nothing.
///
/// # Errors
/// `InvalidInput`, as for [`naming_save`]. `PersistenceFailure` when the
/// left-out tokens cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn naming_preview(
    library: State<'_, Arc<Library>>,
    frame_type: NamingFrameType,
    template: String,
    sample: Option<NamingMetadata>,
) -> Reply<NamingResolution> {
    let omitted = library.naming_omitted_tokens().await.map_err(fail(None))?;
    Library::preview_naming(frame_type, &template, sample, &omitted).map_err(fail(None))
}

/// The tokens set to be left out, with one adjacent separator, when their
/// value is unavailable, instead of writing their fallback. One global set.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn naming_omitted_get(library: State<'_, Arc<Library>>) -> Reply<Vec<String>> {
    library.naming_omitted_tokens().await.map_err(fail(None))
}

/// Replace the left-out token set and return it in token order.
///
/// # Errors
/// `InvalidInput` naming an unknown token; nothing is stored.
#[tauri::command]
#[specta::specta]
pub async fn naming_omitted_save(
    library: State<'_, Arc<Library>>,
    tokens: Vec<String>,
) -> Reply<Vec<String>> {
    library.save_naming_omitted_tokens(&tokens).await.map_err(fail(None))
}
