// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Confirm the master row `a/b.fits` an earlier scan stored under the old
/// text of the file `a\b.fits`, classified on the light frame now at
/// `a/b.fits`, while a scan commits between the stale-master check at the
/// top of `confirm` and the plan. No row for `a\b.fits` is there when
/// confirm starts, so that check finds nothing stale. A trigger on the plan
/// insert writes what the scan writes: the master row for `a\b.fits` under
/// its own text and, with `scan_reads_old_path`, the deletion of the old
/// row, which the scan retires when it reads the light frame at `a/b.fits`.
/// Either way no plan may be made from the old row, and nothing `pick`
/// would have written may be left.
#[cfg(not(windows))]
async fn assert_no_plan_when_a_scan_lands_mid_confirm(
    scan_reads_old_path: bool,
    pick: Option<AttributionPick>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let nested = tmp.path().join("a");
    std::fs::create_dir(&nested).unwrap();
    write_fits(
        &nested,
        "b.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    let db = test_db().await;
    setup_classified_item(&db, "old-master", "classified", Some("light"), "sig-old", &["a/b.fits"])
        .await;
    let chosen_attribution = match pick {
        Some(pick) => Some(seed_attribution_pick(&db, "old-master", "a/b.fits", pick).await),
        None => None,
    };
    sqlx::query(
        "UPDATE inbox_items SET relative_path = 'a/b.fits', is_master_item = 1
         WHERE id = 'old-master'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    install_scan_on_plan_insert(&db, scan_reads_old_path).await;

    let result = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "old-master".to_owned(),
            content_signature: "sig-old".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution,
        },
    )
    .await;

    let err = result.expect_err("no plan may be made from the stale old-text row");
    assert_eq!(err.code, ErrorCode::InboxItemNotFound);
    let count = |sql: &'static str| {
        let pool = db.pool().clone();
        async move { sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap() }
    };
    assert_eq!(count("SELECT COUNT(*) FROM plans").await, 0, "no plan is left behind");
    assert_eq!(count("SELECT COUNT(*) FROM plan_items").await, 0);
    assert_eq!(count("SELECT COUNT(*) FROM inbox_plan_links").await, 0);
    let paths: Vec<String> =
        sqlx::query_scalar("SELECT relative_path FROM inbox_items ORDER BY relative_path")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(paths, ["a\\b.fits"], "the old row is gone; the scan's own row stays");
    if let Some(pick) = pick {
        assert_no_attribution_left(&db, pick).await;
    }
}

/// The scan [`assert_no_plan_when_a_scan_lands_mid_confirm`] lets commit
/// when confirm inserts the plan: it stores the master row for `a\b.fits`
/// and, with `reads_old_path`, deletes the old row `old-master`.
#[cfg(not(windows))]
async fn install_scan_on_plan_insert(db: &Database, reads_old_path: bool) {
    sqlx::query(
        r"CREATE TRIGGER scan_stores_backslash_row AFTER INSERT ON plans BEGIN
            INSERT INTO inbox_items
                (id, root_id, relative_path, file_count, discovered_at, last_scanned_at,
                 content_signature, state, lane, format, is_master_item, master_frame_type)
            VALUES ('new-master', 'root-1', 'a\b.fits', 1, datetime('now'), datetime('now'),
                    '', 'pending_classification', 'fits', 'fits', 1, 'dark');
        END",
    )
    .execute(db.pool())
    .await
    .unwrap();
    if reads_old_path {
        sqlx::query(
            "CREATE TRIGGER scan_retires_old_row AFTER INSERT ON plans BEGIN
                DELETE FROM inbox_items WHERE id = 'old-master';
            END",
        )
        .execute(db.pool())
        .await
        .unwrap();
    }
}

/// A scan that cannot read the light frame at `a/b.fits` keeps the old row
/// and stores the master row for `a\b.fits`. The database alone then shows
/// the old row is stale.
#[cfg(not(windows))]
#[tokio::test]
async fn a_scan_storing_the_backslash_row_mid_confirm_stops_the_plan() {
    assert_no_plan_when_a_scan_lands_mid_confirm(false, None).await;
}

