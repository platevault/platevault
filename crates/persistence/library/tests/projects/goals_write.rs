// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// PRJ-FR-02, PRJ-AC-25 (D-W94, D-W96): removing a rig or a subject changes
/// only the suggestions, also when the Project holds their sessions. The held
/// session stays with its group and joined Target until the user removes it.
#[tokio::test]
async fn removing_a_held_subject_or_rig_changes_only_the_suggestions() {
    let world = world().await;
    let catalog = &world.catalog;
    let input = ProjectInput {
        subjects: vec![subject(&world.ngc7000), subject(&world.m81)],
        rig_ids: vec![world.redcat.id, world.esprit.id],
        ..hoo(&world)
    };
    let project = catalog.create_project(&input).await.unwrap();
    let ha = world.session(RC_HA_1).await.id;
    let held = hold(catalog, project.id, ha, world.redcat.id).await;
    let membership = dump(&world.fx.db, &["project_sessions", "project_groups"]).await;
    let on = |rig: Uuid, candidates: &[ProjectCandidate]| {
        candidates.iter().filter(|c| c.rig_id == rig).count()
    };
    let before = catalog.project_candidates(project.id).await.unwrap();
    assert!(on(world.redcat.id, &before) > 0 && on(world.esprit.id, &before) > 0, "{before:#?}");

    // Esprit and M 81 hold no session of the Project; RedCat and NGC 7000 do.
    let project =
        catalog.set_project_rigs(project.id, held.revision, &[world.redcat.id]).await.unwrap();
    let only_ngc = vec![subject(&world.ngc7000)];
    let project =
        catalog.set_project_subjects(project.id, project.revision, &only_ngc).await.unwrap();
    let project = catalog.set_project_rigs(project.id, project.revision, &[]).await.unwrap();
    assert_eq!(project.rig_ids, Vec::<Uuid>::new());
    assert_eq!(catalog.project_candidates(project.id).await.unwrap(), Vec::new(), "no rig left");
    let project = catalog.set_project_subjects(project.id, project.revision, &[]).await.unwrap();
    assert_eq!(project.subjects, Vec::new());

    let desired = catalog.project_desired(project.id).await.unwrap();
    assert_eq!(desired.sessions, held.sessions, "the held session stays");
    assert_eq!(desired.groups, held.groups, "and so does its group on RedCat");
    assert_eq!(
        dump(&world.fx.db, &["project_sessions", "project_groups"]).await,
        membership,
        "no session or group changed"
    );

    // The user removes it; then nothing is left of it.
    let desired = remove(catalog, project.id, ha).await;
    assert!(desired.sessions.is_empty() && desired.groups.is_empty(), "{desired:#?}");
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-02, PRJ-AC-49 (D-W134): re-pointing a subject at a Target whose
/// goals are hidden shows them again and hides the subject's own under its
/// old Target, also when the Project holds a session on the old Target; that
/// session stays.
#[tokio::test]
async fn re_pointing_a_held_subject_swaps_its_hidden_goals() {
    let world = world().await;
    let catalog = &world.catalog;
    let ngc = &world.ngc7000;
    let ic = catalog.save_target(&target("IC 5070", "ic 5070"), None).await.unwrap();
    let input = ProjectInput { subjects: vec![subject(&ic)], ..hoo(&world) };
    let project = catalog.create_project(&input).await.unwrap();
    let ic_goals = [integration(&ic, None, "Ha", 8 * 3_600)];
    let project = catalog.set_project_goals(project.id, 1, &ic_goals).await.unwrap();
    let pelican = subject_goals(&project, &ic);
    let project =
        catalog.set_project_subjects(project.id, project.revision, &[subject(ngc)]).await.unwrap();
    assert!(project.goals.is_empty(), "IC 5070's Ha 8h is hidden");
    let ngc_goals =
        [integration(ngc, None, "Ha", 10 * 3_600), integration(ngc, None, "OIII", 12 * 3_600)];
    let project =
        catalog.set_project_goals(project.id, project.revision, &ngc_goals).await.unwrap();
    let north_america = subject_goals(&project, ngc);
    let ha = world.session(RC_HA_1).await.id;
    let held = hold(catalog, project.id, ha, world.redcat.id).await;

    let project =
        catalog.set_project_subjects(project.id, held.revision, &[subject(&ic)]).await.unwrap();
    assert_eq!(
        (project.subjects.len(), project.subjects[0].target_id),
        (1, ic.candidate.id),
        "NGC 7000's subject now points at IC 5070"
    );
    assert_eq!(subject_goals(&project, &ic), pelican, "Ha 8h is shown again");
    assert_eq!(project.goals.len(), 1, "Ha 10h and OIII 12h are hidden: {:#?}", project.goals);
    assert_eq!(catalog.project_desired(project.id).await.unwrap().sessions, held.sessions);

    let project =
        catalog.set_project_subjects(project.id, project.revision, &[subject(ngc)]).await.unwrap();
    assert_eq!(subject_goals(&project, ngc), north_america, "hidden under NGC 7000");
    assert_eq!(project.goals.len(), 2, "{:#?}", project.goals);
    world.catalog.close().await.unwrap();
}

/// `(id, group, goal)` of the goals of `target`'s subject, in goal order.
fn subject_goals(project: &Project, target: &TargetRecord) -> Vec<(Uuid, Option<Uuid>, GoalSpec)> {
    let Some(subject) = project.subjects.iter().find(|s| s.target_id == target.candidate.id) else {
        return Vec::new();
    };
    project
        .goals
        .iter()
        .filter(|goal| goal.subject_id == subject.id)
        .map(|goal| (goal.id, goal.group_id, goal.goal.clone()))
        .collect()
}

/// D-W128, PRJ-FR-02/03: removing a subject keeps its goals hidden. They leave
/// the Project and its goal count while the subject is out, and the Project's
/// sessions stay. Adding the Target back, as a subject or through one of its
/// sessions, restores the same goals with their ids and edited values, not a
/// template's. A panel goal whose group is no longer a panel stays out.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario over removal and both re-adds")]
async fn removed_subject_goals_stay_hidden_and_return_when_added_back() {
    let world = world().await;
    let catalog = &world.catalog;
    let (ngc, m81) = (&world.ngc7000, &world.m81);
    let both = vec![subject(ngc), subject(m81)];
    let input = ProjectInput { subjects: both.clone(), ..hoo(&world) };
    let project = catalog.create_project(&input).await.unwrap();
    let ha = world.session(RC_HA_1).await.id;
    let desired = hold(catalog, project.id, ha, world.redcat.id).await;
    let panel = desired.groups[0].id;
    let name = GroupName::new("Panel 1").unwrap();
    let desired = catalog
        .set_project_group_panel(project.id, desired.revision, panel, true, Some(&name))
        .await
        .unwrap();
    let templates = catalog.goal_templates().await.unwrap();
    let hoo_template = templates.iter().find(|template| template.name == "HOO").unwrap().id;
    let project = catalog
        .apply_goal_template(
            project.id,
            desired.revision,
            hoo_template,
            1,
            m81.candidate.id,
            None,
            None,
        )
        .await
        .unwrap();
    let goals = vec![
        integration(ngc, None, "Ha", 36_000),
        integration(m81, None, "Ha", 7_200),
        integration(m81, None, "OIII", 36_000),
        integration(m81, Some(panel), "Ha", 3_600),
    ];
    let project = catalog.set_project_goals(project.id, project.revision, &goals).await.unwrap();
    let kept = subject_goals(&project, m81);
    assert_eq!(kept.len(), 3, "{:#?}", project.goals);
    assert_eq!(kept[0].2, goals[1].goal, "M 81's Ha goal is edited from the template's 10 h");
    let ngc_goals = subject_goals(&project, ngc);
    let membership = dump(&world.fx.db, &["project_sessions"]).await;

    // Removed: its goals are hidden from the Project and its goal count.
    let only_ngc = vec![subject(ngc)];
    let project =
        catalog.set_project_subjects(project.id, project.revision, &only_ngc).await.unwrap();
    assert_eq!(project.goals.len(), 1, "{:#?}", project.goals);
    assert_eq!(subject_goals(&project, ngc), ngc_goals);
    assert_eq!(catalog.list_projects(&ProjectQuery::default()).await.unwrap()[0].goal_count, 1);
    assert_eq!(dump(&world.fx.db, &["project_sessions"]).await, membership, "no session left");

    // Added back as a subject: the same goals, ids and edited values.
    let project = catalog.set_project_subjects(project.id, project.revision, &both).await.unwrap();
    assert_eq!(subject_goals(&project, m81), kept, "the hidden goals return");
    assert_eq!(subject_goals(&project, ngc), ngc_goals);
    assert_eq!(catalog.list_projects(&ProjectQuery::default()).await.unwrap()[0].goal_count, 4);
    assert_eq!(dump(&world.fx.db, &["project_sessions"]).await, membership, "no session joined");

    // Removed again, its panel group unmarked, then added back by adding an
    // M 81 session: the subject's own goals return, the panel goal does not.
    let project =
        catalog.set_project_subjects(project.id, project.revision, &only_ngc).await.unwrap();
    let desired =
        catalog.set_project_group_panel(project.id, project.revision, panel, false, None).await;
    assert!(!desired.unwrap().groups[0].panel, "no visible goal keeps the group a panel");
    let l = world.session(RC_L).await.id;
    hold(catalog, project.id, l, world.redcat.id).await;
    let project = catalog.project(project.id).await.unwrap();
    assert_eq!(subject_goals(&project, m81), kept[..2], "the subject's own goals return");
    assert_eq!(subject_goals(&project, ngc), ngc_goals);
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-05, PRJ-FR-08, PRJ-AC-02: every Project write, refused or committed,
/// changes no source file, no library quality decision and no session record
/// or membership; refusals write no Project row either.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario over every Project write")]
async fn project_write_changes_no_file_quality_or_membership() {
    let world = world().await;
    let catalog = &world.catalog;
    let decided = world.asset(RC_HA_1).await;
    catalog.set_quality(&[expected(&decided)], Quality::Usable, DiskProbe).await.unwrap();
    let library = dump(&world.fx.db, &LIBRARY_TABLES).await;

    let mut input = hoo(&world);
    input.goals = vec![integration(&world.ngc7000, None, "Ha", 36_000)];
    let project = catalog.create_project(&input).await.unwrap();
    assert_eq!(
        (project.revision, project.lifecycle, project.closed_at.clone()),
        (1, ProjectLifecycle::Open, None)
    );
    let project = catalog.update_project(project.id, 1, "NGC 7000 bicolor", None).await.unwrap();
    assert_eq!((project.name.as_str(), project.notes.clone()), ("NGC 7000 bicolor", None));
    let subjects = vec![subject(&world.ngc7000), subject(&world.m81)];
    let project = catalog.set_project_subjects(project.id, 2, &subjects).await.unwrap();
    let project =
        catalog.set_project_rigs(project.id, 3, &[world.redcat.id, world.esprit.id]).await;
    let project = project.unwrap();
    let goals = vec![
        integration(&world.ngc7000, None, "Ha", 36_000),
        GoalInput {
            target_id: world.m81.candidate.id,
            group_id: None,
            goal: GoalSpec::FrameCount {
                channel: Some("L".into()),
                goal_frames: 120,
                quality_bars: vec![QualityCriterion::UsableOnly],
            },
        },
    ];
    let project = catalog.set_project_goals(project.id, 4, &goals).await.unwrap();
    let hoo_template = catalog.goal_templates().await.unwrap()[0].id;
    let ngc = world.ngc7000.candidate.id;
    let project =
        catalog.apply_goal_template(project.id, 5, hoo_template, 1, ngc, None, None).await.unwrap();
    assert_eq!(project.revision, 6, "each write adds exactly one revision");
    let template = GoalTemplateInput {
        balance_band_percent: None,
        id: None,
        name: "Mine".into(),
        goals: vec![GoalSpec::FrameCount {
            channel: None,
            goal_frames: 10,
            quality_bars: vec![QualityCriterion::UsableOnly],
        }],
        deadline: None,
    };
    let saved = catalog.save_goal_template(&template, None).await.unwrap();
    catalog.delete_goal_template(saved.id, 1).await.unwrap();

    let projects = dump(&world.fx.db, &PROJECT_TABLES).await;
    for error in [
        catalog.update_project(project.id, 5, "stale", None).await.unwrap_err(),
        catalog.set_project_subjects(project.id, 5, &subjects).await.unwrap_err(),
        catalog.set_project_rigs(project.id, 5, &[world.redcat.id]).await.unwrap_err(),
        catalog.set_project_goals(project.id, 5, &goals).await.unwrap_err(),
        catalog
            .apply_goal_template(project.id, 5, hoo_template, 1, ngc, None, None)
            .await
            .unwrap_err(),
    ] {
        conflict_at(&error, project.id, 6);
    }
    for error in [
        catalog.update_project(project.id, 6, " ", None).await.unwrap_err(),
        catalog.update_project(Uuid::new_v4(), 1, "x", None).await.unwrap_err(),
        catalog
            .create_project(&ProjectInput { rig_ids: Vec::new(), ..hoo(&world) })
            .await
            .unwrap_err(),
        catalog
            .create_project(&ProjectInput { subjects: Vec::new(), ..hoo(&world) })
            .await
            .unwrap_err(),
    ] {
        assert!(["invalid_input", "not_found"].contains(&kind(&error).as_str()), "{error}");
    }
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, projects, "refusals wrote nothing");

    assert_eq!(dump(&world.fx.db, &LIBRARY_TABLES).await, library, "library rows unchanged");
    assert_eq!(catalog.asset(decided.id).await.unwrap().quality, Quality::Usable);
    assert_eq!(tree(&world.fx.root), world.before, "no file changed");
    let listed = catalog.list_projects(&ProjectQuery::default()).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (
            listed[0].id,
            listed[0].revision,
            listed[0].subjects.clone(),
            listed[0].rig_count,
            listed[0].goal_count
        ),
        (project.id, 6, vec!["NGC 7000".to_owned(), "M 81".to_owned()], 2, 3)
    );
    let m81_only =
        ProjectQuery { target_id: Some(world.m81.candidate.id), ..ProjectQuery::default() };
    assert_eq!(catalog.list_projects(&m81_only).await.unwrap().len(), 1);
    let none = ProjectQuery { target_id: Some(Uuid::new_v4()), ..ProjectQuery::default() };
    assert_eq!(catalog.list_projects(&none).await.unwrap(), [] as [ProjectSummary; 0]);
    world.catalog.close().await.unwrap();

    // Every Project record survives a restart unchanged.
    let reopened = Catalog::open(&world.fx.db).await.unwrap();
    assert_eq!(reopened.project(project.id).await.unwrap(), project);
    reopened.close().await.unwrap();
}

