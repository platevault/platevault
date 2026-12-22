// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use platevault_model::{ExpectedTree, NativePath};

use super::*;
use super::{project_state_support, support};

// A reserved Apply that a second connection then drops between the id
// read and the journal read: the snapshot reader still returns it whole.
#[tokio::test]
async fn unsettled_applies_read_ids_and_journals_from_one_snapshot() {
    let world = project_state_support::world().await;
    let project = world.project("Apply", Vec::new()).await;
    let inputs = world.catalog.apply_inputs(project.id).await.unwrap();
    let dir = world.fx.temp.path();
    let expected = ExpectedTree {
        root: NativePath::from_path(dir),
        root_identity: support::folder_identity(dir).unwrap(),
        view: None,
        building: None,
        previous: None,
        root_owned: true,
    };
    let reserved = world
        .catalog
        .reserve_apply(&ApplyReservation {
            project_id: project.id,
            desired_revision: inputs.desired_revision,
            basis_digest: &inputs.basis_digest,
            names: &[],
            expected: &expected,
            previous_gone: false,
        })
        .await
        .unwrap();
    let mut conn = world.catalog.reader().await.unwrap();
    let read = read_unsettled_applies(&mut conn, || async {
        let mut writer = world.catalog.writer().await.unwrap();
        sqlx::query("DELETE FROM apply_operations WHERE operation_id = ?1")
            .bind(reserved.operation_id.to_string())
            .execute(&mut *writer)
            .await
            .unwrap();
        drop(writer);
    })
    .await
    .unwrap();
    drop(conn);
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(world.catalog.unsettled_applies().await.unwrap(), []);
}
