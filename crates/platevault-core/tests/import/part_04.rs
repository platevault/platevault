// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// r6 findings 1 and 2: every Undo writes the raw before-image of the column
/// it changed, and an edit leaves a column it doesn't change byte for byte;
/// choices merge by role, never by position.
#[tokio::test]
#[allow(clippy::too_many_lines)] // one fixture walked through the four r6 cases in order
async fn split_undo_restores_the_raw_column_and_choices_merge_by_role() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let column = |name: &'static str| {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(format!(
                "SELECT {name} FROM import_operations WHERE id = ?1"
            )))
            .bind(preview.id.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap()
        }
    };
    let set = |name: &'static str, text: String| {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE import_operations SET {name} = ?2 WHERE id = ?1"
            )))
            .bind(preview.id.to_string())
            .bind(text)
            .execute(&mut conn)
            .await
            .unwrap();
        }
    };
    let choices = || async {
        serde_json::from_str::<Vec<serde_json::Value>>(&column("choices").await.unwrap()).unwrap()
    };
    let by_role = |all: &[serde_json::Value], role: &str| {
        all.iter().find(|choice| choice["role"] == role).cloned().unwrap()
    };

    // Adding a role keeps the metadata on the role already chosen.
    let calibration = fixture.calibration_id.unwrap();
    let op = library
        .choose_import_location(
            preview.id,
            preview.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    let mut all = choices().await;
    all[0]["future"] = serde_json::json!({"arr": [1, 2]});
    set("choices", serde_json::Value::from(all).to_string()).await;
    let op = library
        .choose_import_location(preview.id, op.revision, LocationRole::Calibration, calibration)
        .await
        .unwrap();
    let all = choices().await;
    assert_eq!(by_role(&all, "captures")["future"]["arr"], serde_json::json!([1, 2]), "{all:?}");

    // Choosing Captures again moves it from first to last (Astra's r6
    // probe): its metadata stays on Captures, none moves to Calibration.
    let op = library
        .choose_import_location(
            preview.id,
            op.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    let all = choices().await;
    assert_eq!(all.last().unwrap()["role"], "captures", "{all:?}");
    assert_eq!(by_role(&all, "captures")["future"]["arr"], serde_json::json!([1, 2]), "{all:?}");
    assert!(by_role(&all, "calibration").get("future").is_none(), "{all:?}");

    // Own limits with a newer build's member; an edit of something else
    // leaves the column, and the source identity, byte for byte.
    let own = library
        .set_import_split_limits(preview.id, op.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let mut split: serde_json::Value =
        serde_json::from_str(&column("split_override").await.unwrap()).unwrap();
    split["future"] = serde_json::json!({"arr": [1, 2]});
    let raw = split.to_string();
    set("split_override", raw.clone()).await;
    // An item row a newer build extended: the edit below leaves it byte for
    // byte, and Use Settings' Undo writes every row back exactly (break-it F1).
    let items = || {
        let url = url.clone();
        async move {
            let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query_as::<_, (i64, Option<String>, String, Option<String>, Option<Vec<u8>>)>(
                "SELECT seq, destination_location_id, detail, reason, destination_path \
                 FROM import_items WHERE op_id = ?1 ORDER BY seq",
            )
            .bind(preview.id.to_string())
            .fetch_all(&mut conn)
            .await
            .unwrap()
        }
    };
    {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query(
            "UPDATE import_items SET detail = json_set(detail, '$.future', json('{\"arr\":[1,2]}')) \
             WHERE op_id = ?1",
        )
        .bind(preview.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let rows = items().await;
    assert!(!rows.is_empty() && rows.iter().all(|row| row.2.contains("future")), "{rows:?}");
    let identity = column("source_identity").await;
    let own = library
        .choose_import_location(
            preview.id,
            own.revision,
            LocationRole::Captures,
            fixture.captures_id,
        )
        .await
        .unwrap();
    assert_eq!(column("split_override").await.as_deref(), Some(raw.as_str()));
    assert_eq!(column("source_identity").await, identity);
    assert_eq!(items().await, rows, "an edit that changes no item leaves each row byte for byte");

    // Use Settings clears it; its Undo puts the stored column and rows back exactly.
    let token = library.use_settings_split(preview.id, own.revision).await.unwrap().unwrap();
    assert_eq!(column("split_override").await, None);
    library.undo(&token).await.unwrap();
    assert_eq!(column("split_override").await.as_deref(), Some(raw.as_str()));
    assert_eq!(items().await, rows);
    let back = library.import_operation(preview.id).await.unwrap();
    assert_eq!((back.split_limits, back.split_overridden), (limits(10.0, 5.0), true));
}

/// r5 findings 2 and the late-fault test: Use Settings and its Undo keep
/// every stored key of the inputs they don't own (the source identity and the
/// choices), checked on the raw row after each; and neither touches any
/// catalog after its write commits.
#[tokio::test]
async fn use_settings_and_its_undo_keep_unknown_input_and_end_at_the_commit() {
    use sqlx::Connection;
    let fixture = Fixture::new().await;
    spread_night(&fixture.card, 14);
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let own = library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(10.0, 5.0)))
        .await
        .unwrap();
    let url = format!("sqlite://{}", fixture.temp.path().join("catalog.sqlite").display());
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query(
        "UPDATE import_operations SET \
         source_identity = json_set(source_identity, '$.futureField', 'unchanged'), \
         choices = CASE WHEN json_array_length(choices) > 0 \
           THEN json_set(choices, '$[0].futureChoice', 1) ELSE choices END \
         WHERE id = ?1",
    )
    .bind(preview.id.to_string())
    .execute(&mut raw)
    .await
    .unwrap();
    let stored = || async {
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&url).await.unwrap();
        let (identity, choices): (String, String) =
            sqlx::query_as("SELECT source_identity, choices FROM import_operations WHERE id = ?1")
                .bind(preview.id.to_string())
                .fetch_one(&mut conn)
                .await
                .unwrap();
        (
            serde_json::from_str::<serde_json::Value>(&identity).unwrap(),
            serde_json::from_str::<serde_json::Value>(&choices).unwrap(),
        )
    };
    let (identity, choices) = stored().await;
    let has_choice = choices.as_array().is_some_and(|all| !all.is_empty());
    let kept = |identity: &serde_json::Value, choices: &serde_json::Value| {
        assert_eq!(identity["futureField"], "unchanged", "{identity}");
        if has_choice {
            assert_eq!(choices[0]["futureChoice"], 1, "{choices}");
        }
    };
    kept(&identity, &choices);

    let (token, late) = Box::pin(persistence_library::Catalog::fence_after_commit_for_test(
        Box::pin(library.use_settings_split(preview.id, own.revision)),
    ))
    .await;
    let token = token.unwrap().unwrap();
    assert_eq!(late, 0, "Use Settings touched the catalog after its commit");
    let (identity, choices) = stored().await;
    kept(&identity, &choices);

    let (undone, late) = Box::pin(persistence_library::Catalog::fence_after_commit_for_test(
        Box::pin(library.undo(&token)),
    ))
    .await;
    undone.unwrap();
    assert_eq!(late, 0, "Undo touched the catalog after its commit");
    let (identity, choices) = stored().await;
    kept(&identity, &choices);
}

/// CF2 and the owner's answer of 2026-10-20: an import's own limits split
/// only its own lights. A light within an indexed session's limits of its
/// anchor rejoins that session, whatever the import's limits, and no label
/// the user never set is recorded.
#[tokio::test]
async fn a_later_import_with_its_own_limits_rejoins_a_standing_session() {
    let fixture = Fixture::new().await;
    let first = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1), Pointed::at(2)]);
    let preview = preview_of(&fixture, &first).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let standing = light_sessions(&fixture).await;
    assert_eq!(standing.len(), 1);

    let shots = [
        Pointed::at(10).offset(3.0),
        Pointed::at(11).offset(3.0),
        Pointed::at(20).offset(8.0),
        Pointed::at(21).offset(9.5),
        Pointed::at(22).offset(11.0),
    ];
    let second = card_with(&fixture, "late", &shots);
    let preview = preview_of(&fixture, &second).await;
    let narrow = fixture
        .library
        .set_import_split_limits(preview.id, preview.revision, Some(limits(2.0, 3.0)))
        .await
        .unwrap();
    assert_eq!(sizes(&narrow.sessions), [2, 2, 1], "its own lights split within 2′");
    fixture.run(&narrow, ImportMode::Copy, &fixture.trash()).await;

    let sessions = light_sessions(&fixture).await;
    let shape: Vec<(Uuid, usize)> =
        sessions.iter().map(|session| (session.id, session.asset_ids.len())).collect();
    assert_eq!(sessions.len(), 3, "{shape:?}");
    assert_eq!(sessions[0].id, standing[0].id, "the indexed session keeps its id");
    assert_eq!(sessions[0].asset_ids.len(), 5, "3′ rejoins it within its own 5′");
    assert_eq!((sessions[1].asset_ids.len(), sessions[2].asset_ids.len()), (2, 1));
    let recorded = |session: &Session| session.framing.as_ref().unwrap().split_limits;
    assert_eq!(recorded(&sessions[0]), limits(5.0, 5.0), "it keeps the limits of its intake");
    assert_eq!(recorded(&sessions[1]), limits(2.0, 3.0), "the import's sessions record its own");
    let assets = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
    assert!(
        assets.iter().all(|asset| asset.effective.framing_label.is_none()),
        "no framing label the user never set"
    );
}

