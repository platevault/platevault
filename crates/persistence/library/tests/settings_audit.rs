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
    AssociationState, Band, Camera, CapabilityEvidence, Equipment, FilterRecord, GoalSpec,
    GoalTemplateInput, LookupSettings, NamingFrameType, OpticsSignature, PlanCriteriaValues,
    ProfileInput, ProfileKind, Provenance, Reducer, RigFilter, RigVersion, RotatorPresence,
    SiteInput, Telescope, WorkflowSettings,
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
        bortle_class: None,
        sqm_override: None,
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
        balance_band_percent: None,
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

    // Observing sites, the default site, and the library criteria.
    let backyard = saves_one!(
        db,
        seen,
        "planning_site_save",
        catalog.save_site(None, None, &site("Backyard"))
    )
    .site;
    saves_one!(db, seen, "planning_site_save", catalog.set_default_site(Some(backyard.id), 0));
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
    let mut moon = platevault_model::MoonPenaltySettings::registry_default();
    moon.failing = 2.5;
    saves_one!(db, seen, "planning_criteria_save", catalog.save_library_moon_settings(0, &moon));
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
            curve_override: false,
            passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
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
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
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
async fn reselecting_a_root_at_a_new_path_writes_one_edit_with_both_paths() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let db = fx.db.as_path();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    assert_eq!(count(db).await, 1);

    // The same folder, moved: same volume and root identity, a new path.
    let moved = fx.root.with_file_name("Captures-moved");
    std::fs::rename(&fx.root, &moved).unwrap();
    let path = platevault_model::NativePath::from_path(&moved);
    let identity = support::folder_identity(&moved).unwrap();
    catalog
        .reselect_location(location.id, location.decision_revision, &path, &identity)
        .await
        .unwrap();

    assert_eq!(count(db).await, 2, "a path-only reselection is one edit");
    assert_eq!(last_action(db).await, "library_location_save");
    let rows = catalog.activity_operations(None, 0, 10).await.unwrap();
    let change = rows[0].change.as_ref().unwrap();
    let old_key = format!("\"00{}\"", hex::encode(fx.root.to_str().unwrap()));
    let new_key = format!("\"00{}\"", hex::encode(moved.to_str().unwrap()));
    assert!(change.before.contains(&old_key), "before holds the old path: {change:?}");
    assert!(change.after.contains(&new_key), "after holds the new path: {change:?}");
    assert!(!change.before.contains(&new_key) && !change.after.contains(&old_key));
}

/// A first save that stores what the reader already returned changes nothing,
/// whether or not a row exists yet.
#[tokio::test]
async fn a_first_save_of_the_value_already_in_effect_writes_no_edit() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let db = fx.db.as_path();
    let before = count(db).await;

    catalog.set_default_site(None, 0).await.unwrap();
    assert_eq!(count(db).await, before, "clearing a default site that is unset");

    let lead = catalog.reminder_lead_time().await.unwrap();
    catalog.save_reminder_lead_time(lead.revision, lead.lead_minutes).await.unwrap();
    assert_eq!(count(db).await, before, "saving the lead time already in effect");

    let (lookup, revision) = catalog.lookup_settings().await.unwrap();
    catalog.save_lookup_settings(revision, &lookup).await.unwrap();
    assert_eq!(count(db).await, before, "saving the lookup provider already in effect");

    // A real change is still one edit each.
    catalog.save_reminder_lead_time(1, lead.lead_minutes + 60).await.unwrap();
    assert_eq!(count(db).await, before + 1);
}

/// An audited save is listed by the Activity reader (#2350) as one edit by
/// the user, with its before and after.
#[tokio::test]
async fn an_audited_save_is_listed_by_the_activity_reader() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    catalog.save_reminder_lead_time(0, 90).await.unwrap();
    let rows = catalog.activity_operations(None, 0, 10).await.unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row.action.as_deref(), Some("planning_save_reminder_lead_time"));
    assert_eq!(row.actor, Some(platevault_model::ActivityActor::User));
    let change = row.change.as_ref().unwrap();
    assert!(change.before.contains("720") && change.after.contains("90"), "{change:?}");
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
    "retired_results_notices",
    "activity_records",
    "duplicate_scans",
    "adopted_master_versions",
    "adopted_masters",
    "master_camera_decisions",
    "adoption_operations",
    "adoption_reviews",
    "apply_foreign_items",
    "apply_kept_moves",
    "apply_operations",
    "archive_move_refused_links",
    "archive_move_settlements",
    "archive_moves",
    "asset_identity",
    "asset_trash_episodes",
    "assets",
    "associations",
    "calibration_decisions",
    "calibration_processes",
    "catalog_meta",
    "project_folder_default",
    "copy_links",
    "correction_previews",
    "corrections",
    "deleted_equipment_records",
    "entity_versions",
    "equipment_submissions",
    "frame_thumbnails",
    "import_answer_outcomes",
    "import_answer_sessions",
    "import_answers",
    "import_items",
    "import_operations",
    "import_source_folders",
    "import_source_paths",
    "import_sources",
    "import_transfers",
    "session_holds",
    "session_hold_owner",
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
    "observations",
    "output_copies",
    "own_copy_trash_attempts",
    "processing_master_offers",
    "project_capture_copies",
    "project_captures",
    "project_entry_names",
    "project_goals",
    "project_groups",
    "project_hidden_goals",
    "project_operations",
    "project_outputs",
    "project_moon_settings_override",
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
    "session_calibration_actor",
    "session_calibration_history",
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
    "target_plan",
    "target_plan_members",
    "targets",
    "targets_presets",
    "trash_episodes",
    "view_drift",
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

