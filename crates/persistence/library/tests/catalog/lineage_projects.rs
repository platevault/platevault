// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn writer_connection_reports_actual_wal_full_and_fullfsync() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let settings = catalog.writer_settings().await.unwrap();
    assert_eq!(settings.journal_mode, "wal");
    assert_eq!(settings.synchronous, 2, "synchronous=FULL");
    assert!(settings.foreign_keys);
    if cfg!(target_os = "macos") {
        assert!(settings.fullfsync && settings.checkpoint_fullfsync);
    }
}

#[tokio::test]
async fn restart_restores_identities_decisions_and_marks_interrupted_scans_incomplete() {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"SIMPLE = T / Ha frame one");
    fx.write("night1/Ha_002.fits", b"SIMPLE = T / Ha frame two");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    assert_eq!(tree(&fx.root), before, "registration modifies nothing");
    let operation =
        scan(&catalog, &fx, &location, &["night1/Ha_001.fits", "night1/Ha_002.fits"]).await;
    assert_eq!(operation.state, ScanState::Completed);
    let assets = catalog.location_assets(location.id).await.unwrap();
    let decided =
        catalog.set_quality(&[expected(&assets[0])], Quality::Usable, DiskProbe).await.unwrap();
    let basis = decided[0].quality_basis.clone().unwrap();
    assert_eq!(basis.content_sha256, Some(sha_of(&fx.root.join("night1/Ha_001.fits"))));
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    catalog
        .associate_target(&[expected_session(&sessions[0].session)], saved.candidate.id)
        .await
        .unwrap();
    let interrupted = catalog.begin_scan(location.id, None).await.unwrap();
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let restored = reopened.location_assets(location.id).await.unwrap();
    let ids = |assets: &[Asset]| assets.iter().map(|asset| asset.id).collect::<Vec<_>>();
    assert_eq!(ids(&restored), ids(&assets));
    assert_eq!(restored[0].applicable_quality(), ApplicableQuality::Usable);
    assert_eq!(restored[0].decision_revision, decided[0].decision_revision);
    let detail = reopened.session(sessions[0].session.id).await.unwrap();
    assert_eq!(detail.associations[0].state, AssociationState::Confirmed);
    assert_eq!(detail.associations[0].subject_id, Some(saved.candidate.id));
    let status = reopened.scan_status(interrupted.id).await.unwrap();
    assert_eq!(status.state, ScanState::Partial);
    assert!(status.incomplete_scopes.contains(&root_scope()));
    assert!(status.issues.iter().any(|issue| issue.reason.contains("interrupted")));
    assert!(status.revision > interrupted.revision);
    assert_eq!(reopened.list_operations(Some(location.id), 0, 10).await.unwrap().len(), 2);
    assert_eq!(tree(&fx.root), before, "sources unchanged");
}

#[tokio::test]
async fn stale_multi_asset_batch_changes_nothing_and_unchanged_rescan_keeps_cas() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one");
    fx.write("Ha_002.fits", b"frame two");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let mut stale = expected(&assets[1]);
    stale.decision_revision += 1;
    let error = catalog
        .set_quality(&[expected(&assets[0]), stale], Quality::Usable, DiskProbe)
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "conflict");
    for asset in catalog.location_assets(location.id).await.unwrap() {
        assert_eq!((asset.quality, asset.decision_revision), (Quality::Unreviewed, 0));
    }
    let rescan = scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    assert_eq!(rescan.state, ScanState::Completed);
    let decided = catalog
        .set_quality(&[expected(&assets[0]), expected(&assets[1])], Quality::Unusable, DiskProbe)
        .await
        .unwrap();
    assert!(decided.iter().all(|asset| asset.applicable_quality() == ApplicableQuality::Unusable));
}

