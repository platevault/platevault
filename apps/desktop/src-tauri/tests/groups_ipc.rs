// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! IPC regression test for the spec 062 group reads (astro_plan-2jl4d): each
//! of the seven commands answers a request it cannot decode with
//! `validation.request_invalid`, naming the field, in the portable
//! `field_errors` details, instead of Tauri's plain argument string. The
//! handlers run through Tauri's mock runtime with JSON arguments, as the
//! webview sends them, over an in-memory catalog.

mod support;

use std::sync::Arc;

use audit::bus::EventBus;
use desktop_shell::commands::lifecycle::AppState;
use desktop_shell::commands::sessions::groups;
use persistence_core::Database;
use persistence_lifecycle::repositories::lifecycle::SqliteLifecycleRepository;
use serde_json::{json, Value};
use support::Ipc;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::webview::InvokeRequest;
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// A valid canonical id.
const ID: &str = "00000000-0000-7000-8000-000000000000";

/// The seven registered group reads.
const COMMANDS: [&str; 7] = [
    "panel_group_query",
    "panel_group_list",
    "panel_group_membership_list",
    "mosaic_query",
    "mosaic_edge_list",
    "mosaic_panel_list",
    "mosaic_object_evidence_list",
];

struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
}

impl Shell {
    fn new() -> Self {
        let state = tauri::async_runtime::block_on(state());
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                groups::panel_group_query,
                groups::panel_group_list,
                groups::panel_group_membership_list,
                groups::mosaic_query,
                groups::mosaic_edge_list,
                groups::mosaic_panel_list,
                groups::mosaic_object_evidence_list,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(state);
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, _app: app }
    }

    /// The command's refusal for a raw byte body instead of JSON arguments.
    fn invoke_raw(&self, cmd: &str) -> Result<Value, Value> {
        get_ipc_response(
            &self.webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: self.webview.url().expect("mock webview URL"),
                body: InvokeBody::Raw(b"{}".to_vec()),
                headers: tauri::http::HeaderMap::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize::<Value>().expect("JSON reply"))
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

async fn state() -> AppState {
    let db = Database::in_memory().await.expect("in-memory DB");
    db.migrate().await.expect("run migrations");
    let pool = db.pool().clone();
    let bus = EventBus::with_pool(pool.clone());
    let repo = Arc::new(SqliteLifecycleRepository::new(pool, bus.clone()));
    AppState::new(
        repo,
        bus,
        app_core::AppCaches::shared(),
        targeting_resolver::simbad::ResolveCache::in_memory().expect("resolve cache"),
        std::path::PathBuf::from("test-resolve-cache.redb"),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    )
}

/// The refusal is `validation.request_invalid` naming exactly `field` with
/// `code`, in both the desktop `fieldErrors` and the portable details.
fn assert_refused(cmd: &str, error: &Value, field: &str, code: &str) {
    assert!(error.is_object(), "{cmd} refused before its handler: {error}");
    assert_eq!(error["code"], "validation.request_invalid", "{cmd}: {error}");
    assert_eq!(
        error["fieldErrors"],
        json!([{ "field": field, "code": code, "message": error["fieldErrors"][0]["message"] }]),
        "{cmd}: {error}"
    );
    assert_eq!(
        error["details"],
        json!({ "kind": "field_errors", "fields": [{ "field": field, "reasonCode": code }] }),
        "{cmd}: {error}"
    );
}

/// A request for `cmd` that decodes, with `page.limit` set to `limit`.
fn request(cmd: &str, limit: &Value) -> Value {
    match cmd {
        "panel_group_query" => json!({ "panelGroupId": ID }),
        "mosaic_query" => json!({ "mosaicId": ID }),
        "panel_group_list" => json!({ "page": { "limit": limit } }),
        "panel_group_membership_list" => {
            json!({ "panelGroupId": ID, "revisionId": ID, "page": { "limit": limit } })
        }
        _ => json!({ "mosaicId": ID, "revisionId": ID, "page": { "limit": limit } }),
    }
}

#[test]
fn missing_request_key_is_request_invalid() {
    let shell = Shell::new();
    for cmd in COMMANDS {
        let error = shell.invoke(cmd, &json!({})).expect_err(cmd);
        assert_refused(cmd, &error, "request", "missing");
    }
}

#[test]
fn raw_body_is_request_invalid() {
    let shell = Shell::new();
    for cmd in COMMANDS {
        let error = shell.invoke_raw(cmd).expect_err(cmd);
        assert_refused(cmd, &error, "request", "invalid");
    }
}

#[test]
fn positional_array_request_is_request_invalid() {
    let shell = Shell::new();
    for cmd in COMMANDS {
        let error = shell.invoke(cmd, &json!({ "request": [ID, ID, true, {}] })).expect_err(cmd);
        assert_refused(cmd, &error, "request", "invalid");
    }
}

#[test]
fn bad_field_names_the_field() {
    let shell = Shell::new();
    for cmd in COMMANDS {
        let (args, field, code) = match cmd {
            "panel_group_query" => (json!({}), "panelGroupId", "missing"),
            "mosaic_query" => (json!({ "mosaicId": 7 }), "mosaicId", "invalid"),
            _ => (request(cmd, &json!(501)), "page.limit", "page_limit_out_of_range"),
        };
        let error = shell.invoke(cmd, &json!({ "request": args })).expect_err(cmd);
        assert_refused(cmd, &error, field, code);
    }
}

#[test]
fn page_limit_of_wrong_type_names_page_limit() {
    let shell = Shell::new();
    for cmd in COMMANDS.iter().filter(|cmd| !cmd.ends_with("_query")) {
        let args = json!({ "request": request(cmd, &json!(false)) });
        let error = shell.invoke(cmd, &args).expect_err(cmd);
        assert_refused(cmd, &error, "page.limit", "invalid");
    }
}

#[test]
fn decodable_request_reaches_the_handler() {
    let shell = Shell::new();
    for cmd in COMMANDS {
        let reply = shell.invoke(cmd, &json!({ "request": request(cmd, &json!(50)) }));
        if let Err(error) = reply {
            assert!(error.is_object(), "{cmd} refused before its handler: {error}");
            assert_ne!(error["code"], "validation.request_invalid", "{cmd}: {error}");
        }
    }
}
