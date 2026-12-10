// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The `roots.list` page read: registered sources, each root's last scan time
//! and its active flag, all from one read transaction.

use std::collections::HashMap;
use std::future::Future;

use domain_core::first_run::RegisterSourceResponse;
use sqlx::{SqliteConnection, SqlitePool};

use persistence_core::DbResult;

use super::source_state::list_active_flags_conn;
use super::sources::list_sources_conn;

/// Everything `roots.list` shows, read from one snapshot.
#[derive(Debug)]
pub struct RootsSnapshot {
    /// Registered sources, oldest first.
    pub sources: Vec<RegisterSourceResponse>,
    /// Latest `inbox_source_groups.last_scanned_at` per root id. A root with
    /// no source-group rows has never been scanned and is absent.
    pub last_scanned: HashMap<String, String>,
    /// `registered_sources.active` per source id.
    pub active_flags: HashMap<String, bool>,
}

/// The reads of [`read_roots_snapshot`], in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RootsRead {
    Sources,
    LastScanned,
}

/// Read the `roots.list` page in one read transaction, so a scan, a new root
/// or a disable committed between the reads cannot give a root another
/// moment's scan time or flag.
///
/// # Errors
/// Returns `persistence_core::DbError::Database` on query failure.
pub async fn read_roots_snapshot(pool: &SqlitePool) -> DbResult<RootsSnapshot> {
    read_roots_snapshot_with(pool, |_| async {}).await
}

/// [`read_roots_snapshot`] with a hook after each read but the last, so a
/// test can commit a writer between the reads.
pub(super) async fn read_roots_snapshot_with<F, Fut>(
    pool: &SqlitePool,
    mut after_read: F,
) -> DbResult<RootsSnapshot>
where
    F: FnMut(RootsRead) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tx = pool.begin().await?;
    let sources = list_sources_conn(&mut tx).await?;
    after_read(RootsRead::Sources).await;
    let last_scanned = last_scanned_by_root_conn(&mut tx).await?;
    after_read(RootsRead::LastScanned).await;
    let active_flags = list_active_flags_conn(&mut tx).await?;
    tx.commit().await?;
    Ok(RootsSnapshot { sources, last_scanned, active_flags })
}

/// Latest scan time per root, from the folders scan has recorded.
async fn last_scanned_by_root_conn(
    conn: &mut SqliteConnection,
) -> DbResult<HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT root_id, MAX(last_scanned_at) FROM inbox_source_groups GROUP BY root_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().collect())
}
