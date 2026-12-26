// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The one audited save path for durable Settings (astro_plan-h6o6f, FR-130..132).
//!
//! A save of a durable setting runs under `audited_txn!` / `audited_write!`
//! with one of the [`Audit`] names below and the snapshot function of the
//! settings it can change. The macro reads the snapshot before and after the
//! save inside the save's own writer transaction and, when they differ, writes
//! one `settings_edit` row before the commit: a save that fails writes no row,
//! a save that changes nothing writes none, and a row that cannot be written
//! stops the save. Which tables are durable settings is pinned by
//! [`SETTINGS_TABLES`]; `tests/settings_audit.rs` fails when a table is added
//! without being classified, or a write to one is made outside an audited save.

use platevault_model::ActivityOperation;
use serde_json::{json, Map, Value};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Column, Row, TypeInfo, ValueRef};

use super::lookup_provider::read_lookup_settings;
use super::planning::{load_lead_time, load_settings};
use super::settings_activity::{insert_settings_edit, Audit, SETTINGS_SUBJECT};
use super::workflow_settings::read_workflow_settings;
use super::Result;
use platevault_model::{ActivityChange, ActivitySubject};

/// Locations: register, rename, reselect, remap and retire (a retirement
/// also clears the Default archive, so it is part of this snapshot).
pub const LOCATIONS: Audit = Audit { action: "library_location_save", label: "Locations" };
/// The Default archive picked in Settings → Locations.
pub const ARCHIVE_DEFAULT: Audit =
    Audit { action: "archive_default_set", label: "Default archive" };
/// Equipment: cameras, telescopes, reducers, filters, rigs, their versions
/// and filter lists.
pub const EQUIPMENT: Audit = Audit { action: "library_equipment_save", label: "Equipment" };
/// Observing sites and the default site.
pub const SITES: Audit = Audit { action: "planning_site_save", label: "Observing sites" };
/// Library plan criteria, which Home reads as its criteria.
pub const PLAN_CRITERIA: Audit = Audit { action: "planning_criteria_save", label: "Plan criteria" };
/// Application profiles.
pub const PROFILES: Audit = Audit { action: "prepare_profile_save", label: "Application profiles" };
/// Goal templates.
pub const GOAL_TEMPLATES: Audit = Audit { action: "goal_template_save", label: "Goal templates" };

/// The workflow settings document.
pub const WORKFLOW: Audit = Audit { action: "workflow_settings_save", label: "Workflow settings" };
/// The naming templates.
pub const NAMING: Audit = Audit { action: "naming_save", label: "Naming templates" };
/// The default reminder lead time.
pub const REMINDER_LEAD_TIME: Audit =
    Audit { action: "planning_save_reminder_lead_time", label: "Reminder lead time" };
/// The Target lookup provider.
pub const LOOKUP_PROVIDER: Audit =
    Audit { action: "lookup_provider_save", label: "Target lookup provider" };

/// Tables that hold durable Settings: every write to one runs in an audited
/// save. `tests/settings_audit.rs` pins the list against the schema.
pub const SETTINGS_TABLES: &[&str] = &[
    "workflow_settings",
    "naming_templates",
    "reminder_lead_time",
    "lookup_provider",
    "library_plan_criteria",
    "library_moon_settings",
    "locations",
    "equipment",
    "cameras",
    "telescopes",
    "reducers",
    "filters",
    "rig_versions",
    "rig_filter_lists",
    "rig_filters",
    "rig_hidden_filters",
    "builtin_filter_aliases",
    "observing_sites",
    "planning_settings",
    "profiles",
    "goal_templates",
];

// Columns that move with every save or with the catalog's own bookkeeping, so
// a save that changes no setting leaves the snapshot as it was.
const VOLATILE: &[&str] = &[
    "revision",
    "decision_revision",
    "updated_at",
    "created_at",
    "hidden_at",
    "last_observed_at",
    "availability",
    "unavailable_reason",
    "unavailable_at",
    "rehash_started_at",
];

/// The settings `sql` selects, as a JSON array of row objects, without the
/// volatile columns.
async fn rows_json(conn: &mut SqliteConnection, sql: &'static str) -> Result<Value> {
    let rows = sqlx::query(sql).fetch_all(&mut *conn).await?;
    rows.iter().map(row_json).collect::<Result<Vec<_>>>().map(Value::Array)
}

fn row_json(row: &SqliteRow) -> Result<Value> {
    let mut object = Map::new();
    for (index, column) in row.columns().iter().enumerate() {
        if VOLATILE.contains(&column.name()) {
            continue;
        }
        let raw = row.try_get_raw(index)?;
        let value = if raw.is_null() {
            Value::Null
        } else {
            match raw.type_info().name() {
                "INTEGER" | "BOOLEAN" => json!(row.try_get::<i64, _>(index)?),
                "REAL" => json!(row.try_get::<f64, _>(index)?),
                "BLOB" => Value::String(hex::encode(row.try_get::<Vec<u8>, _>(index)?)),
                _ => Value::String(row.try_get::<String, _>(index)?),
            }
        };
        object.insert(column.name().to_owned(), value);
    }
    Ok(Value::Object(object))
}

