// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library's first-run setup state (064 LIB-FR-01, LIB-FR-27; J18,
//! J40 S1): not started while no row is recorded, then finished or deferred
//! as the user last left setup. Leaving setup is one write transaction that
//! moves the state forward only ([`SetupState::after`]).

use platevault_model::{LibraryError, SetupExit, SetupLeft, SetupState};
use sqlx::sqlite::SqliteConnection;
use sqlx::Connection;

use super::{now, Catalog, Result};

/// The setup row's id: there is one at most.
const SETUP_ROW: i64 = 1;

impl Catalog {
    /// Where this library stands with first-run setup.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a recorded state it
    /// does not know.
    pub async fn setup_state(&self) -> Result<SetupState> {
        let mut conn = self.reader().await?;
        read_setup_state(&mut conn).await
    }

    /// Record that the user left setup by `exit`; returns the new state and
    /// whether this was the first exit, both read in the write transaction.
    ///
    /// # Errors
    /// `InvalidInput` when finishing with no active Captures location;
    /// `PersistenceFailure` when the catalog can't be read or written.
    pub async fn leave_setup(&self, exit: SetupExit) -> Result<SetupLeft> {
        let left = write_txn!(self, |conn| {
            let before = read_setup_state(conn).await?;
            // LIB-FR-01: Finish needs a Captures location to read; Set up later
            // never does. A finished setup stays finished (see `after`).
            if exit == SetupExit::Finish && before != SetupState::Finished {
                let captures: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM locations \
                     WHERE role = 'captures' AND lifecycle = 'active'",
                )
                .fetch_one(&mut *conn)
                .await?;
                if captures == 0 {
                    return Err(LibraryError::InvalidInput(
                        "finishing setup needs an active Captures location".into(),
                    ));
                }
            }
            let state = before.after(exit);
            let stored = match state {
                SetupState::Finished => "finished",
                SetupState::Deferred => "deferred",
                SetupState::NotStarted => unreachable!("leaving setup always records an exit"),
            };
            sqlx::query(
                "INSERT INTO library_setup (id, state, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (id) DO UPDATE SET state = excluded.state, \
                 updated_at = excluded.updated_at",
            )
            .bind(SETUP_ROW)
            .bind(stored)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            SetupLeft { state, first_exit: before == SetupState::NotStarted }
        });
        Ok(left)
    }
}

async fn read_setup_state(conn: &mut SqliteConnection) -> Result<SetupState> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT state FROM library_setup WHERE id = ?1")
            .bind(SETUP_ROW)
            .fetch_optional(&mut *conn)
            .await?;
    match stored.as_deref() {
        None => Ok(SetupState::NotStarted),
        Some("finished") => Ok(SetupState::Finished),
        Some("deferred") => Ok(SetupState::Deferred),
        Some(other) => {
            Err(LibraryError::PersistenceFailure(format!("unknown recorded setup state {other:?}")))
        }
    }
}
