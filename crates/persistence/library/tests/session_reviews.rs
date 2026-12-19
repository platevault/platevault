// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Durable session review completion (spec 064 LIB-FR-17/20/23/24, 067
//! PIX-FR-18; D-W78, D-W97, D-W100).

#![cfg(unix)]

#[path = "support/project_state.rs"]
mod project_state_support;
mod support;

use persistence_library::{Preimage, SessionQuery};
use platevault_model::{ExpectedAsset, Quality, SessionReadiness};
use project_state_support::world;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{expected, scan, DiskProbe};

#[tokio::test]
async fn finish_reopen_and_regroup_are_bound_to_current_intake_state() {
    let world = world().await;
    let catalog = &world.catalog;
    let session = world.session().await;
    let admission = catalog.session_admission(session.id).await.unwrap();
    assert_eq!(admission.intake.readiness(), SessionReadiness::NeedsReview);
    assert_eq!(admission.intake.unreviewed_frames, 2);

    let detail = catalog.session(session.id).await.unwrap();
    let assets: Vec<ExpectedAsset> = detail.assets.iter().map(expected).collect();
    catalog.set_quality(&assets, Quality::Usable, DiskProbe).await.unwrap();
    let stale =
        catalog.finish_session_review(session.id, session.grouping_revision + 1).await.unwrap_err();
    assert!(matches!(stale, platevault_model::LibraryError::Conflict { .. }), "{stale:?}");
    let admission = catalog.session_admission(session.id).await.unwrap();
    assert_eq!(admission.intake.readiness(), SessionReadiness::NeedsReview);
    assert_eq!(admission.intake.unreviewed_frames, 0);

    assert_eq!(
        catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap(),
        session.grouping_revision
    );
    assert_eq!(
        catalog.session_admission(session.id).await.unwrap().intake.readiness(),
        SessionReadiness::Ready
    );

    let project = world.project("Review remains library-owned", Vec::new()).await;
    let project_before = catalog.project(project.id).await.unwrap();
    catalog.reopen_session_review(session.id, session.grouping_revision).await.unwrap();
    let project_after = catalog.project(project.id).await.unwrap();
    assert_eq!(project_after.revision, project_before.revision, "reopen writes no Project state");
    assert_eq!(
        catalog.session_admission(session.id).await.unwrap().intake.readiness(),
        SessionReadiness::NeedsReview
    );
    let not_ready =
        catalog.reopen_session_review(session.id, session.grouping_revision).await.unwrap_err();
    assert!(matches!(not_ready, platevault_model::LibraryError::InvalidInput(_)), "{not_ready:?}");

    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();
    let mut raw =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
            .await
            .unwrap();
    let recorded: i64 =
        sqlx::query_scalar("SELECT grouping_revision FROM session_reviews WHERE session_id = ?1")
            .bind(session.id.to_string())
            .fetch_one(&mut raw)
            .await
            .unwrap();
    assert_eq!(recorded, i64::try_from(session.grouping_revision).unwrap());

    world.fx.write("Ha_003.fits", b"frame Ha_003.fits");
    scan(catalog, &world.fx, &world.location, &["Ha_001.fits", "Ha_002.fits", "Ha_003.fits"]).await;
    let current = catalog.session(session.id).await.unwrap().summary.session;
    assert!(current.grouping_revision > session.grouping_revision);
    let intake = catalog.session_admission(session.id).await.unwrap().intake;
    assert!(!intake.review_finished, "the previous grouping revision no longer counts");
    assert_eq!(intake.readiness(), SessionReadiness::NeedsReview);
    let stale =
        catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap_err();
    assert!(matches!(stale, platevault_model::LibraryError::Conflict { .. }), "{stale:?}");

    let detail = catalog.session(session.id).await.unwrap();
    let added: Vec<ExpectedAsset> = detail
        .assets
        .iter()
        .filter(|asset| asset.relative_path.display().ends_with("Ha_003.fits"))
        .map(expected)
        .collect();
    catalog.set_quality(&added, Quality::Usable, DiskProbe).await.unwrap();
    catalog.finish_session_review(session.id, current.grouping_revision).await.unwrap();
    assert_eq!(
        catalog.session_admission(session.id).await.unwrap().intake.readiness(),
        SessionReadiness::Ready
    );

    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session.id, session.id);
}

