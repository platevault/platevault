// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Project's held copies and whether each still resolves to a live frame
//! (J28 S13, astro_plan-d3t9w). Read-only; replaces reading the word
//! "unresolved" out of the retire statement's prose.

use platevault_model::{HeldFrame, HeldFrameState};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{parse_uuid, Catalog, Result};

impl Catalog {
    /// Every copy Project `id` holds, in capture then asset order. A copy of a
    /// Retired or Trashed frame reads `Unresolved`; any other availability
    /// (offline, missing and so on) is a live copy that is only unreachable.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn project_held_frames(&self, id: Uuid) -> Result<Vec<HeldFrame>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let rows = sqlx::query(
            "SELECT c.capture_key, c.asset_id, a.availability, l.lifecycle \
             FROM project_capture_copies c JOIN assets a ON a.id = c.asset_id \
             JOIN locations l ON l.id = a.location_id \
             WHERE c.project_id = ?1 ORDER BY c.capture_key, c.asset_id",
        )
        .bind(id.to_string())
        .fetch_all(&mut *snapshot)
        .await?;
        snapshot.rollback().await?;
        rows.iter()
            .map(|row| {
                // Same rule as `read_availability`: a retired location's copies read
                // Retired and a Trashed copy reads Trashed.
                let availability: String = row.try_get("availability")?;
                let lifecycle: String = row.try_get("lifecycle")?;
                let state = if availability == "trashed" || lifecycle == "retired" {
                    HeldFrameState::Unresolved
                } else {
                    HeldFrameState::Resolved
                };
                Ok(HeldFrame {
                    capture_key: parse_uuid(&row.try_get::<String, _>("capture_key")?)?,
                    asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                    state,
                })
            })
            .collect()
    }
}
