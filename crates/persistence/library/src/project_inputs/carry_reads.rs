// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Regroup carry ────────────────────────────────────────────────────────────

/// A held session's place in the Project, which its successors take.
pub(super) struct HeldPlace {
    pub(super) session_id: Uuid,
    pub(super) project_name: String,
    pub(super) group_id: Uuid,
    pub(super) group_name: String,
    pub(super) panel: bool,
    pub(super) placement: SessionPlacement,
    pub(super) target_id: Uuid,
}

/// What a regroup does to a Project's hold on one session it replaced.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProjectOutcome {
    /// An open Project: the successors that took the session's frames now
    /// hold its place in the same group (D-W100).
    Carried,
    /// An open Project that held the session with no frames: it leaves the
    /// Project and no successor takes its place.
    Released,
    /// A Closing, Closed or Archived Project: it keeps the replaced session.
    Kept,
}

/// One Project's hold on a session a regroup replaced, and what becomes of it
/// (LIB-FR-12, D-W100). Read from the regroup's own carry, so a preview and
/// the confirmed correction cannot disagree.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectConsequence {
    pub project_id: Uuid,
    pub project_name: String,
    pub lifecycle: ProjectLifecycle,
    pub group_id: Uuid,
    pub group_name: String,
    /// The group is a panel of a mosaic Project.
    pub panel: bool,
    /// Why the replaced session sits in that group; a user move survives
    /// recomputation.
    pub placement: SessionPlacement,
    /// The replaced session the Project held.
    pub predecessor_session_id: Uuid,
    pub outcome: ProjectOutcome,
    /// Sessions that take the predecessor's place; empty unless carried.
    pub successor_session_ids: Vec<Uuid>,
    /// Digest of each successor's member frames and of the group, placement and
    /// Target it takes in the Project, sorted. It names the reviewed result:
    /// session ids are new on every run, the frames and placements are not.
    pub successor_keys: Vec<String>,
    /// The Project reads the replaced session as Needs review until it is Ready
    /// again, and Apply waits (D-W100): true for a carried session.
    pub needs_review: bool,
}

/// Digest of the frames a session holds and the place it takes in the Project,
/// stable across runs.
pub(super) async fn successor_key(
    conn: &mut SqliteConnection,
    session: Uuid,
    place: &HeldPlace,
) -> Result<String> {
    let members = super::super::current_members(conn, session).await?;
    let mut digest = Sha256::new();
    for asset in members {
        digest.update(asset.as_bytes());
    }
    digest.update(place.group_id.as_bytes());
    digest.update(to_text(&place.placement)?.as_bytes());
    digest.update(place.target_id.as_bytes());
    Ok(hex::encode(digest.finalize()))
}

