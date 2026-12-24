// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The reader pool, sized and bounded so an interactive read never freezes the UI
//! (F-17, astro_plan-a6mdf).
//!
//! WAL readers never wait for the writer, so a scan's writes cannot block a read.
//! What a read can wait for is another read: a page fires a dozen slow reads
//! (sessions, issues, calibration), and each holds a connection for as long as the
//! host takes to run it. On a loaded host that is seconds, and a cheap read such
//! as `list_locations` queued behind them in the pool. Two bounds follow:
//!
//! - enough connections that a page's slow reads do not fill the pool. They are
//!   opened on demand and a read is CPU-bound, so extra connections time-share
//!   with the slow reads instead of queueing behind them;
//! - a read that still cannot start or finish fails with an error after
//!   [`READ_WAIT`] instead of freezing for the 30 s sqlx default or the 10 s
//!   writer busy timeout.
//!
//! shortcut: sized from the in-flight reads one page fires; revisit if a view
//! fires more than [`READER_CONNECTIONS`] slow reads at once.

use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::Result;

/// Slow reads one page can have in flight, plus room for the cheap ones.
const READER_CONNECTIONS: u32 = 16;

/// The longest a read waits for a pooled connection or for `SQLite`'s lock.
const READ_WAIT: Duration = Duration::from_secs(5);

/// Open the read-only pool for `options`.
pub async fn connect(options: SqliteConnectOptions) -> Result<SqlitePool> {
    Ok(SqlitePoolOptions::new()
        .max_connections(READER_CONNECTIONS)
        .acquire_timeout(READ_WAIT)
        .connect_with(options.read_only(true).busy_timeout(READ_WAIT))
        .await?)
}
