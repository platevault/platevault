// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Pending changes ──────────────────────────────────────────────────────────
/// PRJ-FR-05, VSEL-FR-12, D-W100, D-W109, LIB-FR-20 and the record's answer
/// on Library changes: once the View exists, no edit touches it; each edit
/// reads as the Project's own pending change, which it can discard, and a
/// Library rejection, a reassigned calibration and a reopened review read as
/// the Library's, which it can't. A Closed Project takes none of them.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario from the first Apply to Close")]
async fn edits_never_touch_the_view_and_read_as_pending_changes_by_source() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let added = add(&world, &[ha.id]).await.unwrap();
    assert!(
        world.catalog().project_pending_changes(world.project).await.unwrap().is_empty(),
        "before the first Apply there is no View to change"
    );
    world.apply().await;
    let tree = World::tree(&world.view());
    let installed = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert_eq!(
        world.catalog().project_pending_changes(world.project).await.unwrap(),
        Vec::<PendingChange>::new()
    );

    let state = desired(&world).await;
    let (excluded, rejected) = (added.captures[0].capture_key, added.captures[1].capture_key);
    let group = state.groups[0].id;
    let state = world
        .catalog()
        .set_project_frames(world.project, state.revision, &[excluded], FrameChoice::Exclude)
        .await
        .unwrap();
    let state = world
        .library
        .rename_project_group(world.project, state.revision, group, "Ha nights")
        .await
        .unwrap();
    let mut settings = state.settings.clone();
    settings.mode = ViewMode::Copies;
    world
        .library
        .set_project_view_settings(world.project, state.revision, &settings)
        .await
        .unwrap();
    let oiii = world.admissible(OIII[0]).await;
    add(&world, &[oiii.id]).await.unwrap();

    let own = world.catalog().project_pending_changes(world.project).await.unwrap();
    let ha_name = GroupName::new("RedCat 51").unwrap();
    let expected = [
        PendingChange::ModeSwitched { from: ViewMode::Symlinks, to: ViewMode::Copies },
        PendingChange::GroupRenamed {
            group_id: group,
            from: ha_name,
            to: GroupName::new("Ha nights").unwrap(),
        },
        PendingChange::FramesExcluded { session_id: ha.id, capture_keys: vec![excluded] },
        PendingChange::SessionAdded { session_id: oiii.id, group_id: group },
    ];
    assert_eq!(own.len(), expected.len(), "{own:#?}");
    for change in &expected {
        assert!(own.contains(change), "missing {change:?} in {own:#?}");
    }
    assert!(own
        .iter()
        .all(|change| change.source() == ChangeSource::Project && change.discardable()));

    let asset = world
        .catalog()
        .session(ha.id)
        .await
        .unwrap()
        .assets
        .into_iter()
        .find(|asset| asset.id == rejected)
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
    world.pin(ha.id, "dark", &PinState::Declined { origin: DeclineOrigin::User }).await;
    let grouping = world.catalog().session(ha.id).await.unwrap().summary.session.grouping_revision;
    world.catalog().reopen_session_review(ha.id, grouping).await.unwrap();

    let all = world.catalog().project_pending_changes(world.project).await.unwrap();
    let library: Vec<&PendingChange> =
        all.iter().filter(|change| change.source() == ChangeSource::Library).collect();
    assert!(
        library.contains(&&PendingChange::LibraryRejected {
            session_id: ha.id,
            capture_keys: vec![rejected]
        }),
        "{all:#?}"
    );
    assert!(
        library.contains(&&PendingChange::SessionNotReady {
            session_id: ha.id,
            readiness: SessionReadiness::NeedsReview,
        }),
        "{all:#?}"
    );
    assert!(
        library.iter().any(|change| matches!(
            change,
            PendingChange::CalibrationChanged {
                session_id,
                kind: InputKind::Dark,
                to: Some(SettledPin::Declined),
                ..
            } if *session_id == ha.id
        )),
        "{all:#?}"
    );
    assert!(
        library.iter().all(|change| !change.discardable()),
        "fixed at its source: {library:#?}"
    );
    for change in &expected {
        assert!(all.contains(change), "the Project's own edits stay: {all:#?}");
    }

    assert_eq!(World::tree(&world.view()), tree, "no edit or Library change touched the View");
    let still = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert_eq!(
        serde_json::to_value(&still).unwrap(),
        serde_json::to_value(&installed).unwrap(),
        "the installed manifest is unchanged"
    );

    close(&world, world.project).await;
    assert!(
        world.catalog().project_pending_changes(world.project).await.unwrap().is_empty(),
        "a Closed Project takes no pending change"
    );
    assert_eq!(
        world.catalog().project_suggestions(world.project).await.unwrap(),
        Vec::<ProjectSuggestion>::new()
    );
    let revision = desired(&world).await.revision;
    let error = world
        .catalog()
        .set_project_frames(world.project, revision, &[excluded], FrameChoice::FollowLibrary)
        .await
        .unwrap_err();
    assert!(refusal(&error).contains("takes no edit"), "{error}");
}

