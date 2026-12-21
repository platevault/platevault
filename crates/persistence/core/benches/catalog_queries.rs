// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for the persistence query layer on an in-memory SQLite
//! database.
//!
//! The database is opened, migrated and seeded once, outside the measured
//! closure; each measured call only runs the query. No benchmark asserts a
//! time.

use divan::black_box;
use persistence_core::repositories::q_core::{
    list_sessions_joined_paginated, search_targets_by_like,
};
use persistence_core::Database;
use sqlx::SqlitePool;
use tokio::runtime::{Builder, Runtime};

fn main() {
    divan::main();
}

/// One thread drives the queries, so the measured work does not depend on
/// how the runtime schedules tasks.
fn runtime() -> Runtime {
    Builder::new_current_thread().enable_all().build().expect("runtime")
}

const TARGETS: usize = 400;
const SESSIONS: usize = 4_000;

/// A migrated in-memory database with `TARGETS` canonical targets (two aliases
/// each) and `SESSIONS` acquisition sessions spread over them.
fn seeded(runtime: &Runtime) -> Database {
    runtime.block_on(async {
        let db = Database::in_memory().await.expect("in-memory database");
        db.migrate().await.expect("migrations");
        let pool = db.pool();
        let mut tx = pool.begin().await.expect("begin");
        for t in 0..TARGETS {
            sqlx::query(
                "INSERT INTO canonical_target \
                 (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at) \
                 VALUES (?, NULL, ?, 'galaxy', 10.0, 20.0, 'seed', '2026-01-01T00:00:00Z')",
            )
            .bind(format!("target-{t:04}"))
            .bind(format!("NGC {}", 1000 + t))
            .execute(&mut *tx)
            .await
            .expect("insert target");
        }
        tx.commit().await.expect("commit targets");
        seed_aliases_and_sessions(pool).await;
        db
    })
}

async fn seed_aliases_and_sessions(pool: &SqlitePool) {
    let mut tx = pool.begin().await.expect("begin");
    for t in 0..TARGETS {
        for (n, alias) in [format!("NGC{}", 1000 + t), format!("Caldwell {t}")].iter().enumerate() {
            sqlx::query(
                "INSERT INTO target_alias (id, target_id, alias, normalized, kind) \
                 VALUES (?, ?, ?, ?, 'designation')",
            )
            .bind(format!("alias-{t:04}-{n}"))
            .bind(format!("target-{t:04}"))
            .bind(alias)
            .bind(alias.to_lowercase().replace(' ', ""))
            .execute(&mut *tx)
            .await
            .expect("insert alias");
        }
    }
    for s in 0..SESSIONS {
        sqlx::query(
            "INSERT INTO acquisition_session \
             (id, session_key, target_id, frame_ids, created_at, canonical_target_id) \
             VALUES (?, ?, NULL, '[]', ?, ?)",
        )
        .bind(format!("session-{s:05}"))
        .bind(format!("key-{s:05}"))
        .bind(format!("2026-{:02}-{:02}T21:00:00Z", s % 12 + 1, s % 28 + 1))
        .bind(format!("target-{:04}", s % TARGETS))
        .execute(&mut *tx)
        .await
        .expect("insert session");
    }
    tx.commit().await.expect("commit sessions");
}

// walltime-justified: the sqlx SQLite driver hands each query to a worker thread, and the
// channel wake-ups and futex calls of that hand-off are system time the CPU simulation leaves out.
#[divan::bench]
fn list_sessions_first_page(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    let page = runtime.block_on(list_sessions_joined_paginated(db.pool(), Some(50), Some(0)));
    assert_eq!(page.expect("page").len(), 50, "the seeded catalog fills a page");
    bencher.bench_local(|| {
        runtime.block_on(list_sessions_joined_paginated(
            db.pool(),
            black_box(Some(50)),
            black_box(Some(0)),
        ))
    });
}

// walltime-justified: the sqlx SQLite driver hands each query to a worker thread, and the
// channel wake-ups and futex calls of that hand-off are system time the CPU simulation leaves out.
#[divan::bench]
fn search_targets_by_alias(bencher: divan::Bencher) {
    let runtime = runtime();
    let db = seeded(&runtime);
    let hits = runtime.block_on(search_targets_by_like(db.pool(), "%ngc12%"));
    assert!(!hits.expect("search").is_empty(), "the seeded catalog matches the search");
    bencher
        .bench_local(|| runtime.block_on(search_targets_by_like(db.pool(), black_box("%ngc12%"))));
}
