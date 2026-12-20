// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Helpers of the location retire review: pinned-calibration blocks, the
//! canonical form of the references read, and the stored review record.

use std::collections::{BTreeMap, BTreeSet};

use platevault_model::{Asset, ReferenceKind};
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;

use super::{
    conflict, db_revision, from_json, from_text, now, parse_uuid, revision, to_json,
    AssetReference, LibraryError, Location, LocationReferences, Result, RetireAsset, RetireBlock,
    RetirePinProject, RetireReview, RetireSession,
};

pub fn retire_block_message(blocked: &[RetireBlock]) -> String {
    let mut holders = BTreeSet::new();
    for block in blocked {
        let RetireBlock::PinnedCalibration { projects, .. } = block;
        for project in projects {
            holders.insert(format!("{} ({})", project.name, project.lifecycle));
        }
    }
    let suffix = if holders.is_empty() {
        String::new()
    } else {
        format!(
            "; Projects holding those sessions: {}",
            holders.into_iter().collect::<Vec<_>>().join(", ")
        )
    };
    format!(
        "cannot retire location while calibration files are pinned on {} session(s); release or reassign the pins first{suffix}",
        blocked.len()
    )
}

pub async fn retire_blocks(
    conn: &mut SqliteConnection,
    pin_kinds: BTreeMap<Uuid, BTreeSet<platevault_model::InputKind>>,
) -> Result<Vec<RetireBlock>> {
    let mut blocked = Vec::with_capacity(pin_kinds.len());
    for (session_id, kinds) in pin_kinds {
        let capture_key: String =
            sqlx::query_scalar("SELECT capture_key FROM sessions WHERE id = ?1")
                .bind(session_id.to_string())
                .fetch_one(&mut *conn)
                .await?;
        let projects = retire_session_projects(conn, session_id).await?;
        blocked.push(RetireBlock::PinnedCalibration {
            session_id,
            capture_key,
            kinds: kinds.into_iter().collect(),
            projects,
        });
    }
    Ok(blocked)
}

async fn retire_session_projects(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<RetirePinProject>> {
    sqlx::query(
        "SELECT p.id AS project_id, p.name, p.lifecycle FROM project_sessions ps \
         JOIN projects p ON p.id = ps.project_id WHERE ps.session_id = ?1 ORDER BY p.id",
    )
    .bind(session_id.to_string())
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| {
        Ok(RetirePinProject {
            project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
            name: row.try_get("name")?,
            lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        })
    })
    .collect()
}

pub async fn retire_projects(
    conn: &mut SqliteConnection,
    references: &[AssetReference],
) -> Result<Vec<RetirePinProject>> {
    let mut projects = Vec::new();
    for reference in references.iter().filter(|reference| reference.kind == ReferenceKind::Project)
    {
        let row = sqlx::query("SELECT id, name, lifecycle FROM projects WHERE id = ?1")
            .bind(reference.id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| conflict(reference.id, reference.revision))?;
        projects.push(RetirePinProject {
            project_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
            name: row.try_get("name")?,
            lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        });
    }
    Ok(projects)
}

/// One canonical form of references read for a location: each record names only
/// the location's assets it holds (and a View only its entries placing them),
/// sorted; records naming none are dropped.
pub fn canonical_references(read: &LocationReferences) -> LocationReferences {
    let mut references: Vec<AssetReference> = read
        .references
        .iter()
        .filter_map(|reference| {
            let held: BTreeSet<Uuid> =
                reference.asset_ids.iter().copied().filter(|id| read.assets.contains(id)).collect();
            (!held.is_empty()).then(|| AssetReference {
                kind: reference.kind,
                id: reference.id,
                name: reference.name.clone(),
                revision: reference.revision,
                asset_ids: held.iter().copied().collect(),
                entries: reference
                    .entries
                    .iter()
                    .filter(|entry| held.contains(&entry.asset_id))
                    .cloned()
                    .collect(),
            })
        })
        .collect();
    references.sort_by_key(|reference| (reference.kind, reference.id, reference.revision));
    references.dedup();
    let consulted: BTreeSet<ReferenceKind> = read.consulted.iter().copied().collect();
    LocationReferences {
        assets: read.assets.clone(),
        references,
        consulted: consulted.into_iter().collect(),
    }
}

pub fn retire_assets(assets: &[Asset]) -> Vec<RetireAsset> {
    assets
        .iter()
        .map(|asset| RetireAsset { asset_id: asset.id, relative_path: asset.relative_path.clone() })
        .collect()
}

/// Current sessions holding a location's copies, each naming those copies.
pub async fn retire_sessions(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Vec<RetireSession>> {
    let rows = sqlx::query(
        "SELECT a.id AS asset_id, s.id AS session_id, s.grouping_revision FROM assets a \
         JOIN sessions s ON s.id = a.session_id WHERE a.location_id = ?1 \
         AND s.superseded_by IS NULL ORDER BY s.id, a.id",
    )
    .bind(location_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut sessions: Vec<RetireSession> = Vec::new();
    for row in &rows {
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let asset_id = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
        match sessions.last_mut() {
            Some(last) if last.session_id == session_id => last.asset_ids.push(asset_id),
            _ => sessions.push(RetireSession {
                session_id,
                grouping_revision: revision(row.try_get("grouping_revision")?)?,
                asset_ids: vec![asset_id],
            }),
        }
    }
    Ok(sessions)
}

pub fn retire_statement(location: &Location, copies: usize, references: usize) -> String {
    format!(
        "Retiring {name:?} at {root} deletes, moves or modifies no file. Its {copies} recorded \
         copies will read Retired and stay as history, leave captured, usable and Unreviewed \
         totals and Project progress, and stay named unresolved in the {references} Projects \
         and calibration records that hold them. Its folder can then be registered again as \
         a new location; no decision transfers to it.",
        name = location.name,
        root = location.path.display(),
    )
}

pub async fn insert_retire_review(
    conn: &mut SqliteConnection,
    review: &RetireReview,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO retire_reviews (id, location_id, expected_revision, review, state, \
         created_at) VALUES (?1, ?2, ?3, ?4, 'reviewed', ?5)",
    )
    .bind(review.id.to_string())
    .bind(review.location_id.to_string())
    .bind(db_revision(review.expected_revision)?)
    .bind(to_json(review)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn load_retire_review(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<(RetireReview, String)> {
    let row = sqlx::query("SELECT review, state FROM retire_reviews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("retire review {id}")))?;
    Ok((from_json(&row.try_get::<String, _>("review")?)?, row.try_get("state")?))
}
