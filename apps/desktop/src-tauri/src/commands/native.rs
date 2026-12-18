// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Native filesystem control commands exposed to the Tauri webview (spec 004).
//!
//! `native.directory.pick` and `native.file.pick` delegate to
//! tauri-plugin-dialog. `native.reveal` delegates to tauri-plugin-opener with
//! a Linux xdg-open fallback.

use std::path::Path;

use app_core::native;
use contracts_core::native::{
    DirectoryPickRequest, DirectoryPickResponse, FilePickRequest, FilePickResponse, RevealRequest,
    RevealResponse, RevealSelection,
};
use tauri::State;
use tauri_plugin_dialog::DialogExt;

use crate::commands::lifecycle::AppState;
use contracts_core::ContractError;

/// `native.directory.pick` — open the OS directory picker.
///
/// # Errors
/// Returns `Err(String)` on validation failure or if the dialog cannot be shown.
#[tauri::command]
#[specta::specta]
pub async fn native_directory_pick(
    app: tauri::AppHandle,
    _state: State<'_, AppState>,
    request: DirectoryPickRequest,
) -> Result<DirectoryPickResponse, ContractError> {
    tracing::debug!("native.directory.pick request_id={}", request.request_id);

    native::validate_directory_pick(&request).inspect_err(|error| {
        native::log_picker_failure("native.directory.pick", &request.request_id, None, error);
    })?;

    let mut builder = app.dialog().file();

    if let Some(ref default_path) = request.default_path {
        builder = builder.set_directory(default_path);
    }

    let folder = builder.blocking_pick_folder();

    match folder {
        Some(path) => {
            let path_str = path.to_string();
            Ok(native::directory_pick_selected(path_str))
        }
        None => Ok(native::directory_pick_cancelled()),
    }
}

/// `native.file.pick` — open the OS file picker with type filters.
///
/// # Errors
/// Returns `Err(String)` on filter validation failure or if the dialog cannot be shown.
#[tauri::command]
#[specta::specta]
pub async fn native_file_pick(
    app: tauri::AppHandle,
    _state: State<'_, AppState>,
    request: FilePickRequest,
) -> Result<FilePickResponse, ContractError> {
    tracing::debug!(
        "native.file.pick request_id={} filters={}",
        request.request_id,
        request.filters.len()
    );

    // Logs its own refusal (FR-006).
    native::validate_file_pick(&request)?;

    let mut builder = app.dialog().file();

    // Add filters from the request.
    for filter in &request.filters {
        let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
        builder = builder.add_filter(&filter.name, &extensions);
    }

    if let Some(ref default_path) = request.default_path {
        builder = builder.set_directory(default_path);
    }

    let file = builder.blocking_pick_file();

    match file {
        Some(path) => {
            let path_str = path.to_string();
            // We cannot reliably determine which filter the user selected from
            // the tauri-plugin-dialog API, so we pass None.
            Ok(native::file_pick_selected(path_str, None))
        }
        None => Ok(native::file_pick_cancelled()),
    }
}

/// `native.reveal` — reveal a path in the OS file browser.
///
/// Selects the path with the platform helper (`open -R`, `explorer.exe
/// /select,`, D-Bus `ShowItems`). On Linux, if that fails, falls back to
/// `xdg-open` on the parent directory and
/// returns `selection: "directory_only"`.
///
/// # Errors
/// Returns `Err(String)` if the path does not exist or the OS command fails.
#[tauri::command]
#[specta::specta]
pub async fn native_reveal(
    state: State<'_, AppState>,
    request: RevealRequest,
) -> Result<RevealResponse, ContractError> {
    tracing::debug!("native.reveal request_id={} path={}", request.request_id, request.path);
    let selection = reveal_with_audit(&state, &request).await?;
    Ok(native::reveal_success(selection))
}

