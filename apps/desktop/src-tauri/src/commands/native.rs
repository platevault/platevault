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
use tauri_plugin_opener::OpenerExt;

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
/// Uses `tauri_plugin_opener::reveal_item_in_dir`. On Linux, if the opener
/// plugin fails, falls back to `xdg-open` on the parent directory and
/// returns `selection: "directory_only"`.
///
/// # Errors
/// Returns `Err(String)` if the path does not exist or the OS command fails.
#[tauri::command]
#[specta::specta]
pub async fn native_reveal(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: RevealRequest,
) -> Result<RevealResponse, ContractError> {
    tracing::debug!("native.reveal request_id={} path={}", request.request_id, request.path);
    let selection = reveal_with_audit(&app, &state, &request).await?;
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
    app: &tauri::AppHandle,
    state: &AppState,
    request: &RevealRequest,
) -> Result<RevealSelection, ContractError> {
    native::reveal_path_with_audit(&state.bus, &TauriRevealOpener(app.clone()), request).await
}

/// The desktop OS behind [`native::RevealOpener`]: tauri-plugin-opener, and
/// `xdg-open` for the Linux fallback. The legacy and library reveals share it.
pub(crate) struct TauriRevealOpener(pub(crate) tauri::AppHandle);

impl native::RevealOpener for TauriRevealOpener {
    fn reveal_item(&self, path: &Path) -> Result<(), String> {
        self.0.opener().reveal_item_in_dir(path).map_err(|error| error.to_string())
    }

    /// tauri-plugin-opener canonicalizes before it reveals, which would show a
    /// link's target. Per platform: macOS `open -R` and Windows `explorer
    /// /select,` select the link entry itself; Linux asks the file manager over
    /// D-Bus (`FileManager1.ShowItems`) with the unresolved `file://` URI.
    fn reveal_link(&self, path: &Path) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            // `open -R` returns once Finder has been asked: its status is the
            // helper's answer, not Finder's lifetime.
            let shown = std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .output()
                .map_err(|error| error.to_string())?;
            return if shown.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "Finder did not select the link: {}",
                    String::from_utf8_lossy(&shown.stderr).trim()
                ))
            };
        }
        if cfg!(windows) {
            let mut arg = std::ffi::OsString::from("/select,");
            arg.push(path);
            return std::process::Command::new("explorer.exe")
                .arg(arg)
                .spawn()
                .map(drop)
                .map_err(|error| error.to_string());
        }
        // Wait for the reply: a file manager that can't select the item
        // answers with an error, and the caller then opens the folder.
        let shown = std::process::Command::new("dbus-send")
            .args(native::show_items_args(path))
            .output()
            .map_err(|error| error.to_string())?;
        if shown.status.success() {
            Ok(())
        } else {
            Err(format!(
                "the file manager did not select the link: {}",
                String::from_utf8_lossy(&shown.stderr).trim()
            ))
        }
    }

    fn open_directory(&self, directory: &Path) -> Result<(), String> {
        let command = native::folder_open_command(native::OpenPlatform::current(), directory)?;
        run_helper(command.program, &command.args, command.exit_status_counts, HELPER_SETTLE)
    }
}

/// How long a file-manager helper may run before it counts as the open being
/// accepted: some `xdg-open` backends stay up until the file manager closes.
const HELPER_SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

/// Start `program` and report its failure: a spawn error, or a non-zero exit
/// within `settle` (when `exit_status_counts`). A helper still running after
/// `settle` is the open in progress; a thread reaps it.
fn run_helper(
    program: &str,
    args: &[std::ffi::OsString],
    exit_status_counts: bool,
    settle: std::time::Duration,
) -> Result<(), String> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    let deadline = std::time::Instant::now() + settle;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() || !exit_status_counts => return Ok(()),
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
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Err(error) => return Err(format!("{program}: {error}")),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::run_helper;
    use std::ffi::OsString;
    use std::time::Duration;

    fn sh(script: &str) -> Vec<OsString> {
        vec!["-c".into(), script.into()]
    }

    #[test]
    fn a_helper_that_exits_zero_is_opened() {
        assert!(run_helper("sh", &sh("exit 0"), true, Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn a_helper_that_exits_nonzero_is_a_failure_with_its_message() {
        let error =
            run_helper("sh", &sh("echo no handler >&2; exit 3"), true, Duration::from_secs(5))
                .unwrap_err();
        assert!(error.contains("no handler"), "{error}");
    }

    #[test]
    fn a_nonzero_exit_is_ignored_where_the_helper_always_exits_nonzero() {
        assert!(run_helper("sh", &sh("exit 1"), false, Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn a_missing_helper_is_a_failure() {
        assert!(run_helper("pv-no-such-helper", &[], true, Duration::from_secs(5)).is_err());
    }

    #[test]
    fn a_helper_still_running_after_the_settle_time_is_accepted() {
        assert!(run_helper("sh", &sh("sleep 2"), true, Duration::from_millis(100)).is_ok());
    }
}
