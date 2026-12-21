// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for import answer scheduling
//! (`platevault_core::import::plan`): given the answers recorded on a
//! session's calibration kind and the kind's state, what the import does next.
//!
//! Entries and pin states are fixed values built before the measured closure.
//! Each case first checks the step it measures, so a change that moves a
//! fixture to another branch fails the run instead of timing the wrong work.
//! A run needs no file, no database, no network and no clock.

use divan::black_box;
use platevault_core::import::{plan, Decision, Entry, Step, Write};
use platevault_core::{Evaluation, InputRef, PinOrigin, PinState, PinTarget};
use uuid::Uuid;

fn entry(seq: u64, decision: Decision) -> Entry {
    Entry { seq, decision, applied: false, refused: false, superseded: false, waiting: false }
}

fn master(id: u128) -> InputRef {
    InputRef::Master { master_id: Uuid::from_u128(id), revision: 0 }
}

fn pin_target(id: u128) -> PinTarget {
    PinTarget {
        input: master(id),
        captured: None,
        files: Vec::new(),
        evaluation: Evaluation::new(Vec::new(), Vec::new()),
    }
}

fn suggested(id: u128) -> PinState {
    PinState::Suggested { target: pin_target(id), cautions: Vec::new() }
}

fn accept(reviewed: u128) -> Decision {
    Decision::Accept { reviewed: Some(Uuid::from_u128(reviewed)), input: None }
}

/// The latest answer is about a frame that is not indexed yet, so the
/// schedule waits.
#[divan::bench]
fn waiting_for_frames(bencher: divan::Bencher) {
    let entries = [entry(1, accept(7)), Entry { waiting: true, ..entry(2, Decision::No) }];
    let pin = suggested(7);
    assert_eq!(plan(&entries, &pin, false, None), Step::Wait);
    bencher.bench_local(|| plan(black_box(&entries), black_box(&pin), black_box(false), None));
}

/// A No over an unresolved kind is ready to write as a decline.
#[divan::bench]
fn ready_to_decline(bencher: divan::Bencher) {
    let entries = [entry(1, Decision::Later), entry(2, Decision::No)];
    let pin = PinState::Unresolved;
    assert_eq!(plan(&entries, &pin, false, None), Step::Write(Write::Decline));
    bencher.bench_local(|| plan(black_box(&entries), black_box(&pin), black_box(false), None));
}

/// An Accept of the suggested input is ready to write as a confirmation.
#[divan::bench]
fn ready_to_confirm(bencher: divan::Bencher) {
    let entries = [entry(1, accept(7))];
    let pin = suggested(7);
    assert_eq!(plan(&entries, &pin, false, None), Step::Write(Write::Confirm));
    bencher.bench_local(|| plan(black_box(&entries), black_box(&pin), black_box(false), None));
}

/// A user's own decision over a pinned kind is already settled.
#[divan::bench]
fn settled_by_user(bencher: divan::Bencher) {
    let entries = [entry(1, accept(7)), entry(2, Decision::User)];
    let pin = PinState::Pinned { target: pin_target(7), origin: PinOrigin::Confirmed };
    assert_eq!(plan(&entries, &pin, false, None), Step::Settled);
    bencher.bench_local(|| plan(black_box(&entries), black_box(&pin), black_box(false), None));
}

/// Plan `sessions` sessions in turn, cycling through a waiting session, a
/// session ready to decline and one ready to confirm.
#[divan::bench(args = [10, 100, 1000])]
fn many_sessions(bencher: divan::Bencher, sessions: usize) {
    let waiting = [entry(1, accept(7)), Entry { waiting: true, ..entry(2, Decision::No) }];
    let decline = [entry(1, Decision::Later), entry(2, Decision::No)];
    let confirm = [entry(1, accept(7))];
    let unresolved = PinState::Unresolved;
    let offered = suggested(7);
    let cases: Vec<(&[Entry], &PinState)> = (0..sessions)
        .map(|n| match n % 3 {
            0 => (&waiting[..], &offered),
            1 => (&decline[..], &unresolved),
            _ => (&confirm[..], &offered),
        })
        .collect();
    bencher.bench_local(|| {
        black_box(&cases)
            .iter()
            .filter(|(entries, pin)| !matches!(plan(entries, pin, false, None), Step::Wait))
            .count()
    });
}

fn main() {
    divan::main();
}
