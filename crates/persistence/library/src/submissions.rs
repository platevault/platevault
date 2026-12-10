// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Submission ids for retried equipment and rig writes (spec 072
//! PLAN-EQ-FR-06). A caller mints one id per user submit and sends it again
//! on every retry of that submit. The write records the id, its command, its
//! request and its result in the same transaction as the change, so a save
//! that committed but whose reply was lost is never applied twice: the retry
//! returns the recorded result and writes nothing, whatever other writers
//! changed since. An id sent again with another command or request is
//! refused.

use serde::de::DeserializeOwned;
use serde::Serialize;
use sqlx::sqlite::SqliteConnection;
use uuid::Uuid;

use platevault_model::LibraryError;

use crate::{from_json, now, to_json, Result};

/// One user submit of a write: its caller-minted id, the command and the
/// request as sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submission {
    pub id: Uuid,
    pub command: String,
    /// The request as JSON, compared whole on a replay.
    pub request: String,
}

impl Submission {
    /// The submission `id` of `command` with `request`.
    ///
    /// # Errors
    /// `InvalidInput` for a request that cannot be written as JSON.
    pub fn new<R: Serialize>(id: Uuid, command: &str, request: &R) -> Result<Self> {
        Ok(Self { id, command: command.to_owned(), request: to_json(request)? })
    }
}

/// The result `submission` recorded when it committed, or `None` for a new
/// submission.
///
/// # Errors
/// `InvalidInput` for an id recorded with another command or request.
pub async fn replayed<T: DeserializeOwned>(
    conn: &mut SqliteConnection,
    submission: Option<&Submission>,
) -> Result<Option<T>> {
    let Some(submission) = submission else { return Ok(None) };
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT command, request, result FROM equipment_submissions WHERE id = ?1")
            .bind(submission.id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let Some((command, request, result)) = row else { return Ok(None) };
    if command != submission.command || request != submission.request {
        return Err(LibraryError::InvalidInput(format!(
            "submission {} was already used for another request",
            submission.id
        )));
    }
    Ok(Some(from_json(&result)?))
}

/// Record `submission` with its `result`, in the write's own transaction.
///
/// # Errors
/// `PersistenceFailure` when the row cannot be written.
pub async fn record<T: Serialize>(
    conn: &mut SqliteConnection,
    submission: Option<&Submission>,
    result: &T,
) -> Result<()> {
    let Some(submission) = submission else { return Ok(()) };
    sqlx::query(
        "INSERT INTO equipment_submissions (id, command, request, result, recorded_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(submission.id.to_string())
    .bind(&submission.command)
    .bind(&submission.request)
    .bind(to_json(result)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
