// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `discard_project_change` (D-W109, VSEL-FR-12, J25 S4): each of the
//! Project's own pending changes goes back to the basis of the installed
//! View on its own, in one revision, and a Library or calibration change is
//! refused.

#[path = "support/apply.rs"]
mod apply_support;

use apply_support::{catalogued, World, HA, OIII};
use platevault_core::library::InventoryProbe;
use platevault_core::projects::SessionToAdd;
use platevault_core::*;
use uuid::Uuid;

/// The shared Apply world with HA and OIII held in one framing group and
/// applied: what the View was built from.
async fn applied() -> (World, Session, Session, ProjectDesired) {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = desired(&world).await.revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    let oiii = world.admissible(OIII[0]).await;
    let revision = desired(&world).await.revision;
    let mut adds = Vec::new();
    for id in [ha.id, oiii.id] {
        let target_id = world.library.catalog().session_current_target(id).await.unwrap().unwrap();
        adds.push(SessionToAdd {
            session_id: id,
            expected: None,
            decision_revision: world
                .catalog()
                .session(id)
                .await
                .unwrap()
                .summary
                .session
                .decision_revision,
            target_id,
        });
    }
    world.library.add_project_sessions(world.project, revision, &adds, None).await.unwrap();
    world.apply().await;
    let applied = desired(&world).await;
    (world, ha, oiii, applied)
}

async fn desired(world: &World) -> ProjectDesired {
    world.catalog().project_desired(world.project).await.unwrap()
}

async fn pending(world: &World) -> Vec<PendingChange> {
    world.catalog().project_pending_changes(world.project).await.unwrap()
}

/// The pending change `matches` picks; it must be there.
async fn find(world: &World, matches: impl Fn(&PendingChange) -> bool) -> PendingChange {
    let all = pending(world).await;
    all.iter().find(|change| matches(change)).cloned().unwrap_or_else(|| panic!("{all:#?}"))
}

async fn discard(world: &World, change: &PendingChange) -> Result<ProjectDesired, LibraryError> {
    let revision = desired(world).await.revision;
    world.catalog().discard_project_change(world.project, revision, change).await
}

/// Discard `change` and check it is gone in one revision.
async fn discard_ok(world: &World, change: &PendingChange) -> ProjectDesired {
    let before = desired(world).await;
    let after = discard(world, change).await.unwrap();
    assert_eq!(after.revision, before.revision + 1, "one change, one revision");
    assert!(!pending(world).await.contains(change), "{change:?} is still pending");
    after
}

/// What a discard restores: settings, groups, each held session's group,
/// placement and Target, and every capture with its choice.
fn shape(
    state: &ProjectDesired,
) -> (
    ProjectViewSettings,
    Vec<ProjectGroup>,
    Vec<(Uuid, Uuid, SessionPlacement, Uuid)>,
    Vec<ProjectCapture>,
) {
    let mut sessions: Vec<_> = state
        .sessions
        .iter()
        .map(|member| (member.session_id, member.group_id, member.placement, member.target_id))
        .collect();
    sessions.sort_by_key(|session| session.0);
    (state.settings.clone(), state.groups.clone(), sessions, state.captures.clone())
}

