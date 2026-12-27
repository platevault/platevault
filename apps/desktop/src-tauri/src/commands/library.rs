// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Clean library IPC (spec 064 `contracts/library.md`, version 1).
//!
//! Registered only by the isolated rebuilt shell ([`crate::library_shell`]); no
//! legacy command reaches this catalog and these commands never touch legacy
//! state. Every handler returns only after its catalog transaction commits and
//! reports failures as [`ErrorResponse`] naming the affected identity and scope.
//! Source images are only ever read.
//!
//! `Reply` is every library-shell command's reply, and `fail`/`fail_at` its
//! conversion: a [`LibraryError`] reaches the client as its stable
//! [`platevault_core::LibraryErrorCode`] with structured params, worded by the
//! desktop catalogues' `err_library_<code>` messages. The error's English
//! `Display` goes to the log only.

use std::sync::Arc;

use contracts_core::captures::NewCaptures;
use persistence_library::{
    CorrectionPreview, LocationFailure, SessionFilter, SessionQuery, SessionSummary, TrashedPage,
    TrashedQuery,
};
use platevault_core::library::{ConfirmedCorrection, InventoryProbe, Library, LibrarySession};
use platevault_core::new_captures::CaptureWatch;
use platevault_core::storage::DuplicateCandidate;
use platevault_core::targets::{user_target, TargetQuery, TargetSearchHit, UserTargetInput};
use platevault_core::{
    ActivityOperation, ActivityRecordInput, Asset, Association, AssociationState, CorrectionInput,
    Equipment, ErrorResponse, ExpectedAsset, ExpectedSession, LibraryError, Location, LocationRole,
    NativePath, Provenance, Quality, RemapReview, RetireReview, Revision, ScanOperation,
    TargetCandidate, TargetCone, TargetCoverage, TargetRecord,
};
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

pub(super) type Reply<T> = Result<T, ErrorResponse>;

/// Stable wire failure for `identity`, keeping any scope the error carries.
pub(crate) fn fail(identity: Option<Uuid>) -> impl FnOnce(LibraryError) -> ErrorResponse {
    move |error| report(&error, identity, None)
}

/// Stable wire failure for `identity` at the native `scope` the request named.
fn fail_at(
    identity: Option<Uuid>,
    scope: NativePath,
) -> impl FnOnce(LibraryError) -> ErrorResponse {
    move |error| report(&error, identity, Some(scope))
}

fn report(
    error: &LibraryError,
    identity: Option<Uuid>,
    scope: Option<NativePath>,
) -> ErrorResponse {
    let response = error.response(identity, scope);
    tracing::warn!(
        code = response.code.as_str(),
        identity = ?response.identity,
        "{error}"
    );
    response
}

/// A registered location with its last recorded access failure, if any.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct LocationState {
    pub location: Location,
    pub failure: Option<LocationFailure>,
}

/// Source of an explicitly saved target. Provenance is never client-asserted:
/// seed candidates come from the bundled dataset, provider candidates from a
/// fresh resolve, user candidates from the shared user-target rules.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
#[derive(specta::Type)]
pub enum TargetInput {
    Seed { id: Uuid },
    User(UserTargetInput),
    Provider { query: String },
}

/// A rig's fields. Its parts are saved records named by id: the camera's
/// model, the telescope's name, and the camera's Mono/OSC kind and sensor
/// geometry are derived from them, never taken from the caller (rc.4 F-20).
/// `id` is absent on create.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct EquipmentInput {
    pub id: Option<Uuid>,
    pub name: String,
    pub camera_id: Option<Uuid>,
    pub telescope_id: Option<Uuid>,
    pub reducer_id: Option<Uuid>,
    pub focal_length_mm: Option<f64>,
}

/// Register a read-only location; nothing is scanned or modified.
///
/// # Errors
/// `InvalidInput`/`Conflict` for an invalid or overlapping root, source errors
/// when the root identity cannot be observed.
#[tauri::command]
#[specta::specta]
pub async fn library_register_location(
    library: State<'_, Arc<Library>>,
    path: NativePath,
    display_name: String,
    role: LocationRole,
) -> Reply<Location> {
    let scope = path.clone();
    library.register_location(path, display_name, role).await.map_err(fail_at(None, scope))
}

