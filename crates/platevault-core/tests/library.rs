#[cfg(unix)]
#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use persistence_library::{SessionFilter, SessionMember, SessionQuery};
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::targets::TargetQuery;
use platevault_core::*;
use scan_support::{scan_to_end, ScanWatch, PATIENCE};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use uuid::Uuid;

#[tokio::test]
async fn real_composed_library_preserves_sources_quality_and_restart() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let fits = root.join("light.fits");
    let xisf = root.join("light.xisf");
    let fields = [
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'Ha'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-09-18T22:00:00Z'"),
        ("OBJECT", "'M31'"),
        ("RA", "10.684708"),
        ("DEC", "41.26875"),
        ("FOCALLEN", "1"),
        ("XPIXSZ", "3.76"),
    ];
    support::fits(&fits, &fields).unwrap();
    support::xisf(&xisf, &fields).unwrap();
    let originals = [support::digest(&fits), support::digest(&xisf)];
    let database = temp.path().join("library.sqlite");
    let library = Library::open(&database, None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(
        library.catalog().location_assets(location.id).await.unwrap(),
        [] as [platevault_core::Asset; 0]
    );
    let watch = ScanWatch::new(&library);
    let started = library.start_scan(location.id, None).await.unwrap();
    assert_eq!(started.state, ScanState::Running);
    // The durable status turns terminal before scan-time target suggestions are
    // recorded; the terminal event is published after them.
    let finished = watch.terminal(started.id, PATIENCE).await;
    assert_eq!(finished.state, ScanState::Completed);
    let stored = library.catalog().scan_status(started.id).await.unwrap();
    assert_eq!(stored.state, finished.state, "the stored record agrees with the event");
    assert!(finished.revision > started.revision);
    assert_eq!(finished.progress.metadata_read, 2);
    let assets = library.catalog().location_assets(location.id).await.unwrap();
    assert_eq!(assets.len(), 2);
    let first = &assets[0];
    let expected = ExpectedAsset {
        asset_id: first.id,
        decision_revision: first.decision_revision,
        fingerprint: first.fingerprint.clone(),
    };
    let reviewed = library
        .catalog()
        .set_quality(&[expected], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();
    assert_eq!(reviewed[0].applicable_quality(), ApplicableQuality::Usable);
    assert!(reviewed[0].quality_basis.as_ref().unwrap().content_sha256.is_some());
    let query = SessionQuery::default();
    let sessions = library.catalog().list_sessions(&query).await.unwrap();
    let inspected = library.session(sessions[0].session.id).await.unwrap();
    assert_eq!(inspected.detail.summary.session.id, sessions[0].session.id);
    let suggested = inspected
        .detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .unwrap();
    assert_eq!(suggested.state, AssociationState::Suggested);
    let coverage = library.catalog().target_coverage(suggested.subject_id.unwrap()).await.unwrap();
    assert!(
        (coverage.contributions.iter().map(|item| item.captured_seconds).sum::<f64>() - 600.0)
            .abs()
            < 1e-9
    );
    assert!(
        (coverage.contributions.iter().map(|item| item.usable_seconds).sum::<f64>() - 300.0).abs()
            < 1e-9
    );
    let targets = library
        .search_targets(&TargetQuery { text: Some("M31".into()), cone: None, limit: 5 })
        .await
        .unwrap();
    let m31 = targets.iter().find(|hit| hit.candidate.designation == "M 31").unwrap();
    assert_eq!(
        m31.candidate.provenance,
        Provenance::Seed { dataset: "bundled-seed/v2/sha256:4dfb7d44437ef076".into() }
    );
    assert!(matches!(
        library.resolve_target("M31").await,
        Err(LibraryError::ProviderUnavailable(_))
    ));
    drop(library);
    let reopened = Library::open(&database, None).await.unwrap();
    keep_m31(&reopened).await;
    assert_eq!(
        reopened.catalog().asset(first.id).await.unwrap().applicable_quality(),
        ApplicableQuality::Usable
    );
    assert_eq!([support::digest(&fits), support::digest(&xisf)], originals);
}

#[tokio::test]
async fn confirmed_object_correction_refreshes_the_stored_target_association() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let fits = root.join("light.fits");
    let xisf = root.join("light.xisf");
    let fields = [
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'Ha'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-09-18T22:00:00Z'"),
        ("RA", "10.684708"),
        ("DEC", "41.26875"),
        ("FOCALLEN", "1"),
        ("XPIXSZ", "3.76"),
    ];
    support::fits(&fits, &fields).unwrap();
    support::xisf(&xisf, &fields).unwrap();
    let originals = [support::digest(&fits), support::digest(&xisf)];
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    // The Completed event is published only after scan-time suggestions are recorded.
    let completed = scan_to_end(&library, location.id).await;
    assert_eq!(completed.state, ScanState::Completed);
    let stored_target = |detail: &persistence_library::SessionDetail| {
        detail
            .associations
            .iter()
            .find(|association| association.kind == AssociationKind::Target)
            .map(|association| (association.state.clone(), association.subject_id))
            .unwrap()
    };
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    let before = library.catalog().session(sessions[0].session.id).await.unwrap();
    let (before_state, before_subject) = stored_target(&before);
    assert_eq!(before_state, AssociationState::Suggested, "pointing alone associates (J28 S13)");

    let expected = before
        .assets
        .iter()
        .map(|asset| ExpectedAsset {
            asset_id: asset.id,
            decision_revision: asset.decision_revision,
            fingerprint: asset.fingerprint.clone(),
        })
        .collect::<Vec<_>>();
    let corrections = expected
        .iter()
        .map(|asset| CorrectionInput {
            asset_id: asset.asset_id,
            field: "object".into(),
            value: serde_json::json!("M 31"),
        })
        .collect::<Vec<_>>();
    let preview = library.preview_correction(&expected, &corrections).await.unwrap();
    let confirmed = library.confirm_correction(preview.id, &expected).await.unwrap();
    assert!(confirmed.association_refresh.is_none());
    assert_eq!(confirmed.outcome.sessions.len(), 1);

    let after = library.catalog().session(confirmed.outcome.sessions[0].id).await.unwrap();
    let (state, subject) = stored_target(&after);
    assert_eq!(state, AssociationState::Suggested, "stored association refreshed on confirm");
    assert_eq!(subject, before_subject, "an OBJECT label neither assigns nor moves it");
    let m31 = library.catalog().target(subject.unwrap()).await.unwrap();
    assert_eq!(m31.candidate.designation, "M 31");
    assert!(after.assets.iter().all(|asset| asset.observed.object.is_none()), "observed kept");
    assert_eq!([support::digest(&fits), support::digest(&xisf)], originals);
}

#[tokio::test]
async fn retry_runs_a_real_scoped_worker_and_offline_scan_retains_observations() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    let scope = root.join("night");
    std::fs::create_dir_all(&scope).unwrap();
    support::fits(&scope.join("light.fits"), &[("IMAGETYP", "'LIGHT'"), ("EXPTIME", "60")])
        .unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    let watch = ScanWatch::new(&library);
    let retry =
        library.retry_scope(location.id, NativePath::from_path(Path::new("night"))).await.unwrap();
    assert_eq!(watch.terminal(retry.id, PATIENCE).await.state, ScanState::Completed);
    let asset = library.catalog().location_assets(location.id).await.unwrap().remove(0);
    let watch = ScanWatch::new(&library);
    let unavailable_scope = library
        .retry_scope(location.id, NativePath::from_path(Path::new("missing-sub")))
        .await
        .unwrap();
    assert_eq!(watch.terminal(unavailable_scope.id, PATIENCE).await.state, ScanState::Failed);
    assert_eq!(
        library.catalog().location(location.id).await.unwrap().availability,
        Availability::Available
    );
    assert_eq!(
        library.catalog().asset(asset.id).await.unwrap().availability,
        Availability::Available
    );
    std::fs::rename(&root, temp.path().join("offline")).unwrap();
    let failed = scan_to_end(&library, location.id).await;
    assert_eq!(failed.state, ScanState::Failed);
    assert!(!failed.issues.is_empty());
    assert_eq!(failed.complete_scopes, [] as [platevault_core::NativePath; 0]);
    let retained = library.catalog().asset(asset.id).await.unwrap();
    assert_eq!(retained.availability, Availability::Offline);
    assert_eq!(retained.fingerprint, asset.fingerprint);
}

