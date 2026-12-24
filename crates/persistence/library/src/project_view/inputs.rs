// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;
use crate::locations::overlapping_location_in;

// ── Inputs ───────────────────────────────────────────────────────────────────

/// The Project row's View settings.
pub(super) struct ProjectRow {
    pub(super) name: String,
    pub(super) lifecycle: ProjectLifecycle,
    pub(super) desired_revision: Revision,
    pub(super) mode: ViewMode,
    pub(super) keywords: GroupKeywords,
    pub(super) profile_id: Option<Uuid>,
    pub(super) parent: Option<NativePath>,
}

pub(super) async fn read_project(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<ProjectRow> {
    let row = sqlx::query(
        "SELECT name, lifecycle, revision, view_mode, group_keyword, panel_keyword, profile_id, \
         processing_parent FROM projects WHERE id = ?1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("project {project_id}")))?;
    let keywords = match (
        row.try_get::<Option<String>, _>("group_keyword")?,
        row.try_get::<Option<String>, _>("panel_keyword")?,
    ) {
        (Some(group), Some(panel)) => GroupKeywords::recorded(&group, &panel)?,
        _ => settings_keywords(conn).await?,
    };
    Ok(ProjectRow {
        name: row.try_get("name")?,
        lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        desired_revision: revision(row.try_get("revision")?)?,
        mode: from_text(&row.try_get::<String, _>("view_mode")?)?,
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
    })
}

/// The basis of what the Project holds, with each session's representative
/// light metadata, the included copies the recorded corrections change, the
/// sessions whose calibration isn't settled and those that aren't Ready;
/// every source it names goes into `relative`.
pub(super) struct HeldBasis {
    pub(super) groups: Vec<BasisGroup>,
    pub(super) metadata: BTreeMap<Uuid, CaptureMetadata>,
    pub(super) corrected: BTreeMap<Uuid, CorrectedSource>,
    pub(super) unsettled: Vec<(Uuid, Vec<InputKind>)>,
    pub(super) unsettled_captures: Vec<(Uuid, Vec<BasisCapture>)>,
    pub(super) not_ready: Vec<(Uuid, SessionReadiness)>,
    pub(super) unresolved: Vec<Unavailable>,
}

pub(super) async fn held_basis(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    relative: &mut Relative,
) -> Result<HeldBasis> {
    let mut held = Held::read(conn, project_id).await?;
    let mut basis = HeldBasis {
        groups: Vec::new(),
        metadata: BTreeMap::new(),
        corrected: BTreeMap::new(),
        unsettled: Vec::new(),
        unsettled_captures: Vec::new(),
        not_ready: Vec::new(),
        unresolved: std::mem::take(&mut held.unresolved),
    };
    for mut group in std::mem::take(&mut held.groups) {
        let mut sessions = Vec::new();
        for held_session in held.sessions.remove(&group.id).unwrap_or_default() {
            let session_id = held_session.session_id;
            let calibration = admission::read_calibration(conn, session_id).await?;
            let readiness = admission::read_intake(conn, session_id).await?.readiness();
            if readiness != SessionReadiness::Ready {
                basis.not_ready.push((session_id, readiness));
            }
            let captures = held.captures.remove(&session_id).unwrap_or_default();
            let live: Vec<&Asset> = captures
                .iter()
                .filter(|capture| capture.included)
                .flat_map(|capture| &capture.copies)
                .filter_map(|copy| held.live.get(&copy.asset_id))
                .collect();
            // Light metadata feeds the dark settings key; an unresolved flat or bias must not hide it.
            if let Some(first) = live.first() {
                basis.metadata.insert(session_id, first.effective.clone());
            }
            let Some(settled) = calibration.settled() else {
                for asset in captures
                    .iter()
                    .flat_map(|capture| &capture.copies)
                    .filter_map(|copy| held.live.get(&copy.asset_id))
                {
                    relative.insert(asset.id, (asset.location_id, asset.relative_path.clone()));
                }
                basis.unsettled.push((session_id, calibration.unsettled_kinds()));
                basis.unsettled_captures.push((session_id, captures));
                continue;
            };
            for asset in live.into_iter().filter(|asset| asset.observed != asset.effective) {
                basis.corrected.insert(
                    asset.id,
                    CorrectedSource {
                        session_id,
                        format: asset.format,
                        observed: asset.observed.clone(),
                        effective: asset.effective.clone(),
                    },
                );
            }
            for asset in captures
                .iter()
                .flat_map(|capture| &capture.copies)
                .filter_map(|copy| held.live.get(&copy.asset_id))
            {
                relative.insert(asset.id, (asset.location_id, asset.relative_path.clone()));
            }
            for pin in [&settled.dark, &settled.flat, &settled.bias] {
                pin_sources(conn, pin, relative).await?;
            }
            sessions.push(BasisSession {
                session_id,
                night: held_session.night,
                placement: held_session.placement,
                target_id: held_session.target_id,
                captures,
                calibration: settled,
            });
        }
        group.sessions = sessions;
        basis.groups.push(group);
    }
    Ok(basis)
}

/// Each source's absolute path, with the locations they are on.
pub(super) async fn resolve_sources(
    conn: &mut SqliteConnection,
    relative: Relative,
) -> Result<(BTreeMap<Uuid, SourcePath>, BTreeMap<Uuid, Location>)> {
    let mut locations: BTreeMap<Uuid, Location> = BTreeMap::new();
    let mut sources = BTreeMap::new();
    for (id, (location_id, path)) in relative {
        let root = match locations.entry(location_id) {
            std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::btree_map::Entry::Vacant(free) => {
                free.insert(load_location(conn, location_id).await?)
            }
        };
        sources.insert(id, SourcePath { location_id, path: joined(&root.path, &path)? });
    }
    Ok((sources, locations))
}

/// The identity of the folder the Apply that built generation `generation`
/// installed as `View/`, from its journal.
pub(super) async fn installed_view(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
) -> Result<Option<FileIdentity>> {
    let expected: Option<String> = sqlx::query_scalar(
        "SELECT expected FROM apply_operations WHERE project_id = ?1 AND generation = ?2 \
         AND outcome = 'applied' ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(expected
        .map(|text| from_json::<ExpectedTree>(&text))
        .transpose()?
        .and_then(|expected| expected.building))
}

/// The `View (building)/` identity the Project's last failed Apply recorded.
pub(super) async fn failed_building(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Option<FileIdentity>> {
    let expected: Option<String> = sqlx::query_scalar(
        "SELECT expected FROM apply_operations WHERE project_id = ?1 AND outcome = 'failed' \
         ORDER BY updated_at DESC, generation DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(expected
        .map(|text| from_json::<ExpectedTree>(&text))
        .transpose()?
        .and_then(|expected| expected.building))
}

/// The Project folder and identity the Project's latest Apply journal
/// recorded as its own; a journal from before ownership was recorded owns
/// nothing.
pub(super) async fn owned_root(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Option<(NativePath, FileIdentity)>> {
    let expected: Option<String> = sqlx::query_scalar(
        "SELECT expected FROM apply_operations WHERE project_id = ?1 \
         ORDER BY updated_at DESC, generation DESC LIMIT 1",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(expected
        .map(|text| from_json::<ExpectedTree>(&text))
        .transpose()?
        .filter(|expected| expected.root_owned)
        .map(|expected| (expected.root, expected.root_identity)))
}

pub(super) async fn subject_rig_counts(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT (SELECT count(*) FROM project_subjects WHERE project_id = ?1), \
         (SELECT count(*) FROM project_rigs WHERE project_id = ?1)",
    )
    .bind(project_id.to_string())
    .fetch_one(&mut *conn)
    .await?)
}

/// Locate each held capture left with no live copy, loading the Location
/// of any not already resolved into `locations`.
pub(super) async fn unresolved_inputs(
    conn: &mut SqliteConnection,
    gone_all: Vec<Unavailable>,
    locations: &mut BTreeMap<Uuid, Location>,
) -> Result<Vec<UnresolvedInput>> {
    let mut unresolved = Vec::new();
    for gone in gone_all {
        let root = match locations.entry(gone.location_id) {
            std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::btree_map::Entry::Vacant(free) => {
                free.insert(load_location(conn, gone.location_id).await?)
            }
        };
        unresolved.push(UnresolvedInput {
            session_id: gone.session_id,
            capture_key: gone.capture_key,
            path: joined(&root.path, &gone.relative_path)?,
            reason: gone.reason,
        });
    }
    Ok(unresolved)
}

/// The name of the registered location the processing location overlaps.
async fn parent_overlap(
    conn: &mut SqliteConnection,
    parent: Option<&NativePath>,
) -> Result<Option<String>> {
    let Some(parent) = parent else { return Ok(None) };
    Ok(overlapping_location_in(conn, parent).await?.map(|location| location.name))
}

pub async fn read_inputs(conn: &mut SqliteConnection, project_id: Uuid) -> Result<ApplyInputs> {
    let project = read_project(conn, project_id).await?;
    let (subjects, rigs) = subject_rig_counts(conn, project_id).await?;
    let mut relative = Relative::new();
    let held = held_basis(conn, project_id, &mut relative).await?;
    let basis =
        ProjectBasis { mode: project.mode, keywords: project.keywords, groups: held.groups };
    basis.validate()?;
    let profile = match project.profile_id {
        Some(id) => Some(profiles::load_profile(conn, id).await?),
        None => None,
    };
    let installed = read_manifest_in(conn, project_id, "installed").await?;
    let previous = read_manifest_in(conn, project_id, "previous").await?;
    for manifest in installed.iter().chain(&previous) {
        manifest_sources(conn, manifest, &mut relative).await?;
    }
    let (sources, mut locations) = resolve_sources(conn, relative).await?;
    let unresolved = unresolved_inputs(conn, held.unresolved, &mut locations).await?;
    let names = read_names(conn, project_id).await?;
    let installed_view = match &installed {
        Some(manifest) => installed_view(conn, project_id, manifest.generation).await?,
        None => None,
    };
    let parent_overlap = parent_overlap(conn, project.parent.as_ref()).await?;
    let basis_digest = digest(&Digested {
        desired_revision: project.desired_revision,
        applied_generation: installed.as_ref().map(|manifest| manifest.generation),
        name: &project.name,
        parent: project.parent.as_ref(),
        basis: &basis,
        names: names.iter().collect(),
        corrected: (!held.corrected.is_empty()).then_some(&held.corrected),
        not_ready: &held.not_ready,
    })?;
    Ok(ApplyInputs {
        project_id,
        name: project.name,
        lifecycle: project.lifecycle,
        desired_revision: project.desired_revision,
        subjects: usize::try_from(subjects).unwrap_or(usize::MAX),
        rigs: usize::try_from(rigs).unwrap_or(usize::MAX),
        parent_overlap,
        parent: project.parent,
        profile,
        basis,
        basis_digest,
        unsettled: held.unsettled,
        unsettled_captures: held.unsettled_captures,
        not_ready: held.not_ready,
        metadata: held.metadata,
        corrected: held.corrected,
        sources,
        locations,
        names,
        installed,
        previous,
        leftovers: read_leftovers(conn, project_id).await?,
        running: project_operations::active_operation(conn, project_id).await?,
        failed_building: failed_building(conn, project_id).await?,
        installed_view,
        unresolved,
        owned_root: owned_root(conn, project_id).await?,
    })
}

/// The Settings keyword names, or the defaults with no Settings row.
pub(super) async fn settings_keywords(conn: &mut SqliteConnection) -> Result<GroupKeywords> {
    let settings: Option<String> =
        sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = 1")
            .fetch_optional(&mut *conn)
            .await?;
    let keywords = settings
        .map(|text| crate::workflow_settings::decode_document(&text))
        .transpose()?
        .map_or_default(|settings| settings.keywords);
    keywords.check_recorded().map_err(|error| {
        LibraryError::PersistenceFailure(format!("recorded workflow settings: {error}"))
    })?;
    Ok(keywords)
}

/// One held session before its calibration is read.
pub(super) struct HeldSession {
    pub(super) session_id: Uuid,
    pub(super) night: Option<Date>,
    pub(super) placement: SessionPlacement,
    pub(super) target_id: Uuid,
}

/// What a Project holds, before calibration is read.
pub(super) struct Held {
    /// Every group in position order, its sessions not filled in yet.
    pub(super) groups: Vec<BasisGroup>,
    /// Each group's sessions.
    pub(super) sessions: BTreeMap<Uuid, Vec<HeldSession>>,
    /// Each session's captures, inclusion resolved against the live Library.
    pub(super) captures: BTreeMap<Uuid, Vec<BasisCapture>>,
    /// Every held copy that is neither Trashed nor retired.
    pub(super) live: BTreeMap<Uuid, Asset>,
    /// Each included capture left with no live copy, by session.
    pub(super) unresolved: Vec<Unavailable>,
}

/// An included capture whose every copy is Trashed or retired: the last
/// place its copy was, for the sheet to name (VSEL-FR-09, VSEL-FR-15).
pub(super) struct Unavailable {
    pub(super) session_id: Uuid,
    pub(super) capture_key: Uuid,
    pub(super) reason: UnresolvedReason,
    pub(super) location_id: Uuid,
    pub(super) relative_path: NativePath,
}

impl Held {
    /// Every group of the Project in position order, sessions not filled in.
    pub(super) async fn groups(
        conn: &mut SqliteConnection,
        project: &str,
    ) -> Result<Vec<BasisGroup>> {
        let mut groups = Vec::new();
        for row in sqlx::query(
            "SELECT id, name, panel, rig_id, origin, optics, framing, position \
             FROM project_groups WHERE project_id = ?1 ORDER BY position, id",
        )
        .bind(project)
        .fetch_all(&mut *conn)
        .await?
        {
            groups.push(BasisGroup {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: GroupName::new(&row.try_get::<String, _>("name")?)?,
                panel: row.try_get::<i64, _>("panel")? == 1,
                rig_id: parse_uuid(&row.try_get::<String, _>("rig_id")?)?,
                origin: from_text(&row.try_get::<String, _>("origin")?)?,
                optics: from_json(&row.try_get::<String, _>("optics")?)?,
                framing: row
                    .try_get::<Option<String>, _>("framing")?
                    .map(|framing| from_json(&framing))
                    .transpose()?,
                position: u32::try_from(row.try_get::<i64, _>("position")?).map_err(|_| {
                    LibraryError::PersistenceFailure("corrupt group position".into())
                })?,
                sessions: Vec::new(),
            });
        }
        Ok(groups)
    }

    pub(super) async fn read(conn: &mut SqliteConnection, project_id: Uuid) -> Result<Self> {
        let project = project_id.to_string();
        let groups = Self::groups(conn, &project).await?;
        let mut sessions: BTreeMap<Uuid, Vec<HeldSession>> = BTreeMap::new();
        for row in sqlx::query(
            "SELECT ps.session_id, ps.group_id, ps.placement, ps.target_id, s.capture_key \
             FROM project_sessions ps JOIN sessions s ON s.id = ps.session_id \
             WHERE ps.project_id = ?1 ORDER BY ps.session_id",
        )
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?
        {
            let key = CaptureKey(row.try_get("capture_key")?);
            sessions.entry(parse_uuid(&row.try_get::<String, _>("group_id")?)?).or_default().push(
                HeldSession {
                    session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
                    night: night_of(&key),
                    placement: from_text(&row.try_get::<String, _>("placement")?)?,
                    target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
                },
            );
        }
        let mut copies: BTreeMap<Uuid, Vec<CopyBasis>> = BTreeMap::new();
        for row in sqlx::query(
            "SELECT capture_key, asset_id, decision_revision, fingerprint \
             FROM project_capture_copies WHERE project_id = ?1 ORDER BY capture_key, asset_id",
        )
        .bind(&project)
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
        let ids: BTreeSet<Uuid> = copies.values().flatten().map(|copy| copy.asset_id).collect();
        let (gone, live): (Vec<Asset>, Vec<Asset>) =
            load_assets(conn, &ids).await?.into_iter().partition(|asset| {
                matches!(asset.availability, Availability::Trashed | Availability::Retired)
            });
        let gone: BTreeMap<Uuid, Asset> = gone.into_iter().map(|asset| (asset.id, asset)).collect();
        let live: BTreeMap<Uuid, Asset> = live.into_iter().map(|asset| (asset.id, asset)).collect();
        let mut unresolved = Vec::new();
        let mut captures: BTreeMap<Uuid, Vec<BasisCapture>> = BTreeMap::new();
        for row in sqlx::query(
            "SELECT capture_key, session_id, inclusion, basis, quality_when_added \
             FROM project_captures WHERE project_id = ?1 ORDER BY capture_key",
        )
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?
        {
            let capture_key = parse_uuid(&row.try_get::<String, _>("capture_key")?)?;
            let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            let copies = copies.remove(&capture_key).unwrap_or_default();
            let assets: Vec<&Asset> =
                copies.iter().filter_map(|copy| live.get(&copy.asset_id)).collect();
            let inclusion = project_inputs::capture_inclusion(
                &row.try_get::<String, _>("inclusion")?,
                &row.try_get::<String, _>("basis")?,
            )?;
            // The Project holds it and means it in, yet no copy is left: the
            // sheet names it and Apply refuses, rather than drop it.
            if inclusion.is_included() && assets.is_empty() {
                let trashed = copies
                    .iter()
                    .filter_map(|copy| gone.get(&copy.asset_id))
                    .find(|asset| asset.availability == Availability::Trashed);
                if let Some(last) =
                    trashed.or_else(|| copies.iter().find_map(|copy| gone.get(&copy.asset_id)))
                {
                    unresolved.push(Unavailable {
                        session_id,
                        capture_key,
                        reason: if last.availability == Availability::Trashed {
                            UnresolvedReason::Trashed
                        } else {
                            UnresolvedReason::Retired
                        },
                        location_id: last.location_id,
                        relative_path: last.relative_path.clone(),
                    });
                }
            }
            captures.entry(session_id).or_default().push(BasisCapture {
                capture_key,
                included: inclusion.admits(project_inputs::live_quality(&assets)),
                inclusion,
                copies,
                quality_when_added: from_json(&row.try_get::<String, _>("quality_when_added")?)?,
            });
        }
        Ok(Self { groups, sessions, captures, live, unresolved })
    }
}

/// The calendar date of a session key's `night=YYYY-MM-DD@basis`.
pub(super) fn night_of(key: &CaptureKey) -> Option<Date> {
    let night = calibration::night_of(key)?;
    let date = night.split('@').next()?;
    Date::parse(date, time::macros::format_description!("[year]-[month]-[day]")).ok()
}

/// Each source's location and its path relative to the location root, by
/// asset or master id, until the roots are joined.
pub(super) type Relative = BTreeMap<Uuid, (Uuid, NativePath)>;

/// The current paths of a pin's files: raw set frames that are neither
/// Trashed nor retired, or the master's one file.
pub(super) async fn pin_sources(
    conn: &mut SqliteConnection,
    pin: &SettledPin,
    sources: &mut Relative,
) -> Result<()> {
    let Some(target) = pin.target() else { return Ok(()) };
    match target.input {
        InputRef::Master { master_id, .. } => master_source(conn, master_id, sources).await,
        InputRef::RawSet { .. } => {
            let ids: BTreeSet<Uuid> =
                target.files.iter().filter_map(|file| file.asset_id).collect();
            asset_sources(conn, &ids, sources).await
        }
    }
}

pub(super) async fn asset_sources(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
    sources: &mut Relative,
) -> Result<()> {
    let missing: BTreeSet<Uuid> =
        ids.iter().filter(|id| !sources.contains_key(id)).copied().collect();
    if missing.is_empty() {
        return Ok(());
    }
    for asset in load_assets(conn, &missing).await? {
        if !matches!(asset.availability, Availability::Trashed | Availability::Retired) {
            sources.insert(asset.id, (asset.location_id, asset.relative_path));
        }
    }
    Ok(())
}

pub(super) async fn master_source(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    sources: &mut Relative,
) -> Result<()> {
    if sources.contains_key(&master_id) {
        return Ok(());
    }
    let row = sqlx::query("SELECT location_id, path_key FROM adopted_masters WHERE id = ?1")
        .bind(master_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(row) = row {
        let location_id = parse_uuid(&row.try_get::<String, _>("location_id")?)?;
        let relative = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
        sources.insert(master_id, (location_id, relative));
    }
    Ok(())
}

pub(super) async fn manifest_sources(
    conn: &mut SqliteConnection,
    manifest: &ViewManifest,
    sources: &mut Relative,
) -> Result<()> {
    let mut assets = BTreeSet::new();
    for entry in &manifest.entries {
        match entry.source {
            EntrySource::Light { asset_id, .. }
            | EntrySource::CalibrationFrame { asset_id, .. } => {
                assets.insert(asset_id);
            }
            EntrySource::Master { master_id, .. } => {
                master_source(conn, master_id, sources).await?;
            }
        }
    }
    asset_sources(conn, &assets, sources).await
}

pub(super) fn joined(root: &NativePath, relative: &NativePath) -> Result<NativePath> {
    Ok(NativePath::from_path(&root.to_path_buf()?.join(relative.relative_path()?)))
}

pub(super) async fn read_names(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<BTreeMap<EntryInput, String>> {
    let rows = sqlx::query(
        "SELECT input, input_id, basename FROM project_entry_names WHERE project_id = ?1",
    )
    .bind(project_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut names = BTreeMap::new();
    for row in rows {
        let id = parse_uuid(&row.try_get::<String, _>("input_id")?)?;
        let input = match row.try_get::<String, _>("input")?.as_str() {
            "capture" => EntryInput::Capture { capture_key: id },
            "calibration_frame" => EntryInput::CalibrationFrame { asset_id: id },
            "master" => EntryInput::Master { master_id: id },
            other => {
                return Err(LibraryError::PersistenceFailure(format!(
                    "corrupt entry input {other}"
                )));
            }
        };
        names.insert(input, row.try_get("basename")?);
    }
    Ok(names)
}

/// The id an entry name is reserved under and the stored input name.
pub(super) fn name_key(input: EntryInput) -> (&'static str, Uuid) {
    match input {
        EntryInput::Capture { capture_key } => ("capture", capture_key),
        EntryInput::CalibrationFrame { asset_id } => ("calibration_frame", asset_id),
        EntryInput::Master { master_id } => ("master", master_id),
    }
}

pub(super) async fn read_leftovers(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Vec<PreviousItem>> {
    let rows = sqlx::query(
        "SELECT path_key, reason, evidence, review FROM view_previous_items \
         WHERE project_id = ?1 AND review IN ('pending', 'kept') ORDER BY path_key",
    )
    .bind(project_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(PreviousItem {
                path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
                reason: from_text::<PreviousItemReason>(&row.try_get::<String, _>("reason")?)?,
                evidence: from_json::<EntryEvidence>(&row.try_get::<String, _>("evidence")?)?,
                review: from_text(&row.try_get::<String, _>("review")?)?,
            })
        })
        .collect()
}

pub(super) async fn read_manifest_in(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    state: &str,
) -> Result<Option<ViewManifest>> {
    let generation: Option<i64> = sqlx::query_scalar(
        "SELECT generation FROM view_manifests WHERE project_id = ?1 AND state = ?2",
    )
    .bind(project_id.to_string())
    .bind(state)
    .fetch_optional(&mut *conn)
    .await?;
    match generation {
        Some(generation) => Ok(Some(read_manifest(conn, project_id, revision(generation)?).await?)),
        None => Ok(None),
    }
}

pub async fn read_manifest(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    generation: Revision,
) -> Result<ViewManifest> {
    let row = sqlx::query(
        "SELECT state, operation_id, desired_revision, basis FROM view_manifests \
         WHERE project_id = ?1 AND generation = ?2",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("View {generation} of project {project_id}")))?;
    let entries: Vec<String> = sqlx::query_scalar(
        "SELECT entry FROM view_manifest_entries WHERE project_id = ?1 AND generation = ?2 \
         ORDER BY seq",
    )
    .bind(project_id.to_string())
    .bind(generation_value(generation)?)
    .fetch_all(&mut *conn)
    .await?;
    Ok(ViewManifest {
        project_id,
        generation,
        state: from_text::<ManifestState>(&row.try_get::<String, _>("state")?)?,
        operation_id: parse_uuid(&row.try_get::<String, _>("operation_id")?)?,
        desired_revision: revision(row.try_get("desired_revision")?)?,
        basis: from_json(&row.try_get::<String, _>("basis")?)?,
        entries: entries.iter().map(|entry| from_json(entry)).collect::<Result<_>>()?,
    })
}

// The unsettled journals, ids and rows read in one read transaction, so a
// commit between the reads cannot name an Apply the rows no longer hold.
// `between` runs after the ids are read; production passes a no-op.
pub(super) async fn read_unsettled_applies<F, Fut>(
    conn: &mut SqliteConnection,
    between: F,
) -> Result<Vec<ApplyJournal>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT operation_id FROM apply_operations WHERE phase <> 'settled'")
            .fetch_all(&mut *snapshot)
            .await?;
    between().await;
    let mut journals = Vec::with_capacity(ids.len());
    for id in ids {
        journals.push(read_journal(&mut snapshot, parse_uuid(&id)?).await?);
    }
    snapshot.rollback().await?;
    Ok(journals)
}

pub(super) async fn read_journal(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<ApplyJournal> {
    let row = sqlx::query(
        "SELECT project_id, generation, phase, settled_from, outcome, expected, stop \
         FROM apply_operations WHERE operation_id = ?1",
    )
    .bind(operation_id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("Apply {operation_id}")))?;
    Ok(ApplyJournal {
        operation_id,
        project_id: parse_uuid(&row.try_get::<String, _>("project_id")?)?,
        generation: revision(row.try_get("generation")?)?,
        phase: from_text(&row.try_get::<String, _>("phase")?)?,
        settled_from: row
            .try_get::<Option<String>, _>("settled_from")?
            .map(|text| from_text(&text))
            .transpose()?,
        outcome: row
            .try_get::<Option<String>, _>("outcome")?
            .map(|text| from_text(&text))
            .transpose()?,
        expected: from_json(&row.try_get::<String, _>("expected")?)?,
        stop: row.try_get::<Option<String>, _>("stop")?.map(|text| from_json(&text)).transpose()?,
    })
}

/// `apply_operations.waiting_held` as stored: the folder a tool holds a file
/// in and the application holding it (astro_plan-b5497). A row written
/// before the holder was recorded holds the bare `NativePath`, read as
/// naming no application.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum StoredHeld {
    Named { held: NativePath, holder: Option<String> },
    Bare(NativePath),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Digested<'a> {
    pub(super) desired_revision: Revision,
    pub(super) applied_generation: Option<Revision>,
    pub(super) name: &'a str,
    pub(super) parent: Option<&'a NativePath>,
    pub(super) basis: &'a ProjectBasis,
    pub(super) names: Vec<(&'a EntryInput, &'a String)>,
    /// A correction recorded after the sheet changes what Apply writes, so
    /// it moves the digest; a Project without one keeps its earlier digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) corrected: Option<&'a BTreeMap<Uuid, CorrectedSource>>,
    /// A held session that stopped being Ready after the sheet moves the
    /// digest, so reserving refuses it; a Project whose sessions are all
    /// Ready keeps its earlier digest.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) not_ready: &'a [(Uuid, SessionReadiness)],
}

pub(super) fn digest(value: &Digested<'_>) -> Result<String> {
    Ok(hex::encode(Sha256::digest(to_json(value)?.as_bytes())))
}
