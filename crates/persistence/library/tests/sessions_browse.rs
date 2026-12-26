// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions browse read (spec 073 EQB-FR-03..07, -10, -11, -16,
//! EQB-AC-01..05, -13, -15): one page with the matched-set total, group
//! totals over the whole matched set and every facet count, each facet
//! leaving out only its own narrowing. Fixture files are real and only read.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::BTreeMap;

use calibration_support::{calibration_frame, frame, raw, scan_frames};
use persistence_library::{
    Catalog, GroupTotal, RigCount, RigFacet, SessionBrowse, SessionBrowseQuery, SessionGroup,
    SessionQuery, SessionSort, SessionSortColumn, StatusCounts, SuggestedAssociation,
};
use platevault_model::{
    AssociationKind, AssociationState, Equipment, EvidenceItem, Issue, IssueKind, IssueOwner,
    IssueSeverity, Location, Provenance, Session,
};
use support::*;
use uuid::Uuid;

const NIGHTS: usize = 12;

/// Night `index` (0 is the oldest).
fn night(index: usize) -> String {
    format!("2026-09-{:02}", index + 1)
}

fn rig(name: &str) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: None,
        telescope: None,
        focal_length_mm: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

/// Twelve Ha sessions, one a night: nights 0-6 on `RedCat 51`, 7-9 on `Esprit
/// 100`, 10 with no rig and 11 with only a suggested Esprit row. A third rig,
/// Askar, holds no session.
#[allow(dead_code)]
struct World {
    fx: Fixture,
    catalog: Catalog,
    location: Location,
    sessions: Vec<Session>,
    redcat: Equipment,
    esprit: Equipment,
    askar: Equipment,
}

async fn world() -> World {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let files = (0..NIGHTS)
        .map(|i| {
            let mut metadata = calibration_frame("LIGHT", Some("Ha"), 300.0, &night(i));
            metadata.camera = Some(if i < 7 { "ASI2600MM" } else { "ASI533MC" }.into());
            frame(&fx.root, &format!("n{i:02}/Ha_001.fits"), metadata)
        })
        .collect();
    scan_frames(&catalog, &location, files).await;
    let listed = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let sessions = (0..NIGHTS)
        .map(|i| {
            let tag = format!("night={}", night(i));
            listed.iter().find(|s| s.session.key.0.contains(&tag)).unwrap().session.clone()
        })
        .collect();
    let redcat = catalog.save_equipment(&rig("RedCat 51"), None).await.unwrap();
    let esprit = catalog.save_equipment(&rig("Esprit 100"), None).await.unwrap();
    let askar = catalog.save_equipment(&rig("Askar 103"), None).await.unwrap();
    let world = World { fx, catalog, location, sessions, redcat, esprit, askar };
    for i in 0..10 {
        let rig = if i < 7 { world.redcat.id } else { world.esprit.id };
        world.confirm_rig(i, rig).await;
    }
    world.suggest_rig(11, world.esprit.id).await;
    world
}

impl World {
    fn id(&self, index: usize) -> Uuid {
        self.sessions[index].id
    }

    async fn fresh(&self, index: usize) -> Session {
        self.catalog.session(self.id(index)).await.unwrap().summary.session
    }

    async fn confirm_rig(&self, index: usize, rig: Uuid) {
        let session = self.fresh(index).await;
        self.catalog.confirm_equipment(&[expected_session(&session)], rig).await.unwrap();
    }

    async fn suggest_rig(&self, index: usize, rig: Uuid) {
        let session = self.fresh(index).await;
        let assets = self.catalog.session(session.id).await.unwrap().assets;
        let suggestion = SuggestedAssociation {
            expected_target_generation: None,
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            kind: AssociationKind::Equipment,
            subject_id: Some(rig),
            state: AssociationState::Suggested,
            evidence: vec![EvidenceItem::Unknown { field: "telescop".into() }],
            provenance: Provenance::Inferred { rule: "rig-headers".into() },
            expected_observations: assets.iter().map(|a| (a.id, a.fingerprint.clone())).collect(),
            expected_decisions: assets.iter().map(|a| (a.id, a.decision_revision)).collect(),
            expected_observation_revisions: assets
                .iter()
                .map(|a| (a.id, a.observation_revision))
                .collect(),
        };
        self.catalog.record_suggestions(&[suggestion]).await.unwrap();
    }

