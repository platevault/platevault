// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Rig filter-list, camera, telescope, reducer and filter-record IPC (spec 072
//! PLAN-EQ-FR-01..06, -08, LIB-FR-05 unknown filter part; D-W87, D-W155),
//! registered by the isolated library shell under its planning block.
//!
//! A failed save returns its [`platevault_core::ErrorResponse`] with the last
//! saved list still in effect; the UI keeps the edit unsaved and retries it
//! with the same expected revision. A filter is deleted by saving its rig's
//! list without it.
//!
//! Every save takes a `submissionId` the caller mints once per user submit
//! and sends again on each retry of it. A retry of a save that committed
//! returns the recorded result and writes nothing, so a lost reply never
//! makes a second record nor undoes another writer's later edit; the id
//! sent with another request is refused.

use std::sync::Arc;

use persistence_library::Submission;
use platevault_core::library::Library;
use platevault_core::writer_match_values;
use platevault_core::{
    Band, Camera, ColorKind, FilterRecord, FilterRecordEdit, FilterRemoval, LibraryError, Reducer,
    Revision, Rig, RigFilter, RigFilterValues, RigHiddenFilter, RigVersion, Telescope,
};
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// One filter on a saved list. `id` is absent for a filter new to the list, which carries `createId`: the id its record takes, chosen when the user added it and sent again on every retry, so a retry of a save that committed selects that record instead of creating a second one.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct RigFilterInput {
    pub id: Option<Uuid>,
    pub create_id: Option<Uuid>,
    pub name: String,
    pub match_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passbands: Option<Vec<platevault_model::passband::Passband>>,
    pub bands: Vec<Band>,
    /// Grade the filter by its bands' Moon curves; absent is off.
    #[serde(default)]
    pub curve_override: bool,
}

/// An edit of a listed filter's record, saved with the list: the fields the user changed (`null` keeps the saved one), at the record revision read.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct RigFilterEditInput {
    pub id: Uuid,
    pub revision: Revision,
    pub name: Option<String>,
    pub match_values: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passbands: Option<Vec<platevault_model::passband::Passband>>,
    pub bands: Option<Vec<Band>>,
    /// `null` or absent keeps the saved flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve_override: Option<bool>,
}

/// A listed filter the user took off the list, at the record revision read.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct RigFilterRemovalInput {
    pub id: Uuid,
    pub revision: Revision,
}

/// Editable fields for one camera create or update.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
#[allow(clippy::option_option)] // absent keeps, `null` clears, a value sets
pub struct CameraSaveInput {
    pub id: Option<Uuid>,
    pub model: String,
    pub alias: Option<String>,
    pub no_darks: bool,
    pub no_bias: bool,
    /// Mono or OSC. Each geometry field is three-way: absent keeps what the
    /// camera holds (a new camera holds none), `null` clears it, and a value
    /// sets it. An absent field stays out of the request, so a save sent
    /// before version 36 replays as the same one, and a clear is a different
    /// request from a keep.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<ColorKind>)]
    pub color_kind: Option<Option<ColorKind>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub pixel_size_um: Option<Option<f64>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<u32>)]
    pub sensor_width_px: Option<Option<u32>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<u32>)]
    pub sensor_height_px: Option<Option<u32>>,
}

/// A field that is in the request, `null` included: `Some(None)` for `null`.
/// A field left out takes `#[serde(default)]`, `None`.
#[allow(clippy::option_option)] // the three-way field of `CameraSaveInput`
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Editable fields for one telescope create or update.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct TelescopeSaveInput {
    pub id: Option<Uuid>,
    pub name: String,
    pub focal_length_mm: Option<f64>,
}

/// Editable fields for one reducer create or update.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct ReducerSaveInput {
    pub id: Option<Uuid>,
    pub name: String,
    // Required: specta renders a bare `f64` as `number | null` (serde writes
    // NaN as `null`), a payload this field cannot read.
    #[specta(type = specta_typescript::Number)]
    pub factor: f64,
}

