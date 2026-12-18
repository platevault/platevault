//! Review answers after Start (LIB-FR-24, LIB-FR-25). An answer is a record
//! the user appended; nothing here changes or removes one. What each answer
//! still needs is [`derive`]d from the answers and durable facts alone, and
//! the run, a pause, open-time recovery and Retry all settle answers through
//! [`Library::settle_answers`], so a stop or a failed write at any step
//! leaves an answer to the next of them.
//!
//! Precedence is the answer's seq alone: where several answers reach one
//! session's kind, the latest decides, and an earlier answer waits while a
//! later one of a started import still has frames to index, so a pause or the
//! order of runs never decides it. A write the catalog refuses for what it is
//! is a settled outcome, recorded once; Retry of that answer alone tries it
//! again. Only a transient fault leaves an answer due.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use super::ImportCheck;
use crate::calibration::Rules;
use crate::library::{InventoryProbe, Library};
use crate::{
    ImportAnswer, ImportAnswerOutcome, ImportAnswerRecord, ImportCalibrationChoice,
    ImportItemPhase, ImportOperation, ImportRecord, ImportState, InputKind, InputRef, LibraryError,
    PinState, Revision, SessionCalibration,
};

/// The durable facts an import's answers are read against.
#[derive(Clone, Debug, Default)]
pub struct AnswerFacts {
    pub import_id: Uuid,
    /// The import has run (running or interrupted): its answers are in force
    /// and its frames still to index can reach a session.
    pub started: bool,
    /// Each indexed item of the import, by seq, and its asset.
    pub assets: BTreeMap<u32, Uuid>,
    /// Items not indexed yet that a run can still index.
    pub waiting: BTreeSet<u32>,
    /// What became of each (answer seq, session), as recorded.
    pub outcomes: BTreeMap<(u64, Uuid), BTreeMap<ImportAnswerOutcome, Option<String>>>,
    /// The library sessions holding each set of assets.
    pub holding: BTreeMap<BTreeSet<Uuid>, Vec<Uuid>>,
    /// The calibration input holding each set of assets.
    pub inputs: BTreeMap<BTreeSet<Uuid>, Option<(InputRef, InputKind)>>,
    /// Each session's calibration.
    pub calibration: BTreeMap<Uuid, SessionCalibration>,
    /// The answer a Retry of it reads again, its refusal set aside.
    pub retrying: Option<u64>,
    /// The latest answer, of any import, applied on each session's kind.
    pub prior: BTreeMap<(Uuid, &'static str), u64>,
}

/// The write an answer still needs on a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerAction {
    Confirm { kind: InputKind },
    Decline { kind: InputKind },
    Repin { kind: InputKind, input: InputRef },
}

/// Where an answer stands on one session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerState {
    /// Applied, and recorded so.
    Applied,
    /// The session already reads as the answer says; the record is missing.
    InPlace,
    /// The answer still has to be written.
    Due(AnswerAction),
    /// Not yet: its frames are still to be indexed, or matching has still to
    /// run for the session.
    Waiting,
    /// Not yet: a later answer of a started import may still reach the
    /// session and decide it.
    Deferred,
    /// The session changed since review, or a later answer decides it: the
    /// answer leaves it as it is.
    Superseded,
    /// The catalog refused the write, as recorded; Retry of the answer tries
    /// it again.
    Refused,
}

/// One answer on one session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionAnswer {
    pub session_id: Uuid,
    pub kind: InputKind,
    pub generation: Revision,
    pub state: AnswerState,
    /// The state is a recorded outcome.
    pub recorded: bool,
}

/// Where one answer stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnswerStatus {
    pub import_id: Uuid,
    pub seq: u64,
    /// The kind a calibration answer is about.
    pub kind: Option<InputKind>,
    /// The library session a repin answer is about.
    pub repin_session: Option<Uuid>,
    /// Some frame it is about is still to be indexed.
    pub waiting: bool,
    /// The answer's import has run.
    pub started: bool,
    pub sessions: Vec<SessionAnswer>,
}

