// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Planning records in the clean catalog (spec 072): Tier 1 site, default-site,
//! Planned-mark and subscription writes checked against their revisions,
//! refusals that store nothing, durable delivery identities, restart recovery
//! and the schema version. Planning writes never touch a Target row.
#![cfg(unix)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;

use persistence_library::{
    Catalog, DeliveryClaim, DeliveryOutcome, SubscriptionWrite, LIBRARY_CRITERIA_ID,
    PLANNING_SETTINGS_ID,
};
use platevault_model::{
    BlockReason, Darkness, DeliveryState, LibraryError, MoonCriterion, ObservingSite, PlanCriteria,
    PlanCriteriaValues, RecoveryAction, ReminderCriteria, Revision, SiteInput, SubscriptionState,
    TargetRecord, WindowKey,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{kind, target, Fixture};
use time::macros::{date, datetime};
use uuid::Uuid;

/// Planning tables, children first.
const PLANNING_TABLES: [&str; 8] = [
    "reminder_deliveries",
    "reminder_subscriptions",
    "target_plan_members",
    "target_plan",
    "reminder_lead_time",
    "library_plan_criteria",
    "planning_settings",
    "observing_sites",
];

fn backyard_input() -> SiteInput {
    SiteInput {
        name: "Backyard".into(),
        latitude_deg: 52.09,
        longitude_deg: 5.12,
        elevation_m: Some(5.0),
        time_zone: "Europe/Amsterdam".into(),
        obstruction_floor_deg: None,
    }
}

fn athens_input() -> SiteInput {
    SiteInput {
        name: "Athens".into(),
        latitude_deg: 37.98,
        longitude_deg: 23.73,
        elevation_m: Some(100.0),
        time_zone: "Europe/Athens".into(),
        obstruction_floor_deg: None,
    }
}

fn criteria() -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::MinSeparation { min_separation_deg: 30.0 },
        min_duration_minutes: 60,
    }
}

fn conflict_at(error: &LibraryError, id: Uuid, current: Revision) {
    let response = error.response(None, None);
    assert_eq!(
        (response.code.as_str(), response.identity, response.current_revision),
        ("conflict", Some(id), Some(current)),
        "{error}"
    );
}

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// Every row of `tables` in rowid order, each value quoted by SQLite.
async fn dump(db: &Path, tables: &[&str]) -> BTreeMap<String, Vec<String>> {
    let mut conn = raw(db).await;
    let mut rows = BTreeMap::new();
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{table}')"
        )))
        .fetch_all(&mut conn)
        .await
        .unwrap();
        let quoted =
            columns.iter().map(|column| format!("quote(\"{column}\")")).collect::<Vec<_>>();
        let values: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM {table} ORDER BY rowid",
            quoted.join(" || '|' || ")
        )))
        .fetch_all(&mut conn)
        .await
        .unwrap();
        rows.insert((*table).to_owned(), values);
    }
    conn.close().await.unwrap();
    rows
}

struct Planning {
    fx: Fixture,
    catalog: Catalog,
    ngc: TargetRecord,
    ic: TargetRecord,
    backyard: ObservingSite,
    athens: ObservingSite,
}

/// Two saved Targets and two saved sites, without a default.
async fn planning() -> Planning {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let ic = catalog.save_target(&target("IC 5070", "ic 5070"), None).await.unwrap();
    let backyard = catalog.save_site(None, None, &backyard_input()).await.unwrap().site;
    let athens = catalog.save_site(None, None, &athens_input()).await.unwrap().site;
    Planning { fx, catalog, ngc, ic, backyard, athens }
}

fn write(target: &TargetRecord, site: &ObservingSite, settings: Revision) -> SubscriptionWrite {
    SubscriptionWrite {
        target_id: target.candidate.id,
        site_id: site.id,
        site_revision: site.revision,
        settings_revision: settings,
        criteria: ReminderCriteria::FixedMoon { criteria: criteria() },
        lead_minutes: 60,
        expected: None,
        state: SubscriptionState::Enabled,
        block_reason: None,
        reviewed: None,
    }
}

fn claim(
    target: &TargetRecord,
    site: &ObservingSite,
    start: time::OffsetDateTime,
) -> DeliveryClaim {
    DeliveryClaim {
        key: WindowKey::new(target.candidate.id, site.id, start).unwrap(),
        window_end_utc: start + time::Duration::hours(3),
        night: date!(2026 - 10 - 24),
        due_at: start - time::Duration::hours(1),
    }
}

