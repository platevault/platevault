// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library shell's native filesystem actions: OS pickers and file-manager
//! reveal, the catalog data directory query, and the Windows Developer Mode
//! settings launcher.

use std::sync::Arc;

use contracts_core::error_code::ErrorCode;
use contracts_core::native::RevealSelection;
use desktop_services::native::{reveal_path, RevealOpener};
use platevault_core::library::Library;
use platevault_core::{ErrorResponse, FolderListing, FolderRoot, LibraryError, NativePath};
use tauri::{AppHandle, State};
#[cfg(not(target_os = "linux"))]
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

use super::library::fail;
use super::native::TauriRevealOpener;

/// The native data directory holding `catalog.sqlite` and its SQLite journals.
///
/// # Errors
/// This read has no runtime failure after the library shell starts.
#[tauri::command]
#[specta::specta]
pub async fn library_data_location(
    directory: tauri::State<'_, DataDirectory>,
) -> Result<NativePath, ErrorResponse> {
    Ok(directory.inner().0.clone())
}

/// Open Windows' Developer Mode settings page from Setup (J18 S1).
///
/// # Errors
/// `SourceUnavailable` if the platform is not Windows or the opener refuses.
#[tauri::command]
#[specta::specta]
pub async fn library_open_developer_settings(app: AppHandle) -> Result<(), ErrorResponse> {
    let target = developer_settings_target().map_err(fail(None))?;
    app.opener().open_url(target, None::<&str>).map_err(|error| {
        fail(None)(LibraryError::SourceUnavailable(format!(
            "cannot open Developer Mode settings: {error}"
        )))
    })
}

/// The settings URI holding Windows' Developer Mode switch; a fixed target,
/// never built from input.
///
/// # Errors
/// `SourceUnavailable` on any platform other than Windows.
fn developer_settings_target() -> Result<&'static str, LibraryError> {
    if cfg!(target_os = "windows") {
        Ok("ms-settings:developers")
    } else {
        Err(LibraryError::SourceUnavailable(
            "Developer Mode settings are only available on Windows".into(),
        ))
    }
}

/// Whether Windows Developer Mode is on, read from the registry without
/// touching any folder (J18 S7a: the check creates, links or moves no file).
/// `None` when the host is not Windows or the setting can't be read. The
/// folder probe `library_check_symlinks` stays a separate, explicit action.
///
/// # Errors
/// This read has no runtime failure; an unreadable setting is `None`.
#[tauri::command]
#[specta::specta]
pub async fn library_developer_mode() -> Result<Option<bool>, ErrorResponse> {
    Ok(tauri::async_runtime::spawn_blocking(read_developer_mode).await.ok().flatten())
}

/// `AllowDevelopmentWithoutDevLicense` as Windows stores it, from the two
/// registry reads: opening the `AppModelUnlock` key, then reading the value.
/// A missing key or value (`NotFound`) is Off, `0` is Off and any other number
/// is On. Any other failure (access denied, a value of the wrong type) leaves
/// the setting unknown, so Settings never reads Off for a state it can't see.
#[cfg(any(windows, test))]
fn developer_mode_from_reads<K>(
    open: std::io::Result<K>,
    read_value: impl FnOnce(&K) -> std::io::Result<u32>,
) -> Option<bool> {
    use std::io::ErrorKind::NotFound;
    let key = match open {
        Ok(key) => key,
        Err(error) if error.kind() == NotFound => return Some(false),
        Err(_) => return None,
    };
    match read_value(&key) {
        Ok(value) => Some(value != 0),
        Err(error) if error.kind() == NotFound => Some(false),
        Err(_) => None,
    }
}

#[cfg(windows)]
fn read_developer_mode() -> Option<bool> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    // KEY_READ only: the reader opens no key for writing and touches no folder.
    developer_mode_from_reads(
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock",
            KEY_READ,
        ),
        |key| key.get_value::<u32, _>("AllowDevelopmentWithoutDevLicense"),
    )
}

#[cfg(not(windows))]
fn read_developer_mode() -> Option<bool> {
    None
}

/// The canonical catalog data directory managed by the library shell.
pub struct DataDirectory(NativePath);

impl DataDirectory {
    /// Build the managed native directory state used by the shell and IPC tests.
    #[must_use]
    pub fn from_path(path: &std::path::Path) -> Self {
        Self(NativePath::from_path(path))
    }
}

#[cfg(test)]
mod settings_tests {
    use std::io::{Error, ErrorKind};

    use platevault_core::LibraryErrorCode;

    use super::*;

    fn denied() -> Error {
        Error::from(ErrorKind::PermissionDenied)
    }

    #[test]
    fn developer_mode_maps_each_registry_read() {
        let missing = || Error::from(ErrorKind::NotFound);
        // winreg answers a value of the wrong type with ERROR_BAD_FILE_TYPE (222).
        let wrong_type = || Error::from_raw_os_error(222);
        let cases: [(&str, std::io::Result<()>, std::io::Result<u32>, Option<bool>); 7] = [
            ("missing key", Err(missing()), Ok(1), Some(false)),
            ("missing value", Ok(()), Err(missing()), Some(false)),
            ("denied open", Err(denied()), Ok(1), None),
            ("denied value read", Ok(()), Err(denied()), None),
            ("wrong type", Ok(()), Err(wrong_type()), None),
            ("zero", Ok(()), Ok(0), Some(false)),
            ("one", Ok(()), Ok(1), Some(true)),
        ];
        for (name, open, value, expected) in cases {
            let mut value = Some(value);
            let read = developer_mode_from_reads(open, |()| value.take().unwrap());
            assert_eq!(read, expected, "{name}");
        }
    }

