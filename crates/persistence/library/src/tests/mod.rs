use crate::rehash::{rehash_arm, RehashArm};
use std::future::Future;
use std::task::Poll;

use super::*;

/// `rehash_arm` over every combination of its inputs: a frame the restore
/// predicate holds is never kept, and a settled frame the run verified is.
/// The walk's revocation of a keep is covered by `tests/content_verify_model.rs`.
#[test]
fn rehash_arm_never_keeps_a_held_frame() {
    let states = [
        Availability::Available,
        Availability::Offline,
        Availability::Missing,
        Availability::Unreadable,
        Availability::IdentityConflict,
    ];
    let mut cells = 0;
    for stored in states {
        for bits in 0..8 {
            let (pending, bound, verified) = (bits & 1 == 1, bits & 2 == 2, bits & 4 == 4);
            let armed = rehash_arm(pending, bound, stored, verified);
            let settled = !pending && bound && verified;
            let keepable = matches!(stored, Availability::Available | Availability::Offline);
            let cell = format!("{stored:?} {pending} {bound} {verified}");
            assert_eq!(armed == RehashArm::Kept, settled && keepable, "{cell}");
            cells += 1;
        }
    }
    assert_eq!(cells, 40);
}

fn large_target() -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: "NGC 7000".into(),
        aliases: (0..2000)
            .map(|index| platevault_model::TargetAlias {
                text: format!("alias {index}"),
                normalized: format!("alias {index} {}", "x".repeat(400)),
                kind: "test".into(),
                provenance: Provenance::User,
            })
            .collect(),
        common_name: None,
        object_type: "nebula".into(),
        coordinates: None,
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

/// A disposable `max_page_count` fixture forces `SQLITE_FULL` on the writer.
#[tokio::test]
async fn sqlite_full_reports_persistence_failure_and_restart_has_no_saved_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let catalog = Catalog::open(&path).await.unwrap();
    catalog.limit_writer_pages_for_test().await.unwrap();
    let candidate = large_target();
    let error = catalog.save_target(&candidate, None).await.unwrap_err();
    assert_eq!(error.code().as_str(), "persistence_failure");
    assert!(error.to_string().contains("full"), "{error}");
    assert_eq!(catalog.target(candidate.id).await.unwrap_err().code().as_str(), "not_found");
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&path).await.unwrap();
    assert_eq!(reopened.target(candidate.id).await.unwrap_err().code().as_str(), "not_found");
    assert_eq!(
        reopened.list_targets(0, 10).await.unwrap(),
        [] as [platevault_model::TargetRecord; 0]
    );
    assert!(reopened.save_target(&candidate, None).await.is_ok(), "unlimited writer saves");
}

/// `SQLITE_FULL` makes `SQLite` roll the whole transaction back itself, so the
/// writer's own `ROLLBACK` fails; once space frees up, the same open catalog
/// must commit again on a durable writer.
#[tokio::test]
async fn sqlite_full_rollback_leaves_the_open_writer_durable_and_writable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let catalog = Catalog::open(&path).await.unwrap();
    catalog.limit_writer_pages_for_test().await.unwrap();
    let candidate = large_target();
    let error = catalog.save_target(&candidate, None).await.unwrap_err();
    assert_eq!(error.code().as_str(), "persistence_failure");
    assert!(error.to_string().contains("full"), "{error}");
    assert_eq!(
        catalog.list_targets(0, 10).await.unwrap(),
        [] as [platevault_model::TargetRecord; 0]
    );

    catalog.lift_writer_page_limit_for_test().await.unwrap();
    let saved = catalog.save_target(&candidate, None).await.unwrap();
    assert_eq!(catalog.target(candidate.id).await.unwrap(), saved);
    let macos = cfg!(target_os = "macos");
    assert_eq!(
        catalog.writer_settings().await.unwrap(),
        WriterSettings {
            journal_mode: "wal".into(),
            synchronous: 2,
            foreign_keys: true,
            fullfsync: macos,
            checkpoint_fullfsync: macos,
        }
    );
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&path).await.unwrap();
    assert_eq!(reopened.target(candidate.id).await.unwrap(), saved);
}