/// A regroup that replaced sessions an open Project holds keeps their frames
/// there (LIB-FR-12, VSEL-FR-12; D-W100): in the regroup's transaction, each
/// such Project holds every successor that took one of their frames in place
/// of its predecessor, in the predecessor's group and placement and on the
/// Target it joined on, and each held capture moves with its choice and
/// copies, so no frame leaves the Project. A successor that isn't Ready or
/// settled stays all the same: it reads Needs review there and Apply waits
/// for it. Each Project takes one revision; a Closing, Closed or Archived
/// Project keeps what it holds.
///
/// # Errors
/// `PersistenceFailure` for a held capture none of whose copies went to a
/// successor.
pub async fn carry_regrouped(
    conn: &mut SqliteConnection,
    lineage: &SessionLineage,
) -> Result<Vec<ProjectConsequence>> {
    let predecessors: BTreeSet<Uuid> = lineage.predecessors.iter().copied().collect();
    let rows = sqlx::query(
        "SELECT ps.project_id, p.name AS project_name, ps.session_id, ps.group_id, \
         pg.name AS group_name, pg.panel, ps.placement, ps.target_id \
         FROM project_sessions ps JOIN projects p ON p.id = ps.project_id \
         JOIN project_groups pg ON pg.id = ps.group_id AND pg.project_id = ps.project_id \
         WHERE p.lifecycle = 'open' AND ps.session_id IN (SELECT value FROM json_each(?1)) \
         ORDER BY ps.project_id, ps.added_at, ps.session_id",
    )
    .bind(super::super::json_ids(&predecessors)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut held: BTreeMap<Uuid, Vec<HeldPlace>> = BTreeMap::new();
    for row in rows {
        held.entry(parse_uuid(&row.try_get::<String, _>("project_id")?)?).or_default().push(
            HeldPlace {
                session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                project_name: row.try_get("project_name")?,
                group_id: parse_uuid(&row.try_get::<String, _>("group_id")?)?,
                group_name: row.try_get("group_name")?,
                panel: row.try_get::<i64, _>("panel")? == 1,
                placement: from_text(&row.try_get::<String, _>("placement")?)?,
                target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
            },
        );
    }
    let mut consequences = Vec::new();
    for (project, places) in held {
        consequences.extend(carry_into(conn, project, &places, lineage).await?);
    }
    consequences.extend(kept_by_frozen(conn, &predecessors).await?);
    consequences.sort_by_key(|item| (item.project_id, item.predecessor_session_id));
    Ok(consequences)
}

/// The Closing, Closed and Archived Projects that keep a replaced session.
pub(super) async fn kept_by_frozen(
    conn: &mut SqliteConnection,
    predecessors: &BTreeSet<Uuid>,
) -> Result<Vec<ProjectConsequence>> {
    let rows = sqlx::query(
        "SELECT ps.project_id, p.name AS project_name, p.lifecycle, ps.session_id, \
         ps.group_id, ps.placement, pg.name AS group_name, pg.panel \
         FROM project_sessions ps JOIN projects p ON p.id = ps.project_id \
         JOIN project_groups pg ON pg.id = ps.group_id AND pg.project_id = ps.project_id \
         WHERE p.lifecycle <> 'open' AND ps.session_id IN (SELECT value FROM json_each(?1)) \
         ORDER BY ps.project_id, ps.added_at, ps.session_id",
    )
    .bind(super::super::json_ids(predecessors)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ProjectConsequence {
                project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
                project_name: row.try_get("project_name")?,
                lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
                group_id: parse_uuid(&row.try_get::<String, _>("group_id")?)?,
                group_name: row.try_get("group_name")?,
                panel: row.try_get::<i64, _>("panel")? == 1,
                placement: from_text(&row.try_get::<String, _>("placement")?)?,
                predecessor_session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                outcome: ProjectOutcome::Kept,
                successor_session_ids: Vec::new(),
                successor_keys: Vec::new(),
                needs_review: false,
            })
        })
        .collect()
}

/// The open Project's consequences, one per held predecessor: carried into the
/// successors that took frames from it, or released when none did.
pub(super) fn carried_consequences(
    project: Uuid,
    places: &[HeldPlace],
    contributions: &BTreeMap<Uuid, BTreeSet<Uuid>>,
    keys: &BTreeMap<Uuid, String>,
) -> Vec<ProjectConsequence> {
    places
        .iter()
        .map(|place| {
            let successors: Vec<Uuid> = contributions
                .get(&place.session_id)
                .map(|taken| taken.iter().copied().collect())
                .unwrap_or_default();
            let mut successor_keys: Vec<String> =
                successors.iter().map(|successor| keys[successor].clone()).collect();
            successor_keys.sort();
            let outcome = if successors.is_empty() {
                ProjectOutcome::Released
            } else {
                ProjectOutcome::Carried
            };
            ProjectConsequence {
                project_id: project,
                project_name: place.project_name.clone(),
                lifecycle: ProjectLifecycle::Open,
                group_id: place.group_id,
                group_name: place.group_name.clone(),
                panel: place.panel,
                placement: place.placement,
                predecessor_session_id: place.session_id,
                outcome,
                successor_session_ids: successors,
                successor_keys,
                needs_review: outcome == ProjectOutcome::Carried,
            }
        })
        .collect()
}

