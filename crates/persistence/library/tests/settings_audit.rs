// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Every durable settings save is audited (astro_plan-h6o6f, FR-130..132):
//! each save command writes exactly one `settings_edit` row in its own
//! transaction, a save that fails or changes nothing writes none, and a new
//! settings write that skips the audit fails here.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use persistence_library::{Catalog, LocationReferences, SETTINGS_TABLES};
use platevault_model::{
    AssociationState, Band, Camera, CapabilityEvidence, Darkness, Equipment, FilterRecord,
    GoalSpec, GoalTemplateInput, LookupSettings, MoonCriterion, NamingFrameType, OpticsSignature,
    PlanCriteria, PlanCriteriaValues, ProfileInput, ProfileKind, Provenance, Reducer, RigFilter,
    RigVersion, RotatorPresence, SiteInput, Telescope, WorkflowSettings,
};
use support::Fixture;
use time::macros::date;
use uuid::Uuid;

async fn count(db: &Path) -> i64 {
    let mut conn = calibration_support::raw(db).await;
    sqlx::query_scalar("SELECT count(*) FROM activity_records WHERE kind = 'settings_edit'")
        .fetch_one(&mut conn)
        .await
        .unwrap()
}

async fn last_action(db: &Path) -> String {
    let mut conn = calibration_support::raw(db).await;
    sqlx::query_scalar(
        "SELECT action FROM activity_records WHERE kind = 'settings_edit' \
         ORDER BY sequence DESC LIMIT 1",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap()
}

fn site(name: &str) -> SiteInput {
    SiteInput {
        name: name.into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    }
}

fn profile(name: &str) -> ProfileInput {
    ProfileInput {
        name: name.into(),
        kind: ProfileKind::Siril,
        executable: None,
        args: vec!["{view}".into()],
        capability_evidence: CapabilityEvidence::default(),
    }
}

fn template(name: &str, id: Option<Uuid>) -> GoalTemplateInput {
    GoalTemplateInput {
        id,
        name: name.into(),
        goals: vec![GoalSpec::Integration {
            channel: Some("Ha".into()),
            goal_seconds: 18_000,
            quality_bars: Vec::new(),
        }],
        deadline: None,
    }
}

/// Run `$call`, which must succeed, and require that it wrote exactly one
/// settings edit, named `$action`.
macro_rules! saves_one {
    ($db:expr, $seen:ident, $action:expr, $call:expr) => {{
        let value = $call.await.unwrap_or_else(|error| panic!("{}: {error}", $action));
        let now = count($db).await;
        assert_eq!(now, $seen + 1, "{} writes exactly one settings edit", $action);
        assert_eq!(last_action($db).await, $action);
        $seen = now;
        value
    }};
}

#[tokio::test]
#[allow(clippy::too_many_lines, unused_assignments)] // one flat list of every save command
async fn every_settings_save_command_writes_exactly_one_edit() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let db = fx.db.as_path();
    let mut seen = 0;

    // Locations, the Default archive and a retirement that clears it.
    let location = saves_one!(
        db,
        seen,
        "library_location_save",
        catalog.register_location(&fx.registration())
    );
    let renamed = saves_one!(
        db,
        seen,
        "library_location_save",
        catalog.update_location(location.id, location.decision_revision, "Captures")
    );
    let (_, revision) = catalog.workflow_settings().await.unwrap();
    saves_one!(
        db,
        seen,
        "archive_default_set",
        catalog.set_default_archive(Some(location.id), revision)
    );
    let references = LocationReferences {
        references: Vec::new(),
        assets: BTreeSet::new(),
        consulted: Vec::new(),
    };
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    saves_one!(
        db,
        seen,
        "library_location_save",
        catalog.retire_location(review.id, location.id, review.expected_revision, &references)
    );
    assert_eq!(
        catalog.archive_destinations().await.unwrap().0,
        None,
        "the retirement cleared the Default"
    );
    let _ = renamed;

    // Workflow settings, naming, lookup provider and reminder lead time.
    let (_, revision) = catalog.workflow_settings().await.unwrap();
    let mut changed = WorkflowSettings::default();
    changed.framing.split.max_centre_offset_arcmin += 1.0;
    saves_one!(
        db,
        seen,
        "workflow_settings_save",
        catalog.save_workflow_settings(revision, &changed)
    );
    saves_one!(
        db,
        seen,
        "naming_save",
        catalog.set_naming_override(NamingFrameType::Light, Some("{target}/"))
    );
    saves_one!(db, seen, "naming_save", catalog.clear_naming_overrides());
    let off =
        LookupSettings { online: !LookupSettings::default().online, ..LookupSettings::default() };
    saves_one!(db, seen, "lookup_provider_save", catalog.save_lookup_settings(0, &off));
    saves_one!(
        db,
        seen,
        "planning_save_reminder_lead_time",
        catalog.save_reminder_lead_time(0, 120)
    );

    // Observing sites, the default site, and the criteria Home reads.
    let backyard = saves_one!(
        db,
        seen,
        "planning_site_save",
        catalog.save_site(None, None, &site("Backyard"))
    )
    .site;
    saves_one!(db, seen, "planning_site_save", catalog.set_default_site(Some(backyard.id), 0));
    let moon = MoonCriterion::None;
    let home = PlanCriteria {
        min_altitude_deg: 35.0,
        darkness: Darkness::Astronomical,
        moon,
        min_duration_minutes: 90,
    };
    let (_, library) = (0, catalog.library_plan_criteria().await.unwrap());
    saves_one!(
        db,
        seen,
        "planning_criteria_save",
        catalog.save_home_criteria(library.revision, &home)
    );
    let library = catalog.library_plan_criteria().await.unwrap();
    let mut values = PlanCriteriaValues::SEED;
    values.min_altitude_deg = 42.0;
    saves_one!(
        db,
        seen,
        "planning_criteria_save",
        catalog.save_library_plan_criteria(library.revision, &values)
    );
    let library = catalog.library_plan_criteria().await.unwrap();
    saves_one!(
        db,
        seen,
        "planning_criteria_save",
        catalog.reset_library_plan_criteria(library.revision)
    );
    let settings = catalog.list_sites().await.unwrap();
    saves_one!(
        db,
        seen,
        "planning_site_save",
        catalog.remove_site(backyard.id, backyard.revision, settings.settings_revision, None)
    );

    // Application profiles and goal templates.
    let created =
        saves_one!(db, seen, "prepare_profile_save", catalog.create_profile(&profile("Siril")));
    let updated = saves_one!(
        db,
        seen,
        "prepare_profile_save",
        catalog.update_profile(created.id, created.revision, &profile("Siril 2"))
    );
    saves_one!(
        db,
        seen,
        "prepare_profile_save",
        catalog.delete_profile(created.id, updated.revision)
    );
    let saved = saves_one!(
        db,
        seen,
        "goal_template_save",
        catalog.save_goal_template(&template("My Ha", None), None)
    );
    saves_one!(
        db,
        seen,
        "goal_template_save",
        catalog.delete_goal_template(saved.id, saved.revision)
    );

    // Equipment: records, rigs, versions and filter lists.
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let camera =
        saves_one!(db, seen, "library_equipment_save", catalog.save_cameras(&[camera])).remove(0);
    let telescope = saves_one!(
        db,
        seen,
        "library_equipment_save",
        catalog.save_telescope(&Telescope {
            id: Uuid::new_v4(),
            name: "RedCat".into(),
            focal_length_mm: Some(250.0),
            revision: 0
        })
    );
    let reducer = saves_one!(
        db,
        seen,
        "library_equipment_save",
        catalog.save_reducer(&Reducer {
            id: Uuid::new_v4(),
            name: "0.8x".into(),
            factor: 0.8,
            revision: 0
        })
    );
    let filter = saves_one!(
        db,
        seen,
        "library_equipment_save",
        catalog.save_filter_record(&FilterRecord {
            id: Uuid::new_v4(),
            name: "Ha".into(),
            match_values: vec!["Ha".into()],
            bands: vec![Band::Ha],
            revision: 0
        })
    );
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "RedCat rig".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let rig = saves_one!(db, seen, "library_equipment_save", catalog.save_equipment(&rig, None));
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id: rig.id,
        valid_from: date!(2026 - 09 - 01),
        optics: OpticsSignature::new(
            Some(camera.id),
            Some(telescope.id),
            Some(250.0),
            Some(reducer.id),
        )
        .unwrap(),
        rotator: RotatorPresence::Absent,
    };
    saves_one!(db, seen, "library_equipment_save", catalog.add_rig_version(&version));
    let ha = RigFilter {
        id: filter.id,
        name: "Ha".into(),
        match_values: vec!["Ha".into()],
        bands: vec![Band::Ha],
    };
    saves_one!(db, seen, "library_equipment_save", catalog.save_rig_filters(rig.id, &[ha], 0));
    saves_one!(
        db,
        seen,
        "library_equipment_save",
        catalog.set_rig_filter_hidden(rig.id, "Lum", true)
    );
    saves_one!(
        db,
        seen,
        "library_equipment_save",
        catalog.set_rig_filter_hidden(rig.id, "Lum", false)
    );
}