#[tokio::test]
async fn save_site_creates_revision_one_and_refuses_stale_revisions_and_duplicate_names() {
    let Planning { fx, catalog, backyard, athens, .. } = planning().await;
    assert_eq!((backyard.revision, backyard.name.as_str()), (1, "Backyard"));
    assert_eq!(backyard.time_zone, "Europe/Amsterdam");
    assert_eq!(backyard.elevation_m, Some(5.0));
    let renamed = SiteInput { name: "  Back garden ".into(), ..backyard_input() };
    let saved = catalog.save_site(Some(backyard.id), Some(1), &renamed).await.unwrap();
    assert_eq!((saved.site.revision, saved.site.name.as_str()), (2, "Back garden"));
    assert_eq!(saved.needs_reconfirmation, [] as [uuid::Uuid; 0]);
    assert_eq!(saved.site.created_at, backyard.created_at);

    let before = dump(&fx.db, &PLANNING_TABLES).await;
    let stale = catalog.save_site(Some(backyard.id), Some(1), &backyard_input()).await.unwrap_err();
    conflict_at(&stale, backyard.id, 2);
    let blind = catalog.save_site(Some(backyard.id), None, &backyard_input()).await.unwrap_err();
    conflict_at(&blind, backyard.id, 2);
    let duplicate = SiteInput { name: " Athens ".into(), ..backyard_input() };
    let error = catalog.save_site(None, None, &duplicate).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("name"), "{error}");
    let error = catalog.save_site(Some(backyard.id), Some(2), &duplicate).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    let invalid = SiteInput { latitude_deg: 90.5, ..backyard_input() };
    assert_eq!(kind(&catalog.save_site(None, None, &invalid).await.unwrap_err()), "invalid_input");
    let unknown =
        catalog.save_site(Some(Uuid::new_v4()), Some(1), &backyard_input()).await.unwrap_err();
    assert_eq!(kind(&unknown), "not_found");
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, before);
    assert_eq!(catalog.site(athens.id).await.unwrap(), athens);
    assert_eq!(kind(&catalog.site(Uuid::new_v4()).await.unwrap_err()), "not_found");
}

#[tokio::test]
async fn the_default_site_is_explicit_and_changing_it_reconfirms_other_subscriptions() {
    let Planning { fx, catalog, ngc, ic, backyard, athens } = planning().await;
    let fresh = catalog.list_sites().await.unwrap();
    assert_eq!((fresh.default_site_id, fresh.settings_revision), (None, 0));
    let names: Vec<&str> = fresh.sites.iter().map(|site| site.name.as_str()).collect();
    assert_eq!(names, ["Athens", "Backyard"]);

    let set = catalog.set_default_site(Some(backyard.id), 0).await.unwrap();
    assert_eq!((set.settings.default_site_id, set.settings.revision), (Some(backyard.id), 1));
    assert_eq!(set.needs_reconfirmation, [] as [uuid::Uuid; 0]);
    let stale = catalog.set_default_site(Some(athens.id), 0).await.unwrap_err();
    conflict_at(&stale, PLANNING_SETTINGS_ID, 1);
    let missing = catalog.set_default_site(Some(Uuid::new_v4()), 1).await.unwrap_err();
    assert_eq!(kind(&missing), "not_found");

    let on_backyard = catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap();
    assert_eq!(on_backyard.state, SubscriptionState::Enabled);
    let blocked = SubscriptionWrite {
        state: SubscriptionState::Blocked,
        block_reason: Some(BlockReason::PermissionDenied),
        ..write(&ic, &backyard, 1)
    };
    let blocked = catalog.put_reminder_subscription(&blocked).await.unwrap();
    assert_eq!(blocked.actions, [RecoveryAction::Settings, RecoveryAction::Retry]);

    // Re-saving the same default moves nothing; another default moves both.
    let same = catalog.set_default_site(Some(backyard.id), 1).await.unwrap();
    assert_eq!(same.needs_reconfirmation, [] as [uuid::Uuid; 0]);
    let moved = catalog.set_default_site(Some(athens.id), 2).await.unwrap();
    assert_eq!(moved.settings.revision, 3);
    let mut both = vec![ngc.candidate.id, ic.candidate.id];
    both.sort();
    assert_eq!(moved.needs_reconfirmation, both);
    for target in [&ngc, &ic] {
        let subscription =
            catalog.reminder_subscription(target.candidate.id).await.unwrap().unwrap();
        assert_eq!(subscription.state, SubscriptionState::NeedsReconfirmation);
        assert_eq!((subscription.block_reason, subscription.actions.len()), (None, 0));
    }
    assert_eq!(
        catalog.reminder_subscriptions(Some(SubscriptionState::Enabled)).await.unwrap(),
        [] as [platevault_model::ReminderSubscription; 0]
    );

    // Clearing the default reconfirms every subscription, wherever it is.
    let on_athens = SubscriptionWrite { expected: Some(2), ..write(&ngc, &athens, 3) };
    let on_athens = catalog.put_reminder_subscription(&on_athens).await.unwrap();
    assert_eq!(
        (on_athens.state, on_athens.revision, on_athens.site_name.as_str()),
        (SubscriptionState::Enabled, 3, "Athens")
    );
    let cleared = catalog.set_default_site(None, 3).await.unwrap();
    assert_eq!((cleared.settings.default_site_id, cleared.settings.revision), (None, 4));
    assert_eq!(cleared.needs_reconfirmation, [ngc.candidate.id]);
    let reread = catalog.list_sites().await.unwrap();
    assert_eq!((reread.default_site_id, reread.settings_revision), (None, 4));
    drop(fx);
}