/// PRJ-FR-02, PRJ-AC-38 (D-W94): with a View and held sessions, changing the
/// subject's Target from NGC 7000 to IC 5070 is allowed and changes only the
/// suggestions. The sessions stay, no pending change appears and the View is
/// untouched.
#[tokio::test]
async fn re_pointing_a_subject_with_a_view_keeps_the_sessions() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    add(&world, &[ha.id]).await.unwrap();
    world.admissible(OIII[0]).await;
    world.apply().await;
    let tree = World::tree(&world.view());
    let before = desired(&world).await;
    let suggested = world.catalog().project_suggestions(world.project).await.unwrap();
    assert_ne!(suggested, Vec::new(), "the OIII session is suggested under NGC 7000");

    let ngc = world.catalog().target(subject_target(&world, world.project).await).await.unwrap();
    let mut ic = ngc.candidate.clone();
    ic.id = Uuid::new_v4();
    ic.designation = "IC 5070".into();
    ic.aliases[0].text = "IC 5070".into();
    ic.aliases[0].normalized = "ic 5070".into();
    let ic = world.catalog().save_target(&ic, None).await.unwrap();
    let subjects = [SubjectInput { target_id: ic.candidate.id, name: None }];
    let project = world
        .catalog()
        .set_project_subjects(world.project, before.revision, &subjects)
        .await
        .unwrap();
    assert_eq!(project.subjects[0].target_id, ic.candidate.id);

    let after = desired(&world).await;
    assert_eq!(after.sessions, before.sessions, "the Project's sessions stay");
    assert_eq!(after.captures, before.captures);
    assert_eq!(
        world.catalog().project_suggestions(world.project).await.unwrap(),
        Vec::<ProjectSuggestion>::new(),
        "no session of IC 5070 to suggest"
    );
    assert_eq!(
        world.catalog().project_pending_changes(world.project).await.unwrap(),
        Vec::<PendingChange>::new()
    );
    assert_eq!(World::tree(&world.view()), tree, "the View is untouched");
}

