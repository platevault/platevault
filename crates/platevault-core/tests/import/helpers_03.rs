/// A master imported and adopted on A, whose bytes' records then name B too:
/// on the master row, or by a second import. With `light_first`, a light is
/// matched while the master still reads A, before the conflict.
#[cfg(unix)]
async fn adopted_master_in_conflict(
    fixture: &Fixture,
    on_master_row: bool,
    light_first: bool,
) -> (Camera, Camera, Uuid) {
    use sqlx::Connection;
    let library = Arc::clone(&fixture.library);
    let (a, b, calibration, original) = Box::pin(imported_master_on_a(fixture)).await;
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_master_file(&library, calibration)).await.unwrap();
    let master_id = adopted.master_id.expect("registered");
    assert_eq!(stored_camera(fixture, master_id).await, Some(a.id));
    if light_first {
        light(
            &fixture.captures.join("lights/light_1.fits"),
            Some("NGC7000"),
            "Ha",
            "2026-10-14T22:00:00",
        );
        scan_support::scan_to_end(&library, fixture.captures_id).await;
    }
    if on_master_row {
        let mut conn = raw_catalog(fixture).await;
        sqlx::query("UPDATE adopted_masters SET camera_id = ?1 WHERE id = ?2")
            .bind(b.id.to_string())
            .bind(master_id.to_string())
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
    } else {
        second_choice(fixture, &digest(&original), b.id).await;
    }
    (a, b, master_id)
}

/// The master a light's dark kind is suggested or pinned to, if any.
#[cfg(unix)]
async fn dark_target(fixture: &Fixture, light: Uuid) -> Option<Uuid> {
    let status =
        fixture.library.catalog().session_calibration(light, InventoryProbe::default()).await;
    match &status.unwrap().calibration.dark {
        PinState::Pinned { target, .. } | PinState::Suggested { target, .. } => {
            match target.input {
                InputRef::Master { master_id, .. } => Some(master_id),
                InputRef::RawSet { .. } => None,
            }
        }
        _ => None,
    }
}

/// Reassign offers no dark of `master_id` to `light`.
#[cfg(unix)]
async fn assert_not_offered(fixture: &Fixture, light: Uuid, master_id: Uuid) {
    let offers = fixture.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    assert!(
        offers.iter().all(
            |offer| !matches!(offer.target.input, InputRef::Master { master_id: id, .. } if id == master_id)
        ),
        "{offers:?}"
    );
}

/// Whether Reassign offers `light` a dark of `master_id`.
#[cfg(unix)]
async fn is_offered(fixture: &Fixture, light: Uuid, master_id: Uuid) -> bool {
    let offers = fixture.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    offers.iter().any(
        |offer| matches!(offer.target.input, InputRef::Master { master_id: id, .. } if id == master_id),
    )
}

/// The cameras the listing names for the conflict of `master_id`, by id.
#[cfg(unix)]
async fn listed_conflict(fixture: &Fixture, master_id: Uuid) -> BTreeSet<Uuid> {
    let inputs = fixture.library.calibration_inputs(&InputQuery::default()).await.unwrap();
    let row = inputs
        .iter()
        .find(|input| matches!(input.input, CandidateRef::Master { master_id: id, .. } if id == master_id))
        .expect("the master is listed");
    assert!(row.camera_conflict.iter().all(|choice| !choice.name.is_empty()), "{row:?}");
    row.camera_conflict.iter().map(|choice| choice.camera_id).collect()
}

/// A third import item of the bytes `sha256` that chose `camera`: a record
/// made after a decision, beside the two `second_choice` leaves.
#[cfg(unix)]
async fn later_choice(fixture: &Fixture, sha256: &str, camera: Uuid) {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let added = sqlx::query(
        "INSERT INTO import_items (op_id, seq, source_path, sha256, classification, \
         user_type, destination_location_id, destination_path, phase, reason, detail, \
         storage_op_id, storage_seq) \
         SELECT op_id, seq + 2000, CAST(source_path || x'2e63' AS BLOB), sha256, \
         classification, user_type, \
         destination_location_id, destination_path, phase, reason, \
         json_set(detail, '$.camera.chosen', ?1), storage_op_id, storage_seq \
         FROM import_items WHERE sha256 = ?2 AND seq < 1000",
    )
    .bind(camera.to_string())
    .bind(sha256)
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(added.rows_affected(), 1, "one first import item of these bytes");
    conn.close().await.unwrap();
}

