// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! IPC smoke tests for the F4 library-shell commands, one per command family.
//!
//! Each test runs the registered handlers through Tauri's mock runtime with
//! JSON arguments, as the webview sends them, on a temporary catalog. A reply
//! is either the command's value or a library `ErrorResponse`: a stable code
//! naming the identity the request was about, with no English text. An
//! argument the handler can't deserialize never reaches it: Tauri refuses it
//! with a plain string, which these tests tell apart, so each call proves the
//! command's argument names and shapes.

mod support;

use std::path::Path;
use std::sync::Arc;

use desktop_shell::commands::library_dialogs::DataDirectory;
use desktop_shell::commands::project_wrap_up::{CleanUpEvents, WrapUpTrash};
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::library::Library;
use platevault_core::targets::{user_target, ObjectType, TargetQuery, UserTargetInput, ICRS_FRAME};
use platevault_core::{
    AssociationState, Camera, CaptureMetadata, Classification, ColorKind, Equipment, FileIdentity,
    InputKind, LibraryErrorCode, LocationRole, MasterOrigin, MasterProvenance, MeasurementMethod,
    NativePath, ObservationFingerprint, PathSensitivity, ProjectInput, ProjectLifecycle,
    Provenance, ReviewedSource, SiteInput, SkyCoordinates, SubjectInput, TrashSupport,
    TrashUnsupported, VolumeIdentity, WrapUpOutcome, WrapUpStep,
};
use serde_json::{json, Value};
use support::{Ipc, NOT_FOUND};

const CONFLICT: LibraryErrorCode = LibraryErrorCode::Conflict;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use uuid::Uuid;

/// A Trash that takes nothing, so no test can reach the user's.
struct NoTrash;

impl OsTrash for NoTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Unsupported {
            reason: TrashUnsupported::DeletesImmediately,
            detail: "test Trash".into(),
        }
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), MoveRefused> {
        Err(format!("test Trash refuses {}", entry.display()).into())
    }
}

/// The mock shell over a fresh catalog. The window and app drop before the
/// catalog's directory, but a mock app never drops the Library it manages.
struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
    dir: tempfile::TempDir,
}

impl Shell {
    fn new() -> Self {
        Self::over(tempfile::tempdir().expect("temp dir"))
    }

    /// A second shell over this one's catalog, as after a restart. The first
    /// shell's window and app drop first; its Library stays open (see
    /// [`Shell`]), so the new one reads only what the catalog committed.
    fn restart(self) -> Self {
        let Self { webview, _app: app, dir } = self;
        drop(webview);
        drop(app);
        Self::over(dir)
    }

    #[allow(clippy::too_many_lines)] // one registration line per command
    fn over(dir: tempfile::TempDir) -> Self {
        // Opened on Tauri's runtime, where the handlers run, so the catalog's
        // connections belong to it.
        let library =
            tauri::async_runtime::block_on(Library::open(&dir.path().join("catalog.sqlite"), None))
                .expect("open library");
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::project_goals::project_get,
                desktop_shell::commands::project_goals::project_rows,
                desktop_shell::commands::project_goals::project_apply_goal_template,
                desktop_shell::commands::project_goals::project_set_subject_deadline,
                desktop_shell::commands::project_goals::project_set_balance_band,
                desktop_shell::commands::project_goals::target_season_window,
                desktop_shell::commands::project_inputs::project_inputs,
                desktop_shell::commands::project_inputs::project_add_sessions,
                desktop_shell::commands::project_inputs::project_remove_sessions,
                desktop_shell::commands::project_inputs::project_move_sessions,
                desktop_shell::commands::project_inputs::project_create_group,
                desktop_shell::commands::project_inputs::project_split_group,
                desktop_shell::commands::project_inputs::project_rename_group,
                desktop_shell::commands::project_inputs::project_set_group_panel,
                desktop_shell::commands::project_inputs::project_set_frames,
                desktop_shell::commands::project_apply::project_apply_preview,
                desktop_shell::commands::project_apply::project_apply,
                desktop_shell::commands::project_apply::project_apply_status,
                desktop_shell::commands::project_apply::project_apply_cancel,
                desktop_shell::commands::project_apply::library_check_symlinks,
                desktop_shell::commands::library_dialogs::library_data_location,
                desktop_shell::commands::library_dialogs::library_browse_roots,
                desktop_shell::commands::library_dialogs::library_browse_folder,
                desktop_shell::commands::project_output::project_copy_to_output,
                desktop_shell::commands::project_output::project_output_list,
                desktop_shell::commands::project_wrap_up::project_wrap_up_status,
                desktop_shell::commands::project_wrap_up::project_close_status,
                desktop_shell::commands::project_wrap_up::project_close,
                desktop_shell::commands::project_wrap_up::project_duplicate,
                desktop_shell::commands::frame_review::pix_session_intake,
                desktop_shell::commands::frame_review::pix_session_review_list,
                desktop_shell::commands::frame_review::pix_open_session_review,
                desktop_shell::commands::frame_review::pix_session_review_mark,
                desktop_shell::commands::frame_review::pix_finish_review,
                desktop_shell::commands::frame_review::pix_reopen_review,
                desktop_shell::commands::session_calibration::calibration_needs,
                desktop_shell::commands::session_calibration::calibration_reassign,
                desktop_shell::commands::session_calibration::calibration_unassign,
                desktop_shell::commands::session_calibration::calibration_confirm,
                desktop_shell::commands::session_calibration::calibration_decline,
                desktop_shell::commands::session_calibration::calibration_hide_master,
                desktop_shell::commands::session_calibration::calibration_better_matches,
                desktop_shell::commands::session_calibration::calibration_candidates,
                desktop_shell::commands::session_calibration::calibration_restore_master,
                desktop_shell::commands::session_calibration::calibration_add_master_version,
                desktop_shell::commands::session_calibration::calibration_master_versions,
                desktop_shell::commands::session_calibration::calibration_master_use,
                desktop_shell::commands::project_inputs::project_remove_group,
                desktop_shell::commands::project_inputs::project_set_view_settings,
                desktop_shell::commands::project_wrap_up::project_reopen_wrap_up_step,
                desktop_shell::commands::project_wrap_up::project_closed_snapshot,
                desktop_shell::commands::archive_destinations::archive_destinations,
                desktop_shell::commands::archive_destinations::archive_default_set,
                desktop_shell::commands::sessions_archive::sessions_archive_review,
                desktop_shell::commands::sessions_archive::sessions_archive,
                desktop_shell::commands::sessions_archive::archive_retry,
                desktop_shell::commands::library_cleanup::library_cleanup_review,
                desktop_shell::commands::library_cleanup::library_cleanup,
                desktop_shell::commands::view_previous::project_previous_items,
                desktop_shell::commands::view_previous::project_review_previous_item,
                desktop_shell::commands::project_wrap_up::project_clean_up_review,
                desktop_shell::commands::project_wrap_up::project_clean_up,
                desktop_shell::commands::project_wrap_up::project_trash_review,
                desktop_shell::commands::project_wrap_up::project_wrap_up_trash,
                desktop_shell::commands::project_wrap_up::project_wrap_up_archive_review,
                desktop_shell::commands::workflow_settings::workflow_settings_get,
                desktop_shell::commands::workflow_settings::workflow_settings_save,
                desktop_shell::commands::plan_criteria::planning_library_criteria,
                desktop_shell::commands::lookup_provider::lookup_provider_get,
                desktop_shell::commands::lookup_provider::lookup_provider_save,
                desktop_shell::commands::setup::library_setup_state,
                desktop_shell::commands::setup::library_leave_setup,
                desktop_shell::commands::rigs::library_list_cameras,
                desktop_shell::commands::rigs::library_save_camera,
                desktop_shell::commands::rigs::library_list_telescopes,
                desktop_shell::commands::rigs::library_save_telescope,
                desktop_shell::commands::rigs::library_delete_telescope,
                desktop_shell::commands::rigs::library_list_reducers,
                desktop_shell::commands::rigs::library_save_reducer,
                desktop_shell::commands::rigs::library_delete_reducer,
                desktop_shell::commands::rigs::library_list_rig_versions,
                desktop_shell::commands::rigs::library_add_rig_version,
                desktop_shell::commands::targets_list::targets_get,
                desktop_shell::commands::targets_list::targets_presets_list,
                desktop_shell::commands::library::library_list_locations,
                desktop_shell::commands::library::library_location_footprints,
                desktop_shell::commands::library::library_unread_scopes,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(library);
        app.manage(shared_data_directory(dir.path()));
        app.manage(WrapUpTrash::new(Arc::new(NoTrash)));
        app.manage(CleanUpEvents::emitting(app.handle().clone()));
        support::manage_runs(&app);
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, _app: app, dir }
    }

    /// The library the handlers run on, to arrange what a test calls on.
    fn library(&self) -> Arc<Library> {
        Arc::clone(self.webview.state::<Arc<Library>>().inner())
    }

    /// An open Project on a saved seed Target and rig, holding no session.
    fn open_project_details(&self) -> (Uuid, Uuid, Uuid) {
        let library = self.library();
        tauri::async_runtime::block_on(async move {
            let rig = Equipment {
                id: Uuid::new_v4(),
                name: "RedCat 51 + ASI2600MM".into(),
                camera: Some("ASI2600MM".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: Some(ColorKind::Mono),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            };
            let rig_id = library.catalog().save_equipment(&rig, None).await.expect("rig").id;
            let query = TargetQuery { text: Some("NGC 7000".into()), cone: None, limit: 1 };
            let target =
                library.search_targets(&query).await.expect("seed search").remove(0).candidate;
            library.catalog().record_seed_target(&target).await.expect("save the Target");
            let input = ProjectInput {
                name: "NGC 7000 HOO".into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: target.id, name: None }],
                rig_ids: vec![rig_id],
                goals: Vec::new(),
            };
            let project =
                library.catalog().create_project(&input).await.expect("create the Project");
            (project.id, target.id, rig_id)
        })
    }

    fn open_project(&self) -> Uuid {
        self.open_project_details().0
    }

    /// `root` registered as an active Captures location, an archive destination.
    fn destination(&self, root: &Path) -> Uuid {
        let library = self.library();
        let root = NativePath::from_path(&std::fs::canonicalize(root).expect("canonical root"));
        tauri::async_runtime::block_on(async move {
            library
                .register_location(root, "Archive".into(), LocationRole::Captures)
                .await
                .expect("register the destination")
                .id
        })
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

fn shared_data_directory(path: &Path) -> DataDirectory {
    desktop_shell::library_shell::managed_data_directory(path)
}

fn unix_path(path: &str) -> Value {
    json!({ "encoding": "unix-bytes", "payload": path.as_bytes() })
}

/// `path` as this operating system's wire path, which a handler that takes a
/// real location requires: another OS's encoding is refused as invalid input.
fn native_path(path: &Path) -> Value {
    serde_json::to_value(NativePath::from_path(path)).expect("path")
}

/// Review Clean up and confirm it with nothing selected, as the review's
/// revisions say; returns the review and the report.
fn clean_up_nothing(shell: &Shell, project: Uuid) -> (Value, Value) {
    let review =
        shell.invoke("project_clean_up_review", &json!({ "projectId": project })).expect("review");
    let report = shell
        .invoke(
            "project_clean_up",
            &json!({ "request": {
                "projectId": project,
                "desiredRevision": review["desiredRevision"],
                "generation": review["generation"],
                "digest": review["digest"],
                "selected": [],
            } }),
        )
        .expect("clean up");
    (review, report)
}

#[test]
fn project_inputs_family_takes_its_arguments() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    let group = Uuid::new_v4();
    let session = Uuid::new_v4();
    // A misnamed argument never reaches the handler.
    let misnamed = shell.invoke("project_inputs", &json!({ "id": project })).expect_err("misnamed");
    assert!(misnamed.is_string(), "Tauri refuses the arguments itself: {misnamed}");

    shell.refuses("project_inputs", &json!({ "projectId": project }), NOT_FOUND, project);
    let project = shell.open_project();
    let inputs = shell.call("project_inputs", &json!({ "projectId": project }));
    assert_eq!(inputs["panels"], json!([]), "a new Project has no panel outlines");
    shell.refuses(
        "project_add_sessions",
        &json!({
            "projectId": project,
            "expectedRevision": 1,
            "sessions": [{
                "sessionId": session,
                "targetId": Uuid::new_v4(),
                "expected": { "groupingRevision": 1, "calibrationGeneration": 1 },
                "decisionRevision": 0,
                "targetId": Uuid::new_v4(),
            }],
            "groupId": null,
        }),
        NOT_FOUND,
        project,
    );
    let edit = |extra: Value| {
        let mut args = json!({ "projectId": project, "expectedRevision": 1 });
        args.as_object_mut().expect("object").extend(extra.as_object().expect("object").clone());
        args
    };
    shell.refuses(
        "project_remove_sessions",
        &edit(json!({ "sessions": [session] })),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_move_sessions",
        &edit(json!({ "sessions": [session], "groupId": group })),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_create_group",
        &edit(json!({ "rigId": Uuid::new_v4(), "name": "Wide", "sessions": [session] })),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_split_group",
        &edit(json!({ "groupId": group, "sessions": [session], "name": null })),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_rename_group",
        &edit(json!({ "groupId": group, "name": "Core" })),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_set_group_panel",
        &edit(json!({ "groupId": group, "panel": true, "name": "Panel 1" })),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_set_frames",
        &edit(json!({ "captureKeys": [Uuid::new_v4()], "choice": "exclude" })),
        NOT_FOUND,
        project,
    );
    let key = Uuid::new_v4();
    for (keys, field) in [(json!([]), "captureKeys"), (json!([key, key]), "captureKeys.1")] {
        let refused = shell.refusal(
            "project_set_frames",
            &edit(json!({ "captureKeys": keys, "choice": "exclude" })),
            LibraryErrorCode::InvalidInput,
            project,
        );
        assert_eq!(refused["field"], json!(field), "{refused}");
    }
}