    /// The env var that turns `monitored_reader_child` into a real run; unset, it does nothing.
    const CHILD_READER: &str = "PLATEVAULT_MONITORED_READER";

    /// What the child process runs under monitoring: the real status command, or the control.
    #[test]
    fn monitored_reader_child() {
        let Ok(which) = std::env::var(CHILD_READER) else { return };
        match which.as_str() {
            // The production path: the IPC command and the registry reader it spawns.
            "status" => {
                let _ = tauri::async_runtime::block_on(library_developer_mode());
            }
            // The control: a write that leaves no file behind, as a probe file would.
            "control" => {
                std::fs::write("probe.tmp", b"x").unwrap();
                std::fs::remove_file("probe.tmp").unwrap();
            }
            other => panic!("unknown reader {other}"),
        }
    }

    /// Every entry under `root`, directories included, with its kind, length and
    /// modified time: a create then remove leaves no entry but moves its folder's time.
    fn snapshot(
        root: &std::path::Path,
    ) -> Vec<(std::path::PathBuf, bool, u64, std::time::SystemTime)> {
        let mut entries = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(path) = pending.pop() {
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                for entry in std::fs::read_dir(&path).unwrap() {
                    pending.push(entry.unwrap().path());
                }
            }
            entries.push((path, meta.is_dir(), meta.len(), meta.modified().unwrap()));
        }
        entries.sort();
        entries
    }

    /// Run `which` in a child test process whose working directory, home, app
    /// data and temp folders all sit in one fresh folder, and report whether
    /// that folder is byte-for-byte and time-for-time unchanged afterwards.
    fn touches_no_file(which: &str) -> bool {
        let root = tempfile::tempdir().unwrap();
        // Instrumented builds write their profile elsewhere, never into the watched folder.
        let profiles = tempfile::tempdir().unwrap();
        let (cwd, home, temp) =
            (root.path().join("cwd"), root.path().join("home"), root.path().join("temp"));
        let (roaming, local) = (home.join("AppData/Roaming"), home.join("AppData/Local"));
        for dir in [&cwd, &temp, &roaming, &local] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let name =
            format!("{}::monitored_reader_child", module_path!().split_once("::").unwrap().1);
        let before = snapshot(root.path());
        // Folder times have a resolution; a pause makes any later change visible.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &name, "--nocapture", "--test-threads=1"])
            .current_dir(&cwd)
            .env(CHILD_READER, which);
        for key in ["HOME", "USERPROFILE"] {
            child.env(key, &home);
        }
        child.env("APPDATA", &roaming).env("LOCALAPPDATA", &local);
        for key in ["TMPDIR", "TMP", "TEMP"] {
            child.env(key, &temp);
        }
        if std::env::var_os("LLVM_PROFILE_FILE").is_none() {
            child.env("LLVM_PROFILE_FILE", profiles.path().join("child-%p.profraw"));
        }
        let out = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        // The child must have run exactly the one test, or a clean result proves nothing.
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "child {which} did not run: {stdout}"
        );
        snapshot(root.path()) == before
    }

    #[test]
    fn a_create_then_remove_is_seen_by_the_file_monitor() {
        assert!(!touches_no_file("control"));
    }

    /// J18 S7a: reading Developer Mode creates, links or moves no file.
    #[test]
    fn reading_developer_mode_touches_no_file() {
        assert!(touches_no_file("status"));
    }

    #[cfg(not(windows))]
    #[test]
    fn developer_mode_is_unknown_off_windows() {
        assert_eq!(read_developer_mode(), None);
    }

    #[test]
    fn the_developer_settings_target_exists_only_on_windows() {
        let target = developer_settings_target();
        if cfg!(target_os = "windows") {
            assert_eq!(target.unwrap(), "ms-settings:developers");
        } else {
            let refused = fail(None)(target.unwrap_err());
            assert_eq!(refused.code, LibraryErrorCode::SourceUnavailable);
            assert!(refused.scope.is_none());
        }
    }
}

/// The mounted volumes the folder chooser lists (spec 064 LIB-FR-01).
///
/// # Errors
/// `SourceUnavailable` when the read was interrupted.
#[tauri::command]
#[specta::specta]
pub async fn library_browse_roots() -> Result<Vec<FolderRoot>, ErrorResponse> {
    tauri::async_runtime::spawn_blocking(platevault_core::inventory::browse_roots).await.map_err(
        |error| {
            fail(None)(LibraryError::SourceUnavailable(format!(
                "the volume read was interrupted: {error}"
            )))
        },
    )
}

/// The direct entries of one folder for the folder chooser. Read-only, never
/// follows a link, and indexes nothing.
///
/// # Errors
/// `InvalidInput` for a relative path, `..`, a network address or a path
/// through a link; `NotFound` for a missing path or a file;
/// `SourceUnavailable` for any other read failure.
#[tauri::command]
#[specta::specta]
pub async fn library_browse_folder(path: NativePath) -> Result<FolderListing, ErrorResponse> {
    tauri::async_runtime::spawn_blocking(move || platevault_core::inventory::browse_folder(&path))
        .await
        .map_err(|error| {
            LibraryError::SourceUnavailable(format!("the folder read was interrupted: {error}"))
        })
        .and_then(|listing| listing)
        .map_err(fail(None))
}

