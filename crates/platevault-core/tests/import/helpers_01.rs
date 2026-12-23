/// The settled adoption a scan made of `asset_id` where it lies inside the
/// Calibration location (CAL-FR-06, astro_plan-8zmy6), or `None` while it is
/// still a candidate.
#[cfg(unix)]
async fn adopted_in_place(library: &Arc<Library>, asset_id: Uuid) -> Option<AdoptionOperation> {
    let adoptions = library
        .calibration_list_adoptions(Some(AdoptionState::Completed), 0, 0)
        .await
        .unwrap();
    adoptions.into_iter().find(|operation| {
        operation.master.as_ref().is_some_and(|master| {
            master.provenance.source.asset_id == Some(asset_id)
                && master.relative_path == master.provenance.source.relative_path
                && master.location_id == master.provenance.source.location_id.unwrap_or_default()
        })
    })
}

/// Scan the Calibration location, then review and adopt the master imported
/// as `master_dark_300s.fits` into `adopted/` (or take the scan's in-place
/// adoption of it, CAL-FR-06).
#[cfg(unix)]
async fn adopt_master_file(
    library: &Arc<Library>,
    calibration: Uuid,
) -> Result<AdoptionOperation, LibraryError> {
    scan_support::scan_to_end(library, calibration).await;
    let asset = library
        .catalog()
        .location_assets(calibration)
        .await?
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    if let Some(adopted) = adopted_in_place(library, asset.id).await {
        return Ok(adopted);
    }
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: calibration,
                relative_path: rel("adopted/master_dark_300s.fits"),
            },
        )
        .await?;
    library.calibration_adopt(review.id, review.revision).await
}

/// Scan the Calibration location and adopt the indexed file whose path
/// satisfies `pick` into `into`; `None` while no such file is indexed.
#[cfg(unix)]
async fn adopt_file_where(
    library: &Arc<Library>,
    calibration: Uuid,
    pick: impl Fn(&str) -> bool,
    into: &str,
) -> Option<Result<AdoptionOperation, LibraryError>> {
    scan_support::scan_to_end(library, calibration).await;
    let assets = library.catalog().location_assets(calibration).await.unwrap();
    let asset = assets.into_iter().find(|asset| pick(&asset.relative_path.display()))?;
    // A master inside the Calibration location is adopted where it lies by
    // the scan (CAL-FR-06, astro_plan-8zmy6): its settled in-place adoption is
    // the result. One the scan could not adopt is still a candidate, and its
    // explicit review gives the refusal.
    if let Some(adopted) = adopted_in_place(library, asset.id).await {
        return Some(Ok(adopted));
    }
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination { location_id: calibration, relative_path: rel(into) },
        )
        .await;
    Some(match review {
        Ok(review) => library.calibration_adopt(review.id, review.revision).await,
        Err(error) => Err(error),
    })
}

/// Import `masters/master_dark_300s.fits` on camera A by Copy and return both
/// cameras, the Calibration location and the imported file.
#[cfg(unix)]
async fn imported_master_on_a(fixture: &Fixture) -> (Camera, Camera, Uuid, PathBuf) {
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let calibration = fixture.calibration_id.unwrap();
    let imported = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    let original = fixture.calibration.join(imported.relative_path.relative_path().unwrap());
    (a, b, calibration, original)
}

/// A storage item copying or moving `from` to `relative` below `root`.
#[cfg(unix)]
async fn transfer_draft(
    library: &Library,
    from: &Path,
    root: &Path,
    relative: &str,
) -> Vec<StorageItemDraft> {
    vec![StorageItemDraft {
        source: library.review_storage_entry(native(from)).await.unwrap(),
        relied_on: Vec::new(),
        destination: Some(TransferDestination {
            root: native(root),
            relative: native(Path::new(relative)),
        }),
    }]
}

/// Rename the Calibration folder and reselect the location there.
#[cfg(unix)]
async fn reselect_location_at(library: &Library, id: Uuid, from: &Path, to: &Path) {
    fs::rename(from, to).unwrap();
    let current = library.catalog().location(id).await.unwrap();
    library.reselect_location(id, current.decision_revision, native(to)).await.unwrap();
}

