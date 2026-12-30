// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use super::*;
use crate::inventory::{OsVolumes, Probed, VolumeCache, VolumeProbe};
use crate::scan_support::scan_to_end;
use crate::{ExpectedAsset, Quality};

#[test]
fn a_volume_is_low_just_below_the_configured_share_and_not_at_it() {
    let capacity = 1_000_000_000_000;
    let default = StorageSettings::default();
    assert_eq!(default.low_space_percent, 10, "10% by default (owner, 2026-11-02)");
    for storage in [default, StorageSettings { low_space_percent: 25, default_archive: None }] {
        let at = capacity / 100 * u64::from(storage.low_space_percent);
        assert!(storage.is_low(at - 1, capacity), "just below the share is low: {storage:?}");
        assert!(!storage.is_low(at, capacity), "exactly the share is not low: {storage:?}");
        assert!(!storage.is_low(capacity, capacity));
        assert!(storage.is_low(0, capacity));
    }
    let between = capacity / 100 * 15;
    assert!(!default.is_low(between, capacity), "15% free is not low at 10%");
    assert!(
        StorageSettings { low_space_percent: 25, default_archive: None }.is_low(between, capacity),
        "but is at 25%"
    );
    let widest = StorageSettings {
        low_space_percent: *StorageSettings::LOW_SPACE_PERCENT.end(),
        default_archive: None,
    };
    assert!(!widest.is_low(u64::MAX, u64::MAX), "no overflow at the largest volume");
}

fn target_basis(detail: &SessionDetail) -> BTreeMap<Uuid, ObservationFingerprint> {
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| association.observation_basis.clone())
        .expect("the scan recorded a target assessment")
}

/// Frames whose `OBJECT` does not name the Target, so the pointing alone
/// suggests it and nothing confirms.
async fn scanned_library(
    temp: &tempfile::TempDir,
    roots: &[&str],
) -> (Arc<Library>, Vec<Location>, Vec<(std::path::PathBuf, String)>) {
    scanned_library_of(temp, roots, "Wide field").await
}

async fn scanned_library_of(
    temp: &tempfile::TempDir,
    roots: &[&str],
    object: &str,
) -> (Arc<Library>, Vec<Location>, Vec<(std::path::PathBuf, String)>) {
    let object = format!("'{object}'");
    let fields = [
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'Ha'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-09-18T22:00:00'"),
        ("OBJECT", object.as_str()),
        ("RA", "10.684708"),
        ("DEC", "41.26875"),
        ("FOCALLEN", "1"),
        ("XPIXSZ", "3.76"),
    ];
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    // Only library Targets associate from pointing (J28 S13): keep M 31.
    let m31 = library
        .targets
        .search(
            &crate::targets::TargetQuery { text: Some("M31".into()), cone: None, limit: 1 },
            &[],
        )
        .unwrap()
        .remove(0)
        .candidate;
    library.catalog.record_seed_target(&m31).await.unwrap();
    let mut locations = Vec::new();
    let mut originals = Vec::new();
    for name in roots {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let light = root.join("light.fits");
        super::fixtures::fits(&light, &fields).unwrap();
        originals.push((light.clone(), super::fixtures::digest(&light)));
        let location = library
            .register_location(NativePath::from_path(&root), (*name).into(), LocationRole::Captures)
            .await
            .unwrap();
        locations.push(location);
    }
    (library, locations, originals)
}

fn unchanged(originals: &[(std::path::PathBuf, String)]) {
    for (path, digest) in originals {
        assert_eq!(&super::fixtures::digest(path), digest, "{}", path.display());
    }
}