/// Registered locations with availability, last observation, access failure
/// and, while online, the free space and low-space flag of their volume.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_list_locations(library: State<'_, Arc<Library>>) -> Reply<Vec<LocationState>> {
    let states = library.list_location_states().await.map_err(fail(None))?;
    Ok(states.into_iter().map(|(location, failure)| LocationState { location, failure }).collect())
}

/// Durably record a Running scan of the whole location and start it off the UI thread.
///
/// # Errors
/// `InvalidInput` when a scan is already running; `NotFound` for an unknown location.
#[tauri::command]
#[specta::specta]
pub async fn library_start_scan(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
) -> Reply<ScanOperation> {
    library.inner().start_scan(location_id, None).await.map_err(fail(Some(location_id)))
}

/// Like [`library_start_scan`], and also read every frame that holds a bound
/// digest, so a rewrite that kept its size, mtime and file id is found. It reads
/// those files in full, so the user asks for it.
///
/// # Errors
/// As [`library_start_scan`].
#[tauri::command]
#[specta::specta]
pub async fn library_start_content_verify_scan(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
) -> Reply<ScanOperation> {
    library
        .inner()
        .start_content_verify_scan(location_id, None)
        .await
        .map_err(fail(Some(location_id)))
}

/// Durable counts, scopes, per-item issues and state of one scan.
///
/// # Errors
/// `NotFound` for an unknown operation.
#[tauri::command]
#[specta::specta]
pub async fn library_scan_status(
    library: State<'_, Arc<Library>>,
    operation_id: Uuid,
) -> Reply<ScanOperation> {
    library.catalog().scan_status(operation_id).await.map_err(fail(Some(operation_id)))
}

/// Request cancellation; the returned status may still be Running.
///
/// # Errors
/// `NotFound` for an unknown operation; `SourceUnavailable` when its supervisor is gone.
#[tauri::command]
#[specta::specta]
pub async fn library_cancel_scan(
    library: State<'_, Arc<Library>>,
    operation_id: Uuid,
) -> Reply<ScanOperation> {
    library.cancel_scan(operation_id).await.map_err(fail(Some(operation_id)))
}

/// Session summaries, newest night first; browsing measures nothing. Sessions
/// lists light sessions of Captures locations; `filter` `trashed` lists the
/// sessions holding Trashed frames, summarized over those frames (LIB-FR-16/18).
/// `needs_target` lists the sessions with no confirmed Target and
/// `not_in_any_project` those with one that no Project holds
/// (`project_sessions`, LIB-FR-17, PRJ-FR-19); matching a Project's subjects
/// and rigs only makes a session a suggestion, and neither filter adds one.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_list_sessions(
    library: State<'_, Arc<Library>>,
    location_id: Option<Uuid>,
    include_superseded: Option<bool>,
    filter: Option<SessionFilter>,
    offset: u32,
    limit: u32,
) -> Reply<Vec<SessionSummary>> {
    let query = SessionQuery {
        location_id,
        include_superseded: include_superseded.unwrap_or(false),
        filter,
        offset,
        limit,
    };
    library
        .catalog()
        .list_sessions_hashed(&query, InventoryProbe::default())
        .await
        .map_err(fail(location_id))
}

/// One page of a session's Trashed frames, newest trash first, from one
/// snapshot: each kept record with its last-observed metadata and the
/// operation that trashed it (LIB-FR-18, LIB-AC-19). `after` is the page
/// before's `next` cursor; `limit` is capped at the library's page cap.
///
/// # Errors
/// `InvalidInput` for an unknown cursor; `PersistenceFailure` when the catalog
/// cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_trashed_assets(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
    after: Option<String>,
    limit: u32,
) -> Reply<TrashedPage> {
    let query = TrashedQuery { session_id: Some(session_id), after, limit };
    library.catalog().trashed_assets(&query).await.map_err(fail(Some(session_id)))
}

