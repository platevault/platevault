//! Review answers after Start (LIB-FR-24, LIB-FR-25). An answer is a record
//! the user appended; nothing here changes or removes one. What each answer
//! still needs is [`derive`]d from the answers and durable facts alone, and
//! the run, a pause, open-time recovery and Retry all settle answers through
//! [`Library::settle_answers`], so a stop or a failed write at any step
//! leaves an answer to the next of them.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use super::ImportCheck;
use crate::calibration::Rules;
use crate::library::{InventoryProbe, Library};
use crate::{
    ImportAnswer, ImportAnswerRecord, ImportCalibrationChoice, ImportItemPhase, ImportRecord,
    InputKind, InputRef, LibraryError, PinState, Revision, SessionCalibration,
};

/// The durable facts an answer's status is read from.
#[derive(Clone, Debug, Default)]
pub struct AnswerFacts {
    /// Each indexed item of the import, by seq, and its asset.
    pub assets: BTreeMap<u32, Uuid>,
    /// Items not indexed yet that a run can still index.
    pub waiting: BTreeSet<u32>,
    /// The (answer seq, session) pairs already applied.
    pub applied: BTreeSet<(u64, Uuid)>,
    /// The library sessions holding each set of assets.
    pub holding: BTreeMap<BTreeSet<Uuid>, Vec<Uuid>>,
    /// The calibration input holding each set of assets.
    pub inputs: BTreeMap<BTreeSet<Uuid>, Option<(InputRef, InputKind)>>,
    /// Each session's calibration.
    pub calibration: BTreeMap<Uuid, SessionCalibration>,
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
    /// The session changed since review, or a later answer decides it: the
    /// answer leaves it as it is.
    Superseded,
}

/// One answer on one session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionAnswer {
    pub session_id: Uuid,
    pub kind: InputKind,
    pub generation: Revision,
    pub state: AnswerState,
}

/// Where one answer stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnswerStatus {
    pub seq: u64,
    /// Some frame it is about is still to be indexed.
    pub waiting: bool,
    pub sessions: Vec<SessionAnswer>,
}