/// D-W129: an import files its lights under their Target, but never over a
/// different Target the user already confirmed on the session they rejoin.
#[tokio::test]
async fn an_import_keeps_the_target_confirmed_on_the_session_its_lights_rejoin() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let pelican = saved_target_at_the_pointing(library).await;
    let first = card_with(&fixture, "dusk", &[Pointed::at(0), Pointed::at(1)]);
    let preview = preview_of(&fixture, &first).await;
    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(confirmed_targets(&fixture).await, [(2, Some(pelican.id))]);

    let chosen = saved_target_north(library, "Zeta Near", 1.0).await;
    let session = light_sessions(&fixture).await.remove(0);
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    library.catalog().associate_target(&[expected], chosen.id).await.unwrap();

    let second = card_with(&fixture, "late", &[Pointed::at(10), Pointed::at(11)]);
    let preview = preview_of(&fixture, &second).await;
    let seq = preview.sessions[0].items[0];
    let filed = library
        .choose_import_target(preview.id, preview.revision, seq, Some(pelican.id))
        .await
        .unwrap();
    fixture.run(&filed, ImportMode::Copy, &fixture.trash()).await;

    assert_eq!(
        confirmed_targets(&fixture).await,
        [(4, Some(chosen.id))],
        "the lights rejoin the session and its confirmed Target stands"
    );
}