#[tokio::test]
async fn partial_offline_and_mid_scan_root_change_never_mark_missing() {
    let fx = Fixture::new();
    for name in ["night1/Ha_001.fits", "night1/Ha_002.fits", "night2/Ha_003.fits"] {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(
        &catalog,
        &fx,
        &location,
        &["night1/Ha_001.fits", "night1/Ha_002.fits", "night2/Ha_003.fits"],
    )
    .await;
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    catalog
        .associate_target(&[expected_session(&sessions[0].session)], saved.candidate.id)
        .await
        .unwrap();

    std::fs::remove_file(fx.root.join("night1/Ha_002.fits")).unwrap();
    let denied = ScanIssue {
        relative_path: NativePath::from_path(Path::new("night2")),
        reason: "access denied".into(),
        availability: Availability::Unreadable,
    };
    let partial = scan_with(
        &catalog,
        &fx,
        &location,
        &["night1/Ha_001.fits"],
        vec![denied],
        ScanState::Partial,
    )
    .await;
    assert_eq!(partial.state, ScanState::Partial);
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(
        by_name(&assets, "Ha_002.fits").availability,
        Availability::Missing,
        "positive control"
    );
    assert_eq!(by_name(&assets, "Ha_003.fits").availability, Availability::Unreadable);

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let elsewhere = fx.temp.path().join("replacement");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let replaced = folder_identity(&elsewhere).unwrap();
    let batch = ScanBatch::default();
    let error = catalog.apply_scan_batch(operation.id, &replaced, &batch, group).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    std::fs::remove_file(fx.root.join("night1/Ha_001.fits")).unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: folder_identity(&fx.root).unwrap(),
        files: Vec::new(),
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    let finished = catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap();
    assert_eq!(finished.state, ScanState::Partial);
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert_ne!(by_name(&assets, "Ha_001.fits").availability, Availability::Missing);

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    std::fs::rename(&fx.root, fx.root.with_extension("unplugged")).unwrap();
    let error = catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "not_found");
    assert_eq!(catalog.scan_status(operation.id).await.unwrap().state, ScanState::Partial);
    let failure = catalog.location_failure(location.id).await.unwrap().unwrap();
    assert_eq!(failure.availability, Availability::Offline);
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(by_name(&assets, "Ha_001.fits").availability, Availability::Offline);
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(coverage.provisional);
    let offline: Vec<_> = coverage
        .contributions
        .iter()
        .filter(|contribution| contribution.availability == Availability::Offline)
        .collect();
    assert!((offline.iter().map(|c| c.captured_seconds).sum::<f64>() - 600.0).abs() < 1e-9);
    assert!(offline.iter().all(|c| c.usable_seconds == 0.0 && !c.last_observed_at.is_empty()));
}

async fn regroup_rows(catalog: &Catalog) -> Vec<ActivityOperation> {
    let feed = catalog.activity_operations(None, 0, 100).await.unwrap();
    feed.into_iter().filter(|row| row.kind == ActivityKind::Regroup).collect()
}

#[tokio::test]
async fn correction_regroup_commits_lineage_atomically_and_inherits_only_shared_confirmation() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits", "OIII_001.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let corrected = by_name(&assets, "Ha_003.fits").clone();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let ha = sessions.iter().find(|s| s.session.asset_ids.len() == 3).unwrap().session.clone();
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&ha)], saved.candidate.id).await.unwrap();
    let correction = vec![CorrectionInput {
        asset_id: corrected.id,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    }];

    let error = catalog
        .apply_correction_and_regroup(&[expected(&corrected)], &correction, |_: &[Asset]| {
            GroupingResult::default()
        })
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    let unchanged = catalog.asset(corrected.id).await.unwrap();
    assert_eq!(
        (unchanged.effective.filter.as_deref(), unchanged.decision_revision),
        (Some("Ha"), 0)
    );

    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    assert!(preview.proposal.lineage.is_some());
    assert_eq!(catalog.asset(corrected.id).await.unwrap().effective.filter.as_deref(), Some("Ha"));
    assert_eq!(catalog.correction_preview(preview.id).await.unwrap().id, preview.id);
    assert!(regroup_rows(&catalog).await.is_empty(), "a preview is not Activity");
    let outcome =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    let lineage = outcome.lineage.unwrap();
    // LIB-FR-12, LIB-AC-37: Activity records where the frames came from.
    let rows = regroup_rows(&catalog).await;
    assert_eq!(rows.len(), 1, "one row per confirmed regroup");
    assert_eq!(rows[0].id, outcome.correction_id);
    assert_eq!(rows[0].status, OperationStatus::Succeeded);
    let mut joined = None;
    for successor in &lineage.successors {
        let members = catalog.session(*successor).await.unwrap().summary.session.asset_ids;
        if members.contains(&corrected.id) {
            joined = Some(*successor);
        }
    }
    assert_eq!(
        rows[0].lineage,
        Some(ActivityLineage {
            predecessors: lineage.predecessors.clone(),
            successors: lineage.successors.clone(),
            moved_assets: vec![corrected.id],
            moves: vec![ActivityMove {
                from: ha.id,
                to: joined.expect("a successor holds the moved frame"),
                assets: vec![corrected.id],
            }],
        })
    );
    assert!(lineage.predecessors.contains(&ha.id));
    assert_eq!(lineage.moved_assets, vec![corrected.id]);
    assert_eq!(lineage.successors.len(), 2);
    let after = catalog.asset(corrected.id).await.unwrap();
    assert_eq!(after.observed.filter.as_deref(), Some("Ha"), "original evidence retained");
    assert_eq!(after.effective.filter.as_deref(), Some("OIII"));
    let old = catalog.session(ha.id).await.unwrap();
    assert_eq!(old.summary.session.asset_ids, ha.asset_ids, "predecessor membership preserved");
    assert_eq!(old.summary.successors, lineage.successors);
    let error =
        catalog.associate_target(&[expected_session(&ha)], saved.candidate.id).await.unwrap_err();
    assert!(
        matches!(error, LibraryError::Conflict { ref successors, .. } if !successors.is_empty())
    );
    for successor in &lineage.successors {
        let detail = catalog.session(*successor).await.unwrap();
        let state = &detail.associations[0].state;
        if detail.summary.session.asset_ids.contains(&corrected.id) {
            assert_eq!(*state, AssociationState::NeedsReview, "mixed confirmation");
        } else {
            assert_eq!(*state, AssociationState::Confirmed, "every asset shared it");
        }
    }
    let again = catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await;
    assert_eq!(kind(&again.unwrap_err()), "invalid_input");
    assert_eq!(tree(&fx.root), before, "headers unchanged");
}

