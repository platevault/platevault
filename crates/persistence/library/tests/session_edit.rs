// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A session's editable name and notes (LIB-FR-28, LIB-AC-38): the edit, its
//! refusals, the version 34 upgrade, and the regroup that carries the text to
//! the successor holding the first frame.
#![cfg(unix)]

mod support;

use std::collections::BTreeSet;

use persistence_library::{Catalog, Grouping, SessionQuery};
use platevault_model::{
    Asset, CorrectionInput, GroupingResult, LibraryError, Session, StandingSession,
};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use support::*;
use uuid::Uuid;

async fn raw(db: &std::path::Path) -> SqliteConnection {
    let options = SqliteConnectOptions::new().filename(db).foreign_keys(false);
    SqliteConnection::connect_with(&options).await.unwrap()
}

const NAMES: [&str; 3] = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits"];

/// A scanned catalog with one three-frame Ha session.
async fn scanned() -> (Fixture, Catalog, Session) {
    let fx = Fixture::new();
    for name in NAMES {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &NAMES).await;
    let session = catalog
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.session)
        .find(|session| session.asset_ids.len() == 3)
        .unwrap();
    (fx, catalog, session)
}

#[tokio::test]
async fn an_edit_sets_reads_back_and_clears_name_and_notes_without_a_revision_bump() {
    let (fx, catalog, session) = scanned().await;
    assert_eq!((session.name.clone(), session.notes.clone()), (None, None));
    let edited = catalog
        .edit_session(
            session.id,
            session.decision_revision,
            Some("  M 31 · Ha "),
            Some("north field"),
        )
        .await
        .unwrap();
    assert_eq!(edited.name.as_deref(), Some("M 31 · Ha"));
    assert_eq!(edited.notes.as_deref(), Some("north field"));
    assert_eq!(edited.decision_revision, session.decision_revision, "a text edit decides nothing");
    let listed = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let listed = listed.iter().find(|s| s.session.id == session.id).unwrap();
    assert_eq!(listed.session.name.as_deref(), Some("M 31 · Ha"));
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let detail = reopened.session(session.id).await.unwrap().summary.session;
    assert_eq!(detail.notes.as_deref(), Some("north field"), "the edit is durable");
    let cleared = reopened
        .edit_session(session.id, session.decision_revision, Some("   "), None)
        .await
        .unwrap();
    assert_eq!((cleared.name, cleared.notes), (None, None), "blank clears");
}