/// How many decisions the catalog holds.
#[cfg(unix)]
async fn decisions(fixture: &Fixture) -> i64 {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let count = sqlx::query_scalar("SELECT COUNT(*) FROM master_camera_decisions")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    count
}

/// The digest of the bytes of `master_id`.
#[cfg(unix)]
async fn stored_digest(fixture: &Fixture, master_id: Uuid) -> String {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let sha = sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
        .bind(master_id.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    sha
}

/// Who chose a camera for the imported bytes.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Records {
    /// The import chose A.
    Chosen,
    /// The import chose A and a second import of the same bytes chose B.
    Conflict,
    /// The import asked no camera (no rig camera of the header model).
    None,
}

/// Where the file under review sits, relative to the imported copy.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Place {
    Same,
    CaseOnly,
    New,
}

#[cfg(unix)]
async fn master_matrix_cell(records: Records, place: Place, changed: bool, cell: &str) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    let original = Box::pin(matrix_import(&fixture, records, a.id)).await;
    if matches!(records, Records::Conflict) {
        second_choice(&fixture, &digest(&original), b.id).await;
    }
    let target = match place {
        Place::Same => original.clone(),
        Place::CaseOnly => original.with_file_name("MASTER_DARK_300S.fits"),
        Place::New => fixture.calibration.join("elsewhere/copy.fits"),
    };
    place_copy(&original, &target, changed);
    let pick = target.strip_prefix(&fixture.calibration).unwrap().display().to_string();
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let calibration = fixture.calibration_id.unwrap();
    let adopted =
        Box::pin(adopt_file_where(&library, calibration, |path| path == pick, "adopted/cell.fits"))
            .await
            .unwrap_or_else(|| panic!("{cell}: the file is indexed"));
    if matches!(records, Records::Conflict) && !changed {
        let error = adopted.expect_err(cell);
        assert!(matches!(unscoped(&error), LibraryError::IdentityConflict(_)), "{cell}: {error:?}");
        assert!(!fixture.calibration.join("adopted/cell.fits").exists(), "{cell}");
        return;
    }
    let adopted = adopted.unwrap_or_else(|error| panic!("{cell}: {error:?}"));
    assert_eq!(adopted.state, AdoptionState::Completed, "{cell}: {adopted:#?}");
    let expected = matches!(records, Records::Chosen).then_some(a.id).filter(|_| !changed);
    assert_eq!(stored_camera(&fixture, adopted.master_id.unwrap()).await, expected, "{cell}");
}

/// Copy `original` to `target` (unless they are one file), then rewrite it
/// with other bytes when `changed`.
#[cfg(unix)]
fn place_copy(original: &Path, target: &Path, changed: bool) {
    if original != target {
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(original, target).unwrap();
    }
    if changed {
        rewrite(target);
    }
}

/// Import one master dark: on camera `a` for Chosen and Conflict, of a model
/// no rig camera has (no camera question) for None. Returns the landed copy.
#[cfg(unix)]
async fn matrix_import(fixture: &Fixture, records: Records, a: Uuid) -> PathBuf {
    let model = match records {
        Records::None => "'QHY 268M'",
        Records::Chosen | Records::Conflict => CAMERA,
    };
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", model),
        ],
    );
    let preview = fixture.preview().await;
    let ready = match records {
        Records::None => preview,
        Records::Chosen | Records::Conflict => {
            let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
            fixture
                .library
                .choose_import_camera(preview.id, preview.revision, &master, a)
                .await
                .unwrap()
        }
    };
    fixture.run(&ready, ImportMode::Copy, &fixture.trash()).await;
    let imported = fixture
        .library
        .catalog()
        .location_assets(fixture.calibration_id.unwrap())
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    fixture.calibration.join(imported.relative_path.relative_path().unwrap())
}

