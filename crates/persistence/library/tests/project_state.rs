// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Project's lifecycle in the catalog (spec 065 PRJ-FR-14/25/30, PRJ-AC-15,
//! PRJ-AC-21, PRJ-AC-34, PRJ-AC-43; D-W80, D-W97, D-W112): Wrap up records
//! Clean up, Trash, then Archive, each once and in order, and Close takes the
//! Closed snapshot and locks the Project for good. Reaching every goal never
//! closes a Project, there is no Reopen, and Duplicate continues a Closed
//! Project as a new open one.
//!
//! Rewritten for the F4 Project model. The run-era tests
//! `mark_done_names_non_complete_runs_and_refuses`,
//! `reopen_restores_open_with_runs_goals_members` and
//! `done_projects_hidden_unless_show_done` asserted Mark Done over runs,
//! Reopen of a Done Project and the Done list; the decision record removed
//! all three (§2: "Remove runs as separate prepared folders", "[PROVISIONAL]
//! There is no Reopen"; §5 Removed: "the Finish and Reopen gates on
//! preparation"), so they are deleted. `goals_met_never_mark_done` keeps its
//! behaviour as `goals_met_never_close_the_project`.
#![cfg(unix)]

#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/project_state.rs"]
mod project_state_support;
mod support;

use persistence_library::{Catalog, ClosedProject};
use platevault_model::{
    Availability, Classification, DuplicateRequest, HeldFrameState, InputKind, MasterBasis,
    MasterEvidence, MasterOfferState, MeasurementMethod, NativePath, ProjectLifecycle, Quality,
    SettledPin, WrapUpBlocker, WrapUpOutcome, WrapUpStep,
};
use project_state_support::{ha_frames, world, World, HA};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use std::collections::BTreeSet;
use support::{expected, expected_session, kind, target, DiskProbe};
use uuid::Uuid;

use serde_json::json;
fn method() -> MeasurementMethod {
    MeasurementMethod::new("platevault.stars", 1)
}

/// A Project on NGC 7000 and the `RedCat` with an Ha goal of 2 frames,
/// holding the fixture's one session.
async fn held(world: &World) -> (Uuid, Uuid) {
    let project = world.project("NGC 7000 Ha", vec![ha_frames(world.ngc.candidate.id, 2)]).await;
    let session = world.session().await.id;
    membership_support::hold(&world.catalog, project.id, session, world.redcat.id).await;
    (project.id, session)
}

async fn revision(catalog: &Catalog, project: Uuid) -> u64 {
    catalog.wrap_up_status(project).await.unwrap().desired_revision
}

/// Proceed through Clean up and Trash with nothing selected, then Close
/// project… with no archive.
async fn close(catalog: &Catalog, project: Uuid) -> ClosedProject {
    let revision = revision(catalog, project).await;
    for step in [WrapUpStep::CleanUp, WrapUpStep::Trash] {
        catalog.record_wrap_up_step(project, revision, step, WrapUpOutcome::Skipped).await.unwrap();
    }
    catalog.close_project(project, revision, &method(), &[]).await.unwrap()
}