#[test]
fn apply_family_takes_its_arguments() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    shell.refuses("project_apply_preview", &json!({ "projectId": project }), NOT_FOUND, project);
    shell.refuses(
        "project_apply",
        &json!({ "request": {
            "projectId": project,
            "desiredRevision": 1,
            "basisDigest": "0".repeat(64),
            "ticked": [unix_path("notes.txt")],
        } }),
        NOT_FOUND,
        project,
    );
    // The durable operations contract: an unknown Apply is NotFound, and
    // Cancel never acknowledges one it can't find.
    let operation = Uuid::new_v4();
    let by_id = json!({ "operationId": operation });
    shell.refuses("project_apply_status", &by_id, NOT_FOUND, operation);
    shell.refuses("project_apply_cancel", &by_id, NOT_FOUND, operation);
}

#[test]
fn project_get_returns_the_current_revision_after_a_write() {
    let shell = Shell::new();
    let (project, target, rig) = shell.open_project_details();
    let library = shell.library();
    tauri::async_runtime::block_on(library.catalog().update_project(
        project,
        1,
        "Updated",
        Some("Current notes"),
    ))
    .expect("update the Project");
    let actual = shell.call("project_get", &json!({ "projectId": project }));

    assert_eq!(actual["name"], json!("Updated"));
    assert_eq!(actual["notes"], json!("Current notes"));
    assert_eq!(actual["revision"], json!(2));
    assert_eq!(actual["subjects"][0]["targetId"], json!(target));
    assert_eq!(actual["rigIds"], json!([rig]));
}

#[test]
fn project_get_refuses_an_unknown_project_scoped_to_its_id() {
    let shell = Shell::new();
    let project = Uuid::new_v4();

    shell.refuses("project_get", &json!({ "projectId": project }), NOT_FOUND, project);
}

#[test]
fn project_get_reports_a_closed_project_lifecycle() {
    let shell = Shell::new();
    let project = shell.open_project();
    let library = shell.library();
    tauri::async_runtime::block_on(async {
        let revision = library
            .catalog()
            .wrap_up_status(project)
            .await
            .expect("Wrap up status")
            .desired_revision;
        for step in [WrapUpStep::CleanUp, WrapUpStep::Trash] {
            library
                .catalog()
                .record_wrap_up_step(project, revision, step, WrapUpOutcome::Skipped)
                .await
                .expect("record skipped Wrap up step");
        }
        library
            .catalog()
            .close_project(
                project,
                revision,
                &MeasurementMethod::new("platevault.stars", 1),
                &[],
                platevault_core::ArchiveOriginals::Trash,
            )
            .await
            .expect("close Project without an archive");
    });

    let actual = shell.call("project_get", &json!({ "projectId": project }));

    assert_eq!(actual["lifecycle"], json!(ProjectLifecycle::Closed));
    assert!(actual["closedAt"].is_string(), "{actual}");
}

/// `project_rows` returns each Project's summary with the open Project's
/// pending changes and Next action beside it.
#[test]
fn project_rows_return_the_next_action_and_pending_changes() {
    let shell = Shell::new();
    let project = shell.open_project();
    let listed = shell.call(
        "project_rows",
        &json!({ "targetId": null, "includeClosed": null, "offset": 0, "limit": 20 }),
    );
    let [row] = listed.as_array().expect("Projects").as_slice() else {
        panic!("one Project: {listed:#}")
    };
    assert_eq!(row["id"], json!(project));
    assert_eq!(row["work"], json!({ "pendingChanges": 0, "next": { "kind": "add_sessions" } }));
}

/// The Output listing IPC reads catalog records even when Output is absent.
#[test]
fn project_output_list_returns_recorded_observations_without_scanning() {
    let shell = Shell::new();
    let project = shell.open_project();
    let listed = shell.call("project_output_list", &json!({ "projectId": project }));
    assert_eq!(listed, json!([]));

    let unknown = Uuid::new_v4();
    shell.refuses("project_output_list", &json!({ "projectId": unknown }), NOT_FOUND, unknown);
}

