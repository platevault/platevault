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
                let query = if hidden {
                    "INSERT INTO rig_hidden_filters (equipment_id, value, hidden_at) \
                 VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING"
                } else {
                    "DELETE FROM rig_hidden_filters WHERE equipment_id = ?1 AND value = ?2"
                };
                sqlx::query(query)
                    .bind(equipment_id.to_string())
                    .bind(&value)
                    .bind(&stamp)
                    .execute(&mut *conn)
                    .await?;
            }
        );
        Ok(())
    }
}