#[tokio::test]
async fn malformed_headers_are_visible_file_issues_and_valid_siblings_commit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let fields = [("IMAGETYP", "'LIGHT'"), ("FILTER", "'Ha'"), ("EXPTIME", "60")];
    let valid = root.join("light.fits");
    support::fits(&valid, &fields).unwrap();
    let zeroed = root.join("zeroed.fits");
    std::fs::write(&zeroed, [0_u8; 2880]).unwrap();
    let empty = root.join("empty.fits");
    std::fs::write(&empty, []).unwrap();
    let truncated = root.join("truncated.xisf");
    support::xisf(&truncated, &fields).unwrap();
    let whole = std::fs::read(&truncated).unwrap();
    std::fs::write(&truncated, &whole[..40]).unwrap();
    let sources = [&valid, &zeroed, &empty, &truncated];
    let originals: Vec<String> = sources.iter().map(|path| support::digest(path)).collect();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    let finished = scan_to_end(&library, location.id).await;
    assert_eq!(finished.state, ScanState::Partial, "{finished:?}");
    for name in ["zeroed.fits", "empty.fits", "truncated.xisf"] {
        let issue = finished
            .issues
            .iter()
            .find(|issue| issue.relative_path.display() == name)
            .unwrap_or_else(|| panic!("{name} must be a visible per-file issue: {finished:?}"));
        assert!(issue.reason.contains("unreadable"), "{name}: {}", issue.reason);
        assert_eq!(issue.availability, Availability::Unreadable, "{name}");
        assert!(finished.incomplete_scopes.contains(&issue.relative_path), "{name}");
    }
    let assets = library.catalog().location_assets(location.id).await.unwrap();
    let names: Vec<String> = assets.iter().map(|asset| asset.relative_path.display()).collect();
    assert_eq!(names, ["light.fits"], "only the readable file is indexed");
    assert_eq!(assets[0].availability, Availability::Available);
    let location = library.catalog().location(location.id).await.unwrap();
    assert_eq!(location.availability, Availability::Available);
    let after: Vec<String> = sources.iter().map(|path| support::digest(path)).collect();
    assert_eq!(after, originals, "sources are read-only");
}

/// Write `bytes` over a file in place, keeping its size and nanosecond mtime.
fn rewrite_same_stat(path: &Path, bytes: &[u8]) {
    assert_eq!(std::fs::metadata(path).unwrap().len(), bytes.len() as u64);
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(path).unwrap();
    std::io::Write::write_all(&mut &file, bytes).unwrap();
    file.set_modified(modified).unwrap();
    file.sync_all().unwrap();
}

fn usable_seconds(coverage: &TargetCoverage) -> f64 {
    coverage.contributions.iter().map(|contribution| contribution.usable_seconds).sum()
}

#[tokio::test]
async fn same_stat_replacement_leaves_usable_totals_until_the_reviewed_bytes_return() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let light = root.join("light.fits");
    let fields = [("IMAGETYP", "'LIGHT'"), ("FILTER", "'Ha'"), ("EXPTIME", "300")];
    support::fits(&light, &fields).unwrap();
    let reviewed_bytes = std::fs::read(&light).unwrap();
    let original = support::digest(&light);
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let catalog = library.catalog();
    let asset = catalog.location_assets(location.id).await.unwrap().remove(0);
    let expected = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    let decided =
        catalog.set_quality(&[expected], Quality::Usable, InventoryProbe::default()).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let target = TargetCandidate {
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
    };
    let target = catalog.save_target(&target, None).await.unwrap().candidate.id;
    let expected_session = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    catalog.associate_target(&[expected_session], target).await.unwrap();
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!((usable_seconds(&coverage) - 300.0).abs() < 1e-9, "{coverage:?}");
    // The total counts the decision as of its review and labels that time (D19).
    let reviewed_at = decided[0].last_verified_at.clone();
    assert!(reviewed_at.is_some(), "review verified the bytes");
    assert_eq!(coverage.last_verified_at, reviewed_at, "{coverage:?}");

    // A pixel changes in place; size and nanosecond mtime stay the same.
    let mut replaced = reviewed_bytes.clone();
    *replaced.last_mut().unwrap() ^= 0xff;
    rewrite_same_stat(&light, &replaced);
    // Showing the total starts no rehash: it still counts the decision as of its
    // review, and nothing is recorded.
    let shown = catalog.target_coverage(target).await.unwrap();
    assert!((usable_seconds(&shown) - 300.0).abs() < 1e-9, "{shown:?}");
    assert_eq!(shown.last_verified_at, reviewed_at);
    assert_eq!(catalog.asset(asset.id).await.unwrap(), decided[0], "no rehash on display");
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let changed = catalog.asset(asset.id).await.unwrap();
    assert_eq!(changed.quality, Quality::Usable, "the decision is kept as history");
    assert_eq!(
        changed.applicable_quality(),
        ApplicableQuality::ChangedContent { previous: Quality::Usable }
    );
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!(usable_seconds(&coverage).abs() < 1e-9, "left usable totals: {coverage:?}");
    assert_eq!(coverage.contributions.iter().map(|c| c.drifted_decisions).sum::<u64>(), 1);
    assert_eq!(coverage.last_verified_at, None, "a drifted decision labels no total");
    let membership = catalog.session(session.id).await.unwrap().summary;
    assert!(membership.successors.is_empty() && membership.session.asset_ids == session.asset_ids);

    // The reviewed bytes return: applicable again without a new decision.
    rewrite_same_stat(&light, &reviewed_bytes);
    assert_eq!(support::digest(&light), original);
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let restored = catalog.asset(asset.id).await.unwrap();
    assert_eq!(restored.applicable_quality(), ApplicableQuality::Usable);
    assert_eq!(restored.decision_revision, decided[0].decision_revision, "no new decision");
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!((usable_seconds(&coverage) - 300.0).abs() < 1e-9, "{coverage:?}");
    assert!(!coverage.provisional);
    assert!(restored.last_verified_at.is_some() && restored.last_verified_at != reviewed_at);
    assert_eq!(coverage.last_verified_at, restored.last_verified_at, "the rescan's verification");
    assert_eq!(support::digest(&light), original);
}

fn expected_of(asset: &Asset) -> ExpectedAsset {
    ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }
}

fn summed(coverage: &TargetCoverage, pick: fn(&CoverageContribution) -> f64) -> f64 {
    coverage.contributions.iter().map(pick).sum()
}

#[tokio::test]
async fn byte_identical_copies_in_two_locations_are_one_logical_capture() {
    let temp = tempfile::tempdir().unwrap();
    let (first, second) = (temp.path().join("T7"), temp.path().join("NAS"));
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let mut originals = Vec::new();
    for (name, start) in
        [("light_1.fits", "'2026-09-18T22:00:00'"), ("light_2.fits", "'2026-09-18T22:05:00'")]
    {
        let fields =
            [("IMAGETYP", "'LIGHT'"), ("FILTER", "'Ha'"), ("EXPTIME", "300"), ("DATE-OBS", start)];
        support::fits(&first.join(name), &fields).unwrap();
        std::fs::copy(first.join(name), second.join(name)).unwrap();
        originals.push((first.join(name), support::digest(&first.join(name))));
        originals.push((second.join(name), support::digest(&second.join(name))));
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let mut locations = Vec::new();
    for root in [&first, &second] {
        let location = library
            .register_location(
                NativePath::from_path(root),
                "Captured".into(),
                LocationRole::Captures,
            )
            .await
            .unwrap();
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        locations.push(location.id);
    }
    let catalog = library.catalog();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "copies share one capture key");
    let session = sessions[0].session.clone();
    let target = TargetCandidate {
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
    };
    let target = catalog.save_target(&target, None).await.unwrap().candidate.id;
    let expected_session = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    catalog.associate_target(&[expected_session], target).await.unwrap();
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!(
        (summed(&coverage, |c| c.captured_seconds) - 600.0).abs() < 1e-9,
        "counted once: {coverage:?}"
    );
    assert!(!coverage.provisional, "{coverage:?}");
    let mut covered = coverage.covered_location_ids.clone();
    covered.sort_unstable();
    locations.sort_unstable();
    assert_eq!(covered, locations);
    let detail = catalog.session(session.id).await.unwrap();
    assert_eq!((detail.summary.asset_count, detail.summary.capture_count), (4, 2));
    assert_eq!(detail.members.len(), 2, "each frame listed once");
    for member in &detail.members {
        assert!(member.content_sha256.is_some() && !member.duplicate_candidate, "{member:?}");
        let homes: Vec<Uuid> = member
            .copies
            .iter()
            .map(|id| detail.assets.iter().find(|asset| asset.id == *id).unwrap().location_id)
            .collect();
        assert_eq!(homes.len(), 2, "both physical copies named");
        assert_ne!(homes[0], homes[1]);
    }

    // A decision on either copy applies to the logical capture.
    let member = &detail.members[0];
    let first_copy = catalog.asset(member.copies[0]).await.unwrap();
    let probe = InventoryProbe::default();
    catalog.set_quality(&[expected_of(&first_copy)], Quality::Usable, probe.clone()).await.unwrap();
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!((summed(&coverage, |c| c.usable_seconds) - 300.0).abs() < 1e-9, "{coverage:?}");
    assert!((summed(&coverage, |c| c.unreviewed_seconds) - 300.0).abs() < 1e-9);
    // Conflicting explicit decisions count as neither Usable nor Unreviewed.
    let second = catalog.asset(member.copies[1]).await.unwrap();
    catalog.set_quality(&[expected_of(&second)], Quality::Unusable, probe).await.unwrap();
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!(summed(&coverage, |c| c.usable_seconds).abs() < 1e-9, "{coverage:?}");
    assert!((summed(&coverage, |c| c.unreviewed_seconds) - 300.0).abs() < 1e-9);
    assert!((summed(&coverage, |c| c.captured_seconds) - 600.0).abs() < 1e-9);
    assert_eq!(coverage.contributions.iter().map(|c| c.conflicting_decisions).sum::<u64>(), 1);
    let detail = catalog.session(session.id).await.unwrap();
    assert!(detail.members.iter().any(|m| m.applicable_quality == ApplicableQuality::Conflicting));
    for location in &locations {
        assert_eq!(catalog.location_assets(*location).await.unwrap().len(), 2, "every copy stays");
    }
    for (path, digest) in &originals {
        assert_eq!(&support::digest(path), digest, "copies are read-only");
    }
}