// ── #2407 r10 review findings (self-contained, so they also run on r10) ──
#[cfg(unix)]
thread_local! {
    static REGRESSION_STEPS: std::cell::RefCell<(Vec<String>, usize)> =
        const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// Record each step; stop right after step `stop` of the plan (1-based).
#[cfg(unix)]
fn regression_step(step: &str) {
    let halt = REGRESSION_STEPS.with(|plan| {
        let mut plan = plan.borrow_mut();
        plan.0.push(step.to_owned());
        plan.0.len() == plan.1
    });
    assert!(!halt, "crash after {step}");
}

#[cfg(unix)]
fn regression_check(stop: usize) -> ImportCheck {
    REGRESSION_STEPS.with(|plan| *plan.borrow_mut() = (Vec::new(), stop));
    ImportCheck { after_step: Some(regression_step), ..CHECK }
}

#[cfg(unix)]
fn regression_steps() -> Vec<String> {
    REGRESSION_STEPS.with(|plan| plan.borrow().0.clone())
}

/// A started Copy whose review accepted a suggested flat for its light:
/// F1 in the library (`library`), or a flat the import brings in. Returns
/// the fixture and the import.
#[cfg(unix)]
async fn started_with_accepted_flat(library: bool) -> (Fixture, Uuid) {
    let fixture = Fixture::new().await;
    if library {
        flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
        index_captures(&fixture).await;
    } else {
        flat(&fixture.card.join("flat_Ha_001.fits"), "Ha", "2026-04-09T21:00:00");
    }
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let session = preview
        .sessions
        .iter()
        .find(|session| item(&preview, "ha_001.fits").seq == session.items[0])
        .expect("the light session");
    let shown = suggested_flat(session);
    assert_eq!(shown.input_id.is_some(), library, "the premise: {shown:?}");
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            session.items[0],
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
    (fixture, started.id)
}

/// The flat decision of the session holding the import's light.
#[cfg(unix)]
async fn light_flat(library: &Library) -> PinState {
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let summary = sessions.first().expect("a light session");
    let status = library
        .catalog()
        .session_calibration(summary.session.id, InventoryProbe::default())
        .await
        .unwrap();
    status.calibration.flat
}

/// Run `import` on `library` with `check` until the hook stops it.
#[cfg(unix)]
async fn stopped_run(fixture: &Fixture, import: Uuid, check: ImportCheck) {
    let library = Arc::clone(&fixture.library);
    let trash = as_dyn(&fixture.trash());
    let ran =
        tokio::spawn(async move { library.run_import_checked(import, trash, check).await }).await;
    assert!(ran.is_err_and(|stopped| stopped.is_panic()), "the run stopped");
}

/// The step the run indexes at, read from a run that never stops.
#[cfg(unix)]
async fn indexing_step(library: bool) -> usize {
    let (fixture, import) = started_with_accepted_flat(library).await;
    let ran = fixture
        .library
        .run_import_checked(import, as_dyn(&fixture.trash()), regression_check(0))
        .await
        .unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    assert!(
        matches!(light_flat(&fixture.library).await, PinState::Pinned { .. }),
        "the control confirms the flat"
    );
    regression_steps().iter().position(|step| step == "decisions").expect("indexing")
}

// ── #2407 r11: answers are records; every fault leaves them to Retry ──
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The process stops right after the step.
    Crash,
    /// The step's write fails, with nothing written.
    FailedWrite,
}

#[cfg(unix)]
#[derive(Default)]
struct Plan {
    steps: Vec<String>,
    writes: Vec<String>,
    crash_after: usize,
    fail_write: usize,
}

#[cfg(unix)]
thread_local! {
    static PLAN: std::cell::RefCell<Plan> = std::cell::RefCell::new(Plan::default());
}

#[cfg(unix)]
fn planned_step(step: &str) {
    let halt = PLAN.with(|plan| {
        let mut plan = plan.borrow_mut();
        plan.steps.push(step.to_owned());
        plan.steps.len() == plan.crash_after
    });
    assert!(!halt, "crash after {step}");
}

#[cfg(unix)]
fn planned_write(step: &str) -> bool {
    PLAN.with(|plan| {
        let mut plan = plan.borrow_mut();
        plan.writes.push(step.to_owned());
        plan.writes.len() == plan.fail_write
    })
}

/// A check that faults as `fault` says (step or write `k`, 1-based), and
/// records the steps and writes it saw.
#[cfg(unix)]
fn planned(fault: Option<(Fault, usize)>) -> ImportCheck {
    PLAN.with(|plan| {
        *plan.borrow_mut() = match fault {
            None => Plan::default(),
            Some((Fault::Crash, k)) => Plan { crash_after: k, ..Plan::default() },
            Some((Fault::FailedWrite, k)) => Plan { fail_write: k, ..Plan::default() },
        };
    });
    ImportCheck { after_step: Some(planned_step), fail_write: Some(planned_write), ..CHECK }
}

