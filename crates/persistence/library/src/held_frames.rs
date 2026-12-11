// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Project's held copies and whether each still resolves to a live frame
//! (J28 S13, astro_plan-d3t9w). Read-only; replaces reading the word
//! "unresolved" out of the retire statement's prose.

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
        let held = read_held_frames(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok((desired, held))
    }
}

/// Every copy Project `id` holds in the caller's snapshot, in capture then
/// asset order. A copy that reads Retired or Trashed is `Unresolved`; any other
/// availability (offline, missing and so on) is a live copy that is only
/// unreachable.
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
    rows.iter()
        .map(|row| {
            // The typed read every asset read uses: corrupt values are refused.
            let state = match read_availability(row)? {
                Availability::Retired | Availability::Trashed => HeldFrameState::Unresolved,
                _ => HeldFrameState::Resolved,
            };
            Ok(HeldFrame {
                capture_key: parse_uuid(&row.try_get::<String, _>("capture_key")?)?,
                asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                state,
            })
        })
        .collect()
}