/// Write the settings edit for a save whose settings were `before` and are
/// `after`, in the save's transaction; `None` when they are the same.
///
/// # Errors
/// `PersistenceFailure` when the row cannot be written.
pub async fn record_audited(
    conn: &mut SqliteConnection,
    audit: &Audit,
    before: Value,
    after: Value,
) -> Result<Option<ActivityOperation>> {
    if before == after {
        return Ok(None);
    }
    let subject =
        ActivitySubject { kind: SETTINGS_SUBJECT.into(), id: None, label: audit.label.into() };
    let change = ActivityChange { before: before.to_string(), after: after.to_string() };
    insert_settings_edit(conn, audit.action, subject, change).await.map(Some)
}

/// The locations a save can change, with the Default archive a retirement clears.
pub async fn locations_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    let locations = rows_json(
        conn,
        "SELECT id, name, path_key, role, identity, volume_filesystem, volume_stable_id, \
         volume_kind, lifecycle FROM locations ORDER BY id",
    )
    .await?;
    let (settings, _) = read_workflow_settings(conn).await?;
    Ok(json!({ "locations": locations, "defaultArchive": settings.storage.default_archive }))
}

/// The Default archive alone.
pub async fn archive_default_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    let (settings, _) = read_workflow_settings(conn).await?;
    Ok(json!({ "defaultArchive": settings.storage.default_archive }))
}

/// Every equipment record, rig version and rig filter list.
pub async fn equipment_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    let mut tables = Map::new();
    for (key, sql) in [
        ("equipment", "SELECT * FROM equipment ORDER BY id"),
        ("cameras", "SELECT * FROM cameras ORDER BY id"),
        ("telescopes", "SELECT * FROM telescopes ORDER BY id"),
        ("reducers", "SELECT * FROM reducers ORDER BY id"),
        ("filters", "SELECT * FROM filters ORDER BY id"),
        ("rigVersions", "SELECT * FROM rig_versions ORDER BY id"),
        ("rigFilters", "SELECT * FROM rig_filters ORDER BY equipment_id, position, filter_id"),
        ("rigFilterLists", "SELECT * FROM rig_filter_lists ORDER BY equipment_id"),
        ("hiddenFilters", "SELECT * FROM rig_hidden_filters ORDER BY equipment_id, value"),
        ("builtinFilterAliases", "SELECT * FROM builtin_filter_aliases ORDER BY alias_key"),
    ] {
        tables.insert(key.into(), rows_json(conn, sql).await?);
    }
    Ok(Value::Object(tables))
}

/// The observing sites and the default site. The default is the effective
/// one, so clearing an unset default is no change.
pub async fn sites_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    let default = load_settings(conn).await?.default_site_id;
    Ok(json!({
        "sites": rows_json(conn, "SELECT * FROM observing_sites ORDER BY id").await?,
        "default": default.map(|site| site.to_string()),
    }))
}

/// The library plan criteria row and the library Moon settings row (FR-044b
/// keeps both in the planning criteria).
pub async fn plan_criteria_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    Ok(json!({
        "criteria": rows_json(conn, "SELECT * FROM library_plan_criteria").await?,
        "moon": rows_json(conn, "SELECT * FROM library_moon_settings").await?,
    }))
}

/// The application profiles.
pub async fn profiles_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    rows_json(conn, "SELECT * FROM profiles ORDER BY id").await
}

/// The goal templates.
pub async fn goal_templates_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    rows_json(conn, "SELECT * FROM goal_templates ORDER BY id").await
}

/// The workflow settings document.
pub async fn workflow_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    let (settings, _) = read_workflow_settings(conn).await?;
    serde_json::to_value(settings).map_err(|error| {
        platevault_model::LibraryError::PersistenceFailure(format!(
            "encode workflow settings: {error}"
        ))
    })
}

/// The naming overrides.
pub async fn naming_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    rows_json(conn, "SELECT * FROM naming_templates ORDER BY frame_type").await
}

/// The default reminder lead time as the reader returns it (no row reads the
/// default), without its revision.
pub async fn reminder_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    Ok(json!({ "leadMinutes": load_lead_time(conn).await?.lead_minutes }))
}

/// The Target lookup provider settings as the reader returns them (no row
/// reads the default), without their revision.
pub async fn lookup_snapshot(conn: &mut SqliteConnection) -> Result<Value> {
    let (settings, _) = read_lookup_settings(conn).await?;
    serde_json::to_value(settings).map_err(|error| {
        platevault_model::LibraryError::PersistenceFailure(format!(
            "encode lookup settings: {error}"
        ))
    })
}
