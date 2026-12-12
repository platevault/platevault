// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's workflow settings in the catalog (D-W114; 064 LIB-FR-04,
//! 065 PRJ-FR-17/31, 068 CAL-FR-15/20/21, J36 S8, 072 PLAN-FR-02): the
//! defaults at revision 0, a revision-checked save of non-defaults that reads
//! back whole, a stale save refused naming the settings, an invalid one
//! refused naming its field with nothing stored, per-band Moon-avoidance
//! curves kept per band, and a row saved before the low-space share existed
//! read with the default share.

use persistence_library::{Catalog, WORKFLOW_SETTINGS_ID};
use platevault_model::{
    Band, CalibrationSettings, DarkBiasRules, FieldPath, FlatRules, GroupKeywords, LibraryError,
    LibraryErrorCode, MoonAvoidanceCurve, Revision, StorageSettings, ViewMode, WorkflowSettings,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;

async fn catalog() -> (tempfile::TempDir, Catalog) {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    (dir, catalog)
}

fn changed() -> WorkflowSettings {
    let defaults = WorkflowSettings::default();
    WorkflowSettings {
        view_mode: ViewMode::Copies,
        flats: FlatRules { window_nights: 3, ..defaults.flats },
        dark_bias: DarkBiasRules { window_days: 180 },
        calibration: CalibrationSettings { keep_raw_frames: true, old_master_after_days: 30 },
        storage: StorageSettings { low_space_percent: 20, default_archive: None },
        ..defaults
    }
}

#[tokio::test]
async fn a_catalog_with_no_saved_settings_reads_the_defaults_at_revision_0() {
    let (_dir, catalog) = catalog().await;
    let (settings, revision) = catalog.workflow_settings().await.unwrap();
    assert_eq!(settings, WorkflowSettings::default());
    assert_eq!(revision, 0);
    assert!(!settings.calibration.keep_raw_frames, "J36 P1: raws are not kept by default");
    assert_eq!(settings.calibration.old_master_after_days, 90, "CAL-FR-15");
}

#[tokio::test]
async fn saved_settings_read_back_whole_at_the_next_revision() {
    let (dir, catalog) = catalog().await;
    let first = catalog.save_workflow_settings(0, &changed()).await.unwrap();
    assert_eq!(first, 1);
    assert_eq!(catalog.workflow_settings().await.unwrap(), (changed(), 1));

    let second = catalog.save_workflow_settings(first, &WorkflowSettings::default()).await;
    assert_eq!(second.unwrap(), 2, "saving the defaults again is a save");
    assert_eq!(catalog.workflow_settings().await.unwrap(), (WorkflowSettings::default(), 2));

    drop(catalog);
    let reopened = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    assert_eq!(reopened.workflow_settings().await.unwrap().1, 2, "durable across reopen");
}

#[tokio::test]
async fn a_stale_save_is_refused_naming_the_settings_at_their_revision() {
    let (_dir, catalog) = catalog().await;
    catalog.save_workflow_settings(0, &changed()).await.unwrap();
    for stale in [0, 2] {
        let refused = catalog.save_workflow_settings(stale, &WorkflowSettings::default()).await;
        match refused.unwrap_err() {
            LibraryError::Conflict { id, current, .. } => {
                assert_eq!((id, current), (WORKFLOW_SETTINGS_ID, 1), "expected {stale}");
            }
            other => panic!("expected a conflict, got {other:?}"),
        }
    }
    assert_eq!(catalog.workflow_settings().await.unwrap(), (changed(), 1), "nothing changed");
}

#[tokio::test]
async fn an_invalid_setting_is_refused_naming_its_field_and_nothing_is_stored() {
    let (_dir, catalog) = catalog().await;
    let mut zero_days = changed();
    zero_days.calibration.old_master_after_days = 0;
    let mut far = changed();
    far.moon_avoidance.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 200.0, width_days: 7.0 });
    let mut narrow = changed();
    narrow
        .moon_avoidance
        .set(Band::Sii, MoonAvoidanceCurve { distance_deg: 60.0, width_days: 0.0 });
    let mut inverted = changed();
    inverted.flats.fine_within_deg = 9.0;
    let mut turned = changed();
    turned.framing.split.max_rotation_deg = 180.0;
    let mut roomy = changed();
    roomy.storage.low_space_percent = 51;
    let mut never = changed();
    never.storage.low_space_percent = 0;
    for (invalid, field) in [
        (zero_days, "calibration.oldMasterAfterDays"),
        (far, "moonAvoidance.Ha.distanceDeg"),
        (narrow, "moonAvoidance.SII.widthDays"),
        (inverted, "flats.fineWithinDeg"),
        // The split limits are flattened into the framing margins on the wire.
        (turned, "framing.maxRotationDeg"),
        (roomy, "storage.lowSpacePercent"),
        (never, "storage.lowSpacePercent"),
    ] {
        let refused: LibraryError = catalog.save_workflow_settings(0, &invalid).await.unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::InvalidInput, "{refused:?}");
        assert_eq!(refused.field().map(FieldPath::as_str), Some(field), "{refused:?}");
        assert_eq!(refused.response(None, None).field.as_ref(), refused.field());
    }
    let revision: Revision = catalog.workflow_settings().await.unwrap().1;
    assert_eq!(revision, 0, "no refused save is recorded");
}

