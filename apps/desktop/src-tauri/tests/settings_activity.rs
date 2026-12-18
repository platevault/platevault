// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings saves and refused Closes reach Activity through their commands
//! (astro_plan-bsgbt, J10 S3, J12 S5): a committed change is one settings
//! edit with its value before and after, an unchanged save is none, a refusal
//! is one row whose reason is the refusal's code, never what the user typed.
//! Every row is durable (read back after a restart) and announced live.

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use desktop_shell::commands::project_wrap_up::WrapUpTrash;
use desktop_shell::commands::settings_activity::ACTIVITY_RECORDED_EVENT;
use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::library::Library;
use platevault_core::targets::TargetQuery;
use platevault_core::{
    AssociationState, ColorKind, Equipment, ProjectInput, Provenance, SubjectInput, TrashSupport,
    TrashUnsupported,
};
use serde_json::{json, Value};
use support::Ipc;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Listener, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

/// Everything the process logs, for the tests that read warnings.
static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

#[derive(Clone, Copy)]
struct LogSink;

impl std::io::Write for LogSink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogSink {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        *self
    }
}

/// The log so far; the first call installs the capturing subscriber.
fn log() -> String {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::fmt().with_writer(LogSink).with_ansi(false).finish(),
        )
        .expect("one subscriber");
    });
    String::from_utf8_lossy(&LOG.lock().expect("log")).into_owned()
}

/// Text no Activity row may hold once a save refuses it.
const MARKER: &str = "PRIVATE_MARKER_7f3a";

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
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), MoveRefused> {
        Err(format!("test Trash refuses {}", entry.display()).into())
    }
}

struct Shell {
    webview: WebviewWindow<MockRuntime>,
    app: tauri::App<MockRuntime>,
    dir: tempfile::TempDir,
    announced: Arc<Mutex<Vec<Value>>>,
}

impl Shell {
    fn new() -> Self {
        Self::over(tempfile::tempdir().expect("temp dir"))
    }

    fn restart(self) -> Self {
        let Self { webview, app, dir, .. } = self;
        drop(webview);
        drop(app);
        Self::over(dir)
    }

    fn over(dir: tempfile::TempDir) -> Self {
        let library =
            tauri::async_runtime::block_on(Library::open(&dir.path().join("catalog.sqlite"), None))
                .expect("open library");
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::naming::naming_get,
                desktop_shell::commands::naming::naming_save,
                desktop_shell::commands::naming::naming_restore_defaults,
                desktop_shell::commands::lookup_provider::lookup_provider_get,
                desktop_shell::commands::lookup_provider::lookup_provider_save,
                desktop_shell::commands::workflow_settings::workflow_settings_get,
                desktop_shell::commands::workflow_settings::workflow_settings_save,
                desktop_shell::commands::observing_plans::planning_reminder_lead_time,
                desktop_shell::commands::observing_plans::planning_save_reminder_lead_time,
                desktop_shell::commands::project_goals::project_get,
                desktop_shell::commands::project_wrap_up::project_close,
                desktop_shell::commands::library::activity_list_operations,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(library);
        app.manage(WrapUpTrash::new(Arc::new(NoTrash)));
        support::manage_runs(&app);
        let announced = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&announced);
        app.listen_any(ACTIVITY_RECORDED_EVENT, move |event| {
            let row: Value = serde_json::from_str(event.payload()).expect("row");
            sink.lock().expect("announced").push(row);
        });
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, app, dir, announced }
    }

    fn activity(&self) -> Vec<Value> {
        let rows = self.call(
            "activity_list_operations",
            &json!({ "locationId": null, "offset": 0, "limit": 50 }),
        );
        rows.as_array().expect("rows").clone()
    }

    fn announced(&self) -> Vec<Value> {
        self.announced.lock().expect("announced").clone()
    }

    /// An open Project on a saved seed Target and rig, holding no session.
    fn open_project(&self) -> Uuid {
        let library = Arc::clone(self.webview.state::<Arc<Library>>().inner());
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
            library.catalog().create_project(&input).await.expect("create the Project").id
        })
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

