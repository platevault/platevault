// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings › Locations reads (LIB-FR-21, LIB-FR-06): each location's frame
//! count and footprint, and the folders no finished scan has read since they
//! failed, read from the catalog rather than replayed by the page.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, LocationFootprint};
use platevault_model::{Availability, NativePath, ScanIssue, ScanState};
use support::*;

fn denied(folder: &str) -> ScanIssue {
    ScanIssue {
        relative_path: NativePath::from_path(Path::new(folder)),
        reason: "access denied".into(),
        availability: Availability::Unreadable,
    }
}

/// A partial scan records its unreadable folder; the catalogued frames count,
/// a frame deleted outside the app (Missing) does not, and a complete rescan
/// clears the unread folder.
#[tokio::test]
async fn footprints_count_catalogued_frames_and_unread_scopes_follow_scans() {
    let fx = Fixture::new();
    for name in ["night1/Ha_001.fits", "night1/Ha_002.fits", "night1/Ha_003.fits"] {
        fx.write(name, format!("frame {name}").as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let empty = catalog.location_footprints().await.unwrap();
    assert_eq!(
        empty,
        vec![LocationFootprint { location_id: location.id, frame_count: 0, footprint_bytes: 0 }]
    );

    let names = ["night1/Ha_001.fits", "night1/Ha_002.fits", "night1/Ha_003.fits"];
    scan_with(&catalog, &fx, &location, &names, vec![denied("night2")], ScanState::Partial).await;
    let size = |name: &str| std::fs::metadata(fx.root.join(name)).unwrap().len();
    let all: u64 = names.iter().map(|name| size(name)).sum();
    let footprints = catalog.location_footprints().await.unwrap();
    assert_eq!(footprints[0].frame_count, 3);
    assert_eq!(footprints[0].footprint_bytes, all);
    let night2 = NativePath::from_path(Path::new("night2"));
    assert_eq!(catalog.unread_scopes(location.id).await.unwrap(), vec![night2]);

    std::fs::remove_file(fx.root.join("night1/Ha_003.fits")).unwrap();
    scan(&catalog, &fx, &location, &names[..2]).await;
    let footprints = catalog.location_footprints().await.unwrap();
    assert_eq!(footprints[0].frame_count, 2, "a Missing frame is not catalogued there");
    assert_eq!(footprints[0].footprint_bytes, size(names[0]) + size(names[1]));
    assert_eq!(catalog.unread_scopes(location.id).await.unwrap(), Vec::<NativePath>::new());
    catalog.close().await.unwrap();
}
