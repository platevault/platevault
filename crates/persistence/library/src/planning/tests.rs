// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use platevault_model::{
    Darkness, MoonCriterion, PlanCriteria, Provenance, SkyCoordinates, TargetCandidate,
};
use time::macros::{date, datetime};

use super::*;

fn site_input(name: String) -> SiteInput {
    SiteInput {
        bortle_class: None,
        sqm_override: None,
        name,
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    }
}

fn candidate() -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: "NGC 7000".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: "nebula".into(),
        coordinates: Some(SkyCoordinates { ra_deg: 314.75, dec_deg: 44.33, frame: "icrs".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

#[tokio::test]
async fn a_full_disk_fails_planning_writes_with_nothing_persisted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let catalog = Catalog::open(&path).await.unwrap();
    let target = catalog.save_target(&candidate(), None).await.unwrap();
    let site = catalog.save_site(None, None, &site_input("Backyard".into())).await.unwrap().site;
    let write = SubscriptionWrite {
        target_id: target.candidate.id,
        site_id: site.id,
        site_revision: 1,
        settings_revision: 1,
        criteria: ReminderCriteria::FixedMoon {
            criteria: PlanCriteria {
                min_altitude_deg: 30.0,
                darkness: Darkness::Astronomical,
                moon: MoonCriterion::None,
                min_duration_minutes: 60,
            },
        },
        lead_minutes: 60,
        expected: None,
        state: SubscriptionState::Enabled,
        block_reason: None,
        reviewed: None,
    };
    catalog.put_reminder_subscription(&write).await.unwrap();
    catalog.limit_writer_pages_for_test().await.unwrap();

    let large = site_input(format!("Backyard {}", "x".repeat(64 * 1024)));
    let error = catalog.save_site(None, None, &large).await.unwrap_err();
    assert_eq!(error.code().as_str(), "persistence_failure", "{error}");
    // The failed write leaves the writer to be replaced by a fresh connection
    // without the per-connection page limit; the disk is still full.
    catalog.limit_writer_pages_for_test().await.unwrap();

    // Claims fill the free space of existing pages first; the first claim
    // that needs a new page fails and stores nothing.
    let mut claimed = Vec::new();
    let failed = loop {
        let start = datetime!(2026-10-20 20:00 UTC)
            + time::Duration::days(claimed.len().try_into().unwrap());
        let claim = DeliveryClaim {
            key: WindowKey::new(target.candidate.id, site.id, start).unwrap(),
            window_end_utc: start + time::Duration::hours(2),
            night: date!(2026 - 10 - 20),
            due_at: start - time::Duration::hours(1),
        };
        match catalog.claim_reminder_delivery(&claim).await {
            Ok(true) => claimed.push(claim.key),
            Ok(false) => panic!("a fresh identity was refused"),
            Err(error) => {
                assert_eq!(error.code().as_str(), "persistence_failure", "{error}");
                break claim.key;
            }
        }
        assert!(claimed.len() < 100_000, "the page limit never applied");
    };
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&path).await.unwrap();
    let sites = reopened.list_sites().await.unwrap();
    assert_eq!(sites.sites, [site]);
    let deliveries = reopened.reminder_deliveries(0, 0).await.unwrap();
    let mut keys: Vec<WindowKey> = deliveries.iter().map(|row| row.window_key).collect();
    keys.reverse();
    assert_eq!(keys, claimed);
    assert!(deliveries.iter().all(|row| row.window_key != failed));
    assert!(deliveries.iter().all(|row| row.state == DeliveryState::Uncertain));
}

/// A reader racing a clear on the writer's connection sees the plan
/// before the clear, revision 1 with its Target, or after it, revision 2
/// and empty; never revision 1 and empty, a plan that never existed.
#[tokio::test]
async fn the_plan_reads_its_revision_and_targets_from_one_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let target = catalog.save_target(&candidate(), None).await.unwrap().candidate.id;
    let planned = catalog.set_planned(target, true, 0).await.unwrap();
    assert_eq!((planned.revision, planned.targets.clone()), (1, vec![target]));

    let mut conn = catalog.reader().await.unwrap();
    let read = read_plan(&mut conn, || async {
        let cleared = catalog.delete_plan(1).await.unwrap();
        assert_eq!((cleared.revision, cleared.targets), (2, Vec::new()));
    })
    .await
    .unwrap();
    drop(conn);
    assert!(
        matches!((read.revision, read.targets.as_slice()), (1, [t]) if *t == target)
            || (read.revision == 2 && read.targets.is_empty()),
        "read a plan that never existed: {read:?}"
    );
    // An empty written plan stays distinct from an absent one.
    let cleared = catalog.plan().await.unwrap();
    assert_eq!((cleared.revision, cleared.targets.len()), (2, 0));
    assert!(cleared.updated_at.is_some());
    catalog.close().await.unwrap();
}