// ---------------------------------------------------------------------------
// The write-path guard. It parses the production sources, so it does not
// depend on layout: a `#[cfg(test)]` item above a writer, a helper moved to
// another file or a macro-wrapped query changes nothing. Each control below
// feeds the same analysis a source that must fail.
// ---------------------------------------------------------------------------

/// Row writers: a function or constant that writes a settings table without
/// an audit of its own. Every function that names one must itself run in an
/// audited save (`audited_*!`, `insert_settings_edit`) or be listed here.
const ROW_WRITERS: &[(&str, &str)] = &[
    ("write_workflow_settings", "row writer under audited saves of the workflow settings"),
    ("restore_stored", "row writer under the audited Undo of a workflow settings save"),
    ("clear_default_archive", "runs inside the audited retirement"),
    ("write_lead_time", "row writer under both reminder lead time saves"),
    ("write_lookup_settings", "row writer under both lookup provider saves"),
    ("write_override", "row writer under both naming saves"),
    ("clear_overrides", "row writer under both audited naming clears"),
    ("write_hidden", "row writer under the audited hide and show of rig FILTER values"),
    ("replace_hidden_rows", "row writer under the audited Undo of a hide or show"),
    ("write_library", "row writer under the audited plan criteria saves"),
    ("write_library_moon", "row writer under the audited Moon settings saves and curve import"),
    ("insert_location", "row writer under the audited registration"),
    ("apply_remap_rows", "row writer under the audited remap"),
    ("upsert_equipment", "row writer under the audited equipment save"),
    ("replace_rig_filters", "row writer under the audited rig filter save"),
    ("write_cameras", "row writer under the audited camera save"),
    ("write_filter", "row writer under the audited filter record saves"),
    ("apply_filter_edit", "applies a filter record edit inside the audited rig filter save"),
    ("insert_rig_version", "row writer under the audited rig version add"),
    ("insert_profile", "row writer under the audited profile add and detection"),
];

/// Writers that run at open or observe state, called from no save: the schema
/// upgrades and seeds, and scan-observed availability (a volatile column the
/// snapshot leaves out). Their callers are not checked.
const OPEN_OR_OBSERVED: &[(&str, &str)] = &[
    ("seed_library", "seeds the criteria row at open"),
    (
        "retire_results_locations",
        "retires the dropped Results role's locations at open (LIB-FR-32)",
    ),
    ("mark_location_unavailable", "scan-observed availability, not a setting"),
    ("set_location_unavailable", "scan-observed availability, not a setting"),
    ("mark_location_observed", "scan-observed availability, not a setting"),
    ("arm_verification", "scan-observed rehash start, not a setting"),
    ("end_rehash_run", "scan-observed rehash end, not a setting"),
];

/// What marks a unit as an audited save: the macros and the row insert.
const AUDIT_MARKS: &[&str] =
    &["audited_txn", "audited_write", "audited_submitted_write", "insert_settings_edit"];

struct Unit {
    name: String,
    idents: BTreeSet<String>,
    literals: Vec<String>,
}

fn flatten(tokens: proc_macro2::TokenStream, unit: &mut Unit) {
    for tree in tokens {
        match tree {
            proc_macro2::TokenTree::Group(group) => flatten(group.stream(), unit),
            proc_macro2::TokenTree::Ident(ident) => {
                unit.idents.insert(ident.to_string());
            }
            proc_macro2::TokenTree::Literal(literal) => {
                if let Ok(text) = syn::parse_str::<syn::LitStr>(&literal.to_string()) {
                    unit.literals.push(text.value());
                }
            }
            proc_macro2::TokenTree::Punct(_) => {}
        }
    }
}

fn unit(name: &str, tokens: proc_macro2::TokenStream) -> Unit {
    let mut unit = Unit { name: name.into(), idents: BTreeSet::new(), literals: Vec::new() };
    flatten(tokens, &mut unit);
    unit
}

