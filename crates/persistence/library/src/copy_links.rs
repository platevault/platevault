// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Copy links and logical captures (D16): the queries that join copies of one
//! capture across locations, and the duplicate-candidate matching that records
//! links between them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sqlx::{Row, SqliteConnection};
use uuid::Uuid;

use super::{count_read, json_ids, parse_uuid, to_json, Asset, Availability, CaptureCopy, Result};

/// Recorded copy links touching any of the given assets, between live copies of
/// Active locations only.
pub const LINKS_OF_ASSETS: &str = "SELECT k.left_id, k.right_id FROM copy_links k \
     WHERE k.left_id IN (SELECT value FROM json_each(?1)) AND (SELECT count(*) \
     FROM live_assets r JOIN locations l ON l.id = r.location_id \
     WHERE r.id IN (k.left_id, k.right_id) AND l.lifecycle = 'active') = 2 \
     UNION SELECT k.left_id, k.right_id FROM copy_links k \
     WHERE k.right_id IN (SELECT value FROM json_each(?1)) AND (SELECT count(*) \
     FROM live_assets r JOIN locations l ON l.id = r.location_id \
     WHERE r.id IN (k.left_id, k.right_id) AND l.lifecycle = 'active') = 2";

/// Assets of the request's sessions with a duplicate candidate: an asset in the
/// same session (equal capture key) in another location with equal size and an
/// equal, known capture start that has a time of day, where either side has no
/// content digest and both can still be read. Unknown or date-only starts never
/// match. Copies of retired locations and Trashed copies are never candidates.
pub const CANDIDATES_IN_SESSIONS: &str = "SELECT DISTINCT a.id FROM live_assets a \
     CROSS JOIN live_assets b ON b.session_id = a.session_id AND b.size_bytes = a.size_bytes \
     AND b.capture_start = a.capture_start \
     AND b.location_id IN (SELECT l.id FROM locations l WHERE l.id <> a.location_id \
     AND l.lifecycle = 'active') \
     WHERE a.session_id IN (SELECT value FROM json_each(?1)) \
     AND a.location_id IN (SELECT l.id FROM locations l WHERE l.lifecycle = 'active') \
     AND instr(a.capture_start, ':') > 0 \
     AND a.availability <> 'missing' AND b.availability <> 'missing' \
     AND (a.content_sha256 IS NULL OR b.content_sha256 IS NULL)";

/// The same matches driven from one location's live assets, hashed or not, with
/// each partner's location; `candidate` marks the duplicate-candidate pairs.
/// Partners in retired locations and Trashed partners never match.
pub const MATCHES_OF_LOCATION: &str = "SELECT a.id AS id, b.id AS partner, \
     b.location_id AS partner_location, \
     (a.content_sha256 IS NULL OR b.content_sha256 IS NULL) AS candidate \
     FROM live_assets a CROSS JOIN live_assets b ON b.session_id = a.session_id \
     AND b.size_bytes = a.size_bytes AND b.capture_start = a.capture_start \
     AND b.location_id IN (SELECT l.id FROM locations l WHERE l.id <> a.location_id \
     AND l.lifecycle = 'active') \
     WHERE a.location_id = ?1 AND a.session_id IS NOT NULL \
     AND instr(a.capture_start, ':') > 0 \
     AND a.availability <> 'missing' AND b.availability <> 'missing'";

pub const PENDING_IN_LOCATION: &str = "SELECT EXISTS (SELECT 1 FROM live_assets \
     WHERE location_id = ?1 AND verification_pending = 1)";

/// A hashed asset that is a copy of a logical capture: its digest is recorded on
/// a live copy in another Active location, or a recorded link joins it to one.
pub const IS_ALIASED_COPY: &str = "SELECT EXISTS (SELECT 1 FROM live_assets d \
     JOIN locations l ON l.id = d.location_id \
     WHERE d.content_sha256 = ?1 AND d.location_id <> ?2 AND l.lifecycle = 'active') \
     OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.right_id \
     JOIN locations l ON l.id = r.location_id WHERE k.left_id = ?3 AND l.lifecycle = 'active') \
     OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.left_id \
     JOIN locations l ON l.id = r.location_id WHERE k.right_id = ?3 AND l.lifecycle = 'active')";

