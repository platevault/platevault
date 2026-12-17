// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Trashed frames (LIB-FR-18, D-W43). The storage custody moves a frame to the
//! OS Trash and records it here. The catalog keeps the record, with its
//! identity, digest, last-observed metadata and quality history, in the state
//! Trashed, and every list and total leaves it out through `live_assets`. Each
//! trash is one episode: the operation and the SHA-256 it verified before the
//! move. A Closed Project's frozen snapshot is never touched (D-W97). The app
//! restores nothing itself; a rescan that finds the recorded path again closes
//! the episode, which stays as history.

use std::collections::BTreeSet;

use platevault_model::{Asset, Availability, LibraryError};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteRow;
use sqlx::{Connection, Row, SqliteConnection};
use uuid::Uuid;

use super::{
    listed_sessions, load_asset, now, parse_uuid, scoped, Catalog, Members, Result, MAX_PAGE,
};

/// One frame the storage custody moved to the OS Trash.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedFrame {
    pub asset_id: Uuid,
    /// SHA-256 of the bytes the custody verified immediately before the move (D19).
    pub sha256: String,
}

/// One stay of a frame in the OS Trash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashEpisode {
    pub asset_id: Uuid,
    /// The storage operation that trashed the frame.
    pub storage_operation_id: Uuid,
    pub sha256: String,
    pub trashed_at: String,
    /// When a rescan found the recorded path again and the record left Trashed.
    pub put_back_at: Option<String>,
}

/// A Trashed frame as the Sessions "Trashed" filter lists it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashedAsset {
    /// The kept record: identity, digest, last-observed metadata and quality.
    pub asset: Asset,
    pub session_id: Option<Uuid>,
    /// The open episode.
    pub episode: TrashEpisode,
}

/// A page of Trashed frames, newest trash first, optionally of one session.
/// `every` reads every frame from the one snapshot instead, ignoring
/// `offset` and `limit`: pages read in separate transactions can skip a frame
/// that stayed in Trash when another is put back between them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedQuery {
    pub session_id: Option<Uuid>,
    pub offset: u32,
    pub limit: u32,
    #[serde(default)]
    pub every: bool,
}

impl Catalog {
    /// Record frames the storage operation moved to the OS Trash, all or none.
    /// Each record turns Trashed and opens an episode; nothing reads or moves a
    /// file. Recording a frame its own operation already trashed with the same
    /// digest changes nothing, so a resumed operation can record again.
    /// Production callers record through `platevault_core`'s
    /// `Library::record_trashed`, which also announces each location to
    /// new-capture discovery; a frame then written at a Trashed path counts.
    ///
    /// # Errors
    /// `InvalidInput` for no frames, a repeated frame, a malformed digest, a copy
    /// of a retired location, or a frame another operation trashed;
    /// `IdentityConflict` when the digest differs from the record's; `NotFound`
    /// for an unknown asset.
    pub async fn record_trashed(
        &self,
        storage_operation_id: Uuid,
        frames: &[TrashedFrame],
    ) -> Result<Vec<TrashedAsset>> {
        let mut seen = BTreeSet::new();
        if frames.is_empty() || !frames.iter().all(|frame| seen.insert(frame.asset_id)) {
            return Err(LibraryError::InvalidInput(
                "trashed frames must be unique and non-empty".into(),
            ));
        }
        if let Some(frame) = frames.iter().find(|frame| !valid_sha256(&frame.sha256)) {
            return Err(LibraryError::InvalidInput(format!(
                "asset {} needs a lowercase hex SHA-256",
                frame.asset_id
            )));
        }
        let recorded = write_txn!(self, |conn| {
            let trashed_at = now()?;
            let mut recorded = Vec::with_capacity(frames.len());
            for frame in frames {
                recorded.push(record_one(conn, storage_operation_id, frame, &trashed_at).await?);
            }
            recorded
        });
        Ok(recorded)
    }