/// The master is registered on camera A, and B holds nothing.
#[cfg(unix)]
async fn assert_adopted_on(library: &Library, a: &Camera, b: &Camera) {
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// astro_plan-00yon round 3: reselecting the Calibration root while a custody
/// Move is at `stop` renames every path its item recorded. Adoption is still
/// refused by the file's identity, never registered with no camera; once the
/// Move settles it adopts on A.
#[cfg(unix)]
async fn a_root_reselected_during_a_move_still_refuses(stop: ItemPhase) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
    let drafts = transfer_draft(&library, &original, &fixture.calibration, "moved/m.fits").await;
    let moving = library
        .catalog()
        .record_storage_operation(StorageOperationKind::Move, &drafts)
        .await
        .unwrap()
        .id;
    let trash = fixture.trash();
    let mut phase = ItemPhase::Pending;
    while phase != stop {
        let operation = library.step_storage_operation(moving, as_dyn(&trash)).await.unwrap();
        assert_ne!(operation.state, StorageOperationState::Settled);
        phase = operation.items[0].phase;
    }

    let moved = fixture.temp.path().join("Astro-T7").join("Calibration-moved");
    reselect_location_at(&library, calibration, &fixture.calibration, &moved).await;
    fs::create_dir_all(moved.join("adopted")).unwrap();
    let refused = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("moved/") && !path.contains("adopted/"),
        "adopted/from_moved.fits",
    ))
    .await
    .expect("the moved file is indexed")
    .expect_err("adopting under an open Move after a reselect must refuse");
    assert_eq!(refused.code(), LibraryErrorCode::SourceUnavailable, "{refused}");
    // Back at its recorded path the Move finishes, and the copy adopts on A.
    reselect_location_at(&library, calibration, &moved, &fixture.calibration).await;
    let done = library.run_storage_operation(moving, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, StorageOperationState::Settled);
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.contains("moved/") && !path.contains("adopted/"),
        "adopted/from_moved.fits",
    ))
    .await
    .expect("the moved file is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_adopted_on(&library, &a, &b).await;
}

#[cfg(unix)]
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

// ── Import review: the centre and rotation limits (CF2, owner 2026-10-20) ────
/// Lights 0′, 3′ and 7′ from the first framing, and one at the first
/// framing turned 4°.
fn spread_night(card: &Path, day: u32) {
    let shots = [
        Pointed::at(0),
        Pointed::at(1).offset(3.0),
        Pointed::at(2).offset(7.0),
        Pointed::at(3).rotatang(16.4),
    ];
    for (index, shot) in shots.iter().enumerate() {
        shot.day(day).write(&card.join(format!("spread_{day}_{index}.fits")));
    }
}

fn sizes(sessions: &[ImportSession]) -> Vec<usize> {
    sessions.iter().map(|session| session.items.len()).collect()
}

const fn limits(centre_arcmin: f64, rotation_deg: f64) -> SplitLimits {
    SplitLimits { max_centre_offset_arcmin: centre_arcmin, max_rotation_deg: rotation_deg }
}

// ── Start records the margins (LIB-FR-24, astro_plan-c3vln r4) ────────────────────
/// Save the Settings framing margins `margins`.
async fn save_margins(library: &Library, margins: FramingMargins) {
    let record = library.workflow_settings().await.unwrap();
    let settings = WorkflowSettings { framing: margins, ..record.settings };
    library.save_workflow_settings(record.revision, &settings).await.unwrap();
}

/// Light sessions in the catalog by size, and the flat state of each.
async fn catalog_flats(fixture: &Fixture) -> Vec<(usize, bool)> {
    let mut shape = Vec::new();
    for session in light_sessions(fixture).await {
        let status = fixture
            .library
            .catalog()
            .session_calibration(session.id, InventoryProbe::default())
            .await
            .unwrap();
        let declined = matches!(status.calibration.flat, PinState::Declined { .. });
        shape.push((session.asset_ids.len(), declined));
    }
    shape.sort_unstable();
    shape
}

// ── Answers bind to the lights they were made for (astro_plan-c3vln r5) ──────
/// The flat answers of every import light, by item.
fn flat_answers(view: &ImportOperation) -> Vec<(u32, Option<ImportCalibrationChoice>)> {
    view.sessions
        .iter()
        .flat_map(|session| {
            let choice = kind_review(session, InputKind::Flat).choice;
            session.items.iter().map(move |seq| (*seq, choice))
        })
        .collect()
}

