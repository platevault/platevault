/// Whether some item of `view` holds the decision of `kind`.
fn kind_held(view: &ImportOperation, kind: Kind) -> bool {
    view.items.iter().any(|item| match kind {
        Kind::FrameType => item.user_type.is_some(),
        Kind::LeaveOut => item.excluded,
        Kind::Merge => item.framing_label.is_some(),
        Kind::Camera => item.camera_choice.is_some(),
        Kind::Target => item.target_choice.is_some(),
        Kind::Calibration => !item.calibration_choice.is_empty(),
        Kind::Repin => !item.repin_opt_ins.is_empty(),
    })
}

/// Set up the frames `kind` needs beside the spread night: two cameras of
/// the lights' model and a dark (Camera), or a library session with flats
/// declined and an incoming flat offered to it (Repin). The library session
/// Repin ticks, if any.
async fn kind_fixture(fixture: &Fixture, kind: Kind) -> (Option<Uuid>, Option<(Camera, Camera)>) {
    let card = &fixture.card;
    match kind {
        Kind::Camera => {
            let cameras = two_cameras(&fixture.library).await;
            dark(&card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
            spread_night(card, 14);
            (None, Some(cameras))
        }
        Kind::Repin => {
            light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
            let first = fixture.preview().await;
            fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
            let (session_id, calibration) = session_flat(fixture).await;
            let declined = [(session_id, calibration.generation)];
            fixture
                .library
                .catalog()
                .decline_calibration(&declined, InputKind::Flat)
                .await
                .unwrap();
            flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
            spread_night(card, 14);
            (Some(session_id), None)
        }
        _ => {
            spread_night(card, 14);
            (None, None)
        }
    }
}

/// Make the decision of `kind` at `view`'s revision.
async fn kind_edit(
    library: &Library,
    view: &ImportOperation,
    card: &Path,
    kind: Kind,
    receiver: Option<Uuid>,
    cameras: Option<&(Camera, Camera)>,
) -> Result<ImportOperation, LibraryError> {
    let (id, revision) = (view.id, view.revision);
    let light0 = seq_of(view, card, 0);
    match kind {
        Kind::FrameType => {
            library.set_import_type(id, revision, light0, Some(NamingFrameType::Light)).await
        }
        Kind::LeaveOut => library.set_import_excluded(id, revision, light0, true).await,
        Kind::Merge => {
            let light2 = seq_of(view, card, 2);
            library.merge_import_sessions(id, revision, &[light0, light2]).await
        }
        Kind::Camera => {
            let asked: Vec<u32> = view
                .items
                .iter()
                .filter(|item| item.camera.is_some())
                .map(|item| item.seq)
                .collect();
            library.choose_import_camera(id, revision, &asked, cameras.unwrap().0.id).await
        }
        Kind::Target => library.choose_import_target(id, revision, light0, None).await,
        Kind::Calibration => {
            let no = Some(ImportCalibrationChoice::No);
            library.choose_import_calibration(id, revision, light0, InputKind::Flat, no, None).await
        }
        Kind::Repin => {
            let set = &view.receiving[0];
            library.choose_import_repin(id, revision, set.items[0], receiver.unwrap(), true).await
        }
    }
}

/// The light count of the session holding `seq`.
fn size_of(view: &ImportOperation, seq: u32) -> Option<usize> {
    view.sessions.iter().find(|session| session.items.contains(&seq)).map(|s| s.items.len())
}

/// The lights of each catalog session with flats declined.
async fn declined_flats(fixture: &Fixture) -> Vec<usize> {
    let shape = catalog_flats(fixture).await;
    shape.into_iter().filter(|(_, declined)| *declined).map(|(lights, _)| lights).collect()
}

/// An edit at `preview`'s revision, made while the view had moved: refused
/// with `Conflict`, recording nothing; the read after it shows another
/// session for light 0 at a new revision.
async fn refused_then_read(
    library: &Library,
    preview: &ImportOperation,
    edited: Result<ImportOperation, LibraryError>,
    kind: Kind,
    light0: u32,
    cell: &str,
) -> ImportOperation {
    let refused = edited.map(|view| view.revision);
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{cell}: {refused:?}");
    let current = library.import_operation(preview.id).await.unwrap();
    assert!(current.revision > preview.revision, "{cell}: a new revision");
    assert!(!kind_held(&current, kind), "{cell}: nothing recorded");
    assert_ne!(size_of(&current, light0), size_of(preview, light0), "{cell}: N ≠ M");
    current
}

/// One cell of the matrix: `kind` answered at a preview shown with
/// `shown`'s margins while the Settings now give `now`'s.
async fn matrix_cell(kind: Kind, shown: usize, now: usize) {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    let (receiver, cameras) = kind_fixture(&fixture, kind).await;
    let margins = kind_margins(kind);
    let at = |index: usize| FramingMargins { split: margins[index], ..FramingMargins::default() };
    save_margins(library, at(shown)).await;
    let preview = fixture.preview().await;
    let light0 = seq_of(&preview, card, 0);
    save_margins(library, at(now)).await;
    let cell = format!("{kind:?} shown {:?} now {:?}", margins[shown], margins[now]);
    let edit = |view| kind_edit(library, view, card, kind, receiver, cameras.as_ref());

    let edited = edit(&preview).await;
    let answered = if shown == now {
        edited.unwrap_or_else(|error| panic!("{cell}: {error:?}"))
    } else {
        let current = refused_then_read(library, &preview, edited, kind, light0, &cell).await;
        edit(&current).await.unwrap_or_else(|error| panic!("{cell}: retry {error:?}"))
    };
    assert!(kind_held(&answered, kind), "{cell}: the answer is recorded");
    let reviewed = size_of(&answered, light0);
    let done = fixture.run(&answered, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled, "{cell}");
    if let Kind::Calibration = kind {
        // "No flats" reaches exactly the lights the answered view showed.
        assert_eq!(declined_flats(&fixture).await, [reviewed.unwrap()], "{cell}: as shown");
    }
}

// PR-justified: each decision kind must refuse a stale view (Conflict) and accept a current one, the contract of the review gate; nightly is too late for a stale decision applied.
/// The four cells of `kind`, one after another: the seven kind tests run
/// side by side, so at most seven matrix fixtures are open at once.
async fn matrix_kind(kind: Kind) {
    // Sampled lane: the view unchanged (taken at once) and moved (Conflict,
    // then taken at the read's revision). The other two cells are these at
    // the other margin; they run when PV_EXHAUSTIVE is set.
    let cells: &[(usize, usize)] =
        if support::exhaustive() { &[(0, 0), (0, 1), (1, 0), (1, 1)] } else { &[(0, 0), (0, 1)] };
    for &(shown, now) in cells {
        Box::pin(matrix_cell(kind, shown, now)).await;
    }
}

/// The matrix kind of each decision kind the model has: a kind added to
/// the model fails to compile here until the matrix covers it.
const fn matrix_kind_of(kind: &ImportDecisionKind) -> Kind {
    match kind {
        ImportDecisionKind::FrameType => Kind::FrameType,
        ImportDecisionKind::LeaveOut => Kind::LeaveOut,
        ImportDecisionKind::Merge => Kind::Merge,
        ImportDecisionKind::Camera => Kind::Camera,
        ImportDecisionKind::Target => Kind::Target,
        ImportDecisionKind::Calibration { .. } => Kind::Calibration,
        ImportDecisionKind::Repin { .. } => Kind::Repin,
    }
}

// ── r11 matrix: each kind before Start, during the job, after it ends ──────────
//
// Fresh is the job's current revision, stale an earlier one. Before Start a
// fresh edit is taken and a stale one conflicts. Once started, the job is
// frozen: every edit conflicts, fresh or stale, and records nothing, during
// the job and after it ends (a later change needs a new preview).
fn refused(result: Result<ImportOperation, LibraryError>, cell: &str) {
    let result = result.map(|view| view.revision);
    assert!(matches!(result, Err(LibraryError::Conflict { .. })), "{cell}: {result:?}");
}

async fn phase_cells(kind: Kind) {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let card = &fixture.card;
    let (receiver, cameras) = kind_fixture(&fixture, kind).await;
    let margins = FramingMargins { split: kind_margins(kind)[0], ..FramingMargins::default() };
    save_margins(library, margins).await;
    let edit = |view| kind_edit(library, view, card, kind, receiver, cameras.as_ref());
    let preview = fixture.preview().await;
    let answered =
        edit(&preview).await.unwrap_or_else(|error| panic!("{kind:?} before, fresh: {error:?}"));
    assert!(kind_held(&answered, kind), "{kind:?} before, fresh: recorded");
    refused(edit(&preview).await, &format!("{kind:?} before, stale"));

    let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
    let started = started.unwrap_or_else(|error| panic!("{kind:?} start: {error:?}"));
    let at = |revision| ImportOperation { revision, ..answered.clone() };
    let fresh = at(started.revision);
    refused(edit(&fresh).await, &format!("{kind:?} during, fresh"));
    refused(edit(&answered).await, &format!("{kind:?} during, stale"));
    let record = library.catalog().import_record(started.id).await.unwrap();
    assert_eq!(record.revision, started.revision, "{kind:?} during: nothing recorded");

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "{kind:?}");
    let fresh = at(done.revision);
    refused(edit(&fresh).await, &format!("{kind:?} after, fresh"));
    refused(edit(&answered).await, &format!("{kind:?} after, stale"));
    let record = library.catalog().import_record(done.id).await.unwrap();
    assert_eq!(record.revision, done.revision, "{kind:?} after: nothing recorded");
}

