// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Add sessions… picker read (spec 066 VSEL-FR-03, VSEL-FR-04,
//! VSEL-AC-01, VSEL-AC-02, VSEL-AC-08, VSEL-AC-18):
//! - the Project's suggestions come before a session of another rig;
//! - a session without pointing sorts after, with no separation (never 0);
//! - a session with no confirmed Target is not offered;
//! - a held session is not offered again.

#[path = "support/apply.rs"]
mod apply_support;

use apply_support::{catalogued, HA, HA_GAIN_0, OIII};
use platevault_core::projects::SessionToAdd;
use platevault_core::*;
use uuid::Uuid;

fn row(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

fn esprit() -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        camera: Some("ASI533MC".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(3008),
        sensor_height_px: Some(3008),
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

#[tokio::test]
async fn suggestions_come_first_and_a_session_without_pointing_has_no_distance() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let catalog = world.catalog();
    let esprit = catalog.save_equipment(&esprit(), None).await.unwrap();
    // The Esprit session: another rig, no pointing.
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    catalog.confirm_equipment(&[row(&oiii)], esprit.id).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    let oiii = world.admissible(OIII[0]).await;
    let gain = world.admissible(HA_GAIN_0).await;
    // No confirmed Target.
    world
        .sql(
            "DELETE FROM associations WHERE session_id = ?1 AND kind = 'target'",
            &[&gain.id.to_string()],
        )
        .await;
    let framing = SessionFraming {
        ordinal: 1,
        anchor_asset_id: Uuid::new_v4(),
        ra_deg: 314.8,
        dec_deg: 44.33,
        rotator_deg: Some(10.0),
        sky_angle_deg: None,
        field: Some(FieldOfView { width_deg: 3.0, height_deg: 2.0 }),
        label: None,
        split_limits: SplitLimits::default(),
    };
    world
        .sql(
            "UPDATE sessions SET framing = ?2 WHERE id = ?1",
            &[&ha.id.to_string(), &serde_json::to_string(&framing).unwrap()],
        )
        .await;

    let picker = world.library.project_session_picker(world.project).await.unwrap();

    let listed: Vec<Uuid> = picker.rows.iter().map(|row| row.session_id).collect();
    assert_eq!(listed, vec![ha.id, oiii.id], "suggestion first, no session without a Target");
    let (suggested, other) = (&picker.rows[0], &picker.rows[1]);
    assert!(suggested.suggested && !suggested.adds_rig && !suggested.adds_target);
    assert_eq!(suggested.rig_id, world.rig);
    assert_eq!(suggested.target_designation, "NGC 7000");
    assert!(suggested.separation_deg.is_some_and(|degrees| degrees > 0.0 && degrees < 0.1));
    assert!(!suggested.joins.framing_unknown);
    assert_eq!(
        suggested.fov,
        Some(PickerFov {
            field: FieldOfView { width_deg: 3.0, height_deg: 2.0 },
            provenance: FovProvenance::Header,
        }),
        "the exposure's own header field is the cropped field, not the full sensor"
    );
    assert_eq!(
        other.fov.map(|fov| fov.provenance),
        Some(FovProvenance::Equipment),
        "without header evidence the rig's sensor and optics give the field"
    );
    assert!(!other.suggested && other.adds_rig && !other.adds_target);
    assert_eq!(other.rig_name, "Esprit 100");
    assert_eq!(other.separation_deg, None, "no pointing is unknown, never 0");
    assert_eq!(other.overlap_percent, None);
    assert!(other.joins.framing_unknown);

    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    let add = [SessionToAdd {
        session_id: ha.id,
        expected: Some(suggested.basis),
        decision_revision: suggested.decision_revision,
        target_id: suggested.target_id,
    }];
    world.library.add_project_sessions(world.project, revision, &add, None).await.unwrap();
    let after = world.library.project_session_picker(world.project).await.unwrap();
    let listed: Vec<Uuid> = after.rows.iter().map(|row| row.session_id).collect();
    assert_eq!(listed, vec![oiii.id], "a held session is not offered again");
}

async fn set_framing(world: &apply_support::World, session: Uuid, ra: f64, sky: Option<f64>) {
    let framing = SessionFraming {
        ordinal: 1,
        anchor_asset_id: Uuid::new_v4(),
        ra_deg: ra,
        dec_deg: 44.33,
        rotator_deg: None,
        sky_angle_deg: sky,
        field: Some(FieldOfView { width_deg: 1.0, height_deg: 1.0 }),
        label: None,
        split_limits: SplitLimits::default(),
    };
    world
        .sql(
            "UPDATE sessions SET framing = ?2 WHERE id = ?1",
            &[&session.to_string(), &serde_json::to_string(&framing).unwrap()],
        )
        .await;
}

#[tokio::test]
async fn a_footprint_sorts_before_pointing_only_before_unknown_with_no_groups() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let footprint = world.admissible(HA[0]).await;
    let pointing = world.admissible(OIII[0]).await;
    let unknown = world.admissible(HA_GAIN_0).await;
    // The footprint lies farther from the subject than the pointing-only session.
    set_framing(&world, footprint.id, 316.0, Some(20.0)).await;
    set_framing(&world, pointing.id, 314.8, None).await;

    let picker = world.library.project_session_picker(world.project).await.unwrap();

    let listed: Vec<Uuid> = picker.rows.iter().map(|row| row.session_id).collect();
    assert_eq!(listed, vec![footprint.id, pointing.id, unknown.id]);
}