fn m31_frame(start: &str) -> [(&'static str, String); 9] {
    [
        ("IMAGETYP", "'LIGHT'".into()),
        ("FILTER", "'Ha'".into()),
        ("EXPTIME", "300".into()),
        ("DATE-OBS", format!("'{start}'")),
        ("OBJECT", "'M31'".into()),
        ("RA", "10.684708".into()),
        ("DEC", "41.26875".into()),
        ("FOCALLEN", "1".into()),
        ("XPIXSZ", "3.76".into()),
    ]
}

fn write_frame(path: &Path, start: &str) {
    let fields = m31_frame(start);
    let fields: Vec<(&str, &str)> =
        fields.iter().map(|(key, value)| (*key, value.as_str())).collect();
    support::fits(path, &fields).unwrap();
}

fn target_of(
    detail: &persistence_library::SessionDetail,
) -> Option<(AssociationState, Option<Uuid>)> {
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| (association.state.clone(), association.subject_id))
}

/// Light integration reads IMAGETYP exactly as grouping does: OBJECT (written by
/// ACP and `MaxIm DL`) and SCIENCE frames are lights. Grouping puts them in one
/// session with a Light Frame, and captured integration counts each of them like it.
#[tokio::test]
async fn object_and_science_frames_count_toward_light_integration_like_light_frames() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let mut originals = Vec::new();
    let frames = [
        ("light.fits", "'Light Frame'", "2026-09-18T22:00:00"),
        ("object.fits", "'OBJECT'", "2026-09-18T22:05:00"),
        ("science.fits", "'SCIENCE'", "2026-09-18T22:10:00"),
    ];
    for (name, image_type, start) in frames {
        let mut fields = m31_frame(start);
        fields[0].1 = image_type.into();
        let fields: Vec<(&str, &str)> =
            fields.iter().map(|(key, value)| (*key, value.as_str())).collect();
        let path = root.join(name);
        support::fits(&path, &fields).unwrap();
        originals.push((path.clone(), support::digest(&path)));
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let (summary, detail) = only_session(&library).await;
    assert_eq!(summary.capture_count, 3, "grouping reads all three as one light session");
    let m31 = target_of(&detail).unwrap().1.unwrap();
    let coverage = library.catalog().target_coverage(m31).await.unwrap();
    let counted = (
        summed(&coverage, |c| c.captured_seconds),
        summed(&coverage, |c| c.unreviewed_seconds),
        coverage.contributions.iter().map(|c| c.unknown_exposure_count).sum::<u64>(),
    );
    assert_eq!(counted, (900.0, 900.0, 0), "{coverage:?}");
    for (path, digest) in &originals {
        assert_eq!(&support::digest(path), digest, "originals unchanged");
    }
}

#[tokio::test]
async fn a_partial_filter_correction_refreshes_every_successor_session() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let mut originals = Vec::new();
    for (index, start) in
        ["2026-09-18T22:00:00", "2026-09-18T22:05:00", "2026-09-18T22:10:00"].iter().enumerate()
    {
        let path = root.join(format!("light_{index}.fits"));
        write_frame(&path, start);
        originals.push((path.clone(), support::digest(&path)));
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let catalog = library.catalog();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let detail = catalog.session(session.id).await.unwrap();
    let (state, m31) = target_of(&detail).unwrap();
    assert_eq!(state, AssociationState::Suggested);
    let m31 = m31.unwrap();
    let captured = |coverage: &TargetCoverage| summed(coverage, |c| c.captured_seconds);
    assert!((captured(&catalog.target_coverage(m31).await.unwrap()) - 900.0).abs() < 1e-9);

    // One frame's filter is corrected: the session splits into two successors.
    let corrected = expected_of(&detail.assets[0]);
    let correction = CorrectionInput {
        asset_id: corrected.asset_id,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    };
    let preview =
        library.preview_correction(std::slice::from_ref(&corrected), &[correction]).await.unwrap();
    let confirmed = library.confirm_correction(preview.id, &[corrected]).await.unwrap();
    assert!(confirmed.association_refresh.is_none());
    let successors = confirmed.outcome.lineage.unwrap().successors;
    assert_eq!(successors.len(), 2, "the remainder and the corrected frame");
    for successor in successors {
        let detail = catalog.session(successor).await.unwrap();
        assert_eq!(
            target_of(&detail),
            Some((AssociationState::Suggested, Some(m31))),
            "successor of {} frame(s) re-derived",
            detail.assets.len()
        );
    }
    assert!((captured(&catalog.target_coverage(m31).await.unwrap()) - 900.0).abs() < 1e-9);
    for (path, digest) in &originals {
        assert_eq!(&support::digest(path), digest);
    }
}

/// Two locations holding byte-identical copies of two frames, both indexed, with
/// the session confirmed as a user target.
async fn copied_library(temp: &tempfile::TempDir) -> (Arc<Library>, Vec<Location>, Uuid) {
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let mut locations = Vec::new();
    for name in ["T7", "NAS"] {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        write_frame(&root.join("light_1.fits"), "2026-09-18T22:00:00");
        write_frame(&root.join("light_2.fits"), "2026-09-18T22:05:00");
        let location = library
            .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
            .await
            .unwrap();
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        locations.push(location);
    }
    let catalog = library.catalog();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let target = TargetCandidate {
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
    };
    let target = catalog.save_target(&target, None).await.unwrap().candidate.id;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    catalog.associate_target(&[expected], target).await.unwrap();
    (library, locations, target)
}

async fn copy_named(library: &Library, location: &Location, name: &str) -> Asset {
    let assets = library.catalog().location_assets(location.id).await.unwrap();
    assets.into_iter().find(|asset| asset.relative_path.display() == name).unwrap()
}

#[tokio::test]
async fn a_missing_copy_stays_inside_its_logical_capture() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, target) = copied_library(&temp).await;
    let catalog = library.catalog();
    let reviewed = copy_named(&library, &locations[0], "light_1.fits").await;
    catalog
        .set_quality(&[expected_of(&reviewed)], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();
    let kept = [
        temp.path().join("T7/light_2.fits"),
        temp.path().join("NAS/light_1.fits"),
        temp.path().join("NAS/light_2.fits"),
    ];
    let originals: Vec<String> = kept.iter().map(|path| support::digest(path)).collect();

    // The reviewed T7 copy is deleted and its location rescanned.
    std::fs::remove_file(temp.path().join("T7/light_1.fits")).unwrap();
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    assert_eq!(catalog.asset(reviewed.id).await.unwrap().availability, Availability::Missing);
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!((summed(&coverage, |c| c.captured_seconds) - 600.0).abs() < 1e-9, "{coverage:?}");
    assert!((summed(&coverage, |c| c.usable_seconds) - 300.0).abs() < 1e-9, "{coverage:?}");
    assert!((summed(&coverage, |c| c.unreviewed_seconds) - 300.0).abs() < 1e-9);
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].clone();
    let detail = catalog.session(session.session.id).await.unwrap();
    assert_eq!((session.capture_count, detail.members.len()), (2, 2), "one count everywhere");
    let member = detail.members.iter().find(|m| m.copies.contains(&reviewed.id)).unwrap();
    assert_eq!(member.copies.len(), 2, "the Missing copy stays listed in its capture");
    assert_eq!(member.applicable_quality, ApplicableQuality::Usable);
    assert_eq!(member.copy_qualities.len(), 2, "every copy carries its own result");
    assert_eq!(member.copy_qualities[&reviewed.id], ApplicableQuality::Usable);
    let after: Vec<String> = kept.iter().map(|path| support::digest(path)).collect();
    assert_eq!(after, originals);
}

/// Flip the last pixel byte of a copy in place, keeping its size and mtime.
fn replace_pixels_in_place(path: &Path) -> String {
    let mut bytes = std::fs::read(path).unwrap();
    *bytes.last_mut().unwrap() ^= 0xff;
    rewrite_same_stat(path, &bytes);
    support::digest(path)
}

fn conflicting_copies(coverage: &TargetCoverage) -> u64 {
    coverage.contributions.iter().map(|contribution| contribution.conflicting_copies).sum()
}

/// The capture of `name` in the location's session, with its copies' locations.
async fn capture_of(library: &Library, location: &Location, name: &str) -> (SessionMember, u64) {
    let copy = copy_named(library, location, name).await;
    let session =
        library.catalog().list_sessions(&SessionQuery::default()).await.unwrap()[0].clone();
    let detail = library.catalog().session(session.session.id).await.unwrap();
    let member =
        detail.members.into_iter().find(|member| member.copies.contains(&copy.id)).unwrap();
    (member, session.capture_count)
}

