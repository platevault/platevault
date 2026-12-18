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

use platevault_core::frame_type_suggestion::{
    apply_for_session, suggest_for_session, FrameTypeChoice, SessionFrameSuggestions,
};
use platevault_core::library::{ConfirmedCorrection, Library};
use platevault_core::ExpectedAsset;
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
    suggest_for_session(&library, session_id).await.map_err(fail(Some(session_id)))
}

/// Record the frame types the user accepted for frames of `session_id` (spec
/// 053 FR-007, FR-009, FR-010): each chosen frame gets the type it is
/// suggested as, re-measured now, with source `heuristic_suggestion` and the
/// suggestion's confidence. A frame that already records a type is replaced
/// only for a choice with `replaceRecorded`. The type regroups the frames like
/// a metadata correction; the files are not written, and every choice is
/// applied or none.
///
/// # Errors
/// `NotFound` for an unknown session; `InvalidInput` for no choices, a frame
/// outside the session, a type the measurement does not propose, a recorded
/// type replaced without `replaceRecorded`, or a regroup that replaces a
/// session an open Project holds; `Conflict` for stale `expected`.
#[tauri::command]
#[specta::specta]
pub async fn apply_frame_type_suggestion(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
    expected: Vec<ExpectedAsset>,
    choices: Vec<FrameTypeChoice>,
) -> Reply<ConfirmedCorrection> {
    apply_for_session(&library, session_id, &expected, &choices)
        .await
        .map_err(fail(Some(session_id)))
}