/// The Projects list returns every open Project under a large limit, and a
/// limit and offset page through them in name order: a silent cap would drop
/// Projects from the list.
#[tokio::test]
async fn the_project_list_returns_every_open_project_and_pages_them() {
    let world = world().await;
    let catalog = &world.catalog;
    let mut names = Vec::new();
    for index in 0..12 {
        let name = format!("Project {index:02}");
        catalog.create_project(&ProjectInput { name: name.clone(), ..hoo(&world) }).await.unwrap();
        names.push(name);
    }
    let listed = |offset, limit| {
        let query = ProjectQuery { offset, limit, ..ProjectQuery::default() };
        async move {
            let rows = catalog.list_projects(&query).await.unwrap();
            rows.into_iter().map(|row| row.name).collect::<Vec<_>>()
        }
    };
    assert_eq!(listed(0, 1000).await, names, "a large limit lists all 12");
    assert_eq!(listed(0, 0).await, names, "no limit lists all 12");
    assert_eq!(listed(0, 5).await, names[..5], "the first page");
    assert_eq!(listed(10, 5).await, names[10..], "the last, short page");
    world.catalog.close().await.unwrap();
}

/// Retire location review (R19) reads a Project through the copies of the
/// captures it holds, at its Project revision; a suggestion holds nothing.
#[tokio::test]
async fn project_references_name_the_copies_a_project_holds() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = catalog.create_project(&hoo(&world)).await.unwrap();
    let (first, esprit) = (world.asset(RC_HA_1).await, world.asset(ES_HA).await);
    let asked: BTreeSet<Uuid> = [first.id, esprit.id].into();
    let references = catalog.project_references(&asked).await.unwrap();
    assert!(references.is_empty(), "a suggestion holds nothing: {references:?}");

    hold(catalog, project.id, world.session(RC_HA_1).await.id, world.redcat.id).await;
    let project = catalog.project(project.id).await.unwrap();
    let references = catalog.project_references(&asked).await.unwrap();
    let read: Vec<_> = references
        .iter()
        .map(|r| (r.kind, r.id, r.name.as_str(), r.revision, r.asset_ids.clone()))
        .collect();
    assert_eq!(
        read,
        vec![(
            ReferenceKind::Project,
            project.id,
            "NGC 7000 HOO",
            project.revision,
            vec![first.id]
        )]
    );
    assert_eq!(
        catalog.project_references(&BTreeSet::new()).await.unwrap(),
        [] as [platevault_model::AssetReference; 0]
    );
    assert_eq!(tree(&world.fx.root), world.before, "no file changed");
    world.catalog.close().await.unwrap();
}