/// PREP-FR-15 (J18 S1, J41 S16a): setup and Settings check a chosen folder
/// for symlinks; a folder that can't hold a file is refused scoped to it.
#[test]
fn the_symlink_check_returns_the_folders_capability() {
    let shell = Shell::new();
    let folder = tempfile::tempdir().expect("temp dir");
    let checked =
        shell.call("library_check_symlinks", &json!({ "folder": native_path(folder.path()) }));
    assert_eq!(checked, json!("available"));
    assert!(std::fs::read_dir(folder.path()).expect("folder").next().is_none(), "no probe stays");
    let missing = folder.path().join("missing");
    let refused = shell
        .invoke("library_check_symlinks", &json!({ "folder": native_path(&missing) }))
        .expect_err("a missing folder");
    assert_eq!(refused["code"], "not_found", "{refused}");
    assert_eq!(refused["scope"], native_path(&missing), "{refused}");
    assert!(!refused.to_string().contains("os error"), "{refused}");
}

#[test]
fn intake_family_takes_its_arguments() {
    let shell = Shell::new();
    let session = Uuid::new_v4();
    let asked = json!({ "sessionId": session });
    shell.refuses("pix_session_intake", &asked, NOT_FOUND, session);
    shell.refuses(
        "pix_session_review_list",
        &json!({ "sessionId": session, "filter": "all", "sort": null, "names": { "kind": "file_name" } }),
        NOT_FOUND,
        session,
    );
    shell.refuses("pix_open_session_review", &asked, NOT_FOUND, session);
    shell.refuses(
        "pix_finish_review",
        &json!({ "sessionId": session, "expectedGroupingRevision": 1 }),
        NOT_FOUND,
        session,
    );
    let asset = Uuid::new_v4();
    shell.refuses(
        "pix_session_review_mark",
        &json!({
            "sessionId": session,
            "mark": {
                "asset": {
                    "assetId": asset,
                    "decisionRevision": 1,
                    "fingerprint": {
                        "identity": {
                            "volume": {
                                "filesystem": "apfs",
                                "stableId": null,
                                "fileIdsStable": true,
                                "case": "insensitive",
                                "normalization": "insensitive",
                            },
                            "fileId": null,
                        },
                        "sizeBytes": 2048,
                        "modifiedNs": "0",
                    },
                },
                "quality": "usable",
            },
        }),
        NOT_FOUND,
        asset,
    );
    shell.refuses(
        "pix_reopen_review",
        &json!({ "sessionId": session, "expectedGroupingRevision": 1 }),
        NOT_FOUND,
        session,
    );
}

#[test]
fn calibration_family_lists_the_queue_and_takes_reassign_arguments() {
    let shell = Shell::new();
    assert_eq!(
        shell.invoke("calibration_needs", &json!({})),
        Ok(json!([])),
        "nothing needs calibration"
    );
    let session = Uuid::new_v4();
    shell.refuses(
        "calibration_reassign",
        &json!({
            "sessionId": session,
            "kind": "dark",
            "input": { "form": "master", "masterId": Uuid::new_v4(), "revision": 1 },
            "expectedGeneration": 1,
            "cautions": [{ "caution": "rotation_warning", "degrees": "4" }],
        }),
        NOT_FOUND,
        session,
    );
    shell.refuses(
        "calibration_unassign",
        &json!({ "sessionId": session, "kind": "dark", "expectedGeneration": 1 }),
        NOT_FOUND,
        session,
    );
}

#[test]
fn output_family_takes_its_arguments() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    shell.refuses(
        "project_copy_to_output",
        &json!({
            "projectId": project,
            "source": unix_path("/tmp/master_dark.xisf"),
            "name": unix_path("master_dark.xisf"),
        }),
        NOT_FOUND,
        project,
    );
    shell.refuses("project_output_list", &json!({ "projectId": project }), NOT_FOUND, project);
}

#[test]
fn wrap_up_family_takes_its_arguments() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    shell.refuses("project_wrap_up_status", &json!({ "projectId": project }), NOT_FOUND, project);
    shell.refuses("project_close_status", &json!({ "projectId": project }), NOT_FOUND, project);
    shell.refuses(
        "project_close",
        &json!({ "request": { "projectId": project, "desiredRevision": 1, "archive": null } }),
        NOT_FOUND,
        project,
    );
    shell.refuses(
        "project_duplicate",
        &json!({ "request": {
            "projectId": project,
            "name": "M31 again",
            "sessions": [],
            "goals": true,
            "notes": false,
            "settings": true,
        } }),
        NOT_FOUND,
        project,
    );
}
/// Close status IPC accepts the Project argument and reports no archive before one is started.
#[test]
fn project_close_status_ipc_reads_an_open_project() {
    let shell = Shell::new();
    let project = shell.open_project();

    assert_eq!(shell.call("project_close_status", &json!({ "projectId": project })), Value::Null);
}

#[test]
fn calibration_pin_family_takes_confirm_and_no_arguments() {
    let shell = Shell::new();
    let session = Uuid::new_v4();
    shell.refuses(
        "calibration_confirm",
        &json!({ "sessionId": session, "kind": "flat", "expectedGeneration": 1 }),
        NOT_FOUND,
        session,
    );
    // No runs over many sessions in one transaction; the refusal names the
    // session it couldn't find as its identity.
    shell.refuses(
        "calibration_decline",
        &json!({ "sessions": [[session, 1]], "kind": "bias" }),
        NOT_FOUND,
        session,
    );
    // Reassign's offers are read for one kind of one known session.
    shell.refuses(
        "calibration_candidates",
        &json!({ "sessionId": session, "kind": "dark" }),
        NOT_FOUND,
        session,
    );
}

#[test]
fn hiding_and_restoring_a_master_name_the_master_they_refuse() {
    let shell = Shell::new();
    let master = Uuid::new_v4();
    shell.refuses("calibration_hide_master", &json!({ "masterId": master }), NOT_FOUND, master);
    shell.refuses("calibration_restore_master", &json!({ "masterId": master }), NOT_FOUND, master);
}

/// r2 of 9ofmg: the usage read behind Hide's confirmation counts every
/// version of the library master, so a Project on v2 shows when v1 is asked.
#[test]
fn master_use_counts_every_version_of_the_master() {
    let shell = Shell::new();
    let (v1, v2) = (shell.master(&dark_seed(1, 'a')), shell.master(&dark_seed(2, 'b')));
    let lone = shell.master(&dark_seed(3, 'c'));
    shell.call("calibration_add_master_version", &json!({ "masterId": v1, "versionId": v2 }));
    shell.project_using("Zeta", v2);
    shell.project_using("Alpha", v2);
    for asked in [v1, v2] {
        let used = shell.call("calibration_master_use", &json!({ "masterId": asked }));
        let names: Vec<&str> = used["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Alpha", "Zeta"], "{used}");
    }
    let unused = shell.call("calibration_master_use", &json!({ "masterId": lone }));
    assert_eq!(unused, json!({ "projects": [], "sessions": [] }));
    let unknown = Uuid::new_v4();
    shell.refuses("calibration_master_use", &json!({ "masterId": unknown }), NOT_FOUND, unknown);
}

#[test]
fn master_versions_name_the_master_they_refuse() {
    let shell = Shell::new();
    let (master, version) = (Uuid::new_v4(), Uuid::new_v4());
    shell.refuses("calibration_master_versions", &json!({ "masterId": master }), NOT_FOUND, master);
    shell.refuses(
        "calibration_add_master_version",
        &json!({ "masterId": master, "versionId": version }),
        NOT_FOUND,
        master,
    );
    // A master offered as a version of itself: the reason and the master it
    // names cross the wire, not English text.
    let error = shell.refusal(
        "calibration_add_master_version",
        &json!({ "masterId": master, "versionId": master }),
        LibraryErrorCode::InvalidInput,
        master,
    );
    assert_eq!(
        error["masterRefusal"],
        json!({ "reason": "self_version", "master": master, "projects": [] })
    );
}

/// The row of one adopted master (`adopted_masters`), for the refusals a
/// test reaches without a file adoption: the columns the checks read.
struct MasterSeed {
    kind: InputKind,
    observed: CaptureMetadata,
    sha: char,
    camera: Option<Uuid>,
    hidden: bool,
}

/// A dark of 2026-10-`day`: the settings a version must share are all known.
fn dark_seed(day: u8, sha: char) -> MasterSeed {
    let observed = CaptureMetadata {
        camera: Some("ASI2600MM".into()),
        binning_x: Some(1),
        binning_y: Some(1),
        width: Some(6248),
        height: Some(4176),
        exposure_seconds: Some(300.0),
        gain: Some(100.0),
        offset: Some(50),
        set_temperature_c: Some(-10.0),
        date_obs: Some(format!("2026-10-{day:02}T01:00:00")),
        ..CaptureMetadata::default()
    };
    MasterSeed { kind: InputKind::Dark, observed, sha, camera: None, hidden: false }
}