/// Editable fields for one filter record create or update.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(specta::Type)]
pub struct FilterRecordSaveInput {
    pub id: Option<Uuid>,
    pub name: String,
    pub match_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passbands: Option<Vec<platevault_model::passband::Passband>>,
    pub bands: Vec<Band>,
    /// Grade the filter by its bands' Moon curves; absent is off.
    #[serde(default)]
    pub curve_override: bool,
}

/// The submission a retried write records (PLAN-EQ-FR-06): `submission_id` is
/// minted by the caller once per user submit and sent again on each retry,
/// so a retry of a write that committed returns its recorded result and
/// writes nothing. The same id with another request is refused.
pub(crate) fn submission<R: Serialize>(
    submission_id: Uuid,
    command: &str,
    request: &R,
) -> Reply<Submission> {
    Submission::new(submission_id, command, request).map_err(fail(None))
}

/// The id a record save writes: the input's for an edit, a new one for a
/// create; an update without an id is refused.
fn record_id(id: Option<Uuid>, expected_revision: Option<Revision>, what: &str) -> Reply<Uuid> {
    match (id, expected_revision) {
        (Some(id), _) => Ok(id),
        (None, None) => Ok(Uuid::new_v4()),
        (None, Some(_)) => Err(fail(None)(LibraryError::InvalidInput(format!(
            "a {what} update needs the {what} id"
        )))),
    }
}

/// A rig with its filter list, the bands it captures and its field of view.
///
/// # Errors
/// `NotFound` for unknown equipment.
#[tauri::command]
#[specta::specta]
pub async fn rig_filters_get(library: State<'_, Arc<Library>>, equipment_id: Uuid) -> Reply<Rig> {
    library.rig(equipment_id).await.map_err(fail(Some(equipment_id)))
}

/// Every saved rig as [`rig_filters_get`] reads one, by name.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_rig_filters(library: State<'_, Arc<Library>>) -> Reply<Vec<Rig>> {
    library.rigs().await.map_err(fail(None))
}

/// Every camera of the rigs, by model and then alias.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_cameras(library: State<'_, Arc<Library>>) -> Reply<Vec<Camera>> {
    library.catalog().cameras().await.map_err(fail(None))
}

/// Create a camera or edit it at its expected revision, leaving every rig version and calibration link unchanged. Its kind and sensor geometry are saved on the camera, mounted or not, and are what every rig whose latest version mounts it reads.
///
/// # Errors
/// `InvalidInput` for invalid camera fields, an alias/model collision or an edit without an id;
/// `Conflict` for a stale revision or a new id already in use;
/// `NotFound` for an edit of an unknown camera.
#[tauri::command]
#[specta::specta]
pub async fn library_save_camera(
    library: State<'_, Arc<Library>>,
    input: CameraSaveInput,
    expected_revision: Option<Revision>,
    submission_id: Uuid,
) -> Reply<Camera> {
    let submission =
        submission(submission_id, "library_save_camera", &(&input, expected_revision))?;
    let id = match (input.id, expected_revision) {
        (Some(id), _) => id,
        (None, None) => Uuid::new_v4(),
        (None, Some(_)) => {
            return Err(fail(None)(platevault_core::LibraryError::InvalidInput(
                "a camera update needs the camera id".into(),
            )))
        }
    };
    // An edit keeps each geometry field the request leaves out. An unknown
    // camera reads as none held, and the save below refuses it. Any other read
    // failure stops the save while a field is left out: it must not become a clear.
    let read = match expected_revision {
        Some(_) => Some(library.catalog().camera(id).await),
        None => None,
    };
    let camera = camera_to_save(id, expected_revision, input, read).map_err(fail(Some(id)))?;
    let mut saved =
        library.catalog().save_cameras_as(&[camera], Some(&submission)).await.map_err(|error| {
            let mut response = fail(Some(id))(error);
            if let Some(field) = response
                .field
                .as_ref()
                .and_then(|field| field.as_str().strip_prefix("0.").map(str::to_owned))
            {
                response.field = Some(platevault_core::FieldPath::new(&field));
            }
            response
        })?;
    Ok(saved.remove(0))
}