/// J20 S9: a Project may hold no subject and no rig while it is edited.
#[tokio::test]
async fn an_empty_subject_or_rig_list_is_accepted_while_editing() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = catalog.create_project(&hoo(&world)).await.unwrap();
    let project = catalog.set_project_subjects(project.id, project.revision, &[]).await.unwrap();
    assert_eq!(project.subjects.len(), 0);
    let project = catalog.set_project_rigs(project.id, project.revision, &[]).await.unwrap();
    assert_eq!(project.rig_ids.len(), 0);
    let project = catalog
        .set_project_subjects(project.id, project.revision, &[subject(&world.ngc7000)])
        .await
        .unwrap();
    assert_eq!(project.subjects.len(), 1, "a subject can be added back");
}

#[tokio::test]
async fn a_new_project_starts_in_the_settings_default_view_mode() {
    let world = world().await;
    let catalog = &world.catalog;
    let first = catalog.create_project(&hoo(&world)).await.unwrap();
    assert_eq!(mode_of(&world, first.id).await, "symlinks");
    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    settings.view_mode = platevault_model::ViewMode::Copies;
    catalog.save_workflow_settings(revision, &settings).await.unwrap();
    let second = catalog.create_project(&hoo_named(&world, "Second")).await.unwrap();
    assert_eq!(mode_of(&world, second.id).await, "copies");
    assert_eq!(mode_of(&world, first.id).await, "symlinks", "an existing Project keeps its mode");
}