/// Move the Settings default to 10′ before Start: Start refuses the review
/// of four one-light sessions and the review shows the new split, with no
/// light carrying the answer made for one of them.
async fn widened_before_start(library: &Library, chosen: &ImportOperation) -> ImportOperation {
    save_margins(library, FramingMargins { split: limits(10.0, 5.0), ..FramingMargins::default() })
        .await;
    let refused =
        library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap_err();
    let LibraryError::Conflict { current, .. } = refused else {
        panic!("Start refuses the stale review: {refused:?}")
    };
    let shown = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(shown.revision, current);
    assert_eq!(sizes(&shown.sessions), [4], "the review shows the new split");
    assert!(
        flat_answers(&shown).iter().all(|(_, choice)| choice.is_none()),
        "one light's No is not the four's"
    );
    assert!(shown.items.iter().all(|item| item.calibration_choice.is_empty()));
    shown
}

/// One row of the 4-light matrix: the Settings default splits the four
/// lights into four sessions; "No flats" on light `answered` only. With
/// `widen`, the default moves to 10′ before Start, so the reviewed sessions
/// no longer exist.
async fn bound_row(answered: usize, widen: bool) {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    save_margins(library, FramingMargins { split: limits(2.0, 3.0), ..FramingMargins::default() })
        .await;
    spread_night(&fixture.card, 14);
    let preview = fixture.preview().await;
    assert_eq!(sizes(&preview.sessions), [1, 1, 1, 1]);
    let light = preview.sessions[answered].items[0];
    let chosen = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            light,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let declined: Vec<u32> = flat_answers(&chosen)
        .into_iter()
        .filter(|(_, choice)| *choice == Some(ImportCalibrationChoice::No))
        .map(|(seq, _)| seq)
        .collect();
    assert_eq!(declined, [light], "row {answered}: the answer is the one light's");

    let (expected_catalog, reviewed) = if widen {
        (vec![(4, false)], widened_before_start(library, &chosen).await)
    } else {
        (vec![(1, false), (1, false), (1, false), (1, true)], chosen)
    };
    let started =
        library.start_import(reviewed.id, reviewed.revision, ImportMode::Copy).await.unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(catalog_flats(&fixture).await, expected_catalog, "row {answered}, widen {widen}");
    if !widen {
        for (seq, choice) in flat_answers(&done) {
            let expected = (seq == light).then_some(ImportCalibrationChoice::No);
            assert_eq!(choice, expected, "row {answered}: light {seq} keeps its own answer");
        }
    }
}

/// A second import source with `shots` named `{prefix}_{index}.fits`.
fn card_with(fixture: &Fixture, name: &str, shots: &[Pointed]) -> PathBuf {
    let card = fixture.temp.path().join("share").join(name);
    for (index, shot) in shots.iter().enumerate() {
        shot.write(&card.join(format!("lights/{name}_{index:03}.fits")));
    }
    card
}

async fn preview_of(fixture: &Fixture, card: &Path) -> ImportOperation {
    fixture
        .library
        .preview_import(ImportSourceSpec::Folder { path: native(card) }, CHECK)
        .await
        .unwrap()
}

// ── Home's import list and Location free space (PRJ-FR-17 sections 1 and 4) ─
/// A started, not yet run, Copy import of a new card with a light per minute.
async fn started(fixture: &Fixture, name: &str, minutes: &[u32]) -> ImportOperation {
    let shots: Vec<Pointed> = minutes.iter().map(|&minute| Pointed::at(minute)).collect();
    let preview = preview_of(fixture, &card_with(fixture, name, &shots)).await;
    fixture.library.start_import(preview.id, preview.revision, ImportMode::Copy).await.unwrap()
}

/// Record the first `failed` approved items as Failed and the rest as
/// copied, then settle: the durable rows a run that lost some items leaves.
async fn settle_with_failures(fixture: &Fixture, import: &ImportOperation, failed: usize) {
    let catalog = fixture.library.catalog();
    let record = catalog.import_record(import.id).await.unwrap();
    let outcomes: Vec<ImportItemRecord> = record
        .items
        .into_iter()
        .filter(|record| record.item.phase == ImportItemPhase::Pending)
        .enumerate()
        .map(|(index, mut record)| {
            if index < failed {
                record.item.phase = ImportItemPhase::Failed;
            } else {
                record.item.phase = ImportItemPhase::Copied;
                record.item.landed = true;
            }
            record
        })
        .collect();
    catalog.record_import_progress(import.id, &outcomes).await.unwrap();
    catalog.set_import_state(import.id, ImportState::Settled).await.unwrap();
}

