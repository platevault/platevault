//! Review answers after Start (LIB-FR-24, LIB-FR-25), by one convergence
//! rule (#2407 r13).
//!
//! - One sequence space: every import answer and every calibration decision
//!   the user makes on a session's kind takes a seq from one counter.
//! - [`target`]: the entry with the highest seq on a (session, kind), among
//!   the user's decisions and every answer of a started import that reached
//!   it, whatever became of that answer. Start time and run order never
//!   enter it.
//! - [`plan`] is pure: from the entries and the kind's state it says what
//!   the target still needs. [`Library::reconcile_kind`] carries that out at each
//!   settle point (an import settling, open-time recovery, a Retry), and
//!   each write records its answer applied in its own transaction, so it is
//!   idempotent. A user's decision records its seq in its write's
//!   transaction, and is by its seq the target until a later answer.
//! - A write the catalog refuses for what it is is recorded once, refused;
//!   the target then stays it, and only Retry of that answer writes it
//!   again. A transient fault leaves it to the next settle point.
//! - An answer of an import still in preview reached no session, so it
//!   enters no target until its import starts and indexes its frames.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use persistence_library::{CalibrationEntry, DecidedBy, Rejoin, SessionWrite};
use platevault_model::ImportDecisionKind;
use uuid::Uuid;

use super::ImportCheck;
use crate::calibration::Rules;
use crate::library::{InventoryProbe, Library};
use crate::{
    DeclineOrigin, ImportAnswer, ImportAnswerOutcome, ImportAnswerRecord, ImportCalibrationChoice,
    ImportItemPhase, ImportOperation, ImportRecord, ImportState, InputKind, InputRef, LibraryError,
    PinOrigin, PinState, Revision,
};

/// What one entry on a session's kind asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision {
    /// The user's own decision, written when it was made.
    User,
    /// Pin the input review showed (its id, once resolved; `input` as it
    /// reads now, while the catalog has it).
    Accept {
        reviewed: Option<Uuid>,
        input: Option<InputRef>,
    },
    No,
    /// No decision: leave the kind to matching.
    Later,
    /// Pin the raw set the answer's frames formed (`None` once they formed
    /// none), over the pin review showed.
    Repin {
        input: Option<InputRef>,
        reviewed: PinState,
    },
}

impl Decision {
    /// The entry, once written, decided the kind.
    const fn decides(&self) -> bool {
        !matches!(self, Self::Later)
    }
}

/// One entry on a session's kind, as [`plan`] reads it. The flags are
/// independent recorded facts; any combination can occur.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub seq: u64,
    pub decision: Decision,
    /// Its state was written to the kind (a user's decision always was).
    pub applied: bool,
    /// The catalog refused its write.
    pub refused: bool,
    /// Recorded as leaving the kind as it was.
    pub superseded: bool,
    /// Some frame it is about is still to be indexed.
    pub waiting: bool,
}

/// The entry that decides a session's kind: the latest.
#[must_use]
pub fn target(entries: &[Entry]) -> Option<&Entry> {
    entries.iter().max_by_key(|entry| entry.seq)
}

/// A write [`plan`] asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Write {
    Confirm,
    Decline,
    /// Take an earlier decision back and match the session again; `applies`
    /// when that is all the target asks for (a Later).
    Reset {
        applies: bool,
    },
    Repin(InputRef),
}

/// What a session's kind still needs for its target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Step {
    /// The kind reads as its target says, or the target is settled.
    Settled,
    /// Its frames are still to be indexed, or matching has still to run.
    Wait,
    /// Record the target's outcome; nothing to write.
    Record(ImportAnswerOutcome),
    Write(Write),
}

/// A kind the user (or an answer carried out for them) decided.
const fn decided(pin: &PinState) -> bool {
    matches!(
        pin,
        PinState::Declined { origin: DeclineOrigin::User }
            | PinState::Pinned { origin: PinOrigin::Confirmed | PinOrigin::Reassigned, .. }
    )
}

