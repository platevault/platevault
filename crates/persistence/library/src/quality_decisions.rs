// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library quality decisions bound to the reviewed content digest.

use std::collections::{BTreeSet, HashMap};

use platevault_model::{Asset, ExpectedAsset, Quality};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{
    check_expected_assets, decide_quality, load_asset, load_assets, now, require_decidable,
    require_unique_assets, Catalog, Result, SourceProbe,
};

impl Catalog {
    /// Record a library quality decision bound to the reviewed content digest.
    ///
    /// Usable/Unusable decisions hash the current source (off the writer lock, read
    /// only) after `probe` revalidates the root and proves the file still matches
    /// the recorded observation; the decision basis carries that SHA-256.
    /// Unreviewed clears the basis.
    ///
    /// # Errors
    /// `Conflict` for stale input; `InvalidInput` for a copy of a retired location,
    /// refused before its root is probed or its file hashed; source access errors
    /// with path context; and `IdentityConflict` when current bytes differ from the
    /// recorded observation.
    pub async fn set_quality<P>(
        &self,
        expected: &[ExpectedAsset],
        quality: Quality,
        probe: P,
    ) -> Result<Vec<Asset>>
    where
        P: SourceProbe,
    {
        require_unique_assets(expected)?;
        {
            let mut conn = self.reader().await?;
            for item in expected {
                require_decidable(&load_asset(&mut conn, item.asset_id).await?)?;
            }
        }
        let digests = if quality == Quality::Unreviewed {
            HashMap::new()
        } else {
            self.current_digests(expected, probe).await?
        };
        let ids: BTreeSet<Uuid> = expected.iter().map(|item| item.asset_id).collect();
        let assets = write_txn!(self, |conn| {
            let assets = check_expected_assets(conn, expected).await?;
            let decided_at = now()?;
            for asset in &assets {
                decide_quality(conn, asset, quality, digests.get(&asset.id), &decided_at).await?;
            }
            load_assets(conn, &ids).await?
        });
        Ok(assets)
    }
}