#[tokio::test]
async fn the_import_list_reads_each_started_state_from_durable_status_and_filters_by_state() {
    use ImportListState::{Failed, Interrupted, Partial, Running, Settled};
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let running = started(&fixture, "running", &[0]).await;
    let interrupted = started(&fixture, "interrupted", &[10]).await;
    library.catalog().set_import_state(interrupted.id, ImportState::Interrupted).await.unwrap();
    let failed = started(&fixture, "failed", &[20, 21]).await;
    settle_with_failures(&fixture, &failed, 2).await;
    let partial = started(&fixture, "partial", &[30, 31]).await;
    settle_with_failures(&fixture, &partial, 1).await;
    let clean = preview_of(&fixture, &card_with(&fixture, "settled", &[Pointed::at(40)])).await;
    let settled = fixture.run(&clean, ImportMode::Copy, &fixture.trash()).await;
    let previewed =
        preview_of(&fixture, &card_with(&fixture, "previewed", &[Pointed::at(50)])).await;

    let expected = [
        (running.id, Running),
        (interrupted.id, Interrupted),
        (failed.id, Failed),
        (partial.id, Partial),
        (settled.id, Settled),
    ];
    let every =
        library.import_list(&[Running, Interrupted, Failed, Partial, Settled]).await.unwrap();
    let mut listed: Vec<(Uuid, ImportListState)> =
        every.iter().map(|entry| (entry.id, entry.state)).collect();
    listed.sort_by_key(|(id, _)| *id);
    let mut wanted = expected.to_vec();
    wanted.sort_by_key(|(id, _)| *id);
    assert_eq!(listed, wanted, "every started import once, a preview never");
    assert!(every.iter().all(|entry| entry.id != previewed.id));
    assert!(
        every.windows(2).all(|pair| pair[0].updated_at >= pair[1].updated_at),
        "most recently updated first"
    );
    let row = every.iter().find(|entry| entry.id == partial.id).unwrap();
    let record = library.catalog().import_record(partial.id).await.unwrap();
    assert_eq!(row.source_path, record.source_path);
    assert_eq!(row.updated_at, record.updated_at);
    assert_eq!((row.summary.imported, row.summary.failed), (1, 1));

    for (id, state) in expected {
        let only: Vec<(Uuid, ImportListState)> = library
            .import_list(&[state])
            .await
            .unwrap()
            .iter()
            .map(|entry| (entry.id, entry.state))
            .collect();
        assert_eq!(only, [(id, state)], "{state:?} only");
    }
    assert_eq!(library.import_list(&[]).await.unwrap(), []);
}

/// Home's Dismiss (owner's answer, 2026-11-02): a settled import that failed
/// or partly completed leaves the import list once dismissed, also after a
/// reopen, while its own page still reads it. A preview, a running, an
/// interrupted or a cleanly settled import is refused with nothing recorded.
#[tokio::test]
async fn a_dismissed_failed_or_partial_import_leaves_the_import_list_across_a_reopen() {
    use ImportListState::{Failed, Interrupted, Partial, Running, Settled};
    let every = [Running, Interrupted, Failed, Partial, Settled];
    let fixture = Fixture::new().await;
    let failed = started(&fixture, "failed", &[20, 21]).await;
    settle_with_failures(&fixture, &failed, 2).await;
    let partial = started(&fixture, "partial", &[30, 31]).await;
    settle_with_failures(&fixture, &partial, 1).await;
    let running = started(&fixture, "running", &[0]).await;
    let interrupted = started(&fixture, "interrupted", &[10]).await;
    let clean = preview_of(&fixture, &card_with(&fixture, "settled", &[Pointed::at(40)])).await;
    let settled = fixture.run(&clean, ImportMode::Copy, &fixture.trash()).await;
    let previewed =
        preview_of(&fixture, &card_with(&fixture, "previewed", &[Pointed::at(50)])).await;
    let Fixture { temp, library, .. } = fixture;
    library.catalog().set_import_state(interrupted.id, ImportState::Interrupted).await.unwrap();

    for id in [previewed.id, running.id, interrupted.id, settled.id] {
        let error = library.import_dismiss(id).await.unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{id}: {error:?}");
    }
    let unknown = library.import_dismiss(Uuid::new_v4()).await.unwrap_err();
    assert_eq!(unknown.code(), LibraryErrorCode::NotFound, "{unknown:?}");
    assert!(library.catalog().issue_dismissals().await.unwrap().is_empty(), "nothing recorded");

    library.import_dismiss(failed.id).await.unwrap();
    library.import_dismiss(partial.id).await.unwrap();
    library.import_dismiss(partial.id).await.unwrap();
    let mut kept = vec![running.id, interrupted.id, settled.id];
    kept.sort();
    assert_eq!(listed(&library, &every).await, kept, "the dismissed imports leave the list");
    assert_eq!(listed(&library, &[Failed, Partial]).await, Vec::<Uuid>::new());
    assert_eq!(
        library.import_operation(failed.id).await.unwrap().state,
        ImportState::Settled,
        "its own page still reads it"
    );
    assert!(library.issues().await.unwrap().dismissed.is_empty(), "no current issue is hidden");
    drop(library);

    let reopened = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
    assert_eq!(listed(&reopened, &every).await, kept, "kept across a reopen");
}