/// A source in Symlinks while the saved default is Copies; returns the source id.
async fn symlinks_source_under_copies_default(world: &World) -> Uuid {
    let catalog = &world.catalog;
    let source = catalog.create_project(&hoo(world)).await.unwrap();
    assert_eq!(mode_of(world, source.id).await, "symlinks");
    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    settings.view_mode = platevault_model::ViewMode::Copies;
    catalog.save_workflow_settings(revision, &settings).await.unwrap();
    source.id
}

fn duplicate_request(project_id: Uuid, settings: bool) -> platevault_model::DuplicateRequest {
    platevault_model::DuplicateRequest {
        project_id,
        name: "copy".into(),
        sessions: vec![],
        goals: false,
        notes: false,
        settings,
    }
}

#[tokio::test]
async fn a_duplicate_without_view_settings_starts_in_the_settings_default_mode() {
    let world = world().await;
    let source = symlinks_source_under_copies_default(&world).await;
    let copy = world.catalog.duplicate_project(&duplicate_request(source, false)).await.unwrap();
    assert_eq!(mode_of(&world, copy.id).await, "copies");
}

#[tokio::test]
async fn a_duplicate_with_view_settings_keeps_the_source_mode() {
    let world = world().await;
    let source = symlinks_source_under_copies_default(&world).await;
    let copy = world.catalog.duplicate_project(&duplicate_request(source, true)).await.unwrap();
    assert_eq!(mode_of(&world, copy.id).await, "symlinks");
}

