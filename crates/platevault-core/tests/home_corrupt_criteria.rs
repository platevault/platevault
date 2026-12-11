// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A corrupt recorded Home criteria row (astro-plan-wre19.15, spec 064): Home
//! still reads, with Tonight unavailable as `CriteriaUnreadable`, and a valid
//! save replaces the row under the revision check.

use platevault_core::library::Library;
use platevault_core::tonight::TonightQuery;
use platevault_core::*;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use time::macros::date;

fn tonight() -> TonightQuery {
    TonightQuery { night: Some(date!(2026 - 06 - 15)) }
}

#[tokio::test]
async fn corrupt_criteria_leave_home_readable_and_a_save_repairs_them() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = Library::open(&database, None).await.unwrap();
    let input = SiteInput {
        name: "Backyard".into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: None,
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    };
    let id = library.save_site(None, None, &input).await.unwrap().site.id;
    let settings = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(Some(id), settings).await.unwrap();
    let first = PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::None,
        min_duration_minutes: 30,
    };
    library
        .save_home_criteria(library.home_criteria().await.unwrap().revision, &first)
        .await
        .unwrap();
    let revision = library.home_criteria().await.unwrap().revision;
    assert_eq!(revision, 2);

    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    sqlx::query("UPDATE library_plan_criteria SET moon = '[]' WHERE id = 1")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    assert!(library.home_criteria().await.is_err(), "the read itself still fails");
    let home = library.home_dashboard(&tonight()).await.unwrap();
    assert_eq!(
        home.tonight.unavailable_reason,
        Some(goal_grades::HomePlanningUnavailable::CriteriaUnreadable)
    );
    assert!(home.tonight.site.is_some() && home.tonight.goals.is_empty());

    let fixed = PlanCriteria {
        min_altitude_deg: 35.0,
        darkness: Darkness::Nautical,
        moon: MoonCriterion::None,
        min_duration_minutes: 20,
    };
    let stale = library.save_home_criteria(1, &fixed).await.unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { current: 2, .. }), "{stale:?}");
    let saved = library.save_home_criteria(revision, &fixed).await.unwrap();
    assert_eq!(saved, HomeCriteria { criteria: Some(fixed), revision: 3 });
    assert_eq!(library.home_criteria().await.unwrap(), saved);
    let home = library.home_dashboard(&tonight()).await.unwrap();
    assert_eq!(home.tonight.unavailable_reason, None);
}

/// The criteria dialog's read on a row that was already corrupt when this
/// Library opened: no usable criteria, at the row's own revision, so the
/// dialog can save over it; a competing save at that revision then loses.
#[tokio::test]
async fn the_dialog_read_of_a_corrupt_row_gives_its_revision_for_a_repair() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    drop(Library::open(&database, None).await.unwrap());
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    sqlx::query("UPDATE library_plan_criteria SET moon = '[]', revision = 4 WHERE id = 1")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let library = Library::open(&database, None).await.unwrap();
    let record = library.editable_home_criteria().await.unwrap();
    assert_eq!(record, HomeCriteria { criteria: None, revision: 4 });

    let fixed = PlanCriteria {
        min_altitude_deg: 35.0,
        darkness: Darkness::Nautical,
        moon: MoonCriterion::None,
        min_duration_minutes: 20,
    };
    let saved = library.save_home_criteria(record.revision, &fixed).await.unwrap();
    assert_eq!(saved, HomeCriteria { criteria: Some(fixed), revision: 5 });
    let competing = library.save_home_criteria(record.revision, &fixed).await.unwrap_err();
    assert!(matches!(competing, LibraryError::Conflict { current: 5, .. }), "{competing:?}");
    assert_eq!(library.editable_home_criteria().await.unwrap(), saved);
    assert_eq!(library.home_criteria().await.unwrap(), saved);
}