#[tokio::test]
async fn a_failed_or_unchanged_save_writes_no_edit() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let db = fx.db.as_path();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let before = count(db).await;

    // A stale revision is refused and writes nothing.
    assert!(catalog
        .update_location(location.id, location.decision_revision + 7, "Other")
        .await
        .is_err());
    assert!(catalog.save_site(None, Some(3), &site("Nowhere")).await.is_err());
    assert!(catalog.delete_profile(Uuid::new_v4(), 1).await.is_err());
    assert_eq!(count(db).await, before, "a refused save writes no edit");
    assert_eq!(
        catalog.location(location.id).await.unwrap().name,
        location.name,
        "and changes nothing"
    );

    // A save that leaves the value as it was writes none either.
    catalog
        .update_location(location.id, location.decision_revision, location.name.as_str())
        .await
        .unwrap();
    assert_eq!(count(db).await, before, "an unchanged rename writes no edit");
    let (_, revision) = catalog.workflow_settings().await.unwrap();
    catalog.set_default_archive(None, revision).await.unwrap();
    assert_eq!(count(db).await, before, "clearing a Default that was not set writes no edit");
}

#[tokio::test]
async fn the_archive_default_edit_names_the_old_and_new_location() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let (_, revision) = catalog.workflow_settings().await.unwrap();
    catalog.set_default_archive(Some(location.id), revision).await.unwrap();
    let (_, revision) = catalog.workflow_settings().await.unwrap();
    catalog.set_default_archive(None, revision).await.unwrap();

    let rows = catalog.activity_operations(None, 0, 10).await.unwrap();
    let edits: Vec<_> =
        rows.iter().filter(|row| row.action.as_deref() == Some("archive_default_set")).collect();
    assert_eq!(edits.len(), 2);
    let id = location.id.to_string();
    let newest = edits[0].change.as_ref().unwrap();
    let oldest = edits[1].change.as_ref().unwrap();
    assert!(oldest.before.contains("null") && oldest.after.contains(&id), "set: {oldest:?}");
    assert!(newest.before.contains(&id) && newest.after.contains("null"), "clear: {newest:?}");
}

