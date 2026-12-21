// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmark for import answer planning: what each session's
//! calibration kind still needs after the user answered during an import
//! (`platevault_core::import::plan`).
//!
//! The entries and kind states are fixed and built outside the measured
//! closure. Nothing here touches the filesystem or a catalog. No benchmark
//! asserts a time.

use divan::black_box;
use platevault_core::import::{plan, Decision, Entry, Step, Write};
use platevault_core::model::{DeclineOrigin, InputRef, PinState};
use uuid::Uuid;

fn main() {
    divan::main();
}

/// One session kind: the entries it holds, the state it is in, and the inputs
/// the planner reads besides the entries.
struct Case {
    entries: Vec<Entry>,
    pin: PinState,
    matching_pending: bool,
    retrying: Option<u64>,
}

const CASE_COUNT: usize = 1000;

fn entry(seq: u64, decision: Decision) -> Entry {
    Entry { seq, decision, applied: false, refused: false, superseded: false, waiting: false }
}

/// Cycles through the situations an import's answers leave a kind in. Each
/// case keeps a history of older entries so the planner scans a real list.
fn cases(count: usize) -> Vec<Case> {
    let input = InputRef::RawSet { session_id: Uuid::from_u128(9), grouping_revision: 1 };
    let user_no = PinState::Declined { origin: DeclineOrigin::User };
    (0..count)
        .map(|i| {
            let history = u64::try_from(i % 5).expect("below five");
            let top = history + 1;
            let mut entries: Vec<Entry> = (1..=history)
                .map(|seq| {
                    let mut older = entry(seq, Decision::No);
                    older.applied = true;
                    older
                })
                .collect();
            let (target, pin, matching_pending) = match i % 6 {
                // A frame the answer is about is still to be indexed.
                0 => {
                    let mut target = entry(top, Decision::No);
                    target.waiting = true;
                    (target, PinState::Unresolved, false)
                }
                // Matching has still to run.
                1 => (entry(top, Decision::No), PinState::Unresolved, true),
                // The kind has to be declined.
                2 => (entry(top, Decision::No), PinState::Unresolved, false),
                // A Later over an older user decision takes it back.
                3 => (entry(top, Decision::Later), user_no.clone(), false),
                // The kind already reads as the target says.
                4 => (entry(top, Decision::Later), PinState::Unresolved, false),
                // The answer is already written.
                _ => {
                    let mut target = entry(
                        top,
                        Decision::Repin { input: Some(input), reviewed: PinState::Unresolved },
                    );
                    target.applied = true;
                    (target, PinState::Unresolved, false)
                }
            };
            entries.push(target);
            Case { entries, pin, matching_pending, retrying: None }
        })
        .collect()
}

/// Check once, outside the measurement, that the cases reach both `Wait` and
/// `Write`, so the benchmark does not time only the settled path.
fn checked(cases: Vec<Case>) -> Vec<Case> {
    let steps: Vec<Step> = cases
        .iter()
        .map(|case| plan(&case.entries, &case.pin, case.matching_pending, case.retrying))
        .collect();
    assert!(steps.contains(&Step::Wait), "some case must wait");
    assert!(steps.contains(&Step::Write(Write::Decline)), "some case must write a decline");
    assert!(
        steps.contains(&Step::Write(Write::Reset { applies: true })),
        "some case must reset a kind"
    );
    assert!(steps.contains(&Step::Settled), "some case must be settled");
    assert!(steps.iter().any(|step| matches!(step, Step::Record(_))), "some case must record");
    cases
}

#[divan::bench]
fn plan_answers_of_an_import(bencher: divan::Bencher) {
    bencher.with_inputs(|| checked(cases(CASE_COUNT))).bench_refs(|cases| {
        cases
            .iter()
            .map(|case| {
                plan(
                    black_box(&case.entries),
                    black_box(&case.pin),
                    case.matching_pending,
                    case.retrying,
                )
            })
            .filter(|step| !matches!(step, Step::Settled))
            .count()
    });
}