/// Before Home read `import_list` it took stopped imports from the issues
/// not dismissed, so a dismissed interrupted-import issue (D-W158) hid the
/// row; the list keeps that. Retry forgets the dismissal, so interrupting
/// the import again lists it again.
#[tokio::test]
async fn a_dismissed_interrupted_import_issue_leaves_the_import_list_until_retry() {
    use ImportListState::{Interrupted, Running};
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let catalog = library.catalog();
    let import = started(&fixture, "interrupted", &[10]).await;
    catalog.set_import_state(import.id, ImportState::Interrupted).await.unwrap();
    assert_eq!(listed(library, &[Interrupted]).await, [import.id]);

    let view = library.issues().await.unwrap();
    let issue = view
        .issues
        .iter()
        .find(|issue| {
            issue.kind == IssueKind::WorkInterrupted
                && issue.owner == IssueOwner::Operation { id: import.id }
        })
        .unwrap_or_else(|| panic!("the interrupted import's issue: {view:#?}"));
    library.dismiss_issue(&issue.fingerprint).await.unwrap();
    assert_eq!(
        listed(library, &[Interrupted]).await,
        Vec::<Uuid>::new(),
        "its dismissed issue hides it"
    );

    catalog.set_import_state(import.id, ImportState::Running).await.unwrap();
    assert_eq!(listed(library, &[Running]).await, [import.id], "a running import has no issue");
    catalog.set_import_state(import.id, ImportState::Interrupted).await.unwrap();
    assert_eq!(listed(library, &[Interrupted]).await, [import.id], "Retry forgot the dismissal");
}

/// One rule for falling short: a Move import that kept a source whose kept
/// copy is unproven reads Partial in the import list, through the catalog's
/// prefilter too, as its run page reads it partial (`failed_verification`).
/// A source kept for another reason (no OS Trash) falls short of nothing.
#[tokio::test]
async fn a_settled_import_that_kept_an_unproven_source_reads_partial() {
    use ImportListState::{Failed, Partial, Settled};
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let catalog = library.catalog();
    let mut imports = Vec::new();
    for (name, code) in
        [("unproven", ReasonCode::KeptCopyUnproven), ("no-trash", ReasonCode::TrashUnsupported)]
    {
        let shots = [Pointed::at(60), Pointed::at(61)];
        let preview = preview_of(&fixture, &card_with(&fixture, name, &shots)).await;
        let import =
            library.start_import(preview.id, preview.revision, ImportMode::Move).await.unwrap();
        let record = catalog.import_record(import.id).await.unwrap();
        let outcomes: Vec<ImportItemRecord> = record
            .items
            .into_iter()
            .filter(|record| record.item.phase == ImportItemPhase::Pending)
            .enumerate()
            .map(|(index, mut record)| {
                record.item.landed = true;
                if index == 0 {
                    record.item.phase = ImportItemPhase::SourceKept;
                    record.item.reason = Some(ItemReason::new(code, "kept"));
                } else {
                    record.item.phase = ImportItemPhase::Moved;
                }
                record
            })
            .collect();
        assert_eq!(outcomes.len(), 2, "{name}");
        catalog.record_import_progress(import.id, &outcomes).await.unwrap();
        catalog.set_import_state(import.id, ImportState::Settled).await.unwrap();
        imports.push(import.id);
    }
    let [unproven, no_trash] = imports[..] else { unreachable!() };

    let summary = library.import_operation(unproven).await.unwrap().summary;
    assert_eq!(
        (summary.imported, summary.failed, summary.uncertain, summary.failed_verification),
        (2, 0, 0, 1),
        "the run page reads it partial"
    );
    assert_eq!(listed(library, &[Partial]).await, [unproven], "the prefilter reads it");
    assert_eq!(listed(library, &[Failed]).await, Vec::<Uuid>::new());
    assert_eq!(listed(library, &[Settled]).await, [no_trash]);
    library.import_dismiss(unproven).await.unwrap();
    assert_eq!(listed(library, &[Partial]).await, Vec::<Uuid>::new());
}

#[tokio::test]
async fn a_location_reports_its_free_space_until_it_cannot_be_probed_then_unknown() {
    let fixture = Fixture::new().await;
    let captures = |locations: Vec<Location>| {
        let location =
            locations.into_iter().find(|location| location.id == fixture.captures_id).unwrap();
        (location.free_bytes, location.used_bytes, location.low_space)
    };
    let (free, used, low) = captures(fixture.library.list_locations().await.unwrap());
    assert!(
        free.is_some() && used.is_some_and(|used| used > 0) && low.is_some(),
        "an online location is probed: {free:?} {used:?} {low:?}"
    );

    let moved = fixture.temp.path().join("Captures elsewhere");
    fs::rename(&fixture.captures, &moved).unwrap();
    assert_eq!(
        captures(fixture.library.list_locations().await.unwrap()),
        (None, None, None),
        "a root that fails validation is unknown, never zero"
    );
    fs::rename(&moved, &fixture.captures).unwrap();

    fixture
        .library
        .catalog()
        .mark_location_unavailable(fixture.captures_id, Availability::Offline, "ejected")
        .await
        .unwrap();
    assert_eq!(
        captures(fixture.library.list_locations().await.unwrap()),
        (None, None, None),
        "an offline location is unknown, never zero"
    );
}