/// Poll `write` `polls` times, letting the writer thread finish the command each
/// poll sent, then drop it the way a cancelled caller does.
async fn cancel_after<T>(write: impl Future<Output = T>, polls: usize) -> Option<T> {
    let mut write = std::pin::pin!(write);
    for _ in 0..polls {
        let step = std::future::poll_fn(|cx| Poll::Ready(write.as_mut().poll(cx)));
        if let Poll::Ready(output) = step.await {
            return Some(output);
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    None
}

/// A write cancelled at each await point, including right after `SQLITE_FULL`
/// rolled its transaction back, saves nothing and leaves the open writer able
/// to commit the next write.
#[tokio::test]
async fn write_cancelled_under_sqlite_full_saves_nothing_and_the_writer_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let mut committed = BTreeSet::new();
    for polls in 1.. {
        catalog.limit_writer_pages_for_test().await.unwrap();
        let large = large_target();
        let attempt = cancel_after(catalog.save_target(&large, None), polls).await;
        catalog.lift_writer_page_limit_for_test().await.unwrap();
        let next = TargetCandidate { id: Uuid::new_v4(), aliases: Vec::new(), ..large_target() };
        let saved = catalog.save_target(&next, None).await;
        let cancelled = attempt.is_none();
        assert!(saved.is_ok(), "after {polls} polls (cancelled: {cancelled}): {saved:?}");
        committed.insert(next.id);
        assert_eq!(catalog.target(large.id).await.unwrap_err().code().as_str(), "not_found");
        if let Some(result) = attempt {
            assert_eq!(result.unwrap_err().code().as_str(), "persistence_failure");
            break;
        }
    }
    let listed = catalog.list_targets(0, MAX_PAGE).await.unwrap();
    assert_eq!(listed.iter().map(|record| record.candidate.id).collect::<BTreeSet<_>>(), committed);
}

/// An abort that commits between Activity's reads must not show: the row is
/// the running scan without its note, or the failed scan with it.
#[tokio::test]
async fn activity_page_reads_one_snapshot_across_a_concurrent_abort() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let location = catalog
        .register_location(&LocationRegistration {
            name: "root".into(),
            path: NativePath::from_path(&root),
            role: LocationRole::Captures,
            identity: FileIdentity { volume: plan_volume("vol-skew"), file_id: None },
            volume_kind: VolumeKind::Local,
        })
        .await
        .unwrap();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let rows = read_activity_page(&mut conn, Some(location.id), 0, 10, || async {
        catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
    })
    .await
    .unwrap();
    let row = rows.into_iter().find(|row| row.id == operation.id).unwrap();
    assert!(
        row.reasons.is_empty(),
        "a running scan must not carry its later abort reason: {row:?}"
    );
    drop(conn);
    let after = catalog.activity_operations(Some(location.id), 0, 10).await.unwrap();
    assert_eq!(after[0].reasons, vec!["volume gone".to_string()]);
    catalog.close().await.unwrap();
}

/// A location's availability and failure reason must come from one row: an
/// offline mark that commits between the reads must not show an available
/// location with the later reason.
#[tokio::test]
async fn location_list_reads_availability_and_failure_from_one_state() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let location = catalog
        .register_location(&LocationRegistration {
            name: "root".into(),
            path: NativePath::from_path(&root),
            role: LocationRole::Captures,
            identity: FileIdentity { volume: plan_volume("vol-skew-loc"), file_id: None },
            volume_kind: VolumeKind::Local,
        })
        .await
        .unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let states = read_locations_with_failures(&mut conn, || async {
        catalog
            .mark_location_unavailable(location.id, Availability::Offline, "volume gone")
            .await
            .unwrap();
    })
    .await
    .unwrap();
    let (listed, failure) = &states[0];
    assert!(
        failure.is_none() || listed.availability != Availability::Available,
        "an available location carries a later failure: {listed:?} {failure:?}"
    );
    drop(conn);
    catalog.close().await.unwrap();
}

