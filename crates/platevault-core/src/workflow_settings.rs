// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's workflow settings on the [`Library`] facade (D-W114): the
//! framing margins, calibration matching thresholds, group keywords and
//! default View mode (LIB-FR-04, PRJ-FR-31, CAL-FR-20/21), the calibration
//! settings (CAL-FR-15, J36 S8) and each band's Moon-avoidance curve
//! (PLAN-FR-02), read and saved whole under one revision. A save changes
//! nothing already split, grouped or pinned. The file-name keyword rules
//! are installed for the metadata extractors when the library opens, reads
//! or saves them; files scanned earlier keep their stored values until a rescan.

use crate::library::Library;
use crate::{ActivityOperation, LibraryError, Revision, WorkflowSettings, WorkflowSettingsRecord};
use persistence_library::SettingsAttempt;

/// Install the file-name keyword rules of `settings` for the extractors.
/// Saved rules are validated, so a refusal here means a hand-edited row; the
/// rules in force are kept and the refusal is logged.
pub(crate) fn install_keyword_matching(settings: &WorkflowSettings) {
    if let Err(message) =
        metadata_core::keyword_matching::set_active(settings.keyword_matching.clone())
    {
        tracing::warn!(%message, "keeping the keyword matching rules in force: the stored ones are invalid");
    }
}

impl Library {
    /// Install the stored keyword matching rules for the extractors: the
    /// load path that runs when the library opens and after an Undo.
    pub(crate) async fn sync_keyword_matching(&self) -> Result<(), LibraryError> {
        let (settings, _) = self.catalog().workflow_settings().await?;
        install_keyword_matching(&settings);
        Ok(())
    }

    /// The workflow settings at their revision; the defaults at revision 0
    /// while none are saved.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or recorded settings
    /// that are not valid.
    pub async fn workflow_settings(&self) -> Result<WorkflowSettingsRecord, LibraryError> {
        let (settings, revision) = self.catalog().workflow_settings().await?;
        install_keyword_matching(&settings);
        Ok(WorkflowSettingsRecord { settings, revision })
    }

    /// Validate and save `settings` over revision `expected` (0 while none
    /// are saved), returning them at their new revision.
    ///
    /// # Errors
    /// `InvalidInput` naming an invalid field; `Conflict` naming
    /// [`persistence_library::WORKFLOW_SETTINGS_ID`] at the current revision
    /// when `expected` is stale. Nothing is stored on either.
    pub async fn save_workflow_settings(
        &self,
        expected: Revision,
        settings: &WorkflowSettings,
    ) -> Result<WorkflowSettingsRecord, LibraryError> {
        let revision = self.catalog().save_workflow_settings(expected, settings).await?;
        install_keyword_matching(settings);
        Ok(WorkflowSettingsRecord { settings: settings.clone(), revision })
    }

    /// [`Self::save_workflow_settings`] that also records the edit for
    /// Activity in the same transaction, with the settings stored before it
    /// read inside it. The row is returned for the caller to announce after
    /// the commit.
    ///
    /// # Errors
    /// As [`Self::save_workflow_settings`]; `PersistenceFailure` also when
    /// the edit cannot be recorded, and then nothing is saved.
    pub async fn save_workflow_settings_recorded(
        &self,
        expected: Revision,
        settings: &WorkflowSettings,
        attempt: &SettingsAttempt,
    ) -> Result<(WorkflowSettingsRecord, Option<ActivityOperation>), LibraryError> {
        let (revision, row) =
            self.catalog().save_workflow_settings_recorded(expected, settings, attempt).await?;
        install_keyword_matching(settings);
        Ok((WorkflowSettingsRecord { settings: settings.clone(), revision }, row))
    }
}
