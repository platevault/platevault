// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 063 SC-004: the worked five sessions of the product-flow review hold
//! 208 lights and 17h20m (62 400 s) in a Project, and keep them across
//! sorting and filtering the Sessions list, an explicit save and a library
//! reopen. The rows come from `tests/fixtures/worked_example/sessions.json`.
//! The 30 Sep OIII session has 48 frames; six are excluded from the Project
//! (D4), so 42 count.
//!
//! The Sessions column sort is client-side; it is tested through the real page in
//! `apps/desktop/src/features/sessions/__tests__/SessionsPage.worked-example-sort.test.tsx`.

#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use persistence_library::{SessionFilter, SessionQuery};
use platevault_core::library::Library;
use platevault_core::targets::TargetQuery;
use platevault_core::*;
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
struct Row {
    label: String,
    date: String,
    channel: String,
    frames: usize,
    included: usize,
}

#[derive(Deserialize)]
struct Tally {
    frames: u64,
    seconds: u64,
}

#[derive(Deserialize)]
struct Expected {
    lights: u64,
    #[serde(rename = "integrationSeconds")]
    integration_seconds: u64,
    ha: Tally,
    oiii: Tally,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Worked {
    exposure_seconds: u64,
    sessions: Vec<Row>,
    expected: Expected,
}

fn worked() -> Worked {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/worked_example/sessions.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn cards(row: &Row, exposure: u64, index: usize) -> Vec<(&'static str, String)> {
    let (hour, minute) = (18 + index * 5 / 60, index * 5 % 60);
    vec![
        ("IMAGETYP", "'LIGHT'".into()),
        ("INSTRUME", "'ASI2600MM'".into()),
        ("TELESCOP", "'RedCat 51'".into()),
        ("EXPTIME", exposure.to_string()),
        ("GAIN", "100".into()),
        ("OFFSET", "50".into()),
        ("XBINNING", "1".into()),
        ("YBINNING", "1".into()),
        ("SET-TEMP", "-10".into()),
        ("DATE-OBS", format!("'{}T{hour:02}:{minute:02}:00'", row.date)),
        ("FILTER", format!("'{}'", row.channel)),
    ]
}

fn rig() -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: "RedCat 51".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

fn expected(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

fn goal(target_id: Uuid, channel: &str, goal_seconds: u64) -> GoalInput {
    GoalInput {
        target_id,
        group_id: None,
        goal: GoalSpec::Integration {
            channel: Some(channel.into()),
            goal_seconds,
            quality_bars: Vec::new(),
        },
    }
}

/// (Ha, OIII) selected tallies and their sum, read from the Project's progress.
async fn selected(library: &Library, project: Uuid) -> [(u64, u64); 3] {
    let progress = library.project_progress(project).await.unwrap();
    let tally = |channel: &str| {
        let goal = progress.goals.iter().find(|g| g.goal.goal.channel() == Some(channel)).unwrap();
        (goal.in_project.frames, goal.in_project.seconds.0 / Microseconds::PER_SECOND)
    };
    let (ha, oiii) = (tally("Ha"), tally("OIII"));
    [ha, oiii, (ha.0 + oiii.0, ha.1 + oiii.1)]
}

fn ids(list: &[persistence_library::SessionSummary]) -> Vec<Uuid> {
    list.iter().map(|s| s.session.id).collect()
}

async fn filtered(library: &Library, filter: SessionFilter) -> Vec<Uuid> {
    let query = SessionQuery { filter: Some(filter), ..SessionQuery::default() };
    ids(&library.catalog().list_sessions(&query).await.unwrap())
}

/// The Sessions list's order, its paging and its filters. None of them
/// touches what the Project selects. `expected_order` is the production order.
async fn sessions_lists(library: &Library, expected_order: &[Uuid], in_project: bool) {
    let catalog = library.catalog();
    let all = ids(&catalog.list_sessions(&SessionQuery::default()).await.unwrap());
    assert_eq!(all, expected_order, "the list follows the capture-key order");
    let mut paged = Vec::new();
    for offset in [0, 2, 4] {
        let page = SessionQuery { offset, limit: 2, ..SessionQuery::default() };
        let got = ids(&catalog.list_sessions(&page).await.unwrap());
        let end = (offset as usize + 2).min(expected_order.len());
        assert_eq!(got, expected_order[offset as usize..end], "page at offset {offset}");
        paged.extend(got);
    }
    assert_eq!(paged, expected_order, "pages reassemble the sorted list");
    assert!(filtered(library, SessionFilter::Trashed).await.is_empty(), "nothing trashed");
    assert!(filtered(library, SessionFilter::NeedsTarget).await.is_empty(), "all have a Target");
    let not_in_project = filtered(library, SessionFilter::NotInAnyProject).await;
    if in_project {
        assert!(not_in_project.is_empty(), "all five are held by the Project");
    } else {
        assert_eq!(not_in_project, expected_order, "none is held yet");
    }
}

async fn goal_seconds(library: &Library, project: Uuid, channel: &str) -> u64 {
    let progress = library.project_progress(project).await.unwrap();
    let found = progress.goals.iter().find(|g| g.goal.goal.channel() == Some(channel)).unwrap();
    match &found.goal.goal {
        GoalSpec::Integration { goal_seconds, .. } => *goal_seconds,
        other @ GoalSpec::FrameCount { .. } => panic!("not an integration goal: {other:?}"),
    }
}

fn write_captures(worked: &Worked, captures: &Path) {
    for row in &worked.sessions {
        for index in 0..row.frames {
            let cards = cards(row, worked.exposure_seconds, index);
            let keywords: Vec<(&str, &str)> = cards.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let name = format!("{}_{}_{index:03}.fits", row.label, row.channel);
            support::fits(&captures.join(name), &keywords).unwrap();
        }
    }
}

/// Which session is which row: by the labelled file names it holds.
async fn rows_by_session<'a>(
    library: &Library,
    location: Uuid,
    worked: &'a Worked,
    listed: &[persistence_library::SessionSummary],
) -> Vec<(&'a Row, Uuid)> {
    let assets = library.catalog().location_assets(location).await.unwrap();
    let mut by_label = Vec::new();
    for summary in listed {
        let asset = assets.iter().find(|a| summary.session.asset_ids.contains(&a.id)).unwrap();
        let name = asset.relative_path.display();
        let row = worked.sessions.iter().find(|row| name.starts_with(&row.label)).unwrap();
        by_label.push((row, summary.session.id));
    }
    by_label
}

async fn scan_to_end(library: &Arc<Library>, location: Uuid) {
    let watch = scan_support::ScanWatch::new(library);
    let started = library.start_scan(location, None).await.unwrap();
    let operation = watch.terminal(started.id, Duration::from_secs(120)).await;
    assert_eq!(operation.state, ScanState::Completed);
}

#[tokio::test]
async fn five_worked_sessions_hold_208_lights_and_17h20m_across_sort_filter_save_and_restart() {
    let worked = worked();
    let temp = tempfile::tempdir().unwrap();
    let captures = temp.path().join("Captures");
    std::fs::create_dir_all(&captures).unwrap();
    write_captures(&worked, &captures);
    let db = temp.path().join("library.sqlite");
    let library = Library::open(&db, None).await.unwrap();
    let location = library
        .register_location(
            NativePath::from_path(&captures),
            "Captures".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    scan_to_end(&library, location.id).await;

    let query = TargetQuery { text: Some("NGC 7000".into()), cone: None, limit: 1 };
    let ngc7000 = library.search_targets(&query).await.unwrap().remove(0).candidate;
    let catalog = library.catalog();
    catalog.record_seed_target(&ngc7000).await.unwrap();
    let redcat = catalog.save_equipment(&rig(), None).await.unwrap().id;
    let listed = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(listed.len(), 5, "one light session per fixture row");
    for summary in &listed {
        catalog.associate_target(&[expected(&summary.session)], ngc7000.id).await.unwrap();
        let session = catalog.session(summary.session.id).await.unwrap().summary.session;
        catalog.confirm_equipment(&[expected(&session)], redcat).await.unwrap();
    }
    let project = catalog
        .create_project(&ProjectInput {
            name: "NGC 7000 HOO".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: ngc7000.id, name: None }],
            rig_ids: vec![redcat],
            goals: vec![goal(ngc7000.id, "Ha", 36_000), goal(ngc7000.id, "OIII", 36_000)],
        })
        .await
        .unwrap();

    let by_label = rows_by_session(&library, location.id, &worked, &listed).await;
    // Production order: date basis, then capture key, then id (persistence-library
    // `sessions_in_captures!`). The five sessions share a basis, so the capture
    // key, which holds the night and channel, decides. That is neither the
    // order they were scanned in nor newest night first, so a list in either
    // of those orders, or reversed, fails.
    let mut keyed = Vec::new();
    for (_, id) in &by_label {
        let session = catalog.session(*id).await.unwrap().summary.session;
        keyed.push((session.date_basis, session.key.0, *id));
    }
    keyed.sort();
    let expected_order: Vec<Uuid> = keyed.into_iter().map(|(_, _, id)| id).collect();
    let mut by_date: Vec<_> = by_label.iter().map(|(row, id)| (&row.date, *id)).collect();
    by_date.sort_by(|a, b| b.0.cmp(a.0));
    let by_date: Vec<Uuid> = by_date.into_iter().map(|(_, id)| id).collect();
    assert_ne!(expected_order, by_date, "capture-key order differs from date order");
    sessions_lists(&library, &expected_order, false).await;
    let mut desired = None;
    for (_, session) in &by_label {
        desired = Some(membership_support::hold(&library, project.id, *session).await);
    }
    let desired = desired.unwrap();
    let (thirtieth, session_30) =
        by_label.iter().find(|(row, _)| row.frames > row.included).unwrap();
    let doomed: Vec<Uuid> = desired
        .captures
        .iter()
        .filter(|c| c.session_id == *session_30)
        .map(|c| c.capture_key)
        .take(thirtieth.frames - thirtieth.included)
        .collect();
    assert_eq!(doomed.len(), 6);

    // Before the exclusion all 214 frames count; after it, the worked totals.
    assert_eq!(selected(&library, project.id).await[2].0, 214);
    catalog
        .set_project_frames(project.id, desired.revision, &doomed, FrameChoice::Exclude)
        .await
        .unwrap();

    let want = [
        (worked.expected.ha.frames, worked.expected.ha.seconds),
        (worked.expected.oiii.frames, worked.expected.oiii.seconds),
        (worked.expected.lights, worked.expected.integration_seconds),
    ];
    assert_eq!(want[2], (208, 62_400), "17h20m");
    assert_eq!(selected(&library, project.id).await, want, "after exclusion");

    sessions_lists(&library, &expected_order, true).await;
    assert_eq!(selected(&library, project.id).await, want, "after sort and filter");

    // Explicit save: Ha's goal changes, so a setter that writes nothing fails.
    assert_eq!(goal_seconds(&library, project.id, "Ha").await, 36_000);
    let revision = catalog.project_desired(project.id).await.unwrap().revision;
    catalog
        .set_project_goals(
            project.id,
            revision,
            &[goal(ngc7000.id, "Ha", 40_000), goal(ngc7000.id, "OIII", 36_000)],
        )
        .await
        .unwrap();
    assert_eq!(goal_seconds(&library, project.id, "Ha").await, 40_000, "goal written");
    assert_eq!(selected(&library, project.id).await, want, "after save");

    // Restart: drop the library and open the same file again.
    drop(library);
    let reopened = Library::open(&db, None).await.unwrap();
    assert_eq!(selected(&reopened, project.id).await, want, "after reopen");
    sessions_lists(&reopened, &expected_order, true).await;
    assert_eq!(goal_seconds(&reopened, project.id, "Ha").await, 40_000, "saved goal survives");
    assert_eq!(goal_seconds(&reopened, project.id, "OIII").await, 36_000, "other goal unchanged");
    assert_eq!(selected(&reopened, project.id).await, want, "after reopen, sort and filter");
}
