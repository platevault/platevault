//! The pure part of review answers: what each entry on a session's kind asks
//! for, and what the target still needs ([`plan`]).

use uuid::Uuid;

use crate::{DeclineOrigin, ImportAnswerOutcome, InputRef, PinOrigin, PinState};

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