impl AnswerStatus {
    /// The answer has a write left, now or once its frames are indexed.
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

/// What each answer still needs, from the answers and the durable facts
/// alone. Pure: the same answers and facts give the same statuses.
#[must_use]
pub fn derive(answers: &[ImportAnswerRecord], facts: &AnswerFacts) -> Vec<AnswerStatus> {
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
            let state = if facts.applied.contains(&(record.seq, session_id)) {
                AnswerState::Applied
            } else {
                match state(calibration) {
                    // Applied only once every frame is in and matching ran:
                    // as the run with no stop applies it.
                    AnswerState::Due(_) | AnswerState::Superseded
                        if waiting || calibration.matching_pending =>
                    {
                        AnswerState::Waiting
                    }
                    state => state,
                }
            };
            sessions.push(SessionAnswer {
                session_id,
                kind,
                generation: calibration.generation,
                state,
            });
        };
        match &record.answer {
            ImportAnswer::Calibration { kind, given: Some(given) } => {
                let kind = *kind;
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
                if let Some((input, kind)) = input_of(&lights, facts) {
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
        statuses.push(AnswerStatus { seq: record.seq, waiting, sessions });
    }
    later_answers_decide(&mut statuses);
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
/// otherwise than the library groups them), the latest answer decides it:
/// an earlier one still to write is superseded.
fn later_answers_decide(statuses: &mut [AnswerStatus]) {
    let mut latest: BTreeMap<(Uuid, &'static str), u64> = BTreeMap::new();
    for status in statuses.iter() {
        for session in &status.sessions {
            let at = latest.entry((session.session_id, session.kind.as_str())).or_default();
            *at = (*at).max(status.seq);
        }
    }
    for status in statuses.iter_mut() {
        for session in &mut status.sessions {
            let later = latest[&(session.session_id, session.kind.as_str())] > status.seq;
            if later && matches!(session.state, AnswerState::Due(_) | AnswerState::Waiting) {
                session.state = AnswerState::Superseded;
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

/// The first (answer, session) pair with a write or a record left.
fn next_to_settle(statuses: &[AnswerStatus]) -> Option<(u64, SessionAnswer)> {
    statuses.iter().find_map(|status| {
        status
            .sessions
            .iter()
            .find(|session| matches!(session.state, AnswerState::Due(_) | AnswerState::InPlace))
            .map(|session| (status.seq, *session))
    })
}

impl Library {
    /// The durable facts the answers of `record` are read against.
    async fn answer_facts(&self, record: &ImportRecord) -> Result<AnswerFacts, LibraryError> {
        let mut facts = AnswerFacts {
            assets: record
                .items
                .iter()
                .filter(|item| item.item.indexed)
                .filter_map(|item| Some((item.item.seq, item.indexed_asset?)))
                .collect(),
            waiting: record
                .items
                .iter()
                .filter(|item| still_to_index(item))
                .map(|item| item.item.seq)
                .collect(),
            applied: self.catalog().answers_applied(record.id).await?,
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
                Err(LibraryError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(facts)
    }

    /// Where each review answer of import `id` stands, as [`derive`] reads
    /// it from the recorded answers and the catalog.
    ///
    /// # Errors
    /// `NotFound` for an unknown import; `PersistenceFailure` for an
    /// unreadable catalog.
    pub async fn import_answer_statuses(
        &self,
        id: Uuid,
    ) -> Result<Vec<AnswerStatus>, LibraryError> {
        let record = self.catalog().import_record(id).await?;
        let facts = self.answer_facts(&record).await?;
        Ok(derive(&record.answers, &facts))
    }

    /// Apply every answer of import `id` that is due, one write at a time,
    /// each read again from [`derive`] before it is written, and record each
    /// as applied. Import never fails on calibration: a failed write leaves
    /// its answer due for the next pause, run or Retry. Returns whether an
    /// answer is still outstanding, so the import is not settled.
    pub(super) async fn settle_answers(&self, id: Uuid, check: ImportCheck) -> bool {
        // shortcut: one pass per (answer, session) pair, up to 64 a run; an
        // import with more leaves the rest to Retry.
        for _ in 0..64 {
            let statuses = match self.import_answer_statuses(id).await {
                Ok(statuses) => statuses,
                Err(error) => {
                    tracing::warn!(%error, "import answers not read");
                    return true;
                }
            };
            let Some((seq, session)) = next_to_settle(&statuses) else {
                return statuses.iter().any(AnswerStatus::outstanding);
            };
            match self.settle_one(seq, session, check).await {
                // Applied; or the session moved since this pass read it, so
                // the next pass reads it again.
                Ok(()) | Err(LibraryError::Conflict { .. }) => {}
                Err(error) => {
                    tracing::warn!(%error, session = %session.session_id, "import answer not applied");
                    return true;
                }
            }
        }
        true
    }

    /// Write `session`'s answer `seq` if it is due, then record it applied.
    async fn settle_one(
        &self,
        seq: u64,
        session: SessionAnswer,
        check: ImportCheck,
    ) -> Result<(), LibraryError> {
        if let AnswerState::Due(action) = session.state {
            self.write_answer(session, action, check).await?;
            check.stepped("answer");
        }
        check.writing("applied")?;
        self.catalog().record_answer_applied(seq, session.session_id).await?;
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

    fn no(seq: u64, items: Vec<u32>) -> ImportAnswerRecord {
        ImportAnswerRecord {
            seq,
            items,
            answer: ImportAnswer::Calibration {
                kind: InputKind::Flat,
                given: Some(ImportKindChoice {
                    kind: InputKind::Flat,
                    choice: ImportCalibrationChoice::No,
                    reviewed: None,
                }),
            },
        }
    }

    /// Lights 1 and 2 indexed as assets `a` and `b`, both in session `s`.
    fn one_session(matching_pending: bool) -> (AnswerFacts, Uuid) {
        let (a, b, s) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(9));
        let mut calibration = SessionCalibration::unresolved(s);
        calibration.matching_pending = matching_pending;
        let facts = AnswerFacts {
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

    #[test]
    fn an_applied_answer_is_applied_once() {
        let (mut facts, s) = one_session(false);
        facts.applied.insert((1, s));
        let statuses = derive(&[no(1, vec![1, 2])], &facts);
        assert_eq!(statuses[0].sessions[0].state, AnswerState::Applied);
        assert!(!statuses[0].outstanding());
    }
}