fn refusal(error: &LibraryError) -> &str {
    match error {
        LibraryError::InvalidInput(message) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn keys(state: &ProjectDesired, session: Uuid) -> Vec<Uuid> {
    state
        .captures
        .iter()
        .filter(|capture| capture.session_id == session)
        .map(|capture| capture.capture_key)
        .collect()
}

#[tokio::test]
async fn a_session_added_since_the_view_goes() {
    let (world, ha, oiii, applied) = applied().await;
    world
        .catalog()
        .remove_project_sessions(world.project, applied.revision, &[oiii.id])
        .await
        .unwrap();
    world.apply().await;
    let applied = desired(&world).await;
    let adds = [SessionToAdd {
        session_id: oiii.id,
        expected: None,
        decision_revision: world
            .catalog()
            .session(oiii.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(oiii.id).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(world.project, applied.revision, &adds, None).await.unwrap();
    let change = find(&world, |change| {
        matches!(change, PendingChange::SessionAdded { session_id, .. } if *session_id == oiii.id)
    })
    .await;
    let after = discard_ok(&world, &change).await;
    assert_eq!(shape(&after), shape(&applied));
    assert!(after.sessions.iter().any(|member| member.session_id == ha.id));
}

#[tokio::test]
async fn a_removed_session_and_its_removed_group_come_back() {
    let (world, ha, oiii, applied) = applied().await;
    let state = world
        .catalog()
        .remove_project_sessions(world.project, applied.revision, &[ha.id, oiii.id])
        .await
        .unwrap();
    assert!(state.groups.is_empty(), "the emptied framing group went");
    let group = applied.groups[0].id;
    let change = find(&world, |change| {
        matches!(change, PendingChange::SessionRemoved { session_id, .. } if *session_id == ha.id)
    })
    .await;
    discard_ok(&world, &change).await;
    let change = find(&world, |change| {
        matches!(change, PendingChange::SessionRemoved { session_id, .. } if *session_id == oiii.id)
    })
    .await;
    let after = discard_ok(&world, &change).await;
    assert_eq!(shape(&after), shape(&applied), "group {group} and both sessions are back");
    assert_eq!(pending(&world).await, Vec::<PendingChange>::new());
}

#[tokio::test]
async fn a_removed_group_comes_back_alone() {
    let (world, ha, oiii, applied) = applied().await;
    world
        .catalog()
        .remove_project_sessions(world.project, applied.revision, &[ha.id, oiii.id])
        .await
        .unwrap();
    let change = find(&world, |change| matches!(change, PendingChange::GroupRemoved { .. })).await;
    let after = discard_ok(&world, &change).await;
    assert_eq!(after.groups, emptied(&applied.groups));
    assert!(after.sessions.is_empty(), "the sessions' removals stay pending");
}

#[tokio::test]
async fn a_moved_session_returns_to_its_gone_group_with_its_placement() {
    let (world, ha, oiii, applied) = applied().await;
    let group = applied.groups[0].id;
    let state = world
        .library
        .split_project_group(world.project, applied.revision, group, &[oiii.id], None)
        .await
        .unwrap();
    let split = state.groups.iter().find(|held| held.id != group).unwrap().id;
    world
        .catalog()
        .move_project_sessions(world.project, state.revision, &[ha.id], split)
        .await
        .unwrap();
    assert!(desired(&world).await.groups.iter().all(|held| held.id != group), "group went");
    let change = find(&world, |change| {
        matches!(change, PendingChange::SessionMoved { session_id, .. } if *session_id == ha.id)
    })
    .await;
    let after = discard_ok(&world, &change).await;
    let was = applied.sessions.iter().find(|member| member.session_id == ha.id).unwrap();
    let now = after.sessions.iter().find(|member| member.session_id == ha.id).unwrap();
    assert_eq!((now.group_id, now.placement), (was.group_id, was.placement));
    assert_eq!(after.groups.iter().find(|held| held.id == group), Some(&applied.groups[0]));
}

#[tokio::test]
async fn an_added_group_goes_once_it_holds_no_session() {
    let (world, _, oiii, applied) = applied().await;
    let group = applied.groups[0].id;
    world
        .library
        .split_project_group(world.project, applied.revision, group, &[oiii.id], None)
        .await
        .unwrap();
    let added = find(&world, |change| matches!(change, PendingChange::GroupAdded { .. })).await;
    let error = discard(&world, &added).await.unwrap_err();
    assert!(refusal(&error).contains("still holds"), "{error}");
    let moved = find(&world, |change| matches!(change, PendingChange::SessionMoved { .. })).await;
    discard_ok(&world, &moved).await;
    let after = discard_ok(&world, &added).await;
    assert_eq!(shape(&after), shape(&applied));
}

/// Framing group A, emptied and then restored by discarding its removal,
/// and user group B holding an added session, in either discard order.
async fn restored_a_and_added_to_b() -> (World, Uuid, Session, ProjectDesired) {
    let (world, ha, oiii, applied) = applied().await;
    world
        .catalog()
        .remove_project_sessions(world.project, applied.revision, &[oiii.id])
        .await
        .unwrap();
    world.apply().await;
    let applied = desired(&world).await;
    let a = applied.groups[0].id;
    let state = world
        .catalog()
        .remove_project_sessions(world.project, applied.revision, &[ha.id])
        .await
        .unwrap();
    assert!(state.groups.is_empty(), "A went with its last session");
    let state = world
        .library
        .create_project_group(world.project, state.revision, world.rig, "B", &[])
        .await
        .unwrap();
    let b = state.groups.iter().find(|held| held.id != a).unwrap().id;
    let adds = [SessionToAdd {
        session_id: oiii.id,
        expected: None,
        decision_revision: world
            .catalog()
            .session(oiii.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(oiii.id).await.unwrap().unwrap(),
    }];
    world
        .library
        .add_project_sessions(world.project, state.revision, &adds, Some(b))
        .await
        .unwrap();
    (world, a, oiii, applied)
}

/// The groups as a restored group reads: the sessions it held are removed,
/// so it holds no subject (its subjects read from its members).
fn emptied(groups: &[ProjectGroup]) -> Vec<ProjectGroup> {
    groups.iter().map(|group| ProjectGroup { subject_ids: Vec::new(), ..group.clone() }).collect()
}

fn is_added(change: &PendingChange, session: Uuid) -> bool {
    matches!(change, PendingChange::SessionAdded { session_id, .. } if *session_id == session)
}

#[tokio::test]
async fn discarding_an_addition_keeps_a_group_restored_before_it() {
    let (world, a, oiii, applied) = Box::pin(restored_a_and_added_to_b()).await;
    let removed = find(&world, |change| matches!(change, PendingChange::GroupRemoved { .. })).await;
    discard_ok(&world, &removed).await;
    let before = pending(&world).await;
    let added = find(&world, |change| is_added(change, oiii.id)).await;
    let after = discard_ok(&world, &added).await;
    assert_eq!(after.groups.iter().find(|held| held.id == a), Some(&emptied(&applied.groups)[0]));
    let left: Vec<_> = before.into_iter().filter(|change| change != &added).collect();
    assert_eq!(pending(&world).await, left, "only the addition went");
}

#[tokio::test]
async fn discarding_an_addition_then_a_group_removal_restores_the_group() {
    let (world, a, oiii, applied) = Box::pin(restored_a_and_added_to_b()).await;
    let added = find(&world, |change| is_added(change, oiii.id)).await;
    discard_ok(&world, &added).await;
    let removed = find(&world, |change| matches!(change, PendingChange::GroupRemoved { .. })).await;
    let after = discard_ok(&world, &removed).await;
    assert_eq!(after.groups.iter().find(|held| held.id == a), Some(&emptied(&applied.groups)[0]));
    assert!(after.sessions.is_empty(), "the session's removal stays pending");
}

#[tokio::test]
async fn frame_choices_return() {
    let (world, ha, _, applied) = applied().await;
    let ha_keys = keys(&applied, ha.id);
    world
        .catalog()
        .set_project_frames(world.project, applied.revision, &ha_keys[..1], FrameChoice::Exclude)
        .await
        .unwrap();
    world.apply().await;
    let applied = desired(&world).await;
    world
        .catalog()
        .set_project_frames(
            world.project,
            applied.revision,
            &ha_keys[..1],
            FrameChoice::FollowLibrary,
        )
        .await
        .unwrap();
    let revision = desired(&world).await.revision;
    world
        .catalog()
        .set_project_frames(world.project, revision, &ha_keys[1..2], FrameChoice::Exclude)
        .await
        .unwrap();
    let included =
        find(&world, |change| matches!(change, PendingChange::FramesIncluded { .. })).await;
    discard_ok(&world, &included).await;
    let excluded =
        find(&world, |change| matches!(change, PendingChange::FramesExcluded { .. })).await;
    let after = discard_ok(&world, &excluded).await;
    assert_eq!(shape(&after), shape(&applied));
}

#[tokio::test]
async fn a_group_name_and_mark_return() {
    let (world, _, _, applied) = applied().await;
    let group = applied.groups[0].id;
    let state = world
        .library
        .rename_project_group(world.project, applied.revision, group, "Ha nights")
        .await
        .unwrap();
    world
        .library
        .set_project_group_panel(world.project, state.revision, group, true, None)
        .await
        .unwrap();
    let renamed = find(&world, |change| matches!(change, PendingChange::GroupRenamed { .. })).await;
    discard_ok(&world, &renamed).await;
    let marked =
        find(&world, |change| matches!(change, PendingChange::GroupPanelChanged { .. })).await;
    let after = discard_ok(&world, &marked).await;
    assert_eq!(shape(&after), shape(&applied));
}

#[tokio::test]
async fn the_mode_and_keywords_return() {
    let (world, _, _, applied) = applied().await;
    let mut settings = applied.settings.clone();
    settings.mode = ViewMode::Copies;
    settings.keywords = Some(GroupKeywords::new("SET", "TILE").unwrap());
    world
        .library
        .set_project_view_settings(world.project, applied.revision, &settings)
        .await
        .unwrap();
    let mode = find(&world, |change| matches!(change, PendingChange::ModeSwitched { .. })).await;
    let after = discard_ok(&world, &mode).await;
    assert_eq!(after.settings.mode, applied.settings.mode);
    let keywords =
        find(&world, |change| matches!(change, PendingChange::KeywordsChanged { .. })).await;
    let after = discard_ok(&world, &keywords).await;
    assert_eq!(shape(&after), shape(&applied));
}

#[tokio::test]
async fn a_library_change_or_one_not_pending_is_refused_and_writes_nothing() {
    let (world, _, oiii, applied) = applied().await;
    let key = keys(&applied, oiii.id)[1];
    let asset = world
        .catalog()
        .session(oiii.id)
        .await
        .unwrap()
        .assets
        .into_iter()
        .find(|asset| asset.id == key)
        .unwrap();
    let mark = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    world
        .catalog()
        .set_quality(&[mark], Quality::Unusable, InventoryProbe::default())
        .await
        .unwrap();
    let rejected =
        find(&world, |change| matches!(change, PendingChange::LibraryRejected { .. })).await;
    let before = desired(&world).await;
    let error = discard(&world, &rejected).await.unwrap_err();
    assert!(refusal(&error).contains("fixed at its source"), "{error}");
    let stale = PendingChange::ModeSwitched { from: ViewMode::Symlinks, to: ViewMode::Copies };
    let error = discard(&world, &stale).await.unwrap_err();
    assert!(refusal(&error).contains("not pending"), "{error}");
    assert_eq!(desired(&world).await.revision, before.revision, "a refusal writes nothing");
}
