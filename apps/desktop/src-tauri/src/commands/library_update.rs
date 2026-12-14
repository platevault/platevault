// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The update commands of the library shell (astro-plan-ut6sr). They run the
//! same [`super::update`] operations as the legacy shell and answer with the
//! library shell's [`ErrorResponse`], so its generated client carries one error
//! type. The only failure the operations have is a build with no usable
//! updater configuration, which is `provider_unavailable` on this wire.

use contracts_core::updates::{UpdateOffer, UpdateStatus};
use contracts_core::ContractError;
use desktop_services::update::UpdatePort;
use platevault_core::{ErrorResponse, LibraryError};
use tauri::{AppHandle, Runtime};

use super::library::fail;
use super::update;

fn unavailable(error: &ContractError) -> ErrorResponse {
    fail(None)(LibraryError::ProviderUnavailable(error.message.clone()))
}

/// `library_update_status` — the update status to show now; changes arrive as
/// `update:status` events.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri injects the app handle by value
pub fn library_update_status(app: AppHandle) -> Result<UpdateStatus, ErrorResponse> {
    status(&app)
}

/// What [`library_update_status`] answers, on any runtime.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
pub fn status<R: Runtime>(app: &AppHandle<R>) -> Result<UpdateStatus, ErrorResponse> {
    Ok(update::updater(app).map_err(|e| unavailable(&e))?.current_status())
}

/// `library_update_offer` — where the offer for the release the last check found was
/// made; changes arrive as `update:offer` events.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri injects the app handle by value
pub fn library_update_offer(app: AppHandle) -> Result<UpdateOffer, ErrorResponse> {
    update::update_offer(app).map_err(|e| unavailable(&e))
}

/// `library_update_check_on_startup` — the check at app start, once per process, only
/// when `automatic` is on.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
#[tauri::command]
#[specta::specta]
pub async fn library_update_check_on_startup(
    app: AppHandle,
    automatic: bool,
    include_candidates: bool,
) -> Result<(), ErrorResponse> {
    update::update_check_on_startup(app, automatic, include_candidates)
        .await
        .map_err(|e| unavailable(&e))
}

/// `library_update_check` — a manual check. Never downloads.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
#[tauri::command]
#[specta::specta]
pub async fn library_update_check(
    app: AppHandle,
    include_candidates: bool,
) -> Result<(), ErrorResponse> {
    check(&app, include_candidates).await
}

/// What [`library_update_check`] runs, on any runtime.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
pub async fn check<R: Runtime>(
    app: &AppHandle<R>,
    include_candidates: bool,
) -> Result<(), ErrorResponse> {
    let updater = update::updater(app).map_err(|e| unavailable(&e))?;
    UpdatePort::check(&updater, include_candidates).await;
    Ok(())
}

/// `library_update_install_now` — download, verify, install, relaunch.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
#[tauri::command]
#[specta::specta]
pub async fn library_update_install_now(app: AppHandle) -> Result<(), ErrorResponse> {
    update::update_install_now(app).await.map_err(|e| unavailable(&e))
}

/// `library_update_install_on_quit` — download and verify now, install at quit.
///
/// # Errors
///
/// `provider_unavailable` when the build has no usable updater configuration.
#[tauri::command]
#[specta::specta]
pub async fn library_update_install_on_quit(app: AppHandle) -> Result<(), ErrorResponse> {
    update::update_install_on_quit(app).await.map_err(|e| unavailable(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_without_an_updater_answers_provider_unavailable() {
        let error = unavailable(&ContractError::internal("updates are unavailable in this build"));
        assert_eq!(
            serde_json::to_value(&error).expect("wire form")["code"],
            "provider_unavailable"
        );
    }
}