/// PRJ-FR-17 item 4 (owner's answer, 2026-11-02): a Location is low on space
/// under the share Settings › Locations saves, 10% of its volume's capacity
/// by default; the share survives a reopen, and one outside 1 to 50 is
/// refused naming `storage.lowSpacePercent` with nothing stored. Wiring
/// only: the test volume's free share is not this test's to move, so the
/// boundary itself is the `library.rs` unit test's.
#[tokio::test]
async fn a_location_is_low_under_the_saved_share_of_its_volume_which_defaults_to_10() {
    let Fixture { temp, library, captures_id, .. } = Fixture::new().await;
    let probed = |locations: Vec<Location>| {
        let location = locations.into_iter().find(|location| location.id == captures_id).unwrap();
        location.low_space.is_some() && location.used_bytes.is_some()
    };
    let record = library.workflow_settings().await.unwrap();
    assert_eq!(
        (record.settings.storage, record.revision),
        (StorageSettings { low_space_percent: 10, default_archive: None }, 0),
        "10% by default, with nothing saved"
    );
    assert!(probed(library.list_locations().await.unwrap()), "probed under the default share");

    let save = |percent: u32, expected: Revision| {
        let library = Arc::clone(&library);
        async move {
            let settings = WorkflowSettings {
                storage: StorageSettings { low_space_percent: percent, default_archive: None },
                ..WorkflowSettings::default()
            };
            library.save_workflow_settings(expected, &settings).await
        }
    };
    let mut revision = 0;
    for percent in [1, 50] {
        revision = save(percent, revision).await.unwrap().revision;
        assert!(probed(library.list_locations().await.unwrap()), "probed under {percent}%");
    }
    let at_50 = StorageSettings { low_space_percent: 50, default_archive: None };

    for refused in [0, 51] {
        let error = save(refused, revision).await.unwrap_err();
        assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{refused}: {error:?}");
        assert_eq!(
            error.field().map(FieldPath::as_str),
            Some("storage.lowSpacePercent"),
            "{refused}"
        );
    }
    drop(library);

    let reopened = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
    let record = reopened.workflow_settings().await.unwrap();
    assert_eq!(
        (record.settings.storage, record.revision),
        (at_50, revision),
        "kept across a reopen; no refusal stored"
    );
    assert!(probed(reopened.list_locations().await.unwrap()), "probed after a reopen");
}

#[tokio::test]
async fn review_checks_flats_against_the_lights_confirmed_rig() {
    let fixture = Fixture::new().await;
    confirmed_redcat(&fixture).await;
    let card = &fixture.card;
    // Every header flat matching reads, so only the rig can leave it unknown.
    let full = |path: &str, kind: &str, exposure: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("FILTER", "'Ha'"),
            ("EXPTIME", exposure),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("TELESCOP", TELESCOPE),
            ("FOCALLEN", "250"),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
            ("ROTATANG", "0.0"),
        ];
        if kind == "'LIGHT'" {
            keywords.push(("OBJECT", "'NGC7000'"));
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/a_001.fits", "LIGHT", "300", "2026-04-12T22:00:00");
    full("lights/b_001.fits", "LIGHT", "300", "2026-04-15T22:00:00");
    full("flats/flat_Ha_001.fits", "FLAT", "2", "2026-04-12T21:00:00");

    let preview = fixture.preview().await;
    let flat_seq = item(&preview, "flats/flat_Ha_001.fits").seq;
    assert!(item(&preview, "lights/a_001.fits").rig.is_some(), "routing confirms RedCat");
    match &kind_review(session_of(&preview, "lights/a_001.fits"), InputKind::Flat).state {
        ImportKindState::Pinned { input } => assert_eq!(input.items, [flat_seq]),
        other => panic!("same-night flats on the confirmed rig pin: {other:?}"),
    }
    match &kind_review(session_of(&preview, "lights/b_001.fits"), InputKind::Flat).state {
        ImportKindState::Suggested { input, .. } => assert_eq!(input.items, [flat_seq]),
        other => panic!("flats three nights earlier are suggested: {other:?}"),
    }
}

#[tokio::test]
async fn moving_a_split_slider_keeps_each_sessions_calibration() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("lights/ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    flat(&card.join("flats/flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let preview = fixture.preview().await;
    let split = fixture.library.preview_import_split(preview.id, &limits(5.0, 5.0)).await.unwrap();
    let [session] = split.as_slice() else { panic!("one light session") };
    assert_eq!(session.calibration, preview.sessions[0].calibration);
    assert!(!session.calibration.is_empty(), "each kind is shown");
}

#[tokio::test]
async fn start_accepts_only_the_suggestion_review_showed() {
    let fixture = Fixture::new().await;
    // Library flats three nights before the lights: suggested, not pinned.
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let ImportKindState::Suggested { input, .. } =
        &kind_review(&preview.sessions[0], InputKind::Flat).state
    else {
        panic!("F1 is suggested: {:?}", preview.sessions[0].calibration)
    };
    let f1 = input.input_id.expect("a library input");
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(input),
        )
        .await
        .unwrap();

    // Better flats reach the library after review: a night closer.
    flat(&fixture.captures.join("flats/F2_001.fits"), "Ha", "2026-04-10T21:00:00");
    index_captures(&fixture).await;
    let trash = fixture.trash();
    let done = fixture.run(&accepted, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    match &calibration.flat {
        PinState::Suggested { target, .. } => {
            assert_ne!(target.input.id(), f1, "the premise: F2 replaced F1 as the suggestion");
        }
        other => panic!("F2 was never reviewed, so it stays a suggestion: {other:?}"),
    }
}