#[test]
fn a_refused_naming_template_leaves_its_text_in_no_activity_row() {
    let shell = Shell::new();
    let template = format!("{{{MARKER}}}/../{MARKER}");
    let refused = shell
        .invoke("naming_save", &json!({ "frameType": "light", "template": template }))
        .expect_err("an unknown token is refused");
    let code = refused["code"].clone();
    let announced = shell.announced();
    assert_eq!(announced.len(), 1, "the refusal is announced");

    let shell = shell.restart();
    let rows = shell.activity();
    assert_eq!(rows.len(), 1, "one row for one refusal: {rows:?}");
    let row = &rows[0];
    assert_eq!(row["id"], announced[0]["id"], "the event names the durable row Activity lists");
    assert_eq!(row["kind"], json!("refusal"));
    assert_eq!(row["action"], json!("naming_save"));
    assert_eq!(row["reasons"], json!([code]));
    assert_eq!(row["retry"], Value::Null, "the template is not kept to repeat");
    assert!(!row.to_string().contains(MARKER), "the row holds the template: {row}");
}

#[test]
fn a_committed_naming_change_is_one_edit_with_its_values_and_an_unchanged_save_is_none() {
    let shell = Shell::new();
    let before = shell.call("naming_get", &json!({}));
    let light = before
        .as_array()
        .expect("templates")
        .iter()
        .find(|saved| saved["frameType"] == json!("light"))
        .expect("light")["template"]
        .clone();
    let save = json!({ "frameType": "light", "template": "{target}/{filter}" });
    shell.call("naming_save", &save);
    shell.call("naming_save", &save);
    assert_eq!(shell.announced().len(), 1, "the edit alone is announced");

    let shell = shell.restart();
    let rows = shell.activity();
    assert_eq!(rows.len(), 1, "one edit, none for the unchanged save: {rows:?}");
    let row = &rows[0];
    assert_eq!(row["kind"], json!("settings_edit"));
    assert_eq!(row["status"], json!("succeeded"));
    assert_eq!(row["action"], json!("naming_save"));
    assert_eq!(row["subject"]["kind"], json!("settings"));
    let change = &row["change"];
    let parse = |text: &Value| -> Value {
        serde_json::from_str(text.as_str().expect("JSON text")).expect("JSON value")
    };
    assert_eq!(parse(&change["before"]), json!({ "frameType": "light", "template": light }));
    assert_eq!(
        parse(&change["after"]),
        json!({ "frameType": "light", "template": "{target}/{filter}" })
    );
}

#[test]
fn a_committed_lookup_change_is_one_edit_and_an_unchanged_save_is_none() {
    let shell = Shell::new();
    let saved = shell.call("lookup_provider_get", &json!({}));
    let settings = json!({ "online": true, "provider": "simbad" });
    let first = shell.call(
        "lookup_provider_save",
        &json!({ "settings": settings, "expectedRevision": saved["revision"] }),
    );
    shell.call(
        "lookup_provider_save",
        &json!({ "settings": settings, "expectedRevision": first["revision"] }),
    );

    let shell = shell.restart();
    let rows = shell.activity();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["kind"], json!("settings_edit"));
    assert_eq!(rows[0]["action"], json!("lookup_provider_save"));
    let after: Value =
        serde_json::from_str(rows[0]["change"]["after"].as_str().expect("after")).expect("JSON");
    assert_eq!(after, settings);
}

#[test]
fn a_workflow_settings_save_is_one_edit_and_a_refused_one_keeps_its_text_out() {
    let shell = Shell::new();
    let stored = shell.call("workflow_settings_get", &json!({}));
    let mut settings = stored["settings"].clone();
    let kept = settings["calibration"]["keepRawFrames"].as_bool().expect("flag");
    settings["calibration"]["keepRawFrames"] = json!(!kept);
    let save = |settings: &Value, revision: &Value| json!({ "settings": settings, "expectedRevision": revision });
    let first = shell.call("workflow_settings_save", &save(&settings, &stored["revision"]));
    shell.call("workflow_settings_save", &save(&settings, &first["revision"]));
    assert_eq!(shell.announced().len(), 1, "the edit alone is announced");

    let mut refused = settings.clone();
    refused["keywords"]["group"] = json!(MARKER);
    refused["calibration"]["oldMasterAfterDays"] = json!(0);
    let current = shell.call("workflow_settings_get", &json!({}))["revision"].clone();
    shell
        .invoke("workflow_settings_save", &save(&refused, &current))
        .expect_err("an invalid document is refused");
    assert_eq!(shell.announced().len(), 2, "the refusal is announced");

    let shell = shell.restart();
    let rows = shell.activity();
    assert_eq!(rows.len(), 2, "one edit, none for the unchanged save, one refusal: {rows:?}");
    let edit = rows.iter().find(|row| row["kind"] == json!("settings_edit")).expect("edit");
    assert_eq!(edit["action"], json!("workflow_settings_save"));
    let parse = |text: &Value| -> Value {
        serde_json::from_str(text.as_str().expect("JSON text")).expect("JSON value")
    };
    assert_eq!(parse(&edit["change"]["before"])["calibration"]["keepRawFrames"], json!(kept));
    assert_eq!(parse(&edit["change"]["after"])["calibration"]["keepRawFrames"], json!(!kept));
    let refusal = rows.iter().find(|row| row["kind"] == json!("refusal")).expect("refusal");
    assert_eq!(refusal["action"], json!("workflow_settings_save"));
    assert_eq!(refusal["retry"], Value::Null, "the keywords are not kept to repeat");
    assert!(!refusal.to_string().contains(MARKER), "the row holds typed text: {refusal}");
}

