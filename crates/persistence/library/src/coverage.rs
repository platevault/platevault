// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Target coverage: the sessions a Target holds and their usable exposure,
//! read from one snapshot.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use platevault_model::{ApplicableQuality, Asset, Availability, TargetCoverage};
use sqlx::{Connection, Row, SqliteConnection};
use uuid::Uuid;

use super::{
    admission, contributions_for, current_member_assets, load_target, oldest, parse_uuid,
    CaptureView, Catalog, CountedCapture, Result,
};

impl Catalog {
    /// Target coverage from recorded observations and library decisions.
    ///
    /// Counts the current sessions whose Target is this one: a user
    /// confirmation or the one current Target holding every light's pointing
    /// ([`admission::current_target_association`]). Values are the
    /// last recorded evidence; offline contributions keep their last observation.
    /// Usable exposure counts each decision as of its last completed verification
    /// and is labelled with the oldest one it relies on (D19). Reading coverage
    /// reads no source and starts no rehash.
    ///
    /// # Errors
    /// `NotFound` for an unknown target.
    pub async fn target_coverage(&self, target_id: Uuid) -> Result<TargetCoverage> {
        let mut conn = self.reader().await?;
        read_target_coverage(&mut conn, target_id, || async {}).await
    }
}

// A target's coverage from one snapshot: the target, its sessions, their
// members and quality evidence are read in one transaction, which ends before
// the totals are computed, so a session that switches Target or a decision made
// mid-read cannot count toward a total that never existed. `between` runs after
// the sessions are selected; production passes a no-op.
pub async fn read_target_coverage<F, Fut>(
    conn: &mut SqliteConnection,
    target_id: Uuid,
    between: F,
) -> Result<TargetCoverage>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    load_target(&mut tx, target_id).await?;
    let targets = admission::CurrentTargets::read(&mut tx).await?;
    let resolved = admission::current_session_targets(&mut tx, &targets).await?;
    let rows = sqlx::query(
        "SELECT s.id, s.date_basis FROM sessions s WHERE s.superseded_by IS NULL \
         ORDER BY s.date_basis, s.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    between().await;
    let mut counted = Vec::new();
    let mut sessions = Vec::new();
    for row in &rows {
        if resolved.get(&parse_uuid(&row.try_get::<String, _>("id")?)?) != Some(&target_id) {
            continue;
        }
        let session_id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        let date_basis: Option<String> = row.try_get("date_basis")?;
        sessions.push(session_id);
        // Retired copies stay as history and count toward no total.
        for asset in current_member_assets(&mut tx, session_id).await? {
            if asset.availability != Availability::Retired {
                counted.push((date_basis.clone(), session_id, asset));
            }
        }
    }
    let placement: HashMap<Uuid, (Option<String>, Uuid)> =
        counted.iter().map(|(date, session, asset)| (asset.id, (date.clone(), *session))).collect();
    let assets: Vec<Asset> = counted.into_iter().map(|(_, _, asset)| asset).collect();
    let view = CaptureView::read(&mut tx, &sessions, &assets).await?;
    tx.commit().await?;
    let mut locations = BTreeSet::new();
    let mut by_session: BTreeMap<(Option<String>, Uuid), Vec<CountedCapture>> = BTreeMap::new();
    for (key, present) in view.group(&assets) {
        locations.extend(present.iter().map(|asset| asset.location_id));
        // Each logical capture counts once, on an available copy when there is one.
        let Some(primary) = present.iter().min_by_key(|asset| {
            (asset.availability != Availability::Available, asset.location_id, asset.id)
        }) else {
            continue;
        };
        let place = placement[&primary.id].clone();
        let quality = view.quality(&key);
        let verified_at =
            if quality == ApplicableQuality::Usable { view.verified_at(&key) } else { None };
        by_session.entry(place).or_default().push(CountedCapture {
            asset: (*primary).clone(),
            quality,
            verified_at,
        });
    }
    let mut contributions = Vec::new();
    for ((date_basis, session_id), entries) in &by_session {
        contributions.extend(contributions_for(
            *session_id,
            date_basis.as_ref(),
            entries,
            &view.candidates,
        ));
    }
    let provisional = locations.iter().any(|id| view.location_provisional(*id))
        || assets.iter().any(|asset| view.candidates.contains(&asset.id));
    let last_verified_at = oldest(contributions.iter().filter_map(|c| c.last_verified_at.as_ref()));
    Ok(TargetCoverage {
        target_id,
        covered_location_ids: locations.into_iter().collect(),
        provisional,
        last_verified_at,
        contributions,
    })
}