    async fn confirm_target(&self, index: usize, name: &str) {
        let candidate = target(name, &name.to_lowercase());
        let target = self.catalog.save_target(&candidate, None).await.unwrap();
        let session = self.fresh(index).await;
        let expected = [expected_session(&session)];
        self.catalog.associate_target(&expected, target.candidate.id).await.unwrap();
    }

    /// Store the session's frame as a reviewed decision whose bytes changed
    /// (Changed content), the session issue the browse derives.
    async fn change_content(&self, index: usize) {
        let mut conn = raw(&self.fx.db).await;
        sqlx::query(
            "UPDATE assets SET quality = 'usable', quality_basis = NULL WHERE session_id = ?1",
        )
        .bind(self.id(index).to_string())
        .execute(&mut conn)
        .await
        .unwrap();
        sqlx::Connection::close(conn).await.unwrap();
    }

    /// Store the session's frame as moved to the OS Trash.
    async fn trash(&self, index: usize) {
        let mut conn = raw(&self.fx.db).await;
        sqlx::query("UPDATE assets SET availability = 'trashed' WHERE session_id = ?1")
            .bind(self.id(index).to_string())
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::Connection::close(conn).await.unwrap();
    }

    /// Rewrite the session's stored capture key, field by field.
    async fn rekey(&self, index: usize, edit: impl Fn(&mut Vec<(String, String)>)) {
        let mut conn = raw(&self.fx.db).await;
        let id = self.id(index).to_string();
        let key: String = sqlx::query_scalar("SELECT capture_key FROM sessions WHERE id = ?1")
            .bind(&id)
            .fetch_one(&mut conn)
            .await
            .unwrap();
        let mut parts = key.split('|');
        let head = parts.next().unwrap().to_owned();
        let mut fields: Vec<(String, String)> = parts
            .map(|field| {
                let (name, value) = field.split_once('=').unwrap();
                (name.to_owned(), value.to_owned())
            })
            .collect();
        edit(&mut fields);
        let key = std::iter::once(head)
            .chain(fields.iter().map(|(name, value)| format!("{name}={value}")))
            .collect::<Vec<_>>()
            .join("|");
        sqlx::query("UPDATE sessions SET capture_key = ?1 WHERE id = ?2")
            .bind(key)
            .bind(&id)
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::Connection::close(conn).await.unwrap();
    }

    async fn browse(&self, query: SessionBrowseQuery) -> SessionBrowse {
        self.catalog.sessions_browse(&query).await.unwrap()
    }

    fn indexes(&self, browse: &SessionBrowse) -> Vec<usize> {
        browse
            .rows
            .iter()
            .map(|row| self.sessions.iter().position(|s| s.id == row.session.id).unwrap())
            .collect()
    }

    fn rig_counts(browse: &SessionBrowse) -> Vec<(Option<String>, u64)> {
        browse.facets.rig.iter().map(|c| (c.name.clone(), c.count)).collect()
    }
}

fn only(rigs: &[Uuid]) -> RigFacet {
    RigFacet { equipment_ids: rigs.to_vec(), include_no_rig: false }
}

fn no_rig() -> RigFacet {
    RigFacet { equipment_ids: Vec::new(), include_no_rig: true }
}

/// Every saved rig by name with 7 `RedCat`, 3 `Esprit` and 2 No rig.
fn seven_three_two() -> Vec<(Option<String>, u64)> {
    vec![
        (Some("Askar 103".into()), 0),
        (Some("Esprit 100".into()), 3),
        (Some("RedCat 51".into()), 7),
        (None, 2),
    ]
}

#[tokio::test]
async fn a_rig_lists_its_sessions_and_the_facet_counts_every_rig() {
    let w = world().await;
    let browse =
        w.browse(SessionBrowseQuery { rig: Some(only(&[w.redcat.id])), ..Default::default() });
    let browse = browse.await;

    assert_eq!(w.indexes(&browse), [6, 5, 4, 3, 2, 1, 0]);
    assert_eq!(browse.total, 7);
    assert_eq!(World::rig_counts(&browse), seven_three_two());
    assert_eq!(browse.facets.rig[0].equipment_id, Some(w.askar.id));
    let rigs: Vec<_> = browse.rows.iter().map(|row| row.rig.clone().unwrap().name).collect();
    assert_eq!(rigs, ["RedCat 51"; 7]);
}

