// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The archive destinations and the Default among them (STO-FR-06, J28
//! S1a). Both archive reviews take the destination they are given; these
//! list what the user can give and keep the one a review preselects.

use uuid::Uuid;

use crate::library::Library;
use crate::{ArchiveDestination, LibraryError, Location, Revision, WorkflowSettingsRecord};

impl Library {
    /// Every location an archive can go to, the Default marked.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn archive_destinations(&self) -> Result<Vec<ArchiveDestination>, LibraryError> {
        let (default, locations) = self.catalog().archive_destinations().await?;
        Ok(locations
            .into_iter()
            .filter(Location::is_archive_destination)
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
            if !chosen.is_archive_destination() {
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