/// Ask for a `.csv` file in the native save dialog and write `csv` there
/// (Activity export, J13 S5, S11). A canceled dialog writes nothing and
/// answers `false`.
///
/// # Errors
/// `InvalidInput` for a blank or path-like `file_name`; `SourceUnavailable`
/// when the dialog or the write failed.
#[tauri::command]
#[specta::specta]
pub async fn activity_export(
    app: AppHandle,
    file_name: String,
    csv: String,
) -> Result<bool, ErrorResponse> {
    if file_name.trim().is_empty() || file_name.contains(['/', '\\']) {
        return Err(fail(None)(LibraryError::InvalidInput(
            "the export file name must be a plain file name".into(),
        )));
    }
    #[cfg(target_os = "linux")]
    let path = gtk_picker::pick(
        &app,
        gtk_picker::Request {
            pick: gtk_picker::Pick::Save(file_name),
            title: "Export activity",
            filters: &[("CSV", &["csv"])],
            start: None,
        },
    )
    .await
    .map_err(fail(None))?;
    #[cfg(not(target_os = "linux"))]
    let path = {
        let dialog = app
            .dialog()
            .file()
            .set_title("Export activity")
            .set_file_name(file_name)
            .add_filter("CSV", &["csv"]);
        // The panel blocks its caller until it closes, so it never runs on an
        // async worker.
        let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file())
            .await
            .map_err(|error| {
                fail(None)(LibraryError::SourceUnavailable(format!(
                    "the save dialog was interrupted: {error}"
                )))
            })?;
        chosen
            .map(|chosen| {
                chosen.into_path().map_err(|error| {
                    fail(None)(LibraryError::InvalidInput(format!(
                        "the save dialog returned no file path: {error}"
                    )))
                })
            })
            .transpose()?
    };
    let Some(path) = path else { return Ok(false) };
    tokio::fs::write(&path, csv).await.map_err(|error| {
        fail(None)(LibraryError::SourceUnavailable(format!(
            "the export could not be written: {error}"
        )))
    })?;
    Ok(true)
}

/// At most one folder picker is open at a time. A native picker is modal to the
/// window: a second request made while one is open (a double click, or a click
/// behind a sheet) used to wait on the first with no error and no log line
/// (rc.4 F-9, astro_plan-0ghsd).
#[derive(Default)]
struct PickerGate(std::sync::atomic::AtomicBool);

/// Held while a picker is open; dropping it, also when the request is
/// dropped mid-flight, opens the gate again.
struct PickerOpen<'a>(&'a PickerGate);

impl PickerGate {
    fn enter(&self) -> Option<PickerOpen<'_>> {
        use std::sync::atomic::Ordering::{Acquire, Relaxed};
        self.0.compare_exchange(false, true, Acquire, Relaxed).is_ok().then_some(PickerOpen(self))
    }
}

impl Drop for PickerOpen<'_> {
    fn drop(&mut self) {
        self.0 .0.store(false, std::sync::atomic::Ordering::Release);
    }
}

static FOLDER_PICKER: PickerGate = PickerGate(std::sync::atomic::AtomicBool::new(false));

/// Run `picker` only when no other picker holds `gate`; `None` when one does.
/// Logs the open and close.
async fn pick_folder_gated<F: std::future::Future>(
    gate: &PickerGate,
    picker: F,
) -> Option<F::Output> {
    let _open = gate.enter()?;
    tracing::info!("folder picker opened");
    let answer = picker.await;
    tracing::info!("folder picker closed");
    Some(answer)
}

/// Pick a folder. A request made while another picker is open returns
/// `Ok(None)`, as a cancelled picker does: the first one is already visible.
///
/// # Errors
/// `SourceUnavailable` when the picker could not run; `InvalidInput` when it
/// answered something other than a local path.
#[tauri::command]
#[specta::specta]
pub async fn library_pick_folder(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<Option<NativePath>, ErrorResponse> {
    let answer = pick_folder_gated(&FOLDER_PICKER, pick_folder_native(app, window))
        .await
        .unwrap_or_else(|| {
            tracing::warn!("folder picker refused: another folder picker is already open");
            Ok(None)
        });
    log_picker_failure(&answer);
    answer
}

/// A picker that could not run says so in the log; the caller sees the error
/// too, but a failure used to leave no trace here (rc.4 F-9, astro_plan-0ghsd).
fn log_picker_failure<T>(answer: &Result<T, ErrorResponse>) {
    if let Err(error) = answer {
        tracing::error!(?error, "folder picker failed");
    }
}

/// Run the native picker. The sheet belongs to the window that asked. Left to itself, rfd picks
/// `NSApp.mainWindow`, or the first window when none is main; a sheet on a
/// window that is not the one on screen has no one to dismiss it, and one
/// opened on a window already holding a sheet never shows (rc.4 F-7 and F-9,
/// astro_plan-d8grx, astro_plan-0ghsd).
async fn pick_folder_native(
    app: AppHandle,
    #[cfg_attr(target_os = "linux", allow(unused_variables))] window: tauri::WebviewWindow,
) -> Result<Option<NativePath>, ErrorResponse> {
    #[cfg(target_os = "linux")]
    return picked(
        gtk_picker::pick(
            &app,
            gtk_picker::Request {
                pick: gtk_picker::Pick::Folder,
                title: "Select Folder",
                filters: &[],
                start: None,
            },
        )
        .await,
    );
    #[cfg(windows)]
    {
        // The COM dialog needs no app handle.
        drop((app, window));
        // Not the dialog plugin: its rfd adapter decodes the chosen name with
        // `String::from_utf16(..).unwrap()`, so a name with an unpaired
        // surrogate never came back. The COM dialog hands over the wide units.
        let chosen = tauri::async_runtime::spawn_blocking(platevault_picker_windows::pick_folder)
            .await
            .map_err(|error| {
                LibraryError::SourceUnavailable(format!("the picker was interrupted: {error}"))
            })
            .and_then(|chosen| {
                chosen.map_err(|error| LibraryError::SourceUnavailable(error.to_string()))
            })
            .and_then(wide_picked);
        chosen.map_err(fail(None))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let dialog = app.dialog().file().set_parent(&window);
        // The panel blocks its caller until it closes, so it never runs on an
        // async worker.
        let chosen =
            tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder()).await;
        native(chosen)
    }
}

