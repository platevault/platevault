// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project progress warnings (spec 065 PRJ-FR-11, PRJ-AC-07; spec 068
//! CAL-FR-12; D-W29): exposure-mismatch warnings per held session, subject,
//! rig and channel, read from calibration-matching evidence over generated FITS
//! frames indexed through Library scans. A warning is never a goal and assigns nothing.

#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use persistence_library::SessionQuery;
use platevault_core::calibration;
use platevault_core::library::Library;
use platevault_core::*;
use uuid::Uuid;

/// One frame's header: every calibration criterion recorded.
fn cards<'a>(
    image_type: &'a str,
    camera: &'a str,
    filter: Option<&'a str>,
    exposure: &'a str,
    minute: usize,
) -> Vec<(&'static str, String)> {
    let mut cards = vec![
        ("IMAGETYP", format!("'{image_type}'")),
        ("INSTRUME", format!("'{camera}'")),
        ("TELESCOP", "'RedCat 51'".into()),
        ("EXPTIME", exposure.into()),
        ("GAIN", "100".into()),
        ("OFFSET", "50".into()),
        ("XBINNING", "1".into()),
        ("YBINNING", "1".into()),
        ("SET-TEMP", "-10".into()),
        ("DATE-OBS", format!("'2026-09-12T22:{minute:02}:00'")),
    ];
    if let Some(filter) = filter {
        cards.push(("FILTER", format!("'{filter}'")));
    }
    cards
}