#[tokio::test]
async fn an_edit_refuses_a_stale_revision_an_overlong_text_and_a_trashed_session() {
    let (fx, catalog, session) = scanned().await;
    let stale =
        catalog.edit_session(session.id, session.decision_revision + 1, Some("x"), None).await;
    assert_eq!(kind(&stale.unwrap_err()), "conflict");
    let long = "n".repeat(201);
    let error =
        catalog.edit_session(session.id, session.decision_revision, Some(&long), None).await;
    assert_eq!(kind(&error.unwrap_err()), "invalid_input");
    let unknown = catalog.edit_session(Uuid::new_v4(), 0, Some("x"), None).await;
    assert_eq!(kind(&unknown.unwrap_err()), "not_found");
    let after = catalog.session(session.id).await.unwrap().summary.session;
    assert_eq!((after.name, after.notes), (None, None), "a refusal writes nothing");

    let mut conn = raw(&fx.db).await;
    sqlx::query("UPDATE assets SET availability = 'trashed' WHERE session_id = ?1")
        .bind(session.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let trashed =
        catalog.edit_session(session.id, session.decision_revision, Some("x"), None).await;
    let error = trashed.unwrap_err();
    assert!(matches!(error, LibraryError::InvalidInput(ref text) if text.contains("Trashed")));
}

#[tokio::test]
async fn an_edit_returns_the_same_live_members_as_a_session_read_with_a_trashed_frame() {
    let (fx, catalog, session) = scanned().await;
    let trashed = session.asset_ids[0];
    let mut conn = raw(&fx.db).await;
    sqlx::query("UPDATE assets SET availability = 'trashed' WHERE id = ?1")
        .bind(trashed.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let edited = catalog
        .edit_session(session.id, session.decision_revision, Some("M 31 · Ha"), None)
        .await
        .unwrap();
    let read = catalog.session(session.id).await.unwrap().summary.session;
    assert_eq!(read.asset_ids.len(), 2, "the read holds the two live frames");
    assert!(!read.asset_ids.contains(&trashed));
    assert_eq!(edited.asset_ids, read.asset_ids, "the edit answers with the read's live members");
}

/// Name the three-frame session, correct `moved` out of it, and return the
/// session that holds the first frame (the lowest asset id: no frame has a
/// start time) and the successors that do not.
async fn resplit(pick: impl Fn(&[Uuid]) -> Uuid) -> (Session, Vec<Session>) {
    let (fx, catalog, session) = scanned().await;
    catalog
        .edit_session(session.id, session.decision_revision, Some("M 31 · Ha"), Some("north field"))
        .await
        .unwrap();
    let first = *session.asset_ids.iter().min().unwrap();
    let moved = pick(&session.asset_ids);
    let assets =
        catalog.location_assets(catalog.list_locations().await.unwrap()[0].id).await.unwrap();
    let asset = assets.iter().find(|asset| asset.id == moved).unwrap();
    let correction = vec![CorrectionInput {
        asset_id: moved,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    }];
    let preview = catalog.preview_correction(&[expected(asset)], &correction, group).await.unwrap();
    let outcome = catalog.confirm_correction(preview.id, &[expected(asset)], group).await.unwrap();
    let lineage = outcome.lineage.unwrap();
    assert!(lineage.predecessors.contains(&session.id));
    let mut holders = BTreeSet::new();
    let mut others = Vec::new();
    let mut holder = None;
    for id in lineage.successors {
        let successor = catalog.session(id).await.unwrap().summary.session;
        if successor.asset_ids.contains(&first) {
            holders.insert(id);
            holder = Some(successor);
        } else {
            others.push(successor);
        }
    }
    assert_eq!(holders.len(), 1, "one successor holds the first frame");
    drop(fx);
    (holder.unwrap(), others)
}

#[tokio::test]
async fn a_resplit_gives_name_and_notes_to_the_successor_holding_the_first_frame() {
    // The first frame stays with the remaining frames.
    let (holder, others) = resplit(|ids| *ids.iter().max().unwrap()).await;
    assert_eq!(holder.name.as_deref(), Some("M 31 · Ha"));
    assert_eq!(holder.notes.as_deref(), Some("north field"));
    assert!(others.iter().all(|s| s.name.is_none() && s.notes.is_none()));
}

#[tokio::test]
async fn a_resplit_that_moves_the_first_frame_takes_the_text_with_it() {
    // The first frame itself is corrected away from its companions.
    let (holder, others) = resplit(|ids| *ids.iter().min().unwrap()).await;
    assert_eq!(holder.name.as_deref(), Some("M 31 · Ha"));
    assert_eq!(holder.notes.as_deref(), Some("north field"));
    assert!(holder.asset_ids.len() <= 2);
    assert!(others.iter().all(|s| s.name.is_none() && s.notes.is_none()));
}

/// [`group`] with a capture order like intake's over this suite's frames:
/// `DATE-OBS`, else `DATE-LOC` (one zone here, so text order is time order),
/// then file name, then id.
#[derive(Clone, Copy)]
struct Timed;

impl Grouping for Timed {
    fn group(&mut self, assets: &[Asset], _standing: &[StandingSession]) -> GroupingResult {
        group(assets)
    }

    fn capture_order(&self, assets: &[&Asset]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..assets.len()).collect();
        order.sort_by_key(|&index| {
            let meta = &assets[index].effective;
            let time = meta.date_obs.clone().or_else(|| meta.date_local.clone());
            (time.is_none(), time, assets[index].relative_path.display(), assets[index].id)
        });
        order
    }
}

/// Apply `fields` as one correction under [`Timed`]; the successors it made.
async fn correct(catalog: &Catalog, fields: &[(Uuid, &str, serde_json::Value)]) -> Vec<Session> {
    let location = catalog.list_locations().await.unwrap()[0].id;
    let assets = catalog.location_assets(location).await.unwrap();
    let ids: BTreeSet<Uuid> = fields.iter().map(|(id, _, _)| *id).collect();
    let expected: Vec<_> = assets.iter().filter(|a| ids.contains(&a.id)).map(expected).collect();
    let correction: Vec<CorrectionInput> = fields
        .iter()
        .map(|(id, field, value)| CorrectionInput {
            asset_id: *id,
            field: (*field).into(),
            value: value.clone(),
        })
        .collect();
    let preview = catalog.preview_correction(&expected, &correction, Timed).await.unwrap();
    let outcome = catalog.confirm_correction(preview.id, &expected, Timed).await.unwrap();
    let mut successors = Vec::new();
    for id in outcome.lineage.map(|lineage| lineage.successors).unwrap_or_default() {
        successors.push(catalog.session(id).await.unwrap().summary.session);
    }
    successors
}

/// Name and annotate the session holding all three frames.
async fn name_the_three(catalog: &Catalog) {
    let session = catalog
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.session)
        .find(|session| session.asset_ids.len() == 3)
        .unwrap();
    catalog
        .edit_session(session.id, session.decision_revision, Some("M 31 · Ha"), Some("north field"))
        .await
        .unwrap();
}

