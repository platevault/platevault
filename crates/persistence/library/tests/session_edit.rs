// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A session's editable name and notes (LIB-FR-28, LIB-AC-38): the edit, its
//! refusals, the version 32 upgrade, and the regroup that carries the text to
//! the successor holding the first frame.
#![cfg(unix)]

mod support;

use std::collections::BTreeSet;

use persistence_library::{Catalog, SessionQuery};
use platevault_model::{CorrectionInput, LibraryError, Session};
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

/// A version 32 catalog upgrades with every session's name and notes unset.
#[tokio::test]
async fn a_version_32_catalog_upgrades_with_no_names_or_notes() {
    let fx = Fixture::new();
    let options =
        SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true).foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v32.sql")).execute(&mut conn).await.unwrap();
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
