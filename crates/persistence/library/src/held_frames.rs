// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Project's held copies and whether each still resolves to a live frame
//! (J28 S13, astro_plan-d3t9w). Read-only; replaces reading the word
//! "unresolved" out of the retire statement's prose.

use std::collections::BTreeSet;

use platevault_model::{Availability, HeldFrame, HeldFrameState, ProjectDesired};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::project_inputs::read_desired;
use super::{parse_uuid, read_availability, Catalog, Result};

impl Catalog {
    /// Project `id`'s intent and every copy it holds, read in one snapshot, so
    /// the held copies are exactly the copies `desired.captures` names.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record, including a stored availability or lifecycle no state names.
    pub async fn project_desired_and_held_frames(
        &self,
        id: Uuid,
    ) -> Result<(ProjectDesired, Vec<HeldFrame>)> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let desired = read_desired(&mut snapshot, id).await?;
        #[cfg(feature = "test-counters")]
        pause::between_reads(id).await;
        let held = read_held_frames(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok((desired, held))
    }
}

/// Test hook: hold one Project's `project_desired_and_held_frames` between its
/// two reads, so a test can commit a write inside that window.
#[cfg(feature = "test-counters")]
mod pause {
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    type Pause = (Uuid, oneshot::Sender<()>, oneshot::Receiver<()>);
    static PAUSE: Mutex<Option<Pause>> = Mutex::new(None);

    pub(super) fn arm(project: Uuid) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, reached_rx) = oneshot::channel();
        let (resume, resume_rx) = oneshot::channel();
        *PAUSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((project, reached, resume_rx));
        (reached_rx, resume)
    }

    pub(super) async fn between_reads(project: Uuid) {
        let armed = {
            let mut slot = PAUSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match slot.take() {
                Some((id, reached, resume)) if id == project => Some((reached, resume)),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        if let Some((reached, resume)) = armed {
            let _ = reached.send(());
            let _ = resume.await;
        }
    }
}

#[cfg(feature = "test-counters")]
impl Catalog {
    /// Arm the pause for Project `id`'s next desired-and-held read. The first
    /// receiver fires once its first read is done; the read resumes when the
    /// sender is used or dropped.
    #[must_use]
    pub fn pause_held_frames_read_for_test(
        id: Uuid,
    ) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Sender<()>) {
        pause::arm(id)
    }
}

/// The Trashed copies Project `id` holds that its page hides (PRJ-AC-17,
/// PRJ-FR-16): every one while the Project is open. A Closed or Archived
/// Project lists them marked, so none are hidden. The one place that says
/// which held copies the Project's frame list and counts leave out.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
pub async fn hidden_trashed_copies(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<BTreeSet<Uuid>> {
    sqlx::query_scalar::<_, String>(
        "SELECT c.asset_id FROM project_capture_copies c JOIN assets a ON a.id = c.asset_id \
         JOIN projects p ON p.id = c.project_id \
         WHERE c.project_id = ?1 AND p.lifecycle = 'open' AND a.availability = 'trashed'",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|asset| parse_uuid(asset))
    .collect()
}

/// Every copy Project `id` holds in the caller's snapshot, in capture then
/// asset order. A copy that reads Retired is `Unresolved` and one that reads
/// Trashed is `Trashed` (LIB-FR-18); any other
/// availability (offline, missing and so on) is a live copy that is only
/// unreachable. An open Project lists no Trashed copy
/// ([`hidden_trashed_copies`]).
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read or holds a stored
/// state no availability or lifecycle names.
pub async fn read_held_frames(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<HeldFrame>> {
    let rows = sqlx::query(
        "SELECT c.capture_key, c.asset_id, a.availability, \
         l.availability AS location_availability, l.lifecycle AS location_lifecycle \
         FROM project_capture_copies c JOIN assets a ON a.id = c.asset_id \
         JOIN locations l ON l.id = a.location_id \
         WHERE c.project_id = ?1 ORDER BY c.capture_key, c.asset_id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let hidden = hidden_trashed_copies(conn, id).await?;
    let mut frames = Vec::with_capacity(rows.len());
    for row in &rows {
        let asset_id = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
        // The typed read every asset read uses: corrupt values are refused.
        let state = match read_availability(row)? {
            Availability::Retired => HeldFrameState::Unresolved,
            Availability::Trashed => HeldFrameState::Trashed,
            _ => HeldFrameState::Resolved,
        };
        if hidden.contains(&asset_id) {
            continue;
        }
        frames.push(HeldFrame {
            capture_key: parse_uuid(&row.try_get::<String, _>("capture_key")?)?,
            asset_id,
            state,
        });
    }
    Ok(frames)
}