/// Record that an asset whose digest is about to change was byte-identical to its
/// copies in other Active locations, so the pair stays one capture once they diverge.
pub const LINK_IDENTICAL_COPIES: &str =
    "INSERT OR IGNORE INTO copy_links (left_id, right_id, cause) \
     SELECT min(?1, d.id), max(?1, d.id), 'identical' FROM assets d \
     JOIN locations l ON l.id = d.location_id \
     WHERE d.content_sha256 = ?2 AND d.location_id <> ?3 AND l.lifecycle = 'active'";

fn find_root(parent: &HashMap<Uuid, Uuid>, id: Uuid) -> Uuid {
    let mut root = id;
    while let Some(&next) = parent.get(&root) {
        root = next;
    }
    root
}

fn join_copies(parent: &mut HashMap<Uuid, Uuid>, left: Uuid, right: Uuid) {
    let (left, right) = (find_root(parent, left), find_root(parent, right));
    if left != right {
        parent.insert(left.max(right), left.min(right));
    }
}

/// Group assets into logical captures (D16). Copies are joined only when their
/// digest is recorded in at least two registered locations (Missing copies
/// included) or a recorded link proves the pair: once byte-identical, or an
/// unambiguous duplicate-candidate pair. A size/start match alone never joins. Any
/// other asset, every copy of a retired location and every Trashed copy is its own
/// capture, joined to nothing (LIB-FR-18). Linked
/// copies and their digest copies are followed until the capture is closed, so
/// every entry point sees the same copies.
pub async fn logical_captures<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    assets: &[T],
) -> Result<(HashMap<Uuid, String>, HashMap<String, Vec<T>>)> {
    count_read("logical_captures");
    let mut nodes: HashMap<Uuid, T> = HashMap::new();
    let mut parent = HashMap::new();
    let mut fresh: Vec<T> = assets.to_vec();
    let mut seen_digests: BTreeSet<String> = BTreeSet::new();
    while !fresh.is_empty() {
        let mut digests = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for asset in fresh.drain(..) {
            let id = asset.id();
            if nodes.contains_key(&id) {
                continue;
            }
            if matches!(asset.availability(), Availability::Retired | Availability::Trashed) {
                nodes.insert(id, asset);
                continue;
            }
            if let Some(digest) = asset.content_sha256() {
                if !seen_digests.contains(digest) {
                    seen_digests.insert(digest.to_owned());
                    digests.insert(digest.to_owned());
                }
            }
            ids.insert(id);
            nodes.insert(id, asset);
        }
        let mut found = copies_by_digest(conn, &digests, &mut parent).await?;
        found.extend(linked_copies(conn, &ids, &nodes, &mut parent).await?);
        fresh = found.into_iter().filter(|copy| !nodes.contains_key(&copy.id())).collect();
    }
    let mut components: HashMap<Uuid, Vec<T>> = HashMap::new();
    for (id, asset) in nodes {
        components.entry(find_root(&parent, id)).or_default().push(asset);
    }
    let mut key_of = HashMap::with_capacity(assets.len());
    let mut copies = HashMap::new();
    for asset in assets {
        let root = find_root(&parent, asset.id());
        let key = root.to_string();
        if !copies.contains_key(&key) {
            // Each root's component is taken once: later members find its key.
            let mut group = components.remove(&root).unwrap_or_default();
            group.sort_by_key(|copy| (copy.location_id(), copy.id()));
            copies.insert(key.clone(), group);
        }
        key_of.insert(asset.id(), key);
    }
    Ok((key_of, copies))
}

/// Every copy of these digests that spans two or more locations, joined.
async fn copies_by_digest<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    digests: &BTreeSet<String>,
    parent: &mut HashMap<Uuid, Uuid>,
) -> Result<Vec<T>> {
    let mut found = Vec::new();
    if digests.is_empty() {
        return Ok(found);
    }
    let rows = sqlx::query(T::BY_DIGEST).bind(to_json(digests)?).fetch_all(&mut *conn).await?;
    let mut by_digest: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for row in &rows {
        let copy = T::from_row(row)?;
        if let Some(digest) = copy.content_sha256() {
            by_digest.entry(digest.to_owned()).or_default().push(copy);
        }
    }
    for group in by_digest.into_values() {
        if group.iter().map(CaptureCopy::location_id).collect::<BTreeSet<_>>().len() > 1 {
            for pair in group.windows(2) {
                join_copies(parent, pair[0].id(), pair[1].id());
            }
            found.extend(group);
        }
    }
    Ok(found)
}