#[tokio::test]
async fn a_cropped_frame_reads_its_own_field_not_the_full_sensor() {
    let world = catalogued(ViewMode::Symlinks).await;
    let ha = world.admissible(HA[0]).await;
    set_framing(&world, ha.id, 314.8, None).await;

    let picker = world.library.project_session_picker(world.project).await.unwrap();

    let fov = picker.rows.iter().find(|row| row.session_id == ha.id).unwrap().fov.unwrap();
    assert_eq!(fov.provenance, FovProvenance::Header);
    assert_eq!(fov.field, FieldOfView { width_deg: 1.0, height_deg: 1.0 });
}

#[tokio::test]
async fn pointing_only_precedes_unknown_when_the_subject_has_no_coordinates() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    world.sql("UPDATE targets SET ra_deg = NULL, dec_deg = NULL, frame = NULL", &[]).await;
    let footprint = world.admissible(HA[0]).await;
    let first = world.admissible(OIII[0]).await;
    let second = world.admissible(HA_GAIN_0).await;
    set_framing(&world, footprint.id, 316.0, Some(20.0)).await;
    // Either session can win the date/ID tie-break; pointing must win both ways.
    for (pointing, unknown) in [(&first, &second), (&second, &first)] {
        set_framing(&world, pointing.id, 314.8, None).await;
        world
            .sql("UPDATE sessions SET framing = NULL WHERE id = ?1", &[&unknown.id.to_string()])
            .await;

        let picker = world.library.project_session_picker(world.project).await.unwrap();

        let listed: Vec<Uuid> = picker.rows.iter().map(|row| row.session_id).collect();
        assert_eq!(listed, vec![footprint.id, pointing.id, unknown.id]);
    }
}

#[tokio::test]
async fn an_unconfirmed_session_is_offered_only_when_its_pointing_is_in_one_footprint() {
    let world = catalogued(ViewMode::Symlinks).await;
    world
        .sql(
            "UPDATE targets SET frame = 'icrs', size_major_arcmin = 60.0, \
             size_minor_arcmin = 60.0, size_pa_deg = 0.0",
            &[],
        )
        .await;
    let inside = world.admissible(HA[0]).await;
    let outside = world.admissible(OIII[0]).await;
    let gain = world.admissible(HA_GAIN_0).await;
    world.sql("DELETE FROM associations WHERE kind = 'target'", &[]).await;
    for (session, ra) in [(&inside, "314.75"), (&outside, "330.0")] {
        world
            .sql(
                "UPDATE assets SET effective = json_set(effective, '$.raDeg', CAST(?2 AS REAL), \
                 '$.decDeg', 44.33) WHERE session_id = ?1",
                &[&session.id.to_string(), ra],
            )
            .await;
    }

    let picker = world.library.project_session_picker(world.project).await.unwrap();

    let listed: Vec<Uuid> = picker.rows.iter().map(|row| row.session_id).collect();
    assert_eq!(listed, vec![inside.id], "{} and {} hold no Target", outside.id, gain.id);
}

