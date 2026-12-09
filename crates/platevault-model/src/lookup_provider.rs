// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Target lookup provider setting (spec 064 LIB-FR-13, spec 072
//! PLAN-TGT-FR-03, owner decision 2026-11-02): whether online lookup is on
//! and which provider an explicit lookup asks. Local search never reads it.

use serde::{Deserialize, Serialize};

use crate::Revision;

/// The online provider an explicit Target lookup asks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LookupProvider {
    #[default]
    Sesame,
    Simbad,
}

/// The saved lookup choice: online lookup is off until the user turns it on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LookupSettings {
    pub online: bool,
    pub provider: LookupProvider,
}

/// The lookup settings at their revision, 0 while none are saved.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LookupSettingsRecord {
    pub settings: LookupSettings,
    pub revision: Revision,
}
