// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Native filesystem control use cases (spec 004).
//!
//! Thin orchestration layer providing input validation, error mapping to
//! contract error codes, and audit event emission for the three native
//! filesystem operations: directory pick, file pick, and reveal.

//!
//! Extracted from `app_core` into its own crate (spec 042 / T253 O3b) as a pure
//! leaf: it has zero `crate::` references and nothing else in `app_core`
//! references it. `app_core` re-exports this crate at `app_core::native` so the
//! public surface stays byte-identical.
#![allow(clippy::doc_markdown)] // spec/domain terminology not appropriate for backticks

use std::path::Path;

use audit::bus::EventBus;
use audit::event_bus::{NativeRevealFailed, Source, TOPIC_NATIVE_REVEAL_FAILED};
use contracts_core::native::{
    error_codes, DirectoryPickRequest, DirectoryPickResponse, EntityKind, FilePickRequest,
    FilePickResponse, RevealRequest, RevealResponse, RevealSelection,
};
use contracts_core::{error_code::ErrorCode, ContractError, ErrorSeverity};

// ── Directory picker ────────────────────────────────────────────────────────

/// Validate a directory-pick request.
///
/// The actual dialog is opened by the Tauri command layer (which owns the
/// window handle). This use case validates inputs and maps errors. The shell
/// logs a refusal through [`log_picker_failure`] (FR-006).
///
/// # Errors
///
/// Returns `ContractError` with `picker.unavailable` if something prevents
/// the dialog from being shown.
#[allow(clippy::result_large_err)] // ContractError size is acceptable at this boundary
pub fn validate_directory_pick(_req: &DirectoryPickRequest) -> Result<(), ContractError> {
    // No server-side validation needed for directory pick beyond what the
    // contract schema enforces. The default_path is silently ignored when
    // it does not exist (per contract spec).
    Ok(())
}

/// Log a failed picker operation with its request id, entity kind and
/// contract error code (FR-006). Pick requests carry no entity kind, so
/// `None` is logged as `"none"`. Cancellation is not a failure (FR-008).
pub fn log_picker_failure(
    operation: &str,
    request_id: &str,
    entity_kind: Option<EntityKind>,
    error: &ContractError,
) {
    let kind = entity_kind
        .and_then(|k| serde_json::to_value(k).ok())
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "none".to_owned());
    let code = serde_json::to_value(error.code)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    tracing::warn!(
        operation,
        request_id,
        entity_kind = kind.as_str(),
        error_code = code.as_str(),
        "picker operation failed"
    );
}

/// Build a cancelled response for directory pick.
#[must_use]
pub fn directory_pick_cancelled() -> DirectoryPickResponse {
    DirectoryPickResponse { path: None, cancelled: true }
}

/// Build a success response for directory pick.
#[must_use]
pub fn directory_pick_selected(path: String) -> DirectoryPickResponse {
    DirectoryPickResponse { path: Some(path), cancelled: false }
}

// ── File picker ─────────────────────────────────────────────────────────────

/// Validate a file-pick request, including filter rules.
///
/// The wildcard `*` is ONLY valid as the whole extension list, `["*"]`, of
/// the row marked `all_files` (D-004-1, FR-012). The row is known by that
/// flag, not by its name: the client translates the name (`Todos os arquivos`
/// under pt-BR), so a name check refused every translated pick. A `["*"]` row
/// without the flag, a `*` mixed into a typed row, or a pattern such as
/// `*.fits` returns `filters.invalid`. A refusal is logged through
/// [`log_picker_failure`] (FR-006).
///
/// # Errors
///
/// Returns `ContractError` with `filters.invalid` when filters violate the
/// wildcard rule (D-004-1).
#[allow(clippy::result_large_err)] // ContractError size is acceptable at this boundary
pub fn validate_file_pick(req: &FilePickRequest) -> Result<(), ContractError> {
    let result = check_file_filters(req);
    if let Err(error) = &result {
        log_picker_failure("native.file.pick", &req.request_id, None, error);
    }
    result
}

