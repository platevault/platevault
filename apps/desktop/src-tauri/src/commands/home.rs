// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Home IPC (spec 065 PRJ-FR-17/18/19, root FR-020): the dashboard read.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `home` block. Read-only; failures follow the library
//! [`platevault_core::ErrorResponse`] conventions.

use std::sync::Arc;

use platevault_core::home::HomeDashboard;
use platevault_core::library::Library;
use platevault_core::tonight::TonightQuery;
use tauri::State;

use super::library::{fail, Reply};

/// Home: the Sessions filters' counts as the top line, the open Projects
/// with goals, pending changes and one Next action, the open calibration
/// processes with their next step, the sessions needing work (every session
/// needing review included), Tonight for `tonight` under Home's stored
/// criteria and Running work.
///
/// # Errors
/// `InvalidInput` for a night outside the supported calendar;
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn home_dashboard(
    library: State<'_, Arc<Library>>,
    tonight: TonightQuery,
) -> Reply<HomeDashboard> {
    library.home_dashboard(&tonight).await.map_err(fail(None))
}