/// A scan's state and issues must come from one snapshot: an abort that
/// commits between the two reads must not show a Running scan with its note.
#[tokio::test]
async fn scan_history_and_status_read_one_snapshot_across_a_concurrent_abort() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let location = catalog
        .register_location(&LocationRegistration {
            name: "root".into(),
            path: NativePath::from_path(&root),
            role: LocationRole::Captures,
            identity: FileIdentity { volume: plan_volume("vol-skew-list"), file_id: None },
            volume_kind: VolumeKind::Local,
        })
        .await
        .unwrap();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let listed = read_operations(&mut conn, Some(location.id), 0, 10, || async {
        catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(listed[0].state, ScanState::Running);
    assert!(listed[0].issues.is_empty(), "running scan carries a later note: {:?}", listed[0]);
    drop(conn);

    let second = catalog.begin_scan(location.id, None).await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let status = read_operation(&mut conn, second.id, || async {
        catalog.abort_scan(second.id, ScanState::Failed, "volume gone").await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(status.state, ScanState::Running);
    assert!(status.issues.is_empty(), "running scan carries a later note: {status:?}");
    drop(conn);
    catalog.close().await.unwrap();
}

/// The archive destinations and their Default come from one snapshot: a
/// Default moved from A to B and A retired between the reads must not
/// read as no Default at all (J28 S1a).
#[tokio::test]
async fn archive_destinations_read_the_default_and_locations_from_one_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let mut ids = Vec::new();
    for name in ["a", "b"] {
        let root = dir.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let location = catalog
            .register_location(&LocationRegistration {
                name: name.into(),
                path: NativePath::from_path(&root),
                role: LocationRole::Captures,
                identity: FileIdentity {
                    volume: plan_volume(&format!("vol-archive-{name}")),
                    file_id: None,
                },
                volume_kind: VolumeKind::Local,
            })
            .await
            .unwrap();
        ids.push(location.id);
    }
    let (a, b) = (ids[0], ids[1]);
    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    settings.storage.default_archive = Some(a);
    let revision = catalog.save_workflow_settings(revision, &settings).await.unwrap();

    let mut conn = catalog.reader().await.unwrap();
    let (default, locations) = workflow_settings::read_archive_destinations(&mut conn, || async {
        let mut moved = settings.clone();
        moved.storage.default_archive = Some(b);
        catalog.save_workflow_settings(revision, &moved).await.unwrap();
        sqlx::query("UPDATE locations SET lifecycle = 'retired' WHERE id = ?1")
            .bind(a.to_string())
            .execute(&mut *catalog.writer().await.unwrap())
            .await
            .unwrap();
    })
    .await
    .unwrap();
    let shown = locations.iter().find(|location| Some(location.id) == default);
    assert!(
        shown.is_some_and(|location| location.lifecycle == LocationLifecycle::Active),
        "the Default {default:?} is not an active listed location: {locations:#?}"
    );
    drop(conn);
    catalog.close().await.unwrap();
}

use platevault_model::ImageFormat;

fn plan_volume(stable_id: &str) -> VolumeIdentity {
    VolumeIdentity {
        filesystem: "apfs".into(),
        stable_id: Some(stable_id.into()),
        file_ids_stable: false,
        case: PathSensitivity::Sensitive,
        normalization: PathSensitivity::Sensitive,
    }
}

/// Two locations on their own volumes with `sessions` single-frame sessions each.
pub async fn indexed_catalog(dir: &Path, sessions: usize) -> Catalog {
    let catalog = Catalog::open(&dir.join("catalog.sqlite")).await.unwrap();
    for index in 0..2 {
        let root = dir.join(format!("root{index}"));
        std::fs::create_dir(&root).unwrap();
        let identity = FileIdentity { volume: plan_volume(&format!("vol-{index}")), file_id: None };
        let location = catalog
            .register_location(&LocationRegistration {
                name: format!("root{index}"),
                path: NativePath::from_path(&root),
                role: LocationRole::Captures,
                identity: identity.clone(),
                volume_kind: VolumeKind::Local,
            })
            .await
            .unwrap();
        let files = (0..sessions)
            .map(|frame| ScanFile {
                relative_path: NativePath::from_path(Path::new(&format!("f{frame}.fits"))),
                fingerprint: ObservationFingerprint {
                    identity: identity.clone(),
                    size_bytes: 2880,
                    modified_ns: 1,
                    content_sha256: None,
                },
                format: ImageFormat::Fits,
                metadata: CaptureMetadata {
                    image_type: Some("LIGHT".into()),
                    filter: Some(format!("F{frame}")),
                    exposure_seconds: Some(60.0),
                    date_obs: Some("2026-09-18T22:00:00".into()),
                    ..CaptureMetadata::default()
                },
            })
            .collect();
        let operation = catalog.begin_scan(location.id, None).await.unwrap();
        let batch = ScanBatch { files, ..ScanBatch::default() };
        catalog
            .apply_scan_batch(operation.id, &identity, &batch, |assets: &[Asset]| {
                let mut by_filter: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
                for asset in assets {
                    let key = format!("{:?}", asset.effective.filter);
                    by_filter.entry(key).or_default().push(asset.id);
                }
                GroupingResult {
                    sessions: by_filter
                        .into_iter()
                        .map(|(key, asset_ids)| SessionCandidate {
                            key: CaptureKey(key),
                            asset_ids,
                            provisional: Vec::new(),
                            date_basis: None,
                            framing: None,
                        })
                        .collect(),
                }
            })
            .await
            .unwrap();
    }
    catalog
}

fn reads(name: &'static str) -> usize {
    READS.with(|reads| reads.borrow().get(name).copied().unwrap_or(0))
}

/// The D16 and provisional reads of one request do not grow with its sessions.
#[tokio::test]
async fn session_reads_compute_d16_and_provisional_state_once_per_request() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 20).await;
    READS.with(|reads| reads.borrow_mut().clear());
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 20, "each filter is one session across both locations");
    assert!(sessions.iter().all(|s| s.provisional && s.asset_count == 2), "unhashed pairs");
    assert_eq!(reads("location_provisional"), 2, "once per location, not per session");
    assert_eq!(reads("candidates"), 1, "one candidate query for the request");
    READS.with(|reads| reads.borrow_mut().clear());
    let detail = catalog.session(sessions[0].session.id).await.unwrap();
    assert!(detail.members.iter().all(|member| member.duplicate_candidate));
    assert_eq!((reads("location_provisional"), reads("candidates")), (2, 1));
}