/// A Windows picker's answer, the folder's UTF-16 units as chosen, as a
/// library path. The payload is the units themselves, so an unpaired
/// surrogate stays; nothing here decodes them.
///
/// # Errors
/// `InvalidInput` for an answer with no units.
#[cfg(any(windows, test))]
fn wide_picked(units: Option<Vec<u16>>) -> Result<Option<NativePath>, LibraryError> {
    units
        .map(|units| {
            if units.is_empty() {
                return Err(LibraryError::InvalidInput("the picker answered no local path".into()));
            }
            Ok(NativePath::WindowsUtf16(units))
        })
        .transpose()
}

/// Pick a file.
///
/// # Errors
/// `SourceUnavailable` when the picker could not run; `InvalidInput` when it
/// answered something other than a local path.
#[tauri::command]
#[specta::specta]
pub async fn library_pick_file(app: AppHandle) -> Result<Option<NativePath>, ErrorResponse> {
    #[cfg(target_os = "linux")]
    return picked(
        gtk_picker::pick(
            &app,
            gtk_picker::Request {
                pick: gtk_picker::Pick::File,
                title: "Open File",
                filters: &[],
                start: None,
            },
        )
        .await,
    );
    #[cfg(not(target_os = "linux"))]
    {
        let dialog = app.dialog().file();
        let chosen =
            tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file()).await;
        native(chosen)
    }
}

/// File filters of the Import masters picker (CAL-FR-13): FITS and XISF, with
/// every file one switch away. macOS drops the filters (see
/// [`OUTPUT_PICKER_FILTERS`]).
pub(crate) const MASTER_PICKER_FILTERS: [(&str, &[&str]); 3] = [
    ("FITS and XISF", &["fit", "fits", "fts", "xisf"]),
    ("FITS", &["fit", "fits", "fts"]),
    ("XISF", &["xisf"]),
];

/// Pick several master files at once with the native dialog (CAL-FR-13). An
/// empty list is a cancel. The picker writes and imports nothing.
///
/// # Errors
/// `SourceUnavailable` when the picker could not run; `InvalidInput` when it
/// answered something other than local paths.
#[tauri::command]
#[specta::specta]
pub async fn calibration_import_masters_pick(
    app: AppHandle,
) -> Result<Vec<NativePath>, ErrorResponse> {
    #[cfg(target_os = "linux")]
    {
        let chosen = gtk_picker::pick_files(&app, "Import masters", &MASTER_PICKER_FILTERS).await;
        chosen
            .map(|paths| {
                paths.unwrap_or_default().iter().map(|path| NativePath::from_path(path)).collect()
            })
            .map_err(fail(None))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut dialog = app.dialog().file();
        if !cfg!(target_os = "macos") {
            for &(name, extensions) in &MASTER_PICKER_FILTERS {
                dialog = dialog.add_filter(name, extensions);
            }
        }
        let chosen =
            tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_files()).await;
        let chosen = chosen.map_err(|error| {
            fail(None)(LibraryError::SourceUnavailable(format!(
                "the picker was interrupted: {error}"
            )))
        })?;
        chosen
            .unwrap_or_default()
            .into_iter()
            .map(|path| {
                path.into_path().map(|path| NativePath::from_path(&path)).map_err(|error| {
                    fail(None)(LibraryError::InvalidInput(format!(
                        "the picker answered no local path: {error}"
                    )))
                })
            })
            .collect()
    }
}

/// File filters of the Copy to Output picker (RES-AC-25): the first is the one
/// selected on open, the last leaves every file available.
///
/// rfd 0.16.0 on macOS (`panel_ffi.rs`, `add_filters`) drops the filter names,
/// merges every filter's extensions and calls `setAllowedFileTypes` once, so
/// there is no Images/All files switch and the `*` entry restricts nothing.
/// It skips `add_filters` when no filter is set (`if !opt.filters.is_empty()`),
/// so macOS gets no filter and every file stays selectable.
pub(crate) const OUTPUT_PICKER_FILTERS: [(&str, &[&str]); 2] = [
    ("Images", &["fit", "fits", "fts", "xisf", "tif", "tiff", "png", "jpg", "jpeg"]),
    ("All files", &["*"]),
];

/// The filters passed to the picker on a platform: none on macOS, where the
/// dialog cannot switch between them.
pub(crate) fn output_picker_filters(
    macos: bool,
) -> &'static [(&'static str, &'static [&'static str])] {
    if macos {
        &[]
    } else {
        &OUTPUT_PICKER_FILTERS
    }
}