impl AnswerStatus {
    /// The answer has a write left that holds its import: now, or once its
    /// frames are indexed. A deferred or refused answer holds none.
    #[must_use]
    pub fn outstanding(&self) -> bool {
        self.waiting
            || self
                .sessions
                .iter()
                .any(|session| matches!(session.state, AnswerState::Due(_) | AnswerState::Waiting))
    }
}

/// The latest answer to each question about each item, with the items it is
/// latest for; an answer taken back is left out.
fn effective(answers: &[ImportAnswerRecord]) -> Vec<(&ImportAnswerRecord, Vec<u32>)> {
    let mut latest: BTreeMap<(u32, usize), usize> = BTreeMap::new();
    let mut questions: Vec<&ImportAnswer> = Vec::new();
    for (at, record) in answers.iter().enumerate() {
        let question = questions
            .iter()
            .position(|known| known.same_question(&record.answer))
            .unwrap_or_else(|| {
                questions.push(&record.answer);
                questions.len() - 1
            });
        for item in &record.items {
            latest.insert((*item, question), at);
        }
    }
    let mut by_answer: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for ((item, _), at) in latest {
        by_answer.entry(at).or_default().push(item);
    }
    by_answer
        .into_iter()
        .map(|(at, items)| (&answers[at], items))
        .filter(|(record, _)| match &record.answer {
            ImportAnswer::Calibration { given, .. } => given.is_some(),
            ImportAnswer::Repin { given, .. } => given.is_some(),
        })
        .collect()
}

fn held(items: &[u32], facts: &AnswerFacts) -> BTreeSet<Uuid> {
    items.iter().filter_map(|seq| facts.assets.get(seq).copied()).collect()
}

fn input_of(assets: &BTreeSet<Uuid>, facts: &AnswerFacts) -> Option<(InputRef, InputKind)> {
    if assets.is_empty() {
        return None;
    }
    facts.inputs.get(assets).copied().flatten()
}

/// What each answer of one import still needs, from its answers and the
/// durable facts alone. Pure: the same answers and facts give the same
/// statuses.
#[must_use]
pub fn derive(answers: &[ImportAnswerRecord], facts: &AnswerFacts) -> Vec<AnswerStatus> {
    derive_all(&[(answers, facts)])
}

