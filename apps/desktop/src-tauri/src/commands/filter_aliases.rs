// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Built-in filters and the user's own aliases of them, and the FILTER values
//! no configured filter claims (F-33 part 2, spec 072 PLAN-EQ-FR-04a).

use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{BuiltInFilter, RigFilterValue};
use tauri::State;

use super::library::{fail, Reply};

/// The built-in filters with their seeded aliases and the user's own.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_built_in_filters(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<BuiltInFilter>> {
    library.catalog().built_in_filters().await.map_err(fail(None))
}

/// Add the user's own alias to a built-in filter.
///
/// # Errors
/// `InvalidInput` for an unknown filter, or a blank, too long or taken alias.
#[tauri::command]
#[specta::specta]
pub async fn library_add_built_in_alias(
    library: State<'_, Arc<Library>>,
    filter: String,
    alias: String,
) -> Reply<()> {
    library.catalog().add_built_in_alias(&filter, &alias).await.map_err(fail(None))
}

/// Remove one of the user's own aliases of a built-in filter.
///
/// # Errors
/// `InvalidInput` for an unknown filter.
#[tauri::command]
#[specta::specta]
pub async fn library_remove_built_in_alias(
    library: State<'_, Arc<Library>>,
    filter: String,
    alias: String,
) -> Reply<()> {
    library.catalog().remove_built_in_alias(&filter, &alias).await.map_err(fail(None))
}

/// Clear the user's own aliases of a built-in filter; the seeded ones stay.
///
/// # Errors
/// `InvalidInput` for an unknown filter.
#[tauri::command]
#[specta::specta]
pub async fn library_reset_built_in_aliases(
    library: State<'_, Arc<Library>>,
    filter: String,
) -> Reply<()> {
    library.catalog().reset_built_in_aliases(&filter).await.map_err(fail(None))
}

/// FILTER values on confirmed sessions that no built-in, alias or filter
/// record claims.
///
/// # Errors
/// Persistence failures.
#[tauri::command]
#[specta::specta]
pub async fn library_unmapped_filter_values(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<RigFilterValue>> {
    library.unmapped_filter_values().await.map_err(fail(None))
}