#[tokio::test]
async fn a_same_stat_replaced_copy_is_rehashed_and_names_the_pair_conflicting_copies() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, target) = copied_library(&temp).await;
    let catalog = library.catalog();
    let (aliased, _) = capture_of(&library, &locations[0], "light_1.fits").await;
    assert_eq!(aliased.copies.len(), 2);
    assert!(aliased.content_sha256.is_some());
    let kept = [temp.path().join("T7/light_1.fits"), temp.path().join("T7/light_2.fits")];
    let originals: Vec<String> = kept.iter().map(|path| support::digest(path)).collect();
    // Nobody reviewed either copy; the NAS copy is replaced in place.
    let replaced = temp.path().join("NAS/light_1.fits");
    let replaced_digest = replace_pixels_in_place(&replaced);

    assert_eq!(scan_to_end(&library, locations[1].id).await.state, ScanState::Completed);
    let copy = copy_named(&library, &locations[1], "light_1.fits").await;
    assert_eq!(copy.fingerprint.content_sha256.as_deref(), Some(replaced_digest.as_str()));
    let (member, capture_count) = capture_of(&library, &locations[1], "light_1.fits").await;
    assert_eq!(member.applicable_quality, ApplicableQuality::ConflictingCopies);
    assert_eq!((member.copies.len(), member.content_sha256.as_deref()), (2, None));
    assert_eq!(capture_count, 2, "the pair still counts once");
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!((summed(&coverage, |c| c.captured_seconds) - 600.0).abs() < 1e-9, "{coverage:?}");
    assert!((summed(&coverage, |c| c.unreviewed_seconds) - 300.0).abs() < 1e-9, "{coverage:?}");
    assert_eq!(conflicting_copies(&coverage), 1);
    for location in &locations {
        assert_eq!(catalog.location_assets(location.id).await.unwrap().len(), 2, "both registered");
    }
    let after: Vec<String> = kept.iter().map(|path| support::digest(path)).collect();
    assert_eq!(after, originals);
    assert_eq!(support::digest(&replaced), replaced_digest, "the scan wrote nothing");
}

#[tokio::test]
async fn a_replaced_copy_never_inherits_another_copy_decision() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, target) = copied_library(&temp).await;
    let catalog = library.catalog();
    let reviewed = copy_named(&library, &locations[0], "light_1.fits").await;
    catalog
        .set_quality(&[expected_of(&reviewed)], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();
    let kept = [
        temp.path().join("T7/light_1.fits"),
        temp.path().join("T7/light_2.fits"),
        temp.path().join("NAS/light_2.fits"),
    ];
    let originals: Vec<String> = kept.iter().map(|path| support::digest(path)).collect();
    let replaced = temp.path().join("NAS/light_1.fits");
    let replaced_digest = replace_pixels_in_place(&replaced);

    // The NAS rescan rehashes the copy that carried the T7 decision.
    assert_eq!(scan_to_end(&library, locations[1].id).await.state, ScanState::Completed);
    let copy = copy_named(&library, &locations[1], "light_1.fits").await;
    assert_eq!(copy.fingerprint.content_sha256.as_deref(), Some(replaced_digest.as_str()));
    assert!(!copy.verification_pending);
    // With T7 offline the available NAS copy is not offered in its place.
    std::fs::rename(temp.path().join("T7"), temp.path().join("T7-unplugged")).unwrap();
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Failed);
    std::fs::rename(temp.path().join("T7-unplugged"), temp.path().join("T7")).unwrap();
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!((summed(&coverage, |c| c.captured_seconds) - 600.0).abs() < 1e-9, "{coverage:?}");
    assert!(summed(&coverage, |c| c.usable_seconds).abs() < 1e-9, "{coverage:?}");
    assert!((summed(&coverage, |c| c.unreviewed_seconds) - 300.0).abs() < 1e-9);
    assert_eq!(conflicting_copies(&coverage), 1);
    let after: Vec<String> = kept.iter().map(|path| support::digest(path)).collect();
    assert_eq!(after, originals);
    assert_eq!(support::digest(&replaced), replaced_digest, "the scan wrote nothing");
}

#[tokio::test]
async fn candidates_whose_digests_differ_are_conflicting_copies_counted_once() {
    let temp = tempfile::tempdir().unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let mut locations = Vec::new();
    let mut originals = Vec::new();
    for name in ["T7", "NAS"] {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let light = root.join("light_1.fits");
        write_frame(&light, "2026-09-18T22:00:00");
        if name == "NAS" {
            // Same header, size and start time; different pixels.
            let mut bytes = std::fs::read(&light).unwrap();
            *bytes.last_mut().unwrap() ^= 0xff;
            std::fs::write(&light, &bytes).unwrap();
        }
        originals.push((light.clone(), support::digest(&light)));
        let location = library
            .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
            .await
            .unwrap();
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        locations.push(location);
    }
    let (member, capture_count) = capture_of(&library, &locations[0], "light_1.fits").await;
    assert_eq!(member.applicable_quality, ApplicableQuality::ConflictingCopies);
    assert!(!member.duplicate_candidate, "both copies were hashed");
    assert_eq!((member.copies.len(), capture_count), (2, 1));
    let session =
        library.catalog().list_sessions(&SessionQuery::default()).await.unwrap()[0].clone();
    assert!(!session.provisional, "hashed conflicting copies are not provisional");
    for (path, digest) in &originals {
        assert_eq!(&support::digest(path), digest);
    }
}

/// A light frame of one session; `frame` varies the header bytes, not the size.
fn write_light(path: &Path, frame: usize, start: Option<&str>) {
    let number = frame.to_string();
    let start = start.map(|start| format!("'{start}'"));
    let mut fields =
        vec![("IMAGETYP", "'LIGHT'"), ("FILTER", "'Ha'"), ("EXPTIME", "300"), ("FRAMENO", &number)];
    if let Some(start) = &start {
        fields.push(("DATE-OBS", start));
    }
    support::fits(path, &fields).unwrap();
}

/// Index `frames` lights into T7 and copy them to NAS (`differ` frames get other
/// pixels there), returning the library, both locations and every original digest.
async fn two_location_library(
    temp: &tempfile::TempDir,
    frames: usize,
    start: Option<&str>,
    differ: &[usize],
) -> (Arc<Library>, Vec<Location>, Vec<(std::path::PathBuf, String)>) {
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let mut locations = Vec::new();
    let mut originals = Vec::new();
    for name in ["T7", "NAS"] {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        for frame in 0..frames {
            let path = root.join(format!("light_{frame}.fits"));
            write_light(&path, frame, start);
            if name == "NAS" && differ.contains(&frame) {
                let mut bytes = std::fs::read(&path).unwrap();
                *bytes.last_mut().unwrap() ^= 0xff;
                std::fs::write(&path, &bytes).unwrap();
            }
            originals.push((path.clone(), support::digest(&path)));
        }
        let location = library
            .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
            .await
            .unwrap();
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        locations.push(location);
    }
    (library, locations, originals)
}

async fn only_session(
    library: &Library,
) -> (persistence_library::SessionSummary, persistence_library::SessionDetail) {
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "one capture key across both locations");
    let detail = library.catalog().session(sessions[0].session.id).await.unwrap();
    (sessions[0].clone(), detail)
}

#[tokio::test]
async fn copies_without_a_capture_start_join_only_by_equal_digest() {
    // No DATE-OBS at all, and a date-only DATE-OBS without a time of day.
    for start in [None, Some("2026-09-18")] {
        let temp = tempfile::tempdir().unwrap();
        let (library, _, originals) = two_location_library(&temp, 3, start, &[]).await;
        let (session, detail) = only_session(&library).await;
        assert!(detail.members.iter().all(|m| !m.duplicate_candidate), "{start:?}: no match");
        assert!(
            detail.assets.iter().all(|asset| asset.fingerprint.content_sha256.is_none()),
            "{start:?}: an unknown start is no duplicate candidate, so nothing is hashed"
        );
        // Every frame is reviewed, so every copy is hashed.
        for asset in &detail.assets {
            let asset = library.catalog().asset(asset.id).await.unwrap();
            library
                .catalog()
                .set_quality(&[expected_of(&asset)], Quality::Usable, InventoryProbe::default())
                .await
                .unwrap();
        }
        let (after, detail) = only_session(&library).await;
        assert_eq!((session.asset_count, after.capture_count), (6, 3), "{start:?}: by digest");
        assert_eq!(detail.members.len(), 3);
        for member in &detail.members {
            assert_eq!(member.copies.len(), 2, "{member:?}");
            assert_eq!(member.applicable_quality, ApplicableQuality::Usable, "{member:?}");
        }
        for (path, digest) in &originals {
            assert_eq!(&support::digest(path), digest);
        }
    }
}

#[tokio::test]
async fn ambiguous_same_start_matches_never_join_copies() {
    let temp = tempfile::tempdir().unwrap();
    // Three same-size frames share one start time; the NAS copy of frame 2 differs.
    let (library, _, originals) =
        two_location_library(&temp, 3, Some("2026-09-18T22:00:00"), &[2]).await;
    let (session, detail) = only_session(&library).await;
    assert!(detail.assets.iter().all(|asset| asset.fingerprint.content_sha256.is_some()));
    assert!(!session.provisional, "every candidate was hashed");
    assert_eq!(session.capture_count, 4, "two identical pairs and two unrelated frames");
    assert!(
        detail.members.iter().all(|m| m.applicable_quality != ApplicableQuality::ConflictingCopies),
        "{:?}",
        detail.members
    );
    let sizes: Vec<usize> = detail.members.iter().map(|member| member.copies.len()).collect();
    assert_eq!(sizes.iter().filter(|copies| **copies == 2).count(), 2, "{sizes:?}");
    for (path, digest) in &originals {
        assert_eq!(&support::digest(path), digest);
    }
}

