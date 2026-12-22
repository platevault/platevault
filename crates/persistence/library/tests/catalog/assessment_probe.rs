// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn seed_facts_are_recorded_without_adoption_and_suggestions_credit_no_coverage() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one");
    fx.write("Ha_002.fits", b"frame two");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };

    let mut user = seed.clone();
    user.provenance = Provenance::User;
    assert_eq!(kind(&catalog.record_seed_target(&user).await.unwrap_err()), "invalid_input");
    assert!(catalog.list_targets(0, 0).await.unwrap().is_empty(), "refusal writes nothing");
    let recorded = catalog.record_seed_target(&seed).await.unwrap();
    assert_eq!(recorded.decision_revision, 1);
    assert_eq!(catalog.record_seed_target(&seed).await.unwrap().decision_revision, 1, "idempotent");

    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let assessed = assessment(&catalog, session.id).await;
    let alias = EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true };
    let suggestion = |evidence: Vec<EvidenceItem>| SuggestedAssociation {
        expected_target_generation: None,
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        kind: AssociationKind::Target,
        subject_id: Some(seed.id),
        state: AssociationState::Suggested,
        evidence,
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: assessed.observations.clone(),
        expected_decisions: assessed.decisions.clone(),
        expected_observation_revisions: assessed.sequences.clone(),
    };
    catalog.record_suggestions(&[suggestion(vec![alias.clone()])]).await.unwrap();
    let label_only = catalog.target_coverage(seed.id).await.unwrap();
    assert!(label_only.contributions.is_empty(), "an agreeing label alone does not count");
    let coordinates = EvidenceItem::Footprint { overlap: 1.0, qualified: true };
    catalog.record_suggestions(&[suggestion(vec![alias, coordinates])]).await.unwrap();
    // D-W124: coverage follows the session's current Target, not the stored
    // row. These frames have no pointing, so no Target holds them.
    let coverage = catalog.target_coverage(seed.id).await.unwrap();
    assert!(coverage.contributions.is_empty(), "a stored suggestion never credits coverage");
    let _ = &location;
    let associations = catalog.associations(session.id).await.unwrap();
    assert_eq!(associations[0].state, AssociationState::Suggested, "never auto-confirmed");
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let listed = reopened.list_targets(0, 0).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].candidate.provenance, Provenance::Seed { dataset: "bundled-seed".into() });
    let mut refreshed = seed.clone();
    refreshed.common_name = Some("North America Nebula".into());
    assert_eq!(reopened.record_seed_target(&refreshed).await.unwrap().decision_revision, 2);

    let mut adopted = refreshed.clone();
    adopted.provenance = Provenance::User;
    adopted.common_name = Some("My North America".into());
    reopened.save_target(&adopted, Some(2)).await.unwrap();
    let kept = reopened.record_seed_target(&seed).await.unwrap();
    assert_eq!(kept.candidate.provenance, Provenance::User, "user record never overwritten");
    assert_eq!(kept.candidate.common_name.as_deref(), Some("My North America"));
    assert_eq!(kept.decision_revision, 3);
}