/// The legacy audited reveal: [`native::reveal_path_with_audit`] through the
/// Tauri opener, publishing `native.reveal.failed` on any failure.
///
/// #716: `manifest_reveal_in_os` (spec 024) used to reimplement this
/// independently — same opener/xdg-open logic, no audit on failure. Both
/// commands now share this single reveal-with-audit path so they can never
/// drift again.
///
/// # Errors
/// Returns `ContractError` (`path.not_exists`, `os.command_failed` or
/// `internal.error`) on failure.
pub(crate) async fn reveal_with_audit(
    state: &AppState,
    request: &RevealRequest,
) -> Result<RevealSelection, ContractError> {
    native::reveal_path_with_audit(&state.bus, &TauriRevealOpener, request).await
}

/// The desktop OS behind [`native::RevealOpener`]: one helper per reveal
/// (`open -R`, `explorer.exe /select,`, D-Bus `ShowItems`), and `xdg-open` on
/// the parent folder for the Linux fallback. The legacy and library reveals
/// share it. Each helper is waited for, up to [`native::HELPER_TIMEOUT`].
pub(crate) struct TauriRevealOpener;

impl native::RevealOpener for TauriRevealOpener {
    fn reveal_item(&self, path: &Path) -> Result<(), String> {
        run_helper(&native::reveal_command(native::OpenPlatform::current(), path), native::HELPER_TIMEOUT)
    }

    fn open_directory(&self, directory: &Path) -> Result<(), String> {
        run_helper(&native::directory_open_command(directory), native::HELPER_TIMEOUT)
    }
}

/// Run `command` and wait for it to exit. A spawn error, a timeout (the helper
/// is killed) or, where the exit status counts, a non-zero exit is an error.
fn run_helper(command: &native::HelperCommand, timeout: std::time::Duration) -> Result<(), String> {
    let program = command.program;
    let mut child = std::process::Command::new(program)
        .args(&command.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() || !command.exit_status_counts => return Ok(()),
            Ok(Some(status)) => {
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut pipe, &mut stderr);
                }
                return Err(format!("{program} failed ({status}): {}", stderr.trim()));
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} did not finish within {}s", timeout.as_secs()));
            }
            Err(error) => return Err(format!("{program}: {error}")),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::run_helper;
    use app_core::native::HelperCommand;
    use std::time::Duration;

    fn sh(script: &str, exit_status_counts: bool) -> HelperCommand {
        HelperCommand {
            program: "sh",
            args: vec!["-c".into(), script.into()],
            exit_status_counts,
        }
    }

    #[test]
    fn a_helper_that_exits_zero_is_opened() {
        assert!(run_helper(&sh("exit 0", true), Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn a_helper_that_exits_nonzero_is_a_failure_with_its_message() {
        let error =
            run_helper(&sh("echo no handler >&2; exit 3", true), Duration::from_secs(5))
                .unwrap_err();
        assert!(error.contains("no handler"), "{error}");
    }

    #[test]
    fn a_nonzero_exit_is_ignored_where_the_helper_always_exits_nonzero() {
        assert!(run_helper(&sh("exit 1", false), Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn a_missing_helper_is_a_failure() {
        let command = HelperCommand { program: "pv-no-such-helper", args: vec![], exit_status_counts: true };
        assert!(run_helper(&command, Duration::from_secs(5)).is_err());
    }

    /// The helper exits 7 after 4 s, inside the production timeout: the
    /// reveal waits for it and reports the failure.
    #[test]
    fn a_helper_that_fails_after_a_delay_is_a_failure() {
        let started = std::time::Instant::now();
        let error =
            run_helper(&sh("sleep 4; exit 7", true), app_core::native::HELPER_TIMEOUT)
                .unwrap_err();
        assert!(error.contains("exit status: 7"), "{error}");
        assert!(started.elapsed() >= Duration::from_secs(4));
    }

    #[test]
    fn a_helper_that_outlives_the_timeout_is_killed_and_fails() {
        let started = std::time::Instant::now();
        let error = run_helper(&sh("sleep 30", true), Duration::from_millis(200)).unwrap_err();
        assert!(error.contains("did not finish"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