/// [`derive`] over several imports at once, so answers of different imports
/// reaching one session rank by seq among themselves.
#[must_use]
pub fn derive_all(imports: &[(&[ImportAnswerRecord], &AnswerFacts)]) -> Vec<AnswerStatus> {
    let mut statuses: Vec<AnswerStatus> =
        imports.iter().flat_map(|(answers, facts)| derive_one(answers, facts)).collect();
    statuses.sort_by_key(|status| status.seq);
    let mut prior: BTreeMap<(Uuid, &'static str), u64> = BTreeMap::new();
    for (_, facts) in imports {
        for (key, seq) in &facts.prior {
            let at = prior.entry(*key).or_default();
            *at = (*at).max(*seq);
        }
    }
    later_answers_decide(&mut statuses, prior);
    later_answers_wait(&mut statuses);
    statuses
}

/// The recorded outcome of `seq` on `session`: applied before superseded
/// before refused; a refusal under Retry is set aside.
fn recorded(facts: &AnswerFacts, seq: u64, session_id: Uuid) -> Option<AnswerState> {
    let outcomes = facts.outcomes.get(&(seq, session_id))?;
    if outcomes.contains_key(&ImportAnswerOutcome::Applied) {
        Some(AnswerState::Applied)
    } else if outcomes.contains_key(&ImportAnswerOutcome::Superseded) {
        Some(AnswerState::Superseded)
    } else if outcomes.contains_key(&ImportAnswerOutcome::Refused) && facts.retrying != Some(seq) {
        Some(AnswerState::Refused)
    } else {
        None
    }
}

fn derive_one(answers: &[ImportAnswerRecord], facts: &AnswerFacts) -> Vec<AnswerStatus> {
    let mut statuses = Vec::new();
    for (record, items) in effective(answers) {
        let mut waiting = items.iter().any(|seq| facts.waiting.contains(seq));
        let lights = held(&items, facts);
        let mut sessions = Vec::new();
        let mut on = |session_id: Uuid,
                      kind: InputKind,
                      waiting: bool,
                      state: &dyn Fn(&SessionCalibration) -> AnswerState| {
            let Some(calibration) = facts.calibration.get(&session_id) else {
                // A session the catalog no longer has: nothing to apply.
                return;
            };
            let (state, recorded) = match recorded(facts, record.seq, session_id) {
                Some(state) => (state, true),
                None => match state(calibration) {
                    // Applied only once every frame is in and matching ran:
                    // as the run with no stop applies it.
                    AnswerState::Due(_) | AnswerState::Superseded
                        if waiting || calibration.matching_pending =>
                    {
                        (AnswerState::Waiting, false)
                    }
                    state => (state, false),
                },
            };
            sessions.push(SessionAnswer {
                session_id,
                kind,
                generation: calibration.generation,
                state,
                recorded,
            });
        };
        let (mut kind_of, mut repin_session) = (None, None);
        match &record.answer {
            ImportAnswer::Calibration { kind, given: Some(given) } => {
                let kind = *kind;
                kind_of = Some(kind);
                let reviewed = match &given.reviewed {
                    Some(input) => input.input_id.or_else(|| {
                        waiting |= input.items.iter().any(|seq| facts.waiting.contains(seq));
                        input_of(&held(&input.items, facts), facts).map(|(found, _)| found.id())
                    }),
                    None => None,
                };
                let holding = if lights.is_empty() { None } else { facts.holding.get(&lights) };
                for session_id in holding.into_iter().flatten() {
                    on(*session_id, kind, waiting, &|calibration: &SessionCalibration| {
                        accept_or_no(given.choice, reviewed, calibration.kind(kind), kind)
                    });
                }
            }
            ImportAnswer::Repin { session_id, given: Some(given) } => {
                repin_session = Some(*session_id);
                if let Some((input, kind)) = input_of(&lights, facts) {
                    kind_of = Some(kind);
                    on(*session_id, kind, waiting, &|calibration: &SessionCalibration| {
                        match calibration.kind(kind) {
                            PinState::Pinned { target, .. } if target.input == input => {
                                AnswerState::InPlace
                            }
                            pin if *pin == given.reviewed => {
                                AnswerState::Due(AnswerAction::Repin { kind, input })
                            }
                            _ => AnswerState::Superseded,
                        }
                    });
                }
            }
            ImportAnswer::Calibration { given: None, .. }
            | ImportAnswer::Repin { given: None, .. } => {}
        }
        statuses.push(AnswerStatus {
            import_id: facts.import_id,
            seq: record.seq,
            kind: kind_of,
            repin_session,
            waiting,
            started: facts.started,
            sessions,
        });
    }
    statuses
}

/// What an Accept or a No needs on a session whose kind reads `pin`.
fn accept_or_no(
    choice: ImportCalibrationChoice,
    reviewed: Option<Uuid>,
    pin: &PinState,
    kind: InputKind,
) -> AnswerState {
    match (choice, pin) {
        (ImportCalibrationChoice::Accept, PinState::Pinned { target, .. })
            if reviewed == Some(target.input.id()) =>
        {
            AnswerState::InPlace
        }
        (ImportCalibrationChoice::Accept, PinState::Suggested { target, .. })
            if reviewed == Some(target.input.id()) =>
        {
            AnswerState::Due(AnswerAction::Confirm { kind })
        }
        (ImportCalibrationChoice::No, PinState::Declined { .. })
        | (ImportCalibrationChoice::Later, _) => AnswerState::InPlace,
        (ImportCalibrationChoice::No, PinState::Unresolved | PinState::Suggested { .. }) => {
            AnswerState::Due(AnswerAction::Decline { kind })
        }
        _ => AnswerState::Superseded,
    }
}

/// Where several answers reach one session's kind (review split the lights
/// otherwise than the library groups them, or two imports bring them), the
/// latest answer decides it, whether still to settle or applied already: an
/// earlier one not yet settled is superseded.
fn later_answers_decide(
    statuses: &mut [AnswerStatus],
    mut latest: BTreeMap<(Uuid, &'static str), u64>,
) {
    for status in statuses.iter() {
        for session in &status.sessions {
            let at = latest.entry((session.session_id, session.kind.as_str())).or_default();
            *at = (*at).max(status.seq);
        }
    }
    for status in statuses.iter_mut() {
        for session in &mut status.sessions {
            let later = latest[&(session.session_id, session.kind.as_str())] > status.seq;
            if later
                && !session.recorded
                && matches!(
                    session.state,
                    AnswerState::Due(_) | AnswerState::Waiting | AnswerState::InPlace
                )
            {
                session.state = AnswerState::Superseded;
            }
        }
    }
}

/// An answer due on a session waits while a later answer of a started
/// import, of the same kind (or a repin of that session), still has frames
/// to index: those frames may join the session, and then that answer
/// decides it. So the answer that decides never depends on which frames a
/// pause had indexed.
///
/// shortcut: an answer of an import still in preview defers nothing; it
/// comes into force at Start. Deferring on previews would hold answers for
/// every preview left open, and previews are never discarded.
fn later_answers_wait(statuses: &mut [AnswerStatus]) {
    let pending: Vec<(u64, Option<InputKind>, Option<Uuid>)> = statuses
        .iter()
        .filter(|status| status.started && status.waiting)
        .map(|status| (status.seq, status.kind, status.repin_session))
        .collect();
    for status in statuses.iter_mut() {
        for session in &mut status.sessions {
            let later = pending.iter().any(|(seq, kind, repin)| {
                *seq > status.seq
                    && (*kind == Some(session.kind) || *repin == Some(session.session_id))
            });
            if later && matches!(session.state, AnswerState::Due(_) | AnswerState::InPlace) {
                session.state = AnswerState::Deferred;
            }
        }
    }
}

/// An item a run can still index: approved, not yet indexed, and not ended
/// short of the library.
fn still_to_index(record: &crate::ImportItemRecord) -> bool {
    let item = &record.item;
    !item.indexed
        && !item.excluded
        && item.block.is_none()
        && matches!(
            item.phase,
            ImportItemPhase::Pending
                | ImportItemPhase::Landed
                | ImportItemPhase::Copied
                | ImportItemPhase::Moved
                | ImportItemPhase::SourceKept
        )
}

/// What settling `session` of an answer writes: the answer (when due),
/// then its outcome.
fn settles(session: &SessionAnswer) -> bool {
    match session.state {
        AnswerState::Due(_) | AnswerState::InPlace => true,
        AnswerState::Superseded => !session.recorded,
        _ => false,
    }
}

/// The first (answer, session) pair with a write or a record left, of the
/// answers `scope` keeps.
fn next_to_settle(
    statuses: &[AnswerStatus],
    scope: impl Fn(&AnswerStatus, &SessionAnswer) -> bool,
) -> Option<(u64, SessionAnswer)> {
    statuses.iter().find_map(|status| {
        status
            .sessions
            .iter()
            .find(|session| settles(session) && scope(status, session))
            .map(|session| (status.seq, *session))
    })
}

/// A refusal the catalog or the calibration rules give the write for what
/// it is, which no Retry of the import outlasts. The rest are transient
/// faults: I/O or a failing store, a source or provider away, a stop.
fn refused(error: &LibraryError) -> bool {
    match error {
        LibraryError::PersistenceFailure(message) => constraint(message),
        LibraryError::SourceUnavailable(_)
        | LibraryError::ProviderUnavailable(_)
        | LibraryError::Canceled
        | LibraryError::Conflict { .. } => false,
        _ => true,
    }
}

/// SQLite's constraint family (`SQLITE_CONSTRAINT`, 19, and its extended
/// codes, a trigger's `RAISE` among them), as sqlx reports it: `(code: N)`.
fn constraint(message: &str) -> bool {
    message
        .split("(code: ")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .and_then(|code| code.trim().parse::<u32>().ok())
        .is_some_and(|code| code & 0xff == 19)
}

impl Library {
    /// The durable facts the answers of `record` are read against.
    async fn answer_facts(
        &self,
        record: &ImportRecord,
        retrying: Option<u64>,
    ) -> Result<AnswerFacts, LibraryError> {
        let open = matches!(
            record.state,
            ImportState::Previewed | ImportState::Running | ImportState::Interrupted
        );
        let mut facts = AnswerFacts {
            import_id: record.id,
            started: matches!(record.state, ImportState::Running | ImportState::Interrupted),
            assets: record
                .items
                .iter()
                .filter(|item| item.item.indexed)
                .filter_map(|item| Some((item.item.seq, item.indexed_asset?)))
                .collect(),
            waiting: record
                .items
                .iter()
                .filter(|item| open && still_to_index(item))
                .map(|item| item.item.seq)
                .collect(),
            outcomes: self.catalog().answer_outcomes(record.id).await?,
            retrying,
            ..AnswerFacts::default()
        };
        let mut sets: Vec<(BTreeSet<Uuid>, bool)> = Vec::new();
        let mut sessions: BTreeSet<Uuid> = BTreeSet::new();
        for (answer, items) in effective(&record.answers) {
            let lights = held(&items, &facts);
            match &answer.answer {
                ImportAnswer::Calibration { given: Some(given), .. } => {
                    sets.push((lights, true));
                    if let Some(input) =
                        given.reviewed.as_ref().filter(|input| input.input_id.is_none())
                    {
                        sets.push((held(&input.items, &facts), false));
                    }
                }
                ImportAnswer::Repin { session_id, given: Some(_) } => {
                    sets.push((lights, false));
                    sessions.insert(*session_id);
                }
                ImportAnswer::Calibration { given: None, .. }
                | ImportAnswer::Repin { given: None, .. } => {}
            }
        }
        for (assets, lights) in sets {
            if assets.is_empty() {
                continue;
            }
            if lights {
                if let std::collections::btree_map::Entry::Vacant(slot) =
                    facts.holding.entry(assets)
                {
                    let found = self.catalog().sessions_holding(slot.key()).await?;
                    let ids: Vec<Uuid> = found.iter().map(|session| session.session_id).collect();
                    sessions.extend(&ids);
                    slot.insert(ids);
                }
            } else if let std::collections::btree_map::Entry::Vacant(slot) =
                facts.inputs.entry(assets)
            {
                let found = self.catalog().input_holding(&Rules, slot.key()).await?;
                slot.insert(found);
            }
        }
        for session_id in sessions {
            match self.catalog().session_calibration(session_id, InventoryProbe::default()).await {
                Ok(status) => {
                    facts.calibration.insert(session_id, status.calibration);
                }
                // A session the library no longer has takes no answer.
                Err(LibraryError::NotFound(_)) => continue,
                Err(error) => return Err(error),
            }
            // shortcut: a repin answer applied elsewhere is not ranked here;
            // its kind is only known from the set it formed.
            for applied in self.catalog().answers_applied_on(session_id).await? {
                if let ImportAnswer::Calibration { kind, .. } = applied.answer {
                    let at = facts.prior.entry((session_id, kind.as_str())).or_default();
                    *at = (*at).max(applied.seq);
                }
            }
        }
        Ok(facts)
    }

    /// Where every answer that can still need a write stands, with import
    /// `id`'s, as [`derive_all`] reads them from the answers and the
    /// catalog; `retrying` sets that answer's refusal aside.
    async fn all_answer_statuses(
        &self,
        id: Option<Uuid>,
        retrying: Option<u64>,
    ) -> Result<Vec<AnswerStatus>, LibraryError> {
        let mut ids: BTreeSet<Uuid> =
            self.catalog().imports_with_open_answers().await?.into_iter().collect();
        ids.extend(id);
        let mut loaded = Vec::with_capacity(ids.len());
        for import in ids {
            let record = self.catalog().import_record(import).await?;
            let facts = self.answer_facts(&record, retrying).await?;
            loaded.push((record, facts));
        }
        let imports: Vec<(&[ImportAnswerRecord], &AnswerFacts)> =
            loaded.iter().map(|(record, facts)| (record.answers.as_slice(), facts)).collect();
        Ok(derive_all(&imports))
    }

    /// Where each review answer of import `id` stands, as [`derive`] reads
    /// it from the recorded answers and the catalog, ranked against the
    /// answers of other imports reaching the same sessions.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `PersistenceFailure` for an
    /// unreadable catalog.
    pub async fn import_answer_statuses(
        &self,
        id: Uuid,
    ) -> Result<Vec<AnswerStatus>, LibraryError> {
        let statuses = self.all_answer_statuses(Some(id), None).await?;
        Ok(statuses.into_iter().filter(|status| status.import_id == id).collect())
    }

    /// Settle every answer that can be settled now, import `id`'s and those
    /// of other imports left deferred, one write at a time, each read again
    /// from [`derive_all`] before it is written, and record each outcome. A
    /// refusal is an outcome; a transient fault leaves its answer due for
    /// the next pause, run or Retry. Returns whether an answer of `id` still
    /// holds its import.
    pub(super) async fn settle_answers(&self, id: Option<Uuid>, check: ImportCheck) -> bool {
        let own = |statuses: &[AnswerStatus]| {
            statuses
                .iter()
                .filter(|status| Some(status.import_id) == id)
                .any(AnswerStatus::outstanding)
        };
        // shortcut: one pass per (answer, session) pair, up to 64 a run; an
        // import with more leaves the rest to the next run or Retry.
        for _ in 0..64 {
            let statuses = match self.all_answer_statuses(id, None).await {
                Ok(statuses) => statuses,
                Err(error) => {
                    tracing::warn!(%error, "import answers not read");
                    return true;
                }
            };
            let Some((seq, session)) = next_to_settle(&statuses, |_, _| true) else {
                return own(&statuses);
            };
            match self.settle_one(seq, session, check).await {
                // Settled; or the session moved since this pass read it, so
                // the next pass reads it again.
                Ok(()) | Err(LibraryError::Conflict { .. }) => {}
                Err(error) => {
                    tracing::warn!(%error, session = %session.session_id, "import answer not applied");
                    return own(&statuses);
                }
            }
        }
        true
    }

    /// Retry answer `seq` of import `id` alone, its recorded refusal set
    /// aside: each session it still needs is written once more, and a
    /// refusal again stays recorded. Returns the import as it now reads.
    ///
    /// # Errors
    /// `NotFound` for an unknown import or an answer it has not; a transient
    /// fault writing the answer; `PersistenceFailure` for an unreadable
    /// catalog.
    pub async fn retry_import_answer(
        &self,
        id: Uuid,
        seq: u64,
    ) -> Result<ImportOperation, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        if !record.answers.iter().any(|answer| answer.seq == seq) {
            return Err(LibraryError::NotFound(format!("answer {seq} of import {id}")));
        }
        let mut tried: BTreeSet<Uuid> = BTreeSet::new();
        loop {
            let statuses = self.all_answer_statuses(Some(id), Some(seq)).await?;
            let next = next_to_settle(&statuses, |status, session| {
                status.import_id == id && status.seq == seq && !tried.contains(&session.session_id)
            });
            let Some((seq, session)) = next else { break };
            tried.insert(session.session_id);
            match self.settle_one(seq, session, ImportCheck::default()).await {
                Ok(()) | Err(LibraryError::Conflict { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        self.import_operation(id).await
    }

    /// Write `session`'s answer `seq` if it is due, then record its outcome:
    /// applied, superseded, or refused with the catalog's reason.
    async fn settle_one(
        &self,
        seq: u64,
        session: SessionAnswer,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        let (outcome, detail) = match session.state {
            AnswerState::Due(action) => match self.write_answer(session, action, check).await {
                Ok(()) => {
                    check.stepped("answer");
                    (ImportAnswerOutcome::Applied, None)
                }
                Err(error) if refused(&error) => {
                    tracing::warn!(%error, session = %session.session_id, "import answer refused");
                    let detail =
                        serde_json::json!({ "code": error.code(), "reason": error.to_string() });
                    (ImportAnswerOutcome::Refused, Some(detail.to_string()))
                }
                Err(error) => return Err(error),
            },
            AnswerState::Superseded => (ImportAnswerOutcome::Superseded, None),
            _ => (ImportAnswerOutcome::Applied, None),
        };
        check.writing("applied")?;
        self.catalog()
            .record_answer_outcome(seq, session.session_id, outcome, detail.as_deref())
            .await?;
        check.stepped("applied");
        Ok(())
    }

    async fn write_answer(
        &self,
        session: SessionAnswer,
        action: AnswerAction,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        check.writing("answer")?;
        let SessionAnswer { session_id, generation, .. } = session;
        match action {
            AnswerAction::Confirm { kind } => self
                .catalog()
                .confirm_calibration(session_id, kind, generation, InventoryProbe::default())
                .await
                .map(drop),
            AnswerAction::Decline { kind } => self
                .catalog()
                .decline_calibration(&[(session_id, generation)], kind)
                .await
                .map(drop),
            AnswerAction::Repin { kind, input } => {
                self.reassign_calibration(session_id, kind, input, generation, None).await.map(drop)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ImportKindChoice;

    fn answer(seq: u64, items: Vec<u32>, choice: ImportCalibrationChoice) -> ImportAnswerRecord {
        ImportAnswerRecord {
            seq,
            items,
            answer: ImportAnswer::Calibration {
                kind: InputKind::Flat,
                given: Some(ImportKindChoice { kind: InputKind::Flat, choice, reviewed: None }),
            },
        }
    }

    fn no(seq: u64, items: Vec<u32>) -> ImportAnswerRecord {
        answer(seq, items, ImportCalibrationChoice::No)
    }

    /// Lights 1 and 2 indexed as assets `a` and `b`, both in session `s`.
    fn one_session(matching_pending: bool) -> (AnswerFacts, Uuid) {
        let (a, b, s) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(9));
        let mut calibration = SessionCalibration::unresolved(s);
        calibration.matching_pending = matching_pending;
        let facts = AnswerFacts {
            started: true,
            assets: BTreeMap::from([(1, a), (2, b)]),
            holding: BTreeMap::from([
                (BTreeSet::from([a, b]), vec![s]),
                (BTreeSet::from([a]), vec![s]),
                (BTreeSet::from([b]), vec![s]),
            ]),
            calibration: BTreeMap::from([(s, calibration)]),
            ..AnswerFacts::default()
        };
        (facts, s)
    }

    #[test]
    fn an_answer_waits_while_matching_has_still_to_run() {
        let (facts, _) = one_session(true);
        let statuses = derive(&[no(1, vec![1, 2])], &facts);
        assert_eq!(statuses[0].sessions[0].state, AnswerState::Waiting);
        assert!(statuses[0].outstanding(), "the import does not settle on it");
        let (facts, _) = one_session(false);
        let statuses = derive(&[no(1, vec![1, 2])], &facts);
        assert_eq!(
            statuses[0].sessions[0].state,
            AnswerState::Due(AnswerAction::Decline { kind: InputKind::Flat })
        );
    }

    #[test]
    fn the_latest_answer_reaching_a_session_decides_it() {
        // Review split the lights in two and answered each; the library
        // groups both into one session.
        let (facts, s) = one_session(false);
        let statuses = derive(&[no(1, vec![1, 2]), no(2, vec![2])], &facts);
        let states: Vec<_> = statuses
            .iter()
            .map(|status| (status.seq, status.sessions[0].session_id, status.sessions[0].state))
            .collect();
        assert_eq!(
            states,
            [
                (1, s, AnswerState::Superseded),
                (2, s, AnswerState::Due(AnswerAction::Decline { kind: InputKind::Flat })),
            ]
        );
    }

    /// #2407 r11 finding 1: a No whose frames are in waits while a later
    /// Later still has frames to index, so a pause never lets it decide.
    #[test]
    fn an_answer_waits_for_a_later_answer_still_to_index() {
        let (mut facts, s) = one_session(false);
        facts.assets.remove(&2);
        facts.waiting.insert(2);
        let answers = [no(1, vec![1]), answer(2, vec![2], ImportCalibrationChoice::Later)];
        let statuses = derive(&answers, &facts);
        assert_eq!(statuses[0].sessions[0].state, AnswerState::Deferred);
        assert!(!statuses[0].outstanding(), "a deferred answer does not hold the import");
        assert!(statuses[1].outstanding(), "the later answer is still to index");
        // Once its frame is in, the later answer decides the session.
        let (facts, _) = one_session(false);
        let statuses = derive(&answers, &facts);
        assert_eq!(statuses[0].sessions[0].state, AnswerState::Superseded);
        assert_eq!(
            statuses[1].sessions[0],
            SessionAnswer {
                session_id: s,
                kind: InputKind::Flat,
                generation: 0,
                state: AnswerState::InPlace,
                recorded: false,
            }
        );
    }

    #[test]
    fn an_applied_answer_is_applied_once() {
        let (mut facts, s) = one_session(false);
        facts.outcomes.insert((1, s), BTreeMap::from([(ImportAnswerOutcome::Applied, None)]));
        let statuses = derive(&[no(1, vec![1, 2])], &facts);
        assert_eq!(statuses[0].sessions[0].state, AnswerState::Applied);
        assert!(!statuses[0].outstanding());
    }

    #[test]
    fn a_refused_answer_is_settled_until_it_is_retried() {
        let (mut facts, s) = one_session(false);
        facts.outcomes.insert(
            (1, s),
            BTreeMap::from([(ImportAnswerOutcome::Refused, Some("refused".to_owned()))]),
        );
        let statuses = derive(&[no(1, vec![1, 2])], &facts);
        assert_eq!(statuses[0].sessions[0].state, AnswerState::Refused);
        assert!(!statuses[0].outstanding(), "a refusal does not hold the import");
        facts.retrying = Some(1);
        let statuses = derive(&[no(1, vec![1, 2])], &facts);
        assert_eq!(
            statuses[0].sessions[0].state,
            AnswerState::Due(AnswerAction::Decline { kind: InputKind::Flat })
        );
    }

    #[test]
    fn a_constraint_refusal_is_told_from_a_fault() {
        let refusal = LibraryError::PersistenceFailure(
            "error returned from database: (code: 1811) refused".into(),
        );
        let busy = LibraryError::PersistenceFailure(
            "error returned from database: (code: 5) database is locked".into(),
        );
        assert!(refused(&refusal));
        assert!(!refused(&busy));
        assert!(!refused(&LibraryError::PersistenceFailure("the answer write failed".into())));
        assert!(refused(&LibraryError::InvalidInput("no suggestion to confirm".into())));
        assert!(!refused(&LibraryError::SourceUnavailable("gone".into())));
    }
}