/// Pick a file, the picker opening in the Project's `Processing/` folder,
/// which the library resolves from the Project's record (a folder that is
/// missing, or a Project with no processing location, leaves the OS's own
/// starting folder). The caller supplies no path.
///
/// # Errors
/// `NotFound` for an unknown Project; `SourceUnavailable` when the picker
/// could not run; `InvalidInput` when it answered something other than a local
/// path.
#[tauri::command]
#[specta::specta]
pub async fn library_pick_file_in(
    app: AppHandle,
    library: State<'_, Arc<Library>>,
    project_id: Uuid,
) -> Result<Option<NativePath>, ErrorResponse> {
    let start =
        library.project_processing_folder(project_id).await.map_err(fail(Some(project_id)))?;
    let start = start.filter(|start| start.is_dir());
    #[cfg(target_os = "linux")]
    return picked(
        gtk_picker::pick(
            &app,
            gtk_picker::Request {
                pick: gtk_picker::Pick::File,
                title: "Open File",
                filters: output_picker_filters(false),
                start,
            },
        )
        .await,
    );
    #[cfg(not(target_os = "linux"))]
    {
        let mut dialog = app.dialog().file();
        for &(name, extensions) in output_picker_filters(cfg!(target_os = "macos")) {
            dialog = dialog.add_filter(name, extensions);
        }
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        let chosen =
            tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file()).await;
        native(chosen)
    }
}

/// Show `path` in the file manager with it selected (`target`) or, on Linux
/// when that fails, its folder opened (`directory_only`). The same reveal as
/// the legacy shell's; the library catalog keeps no legacy audit events.
///
/// # Errors
/// `NotFound` for a missing path; `SourceUnavailable` when it cannot be read
/// or the file manager could not show it; `InvalidInput` for a path that is
/// not an absolute local path.
#[tauri::command]
#[specta::specta]
pub async fn library_reveal(
    app: AppHandle,
    path: NativePath,
) -> Result<RevealSelection, ErrorResponse> {
    let opener = TauriRevealOpener(app);
    // The OS reveal can block its caller, so it never runs on an async worker.
    tauri::async_runtime::spawn_blocking(move || reveal(&opener, &path))
        .await
        .map_err(|error| {
            LibraryError::SourceUnavailable(format!("the reveal was interrupted: {error}"))
        })
        .and_then(|revealed| revealed)
        .map_err(fail(None))
}

/// [`reveal_path`] for a library path: refused unless it is absolute, and its
/// failure in the library vocabulary, scoped to `path`.
pub(crate) fn reveal(
    opener: &impl RevealOpener,
    path: &NativePath,
) -> Result<RevealSelection, LibraryError> {
    let local = path.to_path_buf()?;
    if !local.is_absolute() {
        return Err(LibraryError::InvalidInput(format!(
            "reveal needs an absolute path, not {}",
            local.display()
        )));
    }
    reveal_path(opener, &local).map_err(|error| {
        let failure = if error.code == ErrorCode::PathNotExists {
            LibraryError::NotFound(error.message)
        } else {
            LibraryError::SourceUnavailable(error.message)
        };
        LibraryError::Context {
            error: Box::new(failure),
            scope: Some(path.clone()),
            identity: None,
        }
    })
}

/// A Linux picker's answer as a library path.
#[cfg(target_os = "linux")]
fn picked(
    chosen: Result<Option<std::path::PathBuf>, LibraryError>,
) -> Result<Option<NativePath>, ErrorResponse> {
    chosen.map(|chosen| chosen.map(|path| NativePath::from_path(&path))).map_err(fail(None))
}

/// The Linux pickers, through gtk-rs (the gtk tao already links) rather than
/// the dialog plugin: its rfd 0.16.0 GTK backend reads the chosen name with
/// `CStr::to_str` (`gtk3/file_dialog/dialog_ffi.rs`, `get_result`), so a
/// folder or file whose name is not UTF-8 came back as a cancel. gtk-rs hands
/// the name back as its native bytes. Same native chooser and default titles
/// as rfd's.
#[cfg(target_os = "linux")]
mod gtk_picker {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gtk::prelude::*;
    use gtk::{gio, FileChooserAction, FileChooserNative, FileFilter, ResponseType};
    use platevault_core::LibraryError;
    use tokio::sync::oneshot;

    type Answer = Result<Option<PathBuf>, LibraryError>;

    pub(super) enum Pick {
        Folder,
        File,
        /// Save under this suggested file name.
        Save(String),
    }