#[allow(clippy::result_large_err)] // ContractError size is acceptable at this boundary
fn check_file_filters(req: &FilePickRequest) -> Result<(), ContractError> {
    for filter in &req.filters {
        let has_wildcard = filter.extensions.iter().any(|ext| ext.contains('*'));
        let is_all_files_row = filter.all_files && filter.extensions == ["*"];
        if has_wildcard && !is_all_files_row {
            return Err(ContractError::new(
                ErrorCode::FiltersInvalid,
                format!(
                    "Wildcard '*' is only valid as the sole extension of the \
                     row marked All files, but found in filter \"{}\"",
                    filter.name
                ),
                ErrorSeverity::Blocking,
                false,
            ));
        }
    }
    Ok(())
}

/// Build a cancelled response for file pick.
#[must_use]
pub fn file_pick_cancelled() -> FilePickResponse {
    FilePickResponse { path: None, selected_filter: None, cancelled: true }
}

/// Build a success response for file pick.
#[must_use]
pub fn file_pick_selected(path: String, selected_filter: Option<String>) -> FilePickResponse {
    FilePickResponse { path: Some(path), selected_filter, cancelled: false }
}

// ── Reveal ──────────────────────────────────────────────────────────────────

/// The OS operations a reveal needs. The shells supply the platform opener;
/// tests supply a fake, so the path rules run without a desktop.
pub trait RevealOpener {
    /// Show `path` in the OS file manager with the item selected.
    ///
    /// # Errors
    /// Returns the OS failure message.
    fn reveal_item(&self, path: &Path) -> Result<(), String>;

    /// Show the symlink `path` itself, selected, in the OS file manager.
    ///
    /// [`Self::reveal_item`] may resolve the link first (tauri-plugin-opener
    /// canonicalizes), which shows the target; a Project View is made of such
    /// links and the user must see the path they know.
    ///
    /// # Errors
    /// Returns the OS failure message.
    fn reveal_link(&self, path: &Path) -> Result<(), String>;

    /// Open `directory` in the file manager without selecting anything: the
    /// Linux fallback when [`Self::reveal_item`] fails, and the open of a
    /// folder itself ([`open_folder_path`]).
    ///
    /// # Errors
    /// Returns the OS failure message.
    fn open_directory(&self, directory: &Path) -> Result<(), String>;
}

/// The program and argument that make the OS file manager show the contents of
/// `directory`: `explorer.exe` on Windows, `open` on macOS, `xdg-open`
/// elsewhere. The path is passed as one argument, unmodified.
#[must_use]
pub fn directory_open_command(directory: &Path) -> (&'static str, std::ffi::OsString) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    // shortcut: macOS `open` launches a folder named like a bundle (`.app`) instead of showing it; upgrade when a library holds such folders.
    (program, directory.as_os_str().to_owned())
}

/// The `file://` URI that names `path` exactly: every byte outside the
/// unreserved set and `/` is percent-encoded, so a space, `#`, `%` or a
/// non-text byte in a Project or file name reaches the file manager as the
/// same path rather than a different one.
#[must_use]
pub fn file_uri(path: &Path) -> String {
    use percent_encoding::{percent_encode, AsciiSet, NON_ALPHANUMERIC};
    const KEEP: &AsciiSet =
        &NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    format!("file://{}", percent_encode(path.as_os_str().as_encoded_bytes(), KEEP))
}