async fn mode_of(world: &World, id: Uuid) -> String {
    let mut conn = raw(&world.fx.db).await;
    sqlx::query_scalar("SELECT view_mode FROM projects WHERE id = ?1")
        .bind(id.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap()
}

/// PRJ-FR-23: a subject's deadline is set, cleared, kept by a reopen and by a
/// duplicate, and a season ending before it starts is refused.
#[tokio::test]
async fn a_subject_deadline_is_stored_and_copied() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = catalog.create_project(&hoo(&world)).await.unwrap();
    let ngc = world.ngc7000.candidate.id;
    let finish = SubjectDeadline::FinishBy { night: date!(2026 - 11 - 30) };
    let project = catalog.set_subject_deadline(project.id, 1, ngc, Some(finish)).await.unwrap();
    assert_eq!((project.revision, project.subjects[0].deadline), (2, Some(finish)));

    let backwards =
        SubjectDeadline::Season { from: date!(2026 - 10 - 20), to: date!(2026 - 10 - 11) };
    let refused = catalog.set_subject_deadline(project.id, 2, ngc, Some(backwards)).await;
    assert_eq!(kind(&refused.unwrap_err()), "invalid_input");
    let other = catalog.set_subject_deadline(project.id, 2, world.m81.candidate.id, None).await;
    assert_eq!(kind(&other.unwrap_err()), "not_found", "M 81 is no subject");

    let request = DuplicateRequest {
        project_id: project.id,
        name: "NGC 7000 HOO · 2".into(),
        sessions: Vec::new(),
        goals: true,
        notes: false,
        settings: false,
    };
    let copy = catalog.duplicate_project(&request).await.unwrap();
    assert_eq!(copy.subjects[0].deadline, Some(finish), "the duplicate keeps it");

    let path = world.fx.db.clone();
    world.catalog.close().await.unwrap();
    let reopened = Catalog::open(&path).await.unwrap();
    assert_eq!(reopened.project(project.id).await.unwrap().subjects[0].deadline, Some(finish));
    let cleared = reopened.set_subject_deadline(project.id, 2, ngc, None).await.unwrap();
    assert_eq!(cleared.subjects[0].deadline, None);
}

