// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! FILTER values a rig's Not now hid from Settings → Equipment (PLAN-EQ-FR-04,
//! PLAN-EQ-AC-04). Hiding or showing one writes only `rig_hidden_filters`.
//!
//! A rig's hidden values are one entity for Undo (063 FR-029): every write to
//! them moves the rig's `rig-filters` version, so an Undo of an older Not now
//! or Show is refused after any later hide or show, never applied over it.

use platevault_model::{LibraryError, RigHiddenFilter};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use crate::undo::{self, Preimage, Undo, RIG_FILTERS};
use crate::{load_equipment, now, parse_uuid, Catalog, Result};

impl Catalog {
    /// Every hidden FILTER value, by rig id then value.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn rig_hidden_filters(&self) -> Result<Vec<RigHiddenFilter>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT equipment_id, value FROM rig_hidden_filters ORDER BY equipment_id, value",
        )
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RigHiddenFilter {
                    equipment_id: parse_uuid(&row.try_get::<String, _>("equipment_id")?)?,
                    value: row.try_get("value")?,
                })
            })
            .collect()
    }

    /// Hide (Not now) or show a FILTER value on one rig. Repeating either is a
    /// no-op. The value is stored trimmed.
    ///
    /// # Errors
    /// `InvalidInput` for an empty value; `NotFound` for unknown equipment.
    pub async fn set_rig_filter_hidden(
        &self,
        equipment_id: Uuid,
        value: &str,
        hidden: bool,
    ) -> Result<()> {
        self.set_rig_filters_hidden(equipment_id, &[value.to_owned()], hidden).await?;
        Ok(())
    }

    /// Hide or show several FILTER values on one rig in one transaction, all
    /// or none. Returns the Undo (063 FR-029): every hidden row the rig had
    /// before, and the version the write left; `None` when nothing changed.
    ///
    /// # Errors
    /// `InvalidInput` for an empty value; `NotFound` for unknown equipment.
    pub async fn set_rig_filters_hidden(
        &self,
        equipment_id: Uuid,
        values: &[String],
        hidden: bool,
    ) -> Result<Option<Undo>> {
        let mut trimmed = Vec::with_capacity(values.len());
        for value in values {
            let value = value.trim().to_owned();
            if value.is_empty() {
                return Err(LibraryError::invalid_field("value", "the FILTER value is empty"));
            }
            trimmed.push(value);
        }
        let stamp = now()?;
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                load_equipment(conn, equipment_id).await?;
                let rows = hidden_rows(conn, equipment_id).await?;
                let mut changed = false;
                for value in &trimmed {
                    changed |= write_hidden(conn, equipment_id, value, hidden, &stamp).await?;
                }
                if changed {
                    let after = undo::bump(conn, RIG_FILTERS, &equipment_id.to_string()).await?;
                    Ok(Some(Undo { preimage: Preimage::RigFilters { equipment_id, rows }, after }))
                } else {
                    Ok(None)
                }
            }
        )
    }

    /// Undo (063 FR-029): put back exactly the hidden rows `rows` (value and
    /// hidden time), while the rig's version is still `after`, in one audited
    /// transaction; returns the version it leaves.
    ///
    /// # Errors
    /// `Conflict` when a hide or show since moved the version, with nothing
    /// written; `NotFound` for removed equipment.
    pub async fn restore_rig_hidden_filters(
        &self,
        equipment_id: Uuid,
        rows: &[(String, String)],
        after: u64,
    ) -> Result<u64> {
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                load_equipment(conn, equipment_id).await?;
                let id = equipment_id.to_string();
                let current = undo::version(conn, RIG_FILTERS, &id).await?;
                undo::require(equipment_id, current, after)?;
                replace_hidden_rows(conn, equipment_id, rows).await?;
                Ok(undo::bump(conn, RIG_FILTERS, &id).await?)
            }
        )
    }
}

/// The rig's hidden rows, value and hidden time, in the caller's transaction.
async fn hidden_rows(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
) -> Result<Vec<(String, String)>> {
    let rows = sqlx::query(
        "SELECT value, hidden_at FROM rig_hidden_filters WHERE equipment_id = ?1 ORDER BY value",
    )
    .bind(equipment_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter().map(|row| Ok((row.try_get("value")?, row.try_get("hidden_at")?))).collect()
}

/// Hide or show one value inside the caller's transaction; whether a row changed.
async fn write_hidden(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
    value: &str,
    hidden: bool,
    stamp: &str,
) -> Result<bool> {
    let query = if hidden {
        "INSERT INTO rig_hidden_filters (equipment_id, value, hidden_at) \
         VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM rig_hidden_filters WHERE equipment_id = ?1 AND value = ?2"
    };
    let done = sqlx::query(query)
        .bind(equipment_id.to_string())
        .bind(value)
        .bind(stamp)
        .execute(conn)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Make the rig's hidden rows exactly `rows`, inside the caller's transaction.
async fn replace_hidden_rows(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
    rows: &[(String, String)],
) -> Result<()> {
    let id = equipment_id.to_string();
    sqlx::query("DELETE FROM rig_hidden_filters WHERE equipment_id = ?1")
        .bind(&id)
        .execute(&mut *conn)
        .await?;
    for (value, hidden_at) in rows {
        sqlx::query(
            "INSERT INTO rig_hidden_filters (equipment_id, value, hidden_at) VALUES (?1, ?2, ?3)",
        )
        .bind(&id)
        .bind(value)
        .bind(hidden_at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}