#[tokio::test]
async fn moon_avoidance_curves_are_saved_per_band() {
    let (_dir, catalog) = catalog().await;
    let mut settings = WorkflowSettings::default();
    let tight = MoonAvoidanceCurve { distance_deg: 25.0, width_days: 3.5 };
    let wide = MoonAvoidanceCurve { distance_deg: 150.0, width_days: 20.0 };
    settings.moon_avoidance.set(Band::Oiii, tight);
    settings.moon_avoidance.set(Band::L, wide);
    let revision = catalog.save_workflow_settings(0, &settings).await.unwrap();

    let (saved, at) = catalog.workflow_settings().await.unwrap();
    assert_eq!(at, revision);
    let curves = &saved.moon_avoidance;
    assert_eq!(curves.curve(Band::Oiii), tight);
    assert_eq!(curves.curve(Band::L), wide);
    let defaults = WorkflowSettings::default().moon_avoidance;
    for band in [Band::R, Band::G, Band::B, Band::Ha, Band::Sii] {
        assert_eq!(curves.curve(band), defaults.curve(band), "{band:?} keeps its default");
    }
}

#[tokio::test]
async fn a_row_saved_before_the_low_space_share_reads_the_default_share() {
    let (dir, catalog) = catalog().await;
    let revision = catalog.save_workflow_settings(0, &changed()).await.unwrap();
    let mut row = serde_json::to_value(changed()).unwrap();
    row.as_object_mut().unwrap().remove("storage").expect("the row names its share");
    let mut raw = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(dir.path().join("catalog.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE workflow_settings SET settings = ?1 WHERE id = 1")
        .bind(row.to_string())
        .execute(&mut raw)
        .await
        .unwrap();
    let expected = WorkflowSettings { storage: StorageSettings::default(), ..changed() };
    assert_eq!(catalog.workflow_settings().await.unwrap(), (expected, revision));
}

// The keywords as the desktop sends them: decoding takes any string, so the
// save, not the argument, refuses one WBPP would misread.
fn wire_keywords(group: &str, panel: &str) -> GroupKeywords {
    serde_json::from_value(serde_json::json!({ "group": group, "panel": panel })).unwrap()
}

#[tokio::test]
async fn a_keyword_wbpp_would_misread_is_refused_naming_its_field_and_wbpp() {
    let (_dir, catalog) = catalog().await;
    for (group, panel, field, read) in [
        ("GROUP", "NIGHT-SET", "keywords.panel", "NIGHT"),
        ("GROUP", "SET-GROUP", "keywords.panel", "GROUP"),
        ("MOSAIC-PANEL", "SET-MOSAIC-PANEL", "keywords.panel", "MOSAIC-PANEL"),
        ("SET-MOSAIC-PANEL", "MOSAIC-PANEL", "keywords.group", "MOSAIC-PANEL"),
        ("GROUP", "2PANEL", "keywords.panel", "letter"),
        ("GROUP", "group", "keywords.panel", "GROUP"),
        // STO-IMP-AC-12: an underscore reaches the save and is named there.
        ("GROUP", "MOSAIC_PANEL", "keywords.panel", "MOSAIC_PANEL"),
        ("MOSAIC_PANEL", "PANEL", "keywords.group", "MOSAIC_PANEL"),
    ] {
        let settings = WorkflowSettings { keywords: wire_keywords(group, panel), ..changed() };
        let refused = catalog.save_workflow_settings(0, &settings).await.unwrap_err();
        assert_eq!(refused.code(), LibraryErrorCode::InvalidInput, "{refused:?}");
        assert_eq!(refused.field().map(FieldPath::as_str), Some(field), "{group}/{panel}");
        let message = refused.to_string();
        assert!(message.contains(read) && message.contains("WBPP"), "{message}");
    }
    assert_eq!(catalog.workflow_settings().await.unwrap().1, 0, "nothing is recorded");
    let settings =
        WorkflowSettings { keywords: wire_keywords("GROUP", "MOSAIC-PANEL"), ..changed() };
    catalog.save_workflow_settings(0, &settings).await.unwrap();
}

#[tokio::test]
async fn a_recorded_keyword_that_could_leave_its_folder_is_not_read() {
    let (dir, catalog) = catalog().await;
    catalog.save_workflow_settings(0, &changed()).await.unwrap();
    let mut row = serde_json::to_value(changed()).unwrap();
    row["keywords"] = serde_json::json!({ "group": "GROUP", "panel": "../x" });
    let mut raw = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(dir.path().join("catalog.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE workflow_settings SET settings = ?1 WHERE id = 1")
        .bind(row.to_string())
        .execute(&mut raw)
        .await
        .unwrap();
    let refused = catalog.workflow_settings().await.unwrap_err();
    assert!(matches!(refused, LibraryError::PersistenceFailure(_)), "{refused:?}");
}

#[tokio::test]
async fn a_row_saved_under_the_older_keyword_rule_reads_and_can_be_corrected() {
    let (dir, catalog) = catalog().await;
    let revision = catalog.save_workflow_settings(0, &changed()).await.unwrap();
    let mut row = serde_json::to_value(changed()).unwrap();
    row["keywords"] = serde_json::json!({ "group": "GROUP", "panel": "2PANEL" });
    let mut raw = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(dir.path().join("catalog.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE workflow_settings SET settings = ?1 WHERE id = 1")
        .bind(row.to_string())
        .execute(&mut raw)
        .await
        .unwrap();
    let (old, at) = catalog.workflow_settings().await.unwrap();
    assert_eq!((old.keywords.panel().as_str(), at), ("2PANEL", revision));
    // A save that keeps the recorded keywords is not refused for them.
    let kept = WorkflowSettings { view_mode: ViewMode::Symlinks, ..old.clone() };
    let at = catalog.save_workflow_settings(at, &kept).await.unwrap();
    let corrected = WorkflowSettings { keywords: wire_keywords("GROUP", "PANEL2"), ..old };
    let at = catalog.save_workflow_settings(at, &corrected).await.unwrap();
    assert_eq!(catalog.workflow_settings().await.unwrap(), (corrected, at));
}