/// PRJ-FR-31, PLAN-EQ-FR-05 (PR #2440 r2 probe 3): the match share is the
/// coverage placement joined on, measured on the rig's field (the world's
/// `RedCat` 51: about 5.4° × 3.6°), never on the 0.01° field the headers recorded,
/// which would read about 89 %.
#[tokio::test]
async fn the_match_share_is_the_certified_coverage_on_the_rig_field() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let held = world.admissible(HA[0]).await;
    let offered = world.admissible(OIII[0]).await;
    let framing = |dec_deg: f64| SessionFraming {
        ordinal: 1,
        anchor_asset_id: Uuid::new_v4(),
        ra_deg: 314.8,
        dec_deg,
        rotator_deg: Some(10.0),
        sky_angle_deg: Some(0.0),
        field: Some(FieldOfView { width_deg: 0.01, height_deg: 0.01 }),
        label: None,
        split_limits: SplitLimits::default(),
    };
    for (session, dec_deg) in [(&held, 44.33), (&offered, 44.3311)] {
        world
            .sql(
                "UPDATE sessions SET framing = ?2 WHERE id = ?1",
                &[&session.id.to_string(), &serde_json::to_string(&framing(dec_deg)).unwrap()],
            )
            .await;
    }
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    let target_id = world.catalog().session_current_target(held.id).await.unwrap().unwrap();
    let decision_revision =
        world.catalog().session(held.id).await.unwrap().summary.session.decision_revision;
    let add = [SessionToAdd { session_id: held.id, expected: None, decision_revision, target_id }];
    world.library.add_project_sessions(world.project, revision, &add, None).await.unwrap();

    let picker = world.library.project_session_picker(world.project).await.unwrap();

    let row = picker.rows.iter().find(|row| row.session_id == offered.id).unwrap();
    assert!(row.joins.group_id.is_some(), "it joins the held session's group");
    let share = row.overlap_percent.expect("a certified share");
    assert!(share > 99.9, "{share}");
}

/// F-26: a session whose rig is only suggested, on the Project's rig list and
/// with a subject Target, is one step from the picker. It is offered apart
/// from the rows, and one command confirms the rig and adds it.
#[tokio::test]
async fn a_session_with_only_a_suggested_rig_is_confirmed_and_added_in_one_step() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind = 'equipment'",
            &[&ha.id.to_string()],
        )
        .await;

    let picker = world.library.project_session_picker(world.project).await.unwrap();
    assert!(picker.rows.iter().all(|row| row.session_id != ha.id), "no rig confirmed: not a row");
    let found: Vec<(Uuid, Option<Uuid>, bool)> =
        picker.confirmable.iter().map(|c| (c.session_id, c.rig_id, c.confirms_target)).collect();
    assert_eq!(
        found,
        vec![(ha.id, Some(world.rig), false)],
        "one step away, with the suggested rig"
    );

    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    let stale =
        world.library.confirm_and_add_project_sessions(world.project, revision + 1, &[ha.id]).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let still = world.library.project_session_picker(world.project).await.unwrap();
    assert_eq!(still.confirmable.len(), 1, "a stale revision confirmed nothing");

    let unknown = world
        .library
        .confirm_and_add_project_sessions(world.project, revision, &[Uuid::new_v4()])
        .await;
    assert!(matches!(unknown, Err(LibraryError::InvalidInput(_))), "{unknown:?}");

    let done = world
        .library
        .confirm_and_add_project_sessions(world.project, revision, &[ha.id])
        .await
        .unwrap();
    // Confirming the rig regrouped the session, so its successor needs its
    // review again: it is confirmed and left out, with the reason.
    assert!(done.added.is_empty() && done.desired.sessions.is_empty());
    assert_eq!(done.left_out.len(), 1);
    assert_ne!(done.left_out[0].blockers, Vec::new(), "the blockers name why");
    let after = world.library.project_session_picker(world.project).await.unwrap();
    assert!(after.confirmable.is_empty(), "the rig is confirmed now");
}