/// Test-only items: `#[test]` (also `#[tokio::test]`), `#[cfg(test)]` and
/// `#[cfg(all(test, ..))]`. `cfg(not(test))` and `cfg(any(test, ..))` are
/// production code and are scanned.
fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    use quote::ToTokens;
    attrs.iter().any(|attr| {
        let path = attr.path();
        if path.segments.last().is_some_and(|segment| segment.ident == "test") {
            return true;
        }
        if !path.is_ident("cfg") {
            return false;
        }
        let text: String = attr.meta.to_token_stream().to_string().split_whitespace().collect();
        text == "cfg(test)" || text.starts_with("cfg(all(test,")
    })
}

fn units_of(items: &[syn::Item], found: &mut Vec<Unit>) {
    use quote::ToTokens;
    for item in items {
        match item {
            syn::Item::Fn(function) if !is_test_only(&function.attrs) => {
                found.push(unit(&function.sig.ident.to_string(), function.to_token_stream()));
            }
            syn::Item::Impl(block) if !is_test_only(&block.attrs) => {
                for member in &block.items {
                    match member {
                        syn::ImplItem::Fn(function) if !is_test_only(&function.attrs) => found
                            .push(unit(
                                &function.sig.ident.to_string(),
                                function.to_token_stream(),
                            )),
                        syn::ImplItem::Const(constant) if !is_test_only(&constant.attrs) => found
                            .push(unit(&constant.ident.to_string(), constant.to_token_stream())),
                        _ => {}
                    }
                }
            }
            syn::Item::Trait(definition) if !is_test_only(&definition.attrs) => {
                for member in &definition.items {
                    if let syn::TraitItem::Fn(function) = member {
                        found.push(unit(
                            &function.sig.ident.to_string(),
                            function.to_token_stream(),
                        ));
                    }
                }
            }
            syn::Item::Const(constant) if !is_test_only(&constant.attrs) => {
                found.push(unit(&constant.ident.to_string(), constant.to_token_stream()));
            }
            syn::Item::Static(constant) if !is_test_only(&constant.attrs) => {
                found.push(unit(&constant.ident.to_string(), constant.to_token_stream()));
            }
            syn::Item::Macro(definition) if !is_test_only(&definition.attrs) => {
                let name = definition.ident.as_ref().map_or_else(String::new, ToString::to_string);
                found.push(unit(&name, definition.to_token_stream()));
            }
            syn::Item::Mod(module) if !is_test_only(&module.attrs) => {
                if let Some((_, inner)) = &module.content {
                    units_of(inner, found);
                }
            }
            _ => {}
        }
    }
}

/// The settings tables an SQL text writes with INSERT, REPLACE, UPDATE or
/// DELETE; `{..}` stands for a table name built at runtime, which cannot be
/// checked and is reported as written.
fn written_tables(sql: &str) -> BTreeSet<String> {
    let lower = sql.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '{'))
        .filter(|word| !word.is_empty())
        .collect();
    let mut found = BTreeSet::new();
    for (at, word) in words.iter().enumerate() {
        let next = |skip: usize| words.get(at + skip).copied();
        let table = match *word {
            "update" if next(1) == Some("or") => next(3),
            "update" => next(1),
            "from" if at > 0 && words[at - 1] == "delete" => next(1),
            "into"
                if (1..=3)
                    .any(|back| at >= back && matches!(words[at - back], "insert" | "replace")) =>
            {
                next(1)
            }
            _ => None,
        };
        if let Some(table) = table {
            if table.starts_with('{') || SETTINGS_TABLES.contains(&table) {
                found.insert(table.to_owned());
            }
        }
    }
    found
}

/// Every way `sources` (label, Rust text) can write a settings table outside
/// an audited save.
fn unaudited_writes(sources: &[(String, String)]) -> Vec<String> {
    let allowed =
        |name: &str| ROW_WRITERS.iter().chain(OPEN_OR_OBSERVED).any(|(writer, _)| *writer == name);
    let mut problems = Vec::new();
    for (label, text) in sources {
        let file = syn::parse_file(text).unwrap_or_else(|error| panic!("{label}: {error}"));
        let mut units = Vec::new();
        units_of(&file.items, &mut units);
        for unit in units {
            let audited = AUDIT_MARKS.iter().any(|mark| unit.idents.contains(*mark));
            let writes: BTreeSet<String> =
                unit.literals.iter().flat_map(|sql| written_tables(sql)).collect();
            if !writes.is_empty() && !audited && !allowed(&unit.name) {
                problems
                    .push(format!("{label}: `{}` writes {writes:?} in no audited save", unit.name));
            }
            if audited || allowed(&unit.name) {
                continue;
            }
            for (writer, _) in ROW_WRITERS {
                if unit.idents.contains(*writer) {
                    problems.push(format!(
                        "{label}: `{}` calls the row writer `{writer}` outside an audited save",
                        unit.name
                    ));
                }
            }
        }
    }
    problems
}