// ---------------------------------------------------------------------------
// Coverage guards: a new settings table or a new write that skips the audit.
// ---------------------------------------------------------------------------

/// Every table that is not a durable setting: the catalog's own records,
/// scan and apply state, Project and session data. A table added to the
/// schema must be named here or in `SETTINGS_TABLES`.
const NOT_SETTINGS: &[&str] = &[
    "activity_records",
    "adopted_master_versions",
    "adopted_masters",
    "adoption_operations",
    "adoption_reviews",
    "apply_foreign_items",
    "apply_kept_moves",
    "apply_operations",
    "archive_move_settlements",
    "archive_moves",
    "asset_trash_episodes",
    "assets",
    "associations",
    "calibration_processes",
    "catalog_meta",
    "copy_links",
    "correction_previews",
    "corrections",
    "deleted_equipment_records",
    "equipment_submissions",
    "frame_thumbnails",
    "import_items",
    "import_operations",
    "import_sources",
    "import_transfers",
    "issue_dismissals",
    "library_cleanup_items",
    "library_setup",
    "lineage_sessions",
    "measurement_import_bases",
    "measurement_import_columns",
    "measurement_import_rows",
    "measurement_import_values",
    "measurement_imports",
    "measurement_records",
    "measurement_run_issues",
    "measurement_run_queue",
    "measurement_runs",
    "night_plan_targets",
    "night_plans",
    "observations",
    "output_copies",
    "processing_master_offers",
    "project_capture_copies",
    "project_captures",
    "project_entry_names",
    "project_goals",
    "project_groups",
    "project_hidden_goals",
    "project_operations",
    "project_outputs",
    "project_plan_criteria_override",
    "project_rigs",
    "project_sessions",
    "project_snapshots",
    "project_subjects",
    "project_wrap_up_steps",
    "projects",
    "quality_decisions",
    "reminder_deliveries",
    "reminder_subscriptions",
    "remap_reviews",
    "retire_reviews",
    "scan_issues",
    "scan_operations",
    "session_calibration",
    "session_calibration_kinds",
    "session_cameras",
    "session_lineage",
    "session_members",
    "session_reviews",
    "session_rig_versions",
    "sessions",
    "storage_items",
    "storage_operations",
    "storage_undecided_copies",
    "storage_verified_copies",
    "target_aliases",
    "target_favourites",
    "targets",
    "targets_presets",
    "trash_episodes",
    "view_entry_removals",
    "view_entry_repoints",
    "view_manifest_entries",
    "view_manifests",
    "view_previous_items",
    "wrap_up_trash_items",
];