/// Session assets, observed/effective metadata, associations, lineage and
/// offline target assessments.
///
/// # Errors
/// `NotFound` for an unknown session.
#[tauri::command]
#[specta::specta]
pub async fn library_session(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
) -> Reply<LibrarySession> {
    library.session(session_id).await.map_err(fail(Some(session_id)))
}

/// A session's Duplicates review (LIB-FR-22, J38 S11): one group per SHA-256
/// its live frames share with another live copy in a registered location,
/// each with every copy's location. Read-only: no kept copy, no removal.
///
/// # Errors
/// `NotFound` for an unknown session.
#[tauri::command]
#[specta::specta]
pub async fn library_session_duplicates(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
) -> Reply<Vec<DuplicateCandidate>> {
    library.session_duplicates(session_id).await.map_err(fail(Some(session_id)))
}

/// Set a session's name and notes (LIB-FR-28): a blank value clears it, and the
/// name then reads as the derived label. Works whichever Project holds the
/// session, a Closed or Archived one included; only a Trashed session is
/// refused. The edit does not change the session's decision revision.
///
/// # Errors
/// `Conflict` for a stale revision or a superseded session; `NotFound` for an
/// unknown session; `InvalidInput` for a Trashed session or a name or notes
/// text past its limit.
#[tauri::command]
#[specta::specta]
pub async fn library_session_update(
    library: State<'_, Arc<Library>>,
    session_id: Uuid,
    expected_decision_revision: Revision,
    name: Option<String>,
    notes: Option<String>,
) -> Reply<platevault_core::Session> {
    library
        .catalog()
        .edit_session(session_id, expected_decision_revision, name.as_deref(), notes.as_deref())
        .await
        .map_err(fail(Some(session_id)))
}

/// Durable correction plan setting `field` to `value` on every expected asset;
/// proposed sessions/lineage are computed without changing the catalog.
///
/// # Errors
/// `Conflict` for stale expectations; `InvalidInput` for an unknown field or value type.
#[tauri::command]
#[specta::specta]
pub async fn library_preview_metadata(
    library: State<'_, Arc<Library>>,
    expected: Vec<ExpectedAsset>,
    field: String,
    // `JsonAny` is `serde_json::Value` on the wire; the bindings can't type a
    // bare `Value` argument (specta inlines its recursive shape forever).
    value: contracts_core::JsonAny,
) -> Reply<CorrectionPreview> {
    let corrections = expected
        .iter()
        .map(|asset| CorrectionInput {
            asset_id: asset.asset_id,
            field: field.clone(),
            value: value.0.clone(),
        })
        .collect::<Vec<_>>();
    library
        .preview_correction(&expected, &corrections)
        .await
        .map_err(|error| fail(None)(request_field(error)))
}

/// The command's own `field` or `value` for a refusal of the correction it
/// built from them, so the client finds the field it sent (063 FR-045).
fn request_field(error: LibraryError) -> LibraryError {
    match error {
        LibraryError::InvalidField { field, message } => {
            let path = field.as_str();
            let sent = path.strip_prefix("corrections.").and_then(|rest| rest.split_once('.'));
            match sent {
                Some((_, name @ ("field" | "value"))) => LibraryError::invalid_field(name, message),
                _ => LibraryError::InvalidField { field, message },
            }
        }
        other => other,
    }
}

/// Apply a reviewed plan atomically with regroup and lineage, then re-derive the
/// target suggestions of the resulting sessions; headers are untouched.
///
/// # Errors
/// `Conflict` with no changes when any expectation is stale or differs from the plan.
/// A suggestion refresh failure after commit is reported in `associationRefresh`.
#[tauri::command]
#[specta::specta]
pub async fn library_confirm_metadata(
    library: State<'_, Arc<Library>>,
    preview_id: Uuid,
    expected: Vec<ExpectedAsset>,
) -> Reply<ConfirmedCorrection> {
    library.confirm_correction(preview_id, &expected).await.map_err(fail(Some(preview_id)))
}