#[tokio::test]
async fn two_rigs_list_both_and_the_facet_keeps_each_count() {
    let w = world().await;
    let rigs = Some(only(&[w.redcat.id, w.esprit.id]));
    let browse = w.browse(SessionBrowseQuery { rig: rigs, ..Default::default() }).await;

    assert_eq!(browse.total, 10);
    assert_eq!(w.indexes(&browse), [9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    assert_eq!(World::rig_counts(&browse), seven_three_two());
}

#[tokio::test]
async fn no_rig_holds_sessions_whose_rig_is_not_confirmed() {
    let w = world().await;
    let browse = w.browse(SessionBrowseQuery { rig: Some(no_rig()), ..Default::default() }).await;

    assert_eq!(w.indexes(&browse), [11, 10]);
    assert!(browse.rows.iter().all(|row| row.rig.is_none()));
}

#[tokio::test]
async fn an_unknown_rig_id_is_ignored() {
    let w = world().await;
    let rigs = Some(only(&[w.esprit.id, Uuid::new_v4()]));
    let browse = w.browse(SessionBrowseQuery { rig: rigs, ..Default::default() }).await;

    assert_eq!(w.indexes(&browse), [9, 8, 7]);

    let stale = Some(only(&[Uuid::new_v4()]));
    let browse = w.browse(SessionBrowseQuery { rig: stale, ..Default::default() }).await;
    assert_eq!(browse.total, 12, "only unknown ids do not narrow");
}

#[tokio::test]
async fn status_counts_keep_the_rig_and_rig_counts_keep_the_status() {
    let w = world().await;
    // Needs a Target: every session but 0 (RedCat) and 8 (Esprit).
    w.confirm_target(0, "NGC 7000").await;
    w.confirm_target(8, "M 81").await;
    let browse = w
        .browse(SessionBrowseQuery {
            status: Some(persistence_library::SessionFilter::NeedsTarget),
            rig: Some(only(&[w.redcat.id])),
            ..Default::default()
        })
        .await;

    assert_eq!(w.indexes(&browse), [6, 5, 4, 3, 2, 1]);
    assert_eq!(browse.facets.status.all, 7);
    assert_eq!(browse.facets.status.needs_target, 6);
    assert_eq!(browse.facets.status.trashed, 0);
    assert_eq!(
        World::rig_counts(&browse),
        [
            (Some("Askar 103".into()), 0),
            (Some("Esprit 100".into()), 2),
            (Some("RedCat 51".into()), 6),
            (None, 2),
        ]
    );
}

#[tokio::test]
async fn trashed_counts_its_own_members_whatever_status_is_selected() {
    let w = world().await;
    w.trash(3).await;
    w.trash(8).await;

    let live = w.browse(SessionBrowseQuery::default()).await;
    assert_eq!(live.facets.status.trashed, 2);
    assert_eq!(live.facets.status.all, 10);
    assert_eq!(live.total, 10);

    let trashed = w
        .browse(SessionBrowseQuery {
            status: Some(persistence_library::SessionFilter::Trashed),
            rig: Some(only(&[w.redcat.id])),
            ..Default::default()
        })
        .await;
    assert_eq!(w.indexes(&trashed), [3]);
    assert_eq!(trashed.facets.status.trashed, 1);
    assert_eq!(trashed.facets.status.all, 6);
    let counts: BTreeMap<_, _> = World::rig_counts(&trashed).into_iter().collect();
    assert_eq!(counts[&Some("RedCat 51".into())], 1);
    assert_eq!(counts[&Some("Esprit 100".into())], 1);
}

#[tokio::test]
async fn the_page_is_cut_after_every_narrowing() {
    let w = world().await;
    // The three Esprit sessions sit behind the four newest sessions.
    let query = SessionBrowseQuery { limit: 4, ..Default::default() };
    assert_eq!(w.indexes(&w.browse(query.clone()).await), [11, 10, 9, 8]);

    let esprit = SessionBrowseQuery { rig: Some(only(&[w.esprit.id])), limit: 2, ..query.clone() };
    let first = w.browse(esprit.clone()).await;
    assert_eq!(w.indexes(&first), [9, 8]);
    assert_eq!(first.total, 3);
    let second = w.browse(SessionBrowseQuery { after: first.next.clone(), ..esprit.clone() }).await;
    assert_eq!(w.indexes(&second), [7]);
    assert_eq!((second.total, second.next), (3, None), "the cursor reads on to the end");
}

#[tokio::test]
async fn with_issues_finds_an_old_session_and_leaves_out_a_dismissed_one() {
    let w = world().await;
    w.change_content(0).await;
    w.change_content(1).await;
    let query = SessionBrowseQuery { with_issues: true, limit: 1, ..Default::default() };
    let browse = w.browse(query.clone()).await;
    assert_eq!(w.indexes(&browse), [1]);
    assert_eq!(browse.total, 2);
    assert_eq!(browse.facets.with_issues, 2);

    let issue = Issue::new(
        IssueKind::Drift,
        IssueOwner::Session { id: w.id(1) },
        Some(w.id(1)),
        1,
        None,
        None,
    );
    w.catalog.dismiss_issue(&issue.fingerprint).await.unwrap();
    let browse = w.browse(query).await;
    assert_eq!(w.indexes(&browse), [0]);
    assert_eq!(browse.facets.with_issues, 1);
    assert_eq!(browse.facets.status.all, 1);
}

#[tokio::test]
async fn search_matches_key_values_and_the_rig_name_and_narrows_every_count() {
    let w = world().await;
    let by_rig = w
        .browse(SessionBrowseQuery { search: Some("  esPRIT ".into()), ..Default::default() })
        .await;
    assert_eq!(w.indexes(&by_rig), [9, 8, 7]);
    assert_eq!(by_rig.facets.status.all, 3);
    let counts: BTreeMap<_, _> = World::rig_counts(&by_rig).into_iter().collect();
    assert_eq!(counts[&Some("RedCat 51".into())], 0);
    assert_eq!(counts[&None], 0);

    let by_key =
        w.browse(SessionBrowseQuery { search: Some("asi533".into()), ..Default::default() }).await;
    assert_eq!(w.indexes(&by_key), [11, 10, 9, 8, 7]);

    let by_raw_key = w
        .browse(SessionBrowseQuery { search: Some("filter=ha".into()), ..Default::default() })
        .await;
    assert_eq!(by_raw_key.total, 12);
    for across in ["ha 300", "ha\u{1f}light", "ha\u{1f}"] {
        let query = SessionBrowseQuery { search: Some(across.into()), ..Default::default() };
        let browse = w.browse(query).await;
        assert_eq!(browse.total, 0, "{across:?}: a search never spans two fields");
        assert_eq!(browse.facets.status.all, 0, "{across:?}");
    }

    let blank = w.browse(SessionBrowseQuery { search: Some("  ".into()), ..Default::default() });
    assert_eq!(blank.await.total, 12);
}

#[tokio::test]
async fn a_rename_shows_on_the_next_read() {
    let w = world().await;
    let mut esprit = w.esprit.clone();
    esprit.name = "Esprit 100 ED".into();
    let revision = esprit.decision_revision;
    w.catalog.save_equipment(&esprit, Some(revision)).await.unwrap();
    let browse =
        w.browse(SessionBrowseQuery { search: Some("100 ed".into()), ..Default::default() }).await;
    assert_eq!(w.indexes(&browse), [9, 8, 7]);
    assert_eq!(browse.rows[0].rig.as_ref().unwrap().name, "Esprit 100 ED");
}

#[tokio::test]
async fn rig_groups_count_the_whole_matched_set_in_rig_order() {
    let w = world().await;
    let browse = w
        .browse(SessionBrowseQuery { group: SessionGroup::Rig, limit: 2, ..Default::default() })
        .await;

    assert_eq!(w.indexes(&browse), [9, 8]);
    assert_eq!(
        browse.groups,
        [
            GroupTotal { key: Some(w.esprit.id.to_string()), count: 3 },
            GroupTotal { key: Some(w.redcat.id.to_string()), count: 7 },
            GroupTotal { key: None, count: 2 },
        ]
    );
    assert_eq!(browse.groups.iter().map(|g| g.count).sum::<u64>(), browse.total);
}

#[tokio::test]
async fn night_groups_and_the_rig_sort_put_no_rig_last() {
    let w = world().await;
    let nights = w.browse(SessionBrowseQuery { group: SessionGroup::Night, ..Default::default() });
    let nights = nights.await;
    assert_eq!(nights.groups.len(), NIGHTS);
    assert_eq!(nights.groups[0], GroupTotal { key: Some(night(11)), count: 1 });

    for descending in [false, true] {
        let sort = SessionSort { column: SessionSortColumn::Rig, descending };
        let browse = w.browse(SessionBrowseQuery { sort, ..Default::default() }).await;
        let indexes = w.indexes(&browse);
        assert_eq!(indexes[10..], [11, 10], "descending {descending}");
        let first = if descending { "RedCat 51" } else { "Esprit 100" };
        assert_eq!(browse.rows[0].rig.as_ref().unwrap().name, first);
    }
}

/// The Session sort compares night, filter and exposure each on its own: an
/// unknown comes last in both directions, also on a tie on the fields before.
#[tokio::test]
async fn the_session_sort_puts_each_unknown_field_last_both_ways() {
    let w = world().await;
    let drop_field = |name: &'static str| {
        move |fields: &mut Vec<(String, String)>| fields.retain(|(n, _)| n != name)
    };
    let night_of = |index: usize| {
        move |fields: &mut Vec<(String, String)>| {
            for (name, value) in fields.iter_mut() {
                if name == "night" {
                    *value = night(index);
                }
            }
        }
    };
    w.rekey(0, drop_field("night")).await;
    // 2 ties 1 on night and has no filter; 4 ties 3 on night and filter and
    // has no exposure.
    w.rekey(2, night_of(1)).await;
    w.rekey(2, drop_field("filter")).await;
    w.rekey(4, night_of(3)).await;
    w.rekey(4, drop_field("exposure_s")).await;

    for (descending, expected) in [
        (false, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0]),
        (true, [11, 10, 9, 8, 7, 6, 5, 3, 4, 1, 2, 0]),
    ] {
        let sort = SessionSort { column: SessionSortColumn::Session, descending };
        let browse = w.browse(SessionBrowseQuery { sort, ..Default::default() }).await;
        assert_eq!(w.indexes(&browse), expected, "descending {descending}");
        let first = w.browse(SessionBrowseQuery { sort, limit: 1, ..Default::default() }).await;
        assert_eq!(w.indexes(&first), [expected[0]], "descending {descending}");
        assert_eq!(first.total, 12);
    }
}

