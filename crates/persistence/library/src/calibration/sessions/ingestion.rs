// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Hide and Restore refuse a master a Project generated once that Project
/// is no longer open (RES-FR-07, CAL-FR-16): the link is the master's
/// provenance, `MasterOrigin::Processing`, so no extra record exists. Every
/// version of the record is checked; a master with another origin, or one
/// whose Project is gone, stays hideable.
pub(in super::super) async fn refuse_locked_project(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    record: Uuid,
) -> Result<()> {
    for version in record_versions(conn, record).await? {
        let MasterOrigin::Processing { project_id, .. } = &version.provenance.origin else {
            continue;
        };
        let project: Option<(String, String)> =
            sqlx::query_as("SELECT name, lifecycle FROM projects WHERE id = ?1")
                .bind(project_id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
        let Some((name, lifecycle)) = project else { continue };
        let lifecycle: ProjectLifecycle = from_text(&lifecycle)?;
        if !lifecycle.is_open() {
            return Err(MasterRefusal::project_locked(master_id, lifecycle, &name));
        }
    }
    Ok(())
}

// ── Ingestion hooks ──────────────────────────────────────────────────────────

/// Record a session ingestion created, inside the ingestion transaction. A
/// light session gets its calibration record with matching pending and its
/// camera's defaults; a calibration session is linked to its camera by
/// model, and the sessions still waiting are matched again (LIB-FR-25).
/// Frames of unknown type record nothing until their type is known.
pub async fn session_ingested(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    members: &BTreeSet<Uuid>,
    assets: &[Asset],
) -> Result<()> {
    let mut members = assets.iter().filter(|asset| members.contains(&asset.id));
    let first = members
        .clone()
        .find(|asset| asset.availability != Availability::Retired)
        .or_else(|| members.next());
    match first.and_then(|asset| asset.effective.is_light()) {
        Some(true) => {
            sqlx::query(
                "INSERT INTO session_calibration (session_id, generation, matching_pending, \
                 updated_at) VALUES (?1, 1, 1, ?2) ON CONFLICT (session_id) DO NOTHING",
            )
            .bind(session_id.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            camera_defaults(conn, session_id).await
        }
        Some(false) => {
            link_session_camera_by_model(conn, session_id).await?;
            calibration_arrived(conn).await
        }
        None => Ok(()),
    }
}

/// Calibration arrived (a raw set grew or was created, or a master was
/// adopted): every current session with a kind still waiting is matched
/// again. Pins and No choices are never touched.
pub async fn calibration_arrived(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "UPDATE session_calibration SET matching_pending = 1, updated_at = ?1 \
         WHERE matching_pending = 0 \
         AND session_id IN (SELECT id FROM sessions WHERE superseded_by IS NULL) \
         AND session_id IN (SELECT session_id FROM session_calibration_kinds \
             WHERE state IN ('unresolved', 'suggested'))",
    )
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A session's rig was confirmed or its rig version recorded: its camera's
/// defaults apply to waiting kinds, and it is matched again for the rig
/// version and camera it now has.
pub async fn rig_recorded(conn: &mut SqliteConnection, session_id: Uuid) -> Result<()> {
    let recorded = sqlx::query(
        "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
         WHERE session_id = ?1",
    )
    .bind(session_id.to_string())
    .bind(now()?)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if recorded > 0 {
        camera_defaults(conn, session_id).await?;
    }
    Ok(())
}

/// A master was adopted with digest `sha256`: Processing offers of those
/// bytes read adopted, and waiting sessions are matched again.
pub async fn master_adopted(conn: &mut SqliteConnection, sha256: &str) -> Result<()> {
    let offers: Vec<String> = sqlx::query_scalar(
        "SELECT offer FROM processing_master_offers WHERE sha256 = ?1 AND state <> 'adopted'",
    )
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    let at = now()?;
    for offer in offers {
        let mut offer: ProcessingMasterOffer = from_json(&offer)?;
        offer.state = platevault_model::MasterOfferState::Adopted;
        offer.decided_at = Some(at.clone());
        write_offer(conn, &offer).await?;
    }
    calibration_arrived(conn).await
}

/// Write the camera's "Don't use darks" and "Don't use bias" as No on the
/// kinds still waiting (CAL-FR-22); a pin or the user's choice stays.
pub(super) async fn camera_defaults(conn: &mut SqliteConnection, session_id: Uuid) -> Result<()> {
    let Some(camera) = load_session_camera(conn, session_id).await? else { return Ok(()) };
    let calibration = read_calibration(conn, session_id).await?;
    let at = now()?;
    for kind in [InputKind::Dark, InputKind::Bias] {
        if let Some(state) = camera_default(&camera, kind, calibration.kind(kind)) {
            write_kind(conn, session_id, kind, &state, &at).await?;
        }
    }
    Ok(())
}

/// The No a camera default gives a waiting kind.
pub(super) fn camera_default(
    camera: &Camera,
    kind: InputKind,
    current: &PinState,
) -> Option<PinState> {
    let declined = match kind {
        InputKind::Dark => camera.no_darks,
        InputKind::Bias => camera.no_bias,
        InputKind::Flat => false,
    };
    (declined && waiting(current))
        .then_some(PinState::Declined { origin: DeclineOrigin::CameraDefault })
}

/// Unresolved or only suggested: what matching may fill.
pub(super) const fn waiting(state: &PinState) -> bool {
    matches!(state, PinState::Unresolved | PinState::Suggested { .. })
}

// ── Matching ─────────────────────────────────────────────────────────────────

/// The current sessions whose matching is pending, in id order. A session an
/// import holds is matched only by that import's worker (`writable`), though
/// its frames are hashed beforehand like any other's.
pub(super) async fn pending_sessions(
    conn: &mut SqliteConnection,
    writable: bool,
) -> Result<Vec<Uuid>> {
    let held = if writable {
        " AND session_id NOT IN (SELECT session_id FROM session_holds \
         WHERE op_id IS NOT (SELECT op_id FROM session_hold_owner WHERE id = 1))"
    } else {
        ""
    };
    let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT session_id FROM session_calibration WHERE matching_pending = 1{held} \
         ORDER BY session_id"
    )))
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