/// PRJ-FR-14, PRJ-AC-15: only the user closes a Project. Every goal met
/// leaves it open, at the start of its Wrap up, with no snapshot.
#[tokio::test]
async fn goals_met_never_close_the_project() {
    let world = world().await;
    let catalog = &world.catalog;
    let (project, _) = held(&world).await;
    let before = revision(catalog, project).await;
    let progress = catalog.project_progress_basis(project, &method()).await.unwrap();
    assert!(progress.goals.iter().all(|goal| goal.met), "{progress:#?}");

    let status = catalog.wrap_up_status(project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    assert_eq!((status.blocker, status.current), (None, Some(WrapUpStep::CleanUp)));
    assert_eq!(status.records, Vec::<platevault_model::WrapUpRecord>::new());
    assert_eq!(status.desired_revision, before, "nothing wrote the Project");
    assert!(catalog.closed_snapshot(project).await.unwrap().is_none());

    let closed = close(catalog, project).await;
    assert_eq!(closed.lifecycle, ProjectLifecycle::Closed, "the user's Close is the only way");
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-25, PRJ-AC-34: Close records the snapshot of the basis and the
/// calibration each session used, and locks the Project for good. A later
/// Library rejection changes neither the snapshot nor its sessions, adds no
/// pending change, every edit is refused, and nothing reopens it.
#[tokio::test]
async fn close_locks_for_good_with_a_calibration_snapshot() {
    let world = world().await;
    let catalog = &world.catalog;
    let (project, session) = held(&world).await;
    let closed = close(catalog, project).await;

    assert_eq!(closed.lifecycle, ProjectLifecycle::Closed, "nothing was archived");
    let snapshot = catalog.closed_snapshot(project).await.unwrap().expect("Close took it");
    assert_eq!(snapshot, closed.snapshot);
    assert!(snapshot.never_applied(), "a Project never applied freezes its desired basis");
    let frozen = &snapshot.basis.groups[0].sessions[0];
    assert_eq!(frozen.session_id, session);
    assert_eq!(
        [&frozen.calibration.dark, &frozen.calibration.flat, &frozen.calibration.bias],
        [&SettledPin::Declined; 3],
        "the No answers are recorded as the calibration used"
    );
    assert!(snapshot.goals.iter().all(|goal| goal.met), "goals freeze at Close");

    let assets = catalog.session(session).await.unwrap().assets;
    catalog.set_quality(&[expected(&assets[0])], Quality::Unusable, DiskProbe).await.unwrap();
    assert_eq!(catalog.closed_snapshot(project).await.unwrap().unwrap(), snapshot);
    let pending = catalog.project_pending_changes(project).await.unwrap();
    assert_eq!(pending, Vec::<platevault_model::PendingChange>::new());

    let desired = catalog.project_desired(project).await.unwrap();
    let refused =
        catalog.remove_project_sessions(project, desired.revision, &[session]).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    assert_eq!(catalog.project_desired(project).await.unwrap().sessions.len(), 1);

    assert!(ProjectLifecycle::Closed.transition(ProjectLifecycle::Open).is_err(), "no Reopen");
    let reopen = catalog.reopen_wrap_up_step(project, WrapUpStep::CleanUp).await.unwrap_err();
    assert_eq!(kind(&reopen), "invalid_input", "{reopen}");
    let again = catalog.close_project(project, desired.revision, &method(), &[]).await.unwrap_err();
    assert_eq!(kind(&again), "invalid_input", "{again}");

    let status = catalog.wrap_up_status(project).await.unwrap();
    assert_eq!(
        status.blocker,
        Some(WrapUpBlocker::NotOpen { lifecycle: ProjectLifecycle::Closed })
    );
    assert_eq!(status.current, None, "the Wrap up tab is a read-only record");
    let steps: Vec<_> = status.records.iter().map(|record| (record.step, record.outcome)).collect();
    assert_eq!(
        steps,
        [
            (WrapUpStep::CleanUp, WrapUpOutcome::Skipped),
            (WrapUpStep::Trash, WrapUpOutcome::Skipped),
            (WrapUpStep::Archive, WrapUpOutcome::Skipped),
        ]
    );
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-14: Clean up, Trash, then Archive, each once; reopening a step
/// removes it and the later ones; nothing records while an operation runs
/// or at a stale revision.
#[tokio::test]
async fn wrap_up_runs_its_steps_in_order_and_reopens_back_to_front() {
    let world = world().await;
    let catalog = &world.catalog;
    let (project, _) = held(&world).await;
    let revision = revision(catalog, project).await;

    let early = catalog
        .record_wrap_up_step(project, revision, WrapUpStep::Trash, WrapUpOutcome::Skipped)
        .await
        .unwrap_err();
    assert_eq!(kind(&early), "invalid_input", "{early}");
    let stale = catalog
        .record_wrap_up_step(project, revision + 1, WrapUpStep::CleanUp, WrapUpOutcome::Skipped)
        .await
        .unwrap_err();
    assert_eq!(kind(&stale), "conflict", "{stale}");
    let closing = catalog.close_project(project, revision, &method(), &[]).await.unwrap_err();
    assert_eq!(kind(&closing), "invalid_input", "{closing}");

    let operation = catalog.begin_clean_up(project, revision).await.unwrap();
    let status = catalog.wrap_up_status(project).await.unwrap();
    assert_eq!(
        status.blocker,
        Some(WrapUpBlocker::OperationRunning {
            kind: platevault_model::ProjectOperationKind::CleanUp
        })
    );
    let busy = catalog
        .record_wrap_up_step(project, revision, WrapUpStep::CleanUp, WrapUpOutcome::Skipped)
        .await
        .unwrap_err();
    assert_eq!(kind(&busy), "invalid_input", "{busy}");
    let record = catalog.finish_clean_up(&operation, false).await.unwrap();
    assert_eq!(
        (record.outcome, record.operation_id),
        (WrapUpOutcome::Finished, Some(operation.id))
    );
    catalog
        .record_wrap_up_step(project, revision, WrapUpStep::Trash, WrapUpOutcome::Skipped)
        .await
        .unwrap();

    let reopened = catalog.reopen_wrap_up_step(project, WrapUpStep::CleanUp).await.unwrap();
    assert!(reopened.records.is_empty(), "Trash went with Clean up: {reopened:#?}");
    assert_eq!(reopened.current, Some(WrapUpStep::CleanUp));
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-30, PRJ-AC-43: Duplicate of a Closed Project is a new open Project
/// with the same session in a copy of its group, on the Target it joined on
/// (not the one the Library confirms now), its goals and notes, no View and
/// no link; the original keeps its snapshot and sessions.
#[tokio::test]
async fn duplicate_continues_a_closed_project_with_its_joined_target() {
    let world = world().await;
    let catalog = &world.catalog;
    let (project, session) = held(&world).await;
    let renamed = catalog
        .update_project(project, revision(catalog, project).await, "NGC 7000 Ha", Some("season 1"))
        .await
        .unwrap();
    let joined = catalog.project_desired(project).await.unwrap().sessions[0].target_id;
    let closed = close(catalog, project).await;
    let other = catalog.save_target(&target("NGC 7000 East", "ngc 7000 east"), None).await.unwrap();
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.associate_target(&[expected_session(&current)], other.candidate.id).await.unwrap();

    let request = DuplicateRequest {
        project_id: project,
        name: "NGC 7000 Ha · 2".into(),
        sessions: vec![session],
        goals: true,
        notes: true,
        settings: true,
    };
    let duplicate = catalog.duplicate_project(&request).await.unwrap();

    assert_ne!(duplicate.id, project);
    assert_eq!(duplicate.notes.as_deref(), Some("season 1"));
    assert_eq!(duplicate.rig_ids, renamed.rig_ids);
    assert_eq!(duplicate.subjects[0].target_id, renamed.subjects[0].target_id);
    assert_eq!(
        duplicate.goals.iter().map(|goal| &goal.goal).collect::<Vec<_>>(),
        renamed.goals.iter().map(|goal| &goal.goal).collect::<Vec<_>>()
    );
    let copied = catalog.project_desired(duplicate.id).await.unwrap();
    let source = catalog.project_desired(project).await.unwrap();
    assert_eq!(copied.lifecycle, ProjectLifecycle::Open);
    assert_eq!(copied.groups.len(), 1);
    assert_ne!(copied.groups[0].id, source.groups[0].id, "fresh ids, no link");
    assert_eq!(
        (&copied.groups[0].name, copied.groups[0].rig_id),
        (&source.groups[0].name, source.groups[0].rig_id)
    );
    assert_eq!(copied.sessions[0].session_id, session);
    assert_eq!(copied.sessions[0].target_id, joined, "Duplicate copies the joined Target");
    assert_ne!(joined, other.candidate.id);
    assert_eq!(copied.captures.len(), source.captures.len());
    assert!(catalog.apply_inputs(duplicate.id).await.unwrap().installed.is_none(), "no View");

    assert_eq!(catalog.closed_snapshot(project).await.unwrap().unwrap(), closed.snapshot);
    assert_eq!(source.lifecycle, ProjectLifecycle::Closed);
    let stray = DuplicateRequest { sessions: vec![Uuid::new_v4()], ..request };
    let refused = catalog.duplicate_project(&stray).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    world.catalog.close().await.unwrap();
}

/// D-W124: Wrap up's archive naming uses an agreeing Suggested Target exactly
/// like a user-confirmed Target, but an alias without qualified geometry is ignored.
#[tokio::test]
async fn archive_assets_use_only_evidence_qualified_suggested_targets() {
    let world = world().await;
    let catalog = &world.catalog;
    let (_, session) = held(&world).await;
    let sessions = BTreeSet::from([session]);
    let archive_target = |assets: &[persistence_library::ArchiveAsset]| {
        assets.iter().find(|asset| asset.session_id == session).unwrap().target.clone()
    };

    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
            .await
            .unwrap();
    sqlx::query(
        "UPDATE associations SET state = 'suggested', evidence = ?1 \
         WHERE session_id = ?2 AND kind = 'target'",
    )
    .bind(json!([{"kind":"alias","normalized":"ngc 7000","agrees":true}]).to_string())
    .bind(session.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    assert_eq!(archive_target(&catalog.archive_assets(&sessions).await.unwrap()), None);

    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
            .await
            .unwrap();
    sqlx::query(
        "UPDATE associations SET evidence = ?1 \
         WHERE session_id = ?2 AND kind = 'target'",
    )
    .bind(
        json!([
            {"kind":"alias","normalized":"ngc 7000","agrees":true},
            {"kind":"coordinates","ra_deg":314.75,"dec_deg":44.33,"qualified":true}
        ])
        .to_string(),
    )
    .bind(session.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    assert_eq!(
        archive_target(&catalog.archive_assets(&sessions).await.unwrap()).as_deref(),
        Some("NGC 7000")
    );
    world.catalog.close().await.unwrap();
}
/// CAL-FR-06, RES-FR-07: the offer transaction independently refuses Hide and
/// Restore after its Project closes, even when callers bypass core's early gate.
#[tokio::test]
async fn closed_project_refuses_master_offer_catalog_operations() {
    let world = world().await;
    let project = world.project("NGC 7000 Ha", vec![ha_frames(world.ngc.candidate.id, 2)]).await;
    let path = NativePath::from_path(std::path::Path::new("WBPP/master/masterDark_300s.fit"));
    let sha256 = "a".repeat(64);
    let classification = Classification {
        kind: InputKind::Dark,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(30),
            detector: "test".into(),
        }),
    };
    let offer = world
        .catalog
        .offer_processing_master(project.id, &path, &sha256, &classification, None)
        .await
        .unwrap()
        .unwrap();
    close(&world.catalog, project.id).await;
    let hidden = world.catalog.dismiss_processing_master(offer.id, &sha256).await.unwrap_err();
    assert_eq!(kind(&hidden), "invalid_input", "{hidden}");
    assert_eq!(hidden.to_string(), "invalid input: a closed Project's Output is read-only");
    let restored = world.catalog.restore_processing_master(offer.id, &sha256, &path).await;
    assert_eq!(
        restored.unwrap_err().to_string(),
        "invalid input: a closed Project's Output is read-only"
    );
    assert_eq!(
        world.catalog.processing_master_offer(offer.id).await.unwrap().state,
        MasterOfferState::Offered,
        "the refused catalog transactions leave the offer unchanged"
    );
    world.catalog.close().await.unwrap();
}

fn dark_classification() -> Classification {
    Classification {
        kind: InputKind::Dark,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(30),
            detector: "test".into(),
        }),
    }
}

/// wre19.5: a rerun that writes the same master bytes to another path in
/// `Processing/` moves the recorded path of an offered or hidden offer, keeps
/// its state and id, and makes no second offer. Restore then reads the new path.
#[tokio::test]
async fn moved_master_bytes_move_the_offer_path_and_keep_its_state() {
    let world = world().await;
    let project = world.project("NGC 7000 Ha", vec![ha_frames(world.ngc.candidate.id, 2)]).await;
    let first = NativePath::from_path(std::path::Path::new("WBPP/master/masterDark_300s.fit"));
    let second = NativePath::from_path(std::path::Path::new("WBPP/rerun/masterDark_300s.fit"));
    let sha256 = "a".repeat(64);
    let classification = dark_classification();
    let offer = world
        .catalog
        .offer_processing_master(project.id, &first, &sha256, &classification, None)
        .await
        .unwrap()
        .unwrap();

    // Offered, moved.
    let again = world
        .catalog
        .offer_processing_master(project.id, &second, &sha256, &classification, None)
        .await
        .unwrap();
    assert!(again.is_none(), "the digest was offered before: no second offer");
    let moved = world.catalog.processing_master_offer(offer.id).await.unwrap();
    assert_eq!(moved.path, second);
    assert_eq!(moved.state, MasterOfferState::Offered);
    assert_eq!(world.catalog.processing_master_offers(project.id).await.unwrap().len(), 1);

    // Hidden, moved back: still hidden, path follows, Restore succeeds.
    world.catalog.dismiss_processing_master(offer.id, &sha256).await.unwrap();
    world
        .catalog
        .offer_processing_master(project.id, &first, &sha256, &classification, None)
        .await
        .unwrap();
    let hidden = world.catalog.processing_master_offer(offer.id).await.unwrap();
    assert_eq!(hidden.path, first);
    assert_eq!(hidden.state, MasterOfferState::Dismissed);
    assert!(hidden.decided_at.is_some());
    let restored =
        world.catalog.restore_processing_master(offer.id, &sha256, &first).await.unwrap();
    assert_eq!(restored.path, first);
    assert_eq!(restored.state, MasterOfferState::Offered);
    world.catalog.close().await.unwrap();
}

/// wre19.5 review: Restore commits only for the path it hashed. An offer that
/// moved meanwhile is refused, still hidden.
#[tokio::test]
async fn restore_refuses_an_offer_that_moved_since_it_was_read() {
    let world = world().await;
    let project = world.project("NGC 7000 Ha", vec![ha_frames(world.ngc.candidate.id, 2)]).await;
    let first = NativePath::from_path(std::path::Path::new("WBPP/master/masterDark_300s.fit"));
    let second = NativePath::from_path(std::path::Path::new("WBPP/rerun/masterDark_300s.fit"));
    let sha256 = "a".repeat(64);
    let classification = dark_classification();
    let offer = world
        .catalog
        .offer_processing_master(project.id, &first, &sha256, &classification, None)
        .await
        .unwrap()
        .unwrap();
    world.catalog.dismiss_processing_master(offer.id, &sha256).await.unwrap();
    world
        .catalog
        .offer_processing_master(project.id, &second, &sha256, &classification, None)
        .await
        .unwrap();
    let refused = world.catalog.restore_processing_master(offer.id, &sha256, &first).await;
    assert_eq!(kind(&refused.unwrap_err()), "invalid_input");
    assert_eq!(
        world.catalog.processing_master_offer(offer.id).await.unwrap().state,
        MasterOfferState::Dismissed
    );
    world.catalog.restore_processing_master(offer.id, &sha256, &second).await.unwrap();
    world.catalog.close().await.unwrap();
}

/// wre19.5: a moved file whose bytes changed is a new offer; the old digest's
/// offer keeps its path.
#[tokio::test]
async fn changed_bytes_at_a_new_path_are_a_new_offer() {
    let world = world().await;
    let project = world.project("NGC 7000 Ha", vec![ha_frames(world.ngc.candidate.id, 2)]).await;
    let first = NativePath::from_path(std::path::Path::new("WBPP/master/masterDark_300s.fit"));
    let second = NativePath::from_path(std::path::Path::new("WBPP/rerun/masterDark_300s.fit"));
    let old = "a".repeat(64);
    let new = "b".repeat(64);
    let classification = dark_classification();
    let offer = world
        .catalog
        .offer_processing_master(project.id, &first, &old, &classification, None)
        .await
        .unwrap()
        .unwrap();
    let fresh = world
        .catalog
        .offer_processing_master(project.id, &second, &new, &classification, None)
        .await
        .unwrap()
        .expect("different bytes are a new offer");
    assert_ne!(fresh.id, offer.id);
    assert_eq!(world.catalog.processing_master_offer(offer.id).await.unwrap().path, first);
    assert_eq!(world.catalog.processing_master_offers(project.id).await.unwrap().len(), 2);

    world.catalog.close().await.unwrap();
}

async fn raw(world: &World) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
        .await
        .unwrap()
}

fn desired_copies(desired: &platevault_model::ProjectDesired) -> BTreeSet<Uuid> {
    desired.captures.iter().flat_map(|c| c.copies.iter().map(|copy| copy.asset_id)).collect()
}

fn held_copies(held: &[platevault_model::HeldFrame]) -> BTreeSet<Uuid> {
    held.iter().map(|frame| frame.asset_id).collect()
}

/// astro_plan-d3t9w: the held copies and `desired.captures` come from one
/// snapshot. The production read is held after its first read while a second
/// connection removes the session and commits; the read still names the same
/// copies on both sides, where two snapshots would disagree.
#[tokio::test]
#[cfg_attr(
    not(feature = "test-counters"),
    ignore = "needs the read pause: run with --features test-counters"
)]
async fn held_frames_and_desired_read_one_snapshot() {
    let world = world().await;
    let catalog = &world.catalog;
    let (project, session) = held(&world).await;

    #[cfg(feature = "test-counters")]
    {
        let before = revision(catalog, project).await;
        let (reached, resume) = Catalog::pause_held_frames_read_for_test(project);
        let remove = async {
            reached.await.expect("the read reaches its pause");
            // The catalog's writer, a second connection, commits the removal.
            catalog.remove_project_sessions(project, before, &[session]).await.unwrap();
            resume.send(()).unwrap();
        };
        let (read, ()) = tokio::join!(catalog.project_desired_and_held_frames(project), remove);
        let (desired, held) = read.unwrap();
        assert!(!desired_copies(&desired).is_empty(), "{desired:#?}");
        assert_eq!(held_copies(&held), desired_copies(&desired), "one snapshot agrees");
    }

    #[cfg(not(feature = "test-counters"))]
    let _ = session;

    // Control: a fresh read sees the removal on both sides.
    let (desired, held) = catalog.project_desired_and_held_frames(project).await.unwrap();
    assert_eq!(held_copies(&held), desired_copies(&desired));
    assert!(held.is_empty(), "{held:?}");
    world.catalog.close().await.unwrap();
}