/// What the target of a session's kind still needs, from its entries and
/// the kind's state alone; `retrying` sets that answer's refusal aside.
#[must_use]
pub fn plan(
    entries: &[Entry],
    pin: &PinState,
    matching_pending: bool,
    retrying: Option<u64>,
) -> Step {
    let Some(target) = target(entries) else { return Step::Settled };
    let written = entries
        .iter()
        .filter(|entry| entry.applied || entry.decision == Decision::User)
        .max_by_key(|entry| entry.seq);
    if written.is_some_and(|entry| entry.seq >= target.seq) {
        return Step::Settled;
    }
    if target.superseded || (target.refused && retrying != Some(target.seq)) {
        return Step::Settled;
    }
    if target.waiting || matching_pending {
        return Step::Wait;
    }
    // The kind holds a decision an older entry wrote: the target overrides it.
    let older = decided(pin) && written.is_some_and(|entry| entry.decision.decides());
    let superseded = Step::Record(ImportAnswerOutcome::Superseded);
    let in_place = Step::Record(ImportAnswerOutcome::Applied);
    match &target.decision {
        Decision::User => Step::Settled,
        Decision::Accept { reviewed, input } => match pin {
            PinState::Pinned { target, .. } if *reviewed == Some(target.input.id()) => in_place,
            PinState::Suggested { target, .. } if *reviewed == Some(target.input.id()) => {
                Step::Write(Write::Confirm)
            }
            // Over an older decision: pin what review showed, so the older
            // one is never wiped for a pin matching may no longer offer.
            _ if older => input.map_or(Step::Write(Write::Reset { applies: false }), |input| {
                Step::Write(Write::Repin(input))
            }),
            _ => superseded,
        },
        Decision::No => match pin {
            PinState::Declined { .. } => in_place,
            PinState::Unresolved | PinState::Suggested { .. } => Step::Write(Write::Decline),
            _ if older => Step::Write(Write::Decline),
            PinState::Pinned { .. } => superseded,
        },
        Decision::Later if older => Step::Write(Write::Reset { applies: true }),
        Decision::Later => in_place,
        Decision::Repin { input: None, .. } => superseded,
        Decision::Repin { input: Some(input), reviewed } => match pin {
            PinState::Pinned { target, .. } if target.input == *input => in_place,
            pin if pin == reviewed || older => Step::Write(Write::Repin(*input)),
            _ => superseded,
        },
    }
}

/// The durable facts an import's answers are read against.
#[derive(Clone, Debug, Default)]
struct ImportFacts {
    open: bool,
    /// Each indexed item of the import, by seq, and its asset.
    assets: BTreeMap<u32, Uuid>,
    /// Items not indexed yet that a run can still index.
    waiting: BTreeSet<u32>,
    /// The library sessions holding each set of lights.
    holding: BTreeMap<BTreeSet<Uuid>, Vec<Uuid>>,
    /// The calibration input holding each set of assets.
    inputs: BTreeMap<BTreeSet<Uuid>, Option<(InputRef, InputKind)>>,
    /// Each library input an Accept reviewed, as it reads now.
    library: BTreeMap<Uuid, Option<InputRef>>,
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

fn held(items: &[u32], facts: &ImportFacts) -> BTreeSet<Uuid> {
    items.iter().filter_map(|seq| facts.assets.get(seq).copied()).collect()
}

fn input_of(assets: &BTreeSet<Uuid>, facts: &ImportFacts) -> Option<(InputRef, InputKind)> {
    if assets.is_empty() {
        return None;
    }
    facts.inputs.get(assets).copied().flatten()
}

/// What `answer` asks for, and whether some frame it is about is still to
/// be indexed.
fn decision_of(answer: &ImportAnswerRecord, facts: &ImportFacts) -> (Decision, bool) {
    let mut waiting = answer.items.iter().any(|seq| facts.waiting.contains(seq));
    let decision = match &answer.answer {
        ImportAnswer::Calibration { given: Some(given), .. } => match given.choice {
            ImportCalibrationChoice::Accept => {
                let mut input_now = None;
                let reviewed = given.reviewed.as_ref().and_then(|input| {
                    if let Some(id) = input.input_id {
                        input_now = facts.library.get(&id).copied().flatten();
                        return Some(id);
                    }
                    waiting |= input.items.iter().any(|seq| facts.waiting.contains(seq));
                    input_now = input_of(&held(&input.items, facts), facts).map(|(found, _)| found);
                    input_now.map(|found| found.id())
                });
                Decision::Accept { reviewed, input: input_now }
            }
            ImportCalibrationChoice::No => Decision::No,
            ImportCalibrationChoice::Later => Decision::Later,
        },
        ImportAnswer::Repin { given: Some(given), .. } => Decision::Repin {
            input: input_of(&held(&answer.items, facts), facts).map(|(input, _)| input),
            reviewed: given.reviewed.clone(),
        },
        // An answer taken back asks for nothing.
        ImportAnswer::Calibration { given: None, .. } | ImportAnswer::Repin { given: None, .. } => {
            Decision::Later
        }
    };
    (decision, waiting)
}

/// The (session, kind) pairs each answer reaches now.
fn reaches(record: &ImportRecord, facts: &ImportFacts) -> Vec<(u64, Uuid, InputKind)> {
    let mut reached = Vec::new();
    for (answer, items) in effective(&record.answers) {
        let lights = held(&items, facts);
        match &answer.answer {
            ImportAnswer::Calibration { kind, given: Some(_) } => {
                let holding = if lights.is_empty() { None } else { facts.holding.get(&lights) };
                for session_id in holding.into_iter().flatten() {
                    reached.push((answer.seq, *session_id, *kind));
                }
            }
            ImportAnswer::Repin { session_id, given: Some(_) } => {
                if let Some((_, kind)) = input_of(&lights, facts) {
                    reached.push((answer.seq, *session_id, kind));
                }
            }
            ImportAnswer::Calibration { given: None, .. }
            | ImportAnswer::Repin { given: None, .. } => {}
        }
    }
    reached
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

/// A refusal the catalog or the calibration rules give the write for what
/// it is, which no Retry of the import outlasts. The rest are transient
/// faults: I/O or a failing store, a source or provider away, a stop.
fn refused(error: &LibraryError) -> bool {
    match error {
        LibraryError::Context { error, .. } => refused(error),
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

/// Where one answer stands on one session's kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerState {
    /// Written, and recorded so.
    Applied,
    /// A later entry decides the kind, or the kind changed since review.
    Superseded,
    /// The catalog refused its write; it is still the target, and Retry of
    /// it writes it again.
    Refused,
    /// Its frames are still to be indexed, or matching has still to run.
    Waiting,
    /// The target, with its write or record still to do.
    Due,
}

/// One answer on one session's kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionAnswer {
    pub session_id: Uuid,
    pub kind: InputKind,
    pub state: AnswerState,
}

/// Where one answer stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnswerStatus {
    pub import_id: Uuid,
    pub seq: u64,
    /// Some frame it is about is still to be indexed.
    pub waiting: bool,
    pub sessions: Vec<SessionAnswer>,
}

impl AnswerStatus {
    /// The answer has a write left that holds its import.
    #[must_use]
    pub fn outstanding(&self) -> bool {
        self.waiting
            || self
                .sessions
                .iter()
                .any(|session| matches!(session.state, AnswerState::Due | AnswerState::Waiting))
    }
}

/// What [`Library::reconcile_kind`] left a session's kind at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reconciled {
    Settled,
    /// The target, of this import, still waits.
    Waiting(Option<Uuid>),
}

