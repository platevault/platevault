// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session calibration IPC (spec 064 LIB-FR-17, spec 068 CAL-FR-05): the
//! Needs calibration queue, and Confirm, No and Reassign of a session's
//! calibration.
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `calibration` block. Matching runs at ingestion and is pinned on
//! the session. Confirm pins a kind's suggestion as the user confirmed it; No
//! declines a kind on many sessions at once and needs no reason; Reassign
//! replaces one kind's pin with the raw set or master the user picked, checked
//! against the session by the calibration rules. Each runs at the session's
//! calibration generation the user saw and writes nothing into any Project.
//! Failures follow the library [`platevault_core::ErrorResponse`] conventions,
//! naming the session.

use std::sync::Arc;

use persistence_library::{MasterTrashReport, MasterTrashReview};
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::{
    AdoptedMaster, BetterMatch, InputKind, InputRef, MatchCaution, MatchOffer, Revision,
    SessionCalibration, SessionNeeds,
};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};
use super::project_wrap_up::WrapUpTrash;

/// The Needs calibration queue, in Sessions order: every listed session with a
/// kind neither pinned nor No, and every one whose pinned file changed or went
/// missing. Read-only.
///
/// # Errors
/// `PersistenceFailure` for an unreadable or corrupt catalog.
#[tauri::command]
#[specta::specta]
pub async fn calibration_needs(library: State<'_, Arc<Library>>) -> Reply<Vec<SessionNeeds>> {
    library.catalog().needs_calibration(InventoryProbe::default()).await.map_err(fail(None))
}

/// Reassign the session's `kind` to `input` at the calibration generation the
/// user saw.
///
/// # Errors
/// `NotFound` for an unknown session; `Conflict` (with successors for a
/// superseded session) for another generation than `expected_generation`;
/// `InvalidInput` for an input of another kind or one a hard check refuses;
/// `SourceUnavailable` when a frame to hash can't be read; `Conflict` when
/// the input's cautions are no longer `cautions`, the ones the user reviewed,
/// so the old pin stays.
#[tauri::command]
#[specta::specta]
pub async fn calibration_reassign(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
    kind: InputKind,
    input: InputRef,
    expected_generation: Revision,
    cautions: Vec<MatchCaution>,
) -> Reply<SessionCalibration> {
    library
        .reassign_calibration(session_id, kind, input, expected_generation, Some(&cautions))
        .await
        .map_err(fail(Some(session_id)))
}

/// Confirm the session's `kind` suggestion at the calibration generation the
/// user saw: it is pinned as the user confirmed it.
///
/// # Errors
/// `NotFound` for an unknown session; `Conflict` (with successors for a
/// superseded session) for another generation than `expected_generation`;
/// `InvalidInput` when the kind has no suggestion.
#[tauri::command]
#[specta::specta]
pub async fn calibration_confirm(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
    kind: InputKind,
    expected_generation: Revision,
) -> Reply<SessionCalibration> {
    library
        .catalog()
        .confirm_calibration(session_id, kind, expected_generation)
        .await
        .map_err(fail(Some(session_id)))
}

/// No darks, No flats or No bias on each session, each sent as
/// `[sessionId, expectedGeneration]` with the calibration generation the user
/// saw for it. One transaction: every session takes it or none does. Returns
/// each session's calibration in request order.
///
/// # Errors
/// `NotFound` for an unknown session; `Conflict` (with successors for a
/// superseded session) for another generation. The refusal's identity is the
/// session it refused.
#[tauri::command]
#[specta::specta]
pub async fn calibration_decline(
    library: State<'_, Arc<Library>>,
    sessions: Vec<(Uuid, Revision)>,
    kind: InputKind,
) -> Reply<Vec<SessionCalibration>> {
    library.catalog().decline_calibration(&sessions, kind).await.map_err(fail(None))
}

/// Hide an adopted master (CAL-FR-16): its file stays, no session is matched
/// to it, and every session that used it needs calibration again. Returns
/// those sessions.
///
/// # Errors
/// `NotFound` for an unknown master; `InvalidInput` for a master already
/// hidden or one a Project uses (the Projects are named).
#[tauri::command]
#[specta::specta]
pub async fn calibration_hide_master(
    library: State<'_, Arc<Library>>,
    master_id: Uuid,
) -> Reply<Vec<Uuid>> {
    library.hide_master(master_id).await.map_err(fail(Some(master_id)))
}