/// [`carry_regrouped`] for one Project: the successors join first, while
/// the predecessors they stand in for are still held, which is what lets
/// `project_sessions_admit_ready` and `_admit_settled` take them.
pub(super) async fn carry_into(
    conn: &mut SqliteConnection,
    project: Uuid,
    places: &[HeldPlace],
    lineage: &SessionLineage,
) -> Result<Vec<ProjectConsequence>> {
    let mut held = read_captures(conn, project).await?;
    let mut moving = Vec::new();
    for place in places {
        for capture in held.remove(&place.session_id).unwrap_or_default() {
            moving.push((place, capture));
        }
    }
    let copies: BTreeSet<Uuid> = moving
        .iter()
        .flat_map(|(_, capture)| capture.copies.iter().map(|copy| copy.asset_id))
        .collect();
    let session_of = super::super::current_session_of(conn, &copies).await?;
    let mut joins: BTreeMap<Uuid, &HeldPlace> = BTreeMap::new();
    // Which successors took frames from each predecessor, whichever placement
    // the successor ends up with.
    let mut contributions: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
    let mut carried = Vec::with_capacity(moving.len());
    for (place, capture) in moving {
        let successor = capture
            .copies
            .iter()
            .filter_map(|copy| session_of.get(&copy.asset_id))
            .find(|session| lineage.successors.contains(session))
            .copied()
            .ok_or_else(|| {
                LibraryError::PersistenceFailure(format!(
                    "held capture {} of session {} went to no successor",
                    capture.capture_key, place.session_id
                ))
            })?;
        joins.entry(successor).or_insert(place);
        contributions.entry(place.session_id).or_default().insert(successor);
        carried.push((successor, capture));
    }
    let mut keys: BTreeMap<Uuid, String> = BTreeMap::new();
    for (successor, place) in &joins {
        keys.insert(*successor, successor_key(conn, *successor, place).await?);
    }
    let consequences = carried_consequences(project, places, &contributions, &keys);
    for (successor, place) in joins {
        let basis = AdmissionBasis {
            grouping_revision: lineage.grouping_revision,
            calibration_generation: admission::read_calibration(conn, successor).await?.generation,
        };
        insert_member(
            conn,
            project,
            successor,
            place.group_id,
            place.placement,
            place.target_id,
            &basis,
        )
        .await?;
    }
    for place in places {
        delete_member(conn, project, place.session_id).await?;
    }
    for (successor, capture) in carried {
        insert_capture(
            conn,
            project,
            successor,
            capture.capture_key,
            &capture.copies,
            capture.inclusion,
            capture.quality_when_added,
        )
        .await?;
    }
    let next = require_project(conn, project).await? + 1;
    commit_revision(conn, project, next).await?;
    Ok(consequences)
}

// ── Reads ────────────────────────────────────────────────────────────────────

/// The desired state of Project `id` in the caller's snapshot, with every held
/// copy: the membership reconciliation, Discard and Apply read. The page reads
/// [`read_desired_for_display`].
///
/// # Errors
/// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
/// record.
pub async fn read_desired(conn: &mut SqliteConnection, id: Uuid) -> Result<ProjectDesired> {
    let project = id.to_string();
    let row = sqlx::query(
        "SELECT revision, lifecycle, view_mode, group_keyword, panel_keyword, profile_id, \
         processing_parent FROM projects WHERE id = ?1",
    )
    .bind(&project)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("project {id}")))?;
    let keywords = match (
        row.try_get::<Option<String>, _>("group_keyword")?,
        row.try_get::<Option<String>, _>("panel_keyword")?,
    ) {
        (Some(group), Some(panel)) => Some(GroupKeywords::recorded(&group, &panel)?),
        _ => None,
    };
    let settings = ProjectViewSettings {
        mode: from_text::<ViewMode>(&row.try_get::<String, _>("view_mode")?)?,
        keywords,
        profile_id: row
            .try_get::<Option<String>, _>("profile_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        parent: row
            .try_get::<Option<String>, _>("processing_parent")?
            .map(|parent| from_json::<NativePath>(&parent))
            .transpose()?,
    };
    let mut groups = Vec::new();
    for group in sqlx::query(
        "SELECT id, rig_id, name, panel, origin, optics, framing, position FROM project_groups \
         WHERE project_id = ?1 ORDER BY position, id",
    )
    .bind(&project)
    .fetch_all(&mut *conn)
    .await?
    {
        groups.push(ProjectGroup {
            id: parse_uuid(&group.try_get::<String, _>("id")?)?,
            rig_id: parse_uuid(&group.try_get::<String, _>("rig_id")?)?,
            name: GroupName::new(&group.try_get::<String, _>("name")?)?,
            panel: group.try_get::<i64, _>("panel")? == 1,
            origin: from_text(&group.try_get::<String, _>("origin")?)?,
            optics: from_json(&group.try_get::<String, _>("optics")?)?,
            framing: group
                .try_get::<Option<String>, _>("framing")?
                .map(|framing| from_json(&framing))
                .transpose()?,
            position: u32::try_from(group.try_get::<i64, _>("position")?)
                .map_err(|_| LibraryError::PersistenceFailure("corrupt group position".into()))?,
            subject_ids: Vec::new(),
        });
    }
    let mut sessions = Vec::new();
    for member in sqlx::query(
        "SELECT session_id, group_id, placement, target_id, grouping_revision, \
         calibration_generation, added_at FROM project_sessions WHERE project_id = ?1 \
         ORDER BY added_at, session_id",
    )
    .bind(&project)
    .fetch_all(&mut *conn)
    .await?
    {
        sessions.push(ProjectSessionMember {
            session_id: parse_uuid(&member.try_get::<String, _>("session_id")?)?,
            group_id: parse_uuid(&member.try_get::<String, _>("group_id")?)?,
            placement: from_text(&member.try_get::<String, _>("placement")?)?,
            target_id: parse_uuid(&member.try_get::<String, _>("target_id")?)?,
            grouping_revision: revision(member.try_get("grouping_revision")?)?,
            calibration_generation: revision(member.try_get("calibration_generation")?)?,
            added_at: member.try_get("added_at")?,
            site: SessionSite::Unknown,
        });
    }
    let sites = saved_sites(conn).await?;
    for member in &mut sessions {
        member.site = session_site(conn, member.session_id, &sites).await?;
    }
    for member in &sessions {
        if let Some(group) = groups.iter_mut().find(|group| group.id == member.group_id) {
            if !group.subject_ids.contains(&member.target_id) {
                group.subject_ids.push(member.target_id);
            }
        }
    }
    Ok(ProjectDesired {
        project_id: id,
        revision: revision(row.try_get("revision")?)?,
        lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        settings,
        groups,
        sessions,
        captures: read_captures(conn, id).await?.into_values().flatten().collect(),
    })
}

