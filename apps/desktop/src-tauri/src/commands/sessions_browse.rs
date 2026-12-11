// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Sessions browse IPC (spec 073 EQB-FR-03, -04, -16): one page of sessions
//! with its total, group totals and every facet count, read from one catalog
//! snapshot. Read-only. Registered only by the isolated rebuilt shell
//! ([`crate::library_shell`]); failures follow the library [`ErrorResponse`]
//! conventions.
//!
//! [`ErrorResponse`]: platevault_core::ErrorResponse

use std::sync::Arc;

use persistence_library::{SessionBrowse, SessionBrowseQuery};
use platevault_core::library::{InventoryProbe, Library};
use tauri::State;

use super::library::{fail, Reply};

/// One Sessions browse page: rows, matched-set total, group totals and facet
/// counts, all from one snapshot, after the drifted pins it reads are hashed
/// (LIB-AC-33). Writes only those digests.
///
/// # Errors
/// `PersistenceFailure` when the catalog or the issue set cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_sessions_browse(
    library: State<'_, Arc<Library>>,
    query: SessionBrowseQuery,
) -> Reply<SessionBrowse> {
    let location = query.location_id;
    library
        .catalog()
        .sessions_browse_hashed(&query, InventoryProbe::default())
        .await
        .map_err(fail(location))
}
