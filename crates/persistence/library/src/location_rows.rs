// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Location row writes and reads: insert, availability marks, load and provisional state.

use platevault_model::{Availability, Location, NativePath, ScanObservation};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{
    count_read, issues, location_from_row, now, path_key, push_unique, scoped, to_json, to_text,
    LibraryError, LocationRegistration, OperationRow, Result, PENDING_IN_LOCATION,
};

pub async fn insert_location(
    conn: &mut SqliteConnection,
    id: Uuid,
    name: &str,
    input: &LocationRegistration,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO locations (id, name, path_key, role, identity, volume_filesystem, \
         volume_stable_id, volume_kind, decision_revision, availability, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 'available', ?9)",
    )
    .bind(id.to_string())
    .bind(name)
    .bind(path_key(&input.path))
    .bind(to_text(&input.role)?)
    .bind(to_json(&input.identity)?)
    .bind(input.identity.volume.filesystem.as_str())
    .bind(input.identity.volume.stable_id.as_deref())
    .bind(to_text(&input.volume_kind)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn set_location_unavailable(
    conn: &mut SqliteConnection,
    id: Uuid,
    availability: Availability,
    reason: &str,
) -> Result<()> {
    issues::end_availability_issue(conn, id, availability).await?;
    sqlx::query(
        "UPDATE locations SET availability = ?1, unavailable_reason = ?2, unavailable_at = ?3 \
         WHERE id = ?4",
    )
    .bind(to_text(&availability)?)
    .bind(reason)
    .bind(now()?)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn mark_location_observed(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    issues::end_availability_issue(conn, id, Availability::Available).await?;
    sqlx::query(
        "UPDATE locations SET availability = 'available', unavailable_reason = NULL, \
         unavailable_at = NULL, last_observed_at = ?1 WHERE id = ?2",
    )
    .bind(now()?)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn load_location(conn: &mut SqliteConnection, id: Uuid) -> Result<Location> {
    let row = sqlx::query("SELECT * FROM locations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("location {id}")))?;
    location_from_row(&row)
}

/// Provisional until the latest scan completed and every decided asset it covered
/// finished its rehash. Two indexed lookups; duplicate candidates are judged per
/// read request over the assets it reports.
pub async fn location_provisional(conn: &mut SqliteConnection, id: Uuid) -> Result<bool> {
    count_read("location_provisional");
    let state: Option<String> = sqlx::query_scalar(
        "SELECT state FROM scan_operations WHERE location_id = ?1 ORDER BY sequence DESC LIMIT 1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let pending: bool =
        sqlx::query_scalar(PENDING_IN_LOCATION).bind(id.to_string()).fetch_one(&mut *conn).await?;
    Ok(state.as_deref() != Some("completed") || pending)
}

/// The operation's incomplete scopes plus those the terminal observation adds.
pub fn recorded_incomplete(
    op: &OperationRow,
    observation: &ScanObservation,
) -> Result<Vec<NativePath>> {
    let mut incomplete = op.incomplete.clone();
    for scope in &observation.incomplete_scopes {
        scope
            .relative_path()
            .map_err(|error| scoped(error, scope.clone(), Some(op.location_id)))?;
        push_unique(&mut incomplete, scope.clone());
    }
    Ok(incomplete)
}