fn flat_seed(day: u8, sha: char, filter: &str, telescope: &str) -> MasterSeed {
    let mut seed = dark_seed(day, sha);
    seed.kind = InputKind::Flat;
    seed.observed.filter = Some(filter.into());
    seed.observed.telescope = Some(telescope.into());
    seed.observed.focal_length_mm = Some(250.0);
    seed
}

impl Shell {
    /// Insert `seed` as an adopted master; its id.
    fn master(&self, seed: &MasterSeed) -> Uuid {
        use sqlx::Connection as _;
        let (id, location, review) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let sha = seed.sha.to_string().repeat(64);
        let relative_path = NativePath::from_path(Path::new(&format!("masters/{id}.fits")));
        let fingerprint = ObservationFingerprint {
            identity: FileIdentity {
                volume: VolumeIdentity {
                    filesystem: "ext4".into(),
                    stable_id: Some("volume".into()),
                    file_ids_stable: true,
                    case: PathSensitivity::Sensitive,
                    normalization: PathSensitivity::Sensitive,
                },
                file_id: None,
            },
            size_bytes: 1,
            modified_ns: 0,
            content_sha256: Some(sha.clone()),
        };
        let provenance = MasterProvenance {
            review_id: review,
            source: ReviewedSource {
                asset_id: None,
                location_id: Some(location),
                offer: None,
                import: None,
                relative_path: relative_path.clone(),
                fingerprint: fingerprint.clone(),
                sha256: sha.clone(),
            },
            origin: MasterOrigin::Location {
                location_id: location,
                location_name: "Calibration".into(),
                relative_path,
            },
            adopted_at: "2026-10-20T00:00:00Z".into(),
            tool_output: None,
        };
        let classification = Classification { kind: seed.kind, master: None };
        let kind = serde_json::to_value(seed.kind).unwrap();
        let path_key = [&[0_u8][..], format!("masters/{id}.fits").as_bytes()].concat();
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(self.dir.path().join("catalog.sqlite"))
            .foreign_keys(false);
        tauri::async_runtime::block_on(async {
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(&options).await.unwrap();
            sqlx::query(
                "INSERT INTO adopted_masters (id, revision, kind, location_id, path_key, \
                 fingerprint, content_sha256, classification, observed, review_id, provenance, \
                 adopted_at, camera_id, camera_basis, hidden_at) \
                 VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, '2026-10-20T00:00:00Z', \
                 ?11, ?12, ?13)",
            )
            .bind(id.to_string())
            .bind(kind.as_str().unwrap())
            .bind(location.to_string())
            .bind(path_key)
            .bind(serde_json::to_string(&fingerprint).unwrap())
            .bind(&sha)
            .bind(serde_json::to_string(&classification).unwrap())
            .bind(serde_json::to_string(&seed.observed).unwrap())
            .bind(review.to_string())
            .bind(serde_json::to_string(&provenance).unwrap())
            .bind(seed.camera.map(|camera| camera.to_string()))
            .bind(seed.camera.map(|_| "confirmed"))
            .bind(seed.hidden.then_some("2026-10-21T00:00:00Z"))
            .execute(&mut conn)
            .await
            .unwrap();
        });
        id
    }

    /// A Project named `name` whose recorded snapshot pins `master` as a flat.
    fn project_using(&self, name: &str, master: Uuid) {
        use sqlx::Connection as _;
        let project = Uuid::new_v4();
        let snapshot = json!({
            "projectId": project,
            "appliedGeneration": null,
            "sessions": [{ "flat": { "masterId": master } }],
        });
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(self.dir.path().join("catalog.sqlite"));
        tauri::async_runtime::block_on(async {
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(&options).await.unwrap();
            sqlx::query(
                "INSERT INTO projects (id, name, revision, created_at, updated_at) \
                 VALUES (?1, ?2, 1, '2026-10-20', '2026-10-20')",
            )
            .bind(project.to_string())
            .bind(name)
            .execute(&mut conn)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
                 VALUES (?1, NULL, ?2, '2026-10-20')",
            )
            .bind(project.to_string())
            .bind(snapshot.to_string())
            .execute(&mut conn)
            .await
            .unwrap();
        });
    }

    /// `cmd` refused with `reason` naming `master` and the Projects `projects`.
    fn refused_master(
        &self,
        cmd: &str,
        args: &Value,
        reason: &str,
        master: Uuid,
        projects: &[&str],
    ) {
        let error = self.refusal(cmd, args, LibraryErrorCode::InvalidInput, master);
        assert_eq!(
            error["masterRefusal"],
            json!({ "reason": reason, "master": master, "projects": projects }),
            "{cmd} {args}"
        );
    }

    fn add_version(&self, master: Uuid, version: Uuid, reason: &str, named: Uuid) {
        let args = json!({ "masterId": master, "versionId": version });
        self.refused_master("calibration_add_master_version", &args, reason, named, &[]);
    }
}

/// 0paqm: each refusal of Add version and Hide crosses IPC as its reason code
/// and the master it names (the record or the candidate, by which one is at
/// fault), not as English text.
#[test]
fn master_version_refusals_cross_ipc_as_reason_and_master() {
    let shell = Shell::new();
    let record = shell.master(&dark_seed(1, 'a'));
    let other = shell.master(&dark_seed(2, 'b'));
    let third = shell.master(&dark_seed(3, 'c'));

    // Both ends of a refused call differ, so each reason names the right side.
    let versioned = shell
        .call("calibration_add_master_version", &json!({ "masterId": record, "versionId": other }));
    assert_eq!(versioned.as_array().map(Vec::len), Some(2), "{versioned}");
    shell.add_version(other, third, "already_a_version", other);
    shell.add_version(third, record, "has_versions", record);
    shell.add_version(third, other, "has_versions", other);

    let hidden = shell.master(&MasterSeed { hidden: true, ..dark_seed(4, 'd') });
    shell.add_version(hidden, third, "hidden", hidden);
    shell.add_version(third, hidden, "hidden", hidden);

    let twin = shell.master(&dark_seed(5, 'c'));
    shell.add_version(third, twin, "duplicate", twin);

    let flat = shell.master(&flat_seed(6, 'e', "Ha", "RedCat"));
    shell.add_version(third, flat, "kind_differs", flat);
    let flat_oiii = shell.master(&flat_seed(6, 'f', "OIII", "RedCat"));
    shell.add_version(flat, flat_oiii, "channel_differs", flat_oiii);
    let flat_train = shell.master(&flat_seed(6, '1', "Ha", "Other"));
    shell.add_version(flat, flat_train, "optical_train_differs", flat_train);

    let mut other_camera = dark_seed(7, '2');
    other_camera.observed.camera = Some("ASI294MM".into());
    let other_camera = shell.master(&other_camera);
    shell.add_version(third, other_camera, "camera_differs", other_camera);
    let mut warm = dark_seed(7, '3');
    warm.observed.gain = Some(200.0);
    let warm = shell.master(&warm);
    shell.add_version(third, warm, "settings_differ", warm);

    let mut undated = dark_seed(8, '4');
    undated.observed.date_obs = None;
    let undated = shell.master(&undated);
    shell.add_version(undated, third, "no_capture_date", undated);
    shell.add_version(third, undated, "no_capture_date", undated);

    // Hide: a hidden master, and a master a Project uses with its names.
    shell.refused_master(
        "calibration_hide_master",
        &json!({ "masterId": hidden }),
        "already_hidden",
        hidden,
        &[],
    );
    let used = shell.master(&dark_seed(9, '5'));
    shell.project_using("Zeta", used);
    shell.project_using("Alpha", used);
    shell.refused_master(
        "calibration_hide_master",
        &json!({ "masterId": used }),
        "used_by_project",
        used,
        &["Alpha", "Zeta"],
    );
}

/// 0paqm: a camera refusal names the master whose camera is unresolved, from
/// either side of the call.
#[test]
fn camera_ambiguous_refusal_names_the_unresolved_master() {
    let shell = Shell::new();
    let camera = |alias: &str| Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM".into(),
        alias: Some(alias.into()),
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let cameras = tauri::async_runtime::block_on(
        shell.library().catalog().save_cameras(&[camera("First"), camera("Second")]),
    )
    .expect("two cameras of one model");
    let ambiguous = shell.master(&dark_seed(1, 'a'));
    let other_ambiguous = shell.master(&dark_seed(2, 'b'));
    let confirmed = shell.master(&MasterSeed { camera: Some(cameras[0].id), ..dark_seed(3, 'c') });
    shell.add_version(ambiguous, confirmed, "camera_ambiguous", ambiguous);
    shell.add_version(confirmed, ambiguous, "camera_ambiguous", ambiguous);
    shell.add_version(ambiguous, other_ambiguous, "camera_ambiguous", ambiguous);
}

