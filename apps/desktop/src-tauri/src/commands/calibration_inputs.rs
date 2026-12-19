// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration inputs and master adoption IPC (spec 068 as amended by D-W5,
//! D-W37 and D-W55).
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`])
//! under its `calibration` block; the legacy `commands/calibration.rs` and
//! `commands/calibration_tolerances.rs` stay unregistered there. Matching runs
//! at ingestion and is pinned on the session, so no command here matches or
//! decides calibration. Adoption carries `expectedRevision` (the review's
//! revision) and returns the settled operation only after its transaction
//! commits; no read starts a rehash, and adoption writes only a new file at
//! the reviewed destination. Failures follow the library
//! [`platevault_core::ErrorResponse`] conventions, naming the input, source or
//! review.

use std::sync::Arc;

use persistence_library::{CalibrationInputDetail, CalibrationInputSummary, InputQuery};
use platevault_core::calibration_import::{MasterImportPick, MasterImportResult, MasterImportRow};
use platevault_core::library::Library;
use platevault_core::{
    AdoptionDestination, AdoptionOperation, AdoptionReview, AdoptionSource, AdoptionState,
    CandidateRef, CustodyFact, InputForm, InputKind, MasterTrashReport, MasterTrashReview,
    OwnCopyTrashReport, OwnCopyTrashReview, Revision,
};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};
use super::project_wrap_up::WrapUpTrash;

/// Raw sets, adopted masters and detected candidates in group order, with
/// evidence, missing evidence, availability counts and provenance. Retired
/// and Trashed copies are omitted, and so are hidden masters unless
/// `show_hidden` is set (CAL-FR-16). Read-only.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn calibration_list_inputs(
    library: State<'_, Arc<Library>>,
    kind: Option<InputKind>,
    form: Option<InputForm>,
    location_id: Option<Uuid>,
    show_hidden: Option<bool>,
    offset: u32,
    limit: u32,
) -> Reply<Vec<CalibrationInputSummary>> {
    let query = InputQuery {
        kind,
        form,
        location_id,
        show_hidden: show_hidden.unwrap_or(false),
        offset,
        limit,
    };
    library.calibration_inputs(&query).await.map_err(fail(location_id))
}

/// One input's evidence, members, excluded members, availability and
/// provenance: a raw set, an adopted master or a candidate `assetId`. Read-only.
///
/// # Errors
/// `NotFound` for an input that is not listed at that revision.
#[tauri::command]
#[specta::specta]
pub async fn calibration_input(
    library: State<'_, Arc<Library>>,
    input: CandidateRef,
) -> Reply<CalibrationInputDetail> {
    library.calibration_input(&input).await.map_err(fail(Some(input.id())))
}

/// A durable adoption review after hashing the source and checking the
/// destination. Writes no file.
///
/// # Errors
/// `IdentityConflict` scoped to an existing destination entry or a changed
/// source; `InvalidInput` for a source that is no listed master candidate or
/// a destination that is no Calibration location; `Conflict` for a stale
/// source; `SourceUnavailable` for an offline location.
#[tauri::command]
#[specta::specta]
pub async fn calibration_review_adoption(
    library: State<'_, Arc<Library>>,
    source: AdoptionSource,
    destination: AdoptionDestination,
) -> Reply<AdoptionReview> {
    let identity = match &source {
        AdoptionSource::Asset { asset_id, .. } => *asset_id,
        AdoptionSource::Offer { offer_id, .. } => *offer_id,
    };
    library.calibration_review_adoption(&source, &destination).await.map_err(fail(Some(identity)))
}

/// Confirm a review and return the settled operation: `completed` with its
/// master, or `failed` with the phase and error and no master.
///
/// # Errors
/// `Conflict` for a stale or adopted review, or one whose operation failed
/// because the source changed (spent: review the current bytes again, naming
/// the leftover copy as its scope); `OwnCopy` for `PlateVault`'s own unregistered
/// copy at the destination (its identity names the adoption operation that
/// left it); `IdentityConflict` for any other occupant of the destination.
#[tauri::command]
#[specta::specta]
pub async fn calibration_adopt(
    library: State<'_, Arc<Library>>,
    review_id: Uuid,
    expected_revision: Revision,
) -> Reply<AdoptionOperation> {
    library.calibration_adopt(review_id, expected_revision).await.map_err(fail(Some(review_id)))
}

/// Durable adoption operations, including `interrupted` ones after restart.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn calibration_list_adoptions(
    library: State<'_, Arc<Library>>,
    state: Option<AdoptionState>,
    offset: u32,
    limit: u32,
) -> Reply<Vec<AdoptionOperation>> {
    library.calibration_list_adoptions(state, offset, limit).await.map_err(fail(None))
}

/// The review of moving `PlateVault`'s own unregistered copy at an adoption
/// destination to the OS Trash (CAL-FR-07, STO-FR-04/05), for the adoption
/// operation an `own_copy` refusal names. Moves nothing.
///
/// # Errors
/// `NotFound` for an unknown operation; `InvalidInput` when it left no
/// unregistered copy; `IdentityConflict` when the file at the destination is
/// no longer that copy.
#[tauri::command]
#[specta::specta]
pub async fn calibration_review_own_copy_trash(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    operation_id: Uuid,
) -> Reply<OwnCopyTrashReview> {
    library
        .calibration_review_own_copy_trash(operation_id, trash.get())
        .await
        .map_err(fail(Some(operation_id)))
}

/// Move the reviewed own copy to the OS Trash, re-verified first. Adoption is
/// reviewed again afterwards; the copy is never reused or registered.
///
/// # Errors
/// `Conflict` when the review moved since; the errors of
/// `calibration_review_own_copy_trash`.
#[tauri::command]
#[specta::specta]
pub async fn calibration_trash_own_copy(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    operation_id: Uuid,
    digest: String,
) -> Reply<OwnCopyTrashReport> {
    library
        .calibration_trash_own_copy(operation_id, &digest, trash.get())
        .await
        .map_err(fail(Some(operation_id)))
}

/// The review of moving a whole library master to the OS Trash (CAL-FR-17,
/// CAL-AC-20): each file with its identity and SHA-256, and the sessions
/// pinned on it. Moves nothing.
///
/// # Errors
/// `NotFound` for an unknown master; `InvalidInput` with a master refusal
/// (`used_by_project`, `project_closed`, `project_archived`) naming the
/// Projects; `IdentityConflict` when a file is no longer the recorded one.
#[tauri::command]
#[specta::specta]
pub async fn calibration_trash_master_review(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    master_id: Uuid,
) -> Reply<MasterTrashReview> {
    library
        .calibration_trash_master_review(master_id, trash.get())
        .await
        .map_err(fail(Some(master_id)))
}

/// Move the reviewed master's files to the OS Trash, each re-verified first,
/// then remove the master. A file that did not move keeps its record and
/// pins; the report names it.
///
/// # Errors
/// `Conflict` when the review moved since; the errors of
/// `calibration_trash_master_review`.
#[tauri::command]
#[specta::specta]
pub async fn calibration_trash_master(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    master_id: Uuid,
    digest: String,
) -> Reply<MasterTrashReport> {
    library
        .calibration_trash_master(master_id, &digest, trash.get())
        .await
        .map_err(fail(Some(master_id)))
}

/// Candidate masters, adopted masters and retained adoption sources with
/// their fingerprints (STO seam), library-wide. Read-only.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn calibration_custody_facts(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<CustodyFact>> {
    library.calibration_custody_facts().await.map_err(fail(None))
}

/// Preview the picked master files (CAL-FR-13, CAL-AC-15): each file's kind,
/// camera, gain, offset, temperature and exposure from its headers and its
/// match against the library (New, New version, Duplicate), or why it is no
/// master. Writes and imports nothing.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read; `InvalidInput` for a
/// chosen camera no rig holds.
#[tauri::command]
#[specta::specta]
pub async fn calibration_import_masters_preview(
    library: State<'_, Arc<Library>>,
    picks: Vec<MasterImportPick>,
) -> Reply<Vec<MasterImportRow>> {
    library.calibration_import_masters_preview(picks).await.map_err(fail(None))
}

/// Confirm an import: copy each new or new-version master into the
/// Calibration location `location_id` under the adoption custody rules,
/// skipping a Duplicate and naming what is not imported. One file failing
/// leaves the others to run.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn calibration_import_masters_confirm(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
    picks: Vec<MasterImportPick>,
) -> Reply<Vec<MasterImportResult>> {
    library
        .calibration_import_masters_confirm(location_id, picks)
        .await
        .map_err(fail(Some(location_id)))
}
