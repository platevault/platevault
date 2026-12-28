// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measurement_failures_return_codes_without_source_paths_or_os_messages() {
    let indexed = Indexed::new(|root| write_frames(root, 1)).await;
    let asset_id = indexed.id("n0_000.fits");
    let issue_path = indexed.root.join("n0_000.fits");
    std::fs::remove_file(&issue_path).unwrap();
    let run = indexed.review().start_measurement(&[asset_id], &[]).await.unwrap();
    let status = finished(indexed.review(), run.operation_id).await;
    let wire = serde_json::to_string(&status).unwrap();
    assert!(!wire.contains(&indexed.temp.path().display().to_string()), "{wire}");
    assert!(!wire.contains("No such file"), "{wire}");
    assert!(!wire.contains("The system cannot find the file"), "{wire}");
    assert_eq!(status.issues[0].kind, LibraryErrorCode::NotFound);
    assert_eq!(status.issues[0].parameters, BTreeMap::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multichannel_measurement_failure_has_its_own_stable_ipc_code() {
    let indexed = Indexed::new(|root| {
        let frame = star_frame(42);
        let plane = frame.render();
        let samples =
            quantize(&[plane.clone(), plane.clone(), plane].concat(), StoredFormat::I16, BZERO);
        let cards = header("L", 0, 0);
        let bytes = write_fits(&FitsImage {
            width: frame.width,
            height: frame.height,
            channels: 3,
            samples: &samples,
            scaling: BZERO,
            blank: None,
            cards: &cards,
        })
        .unwrap();
        std::fs::write(root.join("colour.fits"), bytes).unwrap();
        vec!["colour.fits".to_owned()]
    })
    .await;

    let run = indexed.measure_all().await;
    let detail = indexed.review().frame_detail(indexed.id("colour.fits")).await.unwrap();
    let wire = serde_json::to_value(detail.record.unwrap()).unwrap();
    assert_eq!(wire["outcome"], "failed");
    assert_eq!(wire["code"], "multichannel_unqualified");
    let stars = indexed.review().frame_stars(indexed.id("colour.fits")).await.unwrap();
    assert_eq!(stars.state.state, FrameStateKind::Failed);
    assert_eq!(stars.stars, []);
    assert_eq!(run.counters.failed, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frame_states_come_from_the_catalog_and_a_run_queues_only_frames_without_a_record() {
    let indexed = Indexed::new(|root| write_frames(root, FRAMES)).await;
    let review = indexed.review();
    let catalog = indexed.library().catalog();
    let assets = indexed.assets();
    let before = indexed.library_state().await;

    // PIX-AC-06: listing and paging sessions and reading frame states start no
    // run and write no measurement row.
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert!(sessions.len() >= 2, "{} sessions", sessions.len());
    for (offset, summary) in sessions.iter().enumerate() {
        let page = catalog
            .list_sessions(&SessionQuery {
                offset: offset as u32,
                limit: 1,
                ..SessionQuery::default()
            })
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].session.id, summary.session.id);
    }
    let states = review.frame_states(&assets).await.unwrap();
    assert_eq!(states.len(), FRAMES);
    for state in &states {
        assert_eq!(state.state, FrameStateKind::NotMeasured);
        assert_eq!((state.measurement_id, state.values.len()), (None, 0));
        assert_eq!(state.imported, [] as [platevault_core::ImportedValue; 0]);
    }
    assert!(review.list_runs(0, 10).await.unwrap().is_empty(), "reading starts no run");

    // 100 frames measured through the queue.
    let first = review.start_measurement(&assets[..MEASURED], &[]).await.unwrap();
    assert_eq!(first.state, RunState::Running);
    assert_eq!(first.method, MeasurementMethod::new("platevault.stars", 2));
    let first = finished(review, first.operation_id).await;
    assert_eq!(first.state, RunState::Completed);
    assert_eq!(first.counters, counters(100, 0, 100, 0));
    assert_eq!(first.issues, [] as [platevault_core::RunIssue; 0]);

    // Frame states come from the catalog alone: the root is moved away.
    let away = indexed.temp.path().join("Captures.away");
    std::fs::rename(&indexed.root, &away).unwrap();
    let states = review.frame_states(&assets).await;
    std::fs::rename(&away, &indexed.root).unwrap();
    let states = states.unwrap();
    assert_eq!(states.iter().map(|state| state.asset_id).collect::<Vec<_>>(), assets);
    let mut first_records = HashMap::new();
    for (index, state) in states.iter().enumerate() {
        if index < MEASURED {
            assert_eq!(state.state, FrameStateKind::Cached, "frame {index}");
            assert_eq!(state.verification, Some(Verification::Current));
            assert!(state.measured_at.is_some());
            assert_eq!(state.values.len(), 11);
            assert!(state.values.iter().all(|value| value.source == built_in()));
            assert_eq!(value(&state.values, MetricId::FittedStarCount).value, Some(2.0));
            first_records.insert(state.asset_id, state.measurement_id.unwrap());
        } else {
            assert_eq!(state.state, FrameStateKind::NotMeasured, "frame {index}");
            assert_eq!((state.measurement_id, state.values.len()), (None, 0));
        }
    }

    // Starting all 208 reports the cached 100 and queues the other 108, the
    // priority frame first. Prioritize and preview against a running run are
    // covered with a parked worker by the unit tests in `src/frame_review.rs`:
    // here the workers run free, so no queued frame stays queued.
    let queued = &assets[MEASURED..];
    let priority = queued[50];
    let second = review.start_measurement(&assets, &[priority]).await.unwrap();
    assert_eq!(second.state, RunState::Running);
    assert_ne!(second.operation_id, first.operation_id);
    assert_eq!(second.counters.requested, 208);
    assert_eq!(second.counters.already_cached, 100);
    assert_eq!(second.counters.remaining, 108);

    let second = finished(review, second.operation_id).await;
    assert_eq!(second.state, RunState::Completed);
    assert_eq!(second.counters, counters(208, 100, 108, 0));

    // Dequeue order: the priority frame first, then every queued frame once.
    let states = review.frame_states(&assets).await.unwrap();
    assert!(states.iter().all(|state| state.state == FrameStateKind::Cached));
    let mut sequence = HashMap::new();
    for state in &states {
        let record = catalog.measurement(state.measurement_id.unwrap()).await.unwrap();
        if let Some(previous) = first_records.get(&state.asset_id) {
            assert_eq!(*previous, record.id, "a cached record is kept");
            assert_eq!(record.run_id, first.operation_id);
        } else {
            assert_eq!(record.run_id, second.operation_id);
            sequence.insert(state.asset_id, record.dequeue_sequence);
        }
    }
    assert_eq!(sequence[&priority], 1);
    let mut all: Vec<u64> = sequence.values().copied().collect();
    all.sort_unstable();
    assert_eq!(all, (1..=108).collect::<Vec<_>>());

    assert_eq!(indexed.library_state().await, before);
    indexed.assert_manifest();
}

/// T011 (PIX-AC-01, PIX-AC-06): measuring the 208 frames of a real Project
/// draft leaves the draft as it was, and the Sessions quality filter and
/// measurement columns read frame states and start no run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measuring_a_project_draft_leaves_it_unchanged_and_the_sessions_filter_reads_states_only() {
    let indexed = Indexed::new(|root| write_frames(root, FRAMES)).await;
    let library = indexed.library();
    let review = indexed.review();
    let catalog = library.catalog();
    let assets = indexed.assets();

    // A real Project, then every session held whole through the library.
    let target = catalog
        .save_target(
            &TargetCandidate {
                id: Uuid::new_v4(),
                designation: "M 31".into(),
                aliases: Vec::new(),
                common_name: None,
                object_type: "galaxy".into(),
                coordinates: None,
                provenance: Provenance::User,
                provider_id: None,
                angular_size: None,
                catalogues: Vec::new(),
            },
            None,
        )
        .await
        .unwrap();
    let rig = catalog
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "RedCat 51".into(),
                camera: Some("ASI2600MM".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: None,
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let project = catalog
        .create_project(&ProjectInput {
            name: "M31 draft".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
            rig_ids: vec![rig.id],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let sessions: Vec<Uuid> = catalog
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .iter()
        .map(|summary| summary.session.id)
        .collect();
    assert_eq!(sessions.len(), 4);
    // Review marks decide quality, never the draft: one frame is Unusable in
    // the Library before its session joins (the join marks the rest Usable).
    let unusable = assets[60];
    mark(&indexed, unusable, Quality::Unusable).await;
    for id in &sessions {
        let session = catalog.session(*id).await.unwrap().summary.session;
        let expected = ExpectedSession {
            session_id: *id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.associate_target(&[expected], target.candidate.id).await.unwrap();
        let session = catalog.session(*id).await.unwrap().summary.session;
        let expected = ExpectedSession {
            session_id: *id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        catalog.confirm_equipment(&[expected], rig.id).await.unwrap();
        membership_support::hold(library, project.id, *id).await;
    }

    // The user's choices through the Project API: two Usable frames out, the
    // Unusable one in. Both choices are in the draft before any measuring.
    let excluded = [assets[0], assets[1]];
    let revision = catalog.project_desired(project.id).await.unwrap().revision;
    catalog
        .set_project_frames(project.id, revision, &excluded, FrameChoice::Exclude)
        .await
        .unwrap();
    let revision = catalog.project_desired(project.id).await.unwrap().revision;
    catalog
        .set_project_frames(project.id, revision, &[unusable], FrameChoice::Include)
        .await
        .unwrap();
    let before = catalog.project_desired(project.id).await.unwrap();
    let held: BTreeSet<Uuid> = before
        .captures
        .iter()
        .flat_map(|capture| capture.copies.iter().map(|c| c.asset_id))
        .collect();
    assert_eq!(held, assets.iter().copied().collect::<BTreeSet<_>>(), "the draft holds 208 frames");
    let out: BTreeSet<Uuid> = before
        .captures
        .iter()
        .filter(|capture| !capture.inclusion.is_included())
        .map(|capture| capture.capture_key)
        .collect();
    assert_eq!(
        out,
        excluded.into_iter().collect::<BTreeSet<_>>(),
        "exactly the two chosen are out"
    );
    let kept = before.captures.iter().find(|capture| capture.capture_key == unusable).unwrap();
    assert!(kept.inclusion.is_included(), "the Unusable frame is included by choice");
    assert_eq!(before.captures.len(), 208);

    // PIX-AC-06, before any run exists: the quality filter and measurement
    // columns read frame states and start no run.
    let browse = |quality| SessionBrowseQuery {
        location_id: None,
        include_superseded: false,
        status: None,
        rig: None,
        with_issues: false,
        quality,
        search: None,
        sort: persistence_library::SessionSort::default(),
        group: persistence_library::SessionGroup::default(),
        limit: 50,
        ..Default::default()
    };
    assert_eq!(review.list_runs(0, 50).await.unwrap().len(), 0, "no run before the first start");
    let cold = catalog.sessions_browse(&browse(Some(Quality::Usable))).await.unwrap();
    assert_eq!(cold.rows.len(), 4);
    let cold_unusable = catalog.sessions_browse(&browse(Some(Quality::Unusable))).await.unwrap();
    assert_eq!(cold_unusable.rows.len(), 1);
    for row in cold.rows.iter().chain(&cold_unusable.rows) {
        assert_eq!(row.measurements.stars.frames, 0, "nothing is measured yet");
    }
    assert_eq!(review.list_runs(0, 50).await.unwrap().len(), 0, "browsing starts no run");
    assert_eq!(catalog.project_desired(project.id).await.unwrap(), before);

    // Subscribe, start over every frame the draft holds and cancel while work
    // is still pending: the run must end Canceled and leave the draft as is.
    let draft_assets: Vec<Uuid> = held.iter().copied().collect();
    let mut progress = review.subscribe_measurement_progress();
    let run = review.start_measurement(&draft_assets, &[]).await.unwrap();
    assert_eq!(run.counters.requested, 208);
    let acknowledged = review.cancel_measurement(run.operation_id).await.unwrap();
    assert_eq!(acknowledged.operation_id, run.operation_id);
    let ended = finished(review, run.operation_id).await;
    assert_eq!(ended.state, RunState::Canceled, "{ended:?}");
    assert!(ended.counters.measured < 208, "work was still pending at the cancel: {ended:?}");
    let mut settled = 0;
    while let Ok(event) = progress.try_recv() {
        if event.operation_id == run.operation_id && event.asset_id.is_some() {
            settled += 1;
        }
    }
    assert_eq!(settled, ended.counters.measured, "progress reported each settled frame");
    assert_eq!(
        catalog.project_desired(project.id).await.unwrap(),
        before,
        "a canceled run leaves the draft as it was"
    );

    // Start again over the rest and finish: the draft is still as it was.
    let restart = review.start_measurement(&draft_assets, &[]).await.unwrap();
    assert_eq!(restart.counters.already_cached, ended.counters.measured);
    let restart = finished(review, restart.operation_id).await;
    assert_eq!(restart.state, RunState::Completed, "{restart:?}");
    let after = catalog.project_desired(project.id).await.unwrap();
    assert_eq!(after, before, "selection, inclusions, exclusions and revision are unchanged");
    assert_eq!(after.revision, before.revision);

    // PIX-AC-06 once measured: literal counts and medians, no further run.
    let runs = review.list_runs(0, 50).await.unwrap().len();
    assert_eq!(runs, 2);
    let all = catalog.sessions_browse(&browse(None)).await.unwrap();
    assert_eq!(all.total, 4);
    assert_eq!(all.facets.quality.usable, 4);
    assert_eq!(all.facets.quality.unusable, 1);
    assert_eq!(all.facets.quality.unreviewed, 0);
    for row in &all.rows {
        assert_eq!(row.measurements.stars.frames, 52, "every frame is measured");
        assert_eq!(row.measurements.stars.median, Some(2.0));
    }
    let usable = catalog.sessions_browse(&browse(Some(Quality::Usable))).await.unwrap();
    assert_eq!(usable.rows.len(), 4);
    let totals = usable.rows.iter().fold((0, 0, 0), |sum, row| {
        let counts = row.quality_counts;
        (sum.0 + counts.unreviewed, sum.1 + counts.usable, sum.2 + counts.unusable)
    });
    assert_eq!(totals, (0, 207, 1));
    let unusable_rows = catalog.sessions_browse(&browse(Some(Quality::Unusable))).await.unwrap();
    assert_eq!(unusable_rows.rows.len(), 1);
    let counts = unusable_rows.rows[0].quality_counts;
    assert_eq!((counts.unreviewed, counts.usable, counts.unusable), (0, 51, 1));
    assert_eq!(review.list_runs(0, 50).await.unwrap().len(), runs, "browsing starts no run");
    assert_eq!(catalog.project_desired(project.id).await.unwrap(), before);
    indexed.assert_manifest();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_keeps_committed_records_and_a_new_start_queues_only_the_rest() {
    let indexed = Indexed::new(|root| write_frames(root, 64)).await;
    let assets = indexed.assets();
    let before = indexed.library_state().await;
    let review = indexed.review();
    let mut progress = review.subscribe_measurement_progress();
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    settled_frame(&mut progress, run.operation_id).await;
    drop(progress);
    let ended = match review.cancel_measurement(run.operation_id).await {
        // An acknowledged cancel holds the run: it must end Canceled.
        Ok(requested) => {
            assert_eq!(requested.operation_id, run.operation_id);
            let ended = finished(review, run.operation_id).await;
            assert_eq!(ended.state, RunState::Canceled);
            ended
        }
        // On a fast host the last frame can settle before the cancel lands;
        // the unit test in `src/frame_review.rs` covers a cancel with work left.
        Err(LibraryError::Conflict { id, .. }) => {
            assert_eq!(id, run.operation_id);
            let ended = review.measurement_status(run.operation_id).await.unwrap();
            assert_eq!(ended.state, RunState::Completed);
            ended
        }
        Err(error) => panic!("cancel failed: {error:?}"),
    };
    assert!(ended.finished_at.is_some());

    let states = review.frame_states(&assets).await.unwrap();
    let cached: BTreeSet<Uuid> = states
        .iter()
        .filter(|state| state.state == FrameStateKind::Cached)
        .map(|state| state.asset_id)
        .collect();
    assert!(!cached.is_empty(), "committed records stay");
    if ended.state == RunState::Completed {
        assert_eq!(cached.len(), assets.len(), "a completed run cached every frame");
    }
    assert_eq!(ended.counters.measured, cached.len() as u64);
    for state in &states {
        if !cached.contains(&state.asset_id) {
            assert_eq!(state.state, FrameStateKind::NotMeasured);
            assert_eq!(state.values, [] as [platevault_core::MetricValue; 0]);
        }
    }
    assert_eq!(indexed.library_state().await, before, "cancel changes no library record");
    indexed.assert_manifest();

    // A new start queues only the frames without a record.
    let restart = review.start_measurement(&assets, &[]).await.unwrap();
    assert_ne!(restart.operation_id, run.operation_id);
    assert_eq!(restart.counters.already_cached, cached.len() as u64);
    assert_eq!(restart.counters.remaining, (assets.len() - cached.len()) as u64);
    let restart = finished(review, restart.operation_id).await;
    assert_eq!(restart.state, RunState::Completed);
    let states = review.frame_states(&assets).await.unwrap();
    assert!(states.iter().all(|state| state.state == FrameStateKind::Cached));
    assert_eq!(indexed.library_state().await, before);
    indexed.assert_manifest();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reopening_marks_the_running_run_interrupted_and_keeps_its_committed_records() {
    let mut indexed = Indexed::new(|root| write_frames(root, 2)).await;
    let assets = indexed.assets();
    let (committed, pending) = (assets[0], assets[1]);
    let before = indexed.library_state().await;

    // A measured record for the committed frame, from a completed run.
    let review = indexed.review();
    let first = review.start_measurement(&[committed], &[]).await.unwrap();
    let first = finished(review, first.operation_id).await;
    assert_eq!(first.state, RunState::Completed);
    let measured = review.frame_states(&[committed]).await.unwrap()[0].measurement_id.unwrap();

    // Seed the run an app exit leaves behind: one frame committed, one still
    // queued. No worker runs it, so nothing settles before the reopen.
    let catalog = indexed.library().catalog();
    let template = catalog.measurement(measured).await.unwrap();
    let seeded = catalog.begin_measurement_run(&template.method, &assets, 0).await.unwrap();
    let record = MeasurementRecord {
        id: Uuid::new_v4(),
        run_id: seeded.operation_id,
        dequeue_sequence: 1,
        ..template
    };
    let running = catalog.record_measurement(seeded.operation_id, &record).await.unwrap();
    assert_eq!(running.state, RunState::Running);
    assert_eq!((running.counters.measured, running.counters.remaining), (1, 1));

    // Reopening the library mid-run reads Interrupted.
    indexed.reopen().await;
    let review = indexed.review();
    let interrupted = review.measurement_status(seeded.operation_id).await.unwrap();
    assert_eq!(interrupted.state, RunState::Interrupted);
    assert_eq!((interrupted.counters.measured, interrupted.counters.remaining), (1, 1));
    let runs = review.list_runs(0, 10).await.unwrap();
    let runs: Vec<(Uuid, RunState)> =
        runs.iter().map(|run| (run.operation_id, run.state)).collect();
    assert_eq!(
        runs,
        [(seeded.operation_id, RunState::Interrupted), (first.operation_id, RunState::Completed)]
    );

    // The interrupted run's committed record survives; its queued frame does not.
    let states = review.frame_states(&assets).await.unwrap();
    assert_eq!(states[0].state, FrameStateKind::Cached);
    assert_eq!(states[0].measurement_id, Some(record.id));
    let kept = indexed.library().catalog().measurement(record.id).await.unwrap();
    assert_eq!(kept, record);
    assert_eq!(states[1].asset_id, pending);
    assert_eq!(states[1].state, FrameStateKind::NotMeasured);

    // A new start queues only the frame without a record.
    let last = review.start_measurement(&assets, &[]).await.unwrap();
    assert_eq!((last.counters.already_cached, last.counters.remaining), (1, 1));
    let last = finished(review, last.operation_id).await;
    assert_eq!(last.state, RunState::Completed);
    let states = review.frame_states(&assets).await.unwrap();
    assert!(states.iter().all(|state| state.state == FrameStateKind::Cached));
    assert_eq!(states[0].measurement_id, Some(record.id), "the kept record is reused");
    assert_eq!(indexed.library_state().await, before);
    indexed.assert_manifest();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stretched_tiles_and_regions_change_no_record_and_remeasuring_is_bit_identical() {
    let indexed = Indexed::new(write_pixel_frames).await;
    let review = indexed.review();
    indexed.measure_all().await;
    let before = indexed.library_state().await;
    let stars = indexed.id("stars.fits");
    let detail = review.frame_detail(stars).await.unwrap();
    let record = detail.record.clone().expect("a valid record");
    let preview = review.open_frame(stars).await.unwrap();
    assert!(preview.matches_record);
    assert_eq!(preview.sha256, indexed.manifest[&indexed.root.join("stars.fits")]);
    assert_eq!(record.basis.sha256(), Some(preview.sha256.as_str()));

    let stretches = [
        Stretch::Linear { black: 1000.0, white: 1001.0 },
        Stretch::Mtf { shadows: 0.0, midtones: 0.001, highlights: 1.0 },
        Stretch::Mtf { shadows: 0.4, midtones: 0.5, highlights: 0.41 },
        Stretch::Auto,
    ];
    for stretch in stretches {
        let tile = review
            .preview_tile(&tile_request(stars, &preview.sha256, (0, 0, 128, 128), 0, stretch))
            .await
            .unwrap();
        assert_eq!(BASE64.decode(&tile.data).unwrap().len(), 128 * 128);
        if let Stretch::Linear { black, white } = stretch {
            assert_eq!((tile.applied_stretch.black, tile.applied_stretch.white), (black, white));
        }
        let level = review
            .preview_tile(&tile_request(stars, &preview.sha256, (0, 0, 16, 16), 3, stretch))
            .await
            .unwrap();
        assert_eq!((level.level, level.width, level.height), (3, 16, 16));
        let regions = review
            .compare_regions(&RegionsRequest {
                asset_id: stars,
                sha256: preview.sha256.clone(),
                plane: 0,
                size: 16,
                stretch,
            })
            .await
            .unwrap();
        let corners: Vec<(u32, u32)> = regions.iter().map(|tile| (tile.x, tile.y)).collect();
        assert_eq!(corners, [(56, 56), (0, 0), (112, 0), (0, 112), (112, 112)]);
        assert!(regions.iter().all(|tile| tile.level == 0 && tile.width == 16));
    }
    let after = review.frame_detail(stars).await.unwrap();
    assert_eq!(after.record.as_ref(), Some(&record), "rendering changes no record");
    assert_eq!(after.state.values, detail.state.values);
    assert_eq!(indexed.library_state().await, before);
    indexed.assert_manifest();

    // Re-measuring the same bytes in a fresh catalog yields identical values.
    let fresh = Library::open(&indexed.temp.path().join("fresh.sqlite"), None).await.unwrap();
    let location = fresh
        .register_location(
            NativePath::from_path(&indexed.root),
            "Again".into(),
            LocationRole::Captures,
        )
        .await
        .unwrap();
    assert_eq!(scan_support::scan_to_end(&fresh, location.id).await.state, ScanState::Completed);
    let again: BTreeMap<String, Uuid> = fresh
        .catalog()
        .location_assets(location.id)
        .await
        .unwrap()
        .into_iter()
        .map(|asset| (asset.relative_path.display(), asset.id))
        .collect();
    let ids: Vec<Uuid> = indexed.names.iter().map(|name| again[name]).collect();
    let run = fresh.frame_review().start_measurement(&ids, &[]).await.unwrap();
    assert_eq!(finished(fresh.frame_review(), run.operation_id).await.state, RunState::Completed);
    for name in &indexed.names {
        let original = review.frame_detail(indexed.id(name)).await.unwrap().record.unwrap();
        let remeasured =
            fresh.frame_review().frame_detail(again[name]).await.unwrap().record.unwrap();
        assert_eq!(remeasured.basis.sha256(), original.basis.sha256(), "{name}");
        assert_eq!(bits(&remeasured), bits(&original), "{name}");
    }
    indexed.assert_manifest();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saturated_and_fitted_stars_disclose_their_basis_and_cutouts_refuse_changed_bytes() {
    let indexed = Indexed::new(write_pixel_frames).await;
    let review = indexed.review();
    indexed.measure_all().await;
    let stars_id = indexed.id("stars.fits");
    let path = indexed.root.join("stars.fits");

    let stars = review.frame_stars(stars_id).await.unwrap();
    assert_eq!(stars.state.state, FrameStateKind::Cached);
    let measurement_id = stars.measurement_id.unwrap();
    let saturated = nearest(&stars.stars, SATURATED);
    assert_eq!(saturated.state, StarState::Failed);
    assert!(saturated.reasons.contains(&StarReason::Saturated));
    assert_eq!((saturated.model, saturated.fwhm_px, saturated.hfr_px), (None, None, None));
    let fitted = nearest(&stars.stars, FITTED);
    assert_eq!(fitted.state, StarState::Fitted);
    assert_eq!(fitted.model, Some(StarModel::EllipticalGaussian));
    let (fwhm, hfr) = (fitted.fwhm_px.unwrap(), fitted.hfr_px.unwrap());
    assert!(fwhm > 3.0 && hfr > 1.0 && fwhm != hfr, "fwhm {fwhm} hfr {hfr}");

    // Frame values keep FWHM and HFR distinct, in pixels, with their source.
    let values = &stars.state.values;
    let fwhm_value = value(values, MetricId::FwhmMedian);
    let hfr_value = value(values, MetricId::HfrMedian);
    assert_eq!((fwhm_value.label.as_str(), fwhm_value.units), ("FWHM (Gaussian fit)", Units::Px));
    assert_eq!((hfr_value.label.as_str(), hfr_value.units), ("HFR (half-flux radius)", Units::Px));
    assert_eq!((fwhm_value.value, hfr_value.value), (Some(fwhm), Some(hfr)));
    assert_eq!(value(values, MetricId::StarCount).value, Some(2.0));
    assert_eq!(value(values, MetricId::FittedStarCount).value, Some(1.0));

    // Cutouts: observed, fitted and residual for the fitted star; observed
    // only for the failed one.
    let sha256 = review.open_frame(stars_id).await.unwrap().sha256;
    let cutout = |star: u32, sha256: String| CutoutRequest {
        asset_id: stars_id,
        measurement_id,
        star,
        sha256,
    };
    let fitted_cutouts = review.star_cutouts(&cutout(fitted.index, sha256.clone())).await.unwrap();
    let samples = (fitted_cutouts.width * fitted_cutouts.height) as usize;
    assert!(samples >= 81, "{samples}");
    assert_eq!(fitted_cutouts.observed.len(), samples);
    assert_eq!(fitted_cutouts.fitted.as_ref().map(Vec::len), Some(samples));
    assert_eq!(fitted_cutouts.residual.as_ref().map(Vec::len), Some(samples));
    let failed_cutouts =
        review.star_cutouts(&cutout(saturated.index, sha256.clone())).await.unwrap();
    assert_ne!(failed_cutouts.observed, [] as [platevault_core::SampleNumber; 0]);
    assert_eq!((failed_cutouts.fitted, failed_cutouts.residual), (None, None));

    // Disclosure of an asset taken from frame_states.
    let listed = review.frame_states(&[stars_id]).await.unwrap().remove(0);
    let detail = review.frame_detail(listed.asset_id).await.unwrap();
    assert_eq!(detail.asset.id, stars_id);
    assert_eq!(detail.asset.observed.filter.as_deref(), Some("L"));
    assert_eq!(detail.asset.observed.exposure_seconds, Some(300.0));
    let record = detail.record.as_ref().unwrap();
    assert_eq!(record.id, measurement_id);
    assert_eq!(record.method, MeasurementMethod::new("platevault.stars", 2));
    assert_eq!(record.basis.container, ImageFormat::Fits);
    assert_eq!(record.basis.sha256(), Some(sha256.as_str()));
    assert_eq!(sha256, indexed.manifest[&path]);
    assert_eq!(record.basis.fingerprint.size_bytes, detail.asset.fingerprint.size_bytes);
    let decoded = record.basis.decoded.as_ref().unwrap();
    assert_eq!(decoded.plane, PlaneBasis::Mono);
    assert_eq!(
        (decoded.sample_format, decoded.width, decoded.height),
        (SampleFormat::Int16, 128, 128)
    );
    assert_eq!(decoded.scaling, Scaling { zero: 32768.0, scale: 1.0 });
    assert_eq!(decoded.saturation.source, SaturationSource::TypeMaximum);
    assert_eq!(decoded.saturation.level, Some(65535.0));
    assert_eq!(detail.state.values.len(), 11);
    for value in &detail.state.values {
        assert_eq!(value.source, built_in(), "{value:?}");
        assert!(value.value.is_some() || value.reason.is_some(), "{value:?}");
    }
    assert_eq!(value(&detail.state.values, MetricId::BackgroundMedian).units, Units::Dn);
    let wire = serde_json::to_value(&detail).unwrap();
    assert_eq!(wire["record"]["basis"]["fingerprint"]["contentSha256"], sha256.as_str());
    assert_eq!(wire["record"]["method"]["name"], "platevault.stars");
    indexed.assert_manifest();

    // Same size and modification time, different bytes: the decoded digest no
    // longer matches the record's basis.
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 2881;
    bytes[last] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    let changed = review.open_frame(stars_id).await.unwrap();
    assert_ne!(changed.sha256, sha256);
    assert!(!changed.matches_record);
    let refused = review.star_cutouts(&cutout(fitted.index, changed.sha256.clone())).await;
    assert!(
        matches!(refused, Err(LibraryError::Conflict { id, .. }) if id == stars_id),
        "{refused:?}"
    );
    let stale =
        review.preview_tile(&tile_request(stars_id, &sha256, (0, 0, 8, 8), 0, Stretch::Auto)).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defect_and_cfa_frames_keep_masked_samples_and_mosaic_evidence() {
    let indexed = Indexed::new(write_pixel_frames).await;
    let review = indexed.review();
    let run = indexed.measure_all().await;
    assert_eq!(run.counters, counters(5, 0, 5, 0));
    let before = indexed.library_state().await;

    // Float32 frame: NaN and the infinities are counted, shown as stored and
    // excluded from every metric.
    let defects = indexed.id("defects.fits");
    let record = review.frame_detail(defects).await.unwrap().record.unwrap();
    let MeasurementOutcome::Measured { metrics, masks, .. } = &record.outcome else {
        panic!("{record:?}");
    };
    let expected = MaskCounts { nan: 1, pos_inf: 1, neg_inf: 1, blank: 0, saturated: 0 };
    assert_eq!(*masks, expected);
    let background = value(metrics, MetricId::BackgroundMedian);
    assert_eq!(background.units, Units::DataUnit);
    assert!((background.value.unwrap() - 1000.0).abs() < 2.0, "{background:?}");
    assert!(value(metrics, MetricId::BackgroundNoise).value.unwrap() < 12.0);
    let preview = review.open_frame(defects).await.unwrap();
    assert_eq!(preview.sample_format, SampleFormat::Float32);
    assert_eq!(preview.planes[0].masks, expected);
    let samples = review
        .sample_region(&SampleRequest {
            asset_id: defects,
            sha256: preview.sha256.clone(),
            plane: 0,
            x: 9,
            y: 10,
            width: 4,
            height: 1,
        })
        .await
        .unwrap();
    let categories: Vec<SampleCategory> = samples.iter().map(|sample| sample.category).collect();
    assert_eq!(
        categories,
        [
            SampleCategory::Valid,
            SampleCategory::Nan,
            SampleCategory::PosInf,
            SampleCategory::NegInf
        ]
    );
    assert_eq!((samples[1].x, samples[1].y), (10, 10));
    let wire = serde_json::to_value(&samples).unwrap();
    let shown: Vec<&serde_json::Value> =
        wire.as_array().unwrap()[1..].iter().map(|sample| &sample["value"]).collect();
    assert_eq!(shown, ["NaN", "Infinity", "-Infinity"]);
    assert_eq!(wire[1]["stored"], "NaN");
    assert!(wire[0]["value"].is_number());
    let tile = review
        .preview_tile(&tile_request(
            defects,
            &preview.sha256,
            (8, 8, 8, 8),
            0,
            Stretch::Linear { black: 900.0, white: 1100.0 },
        ))
        .await
        .unwrap();
    let mask = BASE64.decode(tile.masks.expect("masked samples carry a mask")).unwrap();
    let codes: Vec<(usize, u8)> = mask
        .iter()
        .enumerate()
        .filter(|(_, code)| **code != 0)
        .map(|(at, code)| (at, *code))
        .collect();
    assert_eq!(codes, [(18, 1), (19, 2), (20, 3)]);
    let gray = BASE64.decode(&tile.data).unwrap();
    assert_eq!((gray[18], gray[19], gray[20]), (0, 0, 0));

    // Integer frame: the BLANK sample keeps its stored value.
    let blank = indexed.id("blank.fits");
    let preview = review.open_frame(blank).await.unwrap();
    assert_eq!(preview.blank, Some(-32768));
    assert_eq!(preview.planes[0].masks.blank, 1);
    let samples = review
        .sample_region(&SampleRequest {
            asset_id: blank,
            sha256: preview.sha256.clone(),
            plane: 0,
            x: BLANK_AT.0,
            y: BLANK_AT.1,
            width: 1,
            height: 1,
        })
        .await
        .unwrap();
    assert_eq!(samples[0].category, SampleCategory::Blank);
    assert_eq!(samples[0].stored, StoredNumber::Integer(-32768));
    let record = review.frame_detail(blank).await.unwrap().record.unwrap();
    let MeasurementOutcome::Measured { masks, .. } = &record.outcome else { panic!("{record:?}") };
    assert_eq!(masks.blank, 1);

    // CFA mosaics: recorded pattern, mosaic tiles, no star metrics.
    for (name, source) in
        [("cfa.fits", CfaSource::BayerpatKeyword), ("cfa.xisf", CfaSource::ColorFilterArray)]
    {
        let id = indexed.id(name);
        let detail = review.frame_detail(id).await.unwrap();
        let record = detail.record.unwrap();
        let PlaneBasis::CfaMosaic(evidence) = &record.basis.decoded.as_ref().unwrap().plane else {
            panic!("{name}: {:?}", record.basis);
        };
        assert_eq!(
            (evidence.pattern.as_deref(), evidence.source),
            (Some("RGGB"), source),
            "{name}"
        );
        let MeasurementOutcome::Measured { metrics, stars, .. } = &record.outcome else {
            panic!("{record:?}");
        };
        assert_eq!(stars.as_slice(), []);
        for metric in [
            MetricId::StarCount,
            MetricId::FittedStarCount,
            MetricId::FwhmMedian,
            MetricId::HfrMedian,
        ] {
            let unavailable = value(metrics, metric);
            assert_eq!(unavailable.state, MetricState::Unavailable, "{name} {metric:?}");
            assert_eq!(unavailable.reason.as_deref(), Some("cfa_star_metrics_unqualified"));
        }
        assert_eq!(value(metrics, MetricId::BackgroundMedian).state, MetricState::Measured);
        assert_eq!(
            detail.state.basis.as_ref().unwrap().plane.as_ref(),
            Some(&record.basis.decoded.as_ref().unwrap().plane)
        );
        let preview = review.open_frame(id).await.unwrap();
        assert!(matches!(preview.planes[0].basis, PlaneBasis::CfaMosaic(_)));
        let tile = review
            .preview_tile(&tile_request(
                id,
                &preview.sha256,
                (0, 0, 2, 2),
                0,
                Stretch::Linear { black: 0.0, white: 2000.0 },
            ))
            .await
            .unwrap();
        // The CFA frame shows as the display-only colour tile (PIX-FR-24): each
        // pixel is R, the mean of the two greens and B of one 2x2 cell.
        assert_eq!(tile.channels, 3, "{name}");
        let gray = BASE64.decode(&tile.data).unwrap();
        let [red, green_a, green_b, blue] = CFA_GAINS;
        let expected: Vec<f64> = [red, f64::midpoint(green_a, green_b), blue]
            .iter()
            .cycle()
            .take(gray.len())
            .map(|gain| 1000.0 * gain * 255.0 / 2000.0)
            .collect();
        assert_eq!(gray.len(), 2 * 2 * 3, "{name}");
        for (shown, expected) in gray.iter().zip(&expected) {
            assert!(
                (f64::from(*shown) - expected).abs() <= 1.5,
                "{name}: {gray:?} vs {expected:?}"
            );
        }
    }
    assert_eq!(indexed.library_state().await, before);
    indexed.assert_manifest();
}

/// PIX-AC-10, PIX-FR-01 (n2ikv fix3), read and queue paths over the byte
/// changes. Without an observation the known identity stands; listing frames
/// in Review rehashes them, so changed bytes never read cached again and the
/// queue measures exactly those frames, from their current bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn review_rehashes_shown_frames_and_the_queue_measures_what_changed() {
    let indexed = Indexed::new(|root| write_frames(root, 3)).await;
    let review = indexed.review();
    let assets = indexed.assets();
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    let first = finished(review, run.operation_id).await;
    assert_eq!(first.counters, counters(3, 0, 3, 0));

    // 0 unchanged, 1 changed under equal size and mtime, 2 changed with new stats.
    change_bytes(&indexed.root, &indexed.names[1], true);
    change_bytes(&indexed.root, &indexed.names[2], false);

    // No observation yet: the known identity stands.
    let states = review.frame_states(&assets).await.unwrap();
    assert!(states.iter().all(|state| state.state == FrameStateKind::Cached), "{states:?}");

    // Review opens on them: none reads cached before its rehash confirms it.
    let sessions = indexed.library().catalog().list_sessions(&SessionQuery::default()).await;
    let session = sessions.unwrap()[0].session.id;
    review.open_session_review(session).await.unwrap();
    let list = review
        .session_review_list(
            session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::FileName,
        )
        .await
        .unwrap();
    assert_eq!(list.frames.len(), 3);
    for frame in &list.frames {
        if frame.asset.id != assets[0] {
            assert_ne!(
                frame.state.state,
                FrameStateKind::Cached,
                "changed bytes never read cached"
            );
        }
    }
    let states = verified(review, &assets).await;
    assert_eq!(states[0].state, FrameStateKind::Cached, "unchanged bytes rehash to the record");
    assert_eq!(states[1].state, FrameStateKind::NotMeasured, "equal stats are no proof");
    assert_eq!(states[2].state, FrameStateKind::NotMeasured);

    // The queue, after the rescan a changed mtime brings: only the changed
    // frames are measured, from their current bytes.
    assert_eq!(
        scan_support::scan_to_end(indexed.library(), indexed.location).await.state,
        ScanState::Completed
    );
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    let second = finished(review, run.operation_id).await;
    assert_eq!(second.counters, counters(3, 1, 2, 0));
    let states = review.frame_states(&assets).await.unwrap();
    let catalog = indexed.library().catalog();
    for (index, state) in states.iter().enumerate() {
        assert_eq!(state.state, FrameStateKind::Cached, "frame {index}");
        let record = catalog.measurement(state.measurement_id.unwrap()).await.unwrap();
        let current = support::digest(&indexed.root.join(&indexed.names[index]));
        assert_eq!(record.basis.sha256(), Some(current.as_str()), "frame {index}");
        let run = if index == 0 { first.operation_id } else { second.operation_id };
        assert_eq!(record.run_id, run, "frame {index}");
    }
}

/// Astra fix2 replay (n2ikv): bytes rewritten in place under equal stats after
/// their measurement committed. An explicit verification sees the conflict, and
/// from then on the frame never reads cached and the queue measures it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_verification_conflict_ends_validity_and_queues_the_frame() {
    let indexed = Indexed::new(|root| write_frames(root, 2)).await;
    let review = indexed.review();
    let assets = indexed.assets();
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    finished(review, run.operation_id).await;
    change_bytes(&indexed.root, &indexed.names[0], true);
    let catalog = indexed.library().catalog();
    // A same-stats rewrite: the verification hashes other bytes (a conflict
    // with a recorded digest, else a digest that is not the record's).
    let _ = catalog.verify_digest(assets[0], support_probe()).await;
    let states = review.frame_states(&assets).await.unwrap();
    assert_eq!(states[0].state, FrameStateKind::NotMeasured, "a conflict ends validity");
    assert_eq!(states[1].state, FrameStateKind::Cached);
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    let again = finished(review, run.operation_id).await;
    assert_eq!(again.counters, counters(2, 1, 1, 0), "the queue measures the changed frame");
    let states = review.frame_states(&assets).await.unwrap();
    assert_eq!(states[0].state, FrameStateKind::Cached);
}

/// Astra n2ikv fix3 repro 2a: a preview of bytes rewritten under equal stats
/// is an observation; the frame no longer reads cached and Measure measures
/// it instead of counting it cached.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_preview_revokes_identity_and_measure_measures_the_frame() {
    let indexed = Indexed::new(|root| write_frames(root, 1)).await;
    let review = indexed.review();
    let assets = indexed.assets();
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    finished(review, run.operation_id).await;
    change_bytes(&indexed.root, &indexed.names[0], true);
    // The preview hashes the current bytes: an observation, refused or not.
    let _ = review.open_frame(assets[0]).await;
    let states = review.frame_states(&assets).await.unwrap();
    assert_eq!(states[0].state, FrameStateKind::NotMeasured, "a refused preview ends validity");
    assert_eq!(
        scan_support::scan_to_end(indexed.library(), indexed.location).await.state,
        ScanState::Completed
    );
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    let again = finished(review, run.operation_id).await;
    assert_eq!(again.counters, counters(1, 0, 1, 0), "measured, not counted cached");
}

/// Astra n2ikv fix3 repro 3: Review listed a changed frame and the process
/// exited before or after its rehash. On reopen the frame never reads cached,
/// Measure measures it, and the session columns leave its old value out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listed_frame_stays_unproven_across_exit_and_reopen() {
    let mut indexed = Indexed::new(|root| write_frames(root, 1)).await;
    let assets = indexed.assets();
    let run = indexed.review().start_measurement(&assets, &[]).await.unwrap();
    finished(indexed.review(), run.operation_id).await;
    change_bytes(&indexed.root, &indexed.names[0], true);
    let sessions = indexed.library().catalog().list_sessions(&SessionQuery::default()).await;
    let session = sessions.unwrap()[0].session.id;
    indexed.review().open_session_review(session).await.unwrap();
    let list = indexed
        .review()
        .session_review_list(
            session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::FileName,
        )
        .await
        .unwrap();
    assert_ne!(list.frames[0].state.state, FrameStateKind::Cached);
    // Exit at once: the Review rehash may or may not have committed.
    indexed.reopen().await;
    let states = indexed.review().frame_states(&assets).await.unwrap();
    assert!(
        matches!(states[0].state, FrameStateKind::Verifying | FrameStateKind::NotMeasured),
        "durably unproven after reopen: {:?}",
        states[0]
    );
    let summary = indexed.library().catalog().session(session).await.unwrap();
    assert_eq!(
        summary.summary.measurements.fwhm.frames, 0,
        "session columns leave a value that is not valid out"
    );
    let run = indexed.review().start_measurement(&assets, &[]).await.unwrap();
    let again = finished(indexed.review(), run.operation_id).await;
    assert_eq!(again.counters, counters(1, 0, 1, 0), "Measure measures the unproven frame");
}

/// n2ikv fix4 break-it blocker: each Review open is its own observation. A
/// frame rehashed by one open and then rewritten under equal stats, with no
/// event, never reads cached at the next open; a listing alone writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_review_open_observes_its_frames_again() {
    let indexed = Indexed::new(|root| write_frames(root, 1)).await;
    let review = indexed.review();
    let assets = indexed.assets();
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    finished(review, run.operation_id).await;
    let sessions = indexed.library().catalog().list_sessions(&SessionQuery::default()).await;
    let session = sessions.unwrap()[0].session.id;
    review.open_session_review(session).await.unwrap();
    assert_eq!(verified(review, &assets).await[0].state, FrameStateKind::Cached);

    change_bytes(&indexed.root, &indexed.names[0], true);
    let catalog = indexed.library().catalog();
    let before = catalog.content_identity(assets[0]).await.unwrap();
    let list = review
        .session_review_list(
            session,
            ReviewFilter::All,
            &ReviewSort::default(),
            &NameTemplate::FileName,
        )
        .await
        .unwrap();
    assert_eq!(list.frames[0].state.state, FrameStateKind::Cached, "no observation yet");
    assert_eq!(
        catalog.content_identity(assets[0]).await.unwrap(),
        before,
        "a listing writes nothing"
    );

    review.open_session_review(session).await.unwrap();
    let states = verified(review, &assets).await;
    assert_eq!(states[0].state, FrameStateKind::NotMeasured, "the second open sees the change");
    let run = review.start_measurement(&assets, &[]).await.unwrap();
    assert_eq!(finished(review, run.operation_id).await.counters, counters(1, 0, 1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frame_tiles_summarise_the_recorded_stars_per_zone_and_refuse_bad_zones() {
    let indexed = Indexed::new(write_pixel_frames).await;
    let review = indexed.review();
    indexed.measure_all().await;
    let id = indexed.id("stars.fits");
    let stars = review.frame_stars(id).await.unwrap();
    let whole = FrameZone { x0: 0.0, y0: 0.0, width: 1.0e6, height: 1.0e6 };
    let nowhere = FrameZone { x0: -10.0, y0: -10.0, width: 5.0, height: 5.0 };

    let tiles = review.frame_tiles(id, &[whole, nowhere]).await.unwrap();
    assert_eq!(tiles.measurement_id, stars.measurement_id);
    assert_eq!(tiles.tiles.len(), 2);
    // The fixture has one fitted and one failed star: both are listed, but one
    // fitted star is below the three a median needs.
    assert_eq!(tiles.tiles[0].stars.len(), 2);
    assert_eq!(tiles.tiles[0].fitted_count, 1);
    assert_eq!(tiles.tiles[0].fwhm_px, None);
    assert_eq!(tiles.tiles[1].stars, []);

    let empty = FrameZone { width: 0.0, ..whole };
    assert!(review.frame_tiles(id, &[empty]).await.is_err());
    let nan = FrameZone { x0: f64::NAN, ..whole };
    assert!(review.frame_tiles(id, &[nan]).await.is_err());
}