#[tokio::test]
async fn accept_refuses_a_suggestion_that_changed_after_review() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let f1 = suggested_flat(&preview.sessions[0]);

    // Better flats reach the library between review and Accept.
    flat(&fixture.captures.join("flats/F2_001.fits"), "Ha", "2026-04-10T21:00:00");
    index_captures(&fixture).await;
    let accept = |revision, shown| {
        fixture.library.choose_import_calibration(
            preview.id,
            revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            shown,
        )
    };
    let stale = accept(preview.revision, Some(&f1)).await;
    assert!(
        matches!(stale, Err(LibraryError::Conflict { .. })),
        "F1 is no longer shown: {stale:?}"
    );

    // Review reads the preview again and shows F2; accepting it pins F2.
    let again = fixture.library.import_operation(preview.id).await.unwrap();
    let f2 = suggested_flat(&again.sessions[0]);
    assert_ne!(f2, f1, "the premise: F2 replaced F1 as the suggestion");
    let accepted = accept(again.revision, Some(&f2)).await.unwrap();
    let trash = fixture.trash();
    fixture.run(&accepted, ImportMode::Copy, &trash).await;
    let (_, calibration) = session_flat(&fixture).await;
    match &calibration.flat {
        PinState::Pinned { target, origin: PinOrigin::Confirmed } => {
            assert_eq!(Some(target.input.id()), f2.input_id, "the shown F2 is confirmed");
        }
        other => panic!("the shown F2 is confirmed: {other:?}"),
    }
}

/// #2407 against #2404: one path applies a review answer (`answers.rs`), so
/// an Accept is written once, and a Retry of it and a second run write
/// nothing more; and a No whose session gained a light after Start (so it
/// is not the frozen session) never writes it and is recorded unapplied.
#[tokio::test]
async fn a_review_answer_applies_exactly_once_and_never_to_a_changed_frozen_session() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            preview.sessions[0].items[0],
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&suggested_flat(&preview.sessions[0])),
        )
        .await
        .unwrap();
    let done = fixture.run(&accepted, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(done.state, ImportState::Settled);
    let (session, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(&calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "{:?}",
        calibration.flat
    );
    assert_eq!(flat_writes(&fixture, session).await, 1, "the Accept is written once");
    let answers = library.catalog().import_record(done.id).await.unwrap().answers;
    assert_eq!(answers.len(), 1, "one answer: {answers:?}");
    library.retry_import_answer(done.id, answers[0].seq).await.unwrap();
    library.run_import(done.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(flat_writes(&fixture, session).await, 1, "Retry and a second run write nothing");

    // A No for a light session that is no longer the one Start froze.
    light(&fixture.card.join("ha_101.fits"), Some("NGC7000"), "Ha", "2026-04-20T22:00:00");
    let second = fixture.preview().await;
    let no = Some(ImportCalibrationChoice::No);
    let answered = library
        .choose_import_calibration(
            second.id,
            second.revision,
            item(&second, "ha_101.fits").seq,
            InputKind::Flat,
            no,
            None,
        )
        .await
        .unwrap();
    let started =
        library.start_import(answered.id, answered.revision, ImportMode::Copy).await.unwrap();
    let landing = fixture.destination(item(&started, "ha_101.fits"));
    light(&landing.with_file_name("late.fits"), Some("NGC7000"), "Ha", "2026-04-20T22:05:00");
    index_captures(&fixture).await;
    let ran = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    for listed in light_sessions(&fixture).await {
        let status =
            library.catalog().session_calibration(listed.id, InventoryProbe::default()).await;
        let flat = status.unwrap().calibration.flat;
        assert!(!matches!(flat, PinState::Declined { .. }), "no session is declined: {flat:?}");
    }
    let kind = ImportDecisionKind::Calibration { input: InputKind::Flat };
    assert_eq!(unapplied(&fixture, ran.id, "ha_101.fits").await, [kind]);
}

#[tokio::test]
async fn start_confirms_the_reviewed_suggestion() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            preview.sessions[0].items[0],
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&suggested_flat(&preview.sessions[0])),
        )
        .await
        .unwrap();
    let trash = fixture.trash();
    fixture.run(&accepted, ImportMode::Copy, &trash).await;
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(&calibration.flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the reviewed F1 is confirmed: {:?}",
        calibration.flat
    );
}

// PR-justified: recovery cut off at any step must keep every user decision (ADR-0010 crash recovery); nightly is too late for a lost decision.
/// #2407 r9 review, and the class: recovery advances only from what is
/// recorded and never rewrites a user decision, so it is idempotent. The
/// accepted-flat Copy stops after its copy landed, before indexing. Then
/// recovery (the next `Library::open`) stops after each of its steps in
/// turn, and the catalog is opened twice more. Each arm must read, after
/// each open and after Retry, exactly as the arm whose recovery ran without
/// a stop; and after Retry, as the Copy that never stopped: Settled, F1
/// Pinned by the user (Confirmed).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recovery_stopped_at_any_step_keeps_every_user_decision() {
    // The Copy that never stops, and the step it indexes at.
    let (whole, import, f1, steps) = accepted_flat_copy(0).await;
    let never_stopped = seen(&whole.library, import, f1).await;
    assert_eq!(never_stopped.sessions[0][1], "pinned Confirmed F1", "{never_stopped:?}");
    let indexing = steps.iter().position(|step| step == "decisions").expect("indexing");
    assert!(indexing > 0, "steps: {steps:?}");

    // Control: recovery runs to the end, then two more opens.
    let (fixture, import, f1, _) = accepted_flat_copy(indexing).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let recovered = Library::open_checked(&catalog, recorded_steps(0)).await.unwrap();
    let recovery = steps_taken();
    let control = seen(&recovered, import, f1).await;
    assert_eq!(control.state, ImportState::Interrupted, "Retry is offered");
    assert_eq!(control.sessions, never_stopped.sessions, "the decision stands at once");
    for again in 0..2 {
        let reopened = Library::open(&catalog, None).await.unwrap();
        assert_eq!(seen(&reopened, import, f1).await, control, "open {again}: idempotent");
    }
    let retried = recovered.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(retried.state, ImportState::Settled);
    let control_retried = seen(&recovered, import, f1).await;
    assert_eq!(control_retried, never_stopped, "after Retry, as if it never stopped");
    assert!(recovery.len() >= 6, "recovery has its steps: {recovery:?}");
    eprintln!("run stopped after step {indexing} of {steps:?}; recovery steps {recovery:?}");

    // Each arm: recovery stops after step k.
    for k in 1..=recovery.len() {
        if !support::sampled(k, recovery.len()) {
            continue;
        }
        let (fixture, import, f1, _) = accepted_flat_copy(indexing).await;
        let catalog = fixture.temp.path().join("catalog.sqlite");
        let check = recorded_steps(k);
        let path = catalog.clone();
        let opened = tokio::spawn(async move { Library::open_checked(&path, check).await }).await;
        let step = &recovery[k - 1];
        assert!(opened.is_err_and(|stopped| stopped.is_panic()), "k {k} ({step}): stopped");
        let mut last = None;
        for again in 0..2 {
            let reopened = Library::open(&catalog, None).await.unwrap();
            assert_eq!(
                seen(&reopened, import, f1).await,
                control,
                "k {k} ({step}), open {again}: as the recovery that ran through"
            );
            last = Some(reopened);
        }
        let reopened = last.unwrap();
        let retried = reopened.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
        assert_eq!(retried.state, ImportState::Settled, "k {k} ({step})");
        assert_eq!(
            seen(&reopened, import, f1).await,
            never_stopped,
            "k {k} ({step}): after Retry, as if it never stopped"
        );
    }
}