/// Review Move to Trash on a library master (CAL-FR-17): every version's file
/// with its identity and SHA-256, and the sessions pinned to one, which then
/// need calibration again. Read-only.
///
/// # Errors
/// `NotFound` for an unknown master; `InvalidInput` for a master a Project
/// uses (the Projects are named).
#[tauri::command]
#[specta::specta]
pub async fn calibration_trash_master_review(
    library: State<'_, Arc<Library>>,
    master_id: Uuid,
) -> Reply<MasterTrashReview> {
    library.trash_master_review(master_id).await.map_err(fail(Some(master_id)))
}

/// Move to Trash on the reviewed library master (CAL-FR-17): each file is
/// re-verified immediately before it goes to the OS Trash; a file that
/// changed or that the OS Trash cannot take stays, named. Returns each file's
/// outcome and the sessions that need calibration again.
///
/// # Errors
/// `Conflict` when the master changed since the review; `InvalidInput` for a
/// master a Project uses.
#[tauri::command]
#[specta::specta]
pub async fn calibration_trash_master(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    review: MasterTrashReview,
) -> Reply<MasterTrashReport> {
    let master_id = review.master_id;
    library.trash_master(&review, trash.get()).await.map_err(fail(Some(master_id)))
}

/// Restore a hidden master: sessions still waiting are matched again; no pin
/// or No choice changes.
///
/// # Errors
/// `NotFound` for an unknown master; `InvalidInput` for one that is not hidden.
#[tauri::command]
#[specta::specta]
pub async fn calibration_restore_master(
    library: State<'_, Arc<Library>>,
    master_id: Uuid,
) -> Reply<()> {
    library.restore_master(master_id).await.map_err(fail(Some(master_id)))
}

/// Add an adopted master as a dated version of a library master (CAL-FR-14,
/// CAL-AC-16). No pin moves. Returns the record's versions in capture order.
///
/// # Errors
/// `NotFound` for an unknown master; `InvalidInput` naming why the file
/// cannot be a version (kind, camera or settings differ, a duplicate, a
/// hidden master, or one that already has or is a version).
#[tauri::command]
#[specta::specta]
pub async fn calibration_add_master_version(
    library: State<'_, Arc<Library>>,
    master_id: Uuid,
    version_id: Uuid,
) -> Reply<Vec<AdoptedMaster>> {
    library.add_master_version(master_id, version_id).await.map_err(fail(Some(version_id)))
}

/// The dated versions of a library master, in capture order (CAL-FR-14).
///
/// # Errors
/// `NotFound` for an unknown master.
#[tauri::command]
#[specta::specta]
pub async fn calibration_master_versions(
    library: State<'_, Arc<Library>>,
    master_id: Uuid,
) -> Reply<Vec<AdoptedMaster>> {
    library.master_versions(master_id).await.map_err(fail(Some(master_id)))
}

/// Inputs the ranking places strictly above a session's pin, per session and
/// kind (CAL-FR-25, LIB-FR-29): the passive "Better match available" hint and
/// the import review's unticked "Better for" choice. Read-only; nothing is
/// repinned and no session waits for it.
///
/// # Errors
/// `PersistenceFailure` for an unreadable or corrupt catalog.
#[tauri::command]
#[specta::specta]
pub async fn calibration_better_matches(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<BetterMatch>> {
    library.better_matches().await.map_err(fail(None))
}

/// Every input matching offers one kind of a light session, best first, with
/// its evaluation and cautions (CAL-FR-05): what Reassign offers, the top one
/// included. Read-only; no pin changes.
///
/// # Errors
/// `NotFound` for an unknown session; `InvalidInput` for one that is not a
/// light session; `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn calibration_candidates(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
    kind: InputKind,
) -> Reply<Vec<MatchOffer>> {
    library.calibration_candidates(session_id, kind).await.map_err(fail(Some(session_id)))
}
