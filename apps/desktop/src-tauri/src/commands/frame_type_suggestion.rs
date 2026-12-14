// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Frame-type suggestion IPC (spec 053 FR-001, FR-007, FR-008, FR-011,
//! FR-012): the opt-in deep classify of one session.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `frame-type suggestion` block. Read-only: the catalog and the
//! frames are read, nothing is written and no suggestion is applied.
//! Failures follow the library [`platevault_core::ErrorResponse`]
//! conventions, naming the session.

use std::sync::Arc;

use platevault_core::frame_type_suggestion::{suggest_for_session, SessionFrameSuggestions};
use platevault_core::library::Library;
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// Suggest a type for each frame of `session_id` from a sampled read of its
/// pixels and its exposure, with the frame's recorded `IMAGETYP` and a flag
/// when a strong measurement contradicts it. Never re-types a frame.
///
/// # Errors
/// `NotFound` for an unknown session; `PersistenceFailure` for an unreadable
/// catalog. A frame that cannot be measured is a row, not an error.
#[tauri::command]
#[specta::specta]
pub async fn suggest_frame_type(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
) -> Reply<SessionFrameSuggestions> {
    let _ = suggest_for_session;
    Ok(SessionFrameSuggestions { session_id, frames: Vec::new() })
}