#[cfg(unix)]
fn plan_seen() -> (Vec<String>, Vec<String>) {
    PLAN.with(|plan| {
        let plan = plan.borrow();
        (plan.steps.clone(), plan.writes.clone())
    })
}

/// What the user sees of an import, and what `derive` reads of its answers.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    seen: Seen,
    reasons: Vec<Option<ReasonCode>>,
    answers: Vec<(u64, bool, Vec<String>)>,
}

#[cfg(unix)]
async fn outcome(library: &Library, import: Uuid, f1: Uuid) -> Outcome {
    use platevault_core::import::AnswerState;
    let shown = library.import_operation(import).await.unwrap();
    let reasons = shown.items.iter().map(|item| item.reason.as_ref().map(|r| r.code)).collect();
    let answers = library
        .import_answer_statuses(import)
        .await
        .unwrap()
        .into_iter()
        .map(|status| {
            let states = status
                .sessions
                .iter()
                .map(|session| match session.state {
                    AnswerState::Applied => "applied".to_owned(),
                    AnswerState::Superseded => "superseded".to_owned(),
                    AnswerState::Waiting => "waiting".to_owned(),
                    AnswerState::Refused => "refused".to_owned(),
                    AnswerState::Due => format!("due {:?}", session.kind),
                })
                .collect();
            (status.seq, status.waiting, states)
        })
        .collect();
    Outcome { seen: seen(library, import, f1).await, reasons, answers }
}

/// The accepted-flat Copy of `library` (see [`started_with_accepted_flat`])
/// and the id F1 reads as: the library flat's, else none.
#[cfg(unix)]
async fn accepted_flat(library: bool) -> (Fixture, Uuid, Uuid) {
    let (fixture, import) = started_with_accepted_flat(library).await;
    let f1 = if library {
        let inputs = fixture.library.import_operation(import).await.unwrap();
        inputs
            .items
            .iter()
            .flat_map(|item| &item.calibration_choice)
            .find_map(|choice| choice.reviewed.as_ref()?.input_id)
            .expect("the reviewed library flat")
    } else {
        Uuid::nil()
    };
    (fixture, import, f1)
}

/// Run `import` with `check` in a task, as a process the check can stop.
#[cfg(unix)]
async fn run_faulted(
    fixture: &Fixture,
    import: Uuid,
    check: ImportCheck,
) -> Result<Result<ImportOperation, LibraryError>, tokio::task::JoinError> {
    let library = Arc::clone(&fixture.library);
    let trash = as_dyn(&fixture.trash());
    tokio::spawn(async move { library.run_import_checked(import, trash, check).await }).await
}

/// Open the catalog, then Retry twice; returns what the user then sees.
#[cfg(unix)]
async fn reopen_and_retry_twice(fixture: &Fixture, import: Uuid, label: &str) -> Arc<Library> {
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let reopened = Library::open(&catalog, None).await.unwrap();
    let state = reopened.import_operation(import).await.unwrap().state;
    assert!(
        matches!(state, ImportState::Interrupted | ImportState::Settled),
        "{label}: Retry is offered or nothing is left: {state:?}"
    );
    for retry in 0..2 {
        let ran = reopened.run_import(import, as_dyn(&fixture.trash())).await;
        assert!(ran.is_ok(), "{label}: Retry {retry}: {ran:?}");
    }
    reopened
}

/// The Copy run with no fault: what every arm must end as.
#[cfg(unix)]
async fn no_fault(library: bool) -> (Outcome, Vec<String>, Vec<String>) {
    let (fixture, import, f1) = accepted_flat(library).await;
    let ran = fixture
        .library
        .run_import_checked(import, as_dyn(&fixture.trash()), planned(None))
        .await
        .unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    let (steps, writes) = plan_seen();
    let control = outcome(&fixture.library, import, f1).await;
    assert!(
        control.seen.sessions.iter().any(|kinds| kinds[1].starts_with("pinned Confirmed")),
        "the control confirms the accepted flat: {control:?}"
    );
    assert_eq!(control.answers, [(1, false, vec!["applied".to_owned()])], "{control:?}");
    (control, steps, writes)
}