/// F-26: a rig whose field is unknown regroups nothing, so the confirmed
/// session stands as it was, Ready, and joins in the same command.
#[tokio::test]
async fn a_session_whose_rig_regroups_nothing_joins_in_the_same_command() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind = 'equipment'",
            &[&ha.id.to_string()],
        )
        .await;
    world
        .sql("UPDATE equipment SET pixel_size_um = NULL WHERE id = ?1", &[&world.rig.to_string()])
        .await;

    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    let done = world
        .library
        .confirm_and_add_project_sessions(world.project, revision, &[ha.id])
        .await
        .unwrap();
    assert_eq!(done.added, vec![ha.id]);
    assert_eq!(done.left_out, Vec::new());
    assert_eq!(done.desired.sessions.len(), 1);
}

/// F-26: a session whose Target is only suggested (a subject of the Project)
/// and whose rig is suggested too is offered with both, and one command
/// confirms the Target and the rig and adds it.
#[tokio::test]
async fn a_session_with_a_suggested_target_and_rig_is_confirmed_and_added_in_one_step() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind IN ('equipment', 'target')",
            &[&ha.id.to_string()],
        )
        .await;
    world
        .sql("UPDATE equipment SET pixel_size_um = NULL WHERE id = ?1", &[&world.rig.to_string()])
        .await;

    let picker = world.library.project_session_picker(world.project).await.unwrap();
    assert!(picker.rows.iter().all(|row| row.session_id != ha.id), "nothing confirmed: not a row");
    let found: Vec<(Uuid, Option<Uuid>, bool)> =
        picker.confirmable.iter().map(|c| (c.session_id, c.rig_id, c.confirms_target)).collect();
    assert_eq!(found, vec![(ha.id, Some(world.rig), true)], "the Target and the rig are suggested");

    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    let done = world
        .library
        .confirm_and_add_project_sessions(world.project, revision, &[ha.id])
        .await
        .unwrap();
    assert_eq!(done.added, vec![ha.id]);
    assert_eq!(done.left_out, Vec::new());
    let after = world.library.project_session_picker(world.project).await.unwrap();
    assert!(after.confirmable.is_empty(), "both are confirmed now");
}

/// lyuk2: Confirm and add is one transaction. When the add fails, nothing is
/// added, the Project keeps its revision, and the rig is NOT confirmed; the
/// rig stays confirmed (the user's decision); the error reaches the caller.
#[tokio::test]
async fn a_failed_add_rolls_back_the_rig_confirmation() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind = 'equipment'",
            &[&ha.id.to_string()],
        )
        .await;
    world
        .sql("UPDATE equipment SET pixel_size_um = NULL WHERE id = ?1", &[&world.rig.to_string()])
        .await;
    world
        .sql(
            "CREATE TRIGGER inject_add_failure BEFORE INSERT ON project_sessions \
             BEGIN SELECT RAISE(ABORT, 'injected add failure'); END",
            &[],
        )
        .await;

    let before = world.catalog().project_desired(world.project).await.unwrap();
    let failed = world
        .library
        .confirm_and_add_project_sessions(world.project, before.revision, &[ha.id])
        .await;
    assert!(failed.is_err(), "the add failure reaches the caller: {failed:?}");

    let after = world.catalog().project_desired(world.project).await.unwrap();
    assert_eq!(after.revision, before.revision, "a failed add bumps no revision");
    assert!(after.sessions.is_empty(), "nothing was added");
    let picker = world.library.project_session_picker(world.project).await.unwrap();
    let found: Vec<(Uuid, Option<Uuid>)> =
        picker.confirmable.iter().map(|c| (c.session_id, c.rig_id)).collect();
    assert_eq!(
        found,
        vec![(ha.id, Some(world.rig))],
        "the rig confirmation was rolled back with the failed add"
    );
}