#[tokio::test]
async fn stale_assessment_of_same_grouping_revision_is_refused_and_confirmation_kept() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"OBJECT = 'NGC 7000'");
    fx.write("Ha_002.fits", b"OBJECT = 'NGC 7000' second");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    let equipment = saved_equipment(&catalog).await;
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let assessed = assessment(&catalog, session.id).await;
    let qualified = vec![
        EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
        EvidenceItem::Footprint { overlap: 1.0, qualified: true },
    ];
    let suggest = |kind, subject, basis: &Assessed| SuggestedAssociation {
        expected_target_generation: None,
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        kind,
        subject_id: Some(subject),
        state: AssociationState::Suggested,
        evidence: qualified.clone(),
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: basis.observations.clone(),
        expected_decisions: basis.decisions.clone(),
        expected_observation_revisions: basis.sequences.clone(),
    };

    // The header changes on disk; capture identity and grouping revision stay the same.
    let path = fx.root.join("Ha_001.fits");
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, b"OBJECT = 'M 31' rewritten header").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified + std::time::Duration::from_secs(5))
        .unwrap();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let mut files = vec![fx.scan_file("Ha_001.fits"), fx.scan_file("Ha_002.fits")];
    files[0].metadata.object = Some("M 31".into());
    let root = DiskProbe.root_identity(&location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let after = catalog.session(session.id).await.unwrap().summary.session;
    assert_eq!(after.grouping_revision, session.grouping_revision, "same grouping revision");
    assert_eq!(
        catalog.session(session.id).await.unwrap().summary.successors,
        [] as [uuid::Uuid; 0]
    );

    let fresh = assessment(&catalog, session.id).await;
    let stale = catalog
        .record_suggestions(&[
            suggest(AssociationKind::Equipment, equipment.id, &fresh),
            suggest(AssociationKind::Target, seed.id, &assessed),
        ])
        .await
        .unwrap_err();
    assert_eq!(kind(&stale), "conflict");
    assert!(catalog.associations(session.id).await.unwrap().is_empty(), "all or nothing");
    assert!(catalog.target_coverage(seed.id).await.unwrap().contributions.is_empty());

    let mut partial = fresh.clone();
    partial.observations.pop_first();
    let missing_member = catalog
        .record_suggestions(&[suggest(AssociationKind::Target, seed.id, &partial)])
        .await
        .unwrap_err();
    assert_eq!(kind(&missing_member), "conflict");

    let recorded = catalog
        .record_suggestions(&[suggest(AssociationKind::Target, seed.id, &fresh)])
        .await
        .unwrap();
    assert_eq!(recorded[0].observation_basis, fresh.observations);
    assert_eq!(recorded[0].state, AssociationState::Suggested);
    // D-W124: a stored suggestion never credits coverage; these frames have
    // no pointing, so the session has no current Target.
    assert!(catalog.target_coverage(seed.id).await.unwrap().contributions.is_empty());

    let current = catalog.session(session.id).await.unwrap().summary.session;
    let confirmed = catalog.associate_target(&[expected_session(&current)], seed.id).await.unwrap();
    let other = catalog.save_target(&target("IC 5070", "ic 5070"), None).await.unwrap();
    let kept = catalog
        .record_suggestions(&[suggest(AssociationKind::Target, other.candidate.id, &fresh)])
        .await
        .unwrap();
    assert_eq!(kept[0].state, AssociationState::Confirmed);
    assert_eq!(kept[0].subject_id, Some(seed.id));
    let stored = catalog.associations(session.id).await.unwrap();
    assert_eq!(
        stored[0].decision_revision, confirmed[0].decision_revision,
        "confirmation untouched"
    );
    assert_eq!(stored[0].subject_id, Some(seed.id));
}

#[tokio::test]
async fn stale_assessment_after_correction_or_metadata_only_observation_is_refused() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one");
    fx.write("Ha_002.fits", b"frame two");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let suggest = |basis: &Assessed| SuggestedAssociation {
        expected_target_generation: None,
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        kind: AssociationKind::Target,
        subject_id: Some(seed.id),
        state: AssociationState::Suggested,
        evidence: vec![
            EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
            EvidenceItem::Footprint { overlap: 1.0, qualified: true },
        ],
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: basis.observations.clone(),
        expected_decisions: basis.decisions.clone(),
        expected_observation_revisions: basis.sequences.clone(),
    };
    let assessed = assessment(&catalog, session.id).await;

    // A catalog OBJECT correction changes effective evidence, not capture identity.
    let asset = catalog.session(session.id).await.unwrap().assets[0].clone();
    let correction = CorrectionInput {
        asset_id: asset.id,
        field: "object".into(),
        value: serde_json::json!("M 31"),
    };
    catalog.apply_correction_and_regroup(&[expected(&asset)], &[correction], group).await.unwrap();
    let detail = catalog.session(session.id).await.unwrap();
    assert_eq!(detail.summary.session.grouping_revision, session.grouping_revision);
    assert_eq!(detail.summary.successors, [] as [uuid::Uuid; 0]);
    let corrected = assessment(&catalog, session.id).await;
    assert_eq!(corrected.observations, assessed.observations, "fingerprints cannot detect it");
    let error = catalog.record_suggestions(&[suggest(&assessed)]).await.unwrap_err();
    assert_eq!(kind(&error), "conflict");
    assert!(catalog.associations(session.id).await.unwrap().is_empty());

    // Same bytes, newly recorded header evidence: only the observation sequence moves.
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let mut files = vec![fx.scan_file("Ha_001.fits"), fx.scan_file("Ha_002.fits")];
    files[1].metadata.ra_deg = Some(314.7);
    let root = DiskProbe.root_identity(&location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let observed = assessment(&catalog, session.id).await;
    assert_eq!(observed.observations, corrected.observations);
    assert_ne!(observed.sequences, corrected.sequences);
    let error = catalog.record_suggestions(&[suggest(&corrected)]).await.unwrap_err();
    assert_eq!(kind(&error), "conflict");
    assert!(catalog.associations(session.id).await.unwrap().is_empty());

    let recorded = catalog.record_suggestions(&[suggest(&observed)]).await.unwrap();
    assert_eq!(recorded[0].state, AssociationState::Suggested);
    assert_eq!(recorded[0].observation_basis, observed.observations);
}