/// The `dbus-send` arguments that ask the Linux file manager to select
/// `path`. `--print-reply` makes the call wait for the answer, so an error
/// reply is a failed exit and the caller can fall back to the folder.
#[must_use]
pub fn show_items_args(path: &Path) -> Vec<String> {
    [
        "--session",
        "--print-reply",
        "--dest=org.freedesktop.FileManager1",
        "--type=method_call",
        "/org/freedesktop/FileManager1",
        "org.freedesktop.FileManager1.ShowItems",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .chain([format!("array:string:{}", file_uri(path)), "string:".to_owned()])
    .collect()
}

/// Reveal an existing path in the OS file manager, without auditing.
///
/// The one reveal boundary both shells share: a missing path is refused
/// before the OS is asked, then the opener reveals the item, and on Linux a
/// failed reveal falls back to opening the parent directory
/// ([`RevealSelection::DirectoryOnly`]).
///
/// # Errors
/// `path.not_exists` when the path is missing, `os.command_failed` when its
/// metadata cannot be read, and `internal.error` when the OS reveal fails.
#[allow(clippy::result_large_err)] // ContractError size is acceptable at this boundary
pub fn reveal_path(
    opener: &impl RevealOpener,
    path: &Path,
) -> Result<RevealSelection, ContractError> {
    // The entry itself, not what it points to: a link whose original is
    // offline is still there to select.
    if let Err(error) = std::fs::symlink_metadata(path) {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            ErrorCode::PathNotExists
        } else {
            ErrorCode::OsCommandFailed
        };
        return Err(ContractError::new(
            code,
            format!("Path does not exist: {}", path.display()),
            ErrorSeverity::Blocking,
            false,
        ));
    }
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    let revealed = if is_link { opener.reveal_link(path) } else { opener.reveal_item(path) };
    let Err(reveal_error) = revealed else {
        return Ok(RevealSelection::Target);
    };
    if cfg!(target_os = "linux") {
        match opener.open_directory(path.parent().unwrap_or(path)) {
            Ok(()) => return Ok(RevealSelection::DirectoryOnly),
            Err(fallback_error) => {
                tracing::warn!("reveal: xdg-open fallback also failed: {fallback_error}");
            }
        }
    }
    Err(ContractError::internal(format!("Failed to reveal path: {reveal_error}")))
}

/// Open the folder `path` itself in the OS file manager, so its contents are
/// shown (J04 S6). Unlike [`reveal_path`] it selects nothing and never opens a
/// parent: the opener gets exactly `path`.
///
/// # Errors
/// `path.not_exists` when the folder is missing, `os.command_failed` when its
/// metadata cannot be read or it is not a folder, and `internal.error` when the
/// OS open fails.
#[allow(clippy::result_large_err)] // ContractError size is acceptable at this boundary
pub fn open_folder_path(opener: &impl RevealOpener, path: &Path) -> Result<(), ContractError> {
    let refuse = |code, what: &str| {
        ContractError::new(
            code,
            format!("{what}: {}", path.display()),
            ErrorSeverity::Blocking,
            false,
        )
    };
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(refuse(ErrorCode::OsCommandFailed, "Not a folder")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(refuse(ErrorCode::PathNotExists, "Path does not exist"));
        }
        Err(_) => return Err(refuse(ErrorCode::OsCommandFailed, "Folder cannot be read")),
    }
    opener
        .open_directory(path)
        .map_err(|error| ContractError::internal(format!("Failed to open folder: {error}")))
}

/// [`reveal_path`] for the legacy shell, which publishes a best-effort
/// `native.reveal.failed` audit event on every failure.
///
/// # Errors
/// The [`reveal_path`] error, after the audit event is published.
#[allow(clippy::result_large_err)] // ContractError size is acceptable at this boundary
pub async fn reveal_path_with_audit(
    bus: &EventBus,
    opener: &impl RevealOpener,
    req: &RevealRequest,
) -> Result<RevealSelection, ContractError> {
    let result = reveal_path(opener, Path::new(&req.path));
    if let Err(error) = &result {
        let error_code = if error.code == ErrorCode::PathNotExists {
            error_codes::PATH_NOT_EXISTS
        } else {
            error_codes::OS_COMMAND_FAILED
        };
        let _ = bus
            .publish(
                TOPIC_NATIVE_REVEAL_FAILED,
                Source::System,
                NativeRevealFailed {
                    error_code: error_code.to_owned(),
                    entity_kind: req.entity_kind.map(|k| {
                        serde_json::to_value(k)
                            .ok()
                            .and_then(|v| v.as_str().map(String::from))
                            .unwrap_or_default()
                    }),
                    entity_id: req.entity_id.clone(),
                    request_id: req.request_id.clone(),
                },
            )
            .await;
    }
    result
}

