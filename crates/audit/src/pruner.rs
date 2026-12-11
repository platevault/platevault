// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Events-table retention: age-based pruning run at startup and then daily.
//!
//! ## Design
//!
//! The `events` table is tier-2 (re-derivable per constitution) and grows
//! unbounded without this module.  Pruning removes rows whose `emitted_at` is
//! older than `retention_days` (default: 90).
//!
//! ## Replay-watermark interaction
//!
//! In-process subscribers (`StalePropagator`, `spawn_workflow_run_subscriber`)
//! start their durable-replay cursor at 0 and advance it only when a lag is
//! detected.  There is no persistent cursor registry, so the pruner cannot
//! consult per-subscriber cursors directly.
//!
//! The 90-day default is deliberately conservative: on a desktop application
//! it far exceeds any realistic subscriber lag window.  Hooks are
//! unconditionally idempotent (research.md §6.1), so a subscriber whose cursor
//! predates the pruning cutoff will re-dispatch already-processed events as
//! no-ops on the next lag recovery.
//!
//! Advancing that cursor on the *live* event path — rather than only on lag
//! recovery — was tried and reverted: the only id available there is the
//! table-wide `max_event_id`, not the handled row, so it skipped events the
//! subscriber never saw. Shrinking the replay window that way costs
//! correctness, so the window stays as wide as the pruning floor allows.

use sqlx::SqlitePool;

/// Default retention: events older than this many days are eligible for
/// deletion.
pub const DEFAULT_RETENTION_DAYS: u32 = 90;

/// Interval between scheduled prune passes.
const PRUNE_INTERVAL: std::time::Duration = std::time::Duration::from_hours(24);

/// Run one pruning pass: delete events older than `retention_days`.
///
/// Returns the number of rows deleted.
///
/// # Errors
/// Propagates database errors.
pub async fn run_once(
    pool: &SqlitePool,
    retention_days: u32,
) -> Result<u64, persistence_core::DbError> {
    let cutoff = cutoff_iso(retention_days);
    persistence_lifecycle::repositories::events::prune_events_older_than(pool, &cutoff).await
}

/// Spawn a background task that runs a prune pass at startup and then once
/// every 24 hours.
///
/// Low priority: runs on the same tokio runtime as the rest of the app.  A
/// prune failure is logged and skipped — never fatal.
#[must_use]
pub fn spawn(pool: SqlitePool, retention_days: u32) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(PRUNE_INTERVAL);
        // First tick fires immediately (tokio default MissedTickBehavior::Burst).
        loop {
            interval.tick().await;
            match run_once(&pool, retention_days).await {
                Ok(0) => {} // nothing to prune — silent
                Ok(n) => {
                    tracing::info!(
                        deleted = n,
                        retention_days,
                        "events pruner: removed old diagnostic events"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        retention_days,
                        "events pruner: prune pass failed; will retry tomorrow"
                    );
                }
            }
        }
    })
}

/// Build the exclusive UTC cutoff for rows older than `retention_days`.
///
/// Whole-second retention, formatted as `YYYY-MM-DDTHH:MM:SS` with **no**
/// `Z` suffix. `emitted_at` is compared as text and writers emit RFC 3339
/// with or without a fraction (`...:00Z`, `...:00.9Z`). The bare string sorts
/// below both, so `emitted_at < cutoff` never deletes a row stamped inside the
/// cutoff second. Clamps to the Unix epoch.
fn cutoff_iso(retention_days: u32) -> String {
    cutoff_iso_at(time::OffsetDateTime::now_utc(), retention_days)
}

fn cutoff_iso_at(now: time::OffsetDateTime, retention_days: u32) -> String {
    let cutoff = now
        .checked_sub(time::Duration::days(i64::from(retention_days)))
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .max(time::OffsetDateTime::UNIX_EPOCH);
    cutoff
        .format(time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"))
        .expect("fixed numeric format cannot fail")
}

#[cfg(test)]
mod tests {
    use super::{cutoff_iso, cutoff_iso_at, DEFAULT_RETENTION_DAYS};

    #[test]
    fn cutoff_iso_format() {
        let iso = cutoff_iso(DEFAULT_RETENTION_DAYS);
        // Exactly YYYY-MM-DDTHH:MM:SS, no Z (exclusive bound, see cutoff_iso).
        assert_eq!(iso.len(), 19, "unexpected format: {iso}");
        assert!(!iso.ends_with('Z'), "must not end with Z: {iso}");
    }

    #[test]
    fn cutoff_iso_clamps_to_epoch() {
        let now = time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(1);
        assert_eq!(cutoff_iso_at(now, 90), "1970-01-01T00:00:00");
    }

    #[test]
    fn cutoff_iso_known_date() {
        let now = time::macros::datetime!(2026-07-24 12:00:00.9 UTC);
        assert_eq!(cutoff_iso_at(now, 1), "2026-07-23T12:00:00");
    }

    /// Rows before, at and after the boundary, in both timestamp shapes,
    /// through the real repository delete.
    #[tokio::test]
    async fn prune_boundary_keeps_same_second_rows() {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE events (\
             event_id INTEGER PRIMARY KEY AUTOINCREMENT,\
             topic TEXT NOT NULL, source TEXT NOT NULL,\
             emitted_at TEXT NOT NULL, payload TEXT NOT NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let now = time::macros::datetime!(2026-07-24 12:00:00 UTC);
        let cutoff = cutoff_iso_at(now, 1); // 2026-07-23T12:00:00
        for (topic, at) in [
            ("before", "2026-07-23T11:59:59Z"),
            ("before.frac", "2026-07-23T11:59:59.9Z"),
            ("at", "2026-07-23T12:00:00Z"),
            ("at.frac", "2026-07-23T12:00:00.9Z"),
            ("after", "2026-07-23T12:00:01Z"),
        ] {
            sqlx::query(
                "INSERT INTO events (topic, source, emitted_at, payload) VALUES (?, 'system', ?, '{}')",
            )
            .bind(topic)
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
        }
        let deleted =
            persistence_lifecycle::repositories::events::prune_events_older_than(&pool, &cutoff)
                .await
                .unwrap();
        assert_eq!(deleted, 2);
        let kept: Vec<(String,)> = sqlx::query_as("SELECT topic FROM events ORDER BY event_id")
            .fetch_all(&pool)
            .await
            .unwrap();
        let kept: Vec<_> = kept.into_iter().map(|r| r.0).collect();
        assert_eq!(kept, ["at", "at.frac", "after"]);
    }

    #[tokio::test]
    async fn run_once_prunes_old_rows() {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE events (\
             event_id INTEGER PRIMARY KEY AUTOINCREMENT,\
             topic TEXT NOT NULL, source TEXT NOT NULL,\
             emitted_at TEXT NOT NULL, payload TEXT NOT NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // Insert two events: one very old, one recent.
        sqlx::query(
            "INSERT INTO events (topic, source, emitted_at, payload) \
             VALUES ('t.a', 'system', '2020-01-01T00:00:00Z', '{}')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO events (topic, source, emitted_at, payload) \
             VALUES ('t.b', 'system', '2099-01-01T00:00:00Z', '{}')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let deleted = super::run_once(&pool, DEFAULT_RETENTION_DAYS).await.unwrap();
        assert_eq!(deleted, 1, "old row must be pruned");

        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM events").fetch_one(&pool).await.unwrap();
        assert_eq!(count, 1, "recent row must survive");
    }
}