/// Record a fingerprint- and digest-bound quality decision; membership is unchanged.
///
/// # Errors
/// `Conflict` for stale expectations; `IdentityConflict` when source bytes changed.
#[tauri::command]
#[specta::specta]
pub async fn library_set_quality(
    library: State<'_, Arc<Library>>,
    expected: Vec<ExpectedAsset>,
    state: Quality,
) -> Reply<Vec<Asset>> {
    library
        .catalog()
        .set_quality(&expected, state, InventoryProbe::default())
        .await
        .map_err(fail(None))
}

/// Offline seed plus saved targets by text and/or cone, with distinct provenance.
///
/// # Errors
/// `InvalidInput` for a zero limit, unsearchable text, an invalid cone or neither filter.
#[tauri::command]
#[specta::specta]
pub async fn library_search_targets(
    library: State<'_, Arc<Library>>,
    query: Option<String>,
    cone: Option<TargetCone>,
    limit: usize,
) -> Reply<Vec<TargetSearchHit>> {
    library.search_targets(&TargetQuery { text: query, cone, limit }).await.map_err(fail(None))
}

/// Qualified provider candidate; nothing is saved.
///
/// # Errors
/// `ProviderUnavailable` when offline or unconfigured; `NotFound`/`InvalidInput` otherwise.
#[tauri::command]
#[specta::specta]
pub async fn library_resolve_target(
    library: State<'_, Arc<Library>>,
    query: String,
) -> Reply<TargetCandidate> {
    library.resolve_target(&query).await.map_err(fail(None))
}

/// Durably save a seed, user or provider target and its aliases.
///
/// # Errors
/// `NotFound` for an unknown seed id; `Conflict` for a stale or duplicate revision;
/// resolver errors for provider targets.
#[tauri::command]
#[specta::specta]
pub async fn library_save_target(
    library: State<'_, Arc<Library>>,
    target: TargetInput,
    expected_revision: Option<Revision>,
) -> Reply<TargetRecord> {
    let candidate = match target {
        TargetInput::Seed { id } => library
            .seed_target(id)
            .ok_or_else(|| LibraryError::NotFound(format!("seed target {id}")))
            .map_err(fail(Some(id)))?,
        TargetInput::User(input) => user_target(&input).map_err(fail(None))?,
        TargetInput::Provider { query } => {
            library.resolve_target(&query).await.map_err(fail(None))?
        }
    };
    library
        .catalog()
        .save_target(&candidate, expected_revision)
        .await
        .map_err(fail(Some(candidate.id)))
}

/// Explicitly confirm a saved target for sessions; capture keys are unchanged.
///
/// # Errors
/// `Conflict` (with successors) for stale or superseded sessions; `NotFound` for an
/// unsaved target.
#[tauri::command]
#[specta::specta]
pub async fn library_associate_target(
    library: State<'_, Arc<Library>>,
    expected: Vec<ExpectedSession>,
    target_id: Uuid,
) -> Reply<Vec<Association>> {
    library.catalog().associate_target(&expected, target_id).await.map_err(fail(Some(target_id)))
}