#[tokio::test]
async fn with_no_narrowing_the_counts_add_up_to_the_total() {
    let w = world().await;
    let browse = w.browse(SessionBrowseQuery::default()).await;
    assert_eq!(browse.total, 12);
    assert_eq!(browse.facets.rig.iter().map(|c: &RigCount| c.count).sum::<u64>(), 12);
    assert_eq!(
        browse.facets.status,
        StatusCounts {
            all: 12,
            needs_target: 12,
            needs_review: 0,
            not_in_any_project: 0,
            needs_calibration: 12,
            trashed: 0,
            duplicates: 0
        }
    );
}

#[tokio::test]
async fn browsing_writes_nothing() {
    let w = world().await;
    w.change_content(2).await;
    let tables = [
        "sessions",
        "associations",
        "assets",
        "session_rig_versions",
        "issue_dismissals",
        "measurement_runs",
    ];
    let before = calibration_support::dump_tables(&w.fx.db, &tables).await;
    let query = SessionBrowseQuery {
        rig: Some(only(&[w.redcat.id])),
        with_issues: true,
        search: Some("ha".into()),
        group: SessionGroup::Rig,
        ..Default::default()
    };
    w.browse(query).await;
    assert_eq!(calibration_support::dump_tables(&w.fx.db, &tables).await, before);
}