/// PRJ-FR-23, spec templates: a template's deadline rule is saved, and
/// applying it sets the subject's deadline: a "Finish by" night as given, a
/// season rule as the season window passed in, `None` (visible all year)
/// clearing it. A template without a rule leaves the subject's deadline.
#[tokio::test]
async fn applying_a_template_copies_its_deadline_rule() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = catalog.create_project(&hoo(&world)).await.unwrap();
    let ngc = world.ngc7000.candidate.id;
    let goals = vec![GoalSpec::Integration {
        channel: Some("Ha".into()),
        goal_seconds: 3_600,
        quality_bars: Vec::new(),
    }];
    let night = date!(2026 - 12 - 01);
    let by_input = GoalTemplateInput {
        balance_band_percent: None,
        id: None,
        name: "By December".into(),
        goals: goals.clone(),
        deadline: Some(DeadlineRule::FinishBy { night }),
    };
    let by = catalog.save_goal_template(&by_input, None).await.unwrap();
    assert_eq!(by.deadline, Some(DeadlineRule::FinishBy { night }));
    let season = GoalTemplateInput {
        balance_band_percent: None,
        id: None,
        name: "In season".into(),
        goals,
        deadline: Some(DeadlineRule::Season),
    };
    let season = catalog.save_goal_template(&season, None).await.unwrap();
    assert!(catalog.goal_templates().await.unwrap().contains(&season), "it reads back");

    let project = catalog
        .apply_goal_template(project.id, 1, by.id, by.revision, ngc, None, None)
        .await
        .unwrap();
    assert_eq!(project.subjects[0].deadline, Some(SubjectDeadline::FinishBy { night }));
    let hoo_template = builtin(catalog, "HOO").await;
    let project =
        catalog.apply_goal_template(project.id, 2, hoo_template, 1, ngc, None, None).await.unwrap();
    assert_eq!(
        project.subjects[0].deadline,
        Some(SubjectDeadline::FinishBy { night }),
        "a built-in has no rule and leaves it"
    );
    let window = SubjectDeadline::Season { from: date!(2026 - 07 - 01), to: date!(2026 - 10 - 15) };
    let project = catalog
        .apply_goal_template(project.id, 3, season.id, season.revision, ngc, None, Some(window))
        .await
        .unwrap();
    assert_eq!(project.subjects[0].deadline, Some(window));
    let project = catalog
        .apply_goal_template(project.id, 4, season.id, season.revision, ngc, None, None)
        .await
        .unwrap();
    assert_eq!(project.subjects[0].deadline, None, "visible all year: no season window");

    // A rule changed after the caller read it is a conflict on the template
    // and writes nothing, so a valid date is never cleared.
    let project = catalog.apply_goal_template(project.id, 5, by.id, by.revision, ngc, None, None);
    let project = project.await.unwrap();
    let to_season =
        GoalTemplateInput { id: Some(by.id), deadline: Some(DeadlineRule::Season), ..by_input };
    let changed = catalog.save_goal_template(&to_season, Some(by.revision)).await.unwrap();
    let stale = catalog
        .apply_goal_template(project.id, project.revision, by.id, by.revision, ngc, None, None)
        .await
        .unwrap_err();
    conflict_at(&stale, by.id, changed.revision);
    assert_eq!(catalog.project(project.id).await.unwrap(), project, "nothing written");
    assert_eq!(project.subjects[0].deadline, Some(SubjectDeadline::FinishBy { night }));

    // Progress reads the deadlines from the snapshot it reads the revision
    // from.
    let method = MeasurementMethod::new("platevault.stars", 1);
    let basis = catalog.project_progress_basis(project.id, &method).await.unwrap();
    assert_eq!(basis.revision, project.revision);
    assert_eq!(basis.subjects, project.subjects);
}

async fn builtin(catalog: &Catalog, name: &str) -> Uuid {
    catalog.goal_templates().await.unwrap().into_iter().find(|t| t.name == name).unwrap().id
}