/// LIB-FR-12, D-W100: the preview names what an open Project does with the
/// session the correction replaces, without writing it; confirming does it.
#[tokio::test]
async fn a_correction_preview_names_the_carry_into_an_open_project() {
    let (_fx, catalog, held, reference, corrected, correction) = held_split().await;
    let desired = catalog.project_desired(reference.id).await.unwrap();
    let group_id = desired.groups[0].id;

    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let lineage = preview.proposal.lineage.clone().unwrap();
    let [consequence] = preview.proposal.project_consequences.as_slice() else {
        panic!("one Project holds the session: {:?}", preview.proposal.project_consequences);
    };
    assert_eq!(
        (
            consequence.project_id,
            consequence.project_name.as_str(),
            consequence.lifecycle,
            consequence.group_id,
            consequence.group_name.as_str(),
            consequence.panel,
            consequence.predecessor_session_id,
            consequence.outcome,
        ),
        (
            reference.id,
            "NGC 7000 Ha",
            platevault_model::ProjectLifecycle::Open,
            group_id,
            "RedCat",
            false,
            held.id,
            persistence_library::ProjectOutcome::Carried,
        )
    );
    let named: BTreeSet<Uuid> = consequence.successor_session_ids.iter().copied().collect();
    let split: BTreeSet<Uuid> = lineage.successors.iter().copied().collect();
    assert_eq!((named.len(), named.is_subset(&split)), (2, true), "both halves keep a frame");
    assert_eq!(held_sessions(&catalog, reference.id).await, BTreeSet::from([held.id]));

    let outcome =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    let confirmed = outcome.lineage.clone().unwrap().successors;
    let [done] = outcome.project_consequences.as_slice() else { panic!("{outcome:?}") };
    assert_eq!(done.successor_session_ids.len(), 2);
    let carried: BTreeSet<Uuid> = done.successor_session_ids.iter().copied().collect();
    assert_eq!(carried, confirmed.iter().copied().collect(), "the confirmed split is carried");
    assert_eq!(held_sessions(&catalog, reference.id).await, carried);
    let confirmed_desired = catalog.project_desired(reference.id).await.unwrap();
    for member in &confirmed_desired.sessions {
        assert_eq!(member.group_id, group_id, "both halves land in the same group");
        assert_eq!(member.placement, platevault_model::SessionPlacement::FramingUnknown);
    }
    assert_eq!(confirmed_desired.sessions.len(), 2);
    let old = catalog.session(held.id).await.unwrap();
    assert_eq!(old.summary.successors, confirmed, "the predecessor stays queryable, superseded");
}

