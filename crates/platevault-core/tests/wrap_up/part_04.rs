// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// STO-AC-07 (D-W3, D-W96, D-W100): a completed archive whose destination
/// later disconnects leaves the Archived Project's membership and held
/// frames unchanged, and its duplicate's Apply lists every original as
/// offline and changes nothing.
#[tokio::test]
async fn an_archive_taken_offline_keeps_membership_and_its_duplicate_lists_offline_originals() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let close = close_all_with(&world, &archive, &review, ArchiveOriginals::Trash).await;
    let report = world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    let members = |inputs: &platevault_core::projects::ProjectInputs| {
        format!("{:#?}|{:#?}", inputs.desired.sessions, inputs.desired.captures)
    };
    let before = world.library.project_inputs(world.project).await.unwrap();

    let originals: BTreeSet<(String, Uuid)> = world
        .catalog()
        .location_assets(archive.id)
        .await
        .unwrap()
        .iter()
        .map(|record| {
            let path = archive_root.join(record.relative_path.relative_path().unwrap());
            (path.display().to_string(), archive.id)
        })
        .collect();
    assert_eq!(originals.len(), 4, "four distinct archived originals: {originals:#?}");

    let away = archive_root.with_file_name("Archive-T7 (unmounted)");
    fs::rename(&archive_root, &away).unwrap();
    // The failed access is what a scan records for the disconnected root.
    world
        .catalog()
        .mark_location_unavailable(archive.id, Availability::Offline, "the archive drive is gone")
        .await
        .unwrap();
    let locations = world.library.list_locations().await.unwrap();
    let archived = locations.iter().find(|location| location.id == archive.id).unwrap();
    assert_eq!(archived.availability, Availability::Offline, "the archived inputs read Offline");
    let assets = world.catalog().location_assets(archive.id).await.unwrap();
    assert_eq!(assets.len(), 4, "the archive's records stay: {assets:#?}");
    for asset in &assets {
        assert_eq!(asset.availability, Availability::Offline, "offline file: {asset:#?}");
    }
    let after = world.library.project_inputs(world.project).await.unwrap();
    assert_eq!(members(&after), members(&before), "membership is unchanged");
    assert_eq!(after.held_frames, before.held_frames, "totals are unchanged");
    assert_eq!(after.held_frames.len(), 4, "{:#?}", after.held_frames);

    let duplicate = world
        .library
        .duplicate_project(&DuplicateRequest {
            project_id: world.project,
            name: "NGC 7000 · 2".into(),
            sessions: vec![ha, oiii],
            goals: true,
            notes: true,
            settings: true,
        })
        .await
        .unwrap();
    let preview = world.library.apply_preview(duplicate.id).await.unwrap();
    let blocked: BTreeSet<(String, Uuid)> = preview
        .blockers
        .iter()
        .filter_map(|blocker| match blocker {
            ApplyBlocker::OriginalOffline { path, location_id } => {
                Some((path.to_path_buf().unwrap().display().to_string(), *location_id))
            }
            _ => None,
        })
        .collect();
    let offline = preview
        .blockers
        .iter()
        .filter(|blocker| matches!(blocker, ApplyBlocker::OriginalOffline { .. }))
        .count();
    assert_eq!(offline, 4, "{:#?}", preview.blockers);
    assert_eq!(blocked, originals, "the duplicate lists the four archived originals");
    let copy = world.library.project_inputs(duplicate.id).await.unwrap();
    let member_ids: BTreeSet<Uuid> =
        copy.desired.sessions.iter().map(|member| member.session_id).collect();
    assert_eq!(member_ids, BTreeSet::from([ha, oiii]), "the duplicate holds both sessions");
    assert_eq!(copy.held_frames.len(), after.held_frames.len(), "the duplicate's totals");
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains("offline")),
        "{refused}"
    );
    let inputs = world.library.catalog().apply_inputs(duplicate.id).await.unwrap();
    assert!(inputs.installed.is_none(), "the duplicate's Apply changed nothing");
    fs::rename(&away, &archive_root).unwrap();
}

/// PRJ-FR-14, PRJ-AC-21: an open Project with pending changes is held back at
/// the catalog, not only in the UI: Wrap up's blocker counts them, its reason
/// reads "Apply or discard N changes first", and Close is refused.
#[tokio::test]
async fn pending_changes_block_wrap_up_and_close() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let desired = world.catalog().project_desired(world.project).await.unwrap();
    world
        .catalog()
        .remove_project_sessions(world.project, desired.revision, &[ha.id, oiii.id])
        .await
        .unwrap();
    // Discarding the group's removal leaves the two session removals.
    let group = world
        .catalog()
        .project_pending_changes(world.project)
        .await
        .unwrap()
        .into_iter()
        .find(|change| matches!(change, PendingChange::GroupRemoved { .. }))
        .expect("the emptied group's removal is pending");
    let revision = world.catalog().project_desired(world.project).await.unwrap().revision;
    world.catalog().discard_project_change(world.project, revision, &group).await.unwrap();

    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.blocker, Some(WrapUpBlocker::PendingChanges { count: 2 }), "{status:#?}");
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    let trash = bin(&world);
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: status.desired_revision,
        archive: None,
    };
    let refused =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    let after = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(after.lifecycle, ProjectLifecycle::Open, "the Project stays open");
}