#[test]
fn a_reminder_lead_time_save_is_one_edit_and_a_refused_one_is_one_refusal() {
    let shell = Shell::new();
    let stored = shell.call("planning_reminder_lead_time", &json!({}));
    let first = shell.call(
        "planning_save_reminder_lead_time",
        &json!({ "leadMinutes": 90, "expectedRevision": stored["revision"] }),
    );
    shell
        .invoke(
            "planning_save_reminder_lead_time",
            &json!({ "leadMinutes": 10, "expectedRevision": first["revision"] }),
        )
        .expect_err("a lead time of 30 minutes or less is refused");
    assert_eq!(shell.announced().len(), 2);

    let shell = shell.restart();
    let rows = shell.activity();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let edit = rows.iter().find(|row| row["kind"] == json!("settings_edit")).expect("edit");
    assert_eq!(edit["action"], json!("planning_save_reminder_lead_time"));
    assert_eq!(edit["change"]["before"], json!(r#"{"leadMinutes":720}"#));
    assert_eq!(edit["change"]["after"], json!(r#"{"leadMinutes":90}"#));
    let refusal = rows.iter().find(|row| row["kind"] == json!("refusal")).expect("refusal");
    assert_eq!(refusal["retry"]["command"], json!("planning_save_reminder_lead_time"));
}

#[test]
fn a_refused_close_is_one_row_for_its_project_with_the_refusals_code() {
    let shell = Shell::new();
    let project = shell.open_project();
    let revision = shell.call("project_get", &json!({ "projectId": project }))["revision"].clone();
    let refused = shell
        .invoke(
            "project_close",
            &json!({ "request": { "projectId": project, "desiredRevision": revision, "archive": null } }),
        )
        .expect_err("Close is refused before Trash is recorded");
    assert_eq!(shell.announced().len(), 1, "the refusal is announced");

    let shell = shell.restart();
    // The project's rig is a settings save of its own (an equipment edit), so
    // only the Close's rows are counted.
    let rows: Vec<_> = shell
        .activity()
        .into_iter()
        .filter(|row| row["action"] == json!("project_close"))
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row["kind"], json!("refusal"));
    assert_eq!(row["action"], json!("project_close"));
    assert_eq!(row["subject"]["kind"], json!("project"));
    assert_eq!(row["subject"]["id"], json!(project));
    assert_eq!(row["reasons"], json!([refused["code"]]));
}

#[test]
fn a_refusal_that_cannot_be_recorded_warns_by_code_and_never_by_text() {
    let shell = Shell::new();
    let _ = log();
    let path = shell.dir.path().join("catalog.sqlite");
    tauri::async_runtime::block_on(async {
        use sqlx::Connection;
        let mut conn = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
            .await
            .expect("second connection");
        sqlx::query("ALTER TABLE activity_records RENAME TO activity_records_gone")
            .execute(&mut conn)
            .await
            .expect("break the audit write");
    });
    let template = format!("{{{MARKER}}}/../{MARKER}");
    shell
        .invoke("naming_save", &json!({ "frameType": "light", "template": template }))
        .expect_err("the save is still refused");
    assert!(shell.announced().is_empty(), "nothing was recorded, so nothing is announced");
    let log = log();
    let warning = log
        .lines()
        .find(|line| line.contains("could not record Activity"))
        .unwrap_or_else(|| panic!("no warning in the log: {log}"));
    assert!(warning.contains("naming_save"), "{warning}");
    assert!(warning.contains("code="), "{warning}");
    // Only this module's line: the command layer's own error log
    // (`commands::library`) is older and echoes the diagnostic.
    assert!(!warning.contains(MARKER), "the warning holds the template: {warning}");
}
