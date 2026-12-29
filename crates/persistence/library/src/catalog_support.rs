// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Catalog helpers shared across modules: the target page read, the
//! monotonic counters, the test read counters and the Activity page read.

use platevault_model::{Revision, TargetRecord};
use sqlx::sqlite::SqliteConnection;

use super::read_pages::read_target_page;
#[cfg(test)]
use super::read_pages::{operation_ids, scan_activity_rows};
use super::{revision, Catalog, Result};
#[cfg(test)]
use sqlx::Connection;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use uuid::Uuid;

impl Catalog {
    /// Saved targets in stable order for merged ranking with the seed index.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_targets(&self, offset: u32, limit: u32) -> Result<Vec<TargetRecord>> {
        let mut conn = self.reader().await?;
        read_target_page(&mut conn, offset, limit, || async {}).await
    }
}

pub async fn next_counter(conn: &mut SqliteConnection, key: &'static str) -> Result<Revision> {
    let value: i64 = sqlx::query_scalar(
        "UPDATE catalog_meta SET value = value + 1 WHERE key = ?1 RETURNING value",
    )
    .bind(key)
    .fetch_one(&mut *conn)
    .await?;
    revision(value)
}

#[cfg(test)]
thread_local! {
    pub static READS: std::cell::RefCell<HashMap<&'static str, usize>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Test-only count of the D16 and provisional reads issued on this thread.
#[cfg(test)]
pub fn count_read(name: &'static str) {
    READS.with(|reads| *reads.borrow_mut().entry(name).or_default() += 1);
}

#[cfg(not(test))]
pub const fn count_read(_name: &'static str) {}

// One read transaction for the whole Activity page: a scan's state, issues and
// reasons come from one snapshot, so a commit between the reads (an abort adding
// its note and failing the scan) cannot yield a row that never existed. `between`
// runs after each scan row is read; production passes a no-op.
#[cfg(test)]
#[allow(clippy::redundant_pub_crate)] // plain `pub` here would trip scripts/check-dead-callers.sh (test-only fn)
pub(crate) async fn read_activity_page<F, Fut>(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
    mut between: F,
) -> Result<Vec<platevault_model::ActivityOperation>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let ids = operation_ids(&mut tx, location_id, offset, limit).await?;
    let rows = scan_activity_rows(&mut tx, &ids, &mut between).await?;
    tx.commit().await?;
    Ok(rows)
}
