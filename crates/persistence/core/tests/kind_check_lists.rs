// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The frame and calibration kind CHECK lists in the 0001 baseline must equal
//! the Rust enums (CAL-FR-29: no dark-flat spelling anywhere).

use std::collections::BTreeSet;

use domain_core::lifecycle::session::CalibrationKind;
use metadata_core::FrameType;
use persistence_core::Database;

/// Exhaustive on purpose: a new variant fails to compile until listed here.
fn calibration_kinds() -> BTreeSet<String> {
    [CalibrationKind::Dark, CalibrationKind::Flat, CalibrationKind::Bias]
        .into_iter()
        .map(|k| match k {
            CalibrationKind::Dark => "dark",
            CalibrationKind::Flat => "flat",
            CalibrationKind::Bias => "bias",
        })
        .map(str::to_owned)
        .collect()
}

/// Exhaustive on purpose: a new variant fails to compile until listed here.
fn frame_types() -> BTreeSet<String> {
    [FrameType::Light, FrameType::Dark, FrameType::Bias, FrameType::Flat]
        .into_iter()
        .map(|t| match t {
            FrameType::Light | FrameType::Dark | FrameType::Bias | FrameType::Flat => {
                t.as_str().to_owned()
            }
        })
        .collect()
}

/// Values of `CHECK (<column> IN (...))` in the stored `CREATE TABLE` text.
async fn check_list(db: &Database, table: &str, column: &str) -> BTreeSet<String> {
    let sql: String = sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE name = ?")
        .bind(table)
        .fetch_one(db.pool())
        .await
        .unwrap_or_else(|e| panic!("table {table}: {e}"));
    let marker = format!("CHECK ({column} IN (");
    let start = sql.find(&marker).unwrap_or_else(|| panic!("{table}.{column}: no CHECK list"));
    let rest = &sql[start + marker.len()..];
    let list = &rest[..rest.find(')').expect("closing paren")];
    list.split(',').map(|v| v.trim().trim_matches('\'').to_owned()).collect()
}

#[tokio::test]
async fn kind_check_lists_match_rust_enums() {
    let db = Database::in_memory().await.expect("in-memory database");
    db.migrate().await.expect("baseline applies");

    let masters: BTreeSet<String> =
        calibration_kinds().into_iter().map(|k| format!("master_{k}")).collect();
    assert_eq!(check_list(&db, "calibration_master", "kind").await, masters);
    assert_eq!(check_list(&db, "calibration_session", "kind").await, calibration_kinds());

    for (table, column) in [
        ("inbox_classification_breakdown", "kind"),
        ("inbox_classification_evidence", "frame_type"),
        ("inbox_classification_evidence", "manual_override"),
        ("inbox_classifications", "frame_type"),
        ("inbox_items", "frame_type"),
    ] {
        assert_eq!(check_list(&db, table, column).await, frame_types(), "{table}.{column}");
    }
}