fn write(root: &Path, name: &str, cards: &[(&'static str, String)]) {
    let keywords: Vec<(&str, &str)> =
        cards.iter().map(|(key, value)| (*key, value.as_str())).collect();
    support::fits(&root.join(name), &keywords).unwrap();
}

async fn scan_to_end(library: &Arc<Library>, location: Uuid) {
    let watch = scan_support::ScanWatch::new(library);
    let started = library.start_scan(location, None).await.unwrap();
    let operation = watch.terminal(started.id, Duration::from_secs(60)).await;
    assert_eq!(operation.state, ScanState::Completed);
}

fn rig(name: &str, camera: &str) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: Some(camera.into()),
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

fn ngc7000() -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: "NGC 7000".into(),
        aliases: vec![TargetAlias {
            text: "NGC 7000".into(),
            normalized: "ngc 7000".into(),
            kind: "designation".into(),
            provenance: Provenance::User,
        }],
        common_name: None,
        object_type: "nebula".into(),
        coordinates: Some(SkyCoordinates { ra_deg: 314.75, dec_deg: 44.33, frame: "ICRS".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

/// A Library with held Ha lights at 300 s and OIII lights at 120 s on NGC
/// 7000 and one rig, and only 120 s darks: Ha mismatches, OIII does not.
struct HaWorld {
    _temp: tempfile::TempDir,
    library: Arc<Library>,
    project: Project,
    target: Uuid,
    rig: Uuid,
    sessions: Vec<Uuid>,
}

async fn ha_world() -> HaWorld {
    let temp = tempfile::tempdir().unwrap();
    let captures = temp.path().join("Captures");
    let calibration = temp.path().join("Calibration");
    std::fs::create_dir_all(&captures).unwrap();
    std::fs::create_dir_all(&calibration).unwrap();
    for minute in 0..2 {
        write(
            &captures,
            &format!("Ha_{minute:03}.fits"),
            &cards("LIGHT", "ASI2600MM", Some("Ha"), "300", minute),
        );
        write(
            &captures,
            &format!("OIII_{minute:03}.fits"),
            &cards("LIGHT", "ASI2600MM", Some("OIII"), "120", 10 + minute),
        );
        write(
            &calibration,
            &format!("Dark_120_{minute:03}.fits"),
            &cards("DARK", "ASI2600MM", None, "120", 30 + minute),
        );
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    for (root, name, role) in [
        (&captures, "Captures", LocationRole::Captures),
        (&calibration, "Calibration", LocationRole::Calibration),
    ] {
        let location = library
            .register_location(NativePath::from_path(root), name.into(), role)
            .await
            .unwrap();
        scan_to_end(&library, location.id).await;
    }
    let catalog = library.catalog();
    let target = catalog.save_target(&ngc7000(), None).await.unwrap();
    let rig = catalog.save_equipment(&rig("RedCat 51", "ASI2600MM"), None).await.unwrap();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2, "one light session per filter: {sessions:#?}");
    for summary in &sessions {
        let id = summary.session.id;
        let expected = |session: &Session| ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.associate_target(&[expected(&summary.session)], target.candidate.id).await.unwrap();
        let session = catalog.session(id).await.unwrap().summary.session;
        catalog.confirm_equipment(&[expected(&session)], rig.id).await.unwrap();
    }
    let input = ProjectInput {
        name: "NGC 7000 HOO".into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
        rig_ids: vec![rig.id],
        goals: vec![GoalInput {
            target_id: target.candidate.id,
            group_id: None,
            goal: GoalSpec::Integration {
                channel: Some("Ha".into()),
                goal_seconds: 36_000,
                quality_bars: Vec::new(),
            },
        }],
    };
    let project = catalog.create_project(&input).await.unwrap();
    for summary in &sessions {
        membership_support::hold(&library, project.id, summary.session.id).await;
    }
    HaWorld {
        _temp: temp,
        library,
        project,
        target: target.candidate.id,
        rig: rig.id,
        sessions: sessions.iter().map(|summary| summary.session.id).collect(),
    }
}

/// The Ha warning on `subject_id`, joined on `target_id`, on `rig_id`.
fn ha_warning(target_id: Uuid, subject_id: Option<Uuid>, rig_id: Uuid) -> ProjectWarning {
    ProjectWarning::ExposureMismatch {
        target_id,
        subject_id,
        rig_id,
        channel: Some("Ha".into()),
        light_exposures: vec!["300".into()],
        dark_exposures: vec!["120".into()],
    }
}

/// How many held lights the dark basis reads for `project`.
async fn basis_lights(library: &Library, project: Uuid) -> usize {
    let basis = library.catalog().project_dark_basis(project, &calibration::Rules).await.unwrap();
    basis.lights.len()
}

/// PRJ-FR-11, CAL-FR-12: held Ha lights at 300 s find only 120 s darks that
/// match on every other criterion, so Ha warns on the rig; OIII at 120 s has a
/// matching dark. The warning is not a goal and assigns nothing.
#[tokio::test]
async fn exposure_mismatch_warns_per_subject_and_channel() {
    let HaWorld { _temp, library, project, target, rig, .. } = ha_world().await;
    let progress = library.project_progress(project.id).await.unwrap();

    assert_eq!(progress.project_id, project.id);
    assert_eq!(progress.revision, library.catalog().project(project.id).await.unwrap().revision);
    assert_eq!(progress.warnings, [ha_warning(target, Some(project.subjects[0].id), rig)]);
    let [ha] = progress.goals.as_slice() else { panic!("{:#?}", progress.goals) };
    assert_eq!((ha.captured.frames, ha.in_project.frames), (2, 2));

    let held_progress = library.project_progress(project.id).await.unwrap();
    assert_eq!(held_progress.warnings, progress.warnings, "warning uses held sessions");
}

/// PRJ-FR-02, PRJ-FR-11: removing the subject keeps its held lights in the
/// warning, on the Target they joined on with no subject; the warning clears
/// only when the sessions leave.
#[tokio::test]
async fn exposure_mismatch_survives_subject_removal() {
    let HaWorld { _temp, library, project, target, rig, sessions, .. } = ha_world().await;
    let catalog = library.catalog();
    let revision = catalog.project(project.id).await.unwrap().revision;
    catalog.set_project_subjects(project.id, revision, &[]).await.unwrap();

    assert_eq!(basis_lights(&library, project.id).await, 2, "both held lights read");
    let progress = library.project_progress(project.id).await.unwrap();
    assert_eq!(progress.warnings, [ha_warning(target, None, rig)]);

    let revision = catalog.project_desired(project.id).await.unwrap().revision;
    catalog.remove_project_sessions(project.id, revision, &sessions).await.unwrap();
    assert_eq!(basis_lights(&library, project.id).await, 0);
    assert_eq!(library.project_progress(project.id).await.unwrap().warnings, []);
}

/// PRJ-FR-02, PRJ-AC-49: re-pointing the subject to another Target keeps the
/// held lights on the Target they joined on; the new subject gets none.
#[tokio::test]
async fn exposure_mismatch_survives_re_pointing() {
    let HaWorld { _temp, library, project, target, rig, .. } = ha_world().await;
    let catalog = library.catalog();
    let mut other = ngc7000();
    other.designation = "IC 5070".into();
    other.aliases[0].text = "IC 5070".into();
    other.aliases[0].normalized = "ic 5070".into();
    let other = catalog.save_target(&other, None).await.unwrap();
    let revision = catalog.project(project.id).await.unwrap().revision;
    let subjects = [SubjectInput { target_id: other.candidate.id, name: None }];
    let repointed = catalog.set_project_subjects(project.id, revision, &subjects).await.unwrap();
    assert_eq!(repointed.subjects.len(), 1);

    assert_eq!(basis_lights(&library, project.id).await, 2, "both held lights read");
    let progress = library.project_progress(project.id).await.unwrap();
    assert_eq!(progress.warnings, [ha_warning(target, None, rig)]);
}

/// PRJ-FR-02: removing the rig keeps its group's held lights in the warning,
/// on that rig.
#[tokio::test]
async fn exposure_mismatch_survives_rig_removal() {
    let HaWorld { _temp, library, project, target, rig, .. } = ha_world().await;
    let catalog = library.catalog();
    let revision = catalog.project(project.id).await.unwrap().revision;
    catalog.set_project_rigs(project.id, revision, &[]).await.unwrap();

    assert_eq!(basis_lights(&library, project.id).await, 2, "both held lights read");
    let progress = library.project_progress(project.id).await.unwrap();
    assert_eq!(progress.warnings, [ha_warning(target, Some(project.subjects[0].id), rig)]);
}

/// PRJ-FR-11: each Project rig's candidate lights are matched as that rig's
/// run would be. Both rigs shoot Ha at 300 s; the `RedCat` camera has 300 s
/// darks, the Esprit camera only 120 s ones, so only the Esprit warns.
#[tokio::test]
async fn exposure_mismatch_names_the_mismatching_rig_only() {
    let temp = tempfile::tempdir().unwrap();
    let captures = temp.path().join("Captures");
    let calibration = temp.path().join("Calibration");
    std::fs::create_dir_all(&captures).unwrap();
    std::fs::create_dir_all(&calibration).unwrap();
    for minute in 0..2 {
        for (camera, dark, offset) in [("ASI2600MM", "300", 0), ("ASI533MC", "120", 10)] {
            write(
                &captures,
                &format!("Ha_{camera}_{minute:03}.fits"),
                &cards("LIGHT", camera, Some("Ha"), "300", offset + minute),
            );
            write(
                &calibration,
                &format!("Dark_{camera}_{dark}_{minute:03}.fits"),
                &cards("DARK", camera, None, dark, 30 + offset + minute),
            );
        }
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    let mut esprit_frames = Vec::new();
    for (root, name, role) in [
        (&captures, "Captures", LocationRole::Captures),
        (&calibration, "Calibration", LocationRole::Calibration),
    ] {
        let location = library
            .register_location(NativePath::from_path(root), name.into(), role)
            .await
            .unwrap();
        scan_to_end(&library, location.id).await;
        let assets = library.catalog().location_assets(location.id).await.unwrap();
        esprit_frames.extend(
            assets
                .into_iter()
                .filter(|asset| asset.relative_path.display().contains("ASI533MC"))
                .map(|asset| asset.id),
        );
    }
    let catalog = library.catalog();
    let target = catalog.save_target(&ngc7000(), None).await.unwrap();
    let redcat = catalog.save_equipment(&rig("RedCat 51", "ASI2600MM"), None).await.unwrap();
    let esprit = catalog.save_equipment(&rig("Esprit 100", "ASI533MC"), None).await.unwrap();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 2, "one light session per camera: {sessions:#?}");
    for summary in &sessions {
        let id = summary.session.id;
        let expected = |session: &Session| ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.associate_target(&[expected(&summary.session)], target.candidate.id).await.unwrap();
        let session = catalog.session(id).await.unwrap().summary.session;
        let on_esprit = session.asset_ids.iter().any(|asset| esprit_frames.contains(asset));
        let rig = if on_esprit { esprit.id } else { redcat.id };
        catalog.confirm_equipment(&[expected(&session)], rig).await.unwrap();
    }
    let project = catalog
        .create_project(&ProjectInput {
            name: "NGC 7000 Ha".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
            rig_ids: vec![redcat.id, esprit.id],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    for summary in &sessions {
        membership_support::hold(&library, project.id, summary.session.id).await;
    }

    let progress = library.project_progress(project.id).await.unwrap();
    assert_eq!(
        progress.warnings,
        [ha_warning(target.candidate.id, Some(project.subjects[0].id), esprit.id)]
    );
}
