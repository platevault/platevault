// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Notes as given; blank notes are no notes.
pub(super) fn notes(text: Option<&str>) -> Option<&str> {
    text.filter(|notes| !notes.trim().is_empty())
}

/// Refuse a Project name another Project already holds, ignoring case and
/// surrounding space; `except` is the Project being renamed. Checked in the
/// writing transaction rather than by a unique index so a catalog that
/// already holds duplicates still opens (shortcut: a scan of all names, fine
/// for a personal catalog).
///
/// # Errors
/// `InvalidInput` naming the `name` field.
pub async fn ensure_project_name_free(
    conn: &mut SqliteConnection,
    name: &str,
    except: Option<Uuid>,
) -> Result<()> {
    let wanted = name.trim().to_lowercase();
    let taken: Vec<String> = sqlx::query_scalar("SELECT name FROM projects WHERE id != ?1")
        .bind(except.map_or_else(String::new, |id| id.to_string()))
        .fetch_all(&mut *conn)
        .await?;
    if taken.iter().any(|held| held.trim().to_lowercase() == wanted) {
        return Err(LibraryError::invalid_field(
            "name",
            format!("a Project named '{}' already exists", name.trim()),
        ));
    }
    Ok(())
}

pub(super) fn count(row: &SqliteRow, column: &str) -> Result<u64> {
    let value: i64 = row.try_get(column)?;
    u64::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt {column} count {value}")))
}

pub(super) fn not_a_subject(project: Uuid, target: Uuid) -> LibraryError {
    LibraryError::NotFound(format!("Target {target} is not a subject of project {project}"))
}

/// The Activity row of `project`'s creation (FR-130), in the creating
/// transaction.
///
/// # Errors
/// `PersistenceFailure` when the row cannot be written.
pub async fn insert_project_created(
    conn: &mut SqliteConnection,
    project: &Project,
) -> Result<ActivityOperation> {
    let subject = ActivitySubject {
        kind: "project".into(),
        id: Some(project.id),
        label: project.name.clone(),
    };
    insert_created(conn, "project_create", subject).await
}

/// A new open Project at revision 1 with `input`'s subjects, rigs and goals,
/// in the caller's transaction: its id.
///
/// # Errors
/// As [`Catalog::create_project`].
pub async fn insert_project(conn: &mut SqliteConnection, input: &ProjectInput) -> Result<Uuid> {
    insert_project_from_template(conn, input, None).await
}

/// [`insert_project`] recording `template_id`'s goals on the Project, after its
/// subjects and goals are written so that creating applies none of them.
///
/// # Errors
/// As [`insert_project`]; `NotFound` for an unknown template.
pub async fn insert_project_from_template(
    conn: &mut SqliteConnection,
    input: &ProjectInput,
    template_id: Option<Uuid>,
) -> Result<Uuid> {
    input.validate()?;
    ensure_project_name_free(conn, &input.name, None).await?;
    let id = Uuid::new_v4();
    let at = now()?;
    // A new Project starts in the Settings default View mode.
    let (settings, _) = crate::workflow_settings::read_workflow_settings(conn).await?;
    sqlx::query(
        "INSERT INTO projects (id, name, notes, revision, created_at, updated_at, view_mode) \
         VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5)",
    )
    .bind(id.to_string())
    .bind(input.name.trim())
    .bind(notes(input.notes.as_deref()))
    .bind(&at)
    .bind(to_text(&settings.view_mode)?)
    .execute(&mut *conn)
    .await?;
    write_subjects(conn, id, &input.subjects).await?;
    write_rigs(conn, id, &input.rig_ids).await?;
    write_goals(conn, id, &input.goals).await?;
    if let Some(template_id) = template_id {
        let template = load_template(conn, template_id).await?;
        sqlx::query(
            "UPDATE projects SET goal_template_id = ?2, goal_template_goals = ?3, \
             balance_band_percent = ?4 WHERE id = ?1",
        )
        .bind(id.to_string())
        .bind(template_id.to_string())
        .bind(to_json(&template.goals)?)
        .bind(i64::from(template.balance_band_percent))
        .execute(&mut *conn)
        .await?;
    }
    Ok(id)
}