// PR-justified: an accepted flat survives a fault at any run step; nightly is too late for a lost user answer.
/// #2407 r11: a crash after, or a failed write at, every step of the run
/// (transfer, indexing, applying the answer), then an open and two Retries,
/// ends as the run with no fault did: the same statuses, decisions and
/// derived answers.
#[cfg(unix)]
async fn every_run_fault_ends_as_no_fault(library: bool) {
    let (control, steps, writes) = no_fault(library).await;
    assert!(steps.iter().any(|step| step == "answer"), "the run applies the answer: {steps:?}");
    for (fault, names) in [(Fault::Crash, &steps), (Fault::FailedWrite, &writes)] {
        for (k, name) in names.iter().enumerate().map(|(at, name)| (at + 1, name)) {
            if !support::sampled(k, names.len()) {
                continue;
            }
            let label = format!("{fault:?} at run step {k} ({name})");
            let (fixture, import, f1) = accepted_flat(library).await;
            let ran = run_faulted(&fixture, import, planned(Some((fault, k)))).await;
            match fault {
                Fault::Crash => {
                    assert!(ran.is_err_and(|stopped| stopped.is_panic()), "{label}: stopped");
                }
                Fault::FailedWrite => assert!(ran.is_ok(), "{label}: no panic"),
            }
            let reopened = reopen_and_retry_twice(&fixture, import, &label).await;
            assert_eq!(outcome(&reopened, import, f1).await, control, "{label}");
        }
    }
}

// PR-justified: an accepted flat survives a fault at any recovery step; nightly is too late for a lost user answer.
/// #2407 r11: the run stops before indexing; then a crash after, or a
/// failed write at, every step of the recovery the next open runs, then two
/// more opens and two Retries, ends as the run with no fault did.
#[cfg(unix)]
async fn every_recovery_fault_ends_as_no_fault(library: bool) {
    let (control, steps, _) = no_fault(library).await;
    let indexing = steps.iter().position(|step| step == "decisions").expect("indexing");
    let stopped = || async move {
        let (fixture, import, f1) = accepted_flat(library).await;
        let ran = run_faulted(&fixture, import, planned(Some((Fault::Crash, indexing)))).await;
        assert!(ran.is_err_and(|stopped| stopped.is_panic()), "stopped before indexing");
        (fixture, import, f1)
    };
    let (fixture, _, _) = stopped().await;
    Library::open_checked(&fixture.temp.path().join("catalog.sqlite"), planned(None))
        .await
        .unwrap();
    let (recovery, recovery_writes) = plan_seen();
    assert!(recovery.iter().any(|step| step == "answer"), "recovery applies: {recovery:?}");
    for (fault, names) in [(Fault::Crash, &recovery), (Fault::FailedWrite, &recovery_writes)] {
        for (k, name) in names.iter().enumerate().map(|(at, name)| (at + 1, name)) {
            if !support::sampled(k, names.len()) {
                continue;
            }
            let label = format!("{fault:?} at recovery step {k} ({name})");
            let (fixture, import, f1) = stopped().await;
            let catalog = fixture.temp.path().join("catalog.sqlite");
            let check = planned(Some((fault, k)));
            let opened =
                tokio::spawn(async move { Library::open_checked(&catalog, check).await }).await;
            match fault {
                Fault::Crash => {
                    assert!(opened.is_err_and(|stopped| stopped.is_panic()), "{label}: stopped");
                }
                Fault::FailedWrite => assert!(opened.is_ok_and(|opened| opened.is_ok()), "{label}"),
            }
            // A second recovery, then the open Retry runs from.
            Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
            let reopened = reopen_and_retry_twice(&fixture, import, &label).await;
            assert_eq!(outcome(&reopened, import, f1).await, control, "{label}");
        }
    }
}