/// One review event of the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// "No flats" on the session holding light `i`.
    NoFlats(usize),
    /// Unclassified chosen for the session holding light `i`.
    Unclassified(usize),
    /// Light `i` replaced at its path by other bytes (another OBJECT), then
    /// Recheck.
    Replace(usize),
    /// The Settings margins: 2′/3° (`true`, four sessions) or 10′ (`false`,
    /// one).
    Margins(bool),
    /// A Target saved far from the pointing: it matches no light.
    SaveTarget,
    /// Light 3 deleted, then Recheck.
    Remove,
    /// A fifth light at light 0's framing, then Recheck.
    Add,
    /// Leave out light `i`.
    LeaveOut(usize),
    /// The Settings margins changed as `Margins`, with no read: the review
    /// still shows the last read (displayed, not persisted).
    MarginsUnread(bool),
    /// A Target saved far from the pointing, with no read: the saved-Target
    /// generation moves under the review.
    SaveTargetUnread,
    /// Light `i`'s bytes copied to a new file renamed over it (the same
    /// bytes on a new inode), then Recheck.
    Relink(usize),
}

const EDIT_STEPS: [Step; 16] = [
    Step::NoFlats(0),
    Step::NoFlats(3),
    Step::Unclassified(0),
    Step::Replace(0),
    Step::Replace(2),
    Step::Margins(true),
    Step::Margins(false),
    Step::SaveTarget,
    Step::Remove,
    Step::Add,
    Step::LeaveOut(2),
    Step::LeaveOut(3),
    Step::MarginsUnread(true),
    Step::MarginsUnread(false),
    Step::SaveTargetUnread,
    Step::Relink(2),
];

