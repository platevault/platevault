// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library clean-up IPC (spec 071 STO-FR-18, D-W156; 064 LIB-FR-22): the
//! review of Sessions > Duplicates and the library's Unusable clean-up, and
//! the cleanup the user confirms from it.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `library cleanup` block. The review names the kept copy of each
//! extra copy and moves, records and changes nothing. The confirmation echoes
//! the review's digest, is refused when the review moved since, re-verifies
//! each copy and the kept copy it relies on, and sends files to the
//! [`WrapUpTrash`] the shell manages. Failures follow the library
//! [`platevault_core::ErrorResponse`] conventions.

use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::{LibraryCleanupReport, LibraryCleanupRequest, LibraryCleanupReview};
use tauri::State;

use super::library::{fail, Reply};
use super::project_wrap_up::WrapUpTrash;

/// Both library clean-ups as they open. Read-only.
///
/// # Errors
/// Catalog failures.
#[tauri::command]
#[specta::specta]
pub async fn library_cleanup_review(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
) -> Reply<LibraryCleanupReview> {
    library.library_cleanup_review(trash.get()).await.map_err(fail(None))
}

/// Move the ticked items of the review whose digest the request echoes.
///
/// # Errors
/// `Conflict` when the review moved since the user saw it; `InvalidInput`
/// for an item the review did not offer; journal and catalog failures.
#[tauri::command]
#[specta::specta]
pub async fn library_cleanup(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    request: LibraryCleanupRequest,
) -> Reply<LibraryCleanupReport> {
    library.library_cleanup(&request, trash.get()).await.map_err(fail(None))
}