// ── #2407 r11 review findings (on f983cb0fb's APIs, so they run there too) ──
/// A standing light session, then a Move of two lights a 1′ review limit
/// splits but the standing session's 5′ rejoins: No flats on the first,
/// Later on the second. With `pause`, the share drops once the first source
/// is in the Trash, comes back, and the import is retried. Returns the flat
/// decision of the one session the four frames form.
#[cfg(unix)]
async fn no_then_later_rejoining_one_session(pause: bool) -> PinState {
    let fixture = Fixture::new().await;
    let first = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1)]);
    let preview = preview_of(&fixture, &first).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let card = card_with(&fixture, "late", &[Pointed::at(10), Pointed::at(11).offset(2.0)]);
    let preview = preview_of(&fixture, &card).await;
    let narrow = fixture
        .library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(1.0, 3.0)))
        .await
        .unwrap();
    assert_eq!(sizes(&narrow.sessions), [1, 1], "review splits them");
    let library = &fixture.library;
    let (first_seq, second_seq) = (narrow.sessions[0].items[0], narrow.sessions[1].items[0]);
    let (first_seq, second_seq) = (first_seq.min(second_seq), first_seq.max(second_seq));
    let no = library
        .choose_import_calibration(
            narrow.id,
            narrow.revision,
            first_seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let later = library
        .choose_import_calibration(
            no.id,
            no.revision,
            second_seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Later),
            None,
        )
        .await
        .unwrap();
    let away = card.with_file_name("late (unmounted)");
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    if pause {
        let (card, away) = (card.clone(), away.clone());
        let dropped = AtomicBool::new(false);
        trash.after_move = Some(Box::new(move |_| {
            if !dropped.swap(true, Ordering::AcqRel) {
                fs::rename(&card, &away).unwrap();
            }
        }));
    }
    let trash = Arc::new(trash);
    let ran = fixture.run(&later, ImportMode::Move, &trash).await;
    if pause {
        assert_eq!(ran.state, ImportState::Interrupted, "the share dropped");
        fs::rename(&away, &card).unwrap();
        let retried = library.run_import(ran.id, as_dyn(&trash)).await.unwrap();
        assert_eq!(retried.state, ImportState::Settled);
    } else {
        assert_eq!(ran.state, ImportState::Settled);
    }
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the four frames form one session");
    assert_eq!(sessions[0].asset_ids.len(), 4);
    light_flat(library).await
}

/// Refuse every pinned calibration write in the catalog, as a write the
/// catalog refuses for what it is.
#[cfg(unix)]
async fn refuse_pins(catalog: &Path) -> sqlx::SqlitePool {
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_pinned_insert BEFORE INSERT ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_pinned_update BEFORE UPDATE ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    raw
}

/// r11 review finding 1, across imports: two started imports bring lights
/// that rejoin one standing session, No in the older answer and Later in the
/// newer. Whichever runs first, the latest answer decides.
#[cfg(unix)]
async fn two_started_imports_answering_one_session(newer_first: bool) -> PinState {
    let fixture = Fixture::new().await;
    let dusk = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1)]);
    let preview = preview_of(&fixture, &dusk).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let library = &fixture.library;
    let mut started = Vec::new();
    for (name, minute, choice) in
        [("older", 10, ImportCalibrationChoice::No), ("newer", 12, ImportCalibrationChoice::Later)]
    {
        let card = card_with(&fixture, name, &[Pointed::at(minute)]);
        let preview = preview_of(&fixture, &card).await;
        let answered = library
            .choose_import_calibration(
                preview.id,
                preview.revision,
                preview.sessions[0].items[0],
                InputKind::Flat,
                Some(choice),
                None,
            )
            .await
            .unwrap();
        let run = library.start_import(answered.id, answered.revision, ImportMode::Copy);
        started.push(run.await.unwrap().id);
    }
    if newer_first {
        started.reverse();
    }
    for import in started {
        let ran = library.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
        assert_eq!(ran.state, ImportState::Settled, "a deferred answer holds nothing");
    }
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the four frames form one session");
    light_flat(library).await
}

/// The refusal row shows a Retry: only on the answer still the target.
#[cfg(unix)]
fn offers_retry(refusal: &ImportAnswerRefusal) -> bool {
    refusal.retry
}

// ── #2407 r13: one convergence rule. Every schedule ends at the target ──
/// The answers a schedule pairs, older first.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Pair {
    NoLater,
    NoAccept,
    LaterAccept,
}

#[cfg(unix)]
impl Pair {
    const fn choices(self) -> [ImportCalibrationChoice; 2] {
        match self {
            Self::NoLater => [ImportCalibrationChoice::No, ImportCalibrationChoice::Later],
            Self::NoAccept => [ImportCalibrationChoice::No, ImportCalibrationChoice::Accept],
            Self::LaterAccept => [ImportCalibrationChoice::Later, ImportCalibrationChoice::Accept],
        }
    }
}