#[tokio::test]
async fn catalog_correction_invalidates_inferred_suggestions_but_keeps_confirmations() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"OBJECT = 'NGC 7000' one");
    fx.write("Ha_002.fits", b"OBJECT = 'NGC 7000' two");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    let equipment = saved_equipment(&catalog).await;
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let confirmed =
        catalog.confirm_equipment(&[expected_session(&session)], equipment.id).await.unwrap();
    let session = catalog.session(session.id).await.unwrap().summary.session;
    let assessed = assessment(&catalog, session.id).await;
    let suggestion = SuggestedAssociation {
        expected_target_generation: None,
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        kind: AssociationKind::Target,
        subject_id: Some(seed.id),
        state: AssociationState::Suggested,
        evidence: vec![
            EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
            EvidenceItem::Footprint { overlap: 1.0, qualified: true },
        ],
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: assessed.observations.clone(),
        expected_decisions: assessed.decisions.clone(),
        expected_observation_revisions: assessed.sequences.clone(),
    };
    catalog.record_suggestions(std::slice::from_ref(&suggestion)).await.unwrap();
    let counted = |coverage: platevault_model::TargetCoverage| -> f64 {
        coverage.contributions.iter().map(|c| c.captured_seconds).sum()
    };
    // D-W124: a stored suggestion never credits coverage (no pointing here).
    assert!(counted(catalog.target_coverage(seed.id).await.unwrap()).abs() < 1e-9);

    // OBJECT is outside capture identity: same session, same grouping revision.
    let asset = catalog.session(session.id).await.unwrap().assets[0].clone();
    let correction = CorrectionInput {
        asset_id: asset.id,
        field: "object".into(),
        value: serde_json::json!("M 31"),
    };
    let outcome = catalog
        .apply_correction_and_regroup(&[expected(&asset)], &[correction], group)
        .await
        .unwrap();
    assert!(outcome.lineage.is_none(), "no regroup");
    let detail = catalog.session(session.id).await.unwrap();
    assert_eq!(detail.summary.session.grouping_revision, session.grouping_revision);

    let by_kind = |kind| detail.associations.iter().find(|a| a.kind == kind).unwrap().clone();
    let inferred = by_kind(AssociationKind::Target);
    assert_eq!(inferred.state, AssociationState::NeedsReview, "stale inference not trusted");
    assert_eq!(inferred.subject_id, Some(seed.id), "evidence history retained");
    let stale_total = counted(catalog.target_coverage(seed.id).await.unwrap());
    assert!(stale_total.abs() < 1e-9, "coverage no longer counts it: {stale_total}");
    let manual = by_kind(AssociationKind::Equipment);
    assert_eq!(manual.state, AssociationState::Confirmed);
    assert_eq!(manual.decision_revision, confirmed[0].decision_revision, "confirmation untouched");
    let error = catalog.record_suggestions(&[suggestion]).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "pre-correction assessment refused");
    assert_eq!(tree(&fx.root), before, "catalog-only correction");
}