/// The text of the successor holding `frame`, and whether any other successor
/// has text.
fn text_of(successors: &[Session], frame: Uuid) -> (Option<&str>, Option<&str>, bool) {
    assert_eq!(successors.len(), 2, "the correction split the session in two");
    let holder = successors.iter().find(|s| s.asset_ids.contains(&frame)).unwrap();
    let others = successors
        .iter()
        .filter(|s| s.id != holder.id)
        .any(|s| s.name.is_some() || s.notes.is_some());
    (holder.name.as_deref(), holder.notes.as_deref(), others)
}

#[tokio::test]
async fn a_correction_that_retimes_the_first_frame_sends_the_text_where_that_frame_goes() {
    let (fx, catalog, session) = scanned().await;
    let first = session.asset_ids[1];
    let times: Vec<_> = session
        .asset_ids
        .iter()
        .map(|id| {
            let time = if *id == first { "2026-09-12T20:00:00" } else { "2026-09-12T21:00:00" };
            (*id, "dateObs", serde_json::json!(time))
        })
        .collect();
    correct(&catalog, &times).await;
    name_the_three(&catalog).await;
    // One correction moves the first frame to 22:00 and out of the session.
    let successors = correct(
        &catalog,
        &[
            (first, "dateObs", serde_json::json!("2026-09-12T22:00:00")),
            (first, "filter", serde_json::json!("OIII")),
        ],
    )
    .await;
    assert_eq!(text_of(&successors, first), (Some("M 31 · Ha"), Some("north field"), false));
    drop(fx);
}

#[tokio::test]
async fn text_follows_the_grouping_capture_order_not_the_lowest_id() {
    let (fx, catalog, session) = scanned().await;
    let mut ids = session.asset_ids.clone();
    ids.sort_unstable();
    let (lowest, highest) = (ids[0], ids[2]);
    // No frame has DATE-OBS: DATE-LOC makes the highest id the first frame.
    correct(&catalog, &[(highest, "dateLocal", serde_json::json!("2026-09-12T22:00:00"))]).await;
    name_the_three(&catalog).await;
    let successors = correct(&catalog, &[(lowest, "filter", serde_json::json!("OIII"))]).await;
    assert_eq!(text_of(&successors, highest), (Some("M 31 · Ha"), Some("north field"), false));
    drop(fx);
}

#[tokio::test]
async fn a_superseded_session_refuses_an_edit_and_names_its_successors() {
    let (fx, catalog, session) = scanned().await;
    let moved = *session.asset_ids.iter().max().unwrap();
    let assets =
        catalog.location_assets(catalog.list_locations().await.unwrap()[0].id).await.unwrap();
    let asset = assets.iter().find(|asset| asset.id == moved).unwrap();
    let correction = vec![CorrectionInput {
        asset_id: moved,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    }];
    let preview = catalog.preview_correction(&[expected(asset)], &correction, group).await.unwrap();
    catalog.confirm_correction(preview.id, &[expected(asset)], group).await.unwrap();
    let error = catalog
        .edit_session(session.id, session.decision_revision, Some("x"), None)
        .await
        .unwrap_err();
    assert!(
        matches!(error, LibraryError::Conflict { ref successors, .. } if !successors.is_empty())
    );
    drop(fx);
}

/// A version 34 catalog upgrades with every session's name and notes unset.
#[tokio::test]
async fn a_version_34_catalog_upgrades_with_no_names_or_notes() {
    let fx = Fixture::new();
    let options =
        SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true).foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v34.sql")).execute(&mut conn).await.unwrap();
    let before: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('sessions') WHERE name = 'notes'")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert!(before.is_empty(), "the fixture has no notes column");
    let id = Uuid::from_u128(0x32);
    sqlx::query(
        "INSERT INTO sessions (id, capture_key, grouping_revision, decision_revision, provisional, \
         created_at) VALUES (?1, 'k', 1, 0, '[]', '2026-12-11T00:00:00Z')",
    )
    .bind(id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    let text: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT name, notes FROM sessions WHERE id = ?1")
            .bind(id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!(version, persistence_library::SCHEMA_VERSION);
    assert_eq!(text, (None, None));
}