/// The camera a save writes: the request's fields, each geometry field the
/// request leaves out taken from the camera as `read` found it. `read` is
/// `None` for a create. An unknown camera holds nothing and the save refuses
/// it; any other read failure is returned while a geometry field is left out,
/// so the save writes nothing rather than a clear nobody asked for.
#[allow(clippy::option_option)] // see `CameraSaveInput`
fn camera_to_save(
    id: Uuid,
    expected_revision: Option<Revision>,
    input: CameraSaveInput,
    read: Option<Result<Camera, LibraryError>>,
) -> Result<Camera, LibraryError> {
    let held = match read {
        None | Some(Err(LibraryError::NotFound(_))) => None,
        Some(Ok(camera)) => Some(camera),
        Some(Err(error)) => {
            let all_given = input.color_kind.is_some()
                && input.pixel_size_um.is_some()
                && input.sensor_width_px.is_some()
                && input.sensor_height_px.is_some();
            if !all_given {
                return Err(error);
            }
            None
        }
    };
    let held = held.as_ref();
    Ok(Camera {
        id,
        model: input.model,
        alias: input.alias,
        no_darks: input.no_darks,
        no_bias: input.no_bias,
        color_kind: input.color_kind.unwrap_or_else(|| held.and_then(|c| c.color_kind)),
        pixel_size_um: input.pixel_size_um.unwrap_or_else(|| held.and_then(|c| c.pixel_size_um)),
        sensor_width_px: input
            .sensor_width_px
            .unwrap_or_else(|| held.and_then(|c| c.sensor_width_px)),
        sensor_height_px: input
            .sensor_height_px
            .unwrap_or_else(|| held.and_then(|c| c.sensor_height_px)),
        revision: expected_revision.unwrap_or_default(),
    })
}

/// Delete a camera nothing refers to; nothing cascades.
///
/// # Errors
/// `InvalidInput` while a rig version, a session's camera link, an adopted
/// master or a Project group uses the camera, and then nothing changes;
/// `Conflict` for a stale revision; `NotFound` for an unknown camera.
#[tauri::command]
#[specta::specta]
pub async fn library_delete_camera(
    library: State<'_, Arc<Library>>,
    camera_id: Uuid,
    expected_revision: Revision,
) -> Reply<()> {
    library
        .catalog()
        .delete_camera(camera_id, expected_revision)
        .await
        .map_err(fail(Some(camera_id)))
}

/// A rig's versions, oldest first: each names its telescope and reducer
/// records by id.
///
/// # Errors
/// `NotFound` for an unknown rig.
#[tauri::command]
#[specta::specta]
pub async fn library_list_rig_versions(
    library: State<'_, Arc<Library>>,
    rig_id: Uuid,
) -> Reply<Vec<RigVersion>> {
    library.catalog().rig_versions(rig_id).await.map_err(fail(Some(rig_id)))
}

/// Add an immutable dated version of a rig, which selects its camera,
/// telescope and reducer records by id; retrying a saved version returns it
/// unchanged. While a version names a telescope or reducer, neither can be
/// deleted.
///
/// # Errors
/// `InvalidInput` for invalid optics, a date the rig already has a version
/// from, or a reused id; `NotFound` for an unknown rig, camera, telescope or
/// reducer.
#[tauri::command]
#[specta::specta]
pub async fn library_add_rig_version(
    library: State<'_, Arc<Library>>,
    version: RigVersion,
) -> Reply<RigVersion> {
    library.catalog().add_rig_version(&version).await.map_err(fail(Some(version.rig_id)))
}

/// Every telescope record, by name.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_telescopes(library: State<'_, Arc<Library>>) -> Reply<Vec<Telescope>> {
    library.catalog().telescopes().await.map_err(fail(None))
}