#[tokio::test]
async fn changed_observation_in_scan_batch_invalidates_inferred_suggestions_atomically() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"OBJECT = 'NGC 7000' one");
    fx.write("Ha_002.fits", b"OBJECT = 'NGC 7000' two");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    let equipment = saved_equipment(&catalog).await;
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let confirmed =
        catalog.confirm_equipment(&[expected_session(&session)], equipment.id).await.unwrap();
    let session = catalog.session(session.id).await.unwrap().summary.session;
    let assessed = assessment(&catalog, session.id).await;
    let suggestion = SuggestedAssociation {
        expected_target_generation: None,
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        kind: AssociationKind::Target,
        subject_id: Some(seed.id),
        state: AssociationState::Suggested,
        evidence: vec![
            EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
            EvidenceItem::Footprint { overlap: 1.0, qualified: true },
        ],
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: assessed.observations,
        expected_decisions: assessed.decisions,
        expected_observation_revisions: assessed.sequences,
    };
    catalog.record_suggestions(&[suggestion]).await.unwrap();
    let total = |coverage: platevault_model::TargetCoverage| -> f64 {
        coverage.contributions.iter().map(|c| c.captured_seconds).sum()
    };
    // D-W124: a stored suggestion never credits coverage (no pointing here).
    assert!(total(catalog.target_coverage(seed.id).await.unwrap()).abs() < 1e-9);

    // An unchanged rescan batch keeps the assessment.
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    let unchanged = ScanBatch { files: vec![fx.scan_file("Ha_002.fits")], ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &unchanged, group).await.unwrap();
    let kept = catalog.associations(session.id).await.unwrap();
    let target_of = |list: &[Association]| {
        list.iter().find(|a| a.kind == AssociationKind::Target).unwrap().clone()
    };
    assert_eq!(target_of(&kept).state, AssociationState::Suggested, "positive control");

    // The next batch observes a changed header; no new assessment is supplied.
    let mut changed = fx.scan_file("Ha_001.fits");
    changed.metadata.object = Some("M 31".into());
    let batch = ScanBatch { files: vec![changed], ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let detail = catalog.session(session.id).await.unwrap();
    assert_eq!(detail.summary.session.grouping_revision, session.grouping_revision);
    let inferred = target_of(&detail.associations);
    assert_eq!(inferred.state, AssociationState::NeedsReview);
    assert_eq!(inferred.subject_id, Some(seed.id), "evidence history retained");
    let stale = total(catalog.target_coverage(seed.id).await.unwrap());
    assert!(stale.abs() < 1e-9, "stale inference no longer counts: {stale}");
    let manual = detail.associations.iter().find(|a| a.kind == AssociationKind::Equipment).unwrap();
    assert_eq!(manual.state, AssociationState::Confirmed);
    assert_eq!(manual.decision_revision, confirmed[0].decision_revision);
}

#[tokio::test]
async fn new_member_joining_assessed_session_invalidates_inferred_suggestion() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"OBJECT = 'NGC 7000' one");
    fx.write("Ha_002.fits", b"OBJECT = 'NGC 7000' two");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    let equipment = saved_equipment(&catalog).await;
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let confirmed =
        catalog.confirm_equipment(&[expected_session(&session)], equipment.id).await.unwrap();
    let session = catalog.session(session.id).await.unwrap().summary.session;
    let assessed = assessment(&catalog, session.id).await;
    let suggestion = SuggestedAssociation {
        expected_target_generation: None,
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        kind: AssociationKind::Target,
        subject_id: Some(seed.id),
        state: AssociationState::Suggested,
        evidence: vec![
            EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
            EvidenceItem::Footprint { overlap: 1.0, qualified: true },
        ],
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: assessed.observations,
        expected_decisions: assessed.decisions,
        expected_observation_revisions: assessed.sequences,
    };
    catalog.record_suggestions(&[suggestion]).await.unwrap();

    // A third frame with the same capture key but another OBJECT joins the session.
    fx.write("Ha_003.fits", b"OBJECT = 'M 31' three");
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    let mut joining = fx.scan_file("Ha_003.fits");
    joining.metadata.object = Some("M 31".into());
    let batch = ScanBatch { files: vec![joining], ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let detail = catalog.session(session.id).await.unwrap();
    assert_eq!(detail.summary.session.asset_ids.len(), 3, "same session grew");
    let inferred = detail.associations.iter().find(|a| a.kind == AssociationKind::Target).unwrap();
    assert_eq!(inferred.state, AssociationState::NeedsReview, "new member was never assessed");
    let total: f64 = catalog
        .target_coverage(seed.id)
        .await
        .unwrap()
        .contributions
        .iter()
        .map(|contribution| contribution.captured_seconds)
        .sum();
    assert!(total.abs() < 1e-9, "no coverage from an old assessment: {total}");
    let manual = detail.associations.iter().find(|a| a.kind == AssociationKind::Equipment).unwrap();
    assert_eq!(manual.state, AssociationState::Confirmed, "explicit confirmation kept");
    assert_eq!(manual.decision_revision, confirmed[0].decision_revision);
}