/// PRJ-FR-02, PRJ-AC-50: a Project made from the HOO template remembers it. A
/// subject removed while it has no goals comes back with the template's goals,
/// and a Project made with no template gives it none; the template's later
/// edit changes neither.
#[tokio::test]
async fn a_subject_removed_with_no_goals_comes_back_with_the_templates_goals() {
    let world = world().await;
    let catalog = &world.catalog;
    let template = builtin(catalog, "HOO").await;
    let ngc = &world.ngc7000;

    let project = catalog.create_project_from_template(&hoo(&world), Some(template)).await.unwrap();
    assert_eq!(project.goal_template_id, Some(template));
    assert!(project.goals.is_empty(), "creating applies none: the input's goals are the goals");

    let project = catalog.set_project_subjects(project.id, project.revision, &[]).await.unwrap();
    let project =
        catalog.set_project_subjects(project.id, project.revision, &[subject(ngc)]).await.unwrap();
    assert_eq!(
        integration_goals(&project),
        vec![(Some("Ha".into()), 36_000), (Some("OIII".into()), 36_000)]
    );
    assert_eq!(project.goal_template_id, Some(template));

    // Its own goals, edited, hide and return as they were, not the template's.
    let edited = vec![integration(ngc, None, "Ha", 7_200)];
    let project = catalog.set_project_goals(project.id, project.revision, &edited).await.unwrap();
    let project = catalog.set_project_subjects(project.id, project.revision, &[]).await.unwrap();
    let project =
        catalog.set_project_subjects(project.id, project.revision, &[subject(ngc)]).await.unwrap();
    assert_eq!(integration_goals(&project), vec![(Some("Ha".into()), 7_200)]);

    // No template, no goals.
    let bare = catalog.create_project(&hoo_named(&world, "Bare")).await.unwrap();
    assert_eq!(bare.goal_template_id, None);
    let bare = catalog.set_project_subjects(bare.id, bare.revision, &[]).await.unwrap();
    let bare = catalog.set_project_subjects(bare.id, bare.revision, &[subject(ngc)]).await.unwrap();
    assert_eq!(bare.goals, vec![]);

    // A duplicate keeps the template.
    let copy = catalog.duplicate_project(&duplicate_request(project.id, false)).await.unwrap();
    assert_eq!(copy.goal_template_id, Some(template));
    world.catalog.close().await.unwrap();
}

/// PRJ-AC-50, review r1: a duplicate gets goals only when "Goals" is ticked; the
/// template's goals never leak in while its subjects are copied.
#[tokio::test]
async fn a_duplicate_gets_goals_only_when_goals_is_ticked() {
    let world = world().await;
    let catalog = &world.catalog;
    let template = builtin(catalog, "HOO").await;
    let project = catalog.create_project_from_template(&hoo(&world), Some(template)).await.unwrap();
    assert_eq!(project.goals, vec![]);

    let without = catalog.duplicate_project(&duplicate_request(project.id, false)).await.unwrap();
    assert_eq!(without.goals, vec![], "goals off: none, not the template's");
    assert_eq!(without.goal_template_id, Some(template));

    // Source goals are edited to Ha 2h; goals on copies exactly those.
    let edited = vec![integration(&world.ngc7000, None, "Ha", 7_200)];
    let project = catalog.set_project_goals(project.id, project.revision, &edited).await.unwrap();
    let mut request = duplicate_request(project.id, false);
    request.name = "copy with goals".into();
    request.goals = true;
    let with = catalog.duplicate_project(&request).await.unwrap();
    assert_eq!(integration_goals(&with), vec![(Some("Ha".into()), 7_200)]);

    // The copy still remembers the template.
    let with = catalog.set_project_subjects(with.id, with.revision, &[]).await.unwrap();
    let with = catalog
        .set_project_subjects(with.id, with.revision, &[subject(&world.ngc7000)])
        .await
        .unwrap();
    // Its own goals come back from hiding, not the template's.
    assert_eq!(integration_goals(&with), vec![(Some("Ha".into()), 7_200)]);
    world.catalog.close().await.unwrap();
}

