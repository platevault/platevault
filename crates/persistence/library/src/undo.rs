// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The versioned store behind Undo (063 FR-029).
//!
//! An action that offers Undo is one write transaction that reads the entity's
//! values and version, writes the new values at version + 1 and returns an
//! [`Undo`]: the entity, the values it held before and the version it left.
//! [`Catalog::undo`] is one write transaction too: while the entity is still at
//! that version it writes every before value back and moves the version again;
//! otherwise it refuses as `Conflict` and writes nothing. A later write from
//! any window moves the version, so it always wins over an older Undo.
//!
//! The workflow settings carry their own revision. The entities without one
//! (a frame type's naming template, a rig's hidden FILTER values, a session's
//! review record) keep it in `entity_versions`, which every writer of the
//! entity moves through [`bump`].

use platevault_model::{LibraryError, NamingFrameType, Revision, WorkflowSettings};
use sqlx::sqlite::SqliteConnection;
use uuid::Uuid;

use super::{Catalog, Result};

/// A naming template, per frame type.
pub const NAMING: &str = "naming";
/// One rig's hidden FILTER values, as one set.
pub const RIG_FILTERS: &str = "rig-filters";
/// One session's review record.
pub const SESSION_REVIEW: &str = "session-review";

/// What an Undo writes back, read inside the action's own transaction.
#[derive(Clone, Debug, PartialEq)]
pub enum Preimage {
    /// The whole workflow settings document, decoded and as stored (`None`:
    /// no row yet); `archive` names the Default archive save, so the edit
    /// records under the action it reverses.
    Workflow { settings: Box<WorkflowSettings>, stored: Option<String>, archive: bool },
    /// A frame type's stored override (`None`: none, the default applies).
    Naming { frame_type: NamingFrameType, stored: Option<String> },
    /// Every hidden FILTER row of a rig: value and the time it was hidden.
    RigFilters { equipment_id: Uuid, rows: Vec<(String, String)> },
    /// A session's review record (`None`: none), at the grouping revision the
    /// action checked.
    SessionReview { session_id: Uuid, grouping_revision: Revision, finished_at: Option<String> },
}

/// An action's Undo: what it replaced and the version it left.
#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    pub preimage: Preimage,
    pub after: u64,
}

impl Undo {
    /// The entity the Undo restores, as `<kind>/<id>`.
    #[must_use]
    pub fn entity(&self) -> String {
        match &self.preimage {
            Preimage::Workflow { .. } => "workflow-settings".to_owned(),
            Preimage::Naming { frame_type, .. } => {
                format!("{NAMING}/{}", frame_type_key(*frame_type))
            }
            Preimage::RigFilters { equipment_id, .. } => format!("{RIG_FILTERS}/{equipment_id}"),
            Preimage::SessionReview { session_id, .. } => format!("{SESSION_REVIEW}/{session_id}"),
        }
    }
}

/// A frame type's key in `entity_versions`.
#[must_use]
pub fn frame_type_key(frame_type: NamingFrameType) -> &'static str {
    frame_type.as_str()
}

/// The entity's version in the caller's transaction; 0 when never written.
///
/// # Errors
/// `PersistenceFailure` for an unreadable catalog.
pub async fn version(conn: &mut SqliteConnection, kind: &str, id: &str) -> Result<u64> {
    let version: Option<i64> = sqlx::query_scalar(
        "SELECT version FROM entity_versions WHERE kind = ?1 AND entity_id = ?2",
    )
    .bind(kind)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(version.map_or(0, |v| u64::try_from(v).unwrap_or(0)))
}

/// Move the entity's version by one in the caller's transaction; the new version.
///
/// # Errors
/// `PersistenceFailure` for an unwritable catalog.
pub async fn bump(conn: &mut SqliteConnection, kind: &str, id: &str) -> Result<u64> {
    let version: i64 = sqlx::query_scalar(
        "INSERT INTO entity_versions (kind, entity_id, version) VALUES (?1, ?2, 1) \
         ON CONFLICT (kind, entity_id) DO UPDATE SET version = version + 1 RETURNING version",
    )
    .bind(kind)
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(u64::try_from(version).unwrap_or(0))
}

/// Refuse as `Conflict` unless the entity is still at `after`: something
/// changed it since the action, so the Undo writes nothing.
///
/// # Errors
/// `Conflict` naming `id` at the current version.
pub fn require(id: Uuid, current: u64, after: u64) -> Result<()> {
    if current == after {
        Ok(())
    } else {
        Err(LibraryError::Conflict { id, current, successors: Vec::new() })
    }
}

impl Catalog {
    /// Write an Undo's before values back, in one transaction, while the
    /// entity is still at the version its action left; returns the version
    /// the Undo leaves. Nothing is written when it refuses.
    ///
    /// # Errors
    /// `Conflict` when the entity changed since the action; as the entity's
    /// own save otherwise (a removed rig or session is `NotFound`).
    pub async fn undo(&self, undo: &Undo) -> Result<u64> {
        match &undo.preimage {
            Preimage::Workflow { settings, stored, archive } => {
                self.restore_workflow_settings(settings, stored.as_deref(), undo.after, *archive)
                    .await
            }
            Preimage::Naming { frame_type, stored } => {
                self.restore_naming(*frame_type, stored.as_deref(), undo.after).await
            }
            Preimage::RigFilters { equipment_id, rows } => {
                self.restore_rig_hidden_filters(*equipment_id, rows, undo.after).await
            }
            Preimage::SessionReview { session_id, grouping_revision, finished_at } => {
                self.restore_session_review(
                    *session_id,
                    *grouping_revision,
                    finished_at.as_deref(),
                    undo.after,
                )
                .await
            }
        }
    }
}