#[test]
fn project_group_removal_and_view_settings_take_their_arguments() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    shell.refuses(
        "project_remove_group",
        &json!({ "projectId": project, "expectedRevision": 1, "groupId": Uuid::new_v4() }),
        NOT_FOUND,
        project,
    );
    // An absolute processing location of this OS, so the request is valid and
    // only the unknown Project refuses it. Not under the temp folder: on macOS
    // that is under `/var`, a system folder the Project folder guard refuses.
    let parent = native_path(&std::env::current_dir().unwrap().join("processing"));
    let settings = |group: &str, panel: &str| {
        json!({
            "projectId": project,
            "expectedRevision": 1,
            "settings": {
                "mode": "copies",
                "keywords": { "group": group, "panel": panel },
                "profileId": null,
                "parent": parent,
            },
        })
    };
    shell.refuses("project_set_view_settings", &settings("GROUP", "PANEL"), NOT_FOUND, project);
    // Keywords decode as any string (STO-IMP-FR-09): two that read the same
    // reach the handler, which checks them on save, after it finds the
    // Project. The WBPP refusal is tested against the stored Project in
    // `persistence-library`'s `workflow_settings` tests.
    shell.refuses("project_set_view_settings", &settings("PANEL", "panel"), NOT_FOUND, project);
}

#[test]
fn wrap_up_record_family_reopens_a_step_and_reads_the_closed_snapshot() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    shell.refuses(
        "project_reopen_wrap_up_step",
        &json!({ "projectId": project, "step": "trash" }),
        NOT_FOUND,
        project,
    );
    assert_eq!(
        shell.invoke("project_closed_snapshot", &json!({ "projectId": project })),
        Ok(Value::Null),
        "a Project that never closed has no snapshot"
    );
}

/// The archive destinations and their Default (STO-FR-06, J28 S1a): no
/// Default at first, a refused change names what it refused and leaves the
/// settings untouched.
#[test]
fn archive_destinations_family_takes_its_arguments() {
    let shell = Shell::new();
    assert_eq!(shell.call("archive_destinations", &json!({})), json!([]));
    let unknown = Uuid::new_v4();
    shell.refuses(
        "archive_default_set",
        &json!({ "location": unknown, "expectedRevision": 0 }),
        NOT_FOUND,
        unknown,
    );
    shell.refuses(
        "archive_default_set",
        &json!({ "location": null, "expectedRevision": 3 }),
        LibraryErrorCode::Conflict,
        persistence_library::WORKFLOW_SETTINGS_ID,
    );
    let cleared =
        shell.call("archive_default_set", &json!({ "location": null, "expectedRevision": 0 }));
    assert_eq!(cleared["revision"], json!(1), "{cleared}");
    assert_eq!(cleared["settings"]["storage"]["defaultArchive"], Value::Null, "{cleared}");
}

#[test]
fn sessions_archive_family_takes_its_arguments() {
    let shell = Shell::new();
    let destination = Uuid::new_v4();
    let session = Uuid::new_v4();
    shell.refuses(
        "sessions_archive_review",
        &json!({ "sessions": [session], "destination": destination }),
        NOT_FOUND,
        destination,
    );
    shell.refuses(
        "sessions_archive",
        &json!({ "selection": {
            "destination": destination,
            "sessions": [session],
            "digest": "0".repeat(64),
        } }),
        NOT_FOUND,
        destination,
    );
    let storage = Uuid::new_v4();
    shell.refuses(
        "archive_retry",
        &json!({ "request": {
            "storageOperationId": storage,
            "seq": 0,
            "itemRevision": 1,
        } }),
        NOT_FOUND,
        storage,
    );
}

#[test]
fn library_cleanup_family_takes_its_arguments() {
    let shell = Shell::new();
    let review =
        shell.invoke("library_cleanup_review", &json!({})).expect("an empty library reviews");
    assert_eq!(review["groups"].as_array().map(Vec::len), Some(2), "{review}");
    assert_eq!(review["groups"][0]["group"], "rejected_frames");
    assert_eq!(review["groups"][1]["group"], "duplicate_copies");
    let refused = shell
        .invoke(
            "library_cleanup",
            &json!({ "request": { "digest": "0".repeat(64), "selected": [] } }),
        )
        .expect_err("a review that never was moved");
    assert_eq!(refused["code"], "conflict", "{refused}");
}

#[test]
fn view_previous_family_lists_leftovers_and_takes_a_resolution() {
    let shell = Shell::new();
    let project = Uuid::new_v4();
    assert_eq!(
        shell.invoke("project_previous_items", &json!({ "projectId": project })),
        Ok(json!([])),
        "nothing waits in View (previous)/"
    );
    let review = |resolution: &str| {
        json!({
            "projectId": project,
            "path": unix_path("View (previous)/notes.txt"),
            "resolution": resolution,
        })
    };
    shell.refuses("project_review_previous_item", &review("kept"), NOT_FOUND, project);
    // Pending is the state the catalog records a leftover in; no client sets it.
    let pending =
        shell.invoke("project_review_previous_item", &review("pending")).expect_err("pending");
    assert!(pending.is_string(), "Tauri refuses a pending review itself: {pending}");
}

#[test]
fn clean_up_family_reviews_and_records_the_step() {
    let shell = Shell::new();
    let unknown = Uuid::new_v4();
    shell.refuses("project_clean_up_review", &json!({ "projectId": unknown }), NOT_FOUND, unknown);
    shell.refuses(
        "project_clean_up",
        &json!({ "request": {
            "projectId": unknown,
            "desiredRevision": 1,
            "generation": null,
            "digest": "",
            "selected": [unix_path("View/Lights/frame.fits")],
        } }),
        NOT_FOUND,
        unknown,
    );

    let project = shell.open_project();
    let (review, report) = clean_up_nothing(&shell, project);
    assert_eq!(review["projectId"], json!(project), "{review}");
    assert_eq!(review["entries"], json!([]), "a Project with no View offers nothing: {review}");
    assert_eq!(report["record"]["step"], "clean_up", "{report}");
    assert_eq!(report["record"]["outcome"], "finished", "nothing was offered: {report}");
    assert_eq!((&report["results"], &report["viewRemoved"]), (&json!([]), &json!(false)));
}

#[test]
fn trash_family_reviews_and_records_the_step() {
    let shell = Shell::new();
    let unknown = Uuid::new_v4();
    shell.refuses("project_trash_review", &json!({ "projectId": unknown }), NOT_FOUND, unknown);
    let trash = |project: Uuid, digest: &Value| {
        json!({ "request": {
            "projectId": project,
            "digest": digest,
            "ticked": ["processing_files"],
        } })
    };
    let stale = json!("0".repeat(64));
    shell.refuses("project_wrap_up_trash", &trash(unknown, &stale), NOT_FOUND, unknown);

    let project = shell.open_project();
    clean_up_nothing(&shell, project);
    let review =
        shell.invoke("project_trash_review", &json!({ "projectId": project })).expect("review");
    let groups: Vec<&Value> =
        review["groups"].as_array().expect("rows").iter().map(|row| &row["group"]).collect();
    assert_eq!(groups, ["rejected_frames", "processing_files", "duplicate_copies"], "{review}");
    // The digest is the proof the user saw this sheet.
    shell.refuses(
        "project_wrap_up_trash",
        &trash(project, &stale),
        LibraryErrorCode::Conflict,
        project,
    );
    let report =
        shell.invoke("project_wrap_up_trash", &trash(project, &review["digest"])).expect("trash");
    assert_eq!(report["record"]["step"], "trash", "{report}");
    assert_eq!(report["record"]["outcome"], "finished", "nothing was offered: {report}");
    assert_eq!((&report["moved"], &report["refused"]), (&json!([]), &json!([])));
}

#[test]
fn wrap_up_archive_review_family_lays_out_for_a_destination() {
    let shell = Shell::new();
    let archive = tempfile::tempdir().expect("archive root");
    let destination = shell.destination(archive.path());
    let unknown = Uuid::new_v4();
    let asked = |project: Uuid, at: Uuid| json!({ "projectId": project, "destination": at });
    shell.refuses(
        "project_wrap_up_archive_review",
        &asked(unknown, destination),
        NOT_FOUND,
        unknown,
    );

    let project = shell.open_project();
    // An unknown destination also names the Project the review was for.
    shell.refuses(
        "project_wrap_up_archive_review",
        &asked(project, Uuid::new_v4()),
        NOT_FOUND,
        project,
    );
    let review = shell
        .invoke("project_wrap_up_archive_review", &asked(project, destination))
        .expect("review");
    assert_eq!(
        (&review["projectId"], &review["destination"]),
        (&json!(project), &json!(destination))
    );
    assert_eq!(review["sessions"], json!([]), "the Project holds no session: {review}");
    assert!(review["digest"].as_str().is_some_and(|digest| digest.len() == 64), "{review}");
}