/// An import answer's write as that import's frozen decision (#2404): the
/// library session as review showed it (`members`), and for a pin the input
/// it reaches with the files a raw set held then.
struct Frozen {
    op: Uuid,
    members: BTreeSet<Uuid>,
    /// Whether `members`, the answer's own lights, may have rejoined a
    /// larger library session; a repin's receiver is exactly as frozen.
    rejoin: Rejoin,
    pin: Option<(Uuid, Option<BTreeSet<Uuid>>)>,
}

impl Frozen {
    fn guard(&self) -> SessionWrite<'_> {
        match &self.pin {
            Some((input, files)) => SessionWrite::FrozenPin {
                op: self.op,
                members: &self.members,
                rejoin: self.rejoin,
                input: *input,
                files: files.as_ref(),
            },
            None => {
                SessionWrite::Frozen { op: self.op, members: &self.members, rejoin: self.rejoin }
            }
        }
    }
}

/// The members Start froze of library session `id`, on any of `items`.
fn frozen_members(record: &ImportRecord, items: &[u32], id: Uuid) -> Option<BTreeSet<Uuid>> {
    record
        .items
        .iter()
        .filter(|item| items.contains(&item.item.seq))
        .flat_map(|item| &item.frozen)
        .find(|frozen| frozen.session_id == id)
        .map(|frozen| frozen.members.clone())
}

/// The entries of a session's kind and the import each answer is of.
struct Kind {
    entries: Vec<Entry>,
    imports: BTreeMap<u64, Uuid>,
}

