// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project manifest and notes Tauri commands (spec 024).
//!
//! ## Commands
//!
//! - `project.manifest.list`         — list manifest summaries (paginated, newest first).
//! - `project.manifest.get`          — fetch one manifest with full body.
//! - `project.note.get`              — fetch the current notes body for a project.
//! - `project.note.update`           — replace the project's free-text notes.
//! - `project.manifest.reveal_in_os` — open the manifest file in the OS file manager.
//! - `project.manifest.export_copy`  — copy a manifest into a chosen folder, audited (FR-005).
//! - `project.manifest.detect_existing` — list `notes/manifest-*.md` already in a
//!   folder about to be onboarded (FR-006).

use app_core::{project_manifests, project_notes};
use contracts_core::manifests::{
    ManifestGetResponse, ManifestListRequest, ManifestListResponse, ManifestOpError,
    ManifestRevealRequest, ProjectNoteGetRequest, ProjectNoteGetResult, ProjectNoteUpdateRequest,
    ProjectNoteUpdateResult,
};
use contracts_core::native::{EntityKind, RevealRequest};
use tauri::{AppHandle, State};

use crate::commands::lifecycle::AppState;
use crate::commands::native::reveal_with_audit;

// ── project.manifest.list ─────────────────────────────────────────────────────

/// `project.manifest.list` — list manifest snapshots for a project.
///
/// Returns summaries ordered newest first, with cursor-based pagination.
/// Default limit 50, max 200 (A6).
///
/// # Errors
/// Returns `Err(ManifestOpError)` on database failure.
#[tauri::command]
#[specta::specta]
pub async fn manifest_list(
    state: State<'_, AppState>,
    request: ManifestListRequest,
) -> Result<ManifestListResponse, ManifestOpError> {
    tracing::debug!("project.manifest.list project={}", request.project_id);
    project_manifests::list(state.repo.pool(), request).await
}

// ── project.manifest.get ──────────────────────────────────────────────────────

/// `project.manifest.get` — fetch one manifest with its full structured body.
///
/// # Errors
/// Returns `Err(ManifestOpError)` with code `"manifest.not_found"` when the
/// manifest does not exist.
#[tauri::command]
#[specta::specta]
pub async fn manifest_get(
    state: State<'_, AppState>,
    request: ManifestGetRequest,
) -> Result<ManifestGetResponse, ManifestOpError> {
    tracing::debug!("project.manifest.get id={}", request.manifest_id);
    project_manifests::get(state.repo.pool(), &request.manifest_id).await
}

/// Thin request wrapper for `project.manifest.get`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestGetRequest {
    pub manifest_id: String,
}

// ── project.note.get ─────────────────────────────────────────────────────────

/// `project.note.get` — fetch the current notes body for a project.
///
/// Returns `content: null` when no note has been saved yet (project never had
/// notes written via `project.note.update`).
///
/// # Errors
/// Returns `Err(ManifestOpError)` with code `"internal"` on database failure.
#[tauri::command]
#[specta::specta]
pub async fn note_get(
    state: State<'_, AppState>,
    req: ProjectNoteGetRequest,
) -> Result<ProjectNoteGetResult, ManifestOpError> {
    tracing::debug!("project.note.get project={}", req.project_id);
    let content = project_notes::get_note_content(state.repo.pool(), &req.project_id)
        .await
        .map_err(|e| ManifestOpError {
            code: "internal".to_owned(),
            message: format!("DB error: {e}"),
            details: None,
        })?;
    Ok(ProjectNoteGetResult { project_id: req.project_id, content })
}

// ── project.note.update ───────────────────────────────────────────────────────

/// `project.note.update` — replace the project's notes body.
///
/// - Max 16 384 UTF-8 bytes (A5).
/// - `project.read_only` when lifecycle is `"archived"` (R-NotesEdit).
///
/// # Errors
/// Returns `Err(ManifestOpError)` with codes: `"project.not_found"`,
/// `"project.read_only"`, `"note.content_too_large"`.
#[tauri::command]
#[specta::specta]
pub async fn note_update(
    state: State<'_, AppState>,
    req: ProjectNoteUpdateRequest,
) -> Result<ProjectNoteUpdateResult, ManifestOpError> {
    tracing::debug!("project.note.update project={}", req.project_id);
    project_notes::update_note(state.repo.pool(), &state.bus, req, None).await
}

// ── project.manifest.reveal_in_os ────────────────────────────────────────────

