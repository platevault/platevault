// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! FILTER values a rig's Not now hid from Settings → Equipment (PLAN-EQ-FR-04,
//! PLAN-EQ-AC-04). Hiding or showing one writes only `rig_hidden_filters`.

use platevault_model::{LibraryError, RigHiddenFilter};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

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
    /// no-op. The value is stored trimmed. Returns whether the write changed
    /// anything, so a caller that offers Undo offers it only for its own change.
    ///
    /// # Errors
    /// `InvalidInput` for an empty value; `NotFound` for unknown equipment.
    pub async fn set_rig_filter_hidden(
        &self,
        equipment_id: Uuid,
        value: &str,
        hidden: bool,
    ) -> Result<bool> {
        let value = value.trim().to_owned();
        if value.is_empty() {
            return Err(LibraryError::invalid_field("value", "the FILTER value is empty"));
        }
        let stamp = now()?;
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                load_equipment(conn, equipment_id).await?;
                let done = write_hidden(conn, equipment_id, &value, hidden, &stamp).await?;
                Ok(done)
            }
        )
    }

    /// Hide or show several FILTER values on one rig in one transaction.
    /// Returns the values (trimmed) that changed. With `strict`, a value that
    /// would not change refuses the whole batch as `Conflict` and nothing is
    /// written: an Undo restores only the state its action left.
    ///
    /// # Errors
    /// `InvalidInput` for an empty value; `NotFound` for unknown equipment;
    /// `Conflict` for a strict batch holding a value already in the target state.
    pub async fn set_rig_filters_hidden(
        &self,
        equipment_id: Uuid,
        values: &[String],
        hidden: bool,
        strict: bool,
    ) -> Result<Vec<String>> {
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
                let mut changed = Vec::new();
                for value in trimmed {
                    if write_hidden(conn, equipment_id, &value, hidden, &stamp).await? {
                        changed.push(value);
                    } else if strict {
                        return Err(LibraryError::Conflict {
                            id: equipment_id,
                            current: 0,
                            successors: Vec::new(),
                        });
                    }
                }
                Ok(changed)
            }
        )
    }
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
