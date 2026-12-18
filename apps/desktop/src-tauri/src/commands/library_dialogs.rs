// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library shell's native filesystem actions: OS pickers and file-manager
//! reveal, the catalog data directory query, and the Windows Developer Mode
//! settings launcher.

use std::path::Path;
use std::sync::Arc;

use app_core::native::{reveal_path, RevealOpener};
use contracts_core::error_code::ErrorCode;
use contracts_core::native::RevealSelection;
use platevault_core::library::Library;
use platevault_core::{ErrorResponse, FolderListing, FolderRoot, LibraryError, NativePath};
use tauri::{AppHandle, State};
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
    let Some(chosen) = chosen else { return Ok(false) };
    let path = chosen.into_path().map_err(|error| {
        fail(None)(LibraryError::InvalidInput(format!(
            "the save dialog returned no file path: {error}"
        )))
    })?;
    tokio::fs::write(&path, csv).await.map_err(|error| {
        fail(None)(LibraryError::SourceUnavailable(format!(
            "the export could not be written: {error}"
        )))
    })?;
    Ok(true)
}

/// Pick a folder.
///
/// # Errors
/// `SourceUnavailable` when the picker could not run; `InvalidInput` when it
/// answered something other than a local path.
#[tauri::command]
#[specta::specta]
pub async fn library_pick_folder(app: AppHandle) -> Result<Option<NativePath>, ErrorResponse> {
    let dialog = app.dialog().file();
    // The panel blocks its caller until it closes, so it never runs on an
    // async worker.
    let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder()).await;
    native(chosen)
}

/// Pick a file.
///
/// # Errors
/// `SourceUnavailable` when the picker could not run; `InvalidInput` when it
/// answered something other than a local path.
#[tauri::command]
#[specta::specta]
pub async fn library_pick_file(app: AppHandle) -> Result<Option<NativePath>, ErrorResponse> {
    let dialog = app.dialog().file();
    let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file()).await;
    native(chosen)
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
    let mut dialog = app.dialog().file();
    for &(name, extensions) in output_picker_filters(cfg!(target_os = "macos")) {
        dialog = dialog.add_filter(name, extensions);
    }
    if let Some(start) = start.filter(|start| start.is_dir()) {
        dialog = dialog.set_directory(start);
    }
    let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file()).await;
    native(chosen)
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

/// What Session Reveal asks of the OS: select one entry, or open a folder.
pub(crate) trait SessionRevealOpener {
    fn select(&self, path: &Path) -> Result<(), String>;
    fn open_folder(&self, folder: &Path) -> Result<(), String>;
}

impl SessionRevealOpener for TauriRevealOpener {
    fn select(&self, path: &Path) -> Result<(), String> {
        self.0.opener().reveal_item_in_dir(path).map_err(|error| error.to_string())
    }

    fn open_folder(&self, folder: &Path) -> Result<(), String> {
        let folder = folder.to_str().ok_or("the folder name is not valid Unicode")?;
        self.0.opener().open_path(folder, None::<&str>).map_err(|error| error.to_string())
    }
}

/// Session Reveal (J04 S6): select the session's first frame in the file
/// manager through tauri-plugin-opener's `reveal_item_in_dir`, which
/// canonicalizes its argument and so would select a link's target. A link
/// entry therefore opens its containing folder instead (the #2035 decision:
/// show the path the user knows, never the target). The path is passed as
/// stored, as one value.
///
/// # Errors
/// `InvalidInput` for a path that is not absolute; `SourceUnavailable` for a
/// missing path, one that cannot be read, or one the file manager could not
/// show.
#[tauri::command]
#[specta::specta]
pub async fn library_reveal_session(
    app: AppHandle,
    path: NativePath,
) -> Result<(), ErrorResponse> {
    let opener = TauriRevealOpener(app);
    // The OS reveal can block its caller, so it never runs on an async worker.
    tauri::async_runtime::spawn_blocking(move || reveal_session(&opener, &path))
        .await
        .map_err(|error| {
            LibraryError::SourceUnavailable(format!("the reveal was interrupted: {error}"))
        })
        .and_then(|revealed| revealed)
        .map_err(fail(None))
}

pub(crate) fn reveal_session(
    opener: &impl SessionRevealOpener,
    path: &NativePath,
) -> Result<(), LibraryError> {
    let scoped = |error: LibraryError| LibraryError::Context {
        error: Box::new(error),
        scope: Some(path.clone()),
        identity: None,
    };
    let local = path.to_path_buf()?;
    if !local.is_absolute() {
        return Err(LibraryError::InvalidInput(format!(
            "reveal needs an absolute path, not {}",
            local.display()
        )));
    }
    // The entry itself, not what it points to: a link whose original is gone
    // is still an entry.
    let meta = std::fs::symlink_metadata(&local).map_err(|error| {
        scoped(LibraryError::SourceUnavailable(format!(
            "cannot read {}: {error}",
            local.display()
        )))
    })?;
    let shown = match local.parent().filter(|_| meta.file_type().is_symlink()) {
        Some(folder) => opener.open_folder(folder),
        None => opener.select(&local),
    };
    shown.map_err(|error| {
        scoped(LibraryError::SourceUnavailable(format!(
            "the file manager could not show {}: {error}",
            local.display()
        )))
    })
}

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

    use std::path::Path;

    use platevault_core::LibraryErrorCode;

    use super::*;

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

