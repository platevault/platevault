// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Duplicate… (PRJ-FR-30; D-W96, D-W112): a new open Project at revision
    /// 1 with the source's subjects and rigs, the chosen `sessions` in copies
    /// of their groups with their placement, joined Target and frame
    /// overrides, and, as ticked, its goals, notes and View settings. Each
    /// session joins through the admission rule on its current calibration
    /// pins, never the source's Close snapshot. No file is copied: the
    /// duplicate has no View until its first Apply, and nothing links it to
    /// the source, which stays unchanged. Open, Closed and Archived Projects
    /// duplicate alike.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name, a session the source doesn't hold,
    /// or one the admission rule refuses now, naming its blockers;
    /// `Conflict` for a session regrouped since; `NotFound` for an unknown
    /// Project.
    pub async fn duplicate_project(&self, request: &DuplicateRequest) -> Result<Project> {
        validate_project_name(&request.name)?;
        let project = write_txn!(self, |conn| {
            ensure_project_name_free(conn, &request.name, None).await?;
            let source = load_project(conn, request.project_id).await?;
            let desired = project_inputs::read_desired(conn, request.project_id).await?;
            let chosen: BTreeSet<Uuid> = request.sessions.iter().copied().collect();
            if let Some(stray) = chosen
                .iter()
                .find(|session| desired.sessions.iter().all(|held| held.session_id != **session))
            {
                return Err(LibraryError::InvalidInput(format!(
                    "session {stray} is not in Project '{}'",
                    source.name
                )));
            }
            let id = Uuid::new_v4();
            insert_duplicate_row(conn, id, request, &source).await?;
            if request.settings {
                copy_view_settings(conn, id, &desired.settings).await?;
            }
            copy_subjects(conn, id, &source).await?;
            write_rigs(conn, id, &source.rig_ids).await?;
            let goal_groups: BTreeSet<Uuid> = if request.goals {
                source.goals.iter().filter_map(|goal| goal.group_id).collect()
            } else {
                BTreeSet::new()
            };
            let groups = copy_groups(conn, id, &desired, &chosen, &goal_groups).await?;
            copy_sessions(conn, id, &desired, &chosen, &groups).await?;
            if request.goals {
                let mut goals = goal_inputs(conn, request.project_id).await?;
                for goal in &mut goals {
                    goal.group_id = goal.group_id.and_then(|group| groups.get(&group).copied());
                }
                write_goals(conn, id, &goals).await?;
            }
            copy_goal_template(conn, id, request.project_id).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }
}

/// The duplicate's own row. Without "View settings" it starts in the Settings
/// default mode, as a new Project does; with them the source's mode is copied after.
pub(super) async fn insert_duplicate_row(
    conn: &mut SqliteConnection,
    id: Uuid,
    request: &DuplicateRequest,
    source: &Project,
) -> Result<()> {
    let at = now()?;
    let (defaults, _) = crate::workflow_settings::read_workflow_settings(conn).await?;
    sqlx::query(
        "INSERT INTO projects \
         (id, name, notes, revision, created_at, updated_at, view_mode, balance_band_percent) \
         VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5, ?6)",
    )
    .bind(id.to_string())
    .bind(request.name.trim())
    .bind(if request.notes { notes(source.notes.as_deref()) } else { None })
    .bind(&at)
    .bind(to_text(&defaults.view_mode)?)
    // The band belongs to the goals: kept with "Goals", else the default.
    .bind(i64::from(if request.goals {
        source.balance_band_percent
    } else {
        DEFAULT_BALANCE_BAND_PERCENT
    }))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The copy keeps the template its goals came from. Called after the copy's
/// subjects and goals are written, so re-adding them never hands out the
/// template goals (a duplicate without "Goals" stays goal-free).
pub(super) async fn copy_goal_template(
    conn: &mut SqliteConnection,
    id: Uuid,
    source: Uuid,
) -> Result<()> {
    sqlx::query(
        "UPDATE projects SET (goal_template_id, goal_template_goals) = \
         (SELECT goal_template_id, goal_template_goals FROM projects WHERE id = ?2) WHERE id = ?1",
    )
    .bind(id.to_string())
    .bind(source.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Copy the source's groups that hold a chosen session or carry a goal the
/// duplicate keeps, with fresh ids; returns the source id → copy id map.
pub(super) async fn copy_groups(
    conn: &mut SqliteConnection,
    id: Uuid,
    desired: &ProjectDesired,
    chosen: &BTreeSet<Uuid>,
    goal_groups: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, Uuid>> {
    let mut groups = HashMap::new();
    for group in &desired.groups {
        let holds = desired
            .sessions
            .iter()
            .any(|held| held.group_id == group.id && chosen.contains(&held.session_id));
        if !holds && !goal_groups.contains(&group.id) {
            continue;
        }
        let copy = NewGroup {
            id: Uuid::new_v4(),
            rig_id: group.rig_id,
            name: group.name.clone(),
            origin: group.origin,
            optics: group.optics.clone(),
            framing: group.framing,
        };
        project_inputs::insert_group(conn, id, &copy).await?;
        if group.panel {
            sqlx::query("UPDATE project_groups SET panel = 1 WHERE id = ?1")
                .bind(copy.id.to_string())
                .execute(&mut *conn)
                .await?;
        }
        groups.insert(group.id, copy.id);
    }
    Ok(groups)
}

/// Add each chosen session to its group's copy through the admission rule
/// (its current pins), on the Target it joined the source on, with its live
/// captures; the user's own frame choices carry over, every other capture
/// follows the Library as it stands now.
pub(super) async fn copy_sessions(
    conn: &mut SqliteConnection,
    id: Uuid,
    desired: &ProjectDesired,
    chosen: &BTreeSet<Uuid>,
    groups: &HashMap<Uuid, Uuid>,
) -> Result<()> {
    let overrides: HashMap<Uuid, CaptureInclusion> = desired
        .captures
        .iter()
        .filter(|capture| {
            matches!(
                capture.inclusion,
                CaptureInclusion::Included { basis: InclusionBasis::Explicit }
                    | CaptureInclusion::Excluded { basis: ExclusionBasis::User }
            )
        })
        .flat_map(|capture| capture.copies.iter().map(|copy| (copy.asset_id, capture.inclusion)))
        .collect();
    for held in desired.sessions.iter().filter(|held| chosen.contains(&held.session_id)) {
        let group = groups[&held.group_id];
        let basis = admission::require_admission(conn, id, group, held.session_id, None).await?;
        project_inputs::insert_member(
            conn,
            id,
            held.session_id,
            group,
            held.placement,
            held.target_id,
            &basis,
        )
        .await?;
        for capture in project_inputs::session_captures(conn, held.session_id).await? {
            let inclusion = capture
                .copies
                .iter()
                .find_map(|copy| overrides.get(&copy.asset_id).copied())
                .unwrap_or(capture.inclusion);
            project_inputs::insert_capture(
                conn,
                id,
                capture.session_id,
                capture.capture_key,
                &capture.copies,
                inclusion,
                capture.quality_when_added,
            )
            .await?;
        }
    }
    Ok(())
}

/// The source Project's subjects as they are written for a duplicate.
pub(super) fn subject_inputs(source: &Project) -> Vec<SubjectInput> {
    source
        .subjects
        .iter()
        .map(|subject| SubjectInput { target_id: subject.target_id, name: subject.name.clone() })
        .collect()
}

/// Copy the source's View settings onto the duplicate: mode, keywords,
/// profile and processing location.
pub(super) async fn copy_view_settings(
    conn: &mut SqliteConnection,
    id: Uuid,
    settings: &ProjectViewSettings,
) -> Result<()> {
    sqlx::query(
        "UPDATE projects SET view_mode = ?2, group_keyword = ?3, panel_keyword = ?4, \
         profile_id = ?5, processing_parent = ?6 WHERE id = ?1",
    )
    .bind(id.to_string())
    .bind(to_text(&settings.mode)?)
    .bind(settings.keywords.as_ref().map(|keywords| keywords.group().as_str().to_owned()))
    .bind(settings.keywords.as_ref().map(|keywords| keywords.panel().as_str().to_owned()))
    .bind(settings.profile_id.map(|id| id.to_string()))
    .bind(settings.parent.as_ref().map(to_json).transpose()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// An installed View's entry index: `seq` to (asset id, master id).
pub(super) type EntryIndex = HashMap<u32, (Option<Uuid>, Option<Uuid>)>;
/// A Project's name, installed generation and entry index.
pub(super) type IndexedView = (String, Revision, EntryIndex);

pub(super) fn optional_uuid(row: &sqlx::sqlite::SqliteRow, column: &str) -> Result<Option<Uuid>> {
    row.try_get::<Option<String>, _>(column)?.map(|text| parse_uuid(&text)).transpose()
}

/// The installed Views' entry indexes by Project.
pub(super) fn indexed_views(rows: &[SqliteRow]) -> Result<BTreeMap<Uuid, IndexedView>> {
    let mut views: BTreeMap<Uuid, IndexedView> = BTreeMap::new();
    for row in rows {
        let id = parse_uuid(&row.try_get::<String, _>("project_id")?)?;
        // A Master row is indexed by its master id and has no asset id.
        let asset = optional_uuid(row, "asset_id")?;
        let master = optional_uuid(row, "master_id")?;
        let seq = u32::try_from(row.try_get::<i64, _>("seq")?)
            .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
        let (_, _, placed) = match views.entry(id) {
            std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => slot.insert((
                row.try_get("name")?,
                revision(row.try_get("generation")?)?,
                HashMap::new(),
            )),
        };
        placed.insert(seq, (asset, master));
    }
    Ok(views)
}

// The installed Views placing `assets` in one read transaction, so a writer
// that retires a View and removes its entries between the index and the
// manifest reads cannot make a whole View read as damaged. `between` runs after
// the index is read; production passes a no-op.
pub(super) async fn read_view_references<F, Fut>(
    conn: &mut SqliteConnection,
    assets: &BTreeSet<Uuid>,
    between: F,
) -> Result<Vec<AssetReference>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let ids = json_ids(assets)?;
    let mut snapshot = conn.begin().await?;
    let conn = &mut *snapshot;
    // Entries whose View header is gone: never read as "no View".
    let orphan: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT e.project_id, p.name FROM view_manifest_entries e \
         LEFT JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
         LEFT JOIN projects p ON p.id = e.project_id \
         WHERE m.project_id IS NULL AND e.asset_id IN (SELECT value FROM json_each(?1)) LIMIT 1",
    )
    .bind(&ids)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((project, name)) = orphan {
        return Err(LibraryError::PersistenceFailure(format!(
            "the View of {} is unreadable: its entries have no View record",
            name.unwrap_or(project)
        )));
    }
    // Every installed entry is read, not only those the index says place
    // a retiring asset: a damaged index must not hide an entry whose own
    // stored source is in the location.
    let rows = sqlx::query(
        "SELECT p.id AS project_id, p.name, m.generation, e.seq, e.asset_id, e.master_id \
         FROM view_manifest_entries e JOIN view_manifests m \
         ON m.project_id = e.project_id AND m.generation = e.generation \
         JOIN projects p ON p.id = e.project_id WHERE m.state = 'installed' \
         ORDER BY p.id, e.seq",
    )
    .fetch_all(&mut *conn)
    .await?;
    let views = indexed_views(&rows)?;
    between().await;
    // Each View's entries are read through the manifest reader, so an entry
    // that does not decode fails the review instead of passing as read.
    let mut references = Vec::new();
    for (id, (name, generation, mut placed)) in views {
        let damaged = |detail: String| {
            LibraryError::PersistenceFailure(format!("the View of {name} is unreadable: {detail}"))
        };
        let manifest = super::super::project_view::read_manifest(&mut *conn, id, generation)
            .await
            .map_err(|error| damaged(error.to_string()))?;
        let mut reference = AssetReference {
            kind: ReferenceKind::View,
            id,
            name: name.clone(),
            revision: generation,
            asset_ids: Vec::new(),
            entries: Vec::new(),
        };
        for entry in &manifest.entries {
            let (indexed, indexed_master) = placed.remove(&entry.seq).unwrap_or_default();
            let source = match entry.source {
                EntrySource::Light { asset_id, .. }
                | EntrySource::CalibrationFrame { asset_id, .. } => Some(asset_id),
                EntrySource::Master { .. } => None,
            };
            let source_master = match entry.source {
                EntrySource::Master { master_id, .. } => Some(master_id),
                _ => None,
            };
            if source_master != indexed_master {
                return Err(damaged(format!("entry {} disagrees with its index", entry.seq)));
            }
            let names = |asset: Option<Uuid>| asset.is_some_and(|a| assets.contains(&a));
            if !names(source) && !names(indexed) {
                continue;
            }
            if source != indexed {
                return Err(damaged(format!("entry {} disagrees with its index", entry.seq)));
            }
            let asset = source.unwrap_or_default();
            if !reference.asset_ids.contains(&asset) {
                reference.asset_ids.push(asset);
            }
            reference.entries.push(ReferenceEntry { asset_id: asset, path: entry.path.clone() });
        }
        if let Some((seq, _)) =
            placed.iter().find(|(_, (asset, _))| asset.is_some_and(|a| assets.contains(&a)))
        {
            return Err(damaged(format!("entry {seq} is missing")));
        }
        if !reference.entries.is_empty() {
            reference.asset_ids.sort_unstable();
            references.push(reference);
        }
    }
    snapshot.rollback().await?;
    Ok(references)
}

// One page of summaries in one read transaction, so a commit between the page
// query and the subject reads cannot pair a revision with another revision's
// subjects. `between` runs after the page is read; production passes a no-op.
pub(super) async fn read_project_summaries<F, Fut>(
    conn: &mut SqliteConnection,
    query: &ProjectQuery,
    between: F,
) -> Result<Vec<ProjectSummary>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let summaries = summaries_in(&mut snapshot, query, between).await?;
    snapshot.rollback().await?;
    Ok(summaries)
}