/// D-W100: a Project that no longer holds the session makes the reviewed
/// consequences stale; confirm refuses and writes nothing.
#[tokio::test]
async fn confirm_refuses_a_preview_whose_project_consequences_changed() {
    let (_fx, catalog, held, reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    assert_eq!(preview.proposal.project_consequences.len(), 1);
    let revision = catalog.project_desired(reference.id).await.unwrap().revision;
    catalog.remove_project_sessions(reference.id, revision, &[held.id]).await.unwrap();

    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap_err();
    assert_conflict_on(&catalog, &error, reference.id).await;
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

/// Confirm leaves the catalog as the reviewed preview found it.
async fn assert_unconfirmed(catalog: &Catalog, preview: Uuid, corrected: &Asset) {
    let unchanged = catalog.asset(corrected.id).await.unwrap();
    assert_eq!(unchanged.effective.filter.as_deref(), Some("Ha"));
    assert!(catalog.correction_preview(preview).await.unwrap().confirmed_correction.is_none());
}

/// Review r1 finding 1a: a group that became a panel after the preview is a
/// different consequence; confirm refuses it and writes nothing.
#[tokio::test]
async fn confirm_refuses_a_preview_whose_group_became_a_panel() {
    let (_fx, catalog, _held, reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    assert!(!preview.proposal.project_consequences[0].panel);
    let desired = catalog.project_desired(reference.id).await.unwrap();
    catalog
        .set_project_group_panel(reference.id, desired.revision, desired.groups[0].id, true, None)
        .await
        .unwrap();

    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap_err();
    assert_conflict_on(&catalog, &error, reference.id).await;
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

/// The refusal names `project` and its live, committed revision.
async fn assert_conflict_on(catalog: &Catalog, error: &LibraryError, project: Uuid) {
    let LibraryError::Conflict { id, current, .. } = error else { panic!("{error:?}") };
    let live = catalog.project_desired(project).await.unwrap().revision;
    assert_eq!((*id, *current), (project, live), "{error:?}");
}

/// Review r2 finding 1: the same group with another placement is a different
/// result (a user move survives recomputation); confirm refuses it.
#[tokio::test]
async fn confirm_refuses_a_preview_whose_placement_changed_in_the_same_group() {
    let (_fx, catalog, held, reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    assert_eq!(
        preview.proposal.project_consequences[0].placement,
        platevault_model::SessionPlacement::FramingUnknown
    );
    let desired = catalog.project_desired(reference.id).await.unwrap();
    catalog
        .move_project_sessions(reference.id, desired.revision, &[held.id], desired.groups[0].id)
        .await
        .unwrap();

    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap_err();
    assert_conflict_on(&catalog, &error, reference.id).await;
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

/// Review r2 finding 3: a Project that starts holding the session after the
/// preview is the one named, though the reviewed holder sorts after it. Two
/// holders are made once and their roles follow their sorted ids, so the added
/// holder always sorts before the reviewed one.
#[tokio::test]
async fn a_new_holder_is_the_project_a_stale_confirm_names() {
    let (_fx, catalog, held, reference, corrected, correction) = held_split().await;
    let other = hold_in_second_project(&catalog, reference.id, held.id).await;
    let (added, reviewed) =
        if other < reference.id { (other, reference.id) } else { (reference.id, other) };
    let revision = catalog.project_desired(added).await.unwrap().revision;
    catalog.remove_project_sessions(added, revision, &[held.id]).await.unwrap();
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let rows = &preview.proposal.project_consequences;
    assert_eq!(rows.iter().map(|row| row.project_id).collect::<Vec<_>>(), vec![reviewed]);
    hold_session(&catalog, added, held.id, "Again").await;
    assert!(added < reviewed);

    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap_err();
    assert_conflict_on(&catalog, &error, added).await;
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

/// Design matrix 7: a Project closed after the preview makes it stale.
#[tokio::test]
async fn confirm_refuses_a_preview_whose_project_closed() {
    let (fx, catalog, _held, reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let catalog = freeze_project(&fx, catalog, reference.id, false).await;

    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap_err();
    assert_conflict_on(&catalog, &error, reference.id).await;
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

/// Group of `assets` with the last frame of the first candidate and the first
/// frame of the second swapped, for a confirm that partitions differently.
fn swapped(assets: &[Asset]) -> GroupingResult {
    let mut result = group(assets);
    if let [first, second] = result.sessions.as_mut_slice() {
        if first.asset_ids.len() >= 2 {
            std::mem::swap(&mut first.asset_ids[1], &mut second.asset_ids[0]);
        }
    }
    result
}

/// Review r1 finding 1b: the same number of successors holding different
/// frames is a different consequence; confirm refuses it and writes nothing.
#[tokio::test]
async fn confirm_refuses_a_repartition_with_the_same_number_of_sessions() {
    let (_fx, catalog, _held, reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();

    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], swapped).await.unwrap_err();
    assert_conflict_on(&catalog, &error, reference.id).await;
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

/// An unchanged split still confirms although every successor id is new.
#[tokio::test]
async fn confirm_accepts_the_reviewed_partition_under_fresh_ids() {
    let (_fx, catalog, _held, _reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let reviewed = &preview.proposal.project_consequences[0].successor_session_ids;
    let outcome =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    assert_ne!(&outcome.project_consequences[0].successor_session_ids, reviewed);
    assert_eq!(
        outcome.project_consequences[0].successor_keys,
        preview.proposal.project_consequences[0].successor_keys,
        "the same frames, in new sessions"
    );
}

/// Review r1 finding 2: reversing a split of halves that sit in different
/// groups reports each half in its own source group, both carried.
#[tokio::test]
async fn reversing_a_split_across_groups_names_each_source_group() {
    let (_fx, catalog, _held, reference, corrected, correction) = held_split().await;
    let split =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let confirmed =
        catalog.confirm_correction(split.id, &[expected(&corrected)], group).await.unwrap();
    let halves = confirmed.lineage.unwrap().successors;
    let desired = catalog.project_desired(reference.id).await.unwrap();
    let other = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: desired.groups[0].rig_id,
        name: platevault_model::GroupName::new("Half").unwrap(),
        origin: platevault_model::GroupOrigin::User,
        optics: platevault_model::OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
        framing: None,
    };
    catalog
        .create_project_group(reference.id, desired.revision, &other, &halves[..1])
        .await
        .unwrap();
    let corrected = catalog.asset(corrected.id).await.unwrap();
    let back = vec![CorrectionInput {
        asset_id: corrected.id,
        field: "filter".into(),
        value: serde_json::json!("Ha"),
    }];

    let preview = catalog.preview_correction(&[expected(&corrected)], &back, group).await.unwrap();
    let rows = &preview.proposal.project_consequences;
    let sources: BTreeSet<Uuid> = rows.iter().map(|row| row.group_id).collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(sources.len(), 2, "each half names its own group: {rows:?}");
    assert!(rows.iter().all(|row| row.outcome == persistence_library::ProjectOutcome::Carried));
    assert_eq!(rows[0].successor_session_ids.len(), 1, "{rows:?}");
    assert_eq!(rows[0].successor_session_ids, rows[1].successor_session_ids, "one merged session");
    let outcome =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    let merged = outcome.lineage.unwrap().successors;
    assert_eq!(held_sessions(&catalog, reference.id).await, merged.iter().copied().collect());
}

/// Review r1 finding 2: reversing a split merges two held halves into one
/// session; both predecessors contributed frames, so neither is released.
#[tokio::test]
async fn reversing_a_split_carries_both_predecessors_into_the_merged_session() {
    let (_fx, catalog, held, reference, corrected, correction) = held_split().await;
    let split =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let confirmed =
        catalog.confirm_correction(split.id, &[expected(&corrected)], group).await.unwrap();
    let halves = confirmed.lineage.unwrap().successors;
    let corrected = catalog.asset(corrected.id).await.unwrap();
    let back = vec![CorrectionInput {
        asset_id: corrected.id,
        field: "filter".into(),
        value: serde_json::json!("Ha"),
    }];

    let preview = catalog.preview_correction(&[expected(&corrected)], &back, group).await.unwrap();
    let rows = &preview.proposal.project_consequences;
    let predecessors: BTreeSet<Uuid> = rows.iter().map(|row| row.predecessor_session_id).collect();
    assert_eq!(predecessors, halves.iter().copied().collect(), "both halves, never {}", held.id);
    for row in rows {
        assert_eq!(row.outcome, persistence_library::ProjectOutcome::Carried, "{row:?}");
        assert_eq!(row.successor_session_ids.len(), 1, "{row:?}");
    }
    assert_eq!(rows[0].successor_session_ids, rows[1].successor_session_ids);
    let outcome =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    let merged = outcome.lineage.unwrap().successors;
    assert_eq!(merged.len(), 1, "one merged session");
    assert_eq!(rows[0].successor_session_ids.len(), 1);
    assert_eq!(held_sessions(&catalog, reference.id).await, merged.iter().copied().collect());
    let original = catalog.session(held.id).await.unwrap();
    assert!(!original.summary.successors.is_empty(), "the first session stays superseded");
}

/// A second open Project on the first one's Target and rig that holds `session`.
async fn hold_in_second_project(catalog: &Catalog, first: Uuid, session: Uuid) -> Uuid {
    let first = catalog.project(first).await.unwrap();
    let second = catalog
        .create_project(&platevault_model::ProjectInput {
            name: "Second".into(),
            notes: None,
            subjects: vec![platevault_model::SubjectInput {
                target_id: first.subjects[0].target_id,
                name: None,
            }],
            rig_ids: vec![first.rig_ids[0]],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    hold_session(catalog, second.id, session, "Second").await;
    second.id
}

/// `project` holds `session` in a new group of its first rig.
async fn hold_session(catalog: &Catalog, project: Uuid, session: Uuid, group_name: &str) {
    let found = catalog.project(project).await.unwrap();
    let target = found.subjects[0].target_id;
    let rig = found.rig_ids[0];
    membership_support::admit(catalog, session, Quality::Usable).await;
    let revision = catalog.project_desired(project).await.unwrap().revision;
    let adds = [persistence_library::SessionAdd {
        session_id: session,
        group_id: Uuid::new_v4(),
        placement: platevault_model::SessionPlacement::FramingUnknown,
        expected: None,
        decision_revision: catalog
            .session(session)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: target,
    }];
    let groups = [persistence_library::NewGroup {
        id: adds[0].group_id,
        rig_id: rig,
        name: platevault_model::GroupName::new(group_name).unwrap(),
        origin: platevault_model::GroupOrigin::Framing,
        optics: platevault_model::OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
        framing: None,
    }];
    catalog.add_project_sessions(project, revision, &groups, &adds).await.unwrap();
}

/// D-W100: a Closed Project keeps the replaced session; the preview says so and
/// names no successor.
#[tokio::test]
async fn a_correction_preview_says_a_closed_project_keeps_the_replaced_session() {
    let (fx, catalog, held, reference, corrected, correction) = held_split().await;
    let catalog = freeze_project(&fx, catalog, reference.id, false).await;

    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let [consequence] = preview.proposal.project_consequences.as_slice() else {
        panic!("{:?}", preview.proposal.project_consequences);
    };
    assert_eq!(
        (consequence.lifecycle, consequence.outcome, consequence.predecessor_session_id),
        (
            platevault_model::ProjectLifecycle::Closed,
            persistence_library::ProjectOutcome::Kept,
            held.id
        )
    );
    assert_eq!(consequence.successor_session_ids, Vec::<Uuid>::new());
    catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    assert_eq!(held_sessions(&catalog, reference.id).await, BTreeSet::from([held.id]));
}

/// Design matrix 4: an open and an Archived Project hold the session; the open
/// one carries it, the archived one keeps it.
#[tokio::test]
async fn a_preview_names_an_open_and_an_archived_project_apart() {
    let (fx, catalog, held, reference, corrected, correction) = held_split().await;
    let second = hold_in_second_project(&catalog, reference.id, held.id).await;
    let catalog = freeze_project(&fx, catalog, reference.id, true).await;

    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let rows = &preview.proposal.project_consequences;
    let seen: BTreeMap<_, _> = rows.iter().map(|row| (row.project_id, row)).collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let archived = seen[&reference.id];
    assert_eq!(archived.lifecycle, platevault_model::ProjectLifecycle::Archived);
    assert_eq!(archived.outcome, persistence_library::ProjectOutcome::Kept);
    assert_eq!((archived.successor_keys.len(), archived.needs_review), (0, false));
    let open = seen[&second];
    assert_eq!(open.lifecycle, platevault_model::ProjectLifecycle::Open);
    assert_eq!(open.outcome, persistence_library::ProjectOutcome::Carried);
    assert_eq!((open.successor_keys.len(), open.needs_review), (2, true));
    catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    assert_eq!(held_sessions(&catalog, reference.id).await, BTreeSet::from([held.id]));
    assert!(!held_sessions(&catalog, second).await.contains(&held.id));
}

/// Design matrix 6: a session in a panel group reports the panel and the same
/// group.
#[tokio::test]
async fn a_preview_marks_a_panel_group() {
    let (_fx, catalog, _held, reference, corrected, correction) = held_split().await;
    let desired = catalog.project_desired(reference.id).await.unwrap();
    let group_id = desired.groups[0].id;
    catalog
        .set_project_group_panel(reference.id, desired.revision, group_id, true, None)
        .await
        .unwrap();

    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    let [row] = preview.proposal.project_consequences.as_slice() else { panic!("{preview:?}") };
    assert_eq!((row.panel, row.group_id), (true, group_id));
}

/// Design matrix 5: a session no Project holds has no consequences, and the
/// correction still confirms.
#[tokio::test]
async fn a_preview_for_an_unheld_session_has_no_project_consequences() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let corrected = by_name(&assets, "Ha_003.fits").clone();
    let correction = vec![CorrectionInput {
        asset_id: corrected.id,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    }];

    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    assert!(preview.proposal.lineage.is_some());
    assert_eq!(preview.proposal.project_consequences, Vec::new());
    let outcome =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap();
    assert_eq!(outcome.project_consequences, Vec::new());
}

/// Design matrix 8 and review r1 point 6: a plan stored before the field existed
/// still reads, as an empty list; confirming it while a Project holds the
/// session needs a fresh preview.
#[tokio::test]
async fn a_stored_plan_without_consequences_reads_and_is_refused_while_a_project_holds_it() {
    let (fx, catalog, _held, _reference, corrected, correction) = held_split().await;
    let preview =
        catalog.preview_correction(&[expected(&corrected)], &correction, group).await.unwrap();
    assert_eq!(preview.proposal.project_consequences.len(), 1);
    catalog.close().await.unwrap();
    let mut conn = raw_connection(&fx.db).await;
    sqlx::query(
        "UPDATE correction_previews SET proposal = json_remove(proposal, '$.projectConsequences') \
         WHERE id = ?1",
    )
    .bind(preview.id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();

    let stored = catalog.correction_preview(preview.id).await.unwrap();
    assert_eq!(stored.proposal.project_consequences, Vec::new());
    let error =
        catalog.confirm_correction(preview.id, &[expected(&corrected)], group).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error}");
    assert_unconfirmed(&catalog, preview.id, &corrected).await;
}

#[tokio::test]
async fn same_size_preserved_mtime_rewrite_invalidates_reviewed_quality_after_rescan() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"original bytes A");
    fx.write("Ha_002.fits", b"original bytes B");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    catalog.set_quality(&[expected(&assets[0])], Quality::Usable, DiskProbe).await.unwrap();
    catalog.set_quality(&[expected(&assets[1])], Quality::Unusable, DiskProbe).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let unchanged = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(unchanged[0].applicable_quality(), ApplicableQuality::Usable, "positive control");

    for (name, bytes) in
        [("Ha_001.fits", b"rewritten bytesA"), ("Ha_002.fits", b"rewritten bytesB")]
    {
        let source = fx.root.join(name);
        let link = fx.temp.path().join(format!("{name}.link"));
        std::fs::hard_link(&source, &link).unwrap();
        let modified = std::fs::metadata(&source).unwrap().modified().unwrap();
        let before = file_fingerprint(&source).unwrap();
        let file = std::fs::OpenOptions::new().write(true).truncate(true).open(&link).unwrap();
        std::io::Write::write_all(&mut &file, bytes).unwrap();
        file.set_modified(modified).unwrap();
        drop(file);
        assert!(before.equivalent(&file_fingerprint(&source).unwrap()), "stats cannot detect it");
    }
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let rescanned = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(
        rescanned[0].applicable_quality(),
        ApplicableQuality::ChangedContent { previous: Quality::Usable }
    );
    assert_eq!(
        rescanned[1].applicable_quality(),
        ApplicableQuality::ChangedContent { previous: Quality::Unusable }
    );
    assert_eq!(rescanned[0].observation_revision, 2);
}

#[tokio::test]
async fn remap_refuses_mismatch_and_missing_byte_proof_then_verified_copy_keeps_decisions() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one bytes");
    fx.write("Ha_002.fits", b"frame two bytes");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    catalog.set_quality(&[expected(&assets[0])], Quality::Usable, DiskProbe).await.unwrap();
    let location = catalog.location(location.id).await.unwrap();
    let copy = |name: &str, second: &[u8]| {
        let dir = fx.temp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Ha_001.fits"), b"frame one bytes").unwrap();
        std::fs::write(dir.join("Ha_002.fits"), second).unwrap();
        dir
    };
    let bad = copy("Copy-Bad", b"frame TWO bytes");
    let good = copy("Copy-Good", b"frame two bytes");
    let original_tree = tree(&fx.root);
    let stamped = last_verified(&catalog, &assets).await;
    assert!(stamped[0].is_some() && stamped[1].is_none(), "{stamped:?}");

    let review = review_onto(&catalog, &location, &bad).await;
    assert!(review.blocked.iter().any(|block| block.reason == RemapBlockReason::Mismatch));
    let error =
        catalog.apply_remap(review.id, location.decision_revision, DiskProbe).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    assert_eq!(catalog.location(location.id).await.unwrap().path, location.path);
    assert_eq!(last_verified(&catalog, &assets).await, stamped, "a refused remap stamps nothing");

    let away = fx.root.with_extension("offline");
    std::fs::rename(&fx.root, &away).unwrap();
    let review = review_onto(&catalog, &location, &good).await;
    assert!(review.blocked.iter().any(|block| block.reason == RemapBlockReason::NoByteProof));
    let error =
        catalog.apply_remap(review.id, location.decision_revision, DiskProbe).await.unwrap_err();
    assert_eq!(kind(&error), "no_byte_proof");
    let unchanged = catalog.location_assets(location.id).await.unwrap();
    assert!(
        unchanged.iter().zip(&assets).all(|(now, was)| now.id == was.id
            && now.relative_path == was.relative_path
            && now.fingerprint.identity == was.fingerprint.identity),
        "refused remap leaves every asset on the original root"
    );
    assert_eq!(
        catalog.location(location.id).await.unwrap().decision_revision,
        location.decision_revision
    );
    assert_eq!(last_verified(&catalog, &assets).await, stamped, "a refused remap stamps nothing");
    std::fs::rename(&away, &fx.root).unwrap();

    let review = review_onto(&catalog, &location, &good).await;
    assert!(review.blocked.is_empty(), "{:?}", review.blocked);

    // The candidate changes after the review with its stats kept: apply hashes
    // it, refuses, and stamps nothing. The reviewed bytes return.
    let candidate = good.join("Ha_002.fits");
    rewrite_path_same_stat(&candidate, b"frame TWO bytes");
    let error =
        catalog.apply_remap(review.id, location.decision_revision, DiskProbe).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    assert_eq!(last_verified(&catalog, &assets).await, stamped, "a refused remap stamps nothing");
    rewrite_path_same_stat(&candidate, b"frame two bytes");
    let remapped =
        catalog.apply_remap(review.id, location.decision_revision, DiskProbe).await.unwrap();
    assert_eq!(remapped.path, NativePath::from_path(&good));
    let moved = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(
        moved.iter().map(|a| a.id).collect::<Vec<_>>(),
        assets.iter().map(|a| a.id).collect::<Vec<_>>()
    );
    assert_eq!(moved[0].applicable_quality(), ApplicableQuality::Usable, "decision kept");
    // Apply rehashed every asset against its review: each is verified now.
    let verified = last_verified(&catalog, &assets).await;
    assert!(
        verified.iter().zip(&stamped).all(|(now, was)| now.is_some() && now != was),
        "every remapped asset is verified at apply: {verified:?} after {stamped:?}"
    );
    assert_eq!(tree(&fx.root), original_tree, "no source writes");
}

/// Real probe that, at the first root check after `target` was fingerprinted
/// `after` times, replaces `target` with a new file of different bytes at the same
/// size and mtime: the window between hashing a source and committing its effect.
struct ReplacingProbe {
    target: PathBuf,
    bytes: &'static [u8],
    after: usize,
    probed: std::sync::atomic::AtomicUsize,
    replaced: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ReplacingProbe {
    fn new(
        target: PathBuf,
        bytes: &'static [u8],
        after: usize,
    ) -> (Self, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        let replaced = std::sync::Arc::default();
        let probe = Self {
            target,
            bytes,
            after,
            probed: std::sync::atomic::AtomicUsize::new(0),
            replaced: std::sync::Arc::clone(&replaced),
        };
        (probe, replaced)
    }
}

impl SourceProbe for ReplacingProbe {
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
        if path == self.target {
            self.probed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        file_fingerprint(path)
    }
    fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
        if self.probed.load(std::sync::atomic::Ordering::SeqCst) >= self.after
            && !self.replaced.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            replace_same_stat(&self.target, self.bytes);
        }
        folder_identity(&location.path.to_path_buf()?)
    }
}

/// Rename a new file holding `bytes` over `path`, at its size and mtime.
fn replace_same_stat(path: &Path, bytes: &[u8]) {
    let before = file_fingerprint(path).unwrap();
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let staged = path.with_extension("staged");
    std::fs::write(&staged, bytes).unwrap();
    std::fs::File::options().write(true).open(&staged).unwrap().set_modified(modified).unwrap();
    std::fs::rename(&staged, path).unwrap();
    let after = file_fingerprint(path).unwrap();
    assert_eq!((after.size_bytes, after.modified_ns), (before.size_bytes, before.modified_ns));
    assert_ne!(after.identity.file_id, before.identity.file_id, "a new file replaced it");
}

#[tokio::test]
async fn a_decision_on_a_source_replaced_with_equal_stats_after_hashing_binds_nothing() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one bytes");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let stamped = last_verified(&catalog, &assets).await;

    // Hashing probes the source before and after reading it; the root check that
    // follows is the last step before the decision commits.
    let (probe, replaced) = ReplacingProbe::new(fx.root.join("Ha_001.fits"), b"frame ONE bytes", 2);
    let error =
        catalog.set_quality(&[expected(&assets[0])], Quality::Usable, probe).await.unwrap_err();

    assert!(replaced.load(std::sync::atomic::Ordering::SeqCst), "replaced before commit");
    assert_eq!(kind(&error), "identity_conflict", "{error}");
    let unchanged = catalog.asset(assets[0].id).await.unwrap();
    assert_eq!(unchanged.quality, Quality::Unreviewed, "no decision recorded");
    assert_eq!(unchanged.decision_revision, assets[0].decision_revision);
    assert_eq!(unchanged.fingerprint.content_sha256, None, "no digest bound");
    assert_eq!(last_verified(&catalog, &assets).await, stamped, "nothing verified");
}

#[tokio::test]
async fn a_remap_onto_a_candidate_replaced_with_equal_stats_after_hashing_moves_nothing() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one bytes");
    fx.write("Ha_002.fits", b"frame two bytes");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let location = catalog.location(location.id).await.unwrap();
    let copy = fx.temp.path().join("Copy");
    std::fs::create_dir_all(&copy).unwrap();
    for name in ["Ha_001.fits", "Ha_002.fits"] {
        std::fs::copy(fx.root.join(name), copy.join(name)).unwrap();
    }
    let review = review_onto(&catalog, &location, &copy).await;
    assert!(review.blocked.is_empty(), "{:?}", review.blocked);
    let stamped = last_verified(&catalog, &assets).await;

    // Apply fingerprints and hashes the candidate, then rechecks the candidate
    // root last before the stale-root search and the commit.
    let (probe, replaced) = ReplacingProbe::new(copy.join("Ha_002.fits"), b"frame TWO bytes", 1);
    let error =
        catalog.apply_remap(review.id, location.decision_revision, probe).await.unwrap_err();

    assert!(replaced.load(std::sync::atomic::Ordering::SeqCst), "replaced before commit");
    assert_eq!(kind(&error), "identity_conflict", "{error}");
    let current = catalog.location(location.id).await.unwrap();
    assert_eq!(current.path, location.path, "the root is not remapped");
    assert_eq!(current.decision_revision, location.decision_revision);
    let unchanged = catalog.location_assets(location.id).await.unwrap();
    assert!(
        unchanged.iter().zip(&assets).all(|(now, was)| now.id == was.id
            && now.relative_path == was.relative_path
            && now.fingerprint == was.fingerprint),
        "every asset keeps its original fingerprint and no digest is bound"
    );
    assert_eq!(last_verified(&catalog, &assets).await, stamped, "a refused remap stamps nothing");
}
