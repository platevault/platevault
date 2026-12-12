// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 group query and matching-settings commands
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Each command takes the contract request as its single `request` argument,
//! as `features/sessions/sessionsGroupsIpc.ts` sends it. A request that does
//! not decode returns `validation.request_invalid` (see `IpcRequest`).

use app_core::projects::group_queries as uc;
use app_core::projects::matching_settings as ms;
use contracts_core::ipc_request::IpcRequest;
use contracts_core::sessions::heterogeneity::relations::{
    MosaicEdgeListPage, MosaicObjectEvidenceListPage, MosaicPanelListPage, MosaicQueryRequest,
    MosaicQueryResponse, MosaicRevisionPageRequest, PanelGroupListPage,
    PanelGroupMembershipListPage, PanelGroupQueryRequest, PanelGroupQueryResponse,
    PanelGroupRevisionPageRequest, PanelListRequest,
};
use contracts_core::sessions::heterogeneity::settings::{
    MatchingSettings, MatchingSettingsGetRequest, MatchingSettingsUpdateRequest,
    MatchingSettingsUpdateResponse, MatchingSettingsValidateRequest, SettingsValidation,
};
use contracts_core::sessions::heterogeneity::CanonicalId;
use contracts_core::ContractError;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use tauri::ipc::{CommandArg, CommandItem, InvokeError};
use tauri::{Runtime, State};

use crate::AppState;

/// The `request` argument as an [`IpcRequest`], decoded at Tauri's argument
/// boundary so every way the argument can be wrong, including a missing
/// `request` key or a raw byte body, reaches the command as
/// `validation.request_invalid` instead of Tauri's own refusal. Its IPC type
/// is `T`'s, so the generated bindings keep `request: T` required.
pub struct IpcArg<T>(IpcRequest<T>);

impl<T> IpcArg<T> {
    /// # Errors
    ///
    /// Returns `validation.request_invalid` when the argument did not decode.
    pub fn into_inner(self) -> Result<T, ContractError> {
        self.0.into_inner()
    }
}

impl<'de, T: DeserializeOwned, R: Runtime> CommandArg<'de, R> for IpcArg<T> {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        // `IpcRequest` takes any JSON value, so the only refusal left is
        // Tauri's for a raw byte body, which is not a request object.
        Ok(Self(IpcRequest::deserialize(command).unwrap_or_else(|_| IpcRequest::not_an_object())))
    }
}

impl<T: specta::Type> specta::Type for IpcArg<T> {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        T::definition(types)
    }
}

/// `panel_group.query`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::panel_group_query`].
#[tauri::command]
#[specta::specta]
pub async fn panel_group_query(
    state: State<'_, AppState>,
    request: IpcArg<PanelGroupQueryRequest>,
) -> Result<PanelGroupQueryResponse, ContractError> {
    let request = request.into_inner()?;
    uc::panel_group_query(state.repo.pool(), &request).await
}

/// `panel_group.list`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::panel_group_list`].
#[tauri::command]
#[specta::specta]
pub async fn panel_group_list(
    state: State<'_, AppState>,
    request: IpcArg<PanelListRequest>,
) -> Result<PanelGroupListPage, ContractError> {
    let request = request.into_inner()?;
    uc::panel_group_list(state.repo.pool(), &request).await.map(PanelGroupListPage)
}

/// `panel_group.membership.list`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::panel_group_membership_list`].
#[tauri::command]
#[specta::specta]
pub async fn panel_group_membership_list(
    state: State<'_, AppState>,
    request: IpcArg<PanelGroupRevisionPageRequest>,
) -> Result<PanelGroupMembershipListPage, ContractError> {
    let request = request.into_inner()?;
    uc::panel_group_membership_list(state.repo.pool(), &request)
        .await
        .map(PanelGroupMembershipListPage)
}

/// `mosaic.query`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::mosaic_query`].
#[tauri::command]
#[specta::specta]
pub async fn mosaic_query(
    state: State<'_, AppState>,
    request: IpcArg<MosaicQueryRequest>,
) -> Result<MosaicQueryResponse, ContractError> {
    let request = request.into_inner()?;
    uc::mosaic_query(state.repo.pool(), &request).await
}

/// `mosaic.edge.list`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::mosaic_edge_list`].
#[tauri::command]
#[specta::specta]
pub async fn mosaic_edge_list(
    state: State<'_, AppState>,
    request: IpcArg<MosaicRevisionPageRequest>,
) -> Result<MosaicEdgeListPage, ContractError> {
    let request = request.into_inner()?;
    uc::mosaic_edge_list(state.repo.pool(), &request).await.map(MosaicEdgeListPage)
}

/// `mosaic.panel.list`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::mosaic_panel_list`].
#[tauri::command]
#[specta::specta]
pub async fn mosaic_panel_list(
    state: State<'_, AppState>,
    request: IpcArg<MosaicRevisionPageRequest>,
) -> Result<MosaicPanelListPage, ContractError> {
    let request = request.into_inner()?;
    uc::mosaic_panel_list(state.repo.pool(), &request).await.map(MosaicPanelListPage)
}

/// `mosaic.object_evidence.list`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::mosaic_object_evidence_list`].
#[tauri::command]
#[specta::specta]
pub async fn mosaic_object_evidence_list(
    state: State<'_, AppState>,
    request: IpcArg<MosaicRevisionPageRequest>,
) -> Result<MosaicObjectEvidenceListPage, ContractError> {
    let request = request.into_inner()?;
    uc::mosaic_object_evidence_list(state.repo.pool(), &request)
        .await
        .map(MosaicObjectEvidenceListPage)
}

/// `matching_settings.get`.
///
/// # Errors
///
/// Returns the `ContractError` from [`ms::matching_settings_get`].
#[tauri::command]
#[specta::specta]
pub async fn matching_settings_get(
    state: State<'_, AppState>,
    request: IpcArg<MatchingSettingsGetRequest>,
) -> Result<MatchingSettings, ContractError> {
    let request = request.into_inner()?;
    ms::matching_settings_get(state.repo.pool(), &request).await
}

/// `matching_settings.validate`.
///
/// # Errors
///
/// Returns the `ContractError` from [`ms::matching_settings_validate`].
#[tauri::command]
#[specta::specta]
pub async fn matching_settings_validate(
    state: State<'_, AppState>,
    request: IpcArg<MatchingSettingsValidateRequest>,
) -> Result<SettingsValidation, ContractError> {
    let request = request.into_inner()?;
    ms::matching_settings_validate(state.repo.pool(), &request).await
}

/// `matching_settings.update`.
///
/// # Errors
///
/// Returns the `ContractError` from [`ms::matching_settings_update`].
#[tauri::command]
#[specta::specta]
pub async fn matching_settings_update(
    state: State<'_, AppState>,
    request: IpcArg<MatchingSettingsUpdateRequest>,
) -> Result<MatchingSettingsUpdateResponse, ContractError> {
    let request = request.into_inner()?;
    // The desktop has one local principal; transport input cannot set it.
    let actor = CanonicalId::try_new(ms::LOCAL_ACTOR_ID)
        .map_err(|e| ContractError::internal(e.reason_code))?;
    ms::matching_settings_update(state.repo.pool(), &actor, &request).await
}