    /// The Sessions "Trashed" filter's frames: each Trashed frame of a session the
    /// filter lists, with its kept record and open episode, newest trash first.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn trashed_assets(&self, query: &TrashedQuery) -> Result<Vec<TrashedAsset>> {
        let mut conn = self.reader().await?;
        read_trashed(&mut conn, query, || async {}).await
    }

    /// Every trash episode of one asset, oldest first, closed ones included.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset.
    pub async fn trash_episodes(&self, asset_id: Uuid) -> Result<Vec<TrashEpisode>> {
        let mut conn = self.reader().await?;
        // One snapshot, so the asset check and the episodes agree.
        let mut snapshot = conn.begin().await?;
        load_asset(&mut snapshot, asset_id).await?;
        let rows =
            sqlx::query("SELECT * FROM asset_trash_episodes WHERE asset_id = ?1 ORDER BY id")
                .bind(asset_id.to_string())
                .fetch_all(&mut *snapshot)
                .await?;
        snapshot.rollback().await?;
        rows.iter().map(episode_from_row).collect()
    }
}

// One page of Trashed frames in one read transaction, so a rescan that closes an
// episode (and returns the asset) between the episode rows and the asset reads
// cannot pair an open episode with an Available asset. `between` runs after the
// episode rows are read; production passes a no-op.
async fn read_trashed<F, Fut>(
    conn: &mut SqliteConnection,
    query: &TrashedQuery,
    between: F,
) -> Result<Vec<TrashedAsset>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let listed: BTreeSet<Uuid> =
        listed_sessions(&mut snapshot, false, None, Members::Trashed).await?.into_iter().collect();
    let rows = sqlx::query(
        "SELECT e.*, a.session_id FROM asset_trash_episodes e \
         JOIN assets a ON a.id = e.asset_id \
         WHERE e.put_back_at IS NULL AND a.availability = 'trashed' \
         AND (?1 IS NULL OR a.session_id = ?1) ORDER BY e.trashed_at DESC, e.id DESC",
    )
    .bind(query.session_id.map(|id| id.to_string()))
    .fetch_all(&mut *snapshot)
    .await?;
    between().await;
    let limit = if query.every {
        usize::MAX
    } else {
        usize::try_from(if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) })
            .unwrap_or(usize::MAX)
    };
    let offset = if query.every { 0 } else { query.offset };
    let mut page = Vec::new();
    let mut skipped = 0_u32;
    for row in &rows {
        let session_id: Option<String> = row.try_get("session_id")?;
        let session_id = session_id.as_deref().map(parse_uuid).transpose()?;
        if !session_id.is_some_and(|id| listed.contains(&id)) {
            continue;
        }
        if skipped < offset {
            skipped += 1;
            continue;
        }
        let episode = episode_from_row(row)?;
        let asset = load_asset(&mut snapshot, episode.asset_id).await?;
        page.push(TrashedAsset { asset, session_id, episode });
        if page.len() >= limit {
            break;
        }
    }
    snapshot.rollback().await?;
    Ok(page)
}