/// D-W100, D-W109, VSEL-FR-12, VSEL-AC-33: once the View exists, Discard
/// reverts every edit of the Project's own (a session added and one
/// removed, a split moving a session, a rename and a mosaic mark of the
/// group the removal then emptied, frame choices, the input mode and the
/// keywords) to what the View was built from, in one revision and without
/// touching the View. The Library's changes (a rejected frame, calibration
/// reassigned) stay pending, and a second Discard finds nothing of the
/// Project's own.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario: every own edit, then one discard")]
async fn discard_reverts_only_the_projects_own_edits() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let oiii = world.admissible(OIII[0]).await;
    add(&world, &[ha.id, oiii.id]).await.unwrap();
    world.apply().await;
    let applied = desired(&world).await;
    let tree = World::tree(&world.view());
    let [group] = applied.groups.as_slice() else { panic!("{applied:#?}") };
    let keys = |session: Uuid| -> Vec<Uuid> {
        applied
            .captures
            .iter()
            .filter(|capture| capture.session_id == session)
            .map(|capture| capture.capture_key)
            .collect()
    };
    let (ha_keys, oiii_keys) = (keys(ha.id), keys(oiii.id));

    // The Project's own edits.
    let state = world
        .library
        .split_project_group(world.project, applied.revision, group.id, &[oiii.id], None)
        .await
        .unwrap();
    let state = world
        .library
        .rename_project_group(world.project, state.revision, group.id, "Ha nights")
        .await
        .unwrap();
    let state = world
        .library
        .set_project_group_panel(world.project, state.revision, group.id, true, None)
        .await
        .unwrap();
    let excluded = [ha_keys[0], oiii_keys[0]];
    let state = world
        .catalog()
        .set_project_frames(world.project, state.revision, &excluded, FrameChoice::Exclude)
        .await
        .unwrap();
    let mut settings = state.settings.clone();
    settings.mode = ViewMode::Copies;
    settings.keywords = Some(GroupKeywords::new("SET", "TILE").unwrap());
    let state = world
        .library
        .set_project_view_settings(world.project, state.revision, &settings)
        .await
        .unwrap();
    let state = world
        .catalog()
        .remove_project_sessions(world.project, state.revision, &[ha.id])
        .await
        .unwrap();
    assert!(state.groups.iter().all(|held| held.id != group.id), "the emptied framing group went");
    let gain = world.admissible(HA_GAIN_0).await;
    add(&world, &[gain.id]).await.unwrap();

    // The Library's changes.
    let asset = world
        .catalog()
        .session(oiii.id)
        .await
        .unwrap()
        .assets
        .into_iter()
        .find(|asset| asset.id == oiii_keys[1])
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
    world.pin(oiii.id, "dark", &PinState::Declined { origin: DeclineOrigin::User }).await;

    let pending = world.catalog().project_pending_changes(world.project).await.unwrap();
    let own: Vec<&PendingChange> = pending.iter().filter(|change| change.discardable()).collect();
    for expected in [
        PendingChange::SessionRemoved { session_id: ha.id, group_id: group.id },
        PendingChange::GroupRemoved { group_id: group.id, name: group.name.clone() },
        PendingChange::ModeSwitched { from: ViewMode::Symlinks, to: ViewMode::Copies },
        PendingChange::FramesExcluded { session_id: oiii.id, capture_keys: vec![oiii_keys[0]] },
    ] {
        assert!(own.contains(&&expected), "missing {expected:?} in {pending:#?}");
    }
    assert!(own.iter().any(|change| matches!(
        change,
        PendingChange::SessionAdded { session_id, .. } if *session_id == gain.id
    )));
    assert!(own.iter().any(|change| matches!(change, PendingChange::SessionMoved { .. })));
    assert!(own.iter().any(|change| matches!(change, PendingChange::GroupAdded { .. })));
    assert!(own.iter().any(|change| matches!(change, PendingChange::KeywordsChanged { .. })));
    let library: Vec<PendingChange> =
        pending.iter().filter(|change| !change.discardable()).cloned().collect();
    assert!(
        library.contains(&PendingChange::LibraryRejected {
            session_id: oiii.id,
            capture_keys: vec![oiii_keys[1]],
        }),
        "{pending:#?}"
    );
    assert!(library
        .iter()
        .any(|change| matches!(change, PendingChange::CalibrationChanged { .. })));

    let before = desired(&world).await;
    let after = discard(&world, before.revision).await.unwrap();
    assert_eq!(after.revision, before.revision + 1, "one edit, one revision");
    assert_eq!(
        world.catalog().project_pending_changes(world.project).await.unwrap(),
        library,
        "only the Library's changes stay pending"
    );
    assert_eq!(shape(&after), shape(&applied), "back to what the View was built from");
    assert_eq!(World::tree(&world.view()), tree, "a discard never touches the View");
    let error = discard(&world, after.revision).await.unwrap_err();
    assert!(refusal(&error).contains("no edit of its own"), "{error}");
}