/// Durably save confirmed user equipment evidence, as one user submit:
/// `submission_id` is minted once per submit and sent again on each retry, so
/// a retry of a save that committed returns its recorded result and writes
/// nothing (PLAN-EQ-FR-06).
///
/// # Errors
/// `InvalidInput` for invalid fields, an update without an id or a
/// `submission_id` already used for another request; `Conflict` for a stale
/// revision.
#[tauri::command]
#[specta::specta]
pub async fn library_save_equipment(
    library: State<'_, Arc<Library>>,
    equipment: EquipmentInput,
    expected_revision: Option<Revision>,
    submission_id: Uuid,
) -> Reply<Equipment> {
    let submission = super::rigs::submission(
        submission_id,
        "library_save_equipment",
        &(&equipment, expected_revision),
    )?;
    let id = match (equipment.id, expected_revision) {
        (Some(id), _) => id,
        (None, None) => Uuid::new_v4(),
        (None, Some(_)) => {
            return Err(report(
                &LibraryError::InvalidInput("an equipment update needs the equipment id".into()),
                None,
                None,
            ))
        }
    };
    let catalog = library.catalog();
    let (camera, telescope) = catalog
        .rig_parts(
            id,
            equipment.id.is_some(),
            equipment.camera_id,
            equipment.telescope_id,
            equipment.reducer_id,
        )
        .await
        .map_err(fail(Some(id)))?;
    let record = Equipment {
        id,
        name: equipment.name,
        camera: camera.as_ref().map(|camera| camera.model.clone()),
        telescope: telescope.map(|telescope| telescope.name),
        focal_length_mm: equipment.focal_length_mm,
        pixel_size_um: camera.as_ref().and_then(|camera| camera.pixel_size_um),
        sensor_width_px: camera.as_ref().and_then(|camera| camera.sensor_width_px),
        sensor_height_px: camera.as_ref().and_then(|camera| camera.sensor_height_px),
        color_kind: camera.as_ref().and_then(|camera| camera.color_kind),
        decision_revision: expected_revision.unwrap_or_default(),
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    library
        .catalog()
        .save_equipment_as(&record, expected_revision, Some(&submission))
        .await
        .map_err(fail(Some(id)))
}

/// Rigs saved with a camera or telescope name that matches no record, for
/// the UI to flag. Nothing is changed or created.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_unlinked_rigs(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<platevault_core::UnlinkedRig>> {
    library.catalog().unlinked_rigs().await.map_err(fail(None))
}

/// Every saved rig, by name: the rig pickers' list (id, name and the
/// revision a later save or delete expects).
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_equipment(library: State<'_, Arc<Library>>) -> Reply<Vec<Equipment>> {
    library.catalog().list_equipment().await.map_err(fail(None))
}

/// Delete a rig nothing refers to, with its filter list; nothing cascades.
///
/// # Errors
/// `InvalidInput` while a session, Project or rig version uses the rig, and
/// then nothing changes; `Conflict` for a stale revision; `NotFound` for
/// unknown equipment.
#[tauri::command]
#[specta::specta]
pub async fn library_delete_equipment(
    library: State<'_, Arc<Library>>,
    equipment_id: Uuid,
    expected_revision: Revision,
) -> Reply<()> {
    library
        .catalog()
        .delete_equipment(equipment_id, expected_revision)
        .await
        .map_err(fail(Some(equipment_id)))
}

/// Explicitly confirm saved equipment for sessions; source evidence stays inspectable.
///
/// # Errors
/// `Conflict` (with successors) for stale or superseded sessions; `NotFound` for
/// unknown equipment.
#[tauri::command]
#[specta::specta]
pub async fn library_confirm_equipment(
    library: State<'_, Arc<Library>>,
    expected: Vec<ExpectedSession>,
    equipment_id: Uuid,
) -> Reply<Vec<Association>> {
    library.confirm_equipment(&expected, equipment_id).await.map_err(fail(Some(equipment_id)))
}

/// Effective captured/usable/unreviewed exposure per session, location and
/// availability, labelled with the oldest last verification behind usable
/// exposure. Reading coverage starts no rehash.
///
/// # Errors
/// `NotFound` for an unknown target.
#[tauri::command]
#[specta::specta]
pub async fn library_target_coverage(
    library: State<'_, Arc<Library>>,
    target_id: Uuid,
) -> Reply<TargetCoverage> {
    library.catalog().target_coverage(target_id).await.map_err(fail(Some(target_id)))
}

/// Durable per-asset identity/digest review of moving a location to
/// `proposed_path`, against its current revision; no file is written.
///
/// # Errors
/// `NotFound` for an unknown location; source errors when the proposed root
/// cannot be observed.
#[tauri::command]
#[specta::specta]
pub async fn library_review_remap(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
    proposed_path: NativePath,
) -> Reply<RemapReview> {
    let location =
        library.catalog().location(location_id).await.map_err(fail(Some(location_id)))?;
    let scope = proposed_path.clone();
    library
        .review_remap(location_id, location.decision_revision, proposed_path)
        .await
        .map_err(fail_at(Some(location_id), scope))
}