/// What matching reads once per pass.
pub(super) struct Facts {
    pub(super) settings: WorkflowSettings,
    pub(super) cameras: Vec<Camera>,
    pub(super) inputs: Vec<SessionInput>,
}

impl Facts {
    pub(super) async fn read<R: CalibrationRules + ?Sized>(
        conn: &mut SqliteConnection,
        rules: &R,
        digests: &Digests,
        checked: &MasterChecks,
    ) -> Result<Self> {
        let (settings, _) = read_workflow_settings(conn).await?;
        let cameras = load_cameras(conn).await?;
        let inputs = session_inputs(conn, rules, &cameras, digests, checked).await?;
        Ok(Self { settings, cameras, inputs })
    }
}

/// The new state of every waiting kind of one pending session, or `None`
/// when the session is superseded or no longer a light session.
pub(super) async fn planned<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    facts: &Facts,
    session_id: Uuid,
) -> Result<Option<Vec<(InputKind, PinState)>>> {
    if load_session_row(conn, session_id).await?.superseded_by.is_some() {
        return Ok(None);
    }
    let Some(light) = session_light(conn, session_id, &facts.cameras).await? else {
        return Ok(None);
    };
    let calibration = read_calibration(conn, session_id).await?;
    let camera = load_session_camera(conn, session_id).await?;
    let mut states = Vec::new();
    for kind in KINDS {
        let current = calibration.kind(kind);
        if !waiting(current) {
            continue;
        }
        let state = match camera.as_ref().and_then(|camera| camera_default(camera, kind, current)) {
            Some(declined) => declined,
            None => rules.match_session(kind, &light, &facts.inputs, &facts.settings).state(),
        };
        if state != *current {
            states.push((kind, state));
        }
    }
    Ok(Some(states))
}

/// One frame to hash: its asset, location root, path and recorded observation.
pub(super) struct FrameWork {
    pub(super) asset_id: Uuid,
    pub(super) root: SourceRoot,
    pub(super) relative: PathBuf,
    pub(super) fingerprint: ObservationFingerprint,
}

/// The frames the pending sessions' new pins and suggestions bind that have
/// no recorded digest.
pub(super) async fn unhashed_work<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    checked: &MasterChecks,
) -> Result<Vec<FrameWork>> {
    let pending = pending_sessions(conn, false).await?;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let facts = Facts::read(conn, rules, &Digests::new(), checked).await?;
    let mut work = Vec::new();
    let mut seen = BTreeSet::new();
    for session_id in pending {
        let Some(states) = planned(conn, rules, &facts, session_id).await? else { continue };
        for target in states.iter().filter_map(|(_, state)| state.target()) {
            for frame in frames_to_hash(conn, target).await? {
                if seen.insert(frame.asset_id) {
                    work.push(frame);
                }
            }
        }
    }
    Ok(work)
}