/// Build a success response for reveal.
#[must_use]
pub fn reveal_success(selection: RevealSelection) -> RevealResponse {
    RevealResponse { revealed: true, selection }
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use contracts_core::native::FileFilter;

    use super::*;

    // ── validate_file_pick ──────────────────────────────────────────────────

    #[test]
    fn a_wildcard_only_row_without_the_all_files_mark_is_refused() {
        // FR-012 and contracts/native.file.pick.json: this request returns
        // filters.invalid.
        let req = FilePickRequest {
            request_id: "req-001".to_owned(),
            filters: vec![FileFilter {
                name: "FITS".to_owned(),
                extensions: vec!["*".to_owned()],
                all_files: false,
            }],
            default_path: None,
        };
        let err = validate_file_pick(&req).unwrap_err();
        assert_eq!(err.code, ErrorCode::FiltersInvalid);
    }

    #[test]
    fn a_row_named_all_files_without_the_mark_is_refused() {
        let req = FilePickRequest {
            request_id: "req-001b".to_owned(),
            filters: vec![FileFilter {
                name: "All files".to_owned(),
                extensions: vec!["*".to_owned()],
                all_files: false,
            }],
            default_path: None,
        };
        let err = validate_file_pick(&req).unwrap_err();
        assert_eq!(err.code, ErrorCode::FiltersInvalid);
    }

    #[test]
    fn allows_wildcard_in_all_files_filter() {
        let req = FilePickRequest {
            request_id: "req-002".to_owned(),
            filters: vec![FileFilter {
                name: "All files".to_owned(),
                extensions: vec!["*".to_owned()],
                all_files: true,
            }],
            default_path: None,
        };
        assert!(validate_file_pick(&req).is_ok());
    }

    #[test]
    fn allows_normal_filters_without_wildcard() {
        let req = FilePickRequest {
            request_id: "req-003".to_owned(),
            filters: vec![
                FileFilter {
                    name: "FITS files".to_owned(),
                    extensions: vec!["fits".to_owned(), "fit".to_owned()],
                    all_files: false,
                },
                FileFilter {
                    name: "XISF files".to_owned(),
                    extensions: vec!["xisf".to_owned()],
                    all_files: false,
                },
            ],
            default_path: None,
        };
        assert!(validate_file_pick(&req).is_ok());
    }

    #[test]
    fn rejects_wildcard_mixed_with_normal_extensions() {
        let req = FilePickRequest {
            request_id: "req-004".to_owned(),
            filters: vec![FileFilter {
                name: "Mixed".to_owned(),
                extensions: vec!["fits".to_owned(), "*".to_owned()],
                all_files: false,
            }],
            default_path: None,
        };
        let err = validate_file_pick(&req).unwrap_err();
        assert_eq!(err.code, ErrorCode::FiltersInvalid);
    }

    #[test]
    fn the_all_files_row_is_known_by_its_mark_not_its_label() {
        // The client names the row with m.picker_filter_all_files(); pt-BR
        // renders it "Todos os arquivos" (apps/desktop/messages/pt-BR.json).
        let req = FilePickRequest {
            request_id: "req-pt-br".to_owned(),
            filters: vec![
                FileFilter {
                    name: "Todos os suportados".to_owned(),
                    extensions: ["xisf", "fits", "fit", "fts", "tif", "tiff"]
                        .map(str::to_owned)
                        .to_vec(),
                    all_files: false,
                },
                FileFilter {
                    name: "FITS".to_owned(),
                    extensions: ["fit", "fits", "fts"].map(str::to_owned).to_vec(),
                    all_files: false,
                },
                FileFilter {
                    name: "XISF".to_owned(),
                    extensions: vec!["xisf".to_owned()],
                    all_files: false,
                },
                FileFilter {
                    name: "TIFF".to_owned(),
                    extensions: ["tif", "tiff"].map(str::to_owned).to_vec(),
                    all_files: false,
                },
                FileFilter {
                    name: "Todos os arquivos".to_owned(),
                    extensions: vec!["*".to_owned()],
                    all_files: true,
                },
            ],
            default_path: None,
        };
        assert!(validate_file_pick(&req).is_ok());
    }

    #[test]
    fn rejects_a_wildcard_pattern_inside_a_typed_row() {
        let req = FilePickRequest {
            request_id: "req-005".to_owned(),
            filters: vec![FileFilter {
                name: "All files".to_owned(),
                extensions: vec!["*.fits".to_owned()],
                all_files: true,
            }],
            default_path: None,
        };
        let err = validate_file_pick(&req).unwrap_err();
        assert_eq!(err.code, ErrorCode::FiltersInvalid);
    }

    /// Every log line written while `f` runs, as plain text.
    fn captured_logs(f: impl FnOnce()) -> String {
        use std::sync::{Arc, Mutex};
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        let bytes = buf.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_refused_file_pick_logs_one_failure_record() {
        let req = FilePickRequest {
            request_id: "req-log-1".to_owned(),
            filters: vec![FileFilter {
                name: "Mixed".to_owned(),
                extensions: vec!["fits".to_owned(), "*".to_owned()],
                all_files: false,
            }],
            default_path: None,
        };
        let logs = captured_logs(|| {
            let _ = validate_file_pick(&req);
        });
        let records: Vec<&str> =
            logs.lines().filter(|line| line.contains("picker operation failed")).collect();
        assert_eq!(records.len(), 1, "{logs}");
        let record = records[0];
        assert!(record.contains("WARN"), "{record}");
        assert!(record.contains("operation=\"native.file.pick\""), "{record}");
        assert!(record.contains("request_id=\"req-log-1\""), "{record}");
        assert!(record.contains("entity_kind=\"none\""), "{record}");
        assert!(record.contains("error_code=\"filters.invalid\""), "{record}");
    }

    #[test]
    fn an_accepted_file_pick_logs_no_failure() {
        let req = FilePickRequest {
            request_id: "req-log-2".to_owned(),
            filters: vec![FileFilter {
                name: "XISF".to_owned(),
                extensions: vec!["xisf".to_owned()],
                all_files: false,
            }],
            default_path: None,
        };
        let logs = captured_logs(|| {
            let _ = validate_file_pick(&req);
        });
        assert!(!logs.contains("picker operation failed"), "{logs}");
    }

    // ── reveal_path / reveal_path_with_audit ────────────────────────────────

    /// Records what the reveal asked the OS for: each reveal and each folder
    /// opened, failing those its flags name.
    #[derive(Default)]
    struct FakeOpener {
        reveal_fails: bool,
        open_fails: bool,
        revealed: std::cell::RefCell<Vec<std::path::PathBuf>>,
        linked: std::cell::RefCell<Vec<std::path::PathBuf>>,
        opened: std::cell::RefCell<Vec<std::path::PathBuf>>,
    }

    impl FakeOpener {
        /// Both the reveal and the Linux fallback fail.
        fn failing() -> Self {
            Self { reveal_fails: true, open_fails: true, ..Self::default() }
        }
    }

    fn outcome(fails: bool) -> Result<(), String> {
        if fails {
            Err("opener unavailable".to_owned())
        } else {
            Ok(())
        }
    }

    impl RevealOpener for FakeOpener {
        fn reveal_item(&self, path: &Path) -> Result<(), String> {
            self.revealed.borrow_mut().push(path.to_path_buf());
            outcome(self.reveal_fails)
        }

        fn reveal_link(&self, path: &Path) -> Result<(), String> {
            self.linked.borrow_mut().push(path.to_path_buf());
            outcome(self.reveal_fails)
        }

        fn open_directory(&self, directory: &Path) -> Result<(), String> {
            self.opened.borrow_mut().push(directory.to_path_buf());
            outcome(self.open_fails)
        }
    }

    fn reveal_request(request_id: &str, path: &Path) -> RevealRequest {
        RevealRequest {
            request_id: request_id.to_owned(),
            path: path.display().to_string(),
            entity_kind: Some(EntityKind::MasterCalibration),
            entity_id: Some("cal-99".to_owned()),
        }
    }

    async fn audit_bus() -> (EventBus, sqlx::SqlitePool) {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS events (\
             event_id INTEGER PRIMARY KEY AUTOINCREMENT,\
             topic TEXT NOT NULL,\
             source TEXT NOT NULL,\
             emitted_at TEXT NOT NULL,\
             payload TEXT NOT NULL\
             )",
        )
        .execute(&pool)
        .await
        .unwrap();
        (EventBus::with_pool(pool.clone()), pool)
    }

    async fn reveal_failures(pool: &sqlx::SqlitePool) -> Vec<String> {
        sqlx::query_scalar("SELECT payload FROM events WHERE topic = 'native.reveal.failed'")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[test]
    fn reveal_refuses_a_missing_path_before_opening() {
        let scratch = tempfile::tempdir().unwrap();
        let opener = FakeOpener::default();

        let error = reveal_path(&opener, &scratch.path().join("missing")).unwrap_err();

        assert_eq!(error.code, ErrorCode::PathNotExists);
        assert!(opener.revealed.borrow().is_empty(), "a missing path never reaches the OS");
        assert!(opener.opened.borrow().is_empty(), "a missing path never reaches the OS");
    }

    #[test]
    fn reveal_selects_an_existing_path_through_the_opener() {
        let scratch = tempfile::tempdir().unwrap();
        let opener = FakeOpener::default();

        assert_eq!(reveal_path(&opener, scratch.path()).unwrap(), RevealSelection::Target);
        assert_eq!(*opener.revealed.borrow(), vec![scratch.path().to_path_buf()]);
        assert_eq!(*opener.opened.borrow(), Vec::<std::path::PathBuf>::new());
    }

    /// A symlink is revealed as itself: the opener gets the link path, never
    /// its target, and never through the resolving `reveal_item`.
    #[cfg(unix)]
    #[test]
    fn reveal_keeps_a_symlink_path_unresolved() {
        let scratch = tempfile::tempdir().unwrap();
        let target = scratch.path().join("target.fit");
        std::fs::write(&target, b"frame").unwrap();
        let link = scratch.path().join("view").join("link.fit");
        std::fs::create_dir(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let opener = FakeOpener::default();

        assert_eq!(reveal_path(&opener, &link).unwrap(), RevealSelection::Target);
        assert_eq!(*opener.linked.borrow(), vec![link]);
        assert!(opener.revealed.borrow().is_empty(), "the resolving reveal is not used");
    }

    #[test]
    fn reveal_reports_a_failed_opener_as_an_error() {
        let scratch = tempfile::tempdir().unwrap();

        let error = reveal_path(&FakeOpener::failing(), scratch.path()).unwrap_err();

        assert_eq!(error.code, ErrorCode::InternalError);
    }

    /// J04 S6: opening a folder hands the OS the folder itself, never its
    /// parent, and selects nothing.
    #[test]
    fn open_folder_hands_the_opener_the_folder_itself() {
        let scratch = tempfile::tempdir().unwrap();
        let folder = scratch.path().join("night1");
        std::fs::create_dir(&folder).unwrap();
        let opener = FakeOpener::default();

        open_folder_path(&opener, &folder).unwrap();

        assert_eq!(*opener.opened.borrow(), vec![folder]);
        assert!(opener.revealed.borrow().is_empty(), "nothing is selected in a parent");
        assert!(opener.linked.borrow().is_empty());
    }

    #[test]
    fn open_folder_refuses_a_missing_folder_before_opening() {
        let scratch = tempfile::tempdir().unwrap();
        let opener = FakeOpener::default();

        let error = open_folder_path(&opener, &scratch.path().join("gone")).unwrap_err();

        assert_eq!(error.code, ErrorCode::PathNotExists);
        assert!(opener.opened.borrow().is_empty());
    }

    #[test]
    fn open_folder_refuses_a_file() {
        let scratch = tempfile::tempdir().unwrap();
        let file = scratch.path().join("a.fits");
        std::fs::write(&file, b"frame").unwrap();
        let opener = FakeOpener::default();

        let error = open_folder_path(&opener, &file).unwrap_err();

        assert_eq!(error.code, ErrorCode::OsCommandFailed);
        assert!(opener.opened.borrow().is_empty());
    }

    #[test]
    fn open_folder_reports_a_failed_opener_as_an_error() {
        let scratch = tempfile::tempdir().unwrap();

        let error = open_folder_path(&FakeOpener::failing(), scratch.path()).unwrap_err();

        assert_eq!(error.code, ErrorCode::InternalError);
    }

    /// The OS program gets the folder path unmodified as its one argument, so
    /// the file manager opens that folder and not its parent.
    #[test]
    fn directory_open_command_passes_the_folder_unmodified() {
        let folder = Path::new("/Astro/night 1");
        let (program, arg) = directory_open_command(folder);
        assert_eq!(arg, folder.as_os_str());
        let expected = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        assert_eq!(program, expected);
    }

    /// A link whose original is offline is still an entry to select: only the
    /// entry itself being missing refuses the reveal.
    #[cfg(unix)]
    #[test]
    fn reveal_selects_a_link_whose_original_is_offline() {
        let scratch = tempfile::tempdir().unwrap();
        let link = scratch.path().join("link.fit");
        std::os::unix::fs::symlink(scratch.path().join("offline").join("target.fit"), &link)
            .unwrap();
        let opener = FakeOpener::default();

        assert_eq!(reveal_path(&opener, &link).unwrap(), RevealSelection::Target);
        assert_eq!(*opener.linked.borrow(), vec![link]);
        assert_eq!(
            reveal_path(&opener, &scratch.path().join("gone")).unwrap_err().code,
            ErrorCode::PathNotExists
        );
    }

    /// Linux falls back to opening the parent folder when the reveal fails.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_reveal_opens_the_parent_folder_on_linux() {
        let scratch = tempfile::tempdir().unwrap();
        let file = scratch.path().join("masterDark.fit");
        std::fs::write(&file, b"master").unwrap();
        let opener = FakeOpener { reveal_fails: true, ..FakeOpener::default() };

        assert_eq!(reveal_path(&opener, &file).unwrap(), RevealSelection::DirectoryOnly);
        assert_eq!(*opener.revealed.borrow(), vec![file]);
        assert_eq!(*opener.opened.borrow(), vec![scratch.path().to_path_buf()]);
    }

    /// Elsewhere a failed reveal is the answer: no folder is opened instead.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_failed_reveal_opens_no_folder_off_linux() {
        let scratch = tempfile::tempdir().unwrap();
        let opener = FakeOpener { reveal_fails: true, ..FakeOpener::default() };

        assert!(reveal_path(&opener, scratch.path()).is_err());
        assert_eq!(*opener.opened.borrow(), Vec::<std::path::PathBuf>::new());
    }

    #[tokio::test]
    async fn audited_reveal_publishes_a_missing_path() {
        let (bus, pool) = audit_bus().await;
        let scratch = tempfile::tempdir().unwrap();
        let request = reveal_request("req-audit-missing", &scratch.path().join("missing"));

        let error =
            reveal_path_with_audit(&bus, &FakeOpener::default(), &request).await.unwrap_err();

        assert_eq!(error.code, ErrorCode::PathNotExists);
        let failures = reveal_failures(&pool).await;
        assert_eq!(failures.len(), 1, "one native.reveal.failed event: {failures:?}");
        assert!(failures[0].contains("path.not_exists"), "{failures:?}");
        assert!(failures[0].contains("req-audit-missing"), "{failures:?}");
    }

    #[tokio::test]
    async fn audited_reveal_publishes_a_failed_opener() {
        let (bus, pool) = audit_bus().await;
        let scratch = tempfile::tempdir().unwrap();
        let opener = FakeOpener::failing();
        let request = reveal_request("req-audit-os", scratch.path());

        assert!(reveal_path_with_audit(&bus, &opener, &request).await.is_err());

        let failures = reveal_failures(&pool).await;
        assert_eq!(failures.len(), 1, "one native.reveal.failed event: {failures:?}");
        assert!(failures[0].contains("os.command_failed"), "{failures:?}");
    }

    /// `native_reveal` and `manifest_reveal_in_os` both reach the OS through
    /// `reveal_path_with_audit`: the opener gets the link path as given, never
    /// its canonical target (tauri-plugin-opener would canonicalize).
    #[cfg(unix)]
    #[tokio::test]
    async fn audited_reveal_hands_the_opener_the_uncanonicalized_link() {
        let (bus, _pool) = audit_bus().await;
        let scratch = tempfile::tempdir().unwrap();
        let target = scratch.path().join("target.fit");
        std::fs::write(&target, b"frame").unwrap();
        let link = scratch.path().join("view-link.fit");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let opener = FakeOpener::default();

        let selection =
            reveal_path_with_audit(&bus, &opener, &reveal_request("req-link", &link)).await;

        assert_eq!(selection.unwrap(), RevealSelection::Target);
        assert_eq!(*opener.linked.borrow(), vec![link], "the link itself, not {target:?}");
        assert!(opener.revealed.borrow().is_empty());
    }

    #[tokio::test]
    async fn audited_reveal_publishes_nothing_on_success() {
        let (bus, pool) = audit_bus().await;
        let scratch = tempfile::tempdir().unwrap();
        let request = reveal_request("req-audit-ok", scratch.path());

        let selection =
            reveal_path_with_audit(&bus, &FakeOpener::default(), &request).await.unwrap();

        assert_eq!(selection, RevealSelection::Target);
        assert_eq!(reveal_failures(&pool).await, Vec::<String>::new());
    }

    // ── Response builders ───────────────────────────────────────────────────

    #[test]
    fn directory_pick_cancelled_response() {
        let resp = directory_pick_cancelled();
        assert!(resp.path.is_none());
        assert!(resp.cancelled);
    }

    #[test]
    fn directory_pick_selected_response() {
        let resp = directory_pick_selected("/astro/raw".to_owned());
        assert_eq!(resp.path.as_deref(), Some("/astro/raw"));
        assert!(!resp.cancelled);
    }

    #[test]
    fn file_pick_cancelled_response() {
        let resp = file_pick_cancelled();
        assert!(resp.path.is_none());
        assert!(resp.selected_filter.is_none());
        assert!(resp.cancelled);
    }

    #[test]
    fn file_pick_selected_response() {
        let resp = file_pick_selected(
            "/astro/darks/master.fits".to_owned(),
            Some("FITS files".to_owned()),
        );
        assert_eq!(resp.path.as_deref(), Some("/astro/darks/master.fits"));
        assert_eq!(resp.selected_filter.as_deref(), Some("FITS files"));
        assert!(!resp.cancelled);
    }

    #[test]
    fn reveal_success_response() {
        let resp = reveal_success(RevealSelection::Target);
        assert!(resp.revealed);
        assert_eq!(resp.selection, RevealSelection::Target);
    }

    #[test]
    fn a_file_uri_names_the_path_exactly() {
        assert_eq!(
            file_uri(Path::new("/work/NGC 7000 #2/100%/View/Light_001.fits")),
            "file:///work/NGC%207000%20%232/100%25/View/Light_001.fits"
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt as _;
            let odd = Path::new(std::ffi::OsStr::from_bytes(b"/w/Ast\xffro"));
            assert_eq!(file_uri(odd), "file:///w/Ast%FFro");
        }
    }

    #[test]
    fn the_file_manager_call_waits_for_its_reply_and_selects_the_encoded_link() {
        let args = show_items_args(Path::new("/w/a b/View/x.fits"));
        assert!(args.contains(&"--print-reply".to_owned()), "{args:?}");
        assert!(args.contains(&"array:string:file:///w/a%20b/View/x.fits".to_owned()), "{args:?}");
    }
}
