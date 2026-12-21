// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Native filesystem control contract DTOs (spec 004).
//!
//! Covers `native.directory.pick`, `native.file.pick`, and `native.reveal`
//! command surfaces. Types mirror the JSON Schema contracts at
//! `specs/004-native-filesystem-controls/contracts/`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

// ── Enums ───────────────────────────────────────────────────────────────────

/// Entity kind for audit-log correlation on reveal operations.
#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    JsonSchema,
    Type,
)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    InboxItem,
    InventoryRow,
    ProjectManifest,
    MasterCalibration,
    RegisteredSource,
    Other,
}

/// How the target was highlighted in the OS file browser after a reveal.
#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    JsonSchema,
    Type,
)]
#[serde(rename_all = "snake_case")]
pub enum RevealSelection {
    /// The item was selected in the file browser (macOS, Windows, Linux freedesktop).
    Target,
    /// Only the parent directory opened (Linux xdg-open fallback).
    DirectoryOnly,
    /// No UI hint was applied.
    None,
}

// ── Directory picker ────────────────────────────────────────────────────────

/// Request payload for `native.directory.pick`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryPickRequest {
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
}

/// Response payload for `native.directory.pick`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryPickResponse {
    /// Absolute OS-canonical path the user selected, or `None` when cancelled.
    pub path: Option<String>,
    /// True when the user dismissed the dialog without selecting.
    pub cancelled: bool,
}

// ── File picker ─────────────────────────────────────────────────────────────

/// A file-type filter row for the OS file picker.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FileFilter {
    /// Display name for the filter (e.g. "FITS files").
    pub name: String,
    /// Extensions without leading dot (e.g. `["fits", "fit"]`).
    pub extensions: Vec<String>,
    /// Marks the All files row, the only row whose extensions may be `["*"]`
    /// (D-004-1). A flag, not the name: the client translates the name.
    #[serde(default, skip_serializing_if = "is_false")]
    pub all_files: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // required signature for skip_serializing_if
fn is_false(value: &bool) -> bool {
    !*value
}

/// Request payload for `native.file.pick`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilePickRequest {
    pub request_id: String,
    /// Ordered list of file-type filters. The first filter is the default.
    pub filters: Vec<FileFilter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
}

/// Response payload for `native.file.pick`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FilePickResponse {
    /// Absolute OS-canonical path the user selected, or `None` when cancelled.
    pub path: Option<String>,
    /// The name of the filter active when the user clicked Open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_filter: Option<String>,
    /// True when the user dismissed the dialog without selecting.
    pub cancelled: bool,
}

// ── Reveal ──────────────────────────────────────────────────────────────────

/// Request payload for `native.reveal`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RevealRequest {
    pub request_id: String,
    /// Absolute path to reveal. May point to a file or directory.
    pub path: String,
    /// Optional context tag for audit-log correlation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_kind: Option<EntityKind>,
    /// Optional entity identifier for audit-log correlation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
}

/// Response payload for `native.reveal`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RevealResponse {
    /// True when the OS file browser launched successfully.
    pub revealed: bool,
    /// How the target was highlighted.
    pub selection: RevealSelection,
}

// ── Error codes ─────────────────────────────────────────────────────────────

/// Dotted error codes for native filesystem controls.
pub mod error_codes {
    /// The OS dialog picker is unavailable on this platform.
    pub const PICKER_UNAVAILABLE: &str = "picker.unavailable";
    /// One or more file filters are invalid (e.g. wildcard `*` in a non-"All files" filter).
    pub const FILTERS_INVALID: &str = "filters.invalid";
    /// The OS command to reveal the path failed.
    pub const OS_COMMAND_FAILED: &str = "os.command_failed";
    /// The requested path does not exist on disk.
    pub const PATH_NOT_EXISTS: &str = "path.not_exists";
}
