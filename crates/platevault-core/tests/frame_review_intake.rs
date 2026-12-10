// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session-intake Finish/reopen Review entry points (spec 064 LIB-FR-17/20/23/24,
//! 067 PIX-FR-18; D-W78, D-W97, D-W100). Marks update library quality only.

use std::sync::Arc;

use persistence_library::SessionQuery;
use platevault_core::frame_review::FrameReview;
use platevault_core::library::Library;
use platevault_core::*;
use scan_support::scan_to_end;
use uuid::Uuid;

#[path = "support/scan.rs"]
mod scan_support;
mod support;

fn rig() -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: "RedCat".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

fn target() -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: "NGC 7000".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: "nebula".into(),
        coordinates: None,
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

struct World {
    _temp: tempfile::TempDir,
    library: Arc<Library>,
    session: Uuid,
    project: Uuid,
}
fn expected_session(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

impl World {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Captures");
        std::fs::create_dir_all(&root).unwrap();
        support::fits(
            &root.join("Ha_001.fits"),
            &[
                ("IMAGETYP", "'LIGHT'"),
                ("INSTRUME", "'ASI2600MM'"),
                ("TELESCOP", "'RedCat'"),
                ("OBJECT", "'NGC 7000'"),
                ("FILTER", "'Ha'"),
                ("EXPTIME", "300"),
                ("DATE-OBS", "'2026-09-12T22:00:00'"),
            ],
        )
        .unwrap();
        let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
        let location = library
            .register_location(
                NativePath::from_path(&root),
                "Captures".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        let scanned = scan_to_end(&library, location.id).await;
        assert_eq!(scanned.state, ScanState::Completed, "{scanned:?}");
        let catalog = library.catalog();
        let session =
            catalog.list_sessions(&SessionQuery::default()).await.unwrap().remove(0).session;
        let target = catalog.save_target(&target(), None).await.unwrap().candidate.id;
        catalog.associate_target(&[expected_session(&session)], target).await.unwrap();
        let session = catalog.session(session.id).await.unwrap().summary.session;
        let rig = catalog.save_equipment(&rig(), None).await.unwrap();
        catalog.confirm_equipment(&[expected_session(&session)], rig.id).await.unwrap();
        let project = catalog
            .create_project(&ProjectInput {
                name: "Session review intake".into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: target, name: None }],
                rig_ids: vec![rig.id],
                goals: Vec::new(),
            })
            .await
            .unwrap();
        Self { _temp: temp, library, session: session.id, project: project.id }
    }

    fn catalog(&self) -> &persistence_library::Catalog {
        self.library.catalog()
    }
    fn review(&self) -> &FrameReview {
        self.library.frame_review()
    }
}

#[tokio::test]
async fn session_intake_marks_update_library_quality_and_finish_reopens() {
    let world = World::new().await;
    let session = world.catalog().session(world.session).await.unwrap().summary.session;
    let refused =
        world.review().finish_review(world.session, session.grouping_revision).await.unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused:?}");
    assert_eq!(
        world.catalog().session_admission(world.session).await.unwrap().intake.readiness(),
        SessionReadiness::NeedsReview
    );

    let list = world
        .review()
        .session_review_list(
            world.session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::FileName,
        )
        .await
        .unwrap();
    let listed = &list.frames[0];
    let marked = world
        .review()
        .session_review_mark(
            world.session,
            &ReviewMark {
                asset: ExpectedAsset {
                    asset_id: listed.asset.id,
                    decision_revision: listed.asset.decision_revision,
                    fingerprint: listed.asset.fingerprint.clone(),
                },
                quality: Quality::Usable,
            },
        )
        .await
        .unwrap();
    assert_eq!(marked.asset.id, listed.asset.id);
    assert_eq!(marked.asset.quality, Quality::Usable);
    assert_eq!(
        world.review().session_intake(world.session).await.unwrap().intake.unreviewed_frames,
        0
    );
    assert_eq!(
        world.review().session_intake(world.session).await.unwrap().intake.readiness(),
        SessionReadiness::NeedsReview
    );

    world.review().finish_review(world.session, session.grouping_revision).await.unwrap();
    assert_eq!(
        world.catalog().session_admission(world.session).await.unwrap().intake.readiness(),
        SessionReadiness::Ready
    );
    let before = world.catalog().project(world.project).await.unwrap();
    world.review().reopen_review(world.session).await.unwrap();
    let after = world.catalog().project(world.project).await.unwrap();
    assert_eq!(after.revision, before.revision, "reopen only deletes session_reviews");
    assert_eq!(
        world.catalog().session_admission(world.session).await.unwrap().intake.readiness(),
        SessionReadiness::NeedsReview
    );
    assert!(matches!(
        world.review().reopen_review(world.session).await,
        Err(LibraryError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn session_review_finish_reopens_without_project_state() {
    let world = World::new().await;
    let session = world.catalog().session(world.session).await.unwrap().summary.session;
    let list = world
        .review()
        .session_review_list(
            world.session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::FileName,
        )
        .await
        .unwrap();
    let frame = &list.frames[0];
    let frame_id = frame.asset.id;
    let before = world.catalog().project(world.project).await.unwrap();
    world
        .review()
        .session_review_mark(
            world.session,
            &ReviewMark {
                asset: ExpectedAsset {
                    asset_id: frame.asset.id,
                    decision_revision: frame.asset.decision_revision,
                    fingerprint: frame.asset.fingerprint.clone(),
                },
                quality: Quality::Unusable,
            },
        )
        .await
        .unwrap();
    assert_eq!(world.catalog().asset(frame_id).await.unwrap().quality, Quality::Unusable);
    assert_eq!(world.catalog().project(world.project).await.unwrap().revision, before.revision);
    world.review().finish_review(world.session, session.grouping_revision).await.unwrap();
    assert_eq!(
        world.review().session_intake(world.session).await.unwrap().intake.readiness(),
        SessionReadiness::Ready
    );
}

/// A token-based Review name resolves through the same naming resolver as the
/// Settings preview and the Import/Archive destination: a missing value drops
/// with its separator, never a fallback (STO-IMP-FR-07, ruling 2026-12-10).
#[tokio::test]
async fn token_review_name_matches_preview_and_destination() {
    let world = World::new().await;
    let template = "{filter}/{gain}_{frame_type}";
    let list = world
        .review()
        .session_review_list(
            world.session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::Tokens { template: template.into() },
        )
        .await
        .unwrap();
    let display = &list.frames[0].display;
    assert_eq!(display.name, "Ha/light");
    assert!(display.fallbacks.is_empty(), "{:?}", display.fallbacks);

    let sample = NamingMetadata {
        filter: Some("Ha".into()),
        frame_type: Some("light".into()),
        ..NamingMetadata::default()
    };
    let preview =
        Library::preview_naming(NamingFrameType::Light, template, Some(sample.clone())).unwrap();
    world.library.save_naming_template(NamingFrameType::Light, template).await.unwrap();
    let destination = world.library.resolve_naming(NamingFrameType::Light, &sample).await.unwrap();
    assert_eq!(preview.relative_path, display.name);
    assert_eq!(destination.relative_path, display.name);
}
