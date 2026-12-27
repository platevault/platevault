// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The first-launch notice for a retired Results location (LIB-FR-32,
//! LIB-AC-48). The catalog open that retires the location also records one
//! notice row for it; the notice stays until the user dismisses it, and a
//! second open records nothing, because the location is no longer Active.

use std::collections::BTreeSet;

use platevault_model::{CalibrationRules, LibraryError};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use super::{
    calibration::load_masters, load_assets, now, parse_uuid, Catalog, Result, SqliteConnection,
};

/// One retired Results location whose notice is not dismissed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetiredResultsNotice {
    pub location_id: Uuid,
    pub name: String,
    /// Master candidates in the location that no adoption has taken in.
    pub masters_not_adopted: u64,
}

/// Record a notice for every Active `results` location about to be retired.
/// Run before the retiring update, in its transaction.
pub async fn record_notices(conn: &mut SqliteConnection, role: &str) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO retired_results_notices (location_id) \
         SELECT id FROM locations WHERE role = ?1 AND lifecycle = 'active'",
    )
    .bind(role)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

impl Catalog {
    /// The notices not yet dismissed, each with the count of master candidates
    /// in its location that were not adopted. A candidate is a live copy that
    /// `rules` classify as a master, in a current session, and that no
    /// adopted master took as its source (the same test the Import masters
    /// listing applies to an Active location).
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn retired_results_notices<R: CalibrationRules + ?Sized>(
        &self,
        rules: &R,
    ) -> Result<Vec<RetiredResultsNotice>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT n.location_id, l.name FROM retired_results_notices n \
             JOIN locations l ON l.id = n.location_id \
             WHERE n.dismissed_at IS NULL ORDER BY l.created_at, l.id",
        )
        .fetch_all(&mut *conn)
        .await?;
        let sources: BTreeSet<Uuid> = load_masters(&mut conn)
            .await?
            .iter()
            .filter_map(|master| master.provenance.source.asset_id)
            .collect();
        let mut notices = Vec::with_capacity(rows.len());
        for row in &rows {
            let location_id = parse_uuid(&row.try_get::<String, _>("location_id")?)?;
            let ids: Vec<String> = sqlx::query_scalar(
                "SELECT a.id FROM live_assets a JOIN sessions s ON s.id = a.session_id \
                 WHERE a.location_id = ?1 AND s.superseded_by IS NULL",
            )
            .bind(location_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
            let ids = ids.iter().map(|id| parse_uuid(id)).collect::<Result<BTreeSet<_>>>()?;
            let masters_not_adopted = load_assets(&mut conn, &ids)
                .await?
                .iter()
                .filter(|asset| !sources.contains(&asset.id))
                .filter(|asset| {
                    rules
                        .classify(&asset.effective, &asset.relative_path)
                        .is_some_and(|class| class.master.is_some())
                })
                .count() as u64;
            notices.push(RetiredResultsNotice {
                location_id,
                name: row.try_get("name")?,
                masters_not_adopted,
            });
        }
        Ok(notices)
    }

    /// Dismiss one location's notice; dismissing it again changes nothing.
    ///
    /// # Errors
    /// `NotFound` when the location has no notice.
    pub async fn dismiss_retired_results_notice(&self, location_id: Uuid) -> Result<()> {
        let at = now()?;
        let changed = write_txn!(self, |conn| {
            sqlx::query(
                "UPDATE retired_results_notices SET dismissed_at = coalesce(dismissed_at, ?2) \
                 WHERE location_id = ?1",
            )
            .bind(location_id.to_string())
            .bind(at)
            .execute(&mut *conn)
            .await?
            .rows_affected()
        });
        if changed == 0 {
            return Err(LibraryError::NotFound(format!("notice for location {location_id}")));
        }
        Ok(())
    }
}