const OBJECTS: [&str; 5] = ["NGC7000", "M42", "M31", "M33", "M45"];

/// A session answer as the model records it.
#[derive(Clone, Debug, PartialEq)]
struct Answer {
    target: bool,
    /// The session's lights, each with its content revision.
    lights: Vec<(usize, u32)>,
    /// The saved-Target generation a Target choice was made at.
    generation: u32,
}

#[derive(Clone, Debug)]
struct Model {
    /// Each light's content revision; `None` while it is not in the source.
    /// Light 4 is the added one, at light 0's framing.
    revisions: [Option<u32>; 5],
    /// `None` is the 5′ default; `Some(true)` 2′/3°, `Some(false)` 10′.
    margins: Option<bool>,
    /// The margins of the import's last revision: the sessions its review
    /// showed.
    shown_margins: Option<bool>,
    /// The saved-Target generation the import's last revision showed.
    shown_generation: u32,
    /// Each light left out, with the content revision it was left out at:
    /// held out either way, never imported unasked.
    left_out: [Option<u32>; 5],
    generation: u32,
    answers: Vec<Answer>,
}

impl Model {
    const fn new() -> Self {
        Self {
            revisions: [Some(0), Some(0), Some(0), Some(0), None],
            margins: None,
            shown_margins: None,
            shown_generation: 0,
            left_out: [None; 5],
            generation: 0,
            answers: Vec::new(),
        }
    }

    /// The sessions the lights form: by framing, `spread_night` gives
    /// [0][1][2][3] at 2′/3°, [0 1 3][2] at 5′ and [0 1 2 3] at 10′. A light
    /// left out is in none.
    fn sessions(&self) -> Vec<Vec<usize>> {
        self.sessions_at(self.margins)
    }