/// Apply a reviewed remap atomically after revalidating every asset.
///
/// # Errors
/// `Conflict`/`IdentityConflict`/`NoByteProof` leave every path unchanged.
#[tauri::command]
#[specta::specta]
pub async fn library_apply_remap(
    library: State<'_, Arc<Library>>,
    review_id: Uuid,
    expected_revision: Revision,
) -> Reply<Location> {
    library.apply_remap(review_id, expected_revision).await.map_err(fail(Some(review_id)))
}

/// New files per online Captures location, the same payload the
/// `library_new_captures` event carries after every change.
#[tauri::command]
#[specta::specta]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // Tauri injects the managed state by value
pub fn library_new_captures(captures: State<'_, CaptureWatch>) -> NewCaptures {
    desktop_services::captures::new_captures(&captures.counts())
}

/// Durable display name change; no scan or source change.
///
/// # Errors
/// `Conflict` for a stale revision; `InvalidInput` for an empty name.
#[tauri::command]
#[specta::specta]
pub async fn library_update_location(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
    display_name: String,
    expected_decision_revision: Revision,
) -> Reply<Location> {
    library
        .catalog()
        .update_location(location_id, expected_decision_revision, &display_name)
        .await
        .map_err(fail(Some(location_id)))
}

/// Record and start a new scan of a failed scope; the root rescans the whole location.
///
/// # Errors
/// `InvalidInput` for an escaping scope, or when a scan is running.
#[tauri::command]
#[specta::specta]
pub async fn library_retry_scope(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
    scope: NativePath,
) -> Reply<ScanOperation> {
    let reported = scope.clone();
    library
        .inner()
        .retry_scope(location_id, scope)
        .await
        .map_err(fail_at(Some(location_id), reported))
}

/// Restore access only at the verified same volume and root identity.
///
/// # Errors
/// `IdentityConflict` when the root differs (remap review required); `Conflict`
/// for a stale revision.
#[tauri::command]
#[specta::specta]
pub async fn library_reselect_location(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
    path: NativePath,
    expected_decision_revision: Revision,
) -> Reply<Location> {
    let scope = path.clone();
    library
        .reselect_location(location_id, expected_decision_revision, path)
        .await
        .map_err(fail_at(Some(location_id), scope))
}

/// Durable Retire location review naming the location, root, availability and
/// decision revision and the Projects and calibration records that hold its
/// copies. Retiring deletes, moves or modifies no file.
///
/// # Errors
/// `InvalidInput` for a retired location; `Conflict` when its copies changed while
/// references were read; `NotFound` for an unknown location.
#[tauri::command]
#[specta::specta]
pub async fn library_review_retire_location(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
) -> Reply<RetireReview> {
    library.review_retire_location(location_id).await.map_err(fail(Some(location_id)))
}

/// Confirm a reviewed Retire location: the location and every reference are
/// re-read, copies read Retired and leave integration totals, and the root
/// stops blocking registration. Reads and changes no file bytes, so no rehash
/// applies.
///
/// # Errors
/// `Conflict` for a stale review or revision, for availability that differs from
/// the review, or while a scan of the location is Running; `InvalidInput` for an
/// applied review or a retired location.
#[tauri::command]
#[specta::specta]
pub async fn library_retire_location(
    library: State<'_, Arc<Library>>,
    review_id: Uuid,
    location_id: Uuid,
    expected_revision: Revision,
) -> Reply<Location> {
    library
        .retire_location(review_id, location_id, expected_revision)
        .await
        .map_err(fail(Some(location_id)))
}

/// Durable scan operations newest first, including interrupted ones.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_list_operations(
    library: State<'_, Arc<Library>>,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
) -> Reply<Vec<ScanOperation>> {
    library.catalog().list_operations(location_id, offset, limit).await.map_err(fail(location_id))
}

/// One location's catalogued frames: how many and the bytes they take.
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocationFootprint {
    pub location_id: Uuid,
    pub frame_count: u64,
    pub footprint_bytes: u64,
}