/// lyuk2: Target, rig and add are one transaction. When the rig write fails
/// after the Target was confirmed, the Target confirmation is rolled back too,
/// nothing is added, the Project keeps its revision and the error reaches the
/// caller.
#[tokio::test]
async fn a_failed_rig_write_rolls_back_the_target_confirmation() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind IN ('equipment', 'target')",
            &[&ha.id.to_string()],
        )
        .await;
    world
        .sql(
            "CREATE TRIGGER inject_rig_failure BEFORE UPDATE ON associations \
             WHEN NEW.kind = 'equipment' \
             BEGIN SELECT RAISE(ABORT, 'injected rig failure'); END",
            &[],
        )
        .await;

    let before = world.catalog().project_desired(world.project).await.unwrap();
    let failed = world
        .library
        .confirm_and_add_project_sessions(world.project, before.revision, &[ha.id])
        .await;
    assert!(failed.is_err(), "the rig failure reaches the caller: {failed:?}");

    let after = world.catalog().project_desired(world.project).await.unwrap();
    assert_eq!(after.revision, before.revision, "a failed rig write bumps no revision");
    assert!(after.sessions.is_empty(), "nothing was added");
    let picker = world.library.project_session_picker(world.project).await.unwrap();
    let found: Vec<(Uuid, Option<Uuid>, bool)> =
        picker.confirmable.iter().map(|c| (c.session_id, c.rig_id, c.confirms_target)).collect();
    assert_eq!(
        found,
        vec![(ha.id, Some(world.rig), true)],
        "the Target confirmation was rolled back: it is only suggested again"
    );
}

/// A session whose rig is confirmed and whose Target is only suggested is
/// offered as a Target step alone (no rig), and the command confirms the
/// Target and adds it.
#[tokio::test]
async fn a_session_with_only_a_suggested_target_is_confirmed_and_added() {
    let world = catalogued(ViewMode::Symlinks).await;
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
    let ha = world.admissible(HA[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind = 'target'",
            &[&ha.id.to_string()],
        )
        .await;
    world
        .sql("UPDATE equipment SET pixel_size_um = NULL WHERE id = ?1", &[&world.rig.to_string()])
        .await;

    let picker = world.library.project_session_picker(world.project).await.unwrap();
    let found: Vec<(Uuid, Option<Uuid>, bool)> =
        picker.confirmable.iter().map(|c| (c.session_id, c.rig_id, c.confirms_target)).collect();
    assert_eq!(found, vec![(ha.id, None, true)], "a Target step alone");

    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    let done = world
        .library
        .confirm_and_add_project_sessions(world.project, revision, &[ha.id])
        .await
        .unwrap();
    assert_eq!(done.added, vec![ha.id]);
    let after = world.library.project_session_picker(world.project).await.unwrap();
    assert!(after.confirmable.is_empty(), "the Target is confirmed now");
}

/// VSEL-FR-22 / F-26: a session whose Target is not a single suggestion is
/// not offered for Confirm and add, though its rig is only suggested: the
/// Target is `unresolved` with none named (absent), `needs_review` with none
/// named (ambiguous), or has no record at all.
#[tokio::test]
async fn a_session_with_an_absent_or_ambiguous_target_is_not_offered() {
    for target_state in [Some("unresolved"), Some("needs_review"), None] {
        let world = catalogued(ViewMode::Symlinks).await;
        let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
        world.catalog().remove_project_group(world.project, revision, world.group).await.unwrap();
        let ha = world.admissible(HA[0]).await;
        let id = ha.id.to_string();
        world
            .sql(
                "UPDATE associations SET state = 'suggested' WHERE session_id = ?1 AND kind = 'equipment'",
                &[&id],
            )
            .await;
        match target_state {
            Some(state) => {
                let update = match state {
                    "unresolved" => "UPDATE associations SET state = 'unresolved', target_id = NULL WHERE session_id = ?1 AND kind = 'target'",
                    _ => "UPDATE associations SET state = 'needs_review', target_id = NULL WHERE session_id = ?1 AND kind = 'target'",
                };
                world.sql(update, &[&id]).await;
            }
            None => {
                world
                    .sql(
                        "DELETE FROM associations WHERE session_id = ?1 AND kind = 'target'",
                        &[&id],
                    )
                    .await;
            }
        }
        world
            .sql(
                "UPDATE equipment SET pixel_size_um = NULL WHERE id = ?1",
                &[&world.rig.to_string()],
            )
            .await;

        let picker = world.library.project_session_picker(world.project).await.unwrap();
        assert!(
            picker.confirmable.iter().all(|c| c.session_id != ha.id),
            "{target_state:?}: no Target to confirm, so not offered"
        );
        let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
        let refused =
            world.library.confirm_and_add_project_sessions(world.project, revision, &[ha.id]).await;
        assert!(refused.is_err(), "{target_state:?}: the command refuses it too");
    }
}