/// [`read_desired`] as the open Project's page shows it: without the Trashed
/// copies [`hidden_trashed_copies`] names (PRJ-AC-17). A display rule only.
/// Never feed this to reconciliation, Discard, `restore_basis`, `Carried::of`
/// or Apply: a hidden copy is still held, and dropping it from membership
/// would change what Discard restores.
///
/// # Errors
/// As [`read_desired`].
pub async fn read_desired_for_display(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<ProjectDesired> {
    let mut desired = read_desired(conn, id).await?;
    let hidden = hidden_trashed_copies(conn, id).await?;
    desired.captures = std::mem::take(&mut desired.captures)
        .into_iter()
        .filter_map(|capture| without_hidden(capture, &hidden))
        .collect();
    Ok(desired)
}

/// `capture` without the copies in `hidden`; `None` when that leaves it none,
/// since a light whose every copy is hidden is itself not listed.
pub(super) fn without_hidden(
    mut capture: ProjectCapture,
    hidden: &BTreeSet<Uuid>,
) -> Option<ProjectCapture> {
    let held = capture.copies.len();
    capture.copies.retain(|copy| !hidden.contains(&copy.asset_id));
    (capture.copies.len() == held || !capture.copies.is_empty()).then_some(capture)
}

/// How near a frame's recorded coordinates must be to a saved site, in
/// degrees (about 5 km), to count as taken there.
pub(super) const SITE_MATCH_DEG: f64 = 0.05;

pub(super) async fn saved_sites(
    conn: &mut SqliteConnection,
) -> Result<Vec<(Uuid, String, f64, f64)>> {
    let mut sites = Vec::new();
    for row in sqlx::query("SELECT id, name, latitude_deg, longitude_deg FROM observing_sites")
        .fetch_all(&mut *conn)
        .await?
    {
        sites.push((
            parse_uuid(&row.try_get::<String, _>("id")?)?,
            row.try_get("name")?,
            row.try_get("latitude_deg")?,
            row.try_get("longitude_deg")?,
        ));
    }
    Ok(sites)
}

/// A session's own capture site from its frames' effective coordinates:
/// `Unknown` with no frame recording any, `Conflicting` when they name
/// different places, never a default. shortcut: unmatched coordinates are
/// told apart at 0.01 degrees (about 1 km) and the nearest saved site within
/// [`SITE_MATCH_DEG`] wins; revisit if sites closer than that are needed.
pub(super) async fn session_site(
    conn: &mut SqliteConnection,
    session: Uuid,
    sites: &[(Uuid, String, f64, f64)],
) -> Result<SessionSite> {
    let mut places = BTreeSet::new();
    for row in sqlx::query(
        "SELECT DISTINCT json_extract(effective, '$.siteLatitudeDeg') AS lat, \
         json_extract(effective, '$.siteLongitudeDeg') AS lon FROM assets WHERE session_id = ?1",
    )
    .bind(session.to_string())
    .fetch_all(&mut *conn)
    .await?
    {
        let (Some(lat), Some(lon)) =
            (row.try_get::<Option<f64>, _>("lat")?, row.try_get::<Option<f64>, _>("lon")?)
        else {
            continue;
        };
        let near = sites
            .iter()
            .filter(|(_, _, site_lat, site_lon)| {
                (lat - site_lat).abs() <= SITE_MATCH_DEG
                    && wrapped_degrees(lon - site_lon).abs() <= SITE_MATCH_DEG
            })
            .min_by(|a, b| {
                let gap = |s: &(Uuid, String, f64, f64)| {
                    (lat - s.2).abs() + wrapped_degrees(lon - s.3).abs()
                };
                gap(a).total_cmp(&gap(b))
            });
        places.insert(match near {
            Some((id, name, _, _)) => (Some((*id, name.clone())), String::new()),
            None => (None, format!("{lat:.2},{lon:.2}")),
        });
    }
    let mut places = places.into_iter();
    Ok(match (places.next(), places.next()) {
        (None, _) => SessionSite::Unknown,
        (Some(_), Some(_)) => SessionSite::Conflicting,
        (Some((Some((site_id, name)), ..)), None) => SessionSite::Site { site_id, name },
        (Some((None, ..)), None) => SessionSite::Unmatched,
    })
}

/// A longitude difference folded into -180..=180.
pub(super) fn wrapped_degrees(difference: f64) -> f64 {
    (difference + 180.0).rem_euclid(360.0) - 180.0
}

/// The Project's held captures by session, each with its copies, in
/// capture-key order.
pub(super) async fn read_captures(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<BTreeMap<Uuid, Vec<ProjectCapture>>> {
    let mut copies: BTreeMap<Uuid, Vec<CopyBasis>> = BTreeMap::new();
    for row in sqlx::query(
        "SELECT capture_key, asset_id, decision_revision, fingerprint FROM project_capture_copies \
         WHERE project_id = ?1 ORDER BY capture_key, asset_id",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?
    {
        copies.entry(parse_uuid(&row.try_get::<String, _>("capture_key")?)?).or_default().push(
            CopyBasis {
                asset_id: parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                decision_revision: revision(row.try_get("decision_revision")?)?,
                fingerprint: from_json(&row.try_get::<String, _>("fingerprint")?)?,
            },
        );
    }
    let mut captures: BTreeMap<Uuid, Vec<ProjectCapture>> = BTreeMap::new();
    for row in sqlx::query(
        "SELECT capture_key, session_id, inclusion, basis, quality_when_added \
         FROM project_captures WHERE project_id = ?1 ORDER BY capture_key",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?
    {
        let capture_key = parse_uuid(&row.try_get::<String, _>("capture_key")?)?;
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let capture = ProjectCapture {
            capture_key,
            session_id,
            copies: copies.remove(&capture_key).unwrap_or_default(),
            inclusion: capture_inclusion(
                &row.try_get::<String, _>("inclusion")?,
                &row.try_get::<String, _>("basis")?,
            )?,
            quality_when_added: from_json(&row.try_get::<String, _>("quality_when_added")?)?,
        };
        capture.validate().map_err(|error| {
            LibraryError::PersistenceFailure(format!("held capture {capture_key}: {error}"))
        })?;
        captures.entry(session_id).or_default().push(capture);
    }
    Ok(captures)
}

/// Every live copy of `captures`, by asset id.
pub(super) async fn live_copies<'a>(
    conn: &mut SqliteConnection,
    captures: impl Iterator<Item = &'a ProjectCapture>,
) -> Result<BTreeMap<Uuid, Asset>> {
    let ids: BTreeSet<Uuid> =
        captures.flat_map(|capture| capture.copies.iter().map(|copy| copy.asset_id)).collect();
    Ok(load_assets(conn, &ids)
        .await?
        .into_iter()
        .filter(is_live)
        .map(|asset| (asset.id, asset))
        .collect())
}

pub(super) fn live_of<'a>(
    capture: &ProjectCapture,
    live: &'a BTreeMap<Uuid, Asset>,
) -> Vec<&'a Asset> {
    capture.copies.iter().filter_map(|copy| live.get(&copy.asset_id)).collect()
}