#[tokio::test]
async fn failed_subtree_retry_reports_unreadable_scope_and_keeps_location_available() {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"frame one");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["night1/Ha_001.fits"]).await;
    let missing = NativePath::from_path(Path::new("night9"));

    let operation = catalog.retry_scope(location.id, missing.clone()).await.unwrap();
    let failed = catalog
        .abort_scan(operation.id, ScanState::Failed, "night9: No such file or directory")
        .await
        .unwrap();
    assert_eq!(failed.state, ScanState::Failed);
    let issue = failed.issues.iter().find(|issue| issue.relative_path == missing).unwrap();
    assert_eq!(issue.availability, Availability::Unreadable, "failed scope is not available");
    assert!(failed.incomplete_scopes.contains(&missing));
    assert_eq!(failed.complete_scopes, [] as [platevault_model::NativePath; 0]);
    let after = catalog.location(location.id).await.unwrap();
    assert_eq!(after.availability, Availability::Available, "root location state unchanged");
    assert!(catalog.location_failure(location.id).await.unwrap().is_none());
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(assets[0].availability, Availability::Available, "no Missing claim");

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let canceled =
        catalog.abort_scan(operation.id, ScanState::Canceled, "canceled by user").await.unwrap();
    let issue = canceled.issues.iter().find(|issue| issue.reason == "canceled by user").unwrap();
    assert_eq!(issue.availability, Availability::Available, "cancellation is not a file failure");

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let offline = catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
    let issue = offline.issues.iter().find(|issue| issue.reason == "volume gone").unwrap();
    assert_eq!(issue.availability, Availability::Offline, "known location failure preserved");
}

/// Recorded capabilities of a case- and normalization-insensitive volume.
fn insensitive_volume() -> VolumeIdentity {
    VolumeIdentity {
        case: PathSensitivity::Insensitive,
        normalization: PathSensitivity::Insensitive,
        ..volume()
    }
}

/// Real no-follow probe reporting the insensitive volume's recorded capabilities.
struct InsensitiveProbe;

impl SourceProbe for InsensitiveProbe {
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
        let mut fingerprint = file_fingerprint(path)?;
        fingerprint.identity.volume = insensitive_volume();
        Ok(fingerprint)
    }
    fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
        let mut identity = folder_identity(&location.path.to_path_buf()?)?;
        identity.volume = insensitive_volume();
        Ok(identity)
    }
}

async fn register_insensitive(catalog: &Catalog, fx: &Fixture) -> Location {
    let mut registration = fx.registration();
    registration.identity.volume = insensitive_volume();
    catalog.register_location(&registration).await.unwrap()
}

async fn scan_files(catalog: &Catalog, location: &Location, files: Vec<ScanFile>) -> ScanOperation {
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = InsensitiveProbe.root_identity(location).unwrap();
    let batch = ScanBatch { files: files.clone(), ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| InsensitiveProbe.root_identity(location),
            group,
        )
        .await
        .unwrap()
}

fn insensitive_file(fx: &Fixture, relative: &str) -> ScanFile {
    let mut file = fx.scan_file(relative);
    file.fingerprint.identity.volume = insensitive_volume();
    file
}

#[tokio::test]
async fn reviewed_case_variant_same_stat_rewrite_is_rehashed_and_invalidated() {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"original bytes A");
    fx.write("night1/Ha_002.fits", b"original bytes B");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = register_insensitive(&catalog, &fx).await;
    let files = ["night1/Ha_001.fits", "night1/Ha_002.fits"];
    scan_files(&catalog, &location, files.iter().map(|name| insensitive_file(&fx, name)).collect())
        .await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let expected: Vec<_> = assets.iter().map(expected).collect();
    catalog.set_quality(&expected, Quality::Usable, InsensitiveProbe).await.unwrap();

    for name in ["Ha_001.fits", "Ha_002.fits"] {
        let upper = name.to_uppercase().replace(".FITS", ".fits");
        std::fs::rename(fx.root.join("night1").join(name), fx.root.join("night1").join(upper))
            .unwrap();
    }
    let rewritten = fx.root.join("night1/HA_001.fits");
    let before = file_fingerprint(&rewritten).unwrap();
    let modified = std::fs::metadata(&rewritten).unwrap().modified().unwrap();
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(&rewritten).unwrap();
    std::io::Write::write_all(&mut &file, b"rewritten bytesA").unwrap();
    file.set_modified(modified).unwrap();
    drop(file);
    assert!(before.equivalent(&file_fingerprint(&rewritten).unwrap()), "stats cannot detect it");

    // The progressive batch is the first and only delivery of the variant spelling;
    // the decision must already be invalidated when it commits.
    let variants: Vec<ScanFile> = ["night1/HA_001.fits", "night1/HA_002.fits"]
        .iter()
        .map(|name| insensitive_file(&fx, name))
        .collect();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = InsensitiveProbe.root_identity(&location).unwrap();
    let batch = ScanBatch { files: variants, ..ScanBatch::default() };
    let status = catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    assert!(status.issues.is_empty(), "{:?}", status.issues);
    let rescanned = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(rescanned.len(), 2, "variant spelling reuses the asset identity");
    let changed =
        rescanned.iter().find(|asset| asset.id == by_name(&assets, "Ha_001.fits").id).unwrap();
    assert_eq!(changed.relative_path, NativePath::from_path(Path::new("night1/HA_001.fits")));
    assert_eq!(
        changed.applicable_quality(),
        ApplicableQuality::ChangedContent { previous: Quality::Usable }
    );
    assert_eq!(changed.fingerprint.content_sha256, Some(sha_of(&rewritten)));
    let kept =
        rescanned.iter().find(|asset| asset.id == by_name(&assets, "Ha_002.fits").id).unwrap();
    assert_eq!(
        kept.applicable_quality(),
        ApplicableQuality::Usable,
        "unchanged bytes keep the decision"
    );
}