/// Unix hosts carry folder identity, so the catalog can prove an unrelated sibling
/// does not hold a stale root. Without that identity it keeps refusing and names
/// the way out (persistence `catalog.rs`).
#[cfg(unix)]
#[tokio::test]
async fn a_deleted_or_moved_root_never_blocks_an_unrelated_sibling() {
    let temp = tempfile::tempdir().unwrap();
    let astro = temp.path().join("Astro");
    let (test, darks, captures) = (astro.join("Test"), astro.join("Darks"), astro.join("Captures"));
    for folder in [&test, &darks, &captures] {
        std::fs::create_dir_all(folder).unwrap();
    }
    write_frame(&darks.join("dark_1.fits"), "2026-09-18T21:00:00");
    write_frame(&captures.join("light_1.fits"), "2026-09-18T22:00:00");
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let register = |path: &Path, name: &str| {
        library.register_location(NativePath::from_path(path), name.into(), LocationRole::Captures)
    };
    register(&test, "Test").await.unwrap();
    let dark_root = register(&darks, "Darks").await.unwrap();

    // Test is deleted and Darks moves into an archive folder on the same volume.
    // The deleted folder stays open so ext4/XFS cannot hand its inode to a folder
    // made later; that reuse is a documented residual this test does not cover.
    let _held = std::fs::File::open(&test).unwrap();
    std::fs::remove_dir_all(&test).unwrap();
    let archive = temp.path().join("Archive");
    let moved = archive.join("Darks");
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::rename(&darks, &moved).unwrap();
    let originals = [moved.join("dark_1.fits"), captures.join("light_1.fits")]
        .map(|path| support::digest(&path));

    // The unrelated sibling registers and scans.
    let sibling = register(&captures, "Captures").await.unwrap();
    assert_eq!(scan_to_end(&library, sibling.id).await.state, ScanState::Completed);

    // The folder now holding the moved root is refused, naming the root and where it
    // is; reselecting it there is the way out.
    let error = register(&archive, "Archive").await.unwrap_err();
    assert_eq!(error.code().as_str(), "identity_conflict");
    let found = std::fs::canonicalize(&moved).unwrap().display().to_string();
    let message = error.to_string();
    assert!(message.contains("\"Darks\"") && message.contains(&found), "{message}");
    library
        .reselect_location(dark_root.id, dark_root.decision_revision, NativePath::from_path(&moved))
        .await
        .unwrap();
    assert_eq!(library.catalog().list_locations().await.unwrap().len(), 3);
    let after = [moved.join("dark_1.fits"), captures.join("light_1.fits")]
        .map(|path| support::digest(&path));
    assert_eq!(after, originals, "sources are read-only");
}

/// The review names the location, its root and availability, every copy, the
/// session holding them and the Project holding its copies, consults the
/// Project, Calibration and View references, and says that no file changes.
fn assert_names_every_reference(
    review: &RetireReview,
    location: &Location,
    assets: &[Uuid],
    session: Uuid,
    project: Uuid,
) {
    assert_eq!(
        (review.location_name.as_str(), &review.root, review.availability),
        ("Cold-1", &location.path, Availability::Offline)
    );
    let named: BTreeSet<Uuid> = review.assets.iter().map(|copy| copy.asset_id).collect();
    assert_eq!(named, assets.iter().copied().collect());
    let sessions: Vec<Uuid> = review.sessions.iter().map(|session| session.session_id).collect();
    assert_eq!(sessions, vec![session]);
    let referenced: Vec<(ReferenceKind, Uuid)> =
        review.references.iter().map(|reference| (reference.kind, reference.id)).collect();
    assert_eq!(referenced, [(ReferenceKind::Project, project)]);
    let held: BTreeSet<Uuid> = review.references[0].asset_ids.iter().copied().collect();
    assert_eq!(held, assets.iter().copied().collect(), "the Project's held copies");
    // Adopted masters and session pins (068) and installed Views (066) are
    // consulted too, so a location holding a pinned, master or View source copy
    // is never retired without naming it.
    assert_eq!(
        review.consulted,
        [ReferenceKind::Project, ReferenceKind::Calibration, ReferenceKind::View]
    );
    assert!(
        review.statement.contains("deletes, moves or modifies no file"),
        "{}",
        review.statement
    );
}

/// The reviewed offline `root` returns and a readable rescan makes it Available:
/// confirming `review` is refused, naming the location, and leaves it Active.
/// Offline again, a new review names the same copies, sessions and references.
async fn rereview_after_return(
    library: &Arc<Library>,
    review: &RetireReview,
    root: &Path,
) -> (Location, RetireReview) {
    let catalog = library.catalog();
    let id = review.location_id;
    let unplugged = root.with_file_name("Cold-1 unplugged");
    std::fs::rename(&unplugged, root).unwrap();
    assert_eq!(scan_to_end(library, id).await.state, ScanState::Completed);
    assert_eq!(catalog.location(id).await.unwrap().availability, Availability::Available);
    let changed = library.retire_location(review.id, id, review.expected_revision).await;
    let response = changed.unwrap_err().response(None, None);
    assert_eq!(
        (response.code.as_str(), response.identity, response.retry),
        ("conflict", Some(id), RetryAction::Review)
    );
    assert_eq!(catalog.location(id).await.unwrap().lifecycle, LocationLifecycle::Active);
    std::fs::rename(root, &unplugged).unwrap();
    assert_eq!(scan_to_end(library, id).await.state, ScanState::Failed);
    let location = catalog.location(id).await.unwrap();
    let again = library.review_retire_location(id).await.unwrap();
    assert_ne!(again.id, review.id);
    assert_eq!(
        (again.availability, &again.assets, &again.sessions, &again.references),
        (Availability::Offline, &review.assets, &review.sessions, &review.references)
    );
    (location, again)
}

/// Confirm `session` on `target` and a new saved rig: once reviewed it can
/// join a Project on that rig. Returns the rig.
async fn confirm_on_rig(
    catalog: &persistence_library::Catalog,
    session: Uuid,
    target: Uuid,
) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Cold-1 rig".into(),
        camera: None,
        telescope: None,
        focal_length_mm: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let rig = catalog.save_equipment(&rig, None).await.unwrap();
    let detail = catalog.session(session).await.unwrap();
    if target_of(&detail).map(|(state, _)| state) != Some(AssociationState::Confirmed) {
        let expected = expected_session_of(&detail.summary.session);
        catalog.associate_target(&[expected], target).await.unwrap();
    }
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session_of(&current)], rig.id).await.unwrap();
    rig.id
}

/// A real Project named `name` on `target` and `rig` that holds `session`
/// with its copies through the membership writer.
async fn project_holding(
    library: &Library,
    name: &str,
    (target, rig): (Uuid, Uuid),
    session: Uuid,
) -> Project {
    let input = ProjectInput {
        name: name.into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target, name: None }],
        rig_ids: vec![rig],
        goals: Vec::new(),
    };
    let project = library.catalog().create_project(&input).await.unwrap();
    membership_support::hold(library, project.id, session).await;
    library.catalog().project(project.id).await.unwrap()
}

