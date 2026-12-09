// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A corrupt recorded Home criteria row (astro-plan-wre19.15, spec 064): Home
//! still reads, with Tonight unavailable and asking for criteria, and a valid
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
    library.save_home_criteria(0, &first).await.unwrap();
    let revision = library.home_criteria().await.unwrap().revision;
    assert_eq!(revision, 1);

    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    sqlx::query("UPDATE home_criteria SET criteria = 'not json' WHERE id = 1")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    assert!(library.home_criteria().await.is_err(), "the read itself still fails");
    let home = library.home_dashboard(&tonight()).await.unwrap();
    assert_eq!(
        home.tonight.unavailable_reason,
        Some(goal_grades::HomePlanningUnavailable::NoCriteria)
    );
    assert!(home.tonight.site.is_some() && home.tonight.goals.is_empty());

    let fixed = PlanCriteria {
        min_altitude_deg: 35.0,
        darkness: Darkness::Nautical,
        moon: MoonCriterion::None,
        min_duration_minutes: 20,
    };
    let stale = library.save_home_criteria(0, &fixed).await.unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { current: 1, .. }), "{stale:?}");
    let saved = library.save_home_criteria(revision, &fixed).await.unwrap();
    assert_eq!(saved, HomeCriteria { criteria: Some(fixed), revision: 2 });
    assert_eq!(library.home_criteria().await.unwrap(), saved);
    let home = library.home_dashboard(&tonight()).await.unwrap();
    assert_eq!(home.tonight.unavailable_reason, None);
}
