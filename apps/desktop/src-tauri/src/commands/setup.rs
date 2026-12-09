// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! First-run setup state IPC (spec 064 LIB-FR-01, LIB-FR-27; J18, J40 S1):
//! the shell's route guard reads whether this library left setup, and each
//! setup exit (Open library, Index later, Set up later) records how.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`]).
//! Failures follow the library [`platevault_core::ErrorResponse`]
//! conventions.

use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{SetupExit, SetupLeft, SetupState};
use tauri::State;

use super::library::{fail, Reply};

/// Where this library stands with first-run setup: not started until the
/// user leaves setup by any exit.
///
/// # Errors
/// `PersistenceFailure` when the catalog can't be read.
#[tauri::command]
#[specta::specta]
pub async fn library_setup_state(library: State<'_, Arc<Library>>) -> Reply<SetupState> {
    library.setup_state().await.map_err(fail(None))
}

/// Record that the user left setup by `exit`: Finish for Open library and
/// Index later, Defer for Set up later. Returns the new state and whether
/// this was the first exit, which opens the walk; Set up later never undoes a
/// finished setup.
///
/// # Errors
/// `PersistenceFailure` when the catalog can't be written; nothing is stored.
#[tauri::command]
#[specta::specta]
pub async fn library_leave_setup(
    library: State<'_, Arc<Library>>,
    exit: SetupExit,
) -> Reply<SetupLeft> {
    library.leave_setup(exit).await.map_err(fail(None))
}
