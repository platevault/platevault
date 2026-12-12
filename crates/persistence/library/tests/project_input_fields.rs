// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A refused Project input list names its field on the wire (spec 063
//! FR-045, SC-015): the empty list, or the position of its repeated entry.
//! These refusals come before the Project is read, so none is needed.
#![cfg(unix)]

mod support;

use persistence_library::Catalog;
use platevault_model::{FrameChoice, LibraryError, LibraryErrorCode};
use support::*;
use uuid::Uuid;

fn wire(error: &LibraryError) -> String {
    assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{error:?}");
    let field = error.field().unwrap_or_else(|| panic!("{error:?} names no field")).to_string();
    let response = error.response(None, None).field.map(|field| field.to_string());
    assert_eq!(response.as_deref(), Some(field.as_str()), "the wire names the field");
    field
}

#[tokio::test]
async fn project_input_lists_name_the_empty_list_and_the_repeated_entry() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (project, one, two) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());

    let none = catalog.set_project_frames(project, 1, &[], FrameChoice::Exclude).await;
    assert_eq!(wire(&none.unwrap_err()), "captureKeys");
    let twice =
        catalog.set_project_frames(project, 1, &[one, two, one], FrameChoice::Include).await;
    assert_eq!(wire(&twice.unwrap_err()), "captureKeys.2");

    let removed = catalog.remove_project_sessions(project, 1, &[one, one]).await;
    assert_eq!(wire(&removed.unwrap_err()), "sessions.1");
    let moved = catalog.move_project_sessions(project, 1, &[two, one, two], Uuid::new_v4()).await;
    assert_eq!(wire(&moved.unwrap_err()), "sessions.2");
}
