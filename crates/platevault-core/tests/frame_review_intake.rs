// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session-intake Finish/reopen Review entry points (spec 064 LIB-FR-17/20/23/24,
//! 067 PIX-FR-18; D-W78, D-W97, D-W100). Marks update library quality only.

use std::sync::Arc;

use persistence_library::SessionQuery;
use platevault_core::frame_review::{FrameReview, SessionReviewList};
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
    temp: tempfile::TempDir,
    library: Arc<Library>,
    session: Uuid,
    project: Uuid,
    location: Uuid,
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
        Self::build("NGC 7000", &[("Ha_001.fits", None)], true).await
    }

    /// Lights named `files`, each with OBJECT `object` and the GAIN given
    /// beside it (GAIN splits sessions); the first session's Target is
    /// NGC 7000 when `assign`.
    async fn build(object: &str, files: &[(&str, Option<&str>)], assign: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Captures");
        std::fs::create_dir_all(&root).unwrap();
        let object = format!("'{object}'");
        for (index, (file, gain)) in files.iter().enumerate() {
            let date = format!("'2026-09-12T22:0{index}:00'");
            let mut cards = vec![
                ("IMAGETYP", "'LIGHT'"),
                ("INSTRUME", "'ASI2600MM'"),
                ("TELESCOP", "'RedCat'"),
                ("OBJECT", object.as_str()),
                ("FILTER", "'Ha'"),
                ("EXPTIME", "300"),
                ("FOCALLEN", "206.264806247"),
                ("XPIXSZ", "2"),
                ("DATE-OBS", date.as_str()),
            ];
            if let Some(gain) = gain {
                cards.push(("GAIN", *gain));
            }
            support::fits(&root.join(file), &cards).unwrap();
        }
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
        if assign {
            catalog.associate_target(&[expected_session(&session)], target).await.unwrap();
        }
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
        Self { temp, library, session: session.id, project: project.id, location: location.id }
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
    world.review().reopen_review(world.session, session.grouping_revision).await.unwrap();
    let after = world.catalog().project(world.project).await.unwrap();
    assert_eq!(after.revision, before.revision, "reopen only deletes session_reviews");
    assert_eq!(
        world.catalog().session_admission(world.session).await.unwrap().intake.readiness(),
        SessionReadiness::NeedsReview
    );
    assert!(matches!(
        world.review().reopen_review(world.session, session.grouping_revision).await,
        Err(LibraryError::InvalidInput(_))
    ));
}