#[tokio::test]
async fn correction_entry_preview_batches_and_confirm_reuses_header_results() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, _) = scanned_library(&temp, &["captures"]).await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    let asset = library.catalog.location_assets(locations[0].id).await.unwrap().remove(0);
    let expected = [ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }];
    let corrections = [CorrectionInput {
        asset_id: asset.id,
        field: "camera".into(),
        value: serde_json::Value::String("ASI2600".into()),
    }];
    persistence_library::Catalog::reset_correction_entry_batch_reads_for_test();
    let preview = library.preview_correction(&expected, &corrections).await.unwrap();
    assert_eq!(persistence_library::Catalog::correction_entry_batch_reads_for_test(), 1);
    persistence_library::Catalog::reset_correction_entry_batch_reads_for_test();
    library.patched_entry_header_reads.store(0, Ordering::Relaxed);
    library.confirm_correction(preview.id, &expected).await.unwrap();
    assert_eq!(persistence_library::Catalog::correction_entry_batch_reads_for_test(), 1);
    assert_eq!(library.patched_entry_header_reads.load(Ordering::Relaxed), 0);
}
#[tokio::test]
async fn correction_entry_refusal_cache_evicts_older_previews() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, _) = scanned_library(&temp, &["captures"]).await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    let asset = library.catalog.location_assets(locations[0].id).await.unwrap().remove(0);
    let expected = [ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }];
    let corrections = [CorrectionInput {
        asset_id: asset.id,
        field: "camera".into(),
        value: serde_json::Value::String("ASI2600".into()),
    }];
    let mut oldest_preview = None;
    let mut newest_preview = None;
    for _ in 0..(PATCHED_ENTRY_REFUSAL_CACHE_CAPACITY * 2) {
        let preview = library.preview_correction(&expected, &corrections).await.unwrap();
        oldest_preview.get_or_insert(preview.id);
        newest_preview = Some(preview.id);
    }

    let cache = library.patched_entry_refusals.lock().await;
    assert_eq!(cache.entries.len(), PATCHED_ENTRY_REFUSAL_CACHE_CAPACITY);
    assert!(!cache.entries.contains_key(&oldest_preview.unwrap()));
    assert!(cache.entries.contains_key(&newest_preview.unwrap()));
    assert_eq!(cache.insertion_order.len(), PATCHED_ENTRY_REFUSAL_CACHE_CAPACITY);
}

#[tokio::test]
async fn correction_entry_confirm_without_preview_cache_revalidates_headers() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, _) = scanned_library(&temp, &["captures"]).await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    let asset = library.catalog.location_assets(locations[0].id).await.unwrap().remove(0);
    let expected = [ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }];
    let corrections = [CorrectionInput {
        asset_id: asset.id,
        field: "camera".into(),
        value: serde_json::Value::String("x".repeat(69)),
    }];
    let preview = library
        .catalog
        .preview_correction(&expected, &corrections, Intake(&FramingMargins::default()))
        .await
        .unwrap();
    persistence_library::Catalog::reset_correction_entry_batch_reads_for_test();
    let result = library.confirm_correction(preview.id, &expected).await;
    assert!(matches!(result, Err(LibraryError::CorrectionUndeliverable { .. })));
    assert_eq!(persistence_library::Catalog::correction_entry_batch_reads_for_test(), 1);
    assert_eq!(library.patched_entry_header_reads.load(Ordering::Relaxed), 1);
}
/// A writer committing between the session read and the record of its
/// assessment is the scan-time race; it is injected here deterministically.
#[tokio::test]
async fn a_decision_committed_after_the_session_read_is_refused_then_re_read() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, originals) = scanned_library(&temp, &["captures"]).await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    let sessions = library.catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let session_id = sessions[0].session.id;
    let stale = library.catalog.session(session_id).await.unwrap();
    let asset = &stale.assets[0];
    let expected = ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    library
        .catalog
        .set_quality(&[expected], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();

    let (generation, saved) = library.saved_targets_at().await.unwrap();
    let refused = library.record_assessment(&stale, generation, &saved).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { .. }), "{refused:?}");
    let skipped = library.catalog.session(session_id).await.unwrap();
    assert_eq!(target_basis(&skipped), target_basis(&stale), "nothing recorded");
    assert!(target_basis(&skipped)[&asset.id].content_sha256.is_none());

    library.refresh_session_suggestion(session_id, generation, &saved).await.unwrap();
    let refreshed = library.catalog.session(session_id).await.unwrap();
    let current = &refreshed.assets[0].fingerprint;
    assert!(current.content_sha256.is_some(), "the decision bound the reviewed bytes");
    assert_eq!(&target_basis(&refreshed)[&asset.id], current, "re-read and re-derived");
    unchanged(&originals);
}