/// The ids `import_list` reads in `states`, sorted.
async fn listed(library: &Library, states: &[ImportListState]) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> =
        library.import_list(states).await.unwrap().iter().map(|entry| entry.id).collect();
    ids.sort();
    ids
}

// ── Calibration in import review (LIB-FR-24, LIB-FR-25, LIB-FR-29) ──────────
fn kind_review(session: &ImportSession, kind: InputKind) -> &ImportKindReview {
    session.calibration.iter().find(|review| review.kind == kind).expect("each kind is shown")
}

async fn session_flat(fixture: &Fixture) -> (Uuid, SessionCalibration) {
    let sessions = light_sessions(fixture).await;
    assert_eq!(sessions.len(), 1, "one light session");
    let status = fixture
        .library
        .catalog()
        .session_calibration(sessions[0].id, InventoryProbe::default())
        .await
        .unwrap();
    (sessions[0].id, status.calibration)
}

/// Index the frames written below the captures root.
async fn index_captures(fixture: &Fixture) {
    assert_eq!(
        scan_support::scan_to_end(&fixture.library, fixture.captures_id).await.state,
        ScanState::Completed
    );
}

/// An indexed session from this camera and telescope, confirmed to the
/// `RedCat` rig, so import routing confirms that rig for its lights.
async fn confirmed_redcat(fixture: &Fixture) -> Uuid {
    light(
        &fixture.captures.join("earlier/NGC7000_OIII_000.fits"),
        Some("NGC7000"),
        "OIII",
        "2026-04-01T22:00:00",
    );
    index_captures(fixture).await;
    let redcat = fixture
        .library
        .catalog()
        .save_equipment(
            &Equipment {
                id: Uuid::new_v4(),
                name: "RedCat".into(),
                camera: Some("ZWO ASI2600MM Pro".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: Some(ColorKind::Mono),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let sessions = fixture.library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = &sessions[0].session;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    fixture.library.catalog().confirm_equipment(&[expected], redcat.id).await.unwrap();
    redcat.id
}

/// The light session of `preview` holding the light at `path`.
fn session_of<'a>(preview: &'a ImportOperation, path: &str) -> &'a ImportSession {
    let seq = item(preview, path).seq;
    preview.sessions.iter().find(|session| session.items.contains(&seq)).expect("in a session")
}

/// The user-actor writes the catalog's history holds for `session`'s flats.
async fn flat_writes(fixture: &Fixture, session: Uuid) -> i64 {
    use sqlx::Connection;
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query_scalar(
        "SELECT count(*) FROM session_calibration_history \
         WHERE session_id = ?1 AND kind = 'flat' AND actor = 'user'",
    )
    .bind(session.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap()
}

/// The flat input `session` suggests in review.
fn suggested_flat(session: &ImportSession) -> ImportCalibrationInput {
    match &kind_review(session, InputKind::Flat).state {
        ImportKindState::Suggested { input, .. } => input.clone(),
        other => panic!("a flat is suggested: {other:?}"),
    }
}

#[cfg(unix)]
static RECOVERY_STEPS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
#[cfg(unix)]
static RECOVERY_CRASH_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Record each step's name; stop (as a process that dies would) right after
/// step `RECOVERY_CRASH_AT`, counted from 1. 0 never stops.
#[cfg(unix)]
fn recovery_step(step: &str) {
    let taken = {
        let mut steps = RECOVERY_STEPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        steps.push(step.to_owned());
        steps.len()
    };
    assert_ne!(taken, RECOVERY_CRASH_AT.load(Ordering::Acquire), "crash after {step}");
}

#[cfg(unix)]
fn recorded_steps(crash_at: usize) -> ImportCheck {
    RECOVERY_STEPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    RECOVERY_CRASH_AT.store(crash_at, Ordering::Release);
    ImportCheck { after_step: Some(recovery_step), ..CHECK }
}

#[cfg(unix)]
fn steps_taken() -> Vec<String> {
    RECOVERY_STEPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// What the user sees of the accepted-flat import: its state (Interrupted
/// offers Retry), each item's phase, hold and indexing, and each session's
/// dark, flat and bias decision, with F1 named.
#[derive(Debug, PartialEq, Eq)]
#[cfg(unix)]
struct Seen {
    state: ImportState,
    items: Vec<(String, ImportItemPhase, Option<ImportBlock>, bool, bool)>,
    sessions: Vec<[String; 3]>,
}

#[cfg(unix)]
async fn seen(library: &Library, import: Uuid, f1: Uuid) -> Seen {
    let shown = library.import_operation(import).await.unwrap();
    let items = shown
        .items
        .iter()
        .map(|item| {
            (
                item.relative_path.to_path_buf().unwrap().display().to_string(),
                item.phase,
                item.block.clone(),
                item.landed,
                item.indexed,
            )
        })
        .collect();
    let pin = |state: &PinState| match state {
        PinState::Unresolved => "unresolved".to_owned(),
        PinState::Suggested { target, .. } => {
            format!("suggested {}", if target.input.id() == f1 { "F1" } else { "other" })
        }
        PinState::Pinned { target, origin } => {
            format!("pinned {origin:?} {}", if target.input.id() == f1 { "F1" } else { "other" })
        }
        PinState::Declined { origin } => format!("declined {origin:?}"),
    };
    let mut sessions = Vec::new();
    for summary in library.catalog().list_sessions(&SessionQuery::default()).await.unwrap() {
        let status = library
            .catalog()
            .session_calibration(summary.session.id, InventoryProbe::default())
            .await
            .unwrap();
        let calibration = status.calibration;
        sessions.push([pin(&calibration.dark), pin(&calibration.flat), pin(&calibration.bias)]);
    }
    sessions.sort();
    Seen { state: shown.state, items, sessions }
}

/// The accepted-flat Copy, stopped after the copy landed and before it was
/// indexed (after step `stop_at` of the run; 0 runs it to the end). Returns
/// the fixture, the import, F1 and the run's step names.
#[cfg(unix)]
async fn accepted_flat_copy(stop_at: usize) -> (Fixture, Uuid, Uuid, Vec<String>) {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let shown = suggested_flat(&preview.sessions[0]);
    let f1 = shown.input_id.expect("a library input");
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            preview.sessions[0].items[0],
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&shown),
        )
        .await
        .unwrap();
    let started = fixture
        .library
        .start_import(accepted.id, accepted.revision, ImportMode::Copy)
        .await
        .unwrap();
    let check = recorded_steps(stop_at);
    let library = Arc::clone(&fixture.library);
    let trash = as_dyn(&fixture.trash());
    let ran =
        tokio::spawn(async move { library.run_import_checked(started.id, trash, check).await })
            .await;
    match (stop_at, ran) {
        (0, Ok(Ok(ran))) => assert_eq!(ran.state, ImportState::Settled),
        (0, other) => panic!("the run without a stop: {other:?}"),
        (_, ran) => assert!(ran.is_err_and(|stopped| stopped.is_panic()), "stopped at {stop_at}"),
    }
    (fixture, started.id, f1, steps_taken())
}

/// Whether a session's kind is pinned or suggested, rather than not found.
fn offered(session: &ImportSession, kind: InputKind) -> bool {
    matches!(
        kind_review(session, kind).state,
        ImportKindState::Pinned { .. } | ImportKindState::Suggested { .. }
    )
}

/// The two-night alias fixture: `RedCat` on camera A from 2026-01-01 and B
/// from 2026-04-13, a light on 04-12 and on 04-14, a dark and a bias of
/// their shared model. Returns the rig, A and B.
async fn alias_nights(fixture: &Fixture) -> (Uuid, Camera, Camera) {
    let rig_id = confirmed_redcat(fixture).await;
    let (a, b) = two_cameras(&fixture.library).await;
    for (from, camera) in
        [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
    {
        add_version(fixture, rig_id, from, camera).await;
    }
    let card = &fixture.card;
    let full = |path: &str, kind: &str, exposure: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("EXPTIME", exposure),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
        ];
        if kind == "'LIGHT'" {
            keywords.extend([
                ("FILTER", "'Ha'"),
                ("OBJECT", "'NGC7000'"),
                ("TELESCOP", TELESCOPE),
                ("FOCALLEN", "250"),
                ("ROTATANG", "0.0"),
            ]);
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/first.fits", "LIGHT", "300", "2026-04-12T22:00:00");
    full("lights/second.fits", "LIGHT", "300", "2026-04-14T22:00:00");
    full("darks/dark_1.fits", "DARK", "300", "2026-04-13T12:00:00");
    full("bias/bias_1.fits", "BIAS", "0", "2026-04-13T12:05:00");
    (rig_id, a, b)
}

async fn add_version(fixture: &Fixture, rig_id: Uuid, from: time::Date, camera: &Camera) {
    let version = RigVersion {
        id: Uuid::new_v4(),
        rig_id,
        valid_from: from,
        optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
        rotator: RotatorPresence::Absent,
    };
    fixture.library.catalog().add_rig_version(&version).await.unwrap();
}

/// The import items of the raw set a session's kind is offered, if any.
fn offered_items(session: &ImportSession, kind: InputKind) -> Option<Vec<u32>> {
    match &kind_review(session, kind).state {
        ImportKindState::Pinned { input } | ImportKindState::Suggested { input, .. } => {
            Some(input.items.clone())
        }
        _ => None,
    }
}

/// Choose camera A for the one dark on the card and Start it in `mode`.
async fn dark_started_on(fixture: &Fixture, camera: &Camera, mode: ImportMode) -> ImportOperation {
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, camera.id).await.unwrap();
    library.start_import(chosen.id, chosen.revision, mode).await.unwrap()
}

/// Edit A's model so the header's model names only B; A comes back saved.
async fn retire_model(library: &Library, a: &Camera) -> Camera {
    let saved = library
        .catalog()
        .save_cameras(&[Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() }])
        .await
        .unwrap();
    saved[0].clone()
}

