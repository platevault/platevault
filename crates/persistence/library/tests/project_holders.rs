// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Projects that hold a session, from one read of `project_sessions`
//! (`Catalog::projects_holding_session`): every holder, in name then id order,
//! however many Projects the library has. Fixture files are real and only read.
#![cfg(unix)]

#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/project_state.rs"]
mod project_state;
mod support;

use membership_support::{add, admit, remove};
use platevault_model::Quality;
use project_state::world;
use uuid::Uuid;

#[tokio::test]
async fn a_holder_past_a_thousand_projects_is_returned() {
    let world = world().await;
    let session = world.session().await.id;
    admit(&world.catalog, session, Quality::Usable).await;
    let mut ids = Vec::new();
    for n in 0..=1000 {
        ids.push(world.project(&format!("P{n:04}"), Vec::new()).await.id);
    }
    let (first, last) = (ids[0], ids[1000]);

    add(&world.catalog, last, session, world.redcat.id).await.unwrap();
    let holders = world.catalog.projects_holding_session(session).await.unwrap();
    assert_eq!(holders.len(), 1, "{holders:?}");
    assert_eq!((holders[0].id, holders[0].name.as_str()), (last, "P1000"));

    add(&world.catalog, first, session, world.redcat.id).await.unwrap();
    let holders = world.catalog.projects_holding_session(session).await.unwrap();
    let held: Vec<_> = holders.iter().map(|holder| (holder.id, holder.name.as_str())).collect();
    assert_eq!(held, [(first, "P0000"), (last, "P1000")], "every holder, by name");
}

#[tokio::test]
async fn a_session_held_by_two_projects_lists_both_and_none_else() {
    let world = world().await;
    let session = world.session().await.id;
    admit(&world.catalog, session, Quality::Usable).await;
    let beta = world.project("Beta", Vec::new()).await;
    let alpha = world.project("Alpha", Vec::new()).await;
    world.project("Other", Vec::new()).await;
    add(&world.catalog, beta.id, session, world.redcat.id).await.unwrap();
    add(&world.catalog, alpha.id, session, world.redcat.id).await.unwrap();

    let holders = world.catalog.projects_holding_session(session).await.unwrap();
    let held: Vec<_> = holders.iter().map(|holder| holder.id).collect();
    assert_eq!(held, [alpha.id, beta.id]);
}

#[tokio::test]
async fn no_holder_a_removed_hold_and_a_repeated_add_read_plainly() {
    let world = world().await;
    let session = world.session().await.id;
    let project = world.project("Solo", Vec::new()).await;

    let none = world.catalog.projects_holding_session(session).await.unwrap();
    assert!(none.is_empty(), "no Project holds it yet: {none:?}");
    let unknown = world.catalog.projects_holding_session(Uuid::new_v4()).await.unwrap();
    assert!(unknown.is_empty(), "an unknown session is held by nothing: {unknown:?}");

    admit(&world.catalog, session, Quality::Usable).await;
    add(&world.catalog, project.id, session, world.redcat.id).await.unwrap();
    // A second add of a held session is refused or changes nothing; either way it lists once.
    let _ = add(&world.catalog, project.id, session, world.redcat.id).await;
    let once = world.catalog.projects_holding_session(session).await.unwrap();
    assert_eq!(once.len(), 1, "{once:?}");

    remove(&world.catalog, project.id, session).await;
    let removed = world.catalog.projects_holding_session(session).await.unwrap();
    assert!(
        removed.is_empty(),
        "a Project that let the session go no longer holds it: {removed:?}"
    );
}