#[tokio::test]
async fn every_table_is_classified_as_a_setting_or_not() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    drop(catalog);
    let mut conn = calibration_support::raw(&fx.db).await;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         ORDER BY name",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let unclassified: Vec<&String> = tables
        .iter()
        .filter(|table| {
            !SETTINGS_TABLES.contains(&table.as_str()) && !NOT_SETTINGS.contains(&table.as_str())
        })
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify {unclassified:?} in SETTINGS_TABLES (and audit its saves) or NOT_SETTINGS"
    );
    for table in SETTINGS_TABLES {
        assert!(tables.iter().any(|name| name == table), "SETTINGS_TABLES names a missing {table}");
    }
}

/// Functions that write a settings table without an audit of their own, each
/// reached only from an audited save or at open.
const UNAUDITED_WRITERS: &[(&str, &str)] = &[
    ("write_workflow_settings", "row writer under audited saves of the workflow settings"),
    ("clear_default_archive", "runs inside the audited retirement"),
    ("write_lead_time", "row writer under both reminder lead time saves"),
    ("write_lookup_settings", "row writer under both lookup provider saves"),
    ("write_override", "row writer under both naming saves"),
    ("write_library", "row writer under the audited plan criteria saves"),
    ("insert_location", "row writer under the audited registration"),
    ("apply_remap_rows", "row writer under the audited remap"),
    ("upsert_equipment", "row writer under the audited equipment save"),
    ("replace_rig_filters", "row writer under the audited rig filter save"),
    ("write_cameras", "row writer under the audited camera save"),
    ("write_filter", "row writer under the audited filter record saves"),
    ("insert_rig_version", "row writer under the audited rig version add"),
    ("upgrade_from_30", "schema upgrade at open"),
    ("upgrade_from_31", "schema upgrade at open"),
    ("upgrade_from_35", "schema upgrade at open"),
    ("seed_library", "seeds the criteria row at open"),
    ("activity_records_upgrade", "schema upgrade at open"),
    ("mark_location_unavailable", "scan-observed availability, not a setting"),
    ("set_location_unavailable", "scan-observed availability, not a setting"),
    ("restore_location_available", "scan-observed availability, not a setting"),
];

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

// The name of the function a line is in: the nearest `fn` at or above it.
fn enclosing_fn(lines: &[&str], at: usize) -> (usize, String) {
    for index in (0..=at).rev() {
        let line = lines[index].trim_start();
        let line = match line.strip_prefix("pub") {
            Some(rest) if rest.starts_with('(') => {
                rest.split_once(") ").map_or(line, |(_, tail)| tail)
            }
            Some(rest) => rest.trim_start(),
            None => line,
        };
        let line = line.strip_prefix("async ").unwrap_or(line);
        if let Some(rest) = line.strip_prefix("fn ") {
            let name: String =
                rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            return (index, name);
        }
    }
    (0, String::new())
}

#[test]
fn a_write_to_a_settings_table_runs_in_an_audited_save() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    let verbs = ["INSERT INTO ", "INSERT OR REPLACE INTO ", "UPDATE ", "DELETE FROM "];
    let mut unaudited = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        // Tests inside the source files are not saves.
        let end =
            lines.iter().position(|line| line.trim() == "#[cfg(test)]").unwrap_or(lines.len());
        for (at, line) in lines[..end].iter().enumerate() {
            for table in SETTINGS_TABLES {
                if !verbs.iter().any(|verb| {
                    line.contains(&format!("\"{verb}{table} "))
                        || line.contains(&format!("\"{verb}{table}\""))
                        || line.contains(&format!(" {verb}{table} "))
                }) {
                    continue;
                }
                let (start, name) = enclosing_fn(&lines, at);
                let stop = (at + 1..lines.len())
                    .find(|&n| enclosing_fn(&lines, n).0 == n)
                    .unwrap_or(lines.len());
                let body = lines[start..stop].join("\n");
                let audited = body.contains("audited_") || body.contains("insert_settings_edit");
                let allowed = UNAUDITED_WRITERS.iter().any(|(writer, _)| *writer == name);
                if !audited && !allowed {
                    unaudited.push(format!("{}:{} {name} writes {table}", file.display(), at + 1));
                }
            }
        }
    }
    assert!(
        unaudited.is_empty(),
        "route these writes through audited_write! (or list the helper in UNAUDITED_WRITERS):\n{}",
        unaudited.join("\n")
    );
}