/// The library's workflow settings (D-W114; CAL-FR-15, J36 S8):
/// the defaults at revision 0, a save of non-defaults with its expected
/// revision, a stale save refused naming the settings, and an invalid one
/// refused naming the settings and the field that failed. The Moon curves
/// are the library planning criteria (D-W175): the document carries no
/// `moonAvoidance`, and a save naming it is refused with nothing stored.
#[test]
fn workflow_settings_family_reads_and_saves_with_revisions() {
    let shell = Shell::new();
    let settings = persistence_library::WORKFLOW_SETTINGS_ID;
    let read = shell.call("workflow_settings_get", &json!({}));
    assert_eq!(read["revision"], json!(0), "{read}");
    assert_eq!(read["settings"]["viewMode"], json!("symlinks"));
    assert_eq!(read["settings"]["calibration"]["keepRawFrames"], json!(false));
    assert_eq!(read["settings"]["calibration"]["oldMasterAfterDays"], json!(90));
    assert!(read["settings"].get("moonAvoidance").is_none(), "{read}");

    let mut changed = read["settings"].clone();
    changed["viewMode"] = json!("copies");
    changed["calibration"] = json!({"keepRawFrames": true, "oldMasterAfterDays": 30});
    let saved =
        shell.call("workflow_settings_save", &json!({"settings": changed, "expectedRevision": 0}));
    assert_eq!(saved, json!({"settings": changed, "revision": 1}));
    assert_eq!(shell.call("workflow_settings_get", &json!({})), saved);

    shell.refuses(
        "workflow_settings_save",
        &json!({"settings": changed, "expectedRevision": 0}),
        LibraryErrorCode::Conflict,
        settings,
    );
    let mut invalid = changed.clone();
    invalid["calibration"]["oldMasterAfterDays"] = json!(0);
    let refused = shell.refusal(
        "workflow_settings_save",
        &json!({"settings": invalid, "expectedRevision": 1}),
        LibraryErrorCode::InvalidInput,
        settings,
    );
    assert_eq!(refused["field"], json!("calibration.oldMasterAfterDays"), "{refused}");
    assert_eq!(shell.call("workflow_settings_get", &json!({})), saved, "nothing else stored");

    let criteria = shell.call("planning_library_criteria", &json!({}));
    let mut moon = changed.clone();
    moon["moonAvoidance"] = criteria["criteria"]["moon"].clone();
    moon["moonAvoidance"]["Ha"] = json!({"distanceDeg": 45.0, "widthDays": 5.0});
    let refused = shell.refusal(
        "workflow_settings_save",
        &json!({"settings": moon, "expectedRevision": 1}),
        LibraryErrorCode::InvalidInput,
        settings,
    );
    assert_eq!(refused["field"], json!("moonAvoidance"), "{refused}");
    assert_eq!(shell.call("workflow_settings_get", &json!({})), saved, "nothing stored");
    assert_eq!(shell.call("planning_library_criteria", &json!({})), criteria, "no Moon write");
}

/// The Target lookup provider (064 LIB-FR-13): online off with CDS Sesame at
/// revision 0, a save under its revision, a stale save refused naming the
/// setting, and an unknown provider refused with nothing stored.
#[test]
fn lookup_provider_family_reads_and_saves_with_revisions() {
    let shell = Shell::new();
    let id = persistence_library::LOOKUP_PROVIDER_ID;
    let read = shell.call("lookup_provider_get", &json!({}));
    assert_eq!(read, json!({"settings": {"online": false, "provider": "sesame"}, "revision": 0}));

    let chosen = json!({"online": true, "provider": "simbad"});
    let saved =
        shell.call("lookup_provider_save", &json!({"settings": chosen, "expectedRevision": 0}));
    assert_eq!(saved, json!({"settings": chosen, "revision": 1}));
    assert_eq!(shell.call("lookup_provider_get", &json!({})), saved);

    shell.refuses(
        "lookup_provider_save",
        &json!({"settings": chosen, "expectedRevision": 0}),
        LibraryErrorCode::Conflict,
        id,
    );
    assert_eq!(shell.call("lookup_provider_get", &json!({})), saved, "nothing else stored");

    let unknown = json!({"online": true, "provider": "ned"});
    shell
        .invoke("lookup_provider_save", &json!({"settings": unknown, "expectedRevision": 1}))
        .expect_err("an unknown provider is refused");
    assert_eq!(shell.call("lookup_provider_get", &json!({})), saved, "the refusal stores nothing");
}

/// First-run setup state (064 LIB-FR-01, LIB-FR-27): a new library reads not
/// started, Set up later defers it, finishing finishes it, Set up later never
/// undoes that, and the state survives a restart.
#[test]
fn setup_state_moves_forward_on_each_exit_and_survives_a_restart() {
    let shell = Shell::new();
    assert_eq!(shell.call("library_setup_state", &json!({})), json!("not_started"));
    assert_eq!(
        shell.call("library_leave_setup", &json!({"exit": "defer"})),
        json!({"state": "deferred", "firstExit": true})
    );
    assert_eq!(shell.call("library_setup_state", &json!({})), json!("deferred"));

    let shell = shell.restart();
    assert_eq!(
        shell.call("library_setup_state", &json!({})),
        json!("deferred"),
        "deferred survives"
    );
    let refused = shell
        .invoke("library_leave_setup", &json!({"exit": "finish"}))
        .expect_err("finishing without a Captures location is refused");
    assert_eq!(refused["code"], json!("invalid_input"), "{refused}");
    assert_eq!(shell.call("library_setup_state", &json!({})), json!("deferred"));
    let captures = tempfile::tempdir().expect("temp dir");
    shell.destination(captures.path());
    assert_eq!(
        shell.call("library_leave_setup", &json!({"exit": "finish"})),
        json!({"state": "finished", "firstExit": false})
    );
    assert_eq!(
        shell.call("library_leave_setup", &json!({"exit": "defer"})),
        json!({"state": "finished", "firstExit": false})
    );

    let shell = shell.restart();
    assert_eq!(
        shell.call("library_setup_state", &json!({})),
        json!("finished"),
        "finished survives"
    );
}

/// A rig version saved over library IPC selects its telescope and reducer
/// records by id and reads back with both; neither record can then be
/// deleted over IPC, and the refused deletes change no rig version.
#[test]
fn a_rig_version_selects_its_telescope_and_reducer_by_id_over_ipc() {
    let shell = Shell::new();
    let (_, _, rig) = shell.open_project_details();
    let telescope = shell.call(
        "library_save_telescope",
        &json!({ "input": { "id": null, "name": "RedCat 51", "focalLengthMm": 250.0 }, "expectedRevision": null, "submissionId": Uuid::new_v4() }),
    );
    let reducer = shell.call(
        "library_save_reducer",
        &json!({ "input": { "id": null, "name": "0.8x", "factor": 0.8 }, "expectedRevision": null, "submissionId": Uuid::new_v4() }),
    );
    let version = json!({
        "id": Uuid::new_v4(),
        "rigId": rig,
        "validFrom": "2026-10-01",
        "optics": {
            "cameraId": null,
            "telescopeId": telescope["id"],
            "focalLengthMm": null,
            "reducerId": reducer["id"],
        },
        "rotator": "absent",
    });
    let added = shell.call("library_add_rig_version", &json!({ "version": version }));
    assert_eq!(added, version);
    let versions = json!({ "rigId": rig });
    assert_eq!(shell.call("library_list_rig_versions", &versions), json!([version]));

    let telescope_id: Uuid = serde_json::from_value(telescope["id"].clone()).unwrap();
    let reducer_id: Uuid = serde_json::from_value(reducer["id"].clone()).unwrap();
    shell.refuses(
        "library_delete_telescope",
        &json!({ "telescopeId": telescope_id, "expectedRevision": telescope["revision"] }),
        LibraryErrorCode::InvalidInput,
        telescope_id,
    );
    shell.refuses(
        "library_delete_reducer",
        &json!({ "reducerId": reducer_id, "expectedRevision": reducer["revision"] }),
        LibraryErrorCode::InvalidInput,
        reducer_id,
    );
    assert_eq!(shell.call("library_list_rig_versions", &versions), json!([version]));
    assert_eq!(shell.call("library_list_telescopes", &json!({})), json!([telescope]));
    assert_eq!(shell.call("library_list_reducers", &json!({})), json!([reducer]));
}