#[tokio::test]
async fn conflicting_assessments_are_retried_then_reported_and_marked_for_review() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, originals) = scanned_library(&temp, &["captures"]).await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    let session_id =
        library.catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.id;
    let (generation, saved) = library.saved_targets_at().await.unwrap();
    let target_state = |detail: &SessionDetail| {
        detail
            .associations
            .iter()
            .find(|association| association.kind == AssociationKind::Target)
            .map(|association| (association.state.clone(), association.provenance.clone()))
    };

    // Two concurrent writers in a row: the third read records the assessment.
    library.forced_conflicts.store(ASSESSMENT_ATTEMPTS - 1, Ordering::Release);
    library.refresh_session_suggestion(session_id, generation, &saved).await.unwrap();
    assert_eq!(library.forced_conflicts.load(Ordering::Acquire), 0, "every attempt used");
    let recorded = library.catalog.session(session_id).await.unwrap();
    assert_eq!(target_state(&recorded).unwrap().0, AssociationState::Suggested);

    // Conflicting through every re-read: reported, never silently dropped.
    library.forced_conflicts.store(ASSESSMENT_ATTEMPTS, Ordering::Release);
    let error =
        library.refresh_session_suggestion(session_id, generation, &saved).await.unwrap_err();
    assert!(matches!(error, LibraryError::Conflict { .. }), "{error:?}");
    // The scan's final pass marks the session for review instead.
    library.forced_conflicts.store(ASSESSMENT_ATTEMPTS, Ordering::Release);
    library.refresh_target_suggestions(locations[0].id).await.unwrap();
    let marked = library.catalog.session(session_id).await.unwrap();
    assert_eq!(
        target_state(&marked).unwrap(),
        (
            AssociationState::NeedsReview,
            crate::Provenance::Inferred { rule: "assessment-conflict".into() }
        ),
        "observable instead of a stale Suggested row"
    );

    // A confirmed correction reports it in associationRefresh.
    let expected: Vec<ExpectedAsset> = marked
        .assets
        .iter()
        .map(|asset| ExpectedAsset {
            asset_id: asset.id,
            decision_revision: asset.decision_revision,
            fingerprint: asset.fingerprint.clone(),
        })
        .collect();
    let corrections: Vec<crate::CorrectionInput> = expected
        .iter()
        .map(|asset| crate::CorrectionInput {
            asset_id: asset.asset_id,
            field: "object".into(),
            value: serde_json::json!("M 31"),
        })
        .collect();
    let preview = library.preview_correction(&expected, &corrections).await.unwrap();
    library.forced_conflicts.store(usize::MAX, Ordering::Release);
    let confirmed = library.confirm_correction(preview.id, &expected).await.unwrap();
    let reported = confirmed.association_refresh.expect("the conflict is reported");
    assert_eq!(reported.code.as_str(), "conflict");
    unchanged(&originals);
}

/// Walk a location into a still-running scan operation without finishing it.
async fn walk_without_finishing(library: &Arc<Library>, location: &Location) -> Uuid {
    let operation = library.catalog.begin_scan(location.id, None).await.unwrap();
    let catalog = Arc::clone(&library.catalog);
    let handle = tokio::runtime::Handle::current();
    let walked = location.clone();
    let id = operation.id;
    blocking(move || {
        inventory::scan(
            &walked,
            &ScanOptions::default(),
            |batch| {
                let identity = inventory::validate_location_root(&walked)?;
                handle.block_on(catalog.apply_scan_batch(
                    id,
                    &identity,
                    &batch,
                    Intake(&FramingMargins::default()),
                ))?;
                Ok(())
            },
            &AtomicBool::new(false),
        )
    })
    .await
    .unwrap();
    id
}