/// LIB-AC-16: an offline location whose copies a Project holds leaves the
/// library only through a reviewed Retire location, and its folder registers
/// again counting each capture once.
#[tokio::test]
async fn retiring_an_offline_location_keeps_projects_and_counts_its_folder_once_again() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Cold-1");
    std::fs::create_dir(&root).unwrap();
    let frames = [root.join("light_1.fits"), root.join("light_2.fits")];
    write_frame(&frames[0], "2026-09-12T22:00:00");
    write_frame(&frames[1], "2026-09-12T22:05:00");
    let originals = frames.clone().map(|path| support::digest(&path));
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Cold-1".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let catalog = library.catalog();
    let (summary, detail) = only_session(&library).await;
    let m31 = target_of(&detail).unwrap().1.unwrap();
    let assets: Vec<Uuid> = detail.assets.iter().map(|asset| asset.id).collect();
    let rig = confirm_on_rig(catalog, summary.session.id, m31).await;
    let project = project_holding(&library, "M 31", (m31, rig), summary.session.id).await;
    let totals = |coverage: &TargetCoverage| {
        (
            summed(coverage, |c| c.captured_seconds),
            summed(coverage, |c| c.usable_seconds),
            summed(coverage, |c| c.unreviewed_seconds),
        )
    };
    assert_eq!(totals(&catalog.target_coverage(m31).await.unwrap()), (600.0, 600.0, 0.0));
    let held = catalog.project_desired(project.id).await.unwrap().sessions;
    let held_states =
        |inputs: platevault_core::projects::ProjectInputs| -> BTreeSet<HeldFrameState> {
            assert_eq!(inputs.held_frames.len(), assets.len(), "{inputs:?}");
            inputs.held_frames.iter().map(|frame| frame.state).collect()
        };
    assert_eq!(
        held_states(library.project_inputs(project.id).await.unwrap()),
        [HeldFrameState::Resolved].into()
    );

    // Cold-1 goes offline: its last-observed contributions still count.
    let unplugged = temp.path().join("Cold-1 unplugged");
    std::fs::rename(&root, &unplugged).unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Failed);
    let location = catalog.location(location.id).await.unwrap();
    assert_eq!(location.availability, Availability::Offline);
    assert_eq!(totals(&catalog.target_coverage(m31).await.unwrap()), (600.0, 600.0, 0.0));

    let review = library.review_retire_location(location.id).await.unwrap();
    assert_names_every_reference(&review, &location, &assets, summary.session.id, project.id);

    // If its availability changes after the review, confirmation needs a new one.
    let (location, review) = rereview_after_return(&library, &review, &root).await;

    // A second Project holding the copies after the review makes it stale. An
    // offline session cannot join a Project, so the folder returns for the add
    // and is unplugged again.
    std::fs::rename(&unplugged, &root).unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let second = project_holding(&library, "M 31 again", (m31, rig), summary.session.id).await;
    std::fs::rename(&root, &unplugged).unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Failed);
    let location = catalog.location(location.id).await.unwrap();
    let stale = library.retire_location(review.id, location.id, review.expected_revision).await;
    assert_eq!(stale.unwrap_err().code().as_str(), "conflict");
    assert_eq!(catalog.location(location.id).await.unwrap().lifecycle, LocationLifecycle::Active);
    let review = library.review_retire_location(location.id).await.unwrap();
    let named: BTreeSet<Uuid> = review.references.iter().map(|reference| reference.id).collect();
    assert_eq!(named, [project.id, second.id].into());
    let retired =
        library.retire_location(review.id, location.id, review.expected_revision).await.unwrap();
    assert_eq!(retired.lifecycle, LocationLifecycle::Retired);

    // J28 S13: each held copy now reads unresolved through the typed read.
    assert_eq!(
        held_states(library.project_inputs(project.id).await.unwrap()),
        [HeldFrameState::Unresolved].into()
    );

    // Its copies leave totals and Project progress; the Project keeps holding
    // the session, never changed silently.
    let coverage = catalog.target_coverage(m31).await.unwrap();
    assert!(coverage.contributions.is_empty() && !coverage.provisional, "{coverage:?}");
    assert_eq!(catalog.project_desired(project.id).await.unwrap().sessions, held);

    // The folder returns: reselecting the retired location is refused, and
    // registering the folder again succeeds and counts each capture once.
    std::fs::rename(&unplugged, &root).unwrap();
    let refused = library
        .reselect_location(location.id, retired.decision_revision, NativePath::from_path(&root))
        .await
        .unwrap_err();
    assert_eq!(refused.code().as_str(), "invalid_input");
    assert!(refused.to_string().contains("retired"), "{refused}");
    let again = library
        .register_location(NativePath::from_path(&root), "Cold-1".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, again.id).await.state, ScanState::Completed);
    let coverage = catalog.target_coverage(m31).await.unwrap();
    assert_eq!(totals(&coverage), (600.0, 0.0, 600.0), "{coverage:?}");
    assert_eq!(coverage.covered_location_ids, vec![again.id]);
    assert!(!coverage.provisional, "{coverage:?}");
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(
        sessions.iter().map(|session| session.capture_count).sum::<u64>(),
        2,
        "{sessions:?}"
    );
    assert_eq!(catalog.project_desired(project.id).await.unwrap().sessions, held);
    let session_ids: Vec<Uuid> = sessions.iter().map(|summary| summary.session.id).collect();
    assert_held_after_reregistration(&library, project.id, &assets, again.id, &session_ids).await;
    for (path, digest) in frames.iter().zip(&originals) {
        assert_eq!(&support::digest(path), digest, "originals unchanged");
    }
}

/// J28 S13 after re-registration: Project `project` still holds exactly its
/// `originals`, each unresolved; the copies the second scan made in `again`
/// resolve none of them and join none.
async fn assert_held_after_reregistration(
    library: &Library,
    project: Uuid,
    originals: &[Uuid],
    again: Uuid,
    sessions: &[Uuid],
) {
    let inputs = library.project_inputs(project).await.unwrap();
    let after: BTreeSet<(Uuid, HeldFrameState)> =
        inputs.held_frames.iter().map(|frame| (frame.asset_id, frame.state)).collect();
    let unresolved: BTreeSet<(Uuid, HeldFrameState)> =
        originals.iter().map(|asset| (*asset, HeldFrameState::Unresolved)).collect();
    assert_eq!(after, unresolved, "{inputs:?}");
    let mut new_copies = BTreeSet::new();
    for session in sessions {
        let detail = library.catalog().session(*session).await.unwrap();
        new_copies
            .extend(detail.assets.iter().filter(|a| a.location_id == again).map(|asset| asset.id));
    }
    assert_eq!(new_copies.len(), 2, "the second scan made new copies");
    assert!(new_copies.iter().all(|id| !originals.contains(id)), "{new_copies:?}");
}

fn expected_session_of(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

/// Decide the first frame Usable, correct the second's OBJECT (outside capture
/// identity, so no regroup) and confirm `target` and new equipment for the
/// session. Returns the equipment id.
async fn decide_and_confirm(
    library: &Library,
    detail: &persistence_library::SessionDetail,
    target: Uuid,
) -> Uuid {
    let catalog = library.catalog();
    catalog
        .set_quality(&[expected_of(&detail.assets[0])], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();
    let corrected = expected_of(&catalog.asset(detail.assets[1].id).await.unwrap());
    let corrections = [CorrectionInput {
        asset_id: corrected.asset_id,
        field: "object".into(),
        value: serde_json::json!("M 31"),
    }];
    let preview =
        library.preview_correction(std::slice::from_ref(&corrected), &corrections).await.unwrap();
    let confirmed = library.confirm_correction(preview.id, &[corrected]).await.unwrap();
    assert!(confirmed.outcome.lineage.is_none(), "no regroup");
    let id = detail.summary.session.id;
    let session = catalog.session(id).await.unwrap().summary.session;
    catalog.associate_target(&[expected_session_of(&session)], target).await.unwrap();
    let equipment = Equipment {
        id: Uuid::new_v4(),
        name: "ASI2600MM on RedCat".into(),
        camera: Some("ASI2600MM".into()),
        telescope: None,
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Unresolved,
        provenance: Provenance::User,
    };
    let equipment = catalog.save_equipment(&equipment, None).await.unwrap();
    let session = catalog.session(id).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session_of(&session)], equipment.id).await.unwrap();
    equipment.id
}

/// LIB-FR-15, D11: the copies of a re-registered retired folder form new sessions
/// from their own evidence. No quality decision, confirmed Target or equipment
/// association or catalog correction of the retired copies transfers to them.
#[tokio::test]
async fn a_re_registered_retired_folder_starts_its_sessions_from_their_own_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Cold-1");
    std::fs::create_dir(&root).unwrap();
    let frames = [root.join("light_1.fits"), root.join("light_2.fits")];
    write_frame(&frames[0], "2026-09-12T22:00:00");
    write_frame(&frames[1], "2026-09-12T22:05:00");
    let originals = frames.clone().map(|path| support::digest(&path));
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let catalog = library.catalog();
    let location = library
        .register_location(NativePath::from_path(&root), "Cold-1".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let (_, detail) = only_session(&library).await;
    let m31 = target_of(&detail).unwrap().1.unwrap();
    let equipment = decide_and_confirm(&library, &detail, m31).await;
    let retired_session = detail.summary.session.id;
    let decisions = |associations: &[Association]| {
        associations.iter().map(|a| (a.kind, a.state.clone(), a.subject_id)).collect::<Vec<_>>()
    };
    let held = decisions(&catalog.session(retired_session).await.unwrap().associations);
    assert_eq!(
        held,
        [
            (AssociationKind::Equipment, AssociationState::Confirmed, Some(equipment)),
            (AssociationKind::Target, AssociationState::Confirmed, Some(m31)),
        ]
    );

    // Cold-1 goes offline and is retired.
    let unplugged = temp.path().join("Cold-1 unplugged");
    std::fs::rename(&root, &unplugged).unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Failed);
    let review = library.review_retire_location(location.id).await.unwrap();
    library.retire_location(review.id, location.id, review.expected_revision).await.unwrap();

    // Its folder registers again: the copies form a new session from their own
    // evidence, and the retired session keeps its copies and confirmations.
    std::fs::rename(&unplugged, &root).unwrap();
    let again = library
        .register_location(NativePath::from_path(&root), "Cold-1".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, again.id).await.state, ScanState::Completed);
    let fresh = catalog.location_assets(again.id).await.unwrap();
    assert!(
        fresh.iter().all(|asset| asset.quality == Quality::Unreviewed
            && asset.quality_basis.is_none()
            && asset.effective == asset.observed),
        "no retired decision or correction transfers: {fresh:?}"
    );
    let fresh_ids: BTreeSet<Uuid> = fresh.iter().map(|asset| asset.id).collect();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let holders: Vec<&Session> = sessions
        .iter()
        .map(|summary| &summary.session)
        .filter(|session| session.asset_ids.iter().any(|id| fresh_ids.contains(id)))
        .collect();
    assert_eq!(holders.len(), 1, "{sessions:?}");
    let renewed = holders[0];
    assert_ne!(renewed.id, retired_session, "the retired session absorbs no new asset");
    assert_eq!(renewed.asset_ids.iter().copied().collect::<BTreeSet<_>>(), fresh_ids);
    let history = catalog.session(retired_session).await.unwrap();
    assert_eq!(history.summary.session.asset_ids, detail.summary.session.asset_ids);
    assert_eq!(decisions(&history.associations), held);
    let own = catalog.session(renewed.id).await.unwrap();
    assert_eq!(
        decisions(&own.associations),
        [(AssociationKind::Target, AssociationState::Suggested, Some(m31))],
        "only its own header evidence suggests a Target"
    );
    let coverage = catalog.target_coverage(m31).await.unwrap();
    let totals = (
        summed(&coverage, |c| c.captured_seconds),
        summed(&coverage, |c| c.usable_seconds),
        summed(&coverage, |c| c.unreviewed_seconds),
    );
    assert_eq!(totals, (600.0, 0.0, 600.0), "{coverage:?}");
    assert_eq!(coverage.covered_location_ids, vec![again.id]);
    for (path, digest) in frames.iter().zip(&originals) {
        assert_eq!(&support::digest(path), digest, "originals unchanged");
    }
}