/// Camera IPC accepts one create, one revision-checked edit and refuses stale or invalid saves.
#[test]
fn library_save_camera_uses_camera_revisions_and_validation() {
    let shell = Shell::new();
    let camera = Uuid::new_v4();
    let args = |id: Option<Uuid>, model: &str, expected_revision: Option<u64>| {
        json!({
            "input": {
                "id": id,
                "model": model,
                "alias": null,
                "noDarks": false,
                "noBias": false,
            },
            "expectedRevision": expected_revision,
            "submissionId": Uuid::new_v4(),
        })
    };

    let created = shell.call("library_save_camera", &args(Some(camera), "ASI533MC", None));
    assert_eq!(created["id"], json!(camera));
    assert_eq!(created["revision"], json!(1));

    let edited = shell.call("library_save_camera", &args(Some(camera), "ASI533MC Pro", Some(1)));
    assert_eq!(edited["model"], json!("ASI533MC Pro"));
    assert_eq!(edited["revision"], json!(2));
    shell.refuses(
        "library_save_camera",
        &args(Some(camera), "Stale Model", Some(1)),
        LibraryErrorCode::Conflict,
        camera,
    );
    let invalid_id = Uuid::new_v4();
    let invalid_model = shell.refusal(
        "library_save_camera",
        &args(Some(invalid_id), "  ", None),
        LibraryErrorCode::InvalidInput,
        invalid_id,
    );
    assert_eq!(invalid_model["field"], json!("model"), "{invalid_model}");
    let blank_alias_id = Uuid::new_v4();
    let mut blank_alias = args(Some(blank_alias_id), "ASI2600MM", None);
    blank_alias["input"]["alias"] = json!("  ");
    let blank_alias = shell.refusal(
        "library_save_camera",
        &blank_alias,
        LibraryErrorCode::InvalidInput,
        blank_alias_id,
    );
    assert_eq!(blank_alias["field"], json!("alias"), "{blank_alias}");
    let missing_id = shell
        .invoke("library_save_camera", &args(None, "Missing id", Some(1)))
        .expect_err("an edit without an id is refused");
    assert_eq!(missing_id["code"], json!(LibraryErrorCode::InvalidInput));
    assert_eq!(missing_id["identity"], Value::Null);
    let saved = shell.call("library_save_camera", &args(Some(camera), "ASI533MC Pro", Some(2)));
    assert_eq!(saved["model"], json!("ASI533MC Pro"));
    assert_eq!(saved["revision"], json!(3));
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let mut first_args = args(Some(first), "ASI2600MM", None);
    first_args["input"]["alias"] = json!("Shared alias");
    shell.call("library_save_camera", &first_args);
    let mut second_args = args(Some(second), "ASI533MC", None);
    second_args["input"]["alias"] = json!("shared ALIAS");
    let refusal =
        shell.refusal("library_save_camera", &second_args, LibraryErrorCode::InvalidInput, second);
    assert_eq!(refusal["field"], json!("alias"), "{refusal}");
    assert_eq!(refusal["identity"], json!(second), "{refusal}");

    let stored_without_alias = Uuid::new_v4();
    shell.call("library_save_camera", &args(Some(stored_without_alias), "ASI6200MM", None));
    let aliased_request = Uuid::new_v4();
    let mut aliased_args = args(Some(aliased_request), "ASI6200MM", None);
    aliased_args["input"]["alias"] = json!("Mono");
    let refusal = shell.refusal(
        "library_save_camera",
        &aliased_args,
        LibraryErrorCode::InvalidInput,
        aliased_request,
    );
    assert_eq!(refusal["field"], json!("alias"), "{refusal}");
    assert_eq!(refusal["identity"], json!(aliased_request), "{refusal}");
}

/// An edit that leaves a camera's kind and sensor geometry out keeps them;
/// an edit that sends one of them as `null` clears that one alone, and the
/// two edits are different requests to a reused submission id.
#[test]
fn library_save_camera_keeps_omitted_geometry_and_clears_null() {
    let shell = Shell::new();
    let camera = Uuid::new_v4();
    let created = shell.call(
        "library_save_camera",
        &json!({
            "input": {
                "id": camera, "model": "ASI2600MM", "alias": null,
                "noDarks": false, "noBias": false,
                "colorKind": "mono", "pixelSizeUm": 3.76,
                "sensorWidthPx": 6248, "sensorHeightPx": 4176,
            },
            "expectedRevision": null,
            "submissionId": Uuid::new_v4(),
        }),
    );
    assert_eq!(created["colorKind"], json!("mono"), "{created}");

    let alias_only = Uuid::new_v4();
    let edit = |submission: Uuid| {
        json!({
            "input": {
                "id": camera, "model": "ASI2600MM", "alias": "Main",
                "noDarks": false, "noBias": false,
            },
            "expectedRevision": 1,
            "submissionId": submission,
        })
    };
    let renamed = shell.call("library_save_camera", &edit(alias_only));
    assert_eq!(renamed["alias"], json!("Main"));
    assert_eq!(renamed["colorKind"], json!("mono"), "{renamed}");
    assert_eq!(renamed["pixelSizeUm"], json!(3.76), "{renamed}");
    assert_eq!(renamed["sensorWidthPx"], json!(6248), "{renamed}");
    assert_eq!(renamed["sensorHeightPx"], json!(4176), "{renamed}");

    let mut cleared_args = edit(Uuid::new_v4());
    cleared_args["expectedRevision"] = json!(2);
    cleared_args["input"]["pixelSizeUm"] = Value::Null;
    let cleared = shell.call("library_save_camera", &cleared_args);
    assert_eq!(cleared["pixelSizeUm"], Value::Null, "{cleared}");
    assert_eq!(cleared["colorKind"], json!("mono"), "{cleared}");
    assert_eq!(cleared["sensorWidthPx"], json!(6248), "{cleared}");
    assert_eq!(cleared["sensorHeightPx"], json!(4176), "{cleared}");
    assert_eq!(cleared["revision"], json!(3));
    let listed = shell.call("library_list_cameras", &json!({}));
    assert_eq!(listed, json!([cleared]));

    // The alias-only edit's submission id, reused with an explicit clear, is
    // a different request, so it is not answered with the first receipt.
    let mut reused = edit(alias_only);
    reused["input"]["pixelSizeUm"] = Value::Null;
    let error = shell.invoke("library_save_camera", &reused).expect_err("a changed request");
    assert_eq!(error["code"], json!(LibraryErrorCode::InvalidInput), "{error}");
}

/// A standalone create sent with `id: null` mints its record id on each call,
/// so only the submission id tells a retry from a new submit: the same
/// submission sent again is one telescope and answers the recorded one, a
/// fresh submit with equal fields is a second, and the id sent with another
/// request is refused.
#[test]
fn a_repeated_create_over_ipc_is_one_record_and_a_fresh_one_is_two() {
    let shell = Shell::new();
    let submission = Uuid::new_v4();
    let request = |submission: Uuid, name: &str| {
        json!({
            "input": { "id": null, "name": name, "focalLengthMm": 250.0 },
            "expectedRevision": null,
            "submissionId": submission,
        })
    };
    let first = shell.call("library_save_telescope", &request(submission, "RedCat 51"));
    let again = shell.call("library_save_telescope", &request(submission, "RedCat 51"));
    assert_eq!(again, first, "the retry answers the recorded telescope");
    let listed = shell.call("library_list_telescopes", &json!({}));
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
    shell.call("library_save_telescope", &request(Uuid::new_v4(), "RedCat 51"));
    let listed = shell.call("library_list_telescopes", &json!({}));
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "a fresh submit is a second record");
    let refused = shell
        .invoke("library_save_telescope", &request(submission, "Esprit 100"))
        .expect_err("a reused submission id is refused");
    assert_eq!(refused["code"], json!("invalid_input"), "{refused}");
}

#[test]
fn library_data_location_returns_the_native_catalog_directory() {
    let shell = Shell::new();
    let actual = shell.call("library_data_location", &json!({}));
    assert_eq!(actual, native_path(shell.dir.path()));
}

/// Spec 064 LIB-FR-01: the chooser lists a folder's entries by kind and
/// refuses a path through a link.
#[test]
fn library_browse_folder_lists_entries_and_refuses_relative_paths() {
    let shell = Shell::new();
    // Resolved: on macOS the temporary directory sits below `/var`, a link,
    // which browsing refuses to pass.
    let dir = if cfg!(windows) {
        shell.dir.path().to_path_buf()
    } else {
        std::fs::canonicalize(shell.dir.path()).unwrap()
    };
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a.fits"), b"x").unwrap();
    let listing = shell.call("library_browse_folder", &json!({ "path": native_path(&dir) }));
    assert_eq!(listing["denied"], json!(false), "{listing}");
    let kinds: Vec<_> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["name"].clone(), entry["kind"].clone()))
        .collect();
    assert!(kinds.contains(&(json!("sub"), json!("folder"))), "{kinds:?}");
    assert!(kinds.contains(&(json!("a.fits"), json!("file"))), "{kinds:?}");
    let relative = shell
        .invoke("library_browse_folder", &json!({ "path": native_path(Path::new("sub")) }))
        .expect_err("a relative path is refused");
    assert_eq!(relative["code"], json!(LibraryErrorCode::InvalidInput), "{relative}");
    let roots = shell.call("library_browse_roots", &json!({}));
    assert_ne!(roots.as_array().unwrap().len(), 0, "{roots}");
}