fn session_issue(kind: IssueKind, id: Uuid) -> Issue {
    Issue::new(kind, IssueOwner::Session { id }, Some(id), 1, None, None)
}

#[tokio::test]
async fn a_severity_narrows_before_the_page_is_cut_and_every_count_follows() {
    let w = world().await;
    // The only Changed content session is the oldest, last in the default order.
    w.change_content(0).await;
    let query = SessionBrowseQuery {
        severity: Some(IssueSeverity::Warning),
        limit: 1,
        group: SessionGroup::Rig,
        ..Default::default()
    };
    let browse = w.browse(query.clone()).await;

    assert_eq!(w.indexes(&browse), [0]);
    assert_eq!(browse.total, 1);
    assert_eq!(browse.facets.status.all, 1);
    assert_eq!(browse.facets.with_issues, 1);
    let counts: BTreeMap<_, _> = World::rig_counts(&browse).into_iter().collect();
    assert_eq!(counts[&Some("RedCat 51".into())], 1);
    assert_eq!(counts[&Some("Esprit 100".into())], 0);
    assert_eq!(browse.groups, [GroupTotal { key: Some(w.redcat.id.to_string()), count: 1 }]);

    let danger = SessionBrowseQuery { severity: Some(IssueSeverity::Danger), ..query };
    assert_eq!(w.browse(danger).await.total, 0);
}