pub async fn require_project(conn: &mut SqliteConnection, id: Uuid) -> Result<Revision> {
    let current: Option<i64> = sqlx::query_scalar("SELECT revision FROM projects WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    current
        .map(revision)
        .transpose()?
        .ok_or_else(|| LibraryError::NotFound(format!("project {id}")))
}

/// The revision a write of Project `id` commits, after checking `expected`.
pub async fn next_project_revision(
    conn: &mut SqliteConnection,
    id: Uuid,
    expected: Revision,
) -> Result<Revision> {
    let current = require_project(conn, id).await?;
    require_revision(id, current, expected)?;
    Ok(current + 1)
}

pub async fn commit_revision(conn: &mut SqliteConnection, id: Uuid, next: Revision) -> Result<()> {
    sqlx::query("UPDATE projects SET revision = ?2, updated_at = ?3 WHERE id = ?1")
        .bind(id.to_string())
        .bind(db_revision(next)?)
        .bind(now()?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The Project's subjects by Target: each one's id.
pub(super) async fn subject_ids(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<HashMap<Uuid, Uuid>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT target_id, id FROM project_subjects WHERE project_id = ?1")
            .bind(project.to_string())
            .fetch_all(&mut *conn)
            .await?;
    rows.iter().map(|(target, id)| Ok((parse_uuid(target)?, parse_uuid(id)?))).collect()
}

/// Keep each listed Target's subject and remove the rest, keeping their goals
/// hidden; a Target listed again gets its hidden goals back (D-W128). A held
/// session whose subject goes stays, on the Target it joined on (PRJ-FR-02).
pub(super) async fn write_subjects(
    conn: &mut SqliteConnection,
    project: Uuid,
    subjects: &[SubjectInput],
) -> Result<()> {
    for subject in subjects {
        load_target(conn, subject.target_id).await?;
    }
    let stored = subject_ids(conn, project).await?;
    let listed: BTreeSet<Uuid> = subjects.iter().map(|subject| subject.target_id).collect();
    for (target, removed) in stored.iter().filter(|(target, _)| !listed.contains(target)) {
        hide_goals(conn, *removed, *target).await?;
        sqlx::query("DELETE FROM project_subjects WHERE id = ?1")
            .bind(removed.to_string())
            .execute(&mut *conn)
            .await?;
    }
    for (position, subject) in (0_i64..).zip(subjects) {
        let id = stored.get(&subject.target_id).copied().unwrap_or_else(Uuid::new_v4);
        sqlx::query(
            "INSERT INTO project_subjects (id, project_id, target_id, name, position) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO UPDATE SET \
             name = excluded.name, position = excluded.position",
        )
        .bind(id.to_string())
        .bind(project.to_string())
        .bind(subject.target_id.to_string())
        .bind(subject.label())
        .bind(position)
        .execute(&mut *conn)
        .await?;
        if !stored.contains_key(&subject.target_id) {
            restore_hidden_goals(conn, project, subject.target_id).await?;
        }
    }
    Ok(())
}

/// Give `target`'s subject, just added to `project`, the goals
/// of the template the Project was created from, when it has no goals after
/// its hidden ones came back (PRJ-AC-50), from either way a subject is added. A Project made with no template, or
/// a subject that has goals, gets none.
pub(super) async fn give_template_goals(
    conn: &mut SqliteConnection,
    project: Uuid,
    target: Uuid,
) -> Result<()> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT goal_template_goals FROM projects WHERE id = ?1")
            .bind(project.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let Some(stored) = stored else { return Ok(()) };
    let has_goals: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM project_goals g JOIN project_subjects s ON s.id = g.subject_id \
         WHERE s.project_id = ?1 AND s.target_id = ?2)",
    )
    .bind(project.to_string())
    .bind(target.to_string())
    .fetch_one(&mut *conn)
    .await?;
    if has_goals {
        return Ok(());
    }
    let template_goals: Vec<GoalSpec> = from_json(&stored)?;
    let mut goals = goal_inputs(conn, project).await?;
    goals.extend(template_goals.iter().map(|goal| GoalInput {
        target_id: target,
        group_id: None,
        goal: goal.normalized(),
    }));
    validate_goals(&goals)?;
    write_goals(conn, project, &goals).await
}

/// Move the goals of `subject`, the subject of `target`, into the Project's
/// hidden goals with their ids (D-W128): no read counts or shows them.
pub(super) async fn hide_goals(
    conn: &mut SqliteConnection,
    subject: Uuid,
    target: Uuid,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO project_hidden_goals (id, project_id, target_id, group_id, kind, channel, \
         goal_seconds, goal_frames, quality_bars, position) \
         SELECT id, project_id, ?2, group_id, kind, channel, goal_seconds, goal_frames, \
         quality_bars, position FROM project_goals WHERE subject_id = ?1",
    )
    .bind(subject.to_string())
    .bind(target.to_string())
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM project_goals WHERE subject_id = ?1")
        .bind(subject.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Give `target`'s subject, just added to `project`, the goals it had when it
/// was removed, with their ids, after the Project's goals and in their order
/// (D-W128). A panel goal whose group is gone or no longer a panel is
/// dropped: no group is left for it.
pub async fn restore_hidden_goals(
    conn: &mut SqliteConnection,
    project: Uuid,
    target: Uuid,
) -> Result<()> {
    let next: i64 = sqlx::query_scalar(
        "SELECT coalesce(max(position) + 1, 0) FROM project_goals WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO project_goals (id, project_id, subject_id, group_id, kind, channel, \
         goal_seconds, goal_frames, quality_bars, position) \
         SELECT h.id, h.project_id, s.id, h.group_id, h.kind, h.channel, h.goal_seconds, \
         h.goal_frames, h.quality_bars, ?3 + h.position FROM project_hidden_goals h \
         JOIN project_subjects s ON s.project_id = h.project_id AND s.target_id = h.target_id \
         WHERE h.project_id = ?1 AND h.target_id = ?2 AND (h.group_id IS NULL OR EXISTS \
         (SELECT 1 FROM project_groups g WHERE g.project_id = h.project_id \
         AND g.id = h.group_id AND g.panel = 1)) ORDER BY h.position",
    )
    .bind(project.to_string())
    .bind(target.to_string())
    .bind(next)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM project_hidden_goals WHERE project_id = ?1 AND target_id = ?2")
        .bind(project.to_string())
        .bind(target.to_string())
        .execute(&mut *conn)
        .await?;
    give_template_goals(conn, project, target).await
}

/// Replace the rig list in order. A group on a removed rig stays with its
/// sessions until the user removes them (PRJ-FR-02).
pub(super) async fn write_rigs(
    conn: &mut SqliteConnection,
    project: Uuid,
    rig_ids: &[Uuid],
) -> Result<()> {
    for rig in rig_ids {
        load_equipment(conn, *rig).await?;
    }
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT equipment_id FROM project_rigs WHERE project_id = ?1")
            .bind(project.to_string())
            .fetch_all(&mut *conn)
            .await?;
    let listed: BTreeSet<String> = rig_ids.iter().map(Uuid::to_string).collect();
    for rig in stored.iter().filter(|rig| !listed.contains(*rig)) {
        sqlx::query("DELETE FROM project_rigs WHERE project_id = ?1 AND equipment_id = ?2")
            .bind(project.to_string())
            .bind(rig)
            .execute(&mut *conn)
            .await?;
    }
    for (position, rig) in (0_i64..).zip(rig_ids) {
        sqlx::query(
            "INSERT INTO project_rigs (project_id, equipment_id, position) VALUES (?1, ?2, ?3) \
             ON CONFLICT (project_id, equipment_id) DO UPDATE SET position = excluded.position",
        )
        .bind(project.to_string())
        .bind(rig.to_string())
        .bind(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// A goal's stored scope (subject, panel group) and identity.
pub(super) type GoalKey = (Uuid, Option<Uuid>, GoalIdentity);

/// Replace the goal list, resolving each goal's Target to its subject and its
/// group to a mosaic panel group of the Project, and keeping the id of each
/// goal whose key stays.
pub(super) async fn write_goals(
    conn: &mut SqliteConnection,
    project: Uuid,
    goals: &[GoalInput],
) -> Result<()> {
    let subjects = subject_ids(conn, project).await?;
    let mut stored: HashMap<GoalKey, Uuid> = HashMap::new();
    for row in goal_rows(conn, project).await? {
        let goal = &row.goal;
        stored.insert((goal.subject_id, goal.group_id, goal.goal.identity()), goal.id);
    }
    let mut resolved = Vec::with_capacity(goals.len());
    for item in goals {
        let subject_id =
            *subjects.get(&item.target_id).ok_or_else(|| not_a_subject(project, item.target_id))?;
        if let Some(group) = item.group_id {
            require_panel_group(conn, project, group).await?;
        }
        let goal = item.goal.normalized();
        let key = (subject_id, item.group_id, goal.identity());
        let id = stored.get(&key).copied().unwrap_or_else(Uuid::new_v4);
        resolved.push(ProjectGoal { id, subject_id, group_id: item.group_id, goal });
    }
    sqlx::query("DELETE FROM project_goals WHERE project_id = ?1")
        .bind(project.to_string())
        .execute(&mut *conn)
        .await?;
    for (position, goal) in (0_i64..).zip(&resolved) {
        let (seconds, frames) = match &goal.goal {
            GoalSpec::Integration { goal_seconds, .. } => (Some(db_count(*goal_seconds)?), None),
            GoalSpec::FrameCount { goal_frames, .. } => (None, Some(db_count(*goal_frames)?)),
        };
        let quality_bars = to_json(goal.goal.quality_bars())?;
        sqlx::query(
            "INSERT INTO project_goals (id, project_id, subject_id, group_id, kind, channel, \
             goal_seconds, goal_frames, quality_bars, position) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(goal.id.to_string())
        .bind(project.to_string())
        .bind(goal.subject_id.to_string())
        .bind(goal.group_id.map(|id| id.to_string()))
        .bind(goal.goal.kind_name())
        .bind(goal.goal.channel())
        .bind(seconds)
        .bind(frames)
        .bind(quality_bars)
        .bind(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub(super) fn db_count(value: u64) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| LibraryError::InvalidInput(format!("goal {value} out of range")))
}

/// A goal's group must be a mosaic panel group of the Project (PRJ-FR-03,
/// PRJ-FR-29).
pub(super) async fn require_panel_group(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: Uuid,
) -> Result<()> {
    let panel: Option<i64> =
        sqlx::query_scalar("SELECT panel FROM project_groups WHERE id = ?1 AND project_id = ?2")
            .bind(group.to_string())
            .bind(project.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    match panel {
        None => Err(LibraryError::NotFound(format!("group {group} of project {project}"))),
        Some(1) => Ok(()),
        Some(_) => Err(LibraryError::InvalidInput(format!(
            "group {group} is not a mosaic panel; only a panel group has its own goals"
        ))),
    }
}

pub(super) fn require_user_template(id: Uuid) -> Result<()> {
    if builtin_goal_templates().iter().any(|template| template.id == id) {
        return Err(LibraryError::InvalidInput(format!(
            "built-in goal template {id} is read-only"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

pub(super) async fn load_template(conn: &mut SqliteConnection, id: Uuid) -> Result<GoalTemplate> {
    if let Some(builtin) = builtin_goal_templates().into_iter().find(|template| template.id == id) {
        return Ok(builtin);
    }
    let row = sqlx::query(
        "SELECT id, name, goals, revision, deadline, balance_band_percent \
         FROM goal_templates WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("goal template {id}")))?;
    template_from_row(&row)
}

pub(super) fn template_from_row(row: &SqliteRow) -> Result<GoalTemplate> {
    Ok(GoalTemplate {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        builtin: false,
        revision: revision(row.try_get("revision")?)?,
        goals: from_json(&row.try_get::<String, _>("goals")?)?,
        deadline: optional_json(row)?,
        balance_band_percent: band_from_row(row)?,
    })
}

/// The row's `balance_band_percent`.
pub(super) fn band_from_row(row: &SqliteRow) -> Result<u8> {
    u8::try_from(row.try_get::<i64, _>("balance_band_percent")?)
        .map_err(|_| LibraryError::PersistenceFailure("balance band out of range".into()))
}

/// The row's `deadline` JSON, absent when NULL.
pub(super) fn optional_json<T: serde::de::DeserializeOwned>(row: &SqliteRow) -> Result<Option<T>> {
    row.try_get::<Option<String>, _>("deadline")?.as_deref().map(from_json).transpose()
}

/// Store `subject`'s deadline; `None` clears it.
pub(super) async fn write_deadline(
    conn: &mut SqliteConnection,
    subject: Uuid,
    deadline: Option<SubjectDeadline>,
) -> Result<()> {
    sqlx::query("UPDATE project_subjects SET deadline = ?2 WHERE id = ?1")
        .bind(subject.to_string())
        .bind(deadline.as_ref().map(to_json).transpose()?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Give `project`, a duplicate of `source`, the subjects of `source` with
/// their deadlines.
pub(super) async fn copy_subjects(
    conn: &mut SqliteConnection,
    project: Uuid,
    source: &Project,
) -> Result<()> {
    write_subjects(conn, project, &subject_inputs(source)).await?;
    let copies = subject_ids(conn, project).await?;
    for subject in &source.subjects {
        if let Some(&copy) = copies.get(&subject.target_id) {
            write_deadline(conn, copy, subject.deadline).await?;
        }
    }
    Ok(())
}

/// [`Catalog::list_projects`] in the caller's transaction.
///
/// # Errors
/// As [`Catalog::list_projects`].
pub async fn list_projects_in(
    conn: &mut SqliteConnection,
    query: &ProjectQuery,
) -> Result<Vec<ProjectSummary>> {
    summaries_in(conn, query, || async {}).await
}

/// Every open Project's summary in name, then id order, page after page in
/// the caller's transaction, so a rename committed between two pages cannot
/// move a Project past the reader.
///
/// # Errors
/// As [`Catalog::list_projects`].
pub async fn open_project_summaries_in(conn: &mut SqliteConnection) -> Result<Vec<ProjectSummary>> {
    every_open_summary_in(conn, || async {}).await
}

// `between` runs after each non-empty page; production passes a no-op.
pub(super) async fn every_open_summary_in<F, Fut>(
    conn: &mut SqliteConnection,
    mut between: F,
) -> Result<Vec<ProjectSummary>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut all = Vec::new();
    loop {
        let offset = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let query = ProjectQuery { offset, ..ProjectQuery::default() };
        let page = summaries_in(conn, &query, || async {}).await?;
        if page.is_empty() {
            return Ok(all);
        }
        all.extend(page);
        between().await;
    }
}

// One page of summaries in the caller's transaction. `between` runs after the
// page is read; production passes a no-op.
pub(super) async fn summaries_in<F, Fut>(
    conn: &mut SqliteConnection,
    query: &ProjectQuery,
    between: F,
) -> Result<Vec<ProjectSummary>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rows = sqlx::query(
        "SELECT p.id, p.name, p.lifecycle, p.revision, \
         (SELECT count(*) FROM project_rigs r WHERE r.project_id = p.id) AS rigs, \
         (SELECT count(*) FROM project_goals g WHERE g.project_id = p.id) AS goals \
         FROM projects p WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM project_subjects s \
         WHERE s.project_id = p.id AND s.target_id = ?1)) AND (?4 OR p.lifecycle = 'open') \
         ORDER BY p.name, p.id LIMIT ?2 OFFSET ?3",
    )
    .bind(query.target_id.map(|id| id.to_string()))
    .bind(i64::from(if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) }))
    .bind(i64::from(query.offset))
    .bind(query.include_closed)
    .fetch_all(&mut *conn)
    .await?;
    between().await;
    let mut summaries = Vec::with_capacity(rows.len());
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        let subjects: Vec<String> = sqlx::query_scalar(
            "SELECT coalesce(s.name, t.designation) FROM project_subjects s \
             JOIN targets t ON t.id = s.target_id WHERE s.project_id = ?1 ORDER BY s.position",
        )
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        summaries.push(ProjectSummary {
            id,
            name: row.try_get("name")?,
            lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
            revision: revision(row.try_get("revision")?)?,
            subjects,
            rig_count: count(row, "rigs")?,
            goal_count: count(row, "goals")?,
        });
    }
    Ok(summaries)
}

/// Every Project id in name, then id order, unpaged: open ones only unless
/// `include_closed`, and only those with `target_id` as a subject when given.
/// For internal readers that must see every Project, not one page.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
pub async fn project_ids_in(
    conn: &mut SqliteConnection,
    target_id: Option<Uuid>,
    include_closed: bool,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT p.id FROM projects p WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM \
         project_subjects s WHERE s.project_id = p.id AND s.target_id = ?1)) \
         AND (?2 OR p.lifecycle = 'open') ORDER BY p.name, p.id",
    )
    .bind(target_id.map(|id| id.to_string()))
    .bind(include_closed)
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

pub async fn load_project(conn: &mut SqliteConnection, id: Uuid) -> Result<Project> {
    let row = sqlx::query(
        "SELECT name, notes, lifecycle, closed_at, revision, created_at, updated_at, \
         goal_template_id, balance_band_percent FROM projects WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("project {id}")))?;
    let rig_ids: Vec<String> = sqlx::query_scalar(
        "SELECT equipment_id FROM project_rigs WHERE project_id = ?1 ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    Ok(Project {
        id,
        name: row.try_get("name")?,
        notes: row.try_get("notes")?,
        lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        closed_at: row.try_get("closed_at")?,
        revision: revision(row.try_get("revision")?)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        subjects: load_subjects(conn, id).await?,
        rig_ids: rig_ids.iter().map(|rig| parse_uuid(rig)).collect::<Result<_>>()?,
        goals: goal_rows(conn, id).await?.into_iter().map(|row| row.goal).collect(),
        goal_template_id: row
            .try_get::<Option<String>, _>("goal_template_id")?
            .map(|template| parse_uuid(&template))
            .transpose()?,
        plan_criteria: crate::plan_criteria::read_project_for_display(conn, id).await?.effective,
        balance_band_percent: band_from_row(&row)?,
    })
}

pub(super) async fn load_subjects(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<Vec<ProjectSubject>> {
    let rows = sqlx::query(
        "SELECT s.id, s.target_id, t.designation, s.name, s.deadline FROM project_subjects s \
         JOIN targets t ON t.id = s.target_id WHERE s.project_id = ?1 ORDER BY s.position",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ProjectSubject {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
                designation: row.try_get("designation")?,
                name: row.try_get("name")?,
                deadline: optional_json(row)?,
            })
        })
        .collect()
}

/// A stored goal with the Target that names it in inputs.
pub(super) struct GoalRow {
    pub(super) goal: ProjectGoal,
    pub(super) target_id: Uuid,
}

pub(super) async fn goal_rows(conn: &mut SqliteConnection, project: Uuid) -> Result<Vec<GoalRow>> {
    let rows = sqlx::query(
        "SELECT g.id, g.subject_id, g.group_id, g.kind, g.channel, g.goal_seconds, \
         g.goal_frames, g.quality_bars, s.target_id FROM project_goals g \
         JOIN project_subjects s ON s.id = g.subject_id \
         WHERE g.project_id = ?1 ORDER BY g.position",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let channel: Option<String> = row.try_get("channel")?;
            let stored_count = |column: &str| -> Result<u64> {
                let value: Option<i64> = row.try_get(column)?;
                value.and_then(|value| u64::try_from(value).ok()).ok_or_else(|| {
                    LibraryError::PersistenceFailure(format!("corrupt goal {column}"))
                })
            };
            let kind: String = row.try_get("kind")?;
            let quality_bars = from_json(&row.try_get::<String, _>("quality_bars")?)?;
            let goal = match kind.as_str() {
                "integration" => GoalSpec::Integration {
                    channel,
                    goal_seconds: stored_count("goal_seconds")?,
                    quality_bars,
                },
                "frame_count" => GoalSpec::FrameCount {
                    channel,
                    goal_frames: stored_count("goal_frames")?,
                    quality_bars,
                },
                other => {
                    return Err(LibraryError::PersistenceFailure(format!(
                        "corrupt goal kind {other}"
                    )));
                }
            };
            let group_id: Option<String> = row.try_get("group_id")?;
            Ok(GoalRow {
                goal: ProjectGoal {
                    id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    subject_id: parse_uuid(&row.try_get::<String, _>("subject_id")?)?,
                    group_id: group_id.as_deref().map(parse_uuid).transpose()?,
                    goal,
                },
                target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
            })
        })
        .collect()
}

/// The stored goals as inputs, in order.
pub(super) async fn goal_inputs(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<Vec<GoalInput>> {
    Ok(goal_rows(conn, project)
        .await?
        .into_iter()
        .map(|row| GoalInput {
            target_id: row.target_id,
            group_id: row.goal.group_id,
            goal: row.goal.goal,
        })
        .collect())
}

/// The Project's candidates on `conn`'s snapshot: current sessions whose
/// current Target ([`crate::admission::current_target_association`]) is a
/// subject and with a confirmed Project rig
/// that hold a frame outside the Trash, each with only those frames.
pub async fn candidates(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<Vec<ProjectCandidate>> {
    let rows = sqlx::query(
        "SELECT s.id AS session_id, s.grouping_revision, s.decision_revision, s.date_basis, \
         ps.id AS subject_id, ps.target_id AS subject_target, ea.equipment_id AS rig_id, \
         (SELECT json_group_array(a.id) FROM live_assets a WHERE a.session_id = s.id) AS asset_ids \
         FROM project_subjects ps \
         JOIN sessions s ON s.superseded_by IS NULL \
         JOIN associations ea ON ea.session_id = s.id AND ea.kind = 'equipment' \
         AND ea.state = 'confirmed' \
         JOIN project_rigs pr ON pr.project_id = ps.project_id AND pr.equipment_id = ea.equipment_id \
         WHERE ps.project_id = ?1 AND EXISTS (SELECT 1 FROM live_assets a WHERE a.session_id = s.id) \
         ORDER BY ps.position, pr.position, s.date_basis, s.id",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let targets = admission::CurrentTargets::read(conn).await?;
    let mut resolved: std::collections::HashMap<Uuid, Option<Uuid>> =
        std::collections::HashMap::new();
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let target = if let Some(target) = resolved.get(&session) {
            *target
        } else {
            let target = admission::session_target(conn, session, &targets).await?.target();
            resolved.insert(session, target);
            target
        };
        let subject_target = parse_uuid(&row.try_get::<String, _>("subject_target")?)?;
        if target != Some(subject_target) {
            continue;
        }
        let ids: Vec<String> = from_json(&row.try_get::<String, _>("asset_ids")?)?;
        let mut asset_ids = ids.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
        asset_ids.sort_unstable();
        candidates.push(ProjectCandidate {
            session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
            grouping_revision: revision(row.try_get("grouping_revision")?)?,
            decision_revision: revision(row.try_get("decision_revision")?)?,
            date_basis: row.try_get("date_basis")?,
            subject_id: parse_uuid(&row.try_get::<String, _>("subject_id")?)?,
            target_id: subject_target,
            rig_id: parse_uuid(&row.try_get::<String, _>("rig_id")?)?,
            asset_ids,
        });
    }
    Ok(candidates)
}

// ---------------------------------------------------------------------------
// Progress (PRJ-FR-03, PRJ-FR-04, PRJ-FR-29, D-W36, D-W43, D-W66, D-W96)
// ---------------------------------------------------------------------------