    pub(super) struct Request {
        pub pick: Pick,
        pub title: &'static str,
        pub filters: &'static [(&'static str, &'static [&'static str])],
        pub start: Option<PathBuf>,
    }

    /// Show the picker on the GTK main thread; the chosen path, or `None`
    /// only when the user canceled.
    pub(super) async fn pick(app: &tauri::AppHandle, request: Request) -> Answer {
        let (sender, answer) = oneshot::channel();
        app.run_on_main_thread(move || show(&request, sender)).map_err(|error| {
            LibraryError::SourceUnavailable(format!("the picker could not open: {error}"))
        })?;
        answer
            .await
            .map_err(|_| LibraryError::SourceUnavailable("the picker was interrupted".into()))?
    }

    fn show(request: &Request, sender: oneshot::Sender<Answer>) {
        let action = match request.pick {
            Pick::Folder => FileChooserAction::SelectFolder,
            Pick::File => FileChooserAction::Open,
            Pick::Save(_) => FileChooserAction::Save,
        };
        let dialog =
            FileChooserNative::new(Some(request.title), None::<&gtk::Window>, action, None, None);
        dialog.set_modal(true);
        for &(name, extensions) in request.filters {
            let filter = FileFilter::new();
            filter.set_name(Some(name));
            for &extension in extensions {
                filter.add_pattern(&if extension == "*" {
                    "*".into()
                } else {
                    format!("*.{extension}")
                });
            }
            dialog.add_filter(filter);
        }
        if let Some(start) = &request.start {
            dialog.set_current_folder(start);
        }
        if let Pick::Save(name) = &request.pick {
            dialog.set_current_name(name);
            dialog.set_do_overwrite_confirmation(true);
        }
        // The dialog must stay referenced while shown; the answer drops it.
        let held = Rc::new(RefCell::new(Some((dialog.clone(), sender))));
        dialog.connect_response(move |dialog, response| {
            if let Some((_, sender)) = held.borrow_mut().take() {
                let _ = sender.send(chosen(response, dialog.file()));
            }
        });
        dialog.show();
    }

    /// Show a multi-select Open picker on the GTK main thread; every chosen
    /// path, or `None` only when the user canceled.
    pub(super) async fn pick_files(
        app: &tauri::AppHandle,
        title: &'static str,
        filters: &'static [(&'static str, &'static [&'static str])],
    ) -> Result<Option<Vec<PathBuf>>, LibraryError> {
        let (sender, answer) = oneshot::channel();
        app.run_on_main_thread(move || show_files(title, filters, sender)).map_err(|error| {
            LibraryError::SourceUnavailable(format!("the picker could not open: {error}"))
        })?;
        answer
            .await
            .map_err(|_| LibraryError::SourceUnavailable("the picker was interrupted".into()))?
    }

    fn show_files(
        title: &'static str,
        filters: &'static [(&'static str, &'static [&'static str])],
        sender: oneshot::Sender<Result<Option<Vec<PathBuf>>, LibraryError>>,
    ) {
        let dialog = FileChooserNative::new(
            Some(title),
            None::<&gtk::Window>,
            FileChooserAction::Open,
            None,
            None,
        );
        dialog.set_modal(true);
        dialog.set_select_multiple(true);
        for &(name, extensions) in filters {
            let filter = FileFilter::new();
            filter.set_name(Some(name));
            for &extension in extensions {
                filter.add_pattern(&if extension == "*" {
                    "*".into()
                } else {
                    format!("*.{extension}")
                });
            }
            dialog.add_filter(filter);
        }
        let held = Rc::new(RefCell::new(Some((dialog.clone(), sender))));
        dialog.connect_response(move |dialog, response| {
            if let Some((_, sender)) = held.borrow_mut().take() {
                let answer = if response == ResponseType::Accept {
                    dialog
                        .files()
                        .into_iter()
                        .map(|file| file.path())
                        .collect::<Option<Vec<_>>>()
                        .filter(|paths| !paths.is_empty())
                        .map(Some)
                        .ok_or_else(|| {
                            LibraryError::InvalidInput("the picker answered no local path".into())
                        })
                } else {
                    Ok(None)
                };
                let _ = sender.send(answer);
            }
        });
        dialog.show();
    }

    /// The picker's answer: the chosen file's native path on Accept, `None`
    /// for any other response. An Accept with no local path is an error,
    /// never a cancel.
    pub(super) fn chosen(response: ResponseType, file: Option<gio::File>) -> Answer {
        if response != ResponseType::Accept {
            return Ok(None);
        }
        file.and_then(|file| file.path())
            .map(Some)
            .ok_or_else(|| LibraryError::InvalidInput("the picker answered no local path".into()))
    }
}

