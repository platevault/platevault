// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Target lookup provider on the [`Library`] facade (spec 064 LIB-FR-13):
//! whether online lookup is on and which provider an explicit lookup asks,
//! read and saved whole under one revision. [`Library::resolve_target`]
//! honours it; local search never reads it.

use crate::library::Library;
use crate::{LibraryError, LookupSettings, LookupSettingsRecord, Revision};

impl Library {
    /// The lookup settings target lookups act on, at their revision; online
    /// off with CDS Sesame at revision 0 while none are saved, or online
    /// SIMBAD while a launch endpoint serves and none are saved.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or unreadable saved settings.
    pub async fn lookup_settings(&self) -> Result<LookupSettingsRecord, LibraryError> {
        let (settings, revision) = self.effective_lookup_settings().await?;
        Ok(LookupSettingsRecord { settings, revision })
    }

    /// Save `settings` over revision `expected` (0 while none are saved),
    /// returning them at their new revision.
    ///
    /// # Errors
    /// `Conflict` naming [`persistence_library::LOOKUP_PROVIDER_ID`] at the
    /// current revision when `expected` is stale; nothing is stored then.
    pub async fn save_lookup_settings(
        &self,
        expected: Revision,
        settings: &LookupSettings,
    ) -> Result<LookupSettingsRecord, LibraryError> {
        let revision = self.catalog().save_lookup_settings(expected, settings).await?;
        Ok(LookupSettingsRecord { settings: *settings, revision })
    }
}