/// PRJ-AC-50: a panel goal hidden with its subject is dropped for good once its
/// group is removed: a group made again under the same name brings nothing back.
#[tokio::test]
async fn a_hidden_panel_goal_whose_group_is_removed_never_returns() {
    let world = world().await;
    let catalog = &world.catalog;
    let ngc = &world.ngc7000;
    let project = catalog.create_project(&hoo(&world)).await.unwrap();
    let group = |name: &str| NewGroup {
        id: Uuid::new_v4(),
        rig_id: world.redcat.id,
        name: GroupName::new(name).unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
        framing: None,
    };
    let first = group("Panel 1");
    let desired = catalog.create_project_group(project.id, 1, &first, &[]).await.unwrap();
    let name = GroupName::new("Panel 1").unwrap();
    let desired = catalog
        .set_project_group_panel(project.id, desired.revision, first.id, true, Some(&name))
        .await
        .unwrap();
    let goals = vec![integration(ngc, Some(first.id), "Ha", 3_600)];
    let project = catalog.set_project_goals(project.id, desired.revision, &goals).await.unwrap();
    let project = catalog.set_project_subjects(project.id, project.revision, &[]).await.unwrap();
    let desired =
        catalog.remove_project_group(project.id, project.revision, first.id).await.unwrap();
    let again = group("Panel 1");
    let desired =
        catalog.create_project_group(project.id, desired.revision, &again, &[]).await.unwrap();
    let desired = catalog
        .set_project_group_panel(project.id, desired.revision, again.id, true, Some(&name))
        .await
        .unwrap();
    let project =
        catalog.set_project_subjects(project.id, desired.revision, &[subject(ngc)]).await.unwrap();
    assert!(project.goals.is_empty(), "{:#?}", project.goals);
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-24, PRJ-FR-12: a fresh catalog has the balance band columns and
/// reads the default 10; a template carries its band, creating a Project from
/// it and applying it copy it, a set persists across a restart, and a band
/// over 100 is refused.
#[tokio::test]
async fn the_panel_balance_band_persists_and_templates_carry_it() {
    let mut world = world().await;
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&world.fx.db))
            .await
            .unwrap();
    for sql in [
        "SELECT count(*) FROM pragma_table_info('projects') WHERE name = 'balance_band_percent'",
        "SELECT count(*) FROM pragma_table_info('goal_templates') \
         WHERE name = 'balance_band_percent'",
    ] {
        let count: i64 = sqlx::query_scalar(sql).fetch_one(&mut conn).await.unwrap();
        assert_eq!(count, 1, "{sql}: the column exists on a fresh database");
    }
    drop(conn);

    let catalog = &world.catalog;
    let project = catalog.create_project(&hoo(&world)).await.unwrap();
    assert_eq!(project.balance_band_percent, 10, "the default band");
    let templates = catalog.goal_templates().await.unwrap();
    assert!(templates.iter().all(|template| template.balance_band_percent == 10));

    let goals = vec![GoalSpec::Integration {
        channel: Some("Ha".into()),
        goal_seconds: 3_600,
        quality_bars: Vec::new(),
    }];
    let input = GoalTemplateInput {
        balance_band_percent: Some(25),
        id: None,
        name: "Wide".into(),
        goals,
        deadline: None,
    };
    let wide = catalog.save_goal_template(&input, None).await.unwrap();
    assert_eq!(wide.balance_band_percent, 25);
    let over = GoalTemplateInput { balance_band_percent: Some(101), ..input };
    assert_eq!(kind(&catalog.save_goal_template(&over, None).await.unwrap_err()), "invalid_input");

    let ngc = world.ngc7000.candidate.id;
    let applied = catalog
        .apply_goal_template(project.id, project.revision, wide.id, wide.revision, ngc, None, None)
        .await
        .unwrap();
    assert_eq!(applied.balance_band_percent, 25, "apply copies the template's band");
    let created = catalog
        .create_project_from_template(&hoo_named(&world, "From wide"), Some(wide.id))
        .await
        .unwrap();
    assert_eq!(created.balance_band_percent, 25, "create from a template copies it");

    let set = catalog.set_project_balance_band(project.id, applied.revision, 5).await.unwrap();
    assert_eq!((set.balance_band_percent, set.revision), (5, applied.revision + 1));
    let with_goals =
        platevault_model::DuplicateRequest { goals: true, ..duplicate_request(project.id, false) };
    assert_eq!(catalog.duplicate_project(&with_goals).await.unwrap().balance_band_percent, 5);
    let no_goals = platevault_model::DuplicateRequest {
        name: "copy without goals".into(),
        ..duplicate_request(project.id, false)
    };
    let without = catalog.duplicate_project(&no_goals).await.unwrap();
    assert_eq!(without.balance_band_percent, 10, "no Goals, the default band");
    let refused = catalog.set_project_balance_band(project.id, set.revision, 101).await;
    assert_eq!(kind(&refused.unwrap_err()), "invalid_input");

    world.catalog.close().await.unwrap();
    world.catalog = Catalog::open(&world.fx.db).await.unwrap();
    assert_eq!(world.catalog.project(project.id).await.unwrap().balance_band_percent, 5);
    assert_eq!(world.catalog.project_balance_band(project.id).await.unwrap(), 5);
}
