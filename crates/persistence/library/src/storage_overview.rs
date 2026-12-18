// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Storage overview reads (spec 071 STO-FR-11, D16): the library-wide
//! content-identity duplicate copies and the verified transfers, each with
//! the archive it carries. Every query here only reads; none records an
//! operation or changes a decision.

use std::collections::HashMap;

use platevault_model::{Availability, LibraryError, NativePath, StorageOperation};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, Row, SqliteConnection};
use uuid::Uuid;

use super::storage::load_operation;
use super::{from_text, parse_uuid, path_from_key, to_json, Catalog, Result};

/// One live physical copy that shares its SHA-256 with another live copy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DuplicateCopy {
    pub sha256: String,
    pub asset_id: Uuid,
    pub location_id: Uuid,
    /// The copy's path below its location's root.
    pub relative_path: NativePath,
    pub size_bytes: u64,
    pub availability: Availability,
}

/// The copies a duplicate candidate can name: live (never Trashed), in an
/// active location, hashed, and not recorded Missing.
macro_rules! copies_cte {
    () => {
        "WITH copies AS ( \
             SELECT a.id, a.location_id, a.path_key, a.size_bytes, a.availability, \
                    a.content_sha256, l.created_at AS location_created_at \
             FROM live_assets a JOIN locations l ON l.id = a.location_id \
             WHERE l.lifecycle = 'active' AND a.content_sha256 IS NOT NULL \
               AND a.availability NOT IN ('missing', 'retired') \
         ) "
    };
}

const DUPLICATE_COPIES: &str = concat!(
    copies_cte!(),
    "SELECT * FROM copies WHERE content_sha256 IN ( \
         SELECT content_sha256 FROM copies GROUP BY content_sha256 HAVING COUNT(*) > 1 \
     ) \
     ORDER BY content_sha256, location_created_at, location_id, path_key"
);

/// The same copies, narrowed to the digests a live copy of the session bound
/// as `?1` holds (LIB-FR-22): the copies its Duplicates review lists, every
/// copy of each digest wherever it lives, in `DUPLICATE_COPIES`' order.
const SESSION_DUPLICATE_COPIES: &str = concat!(
    copies_cte!(),
    "SELECT * FROM copies WHERE content_sha256 IN ( \
         SELECT c.content_sha256 FROM copies c \
         JOIN session_members m ON m.asset_id = c.id WHERE m.session_id = ?1 \
     ) AND content_sha256 IN ( \
         SELECT content_sha256 FROM copies GROUP BY content_sha256 HAVING COUNT(*) > 1 \
     ) \
     ORDER BY content_sha256, location_created_at, location_id, path_key"
);

/// Per session of `?1` (a JSON array of ids): over the distinct digests of its
/// own frames that are themselves eligible copies, the copies beyond one and
/// their bytes, on the [`DUPLICATE_COPIES`] basis (LIB-FR-22). A Missing or
/// Retired frame never takes a badge from another session's copies. A session
/// with none has no row.
const SESSION_DUPLICATES: &str = concat!(
    copies_cte!(),
    ", held AS ( \
         SELECT content_sha256, COUNT(*) - 1 AS extra, MAX(size_bytes) AS size_bytes \
         FROM copies GROUP BY content_sha256 HAVING COUNT(*) > 1 \
     ), frames AS ( \
         SELECT DISTINCT m.session_id, c.content_sha256 FROM session_members m \
         JOIN copies c ON c.id = m.asset_id \
         WHERE m.session_id IN (SELECT value FROM json_each(?1)) \
     ) \
     SELECT f.session_id, SUM(h.extra) AS copies, SUM(h.extra * h.size_bytes) AS bytes \
     FROM frames f JOIN held h ON h.content_sha256 = f.content_sha256 \
     GROUP BY f.session_id"
);

/// A session's extra copies (LIB-FR-22): every copy of its frames beyond one,
/// and their bytes. Read on the Sessions rows; nothing here moves a file.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionDuplicates {
    pub copies: u64,
    pub bytes: u64,
}

/// [`SESSION_DUPLICATES`] for `sessions`, keyed by session id.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
pub async fn session_duplicates(
    conn: &mut SqliteConnection,
    sessions: &[Uuid],
) -> Result<HashMap<Uuid, SessionDuplicates>> {
    if sessions.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = to_json(&sessions.iter().map(Uuid::to_string).collect::<Vec<_>>())?;
    let rows = sqlx::query(SESSION_DUPLICATES).bind(ids).fetch_all(&mut *conn).await?;
    let count = |row: &sqlx::sqlite::SqliteRow, column: &str| -> Result<u64> {
        let value: i64 = row.try_get(column)?;
        u64::try_from(value).map_err(|_| {
            LibraryError::PersistenceFailure(format!("corrupt duplicate {column} {value}"))
        })
    };
    rows.iter()
        .map(|row| {
            let id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            Ok((
                id,
                SessionDuplicates { copies: count(row, "copies")?, bytes: count(row, "bytes")? },
            ))
        })
        .collect()
}