fn refused_for_import(error: &LibraryError, import_id: Uuid) {
    match error {
        LibraryError::Context { error, identity, .. } => {
            assert_eq!(*identity, Some(import_id), "names the import: {error}");
            assert!(matches!(**error, LibraryError::InvalidInput(_)), "{error}");
        }
        other => panic!("delete must refuse naming the import: {other:?}"),
    }
}

/// A change the frozen-plan matrix makes, and when: before Start (in the
/// preview) or after it.
#[derive(Clone, Copy, Debug)]
enum Mutation {
    /// B's model edited so the dark's header names only A.
    CameraModel,
    /// B renamed.
    CameraAlias,
    /// A flat arrives in the added folder, which is selected again.
    Reselect { started: bool },
    /// A flat arrives in the added folder; its parent folder is added.
    ParentFolder { started: bool },
    /// The added folder goes offline, then comes back.
    OfflineOnline,
    /// A flat arrives in the added folder after Start.
    LateFlat,
}

/// The file names of the frames an import landed and indexed.
fn imported_names(done: &ImportOperation) -> BTreeSet<String> {
    done.items
        .iter()
        .filter(|item| item.landed && item.indexed)
        .filter_map(|item| {
            item.source_path.to_path_buf().ok()?.file_name()?.to_str().map(str::to_owned)
        })
        .collect()
}