/// Create a telescope or edit it at its expected revision; no rig or rig
/// version changes.
///
/// # Errors
/// `InvalidInput` for a blank name, a focal length that is not positive or
/// an edit without an id; `Conflict` for a stale revision or a new id already
/// in use; `NotFound` for an edit of an unknown telescope.
#[tauri::command]
#[specta::specta]
pub async fn library_save_telescope(
    library: State<'_, Arc<Library>>,
    input: TelescopeSaveInput,
    expected_revision: Option<Revision>,
    submission_id: Uuid,
) -> Reply<Telescope> {
    let submission =
        submission(submission_id, "library_save_telescope", &(&input, expected_revision))?;
    let id = record_id(input.id, expected_revision, "telescope")?;
    let telescope = Telescope {
        id,
        name: input.name,
        focal_length_mm: input.focal_length_mm,
        revision: expected_revision.unwrap_or_default(),
    };
    library.catalog().save_telescope_as(&telescope, Some(&submission)).await.map_err(fail(Some(id)))
}

/// Delete a telescope nothing refers to; nothing cascades.
///
/// # Errors
/// `InvalidInput` while a rig version or a Project group names it, and then
/// nothing changes; `Conflict` for a stale revision; `NotFound` for an
/// unknown telescope.
#[tauri::command]
#[specta::specta]
pub async fn library_delete_telescope(
    library: State<'_, Arc<Library>>,
    telescope_id: Uuid,
    expected_revision: Revision,
) -> Reply<()> {
    library
        .catalog()
        .delete_telescope(telescope_id, expected_revision)
        .await
        .map_err(fail(Some(telescope_id)))
}

/// Every reducer record, by name.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_reducers(library: State<'_, Arc<Library>>) -> Reply<Vec<Reducer>> {
    library.catalog().reducers().await.map_err(fail(None))
}

/// Create a reducer or edit it at its expected revision; no rig or rig
/// version changes.
///
/// # Errors
/// `InvalidInput` for a blank name, a factor that is not positive or an edit
/// without an id; `Conflict` for a stale revision or a new id already in use;
/// `NotFound` for an edit of an unknown reducer.
#[tauri::command]
#[specta::specta]
pub async fn library_save_reducer(
    library: State<'_, Arc<Library>>,
    input: ReducerSaveInput,
    expected_revision: Option<Revision>,
    submission_id: Uuid,
) -> Reply<Reducer> {
    let submission =
        submission(submission_id, "library_save_reducer", &(&input, expected_revision))?;
    let id = record_id(input.id, expected_revision, "reducer")?;
    let reducer = Reducer {
        id,
        name: input.name,
        factor: input.factor,
        revision: expected_revision.unwrap_or_default(),
    };
    library.catalog().save_reducer_as(&reducer, Some(&submission)).await.map_err(fail(Some(id)))
}

/// Delete a reducer nothing refers to; nothing cascades.
///
/// # Errors
/// `InvalidInput` while a rig version or a Project group names it, and then
/// nothing changes; `Conflict` for a stale revision; `NotFound` for an
/// unknown reducer.
#[tauri::command]
#[specta::specta]
pub async fn library_delete_reducer(
    library: State<'_, Arc<Library>>,
    reducer_id: Uuid,
    expected_revision: Revision,
) -> Reply<()> {
    library
        .catalog()
        .delete_reducer(reducer_id, expected_revision)
        .await
        .map_err(fail(Some(reducer_id)))
}

/// Every filter record, by name; rigs select them in their filter lists.
///
/// # Errors
/// A retryable `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn library_list_filters(library: State<'_, Arc<Library>>) -> Reply<Vec<FilterRecord>> {
    library.catalog().filter_records().await.map_err(fail(None))
}

