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
use app_core::projects::proposal_accept as pa;
use app_core::projects::proposal_commands as pc;
use app_core::projects::proposal_manual as pm;
use app_core::projects::proposals as pq;
use contracts_core::ipc_request::IpcRequest;
use contracts_core::sessions::heterogeneity::relations::{
    ManualRelationCreateRequest, ManualRelationCreateResponse, MosaicEdgeListPage,
    MosaicObjectEvidenceListPage, MosaicPanelListPage, MosaicQueryRequest, MosaicQueryResponse,
    MosaicRevisionPageRequest, PanelGroupListPage, PanelGroupMembershipListPage,
    PanelGroupQueryRequest, PanelGroupQueryResponse, PanelGroupRevisionPageRequest,
    PanelListRequest, ProposalAcceptRequest, ProposalAcceptResponse, ProposalListRequest,
    ProposalQueryRequest, ProposalRejectRequest, ProposalRejectResponse, RelationProposal,
    RelationProposalPage,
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

/// `relation_proposal.list`.
///
/// # Errors
///
/// Returns the `ContractError` from [`pq::relation_proposal_list`].
#[tauri::command]
#[specta::specta]
pub async fn relation_proposal_list(
    state: State<'_, AppState>,
    request: IpcArg<ProposalListRequest>,
) -> Result<RelationProposalPage, ContractError> {
    let request = request.into_inner()?;
    pq::relation_proposal_list(state.repo.pool(), &request).await.map(RelationProposalPage)
}

/// `relation_proposal.query`.
///
/// # Errors
///
/// Returns the `ContractError` from [`pq::relation_proposal_query`].
#[tauri::command]
#[specta::specta]
pub async fn relation_proposal_query(
    state: State<'_, AppState>,
    request: IpcArg<ProposalQueryRequest>,
) -> Result<RelationProposal, ContractError> {
    let request = request.into_inner()?;
    pq::relation_proposal_query(state.repo.pool(), &request).await
}

/// `relation_proposal.reject`.
///
/// # Errors
///
/// Returns the `ContractError` from [`pc::relation_proposal_reject`].
#[tauri::command]
#[specta::specta]
pub async fn relation_proposal_reject(
    state: State<'_, AppState>,
    request: IpcArg<ProposalRejectRequest>,
) -> Result<ProposalRejectResponse, ContractError> {
    let request = request.into_inner()?;
    // The desktop has one local principal; transport input cannot set it.
    let actor = CanonicalId::try_new(ms::LOCAL_ACTOR_ID)
        .map_err(|e| ContractError::internal(e.reason_code))?;
    pc::relation_proposal_reject(state.repo.pool(), &actor, &request).await
}

/// `relation_proposal.manual.create`.
///
/// # Errors
///
/// Returns the `ContractError` from [`pm::relation_proposal_manual_create`].
#[tauri::command]
#[specta::specta]
pub async fn relation_proposal_manual_create(
    state: State<'_, AppState>,
    request: IpcArg<ManualRelationCreateRequest>,
) -> Result<ManualRelationCreateResponse, ContractError> {
    let request = request.into_inner()?;
    let actor = CanonicalId::try_new(ms::LOCAL_ACTOR_ID)
        .map_err(|e| ContractError::internal(e.reason_code))?;
    pm::relation_proposal_manual_create(state.repo.pool(), &actor, &request).await
}

/// `relation_proposal.accept`.
///
/// # Errors
///
/// Returns the `ContractError` from [`pa::relation_proposal_accept`].
#[tauri::command]
#[specta::specta]
pub async fn relation_proposal_accept(
    state: State<'_, AppState>,
    request: IpcArg<ProposalAcceptRequest>,
) -> Result<ProposalAcceptResponse, ContractError> {
    let request = request.into_inner()?;
    let actor = CanonicalId::try_new(ms::LOCAL_ACTOR_ID)
        .map_err(|e| ContractError::internal(e.reason_code))?;
    pa::relation_proposal_accept(state.repo.pool(), &actor, &request).await
}
