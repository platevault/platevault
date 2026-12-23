// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use sqlx::SqlitePool;

use super::*;
use persistence_core::Database;

async fn test_db() -> Database {
    let db = persistence_core::test_support::setup_db().await;
    db
}

fn sample_item(id: &str) -> InsertInboxItem<'_> {
    InsertInboxItem {
        id,
        root_id: "root-1",
        relative_path: "2025-10-10/lights",
        file_count: 20,
        content_signature: Some("sig-abc"),
        lane: "fits",
    }
}

/// Like `sample_item`, but with an explicit `relative_path` — needed
/// whenever a test inserts more than one item, since `sample_item`'s
/// fixed path collides on the `(root_id, relative_path, group_key)`
/// UNIQUE index once a second item shares it.
fn sample_item_at<'a>(id: &'a str, path: &'a str) -> InsertInboxItem<'a> {
    InsertInboxItem {
        id,
        root_id: "root-1",
        relative_path: path,
        file_count: 2,
        content_signature: Some("sig"),
        lane: "fits",
    }
}

mod crud_lists;
mod grouping_overrides;
mod source_groups;
mod stale_cleanup;