/// STO-IMP-FR-03, STO-IMP-FR-06, LIB-AC-28: Start freezes the plan. Each
/// dark keeps the camera Start recorded, so the import view offers it to
/// that camera's night whatever the cameras read later, as the run indexes
/// it; the approved members are the only frames imported; each added folder
/// is held to the identity it was approved with. In the preview, selecting
/// an added folder again, or adding its parent, brings in a flat that
/// arrived in it since. Each row: the change, the frames imported, and the
/// state the first run leaves.
const FROZEN_PLAN: [(Mutation, &[&str], ImportState); 8] = {
    use Mutation::*;
    const BASE: &[&str] = &["dark_b.fits", "first.fits", "flat_Ha_001.fits", "second.fits"];
    const LATE: &[&str] =
        &["dark_b.fits", "first.fits", "flat_Ha_001.fits", "flat_Ha_002.fits", "second.fits"];
    [
        (CameraModel, BASE, ImportState::Settled),
        (CameraAlias, BASE, ImportState::Settled),
        (Reselect { started: false }, LATE, ImportState::Settled),
        (Reselect { started: true }, BASE, ImportState::Settled),
        (ParentFolder { started: false }, LATE, ImportState::Settled),
        (ParentFolder { started: true }, BASE, ImportState::Settled),
        (OfflineOnline, BASE, ImportState::Interrupted),
        (LateFlat, BASE, ImportState::Settled),
    ]
};

macro_rules! frozen_plan_rows {
    ($($name:ident: $row:expr,)*) => {$(
        #[tokio::test]
        async fn $name() {
            frozen_plan_row($row).await;
        }
    )*};
}