fn duplicate_copy(row: &sqlx::sqlite::SqliteRow) -> Result<DuplicateCopy> {
    let size: i64 = row.try_get("size_bytes")?;
    Ok(DuplicateCopy {
        sha256: row.try_get("content_sha256")?,
        asset_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        relative_path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
        size_bytes: u64::try_from(size)
            .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt asset size {size}")))?,
        availability: from_text(&row.try_get::<String, _>("availability")?)?,
    })
}

/// A verified transfer with the archive it carries, if it is one.
#[derive(Clone, Debug)]
pub struct VerifiedTransfer {
    pub operation: StorageOperation,
    pub archive: Option<ArchiveOwner>,
}

/// Whose archive a transfer is (STO-FR-06, STO-FR-13).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ArchiveOwner {
    /// A Project's Wrap up archive.
    Project { project_id: Uuid, project_name: String },
    /// Sessions > Archive, which no Project runs.
    Sessions,
}

impl Catalog {
    /// Every live copy whose SHA-256 another live copy shares, grouped by
    /// digest. Trashed copies, copies of retired locations and copies
    /// recorded Missing are never listed (LIB-FR-18, D16).
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn live_duplicate_copies(&self) -> Result<Vec<DuplicateCopy>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(DUPLICATE_COPIES).fetch_all(&mut *conn).await?;
        rows.iter().map(duplicate_copy).collect()
    }

    /// The verified duplicate copies of one session (LIB-FR-22): for each
    /// SHA-256 a live copy of the session holds and another live copy
    /// shares, every such copy, in or out of the session, under the rule
    /// `live_duplicate_copies` and the session counts use. Reads only.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `PersistenceFailure` when the
    /// catalog cannot be read.
    pub async fn session_duplicate_copies(&self, session_id: Uuid) -> Result<Vec<DuplicateCopy>> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        super::load_session_row(&mut tx, session_id).await?;
        let rows = sqlx::query(SESSION_DUPLICATE_COPIES)
            .bind(session_id.to_string())
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        rows.iter().map(duplicate_copy).collect()
    }

    /// Every verified transfer that is not an Import's, newest first, with
    /// its items' recorded phases and the archive it carries. Import
    /// transfers are listed by Import.
    ///
    /// # Errors
    /// `PersistenceFailure` when the journal cannot be read.
    pub async fn archive_transfers(&self) -> Result<Vec<VerifiedTransfer>> {
        let mut conn = self.reader().await?;
        read_archive_transfers(&mut conn, || async {}).await
    }
}

// The transfer list and every operation in it, read in one read transaction, so
// a commit between the reads cannot pair a row with an operation from another
// moment. `between` runs after the rows are read; production passes a no-op.
pub async fn read_archive_transfers<F, Fut>(
    conn: &mut SqliteConnection,
    between: F,
) -> Result<Vec<VerifiedTransfer>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let rows = sqlx::query(
        "SELECT o.id, m.storage_operation_id AS archive, m.project_id, \
         p.name AS project_name FROM storage_operations o \
         LEFT JOIN (SELECT DISTINCT storage_operation_id, project_id FROM archive_moves) m \
         ON m.storage_operation_id = o.id \
         LEFT JOIN projects p ON p.id = m.project_id \
         WHERE o.kind IN ('copy', 'move') \
         AND NOT EXISTS (SELECT 1 FROM import_transfers t WHERE t.storage_op_id = o.id) \
         ORDER BY o.created_at DESC, o.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    between().await;
    let mut transfers = Vec::with_capacity(rows.len());
    for row in &rows {
        let archive = match (
            row.try_get::<Option<String>, _>("archive")?,
            row.try_get::<Option<String>, _>("project_id")?,
        ) {
            (None, _) => None,
            (Some(_), None) => Some(ArchiveOwner::Sessions),
            (Some(_), Some(project_id)) => Some(ArchiveOwner::Project {
                project_id: parse_uuid(&project_id)?,
                project_name: row.try_get("project_name")?,
            }),
        };
        let operation = load_operation(&mut tx, parse_uuid(row.try_get("id")?)?).await?;
        transfers.push(VerifiedTransfer { operation, archive });
    }
    tx.commit().await?;
    Ok(transfers)
}