/// A target's raw-set frames with no digest yet.
pub(super) async fn frames_to_hash(
    conn: &mut SqliteConnection,
    target: &PinTarget,
) -> Result<Vec<FrameWork>> {
    let ids: BTreeSet<Uuid> = target
        .files
        .iter()
        .filter(|file| file.sha256.is_empty())
        .filter_map(|file| file.asset_id)
        .collect();
    let mut work = Vec::with_capacity(ids.len());
    for asset in load_assets(conn, &ids).await? {
        let location = load_location(conn, asset.location_id).await?;
        work.push(FrameWork {
            asset_id: asset.id,
            relative: asset.relative_path.relative_path()?,
            root: SourceRoot::new(location)?,
            fingerprint: asset.fingerprint,
        });
    }
    Ok(work)
}

/// Every file session `session_id` pins whose available copy [`pin_matches`]
/// can only judge by its bytes: its observation drifted from the pin's and
/// carries no digest. With each, the observation revision it was read at, so
/// a digest is never recorded on a newer observation.
pub(super) async fn drifted_unhashed_work(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<(FrameWork, Revision)>> {
    let mut work = Vec::new();
    let mut seen = BTreeSet::new();
    let calibration = read_calibration(conn, session_id).await?;
    for kind in KINDS {
        let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
        let copies: Vec<(Asset, &PinnedFile)> = match target.input {
            InputRef::RawSet { .. } => {
                let ids: BTreeSet<Uuid> =
                    target.files.iter().filter_map(|file| file.asset_id).collect();
                let mut assets: HashMap<Uuid, Asset> = load_assets(conn, &ids)
                    .await?
                    .into_iter()
                    .map(|asset| (asset.id, asset))
                    .collect();
                target
                    .files
                    .iter()
                    .filter_map(|file| {
                        file.asset_id.and_then(|id| assets.remove(&id)).map(|a| (a, file))
                    })
                    .collect()
            }
            InputRef::Master { master_id, .. } => {
                match (master_copy(conn, master_id).await?, target.files.first()) {
                    (Some((_, Some(asset))), Some(file)) => vec![(asset, file)],
                    _ => Vec::new(),
                }
            }
        };
        for (asset, file) in copies {
            let mut needs_bytes = false;
            pin_matches(file, &asset.fingerprint, || {
                needs_bytes = true;
                None
            });
            if asset.availability != Availability::Available
                || !needs_bytes
                || !seen.insert(asset.id)
            {
                continue;
            }
            let location = load_location(conn, asset.location_id).await?;
            let revision = asset.observation_revision;
            work.push((
                FrameWork {
                    asset_id: asset.id,
                    relative: asset.relative_path.relative_path()?,
                    root: SourceRoot::new(location)?,
                    fingerprint: asset.fingerprint,
                },
                revision,
            ));
        }
    }
    Ok(work)
}

/// Record `sha256`, hashed from the observation `hashed` at `revision`, on
/// asset `asset_id`, unless a scan observed it again since or it already
/// carries a digest.
pub(super) async fn record_drift_digest(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    revision: Revision,
    hashed: &ObservationFingerprint,
    sha256: String,
) -> Result<()> {
    let Some(asset) = load_assets(conn, &BTreeSet::from([asset_id])).await?.into_iter().next()
    else {
        return Ok(());
    };
    if asset.fingerprint.content_sha256.is_some()
        || asset.observation_revision != revision
        || !fingerprint_matches(&asset.fingerprint, hashed)
    {
        return Ok(());
    }
    let mut fingerprint = asset.fingerprint;
    fingerprint.content_sha256 = Some(sha256);
    sqlx::query("UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 WHERE id = ?3")
        .bind(to_json(&fingerprint)?)
        .bind(now()?)
        .bind(asset_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// One adopted master's library copy to rehash: its location root and
/// path, its adoption digest and, once a scan indexed it, its asset.
pub(super) struct MasterCopy {
    pub(super) master_id: Uuid,
    pub(super) adopted: String,
    pub(super) root: SourceRoot,
    pub(super) relative: PathBuf,
    pub(super) indexed: Option<IndexedCopy>,
}

/// An indexed copy's asset and the observation it was recorded at.
pub(super) struct IndexedCopy {
    pub(super) asset_id: Uuid,
    pub(super) fingerprint: ObservationFingerprint,
    pub(super) revision: Revision,
}

/// What a rehash found at a master's copy.
pub(super) enum CopyRead {
    /// The location is live and the file is gone.
    Missing,
    /// The digest of the bytes there now, and whether they were read as the
    /// indexed copy's recorded observation.
    Hashed(String, bool),
    /// The location or file couldn't be read.
    Unread,
}

/// Each adopted master in an Active location, indexed or not, with the
/// copy's Available asset when a scan recorded one at its path.
pub(super) async fn master_copy_work(conn: &mut SqliteConnection) -> Result<Vec<MasterCopy>> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT m.id, m.content_sha256, (SELECT a.id FROM assets a \
         WHERE a.location_id = m.location_id AND a.path_key = m.path_key \
         AND a.availability = 'available') FROM adopted_masters m \
         JOIN locations l ON l.id = m.location_id WHERE l.lifecycle = 'active' ORDER BY m.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut work = Vec::with_capacity(rows.len());
    for (master_id, adopted, asset_id) in rows {
        let master = load_master(conn, parse_uuid(&master_id)?).await?;
        let indexed = match asset_id {
            Some(id) => {
                let ids = BTreeSet::from([parse_uuid(&id)?]);
                load_assets(conn, &ids).await?.into_iter().next().map(|asset| IndexedCopy {
                    asset_id: asset.id,
                    revision: asset.observation_revision,
                    fingerprint: asset.fingerprint,
                })
            }
            None => None,
        };
        let location = load_location(conn, master.location_id).await?;
        work.push(MasterCopy {
            master_id: master.id,
            adopted,
            relative: master.relative_path.relative_path()?,
            root: SourceRoot::new(location)?,
            indexed,
        });
    }
    Ok(work)
}

/// Rehash one master's copy: against its recorded observation while an
/// indexed copy still shows it, else as the file is now.
pub(super) fn check_copy<P: SourceProbe>(copy: &MasterCopy, probe: &P) -> CopyRead {
    let missing = |error: &LibraryError| error.code() == LibraryErrorCode::NotFound;
    if copy.root.verify(probe).is_err() {
        return CopyRead::Unread;
    }
    let observed = match probe.fingerprint(&copy.root.path.join(&copy.relative)) {
        Ok(observed) => observed,
        Err(error) if missing(&error) => return CopyRead::Missing,
        Err(_) => return CopyRead::Unread,
    };
    let (recorded, as_recorded) = match &copy.indexed {
        Some(indexed) if fingerprint_matches(&indexed.fingerprint, &observed) => {
            (&indexed.fingerprint, true)
        }
        _ => (&observed, false),
    };
    match hash_recorded(&copy.root, &copy.relative, recorded, probe) {
        Ok(sha256) => CopyRead::Hashed(sha256, as_recorded),
        Err(error) if missing(&error) => CopyRead::Missing,
        Err(_) => CopyRead::Unread,
    }
}

/// Record `sha256`, hashed from the indexed copy's recorded observation, on
/// its asset when it differs from the digest the asset carries, unless a
/// scan observed it again since. Bytes back at the `adopted` digest match
/// the master again: waiting sessions are marked for matching (CAL-AC-10).
pub(super) async fn record_master_digest(
    conn: &mut SqliteConnection,
    indexed: &IndexedCopy,
    sha256: String,
    adopted: &str,
) -> Result<()> {
    let IndexedCopy { asset_id, fingerprint: hashed, revision } = indexed;
    let Some(asset) = load_assets(conn, &BTreeSet::from([*asset_id])).await?.into_iter().next()
    else {
        return Ok(());
    };
    if asset.observation_revision != *revision
        || !fingerprint_matches(&asset.fingerprint, hashed)
        || asset.fingerprint.content_sha256.as_deref() == Some(sha256.as_str())
    {
        return Ok(());
    }
    let restored = sha256 == adopted;
    let mut fingerprint = asset.fingerprint;
    fingerprint.content_sha256 = Some(sha256);
    sqlx::query("UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 WHERE id = ?3")
        .bind(to_json(&fingerprint)?)
        .bind(now()?)
        .bind(asset_id.to_string())
        .execute(&mut *conn)
        .await?;
    if restored {
        calibration_arrived(conn).await?;
    }
    Ok(())
}

/// Record an indexed copy the rehash found gone from its live location as
/// Missing, as a complete scan would, unless a scan observed it again since.
pub(super) async fn record_master_missing(
    conn: &mut SqliteConnection,
    indexed: &IndexedCopy,
) -> Result<()> {
    sqlx::query(
        "UPDATE assets SET availability = 'missing', verification_pending = 0 \
         WHERE id = ?1 AND observation_revision = ?2 AND availability = 'available'",
    )
    .bind(indexed.asset_id.to_string())
    .bind(crate::db_revision(indexed.revision)?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The sessions and kinds a suggestion of an adopted master whose copy is
/// missing or drifted still waits on.
pub(super) async fn stale_master_suggestions(
    conn: &mut SqliteConnection,
    checked: &MasterChecks,
) -> Result<Vec<(Uuid, InputKind, Uuid)>> {
    let unusable = inventory::copy_states(conn, checked).await?;
    if unusable.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT session_id, kind, input_master_id FROM session_calibration_kinds \
         WHERE state = 'suggested' AND input_master_id IS NOT NULL ORDER BY session_id, kind",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut stale = Vec::new();
    for (session_id, kind, master_id) in rows {
        let master_id = parse_uuid(&master_id)?;
        if unusable.contains_key(&master_id) {
            stale.push((parse_uuid(&session_id)?, from_text(&kind)?, master_id));
        }
    }
    Ok(stale)
}

/// Withdraw the `stale` suggestions that still offer an unusable master:
/// each kind waits again and its session is matched again.
pub(super) async fn withdraw_suggestions(
    conn: &mut SqliteConnection,
    stale: &[(Uuid, InputKind, Uuid)],
    checked: &MasterChecks,
) -> Result<()> {
    let current = stale_master_suggestions(conn, checked).await?;
    let at = now()?;
    for (session_id, kind, master_id) in stale {
        if !current.contains(&(*session_id, *kind, *master_id)) {
            continue;
        }
        write_kind(conn, *session_id, *kind, &PinState::Unresolved, &at).await?;
        sqlx::query(
            "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
             WHERE session_id = ?1",
        )
        .bind(session_id.to_string())
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Hash each frame against its recorded observation, outside the writer. A
/// frame that can't be read, or that changed, is left out.
pub(super) async fn hash_frames<P: SourceProbe>(
    work: Vec<FrameWork>,
    probe: std::sync::Arc<P>,
) -> Result<Digests> {
    if work.is_empty() {
        return Ok(Digests::new());
    }
    blocking(move || {
        let probe = &*probe;
        let mut roots: BTreeMap<Uuid, bool> = BTreeMap::new();
        let mut digests = Digests::new();
        for frame in work {
            let verified = *roots
                .entry(frame.root.location.id)
                .or_insert_with(|| frame.root.verify(probe).is_ok());
            if !verified {
                continue;
            }
            if let Ok(sha256) =
                current_digest(&frame.root, &frame.relative, &frame.fingerprint, probe)
            {
                digests.insert(frame.asset_id, (sha256, frame.fingerprint));
            }
        }
        Ok(digests)
    })
    .await
}

/// Match and write every pending session in the writer's transaction. A
/// kind whose match still lacks a digest is not written and keeps its
/// session pending.
pub(super) async fn reconcile<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    digests: &Digests,
    checked: &MasterChecks,
) -> Result<Vec<Uuid>> {
    let pending = pending_sessions(conn, true).await?;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let facts = Facts::read(conn, rules, digests, checked).await?;
    let at = now()?;
    let mut matched = Vec::new();
    for session_id in pending {
        let mut complete = true;
        if let Some(states) = planned(conn, rules, &facts, session_id).await? {
            for (kind, state) in states {
                if state.target().is_some_and(|target| !hashed(target)) {
                    complete = false;
                    continue;
                }
                if let Some(target) = state.target() {
                    record_digests(conn, target, &at).await?;
                }
                write_kind(conn, session_id, kind, &state, &at).await?;
            }
            matched.push(session_id);
        }
        if complete {
            sqlx::query(
                "UPDATE session_calibration SET matching_pending = 0, updated_at = ?2 \
                 WHERE session_id = ?1",
            )
            .bind(session_id.to_string())
            .bind(&at)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(matched)
}

/// Every file of the target carries its digest.
pub(super) fn hashed(target: &PinTarget) -> bool {
    target.files.iter().all(|file| !file.sha256.is_empty())
}

/// Record the digests matching hashed on the raw-set frames a target binds,
/// as a verification records them (D19).
pub(super) async fn record_digests(
    conn: &mut SqliteConnection,
    target: &PinTarget,
    at: &str,
) -> Result<()> {
    for file in &target.files {
        let Some(asset_id) = file.asset_id else { continue };
        sqlx::query(
            "UPDATE assets SET fingerprint = ?1, last_verified_at = ?2 \
             WHERE id = ?3 AND json_extract(fingerprint, '$.contentSha256') IS NULL",
        )
        .bind(to_json(&file.fingerprint)?)
        .bind(at)
        .bind(asset_id.to_string())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Whether the last rehash read the master's copy as the adopted bytes of a
/// regular file. Every path that pins or suggests a master requires it.
pub(super) fn master_verified(checked: &MasterChecks, master_id: Uuid) -> bool {
    checked.get(&master_id) == Some(&CopyCheck::Verified)
}

/// Refuse an adopted master whose library copy is missing or drifted
/// (CAL-FR-08), or that the last rehash did not read as the adopted bytes of
/// a regular file; a raw set passes.
pub(super) async fn require_usable_master(
    conn: &mut SqliteConnection,
    input: &InputRef,
    checked: &MasterChecks,
) -> Result<()> {
    let InputRef::Master { master_id, .. } = *input else { return Ok(()) };
    if camera_conflict(conn, master_id).await? {
        return Err(refused(
            MasterRefusalReason::CameraConflict,
            master_id,
            format!(
                "the records of the bytes of {} chose different cameras; name the camera",
                input_label(input)
            ),
        ));
    }
    let problem = match inventory::copy_states(conn, checked).await?.get(&master_id) {
        Some(CopyCheck::Missing) => "is missing",
        Some(CopyCheck::Drifted) => "holds other bytes than it was adopted with",
        _ if master_verified(checked, master_id) => return Ok(()),
        _ => "could not be read as a file",
    };
    Err(LibraryError::InvalidInput(format!("the library copy of {} {problem}", input_label(input))))
}

/// Whether the cautions the user reviewed are the input's cautions now, in
/// full: any caution added, removed or changed, a ranking tie included, is a
/// difference. Order is not.
pub(super) fn same_cautions(reviewed: &[MatchCaution], now: &[MatchCaution]) -> bool {
    let mut left: Vec<&MatchCaution> = now.iter().collect();
    reviewed.len() == now.len()
        && reviewed.iter().all(|caution| {
            left.iter().position(|other| *other == caution).map(|at| left.swap_remove(at)).is_some()
        })
}

/// The offer a reassignment writes: `input` as the session's ranking offers
/// it among every input of its kind, so its cautions include a tie; refused
/// when a hard check fails or its master's copy is missing or drifted.
pub(super) async fn reassigned<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    session_id: Uuid,
    kind: InputKind,
    input: InputRef,
    digests: &Digests,
    checked: &MasterChecks,
) -> Result<MatchOffer> {
    load_session_row(conn, session_id).await?;
    require_usable_master(conn, &input, checked).await?;
    let facts = Facts::read(conn, rules, digests, checked).await?;
    let candidate = facts
        .inputs
        .iter()
        .find(|candidate| candidate.input.id() == input.id())
        .ok_or_else(|| LibraryError::NotFound(format!("calibration input {}", input.id())))?;
    if candidate.input != input {
        return Err(LibraryError::Conflict {
            id: input.id(),
            current: candidate.input.revision(),
            successors: Vec::new(),
        });
    }
    if candidate.kind != kind {
        return Err(LibraryError::InvalidInput(format!(
            "{} holds {} frames, not {}",
            input_label(&input),
            candidate.kind.as_str(),
            kind.as_str()
        )));
    }
    let light = session_light(conn, session_id, &facts.cameras).await?.ok_or_else(|| {
        LibraryError::InvalidInput(format!("session {session_id} is not a light session"))
    })?;
    let offered = rules.match_session(kind, &light, &facts.inputs, &facts.settings);
    offered.offers.into_iter().find(|offer| offer.target.input == input).ok_or_else(|| {
        LibraryError::InvalidInput(format!(
            "{} fails a hard {} check for session {session_id}",
            input_label(&input),
            kind.as_str()
        ))
    })
}