impl Library {
    /// The durable facts the answers of `record` are read against.
    async fn import_facts(&self, record: &ImportRecord) -> Result<ImportFacts, LibraryError> {
        let open = matches!(record.state, ImportState::Running | ImportState::Interrupted);
        let mut facts = ImportFacts {
            open,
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
            ..ImportFacts::default()
        };
        let mut sets: Vec<(BTreeSet<Uuid>, bool)> = Vec::new();
        let mut library: BTreeSet<Uuid> = BTreeSet::new();
        for (answer, items) in effective(&record.answers) {
            let lights = held(&items, &facts);
            match &answer.answer {
                ImportAnswer::Calibration { given: Some(given), .. } => {
                    sets.push((lights, true));
                    match given.reviewed.as_ref() {
                        Some(input) if input.input_id.is_none() => {
                            sets.push((held(&input.items, &facts), false));
                        }
                        Some(input) => library.extend(input.input_id),
                        None => {}
                    }
                }
                ImportAnswer::Repin { given: Some(_), .. } => sets.push((lights, false)),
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
                    slot.insert(found.iter().map(|session| session.session_id).collect());
                }
            } else if let std::collections::btree_map::Entry::Vacant(slot) =
                facts.inputs.entry(assets)
            {
                let found = self.catalog().input_holding(&Rules, slot.key()).await?;
                slot.insert(found);
            }
        }
        for id in library {
            let found = self.catalog().current_input(id).await?;
            facts.library.insert(id, found);
        }
        Ok(facts)
    }

    /// The entries on `session_id`'s `kind`, each answer read against its
    /// import's facts.
    async fn kind_entries(
        &self,
        session_id: Uuid,
        kind: InputKind,
        loaded: &mut BTreeMap<Uuid, ImportFacts>,
    ) -> Result<Kind, LibraryError> {
        let raw = self.catalog().calibration_entries(session_id, kind).await?;
        let mut kind_of = Kind { entries: Vec::with_capacity(raw.len()), imports: BTreeMap::new() };
        for CalibrationEntry { seq, answer, outcomes } in raw {
            let (decision, waiting) = match &answer {
                None => (Decision::User, false),
                Some((op, record)) => {
                    if !loaded.contains_key(op) {
                        let import = self.catalog().import_record(*op).await?;
                        let facts = self.import_facts(&import).await?;
                        loaded.insert(*op, facts);
                    }
                    kind_of.imports.insert(seq, *op);
                    decision_of(record, &loaded[op])
                }
            };
            kind_of.entries.push(Entry {
                seq,
                applied: answer.is_none() || outcomes.contains(&ImportAnswerOutcome::Applied),
                refused: outcomes.contains(&ImportAnswerOutcome::Refused),
                superseded: outcomes.contains(&ImportAnswerOutcome::Superseded),
                decision,
                waiting,
            });
        }
        Ok(kind_of)
    }

    /// Bring `session_id`'s `kind` to what its target asks for: write it,
    /// record that it already reads so, or record the catalog's refusal;
    /// with `retrying`, that answer's refusal is set aside. Idempotent: a
    /// kind at its target is left alone.
    async fn reconcile_kind(
        &self,
        session_id: Uuid,
        kind: InputKind,
        retrying: Option<u64>,
        check: ImportCheck,
    ) -> Result<Reconciled, LibraryError> {
        let mut loaded = BTreeMap::new();
        let mut conflicts = 0;
        // shortcut: a bounded number of passes (a Conflict reads the session
        // again; a reset is matched once); the next settle point goes on.
        for _ in 0..8 {
            let status = match self
                .catalog()
                .session_calibration(session_id, InventoryProbe::default())
                .await
            {
                Ok(status) => status.calibration,
                // A session the library no longer has takes no answer.
                Err(LibraryError::NotFound(_)) => return Ok(Reconciled::Settled),
                Err(error) => return Err(error),
            };
            let Kind { entries, imports } =
                self.kind_entries(session_id, kind, &mut loaded).await?;
            let step = plan(&entries, status.kind(kind), status.matching_pending, retrying);
            let Some(target) = target(&entries).map(|entry| entry.seq) else {
                return Ok(Reconciled::Settled);
            };
            match step {
                Step::Settled => {
                    self.outrank(session_id, &entries, target, check).await?;
                    return Ok(Reconciled::Settled);
                }
                Step::Wait => return Ok(Reconciled::Waiting(imports.get(&target).copied())),
                Step::Record(outcome) => {
                    let of = imports.get(&target).map(|op| (*op, &loaded[op]));
                    self.record_step(target, session_id, outcome, of, check).await?;
                }
                Step::Write(write) => {
                    check.writing("answer")?;
                    let generation = status.generation;
                    // The write is the import's frozen decision: it reaches
                    // only the session as review showed it, and only while
                    // no other import holds it (`SessionWrite`).
                    let of = imports.get(&target).map(|op| (*op, &loaded[op]));
                    let retry = retrying == Some(target);
                    let frozen = self.frozen_for(of, target, &write, retry).await?;
                    let guard = frozen.as_ref().map_or(SessionWrite::User, Frozen::guard);
                    let written = self
                        .write_answer(guard, session_id, kind, generation, target, &write)
                        .await;
                    match written {
                        Ok(()) => {
                            check.stepped("answer");
                            if matches!(write, Write::Reset { .. }) {
                                self.match_calibration_after_commit().await;
                            }
                        }
                        // The session moved since it was read: read it again.
                        // A second refusal in a row is not a race: the session
                        // is no longer what review showed, or another import
                        // holds it. It is recorded refused; Retry writes it
                        // again.
                        Err(LibraryError::Conflict { .. }) if conflicts == 0 => conflicts += 1,
                        // Another import holds the session: the answer waits
                        // for it to settle (#2404 session holds).
                        Err(LibraryError::Conflict { .. })
                            if self.held_by_other(session_id, frozen.as_ref()).await? =>
                        {
                            return Ok(Reconciled::Waiting(imports.get(&target).copied()));
                        }
                        Err(LibraryError::Conflict { .. }) => {
                            let detail = serde_json::json!({
                                "code": "conflict",
                                "reason": "the session is not as review showed it, or another import holds it",
                            });
                            let of = imports.get(&target).map(|op| (*op, &loaded[op]));
                            self.record_refusal(target, session_id, &detail, of, check).await?;
                        }
                        Err(error) if refused(&error) => {
                            tracing::warn!(%error, session = %session_id, "import answer refused");
                            let detail = serde_json::json!({
                                "code": error.code(),
                                "reason": error.to_string(),
                            });
                            self.record_refusal(target, session_id, &detail, None, check).await?;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        Ok(Reconciled::Waiting(None))
    }

    /// [`Self::frozen_of`] for answer `target` of import `of`; a user's
    /// decision (no import) has none.
    async fn frozen_for(
        &self,
        of: Option<(Uuid, &ImportFacts)>,
        target: u64,
        write: &Write,
        retry: bool,
    ) -> Result<Option<Frozen>, LibraryError> {
        match of {
            Some((op, facts)) => self.frozen_of(op, target, write, facts, retry).await,
            None => Ok(None),
        }
    }

    /// Record `outcome` of answer `target` on `session_id`. A change since
    /// review decides the session: a Superseded answer is also left
    /// unapplied on its import's items (#2404).
    async fn record_step(
        &self,
        target: u64,
        session_id: Uuid,
        outcome: ImportAnswerOutcome,
        of: Option<(Uuid, &ImportFacts)>,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        check.writing("applied")?;
        self.catalog().record_answer_outcome(target, session_id, outcome, None).await?;
        if outcome == ImportAnswerOutcome::Superseded {
            if let Some((op, facts)) = of {
                self.record_unapplied(op, target, facts).await?;
            }
        }
        check.stepped("applied");
        Ok(())
    }

    /// Whether a job other than `frozen`'s import holds `session_id`; a
    /// user's write (no `frozen`) is never waiting on one.
    async fn held_by_other(
        &self,
        session_id: Uuid,
        frozen: Option<&Frozen>,
    ) -> Result<bool, LibraryError> {
        match frozen {
            Some(frozen) => self.catalog().session_held_by_other(session_id, frozen.op).await,
            None => Ok(false),
        }
    }

    /// Write answer `target`'s `write` on `session_id`'s `kind` under `guard`.
    async fn write_answer(
        &self,
        guard: SessionWrite<'_>,
        session_id: Uuid,
        kind: InputKind,
        generation: Revision,
        target: u64,
        write: &Write,
    ) -> Result<(), LibraryError> {
        let by = DecidedBy::Answer(target);
        let catalog = self.catalog();
        match write {
            Write::Confirm => catalog
                .confirm_calibration_as(
                    guard,
                    session_id,
                    kind,
                    generation,
                    InventoryProbe::default(),
                    by,
                )
                .await
                .map(drop),
            Write::Decline => catalog
                .decline_calibration_as(guard, &[(session_id, generation)], kind, by)
                .await
                .map(drop),
            Write::Reset { applies } => catalog
                .reset_calibration_for_answer(guard, session_id, kind, generation, target, *applies)
                .await
                .map(drop),
            Write::Repin(input) => self
                .reassign_calibration_by(guard, session_id, kind, *input, generation, by)
                .await
                .map(drop),
        }
    }

    /// Record answer `target` refused on `session_id`, once, with `detail`;
    /// with `unapplied`, also left unapplied on that import's items.
    async fn record_refusal(
        &self,
        target: u64,
        session_id: Uuid,
        detail: &serde_json::Value,
        unapplied: Option<(Uuid, &ImportFacts)>,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        check.writing("applied")?;
        self.catalog()
            .record_answer_outcome(
                target,
                session_id,
                ImportAnswerOutcome::Refused,
                Some(&detail.to_string()),
            )
            .await?;
        if let Some((op, facts)) = unapplied {
            self.record_unapplied(op, target, facts).await?;
        }
        check.stepped("applied");
        Ok(())
    }

    /// The guard answer `seq` of import `op` writes `write` under: the
    /// session as its review showed it, held by `op` alone. A calibration
    /// answer reaches the library session holding exactly its lights; a
    /// Confirm or a pin names the input review showed and, for a raw set,
    /// its files. A repin reaches the receiver as Start froze it: one Start
    /// did not freeze has no members, so the guard refuses it. A calibration
    /// answer also reaches a session its lights rejoined: while `op` holds
    /// it, or on the user's `retry` once `op` has settled ([`Rejoin`]).
    async fn frozen_of(
        &self,
        op: Uuid,
        seq: u64,
        write: &Write,
        facts: &ImportFacts,
        retry: bool,
    ) -> Result<Option<Frozen>, LibraryError> {
        let record = self.catalog().import_record(op).await?;
        let Some(answer) = record.answers.iter().find(|answer| answer.seq == seq) else {
            return Ok(None);
        };
        let rejoin = if retry && record.state == ImportState::Settled {
            Rejoin::SettledRetry
        } else {
            Rejoin::WhileHeld
        };
        let frozen = match &answer.answer {
            ImportAnswer::Calibration { given, .. } => {
                // Every light the answer is about, indexed: one that never
                // will be leaves a subset of the reviewed session, which no
                // session matches.
                let complete = answer.items.iter().all(|seq| facts.assets.contains_key(seq));
                let members = if complete { held(&answer.items, facts) } else { BTreeSet::new() };
                let reviewed = given.as_ref().and_then(|given| given.reviewed.as_ref());
                let pin = match (write, reviewed) {
                    (Write::Confirm, Some(input)) => {
                        if let Some(id) = input.input_id {
                            Some((id, frozen_members(&record, &answer.items, id)))
                        } else {
                            let files = held(&input.items, facts);
                            input_of(&files, facts).map(|(found, _)| (found.id(), Some(files)))
                        }
                    }
                    (Write::Repin(input), Some(shown)) => {
                        let files = match shown.input_id {
                            Some(id) => frozen_members(&record, &answer.items, id),
                            None => Some(held(&shown.items, facts)),
                        };
                        Some((input.id(), files))
                    }
                    _ => None,
                };
                Frozen { op, members, rejoin, pin }
            }
            ImportAnswer::Repin { session_id, .. } => {
                let members =
                    frozen_members(&record, &answer.items, *session_id).unwrap_or_default();
                let pin = match write {
                    Write::Repin(input) => Some((input.id(), Some(held(&answer.items, facts)))),
                    _ => None,
                };
                Frozen { op, members, rejoin: Rejoin::Exact, pin }
            }
        };
        Ok(Some(frozen))
    }

    /// Record answer `seq` of import `op` unapplied on the items it is
    /// about: execution left its session untouched, because the session is
    /// no longer the one review showed (#2404). A settled import records no
    /// more progress; its answer outcome alone shows it.
    async fn record_unapplied(
        &self,
        op: Uuid,
        seq: u64,
        facts: &ImportFacts,
    ) -> Result<(), LibraryError> {
        if !facts.open {
            return Ok(());
        }
        let record = self.catalog().import_record(op).await?;
        let Some(answer) = record.answers.iter().find(|answer| answer.seq == seq) else {
            return Ok(());
        };
        let decision = match &answer.answer {
            ImportAnswer::Calibration { kind, .. } => {
                ImportDecisionKind::Calibration { input: *kind }
            }
            ImportAnswer::Repin { session_id, .. } => {
                ImportDecisionKind::Repin { session_id: *session_id }
            }
        };
        let left = answer.items.iter().map(|item| (*item, decision.clone())).collect();
        self.record_outcome(op, &HashSet::new(), left).await
    }

    /// Record the answers on a settled kind that a later entry outranks, so
    /// their imports leave the set still to settle. An outranked answer is
    /// never the target again: entries are only ever added.
    async fn outrank(
        &self,
        session_id: Uuid,
        entries: &[Entry],
        target: u64,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        for entry in entries {
            let open = !entry.applied && !entry.refused && !entry.superseded;
            if entry.seq < target && open && entry.decision != Decision::User {
                check.writing("applied")?;
                self.catalog()
                    .record_answer_outcome(
                        entry.seq,
                        session_id,
                        ImportAnswerOutcome::Superseded,
                        None,
                    )
                    .await?;
                check.stepped("applied");
            }
        }
        Ok(())
    }

    /// Record the sessions each answer of a started import reaches now, and
    /// return every (session, kind) its answers reached.
    async fn bind(
        &self,
        record: &ImportRecord,
        facts: &ImportFacts,
        check: ImportCheck,
    ) -> Result<BTreeSet<(Uuid, InputKind)>, LibraryError> {
        let reached = reaches(record, facts);
        if !reached.is_empty() {
            check.writing("bind")?;
            self.catalog().bind_answer_sessions(&reached).await?;
            check.stepped("bind");
        }
        let mut pairs = BTreeSet::new();
        for (answer, _) in effective(&record.answers) {
            pairs.extend(self.catalog().answer_sessions(answer.seq).await?);
        }
        Ok(pairs)
    }

    /// Where each review answer of import `id` stands on each session's
    /// kind it reached, as [`plan`] reads it.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `PersistenceFailure` for an
    /// unreadable catalog.
    pub async fn import_answer_statuses(
        &self,
        id: Uuid,
    ) -> Result<Vec<AnswerStatus>, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let facts = self.import_facts(&record).await?;
        let mut loaded = BTreeMap::from([(id, facts.clone())]);
        let mut statuses = Vec::new();
        for (answer, _) in effective(&record.answers) {
            let (_, waiting) = decision_of(answer, &facts);
            let mut sessions = Vec::new();
            for (session_id, kind) in self.catalog().answer_sessions(answer.seq).await? {
                let Kind { entries, .. } = self.kind_entries(session_id, kind, &mut loaded).await?;
                let Some(own) = entries.iter().find(|entry| entry.seq == answer.seq) else {
                    continue;
                };
                let state = if own.applied {
                    AnswerState::Applied
                } else if own.superseded || target(&entries).is_some_and(|t| t.seq != own.seq) {
                    AnswerState::Superseded
                } else if own.refused {
                    AnswerState::Refused
                } else {
                    let calibration = match self
                        .catalog()
                        .session_calibration(session_id, InventoryProbe::default())
                        .await
                    {
                        Ok(status) => status.calibration,
                        Err(LibraryError::NotFound(_)) => continue,
                        Err(error) => return Err(error),
                    };
                    match plan(&entries, calibration.kind(kind), calibration.matching_pending, None)
                    {
                        Step::Wait => AnswerState::Waiting,
                        Step::Settled => AnswerState::Applied,
                        Step::Record(_) | Step::Write(_) => AnswerState::Due,
                    }
                };
                sessions.push(SessionAnswer { session_id, kind, state });
            }
            statuses.push(AnswerStatus { import_id: id, seq: answer.seq, waiting, sessions });
        }
        Ok(statuses)
    }

    /// Bind and reconcile the answers of every import that can still need a
    /// write, import `id`'s among them. Returns whether an answer of `id`
    /// still holds its import: its frames are still to be indexed, the kind
    /// it is the target of still waits, or a transient fault stopped it.
    pub(super) async fn settle_answers(&self, id: Option<Uuid>, check: ImportCheck) -> bool {
        match self.settle_answers_inner(id, check).await {
            Ok(outstanding) => outstanding,
            Err(error) => {
                tracing::warn!(%error, "import answers not settled");
                true
            }
        }
    }

    async fn settle_answers_inner(
        &self,
        id: Option<Uuid>,
        check: ImportCheck,
    ) -> Result<bool, LibraryError> {
        let mut ids: BTreeSet<Uuid> =
            self.catalog().imports_with_open_answers().await?.into_iter().collect();
        ids.extend(id);
        let mut owners: BTreeMap<(Uuid, InputKind), BTreeSet<Uuid>> = BTreeMap::new();
        let mut outstanding = false;
        for import in ids {
            let record = self.catalog().import_record(import).await?;
            if record.state == ImportState::Previewed {
                continue;
            }
            let facts = self.import_facts(&record).await?;
            if Some(import) == id && facts.open {
                outstanding |= effective(&record.answers)
                    .iter()
                    .any(|(answer, _)| decision_of(answer, &facts).1);
            }
            for pair in self.bind(&record, &facts, check).await? {
                owners.entry(pair).or_default().insert(import);
            }
        }
        for ((session_id, kind), imports) in owners {
            let ours = id.is_some_and(|id| imports.contains(&id));
            match Box::pin(self.reconcile_kind(session_id, kind, None, check)).await {
                Ok(Reconciled::Settled) => {}
                Ok(Reconciled::Waiting(of)) => outstanding |= ours && (of.is_none() || of == id),
                Err(error) => {
                    tracing::warn!(%error, session = %session_id, "import answer not applied");
                    outstanding |= ours;
                }
            }
        }
        Ok(outstanding)
    }

    /// Retry answer `seq` of import `id`: on each session's kind it is still
    /// the target of, its recorded refusal set aside, the kind is
    /// reconciled once more; a refusal again stays recorded once. An answer
    /// a later entry outranks is left as it is. Returns the import as it now
    /// reads.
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
        for (session_id, kind) in self.catalog().answer_sessions(seq).await? {
            Box::pin(self.reconcile_kind(session_id, kind, Some(seq), ImportCheck::default()))
                .await?;
        }
        self.import_operation(id).await
    }
}

#[cfg(test)]
mod tests {
    //! The state model: [`plan`] on every (older, newer) pair of answers and
    //! every state a kind can be left in by the older one.
    use super::*;
    use crate::PinTarget;

    fn entry(seq: u64, decision: Decision) -> Entry {
        Entry { seq, decision, applied: false, refused: false, superseded: false, waiting: false }
    }

    fn suggested(id: u128) -> PinState {
        PinState::Suggested {
            target: PinTarget {
                input: InputRef::Master {
                    master_id: Uuid::from_u128(id),
                    revision: Revision::default(),
                },
                captured: None,
                files: Vec::new(),
                evaluation: crate::Evaluation::new(Vec::new(), Vec::new()),
            },
            cautions: Vec::new(),
        }
    }

    fn pinned(id: u128, origin: PinOrigin) -> PinState {
        let PinState::Suggested { target, .. } = suggested(id) else { unreachable!() };
        PinState::Pinned { target, origin }
    }

    const USER_NO: PinState = PinState::Declined { origin: DeclineOrigin::User };

    fn accept() -> Decision {
        Decision::Accept { reviewed: Some(Uuid::from_u128(7)), input: None }
    }

    #[test]
    fn the_latest_entry_is_the_target_whatever_became_of_it() {
        let mut refused = entry(2, accept());
        refused.refused = true;
        let entries = [entry(1, Decision::No), refused];
        assert_eq!(target(&entries).map(|t| t.seq), Some(2));
        // A refused target is settled: the older No is not written.
        assert_eq!(plan(&entries, &suggested(7), false, None), Step::Settled);
        // Retry of it writes it.
        assert_eq!(plan(&entries, &suggested(7), false, Some(2)), Step::Write(Write::Confirm));
        // Retry of the older answer changes nothing.
        assert_eq!(plan(&entries, &suggested(7), false, Some(1)), Step::Settled);
    }

    #[test]
    fn a_newer_answer_overrides_what_an_older_one_wrote() {
        let older = |decision| Entry { applied: true, ..entry(1, decision) };
        // No, then Later: the No is taken back.
        let entries = [older(Decision::No), entry(2, Decision::Later)];
        assert_eq!(
            plan(&entries, &USER_NO, false, None),
            Step::Write(Write::Reset { applies: true })
        );
        // Later on a kind no decision wrote leaves it.
        let entries = [entry(1, Decision::Later), entry(2, Decision::Later)];
        assert_eq!(
            plan(&entries, &suggested(7), false, None),
            Step::Record(ImportAnswerOutcome::Applied)
        );
        // No, then Accept: the No is taken back and matching runs again.
        let entries = [older(Decision::No), entry(2, accept())];
        assert_eq!(
            plan(&entries, &USER_NO, false, None),
            Step::Write(Write::Reset { applies: false })
        );
        // With the reviewed input still in the catalog, it is pinned outright.
        let PinState::Suggested { target: shown, .. } = suggested(7) else { unreachable!() };
        let pin = Decision::Accept { reviewed: Some(Uuid::from_u128(7)), input: Some(shown.input) };
        let entries = [older(Decision::No), entry(2, pin)];
        assert_eq!(plan(&entries, &USER_NO, false, None), Step::Write(Write::Repin(shown.input)));
        // Accept, then No.
        let entries = [older(accept()), entry(2, Decision::No)];
        assert_eq!(
            plan(&entries, &pinned(7, PinOrigin::Confirmed), false, None),
            Step::Write(Write::Decline)
        );
        // Accept, then Later.
        let entries = [older(accept()), entry(2, Decision::Later)];
        assert_eq!(
            plan(&entries, &pinned(7, PinOrigin::Confirmed), false, None),
            Step::Write(Write::Reset { applies: true })
        );
        // Later, then Accept: the suggestion is confirmed.
        let entries = [older(Decision::Later), entry(2, accept())];
        assert_eq!(plan(&entries, &suggested(7), false, None), Step::Write(Write::Confirm));
    }

    #[test]
    fn a_user_decision_ranks_by_its_seq() {
        // A newer decision of the user's is the target: nothing to write.
        let entries = [entry(1, Decision::No), entry(2, Decision::User)];
        assert_eq!(plan(&entries, &pinned(7, PinOrigin::Reassigned), false, None), Step::Settled);
        // A newer answer overrides an older decision of the user's.
        let entries = [entry(1, Decision::User), entry(2, Decision::No)];
        assert_eq!(
            plan(&entries, &pinned(7, PinOrigin::Reassigned), false, None),
            Step::Write(Write::Decline)
        );
        // A pin no entry wrote is no decision to override.
        let entries = [entry(2, Decision::No)];
        assert_eq!(
            plan(&entries, &pinned(7, PinOrigin::Reassigned), false, None),
            Step::Record(ImportAnswerOutcome::Superseded)
        );
        let entries = [entry(2, Decision::Later)];
        assert_eq!(
            plan(&entries, &pinned(7, PinOrigin::Confirmed), false, None),
            Step::Record(ImportAnswerOutcome::Applied)
        );
    }

    #[test]
    fn the_target_waits_for_its_frames_and_for_matching() {
        let waiting = Entry { waiting: true, ..entry(2, Decision::No) };
        assert_eq!(plan(&[entry(1, accept()), waiting], &suggested(7), false, None), Step::Wait);
        assert_eq!(plan(&[entry(2, Decision::No)], &PinState::Unresolved, true, None), Step::Wait);
    }

    #[test]
    fn a_settled_target_is_left_alone() {
        let applied = Entry { applied: true, ..entry(2, Decision::No) };
        assert_eq!(plan(&[entry(1, accept()), applied], &USER_NO, false, None), Step::Settled);
        let superseded = Entry { superseded: true, ..entry(2, accept()) };
        assert_eq!(plan(&[superseded], &PinState::Unresolved, false, Some(2)), Step::Settled);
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
        // A decline wraps its fault in the session it concerns.
        let wrapped = LibraryError::PersistenceFailure("disk I/O error (code: 10)".into())
            .concerning(Uuid::from_u128(9));
        assert!(!refused(&wrapped));
        assert!(refused(&refusal.concerning(Uuid::from_u128(9))));
    }
}