async fn hashed(library: &Arc<Library>, locations: &[Location]) -> usize {
    let mut hashed = 0;
    for location in locations {
        for asset in library.catalog.location_assets(location.id).await.unwrap() {
            hashed += usize::from(asset.fingerprint.content_sha256.is_some());
        }
    }
    hashed
}

#[tokio::test]
async fn duplicate_hashing_runs_only_for_readable_uncanceled_walks_and_reports_progress() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, originals) = scanned_library(&temp, &["T7", "NAS"]).await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    // The index's own duplicate scan (LIB-AC-43) settles before the second walk.
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let rows = library.catalog.activity_operations(None, 0, 100).await.unwrap();
            if rows.iter().any(|row| {
                row.kind == crate::ActivityKind::DuplicateScan && row.status.is_terminal()
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let id = walk_without_finishing(&library, &locations[1]).await;
    let clear = Arc::new(AtomicBool::new(false));
    for state in [ScanState::Canceled, ScanState::Failed] {
        library.verify_copies(id, state, &clear).await.unwrap();
    }
    library
        .verify_copies(id, ScanState::Completed, &Arc::new(AtomicBool::new(true)))
        .await
        .unwrap();
    assert_eq!(hashed(&library, &locations).await, 0, "canceled or failed walks hash nothing");

    let mut progress = library.subscribe_scan_progress();
    library.verify_copies(id, ScanState::Completed, &clear).await.unwrap();
    assert_eq!(hashed(&library, &locations).await, 2, "both copies hashed");
    let event = progress.try_recv().expect("a progress event per bound chunk");
    assert_eq!((event.progress.duplicate_candidates, event.progress.duplicates_verified), (2, 2));
    unchanged(&originals);
}

/// This host's volume under a swappable stable id: the id its handles
/// report and its probe answers. Counts the probes.
struct Swappable {
    mounted: Arc<std::sync::Mutex<String>>,
    probes: Arc<std::sync::atomic::AtomicUsize>,
}

impl VolumeProbe for Swappable {
    fn probe(&self, path: &Path, meta: &std::fs::Metadata) -> Result<Probed, LibraryError> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        let mut probed = OsVolumes.probe(path, meta)?;
        probed.volume.stable_id = Some(self.mounted.lock().unwrap().clone());
        Ok(probed)
    }

    fn handle_volume(
        &self,
        _path: &Path,
        _meta: &std::fs::Metadata,
    ) -> Option<crate::inventory::HandleVolume> {
        let id = self.mounted.lock().unwrap().clone();
        Some(crate::inventory::HandleVolume { id, mount: String::new() })
    }
}

/// On Windows each contained read probed the volume three times, each a
/// PowerShell CIM query (astro-plan-c6fna). The reads of one run probe
/// each root's volume once, and again when the volume's id changes.
#[tokio::test]
async fn a_run_of_reads_probes_each_root_volume_once_and_again_after_a_swap() {
    const READS: usize = 5;
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, originals) = scanned_library(&temp, &["T7", "NAS"]).await;
    let mut assets = Vec::new();
    for location in &locations {
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        assets.extend(library.catalog.location_assets(location.id).await.unwrap());
    }
    let registered = locations[0].identity.volume.stable_id.clone().unwrap();
    let mounted = Arc::new(std::sync::Mutex::new(registered.clone()));
    let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let run = InventoryProbe {
        volumes: Arc::new(VolumeCache::over(Swappable {
            mounted: Arc::clone(&mounted),
            probes: Arc::clone(&probes),
        })),
    };
    let read = |asset: Uuid| library.catalog.open_contained(asset, run.clone(), |_| Ok(()));
    let probe_count = || probes.load(Ordering::SeqCst);

    for _ in 0..READS {
        for asset in &assets {
            read(asset.id).await.unwrap();
        }
    }
    assert_eq!(
        probe_count(),
        locations.len(),
        "{} reads probe each of {} roots once",
        READS * assets.len(),
        locations.len()
    );

    *mounted.lock().unwrap() = "0BADF00D".into();
    let refused = read(assets[0].id).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "identity_conflict", "{refused}");
    assert_eq!(probe_count(), locations.len() + 1, "the swapped volume is probed again");

    *mounted.lock().unwrap() = registered;
    read(assets[0].id).await.unwrap();
    assert_eq!(probe_count(), locations.len() + 1, "the registered volume's probe still holds");
    unchanged(&originals);
}