/// Home's calendar reads its site and its plans from one snapshot: a
/// default switched from A to B, then T added to a night, both committed
/// between the reads, must not show (A, [T]), a pair no commit had.
#[tokio::test]
async fn the_calendar_reads_its_default_site_and_plans_from_one_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let night = date!(2026 - 10 - 24);
    let a = catalog.save_site(None, None, &site_input("A".into())).await.unwrap().site;
    let b = catalog.save_site(None, None, &site_input("B".into())).await.unwrap().site;
    let target = catalog.save_target(&candidate(), None).await.unwrap().candidate.id;

    let mut conn = catalog.reader().await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let read = calendar_inputs_in(&mut tx, night, night, || async {
        catalog.set_default_site(Some(b.id), 1).await.unwrap();
        catalog.set_planned(target, true, 0).await.unwrap();
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();
    drop(conn);
    let site = read.site.as_ref().map(|site| site.id);
    let planning = read.planning.expect("a site and criteria read the plans");
    let targets = planning.planned.get(&night).cloned().unwrap_or_default();
    assert_ne!((site, targets.clone()), (Some(a.id), vec![target]), "no commit had this pair");
    assert_eq!((site, targets), (Some(a.id), Vec::new()), "the snapshot before both writes");

    let after = catalog.calendar_inputs(night, night).await.unwrap();
    assert_eq!(after.site.map(|site| site.id), Some(b.id));
    assert_eq!(after.planning.unwrap().planned.get(&night), Some(&vec![target]));
    assert_eq!(catalog.default_site().await.unwrap().map(|site| site.id), Some(b.id));
    catalog.close().await.unwrap();
}

/// Without a default site the calendar reads no plans. With one, its Moon
/// curves are the saved library row's (D-W175, astro_plan-9vpwc): an
/// unreadable workflow settings row is never read. The library criteria
/// are seeded at creation, so a default site is all the plan reads wait
/// for.
#[tokio::test]
async fn the_calendar_skips_the_plan_reads_without_a_site() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite");
    let catalog = Catalog::open(&path).await.unwrap();
    let night = date!(2026 - 10 - 24);
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&path);
    let mut raw = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::query(
        "INSERT INTO workflow_settings (id, settings, revision, updated_at) \
         VALUES (1, 'not json', 1, '2026-10-24T00:00:00Z')",
    )
    .execute(&mut raw)
    .await
    .unwrap();
    raw.close().await.unwrap();
    let mut conn = catalog.reader().await.unwrap();
    let read = calendar_inputs_in(&mut conn, night, night, || async {}).await.unwrap();
    assert!(read.site.is_none() && read.planning.is_none());
    catalog.save_site(None, None, &site_input("A".into())).await.unwrap();
    let read = calendar_inputs_in(&mut conn, night, night, || async {}).await.unwrap();
    let library = crate::plan_criteria::read_library(&mut conn).await.unwrap();
    assert_eq!(read.planning.unwrap().moon_avoidance, library.criteria.moon);
    drop(conn);
    catalog.close().await.unwrap();
}

/// The site list and the default site come from one snapshot: a default
/// set to a site created between the two reads must not name a site the
/// list lacks.
#[tokio::test]
async fn the_site_list_and_default_site_come_from_one_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let backyard =
        catalog.save_site(None, None, &site_input("Backyard".into())).await.unwrap().site;

    let mut conn = catalog.reader().await.unwrap();
    let listed = read_sites(&mut conn, || async {
        let site = catalog.save_site(None, None, &site_input("Field".into())).await.unwrap().site;
        catalog.set_default_site(Some(site.id), 1).await.unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    assert!(
        listed.default_site_id.is_none_or(|id| listed.sites.iter().any(|site| site.id == id)),
        "the default names a site the list lacks: {listed:?}"
    );
    assert_eq!(
        (listed.sites.len(), listed.default_site_id, listed.settings_revision),
        (1, Some(backyard.id), 1)
    );
    catalog.close().await.unwrap();
}

/// The first saved site becomes the default in the same write; a later site
/// does not displace it, and removing the default leaves the last site default.
#[tokio::test]
async fn the_first_saved_site_becomes_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let a = catalog.save_site(None, None, &site_input("A".into())).await.unwrap().site;
    let listed = catalog.list_sites().await.unwrap();
    assert_eq!((listed.default_site_id, listed.settings_revision), (Some(a.id), 1));
    let b = catalog.save_site(None, None, &site_input("B".into())).await.unwrap().site;
    let listed = catalog.list_sites().await.unwrap();
    assert_eq!((listed.default_site_id, listed.settings_revision), (Some(a.id), 1));
    let removed = catalog.remove_site(a.id, a.revision, 1, Some(b.id)).await.unwrap();
    assert_eq!(removed.settings.default_site_id, Some(b.id));
    catalog.close().await.unwrap();
}