/// Each list of FILTER values as the library saves it: trimmed, empty values
/// dropped, a repeated comparison key kept at its first spelling. Edit
/// filters compares a typed list with the saved one through this, so the
/// webview's own Unicode tables never decide whether a list changed.
#[tauri::command]
#[specta::specta]
#[must_use]
pub fn library_normalize_filter_values(values: Vec<Vec<String>>) -> Vec<Vec<String>> {
    values.into_iter().map(|list| writer_match_values(&list)).collect()
}

/// Create a filter record or edit it at its expected revision; every rig
/// selecting it shows the edit, and no rig list's revision changes.
///
/// # Errors
/// `InvalidInput` for a blank name or FILTER value, no band or an edit
/// without an id; `Conflict` for a stale revision or a new id already in use;
/// `NotFound` for an edit of an unknown filter.
#[tauri::command]
#[specta::specta]
pub async fn library_save_filter(
    library: State<'_, Arc<Library>>,
    input: FilterRecordSaveInput,
    expected_revision: Option<Revision>,
    submission_id: Uuid,
) -> Reply<FilterRecord> {
    let submission =
        submission(submission_id, "library_save_filter", &(&input, expected_revision))?;
    let id = record_id(input.id, expected_revision, "filter")?;
    let filter = FilterRecord {
        id,
        name: input.name,
        match_values: input.match_values,
        passbands: input.passbands.unwrap_or_default(),
        bands: input.bands,
        curve_override: input.curve_override,
        revision: expected_revision.unwrap_or_default(),
    };
    library
        .catalog()
        .save_filter_record_as(&filter, Some(&submission))
        .await
        .map_err(fail(Some(id)))
}

/// Delete a filter record no rig selects; nothing cascades.
///
/// # Errors
/// `InvalidInput` while a rig's filter list selects it, and then nothing
/// changes; `Conflict` for a stale revision; `NotFound` for an unknown filter.
#[tauri::command]
#[specta::specta]
pub async fn library_delete_filter(
    library: State<'_, Arc<Library>>,
    filter_id: Uuid,
    expected_revision: Revision,
) -> Reply<()> {
    library
        .catalog()
        .delete_filter_record(filter_id, expected_revision)
        .await
        .map_err(fail(Some(filter_id)))
}

/// Replace a rig's filter list whole. Each filter selects the filter record
/// of its id, which keeps its saved fields; only a filter sent without an id
/// creates a record, under its `createId` (a retry whose record exists
/// selects it), from the fields given. `edits` change listed filters'
/// records in the same transaction, so a refused save changes no record and
/// no rig's list. `removed` names each listed filter the user took off, at
/// the record revision read: a record edited since is a conflict, and the
/// list keeps it.
///
/// # Errors
/// `InvalidInput` for an invalid list, a new filter without a `createId` or
/// an edit that leaves any rig's list invalid, `Conflict` for a stale list or record revision or for a filter
/// record deleted since it was read (edited or selected by id; current
/// revision 0), `NotFound` for unknown equipment and a retryable
/// `PersistenceFailure` when the save did not commit; the previous list then
/// stays in effect.
#[tauri::command]
#[specta::specta]
pub async fn rig_filters_save(
    library: State<'_, Arc<Library>>,
    equipment_id: Uuid,
    filters: Vec<RigFilterInput>,
    expected_revision: Revision,
    edits: Vec<RigFilterEditInput>,
    removed: Vec<RigFilterRemovalInput>,
    submission_id: Uuid,
) -> Reply<Rig> {
    let submission = submission(
        submission_id,
        "rig_filters_save",
        &(equipment_id, &filters, expected_revision, &edits, &removed),
    )?;
    let removed: Vec<FilterRemoval> = removed
        .into_iter()
        .map(|removal| FilterRemoval { id: removal.id, revision: removal.revision })
        .collect();
    let edits: Vec<FilterRecordEdit> = edits
        .into_iter()
        .map(|edit| FilterRecordEdit {
            id: edit.id,
            name: edit.name,
            match_values: edit.match_values,
            passbands: edit.passbands,
            bands: edit.bands,
            curve_override: edit.curve_override,
            revision: edit.revision,
        })
        .collect();
    // Only a filter sent without an id is new: an id sent selects its record.
    // A new filter's record takes the caller's `create_id`, stable across
    // retries, so a retry of a committed save selects that record again.
    let mut created = Vec::new();
    let mut filters_out = Vec::with_capacity(filters.len());
    for filter in filters {
        let id = match (filter.id, filter.create_id) {
            (Some(id), _) => id,
            (None, Some(id)) => {
                created.push(id);
                id
            }
            (None, None) => {
                return Err(fail(Some(equipment_id))(platevault_core::LibraryError::InvalidInput(
                    "a new filter needs its createId".into(),
                )))
            }
        };
        filters_out.push(RigFilter {
            id,
            name: filter.name,
            match_values: filter.match_values,
            passbands: filter.passbands.unwrap_or_default(),
            bands: filter.bands,
            curve_override: filter.curve_override,
        });
    }
    let filters = filters_out;
    library
        .save_rig_filters_editing_as(
            equipment_id,
            &filters,
            expected_revision,
            &edits,
            &removed,
            &created,
            Some(&submission),
        )
        .await
        .map_err(fail(Some(equipment_id)))
}