/// D-W100, D-W109, PRJ-FR-25, PRJ-FR-29: Discard needs a View and an edit
/// of the Project's own and the current revision. A removed session the
/// Library no longer lets join stays out until that is fixed at its source,
/// a panel group with goals stays a panel, and a Closed Project takes no
/// discard. A refusal writes nothing.
#[tokio::test]
async fn discard_refuses_what_it_cannot_restore_and_writes_nothing() {
    let world = world().await;
    let ha = world.admissible(HA[0]).await;
    let state = add(&world, &[ha.id]).await.unwrap();
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("no View yet"), "{error}");
    world.apply().await;
    let state = desired(&world).await;
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("no edit of its own"), "{error}");

    let state = world
        .catalog()
        .remove_project_sessions(world.project, state.revision, &[ha.id])
        .await
        .unwrap();
    let error = discard(&world, state.revision - 1).await;
    assert!(matches!(error, Err(LibraryError::Conflict { .. })), "{error:?}");
    let grouping = world.catalog().session(ha.id).await.unwrap().summary.session.grouping_revision;
    world.catalog().reopen_session_review(ha.id, grouping).await.unwrap();
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("needs its review finished"), "{error}");
    assert_eq!(desired(&world).await, state, "a refusal writes nothing");

    // Fixed at its source, the removal can be discarded.
    let session = world.catalog().session(ha.id).await.unwrap().summary.session;
    world.catalog().finish_session_review(ha.id, session.grouping_revision).await.unwrap();
    let restored = discard(&world, state.revision).await.unwrap();
    assert!(restored.sessions.iter().any(|member| member.session_id == ha.id));

    let group = restored.groups[0].id;
    let marked = world
        .library
        .set_project_group_panel(world.project, restored.revision, group, true, None)
        .await
        .unwrap();
    let target = subject_target(&world, world.project).await;
    world
        .catalog()
        .set_project_goals(world.project, marked.revision, &[ha_frames(target, Some(group), 4)])
        .await
        .unwrap();
    let state = desired(&world).await;
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("stays a panel"), "{error}");
    assert_eq!(desired(&world).await, state, "a refusal writes nothing");

    close(&world, world.project).await;
    let error = discard(&world, state.revision).await.unwrap_err();
    assert!(refusal(&error).contains("takes no edit"), "{error}");
}

/// astro-plan-mts3e: a rig and a camera whose only group the Project removed
/// after its View recorded it stay in use, since a Discard brings the group
/// back on them: deleting either is refused and writes nothing, and the
/// Discard still restores the group.
#[tokio::test]
async fn a_group_the_view_recorded_keeps_its_rig_and_camera_in_use() {
    let world = world().await;
    let catalog = world.catalog();
    let ha = world.admissible(HA[0]).await;
    add(&world, &[ha.id]).await.unwrap();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI183MM".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let esprit = Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        camera: Some("ASI183MM".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let esprit = catalog.save_equipment(&esprit, None).await.unwrap();
    let revision = desired(&world).await.revision;
    catalog.set_project_rigs(world.project, revision, &[world.rig, esprit.id]).await.unwrap();
    let group = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: esprit.id,
        name: GroupName::new("Esprit nights").unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(Some(camera.id), None, Some(550.0), None).unwrap(),
        framing: None,
    };
    let revision = desired(&world).await.revision;
    catalog.create_project_group(world.project, revision, &group, &[]).await.unwrap();
    world.apply().await;
    let mut conn = world.conn().await;
    let recorded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM view_manifests m, json_each(m.basis, '$.groups') g \
         WHERE m.state = 'installed' AND json_extract(g.value, '$.id') = ?1",
    )
    .bind(group.id.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(recorded, 1, "the View recorded the empty Esprit group");

    let revision = desired(&world).await.revision;
    catalog.remove_project_group(world.project, revision, group.id).await.unwrap();
    let revision = desired(&world).await.revision;
    catalog.set_project_rigs(world.project, revision, &[world.rig]).await.unwrap();
    let before = desired(&world).await;

    let error = catalog.delete_equipment(esprit.id, esprit.decision_revision).await.unwrap_err();
    assert!(refusal(&error).contains("rig Esprit 100 is used by 1 Project(s)"), "{error}");
    let error = catalog.delete_camera(camera.id, camera.revision).await.unwrap_err();
    assert!(refusal(&error).contains("camera ASI183MM is used by 1 Project(s)"), "{error}");
    assert!(catalog.equipment(esprit.id).await.is_ok() && catalog.camera(camera.id).await.is_ok());
    assert_eq!(desired(&world).await, before, "a refusal writes nothing");

    let restored = discard(&world, before.revision).await.unwrap();
    let back = restored.groups.iter().find(|held| held.id == group.id).expect("restored");
    assert_eq!((back.rig_id, back.optics.camera_id), (esprit.id, Some(camera.id)));
}