/// A scan that reads the light frame at `a/b.fits` deletes the old row in
/// the transaction that stores the master row for `a\b.fits`.
#[cfg(not(windows))]
#[tokio::test]
async fn a_scan_retiring_the_old_row_mid_confirm_stops_the_plan() {
    assert_no_plan_when_a_scan_lands_mid_confirm(true, None).await;
}

/// bd astro-plan-ri2e2: the refusal for a backslash row stored mid-confirm
/// comes after the pick is known, so whatever the pick would write must
/// not be left for a plan that does not exist.
#[cfg(not(windows))]
#[tokio::test]
async fn a_scan_storing_the_backslash_row_mid_confirm_leaves_no_attribution() {
    for pick in AttributionPick::ALL {
        assert_no_plan_when_a_scan_lands_mid_confirm(false, Some(pick)).await;
    }
}

/// bd astro-plan-ri2e2: as above, for the refusal of a row the scan
/// deleted mid-confirm.
#[cfg(not(windows))]
#[tokio::test]
async fn a_scan_retiring_the_old_row_mid_confirm_leaves_no_attribution() {
    for pick in AttributionPick::ALL {
        assert_no_plan_when_a_scan_lands_mid_confirm(true, Some(pick)).await;
    }
}

/// The user discards the draft plan from the plan list while confirm is
/// still writing it: a trigger on the plan item insert does what
/// `plans.discard` does. Confirm must not bring the plan back as
/// `ready_for_review` with `discarded_at` set, nor link the item to it,
/// nor leave anything `pick` would have written.
async fn assert_a_draft_discarded_mid_confirm_is_not_opened(pick: Option<AttributionPick>) {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-discarded",
        "classified",
        Some("light"),
        "sig-discarded",
        &["light_001.fits"],
    )
    .await;
    let chosen_attribution = match pick {
        Some(pick) => {
            Some(seed_attribution_pick(&db, "item-discarded", "light_001.fits", pick).await)
        }
        None => None,
    };
    sqlx::query(
        "CREATE TRIGGER user_discards_the_draft AFTER INSERT ON plan_items BEGIN
            UPDATE plans SET state = 'discarded', discarded_at = '2026-01-01T00:00:00Z'
            WHERE id = NEW.plan_id;
        END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "item-discarded".to_owned(),
            content_signature: "sig-discarded".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution,
        },
    )
    .await
    .expect_err("a discarded draft must not be opened for review");

    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM plans").fetch_all(db.pool()).await.unwrap();
    assert_eq!(states, ["discarded"], "the discarded plan stays discarded");
    assert!(inbox_repo::get_plan_link(db.pool(), "item-discarded").await.unwrap().is_none());
    let item = inbox_repo::get_inbox_item(db.pool(), "item-discarded").await.unwrap();
    assert_ne!(item.state, "plan_open", "the item stays unconfirmed");
    if let Some(pick) = pick {
        assert_no_attribution_left(&db, pick).await;
    }
}

#[tokio::test]
async fn a_draft_discarded_mid_confirm_is_not_opened_for_review() {
    assert_a_draft_discarded_mid_confirm_is_not_opened(None).await;
}

/// bd astro-plan-ri2e2: the discard refusal also comes after the pick is
/// known; the discarded plan must not carry it either.
#[tokio::test]
async fn a_draft_discarded_mid_confirm_leaves_no_attribution() {
    for pick in AttributionPick::ALL {
        assert_a_draft_discarded_mid_confirm_is_not_opened(Some(pick)).await;
    }
}

// ── bd astro-plan-ri2e2: a refused confirm leaves no attribution behind ──

/// A `chosen_attribution` pick that writes more than the plan's own row.
#[derive(Clone, Copy, Debug)]
enum AttributionPick {
    /// `new_framing` under a `completed` project: creates a framing and
    /// reopens the project (F-Framing-6).
    NewFramingOnCompletedProject,
    /// `new_project`: creates a project and its framing.
    NewProject,
}

