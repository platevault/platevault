// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use contracts_core::onboarding::{OnboardingOrientationOutcome, OnboardingSectionSetRequest};

async fn setup_pool() -> SqlitePool {
    let db = persistence_core::test_support::setup_db().await;
    db.pool().clone()
}

// ── Registry shape ───────────────────────────────────────────────────────

#[test]
fn registry_has_two_to_four_items_per_page() {
    let mut counts: HashMap<OnboardingPage, usize> = HashMap::new();
    for item in ITEM_REGISTRY {
        *counts.entry(item.page).or_default() += 1;
    }
    for page in [
        OnboardingPage::Inbox,
        OnboardingPage::Sessions,
        OnboardingPage::Calibration,
        OnboardingPage::Targets,
        OnboardingPage::Projects,
    ] {
        let n = counts.get(&page).copied().unwrap_or(0);
        assert!((2..=4).contains(&n), "{page:?} has {n} items, expected 2-4 (FR-006)");
    }
}

/// research R4: only these five topics are verified auto-tick sources;
/// no invented events.
#[test]
fn only_verified_topics_appear_as_completion_topics() {
    let verified = [
        audit::TOPIC_INVENTORY_CONFIRMED,
        "plan.applying.completed",
        "project.created",
        "tool.launch",
        "target.resolved",
    ];
    for item in ITEM_REGISTRY {
        if let Some(topic) = item.completion_topic {
            assert!(verified.contains(&topic), "unverified completion_topic: {topic}");
        }
    }
}

#[test]
fn prerequisites_reference_real_registry_items() {
    for item in ITEM_REGISTRY {
        if let Some(def) = &item.prerequisite {
            assert!(
                find_item(def.upstream_item_id).is_some(),
                "{}'s prerequisite references unknown item {}",
                item.item_id,
                def.upstream_item_id
            );
        }
    }
}

#[test]
fn tool_launch_payload_filter_requires_spawned_outcome() {
    let item = find_item("projects.launch_tool").unwrap();
    let filter = item.payload_filter.expect("projects.launch_tool must gate on outcome");
    assert!(filter(&serde_json::json!({"outcome": "spawned"})));
    assert!(!filter(&serde_json::json!({"outcome": "spawn_failed"})));
    assert!(!filter(&serde_json::json!({})));
}

// ── get_state / seeding ──────────────────────────────────────────────────

#[tokio::test]
async fn get_state_seeds_every_registry_item_on_first_call() {
    let pool = setup_pool().await;
    let resp = get_state(&pool).await.unwrap();
    assert_eq!(resp.state.items.len(), ITEM_REGISTRY.len());
    assert!(resp.state.items.iter().all(|i| i.state == OnboardingItemState::Unchecked));
    assert_eq!(resp.state.progress.total, u32::try_from(ITEM_REGISTRY.len()).unwrap());
    assert_eq!(resp.state.progress.done, 0);
}

#[tokio::test]
async fn get_state_pre_ticks_automatic_items_already_met_on_upgrade() {
    let pool = setup_pool().await;
    // Simulate a pre-existing library: a project already exists before
    // onboarding ever ran (PQ-001 — first activation uses the same
    // recorded-state derivation as restore).
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, channel_drift, is_mosaic, created_at, updated_at) \
         VALUES ('proj-1', 'Proj 1', 'PixInsight', 'setup_incomplete', 'proj-1', 0, 0, \
                 '2026-07-18T00:00:00Z', '2026-07-18T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let resp = get_state(&pool).await.unwrap();
    let create_first =
        resp.state.items.iter().find(|i| i.item_id == "projects.create_first").unwrap();
    assert_eq!(create_first.state, OnboardingItemState::AutoChecked);
    assert_eq!(create_first.source, OnboardingStateSource::Seed);
}

#[tokio::test]
async fn get_state_never_re_derives_after_first_seed() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    // A milestone becomes true AFTER the first seed, with no live event
    // and no restore — a plain read must not silently auto-tick it
    // (that would bypass the FR-021 subscriber-only invariant).
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, channel_drift, is_mosaic, created_at, updated_at) \
         VALUES ('proj-1', 'Proj 1', 'PixInsight', 'setup_incomplete', 'proj-1', 0, 0, \
                 '2026-07-18T00:00:00Z', '2026-07-18T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let resp = get_state(&pool).await.unwrap();
    let create_first =
        resp.state.items.iter().find(|i| i.item_id == "projects.create_first").unwrap();
    assert_eq!(create_first.state, OnboardingItemState::Unchecked);
}