/// LIB-AC-16, record §6 (Hide and Move to Trash of a master list the
/// sessions that use it): an offline calibration location's retire review
/// names each light session whose pins bind its files, by its pinned kinds;
/// an offline light location's review names the Project holding its copies
/// (`project_capture_copies`). No View or Result holds anything.
#[cfg(unix)]
#[tokio::test]
async fn retire_reviews_name_session_pins_and_project_copies() {
    use apply_support::{DARKS, HA, OIII};
    let world = apply_support::world(ViewMode::Symlinks).await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let dark = world.asset_at(&world.calibration, DARKS[0]).await.id;
    let mut lights = BTreeSet::new();
    for session in [ha, oiii] {
        let assets = world.catalog().session(session).await.unwrap().assets;
        lights.extend(assets.iter().map(|asset| asset.id));
    }
    for location in [&world.calibration, &world.captures] {
        let root = location.path.to_path_buf().unwrap();
        std::fs::rename(&root, root.with_extension("unplugged")).unwrap();
        assert_eq!(scan_to_end(&world.library, location.id).await.state, ScanState::Failed);
    }

    let review = world.library.review_retire_location(world.calibration.id).await.unwrap();
    let mut pinning = [ha, oiii];
    pinning.sort();
    let named: Vec<(ReferenceKind, Uuid)> =
        review.references.iter().map(|reference| (reference.kind, reference.id)).collect();
    let expected: Vec<(ReferenceKind, Uuid)> =
        pinning.iter().map(|session| (ReferenceKind::Calibration, *session)).collect();
    assert_eq!(named, expected, "{:#?}", review.references);
    for reference in &review.references {
        assert!(reference.name.contains("dark, flat pinned on session"), "{}", reference.name);
        assert!(reference.asset_ids.contains(&dark), "both sessions pin the 300 s darks");
    }

    let review = world.library.review_retire_location(world.captures.id).await.unwrap();
    let [reference] = review.references.as_slice() else { panic!("{:#?}", review.references) };
    assert_eq!(
        (reference.kind, reference.id, reference.name.as_str()),
        (ReferenceKind::Project, world.project, apply_support::PROJECT)
    );
    let held: BTreeSet<Uuid> = reference.asset_ids.iter().copied().collect();
    assert_eq!(held, lights, "the held sessions' copies, not the unheld gain 0 light");
}

/// Keeps M 31 as a library Target, as a user who chose it once has: only the
/// library's Targets associate from pointing, never the bundled seed (J28 S13).
async fn keep_m31(library: &Library) {
    let query = TargetQuery { text: Some("M31".into()), cone: None, limit: 1 };
    let m31 = library.search_targets(&query).await.unwrap().remove(0).candidate;
    library.catalog().record_seed_target(&m31).await.unwrap();
}

/// Light frames pointed at `ra`/`dec` with no `OBJECT`; `optics` adds a focal
/// length and pixel size, without which the camera field is unknown.
fn pointed_fields(
    ra: &'static str,
    dec: &'static str,
    optics: bool,
) -> Vec<(&'static str, &'static str)> {
    let mut fields = vec![
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'Ha'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-09-18T22:00:00Z'"),
        ("RA", ra),
        ("DEC", dec),
    ];
    if optics {
        fields.extend([("FOCALLEN", "1"), ("XPIXSZ", "3.76")]);
    }
    fields
}

/// The stored Target association of the one session a scan of `fields` forms,
/// after `prepare` filled the library and the library was reopened, so every
/// saved Target is read back from the catalog.
async fn scanned_target_state<F, Fut>(
    fields: &[(&str, &str)],
    prepare: F,
) -> (AssociationState, Option<Uuid>)
where
    F: FnOnce(Arc<Library>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    support::fits(&root.join("light.fits"), fields).unwrap();
    let database = temp.path().join("library.sqlite");
    prepare(Library::open(&database, None).await.unwrap()).await;
    let library = Library::open(&database, None).await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    let detail = library.catalog().session(sessions[0].session.id).await.unwrap();
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| (association.state.clone(), association.subject_id))
        .unwrap()
}

fn user_target_at(designation: &str, ra_deg: f64, dec_deg: f64) -> TargetCandidate {
    platevault_core::targets::user_target(&platevault_core::targets::UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: platevault_core::targets::ObjectType::EmissionNebula,
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
    })
    .unwrap()
}

const fn extent(major_arcmin: f64, minor_arcmin: f64) -> AngularSize {
    AngularSize { major_arcmin, minor_arcmin: Some(minor_arcmin), pa_deg: None }
}

/// J28 S13: the bundled seed only offers Targets, so pointing at M 31 with no
/// library Target leaves the session unresolved; so does a library Target of
/// known extent whose centre is merely inside the camera field.
#[tokio::test]
async fn neither_a_seed_hit_nor_a_merely_framed_target_changes_the_session() {
    let at_m31 = pointed_fields("10.684708", "41.26875", true);
    let seed_only = scanned_target_state(&at_m31, |_| async {}).await;
    assert_eq!(seed_only, (AssociationState::Unresolved, None), "seed hits are no candidates");

    // M 32's centre is in the huge field around M 31, its footprint is not.
    let framed = scanned_target_state(&at_m31, |library| async move {
        let mut near = user_target_at("Near M 31", 10.674_25, 40.865_28);
        near.angular_size = Some(extent(8.7, 6.5));
        library.catalog().save_target(&near, None).await.unwrap();
    })
    .await;
    assert_eq!(framed, (AssociationState::Unresolved, None), "known not to contain the pointing");
}

/// A library Target with no extent pointed at, with the camera field unknown:
/// containment is unknown, so the session asks for a review.
#[tokio::test]
async fn a_library_target_of_unknown_extent_pointed_at_needs_review() {
    let unknown_field = pointed_fields("120.0", "-10.0", false);
    let state = scanned_target_state(&unknown_field, |library| async move {
        let mine = user_target_at("My nebula", 120.0, -10.0);
        library.catalog().save_target(&mine, None).await.unwrap();
    })
    .await;
    assert_eq!(state, (AssociationState::NeedsReview, None));
}

/// A stored extent survives the save: a user Target's own extent associates
/// after a reopen, and a saved size smaller than the seed's is the one used.
#[tokio::test]
async fn a_saved_targets_extent_survives_a_reopen_and_decides_containment() {
    let off_centre = pointed_fields("120.1", "-10.0", true);
    let mine = user_target_at("My nebula", 120.0, -10.0);
    let id = mine.id;
    let state = scanned_target_state(&off_centre, |library| async move {
        let mut sized = mine;
        sized.angular_size = Some(extent(30.0, 30.0));
        library.catalog().save_target(&sized, None).await.unwrap();
    })
    .await;
    assert_eq!(state, (AssociationState::Suggested, Some(id)), "its own extent holds the pointing");

    // 10' east of M 31's centre: inside the seed's 199.5' x 70.8', outside 2'.
    let near_m31 = pointed_fields("10.907", "41.26875", true);
    let state = scanned_target_state(&near_m31, |library| async move {
        let query = TargetQuery { text: Some("M31".into()), cone: None, limit: 1 };
        let mut m31 = library.search_targets(&query).await.unwrap().remove(0).candidate;
        assert!(m31.angular_size.is_some_and(|size| size.major_arcmin > 100.0));
        m31.angular_size = Some(extent(2.0, 2.0));
        library.catalog().record_seed_target(&m31).await.unwrap();
    })
    .await;
    assert_eq!(state, (AssociationState::Unresolved, None), "the saved 2' extent, not the seed's");
}

/// D-W124: admission recomputes containment against the current library
/// Targets instead of trusting the stored suggestion. A scan with only M 31
/// saved suggests M 31 for frames pointed at M 32, inside both footprints.
/// Adding M 32 afterwards, with no rescan, makes the pointing ambiguous:
/// M 31 no longer counts as confirmed, though the stored row still names it.
#[tokio::test]
async fn a_target_added_after_the_scan_makes_the_pointing_ambiguous_at_admission() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    support::fits(&root.join("light.fits"), &pointed_fields("10.67427", "40.86517", true)).unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let stored_target = |detail: &persistence_library::SessionDetail| {
        detail
            .associations
            .iter()
            .find(|association| association.kind == AssociationKind::Target)
            .map(|association| (association.state.clone(), association.subject_id))
            .unwrap()
    };
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = sessions[0].session.id;
    let stored = library.catalog().session(session).await.unwrap();
    let (state, subject) = stored_target(&stored);
    assert_eq!(state, AssociationState::Suggested, "M 31 is the one saved match");
    let confirmed = || async {
        library.catalog().session_admission(session).await.unwrap().intake.target_confirmed
    };
    assert!(confirmed().await, "the sole containing Target counts as confirmed");

    let query = TargetQuery { text: Some("M32".into()), cone: None, limit: 1 };
    let m32 = library.search_targets(&query).await.unwrap().remove(0).candidate;
    assert_eq!(m32.designation, "M 32");
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();

    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (state, subject), "no rescan: the row is unchanged");
    assert!(!confirmed().await, "two containing Targets: M 31 no longer counts as confirmed");
}

