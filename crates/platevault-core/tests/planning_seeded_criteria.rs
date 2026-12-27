// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Home plans under the seeded library criteria with no criteria step
//! (astro_plan-9vpwc; spec 072 PLAN-AC-17, spec 064 LIB-AC-47, D-W175): on
//! a new catalog with only a default site, Tonight and the calendar compute
//! under the seed, and a corrupt row is a typed reason, never the seed.

use platevault_core::goal_grades::HomePlanningUnavailable;
use platevault_core::library::Library;
use platevault_core::planning_calendar::CalendarQuery;
use platevault_core::targets::TargetQuery;
use platevault_core::tonight::TonightQuery;
use platevault_core::*;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use time::macros::date;
use time::Date;

const NIGHT: Date = date!(2026 - 10 - 10);

/// The seed: 30°, astronomical, the spec 047 curves, 60 minutes.
const SEED: PlanCriteriaValues = PlanCriteriaValues::SEED;

async fn default_site(library: &Library) {
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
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
}

#[tokio::test]
async fn tonight_and_the_calendar_plan_under_the_seed_without_a_criteria_step() {
    let temp = tempfile::tempdir().unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    default_site(&library).await;
    let query = TargetQuery { text: Some("M 31".into()), cone: None, limit: 1 };
    let m31 = library.search_targets(&query).await.unwrap().remove(0).candidate;
    library.catalog().record_seed_target(&m31).await.unwrap();
    library.catalog().set_favourite(m31.id, true).await.unwrap();

    let tonight = library.tonight(&TonightQuery { night: Some(NIGHT) }).await.unwrap();
    assert_eq!(tonight.unavailable_reason, None);
    assert_eq!(tonight.criteria.values, SEED);
    assert_eq!(tonight.criteria.sources, CriteriaSources::all(CriteriaSource::Library));
    assert!(tonight.has_window(m31.id), "M 31 is up in October darkness");
    assert!(tonight.windows.iter().all(|w| w.window.duration_minutes >= 60));

    let calendar =
        library.planning_calendar(&CalendarQuery { first_night: NIGHT, nights: 7 }).await.unwrap();
    assert_eq!(calendar.unavailable_reason, None);
    assert_eq!(calendar.criteria.values, SEED);
    assert_eq!(calendar.nights.len(), 7);
    assert!(calendar.nights.iter().any(|night| night.dark_seconds > 0));
}

/// A corrupt library row: the calendar and Tonight reads fail with a typed
/// error, Home names it `CriteriaUnreadable`, and nothing falls back to the seed.
#[tokio::test]
async fn a_corrupt_row_is_a_typed_reason_and_never_the_seed() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = Library::open(&database, None).await.unwrap();
    default_site(&library).await;
    let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&database))
        .await
        .unwrap();
    sqlx::query("UPDATE library_plan_criteria SET moon = '[]' WHERE id = 1")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let tonight = TonightQuery { night: Some(NIGHT) };
    let error = library.tonight(&tonight).await.unwrap_err();
    assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");
    let calendar = CalendarQuery { first_night: NIGHT, nights: 7 };
    let error = library.planning_calendar(&calendar).await.unwrap_err();
    assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");

    let home = library.home_dashboard(&tonight).await.unwrap();
    assert_eq!(home.tonight.unavailable_reason, Some(HomePlanningUnavailable::CriteriaUnreadable));
    // Nothing is computed under the placeholder: it names the corrupt row's
    // revision, which a repairing save is checked against.
    assert_eq!(home.tonight.criteria.library_revision, 1, "the corrupt row's revision");
    assert!(home.tonight.goals.is_empty() && home.tonight.moon.is_none());
    assert!(home.tonight.site.is_some() && home.tonight.windows.is_empty());
}
