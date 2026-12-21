// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for the Target repositories on an in-memory `SQLite`
//! database.
//!
//! Each case builds its database before the measured closure: a migrated
//! `Database::in_memory` seeded with synthetic Targets. A run needs no file, no
//! network and no clock. Every measured closure leaves the rows as it found
//! them, so each iteration does the same work.

use divan::black_box;
use persistence_core::test_support::{insert_target, setup_db};
use persistence_core::Database;
use persistence_targets::repositories::target_favourites::{
    add_favourite, count_favourites, list_favourites, remove_favourite,
};
use persistence_targets::repositories::targets::{get_target_notes, set_target_notes};
use tokio::runtime::{Builder, Runtime};

/// Targets seeded into every database.
const TARGETS: usize = 200;
/// Targets favourited in the seeded database.
const FAVOURITES: usize = 100;

fn runtime() -> Runtime {
    Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

/// A migrated in-memory database with `TARGETS` Targets, of which the first
/// `FAVOURITES` are favourited at distinct times.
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

/// Update a Target's notes, then read them back.
#[divan::bench]
fn notes_write_then_read(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    bencher.bench_local(|| {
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