/// Same size and nanosecond mtime; the file id is the only identity evidence.
fn variant_file(relative: &str, file_id: Option<&str>) -> ScanFile {
    ScanFile {
        relative_path: NativePath::from_path(Path::new(relative)),
        fingerprint: ObservationFingerprint {
            identity: FileIdentity {
                volume: insensitive_volume(),
                file_id: file_id.map(str::to_owned),
            },
            size_bytes: 2880,
            modified_ns: 1_759_000_000_123_456_789,
            content_sha256: None,
        },
        format: ImageFormat::Fits,
        metadata: metadata_for(relative),
    }
}

#[tokio::test]
async fn case_variant_without_qualified_file_identity_is_refused_without_adoption_or_absence() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = register_insensitive(&catalog, &fx).await;
    scan_files(
        &catalog,
        &location,
        vec![variant_file("Frame.fits", None), variant_file("FRAME.fits", None)],
    )
    .await;
    let before = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(before.len(), 2);

    let operation = scan_files(&catalog, &location, vec![variant_file("frame.fits", None)]).await;
    assert_eq!(operation.state, ScanState::Partial);
    assert!(operation
        .issues
        .iter()
        .any(|issue| issue.availability == Availability::IdentityConflict
            && issue.reason.contains("without qualified file identity")));
    let after = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(after.len(), 2, "no third record and no adoption");
    for asset in &after {
        assert_eq!(asset.availability, Availability::IdentityConflict, "never Missing");
        let prior = before.iter().find(|prior| prior.id == asset.id).unwrap();
        assert_eq!(asset.relative_path, prior.relative_path);
        assert_eq!(asset.fingerprint, prior.fingerprint);
    }
}

#[tokio::test]
async fn case_equivalent_different_file_with_distinct_qualified_id_is_never_adopted() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = register_insensitive(&catalog, &fx).await;
    scan_files(&catalog, &location, vec![variant_file("Frame.fits", Some("11"))]).await;
    let before = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(before.len(), 1);
    let old = before[0].clone();

    let operation =
        scan_files(&catalog, &location, vec![variant_file("FRAME.fits", Some("12"))]).await;
    assert_eq!(operation.state, ScanState::Partial, "uncertain old variant scope");
    assert!(operation.incomplete_scopes.contains(&old.relative_path));
    let after = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(after.len(), 2, "different file identity creates a separate record");
    let kept = after.iter().find(|asset| asset.id == old.id).unwrap();
    assert_eq!(kept.relative_path, old.relative_path);
    assert_eq!(kept.fingerprint.identity.file_id.as_deref(), Some("11"));
    assert_eq!(kept.observation_revision, old.observation_revision);
    assert_eq!(kept.availability, Availability::Available, "not Missing");
    let added = after.iter().find(|asset| asset.id != old.id).unwrap();
    assert_eq!(added.relative_path, NativePath::from_path(Path::new("FRAME.fits")));
    assert_eq!(added.fingerprint.identity.file_id.as_deref(), Some("12"));

    let renamed =
        scan_files(&catalog, &location, vec![variant_file("frame.fits", Some("11"))]).await;
    assert!(renamed.issues.is_empty(), "{:?}", renamed.issues);
    let adopted = catalog.asset(old.id).await.unwrap();
    assert_eq!(adopted.relative_path, NativePath::from_path(Path::new("frame.fits")));
    assert_eq!(catalog.location_assets(location.id).await.unwrap().len(), 2);
}