impl AttributionPick {
    const ALL: [Self; 2] = [Self::NewFramingOnCompletedProject, Self::NewProject];
}

/// Stage pointing, rotation and optic train for `item_id`'s `file`, as
/// the scan stages them from the headers, so the pick can create a
/// framing; seed the completed project `pick` names; return the pick.
async fn seed_attribution_pick(
    db: &Database,
    item_id: &str,
    file: &str,
    pick: AttributionPick,
) -> contracts_core::framing::ChosenAttributionDto {
    use contracts_core::framing::{ChosenAttributionDto, ChosenAttributionKind};
    inbox_repo::upsert_inbox_file_metadata(
        db.pool(),
        &UpsertFileMetadata {
            inbox_item_id: item_id,
            relative_file_path: file,
            telescop: Some("RASA 8"),
            instrume: Some("ASI2600MM"),
            focal_length_mm: Some(400.0),
            pixel_size_um: Some(3.76),
            naxis1: Some(6248),
            naxis2: Some(4176),
            ra_deg: Some(83.63),
            dec_deg: Some(22.01),
            rotator_angle_deg: Some(1.0),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    match pick {
        AttributionPick::NewFramingOnCompletedProject => {
            // The reopen parses the project id as a UUID, as every real
            // project id is one.
            let project_id = domain_core::ids::new_id();
            persistence_plans::repositories::projects::insert_project(
                db.pool(),
                &persistence_plans::repositories::projects::InsertProject {
                    id: &project_id,
                    name: "M42 project",
                    tool: "PixInsight",
                    lifecycle: "completed",
                    path: "projects/m42",
                    notes: None,
                    canonical_target_id: None,
                    is_mosaic: false,
                },
            )
            .await
            .unwrap();
            ChosenAttributionDto {
                kind: ChosenAttributionKind::NewFraming,
                project_id: Some(project_id),
                framing_id: None,
            }
        }
        AttributionPick::NewProject => ChosenAttributionDto {
            kind: ChosenAttributionKind::NewProject,
            project_id: None,
            framing_id: None,
        },
    }
}

/// Nothing the refused confirm's `pick` wrote is left: no framing, which
/// no plan would ever give frames; no project it created; no completed
/// project it reopened; no attribution audit row or lifecycle transition
/// naming a plan that is gone or discarded, and no event for either.
async fn assert_no_attribution_left(db: &Database, pick: AttributionPick) {
    let count = |sql: &'static str| {
        let pool = db.pool().clone();
        async move { sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap() }
    };
    assert_eq!(count("SELECT COUNT(*) FROM framing").await, 0, "{pick:?}: no framing is left");
    let lifecycles: Vec<String> =
        sqlx::query_scalar("SELECT lifecycle FROM projects").fetch_all(db.pool()).await.unwrap();
    match pick {
        AttributionPick::NewFramingOnCompletedProject => {
            assert_eq!(lifecycles, ["completed"], "{pick:?}: the project is not reopened");
        }
        AttributionPick::NewProject => {
            assert!(lifecycles.is_empty(), "{pick:?}: no project is left");
        }
    }
    assert_eq!(
        count("SELECT COUNT(*) FROM audit_log_entry WHERE trigger = 'attribution.applied'").await,
        0,
        "{pick:?}: no attribution audit row is left"
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM audit_log_entry WHERE entity_type = 'project'").await,
        0,
        "{pick:?}: no project transition is recorded"
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM events \
             WHERE topic IN ('attribution.applied', 'lifecycle.transition.applied')"
        )
        .await,
        0,
        "{pick:?}: no attribution or reopen event is published"
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM plans WHERE chosen_framing_id IS NOT NULL").await,
        0,
        "{pick:?}: no plan carries the pick"
    );
}