#[tokio::test]
async fn a_pin_changed_after_review_survives_start() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    let trash = fixture.trash();
    // F3, library flats three nights after the lights.
    flat(&fixture.captures.join("flats/F3_001.fits"), "Ha", "2026-04-15T21:00:00");
    index_captures(&fixture).await;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let first = fixture.preview().await;
    fixture.run(&first, ImportMode::Move, &trash).await;
    let (session_id, calibration) = session_flat(&fixture).await;
    let PinState::Suggested { target, .. } = &calibration.flat else {
        panic!("F3 is suggested: {:?}", calibration.flat)
    };
    let f3 = target.input;
    fixture
        .library
        .catalog()
        .decline_calibration(&[(session_id, calibration.generation)], InputKind::Flat)
        .await
        .unwrap();

    // F2, same-night flats, offered as "Also use for" and ticked in review.
    flat(&card.join("flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");
    let second = fixture.preview().await;
    let set = &second.receiving[0];
    assert_eq!(
        set.also_use_for.iter().map(|receiver| receiver.session_id).collect::<Vec<_>>(),
        [session_id]
    );
    let ticked = fixture
        .library
        .choose_import_repin(second.id, second.revision, set.items[0], session_id, true)
        .await
        .unwrap();

    // Then the user pins F3 by hand before starting.
    let (_, calibration) = session_flat(&fixture).await;
    fixture
        .library
        .reassign_calibration(session_id, InputKind::Flat, f3, calibration.generation, None)
        .await
        .unwrap();
    // The pin moved the session's calibration since the tick: Start refuses
    // the review, which shows the tick taken back.
    let stale = fixture.library.start_import(ticked.id, ticked.revision, ImportMode::Copy).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{:?}", stale.map(|v| v.revision));
    let current = fixture.library.import_operation(ticked.id).await.unwrap();
    assert!(
        current.items.iter().all(|item| item.repin_opt_ins.is_empty()),
        "the tick is taken back"
    );
    let done = fixture.run(&current, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    match &calibration.flat {
        PinState::Pinned { target, .. } => {
            assert_eq!(target.input.id(), f3.id(), "the later pin of F3 survives Start");
        }
        other => panic!("F3 stays pinned: {other:?}"),
    }
}

#[tokio::test]
async fn review_shows_each_new_sessions_calibration_before_anything_is_written() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("lights/ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    light(&card.join("lights/ha_002.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:05:00");
    flat(&card.join("flats/flat_Ha_001.fits"), "Ha", "2026-04-12T21:00:00");

    let preview = fixture.preview().await;
    let [session] = preview.sessions.as_slice() else { panic!("one light session") };
    let flat_seq = item(&preview, "flats/flat_Ha_001.fits").seq;
    match &kind_review(session, InputKind::Flat).state {
        ImportKindState::Pinned { input } | ImportKindState::Suggested { input, .. } => {
            assert_eq!(input.input_id, None, "the import's own flats");
            assert_eq!(input.items, [flat_seq]);
        }
        other => panic!("the import's flats match: {other:?}"),
    }
    assert_eq!(kind_review(session, InputKind::Bias).state, ImportKindState::NotFound);
    assert_eq!(kind_review(session, InputKind::Bias).choice, None);
    assert!(
        preview.receiving.iter().all(|set| set.used_for.is_empty()),
        "no library session waits yet"
    );
    assert!(files_below(&fixture.captures).is_empty(), "the preview writes nothing");
}

#[tokio::test]
async fn a_no_chosen_in_review_is_recorded_on_the_imported_session() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let stale = fixture
        .library
        .choose_import_calibration(
            preview.id,
            0,
            seq,
            InputKind::Bias,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let chosen = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Bias,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let bias = kind_review(&chosen.sessions[0], InputKind::Bias);
    assert_eq!(bias.choice, Some(ImportCalibrationChoice::No));

    let trash = fixture.trash();
    let done = fixture.run(&chosen, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled);
    let (_, calibration) = session_flat(&fixture).await;
    assert!(
        matches!(calibration.bias, PinState::Declined { .. }),
        "No bias, as chosen: {:?}",
        calibration.bias
    );
    assert_eq!(calibration.flat, PinState::Unresolved, "an unanswered kind waits");
}

/// STO-IMP-AC-11: a kind left for later never holds the import back, and its
/// session lands in "Needs calibration" with that kind, while a No beside it
/// is declined.
#[tokio::test]
async fn a_kind_left_for_later_lands_the_session_in_needs_calibration() {
    let fixture = Fixture::new().await;
    let card = &fixture.card;
    light(&card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let later = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Later),
            None,
        )
        .await
        .unwrap();
    let chosen = fixture
        .library
        .choose_import_calibration(
            later.id,
            later.revision,
            seq,
            InputKind::Bias,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        kind_review(&chosen.sessions[0], InputKind::Flat).choice,
        Some(ImportCalibrationChoice::Later)
    );

    let trash = fixture.trash();
    let done = fixture.run(&chosen, ImportMode::Copy, &trash).await;
    assert_eq!(done.state, ImportState::Settled, "import never waits on calibration");
    let (session_id, calibration) = session_flat(&fixture).await;
    assert_eq!(calibration.flat, PinState::Unresolved, "Later pins nothing");
    assert!(matches!(calibration.bias, PinState::Declined { .. }), "{:?}", calibration.bias);
    let queue =
        fixture.library.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
    let waiting = queue
        .iter()
        .find(|needs| needs.session_id == session_id)
        .unwrap_or_else(|| panic!("the session waits in Needs calibration: {queue:#?}"));
    assert!(
        waiting.needs.contains(&CalibrationNeed::Unsettled { kind: InputKind::Flat }),
        "the flat is what it waits for: {waiting:#?}"
    );
    assert!(
        !waiting.needs.contains(&CalibrationNeed::Unsettled { kind: InputKind::Bias }),
        "{waiting:#?}"
    );
}

