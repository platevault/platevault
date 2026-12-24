// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Plate solving IPC (bead astro_plan-z463y): the backend's readiness, its
//! catalogue download, and the on-demand Plate solve of chosen frames.

use std::collections::BTreeSet;
use std::sync::Arc;

use platevault_core::library::Library;
use platevault_core::plate_solve::SolveReport;
use platevault_core::LibraryError;
use platevault_solver_seiza::{Service, Status};
use serde::Serialize;
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};

/// Where the plate-solver backend stands.
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum PlateSolveStatus {
    /// Not prepared, or the download was cancelled.
    Idle,
    /// The catalogue is downloading; `total` is unknown until the server says.
    Downloading { received: u32, total: Option<u32> },
    /// Ready to solve.
    Ready,
    /// The catalogue could not be fetched or opened.
    Failed { message: String },
}

/// Bytes as a JSON number: specta refuses `u64`, and `f64` would type as `number | null`.
/// The catalogue is 25 MB, far below `u32::MAX`; a larger count saturates.
fn bytes(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn wire(status: Status) -> PlateSolveStatus {
    match status {
        Status::Idle => PlateSolveStatus::Idle,
        Status::Downloading { received, total } => {
            PlateSolveStatus::Downloading { received: bytes(received), total: total.map(bytes) }
        }
        Status::Ready => PlateSolveStatus::Ready,
        Status::Failed(message) => PlateSolveStatus::Failed { message },
    }
}

/// The backend's status. The UI reads it again while it downloads.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri injects the managed state by value
#[must_use]
pub fn plate_solve_status(service: State<'_, Arc<Service>>) -> PlateSolveStatus {
    wire(service.status())
}

/// Start (or after a failure, restart) the catalogue download.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri injects the managed state by value
pub fn plate_solve_prepare(service: State<'_, Arc<Service>>) {
    service.prepare();
}

/// Stop the catalogue download.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri injects the managed state by value
pub fn plate_solve_cancel(service: State<'_, Arc<Service>>) {
    service.cancel_download();
}

/// Plate-solve the lights among `asset_ids` that have no sky angle. A frame
/// that cannot be solved stays unknown.
///
/// # Errors
/// `Unavailable`-style `InvalidInput` while the catalogue is not ready (the
/// download starts); `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn plate_solve_frames(
    library: State<'_, Arc<Library>>,
    service: State<'_, Arc<Service>>,
    asset_ids: Vec<Uuid>,
) -> Reply<SolveReport> {
    let Some(solver) = library.plate_solver() else {
        service.prepare();
        return Err(fail(None)(LibraryError::InvalidInput(
            "the star catalogue is not ready".into(),
        )));
    };
    let ids: BTreeSet<Uuid> = asset_ids.into_iter().collect();
    library.plate_solve_frames(solver, &ids, None).await.map_err(fail(None))
}
