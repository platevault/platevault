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
    listed_sessions, load_asset, now, parse_uuid, scoped, Catalog, Members, ReplyBudget, Result,
    MAX_PAGE,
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
///
/// Keyset paging over the total order (`trashed_at`, episode id), both
/// descending: `after` is the `next` cursor of the page before, and the page
/// holds the frames strictly after it, at most `limit` (0 or past the cap reads
/// [`MAX_PAGE`]). No offset: a frame put back after it was read never shifts
/// the frames not yet read, so a frame Trashed for the whole walk is read
/// exactly once. A frame trashed during the walk sorts first (newest), so it
/// shows on the next walk, not this one. A page also stops at the reply's byte
/// budget, with a cursor to the rest.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedQuery {
    pub session_id: Option<Uuid>,
    #[serde(default)]
    pub after: Option<String>,
    pub limit: u32,
}

/// One page of Trashed frames; `next` reads the page after it, `None` at the end.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TrashedPage {
    pub rows: Vec<TrashedAsset>,
    pub next: Option<String>,
}

/// A Trashed page cursor: the last frame's `trashed_at` and episode id.
fn trashed_cursor(trashed_at: &str, episode: i64) -> String {
    format!("{trashed_at}|{episode}")
}

fn parse_trashed_cursor(cursor: &str) -> Result<(String, i64)> {
    cursor
        .rsplit_once('|')
        .and_then(|(at, id)| Some((at.to_owned(), id.parse().ok()?)))
        .ok_or_else(|| LibraryError::InvalidInput(format!("unknown Trashed cursor {cursor:?}")))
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
    pub async fn trashed_assets(&self, query: &TrashedQuery) -> Result<TrashedPage> {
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

/// The rows one page may hold: `requested`, or [`MAX_PAGE`] for 0 or past it.
/// It also sizes the SQL batch of the scan, so it bounds the rows read per query.
fn page_limit(requested: u32) -> usize {
    let rows = if requested == 0 { MAX_PAGE } else { requested.min(MAX_PAGE) };
    usize::try_from(rows).unwrap_or(usize::MAX)
}

// One page of Trashed frames in one read transaction, so a rescan that closes an
// episode (and returns the asset) between the episode rows and the asset reads
// cannot pair an open episode with an Available asset. `between` runs after the
// episode rows are read; production passes a no-op.
async fn read_trashed<F, Fut>(
    conn: &mut SqliteConnection,
    query: &TrashedQuery,
    between: F,
) -> Result<TrashedPage>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let limit = page_limit(query.limit);
    let mut after = query.after.as_deref().map(parse_trashed_cursor).transpose()?;
    let mut snapshot = conn.begin().await?;
    let listed: BTreeSet<Uuid> =
        listed_sessions(&mut snapshot, false, None, Members::Trashed).await?.into_iter().collect();
    // One more than the page, to know whether a page follows.
    let batch = i64::try_from(limit + 1).unwrap_or(i64::MAX);
    let mut kept: Vec<(TrashEpisode, Option<Uuid>, String, i64)> = Vec::new();
    let mut between = Some(between);
    'scan: loop {
        let rows = sqlx::query(
            "SELECT e.*, a.session_id FROM asset_trash_episodes e \
             JOIN assets a ON a.id = e.asset_id \
             WHERE e.put_back_at IS NULL AND a.availability = 'trashed' \
             AND (?1 IS NULL OR a.session_id = ?1) \
             AND (?2 IS NULL OR (e.trashed_at, e.id) < (?2, ?3)) \
             ORDER BY e.trashed_at DESC, e.id DESC LIMIT ?4",
        )
        .bind(query.session_id.map(|id| id.to_string()))
        .bind(after.as_ref().map(|(at, _)| at.clone()))
        .bind(after.as_ref().map(|(_, id)| *id))
        .bind(batch)
        .fetch_all(&mut *snapshot)
        .await?;
        if let Some(between) = between.take() {
            between().await;
        }
        let full = i64::try_from(rows.len()).unwrap_or(i64::MAX) == batch;
        for row in &rows {
            let at: String = row.try_get("trashed_at")?;
            let id: i64 = row.try_get("id")?;
            after = Some((at.clone(), id));
            let session_id: Option<String> = row.try_get("session_id")?;
            let session_id = session_id.as_deref().map(parse_uuid).transpose()?;
            if session_id.is_some_and(|id| listed.contains(&id)) {
                kept.push((episode_from_row(row)?, session_id, at, id));
                if kept.len() > limit {
                    break 'scan;
                }
            }
        }
        if !full {
            break;
        }
    }
    let more = kept.len() > limit;
    kept.truncate(limit);
    // The page stops at the byte budget too, the `next` cursor counted; `next`
    // then resumes after the last frame it holds.
    let mut page = TrashedPage { rows: Vec::with_capacity(kept.len()), next: None };
    let mut budget = ReplyBudget::new(&page)?;
    let (mut cut, mut last) = (false, None);
    let held = kept.len();
    for (index, (episode, session_id, at, id)) in kept.into_iter().enumerate() {
        let asset = load_asset(&mut snapshot, episode.asset_id).await?;
        let row = TrashedAsset { asset, session_id, episode };
        let cursor = (more || index + 1 < held).then(|| trashed_cursor(&at, id));
        if !budget.take(&row, cursor.as_deref())? {
            cut = true;
            break;
        }
        page.rows.push(row);
        last = Some((at, id));
    }
    snapshot.rollback().await?;
    if more || cut {
        page.next = last.map(|(at, id)| trashed_cursor(&at, id));
    }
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
    use std::collections::BTreeSet;

    use platevault_model::Availability;

    use super::{read_trashed, TrashedFrame, TrashedQuery};
    use crate::{Catalog, SessionBrowseQuery, SessionFilter, MAX_REPLY_BYTES};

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
        .unwrap()
        .rows;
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

    /// One session with one Trashed frame (the template, trashed now), then
    /// `extra` more cloned from it by SQL, trashed earlier, each with its own
    /// open episode. Returns the session and the template.
    pub(super) async fn trashed_session(
        fx: &Fixture,
        catalog: &Catalog,
        extra: u32,
    ) -> (uuid::Uuid, uuid::Uuid) {
        fx.write("Ha_001.fits", b"frame Ha_001.fits");
        let location = catalog.register_location(&fx.registration()).await.unwrap();
        scan(catalog, fx, &location, &["Ha_001.fits"]).await;
        let assets = catalog.location_assets(location.id).await.unwrap();
        let frame = support::by_name(&assets, "Ha_001.fits").clone();
        let bin = fx.temp.path().join("Trash");
        std::fs::create_dir_all(&bin).unwrap();
        let sha256 = sha_of(&fx.root.join("Ha_001.fits"));
        std::fs::rename(fx.root.join("Ha_001.fits"), bin.join("Ha_001.fits")).unwrap();
        catalog
            .record_trashed(uuid::Uuid::new_v4(), &[TrashedFrame { asset_id: frame.id, sha256 }])
            .await
            .unwrap();
        let session: Option<String> =
            sqlx::query_scalar("SELECT session_id FROM assets WHERE id = ?1")
                .bind(frame.id.to_string())
                .fetch_one(&mut *catalog.reader().await.unwrap())
                .await
                .unwrap();
        let session = uuid::Uuid::parse_str(&session.unwrap()).unwrap();
        clone_trashed(catalog, frame.id, 1, extra, "2026-01-01T00:00:00.%06dZ").await;
        (session, frame.id)
    }

    /// `count` clones of the Trashed frame `template`, ids `batch`-prefixed,
    /// trashed at SQL `printf(trashed_at, i)` for clone `i` (1-based). Returns
    /// the clones' asset ids.
    pub(super) async fn clone_trashed(
        catalog: &Catalog,
        template: uuid::Uuid,
        batch: u16,
        count: u32,
        trashed_at: &str,
    ) -> Vec<uuid::Uuid> {
        let ids: Vec<uuid::Uuid> = (1..=count)
            .map(|i| uuid::Uuid::from_u128((u128::from(batch) << 64) | u128::from(i)))
            .collect();
        if ids.is_empty() {
            return ids;
        }
        let mut writer = catalog.writer().await.unwrap();
        let mut txn = sqlx::Connection::begin(&mut *writer).await.unwrap();
        let clones =
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?3), \
             c(i, id) AS (SELECT i, printf('00000000-0000-%04x-0000-%012x', ?2, i) FROM n)";
        for statement in [
            "INSERT INTO assets (id, location_id, path_key, fingerprint, size_bytes, \
             modified_ns, format, availability, observed, effective, observation_revision, \
             decision_revision, quality, quality_basis, verification_pending, \
             last_observed_at, last_verified_at, last_operation_id, session_id) \
             SELECT c.id, location_id, CAST(path_key || '.' || c.id AS BLOB), fingerprint, \
             size_bytes, modified_ns, format, availability, observed, effective, \
             observation_revision, decision_revision, quality, quality_basis, \
             verification_pending, last_observed_at, last_verified_at, last_operation_id, \
             session_id FROM assets, c WHERE assets.id = ?1",
            "INSERT INTO session_members (session_id, asset_id) \
             SELECT session_id, c.id FROM assets, c WHERE assets.id = ?1",
            "INSERT INTO asset_trash_episodes (asset_id, storage_operation_id, sha256, trashed_at) \
             SELECT c.id, storage_operation_id, sha256, printf(?4, c.i) \
             FROM asset_trash_episodes, c WHERE asset_id = ?1 AND put_back_at IS NULL \
             ORDER BY c.i",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!("{clones} {statement}")))
                .bind(template.to_string())
                .bind(i64::from(batch))
                .bind(i64::from(count))
                .bind(trashed_at)
                .execute(&mut *txn)
                .await
                .unwrap();
        }
        txn.commit().await.unwrap();
        drop(writer);
        ids
    }

    /// r4 finding 1: one page is at most the page cap whatever the limit asks,
    /// and at most the reply budget; a cursor reads on. (The r4 `every` read
    /// returned all 100,000 frames, 236,668,046 bytes.) `frames` is the session
    /// size. A row is about 2.3 KB of JSON, so the 512 KiB reply budget ends a
    /// page near 224 rows, long before the 1,000-row cap: `a_page_holds_at_most_the_page_cap`
    /// pins the cap itself.
    async fn assert_a_page_of_trashed_frames_stays_bounded(frames: u32) {
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let (session, _) = trashed_session(&fx, &catalog, frames - 1).await;
        for limit in [500, 0, 100_000] {
            let query = TrashedQuery { session_id: Some(session), after: None, limit };
            let page = catalog.trashed_assets(&query).await.unwrap();
            let bytes = serde_json::to_vec(&page).unwrap().len();
            assert!(!page.rows.is_empty() && page.rows.len() <= 1000, "limit {limit}");
            assert!(bytes <= MAX_REPLY_BYTES, "limit {limit}: {bytes} bytes in one reply");
            assert!(page.next.is_some(), "limit {limit}: a cursor reads on");
        }
        catalog.close().await.unwrap();
    }

    /// The page cap, crossed by one frame: a session of 1,001 Trashed frames.
    #[tokio::test]
    async fn a_page_of_one_thousand_and_one_trashed_frames_stays_bounded() {
        assert_a_page_of_trashed_frames_stays_bounded(1_001).await;
    }

    /// The r4 size itself, 100,000 frames.
    #[tokio::test]
    #[ignore = "PR-justified: the scale case of r4, 100,000 clones; nightly (heavy.yml), the queue crosses the same caps with 1,001 frames"]
    async fn a_page_of_one_hundred_thousand_trashed_frames_stays_bounded() {
        assert_a_page_of_trashed_frames_stays_bounded(100_000).await;
    }

    /// r5 finding 1: the Sessions row of a session of `members` frames, Trashed
    /// and then Live, carries the count and an 8-id preview of its own members,
    /// not every member id. (r5: one Trashed row of 3,901,034 bytes.)
    async fn assert_a_browse_row_stays_small(members: u32) {
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let (session, _) = trashed_session(&fx, &catalog, members - 1).await;
        let own: BTreeSet<uuid::Uuid> = sqlx::query_scalar::<_, String>(
            "SELECT asset_id FROM session_members WHERE session_id = ?1",
        )
        .bind(session.to_string())
        .fetch_all(&mut *catalog.reader().await.unwrap())
        .await
        .unwrap()
        .iter()
        .map(|id| uuid::Uuid::parse_str(id).unwrap())
        .collect();
        assert_eq!(own.len(), usize::try_from(members).unwrap());
        let trashed = SessionBrowseQuery {
            status: Some(SessionFilter::Trashed),
            limit: 500,
            ..Default::default()
        };
        for (query, state) in [(trashed, "Trashed"), (SessionBrowseQuery::default(), "Live")] {
            if state == "Live" {
                let mut writer = catalog.writer().await.unwrap();
                sqlx::query("UPDATE assets SET availability = 'available' WHERE session_id = ?1")
                    .bind(session.to_string())
                    .execute(&mut *writer)
                    .await
                    .unwrap();
                drop(writer);
            }
            let browse = catalog.sessions_browse(&query).await.unwrap();
            let bytes = serde_json::to_vec(&browse).unwrap().len();
            assert_eq!(browse.rows.len(), 1, "{state}");
            let row = &browse.rows[0];
            assert_eq!((row.session.id, row.asset_count), (session, u64::from(members)), "{state}");
            let preview: BTreeSet<uuid::Uuid> = row.session.asset_ids.iter().copied().collect();
            assert_eq!(row.session.asset_ids.len(), 8, "{state}: the preview is 8 ids");
            assert_eq!(preview.len(), 8, "{state}: the preview repeats an id");
            assert!(preview.is_subset(&own), "{state}: a preview id is not a member");
            assert!(bytes < 16 << 10, "{state}: {bytes} bytes in one reply");
        }
        catalog.close().await.unwrap();
    }

    /// One member past the preview width: nine members, eight ids.
    #[tokio::test]
    async fn a_browse_row_of_nine_members_previews_eight() {
        assert_a_browse_row_stays_small(9).await;
    }

    /// The r5 size itself, 100,000 members.
    #[tokio::test]
    #[ignore = "PR-justified: the scale case of r5, 100,000 clones; nightly (heavy.yml), the queue previews 9 members"]
    async fn a_browse_row_of_one_hundred_thousand_members_stays_small() {
        assert_a_browse_row_stays_small(100_000).await;
    }

    /// Give each of `ids` a path of about 4 KiB, distinct per frame.
    async fn long_paths(catalog: &Catalog, ids: &[uuid::Uuid]) {
        let dirs = format!("{}/", "d".repeat(119)).repeat(34);
        let mut writer = catalog.writer().await.unwrap();
        let mut txn = sqlx::Connection::begin(&mut *writer).await.unwrap();
        for id in ids {
            let mut key = vec![0_u8];
            key.extend_from_slice(format!("{dirs}Ha_{id}.fits").as_bytes());
            assert!(key.len() > 4096);
            sqlx::query("UPDATE assets SET path_key = ?1 WHERE id = ?2")
                .bind(key)
                .bind(id.to_string())
                .execute(&mut *txn)
                .await
                .unwrap();
        }
        txn.commit().await.unwrap();
        drop(writer);
    }

    /// r5 finding 2: 500 frames with 4 KiB paths and the UI's limit of 500.
    /// Each reply stays within the budget, so pages end early; between pages
    /// an unread frame is put back and a new one trashed. The walk reads every
    /// frame Trashed throughout exactly once, in the order of one small-page
    /// walk. (r5: one reply of 5,983,053 bytes.)
    #[tokio::test]
    async fn a_walk_of_long_paths_stays_within_the_budget_and_loses_no_frame() {
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let (session, template) = trashed_session(&fx, &catalog, 499).await;
        let clones: Vec<uuid::Uuid> =
            (1..=499_u32).map(|i| uuid::Uuid::from_u128((1 << 64) | u128::from(i))).collect();
        let all: Vec<uuid::Uuid> = clones.iter().copied().chain([template]).collect();
        long_paths(&catalog, &all).await;

        // The control order: pages of 10, short of the budget.
        let (mut order, mut after) = (Vec::new(), None);
        loop {
            let query = TrashedQuery { session_id: Some(session), after, limit: 10 };
            let page = catalog.trashed_assets(&query).await.unwrap();
            assert_eq!(page.rows.len(), 10);
            order.extend(page.rows.iter().map(|t| t.asset.id));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(order.len(), 500);

        let (mut read, mut after, mut pages, mut put_back) = (Vec::new(), None, 0, BTreeSet::new());
        let mut batch = 1_u16;
        loop {
            let query = TrashedQuery { session_id: Some(session), after, limit: 500 };
            let page = catalog.trashed_assets(&query).await.unwrap();
            let bytes = serde_json::to_vec(&page).unwrap().len();
            assert!(bytes <= MAX_REPLY_BYTES, "page {pages}: {bytes} bytes");
            pages += 1;
            read.extend(page.rows.iter().map(|t| t.asset.id));
            after = page.next;
            if after.is_none() {
                break;
            }
            // An unread frame put back, and a new one trashed newest (it
            // sorts first, so this walk does not read it).
            let unread = *order.iter().rev().find(|id| !read.contains(id)).unwrap();
            if put_back.insert(unread) {
                let mut writer = catalog.writer().await.unwrap();
                sqlx::query("UPDATE assets SET availability = 'available' WHERE id = ?1")
                    .bind(unread.to_string())
                    .execute(&mut *writer)
                    .await
                    .unwrap();
                drop(writer);
            }
            batch += 1;
            clone_trashed(&catalog, template, batch, 1, "2026-12-31T00:00:00.%06dZ").await;
        }
        assert!(pages > 1, "the budget ends a page of 500 long rows early");
        let unique: BTreeSet<uuid::Uuid> = read.iter().copied().collect();
        assert_eq!(unique.len(), read.len(), "a frame read twice");
        let expected: Vec<uuid::Uuid> =
            order.iter().copied().filter(|id| !put_back.contains(id)).collect();
        let kept: Vec<uuid::Uuid> =
            read.iter().copied().filter(|id| !put_back.contains(id)).collect();
        assert_eq!(kept, expected, "every frame Trashed throughout, once, in order");
        catalog.close().await.unwrap();
    }

    /// How a walk reads its next page of asset ids.
    #[derive(Clone, Copy, Debug)]
    enum Pager {
        /// The keyset cursor `read_trashed` returns.
        Keyset,
        /// The control: the same order skipped by the count read so far.
        Offset,
    }

    /// One page; `cursor` is the keyset cursor or the offset so far.
    async fn page_of(
        catalog: &Catalog,
        pager: Pager,
        session: uuid::Uuid,
        cursor: &mut (Option<String>, usize),
        limit: u32,
    ) -> (Vec<uuid::Uuid>, bool) {
        match pager {
            Pager::Keyset => {
                let query =
                    TrashedQuery { session_id: Some(session), after: cursor.0.clone(), limit };
                let page = catalog.trashed_assets(&query).await.unwrap();
                cursor.0.clone_from(&page.next);
                (page.rows.iter().map(|t| t.asset.id).collect(), page.next.is_some())
            }
            Pager::Offset => {
                let ids: Vec<String> = sqlx::query_scalar(
                    "SELECT e.asset_id FROM asset_trash_episodes e JOIN assets a ON a.id = e.asset_id \
                     WHERE e.put_back_at IS NULL AND a.availability = 'trashed' \
                     ORDER BY e.trashed_at DESC, e.id DESC LIMIT ?1 OFFSET ?2",
                )
                .bind(i64::from(limit))
                .bind(i64::try_from(cursor.1).unwrap())
                .fetch_all(&mut *catalog.reader().await.unwrap())
                .await
                .unwrap();
                cursor.1 += ids.len();
                let more = ids.len() == usize::try_from(limit).unwrap();
                (ids.iter().map(|id| uuid::Uuid::parse_str(id).unwrap()).collect(), more)
            }
        }
    }

    /// One seeded walk with random frames trashed (at times before and after
    /// the cursor) and put back between pages. Returns why the walk broke the
    /// contract, or `None`: every frame Trashed for the whole walk read exactly
    /// once, and no frame read twice.
    async fn walk(pager: Pager, seed: u64) -> Option<String> {
        let mut rng = support::Rng(seed);
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let size = 20 + u32::try_from(rng.below(30)).unwrap();
        let (session, template) = trashed_session(&fx, &catalog, size).await;
        let mut present: Vec<uuid::Uuid> =
            (1..=size).map(|i| uuid::Uuid::from_u128((1 << 64) | u128::from(i))).collect();
        let stable_from: BTreeSet<uuid::Uuid> = present.iter().copied().chain([template]).collect();
        let mut removed = BTreeSet::new();
        let mut read_ids: Vec<uuid::Uuid> = Vec::new();
        let mut cursor = (None, 0);
        let mut batch = 1_u16;
        let limit = 1 + u32::try_from(rng.below(6)).unwrap();
        loop {
            let (ids, more) = page_of(&catalog, pager, session, &mut cursor, limit).await;
            read_ids.extend(ids);
            if !more {
                break;
            }
            for _ in 0..rng.below(4) {
                if rng.below(2) == 0 || present.is_empty() {
                    batch += 1;
                    let at = format!("2026-01-01T00:00:00.{:06}Z", rng.below(60));
                    present.extend(clone_trashed(&catalog, template, batch, 1, &at).await);
                } else {
                    let gone = present.swap_remove(rng.below(present.len()));
                    removed.insert(gone);
                    let mut writer = catalog.writer().await.unwrap();
                    sqlx::query(
                        "UPDATE asset_trash_episodes SET put_back_at = '2026-12-18T00:00:00Z' \
                         WHERE asset_id = ?1 AND put_back_at IS NULL",
                    )
                    .bind(gone.to_string())
                    .execute(&mut *writer)
                    .await
                    .unwrap();
                    sqlx::query("UPDATE assets SET availability = 'available' WHERE id = ?1")
                        .bind(gone.to_string())
                        .execute(&mut *writer)
                        .await
                        .unwrap();
                    drop(writer);
                }
            }
        }
        catalog.close().await.unwrap();
        let unique: BTreeSet<uuid::Uuid> = read_ids.iter().copied().collect();
        if unique.len() != read_ids.len() {
            return Some(format!("seed {seed}: a frame read twice"));
        }
        let missed = stable_from.difference(&removed).find(|id| !unique.contains(id));
        missed.map(|id| format!("seed {seed}: {id} Trashed throughout, never read"))
    }

    /// The keyset contract under random interleavings, and the offset control
    /// that breaks it on the same seeds.
    #[tokio::test]
    #[ignore = "PR-justified: the seeded campaign, 80 catalogs; nightly (heavy.yml), the queue runs the two witnesses of a change before the cursor"]
    async fn a_trashed_walk_reads_each_frame_trashed_throughout_exactly_once() {
        let mut keyset = Vec::new();
        let mut offset = Vec::new();
        for seed in 1..=40 {
            keyset.extend(walk(Pager::Keyset, seed).await);
            offset.extend(walk(Pager::Offset, seed).await);
        }
        assert!(keyset.is_empty(), "{keyset:?}");
        assert!(!offset.is_empty(), "the offset control keeps the contract on every seed");
    }

    /// The page cap is a clamp on the rows asked for, and it sizes the scan's SQL
    /// batch. No catalog can show it ending a page: a row is at least 2 KB of JSON,
    /// so the 512 KiB reply budget always ends a page first; this pins the clamp
    /// directly.
    #[test]
    fn a_page_holds_at_most_the_page_cap() {
        assert_eq!(super::page_limit(0), 1000, "0 reads the cap");
        assert_eq!(super::page_limit(7), 7, "a smaller limit stands");
        assert_eq!(super::page_limit(1000), 1000);
        assert_eq!(super::page_limit(1001), 1000, "one past the cap reads the cap");
        assert_eq!(super::page_limit(100_000), 1000);
    }

    /// Two frames trashed in the same instant, across a one-row page boundary:
    /// newest first, ties broken by episode id, none lost and none read twice.
    /// A cursor on `trashed_at` alone skips the second of the tied frames.
    #[tokio::test]
    async fn a_trashed_walk_crosses_frames_trashed_in_the_same_instant() {
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let (session, template) = trashed_session(&fx, &catalog, 0).await;
        // No `%d` in the format: both clones take this one timestamp.
        let tied = clone_trashed(&catalog, template, 1, 2, "2026-01-01T00:00:00.000000Z").await;
        let mut cursor = (None, 0);
        let mut read = Vec::new();
        // Bounded, so a cursor that never advances fails the test, not hangs it.
        for _ in 0..5 {
            let (ids, more) = page_of(&catalog, Pager::Keyset, session, &mut cursor, 1).await;
            read.extend(ids);
            if !more {
                break;
            }
        }
        assert_eq!(read, [template, tied[1], tied[0]], "the tied frames, higher episode id first");
        catalog.close().await.unwrap();
    }

    /// A change to the rows before the cursor between two one-row pages of four
    /// Trashed frames, newest first: `[template, c3, c2, c1]`.
    #[derive(Clone, Copy, Debug)]
    enum Change {
        /// The row just read is put back: an offset moves up one and skips `c3`.
        ReadRowPutBack,
        /// A frame is trashed newer than all: an offset reads `template` again.
        NewerFrameTrashed,
    }

    /// Page one row, apply `change`, then page to the end. Returns the ids read
    /// and `[template, c3, c2, c1]`.
    async fn witness_walk(pager: Pager, change: Change) -> (Vec<uuid::Uuid>, [uuid::Uuid; 4]) {
        let fx = Fixture::new();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let (session, template) = trashed_session(&fx, &catalog, 3).await;
        let clone = |i: u32| uuid::Uuid::from_u128((1 << 64) | u128::from(i));
        let order = [template, clone(3), clone(2), clone(1)];
        let mut cursor = (None, 0);
        let (mut read, _) = page_of(&catalog, pager, session, &mut cursor, 1).await;
        assert_eq!(read, [template]);
        match change {
            Change::ReadRowPutBack => {
                let mut writer = catalog.writer().await.unwrap();
                sqlx::query(
                    "UPDATE asset_trash_episodes SET put_back_at = '2026-12-18T00:00:00Z' \
                     WHERE asset_id = ?1 AND put_back_at IS NULL",
                )
                .bind(template.to_string())
                .execute(&mut *writer)
                .await
                .unwrap();
                sqlx::query("UPDATE assets SET availability = 'available' WHERE id = ?1")
                    .bind(template.to_string())
                    .execute(&mut *writer)
                    .await
                    .unwrap();
                drop(writer);
            }
            Change::NewerFrameTrashed => {
                clone_trashed(&catalog, template, 2, 1, "2099-01-01T00:00:00.%06dZ").await;
            }
        }
        // Bounded, so a cursor that never advances fails the test, not hangs it.
        for _ in 0..order.len() + 2 {
            let (ids, more) = page_of(&catalog, pager, session, &mut cursor, 1).await;
            read.extend(ids);
            if !more {
                break;
            }
        }
        catalog.close().await.unwrap();
        (read, order)
    }

    /// The keyset cursor reads each frame Trashed throughout exactly once, when
    /// a row before it is put back or a newer one is trashed; the offset control
    /// skips `c3` in the first case and reads `template` twice in the second.
    // PR-justified: about 1 s. It opens four catalogs (two changes, keyset and the
    // offset control) and the control must fail on the same walk; a shared catalog
    // would hide the change it applies.
    #[tokio::test]
    async fn a_trashed_walk_reads_each_frame_throughout_once_across_a_change_before_the_cursor() {
        for change in [Change::ReadRowPutBack, Change::NewerFrameTrashed] {
            let (keyset, order) = witness_walk(Pager::Keyset, change).await;
            assert_eq!(keyset, order, "{change:?}: the keyset walk");
            let (offset, order) = witness_walk(Pager::Offset, change).await;
            assert_ne!(offset, order, "{change:?}: the offset control keeps the contract");
        }
    }
}