#[tokio::test]
async fn target_generation_advances_only_with_committed_target_writes_and_survives_restart() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.target_generation().await.unwrap(), 0);
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    assert_eq!(catalog.target_generation().await.unwrap(), 1);
    catalog.record_seed_target(&seed).await.unwrap();
    assert_eq!(catalog.target_generation().await.unwrap(), 1, "no-op seed fact");

    let mut edited = seed.clone();
    edited.provenance = Provenance::User;
    let stale = catalog.save_target(&edited, Some(7)).await.unwrap_err();
    assert_eq!(kind(&stale), "conflict");
    assert_eq!(catalog.target_generation().await.unwrap(), 1, "refused write");
    let duplicate = catalog.save_target(&edited, None).await.unwrap_err();
    assert_eq!(kind(&duplicate), "conflict");
    assert_eq!(catalog.target_generation().await.unwrap(), 1);

    catalog.save_target(&edited, Some(1)).await.unwrap();
    assert_eq!(catalog.target_generation().await.unwrap(), 2);
    catalog.record_seed_target(&seed).await.unwrap();
    assert_eq!(catalog.target_generation().await.unwrap(), 2, "user record kept");
    catalog.save_target(&target("IC 5070", "ic 5070"), None).await.unwrap();
    assert_eq!(catalog.target_generation().await.unwrap(), 3);
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(reopened.target_generation().await.unwrap(), 3, "restart persists");
    assert_eq!(reopened.list_targets(0, 0).await.unwrap().len(), 2);
}

#[tokio::test]
async fn overlapping_roots_on_the_same_volume_are_refused() {
    let fx = Fixture::new();
    std::fs::create_dir_all(fx.root.join("night1")).unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    catalog.register_location(&fx.registration()).await.unwrap();
    for path in [fx.root.clone(), fx.root.join("night1"), fx.root.parent().unwrap().to_path_buf()] {
        let registration = LocationRegistration {
            name: "overlap".into(),
            path: NativePath::from_path(&path),
            role: LocationRole::Calibration,
            identity: folder_identity(&path).unwrap(),
            volume_kind: VolumeKind::Local,
        };
        let error = catalog.register_location(&registration).await.unwrap_err();
        assert_eq!(kind(&error), "identity_conflict", "{}", path.display());
    }
    assert_eq!(catalog.list_locations().await.unwrap().len(), 1);
}

fn inheritance_conflict(association: &Association) -> bool {
    association.state == AssociationState::NeedsReview
        && association.provenance
            == Provenance::Inferred { rule: "regroup-confirmation-inheritance".into() }
        && matches!(association.evidence.as_slice(), [EvidenceItem::Conflict { .. }])
}