/// The asset's open episode: it is in the OS Trash as far as the catalog knows.
pub async fn open_episode(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
) -> Result<Option<TrashEpisode>> {
    sqlx::query("SELECT * FROM asset_trash_episodes WHERE asset_id = ?1 AND put_back_at IS NULL")
        .bind(asset_id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .as_ref()
        .map(episode_from_row)
        .transpose()
}

/// A rescan found the recorded path again: the record leaves Trashed and its open
/// episode becomes history.
pub async fn close_episode(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    put_back_at: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE asset_trash_episodes SET put_back_at = ?1 WHERE asset_id = ?2 \
         AND put_back_at IS NULL",
    )
    .bind(put_back_at)
    .bind(asset_id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn session_of(conn: &mut SqliteConnection, asset_id: Uuid) -> Result<Option<Uuid>> {
    let session: Option<String> = sqlx::query_scalar("SELECT session_id FROM assets WHERE id = ?1")
        .bind(asset_id.to_string())
        .fetch_one(&mut *conn)
        .await?;
    session.as_deref().map(parse_uuid).transpose()
}

fn episode_from_row(row: &SqliteRow) -> Result<TrashEpisode> {
    Ok(TrashEpisode {
        asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
        storage_operation_id: parse_uuid(&row.try_get::<String, _>("storage_operation_id")?)?,
        sha256: row.try_get("sha256")?,
        trashed_at: row.try_get("trashed_at")?,
        put_back_at: row.try_get("put_back_at")?,
    })
}

/// Record one frame its operation moved to the OS Trash inside the caller's
/// write transaction: the checks and episode of [`Catalog::record_trashed`].
///
/// # Errors
/// As [`Catalog::record_trashed`], for this frame.
pub async fn record_one(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    frame: &TrashedFrame,
    trashed_at: &str,
) -> Result<TrashedAsset> {
    let asset = load_asset(conn, frame.asset_id).await?;
    if let Some(open) = open_episode(conn, asset.id).await? {
        if open.storage_operation_id == storage_operation_id && open.sha256 == frame.sha256 {
            let session_id = session_of(conn, asset.id).await?;
            return Ok(TrashedAsset { asset, session_id, episode: open });
        }
        let reason = format!("is already Trashed by operation {}", open.storage_operation_id);
        return Err(refused(&asset, &reason));
    }
    match asset.availability {
        Availability::Trashed => return Err(refused(&asset, "is already Trashed")),
        Availability::Retired => return Err(refused(&asset, "is a copy of a retired location")),
        _ => {}
    }
    if asset.fingerprint.content_sha256.as_ref().is_some_and(|sha| *sha != frame.sha256) {
        return Err(scoped(
            LibraryError::IdentityConflict(format!(
                "asset {} was trashed with bytes other than its recorded digest",
                asset.id
            )),
            asset.relative_path.clone(),
            Some(asset.id),
        ));
    }
    sqlx::query(
        "UPDATE assets SET availability = 'trashed', verification_pending = 0 WHERE id = ?1",
    )
    .bind(asset.id.to_string())
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO asset_trash_episodes (asset_id, storage_operation_id, sha256, trashed_at) \
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(asset.id.to_string())
    .bind(storage_operation_id.to_string())
    .bind(&frame.sha256)
    .bind(trashed_at)
    .execute(&mut *conn)
    .await?;
    let episode = TrashEpisode {
        asset_id: asset.id,
        storage_operation_id,
        sha256: frame.sha256.clone(),
        trashed_at: trashed_at.to_owned(),
        put_back_at: None,
    };
    let session_id = session_of(conn, asset.id).await?;
    let asset = load_asset(conn, asset.id).await?;
    Ok(TrashedAsset { asset, session_id, episode })
}

fn refused(asset: &Asset, reason: &str) -> LibraryError {
    scoped(
        LibraryError::InvalidInput(format!("asset {} {reason}", asset.id)),
        asset.relative_path.clone(),
        Some(asset.id),
    )
}

fn valid_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use platevault_model::Availability;

    use super::{read_trashed, TrashedFrame, TrashedQuery};
    use crate::Catalog;

    use crate::test_support::{self as support, scan, sha_of, Fixture};

    /// A rescan that puts the frame back between the episode rows and the asset
    /// read must not pair the open episode with an Available asset.
    #[tokio::test]
    async fn trashed_page_reads_one_snapshot_across_a_concurrent_put_back() {
        let fx = Fixture::new();
        let names = ["Ha_001.fits", "Ha_002.fits"];
        for name in names {
            fx.write(name, format!("frame {name}").as_bytes());
        }
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let location = catalog.register_location(&fx.registration()).await.unwrap();
        scan(&catalog, &fx, &location, &names).await;
        let assets = catalog.location_assets(location.id).await.unwrap();
        let frame = support::by_name(&assets, "Ha_002.fits").clone();
        let bin = fx.temp.path().join("Trash");
        std::fs::create_dir_all(&bin).unwrap();
        let sha256 = sha_of(&fx.root.join("Ha_002.fits"));
        std::fs::rename(fx.root.join("Ha_002.fits"), bin.join("Ha_002.fits")).unwrap();
        catalog
            .record_trashed(uuid::Uuid::new_v4(), &[TrashedFrame { asset_id: frame.id, sha256 }])
            .await
            .unwrap();
        scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;

        let mut conn = catalog.reader().await.unwrap();
        let page = read_trashed(&mut conn, &TrashedQuery::default(), || async {
            std::fs::rename(bin.join("Ha_002.fits"), fx.root.join("Ha_002.fits")).unwrap();
            scan(&catalog, &fx, &location, &names).await;
        })
        .await
        .unwrap();
        assert_eq!(page.len(), 1, "{page:?}");
        assert!(page[0].episode.put_back_at.is_none());
        assert_eq!(page[0].asset.availability, Availability::Trashed, "{:?}", page[0]);
        drop(conn);
        assert_eq!(
            catalog.asset(frame.id).await.unwrap().availability,
            Availability::Available,
            "the put back did commit"
        );
        catalog.close().await.unwrap();
    }
}