    fn sessions_at(&self, margins: Option<bool>) -> Vec<Vec<usize>> {
        let groups: &[&[usize]] = match margins {
            Some(true) => &[&[0], &[1], &[2], &[3]],
            None => &[&[0, 1, 3], &[2]],
            Some(false) => &[&[0, 1, 2, 3]],
        };
        let framing = |light: usize| if light == 4 { 0 } else { light };
        groups
            .iter()
            .map(|group| {
                (0..5)
                    .filter(|light| {
                        self.revisions[*light].is_some()
                            && self.left_out[*light].is_none()
                            && group.contains(&framing(*light))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|session| !session.is_empty())
            .collect()
    }

    fn key(&self, session: &[usize]) -> Vec<(usize, u32)> {
        session.iter().map(|light| (*light, self.revisions[*light].unwrap())).collect()
    }

    fn session_of(&self, light: usize) -> Vec<usize> {
        self.sessions().into_iter().find(|session| session.contains(&light)).unwrap()
    }

    fn binds(&self, answer: &Answer) -> bool {
        self.sessions().iter().any(|session| self.key(session) == answer.lights)
            && (!answer.target || answer.generation == self.generation)
    }

    fn answered(&self, session: &[usize], target: bool) -> bool {
        let key = self.key(session);
        self.answers
            .iter()
            .any(|answer| answer.target == target && answer.lights == key && self.binds(answer))
    }

    /// An import revision: answers that no longer bind are taken back, and
    /// the review shows the sessions of now.
    fn revise(&mut self) {
        let answers = std::mem::take(&mut self.answers);
        self.answers = answers.into_iter().filter(|answer| self.binds(answer)).collect();
        self.shown_margins = self.margins;
        self.shown_generation = self.generation;
    }

    /// A read of the review: one that would show other subjects than the
    /// last revision records them first, as a revision.
    fn read(&mut self) {
        if self.view_moved() {
            self.revise();
        }
    }

    /// Whether a light's session is no longer the one the last revision
    /// showed: an edit against it is refused with Conflict, recording
    /// nothing, and the import is saved as it is now.
    fn view_moved(&self) -> bool {
        self.sessions_at(self.shown_margins) != self.sessions()
            || self.shown_generation != self.generation
    }

    fn answer(&mut self, light: usize, target: bool) {
        if self.view_moved() {
            self.revise();
            return;
        }
        // A light no longer in the source, or left out, is in no session:
        // nothing to answer.
        if self.revisions[light].is_none() || self.left_out[light].is_some() {
            return;
        }
        let lights = self.key(&self.session_of(light));
        self.answers.retain(|answer| !(answer.target == target && answer.lights == lights));
        self.answers.push(Answer { target, lights, generation: self.generation });
        self.revise();
    }

    fn leave_out(&mut self, light: usize) {
        if self.view_moved() {
            self.revise();
            return;
        }
        if let Some(revision) = self.revisions[light] {
            self.left_out[light] = Some(revision);
        }
        self.revise();
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::NoFlats(light) => self.answer(light, false),
            Step::Unclassified(light) => self.answer(light, true),
            // Other bytes, or the same bytes in another file: another
            // subject either way.
            Step::Replace(light) | Step::Relink(light) => {
                if let Some(revision) = &mut self.revisions[light] {
                    *revision += 1;
                }
                self.revise();
            }
            Step::Margins(narrow) => {
                self.margins = Some(narrow);
                self.read();
            }
            Step::SaveTarget => {
                self.generation += 1;
                self.read();
            }
            Step::MarginsUnread(narrow) => self.margins = Some(narrow),
            Step::SaveTargetUnread => self.generation += 1,
            Step::Remove => {
                self.revisions[3] = None;
                self.revise();
            }
            Step::Add => {
                self.revisions[4].get_or_insert(0);
                self.revise();
            }
            Step::LeaveOut(light) => self.leave_out(light),
        }
    }

    /// Start refuses while any answer the review holds no longer binds, or
    /// the review shows sessions that are no longer the lights'.
    fn start_conflicts(&self) -> bool {
        self.view_moved() || self.answers.iter().any(|answer| !self.binds(answer))
    }

    /// What the review shows: each session's lights, whether it holds "No
    /// flats", whether a Target was chosen.
    fn shown(&self) -> Vec<(Vec<usize>, bool, bool)> {
        let mut shown: Vec<_> = self
            .sessions()
            .into_iter()
            .map(|session| {
                let flats = self.answered(&session, false);
                let target = self.answered(&session, true);
                (session, flats, target)
            })
            .collect();
        shown.sort();
        shown
    }

    /// The catalog after the import: each session's size and whether its
    /// flats were declined.
    fn catalog(&self) -> Vec<(usize, bool)> {
        let mut catalog: Vec<_> = self
            .sessions()
            .into_iter()
            .map(|session| (session.len(), self.answered(&session, false)))
            .collect();
        catalog.sort_unstable();
        catalog
    }
}

fn spread_path(card: &Path, light: usize) -> PathBuf {
    card.join(format!("spread_14_{light}.fits"))
}

/// The review as the code shows it, in the model's terms.
fn code_shown(view: &ImportOperation) -> Vec<(Vec<usize>, bool, bool)> {
    let light_of = |seq: u32| {
        let item = view.items.iter().find(|item| item.seq == seq).unwrap();
        let name = item.relative_path.display();
        let index = name.trim_end_matches(".fits").rsplit('_').next().unwrap();
        index.parse::<usize>().unwrap()
    };
    let mut shown: Vec<_> = view
        .sessions
        .iter()
        .map(|session| {
            let mut lights: Vec<usize> = session.items.iter().map(|seq| light_of(*seq)).collect();
            lights.sort_unstable();
            let flats =
                kind_review(session, InputKind::Flat).choice == Some(ImportCalibrationChoice::No);
            (lights, flats, session.target_chosen)
        })
        .collect();
    shown.sort();
    shown
}

fn seq_of(view: &ImportOperation, card: &Path, light: usize) -> u32 {
    let path = native(&spread_path(card, light));
    view.items.iter().find(|item| item.source_path == path).unwrap().seq
}

async fn recheck(library: &Library, view: &ImportOperation) -> ImportOperation {
    library.recheck_import(view.id, view.revision, CHECK).await.unwrap()
}

/// Answer the session holding `light` in the code: "No flats", or
/// Unclassified with `target`. A light no longer in the source is in no
/// session, and the answer is refused; an answer against a review whose
/// sessions `moved` is refused with Conflict and records nothing.
async fn answer_step(
    library: &Library,
    view: &ImportOperation,
    card: &Path,
    light: usize,
    target: bool,
    absent: bool,
    moved: bool,
) -> ImportOperation {
    let seq = seq_of(view, card, light);
    let answered = if target {
        library.choose_import_target(view.id, view.revision, seq, None).await
    } else {
        let no = Some(ImportCalibrationChoice::No);
        library
            .choose_import_calibration(view.id, view.revision, seq, InputKind::Flat, no, None)
            .await
    };
    settled_edit(library, view, answered, light, absent, moved).await
}

/// The review after an edit: refused with Conflict exactly when the
/// review's sessions `moved`, with `InvalidInput` only for an `absent` light.
async fn settled_edit(
    library: &Library,
    view: &ImportOperation,
    edited: Result<ImportOperation, LibraryError>,
    light: usize,
    absent: bool,
    moved: bool,
) -> ImportOperation {
    match edited {
        Ok(answered) => {
            assert!(!moved, "light {light}: an edit against moved sessions was taken");
            answered
        }
        Err(LibraryError::Conflict { current, .. }) if moved => {
            let shown = library.import_operation(view.id).await.unwrap();
            assert_eq!(shown.revision, current);
            assert!(shown.revision > view.revision, "light {light}: a new revision");
            shown
        }
        Err(LibraryError::InvalidInput(_)) if absent => {
            library.import_operation(view.id).await.unwrap()
        }
        Err(error) => panic!("light {light}: {error:?}"),
    }
}

/// Apply `step` in the code, as `model` stands before it.
async fn code_step(
    library: &Library,
    view: &ImportOperation,
    card: &Path,
    model: &Model,
    step: Step,
) -> ImportOperation {
    match step {
        Step::NoFlats(light) | Step::Unclassified(light) => {
            let target = matches!(step, Step::Unclassified(_));
            // A light left out is in no session, as one no longer in the
            // source.
            let absent = model.revisions[light].is_none() || model.left_out[light].is_some();
            answer_step(library, view, card, light, target, absent, model.view_moved()).await
        }
        Step::LeaveOut(light) => {
            let seq = seq_of(view, card, light);
            let edited = library.set_import_excluded(view.id, view.revision, seq, true).await;
            settled_edit(library, view, edited, light, false, model.view_moved()).await
        }
        Step::Replace(light) => {
            let revision = model.revisions[light].map_or(0, |revision| revision + 1);
            let object = OBJECTS[usize::try_from(revision).unwrap()];
            let shot = if light == 0 { Pointed::at(0) } else { Pointed::at(2).offset(7.0) };
            shot.day(14).object(object).write(&spread_path(card, light));
            recheck(library, view).await
        }
        Step::Margins(narrow) => {
            let split = if narrow { limits(2.0, 3.0) } else { limits(10.0, 5.0) };
            save_margins(library, FramingMargins { split, ..FramingMargins::default() }).await;
            library.import_operation(view.id).await.unwrap()
        }
        Step::SaveTarget => {
            let name = format!("Far Away {}", model.generation);
            saved_target_north(library, &name, 36_000.0).await;
            library.import_operation(view.id).await.unwrap()
        }
        Step::Remove => {
            let _ = fs::remove_file(spread_path(card, 3));
            recheck(library, view).await
        }
        Step::Add => {
            Pointed::at(5).write(&spread_path(card, 4));
            recheck(library, view).await
        }
        Step::MarginsUnread(narrow) => {
            let split = if narrow { limits(2.0, 3.0) } else { limits(10.0, 5.0) };
            save_margins(library, FramingMargins { split, ..FramingMargins::default() }).await;
            view.clone()
        }
        Step::SaveTargetUnread => {
            let name = format!("Far Away {}", model.generation);
            saved_target_north(library, &name, 36_000.0).await;
            view.clone()
        }
        Step::Relink(light) => {
            relink(&spread_path(card, light));
            recheck(library, view).await
        }
    }
}

/// Start the import in the code; Start refuses exactly when the model holds
/// an answer that no longer binds, and then succeeds on the review it saved.
async fn start_step(
    library: &Library,
    view: &ImportOperation,
    model: &mut Model,
    steps: &[Step],
) -> ImportOperation {
    match library.start_import(view.id, view.revision, ImportMode::Copy).await {
        Ok(started) => {
            assert!(!model.start_conflicts(), "{steps:?}: Start took a stale review");
            started
        }
        Err(LibraryError::Conflict { current, .. }) => {
            assert!(model.start_conflicts(), "{steps:?}: Start refused a current review");
            model.revise();
            let shown = library.import_operation(view.id).await.unwrap();
            assert_eq!(shown.revision, current);
            assert_eq!(code_shown(&shown), model.shown(), "{steps:?}: after the Conflict");
            library.start_import(shown.id, shown.revision, ImportMode::Copy).await.unwrap()
        }
        Err(error) => panic!("{steps:?}: {error:?}"),
    }
}

/// Run `steps` on a 4-light import and on the model, comparing the review
/// after each step, Start, and the catalog after the run.
async fn check_sequence(steps: Vec<Step>) {
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let mut model = Model::new();
    let mut view = fixture.preview().await;
    assert_eq!(code_shown(&view), model.shown(), "{steps:?}: preview");
    for (index, step) in steps.iter().enumerate() {
        view = code_step(library, &view, &fixture.card, &model, *step).await;
        model.apply(*step);
        // An unread step leaves the review as the last read showed it.
        if !matches!(step, Step::MarginsUnread(_) | Step::SaveTargetUnread) {
            assert_eq!(code_shown(&view), model.shown(), "{steps:?}: after step {index}");
        }
    }
    let started = start_step(library, &view, &mut model, &steps).await;
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "{steps:?}");
    assert_eq!(catalog_flats(&fixture).await, model.catalog(), "{steps:?}: catalog");
}

/// Every sequence of `depth` steps.
fn sequences(depth: u32) -> Vec<Vec<Step>> {
    (0..EDIT_STEPS.len().pow(depth))
        .map(|mut index| {
            (0..depth)
                .map(|_| {
                    let step = EDIT_STEPS[index % EDIT_STEPS.len()];
                    index /= EDIT_STEPS.len();
                    step
                })
                .collect()
        })
        .collect()
}

/// Every `stride`-th sequence of depth 3 and 4, from `offset`.
fn sampled(stride: usize, offset: usize) -> Vec<Vec<Step>> {
    sequences(3).into_iter().chain(sequences(4)).skip(offset).step_by(stride).collect()
}

async fn check_all(sequences: Vec<Vec<Step>>) -> usize {
    let count = sequences.len();
    let mut running = tokio::task::JoinSet::new();
    for steps in sequences {
        if running.len() >= 8 {
            running.join_next().await.unwrap().unwrap();
        }
        running.spawn(check_sequence(steps));
    }
    while let Some(done) = running.join_next().await {
        done.unwrap();
    }
    count
}

/// A master dark no import wrote, at `found/master_dark_300s.fits` in the
/// Calibration location.
#[cfg(unix)]
fn scanned_master(fixture: &Fixture) -> PathBuf {
    let scanned = fixture.calibration.join("found/master_dark_300s.fits");
    frame(
        &scanned,
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    scanned
}

// ── r11: Start freezes the job ───────────────────────────────────────────────────────
//
// The r10 review's repros: a light indexed into the session after Start, and
// before the worker ran, is a light the review never showed. A frozen
// decision reaches only the session with exactly the reviewed members; the
// other session is left as it is and the decision is recorded unapplied.
/// The decisions execution recorded as not applied on the item at `relative`.
async fn unapplied(fixture: &Fixture, id: Uuid, relative: &str) -> Vec<ImportDecisionKind> {
    let record = fixture.library.catalog().import_record(id).await.unwrap();
    let path = rel(relative);
    let found = record.items.iter().find(|record| record.item.relative_path == path).unwrap();
    found.unapplied.clone()
}

/// Index a light of the same session next to where `relative` of `started`
/// lands, before the import's worker runs.
async fn light_joins_after_start(fixture: &Fixture, started: &ImportOperation, relative: &str) {
    let landing = fixture.destination(item(started, relative));
    light(&landing.with_file_name("late.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    index_captures(fixture).await;
    assert_eq!(light_sessions(fixture).await.len(), 1, "the premise: the late light is indexed");
}

/// A library session with flats declined, and a preview of a flat that
/// offers it, ticked: the import started and the session held by it.
async fn repin_started(fixture: &Fixture) -> (Uuid, ImportOperation, ImportOperation) {
    let library = &fixture.library;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    let done = fixture.run(&first, ImportMode::Move, &fixture.trash()).await;
    let (session_id, calibration) = session_flat(fixture).await;
    let declined = [(session_id, calibration.generation)];
    library.catalog().decline_calibration(&declined, InputKind::Flat).await.unwrap();
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let lead = second.receiving[0].items[0];
    let ticked =
        library.choose_import_repin(second.id, second.revision, lead, session_id, true).await;
    let ticked = ticked.unwrap();
    let started = library.start_import(ticked.id, ticked.revision, ImportMode::Move).await.unwrap();
    (session_id, done, started)
}

// ── r12: holds in storage ──────────────────────────────────────────────────────────
//
// The r11 review's five repros, then each write its audit lists, refused by
// the hold triggers while a job holds the session.
async fn raw_catalog(fixture: &Fixture) -> sqlx::SqliteConnection {
    use sqlx::Connection;
    let db = fixture.temp.path().join("catalog.sqlite");
    sqlx::SqliteConnection::connect(&format!("sqlite://{}", db.display())).await.unwrap()
}

async fn expected_session(fixture: &Fixture, session_id: Uuid) -> ExpectedSession {
    let sessions = light_sessions(fixture).await;
    let session = sessions.iter().find(|session| session.id == session_id).unwrap();
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

async fn matching_pending(conn: &mut sqlx::SqliteConnection, session_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT matching_pending FROM session_calibration WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_one(conn)
        .await
        .unwrap()
}

async fn target_rows(fixture: &Fixture) -> Vec<(AssociationState, Option<Uuid>)> {
    let mut rows = Vec::new();
    for session in light_sessions(fixture).await {
        for a in fixture.library.catalog().associations(session.id).await.unwrap() {
            if a.kind == AssociationKind::Target {
                rows.push((a.state, a.subject_id));
            }
        }
    }
    rows
}

// ── r13: a hold belongs to a job ───────────────────────────────────────────────────
//
// The r12 review's three repros, each red on d53290ec4.
/// A trash whose `nth` move takes `volume` offline right after it.
fn trash_dropping(fixture: &Fixture, bin: &str, volume: &Path, nth: usize) -> Arc<FakeTrash> {
    let mut trash = FakeTrash::new(&fixture.temp.path().join(bin));
    let (volume, unmounted) = (volume.to_path_buf(), volume.with_extension("unmounted"));
    let moves = std::sync::atomic::AtomicUsize::new(0);
    trash.after_move = Some(Box::new(move |_| {
        if moves.fetch_add(1, Ordering::SeqCst) + 1 == nth {
            fs::rename(&volume, &unmounted).unwrap();
        }
    }));
    Arc::new(trash)
}

/// The camera the master row `master_id` stores.
#[cfg(unix)]
async fn stored_camera(fixture: &Fixture, master_id: Uuid) -> Option<Uuid> {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let camera: Option<String> =
        sqlx::query_scalar("SELECT camera_id FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    camera.map(|camera| camera.parse().unwrap())
}

/// A second import item of the bytes `sha256` that chose `camera`: what a
/// second import of identical bytes on another camera records.
#[cfg(unix)]
async fn second_choice(fixture: &Fixture, sha256: &str, camera: Uuid) {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let added = sqlx::query(
        "INSERT INTO import_items (op_id, seq, source_path, sha256, classification, \
         user_type, destination_location_id, destination_path, phase, reason, detail, \
         storage_op_id, storage_seq) \
         SELECT op_id, seq + 1000, CAST(source_path || x'2e62' AS BLOB), sha256, \
         classification, user_type, \
         destination_location_id, destination_path, phase, reason, \
         json_set(detail, '$.camera.chosen', ?1), storage_op_id, storage_seq \
         FROM import_items WHERE sha256 = ?2",
    )
    .bind(camera.to_string())
    .bind(sha256)
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(added.rows_affected(), 1, "one import item of these bytes");
    conn.close().await.unwrap();
}

/// Write another valid master dark observation over `path`, in place.
#[cfg(unix)]
fn rewrite(path: &Path) {
    frame(
        path,
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "30"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-11-02T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
}

#[cfg(unix)]
async fn conflict_never_offered(on_master_row: bool) {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, master_id) =
        Box::pin(adopted_master_in_conflict(&fixture, on_master_row, false)).await;
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let lights = light_sessions(&fixture).await;
    assert!(!lights.is_empty());
    for light in lights {
        assert_eq!(dark_target(&fixture, light.id).await, None, "row={on_master_row} b={b:?}");
        assert_not_offered(&fixture, light.id, master_id).await;
    }
}

#[cfg(unix)]
async fn confirm_refuses_conflict(on_master_row: bool) {
    let fixture = Fixture::new().await;
    let (_a, _b, master_id) =
        Box::pin(adopted_master_in_conflict(&fixture, on_master_row, true)).await;
    let catalog = fixture.library.catalog();
    let mut refused = 0;
    for light in light_sessions(&fixture).await {
        if !stored_dark_suggestion(&fixture, light.id, master_id).await {
            continue;
        }
        let status =
            catalog.session_calibration(light.id, InventoryProbe::default()).await.unwrap();
        assert_eq!(status.calibration.dark, PinState::Unresolved, "row={on_master_row}");
        let admission = catalog.session_admission(light.id).await.unwrap();
        assert_eq!(admission.calibration.dark, PinState::Unresolved, "row={on_master_row}");
        let error = catalog
            .confirm_calibration(
                light.id,
                InputKind::Dark,
                status.calibration.generation,
                InventoryProbe::default(),
            )
            .await
            .expect_err("a conflicted master is never pinned");
        let LibraryError::MasterRefused { refusal, .. } = unscoped(&error) else {
            panic!("row={on_master_row}: {error:?}");
        };
        assert_eq!(refusal.reason, MasterRefusalReason::CameraConflict);
        assert_eq!(refusal.master, master_id);
        assert!(stored_dark_suggestion(&fixture, light.id, master_id).await, "the row is kept");
        let after = catalog.session_admission(light.id).await.unwrap();
        assert_eq!(after.calibration.dark, PinState::Unresolved, "{after:?}");
        assert_not_offered(&fixture, light.id, master_id).await;
        refused += 1;
    }
    assert_eq!(refused, 1, "row={on_master_row}: the suggestion was made before the conflict");
}

/// Whether the stored dark row of `light` is a suggestion of `master_id`.
#[cfg(unix)]
async fn stored_dark_suggestion(fixture: &Fixture, light: Uuid, master_id: Uuid) -> bool {
    use sqlx::Connection;
    let mut conn = raw_catalog(fixture).await;
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM session_calibration_kinds WHERE session_id = ?1 AND kind = 'dark' \
         AND state = 'suggested' AND instr(pin, ?2) > 0",
    )
    .bind(light.to_string())
    .bind(master_id.to_string())
    .fetch_optional(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    found.is_some()
}