#[cfg(test)]
mod session_reveal_tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use platevault_core::LibraryErrorCode;

    use super::*;

    /// An OS that records what it was asked and can refuse.
    #[derive(Default)]
    struct Recording {
        fails: bool,
        selected: RefCell<Vec<PathBuf>>,
        opened: RefCell<Vec<PathBuf>>,
    }

    impl SessionRevealOpener for Recording {
        fn select(&self, path: &Path) -> Result<(), String> {
            self.selected.borrow_mut().push(path.to_path_buf());
            if self.fails { Err("no file manager".into()) } else { Ok(()) }
        }

        fn open_folder(&self, folder: &Path) -> Result<(), String> {
            self.opened.borrow_mut().push(folder.to_path_buf());
            if self.fails { Err("no file manager".into()) } else { Ok(()) }
        }
    }

    /// The opener gets the path as one unmodified value, whatever the name
    /// holds: commas, spaces, a leading dash.
    #[test]
    fn the_path_reaches_the_opener_unmodified() {
        let scratch = tempfile::tempdir().unwrap();
        let opener = Recording::default();
        for name in ["M31, night 1,Light.fit", "-Light 001.fit", "--select,x.fit"] {
            let file = scratch.path().join(name);
            std::fs::write(&file, b"frame").unwrap();

            reveal_session(&opener, &NativePath::from_path(&file)).unwrap();

            assert_eq!(opener.selected.borrow().last(), Some(&file));
        }
        assert!(opener.opened.borrow().is_empty());
    }

    /// A missing file is `source_unavailable`, naming the path; the opener is
    /// never asked.
    #[test]
    fn a_missing_path_is_source_unavailable_naming_it() {
        let scratch = tempfile::tempdir().unwrap();
        let path = NativePath::from_path(&scratch.path().join("missing.fit"));
        let opener = Recording::default();
        let error = reveal_session(&opener, &path).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable);
        assert_eq!(error.response(None, None).scope, Some(path));
        assert!(opener.selected.borrow().is_empty() && opener.opened.borrow().is_empty());
    }

    #[test]
    fn a_failed_file_manager_is_source_unavailable_naming_the_path() {
        let scratch = tempfile::tempdir().unwrap();
        let path = NativePath::from_path(scratch.path());
        let opener = Recording { fails: true, ..Recording::default() };
        let error = reveal_session(&opener, &path).unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable);
        assert_eq!(error.response(None, None).scope, Some(path));
    }

    /// #2035: a link entry is never revealed through the canonicalizing
    /// opener, which would select its target. Its folder opens instead, and a
    /// link whose original is gone is still an entry.
    #[cfg(unix)]
    #[test]
    fn a_link_entry_opens_its_folder_never_its_target() {
        let scratch = tempfile::tempdir().unwrap();
        let target = scratch.path().join("target.fit");
        std::fs::write(&target, b"frame").unwrap();
        let folder = scratch.path().join("view");
        std::fs::create_dir(&folder).unwrap();
        let link = folder.join("link.fit");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let dangling = folder.join("gone.fit");
        std::os::unix::fs::symlink(scratch.path().join("offline.fit"), &dangling).unwrap();
        let opener = Recording::default();

        reveal_session(&opener, &NativePath::from_path(&link)).unwrap();
        reveal_session(&opener, &NativePath::from_path(&dangling)).unwrap();

        assert_eq!(*opener.opened.borrow(), vec![folder.clone(), folder]);
        assert!(opener.selected.borrow().is_empty());
    }

    #[test]
    fn a_relative_or_malformed_path_is_refused() {
        let opener = Recording::default();
        let relative = NativePath::from_path(Path::new("WBPP/master/masterDark.fit"));
        assert_eq!(
            reveal_session(&opener, &relative).unwrap_err().code(),
            LibraryErrorCode::InvalidInput
        );

        #[cfg(unix)]
        let malformed = NativePath::UnixBytes(b"/tmp/master\0dark.fit".to_vec());
        #[cfg(windows)]
        let malformed = NativePath::WindowsUtf16("C:\\master\0dark.fit".encode_utf16().collect());
        assert_eq!(
            reveal_session(&opener, &malformed).unwrap_err().code(),
            LibraryErrorCode::InvalidInput
        );
    }
}