fn files_in(dir: &Path, extension: &str, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_in(&path, extension, found);
        } else if path.extension().is_some_and(|ext| ext == extension) {
            found.push(path);
        }
    }
}

fn production_sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    files_in(&src, "rs", &mut files);
    assert!(files.len() > 20, "found {} source files under {}", files.len(), src.display());
    files.sort();
    files
        .into_iter()
        .map(|file| {
            let text = std::fs::read_to_string(&file).unwrap();
            (file.strip_prefix(&src).unwrap().display().to_string(), text)
        })
        .collect()
}

#[test]
fn a_write_to_a_settings_table_runs_in_an_audited_save() {
    let sources = production_sources();
    let problems = unaudited_writes(&sources);
    assert!(
        problems.is_empty(),
        "run these writes under audited_write! / audited_txn! (or list the row writer in \
         ROW_WRITERS):\n{}",
        problems.join("\n")
    );

    // An entry that no longer names a unit is stale: the list stays true.
    let mut defined = BTreeSet::new();
    for (label, text) in &sources {
        let mut units = Vec::new();
        units_of(
            &syn::parse_file(text).unwrap_or_else(|e| panic!("{label}: {e}")).items,
            &mut units,
        );
        for unit in units {
            defined.insert(unit.name);
        }
    }
    for (name, _) in ROW_WRITERS.iter().chain(OPEN_OR_OBSERVED) {
        assert!(defined.contains(*name), "`{name}` no longer exists; drop its entry");
    }
}

#[test]
fn the_catalog_schema_files_write_no_settings_table() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    files_in(&src, "sql", &mut files);
    assert_ne!(files.len(), 0);
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let code: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        let written = written_tables(&code);
        assert!(written.is_empty(), "{} writes {written:?}", file.display());
    }
}

// Controls: each must be reported, or the guard is blind to that shape.

fn control(text: &str) -> Vec<String> {
    unaudited_writes(&[("control.rs".into(), text.into())])
}

const UNAUDITED_WRITER: &str = r#"
impl Catalog {
    pub async fn rename_all(&self) -> Result<()> {
        write_txn!(self, |conn| {
            sqlx::query("UPDATE locations SET name = 'x'").execute(&mut *conn).await?;
        });
        Ok(())
    }
}
"#;

#[test]
fn control_an_unaudited_writer_is_reported() {
    let problems = control(UNAUDITED_WRITER);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("rename_all"), "{problems:?}");
}

#[test]
fn control_a_test_only_item_above_a_writer_hides_nothing() {
    let hidden = format!("#[cfg(test)]\nfn helper() {{}}\n{UNAUDITED_WRITER}");
    assert_eq!(control(&hidden).len(), 1, "a #[cfg(test)] item above the writer");
    let after = format!("{UNAUDITED_WRITER}\n#[cfg(test)]\nmod tests {{ fn t() {{}} }}");
    assert_eq!(control(&after).len(), 1, "a #[cfg(test)] module after the writer");
    // Test code itself is not a save.
    let test_code =
        "#[cfg(test)]\nmod tests {\n fn t() { sqlx::query(\"DELETE FROM locations\"); }\n}";
    assert_eq!(control(test_code).len(), 0);
}

#[test]
fn control_a_new_caller_of_a_row_writer_is_reported() {
    let caller = "async fn sneak(conn: &mut Conn) { write_lead_time(conn, 0, 5).await.unwrap(); }";
    let problems = control(caller);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("sneak") && problems[0].contains("write_lead_time"));
    let audited = "async fn save(&self) { audited_write!(self, &A, snap, |conn| { \
                   write_lead_time(conn, 0, 5).await?; }); }";
    assert_eq!(control(audited).len(), 0);
}

#[test]
fn control_a_query_built_at_runtime_and_a_constant_are_reported() {
    let dynamic = "fn w(t: &str) { let sql = format!(\"DELETE FROM {t} WHERE 1\"); }";
    assert_eq!(control(dynamic).len(), 1);
    let constant = "const SQL: &str = \"INSERT OR REPLACE INTO lookup_provider (id) VALUES (1)\";";
    assert_eq!(control(constant).len(), 1);
}

#[test]
fn control_an_audited_writer_and_a_non_settings_write_pass() {
    let audited = r#"
    impl Catalog {
        pub async fn save(&self) -> Result<()> {
            audited_write!(self, &A, snap, |conn| {
                sqlx::query("UPDATE locations SET name = 'x'").execute(&mut *conn).await?;
            });
            Ok(())
        }
        pub async fn note(&self) {
            sqlx::query("INSERT INTO activity_records (id) VALUES (1)");
        }
    }"#;
    assert!(control(audited).is_empty(), "{:?}", control(audited));
}