#[tokio::test]
async fn reopen_at_a_stale_grouping_revision_keeps_the_newer_record() {
    let world = world().await;
    let catalog = &world.catalog;
    let session = world.session().await;
    let detail = catalog.session(session.id).await.unwrap();
    let assets: Vec<ExpectedAsset> = detail.assets.iter().map(expected).collect();
    catalog.set_quality(&assets, Quality::Usable, DiskProbe).await.unwrap();
    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();

    let stale =
        catalog.reopen_session_review(session.id, session.grouping_revision + 1).await.unwrap_err();
    assert!(matches!(stale, platevault_model::LibraryError::Conflict { .. }), "{stale:?}");
    assert_eq!(
        catalog.session_admission(session.id).await.unwrap().intake.readiness(),
        SessionReadiness::Ready,
        "the completion stays"
    );
}

/// r5 rule 1: whichever path writes it, a change to anything the review reads
/// makes a Reopen Undo stale (a frame's Trash state, a mark on a copy that
/// shares its digest), even one a later write reverted; a write that changes
/// nothing leaves the Undo good.
#[tokio::test]
async fn reopen_undo_is_stale_after_any_change_the_review_reads() {
    let world = world().await;
    let catalog = &world.catalog;
    let session = world.session().await;
    let detail = catalog.session(session.id).await.unwrap();
    let frame = detail.assets[0].id.to_string();
    let mut raw =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
            .await
            .unwrap();
    let assets: Vec<ExpectedAsset> = detail.assets.iter().map(expected).collect();
    catalog.set_quality(&assets, Quality::Usable, DiskProbe).await.unwrap();
    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();
    let stale = |result: Result<u64, platevault_model::LibraryError>| {
        assert!(
            matches!(result, Err(platevault_model::LibraryError::Conflict { .. })),
            "{result:?}"
        );
    };

    // A write that changes nothing: the Undo stands.
    let undo = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE assets SET quality = quality, availability = availability WHERE id = ?1")
        .bind(&frame)
        .execute(&mut raw)
        .await
        .unwrap();
    catalog.undo(&undo).await.unwrap();

    // Trash the frame and restore it in between.
    let undo = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    let availability: String = sqlx::query_scalar("SELECT availability FROM assets WHERE id = ?1")
        .bind(&frame)
        .fetch_one(&mut raw)
        .await
        .unwrap();
    for state in ["trashed", availability.as_str()] {
        sqlx::query("UPDATE assets SET availability = ?2 WHERE id = ?1")
            .bind(&frame)
            .bind(state)
            .execute(&mut raw)
            .await
            .unwrap();
    }
    stale(catalog.undo(&undo).await);

    // A mark on a copy outside the session that shares a frame's digest moves
    // the session's review version (no fixture hashes frames, so the digest is
    // set here and the counter read directly).
    sqlx::query(
        "UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', 'r5') \
         WHERE id = ?1",
    )
    .bind(&frame)
    .execute(&mut raw)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO assets (id, location_id, path_key, fingerprint, size_bytes, modified_ns, \
         format, availability, observed, effective, observation_revision, decision_revision, \
         quality, quality_basis, verification_pending, last_observed_at, last_verified_at, \
         last_operation_id, session_id) \
         SELECT 'copy-r5', location_id, CAST(path_key || x'00' AS BLOB), fingerprint, \
         size_bytes, modified_ns, format, availability, observed, effective, \
         observation_revision, decision_revision, quality, quality_basis, verification_pending, \
         last_observed_at, last_verified_at, last_operation_id, NULL FROM assets WHERE id = ?1",
    )
    .bind(&frame)
    .execute(&mut raw)
    .await
    .unwrap();
    let read =
        "SELECT version FROM entity_versions WHERE kind = 'session-review' AND entity_id = ?1";
    let before: i64 =
        sqlx::query_scalar(read).bind(session.id.to_string()).fetch_one(&mut raw).await.unwrap();
    sqlx::query("UPDATE assets SET quality = 'unusable' WHERE id = 'copy-r5'")
        .execute(&mut raw)
        .await
        .unwrap();
    let after: i64 =
        sqlx::query_scalar(read).bind(session.id.to_string()).fetch_one(&mut raw).await.unwrap();
    assert_eq!(after, before + 1, "the copy's mark moved it");
}

