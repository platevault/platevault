// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for the Target repositories on an in-memory `SQLite`
//! database.
//!
//! Each case builds its database before the measured closure: a migrated
//! `Database::in_memory` seeded with synthetic Targets. A run needs no file, no
//! network and no clock. Every measured closure leaves the rows as it found
//! them, except the notes case: its untimed input setup inserts one NULL-notes
//! Target per iteration, so each iteration writes a row that holds no notes.

use divan::black_box;
use persistence_core::test_support::{insert_target, setup_db};
use persistence_core::Database;
use persistence_targets::repositories::target_favourites::{
    add_favourite, count_favourites, list_favourites, remove_favourite,
};
use persistence_targets::repositories::targets::{get_target_notes, set_target_notes};
use sqlx::SqlitePool;
use tokio::runtime::{Builder, Runtime};

/// Targets seeded into every database.
const TARGETS: usize = 200;
/// Targets favourited in the seeded database.
const FAVOURITES: usize = 100;
/// Most yields `settle` spends waiting for the pool before it proceeds.
const SETTLE_YIELDS: usize = 10_000;

fn runtime() -> Runtime {
    Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

/// Yield to the runtime until every live connection is idle, giving up after
/// `SETTLE_YIELDS` yields. A dropped `PoolConnection` returns from a spawned
/// task, and a current-thread runtime runs that task only while something
/// awaits. The pool can hold fewer than its maximum: sqlx closes a connection
/// returned past its maximum lifetime and refills only to the pool minimum, so
/// waiting for the maximum could never finish.
async fn settle(pool: &SqlitePool) {
    for _ in 0..SETTLE_YIELDS {
        if u32::try_from(pool.num_idle()).is_ok_and(|idle| idle == pool.size()) {
            return;
        }
        tokio::task::yield_now().await;
    }
}

/// A migrated in-memory database with `TARGETS` Targets, of which the first
/// `FAVOURITES` are favourited at distinct times. Every connection the pool can
/// hold is open and idle before it returns, so no measured closure opens one.
///
/// A dropped `PoolConnection` returns to the idle queue from a spawned task,
/// and an `acquire` that finds the queue empty opens a new connection while the
/// pool is below its maximum. Acquiring all of them at once and releasing them
/// together leaves the pool full (`perf-bench`'s `support::fill_pool`).
fn seeded(runtime: &Runtime) -> Database {
    runtime.block_on(async {
        let db = setup_db().await;
        for n in 0..TARGETS {
            insert_target(db.pool(), &format!("t-{n:04}")).await;
        }
        for n in 0..FAVOURITES {
            let at = format!("2026-07-05T00:{:02}:{:02}Z", n / 60, n % 60);
            add_favourite(db.pool(), &format!("t-{n:04}"), &at).await.expect("seed favourite");
        }
        let pool = db.pool();
        let mut held = Vec::new();
        for _ in 0..pool.options().get_max_connections() {
            held.push(pool.acquire().await.expect("acquire pool connection"));
        }
        drop(held);
        settle(db.pool()).await;
        db
    })
}

/// Read every favourite, newest first.
#[divan::bench]
fn list_favourites_of_100(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    bencher.bench_local(|| {
        runtime.block_on(async { list_favourites(black_box(db.pool())).await.expect("list") })
    });
}

/// Count the favourites.
#[divan::bench]
fn count_favourites_of_100(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    bencher.bench_local(|| {
        runtime.block_on(async { count_favourites(black_box(db.pool())).await.expect("count") })
    });
}

/// Insert one favourite, then delete it.
#[divan::bench]
fn favourite_then_unfavourite(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    let id = format!("t-{:04}", TARGETS - 1);
    bencher.bench_local(|| {
        runtime.block_on(async {
            add_favourite(db.pool(), black_box(&id), "2026-07-06T00:00:00Z")
                .await
                .expect("favourite");
            remove_favourite(db.pool(), black_box(&id)).await.expect("unfavourite");
        });
    });
}

/// Update a Target's notes, then read them back. Each input is a fresh Target
/// whose notes are NULL, so every write changes its row instead of rewriting
/// the text a neighbouring iteration stored. Divan builds all the inputs of a
/// sample before it times any iteration, and a command-line `--sample-size`
/// overrides the attribute, so no input may share a row with another.
#[divan::bench]
fn notes_write_then_read(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    let mut created = 0_usize;
    bencher
        .with_inputs(|| {
            let id = format!("notes-{created:08}");
            created += 1;
            runtime.block_on(async {
                insert_target(db.pool(), &id).await;
                settle(db.pool()).await;
            });
            id
        })
        .bench_local_values(|id| {
            runtime.block_on(async {
                set_target_notes(db.pool(), black_box(&id), Some("Reshoot the Ha frames."))
                    .await
                    .expect("write notes");
                get_target_notes(db.pool(), black_box(&id)).await.expect("read notes")
            })
        });
}

fn main() {
    divan::main();
}