#[tokio::test]
async fn editing_a_subscribed_site_moves_its_subscriptions_to_reconfirmation() {
    let Planning { fx: _fx, catalog, ngc, ic, backyard, athens } = planning().await;
    catalog.set_default_site(Some(backyard.id), 0).await.unwrap();
    catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap();
    let moved_elsewhere =
        catalog.save_site(Some(athens.id), Some(1), &athens_input()).await.unwrap();
    assert_eq!(moved_elsewhere.needs_reconfirmation, [] as [uuid::Uuid; 0]);
    let edited = SiteInput { elevation_m: Some(7.0), ..backyard_input() };
    let saved = catalog.save_site(Some(backyard.id), Some(1), &edited).await.unwrap();
    assert_eq!(saved.needs_reconfirmation, [ngc.candidate.id]);
    let subscription = catalog.reminder_subscription(ngc.candidate.id).await.unwrap().unwrap();
    assert_eq!(
        (subscription.state, subscription.revision),
        (SubscriptionState::NeedsReconfirmation, 2)
    );
    assert_eq!(catalog.reminder_subscription(ic.candidate.id).await.unwrap(), None);
}

#[tokio::test]
async fn the_plan_is_one_record_whatever_the_night_and_leaves_targets_unchanged() {
    let Planning { fx, catalog, ngc, ic, .. } = planning().await;
    let (tonight, tomorrow) = (date!(2026 - 10 - 24), date!(2026 - 10 - 25));
    let before = catalog.target(ngc.candidate.id).await.unwrap();
    let empty = catalog.plan().await.unwrap();
    assert_eq!((empty.targets.len(), empty.revision), (0, 0));
    assert_eq!(empty.updated_at, None);

    let added = catalog.set_planned(ngc.candidate.id, true, 0).await.unwrap();
    assert_eq!((added.targets.clone(), added.revision), (vec![ngc.candidate.id], 1));
    let second = catalog.set_planned(ic.candidate.id, true, 1).await.unwrap();
    assert_eq!(
        (second.targets.clone(), second.revision),
        (vec![ngc.candidate.id, ic.candidate.id], 2)
    );
    // Every night reads the same plan.
    assert_eq!(
        catalog.planned_targets(tonight, tomorrow).await.unwrap(),
        BTreeMap::from([
            (tonight, vec![ngc.candidate.id, ic.candidate.id]),
            (tomorrow, vec![ngc.candidate.id, ic.candidate.id])
        ])
    );

    let stale = catalog.set_planned(ngc.candidate.id, false, 1).await.unwrap_err();
    conflict_at(&stale, persistence_library::plan_id(), 2);
    let unknown = catalog.set_planned(Uuid::new_v4(), true, 2).await.unwrap_err();
    assert_eq!(kind(&unknown), "not_found");
    assert_eq!(catalog.plan().await.unwrap(), second);

    let removed = catalog.set_planned(ngc.candidate.id, false, 2).await.unwrap();
    assert_eq!((removed.targets.clone(), removed.revision), (vec![ic.candidate.id], 3));
    let planned = catalog.planned_targets(tonight, tomorrow).await.unwrap();
    assert_eq!(
        planned,
        BTreeMap::from([(tonight, vec![ic.candidate.id]), (tomorrow, vec![ic.candidate.id])])
    );

    let stale = catalog.delete_plan(2).await.unwrap_err();
    conflict_at(&stale, persistence_library::plan_id(), 3);
    let deleted = catalog.delete_plan(3).await.unwrap();
    // The plan keeps its revision after its last Target leaves: none is reused.
    assert_eq!((deleted.targets.len(), deleted.revision), (0, 4));
    assert_eq!(catalog.plan().await.unwrap(), deleted);
    assert_eq!(catalog.planned_targets(tonight, tomorrow).await.unwrap(), BTreeMap::new());
    let after = catalog.target(ngc.candidate.id).await.unwrap();
    assert_eq!(after, before);
    assert!(catalog.reminder_subscription(ngc.candidate.id).await.unwrap().is_none());
    drop(fx);
}