/// A Discard that brings back a group whose telescope and reducer records are
/// gone is refused whole. The delete guard counts the installed View's groups,
/// so the records are removed under it, as a catalog an older build wrote
/// could hold them; the restore reads both records in its transaction.
#[tokio::test]
async fn discard_refuses_a_group_whose_telescope_and_reducer_are_gone() {
    let world = world().await;
    let catalog = world.catalog();
    let ha = world.admissible(HA[0]).await;
    add(&world, &[ha.id]).await.unwrap();
    let telescope = Telescope {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        focal_length_mm: Some(550.0),
        revision: 0,
    };
    let telescope = catalog.save_telescope(&telescope).await.unwrap();
    let reducer = Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let reducer = catalog.save_reducer(&reducer).await.unwrap();
    let group = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: world.rig,
        name: GroupName::new("Esprit nights").unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(None, Some(telescope.id), Some(550.0), Some(reducer.id))
            .unwrap(),
        framing: None,
    };
    let revision = desired(&world).await.revision;
    catalog.create_project_group(world.project, revision, &group, &[]).await.unwrap();
    world.apply().await;
    let revision = desired(&world).await.revision;
    catalog.remove_project_group(world.project, revision, group.id).await.unwrap();
    let mut conn = world.conn().await;
    for sql in ["DELETE FROM telescopes WHERE id = ?1", "DELETE FROM reducers WHERE id = ?1"] {
        let id = if sql.contains("telescopes") { telescope.id } else { reducer.id };
        sqlx::query(sql).bind(id.to_string()).execute(&mut conn).await.unwrap();
    }
    let before = desired(&world).await;

    let error = discard(&world, before.revision).await.unwrap_err();
    assert!(matches!(error, LibraryError::NotFound(_)), "{error:?}");
    assert_eq!(desired(&world).await, before, "a refused Discard writes nothing");
}

/// PRJ-AC-04, PRJ-FR-06: each held session reads its own capture site; the
/// Project has none. No evidence reads unknown and frames that disagree read
/// conflicting, never a default.
#[tokio::test]
async fn each_held_session_reads_its_own_capture_site() {
    let world = world().await;
    let backyard = save_site(&world, "Backyard", 52.09, 5.12).await;
    let dark = save_site(&world, "Dark site", 48.5, 2.0).await;
    let (ha, oiii, gain0) = (
        world.admissible(HA[0]).await,
        world.admissible(OIII[0]).await,
        world.admissible(HA_GAIN_0).await,
    );
    for path in HA {
        record_site(&world, path, "52.0903", "5.1204").await;
    }
    record_site(&world, OIII[0], "48.5", "2.0").await;
    record_site(&world, OIII[1], "52.09", "5.12").await;
    let held = add(&world, &[ha.id, oiii.id, gain0.id]).await.unwrap();
    let site = |id: Uuid| held.sessions.iter().find(|m| m.session_id == id).unwrap().site.clone();
    assert_eq!(site(ha.id), SessionSite::Site { site_id: backyard, name: "Backyard".into() });
    assert_eq!(site(oiii.id), SessionSite::Conflicting, "two sites in one session");
    assert_eq!(site(gain0.id), SessionSite::Unknown, "no coordinates, no default");

    record_site(&world, OIII[1], "48.5", "2.0").await;
    let held = desired(&world).await;
    let oiii_site = held.sessions.iter().find(|m| m.session_id == oiii.id).unwrap().site.clone();
    assert_eq!(oiii_site, SessionSite::Site { site_id: dark, name: "Dark site".into() });

    record_site(&world, HA_GAIN_0, "10.0", "10.0").await;
    let held = desired(&world).await;
    let gain0_site = held.sessions.iter().find(|m| m.session_id == gain0.id).unwrap().site.clone();
    assert_eq!(gain0_site, SessionSite::Unmatched, "recorded, but at no saved site");
}
