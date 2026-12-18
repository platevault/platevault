// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Undo of a reversible action (063 FR-029).
//!
//! A reversible action is one backend write that reads the entity's values and
//! version, writes the new values at version + 1 and answers an [`UndoToken`]:
//! which entity it changed and the version it left. The values it replaced stay
//! in the backend under the token, so the frontend never computes or supplies
//! them. Undo with the token is one backend write too: while the entity is still
//! at that version every replaced value goes back; otherwise it is refused as
//! stale and nothing changes. A token is good for one Undo, and only while the
//! app that issued it runs.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::PreferencesView;

/// Which store holds the entity an [`UndoToken`] restores.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum UndoStore {
    /// The library catalog or an import.
    Library,
    /// The per-user appearance preferences, shared by every window.
    Preferences,
}

/// What a reversible action answers: the entity it changed, as
/// `<kind>/<id>`, and the version it left.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UndoToken {
    pub id: Uuid,
    pub store: UndoStore,
    pub entity: String,
    pub after_version: u64,
}

/// Restore defaults of the appearance preferences: the preferences now in
/// effect, and its Undo (`None` when they already were the defaults).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PreferencesReset {
    pub view: PreferencesView,
    pub undo: Option<UndoToken>,
}