#[tokio::test]
async fn subscriptions_need_the_current_default_site_and_revisions_or_store_nothing() {
    let Planning { fx, catalog, ngc, backyard, athens, .. } = planning().await;
    let before = dump(&fx.db, &PLANNING_TABLES).await;
    let no_default =
        catalog.put_reminder_subscription(&write(&ngc, &backyard, 0)).await.unwrap_err();
    assert_eq!(kind(&no_default), "invalid_input");
    assert!(no_default.to_string().contains("defaultSite"), "{no_default}");
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, before);

    catalog.set_default_site(Some(backyard.id), 0).await.unwrap();
    let before = dump(&fx.db, &PLANNING_TABLES).await;
    let elsewhere = catalog.put_reminder_subscription(&write(&ngc, &athens, 1)).await.unwrap_err();
    conflict_at(&elsewhere, PLANNING_SETTINGS_ID, 1);
    let stale_site = SubscriptionWrite { site_revision: 0, ..write(&ngc, &backyard, 1) };
    let stale_site = catalog.put_reminder_subscription(&stale_site).await.unwrap_err();
    conflict_at(&stale_site, backyard.id, 1);
    let stale_settings =
        catalog.put_reminder_subscription(&write(&ngc, &backyard, 2)).await.unwrap_err();
    conflict_at(&stale_settings, PLANNING_SETTINGS_ID, 1);
    let no_lead = SubscriptionWrite { lead_minutes: 0, ..write(&ngc, &backyard, 1) };
    let no_lead = catalog.put_reminder_subscription(&no_lead).await.unwrap_err();
    assert!(no_lead.to_string().contains("leadMinutes"), "{no_lead}");
    let unexplained =
        SubscriptionWrite { state: SubscriptionState::Blocked, ..write(&ngc, &backyard, 1) };
    assert_eq!(
        kind(&catalog.put_reminder_subscription(&unexplained).await.unwrap_err()),
        "invalid_input"
    );
    let disabled =
        SubscriptionWrite { state: SubscriptionState::Disabled, ..write(&ngc, &backyard, 1) };
    assert_eq!(
        kind(&catalog.put_reminder_subscription(&disabled).await.unwrap_err()),
        "invalid_input"
    );
    let unknown = SubscriptionWrite { target_id: Uuid::new_v4(), ..write(&ngc, &backyard, 1) };
    assert_eq!(kind(&catalog.put_reminder_subscription(&unknown).await.unwrap_err()), "not_found");
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, before);

    let enabled = catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap();
    assert_eq!(
        (enabled.revision, enabled.site_name.as_str(), enabled.lead_minutes),
        (1, "Backyard", 60)
    );
    let again = catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap_err();
    conflict_at(&again, ngc.candidate.id, 1);
    let disabled = catalog
        .set_subscription_state(ngc.candidate.id, 1, SubscriptionState::Disabled, None)
        .await
        .unwrap();
    assert_eq!((disabled.state, disabled.revision), (SubscriptionState::Disabled, 2));
    let enable = catalog
        .set_subscription_state(ngc.candidate.id, 2, SubscriptionState::Enabled, None)
        .await
        .unwrap_err();
    assert_eq!(kind(&enable), "invalid_input");
    let stale = catalog
        .set_subscription_state(ngc.candidate.id, 1, SubscriptionState::Disabled, None)
        .await
        .unwrap_err();
    conflict_at(&stale, ngc.candidate.id, 2);
    let blocked = catalog
        .set_subscription_state(
            ngc.candidate.id,
            2,
            SubscriptionState::Blocked,
            Some(BlockReason::UnbundledProcess),
        )
        .await
        .unwrap();
    assert_eq!(
        (blocked.block_reason, blocked.actions),
        (Some(BlockReason::UnbundledProcess), vec![RecoveryAction::Retry])
    );
}

/// J15 S5c/S5d: removing the default site makes the first remaining site by
/// name the default; removing another site moves no default; removing the last
/// one leaves none. A stale revision or a site a reminder names stores nothing.
#[tokio::test]
async fn removing_the_default_site_makes_the_first_remaining_by_name_default() {
    let Planning { fx, catalog, ngc, backyard, athens, .. } = planning().await;
    let alpha = catalog
        .save_site(None, None, &SiteInput { name: "Alpha".into(), ..backyard_input() })
        .await
        .unwrap()
        .site;
    catalog.set_default_site(Some(backyard.id), 0).await.unwrap();

    let before = dump(&fx.db, &PLANNING_TABLES).await;
    conflict_at(
        &catalog.remove_site(backyard.id, 2, 1, Some(alpha.id)).await.unwrap_err(),
        backyard.id,
        1,
    );
    conflict_at(
        &catalog.remove_site(backyard.id, 1, 0, Some(alpha.id)).await.unwrap_err(),
        PLANNING_SETTINGS_ID,
        1,
    );
    assert_eq!(
        kind(&catalog.remove_site(Uuid::new_v4(), 1, 1, None).await.unwrap_err()),
        "not_found"
    );
    catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap();
    let named = dump(&fx.db, &PLANNING_TABLES).await;
    assert_eq!(
        kind(&catalog.remove_site(backyard.id, 1, 1, Some(alpha.id)).await.unwrap_err()),
        "invalid_input"
    );
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, named);
    let mut conn = raw(&fx.db).await;
    sqlx::query("DELETE FROM reminder_subscriptions").execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, before);

    // A successor other than the confirmed one refuses: renaming Athens to sort
    // first changes it without touching Backyard or the settings.
    let renamed = catalog
        .save_site(
            Some(athens.id),
            Some(1),
            &SiteInput { name: "Aardvark".into(), ..athens_input() },
        )
        .await
        .unwrap()
        .site;
    let stale = dump(&fx.db, &PLANNING_TABLES).await;
    conflict_at(
        &catalog.remove_site(backyard.id, 1, 1, Some(alpha.id)).await.unwrap_err(),
        PLANNING_SETTINGS_ID,
        1,
    );
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, stale);
    let athens = catalog
        .save_site(Some(athens.id), Some(renamed.revision), &athens_input())
        .await
        .unwrap()
        .site;

    // Alpha sorts first by name, although Athens was saved before it.
    let removed = catalog.remove_site(backyard.id, 1, 1, Some(alpha.id)).await.unwrap();
    assert_eq!(
        (removed.site_id, removed.settings.default_site_id, removed.settings.revision),
        (backyard.id, Some(alpha.id), 2)
    );
    let other = catalog.remove_site(athens.id, athens.revision, 2, None).await.unwrap();
    assert_eq!((other.settings.default_site_id, other.settings.revision), (Some(alpha.id), 2));
    let last = catalog.remove_site(alpha.id, 1, 2, None).await.unwrap();
    assert_eq!((last.settings.default_site_id, last.settings.revision), (None, 3));
    let sites = catalog.list_sites().await.unwrap();
    assert_eq!((sites.sites.len(), sites.default_site_id), (0, None));
}

