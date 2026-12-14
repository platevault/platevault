// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Target lookup provider on the [`Library`] facade (spec 064 LIB-FR-13):
//! whether online lookup is on and which provider an explicit lookup asks,
//! read and saved whole under one revision. [`Library::resolve_target`]
//! honours it; local search never reads it.

use persistence_library::SettingsAttempt;

use crate::library::Library;
use crate::{
    ActivityOperation, LibraryError, LookupProvider, LookupSettings, LookupSettingsRecord, Revision,
};

/// The settings in force for `settings` stored at `revision`: a launch
/// endpoint serves as online SIMBAD until the user saves a setting.
pub(crate) fn effective_lookup(
    launch_endpoint: bool,
    settings: LookupSettings,
    revision: Revision,
) -> LookupSettings {
    if launch_endpoint && revision == 0 {
        return LookupSettings { online: true, provider: LookupProvider::Simbad };
    }
    settings
}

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

    /// [`Self::save_lookup_settings`] that also records the edit for
    /// Activity in the same transaction, with the settings in force before
    /// it read inside it. The row is returned for the caller to announce
    /// after the commit.
    ///
    /// # Errors
    /// As [`Self::save_lookup_settings`]; `PersistenceFailure` also when the
    /// edit cannot be recorded, and then nothing is saved.
    pub async fn save_lookup_settings_recorded(
        &self,
        expected: Revision,
        settings: &LookupSettings,
        attempt: &SettingsAttempt,
    ) -> Result<(LookupSettingsRecord, Option<ActivityOperation>), LibraryError> {
        let launch_endpoint = self.launch_endpoint();
        let (revision, row) = self
            .catalog()
            .save_lookup_settings_recorded(expected, settings, attempt, |stored, revision| {
                effective_lookup(launch_endpoint, stored, revision)
            })
            .await?;
        Ok((LookupSettingsRecord { settings: *settings, revision }, row))
    }
}
