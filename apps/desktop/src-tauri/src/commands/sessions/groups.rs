// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 group query commands
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Each command takes the contract request as its single `request` argument,
//! as `features/sessions/sessionsGroupsIpc.ts` sends it. A request that does
//! not decode returns `validation.request_invalid` (see `IpcRequest`).

use app_core::projects::group_queries as uc;
use contracts_core::ipc_request::IpcRequest;
use contracts_core::sessions::heterogeneity::relations::{
    MosaicEdgeListPage, MosaicObjectEvidenceListPage, MosaicPanelListPage, MosaicQueryRequest,
    MosaicQueryResponse, MosaicRevisionPageRequest, PanelGroupListPage,
    PanelGroupMembershipListPage, PanelGroupQueryRequest, PanelGroupQueryResponse,
    PanelGroupRevisionPageRequest, PanelListRequest,
};
use contracts_core::ContractError;
use tauri::State;

use crate::AppState;

/// `panel_group.query`.
///
/// # Errors
///
/// Returns the `ContractError` from [`uc::panel_group_query`].
#[tauri::command]
#[specta::specta]
pub async fn panel_group_query(
    state: State<'_, AppState>,
    request: IpcRequest<PanelGroupQueryRequest>,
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
    request: IpcRequest<PanelListRequest>,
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
    request: IpcRequest<PanelGroupRevisionPageRequest>,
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
    request: IpcRequest<MosaicQueryRequest>,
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
    request: IpcRequest<MosaicRevisionPageRequest>,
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
    request: IpcRequest<MosaicRevisionPageRequest>,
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
    request: IpcRequest<MosaicRevisionPageRequest>,
) -> Result<MosaicObjectEvidenceListPage, ContractError> {
    let request = request.into_inner()?;
    uc::mosaic_object_evidence_list(state.repo.pool(), &request)
        .await
        .map(MosaicObjectEvidenceListPage)
}