/// LIB-FR-18, LIB-AC-19 (astro_plan-efr8w): a frame trashed while a Closed or an
/// Archived Project held it is still listed by that Project, marked Trashed
/// (`Unresolved`); the Project's captures and a sibling live frame are untouched.
#[tokio::test]
async fn a_frozen_project_still_lists_its_trashed_frame_marked_trashed() {
    for lifecycle in [ProjectLifecycle::Closed, ProjectLifecycle::Archived] {
        let world = world().await;
        let catalog = &world.catalog;
        let (project, _) = held(&world).await;
        if lifecycle == ProjectLifecycle::Closed {
            close(catalog, project).await;
        } else {
            let mut conn = raw(&world).await;
            for sql in [
                "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
                 VALUES (?1, 'clean_up', 'skipped', '2026-12-11T00:00:00Z'), \
                 (?1, 'trash', 'skipped', '2026-12-11T00:00:00Z'), \
                 (?1, 'archive', 'finished', '2026-12-11T00:00:00Z')",
                "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
                 VALUES (?1, NULL, json_object('projectId', ?1), \
                 '2026-12-11T00:00:00Z')",
                "UPDATE projects SET lifecycle = 'closing', closed_at = '2026-12-11T00:00:00Z' WHERE id = ?1",
                "UPDATE projects SET lifecycle = 'archived' WHERE id = ?1",
            ] {
                sqlx::query(sql).bind(project.to_string()).execute(&mut conn).await.unwrap();
            }
        }
        let status = catalog.wrap_up_status(project).await.unwrap();
        assert_eq!(status.lifecycle, lifecycle);

        let located = catalog.location_assets(world.location.id).await.unwrap();
        let gone = support::by_name(&located, HA[0]);
        let kept = support::by_name(&located, HA[1]);
        let name = HA[0];
        let source = world.fx.root.join(name);
        let sha256 = support::sha_of(&source);
        let bin = world.fx.temp.path().join("Trash");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::rename(&source, bin.join(name)).unwrap();
        let frame = persistence_library::TrashedFrame { asset_id: gone.id, sha256 };
        catalog.record_trashed(Uuid::new_v4(), &[frame]).await.unwrap();

        let (desired, held) = catalog.project_desired_and_held_frames(project).await.unwrap();
        assert_eq!(held_copies(&held), desired_copies(&desired), "{lifecycle:?}: still listed");
        let state = |id| held.iter().find(|frame| frame.asset_id == id).map(|frame| frame.state);
        assert_eq!(state(gone.id), Some(HeldFrameState::Unresolved), "{lifecycle:?}: Trashed");
        assert_eq!(state(kept.id), Some(HeldFrameState::Resolved), "{lifecycle:?}: sibling live");
        let marker = catalog.asset(gone.id).await.unwrap().availability;
        assert_eq!(marker, Availability::Trashed, "{lifecycle:?}");
        world.catalog.close().await.unwrap();
    }
}

/// astro_plan-d3t9w: a stored availability no state names is a corrupt record,
/// never a live (Resolved) copy, even in an active location.
#[tokio::test]
async fn an_invalid_stored_availability_is_a_persistence_failure() {
    let world = world().await;
    let (project, _) = held(&world).await;
    let mut conn = raw(&world).await;
    let changed = sqlx::query(
        "UPDATE assets SET availability = 'misplaced' WHERE id IN \
         (SELECT asset_id FROM project_capture_copies WHERE project_id = ?1)",
    )
    .bind(project.to_string())
    .execute(&mut conn)
    .await
    .unwrap()
    .rows_affected();
    assert!(changed > 0);
    let lifecycles: Vec<String> = sqlx::query_scalar("SELECT DISTINCT lifecycle FROM locations")
        .fetch_all(&mut conn)
        .await
        .unwrap();
    assert_eq!(lifecycles, ["active"], "the copies' location is active");

    let error = persistence_library::read_held_frames(&mut conn, project).await.unwrap_err();
    assert!(matches!(error, platevault_model::LibraryError::PersistenceFailure(_)), "{error:?}");
    conn.close().await.unwrap();
    world.catalog.close().await.unwrap();
}
