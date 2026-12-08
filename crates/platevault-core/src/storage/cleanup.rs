// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's clean-ups outside any Project (spec 071 STO-FR-18, D-W156).

use std::sync::Arc;

use crate::custody::trash::OsTrash;
use crate::library::Library;
use crate::{LibraryCleanupReport, LibraryCleanupRequest, LibraryCleanupReview, LibraryError};

impl Library {
    /// Review both clean-ups; moves and records nothing.
    ///
    /// # Errors
    /// Catalog errors.
    pub async fn library_cleanup_review(
        &self,
        _trash: Arc<dyn OsTrash>,
    ) -> Result<LibraryCleanupReview, LibraryError> {
        Err(LibraryError::InvalidInput("not implemented".into()))
    }

    /// Move the ticked items to the OS Trash.
    ///
    /// # Errors
    /// `Conflict` when the review moved; `InvalidInput` for an unoffered id.
    pub async fn library_cleanup(
        &self,
        _request: &LibraryCleanupRequest,
        _trash: Arc<dyn OsTrash>,
    ) -> Result<LibraryCleanupReport, LibraryError> {
        Err(LibraryError::InvalidInput("not implemented".into()))
    }
}