fn snapshot_target(designation: &str) -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: designation.into(),
        aliases: vec![platevault_model::TargetAlias {
            text: designation.into(),
            normalized: designation.to_lowercase(),
            kind: "designation".into(),
            provenance: Provenance::User,
        }],
        common_name: None,
        object_type: "nebula".into(),
        coordinates: None,
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

/// A Target confirmed between a Sessions read's queries must not show: the
/// listed and detailed session keep the revision and associations it had
/// when the read began.
#[tokio::test]
async fn session_reads_take_one_snapshot_across_a_concurrent_association() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 1).await;
    let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
    let before = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let expected = || ExpectedSession {
        session_id: before.id,
        grouping_revision: before.grouping_revision,
        decision_revision: before.decision_revision,
    };

    let mut conn = catalog.reader().await.unwrap();
    let listed = read_session_page(&mut conn, &SessionQuery::default(), || async {
        catalog.associate_target(&[expected()], target.candidate.id).await.unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(
        listed[0].session.decision_revision, before.decision_revision,
        "the page lists a revision committed after its query"
    );

    let current = catalog.session(before.id).await.unwrap().summary.session;
    let mut conn = catalog.reader().await.unwrap();
    let detail = read_session_detail(&mut conn, before.id, || async {
        let again = ExpectedSession {
            session_id: current.id,
            grouping_revision: current.grouping_revision,
            decision_revision: current.decision_revision,
        };
        let other = catalog.save_target(&snapshot_target("M 31"), None).await.unwrap();
        catalog.associate_target(&[again], other.candidate.id).await.unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(detail.summary.session.decision_revision, current.decision_revision);
    assert_eq!(
        detail.associations.iter().map(|a| a.subject_id).collect::<Vec<_>>(),
        vec![Some(target.candidate.id)],
        "the detail carries an association committed after its row"
    );
    let fresh = catalog.session(before.id).await.unwrap();
    assert_ne!(
        fresh.associations[0].subject_id,
        Some(target.candidate.id),
        "a fresh read sees the replacement"
    );
    catalog.close().await.unwrap();
}

/// No pin drifted, so no source is read.
struct UnusedProbe;
impl SourceProbe for UnusedProbe {
    fn fingerprint(&self, _: &Path) -> Result<ObservationFingerprint> {
        unreachable!("no pinned source is read")
    }
    fn root_identity(&self, _: &Location) -> Result<FileIdentity> {
        unreachable!("no pinned source is read")
    }
}

/// A filtered Sessions id page judges each listed session on the commit
/// its listing read: a Target confirmed, or calibration declined, after the
/// listing must not drop the session from its "Needs a Target" or "Needs
/// calibration" page.
#[tokio::test]
async fn filtered_session_ids_take_one_snapshot_across_a_concurrent_commit() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 1).await;
    let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let needs_target =
        SessionQuery { filter: Some(SessionFilter::NeedsTarget), ..SessionQuery::default() };
    assert_eq!(catalog.list_session_ids(&needs_target).await.unwrap(), vec![session.id]);

    let mut conn = catalog.reader().await.unwrap();
    let ids = read_session_ids(&mut conn, &needs_target, || async {
        let expected = ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(ids, vec![session.id], "the filter read a Target confirmed after the listing");
    assert_eq!(catalog.list_session_ids(&needs_target).await.unwrap(), Vec::<Uuid>::new());

    let needs_calibration =
        SessionQuery { filter: Some(SessionFilter::NeedsCalibration), ..SessionQuery::default() };
    assert_eq!(catalog.list_session_ids(&needs_calibration).await.unwrap(), vec![session.id]);
    let mut conn = catalog.reader().await.unwrap();
    let ids = read_session_ids(&mut conn, &needs_calibration, || async {
        for kind in [
            platevault_model::InputKind::Bias,
            platevault_model::InputKind::Dark,
            platevault_model::InputKind::Flat,
        ] {
            let generation = catalog
                .session_calibration(session.id, UnusedProbe)
                .await
                .unwrap()
                .calibration
                .generation;
            catalog.decline_calibration(&[(session.id, generation)], kind).await.unwrap();
        }
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(ids, vec![session.id], "the filter read calibration declined after the listing");
    assert_eq!(catalog.list_session_ids(&needs_calibration).await.unwrap(), Vec::<Uuid>::new());
    catalog.close().await.unwrap();
}

/// Admission read across a Target confirmation and a calibration change
/// reports the session as it stood when the read began: the intake and the
/// calibration come from one snapshot, never a mix of two commits.
#[tokio::test]
async fn session_admission_reads_one_snapshot_across_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 1).await;
    let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let before = catalog.session_admission(session.id).await.unwrap();
    assert!(!before.intake.target_confirmed, "no Target yet");
    let as_json =
        |admission: &platevault_model::SessionAdmission| serde_json::to_value(admission).unwrap();

    let mut conn = catalog.reader().await.unwrap();
    let during = admission::admission_snapshot(&mut conn, session.id, || async {
        let expected = ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
        let generation = catalog
            .session_calibration(session.id, UnusedProbe)
            .await
            .unwrap()
            .calibration
            .generation;
        catalog
            .decline_calibration(&[(session.id, generation)], platevault_model::InputKind::Dark)
            .await
            .unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(as_json(&during), as_json(&before), "admission mixed commits");
    let after = catalog.session_admission(session.id).await.unwrap();
    assert!(after.intake.target_confirmed, "the writer confirmed the Target");
    assert_ne!(as_json(&after)["calibration"], as_json(&before)["calibration"]);
    catalog.close().await.unwrap();
}

/// Coverage read across a session switching Target and a quality change
/// totals the target as it stood when the read began.
#[tokio::test]
async fn target_coverage_reads_one_snapshot_across_a_target_switch() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 1).await;
    let target = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
    let other = catalog.save_target(&snapshot_target("M 31"), None).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
    let before = catalog.target_coverage(target.candidate.id).await.unwrap();
    assert!(!before.contributions.is_empty(), "the session counts toward the target");
    let as_json = |coverage: &TargetCoverage| serde_json::to_value(coverage).unwrap();

    let mut conn = catalog.reader().await.unwrap();
    let during = read_target_coverage(&mut conn, target.candidate.id, || async {
        let current = catalog.session(session.id).await.unwrap().summary.session;
        let again = ExpectedSession {
            session_id: current.id,
            grouping_revision: current.grouping_revision,
            decision_revision: current.decision_revision,
        };
        catalog.associate_target(&[again], other.candidate.id).await.unwrap();
        let mut writer = catalog.writer.lock().await;
        sqlx::query("UPDATE assets SET quality = ?1")
            .bind(to_text(&Quality::Unusable).unwrap())
            .execute(&mut *writer)
            .await
            .unwrap();
        drop(writer);
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(as_json(&during), as_json(&before), "coverage mixed commits");
    let switched = catalog.target_coverage(other.candidate.id).await.unwrap();
    assert_ne!(
        as_json(&switched)["contributions"],
        as_json(&before)["contributions"],
        "the writer moved the session and changed its quality"
    );
    assert!(catalog.target_coverage(target.candidate.id).await.unwrap().contributions.is_empty());
    catalog.close().await.unwrap();
}

/// A target edited between the Targets page's id query and its record reads
/// must not show: the page lists each target as it was when the read began.
#[tokio::test]
async fn target_page_reads_one_snapshot_across_a_concurrent_edit() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let saved = catalog.save_target(&snapshot_target("NGC 7000"), None).await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let listed = read_target_page(&mut conn, 0, 10, || async {
        let mut edited = saved.candidate.clone();
        edited.designation = "NGC 7000 edited".into();
        edited.aliases.push(platevault_model::TargetAlias {
            text: "North America".into(),
            normalized: "north america".into(),
            kind: "common".into(),
            provenance: Provenance::User,
        });
        catalog.save_target(&edited, Some(saved.decision_revision)).await.unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(listed, vec![saved], "the page lists a target edited after its query");
    catalog.close().await.unwrap();
}

fn observed_asset(location_id: Uuid, last_observed_at: &str) -> Asset {
    Asset {
        id: Uuid::new_v4(),
        location_id,
        relative_path: NativePath::from_path(Path::new("f.fits")),
        fingerprint: ObservationFingerprint {
            identity: FileIdentity { volume: plan_volume("vol"), file_id: None },
            size_bytes: 2880,
            modified_ns: 1,
            content_sha256: None,
        },
        observation_revision: 1,
        decision_revision: 1,
        format: ImageFormat::Fits,
        availability: Availability::Available,
        observed: CaptureMetadata::default(),
        effective: CaptureMetadata {
            image_type: Some("LIGHT".into()),
            filter: Some("Ha".into()),
            exposure_seconds: Some(60.0),
            ..CaptureMetadata::default()
        },
        quality: Quality::Unreviewed,
        quality_basis: None,
        verification_pending: false,
        last_observed_at: last_observed_at.into(),
        last_verified_at: None,
    }
}

/// Recorded times trim trailing fractional zeros, so `…00.12Z` sorts after
/// `…00.123Z` as text: sessions and coverage report the later instant.
#[tokio::test]
async fn the_latest_observation_is_the_later_instant_not_the_larger_text() {
    let (earlier, later) = ("2026-09-18T22:00:00.12Z", "2026-09-18T22:00:00.123Z");
    assert!(earlier > later, "text order inverts time order here");
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 1).await;
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let ids = sessions[0].session.asset_ids.clone();
    assert_eq!(ids.len(), 2, "one session across both locations");
    let mut writer = catalog.writer.lock().await;
    for (id, observed) in ids.iter().zip([later, earlier]) {
        sqlx::query("UPDATE assets SET last_observed_at = ?1 WHERE id = ?2")
            .bind(observed)
            .bind(id.to_string())
            .execute(&mut *writer)
            .await
            .unwrap();
    }
    drop(writer);
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions[0].last_observed_at.as_deref(), Some(later));

    // Captures of one location and channel form one coverage contribution.
    let location_id = Uuid::new_v4();
    let entries: Vec<CountedCapture> = [later, earlier]
        .into_iter()
        .map(|observed| CountedCapture {
            asset: observed_asset(location_id, observed),
            quality: ApplicableQuality::Unreviewed,
            verified_at: None,
        })
        .collect();
    let contributions = contributions_for(Uuid::new_v4(), None, &entries, &BTreeSet::new());
    assert_eq!(contributions.len(), 1);
    assert_eq!(contributions[0].last_observed_at, later);
}

/// Every D16 read is driven by an index; none scans the assets or link tables,
/// and the copy-pair queries seek the session/size/start index.
#[tokio::test]
async fn d16_queries_use_indexes_and_scan_no_asset_table() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = indexed_catalog(dir.path(), 3).await;
    let mut conn = catalog.reader().await.unwrap();
    let ids = r#"["00000000-0000-0000-0000-000000000000"]"#;
    for (sql, binds, pair) in [
        (CANDIDATES_IN_SESSIONS, vec![ids], true),
        (MATCHES_OF_LOCATION, vec!["location"], true),
        (COPIES_BY_DIGEST, vec![r#"["digest"]"#], false),
        (ASSETS_BY_IDS, vec![ids], false),
        (BRIEFS_BY_DIGEST, vec![r#"["digest"]"#], false),
        (BRIEFS_BY_IDS, vec![ids], false),
        (<CopyBrief as CaptureCopy>::RECORDED_BY_IDS, vec![ids], false),
        (LINKS_OF_ASSETS, vec![ids], false),
        (PENDING_IN_LOCATION, vec!["location"], false),
        (IS_ALIASED_COPY, vec!["digest", "location", "asset"], false),
    ] {
        let explain = format!("EXPLAIN QUERY PLAN {sql}");
        let mut query = sqlx::query(sqlx::AssertSqlSafe(explain));
        for bind in binds {
            query = query.bind(bind);
        }
        let plan: Vec<String> = query
            .fetch_all(&mut *conn)
            .await
            .unwrap()
            .iter()
            .map(|row| row.try_get::<String, _>("detail").unwrap())
            .collect();
        let scanned = plan.iter().any(|detail| {
            ["SCAN a", "SCAN b", "SCAN d", "SCAN assets", "SCAN copy_links"]
                .iter()
                .any(|scan| detail == scan || detail.starts_with(&format!("{scan} ")))
        });
        assert!(!scanned, "{sql}\n{plan:#?}");
        assert!(plan.iter().any(|detail| detail.contains("USING")), "{plan:#?}");
        if pair {
            let seek = "USING INDEX assets_session_size_start \
                        (session_id=? AND size_bytes=? AND capture_start=? AND location_id=?)";
            assert!(plan.iter().any(|detail| detail.contains(seek)), "{sql}\n{plan:#?}");
        }
    }
}

/// The Project operation lookups seek an index: a Project's latest Apply
/// (Home rule 2), and the Wrap up trash items and archive moves a Project
/// operation carries.
#[tokio::test]
async fn project_operation_lookups_use_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    for (sql, index) in [
        (
            "SELECT operation_id FROM apply_operations WHERE project_id = ?1 \
             ORDER BY generation DESC LIMIT 1",
            "apply_operations_project",
        ),
        (
            "SELECT seq FROM wrap_up_trash_items WHERE operation_id = ?1",
            "wrap_up_trash_items_operation",
        ),
        (
            "SELECT seq FROM archive_moves WHERE project_operation_id = ?1",
            "archive_moves_project_operation",
        ),
    ] {
        let plan: Vec<String> =
            sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .bind("id")
                .fetch_all(&mut *conn)
                .await
                .unwrap()
                .iter()
                .map(|row| row.try_get::<String, _>("detail").unwrap())
                .collect();
        assert!(
            plan.iter().any(|detail| detail.contains(&format!("INDEX {index} "))),
            "{sql}\n{plan:#?}"
        );
    }
}

/// New-capture discovery's read of a location's recorded paths seeks both
/// tables: its assets by location, and only the unsettled archive moves
/// out of it, through their partial index. Neither table is scanned, so
/// the kept rows of settled archives cost nothing.
#[tokio::test]
async fn recorded_paths_seek_assets_and_in_flight_archive_moves() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let plan: Vec<String> =
        sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {RECORDED_PATHS}")))
            .bind("location")
            .fetch_all(&mut *conn)
            .await
            .unwrap()
            .iter()
            .map(|row| row.try_get::<String, _>("detail").unwrap())
            .collect();
    let seek = "INDEX archive_moves_in_flight (from_location_id=?)";
    assert!(plan.iter().any(|detail| detail.contains(seek)), "{plan:#?}");
    assert!(!plan.iter().any(|detail| detail.starts_with("SCAN")), "{plan:#?}");
}

/// An older catalog is refused with the documented error before any DDL of
/// this version runs against it, and the file is left as it was.
#[tokio::test]
async fn a_catalog_at_another_version_is_refused_as_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    // The v2 shape: version 2 recorded, assets without the derived digest column.
    sqlx::raw_sql(
        "CREATE TABLE catalog_meta (key TEXT PRIMARY KEY NOT NULL, value INTEGER NOT NULL) \
         STRICT; INSERT INTO catalog_meta VALUES ('schema_version', 2); \
         CREATE TABLE assets (id TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL) STRICT;",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    let error = Catalog::open(&path).await.err().expect("an older catalog is refused");
    assert_eq!(error.code().as_str(), "invalid_input", "{error}");
    assert!(
        error.to_string().starts_with("invalid input: unsupported catalog schema version 2: "),
        "{error}"
    );
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert_eq!(tables, ["assets", "catalog_meta"], "no DDL of this version was applied");
}

mod stale_roots;
