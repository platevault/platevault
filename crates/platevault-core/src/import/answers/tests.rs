//! The state model: [`plan`] on every (older, newer) pair of answers and
//! every state a kind can be left in by the older one.
use super::*;
use crate::{DeclineOrigin, PinOrigin, PinState, PinTarget};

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
    assert_eq!(plan(&entries, &USER_NO, false, None), Step::Write(Write::Reset { applies: true }));
    // Later on a kind no decision wrote leaves it.
    let entries = [entry(1, Decision::Later), entry(2, Decision::Later)];
    assert_eq!(
        plan(&entries, &suggested(7), false, None),
        Step::Record(ImportAnswerOutcome::Applied)
    );
    // No, then Accept: the No is taken back and matching runs again.
    let entries = [older(Decision::No), entry(2, accept())];
    assert_eq!(plan(&entries, &USER_NO, false, None), Step::Write(Write::Reset { applies: false }));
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