/// PLAN-FR-06: a reminder's lead time, and the default one a new reminder
/// starts from, is longer than 30 minutes and at most 7 days, in the write's
/// validation and in each table's CHECK, which a write around the
/// validation still meets.
#[tokio::test]
async fn reminder_lead_times_run_from_over_thirty_minutes_to_seven_days() {
    let Planning { fx, catalog, ngc, ic, backyard, .. } = planning().await;
    catalog.set_default_site(Some(backyard.id), 0).await.unwrap();
    for refused in [30, 10_081] {
        let lead = SubscriptionWrite { lead_minutes: refused, ..write(&ngc, &backyard, 1) };
        let error = catalog.put_reminder_subscription(&lead).await.unwrap_err();
        assert!(error.to_string().contains("leadMinutes"), "{refused}: {error}");
    }
    let shortest = SubscriptionWrite { lead_minutes: 31, ..write(&ngc, &backyard, 1) };
    assert_eq!(catalog.put_reminder_subscription(&shortest).await.unwrap().lead_minutes, 31);
    let longest = SubscriptionWrite { lead_minutes: 10_080, ..write(&ic, &backyard, 1) };
    assert_eq!(catalog.put_reminder_subscription(&longest).await.unwrap().lead_minutes, 10_080);
    catalog.save_reminder_lead_time(0, 10_080).await.unwrap();
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    for (lead, kept) in [(30, false), (31, true), (10_080, true), (10_081, false)] {
        let subscription =
            sqlx::query("UPDATE reminder_subscriptions SET lead_minutes = ?1 WHERE target_id = ?2")
                .bind(lead)
                .bind(ngc.candidate.id.to_string())
                .execute(&mut conn)
                .await;
        assert_eq!(subscription.is_ok(), kept, "subscription {lead}");
        let default = sqlx::query("UPDATE reminder_lead_time SET lead_minutes = ?1 WHERE id = 1")
            .bind(lead)
            .execute(&mut conn)
            .await;
        assert_eq!(default.is_ok(), kept, "default {lead}");
    }
    conn.close().await.unwrap();
}

#[tokio::test]
async fn a_delivery_identity_is_claimed_once_and_a_sending_row_reopens_uncertain() {
    let Planning { fx, catalog, ngc, ic, backyard, athens } = planning().await;
    catalog.set_default_site(Some(backyard.id), 0).await.unwrap();
    catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap();
    let start = datetime!(2026-10-24 22:01 UTC);
    let first = claim(&ngc, &backyard, start);
    assert!(catalog.claim_reminder_delivery(&first).await.unwrap());
    assert!(!catalog.claim_reminder_delivery(&first).await.unwrap());
    // Only an enabled subscription at its own site claims anything.
    assert!(!catalog.claim_reminder_delivery(&claim(&ngc, &athens, start)).await.unwrap());
    assert!(!catalog.claim_reminder_delivery(&claim(&ic, &backyard, start)).await.unwrap());

    let later = claim(&ngc, &backyard, start + time::Duration::days(1));
    assert!(catalog.claim_reminder_delivery(&later).await.unwrap());
    let submitted =
        catalog.finish_reminder_delivery(&later.key, &DeliveryOutcome::Submitted).await.unwrap();
    assert_eq!((submitted.state, submitted.reason.clone()), (DeliveryState::Submitted, None));
    let refinish = catalog
        .finish_reminder_delivery(&later.key, &DeliveryOutcome::Submitted)
        .await
        .unwrap_err();
    assert_eq!(kind(&refinish), "invalid_input");
    let failed = claim(&ngc, &backyard, start + time::Duration::days(2));
    assert!(catalog.claim_reminder_delivery(&failed).await.unwrap());
    let failure = DeliveryOutcome::Failed { reason: "the notification center refused".into() };
    let failed_row = catalog.finish_reminder_delivery(&failed.key, &failure).await.unwrap();
    assert_eq!(failed_row.state, DeliveryState::Failed);
    assert_eq!(failed_row.reason.as_deref(), Some("the notification center refused"));
    assert!(
        !catalog.claim_reminder_delivery(&failed).await.unwrap(),
        "a failed identity is never retried"
    );

    let listed = catalog.reminder_deliveries(0, 10).await.unwrap();
    let states: Vec<DeliveryState> = listed.iter().map(|row| row.state).collect();
    assert_eq!(states, [DeliveryState::Failed, DeliveryState::Submitted, DeliveryState::Sending]);
    assert_eq!(listed[2].window_key, first.key);
    assert_eq!(
        (listed[2].site_name.as_str(), listed[2].night, listed[2].due_at),
        ("Backyard", first.night, first.due_at)
    );
    assert_eq!(catalog.reminder_deliveries(1, 1).await.unwrap(), listed[1..2]);
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let restored = reopened.reminder_deliveries(0, 10).await.unwrap();
    assert_eq!(restored[2].state, DeliveryState::Uncertain);
    assert_eq!(restored[..2], listed[..2]);
    assert!(
        !reopened.claim_reminder_delivery(&first).await.unwrap(),
        "an uncertain identity stays claimed"
    );
    let unfinished = reopened
        .finish_reminder_delivery(&first.key, &DeliveryOutcome::Submitted)
        .await
        .unwrap_err();
    assert_eq!(kind(&unfinished), "invalid_input");
}