/// Every registered location's frame count and footprint: its live frames not
/// recorded Missing and the bytes they take (LIB-FR-21).
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_location_footprints(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<LocationFootprint>> {
    let footprints = library.catalog().location_footprints().await.map_err(fail(None))?;
    Ok(footprints
        .into_iter()
        .map(|f| LocationFootprint {
            location_id: f.location_id,
            frame_count: f.frame_count,
            footprint_bytes: f.footprint_bytes,
        })
        .collect())
}

/// A retired Results location with its notice still showing.
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RetiredResultsNotice {
    pub location_id: Uuid,
    pub name: String,
    pub masters_not_adopted: u64,
}

/// The notices for Results locations the catalog retired, not yet dismissed:
/// each names the location and the master candidates in it that no adoption
/// took in (LIB-FR-32, LIB-AC-48). Read-only.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_retired_results_notices(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<RetiredResultsNotice>> {
    let notices = library.retired_results_notices().await.map_err(fail(None))?;
    Ok(notices
        .into_iter()
        .map(|n| RetiredResultsNotice {
            location_id: n.location_id,
            name: n.name,
            masters_not_adopted: n.masters_not_adopted,
        })
        .collect())
}

/// Dismiss one retired Results location's notice; it does not come back.
///
/// # Errors
/// `NotFound` when the location has no notice.
#[tauri::command]
#[specta::specta]
pub async fn library_dismiss_retired_results_notice(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
) -> Reply<()> {
    library
        .catalog()
        .dismiss_retired_results_notice(location_id)
        .await
        .map_err(fail(Some(location_id)))
}

/// The folders of one location no finished scan has read since they failed,
/// newest failure first, the root left out (LIB-FR-06).
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn library_unread_scopes(
    library: State<'_, Arc<Library>>,
    location_id: Uuid,
) -> Reply<Vec<NativePath>> {
    library.catalog().unread_scopes(location_id).await.map_err(fail(Some(location_id)))
}

/// Durable Activity in one common status vocabulary, newest first: scans, measurement
/// runs, Imports, transfers, refusals and failed saves, read in one snapshot. A
/// location filter lists that location's scans only; a Project filter lists the
/// rows that name that Project as their subject, cut before the page is taken.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn activity_list_operations(
    library: State<'_, Arc<Library>>,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
    project_id: Option<Uuid>,
) -> Reply<Vec<ActivityOperation>> {
    let catalog = library.catalog();
    match project_id {
        Some(project) => catalog
            .activity_project_operations(project, offset, limit)
            .await
            .map_err(fail(Some(project))),
        None => {
            catalog.activity_operations(location_id, offset, limit).await.map_err(fail(location_id))
        }
    }
}

/// The transfers and archive moves running now, newest first: the cheap read
/// the status bar polls, whose cost follows the running work, not the history.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn activity_running_operations(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<ActivityOperation>> {
    library.catalog().running_activity_operations().await.map_err(fail(None))
}

/// Record a refusal or failed save the UI saw, so Activity lists it with its
/// identity and retry. Returns the row Activity will list.
///
/// # Errors
/// `InvalidInput` for a blank action, subject kind or reason.
#[tauri::command]
#[specta::specta]
pub async fn activity_record(
    library: State<'_, Arc<Library>>,
    events: State<'_, super::settings_activity::ActivityEvents>,
    input: ActivityRecordInput,
) -> Reply<ActivityOperation> {
    let row = library.catalog().record_activity(&input).await.map_err(fail(input.subject.id))?;
    events.announce(&row);
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(error: LibraryError) -> Option<String> {
        match request_field(error) {
            LibraryError::InvalidField { field, .. } => Some(field.to_string()),
            _ => None,
        }
    }

    /// The preview takes one `field` and `value`; a refusal of either names
    /// it, not the correction list the command builds from them.
    #[test]
    fn a_refused_preview_names_the_field_or_value_it_was_sent() {
        let refused = |path: &str| LibraryError::invalid_field(path, "refused");
        assert_eq!(field(refused("corrections.0.field")).as_deref(), Some("field"));
        assert_eq!(field(refused("corrections.3.value")).as_deref(), Some("value"));
        assert_eq!(field(refused("expected.1.assetId")).as_deref(), Some("expected.1.assetId"));
        assert_eq!(field(LibraryError::InvalidInput("plain".into())), None);
    }
}