#[tokio::test]
async fn name_centre_and_pointing_together_confirm_the_target_and_less_does_not() {
    let session_target = |detail: &SessionDetail| {
        detail
            .associations
            .iter()
            .find(|association| association.kind == AssociationKind::Target)
            .map(|association| association.state.clone())
    };
    for (object, want) in [
        ("M31 L", AssociationState::Confirmed),
        ("Wide field", AssociationState::Suggested),
        ("M310", AssociationState::Suggested),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (library, locations, _) = scanned_library_of(&temp, &["captures"], object).await;
        assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
        let id =
            library.catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.id;
        let detail = library.catalog.session(id).await.unwrap();
        assert_eq!(session_target(&detail), Some(want), "{object}");
    }
}

#[tokio::test]
async fn an_automatic_confirmation_is_inferred_logged_as_the_system_and_yields_to_a_person() {
    let temp = tempfile::tempdir().unwrap();
    let (library, locations, _) = scanned_library_of(&temp, &["captures"], "M31 L").await;
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    let stored = |detail: &SessionDetail| {
        detail
            .associations
            .iter()
            .find(|association| association.kind == AssociationKind::Target)
            .cloned()
            .unwrap()
    };
    let id = library.catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.id;
    let auto = stored(&library.catalog.session(id).await.unwrap());
    assert_eq!(auto.state, AssociationState::Confirmed);
    assert_eq!(
        auto.provenance,
        crate::Provenance::Inferred { rule: crate::targets::AUTO_CONFIRM_RULE.into() }
    );
    // The row says what it relied on: the name, the centre and the pointing.
    let held = |want: fn(&crate::EvidenceItem) -> bool| auto.evidence.iter().any(want);
    assert!(held(|e| matches!(e, crate::EvidenceItem::Header { field, .. } if field == "OBJECT")));
    assert!(held(|e| matches!(e, crate::EvidenceItem::Coordinates { qualified: true, .. })));
    assert!(held(|e| matches!(e, crate::EvidenceItem::Footprint { qualified: true, .. })));
    // The Activity feed records the system's action, not a user decision.
    let rows = library.catalog.activity_operations(None, 0, 100).await.unwrap();
    let actions: Vec<_> = rows
        .iter()
        .filter(|row| row.action.as_deref().is_some_and(|a| a.starts_with("target_")))
        .map(|row| (row.action.clone().unwrap(), row.actor))
        .collect();
    assert_eq!(actions, [("target_auto_confirm".to_owned(), Some(crate::ActivityActor::System))]);
    // A rescan keeps the row.
    assert_eq!(scan_to_end(&library, locations[0].id).await.state, ScanState::Completed);
    assert_eq!(stored(&library.catalog.session(id).await.unwrap()).provenance, auto.provenance);
    // A person's own choice replaces it.
    let detail = library.catalog.session(id).await.unwrap();
    let session = detail.summary.session;
    let expected = platevault_model::ExpectedSession {
        session_id: id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    library.catalog.associate_target(&[expected], auto.subject_id.unwrap()).await.unwrap();
    let chosen = stored(&library.catalog.session(id).await.unwrap());
    assert_eq!(
        (chosen.state, chosen.provenance),
        (AssociationState::Confirmed, crate::Provenance::User)
    );
}
