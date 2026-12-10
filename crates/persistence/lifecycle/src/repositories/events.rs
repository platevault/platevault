// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Durable event-bus table repository (migration `0003_events.sql`).
//!
//! Backs `audit::bus::EventBus` (publish/replay) and, in future, the log
//! panel readers (`log_stream::recent_entries` / `export_entries`,
//! `commands::log`) — hence the retention-gap and time-range read shapes
//! below, not just the two `EventBus::replay` variants.

use sqlx::{SqliteConnection, SqlitePool};

use persistence_core::DbResult;

/// One row from `events`, as read back (no `source` column — no reader needs
/// it today; writers pass `source` explicitly to `insert_event`).
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct EventRow {
    pub event_id: i64,
    pub topic: String,
    pub emitted_at: String,
    pub payload: String,
}

/// Append a durable event row. Returns the assigned `event_id`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn insert_event(
    pool: &SqlitePool,
    topic: &str,
    source: &str,
    emitted_at: &str,
    payload: &str,
) -> DbResult<i64> {
    let result =
        sqlx::query("INSERT INTO events (topic, source, emitted_at, payload) VALUES (?, ?, ?, ?)")
            .bind(topic)
            .bind(source)
            .bind(emitted_at)
            .bind(payload)
            .execute(pool)
            .await?;
    Ok(result.last_insert_rowid())
}

/// Append a durable event row on an existing connection (for use inside a
/// transaction). Returns the assigned `event_id`.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn insert_event_conn(
    conn: &mut SqliteConnection,
    topic: &str,
    source: &str,
    emitted_at: &str,
    payload: &str,
) -> DbResult<i64> {
    let result =
        sqlx::query("INSERT INTO events (topic, source, emitted_at, payload) VALUES (?, ?, ?, ?)")
            .bind(topic)
            .bind(source)
            .bind(emitted_at)
            .bind(payload)
            .execute(conn)
            .await?;
    Ok(result.last_insert_rowid())
}

/// Rows per multi-row INSERT: SQLite's 32766-parameter limit over 4 columns.
const EVENT_INSERT_BATCH_SIZE: usize = 32766 / 4;

/// Append many durable event rows in as few statements as the parameter limit
/// allows, on an existing connection (for use inside a transaction).
///
/// `rows` are `(topic, source, emitted_at, payload)`, matching
/// [`insert_event_conn`]'s argument order. Assigned `event_id`s are not
/// returned: a multi-row insert reports only the last rowid.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn insert_events_conn(
    conn: &mut SqliteConnection,
    rows: &[(&str, &str, &str, &str)],
) -> DbResult<()> {
    if rows.is_empty() {
        return Ok(());
    }
    for chunk in rows.chunks(EVENT_INSERT_BATCH_SIZE) {
        let placeholders = std::iter::repeat_n("(?,?,?,?)", chunk.len()).collect::<Vec<_>>();
        let sql = format!(
            "INSERT INTO events (topic, source, emitted_at, payload) VALUES {}",
            placeholders.join(",")
        );
        // AssertSqlSafe: only a generated placeholder list is interpolated;
        // every value is bound.
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for (topic, source, emitted_at, payload) in chunk {
            query = query.bind(*topic).bind(*source).bind(*emitted_at).bind(*payload);
        }
        query.execute(&mut *conn).await?;
    }
    Ok(())
}

