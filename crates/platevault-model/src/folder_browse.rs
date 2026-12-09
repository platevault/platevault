// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The folder chooser's read-only view of the disk (spec 064 LIB-FR-01: a
//! location root is a folder of a mounted volume). Browsing is not indexing:
//! it reads names and kinds only, and never follows a link.

use serde::{Deserialize, Serialize};

use crate::NativePath;

/// What one entry of a browsed folder is to the chooser; an app is a macOS `.app` bundle.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FolderEntryKind {
    Folder,
    File,
    App,
}

/// One entry directly inside a browsed folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FolderEntry {
    pub path: NativePath,
    pub name: String,
    pub kind: FolderEntryKind,
    /// Read access denied: listed, not opened.
    pub denied: bool,
}

/// A folder's direct entries; denied when the folder itself cannot be read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FolderListing {
    pub denied: bool,
    pub entries: Vec<FolderEntry>,
}

/// A place in the chooser's side list: one mount the operating system lists.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FolderRoot {
    pub id: String,
    pub name: String,
    pub mount_path: NativePath,
    /// A volume is in it now; false for a drive letter with no volume (an
    /// empty card-reader slot).
    pub mounted: bool,
    /// Mounted, but its top folder cannot be read.
    pub denied: bool,
}