/// STO-IMP-AC-11: the alias chosen for darks and bias of a shared model
/// drives what each new light session is offered. Two nights of lights sit on
/// a rig whose camera changed between them (A, then B), so a dark of A is
/// no match for the second night and a dark of B none for the first.
#[tokio::test]
async fn the_chosen_alias_decides_which_darks_and_bias_each_night_is_offered() {
    let fixture = Fixture::new().await;
    let rig_id = confirmed_redcat(&fixture).await;
    let (a, b) = two_cameras(&fixture.library).await;
    for (from, camera) in
        [(time::macros::date!(2026 - 01 - 01), &a), (time::macros::date!(2026 - 04 - 13), &b)]
    {
        let version = RigVersion {
            id: Uuid::new_v4(),
            rig_id,
            valid_from: from,
            optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
            rotator: RotatorPresence::Absent,
        };
        fixture.library.catalog().add_rig_version(&version).await.unwrap();
    }
    let card = &fixture.card;
    let full = |path: &str, kind: &str, exposure: &str, start: &str| {
        let (kind, start) = (format!("'{kind}'"), format!("'{start}'"));
        let mut keywords = vec![
            ("IMAGETYP", kind.as_str()),
            ("EXPTIME", exposure),
            ("GAIN", "100"),
            ("DATE-OBS", start.as_str()),
            ("INSTRUME", CAMERA),
            ("XBINNING", "1"),
            ("YBINNING", "1"),
        ];
        if kind == "'LIGHT'" {
            keywords.extend([
                ("FILTER", "'Ha'"),
                ("OBJECT", "'NGC7000'"),
                ("TELESCOP", TELESCOPE),
                ("FOCALLEN", "250"),
                ("ROTATANG", "0.0"),
            ]);
        }
        frame(&card.join(path), &keywords);
    };
    full("lights/first.fits", "LIGHT", "300", "2026-04-12T22:00:00");
    full("lights/second.fits", "LIGHT", "300", "2026-04-14T22:00:00");
    full("darks/dark_1.fits", "DARK", "300", "2026-04-13T12:00:00");
    full("bias/bias_1.fits", "BIAS", "0", "2026-04-13T12:05:00");

    let preview = fixture.preview().await;
    assert!(item(&preview, "lights/first.fits").rig.is_some(), "routing confirms RedCat");
    let calibration = seqs(&preview, &["darks/dark_1.fits", "bias/bias_1.fits"]);
    assert!(item(&preview, "darks/dark_1.fits").camera.is_some(), "the shared model asks");
    assert!(item(&preview, "bias/bias_1.fits").camera.is_some(), "bias asks too");

    let chosen = fixture
        .library
        .choose_import_camera(preview.id, preview.revision, &calibration, a.id)
        .await
        .unwrap();
    let (first, second) =
        (session_of(&chosen, "lights/first.fits"), session_of(&chosen, "lights/second.fits"));
    for kind in [InputKind::Dark, InputKind::Bias] {
        assert!(
            offered(first, kind),
            "A's {kind:?} suit the night A shot: {:?}",
            first.calibration
        );
        assert!(
            !offered(second, kind),
            "A's {kind:?} are another camera's for the night B shot: {:?}",
            second.calibration
        );
    }

    let chosen = fixture
        .library
        .choose_import_camera(chosen.id, chosen.revision, &calibration, b.id)
        .await
        .unwrap();
    let (first, second) =
        (session_of(&chosen, "lights/first.fits"), session_of(&chosen, "lights/second.fits"));
    for kind in [InputKind::Dark, InputKind::Bias] {
        assert!(!offered(first, kind), "B's {kind:?} are no match for the night A shot");
        assert!(offered(second, kind), "B's {kind:?} suit the night B shot");
    }
}