/// `project.manifest.reveal_in_os` — open the manifest file's folder in the
/// OS file manager.
///
/// #716: routes through the shared spec-004 `native.reveal` core
/// (`reveal_with_audit`) instead of reimplementing the opener/xdg-open
/// fallback independently — path validation and `native.reveal.failed`
/// audit-on-failure now apply here too, which the standalone reimplementation
/// never had. The external `Result<(), String>` contract is unchanged.
///
/// # Errors
/// Returns `Err(String)` when the path does not exist or the OS open fails.
#[tauri::command]
#[specta::specta]
pub async fn manifest_reveal_in_os(
    state: State<'_, AppState>,
    app: AppHandle,
    request: ManifestRevealRequest,
) -> Result<(), String> {
    tracing::debug!("project.manifest.reveal_in_os path={}", request.path);

    let reveal_request = RevealRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        path: request.path,
        entity_kind: Some(EntityKind::ProjectManifest),
        entity_id: None,
    };
    reveal_with_audit(&app, &state, &reveal_request).await.map(|_| ()).map_err(|e| e.message)
}

// ── project.manifest.export_copy ─────────────────────────────────────────────

/// Request for `project.manifest.export_copy`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestExportRequest {
    pub manifest_id: String,
    /// Absolute folder the copy is written into, keeping the manifest's name.
    pub destination_dir: String,
}

/// Result of `project.manifest.export_copy`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestExportResponse {
    /// Absolute path of the written copy.
    pub path: String,
}

/// `project.manifest.export_copy` — copy a manifest file into a folder.
///
/// Every attempt records one `manifest.export.copy` audit event with
/// `outcome` `success` or `failure` (FR-005). Never overwrites.
///
/// # Errors
/// `"manifest.not_found"`, `"manifest.export_exists"`,
/// `"manifest.export_failed"` or `"internal"`.
#[tauri::command]
#[specta::specta]
pub async fn manifest_export_copy(
    state: State<'_, AppState>,
    request: ManifestExportRequest,
) -> Result<ManifestExportResponse, ManifestOpError> {
    tracing::debug!("project.manifest.export_copy id={}", request.manifest_id);
    project_manifests::export_copy(
        state.repo.pool(),
        &state.bus,
        &request.manifest_id,
        std::path::Path::new(&request.destination_dir),
    )
    .await
    .map(|path| ManifestExportResponse { path })
}

// ── project.manifest.detect_existing ─────────────────────────────────────────

/// Request for `project.manifest.detect_existing`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDetectRequest {
    /// The project path exactly as the wizard sends it to `projects.create`.
    pub path: String,
}

/// Result of `project.manifest.detect_existing`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDetectResponse {
    /// `notes/manifest-*.md` paths, sorted by name.
    pub files: Vec<String>,
    /// Files that look like manifests but are not in `files`, and why.
    pub skipped: Vec<ManifestScanWarning>,
}

/// A file the manifest scan left out of the list.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestScanWarning {
    /// Why the file was left out.
    pub code: ManifestScanWarningCode,
    /// The file name for display only; it may not match the name on disk.
    pub name: String,
    /// Opaque stable key for the entry: the hex of its raw OS name. Two
    /// entries that display the same have different ids.
    pub id: String,
}

/// Why the manifest scan left a file out.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ManifestScanWarningCode {
    /// The file name is not valid UTF-8, so it has no exact text name.
    NameNotUtf8,
}

/// `project.manifest.detect_existing` — list manifest files already in the
/// folder a new project will use, as `notes/manifest-*.md` paths (FR-006).
/// A matching file whose name is not valid UTF-8 is reported in `skipped`.
///
/// # Errors
/// `"path.invalid"` when the path cannot be anchored; `"internal"` when the
/// folder lookup fails in the database; `"manifest.scan_failed"` when the
/// `notes/` folder or a matching entry cannot be read.
#[tauri::command]
#[specta::specta]
pub async fn manifest_detect_existing(
    state: State<'_, AppState>,
    request: ManifestDetectRequest,
) -> Result<ManifestDetectResponse, ManifestOpError> {
    tracing::debug!("project.manifest.detect_existing path={}", request.path);
    let found = project_manifests::detect_existing(state.repo.pool(), &request.path).await?;
    Ok(ManifestDetectResponse {
        files: found.files,
        skipped: found
            .skipped
            .into_iter()
            .map(|skipped| match skipped {
                project_manifests::SkippedManifest::NameNotUtf8 { display, id } => {
                    ManifestScanWarning {
                        code: ManifestScanWarningCode::NameNotUtf8,
                        name: display,
                        id,
                    }
                }
            })
            .collect(),
    })
}
