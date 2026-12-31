// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Slice B3a (astro_plan-jpak2.4), plan review: the rebuilt Apply sheet is the
//! reviewable-mutation surface that replaces the legacy `PlanReviewOverlay`
//! (`plan_review_overlay_journeys`). The sheet lists what Apply will do, and
//! Apply writes nothing until the user clicks it. A change the sheet cannot
//! place refuses Apply and writes nothing.
//!
//! Legacy to rebuilt:
//! - destructive-confirm gate, then apply:
//!   `apply_sheet_reviews_the_change_list_then_apply_places_the_view`
//! - an empty plan refuses apply: `apply_sheet_refuses_apply_without_a_results_folder`

use anyhow::{bail, Result};
use serde_json::{json, Value};
use thirtyfour::By;

use super::{body_text, launch, navigate, wait_text};
use crate::common::library::{
    eventually, fixture_dir, ipc, path_from_wire, path_wire, register_and_scan,
    seed_ngc7000_project, write_light,
};
use crate::common::E2eApp;

/// A Project over three NGC 7000 nights, with `Processing/` made beside them.
async fn project(app: &E2eApp) -> Result<(tempfile::TempDir, String, std::path::PathBuf)> {
    let dir = fixture_dir(app)?;
    let captures = dir.path().join("Captures");
    for (i, night) in ["2026-08-01", "2026-08-02", "2026-08-03"].iter().enumerate() {
        write_light(&captures, &format!("l{i}.fits"), Some("NGC 7000"), "Ha", night, 22)?;
    }
    register_and_scan(app, &captures, "Captures").await?;
    let seeded = seed_ngc7000_project(app, "NGC 7000 HOO").await?;
    let processing = dir.path().join("Processing");
    std::fs::create_dir_all(&processing)?;
    Ok((dir, seeded.project_id, processing))
}

async fn preview(app: &E2eApp, project_id: &str) -> Result<Value> {
    ipc(app, "project_apply_preview", json!({ "projectId": project_id })).await
}

/// The Apply button of the open sheet and whether it can be pressed.
async fn apply_button(app: &E2eApp) -> Result<(thirtyfour::WebElement, bool)> {
    let button = app
        .find_waiting(
            By::XPath("//*[@role='dialog']//button[normalize-space(.)='Apply']"),
            "the sheet's Apply button",
        )
        .await?;
    let enabled = button.is_enabled().await?
        && button.attr("aria-disabled").await?.as_deref() != Some("true");
    Ok((button, enabled))
}

/// The sheet shows what Apply will do and writes nothing until Apply is
/// clicked; clicking it places the View in the Results folder.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn apply_sheet_reviews_the_change_list_then_apply_places_the_view() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let (_dir, pid, processing) = project(&app).await?;
    let sheet = preview(&app, &pid).await?;
    ipc(
        &app,
        "project_set_view_settings",
        json!({ "projectId": pid, "expectedRevision": sheet["desiredRevision"],
                "settings": { "mode": "copies", "keywords": null, "profileId": null,
                              "parent": path_wire(&processing) } }),
    )
    .await?;
    let sheet = preview(&app, &pid).await?;
    assert_eq!(sheet["blockers"].as_array().map(Vec::len), Some(0), "{}", sheet["blockers"]);
    let folder = path_from_wire(&sheet["projectFolder"])?;
    assert!(
        sheet["entries"].as_array().is_some_and(|e| !e.is_empty()),
        "Apply has nothing to place: {sheet}"
    );

    navigate(&app, &format!("/projects/{pid}?stage=view&apply=open")).await?;
    wait_text(&app, "Apply NGC 7000 HOO").await?;
    // The sheet names the Project folder it will write into.
    wait_text(&app, &folder.display().to_string()).await?;
    // Open and reviewed, nothing is written.
    let (button, enabled) = apply_button(&app).await?;
    assert!(enabled, "Apply stayed disabled on a clean change list: {}", body_text(&app).await?);
    assert!(
        !folder.exists() || std::fs::read_dir(&folder)?.next().is_none(),
        "the review wrote into {}",
        folder.display()
    );

    button.click().await?;
    eventually("Apply places the View's files", 60, || async {
        let mut found = Vec::new();
        if folder.exists() {
            let mut stack = vec![folder.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d)? {
                    let p = e?.path();
                    if p.is_dir() {
                        stack.push(p)
                    } else {
                        found.push(p)
                    }
                }
            }
        }
        Ok((found.len() >= 3).then_some(found))
    })
    .await?;
    app.shutdown().await
}

/// With no Results folder the sheet names the blocker, keeps Apply disabled and
/// writes nothing.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn apply_sheet_refuses_apply_without_a_results_folder() -> Result<()> {
    if !super::rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let (_dir, pid, processing) = project(&app).await?;
    let sheet = preview(&app, &pid).await?;
    assert!(
        sheet["projectFolder"].is_null(),
        "a fresh Project already has a View folder: {}",
        sheet["projectFolder"]
    );
    navigate(&app, &format!("/projects/{pid}?stage=view&apply=open")).await?;
    wait_text(&app, "Choose a Results folder first").await?;
    let (_button, enabled) = apply_button(&app).await?;
    assert!(!enabled, "Apply was enabled with no Results folder");
    assert!(
        std::fs::read_dir(&processing)?.next().is_none(),
        "something was written into {}",
        processing.display()
    );
    app.shutdown().await
}