/// FILTER values on sessions confirmed to a rig that none of its filters
/// match, for one rig or, without `equipment_id`, every rig.
///
/// # Errors
/// `NotFound` for an unknown `equipment_id`.
#[tauri::command]
#[specta::specta]
pub async fn rig_unknown_filters(
    library: State<'_, Arc<Library>>,
    equipment_id: Option<Uuid>,
) -> Reply<Vec<RigFilterValues>> {
    library.rig_unknown_filters(equipment_id).await.map_err(fail(equipment_id))
}

/// FILTER values a rig's Not now hid from Settings → Equipment, every rig
/// (PLAN-EQ-FR-04, PLAN-EQ-AC-04).
///
/// # Errors
/// Persistence failures.
#[tauri::command]
#[specta::specta]
pub async fn rig_hidden_filters(library: State<'_, Arc<Library>>) -> Reply<Vec<RigHiddenFilter>> {
    library.rig_hidden_filters().await.map_err(fail(None))
}

/// Not now (`hidden`) or Show for one unknown FILTER value on a rig. Writes no
/// filter list, session or observation.
///
/// # Errors
/// `InvalidInput` for an empty value; `NotFound` for an unknown rig.
#[tauri::command]
#[specta::specta]
pub async fn rig_filter_set_hidden(
    library: State<'_, Arc<Library>>,
    equipment_id: Uuid,
    value: String,
    hidden: bool,
) -> Reply<()> {
    library
        .set_rig_filter_hidden(equipment_id, &value, hidden)
        .await
        .map_err(fail(Some(equipment_id)))
}

/// Not now (`hidden`) or Show for several unknown FILTER values on a rig, in
/// one transaction: all of them are written or none. Answers the Undo
/// (063 FR-029) that puts the rig's hidden values back exactly, refused after
/// any later hide or show on the rig; `None` when no value was altered.
///
/// # Errors
/// `InvalidInput` for an empty value; `NotFound` for an unknown rig.
#[tauri::command]
#[specta::specta]
pub async fn rig_filters_set_hidden(
    library: State<'_, Arc<Library>>,
    equipment_id: Uuid,
    values: Vec<String>,
    hidden: bool,
) -> Reply<Option<platevault_core::UndoToken>> {
    library
        .set_rig_filters_hidden(equipment_id, &values, hidden)
        .await
        .map_err(fail(Some(equipment_id)))
}

#[cfg(test)]
mod tests {
    use platevault_core::{Camera, ColorKind, LibraryError};
    use uuid::Uuid;

    use super::{camera_to_save, CameraSaveInput};

    fn held() -> Camera {
        Camera {
            id: Uuid::nil(),
            model: "ASI533MC".into(),
            alias: None,
            no_darks: false,
            no_bias: false,
            color_kind: Some(ColorKind::Osc),
            pixel_size_um: Some(3.76),
            sensor_width_px: Some(3008),
            sensor_height_px: Some(3008),
            revision: Default::default(),
        }
    }

