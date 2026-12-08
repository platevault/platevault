// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The archive destinations and the Default among them (STO-FR-06, J28
//! S1a). Both archive reviews take the destination they are given; these
//! list what the user can give and keep the one a review preselects.

use uuid::Uuid;

use crate::library::Library;
use crate::{
    ArchiveDestination, LibraryError, Location, LocationLifecycle, LocationRole, Revision,
    WorkflowSettingsRecord,
};

/// What Archive may write to: Archive has always taken an Active Captures
/// location (a Calibration or Results one is another library's folder).
fn is_destination(location: &Location) -> bool {
    location.lifecycle == LocationLifecycle::Active && location.role == LocationRole::Captures
}

impl Library {
    /// Every location an archive can go to, the Default marked.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn archive_destinations(&self) -> Result<Vec<ArchiveDestination>, LibraryError> {
        let default = self.catalog().workflow_settings().await?.0.storage.default_archive;
        Ok(self
            .catalog()
            .list_locations()
            .await?
            .into_iter()
            .filter(is_destination)
            .map(|location| ArchiveDestination {
                is_default: default == Some(location.id),
                location,
            })
            .collect())
    }

    /// Make `location` the Default archive destination over settings revision
    /// `expected`, or clear the Default with `None`. Moves no file.
    ///
    /// # Errors
    /// `NotFound` for an unknown location; `InvalidInput` for one that is
    /// retired or not an archive destination; `Conflict` for a stale revision.
    pub async fn set_default_archive(
        &self,
        location: Option<Uuid>,
        expected: Revision,
    ) -> Result<WorkflowSettingsRecord, LibraryError> {
        if let Some(id) = location {
            let chosen = self.catalog().location(id).await?;
            if !is_destination(&chosen) {
                return Err(LibraryError::InvalidInput(format!(
                    "location '{}' is not an active archive location",
                    chosen.name
                )));
            }
        }
        let (mut settings, _) = self.catalog().workflow_settings().await?;
        settings.storage.default_archive = location;
        self.save_workflow_settings(expected, &settings).await
    }
}