#[tokio::test]
async fn undo_of_reopen_puts_back_the_record_and_never_replaces_a_later_one() {
    let world = world().await;
    let catalog = &world.catalog;
    let session = world.session().await;
    let detail = catalog.session(session.id).await.unwrap();
    let assets: Vec<ExpectedAsset> = detail.assets.iter().map(expected).collect();
    catalog.set_quality(&assets, Quality::Usable, DiskProbe).await.unwrap();
    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();
    let readiness =
        || async { catalog.session_admission(session.id).await.unwrap().intake.readiness() };

    // Clean Undo: the record comes back with the completion time it had.
    let undo = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    let Preimage::SessionReview { finished_at, .. } = &undo.preimage else { panic!() };
    let finished_at = finished_at.clone().unwrap();
    assert_eq!(readiness().await, SessionReadiness::NeedsReview);
    catalog.undo(&undo).await.unwrap();
    assert_eq!(readiness().await, SessionReadiness::Ready);
    let again = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    let Preimage::SessionReview { finished_at: kept, .. } = &again.preimage else { panic!() };
    assert_eq!(kept.as_deref(), Some(finished_at.as_str()));

    // Double Undo: the first moved the version, so the same Undo is refused.
    catalog.undo(&again).await.unwrap();
    let twice = catalog.undo(&again).await.unwrap_err();
    assert!(matches!(twice, platevault_model::LibraryError::Conflict { .. }), "{twice:?}");

    // Stale: a Finish since moved the version; the newer record stays.
    let stale = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();
    let later = catalog.undo(&stale).await.unwrap_err();
    assert!(matches!(later, platevault_model::LibraryError::Conflict { .. }), "{later:?}");
    let newer = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    let Preimage::SessionReview { finished_at: newer, .. } = &newer.preimage else { panic!() };
    assert_ne!(newer.as_deref(), Some(finished_at.as_str()), "the later Finish's record stayed");

    // Stale: a frame was marked since the Reopen; the review stays open over the new mark.
    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();
    let marked = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    let detail = catalog.session(session.id).await.unwrap();
    let first: Vec<ExpectedAsset> = detail.assets.iter().take(1).map(expected).collect();
    catalog.set_quality(&first, Quality::Unusable, DiskProbe).await.unwrap();
    let over = catalog.undo(&marked).await.unwrap_err();
    assert!(matches!(over, platevault_model::LibraryError::Conflict { .. }), "{over:?}");
    assert_eq!(readiness().await, SessionReadiness::NeedsReview);

    // r4 finding 3: a mark changed and changed back since the Reopen is still a change.
    let detail = catalog.session(session.id).await.unwrap();
    let first: Vec<ExpectedAsset> = detail.assets.iter().take(1).map(expected).collect();
    catalog.set_quality(&first, Quality::Usable, DiskProbe).await.unwrap();
    catalog.finish_session_review(session.id, session.grouping_revision).await.unwrap();
    let reverted = catalog
        .reopen_session_review(session.id, session.grouping_revision)
        .await
        .unwrap()
        .unwrap();
    let detail = catalog.session(session.id).await.unwrap();
    let first: Vec<ExpectedAsset> = detail.assets.iter().take(1).map(expected).collect();
    catalog.set_quality(&first, Quality::Unusable, DiskProbe).await.unwrap();
    let detail = catalog.session(session.id).await.unwrap();
    let first: Vec<ExpectedAsset> = detail.assets.iter().take(1).map(expected).collect();
    catalog.set_quality(&first, Quality::Usable, DiskProbe).await.unwrap();
    let back = catalog.undo(&reverted).await.unwrap_err();
    assert!(matches!(back, platevault_model::LibraryError::Conflict { .. }), "{back:?}");
    assert_eq!(readiness().await, SessionReadiness::NeedsReview);
}