    fn alias_only() -> CameraSaveInput {
        let sent =
            r#"{"id":null,"model":"ASI533MC","alias":"Guide","noDarks":false,"noBias":false}"#;
        serde_json::from_str(sent).unwrap()
    }

    fn unreadable() -> LibraryError {
        LibraryError::PersistenceFailure("reader pool timed out".into())
    }

    /// A failed read of the camera must not turn omitted geometry into clears:
    /// the save stops with the read error, so nothing is written.
    #[test]
    fn an_alias_only_edit_fails_when_the_camera_cannot_be_read() {
        let result = camera_to_save(Uuid::nil(), Some(1), alias_only(), Some(Err(unreadable())));
        assert!(matches!(result, Err(LibraryError::PersistenceFailure(_))), "{result:?}");
    }

    #[test]
    fn an_alias_only_edit_keeps_the_held_geometry() {
        let camera = camera_to_save(Uuid::nil(), Some(1), alias_only(), Some(Ok(held()))).unwrap();
        assert_eq!(camera.alias.as_deref(), Some("Guide"));
        assert_eq!(camera.color_kind, Some(ColorKind::Osc));
        assert_eq!(camera.pixel_size_um, Some(3.76));
        assert_eq!(camera.sensor_width_px, Some(3008));
        assert_eq!(camera.sensor_height_px, Some(3008));
    }

    /// An explicit clear of every field still clears, with the read failed or not.
    #[test]
    fn an_explicit_clear_still_clears() {
        let sent = r#"{"id":null,"model":"ASI533MC","alias":null,"noDarks":false,"noBias":false,"colorKind":null,"pixelSizeUm":null,"sensorWidthPx":null,"sensorHeightPx":null}"#;
        for read in [Some(Ok(held())), Some(Err(unreadable()))] {
            let input: CameraSaveInput = serde_json::from_str(sent).unwrap();
            let camera = camera_to_save(Uuid::nil(), Some(1), input, read).unwrap();
            assert_eq!(camera.color_kind, None);
            assert_eq!(camera.pixel_size_um, None);
            assert_eq!(camera.sensor_width_px, None);
            assert_eq!(camera.sensor_height_px, None);
        }
    }

    /// An unknown camera holds nothing; the save refuses it, as before.
    #[test]
    fn an_unknown_camera_reads_as_holding_nothing() {
        let read = Some(Err(LibraryError::NotFound("camera".into())));
        let camera = camera_to_save(Uuid::nil(), Some(1), alias_only(), read).unwrap();
        assert_eq!(camera.pixel_size_um, None);
    }

    /// A save sent before version 36 names none of the camera geometry, and its
    /// request reads back byte for byte, so its receipt still matches a retry.
    #[test]
    fn a_save_without_geometry_keeps_its_version_33_request() {
        let sent = r#"{"id":null,"model":"ASI533MC","alias":null,"noDarks":false,"noBias":false}"#;
        let input: CameraSaveInput = serde_json::from_str(sent).unwrap();
        assert_eq!(serde_json::to_string(&input).unwrap(), sent);
    }

    /// A geometry field sent as `null` is a clear, read and written back as
    /// `null`, so its request differs from one that leaves the field out.
    #[test]
    fn a_null_geometry_field_is_a_clear_not_a_keep() {
        let sent = r#"{"id":null,"model":"ASI533MC","alias":null,"noDarks":false,"noBias":false,"pixelSizeUm":null,"sensorWidthPx":3008}"#;
        let input: CameraSaveInput = serde_json::from_str(sent).unwrap();
        assert_eq!(input.pixel_size_um, Some(None));
        assert_eq!(input.sensor_width_px, Some(Some(3008)));
        assert_eq!(input.sensor_height_px, None);
        assert_eq!(serde_json::to_string(&input).unwrap(), sent);
    }
}
