// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! First-run setup state on the [`Library`] facade (064 LIB-FR-01,
//! LIB-FR-27; J18, J40 S1): read it, and record how the user left setup.

use crate::library::Library;
use crate::{LibraryError, SetupExit, SetupLeft, SetupState};

impl Library {
    /// Where this library stands with first-run setup.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn setup_state(&self) -> Result<SetupState, LibraryError> {
        self.catalog().setup_state().await
    }

    /// Record that the user left setup by `exit`; returns the new state and
    /// whether this was the first exit.
    /// Set up later never undoes a finished setup.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog can't be written; nothing is
    /// stored.
    pub async fn leave_setup(&self, exit: SetupExit) -> Result<SetupLeft, LibraryError> {
        self.catalog().leave_setup(exit).await
    }
}
