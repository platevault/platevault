// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration process IPC (J36 P-CAL3; PRJ-FR-17 §3): each raw set's Stack
//! → Detect → Import → Register → Raws, its Retry and Cancel, and Home's
//! Open work. Registered only by the isolated rebuilt shell
//! ([`crate::library_shell`]) under its `calibration` block. The shell's
//! [`watch`] task resumes processes on start and watches stacking output.

use std::sync::Arc;
use std::time::Duration;

use platevault_core::calibration_process::ProcessHost;
use platevault_core::library::Library;
use platevault_core::{
    CalibrationProcess, FrameReconcile, NativePath, OpenCalibrationProcess, PendingFrame,
};
use tauri::State;
use uuid::Uuid;

use super::library::{fail, Reply};
use super::profiles::ProcessLauncher;
use super::project_wrap_up::WrapUpTrash;

/// How often a running watch looks at its output folder.
const WATCH_INTERVAL: Duration = Duration::from_secs(15);

fn host(trash: &WrapUpTrash) -> ProcessHost {
    ProcessHost { launcher: Arc::new(ProcessLauncher), trash: trash.get() }
}

/// Resume what a stop left (in-flight steps run on, a watch keeps waiting
/// without a failure), then watch each stacking process's output folder.
pub async fn watch(library: Arc<Library>, trash: WrapUpTrash) {
    let host = host(&trash);
    let mut relaunch = true;
    loop {
        // The relaunch recovery repeats until every process recovered.
        match library.calibration_watch(&host, relaunch).await {
            Ok(_) => relaunch = false,
            Err(error) => {
                tracing::warn!(%error, "calibration watch pass failed; the next pass retries");
            }
        }
        tokio::time::sleep(WATCH_INTERVAL).await;
    }
}

/// Every raw set's calibration process; one without a process gets one
/// awaiting Stack.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn calibration_processes(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<CalibrationProcess>> {
    library.calibration_processes().await.map_err(fail(None))
}

/// Home's Open work: every running, waiting or failed process with its
/// progress and the Projects using its session.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
#[tauri::command]
#[specta::specta]
pub async fn calibration_open_work(
    library: State<'_, Arc<Library>>,
) -> Reply<Vec<OpenCalibrationProcess>> {
    library.calibration_open_work().await.map_err(fail(None))
}

/// Stack: hand the raws to the profile's application with `output_folder`
/// and watch it.
///
/// # Errors
/// `NotFound`, `InvalidInput` while stacking or once registered, or
/// `SourceUnavailable` when the application does not start.
#[tauri::command]
#[specta::specta]
pub async fn calibration_stack(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    process_id: Uuid,
    profile_id: Uuid,
    output_folder: NativePath,
) -> Reply<CalibrationProcess> {
    library
        .calibration_stack(process_id, profile_id, output_folder, &host(&trash))
        .await
        .map_err(fail(Some(process_id)))
}

/// Detect now: look for the master once; nothing there fails Detect.
///
/// # Errors
/// `InvalidInput` when the process is not stacking.
#[tauri::command]
#[specta::specta]
pub async fn calibration_detect_now(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    process_id: Uuid,
) -> Reply<CalibrationProcess> {
    library.calibration_detect_now(process_id, &host(&trash)).await.map_err(fail(Some(process_id)))
}

/// Cancel a running stack; nothing moves.
///
/// # Errors
/// `InvalidInput` when the process is not stacking.
#[tauri::command]
#[specta::specta]
pub async fn calibration_cancel_stack(
    library: State<'_, Arc<Library>>,
    process_id: Uuid,
) -> Reply<CalibrationProcess> {
    library.calibration_cancel_stack(process_id).await.map_err(fail(Some(process_id)))
}

/// Retry the failed step; the raws are never handed over again.
///
/// # Errors
/// `InvalidInput` when no step failed.
#[tauri::command]
#[specta::specta]
pub async fn calibration_retry(
    library: State<'_, Arc<Library>>,
    trash: State<'_, WrapUpTrash>,
    process_id: Uuid,
) -> Reply<CalibrationProcess> {
    library.calibration_retry(process_id, &host(&trash)).await.map_err(fail(Some(process_id)))
}

/// Settle one raw frame whose move to the OS Trash did not report its
/// outcome: still at its path (verified), in the OS Trash, or neither.
///
/// # Errors
/// `InvalidInput` when the frame's move is settled; `IdentityConflict`
/// when the frame's path contradicts the answer.
#[tauri::command]
#[specta::specta]
pub async fn calibration_reconcile_frame(
    library: State<'_, Arc<Library>>,
    process_id: Uuid,
    asset_id: Uuid,
    answer: FrameReconcile,
) -> Reply<CalibrationProcess> {
    library
        .calibration_reconcile_frame(process_id, asset_id, answer)
        .await
        .map_err(fail(Some(process_id)))
}

/// The raw frames whose move to the OS Trash did not report its outcome.
///
/// # Errors
/// `NotFound` for an unknown process.
#[tauri::command]
#[specta::specta]
pub async fn calibration_pending_frames(
    library: State<'_, Arc<Library>>,
    process_id: Uuid,
) -> Reply<Vec<PendingFrame>> {
    library.calibration_pending_frames(process_id).await.map_err(fail(Some(process_id)))
}
