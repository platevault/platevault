// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Undo of the library's reversible actions (063 FR-029).
//!
//! Each reversible action is one write that answers an [`UndoToken`]; the
//! values it replaced, read in that write's own transaction, stay here under
//! the token. [`Library::undo`] takes the entry out, so a token is good for one
//! Undo, and writes the values back in one transaction while the entity is
//! still at the version the action left ([`persistence_library::Catalog::undo`]
//! for catalog entities, the import's revision for an import). A token this
//! process did not issue, one already used, or one for an entity changed since
//! is refused as `Conflict` and changes nothing. The journal lives in memory:
//! after a restart every older token is refused the same way.

use std::sync::Mutex;

use persistence_library::Undo;
use uuid::Uuid;

use crate::library::Library;
use crate::{LibraryError, UndoStore, UndoToken};

/// Most entries kept; an older one is dropped, and its Undo is then refused.
const KEPT: usize = 256;

/// What an Undo writes back.
#[derive(Clone, Debug)]
pub enum Entry {
    Catalog(Undo),
    /// The preview as stored before the action (its raw `split_override`
    /// and item rows), and the import revision it left.
    ImportSplit {
        id: Uuid,
        before: persistence_library::ImportBefore,
        after: u64,
    },
}

/// The issued, unused Undo entries, oldest first.
#[derive(Debug, Default)]
pub struct Journal {
    entries: Mutex<Vec<(Uuid, Entry)>>,
}

impl Journal {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(Uuid, Entry)>> {
        self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn put(&self, id: Uuid, entry: Entry) {
        let mut entries = self.lock();
        entries.push((id, entry));
        if entries.len() > KEPT {
            entries.remove(0);
        }
    }

    fn take(&self, id: Uuid) -> Option<Entry> {
        let mut entries = self.lock();
        let at = entries.iter().position(|(held, _)| *held == id)?;
        Some(entries.remove(at).1)
    }
}

/// The refusal for a token that cannot restore anything.
fn stale(token: &UndoToken) -> LibraryError {
    LibraryError::Conflict { id: token.id, current: 0, successors: Vec::new() }
}

impl Library {
    /// Reopen Review (063 FR-029): as [`crate::frame_review::FrameReview::reopen_review`],
    /// answering the Undo that puts the removed record back.
    ///
    /// # Errors
    /// As `reopen_review`.
    pub async fn reopen_review_undoable(
        &self,
        session_id: Uuid,
        expected_grouping_revision: crate::Revision,
    ) -> Result<Option<UndoToken>, LibraryError> {
        let undo =
            self.frame_review().reopen_review(session_id, expected_grouping_revision).await?;
        Ok(self.issue(undo))
    }

    /// Save the workflow settings over `expected`, recording the edit, and
    /// answer the Undo holding the settings it replaced (063 FR-029).
    ///
    /// # Errors
    /// As [`Library::save_workflow_settings_recorded`].
    pub async fn save_workflow_settings_undoable(
        &self,
        expected: crate::Revision,
        settings: &crate::WorkflowSettings,
        attempt: &persistence_library::SettingsAttempt,
    ) -> Result<(Option<UndoToken>, Option<crate::ActivityOperation>), LibraryError> {
        let (_, row, undo) =
            self.catalog().save_workflow_settings_undoable(expected, settings, attempt).await?;
        crate::workflow_settings::install_keyword_matching(settings);
        Ok((self.issue(undo), row))
    }

    /// Make `location` the Default archive over `expected` and answer the
    /// Undo holding the settings it replaced (063 FR-029).
    ///
    /// # Errors
    /// As [`Library::set_default_archive`].
    pub async fn make_default_archive(
        &self,
        location: Uuid,
        expected: crate::Revision,
    ) -> Result<Option<UndoToken>, LibraryError> {
        let chosen = self.catalog().location(location).await?;
        if !chosen.is_archive_destination() {
            return Err(LibraryError::InvalidInput(format!(
                "location '{}' is not an active archive location",
                chosen.name
            )));
        }
        let undo = self.catalog().set_default_archive_undoable(Some(location), expected).await?;
        Ok(self.issue(undo))
    }

    /// Keep a catalog action's Undo and answer its token.
    pub(crate) fn issue(&self, undo: Option<Undo>) -> Option<UndoToken> {
        let undo = undo?;
        let (entity, after) = (undo.entity(), undo.after);
        Some(self.issue_entry(entity, after, Entry::Catalog(undo)))
    }

    pub(crate) fn issue_entry(&self, entity: String, after: u64, entry: Entry) -> UndoToken {
        let id = Uuid::new_v4();
        self.undo_journal().put(id, entry);
        UndoToken { id, store: UndoStore::Library, entity, after_version: after }
    }

    /// Undo the action that answered `token`: one transaction that writes back
    /// every value it replaced while the entity is still at the version it left.
    ///
    /// # Errors
    /// `Conflict` for a token that is unknown, used, for another store or
    /// version, or whose entity changed since; as the entity's own save
    /// otherwise. A `PersistenceFailure` keeps the token for another try.
    pub async fn undo(&self, token: &UndoToken) -> Result<(), LibraryError> {
        if token.store != UndoStore::Library {
            return Err(stale(token));
        }
        let entry = self.undo_journal().take(token.id).ok_or_else(|| stale(token))?;
        let after = match &entry {
            Entry::Catalog(undo) => undo.after,
            Entry::ImportSplit { after, .. } => *after,
        };
        if after != token.after_version {
            return Err(stale(token));
        }
        let result = match &entry {
            Entry::Catalog(undo) => self.catalog().undo(undo).await.map(|_| ()),
            Entry::ImportSplit { id, before, after } => {
                self.restore_import_split(*id, before, *after).await.map(|_| ())
            }
        };
        if matches!(result, Err(LibraryError::PersistenceFailure(_))) {
            // Nothing was written: the same Undo can run again.
            self.undo_journal().put(token.id, entry);
        } else if result.is_ok() {
            // An Undo of a workflow settings save writes the earlier keyword
            // rules back: install the document it restored.
            if let Entry::Catalog(Undo {
                preimage: persistence_library::Preimage::Workflow { settings, .. },
                ..
            }) = &entry
            {
                crate::workflow_settings::install_keyword_matching(settings);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(after: u64) -> Entry {
        Entry::ImportSplit {
            id: Uuid::nil(),
            before: persistence_library::ImportBefore::default(),
            after,
        }
    }

    #[test]
    fn a_token_is_taken_once_and_the_oldest_goes_past_the_cap() {
        let journal = Journal::default();
        let first = Uuid::new_v4();
        journal.put(first, entry(1));
        assert!(journal.take(first).is_some());
        assert!(journal.take(first).is_none(), "a used token is gone");
        let ids: Vec<Uuid> = (0..=KEPT).map(|_| Uuid::new_v4()).collect();
        for (i, id) in ids.iter().enumerate() {
            journal.put(*id, entry(i as u64));
        }
        assert!(journal.take(ids[0]).is_none(), "the oldest was dropped");
        assert!(journal.take(ids[KEPT]).is_some());
    }
}
