// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for the Target repositories on an in-memory `SQLite`
//! database.
//!
//! Each case builds its database before the measured closure: a migrated
//! `Database::in_memory` seeded with synthetic Targets. A run needs no file, no
//! network and no clock. Every measured closure leaves the rows as it found
//! them, except the notes case: its untimed per-sample setup resets the notes,
//! so each sample does the same work.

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

fn runtime() -> Runtime {
    Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

/// Yield to the runtime until every connection the pool can hold is idle. A
/// dropped `PoolConnection` returns from a spawned task, and a current-thread
/// runtime runs that task only while something awaits.
async fn settle(pool: &SqlitePool) {
    while pool.num_idle() < pool.options().get_max_connections() as usize {
        tokio::task::yield_now().await;
    }
}

/// A migrated in-memory database with `TARGETS` Targets, of which the first
/// `FAVOURITES` are favourited at distinct times. Every connection the pool can
/// hold is open before it returns, so no measured closure opens one.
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

/// Update a Target's notes, then read them back. Each sample starts from NULL
/// notes, so the write changes the row instead of rewriting the same text. Divan
/// builds all the inputs of a sample before it times any iteration, so the
/// sample holds one iteration: with more, every reset would run first and the
/// later writes would change nothing.
#[divan::bench(sample_size = 1)]
fn notes_write_then_read(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    bencher
        .with_inputs(|| {
            runtime.block_on(async {
                set_target_notes(db.pool(), "t-0042", None).await.expect("reset notes");
                settle(db.pool()).await;
            });
        })
        .bench_local_values(|()| {
            runtime.block_on(async {
                set_target_notes(db.pool(), black_box("t-0042"), Some("Reshoot the Ha frames."))
                    .await
                    .expect("write notes");
                get_target_notes(db.pool(), black_box("t-0042")).await.expect("read notes")
            })
        });
}

fn main() {
    divan::main();
}