/// A focal length of 206.264806 mm makes the scale equal the pixel size in um, in arcsec per pixel.
#[tokio::test]
async fn review_frame_carries_its_pixel_scale() {
    let world = World::new().await;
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
    let scale = list.frames[0].pixel_scale_arcsec.expect("focal length, pixel size and size known");
    assert!((scale - 2.0).abs() < 1e-6, "{scale}");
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

/// Every session's Review names under `template`, by path, checked against
/// `display_names` for the same frames.
async fn names(world: &World, template: &str) -> Vec<DisplayName> {
    let mut frames = Vec::new();
    for listed in world.catalog().list_sessions(&SessionQuery::default()).await.unwrap() {
        let list = world
            .review()
            .session_review_list(
                listed.session.id,
                ReviewFilter::All,
                &ReviewSort::default(),
                &NameTemplate::Tokens { template: template.into() },
            )
            .await
            .unwrap();
        frames.extend(list.frames);
    }
    frames.sort_by_key(|frame| frame.display.path.display());
    let ids: Vec<Uuid> = frames.iter().map(|frame| frame.asset.id).collect();
    let by_id = world
        .review()
        .display_names(&ids, &NameTemplate::Tokens { template: template.into() })
        .await
        .unwrap();
    let listed: Vec<DisplayName> = frames.into_iter().map(|frame| frame.display).collect();
    assert_eq!(listed, by_id, "the list and display_names name frames alike");
    listed
}

/// `{target}` in a Review name is the session's Target, as Import and
/// Archive name it, never the frame's OBJECT (D-W129).
#[tokio::test]
async fn token_review_target_is_the_session_target_not_object() {
    let world = World::build("header hint", &[("Ha_001.fits", None)], true).await;
    let named = names(&world, "{target}/{frame_type}").await;
    assert_eq!(named[0].name, "NGC 7000/light");
    assert_eq!(named[0].omitted, Vec::<String>::new());
}

/// A session with no Target leaves `{target}` out even when OBJECT is set.
#[tokio::test]
async fn token_review_without_a_session_target_leaves_target_out() {
    let world = World::build("header hint", &[("Ha_001.fits", None)], false).await;
    let named = names(&world, "{target}/{frame_type}").await;
    assert_eq!(named[0].name, "light");
    assert_eq!(named[0].omitted, vec!["target".to_owned()]);
    assert!(!named[0].unnamed);
}

/// A frame the template names nothing for stays listed under its file name,
/// marked unnamed, beside a frame that is named.
#[tokio::test]
async fn a_frame_with_no_name_stays_listed_beside_a_named_one() {
    let world =
        World::build("NGC 7000", &[("Ha_001.fits", Some("100")), ("Ha_002.fits", None)], true)
            .await;
    let named = names(&world, "{gain}").await;
    assert_eq!(named.len(), 2, "{named:?}");
    assert_eq!((named[0].name.as_str(), named[0].unnamed), ("100", false));
    assert_eq!(named[0].omitted, Vec::<String>::new());
    assert_eq!((named[1].name.as_str(), named[1].unnamed), ("Ha_002.fits", true));
    assert_eq!(named[1].omitted, vec!["gain".to_owned()]);
}

/// Space separators a missing token leaves on a folder's edges drop with it:
/// a named and an unnamed frame stay listed together (STO-IMP-FR-07).
#[tokio::test]
async fn space_separated_missing_tokens_name_or_unname_without_aborting_the_list() {
    let world =
        World::build("NGC 7000", &[("Ha_001.fits", Some("100")), ("Ha_002.fits", None)], true)
            .await;
    let named = names(&world, "{target}/ {gain} /light").await;
    assert_eq!(named.len(), 2, "{named:?}");
    assert_eq!((named[0].name.as_str(), named[0].unnamed), ("NGC 7000/100/light", false));
    // GAIN splits the sessions, and only the first has a Target.
    assert_eq!((named[1].name.as_str(), named[1].unnamed), ("light", false));
    assert_eq!(named[1].omitted, vec!["target".to_owned(), "gain".to_owned()]);

    let named = names(&world, "{binning}   {gain}").await;
    assert_eq!(named.len(), 2, "{named:?}");
    assert_eq!((named[0].name.as_str(), named[0].unnamed), ("100", false));
    assert_eq!((named[1].name.as_str(), named[1].unnamed), ("Ha_002.fits", true));
    assert_eq!(named[1].omitted, vec!["binning".to_owned(), "gain".to_owned()]);
}

/// An unsafe template is still refused for the whole list, not hidden as an
/// unnamed row.
#[tokio::test]
async fn an_invalid_review_template_is_still_an_error() {
    let world = World::new().await;
    let refused = world
        .review()
        .session_review_list(
            world.session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::Tokens { template: "../{gain}".into() },
        )
        .await
        .unwrap_err();
    // The refusal names the template field it came from, not a bare input error.
    assert!(
        matches!(&refused, LibraryError::InvalidField { field, .. } if field.to_string().starts_with("template")),
        "{refused:?}"
    );
}

async fn session_list(world: &World, filter: ReviewFilter) -> SessionReviewList {
    world
        .review()
        .session_review_list(world.session, filter, &ReviewSort::default(), &NameTemplate::FileName)
        .await
        .unwrap()
}

/// LIB-FR-09, LIB-AC-14: a reviewed frame whose bytes change in place (size
/// and mtime kept) is the only one the `ChangedContent` filter admits, with its
/// historical decision kept, and it leaves the Picked and Unreviewed buckets:
/// beside a Usable control and a never-reviewed control, each filter lists only
/// its own frame and each count matches. The reviewed bytes returning empty
/// the filter.
#[tokio::test]
async fn the_changed_content_filter_selects_only_drifted_frames() {
    let world = World::build(
        "NGC 7000",
        &[("Ha_001.fits", None), ("Ha_002.fits", None), ("Ha_003.fits", None)],
        true,
    )
    .await;
    let all = session_list(&world, ReviewFilter::All).await;
    assert_eq!(all.frames.len(), 3, "{all:?}");
    for frame in all.frames.iter().filter(|frame| frame.display.name != "Ha_003.fits") {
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
                    quality: Quality::Usable,
                },
            )
            .await
            .unwrap();
    }
    let before = session_list(&world, ReviewFilter::ChangedContent).await;
    assert!(before.frames.is_empty(), "{before:?}");
    assert_eq!(before.counts.changed_content, 0);

    let light = world.temp.path().join("Captures").join("Ha_001.fits");
    let reviewed = std::fs::read(&light).unwrap();
    let mut replaced = reviewed.clone();
    *replaced.last_mut().unwrap() ^= 0xff;
    rewrite_same_stat(&light, &replaced);
    assert_eq!(scan_to_end(&world.library, world.location).await.state, ScanState::Completed);

    let changed = session_list(&world, ReviewFilter::ChangedContent).await;
    assert_eq!(changed.filter, ReviewFilter::ChangedContent);
    assert_eq!(changed.frames.len(), 1, "{changed:?}");
    let drifted = &changed.frames[0];
    assert_eq!(drifted.display.name, "Ha_001.fits");
    assert_eq!(drifted.quality, ApplicableQuality::ChangedContent { previous: Quality::Usable });
    assert_eq!(drifted.label, QualityLabel::Unreviewed);
    let counts = changed.counts;
    assert_eq!(
        (counts.all, counts.picked, counts.rejected, counts.unreviewed, counts.changed_content),
        (3, 1, 0, 1, 1),
        "{counts:?}"
    );
    for (filter, only, count) in [
        (ReviewFilter::ChangedContent, Some("Ha_001.fits"), counts.changed_content),
        (ReviewFilter::Picked, Some("Ha_002.fits"), counts.picked),
        (ReviewFilter::Unreviewed, Some("Ha_003.fits"), counts.unreviewed),
        (ReviewFilter::Rejected, None, counts.rejected),
    ] {
        let list = session_list(&world, filter).await;
        let names: Vec<_> = list.frames.iter().map(|frame| frame.display.name.as_str()).collect();
        assert_eq!(names, only.into_iter().collect::<Vec<_>>(), "{filter:?}");
        assert_eq!(list.frames.len() as u64, count, "{filter:?}");
        assert_eq!(list.counts, counts, "{filter:?}");
    }

    rewrite_same_stat(&light, &reviewed);
    assert_eq!(scan_to_end(&world.library, world.location).await.state, ScanState::Completed);
    let restored = session_list(&world, ReviewFilter::ChangedContent).await;
    assert!(restored.frames.is_empty(), "{restored:?}");
    assert_eq!(restored.counts.changed_content, 0);
    assert_eq!((restored.counts.picked, restored.counts.unreviewed), (2, 1));
}

fn rewrite_same_stat(path: &std::path::Path, bytes: &[u8]) {
    assert_eq!(std::fs::metadata(path).unwrap().len(), bytes.len() as u64);
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, bytes).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
}
