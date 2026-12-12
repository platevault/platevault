// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Apply's wait for a tool on Windows (spec 069 PREP-FR-18, provisional;
//! astro_plan-b5497): a real file held open in `View/` keeps Windows from
//! moving the folder aside, and the durable status names the application
//! holding it, as Windows Restart Manager names it.
#![cfg(windows)]

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use apply_support::{world, World, PATIENCE};
use platevault_core::apply::Unattended;
use platevault_core::*;

/// The first file below `root`.
fn a_file_in(root: &std::path::Path) -> std::path::PathBuf {
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_file() {
                return entry.path();
            }
            if kind.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    panic!("{} holds no file", root.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_status_names_the_application_holding_a_view_file() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let preview = world.preview().await;
    // This process stands in for the tool: it holds a copied frame open,
    // sharing nothing, so the View folder cannot be renamed.
    let frame = a_file_in(&world.view());
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(&frame).unwrap();
    let started =
        world.library.start_apply(&World::request(&preview), Arc::new(Unattended)).await.unwrap();
    let ApplyStatus::Running { progress, .. } = started else { panic!("{started:#?}") };
    let operation = progress.operation_id;

    let deadline = Instant::now() + PATIENCE;
    let wait = loop {
        match world.library.apply_status(operation).await.unwrap() {
            ApplyStatus::Running {
                progress: ApplyProgress { waiting: Some(wait), .. }, ..
            } => break wait,
            ApplyStatus::Running { .. } => {}
            other => panic!("it ended without waiting: {other:#?}"),
        }
        assert!(Instant::now() < deadline, "Apply never waited for the held file");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(wait.held, NativePath::from_path(&world.view()), "it names the held View");
    let holder = wait.holder.as_deref().unwrap_or_default();
    assert!(!holder.is_empty(), "Restart Manager names the holder: {wait:?}");
    println!("holder named in the status read: {holder}");

    drop(held);
    let report = world.settled(operation).await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
}
