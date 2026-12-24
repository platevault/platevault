// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// `value` as the column to store over `stored`: the one pass-through writer
/// ([`crate::patch_stored`]), so every key the write leaves alone, a newer
/// build's included, keeps its stored bytes.
pub(super) fn patched<T: Serialize + ?Sized>(stored: &str, value: &T) -> Result<String> {
    crate::patch_stored(Some(stored), value, &[])
}

/// `value` as a nullable column over `stored`: `None` clears it.
pub(super) fn patched_opt<T: Serialize>(
    stored: Option<&str>,
    value: Option<&T>,
) -> Result<Option<String>> {
    value.map(|value| crate::patch_stored(stored, value, &[])).transpose()
}

/// One SQLite value as stored, for a raw before-image.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Raw {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// A preview's rows as stored, column names with each row's values: what an
/// Undo writes back exactly (063 FR-029), columns a newer build added included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawRows {
    pub(super) columns: Vec<String>,
    pub(super) rows: Vec<Vec<Raw>>,
}

impl RawRows {
    pub(super) async fn read(conn: &mut SqliteConnection, id: Uuid) -> Result<Self> {
        let rows = sqlx::query("SELECT * FROM import_items WHERE op_id = ?1 ORDER BY seq")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?;
        let mut raw = Self::default();
        if let Some(first) = rows.first() {
            raw.columns = first.columns().iter().map(|column| column.name().to_owned()).collect();
        }
        for row in &rows {
            let mut values = Vec::with_capacity(raw.columns.len());
            for index in 0..raw.columns.len() {
                let value = row.try_get_raw(index)?;
                values.push(if value.is_null() {
                    Raw::Null
                } else {
                    match value.type_info().name() {
                        "INTEGER" => Raw::Integer(row.try_get(index)?),
                        "REAL" => Raw::Real(row.try_get(index)?),
                        "BLOB" => Raw::Blob(row.try_get(index)?),
                        _ => Raw::Text(row.try_get(index)?),
                    }
                });
            }
            raw.rows.push(values);
        }
        Ok(raw)
    }

    pub(super) async fn write(&self, conn: &mut SqliteConnection) -> Result<()> {
        let names = self.columns.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>();
        let slots = (1..=names.len()).map(|at| format!("?{at}")).collect::<Vec<_>>();
        let sql = format!(
            "INSERT INTO import_items ({}) VALUES ({})",
            names.join(", "),
            slots.join(", ")
        );
        for row in &self.rows {
            // The names are the table's own, as SQLite reported them.
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
            for value in row {
                query = match value {
                    Raw::Null => query.bind(None::<String>),
                    Raw::Integer(value) => query.bind(*value),
                    Raw::Real(value) => query.bind(*value),
                    Raw::Text(value) => query.bind(value.clone()),
                    Raw::Blob(value) => query.bind(value.clone()),
                };
            }
            query.execute(&mut *conn).await?;
        }
        Ok(())
    }
}

/// A preview as stored before a [`Catalog::revise_import`]: the raw
/// `split_override` column and item rows an Undo puts back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportBefore {
    pub split_override: Option<String>,
    pub items: RawRows,
}

/// The item fields kept in the `detail` column.
// shortcut: the detail is a flat record of independent item flags; group
// them when one more lands.
#[allow(clippy::struct_excessive_bools)]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredDetail {
    pub(super) relative_path: NativePath,
    pub(super) size_bytes: u64,
    pub(super) image_type: Option<String>,
    pub(super) excluded: bool,
    #[serde(default)]
    pub(super) framing_label: Option<String>,
    #[serde(default)]
    pub(super) target_choice: Option<ImportTargetChoice>,
    #[serde(default)]
    pub(super) target_id: Option<Uuid>,
    #[serde(default)]
    pub(super) camera_choice: Option<Uuid>,
    #[serde(default)]
    pub(super) camera: Option<ImportCameraQuestion>,
    pub(super) role: Option<LocationRole>,
    pub(super) fallbacks: Vec<NamingFallback>,
    #[serde(default)]
    pub(super) omitted: Vec<String>,
    pub(super) rig: Option<ImportRig>,
    pub(super) unknown_filter: Option<UnknownFilter>,
    pub(super) duplicate: Option<ImportDuplicate>,
    pub(super) block: Option<ImportBlock>,
    pub(super) landed: bool,
    pub(super) indexed: bool,
    pub(super) observation: Option<SettleObservation>,
    pub(super) evidence: Option<EntryEvidence>,
    pub(super) metadata: Option<CaptureMetadata>,
    pub(super) written: Option<FileIdentity>,
    #[serde(default)]
    pub(super) indexed_asset: Option<Uuid>,
    #[serde(default)]
    pub(super) read_epoch: Option<u64>,
    #[serde(default)]
    pub(super) change_ns: Option<i64>,
    #[serde(default)]
    pub(super) added_root: Option<ImportRoot>,
    #[serde(default)]
    pub(super) decisions: Vec<ImportDecision>,
    #[serde(default)]
    pub(super) shown: Option<DecisionBinding>,
    #[serde(default)]
    pub(super) frozen: Vec<FrozenSession>,
    #[serde(default)]
    pub(super) unapplied: Vec<ImportDecisionKind>,
    #[serde(default)]
    pub(super) decided: bool,
}