#[tokio::test]
async fn inherited_confirmation_conflicts_survive_automatic_rescans_and_regroups() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "OIII_001.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let ids: Vec<Uuid> = sessions.iter().map(|summary| summary.session.id).collect();
    assert_eq!(catalog.list_session_ids(&SessionQuery::default()).await.unwrap(), ids);
    let ha = sessions.iter().find(|s| s.session.asset_ids.len() == 2).unwrap().session.clone();
    let oiii = sessions.iter().find(|s| s.session.asset_ids.len() == 1).unwrap().session.clone();
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let ic = catalog.save_target(&target("IC 5070", "ic 5070"), None).await.unwrap();
    let equipment = saved_equipment(&catalog).await;
    catalog.associate_target(&[expected_session(&ha)], ngc.candidate.id).await.unwrap();
    catalog.associate_target(&[expected_session(&oiii)], ic.candidate.id).await.unwrap();
    let ha = catalog.session(ha.id).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session(&ha)], equipment.id).await.unwrap();

    // Correcting the OIII frame to Ha merges frames the user confirmed as two
    // different targets, and frames with and without an equipment confirmation.
    let assets = catalog.location_assets(location.id).await.unwrap();
    let moved = by_name(&assets, "OIII_001.fits").clone();
    let correction =
        vec![CorrectionInput { asset_id: moved.id, field: "filter".into(), value: "Ha".into() }];
    let outcome = catalog
        .apply_correction_and_regroup(&[expected(&moved)], &correction, group)
        .await
        .unwrap();
    let merged = outcome.sessions[0].id;
    let pending = catalog.associations(merged).await.unwrap();
    assert_eq!(pending.len(), 2, "{pending:?}");
    assert!(pending.iter().all(inheritance_conflict), "{pending:?}");

    // An unchanged rescan and its automatic assessments keep both review conflicts.
    let files: Vec<ScanFile> = names.iter().map(|name| fx.scan_file(name)).collect();
    rescan_files(&catalog, &location, files.clone()).await;
    let current = catalog.session(merged).await.unwrap().summary.session;
    let assessed = assessment(&catalog, merged).await;
    let suggest = |kind, subject| SuggestedAssociation {
        expected_target_generation: None,
        session_id: merged,
        grouping_revision: current.grouping_revision,
        kind,
        subject_id: Some(subject),
        state: AssociationState::Suggested,
        evidence: vec![
            EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
            EvidenceItem::Footprint { overlap: 1.0, qualified: true },
        ],
        provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
        expected_observations: assessed.observations.clone(),
        expected_decisions: assessed.decisions.clone(),
        expected_observation_revisions: assessed.sequences.clone(),
    };
    catalog
        .record_suggestions(&[
            suggest(AssociationKind::Target, ngc.candidate.id),
            suggest(AssociationKind::Equipment, equipment.id),
        ])
        .await
        .unwrap();
    let kept = catalog.associations(merged).await.unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(inheritance_conflict), "automatic rows never replace them: {kept:?}");
    for target in [ngc.candidate.id, ic.candidate.id] {
        let coverage = catalog.target_coverage(target).await.unwrap();
        assert!(coverage.contributions.is_empty(), "frames under review never count");
    }

    // A rescan that moves one frame out regroups the merged session; every
    // successor still waits for the user's review.
    let mut regrouped = files;
    regrouped[1].metadata.filter = Some("OIII".into());
    rescan_files(&catalog, &location, regrouped).await;
    let successors = catalog.session(merged).await.unwrap().summary.successors;
    assert_eq!(successors.len(), 2, "merged session superseded");
    for successor in successors {
        let associations = catalog.associations(successor).await.unwrap();
        assert_eq!(associations.len(), 2, "{associations:?}");
        assert!(associations.iter().all(inheritance_conflict), "{associations:?}");
    }
    assert_eq!(tree(&fx.root), before, "headers unchanged");
}

/// Regroup keeps a shared confirmation but inherits the recorded snapshot only
/// when every predecessor recorded the same one; otherwise history is unknown.
#[tokio::test]
async fn regroup_inherits_the_recorded_association_only_when_predecessors_agree() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "OIII_001.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let ha = sessions.iter().find(|s| s.session.asset_ids.len() == 2).unwrap().session.clone();
    let oiii = sessions.iter().find(|s| s.session.asset_ids.len() == 1).unwrap().session.clone();
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let ic = catalog.save_target(&target("IC 5070", "ic 5070"), None).await.unwrap();

    // The Ha session had recorded IC 5070; the OIII session recorded nothing.
    let assessed = assessment(&catalog, ha.id).await;
    catalog
        .record_suggestions(&[SuggestedAssociation {
            session_id: ha.id,
            grouping_revision: ha.grouping_revision,
            kind: AssociationKind::Target,
            subject_id: Some(ic.candidate.id),
            state: AssociationState::Suggested,
            evidence: vec![EvidenceItem::Alias { normalized: "ic 5070".into(), agrees: true }],
            provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
            expected_observations: assessed.observations.clone(),
            expected_decisions: assessed.decisions.clone(),
            expected_observation_revisions: assessed.sequences.clone(),
            expected_target_generation: None,
        }])
        .await
        .unwrap();
    let ha = catalog.session(ha.id).await.unwrap().summary.session;
    catalog.associate_target(&[expected_session(&ha)], ngc.candidate.id).await.unwrap();
    catalog.associate_target(&[expected_session(&oiii)], ngc.candidate.id).await.unwrap();

    let assets = catalog.location_assets(location.id).await.unwrap();
    let moved = by_name(&assets, "OIII_001.fits").clone();
    let correction =
        vec![CorrectionInput { asset_id: moved.id, field: "filter".into(), value: "Ha".into() }];
    let outcome = catalog
        .apply_correction_and_regroup(&[expected(&moved)], &correction, group)
        .await
        .unwrap();
    let merged = catalog.session(outcome.sessions[0].id).await.unwrap();
    let target_row =
        merged.associations.iter().find(|a| a.kind == AssociationKind::Target).unwrap();
    assert_eq!(target_row.state, AssociationState::Confirmed);
    assert_eq!(target_row.subject_id, Some(ngc.candidate.id));
    assert!(target_row.recorded.is_none(), "mixed history is not inherited: {target_row:?}");
}