#[cfg(not(target_os = "linux"))]
fn native(chosen: tauri::Result<Option<FilePath>>) -> Result<Option<NativePath>, ErrorResponse> {
    let chosen = chosen.map_err(|error| {
        fail(None)(LibraryError::SourceUnavailable(format!("the picker was interrupted: {error}")))
    })?;
    chosen
        .map(|path| {
            path.into_path().map(|path| NativePath::from_path(&path)).map_err(|error| {
                fail(None)(LibraryError::InvalidInput(format!(
                    "the picker answered no local path: {error}"
                )))
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    /// F-9 (astro_plan-0ghsd): a picker that fails leaves a log line.
    #[test]
    fn a_failed_folder_picker_is_logged() {
        use std::sync::{Arc, Mutex};
        #[derive(Clone, Default)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber =
            tracing_subscriber::fmt().with_writer(move || writer.clone()).with_ansi(false).finish();
        let failed: Result<(), _> = Err(super::fail(None)(
            platevault_core::LibraryError::SourceUnavailable("the picker was interrupted".into()),
        ));
        tracing::subscriber::with_default(subscriber, || {
            super::log_picker_failure(&failed);
            super::log_picker_failure(&Ok::<_, platevault_core::ErrorResponse>(()));
        });
        let logged = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert_eq!(logged.matches("folder picker failed").count(), 1, "{logged}");
    }

    /// F-9 (astro_plan-0ghsd): a second folder picker while one is open is
    /// refused, never queued behind it in silence; finishing the first or
    /// dropping its request opens the gate again.
    #[tokio::test]
    async fn a_second_folder_picker_is_refused_while_one_is_open() {
        use futures_util::FutureExt;
        let gate = super::PickerGate::default();
        let (tx, rx) = tokio::sync::oneshot::channel::<u8>();
        let mut first = Box::pin(super::pick_folder_gated(&gate, async move { rx.await.unwrap() }));
        assert!(first.as_mut().now_or_never().is_none(), "the first picker is pending");

        let second = super::pick_folder_gated(&gate, async { unreachable!("refused picker ran") });
        assert!(second.await.is_none(), "a second picker is refused while one is open");

        tx.send(7).unwrap();
        assert_eq!(first.await, Some(7));
        assert_eq!(super::pick_folder_gated(&gate, async { 1 }).await, Some(1));
    }

    #[tokio::test]
    async fn dropping_a_pending_folder_picker_reopens_the_gate() {
        use futures_util::FutureExt;
        let gate = super::PickerGate::default();
        let mut first = Box::pin(super::pick_folder_gated(&gate, std::future::pending::<u8>()));
        assert!(first.as_mut().now_or_never().is_none());
        assert!(super::pick_folder_gated(&gate, async { 2 }).await.is_none());
        drop(first);
        assert_eq!(super::pick_folder_gated(&gate, async { 3 }).await, Some(3));
    }

    #[test]
    fn output_picker_offers_images_first_then_all_files() {
        assert_eq!(super::OUTPUT_PICKER_FILTERS[0].0, "Images");
        assert_eq!(
            super::OUTPUT_PICKER_FILTERS[0].1,
            ["fit", "fits", "fts", "xisf", "tif", "tiff", "png", "jpg", "jpeg"]
        );
        assert_eq!(super::OUTPUT_PICKER_FILTERS[1], ("All files", &["*"][..]));
    }

    #[test]
    fn output_picker_has_no_filter_on_macos() {
        assert_eq!(super::output_picker_filters(true), []);
    }

    #[test]
    fn output_picker_keeps_both_filters_off_macos() {
        assert_eq!(super::output_picker_filters(false), &super::OUTPUT_PICKER_FILTERS[..]);
    }

    /// Review of PR 2396 round 9: a chosen folder or file whose name is not
    /// UTF-8 comes back as its native bytes, never as a cancel, and stays
    /// apart from the literal text `\xFE`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_chosen_name_that_is_not_utf8_is_picked_never_canceled() {
        use std::os::unix::ffi::OsStrExt;

        use gtk::{gio, ResponseType};

        let raw = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/Lights \xfe"));
        let literal = Path::new("/tmp/Lights \\xFE");
        let pick = |path: &Path| {
            super::gtk_picker::chosen(ResponseType::Accept, Some(gio::File::for_path(path)))
                .unwrap()
        };
        assert_eq!(pick(raw).as_deref(), Some(raw));
        assert_eq!(pick(literal).as_deref(), Some(literal));
        assert_eq!(
            super::picked(Ok(pick(raw))).unwrap(),
            Some(NativePath::UnixBytes(b"/tmp/Lights \xfe".to_vec()))
        );
    }

    /// Only a cancel reads as a cancel: an accepted answer with no local path
    /// is refused.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_canceled_picker_answers_nothing() {
        use gtk::{gio, ResponseType};

        let file = || Some(gio::File::for_path("/tmp/Lights"));
        for response in [ResponseType::Cancel, ResponseType::DeleteEvent, ResponseType::None] {
            assert_eq!(super::gtk_picker::chosen(response, file()).unwrap(), None);
        }
        let error = super::gtk_picker::chosen(ResponseType::Accept, None).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput);
    }

    use std::path::Path;

    use platevault_core::LibraryErrorCode;

    use super::*;

    /// A Windows folder whose name holds an unpaired surrogate: NTFS keeps it,
    /// and it is not text, so only the wide units say which folder it is.
    fn lone_surrogate_folder() -> Vec<u16> {
        let mut units: Vec<u16> = r"C:\Lights ".encode_utf16().collect();
        units.push(0xD800);
        units.extend("_x".encode_utf16());
        units
    }

    /// astro_plan-0l2j1: the Windows picker's units reach the library path
    /// whole, over the wire and back, and stay apart from the folder whose
    /// name holds U+FFFD, the text a lossy decode would have made of them.
    #[test]
    fn a_windows_folder_with_a_lone_surrogate_is_picked_with_its_units() {
        let units = lone_surrogate_folder();
        let picked = wide_picked(Some(units.clone())).unwrap().unwrap();
        assert_eq!(picked, NativePath::WindowsUtf16(units.clone()));

        let replaced: Vec<u16> = String::from_utf16_lossy(&units).encode_utf16().collect();
        assert_ne!(replaced, units, "the lossy text is a different name");
        assert_ne!(picked, wide_picked(Some(replaced)).unwrap().unwrap());

        let wire = serde_json::to_string(&picked).unwrap();
        assert_eq!(serde_json::from_str::<NativePath>(&wire).unwrap(), picked);
    }

    /// Only a cancel is no folder; an answer with no units is refused.
    #[test]
    fn a_canceled_windows_picker_answers_nothing_and_an_empty_answer_is_refused() {
        assert_eq!(wide_picked(None).unwrap(), None);
        let error = wide_picked(Some(Vec::new())).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput);
    }

    /// picker -> `NativePath` -> Apply: an `OsString` built from wide units
    /// with a lone surrogate comes back from the picker's answer as the same
    /// `OsString`, and the folder is the one on disk. No live Windows picker
    /// runs here; the COM dialog is covered by this seam only.
    #[cfg(windows)]
    #[test]
    fn a_lone_surrogate_folder_round_trips_picker_to_apply() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        let temp = tempfile::tempdir().unwrap();
        let mut units: Vec<u16> = temp.path().as_os_str().encode_wide().collect();
        units.extend("\\Lights ".encode_utf16());
        units.push(0xD800);
        let folder = std::ffi::OsString::from_wide(&units);
        std::fs::create_dir(&folder).unwrap();

        let picked = wide_picked(Some(folder.encode_wide().collect())).unwrap().unwrap();
        assert_eq!(picked, NativePath::from_path(Path::new(&folder)));
        let back = picked.to_path_buf().unwrap();
        assert_eq!(back.as_os_str(), folder.as_os_str());
        assert!(back.is_dir());
    }

    /// An OS whose reveal and folder opening both succeed or both fail.
    struct Opener {
        fails: bool,
    }

    impl RevealOpener for Opener {
        fn reveal_item(&self, _path: &Path) -> Result<(), String> {
            if self.fails {
                Err("no file manager".into())
            } else {
                Ok(())
            }
        }

        fn reveal_link(&self, path: &Path) -> Result<(), String> {
            self.reveal_item(path)
        }

        fn open_directory(&self, directory: &Path) -> Result<(), String> {
            self.reveal_item(directory)
        }
    }

    #[test]
    fn an_existing_path_is_revealed() {
        let scratch = tempfile::tempdir().unwrap();
        let path = NativePath::from_path(scratch.path());
        assert_eq!(reveal(&Opener { fails: false }, &path).unwrap(), RevealSelection::Target);
    }

    /// `library_reveal` hands the opener the link path as given: the opener
    /// records which entry point it got and what path.
    #[cfg(unix)]
    #[test]
    fn a_symlink_reaches_the_opener_uncanonicalized() {
        struct Recording(std::cell::RefCell<Vec<(&'static str, std::path::PathBuf)>>);
        impl RevealOpener for Recording {
            fn reveal_item(&self, path: &Path) -> Result<(), String> {
                self.0.borrow_mut().push(("item", path.to_path_buf()));
                Ok(())
            }
            fn reveal_link(&self, path: &Path) -> Result<(), String> {
                self.0.borrow_mut().push(("link", path.to_path_buf()));
                Ok(())
            }
            fn open_directory(&self, _directory: &Path) -> Result<(), String> {
                Ok(())
            }
        }
        let scratch = tempfile::tempdir().unwrap();
        let target = scratch.path().join("target.fit");
        std::fs::write(&target, b"frame").unwrap();
        let link = scratch.path().join("view-link.fit");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let opener = Recording(std::cell::RefCell::default());

        reveal(&opener, &NativePath::from_path(&link)).unwrap();

        assert_eq!(*opener.0.borrow(), vec![("link", link)]);
    }

    /// A link whose original is gone is still an entry: the opener gets the
    /// link path itself, as for a live link.
    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_reaches_the_opener_as_the_entry() {
        struct Recording(std::cell::RefCell<Vec<&'static str>>);
        impl RevealOpener for Recording {
            fn reveal_item(&self, _path: &Path) -> Result<(), String> {
                self.0.borrow_mut().push("item");
                Ok(())
            }
            fn reveal_link(&self, path: &Path) -> Result<(), String> {
                assert!(path.ends_with("gone.fit"));
                self.0.borrow_mut().push("link");
                Ok(())
            }
            fn open_directory(&self, _directory: &Path) -> Result<(), String> {
                Ok(())
            }
        }
        let scratch = tempfile::tempdir().unwrap();
        let link = scratch.path().join("gone.fit");
        std::os::unix::fs::symlink(scratch.path().join("offline.fit"), &link).unwrap();
        let opener = Recording(std::cell::RefCell::default());

        assert_eq!(
            reveal(&opener, &NativePath::from_path(&link)).unwrap(),
            RevealSelection::Target
        );
        assert_eq!(*opener.0.borrow(), ["link"]);
    }

    /// The opener gets a frame path as one unmodified value, whatever the name
    /// holds: commas, spaces, a leading dash.
    #[test]
    fn awkward_file_names_reach_the_opener_unmodified() {
        struct Recording(std::cell::RefCell<Vec<std::path::PathBuf>>);
        impl RevealOpener for Recording {
            fn reveal_item(&self, path: &Path) -> Result<(), String> {
                self.0.borrow_mut().push(path.to_path_buf());
                Ok(())
            }
            fn reveal_link(&self, path: &Path) -> Result<(), String> {
                self.reveal_item(path)
            }
            fn open_directory(&self, _directory: &Path) -> Result<(), String> {
                Ok(())
            }
        }
        let scratch = tempfile::tempdir().unwrap();
        let opener = Recording(std::cell::RefCell::default());
        for name in ["M31, night 1,Light.fit", "-Light 001.fit", "--select,x.fit"] {
            let file = scratch.path().join(name);
            std::fs::write(&file, b"frame").unwrap();

            reveal(&opener, &NativePath::from_path(&file)).unwrap();

            assert_eq!(opener.0.borrow().last(), Some(&file));
        }
    }

    #[test]
    fn a_missing_path_is_not_found_naming_it() {
        let scratch = tempfile::tempdir().unwrap();
        let path = NativePath::from_path(&scratch.path().join("missing.fit"));
        let error = reveal(&Opener { fails: false }, &path).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::NotFound);
        assert_eq!(error.response(None, None).scope, Some(path));
    }

    #[test]
    fn a_failed_file_manager_is_source_unavailable_naming_the_path() {
        let scratch = tempfile::tempdir().unwrap();
        let path = NativePath::from_path(scratch.path());
        let error = reveal(&Opener { fails: true }, &path).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable);
        assert_eq!(error.response(None, None).scope, Some(path));
    }

    #[test]
    fn a_relative_or_malformed_path_is_refused() {
        let relative = NativePath::from_path(Path::new("WBPP/master/masterDark.fit"));
        let error = reveal(&Opener { fails: false }, &relative).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput);

        #[cfg(unix)]
        let malformed = NativePath::UnixBytes(b"/tmp/master\0dark.fit".to_vec());
        #[cfg(windows)]
        let malformed = NativePath::WindowsUtf16("C:\\master\0dark.fit".encode_utf16().collect());
        let error = reveal(&Opener { fails: false }, &malformed).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput);
    }
}