#[tokio::test]
async fn reopen_restores_every_planning_record_unchanged() {
    let Planning { fx, catalog, ngc, backyard, .. } = planning().await;
    catalog.set_default_site(Some(backyard.id), 0).await.unwrap();
    catalog.set_planned(ngc.candidate.id, true, 0).await.unwrap();
    catalog.put_reminder_subscription(&write(&ngc, &backyard, 1)).await.unwrap();
    let start = datetime!(2026-10-24 22:01 UTC);
    let delivery = claim(&ngc, &backyard, start);
    catalog.claim_reminder_delivery(&delivery).await.unwrap();
    catalog.finish_reminder_delivery(&delivery.key, &DeliveryOutcome::Submitted).await.unwrap();
    let sites = catalog.list_sites().await.unwrap();
    let plan = catalog.plan().await.unwrap();
    let subscriptions = catalog.reminder_subscriptions(None).await.unwrap();
    let deliveries = catalog.reminder_deliveries(0, 10).await.unwrap();
    let rows = dump(&fx.db, &PLANNING_TABLES).await;
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(reopened.list_sites().await.unwrap(), sites);
    assert_eq!(reopened.plan().await.unwrap(), plan);
    assert_eq!(reopened.reminder_subscriptions(None).await.unwrap(), subscriptions);
    assert_eq!(reopened.reminder_deliveries(0, 10).await.unwrap(), deliveries);
    reopened.close().await.unwrap();
    assert_eq!(dump(&fx.db, &PLANNING_TABLES).await, rows);
}

/// A version 31 catalog, created from that version's own DDL with a saved
/// Target and its per-Target Planned mark, opens at the current version: the
/// mark's table is gone and no night's plan holds the Target, the Target is
/// kept, and Add to plan then writes a night's plan from revision 0.
#[tokio::test]
async fn a_version_31_catalog_upgrades_and_carries_no_planned_mark_into_a_night() {
    let fx = Fixture::new();
    let target_id = Uuid::from_u128(0x31);
    let options =
        SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true).foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v31.sql")).execute(&mut conn).await.unwrap();
    let recorded: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(recorded, 31, "the fixture records its own version");
    sqlx::query(
        "INSERT INTO target_plans (target_id, planned, revision, updated_at) \
         VALUES (?1, 1, 1, '2026-10-20T20:00:00Z')",
    )
    .bind(target_id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.plan().await.unwrap().revision, 0);
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let plan = catalog.set_planned(ngc.candidate.id, true, 0).await.unwrap();
    assert_eq!((plan.targets, plan.revision), (vec![ngc.candidate.id], 1));
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    let marks: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'target_plans'",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let planned: Vec<String> =
        sqlx::query_scalar("SELECT target_id FROM target_plan_members ORDER BY target_id")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!(version, persistence_library::SCHEMA_VERSION);
    assert!(marks.is_empty(), "the per-Target mark's table is dropped");
    assert_eq!(planned, [ngc.candidate.id.to_string()], "the old mark names no night");
}