/// List all events with `event_id > since_id`, oldest first.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn list_since(pool: &SqlitePool, since_id: i64) -> DbResult<Vec<EventRow>> {
    let rows = sqlx::query_as::<_, EventRow>(
        "SELECT event_id, topic, emitted_at, payload \
         FROM events WHERE event_id > ? ORDER BY event_id ASC",
    )
    .bind(since_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// List events on a single topic with `event_id > since_id`, oldest first.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn list_since_by_topic(
    pool: &SqlitePool,
    since_id: i64,
    topic: &str,
) -> DbResult<Vec<EventRow>> {
    let rows = sqlx::query_as::<_, EventRow>(
        "SELECT event_id, topic, emitted_at, payload \
         FROM events WHERE event_id > ? AND topic = ? ORDER BY event_id ASC",
    )
    .bind(since_id)
    .bind(topic)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Page size for bounded replay loops in durable-event subscribers.
pub const REPLAY_PAGE_SIZE: i64 = 500;

/// Like [`list_since_by_topic`] but limited to `limit` rows (ascending by
/// event_id). Use in subscriber replay loops to bound memory per iteration.
///
/// # Errors
/// Returns [`DbError::Database`] on query failure.
pub async fn list_since_by_topic_paged(
    pool: &SqlitePool,
    since_id: i64,
    topic: &str,
    limit: i64,
) -> DbResult<Vec<EventRow>> {
    let rows = sqlx::query_as::<_, EventRow>(
        "SELECT event_id, topic, emitted_at, payload \
         FROM events WHERE event_id > ? AND topic = ? ORDER BY event_id ASC LIMIT ?",
    )
    .bind(since_id)
    .bind(topic)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Most-recent `limit` events with `event_id > since_id`, newest first
/// (caller reverses for oldest-first display — mirrors the former
/// `log_stream::recent_entries` query shape).
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn list_recent_since(
    pool: &SqlitePool,
    since_id: i64,
    limit: i64,
) -> DbResult<Vec<EventRow>> {
    let rows = sqlx::query_as::<_, EventRow>(
        "SELECT event_id, topic, emitted_at, payload \
         FROM events WHERE event_id > ? ORDER BY event_id DESC LIMIT ?",
    )
    .bind(since_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Parse an RFC 3339 instant into UTC nanoseconds, so bounds and stored
/// `emitted_at` values compare by instant rather than by text. Writers emit a
/// variable-length fraction (`...:00Z`, `...:00.9Z`), which text order gets wrong.
fn instant_nanos(s: &str) -> Option<i128> {
    parse_instant(s).map(time::OffsetDateTime::unix_timestamp_nanos)
}

fn parse_instant(s: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
}

/// Ids of the `(event_id, emitted_at)` rows whose instant is in `[lo, hi)`
/// (UTC nanoseconds, either bound optional), in stream order. Rows are
/// checked one at a time as they arrive, so only the matching ids are held.
/// `on_check` sees each id as it is checked (a test hook; production passes
/// a no-op).
async fn matching_ids<S>(
    mut rows: S,
    lo: Option<i128>,
    hi: Option<i128>,
    mut on_check: impl FnMut(i64),
) -> DbResult<Vec<i64>>
where
    S: futures_util::Stream<Item = Result<(i64, String), sqlx::Error>> + Unpin,
{
    use futures_util::TryStreamExt;
    let mut kept = Vec::new();
    while let Some((id, emitted_at)) = rows.try_next().await? {
        on_check(id);
        let inside = (lo.is_none() && hi.is_none())
            || instant_nanos(&emitted_at)
                .is_some_and(|t| lo.is_none_or(|l| t >= l) && hi.is_none_or(|h| t < h));
        if inside {
            kept.push(id);
        }
    }
    Ok(kept)
}

/// Ids fetched per full-row query; well under SQLite's bound-parameter limit.
const RANGE_FETCH_BATCH: usize = 500;

/// List events whose `emitted_at` falls in `[since, until)` (either bound
/// optional), oldest first. Bounds and rows are compared as instants, so
/// stored stamps with any offset or fraction length match correctly.
///
/// One read transaction (one SQLite snapshot) does two passes: it streams only
/// `event_id` and `emitted_at` in `event_id` order through the exact check,
/// then fetches topic and payload for the matching ids in batches. A row
/// outside the window is never decoded past its stamp, so its payload costs
/// neither memory nor a decode error; a matching row still decodes in full
/// and its errors still fail the call. No SQL text prefilter: text order
/// cannot compare instants stored with different offsets.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure, and
/// `NotFound` (invalid state) when a bound is not an RFC 3339 instant.
pub async fn list_by_emitted_at_range(
    pool: &SqlitePool,
    since: Option<&str>,
    until: Option<&str>,
) -> DbResult<Vec<EventRow>> {
    list_by_emitted_at_range_observed(pool, since, until, |_| {}).await
}

async fn list_by_emitted_at_range_observed(
    pool: &SqlitePool,
    since: Option<&str>,
    until: Option<&str>,
    on_check: impl FnMut(i64),
) -> DbResult<Vec<EventRow>> {
    let bound = |b: Option<&str>| -> DbResult<Option<i128>> {
        b.map(|v| {
            instant_nanos(v).ok_or_else(|| {
                persistence_core::DbError::invalid_state(format!("invalid time bound: {v}"))
            })
        })
        .transpose()
    };
    let (lo, hi) = (bound(since)?, bound(until)?);
    let mut tx = pool.begin().await?;
    let stamps = sqlx::query_as::<_, (i64, String)>(
        "SELECT event_id, emitted_at FROM events ORDER BY event_id ASC",
    )
    .fetch(&mut *tx);
    let ids = matching_ids(stamps, lo, hi, on_check).await?;
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(RANGE_FETCH_BATCH) {
        let mut builder = sqlx::QueryBuilder::new(
            "SELECT event_id, topic, emitted_at, payload FROM events WHERE event_id IN (",
        );
        let mut separated = builder.separated(", ");
        for id in chunk {
            separated.push_bind(*id);
        }
        separated.push_unseparated(") ORDER BY event_id ASC");
        out.extend(builder.build_query_as::<EventRow>().fetch_all(&mut *tx).await?);
    }
    tx.commit().await?;
    Ok(out)
}

/// Exclusive cursor that replays at most the newest `window` rows.
///
/// Callers pass the result to [`list_since`]. With `window` rows or fewer in the
/// table the cursor is `0`, which replays the whole table.
///
/// A live subscriber seeds its cursor with this rather than the table's maximum
/// `event_id` so rows committed before it started are still delivered, bounded
/// so a long history cannot be replayed in full on every launch.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn rewound_cursor(pool: &SqlitePool, window: i64) -> DbResult<i64> {
    let cursor: Option<i64> =
        sqlx::query_scalar("SELECT event_id FROM events ORDER BY event_id DESC LIMIT 1 OFFSET ?")
            .bind(window)
            .fetch_optional(pool)
            .await?;
    Ok(cursor.unwrap_or(0))
}

/// Smallest retained `event_id`, or `None` if the table is empty. Used to
/// detect a retention/eviction gap between a caller's cursor and the oldest
/// row still on disk.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn min_event_id(pool: &SqlitePool) -> DbResult<Option<i64>> {
    let min_id: Option<i64> =
        sqlx::query_scalar("SELECT MIN(event_id) FROM events").fetch_one(pool).await?;
    Ok(min_id)
}

/// Total number of rows in the `events` table.  Used for monitoring and to
/// decide whether a prune pass is warranted.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
#[allow(dead_code)] // retention pruner will call this; no production caller yet
pub(crate) async fn count_events(pool: &SqlitePool) -> DbResult<i64> {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM events").fetch_one(pool).await?;
    Ok(count)
}

/// Delete events older than `older_than_iso` (exclusive upper-bound on
/// `emitted_at`).
///
/// # Replay-watermark safety
///
/// All in-process event-bus subscribers that replay from the durable table
/// start their cursor at 0 on first lag, then advance it as they process
/// rows.  There is currently no persistent cursor registry, so the pruner
/// cannot know the exact per-subscriber watermark.  The caller is expected
/// to pass an `older_than_iso` that is conservatively far enough in the past
/// that no live subscriber cursor can still be behind it:
///
/// - The default retention window (90 days) exceeds any realistic lag window
///   on a desktop application, so in practice every subscriber has already
///   processed events older than the cutoff.
/// - Hooks are unconditionally idempotent (research.md §6.1), so replaying
///   a pruned range a second time after a prune is safe — the worst outcome
///   is a no-op re-dispatch.
/// - kyo7.100 will add cursor advancement on live events; once that lands the
///   replay window on a healthy app will shrink further, making the 90-day
///   floor even more conservative.
///
/// Returns the number of rows deleted.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn prune_events_older_than(pool: &SqlitePool, older_than_iso: &str) -> DbResult<u64> {
    let result = sqlx::query("DELETE FROM events WHERE emitted_at < ?")
        .bind(older_than_iso)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use sqlx::SqlitePool;

    use super::{
        count_events, insert_event, list_by_emitted_at_range, list_recent_since, list_since,
        list_since_by_topic, list_since_by_topic_paged, min_event_id, prune_events_older_than,
        rewound_cursor,
    };

    async fn setup() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.expect("in-memory pool");
        sqlx::query(
            "CREATE TABLE events (\
             event_id INTEGER PRIMARY KEY AUTOINCREMENT,\
             topic TEXT NOT NULL,\
             source TEXT NOT NULL,\
             emitted_at TEXT NOT NULL,\
             payload TEXT NOT NULL)",
        )
        .execute(&pool)
        .await
        .expect("create events table");
        pool
    }

    #[tokio::test]
    async fn insert_and_list_since_round_trips() {
        let pool = setup().await;
        let id1 = insert_event(&pool, "t.a", "system", "2026-01-01T00:00:00Z", "{}")
            .await
            .expect("insert 1");
        insert_event(&pool, "t.b", "system", "2026-01-01T00:00:01Z", "{}").await.expect("insert 2");

        let all = list_since(&pool, 0).await.expect("list_since");
        assert_eq!(all.len(), 2);

        let after_first = list_since(&pool, id1).await.expect("list_since cursor");
        assert_eq!(after_first.len(), 1);
        assert_eq!(after_first[0].topic, "t.b");
    }

    #[tokio::test]
    async fn list_since_by_topic_filters() {
        let pool = setup().await;
        insert_event(&pool, "t.a", "system", "2026-01-01T00:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.b", "system", "2026-01-01T00:00:01Z", "{}").await.unwrap();

        let filtered = list_since_by_topic(&pool, 0, "t.b").await.expect("list_since_by_topic");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].topic, "t.b");
    }

    #[tokio::test]
    async fn list_recent_since_orders_newest_first() {
        let pool = setup().await;
        for i in 0..3 {
            insert_event(&pool, "t.a", "system", &format!("2026-01-01T00:00:0{i}Z"), "{}")
                .await
                .unwrap();
        }

        let recent = list_recent_since(&pool, 0, 2).await.expect("list_recent_since");
        assert_eq!(recent.len(), 2);
        assert!(recent[0].event_id > recent[1].event_id);
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_bounds() {
        let pool = setup().await;
        insert_event(&pool, "t.a", "system", "2026-01-01T00:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-02T00:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-03T00:00:00Z", "{}").await.unwrap();

        let all = list_by_emitted_at_range(&pool, None, None).await.expect("no bounds");
        assert_eq!(all.len(), 3);

        let lower = list_by_emitted_at_range(&pool, Some("2026-01-02T00:00:00Z"), None)
            .await
            .expect("lower bound");
        assert_eq!(lower.len(), 2);

        let upper = list_by_emitted_at_range(&pool, None, Some("2026-01-02T00:00:00Z"))
            .await
            .expect("upper bound");
        assert_eq!(upper.len(), 1);

        let both = list_by_emitted_at_range(
            &pool,
            Some("2026-01-02T00:00:00Z"),
            Some("2026-01-03T00:00:00Z"),
        )
        .await
        .expect("both bounds");
        assert_eq!(both.len(), 1);
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_compares_instants_not_text() {
        let pool = setup().await;
        // Both writer formats for the same second: whole-second and fractional.
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00.9Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:01Z", "{}").await.unwrap();

        // since = the second: text order drops ".9Z" ('.' < 'Z'); instants keep it.
        let since =
            list_by_emitted_at_range(&pool, Some("2026-01-01T12:00:00Z"), None).await.unwrap();
        assert_eq!(since.len(), 3);

        // until = the second: nothing at or after it.
        let until =
            list_by_emitted_at_range(&pool, None, Some("2026-01-01T12:00:00Z")).await.unwrap();
        assert!(until.is_empty());

        // [00Z, 00.95Z) holds exactly the first two rows.
        let both = list_by_emitted_at_range(
            &pool,
            Some("2026-01-01T12:00:00Z"),
            Some("2026-01-01T12:00:00.95Z"),
        )
        .await
        .unwrap();
        assert_eq!(both.len(), 2);

        // Offsets are instants too.
        let off =
            list_by_emitted_at_range(&pool, Some("2026-01-01T13:00:01+01:00"), None).await.unwrap();
        assert_eq!(off.len(), 1);

        assert!(list_by_emitted_at_range(&pool, Some("garbage"), None).await.is_err());
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_keeps_plan_apply_micros_and_neighbours() {
        let pool = setup().await;
        // Plan-apply writes a fixed six-digit fraction.
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00.123455Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00.123456Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00.123457Z", "{}").await.unwrap();
        let one = list_by_emitted_at_range(
            &pool,
            Some("2026-01-01T13:00:00.123456+01:00"),
            Some("2026-01-01T12:00:00.123457Z"),
        )
        .await
        .unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].emitted_at, "2026-01-01T12:00:00.123456Z");
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_matches_rows_stored_with_offsets() {
        let pool = setup().await;
        insert_event(&pool, "t.a", "system", "2026-01-01T11:59:59.999999999Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00.000000001Z", "{}").await.unwrap();
        // Far from the window in UTC text order, but not as instants.
        insert_event(&pool, "t.a", "system", "2026-01-01T10:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T14:00:00Z", "{}").await.unwrap();
        // The same instant as row 2, stored with +01:00 and -01:00.
        insert_event(&pool, "t.a", "system", "2026-01-01T13:00:00+01:00", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-01T11:00:00-01:00", "{}").await.unwrap();

        let got = list_by_emitted_at_range(
            &pool,
            Some("2026-01-01T12:00:00Z"),
            Some("2026-01-01T12:00:00.000000001Z"),
        )
        .await
        .unwrap();
        let ids: Vec<i64> = got.iter().map(|r| r.event_id).collect();
        assert_eq!(ids, [2, 6, 7]);
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_accepts_a_year_9999_local_bound() {
        let pool = setup().await;
        insert_event(&pool, "t.a", "system", "2026-01-01T12:00:00Z", "{}").await.unwrap();
        // In UTC this bound is in year 10000: it must not panic.
        let bound = "9999-12-31T23:59:59-01:00";
        assert!(list_by_emitted_at_range(&pool, Some(bound), None).await.unwrap().is_empty());
        assert_eq!(list_by_emitted_at_range(&pool, None, Some(bound)).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_holds_only_the_matches() {
        let pool = setup().await;
        // A large unrelated history on both sides of a two-row window.
        for h in 0..24 {
            for m in 0..20 {
                let before = format!("2026-01-01T{h:02}:{m:02}:00.5Z");
                let after = format!("2026-01-03T{h:02}:{m:02}:00Z");
                insert_event(&pool, "t.a", "system", &before, "{}").await.unwrap();
                insert_event(&pool, "t.a", "system", &after, "{}").await.unwrap();
            }
        }
        insert_event(&pool, "t.a", "system", "2026-01-02T00:00:00.9Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-02T01:00:00.7+01:00", "{}").await.unwrap();

        // The production path checks every row once, in event_id order, and
        // returns only the two matches.
        let mut checked = Vec::new();
        let got = super::list_by_emitted_at_range_observed(
            &pool,
            Some("2026-01-02T00:00:00.5Z"),
            Some("2026-01-02T00:00:01Z"),
            |id| checked.push(id),
        )
        .await
        .unwrap();
        assert_eq!(checked, (1..=962).collect::<Vec<i64>>());
        assert_eq!(got.iter().map(|r| r.event_id).collect::<Vec<_>>(), [961, 962]);
    }

    #[tokio::test]
    async fn matching_ids_checks_each_row_before_pulling_the_next() {
        use std::cell::RefCell;
        // Log every pull from the stream and every check. A helper that
        // buffered the stream first would log all pulls before any check.
        let log = RefCell::new(Vec::new());
        let rows = futures_util::stream::iter(
            (1..=4_i64).map(|id| Ok::<_, sqlx::Error>((id, format!("2026-01-01T12:00:0{id}Z")))),
        );
        let pulled = futures_util::StreamExt::inspect(rows, |r| {
            log.borrow_mut().push(format!("pull {}", r.as_ref().unwrap().0));
        });
        let lo = super::instant_nanos("2026-01-01T12:00:02Z");
        let hi = super::instant_nanos("2026-01-01T12:00:04Z");
        let ids = super::matching_ids(pulled, lo, hi, |id| {
            log.borrow_mut().push(format!("check {id}"));
        })
        .await
        .unwrap();
        assert_eq!(ids, [2, 3]);
        let want: Vec<String> =
            (1..=4).flat_map(|i| [format!("pull {i}"), format!("check {i}")]).collect();
        assert_eq!(log.into_inner(), want);
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_skips_an_unreadable_payload_outside_the_window() {
        let pool = setup().await;
        // Row 1: a BLOB payload, which an EventRow cannot decode as text.
        sqlx::query(
            "INSERT INTO events (topic, source, emitted_at, payload) \
             VALUES ('t.a', 'system', '2026-01-01T00:00:00Z', X'7B7D')",
        )
        .execute(&pool)
        .await
        .unwrap();
        insert_event(&pool, "t.b", "system", "2026-01-02T00:00:00Z", "{\"k\":1}").await.unwrap();
        let got = list_by_emitted_at_range(&pool, Some("2026-01-02T00:00:00Z"), None)
            .await
            .expect("payload outside the window is never decoded");
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].event_id, got[0].topic.as_str(), got[0].payload.as_str()),
            (2, "t.b", "{\"k\":1}")
        );
        // The same BLOB inside the window still fails: nothing is suppressed.
        assert!(list_by_emitted_at_range(&pool, None, None).await.is_err());
        assert!(list_by_emitted_at_range(&pool, None, Some("2026-01-01T00:00:01Z")).await.is_err());
    }

    #[tokio::test]
    async fn list_by_emitted_at_range_keeps_order_across_fetch_batches() {
        let pool = setup().await;
        let n = super::RANGE_FETCH_BATCH * 2 + 3;
        for i in 0..n {
            // Alternate in and out of the window; out-of-window rows are older.
            let stamp = if i % 2 == 0 { "2026-01-02T00:00:00Z" } else { "2026-01-01T00:00:00Z" };
            insert_event(&pool, "t.a", "system", stamp, &format!("{{\"i\":{i}}}")).await.unwrap();
        }
        let got =
            list_by_emitted_at_range(&pool, Some("2026-01-02T00:00:00Z"), None).await.unwrap();
        let want: Vec<i64> = (1..=i64::try_from(n).unwrap()).step_by(2).collect();
        assert_eq!(got.iter().map(|r| r.event_id).collect::<Vec<_>>(), want);
        assert!(got.iter().zip(&want).all(|(r, id)| r.payload == format!("{{\"i\":{}}}", id - 1)));
    }

    #[tokio::test]
    async fn rewound_cursor_bounds_the_replay_to_the_window() {
        let pool = setup().await;
        assert_eq!(rewound_cursor(&pool, 2).await.expect("empty table"), 0);

        for i in 0..5 {
            insert_event(&pool, "t.a", "system", &format!("2026-01-01T00:00:0{i}Z"), "{}")
                .await
                .unwrap();
        }

        // Window larger than the table replays everything.
        assert_eq!(rewound_cursor(&pool, 10).await.expect("wide window"), 0);

        // A window of 2 leaves ids 1..=3 behind the cursor and replays 4 and 5,
        // where seeding the cursor at the table maximum would replay nothing.
        let cursor = rewound_cursor(&pool, 2).await.expect("narrow window");
        assert_eq!(cursor, 3);
        assert_eq!(list_since(&pool, cursor).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn min_event_id_empty_is_none() {
        let pool = setup().await;
        assert_eq!(min_event_id(&pool).await.expect("min_event_id"), None);

        insert_event(&pool, "t.a", "system", "2026-01-01T00:00:00Z", "{}").await.unwrap();
        assert_eq!(min_event_id(&pool).await.expect("min_event_id"), Some(1));
    }

    #[tokio::test]
    async fn count_events_empty_is_zero() {
        let pool = setup().await;
        assert_eq!(count_events(&pool).await.expect("count"), 0);
    }

    #[tokio::test]
    async fn count_events_after_inserts() {
        let pool = setup().await;
        for i in 0..5 {
            insert_event(&pool, "t.a", "system", &format!("2026-01-0{}T00:00:00Z", i + 1), "{}")
                .await
                .unwrap();
        }
        assert_eq!(count_events(&pool).await.expect("count"), 5);
    }

    #[tokio::test]
    async fn prune_removes_older_rows_and_keeps_newer() {
        let pool = setup().await;
        // Insert three events on separate days.
        insert_event(&pool, "t.a", "system", "2026-01-01T00:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-02T00:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-03T00:00:00Z", "{}").await.unwrap();

        // Prune rows older than 2026-01-03 (exclusive upper bound).
        let deleted = prune_events_older_than(&pool, "2026-01-03T00:00:00Z").await.expect("prune");
        assert_eq!(deleted, 2, "two rows are older than the cutoff");

        let remaining = list_since(&pool, 0).await.expect("list_since");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].emitted_at, "2026-01-03T00:00:00Z");
    }

    #[tokio::test]
    async fn prune_all_rows_leaves_empty_table() {
        let pool = setup().await;
        insert_event(&pool, "t.a", "system", "2026-01-01T00:00:00Z", "{}").await.unwrap();
        insert_event(&pool, "t.a", "system", "2026-01-02T00:00:00Z", "{}").await.unwrap();

        let deleted =
            prune_events_older_than(&pool, "2099-01-01T00:00:00Z").await.expect("prune all");
        assert_eq!(deleted, 2);
        assert_eq!(count_events(&pool).await.expect("count"), 0);
    }

    #[tokio::test]
    async fn prune_empty_table_is_noop() {
        let pool = setup().await;
        let deleted =
            prune_events_older_than(&pool, "2026-01-01T00:00:00Z").await.expect("prune empty");
        assert_eq!(deleted, 0);
    }

    #[tokio::test]
    async fn list_since_by_topic_paged_respects_limit() {
        let pool = setup().await;
        for i in 0..5 {
            insert_event(&pool, "t.a", "system", &format!("2026-01-01T00:00:0{i}Z"), "{}")
                .await
                .unwrap();
        }
        let page = list_since_by_topic_paged(&pool, 0, "t.a", 3).await.expect("paged");
        assert_eq!(page.len(), 3, "limit=3 must return at most 3 rows");
        assert!(page[0].event_id < page[2].event_id, "ascending order");
    }
}
