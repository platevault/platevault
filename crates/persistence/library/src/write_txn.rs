// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The one write transaction on the catalog writer, and its test-fence mark.

use sqlx::SqliteConnection;
use tokio::sync::MutexGuard;

use crate::Result;

/// One write transaction on the writer (063 FR-029): it holds the writer for
/// its whole life, and [`Self::commit`] takes it by value, so no statement can
/// run on the handle after the commit. Dropped open, it queues a rollback.
///
/// A statement on the handle after the commit does not compile:
///
/// ```compile_fail,E0382
/// async fn late(mut txn: persistence_library::WriteTxn<'_>) {
///     txn.commit().await.unwrap();
///     let _ = sqlx::query("SELECT 1").execute(txn.conn()).await;
/// }
/// ```
///
/// while the same statement before it does:
///
/// ```no_run
/// async fn early(mut txn: persistence_library::WriteTxn<'_>) {
///     let _ = sqlx::query("SELECT 1").execute(txn.conn()).await;
///     txn.commit().await.unwrap();
/// }
/// ```
#[doc(hidden)]
pub struct WriteTxn<'a> {
    writer: Option<MutexGuard<'a, SqliteConnection>>,
}

impl<'a> WriteTxn<'a> {
    /// `BEGIN IMMEDIATE` on `writer`.
    pub(crate) async fn begin(mut writer: MutexGuard<'a, SqliteConnection>) -> Result<Self> {
        use sqlx::SqlSafeStr as _;
        use sqlx_core::transaction::TransactionManager as _;
        sqlx::sqlite::SqliteTransactionManager::begin(
            &mut writer,
            Some("BEGIN IMMEDIATE".into_sql_str()),
        )
        .await?;
        Ok(Self { writer: Some(writer) })
    }

    /// The connection the transaction runs on.
    ///
    /// # Panics
    /// Never: only [`Self::commit`] takes the writer, and it consumes `self`.
    pub fn conn(&mut self) -> &mut SqliteConnection {
        self.writer.as_mut().expect("a write transaction holds its writer until commit")
    }

    /// `COMMIT`, then release the writer.
    ///
    /// # Errors
    /// `PersistenceFailure` when the commit fails; the transaction is then rolled back.
    ///
    /// # Panics
    /// Never, as [`Self::conn`].
    pub async fn commit(mut self) -> Result<()> {
        use sqlx_core::transaction::TransactionManager as _;
        // The writer stays held until COMMIT is acknowledged: a failed or
        // cancelled commit then queues its rollback on drop, as sqlx's own
        // `Transaction` does.
        sqlx::sqlite::SqliteTransactionManager::commit(self.conn()).await?;
        drop(self.writer.take());
        committed_for_test();
        Ok(())
    }

    /// [`Self::commit`], answering `value` once committed.
    ///
    /// # Errors
    /// As [`Self::commit`].
    pub async fn commit_with<T>(self, value: T) -> Result<T> {
        self.commit().await?;
        Ok(value)
    }
}

impl Drop for WriteTxn<'_> {
    fn drop(&mut self) {
        use sqlx_core::transaction::TransactionManager as _;
        if let Some(writer) = self.writer.as_mut() {
            sqlx::sqlite::SqliteTransactionManager::start_rollback(writer);
        }
    }
}

/// Marks a commit of [`write_txn!`] or [`audited_txn!`] for the test fence
/// [`Catalog::fence_after_commit_for_test`]; nothing without `test-counters`.
#[doc(hidden)]
#[inline]
pub fn committed_for_test() {
    #[cfg(feature = "test-counters")]
    crate::test_pauses::committed();
}