#[tokio::test]
async fn a_catalog_recorded_at_an_older_schema_version_is_refused_before_any_ddl() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.close().await.unwrap();
    // An older version's shape, before the oldest version a catalog is
    // upgraded from: every library and Project table, no planning table, and
    // the per-Target Planned mark (`target_plans`), which names no night.
    let older = persistence_library::UPGRADE_FROM - 1;
    let mark = ngc.candidate.id.to_string();
    let mut conn = raw(&fx.db).await;
    let drops = PLANNING_TABLES.map(|table| format!("DROP TABLE {table};")).join(" ");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "{drops} CREATE TABLE target_plans (target_id TEXT PRIMARY KEY NOT NULL REFERENCES \
         targets (id), planned INTEGER NOT NULL CHECK (planned IN (0, 1)), revision INTEGER \
         NOT NULL CHECK (revision > 0), updated_at TEXT NOT NULL) STRICT; \
         INSERT INTO target_plans VALUES ('{mark}', 1, 1, '2026-10-20T20:00:00Z'); \
         UPDATE catalog_meta SET value = {older} WHERE key = 'schema_version';"
    )))
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let error = Catalog::open(&fx.db).await.err().expect("an older catalog is refused");
    assert_eq!(
        error.to_string(),
        format!("invalid input: unsupported catalog schema version {older}")
    );
    let mut conn = raw(&fx.db).await;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name IN \
         ('observing_sites', 'planning_settings', 'library_plan_criteria', 'reminder_lead_time', \
          'target_plan', 'target_plan_members', 'reminder_subscriptions', 'reminder_deliveries')",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    // The mark stays as it was in the old catalog: nothing copies it into a
    // night's plan or assigns it a night.
    let marks: Vec<(String, i64, i64)> =
        sqlx::query_as("SELECT target_id, planned, revision FROM target_plans")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert!(tables.is_empty(), "no DDL of this version ran: {tables:?}");
    assert_eq!(marks, [(mark, 1, 1)]);
}

/// Recorded library criteria that are not valid criteria fail the read as a
/// `PersistenceFailure`; a save over them still checks its revision.
#[tokio::test]
async fn corrupt_library_criteria_fail_the_read() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    catalog.save_library_plan_criteria(1, &PlanCriteriaValues::SEED).await.unwrap();
    let stale = catalog.save_library_plan_criteria(1, &PlanCriteriaValues::SEED).await.unwrap_err();
    conflict_at(&stale, LIBRARY_CRITERIA_ID, 2);
    catalog.close().await.unwrap();
    for stored in [r#""not a curve set""#, "[]"] {
        let mut conn = raw(&fx.db).await;
        sqlx::query("UPDATE library_plan_criteria SET moon = ?1 WHERE id = 1")
            .bind(stored)
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let error = catalog.library_plan_criteria().await.unwrap_err();
        assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{stored}: {error:?}");
        assert!(catalog.library_criteria_corrupt().await.unwrap(), "{stored}");
        catalog.close().await.unwrap();
    }
}

/// A version 37 catalog with per-night plans opens at the current version
/// with one plan holding every Target any night's plan held: the earliest
/// night's order first, then the Targets only a later night held.
#[tokio::test]
async fn a_version_37_catalog_upgrades_its_nights_into_one_plan_without_losing_a_target() {
    let fx = Fixture::new();
    let (scratch, [ngc, ic, m31, silent]) =
        saved_targets(["NGC 7000", "IC 1396", "M 31", "M 42"]).await;
    catalog_at(
        37,
        V37,
        &fx.db,
        &scratch.db,
        &["2026-10-24", "2026-10-25", "2026-10-26"],
        &[
            ("2026-10-25", m31, 0),
            ("2026-10-25", ic, 1),
            ("2026-10-24", ngc, 0),
            ("2026-10-24", ic, 1),
        ],
    )
    .await;

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let plan = catalog.plan().await.unwrap();
    assert_eq!(plan.targets, [ngc, ic, m31]);
    assert_eq!(plan.revision, 1);
    let every_night =
        catalog.planned_targets(date!(2026 - 10 - 26), date!(2026 - 10 - 27)).await.unwrap();
    assert_eq!(every_night.len(), 2, "any night reads the plan");
    let next = catalog.set_planned(silent, true, 1).await.unwrap();
    assert_eq!((next.targets.len(), next.revision), (4, 2));
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let gone: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE name IN ('night_plans', 'night_plan_targets')",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert!(gone.is_empty(), "the per-night tables are dropped: {gone:?}");
    assert_eq!(version, persistence_library::SCHEMA_VERSION);
}

/// A Target's place comes from one row, its earliest night's: a later night
/// that holds it first does not move it ahead of the earliest night's order.
#[tokio::test]
async fn a_version_37_upgrade_keeps_the_earliest_nights_order() {
    let fx = Fixture::new();
    let (scratch, [one, two, three]) = saved_targets(["M 1", "M 2", "M 3"]).await;
    catalog_at(
        37,
        V37,
        &fx.db,
        &scratch.db,
        &["2026-10-24", "2026-10-25"],
        &[
            ("2026-10-24", three, 0),
            ("2026-10-24", two, 1),
            ("2026-10-24", one, 2),
            ("2026-10-25", one, 0),
        ],
    )
    .await;

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let plan = catalog.plan().await.unwrap();
    assert_eq!(plan.targets, [three, two, one]);
    catalog.close().await.unwrap();
}