/// Home Status (PRJ-FR-17 section 4): an online location carries its
/// volume's free and used space and low-space flag; an offline one reads
/// unknown.
#[test]
fn library_list_locations_carries_the_volume_free_space_until_offline() {
    let shell = Shell::new();
    let root = shell.dir.path().join("Captures");
    std::fs::create_dir_all(&root).expect("captures root");
    let id = shell.destination(&root);
    let location = |listed: &Value| {
        let state = listed
            .as_array()
            .and_then(|states| states.iter().find(|state| state["location"]["id"] == json!(id)))
            .unwrap_or_else(|| panic!("the location is listed: {listed}"));
        let location = &state["location"];
        (location["freeBytes"].clone(), location["usedBytes"].clone(), location["lowSpace"].clone())
    };
    let (free, used, low) = location(&shell.call("library_list_locations", &json!({})));
    assert!(free.is_u64() && used.is_u64() && low.is_boolean(), "online: {free} {used} {low}");

    let library = shell.library();
    tauri::async_runtime::block_on(library.catalog().mark_location_unavailable(
        id,
        platevault_core::Availability::Offline,
        "ejected",
    ))
    .expect("mark offline");
    let (free, used, low) = location(&shell.call("library_list_locations", &json!({})));
    assert_eq!(
        (free, used, low),
        (Value::Null, Value::Null, Value::Null),
        "offline is unknown, never zero"
    );
}

/// LIB-FR-21, LIB-FR-06: Settings › Locations reads each location's frame count
/// and footprint and its unread folders from the library: a registered location
/// no scan read lists zero frames and bytes and no unread folder.
#[test]
fn library_reads_each_location_footprint_and_unread_folders() {
    let shell = Shell::new();
    let root = shell.dir.path().join("Captures");
    std::fs::create_dir_all(&root).expect("captures root");
    let id = shell.destination(&root);
    let listed = shell.call("library_location_footprints", &json!({}));
    assert_eq!(listed, json!([{ "locationId": id, "frameCount": 0, "footprintBytes": 0 }]));
    assert_eq!(shell.call("library_unread_scopes", &json!({ "locationId": id })), json!([]));
}

/// PRJ-FR-17 item 4: the low-space share is `storage.lowSpacePercent` of the
/// workflow settings, 10 by default, and `library_list_locations` probes with
/// the saved one (core's tests pin the boundary against the volume); a share
/// outside 1 to 50 is refused naming the field with nothing stored.
#[test]
fn the_low_space_share_is_a_workflow_setting_library_list_locations_reads() {
    let shell = Shell::new();
    let root = shell.dir.path().join("Captures");
    std::fs::create_dir_all(&root).expect("captures root");
    let id = shell.destination(&root);
    let low = || {
        let listed = shell.call("library_list_locations", &json!({}));
        let state = listed
            .as_array()
            .and_then(|states| states.iter().find(|state| state["location"]["id"] == json!(id)))
            .unwrap_or_else(|| panic!("the location is listed: {listed}"))
            .clone();
        state["location"]["lowSpace"].as_bool().expect("an online location is probed")
    };
    let read = shell.call("workflow_settings_get", &json!({}));
    assert_eq!(
        read["settings"]["storage"],
        json!({"lowSpacePercent": 10, "defaultArchive": null}),
        "{read}"
    );

    let mut settings = read["settings"].clone();
    let mut flags = Vec::new();
    for (revision, percent) in [(0, 1), (1, 50)] {
        settings["storage"]["lowSpacePercent"] = json!(percent);
        let saved = shell.call(
            "workflow_settings_save",
            &json!({"settings": settings, "expectedRevision": revision}),
        );
        assert_eq!(saved["settings"]["storage"]["lowSpacePercent"], json!(percent), "{saved}");
        flags.push(low());
    }
    // A volume low under 1% of its capacity is also low under 50%.
    assert!(!flags[0] || flags[1], "low at 1% and at 50%: {flags:?}");

    let mut invalid = settings.clone();
    invalid["storage"]["lowSpacePercent"] = json!(51);
    let refused = shell.refusal(
        "workflow_settings_save",
        &json!({"settings": invalid, "expectedRevision": 2}),
        LibraryErrorCode::InvalidInput,
        persistence_library::WORKFLOW_SETTINGS_ID,
    );
    assert_eq!(refused["field"], json!("storage.lowSpacePercent"), "{refused}");
    let kept = shell.call("workflow_settings_get", &json!({}));
    assert_eq!(
        (kept["settings"]["storage"]["lowSpacePercent"].clone(), kept["revision"].clone()),
        (json!(50), json!(2))
    );
}

/// PLAN-TGT-FR-01/14: `targets_get` takes the Target and an optional list
/// context. An unsaved Target is refused scoped to its id; a saved one's row
/// says whether it is in My targets, and its context's rig gives it a Fit.
/// Built-in presets cross IPC as ids, with no English name or definition.
#[test]
fn targets_get_reads_one_saved_target_and_presets_cross_as_ids() {
    let shell = Shell::new();
    let unknown = Uuid::new_v4();
    shell.refuses("targets_get", &json!({ "targetId": unknown }), NOT_FOUND, unknown);

    let (_, target, rig) = shell.open_project_details();
    let detail = shell.call("targets_get", &json!({ "targetId": target, "context": null }));
    let row = &detail["row"];
    assert_eq!(row["target"]["id"], json!(target), "{detail}");
    assert_eq!((&row["inMyTargets"], &row["favourite"]), (&json!(true), &json!(false)), "{row}");
    assert_eq!(row["fit"], json!([]), "no rig by default: {row}");
    assert_eq!(detail["planningUnavailable"], "no_site", "{detail}");

    let context = json!({ "night": "2026-10-10", "rigs": { "kind": "rig", "equipmentId": rig } });
    let fitted = shell.call("targets_get", &json!({ "targetId": target, "context": context }));
    assert_eq!(fitted["row"]["fit"].as_array().map(Vec::len), Some(1), "{fitted}");
    let unknown_rig = json!({ "rigs": { "kind": "rig", "equipmentId": unknown } });
    shell.refuses(
        "targets_get",
        &json!({ "targetId": target, "context": unknown_rig }),
        NOT_FOUND,
        unknown,
    );

    let presets = shell.call("targets_presets_list", &json!({ "rigs": null }));
    let builtin = presets["builtin"].as_array().expect("built-in presets");
    assert!(!builtin.is_empty(), "{presets}");
    for info in builtin {
        let keys: Vec<&String> = info.as_object().expect("an object").keys().collect();
        assert_eq!(keys, ["preset"], "ids only: {info}");
    }
}

/// PRJ-FR-23 over IPC: a saved "Finish by" night reads back on its subject,
/// a stale revision is refused scoped to the Project and writes nothing, and
/// a Target visible all year gets no season window.
#[test]
fn subject_deadline_commands_take_their_wire_arguments() {
    let shell = Shell::new();
    let (project, target, _) = shell.open_project_details();
    let deadline = json!({ "kind": "finish_by", "night": "2026-12-24" });
    let saved = shell.call(
        "project_set_subject_deadline",
        &json!({
            "projectId": project,
            "expectedRevision": 1,
            "targetId": target,
            "deadline": deadline,
        }),
    );
    assert_eq!(saved["revision"], json!(2));
    assert_eq!(saved["subjects"][0]["deadline"], deadline, "{saved}");
    let read = shell.call("project_get", &json!({ "projectId": project }));
    assert_eq!(read["subjects"][0]["deadline"], deadline, "{read}");

    let stale = json!({
        "projectId": project,
        "expectedRevision": 1,
        "targetId": target,
        "deadline": null,
    });
    let error = shell.refusal("project_set_subject_deadline", &stale, CONFLICT, project);
    assert_eq!(error["currentRevision"], json!(2), "{error}");
    let read = shell.call("project_get", &json!({ "projectId": project }));
    assert_eq!(read["subjects"][0]["deadline"], deadline, "the stale write cleared nothing");

    let polar = shell.all_year_target();
    let window = shell.call("target_season_window", &json!({ "targetId": polar }));
    assert_eq!(window, Value::Null, "visible all year: no season window");
}

impl Shell {
    /// A default site with astronomical darkness on every night, and a saved
    /// user Target near the pole, up on all of them.
    fn all_year_target(&self) -> Uuid {
        let library = self.library();
        tauri::async_runtime::block_on(async move {
            let input = SiteInput {
                name: "South".into(),
                latitude_deg: 40.0,
                longitude_deg: 5.12,
                elevation_m: None,
                time_zone: "Europe/Amsterdam".into(),
                obstruction_floor_deg: None,
                bortle_class: None,
                sqm_override: None,
            };
            let site = library.save_site(None, None, &input).await.expect("site").site;
            let revision = library.catalog().list_sites().await.expect("sites").settings_revision;
            library.set_default_site(Some(site.id), revision).await.expect("default site");
            let candidate = user_target(&UserTargetInput {
                designation: "Near the pole".into(),
                aliases: Vec::new(),
                common_name: None,
                object_type: ObjectType::EmissionNebula,
                coordinates: Some(SkyCoordinates {
                    ra_deg: 37.95,
                    dec_deg: 89.26,
                    frame: ICRS_FRAME.into(),
                }),
            })
            .expect("user Target");
            library.catalog().save_target(&candidate, None).await.expect("save the Target");
            candidate.id
        })
    }
}