/// One step of a schedule. The catalog refuses every decision written to a
/// session's kind (a pin or a No) until `Lift`.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RaceStep {
    StartA,
    StartB,
    RunA,
    RunB,
    Lift,
    Retry,
}

/// Every order of the six steps in which each import starts before it runs.
#[cfg(unix)]
fn schedules() -> Vec<Vec<RaceStep>> {
    fn extend(prefix: &mut Vec<RaceStep>, left: &mut Vec<RaceStep>, out: &mut Vec<Vec<RaceStep>>) {
        if left.is_empty() {
            out.push(prefix.clone());
            return;
        }
        for at in 0..left.len() {
            let step = left[at];
            let blocked = (step == RaceStep::RunA && !prefix.contains(&RaceStep::StartA))
                || (step == RaceStep::RunB && !prefix.contains(&RaceStep::StartB));
            if blocked {
                continue;
            }
            left.remove(at);
            prefix.push(step);
            extend(prefix, left, out);
            prefix.pop();
            left.insert(at, step);
        }
    }
    let mut out = Vec::new();
    let mut left = vec![
        RaceStep::StartA,
        RaceStep::StartB,
        RaceStep::RunA,
        RaceStep::RunB,
        RaceStep::Lift,
        RaceStep::Retry,
    ];
    extend(&mut Vec::new(), &mut left, &mut out);
    out
}

/// What a calibration answer, as the target, leaves the flat at, with
/// library flat F1 suggested to the session.
#[cfg(unix)]
fn implied(choice: ImportCalibrationChoice, flat: &PinState) -> bool {
    match choice {
        ImportCalibrationChoice::No => {
            matches!(flat, PinState::Declined { origin: DeclineOrigin::User })
        }
        ImportCalibrationChoice::Later => matches!(flat, PinState::Suggested { .. }),
        ImportCalibrationChoice::Accept => matches!(
            flat,
            PinState::Pinned { origin: PinOrigin::Confirmed | PinOrigin::Reassigned, .. }
        ),
    }
}

/// Refuse every decision on a session's kind: a pin or a No.
#[cfg(unix)]
async fn refuse_decisions(catalog: &Path) -> sqlx::SqlitePool {
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_decided_insert BEFORE INSERT ON session_calibration_kinds \
         WHEN NEW.state IN ('pinned', 'declined') BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_decided_update BEFORE UPDATE ON session_calibration_kinds \
         WHEN NEW.state IN ('pinned', 'declined') BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    raw
}

#[cfg(unix)]
async fn lift_refusal(raw: &sqlx::SqlitePool) {
    sqlx::raw_sql("DROP TRIGGER refuse_decided_insert; DROP TRIGGER refuse_decided_update;")
        .execute(raw)
        .await
        .unwrap();
}

/// Retry each refusal shown with a Retry, on either import.
#[cfg(unix)]
async fn retry_shown(library: &Library, imports: &[Uuid]) {
    for import in imports {
        let shown = library.import_operation(*import).await.unwrap();
        let seqs: BTreeSet<u64> = shown
            .items
            .iter()
            .flat_map(|item| &item.answer_refusals)
            .filter(|refusal| offers_retry(refusal))
            .map(|refusal| refusal.answer_seq)
            .collect();
        for seq in seqs {
            library.retry_import_answer(*import, seq).await.unwrap();
        }
    }
}

/// Library flat F1, then A's and B's previews each with one light of one
/// night, answered in that order (A the older seq), neither started. Also
/// returns F1 as an input.
#[cfg(unix)]
async fn answer_both(pair: Pair) -> (Fixture, Vec<ImportOperation>, Option<InputRef>) {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let library = Arc::clone(&fixture.library);
    let mut answered = Vec::new();
    let mut f1 = None;
    for (name, start, choice) in [
        ("a", "2026-04-12T22:00:00", pair.choices()[0]),
        ("b", "2026-04-12T22:10:00", pair.choices()[1]),
    ] {
        let card = fixture.temp.path().join("share").join(name);
        light(&card.join(format!("ha_{name}.fits")), Some("NGC7000"), "Ha", start);
        let preview = preview_of(&fixture, &card).await;
        let session = &preview.sessions[0];
        let shown = suggested_flat(session);
        if let Some(id) = shown.input_id {
            f1 = library.catalog().current_input(id).await.unwrap();
        }
        let shown = (choice == ImportCalibrationChoice::Accept).then_some(shown);
        let answer = library
            .choose_import_calibration(
                preview.id,
                preview.revision,
                session.items[0],
                InputKind::Flat,
                Some(choice),
                shown.as_ref(),
            )
            .await
            .unwrap();
        answered.push(answer);
    }
    (fixture, answered, f1)
}