#[tokio::test]
async fn library_counts_a_session_is_a_member_of_count_only_when_asked() {
    let w = world().await;
    // Session 0 has a Target and no Project: the Not in any Project count, Info.
    w.confirm_target(0, "NGC 7000").await;
    let own = SessionBrowseQuery { severity: Some(IssueSeverity::Info), ..Default::default() };
    assert_eq!(w.browse(own.clone()).await.total, 0);

    let library = SessionBrowseQuery { library_issues: true, ..own };
    let browse = w.browse(library.clone()).await;
    assert_eq!(w.indexes(&browse), [0]);
    assert_eq!(browse.facets.status.not_in_any_project, 1);

    // Dismissing that count takes the session out and into Show dismissed.
    let count = Issue::new(IssueKind::NotInProject, IssueOwner::Library, None, 1, None, None);
    w.catalog.dismiss_issue(&count.fingerprint).await.unwrap();
    assert_eq!(w.browse(library).await.total, 0);
    let shown = w.browse(SessionBrowseQuery { dismissed_issues: true, ..Default::default() });
    assert_eq!(w.indexes(&shown.await), [0]);
}

#[tokio::test]
async fn show_dismissed_finds_a_session_with_a_dismissed_issue_beyond_the_first_page() {
    let w = world().await;
    w.change_content(0).await;
    w.change_content(5).await;
    w.catalog.dismiss_issue(&session_issue(IssueKind::Drift, w.id(0)).fingerprint).await.unwrap();
    let query = SessionBrowseQuery { dismissed_issues: true, limit: 1, ..Default::default() };
    let browse = w.browse(query).await;

    assert_eq!(w.indexes(&browse), [0]);
    assert_eq!(browse.total, 1);
    assert_eq!(browse.facets.status.all, 1);
    assert_eq!(browse.facets.with_issues, 1, "session 5's issue still counts under With issues");
}

#[tokio::test]
async fn session_ids_narrow_before_the_page_is_cut_and_every_count_follows() {
    let w = world().await;
    let ids = Some(vec![w.id(0), w.id(3), w.id(11)]);
    let browse = w
        .browse(SessionBrowseQuery { session_ids: ids.clone(), limit: 1, ..Default::default() })
        .await;
    assert_eq!(w.indexes(&browse), [11]);
    assert_eq!(browse.total, 3);
    assert_eq!(browse.facets.status.all, 3);
    let counts: BTreeMap<_, _> = World::rig_counts(&browse).into_iter().collect();
    assert_eq!(counts[&Some("RedCat 51".into())], 2);
    assert_eq!(counts[&None], 1);

    let none = w.browse(SessionBrowseQuery { session_ids: Some(Vec::new()), ..Default::default() });
    assert_eq!(none.await.total, 0);
}

/// The copy-count sort with no session holding a copy: every key ties, so
/// each direction walks the default order (newest night first), page by page,
/// each session once.
#[tokio::test]
async fn the_copy_count_sort_ties_fall_back_to_the_default_order_across_pages() {
    let w = world().await;
    for descending in [false, true] {
        let sort = SessionSort { column: SessionSortColumn::Duplicates, descending };
        let mut walked = Vec::new();
        let mut after = None;
        loop {
            let page = w
                .browse(SessionBrowseQuery {
                    sort,
                    limit: 5,
                    after: after.clone(),
                    ..Default::default()
                })
                .await;
            walked.extend(w.indexes(&page));
            if page.next.is_none() {
                break;
            }
            after = page.next;
        }
        let newest_first: Vec<usize> = (0..NIGHTS).rev().collect();
        assert_eq!(walked, newest_first, "descending {descending}");
    }
}

/// FR-130: a confirmed rig and a confirmed Target are user decisions, each one
/// `created` Activity row naming what was confirmed.
#[tokio::test]
async fn a_confirmed_rig_and_target_are_activity_rows() {
    let w = world().await;
    w.confirm_target(0, "NGC 7000").await;
    let feed = w.catalog.activity_operations(None, 0, 50).await.unwrap();
    let created: Vec<_> = feed
        .iter()
        .filter(|row| row.kind == platevault_model::ActivityKind::Created)
        .map(|row| {
            let subject = row.subject.as_ref().unwrap();
            (row.action.clone().unwrap(), subject.kind.clone(), subject.label.clone())
        })
        .collect();
    let count = |action: &str, label: &str| {
        created.iter().filter(|(a, _, l)| a == action && l == label).count()
    };
    assert_eq!(count("rig_confirm", "RedCat 51"), 7);
    assert_eq!(count("rig_confirm", "Esprit 100"), 3);
    assert_eq!(count("target_confirm", "NGC 7000"), 1);
    assert_eq!(created.len(), 11);
}