/// The copies recorded links join to these assets, joined; returns those not yet seen.
async fn linked_copies<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
    nodes: &HashMap<Uuid, T>,
    parent: &mut HashMap<Uuid, Uuid>,
) -> Result<Vec<T>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(LINKS_OF_ASSETS).bind(json_ids(ids)?).fetch_all(&mut *conn).await?;
    let mut linked = BTreeSet::new();
    for row in &rows {
        let left = parse_uuid(&row.try_get::<String, _>("left_id")?)?;
        let right = parse_uuid(&row.try_get::<String, _>("right_id")?)?;
        join_copies(parent, left, right);
        linked.extend([left, right].into_iter().filter(|id| !nodes.contains_key(id)));
    }
    if linked.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(T::BY_IDS).bind(json_ids(&linked)?).fetch_all(&mut *conn).await?;
    rows.iter().map(T::from_row).collect()
}

/// Assets of these sessions with a duplicate candidate, in one query.
pub async fn candidates_in_sessions(
    conn: &mut SqliteConnection,
    sessions: &[Uuid],
) -> Result<BTreeSet<Uuid>> {
    if sessions.is_empty() {
        return Ok(BTreeSet::new());
    }
    count_read("candidates");
    let ids: Vec<String> = sqlx::query_scalar(CANDIDATES_IN_SESSIONS)
        .bind(json_ids(&sessions.iter().copied().collect())?)
        .fetch_all(&mut *conn)
        .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// One known-start match between an asset of the scanned location and a copy in
/// another location.
pub struct CopyMatch {
    pub id: Uuid,
    pub partner: Uuid,
    pub partner_location: Uuid,
    pub candidate: bool,
}

pub async fn matches_of_location(
    conn: &mut SqliteConnection,
    location: Uuid,
) -> Result<Vec<CopyMatch>> {
    let rows =
        sqlx::query(MATCHES_OF_LOCATION).bind(location.to_string()).fetch_all(&mut *conn).await?;
    rows.iter()
        .map(|row| {
            Ok(CopyMatch {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                partner: parse_uuid(&row.try_get::<String, _>("partner")?)?,
                partner_location: parse_uuid(&row.try_get::<String, _>("partner_location")?)?,
                candidate: row.try_get("candidate")?,
            })
        })
        .collect()
}

/// Candidate pairs where each side has exactly one match in the other's location;
/// several same-size frames with one start time are ambiguous and never paired.
pub fn unambiguous_candidates(matches: &[CopyMatch], location: Uuid) -> Vec<(Uuid, Uuid)> {
    let mut ours: HashMap<(Uuid, Uuid), usize> = HashMap::new();
    let mut theirs: HashMap<Uuid, usize> = HashMap::new();
    for found in matches {
        *ours.entry((found.id, found.partner_location)).or_default() += 1;
        *theirs.entry(found.partner).or_default() += 1;
    }
    matches
        .iter()
        .filter(|found| {
            found.candidate
                && found.partner_location != location
                && ours[&(found.id, found.partner_location)] == 1
                && theirs[&found.partner] == 1
        })
        .map(|found| (found.id.min(found.partner), found.id.max(found.partner)))
        .collect()
}

pub async fn record_copy_link(
    conn: &mut SqliteConnection,
    left: Uuid,
    right: Uuid,
    cause: &str,
) -> Result<()> {
    let (left, right) = (left.min(right), left.max(right));
    sqlx::query("INSERT OR IGNORE INTO copy_links (left_id, right_id, cause) VALUES (?1, ?2, ?3)")
        .bind(left.to_string())
        .bind(right.to_string())
        .bind(cause)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// A copy of a logical capture (D19): readable rescans rehash it even when its
/// stats match, because its bytes decide what the capture counts as.
pub async fn aliased_copy(conn: &mut SqliteConnection, asset: &Asset) -> Result<bool> {
    let Some(digest) = asset.fingerprint.content_sha256.as_deref() else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar(IS_ALIASED_COPY)
        .bind(digest)
        .bind(asset.location_id.to_string())
        .bind(asset.id.to_string())
        .fetch_one(&mut *conn)
        .await?)
}