frozen_plan_rows! {
    frozen_plan_camera_model_edit: 0,
    frozen_plan_camera_alias_edit: 1,
    frozen_plan_reselect_before_start: 2,
    frozen_plan_reselect_after_start: 3,
    frozen_plan_parent_folder_before_start: 4,
    frozen_plan_parent_folder_after_start: 5,
    frozen_plan_added_folder_offline_then_online: 6,
    frozen_plan_late_flat_after_start: 7,
}

/// One row's import: a rig of camera A, then B from 2026-04-13; lights on
/// 04-12 (A) and 04-14 (B); a dark of 04-13 answered B; an added folder
/// `elsewhere/flats` holding one flat.
struct FrozenPlan {
    fixture: Fixture,
    b: Camera,
    dark_b: u32,
    parent: PathBuf,
    added: PathBuf,
    gone: PathBuf,
}

impl FrozenPlan {
    /// The preview, with the dark answered B and the flats folder added.
    async fn new() -> (Self, ImportOperation) {
        let fixture = Fixture::new().await;
        let library = &fixture.library;
        let rig_id = confirmed_redcat(&fixture).await;
        let (a, b) = two_cameras(library).await;
        for (from, camera) in
            [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
        {
            let version = RigVersion {
                id: Uuid::new_v4(),
                rig_id,
                valid_from: from,
                optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
                rotator: RotatorPresence::Absent,
            };
            library.catalog().add_rig_version(&version).await.unwrap();
        }
        let full = |path: &Path, kind: &str, start: &str| {
            let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
            let mut keywords = vec![
                ("IMAGETYP", kind.as_str()),
                ("EXPTIME", "300"),
                ("GAIN", "100"),
                ("DATE-OBS", start.as_str()),
                ("INSTRUME", CAMERA),
                ("XBINNING", "1"),
                ("YBINNING", "1"),
            ];
            if kind == "'LIGHT'" {
                keywords.extend([
                    ("FILTER", "'Ha'"),
                    ("OBJECT", "'NGC7000'"),
                    ("TELESCOP", TELESCOPE),
                    ("FOCALLEN", "250"),
                    ("ROTATANG", "0.0"),
                ]);
            }
            frame(path, &keywords);
        };
        full(&fixture.card.join("lights/first.fits"), "LIGHT", "2026-04-12T22:00:00");
        full(&fixture.card.join("lights/second.fits"), "LIGHT", "2026-04-14T22:00:00");
        full(&fixture.card.join("darks/dark_b.fits"), "DARK", "2026-04-13T12:00:00");
        let parent = fixture.temp.path().join("elsewhere");
        let added = parent.join("flats");
        flat(&added.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");

        let preview = fixture.preview().await;
        let dark_b = item(&preview, "darks/dark_b.fits").seq;
        let chosen = library
            .choose_import_camera(preview.id, preview.revision, &[dark_b], b.id)
            .await
            .unwrap();
        let shown = library
            .add_import_folder(chosen.id, chosen.revision, native(&added), CHECK)
            .await
            .unwrap();
        let gone = fixture.temp.path().join("unmounted");
        (Self { fixture, b, dark_b, parent, added, gone }, shown)
    }

    /// A flat arriving in the added folder.
    fn late_flat(&self) {
        flat(&self.added.join("flat_Ha_002.fits"), "Ha", "2026-04-12T21:10:00");
    }

    /// Apply a before-Start `mutation` to `shown`.
    async fn before_start(&self, mutation: Mutation, shown: ImportOperation) -> ImportOperation {
        let folder = match mutation {
            Mutation::Reselect { started: false } => &self.added,
            Mutation::ParentFolder { started: false } => &self.parent,
            _ => return shown,
        };
        self.late_flat();
        self.fixture
            .library
            .add_import_folder(shown.id, shown.revision, native(folder), CHECK)
            .await
            .unwrap()
    }

    /// Apply an after-Start `mutation` to `started`.
    async fn after_start(&self, mutation: Mutation, started: &ImportOperation) {
        let library = &self.fixture.library;
        let folder = match mutation {
            Mutation::CameraModel => {
                let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..self.b.clone() };
                library.catalog().save_cameras(&[edited]).await.unwrap();
                return;
            }
            Mutation::CameraAlias => {
                let renamed = Camera { alias: Some("2600 Renamed".into()), ..self.b.clone() };
                library.catalog().save_cameras(&[renamed]).await.unwrap();
                return;
            }
            Mutation::OfflineOnline => {
                fs::rename(&self.added, &self.gone).unwrap();
                return;
            }
            Mutation::LateFlat => {
                self.late_flat();
                return;
            }
            Mutation::Reselect { started: true } => &self.added,
            Mutation::ParentFolder { started: true } => &self.parent,
            Mutation::Reselect { started: false } | Mutation::ParentFolder { started: false } => {
                return;
            }
        };
        self.late_flat();
        let refused =
            library.add_import_folder(started.id, started.revision, native(folder), CHECK).await;
        assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{mutation:?}: {refused:?}");
    }
}

async fn frozen_plan_row(row: usize) {
    let (mutation, imported, first_run) = FROZEN_PLAN[row];
    let (plan, shown) = FrozenPlan::new().await;
    let (library, b, dark_b) = (&plan.fixture.library, &plan.b, plan.dark_b);
    let shown = plan.before_start(mutation, shown).await;
    let started = library.start_import(shown.id, shown.revision, ImportMode::Copy).await.unwrap();
    plan.after_start(mutation, &started).await;
    let view = library.import_operation(started.id).await.unwrap();
    let (first, second) =
        (session_of(&view, "lights/first.fits"), session_of(&view, "lights/second.fits"));
    assert_eq!(offered_items(first, InputKind::Dark), None, "{mutation:?}: night A");
    assert_eq!(
        offered_items(second, InputKind::Dark),
        Some(vec![dark_b]),
        "{mutation:?}: night B keeps B's dark"
    );
    assert_eq!(
        item(&view, "darks/dark_b.fits").camera.as_ref().and_then(|q| q.chosen),
        Some(b.id),
        "{mutation:?}: the camera Start recorded"
    );

    let trash = plan.fixture.trash();
    let ran = library.run_import(started.id, as_dyn(&trash)).await.unwrap();
    assert_eq!(ran.state, first_run, "{mutation:?}");
    let done = if ran.state == ImportState::Interrupted {
        let waiting = item(&ran, "flat_Ha_001.fits");
        assert_eq!(waiting.phase, ImportItemPhase::Pending, "{mutation:?}: retryable");
        fs::rename(&plan.gone, &plan.added).unwrap();
        library.run_import(started.id, as_dyn(&trash)).await.unwrap()
    } else {
        ran
    };
    assert_eq!(done.state, ImportState::Settled, "{mutation:?}");
    let expected: BTreeSet<String> = imported.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(imported_names(&done), expected, "{mutation:?}: the frames imported");
    let sets = raw_set_sessions(library).await;
    assert!(
        sets.iter().any(|(_, camera)| *camera == Some(b.id)),
        "{mutation:?}: the dark's raw set reads B: {sets:?}"
    );
}

/// Copy `path` to a new file beside it and rename the copy over it: the
/// same bytes on another file.
fn relink(path: &Path) {
    let copy = path.with_extension("relink");
    fs::copy(path, &copy).unwrap();
    fs::rename(&copy, path).unwrap();
}

// ── r10: every decision is made against the preview the user saw ──────────────
//
// The matrix: each of the 7 decision kinds, made at the revision a preview
// returned with N lights in light 0's session, while the Settings now give M.
// N ≠ M conflicts and records nothing; at the revision read after it the
// answer is taken and reaches the M lights that read showed. N = M is taken
// at once. Copy settles either way, and the catalog holds only what was
// answered at a revision whose view matched.
#[derive(Clone, Copy, Debug)]
enum Kind {
    FrameType,
    LeaveOut,
    Merge,
    Camera,
    Target,
    Calibration,
    Repin,
}

const KINDS: [Kind; 7] = [
    Kind::FrameType,
    Kind::LeaveOut,
    Kind::Merge,
    Kind::Camera,
    Kind::Target,
    Kind::Calibration,
    Kind::Repin,
];

/// The two margins a kind is reviewed at: light 0's session has a different
/// number of lights at each (`spread_night`: 4 at 10′, 3 at 5′, 1 at 2′).
/// Merge needs two sessions at both, so it uses 5′ and 2′.
const fn kind_margins(kind: Kind) -> [SplitLimits; 2] {
    match kind {
        Kind::Merge => [limits(5.0, 5.0), limits(2.0, 3.0)],
        _ => [limits(10.0, 5.0), limits(5.0, 5.0)],
    }
}