#[tokio::test]
async fn get_state_computes_prerequisite_met_live() {
    let pool = setup_pool().await;
    let resp = get_state(&pool).await.unwrap();
    let create_first =
        resp.state.items.iter().find(|i| i.item_id == "projects.create_first").unwrap();
    let prereq = create_first.prerequisite.as_ref().expect("create_first has a prerequisite");
    assert!(!prereq.met);
    assert_eq!(prereq.jump_page, OnboardingPage::Inbox);

    sqlx::query(
        "INSERT INTO inbox_items (id, root_id, relative_path, file_count, discovered_at, last_scanned_at, state, lane) \
         VALUES ('item-1', 'root-1', 'a.fits', 1, '2026-07-18T00:00:00Z', '2026-07-18T00:00:00Z', 'plan_open', 'fits')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let resp = get_state(&pool).await.unwrap();
    let create_first =
        resp.state.items.iter().find(|i| i.item_id == "projects.create_first").unwrap();
    assert!(
        create_first.prerequisite.as_ref().unwrap().met,
        "prerequisite must be computed live, not cached"
    );
}

// ── set_item_state ───────────────────────────────────────────────────────

#[tokio::test]
async fn set_item_state_manually_checks_item() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    let resp = set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "sessions.review_first".to_owned(),
            state: OnboardingManualState::ManuallyChecked,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.item.state, OnboardingItemState::ManuallyChecked);
    assert_eq!(resp.item.source, OnboardingStateSource::User);
}

#[tokio::test]
async fn set_item_state_rejects_manual_completion_for_automatic_item() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    let err = set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "inbox.confirm_first".to_owned(),
            state: OnboardingManualState::ManuallyChecked,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        err,
        OnboardingError::AutomaticItemManualCompletion("inbox.confirm_first".to_owned())
    );
    let item = get_state(&pool)
        .await
        .unwrap()
        .state
        .items
        .into_iter()
        .find(|item| item.item_id == "inbox.confirm_first")
        .unwrap();
    assert_eq!(item.state, OnboardingItemState::Unchecked);
}

#[tokio::test]
async fn dismissed_item_is_settled_but_not_completed_in_progress() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "sessions.review_first".to_owned(),
            state: OnboardingManualState::Dismissed,
        },
    )
    .await
    .unwrap();

    let state = get_state(&pool).await.unwrap().state;
    assert_eq!(state.progress.done, 0);
    assert_eq!(
        state
            .progress
            .per_page
            .iter()
            .find(|progress| progress.page == OnboardingPage::Sessions)
            .unwrap()
            .done,
        0
    );
}

#[tokio::test]
async fn set_item_state_unknown_item_errors() {
    let pool = setup_pool().await;
    let err = set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "nonexistent".to_owned(),
            state: OnboardingManualState::Dismissed,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err, OnboardingError::UnknownItem("nonexistent".to_owned()));
}

#[tokio::test]
async fn set_item_state_is_permanent_no_undo() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "sessions.review_first".to_owned(),
            state: OnboardingManualState::ManuallyChecked,
        },
    )
    .await
    .unwrap();

    // A second manual call (e.g. trying to dismiss instead) is a no-op —
    // PQ-002: no per-item undo in v1.
    let resp = set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "sessions.review_first".to_owned(),
            state: OnboardingManualState::Dismissed,
        },
    )
    .await
    .unwrap();
    assert_eq!(resp.item.state, OnboardingItemState::ManuallyChecked);
}

// ── tick_from_event ──────────────────────────────────────────────────────

#[tokio::test]
async fn tick_from_event_auto_checks_item() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    tick_from_event(&pool, "inbox.confirm_first").await.unwrap();

    let resp = get_state(&pool).await.unwrap();
    let item = resp.state.items.iter().find(|i| i.item_id == "inbox.confirm_first").unwrap();
    assert_eq!(item.state, OnboardingItemState::AutoChecked);
    assert_eq!(item.source, OnboardingStateSource::Event);
}

#[tokio::test]
async fn tick_from_event_never_downgrades_manually_dismissed_item() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();
    set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "calibration.review_masters".to_owned(),
            state: OnboardingManualState::Dismissed,
        },
    )
    .await
    .unwrap();

    tick_from_event(&pool, "calibration.review_masters").await.unwrap();

    let resp = get_state(&pool).await.unwrap();
    let item = resp.state.items.iter().find(|i| i.item_id == "calibration.review_masters").unwrap();
    assert_eq!(item.state, OnboardingItemState::Dismissed);
}

// ── orientation_complete ─────────────────────────────────────────────────

#[tokio::test]
async fn orientation_complete_is_idempotent() {
    let pool = setup_pool().await;
    let r1 = orientation_complete(
        &pool,
        &OnboardingOrientationCompleteRequest { outcome: OnboardingOrientationOutcome::Finished },
    )
    .await
    .unwrap();
    let r2 = orientation_complete(
        &pool,
        &OnboardingOrientationCompleteRequest { outcome: OnboardingOrientationOutcome::Skipped },
    )
    .await
    .unwrap();
    assert_eq!(r1.orientation_done_at, r2.orientation_done_at);
}

// ── section_set ───────────────────────────────────────────────────────────

#[tokio::test]
async fn section_set_hides_permanently() {
    let pool = setup_pool().await;
    let resp = section_set(
        &pool,
        &OnboardingSectionSetRequest { hidden: Some(true), sidebar_collapsed: None },
    )
    .await
    .unwrap();
    assert!(resp.flags.section_hidden);
}