/// bd astro-plan-ri2e2: a write after the attribution that fails (here
/// the plan link) fails the confirm; the pick's writes go with it.
#[tokio::test]
async fn a_failed_plan_link_leaves_no_attribution() {
    for pick in AttributionPick::ALL {
        let tmp = tempfile::tempdir().unwrap();
        write_fits(
            tmp.path(),
            "light_001.fits",
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some("2025-10-10T22:00:00"),
        );
        let db = test_db().await;
        setup_classified_item(
            &db,
            "item-link-fails",
            "classified",
            Some("light"),
            "sig-link-fails",
            &["light_001.fits"],
        )
        .await;
        let chosen = seed_attribution_pick(&db, "item-link-fails", "light_001.fits", pick).await;
        sqlx::query(
            "CREATE TRIGGER plan_link_fails BEFORE INSERT ON inbox_plan_links BEGIN
                SELECT RAISE(ABORT, 'disk full');
            END",
        )
        .execute(db.pool())
        .await
        .unwrap();

        let err = confirm(
            db.pool(),
            &make_bus(&db),
            ConfirmRequest {
                inbox_item_id: "item-link-fails".to_owned(),
                content_signature: "sig-link-fails".to_owned(),
                destructive_destination: None,
                root_absolute_path: tmp.path().to_owned(),
                root_id: None,
                chosen_attribution: Some(chosen),
            },
        )
        .await
        .expect_err("a failed plan link must fail the confirm");

        assert!(
            err.message.starts_with("insert plan link"),
            "{pick:?}: the plan link is what failed, not {}",
            err.message
        );
        assert_eq!(count_plans_in_state(db.pool(), "ready_for_review").await, 0);
        assert_eq!(
            count_plans_in_state(db.pool(), "draft").await,
            1,
            "{pick:?}: the plan stays a draft, which plans.approve refuses"
        );
        assert_no_attribution_left(&db, pick).await;
    }
}

/// The pick a confirm opens its plan with is written whole: the framing
/// it creates, the completed project it reopens, the pick on the plan,
/// the attribution audit row naming the plan, and, once that commits,
/// the events for both.
#[tokio::test]
async fn confirm_reopens_the_completed_project_its_new_framing_pick_names() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-reopen",
        "classified",
        Some("light"),
        "sig-reopen",
        &["light_001.fits"],
    )
    .await;
    let chosen = seed_attribution_pick(
        &db,
        "item-reopen",
        "light_001.fits",
        AttributionPick::NewFramingOnCompletedProject,
    )
    .await;
    let project_id = chosen.project_id.clone().unwrap();

    let resp = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "item-reopen".to_owned(),
            content_signature: "sig-reopen".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: Some(chosen),
        },
    )
    .await
    .unwrap();

    let applied = resp.attribution_applied.expect("the pick applies");
    assert_eq!(applied.project_id, project_id);
    assert!(applied.reopened);
    let framing_id = applied.framing_id.expect("new_framing creates a framing");
    let framing = persistence_targets::repositories::framing::get_framing(db.pool(), &framing_id)
        .await
        .unwrap();
    assert_eq!(framing.project_id, project_id);
    assert_eq!(
        plans_repo::get_chosen_framing_id(db.pool(), &resp.plan_id).await.unwrap(),
        Some(framing_id)
    );
    let project = persistence_plans::repositories::projects::get_project(db.pool(), &project_id)
        .await
        .unwrap();
    assert_eq!(project.lifecycle, "processing");

    let audited_plans: Vec<String> = sqlx::query_scalar(
        "SELECT json_extract(payload, '$.planId') FROM audit_log_entry \
         WHERE trigger = 'attribution.applied'",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(audited_plans, [resp.plan_id.as_str()]);
    let reopens: Vec<(String, String)> = sqlx::query_as(
        "SELECT from_state, to_state FROM audit_log_entry WHERE entity_type = 'project' \
         AND trigger != 'attribution.applied'",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(reopens, [("completed".to_owned(), "processing".to_owned())]);
    let topics: Vec<(String, i64)> = sqlx::query_as(
        "SELECT topic, COUNT(*) FROM events \
         WHERE topic IN ('attribution.applied', 'lifecycle.transition.applied') \
         GROUP BY topic ORDER BY topic",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(
        topics,
        [("attribution.applied".to_owned(), 1), ("lifecycle.transition.applied".to_owned(), 1)],
        "one event each, published once the plan commits"
    );
}
