// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The availability check (F-32, J38 S5): a location whose root goes away
//! reads Offline, and one whose registered folder returns reads Available
//! again, with no action from the user (LIB-FR-07).

#[allow(clippy::wildcard_imports)]
use super::*;

/// How often [`Library::watch_location_availability`] checks every root: one
/// no-follow `stat` and volume probe per location, as discovery's sweep.
const AVAILABILITY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

impl Library {
    /// Check every Active location's root once. An Available location whose
    /// root is gone, unreadable or another folder is marked so, starting no
    /// scan, so no failed scan is recorded for an eject. An Offline or
    /// Unreadable location whose registered folder is back is scanned, since
    /// only a scan observes access again (LIB-FR-07); a scan already running
    /// is left to finish. An identity conflict waits for a reviewed remap.
    ///
    /// Returns the scans it started.
    pub async fn check_location_availability(self: &Arc<Self>) -> Vec<ScanOperation> {
        let locations = match self.catalog.list_locations().await {
            Ok(locations) => locations,
            Err(error) => {
                tracing::warn!(%error, "availability check: locations unreadable");
                return Vec::new();
            }
        };
        let mut started = Vec::new();
        for location in locations {
            if location.lifecycle == LocationLifecycle::Active {
                started.extend(self.check_one(location).await);
            }
        }
        started
    }

    /// Run [`Self::check_location_availability`] every 30 s while the app
    /// runs.
    pub async fn watch_location_availability(self: Arc<Self>) {
        let mut tick = tokio::time::interval(AVAILABILITY_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            self.check_location_availability().await;
        }
    }

    async fn check_one(self: &Arc<Self>, location: Location) -> Option<ScanOperation> {
        if location.availability == Availability::IdentityConflict {
            return None;
        }
        let checked = location.clone();
        let observed = blocking(move || inventory::validate_location_root(&checked)).await;
        match (location.availability, observed) {
            (Availability::Available, Err(error)) => {
                self.went_away(location.id, &error).await;
                None
            }
            (Availability::Offline | Availability::Unreadable, Ok(_)) => {
                self.came_back(location.id).await
            }
            _ => None,
        }
    }

    async fn went_away(&self, id: Uuid, error: &LibraryError) {
        let Some(availability) = root_failure(error) else {
            return;
        };
        match self.catalog.mark_location_unavailable(id, availability, &error.to_string()).await {
            Ok(marked) => {
                tracing::info!(location = %id, ?availability, "availability check: root unavailable");
                self.location_changed(marked);
            }
            Err(error) => {
                tracing::warn!(location = %id, %error, "availability check: not recorded");
            }
        }
    }

    async fn came_back(self: &Arc<Self>, id: Uuid) -> Option<ScanOperation> {
        match self.start_scan(id, None).await {
            Ok(operation) => {
                tracing::info!(location = %id, "availability check: root is back; scanning it");
                Some(operation)
            }
            Err(error) => {
                tracing::debug!(location = %id, %error, "availability check: no scan started");
                None
            }
        }
    }
}