#[tokio::test]
async fn section_set_rejects_unhide() {
    let pool = setup_pool().await;
    let err = section_set(
        &pool,
        &OnboardingSectionSetRequest { hidden: Some(false), sidebar_collapsed: None },
    )
    .await
    .unwrap_err();
    assert_eq!(err, OnboardingError::SectionUnhideNotAllowed);
}

#[tokio::test]
async fn section_set_rejects_empty_request() {
    let pool = setup_pool().await;
    let err =
        section_set(&pool, &OnboardingSectionSetRequest { hidden: None, sidebar_collapsed: None })
            .await
            .unwrap_err();
    assert_eq!(err, OnboardingError::SectionSetEmptyRequest);
}

#[tokio::test]
async fn section_set_persists_collapse() {
    let pool = setup_pool().await;
    let resp = section_set(
        &pool,
        &OnboardingSectionSetRequest { hidden: None, sidebar_collapsed: Some(true) },
    )
    .await
    .unwrap();
    assert!(resp.flags.sidebar_collapsed);
    assert!(!resp.flags.section_hidden);
}

// ── FR-031 settle path ───────────────────────────────────────────────────

#[tokio::test]
async fn settling_last_item_hides_section() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    // Dismiss every item; the last one settling must auto-hide the
    // section (FR-031).
    let ids: Vec<&str> = ITEM_REGISTRY.iter().map(|i| i.item_id).collect();
    for (idx, id) in ids.iter().enumerate() {
        let resp = set_item_state(
            &pool,
            &OnboardingItemSetStateRequest {
                item_id: (*id).to_owned(),
                state: OnboardingManualState::Dismissed,
            },
        )
        .await
        .unwrap();
        let is_last = idx == ids.len() - 1;
        assert_eq!(resp.item.state, OnboardingItemState::Dismissed);
        let flags = repo::load_flags(&pool).await.unwrap();
        assert_eq!(
            flags.section_hidden_at.is_some(),
            is_last,
            "section must hide exactly on the settling transition of the last item"
        );
    }
}

#[tokio::test]
async fn restore_clears_auto_hide_but_leaves_items_settled() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();
    for item in ITEM_REGISTRY {
        set_item_state(
            &pool,
            &OnboardingItemSetStateRequest {
                item_id: item.item_id.to_owned(),
                state: OnboardingManualState::Dismissed,
            },
        )
        .await
        .unwrap();
    }
    assert!(repo::load_flags(&pool).await.unwrap().section_hidden_at.is_some());

    let resp = restore(&pool).await.unwrap();
    assert!(!resp.state.flags.section_hidden, "restore must unhide the section (FR-014)");
    // All-dismissed state survives restore untouched (manual states are
    // never re-derived).
    assert!(resp.state.items.iter().all(|i| i.state == OnboardingItemState::Dismissed));
}

// ── restore (FR-014) ──────────────────────────────────────────────────────

#[tokio::test]
async fn restore_re_derives_automatic_items_only() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();

    // Manually check one item, dismiss another — both must survive
    // restore untouched.
    set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "sessions.review_first".to_owned(),
            state: OnboardingManualState::ManuallyChecked,
        },
    )
    .await
    .unwrap();
    set_item_state(
        &pool,
        &OnboardingItemSetStateRequest {
            item_id: "calibration.review_masters".to_owned(),
            state: OnboardingManualState::Dismissed,
        },
    )
    .await
    .unwrap();

    // A milestone becomes newly true; only restore should surface it
    // (not a plain get_state read).
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, channel_drift, is_mosaic, created_at, updated_at) \
         VALUES ('proj-1', 'Proj 1', 'PixInsight', 'setup_incomplete', 'proj-1', 0, 0, \
                 '2026-07-18T00:00:00Z', '2026-07-18T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let resp = restore(&pool).await.unwrap();
    let by_id: HashMap<&str, OnboardingItemState> =
        resp.state.items.iter().map(|i| (i.item_id.as_str(), i.state)).collect();

    assert_eq!(by_id["sessions.review_first"], OnboardingItemState::ManuallyChecked);
    assert_eq!(by_id["calibration.review_masters"], OnboardingItemState::Dismissed);
    assert_eq!(by_id["projects.create_first"], OnboardingItemState::AutoChecked);
}

#[tokio::test]
async fn restore_is_idempotent() {
    let pool = setup_pool().await;
    get_state(&pool).await.unwrap();
    let r1 = restore(&pool).await.unwrap();
    let r2 = restore(&pool).await.unwrap();
    let ids1: Vec<_> = r1.state.items.iter().map(|i| (i.item_id.clone(), i.state)).collect();
    let ids2: Vec<_> = r2.state.items.iter().map(|i| (i.item_id.clone(), i.state)).collect();
    assert_eq!(ids1, ids2);
}