/// A version 37 catalog whose nights held no Target opens with no plan: the
/// plan stays absent at revision 0 rather than inventing one.
#[tokio::test]
async fn a_version_37_catalog_with_empty_nights_upgrades_to_no_plan() {
    let fx = Fixture::new();
    let (scratch, []) = saved_targets([]).await;
    catalog_at(37, V37, &fx.db, &scratch.db, &["2026-10-24"], &[]).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let plan = catalog.plan().await.unwrap();
    assert_eq!((plan.targets.len(), plan.revision), (0, 0));
    catalog.close().await.unwrap();
}

/// A version 40 catalog upgrades through both the version 41 and version 42
/// steps, and a version 41 catalog through the version 42 step alone: each
/// ends at the current version with one plan holding every planned Target in
/// the earliest night's order, and its other rows kept.
#[tokio::test]
async fn version_40_and_41_catalogs_upgrade_to_42_keeping_plan_membership() {
    for (version, ddl) in [(40, V40), (41, V41)] {
        let fx = Fixture::new();
        let (scratch, [ngc, ic, m31]) = saved_targets(["NGC 7000", "IC 1396", "M 31"]).await;
        catalog_at(
            version,
            ddl,
            &fx.db,
            &scratch.db,
            &["2026-10-24", "2026-10-25"],
            &[("2026-10-25", m31, 0), ("2026-10-25", ic, 1), ("2026-10-24", ngc, 0)],
        )
        .await;

        let catalog = Catalog::open(&fx.db).await.unwrap();
        let plan = catalog.plan().await.unwrap();
        assert_eq!(plan.targets, [ngc, m31, ic], "v{version}");
        assert_eq!(plan.revision, 1, "v{version}");
        catalog.close().await.unwrap();

        let mut conn = raw(&fx.db).await;
        let (recorded, tables): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT value FROM catalog_meta WHERE key = 'schema_version'), \
             (SELECT COUNT(*) FROM sqlite_master WHERE name IN ('night_plans', \
             'night_plan_targets'))",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        conn.close().await.unwrap();
        assert_eq!(recorded, persistence_library::SCHEMA_VERSION, "v{version}");
        assert_eq!(recorded, 42, "v{version}");
        assert_eq!(tables, 0, "v{version}: the per-night tables are dropped");
    }
}

/// A scratch catalog holding saved Targets with these designations, for
/// [`catalog_at`] to copy, and their ids in order.
async fn saved_targets<const N: usize>(designations: [&str; N]) -> (Fixture, [Uuid; N]) {
    let scratch = Fixture::new();
    let catalog = Catalog::open(&scratch.db).await.unwrap();
    let mut ids = [Uuid::nil(); N];
    for (id, designation) in ids.iter_mut().zip(designations) {
        let key = designation.to_lowercase();
        *id = catalog.save_target(&target(designation, &key), None).await.unwrap().candidate.id;
    }
    catalog.close().await.unwrap();
    (scratch, ids)
}

const V37: &str = include_str!("fixtures/catalog_v37.sql");
const V40: &str = include_str!("fixtures/catalog_v40.sql");
const V41: &str = include_str!("fixtures/catalog_v41.sql");

/// A catalog at `version`, created from that version's own DDL `ddl`
/// (`fixtures/catalog_v<version>.sql`), holding every Target row of the catalog at
/// `targets`, the night plans `nights` and the rows `members` as
/// `(night, Target, position)`.
async fn catalog_at(
    version: i64,
    ddl: &'static str,
    db: &Path,
    targets: &Path,
    nights: &[&str],
    members: &[(&str, Uuid, i64)],
) {
    let options = SqliteConnectOptions::new().filename(db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(ddl).execute(&mut conn).await.unwrap();
    let recorded: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(recorded, version, "the fixture records its own version");
    sqlx::query("ATTACH DATABASE ?1 AS scratch")
        .bind(targets.display().to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO targets (id, designation, common_name, object_type, ra_deg, dec_deg, frame, \
         provenance, provider_id, decision_revision, updated_at) \
         SELECT id, designation, common_name, object_type, ra_deg, dec_deg, frame, provenance, \
         provider_id, decision_revision, updated_at FROM scratch.targets",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("DETACH DATABASE scratch").execute(&mut conn).await.unwrap();
    for (revision, night) in (1_i64..).zip(nights) {
        sqlx::query("INSERT INTO night_plans VALUES (?1, ?2, '2026-10-20T20:00:00Z')")
            .bind(night)
            .bind(revision)
            .execute(&mut conn)
            .await
            .unwrap();
    }
    for (night, id, position) in members {
        sqlx::query("INSERT INTO night_plan_targets VALUES (?1, ?2, ?3)")
            .bind(night)
            .bind(id.to_string())
            .bind(position)
            .execute(&mut conn)
            .await
            .unwrap();
    }
    conn.close().await.unwrap();
}