/// Two lights at M 32's centre in one session, scanned with M 31 kept when
/// `keep_m31` is set; the library, the session and the temp dir holding them.
async fn scanned_at_m32(keep: bool) -> (tempfile::TempDir, Arc<Library>, Uuid) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    for (name, date) in
        [("light_1.fits", "'2026-09-18T22:00:00Z'"), ("light_2.fits", "'2026-09-18T22:05:00Z'")]
    {
        let mut fields = pointed_fields("10.67427", "40.86517", true);
        fields.retain(|(key, _)| *key != "DATE-OBS");
        fields.push(("DATE-OBS", date));
        support::fits(&root.join(name), &fields).unwrap();
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    if keep {
        keep_m31(&library).await;
    }
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "both lights form one session");
    let session = sessions[0].session.id;
    (temp, library, session)
}

async fn seed_target(library: &Library, text: &str) -> TargetCandidate {
    let query = TargetQuery { text: Some(text.into()), cone: None, limit: 1 };
    library.search_targets(&query).await.unwrap().remove(0).candidate
}

fn stored_target(detail: &persistence_library::SessionDetail) -> (AssociationState, Option<Uuid>) {
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| (association.state.clone(), association.subject_id))
        .unwrap()
}

/// D-W124: the one current Target holding the pointing is the session's
/// Target, whatever the stored suggestion names. After M 32 is added and
/// M 31 shrinks to 2', only M 32 holds the lights: admission takes it and
/// Create Project prefills it, with no rescan. Adding the first matching
/// Target after a scan of an empty library does the same.
#[tokio::test]
async fn the_sole_current_match_is_the_target_after_a_shrink_or_a_first_add() {
    let (_temp, library, session) = scanned_at_m32(true).await;
    let m31 = seed_target(&library, "M31").await;
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)));
    let m32 = seed_target(&library, "M32").await;
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let narrow = TargetCandidate { angular_size: Some(extent(2.0, 2.0)), ..m31.clone() };
    library.catalog().record_seed_target(&narrow).await.unwrap();
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)), "no rescan");
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(intake.target_confirmed, "M 32 alone holds the lights");
    let read = library.session(session).await.unwrap();
    assert_eq!(read.current_target, Some(m32.id), "the session read names the resolved Target");
    let prefill = library.catalog().project_prefill(session).await.unwrap();
    assert_eq!(prefill.subjects[0].target_id, m32.id, "the joined Target is M 32");
    assert_eq!(prefill.name, "M 32");
    assert_eq!(
        library
            .catalog()
            .session_filter_counts(InventoryProbe::default())
            .await
            .unwrap()
            .needs_target,
        0
    );

    let (_temp, library, session) = scanned_at_m32(false).await;
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored).1, None, "nothing was saved at the scan");
    assert_eq!(library.session(session).await.unwrap().current_target, None);
    let m32 = seed_target(&library, "M32").await;
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(intake.target_confirmed, "the first matching Target is the session's");
    assert_eq!(library.session(session).await.unwrap().current_target, Some(m32.id));
    let prefill = library.catalog().project_prefill(session).await.unwrap();
    assert_eq!(prefill.subjects[0].target_id, m32.id);
}

/// D-W124, review probe: every reader of a session's Target follows the
/// current association, never the stored suggestion. Two 300 s lights scanned
/// with only M 31 saved store M 31; adding M 32 and shrinking M 31 to 2', with
/// no rescan, moves them to M 32. Archive naming, coverage, Target activity,
/// My Targets marks and Project candidates all name M 32 and credit M 31
/// nothing.
#[tokio::test]
async fn every_target_reader_follows_the_current_association_not_the_stored_row() {
    let (_temp, library, session) = scanned_at_m32(true).await;
    let catalog = library.catalog();
    let m31 = seed_target(&library, "M31").await;
    let m32 = seed_target(&library, "M32").await;
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Probe rig".into(),
        camera: None,
        telescope: None,
        focal_length_mm: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let rig = catalog.save_equipment(&rig, None).await.unwrap();
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session_of(&current)], rig.id).await.unwrap();
    let project_on = |name: &'static str, target: Uuid| {
        let input = ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target, name: None }],
            rig_ids: vec![rig.id],
            goals: Vec::new(),
        };
        async move { catalog.create_project(&input).await.unwrap() }
    };
    let on_m31 = project_on("On M 31", m31.id).await;
    let sessions = BTreeSet::from([session]);
    let captured = |coverage: TargetCoverage| -> f64 {
        coverage.contributions.iter().map(|c| c.captured_seconds).sum()
    };
    let candidate_sessions = |project: Uuid| async move {
        let found = catalog.project_candidates(project).await.unwrap();
        found.into_iter().map(|candidate| candidate.session_id).collect::<Vec<_>>()
    };

    // Before: M 31 is the one current match, as stored.
    let names = catalog.archive_assets(&sessions).await.unwrap();
    assert!(names.iter().all(|a| a.target.as_deref() == Some("M 31")), "{names:?}");
    assert!((captured(catalog.target_coverage(m31.id).await.unwrap()) - 600.0).abs() < 1e-9);
    assert_eq!(candidate_sessions(on_m31.id).await, [session]);

    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let narrow = TargetCandidate { angular_size: Some(extent(2.0, 2.0)), ..m31.clone() };
    catalog.record_seed_target(&narrow).await.unwrap();
    let stored = catalog.session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)), "no rescan");
    let on_m32 = project_on("On M 32", m32.id).await;

    let names = catalog.archive_assets(&sessions).await.unwrap();
    assert_eq!(names.len(), 2);
    assert!(names.iter().all(|a| a.target.as_deref() == Some("M 32")), "{names:?}");
    assert!(captured(catalog.target_coverage(m31.id).await.unwrap()).abs() < 1e-9);
    assert!((captured(catalog.target_coverage(m32.id).await.unwrap()) - 600.0).abs() < 1e-9);
    let activity = catalog.target_activity().await.unwrap();
    assert!(!activity.contains_key(&m31.id), "M 31 has no session now");
    assert_eq!(activity.get(&m32.id).map(|a| a.sessions), Some(1));
    let marks = catalog.my_target_marks().await.unwrap();
    assert!(marks.sessions.contains(&m32.id) && !marks.sessions.contains(&m31.id));
    assert_eq!(candidate_sessions(on_m31.id).await, Vec::<Uuid>::new());
    assert_eq!(candidate_sessions(on_m32.id).await, [session]);
}

/// D-W124: a version 32 catalog's saved Targets have no stored extent after
/// the upgrade (`upgrade_from_32`). Admission reads the bundled seed's extent
/// for them, as the scan does, so a scan's sole match admits.
#[tokio::test]
async fn an_upgraded_target_without_a_stored_extent_admits_on_the_seed_extent() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let options = SqliteConnectOptions::new().filename(&db).create_if_missing(true);
    let mut raw = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("../../persistence/library/tests/fixtures/catalog_v32.sql"))
        .execute(&mut raw)
        .await
        .unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    support::fits(&root.join("light.fits"), &pointed_fields("10.907", "41.26875", true)).unwrap();
    let library = Library::open(&db, None).await.unwrap();
    keep_m31(&library).await;
    let m31 = seed_target(&library, "M31").await;
    // What the upgrade leaves on a Target saved before version 33.
    sqlx::raw_sql(
        "UPDATE targets SET size_major_arcmin = NULL, size_minor_arcmin = NULL, \
         size_pa_deg = NULL; \
         UPDATE catalog_meta SET value = value + 1 WHERE key = 'target_generation'",
    )
    .execute(&mut raw)
    .await
    .unwrap();
    raw.close().await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = sessions[0].session.id;
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)), "the scan");
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(intake.target_confirmed, "admission reads the same seed extent");
}

/// D-W124: with both M 31 and M 32 holding the lights, the session needs a
/// Target: it is counted in "Needs a Target", not ready, and Create Project
/// prefills no Target.
#[tokio::test]
async fn an_ambiguous_pointing_needs_a_target_in_the_filter_and_the_prefill() {
    let (_temp, library, session) = scanned_at_m32(true).await;
    let m32 = seed_target(&library, "M32").await;
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(!intake.target_confirmed);
    let counts = library.catalog().session_filter_counts(InventoryProbe::default()).await.unwrap();
    assert_eq!((counts.needs_target, counts.not_in_any_project), (1, 0));
    let query =
        SessionQuery { filter: Some(SessionFilter::NeedsTarget), ..SessionQuery::default() };
    let listed = library.catalog().list_sessions(&query).await.unwrap();
    assert_eq!(listed.iter().map(|row| row.session.id).collect::<Vec<_>>(), [session]);
    let prefill = library.catalog().project_prefill(session).await.unwrap_err();
    assert!(matches!(prefill, LibraryError::InvalidInput(_)), "{prefill:?}");
}
