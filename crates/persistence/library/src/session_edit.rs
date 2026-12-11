// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A session's editable name and notes (LIB-FR-28, LIB-AC-38). An edit works
//! on a session whatever Project holds it, a Closed or Archived one included,
//! and refuses only a Trashed session. A name or note edit does not bump
//! `decision_revision`: it decides nothing a Project or an association
//! review rests on (owner's ruling, w2 conductor 2026-12-11). When a regroup
//! re-splits a session, its name and notes go to the successor holding its
//! first frame.

use std::collections::BTreeSet;

use platevault_model::{Asset, LibraryError, Revision, Session};
use sqlx::sqlite::SqliteConnection;
use sqlx::Connection;
use uuid::Uuid;

use super::{
    current_member_assets, lineage_successors, load_session_row, require_revision, Catalog,
    GroupContext, Result,
};

/// Longest name, in characters.
pub const MAX_NAME_CHARS: usize = 200;
/// Longest notes text, in characters.
pub const MAX_NOTES_CHARS: usize = 10_000;

/// Version 32 catalogs have no name or notes: both columns start unset, which
/// reads as the derived label and no notes.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be written.
pub async fn upgrade_from_32(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "ALTER TABLE sessions ADD COLUMN name TEXT CHECK (name IS NULL OR length(trim(name)) > 0)",
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query("ALTER TABLE sessions ADD COLUMN notes TEXT").execute(&mut *conn).await?;
    Ok(())
}

/// `value` trimmed, `None` when blank, refused past `max` characters.
fn clean(field: &str, value: Option<&str>, max: usize) -> Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > max {
        return Err(LibraryError::invalid_field(
            field,
            format!("{field} is longer than {max} characters"),
        ));
    }
    Ok(Some(value.to_owned()))
}

impl Catalog {
    /// Set a session's name and notes; a blank value clears it (the name then
    /// reads as the derived label).
    ///
    /// # Errors
    /// `Conflict` with the current revision for a stale `expected_revision`,
    /// naming the successors of a session a regroup superseded; `NotFound` for
    /// an unknown session; `InvalidInput` for a Trashed session or a name or
    /// notes text past its limit.
    pub async fn edit_session(
        &self,
        id: Uuid,
        expected_revision: Revision,
        name: Option<&str>,
        notes: Option<&str>,
    ) -> Result<Session> {
        let name = clean("name", name, MAX_NAME_CHARS)?;
        let notes = clean("notes", notes, MAX_NOTES_CHARS)?;
        let session = write_txn!(self, |conn| {
            let row = load_session_row(conn, id).await?;
            if let Some(lineage) = row.superseded_by {
                return Err(LibraryError::Conflict {
                    id,
                    current: row.session.grouping_revision,
                    successors: lineage_successors(conn, lineage).await?,
                });
            }
            require_revision(id, row.session.decision_revision, expected_revision)?;
            if current_member_assets(conn, id).await?.is_empty() {
                return Err(LibraryError::InvalidInput(format!(
                    "session {id} is Trashed and cannot be edited"
                )));
            }
            sqlx::query("UPDATE sessions SET name = ?1, notes = ?2 WHERE id = ?3")
                .bind(name.as_deref())
                .bind(notes.as_deref())
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            load_session_row(conn, id).await?.session
        });
        Ok(session)
    }
}

/// Capture order: earliest start first, an asset without one last, the lowest
/// asset id breaking a tie.
type FirstFrame<'a> = (bool, Option<&'a str>, Uuid);

fn first_frame_key(asset: &Asset) -> FirstFrame<'_> {
    let start = asset.effective.date_obs.as_deref();
    (start.is_none(), start, asset.id)
}

/// A new session's name and notes from the superseded sessions whose first
/// frame it holds. Of several, the one whose first frame is earliest and has
/// any text wins (LIB-FR-28).
pub async fn carry_text(
    conn: &mut SqliteConnection,
    id: Uuid,
    members: &BTreeSet<Uuid>,
    superseded: &BTreeSet<Uuid>,
    context: &GroupContext<'_>,
) -> Result<()> {
    let mut best: Option<(FirstFrame<'_>, &Option<String>, &Option<String>)> = None;
    for predecessor in superseded {
        let Some(prior) = context.prior.get(predecessor) else { continue };
        if prior.name.is_none() && prior.notes.is_none() {
            continue;
        }
        let first = context
            .assets
            .iter()
            .filter(|asset| prior.members.contains(&asset.id))
            .min_by(|a, b| first_frame_key(a).cmp(&first_frame_key(b)));
        let Some(first) = first.filter(|asset| members.contains(&asset.id)) else { continue };
        let key = first_frame_key(first);
        if best.as_ref().is_none_or(|(held, _, _)| key < *held) {
            best = Some((key, &prior.name, &prior.notes));
        }
    }
    if let Some((_, name, notes)) = best {
        sqlx::query("UPDATE sessions SET name = ?1, notes = ?2 WHERE id = ?3")
            .bind(name.as_deref())
            .bind(notes.as_deref())
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}