/// Start or run A or B; any other step is the caller's.
#[cfg(unix)]
async fn take_step(
    fixture: &Fixture,
    answered: &[ImportOperation],
    ids: &mut [Uuid; 2],
    step: RaceStep,
) -> Result<(), String> {
    let library = &fixture.library;
    match step {
        RaceStep::StartA | RaceStep::StartB => {
            let at = usize::from(step == RaceStep::StartB);
            let preview = &answered[at];
            let started =
                library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
            ids[at] = started.map_err(|error| format!("{step:?}: {error}"))?.id;
        }
        RaceStep::RunA | RaceStep::RunB => {
            let at = usize::from(step == RaceStep::RunB);
            let ran = library.run_import(ids[at], as_dyn(&fixture.trash())).await;
            let state = ran.map_err(|error| format!("{step:?}: {error}"))?.state;
            if state != ImportState::Settled {
                return Err(format!("{step:?} left the import {state:?}"));
            }
        }
        RaceStep::Lift | RaceStep::Retry => {}
    }
    Ok(())
}

/// Two imports each bring one light of one night, so both form one
/// session; library flat F1 is suggested to it. A answers first (the older
/// seq), B second, both before either starts. Runs `schedule`, then checks
/// the flat against B's answer, the target: at its end (unless B's write is
/// still refused) and once a closing lift and Retry are done.
#[cfg(unix)]
async fn run_schedule(pair: Pair, schedule: Vec<RaceStep>) -> Result<(), String> {
    let (fixture, answered, _) = Box::pin(answer_both(pair)).await;
    let library = Arc::clone(&fixture.library);
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_decisions(&catalog).await;
    let mut lifted = false;
    let mut ids = [answered[0].id, answered[1].id];
    for step in &schedule {
        match step {
            RaceStep::Lift => {
                lift_refusal(&raw).await;
                lifted = true;
            }
            RaceStep::Retry => retry_shown(&library, &ids).await,
            _ => Box::pin(take_step(&fixture, &answered, &mut ids, *step)).await?,
        }
    }
    let sessions = light_sessions(&fixture).await;
    if sessions.len() != 1 || sessions[0].asset_ids.len() != 2 {
        return Err(format!("the premise: one session of both lights: {}", sessions.len()));
    }
    let target = pair.choices()[1];
    let flat_now = light_flat(&library).await;
    let shown = library.import_operation(ids[1]).await.unwrap();
    let held = shown.items.iter().flat_map(|item| &item.answer_refusals).any(offers_retry);
    if !held && !implied(target, &flat_now) {
        return Err(format!("{target:?} is the target, the flat reads {flat_now:?}"));
    }
    // A Later leaves the kind as it was, so only a No or an Accept older
    // than the refused target can be seen to decide in its place.
    let older = pair.choices()[0];
    let decides = older != ImportCalibrationChoice::Later;
    if held && decides && implied(older, &flat_now) && !implied(target, &flat_now) {
        return Err(format!("the older answer decided while the target is refused: {flat_now:?}"));
    }
    if !lifted {
        lift_refusal(&raw).await;
    }
    raw.close().await;
    retry_shown(&library, &ids).await;
    let flat_now = light_flat(&library).await;
    if !implied(target, &flat_now) {
        return Err(format!("closed: {target:?} is the target, the flat reads {flat_now:?}"));
    }
    // Only the target's refusal can ever be retried.
    for import in &ids[..1] {
        let shown = library.import_operation(*import).await.unwrap();
        if shown.items.iter().flat_map(|item| &item.answer_refusals).any(offers_retry) {
            return Err("the older answer offers a Retry".to_owned());
        }
    }
    Ok(())
}
