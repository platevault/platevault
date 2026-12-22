// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Writes ───────────────────────────────────────────────────────────────────

/// One session's No for `kind` at the generation the user saw; its
/// calibration afterwards. A kind already declined by the user is left as is.
pub(super) async fn decline_kind(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    expected: Revision,
    kind: InputKind,
    at: &str,
    write: SessionWrite<'_>,
) -> Result<SessionCalibration> {
    let state = PinState::Declined { origin: DeclineOrigin::User };
    let calibration = require_generation(conn, session_id, expected, write).await?;
    if *calibration.kind(kind) != state {
        write_kind(conn, session_id, kind, &state, at).await?;
    }
    read_calibration(conn, session_id).await
}

/// The session's calibration when its generation is `expected`, past the
/// session guard for `write` ([`crate::import::guard_session_write`]).
pub(super) async fn require_generation(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    expected: Revision,
    write: SessionWrite<'_>,
) -> Result<SessionCalibration> {
    let row = load_session_row(conn, session_id).await?;
    let calibration = read_calibration(conn, session_id).await?;
    if row.superseded_by.is_some() {
        return Err(LibraryError::Conflict {
            id: session_id,
            current: calibration.generation,
            successors: successors_of(conn, &row).await?,
        });
    }
    if calibration.generation == 0 {
        return Err(LibraryError::InvalidInput(format!(
            "session {session_id} is not a light session with calibration"
        )));
    }
    if calibration.generation != expected {
        return Err(LibraryError::Conflict {
            id: session_id,
            current: calibration.generation,
            successors: Vec::new(),
        });
    }
    crate::import::guard_session_write(conn, session_id, write).await?;
    Ok(calibration)
}

/// Write one kind's state; the schema advances the session's generation.
pub(super) async fn write_kind(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: InputKind,
    state: &PinState,
    at: &str,
) -> Result<()> {
    write_kind_as(conn, session_id, kind, state, at, "system").await
}

/// `write_kind` for a change `actor` ("user" or "system") made. The
/// schema's trigger records a pin change in the session's calibration history
/// with the actor named in `session_calibration_actor` (J11 S6).
pub(super) async fn write_kind_as(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: InputKind,
    state: &PinState,
    at: &str,
    actor: &str,
) -> Result<()> {
    if let Some(target) = state.target() {
        target.validate()?;
    }
    let (raw_set, master, input_revision) = match state.target().map(|target| target.input) {
        Some(InputRef::RawSet { session_id, grouping_revision }) => {
            (Some(session_id.to_string()), None, Some(crate::db_revision(grouping_revision)?))
        }
        Some(InputRef::Master { master_id, revision }) => {
            (None, Some(master_id.to_string()), Some(crate::db_revision(revision)?))
        }
        None => (None, None, None),
    };
    sqlx::query("INSERT OR REPLACE INTO session_calibration_actor (id, actor) VALUES (1, ?1)")
        .bind(actor)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = ?3, input_session_id = ?4, \
         input_master_id = ?5, input_revision = ?6, pin = ?7, decided_at = ?8 \
         WHERE session_id = ?1 AND kind = ?2",
    )
    .bind(session_id.to_string())
    .bind(to_text(&kind)?)
    .bind(state.name())
    .bind(raw_set)
    .bind(master)
    .bind(input_revision)
    .bind(to_json(state)?)
    .bind(at)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM session_calibration_actor").execute(&mut *conn).await?;
    sqlx::query("UPDATE session_calibration SET updated_at = ?2 WHERE session_id = ?1")
        .bind(session_id.to_string())
        .bind(at)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ── Health and the queue ─────────────────────────────────────────────────────

/// Whether a pin's files still hold what it recorded, from the catalog's
/// latest observation of them (D-W113): a file the catalog records as
/// missing, trashed or retired, or a pinned master gone from the library, is
/// missing; one whose observation or digest differs is changed. An offline
/// file makes no claim; Apply re-reads every file it places. This is the one
/// statement of a pin's health for Needs calibration, session details and
/// admission.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn pin_health(conn: &mut SqliteConnection, target: &PinTarget) -> Result<PinHealth> {
    Ok(pin_observation(conn, target).await?.0)
}

/// A pin's health and whether any of its files sits on an offline drive.
/// Offline is carried apart from health: an offline file makes no claim on
/// integrity, so a pin that reads intact can still be offline.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn pin_observation(
    conn: &mut SqliteConnection,
    target: &PinTarget,
) -> Result<(PinHealth, bool)> {
    // The locations the pin's files live on, read now: a drive unplugged
    // before any scan indexed a file is still offline (an adopted master's
    // copy has no asset until its location is rescanned).
    let mut locations: BTreeSet<Uuid> = BTreeSet::new();
    let observed: Vec<(Option<Asset>, &PinnedFile)> = match target.input {
        InputRef::RawSet { .. } => {
            let ids: BTreeSet<Uuid> =
                target.files.iter().filter_map(|file| file.asset_id).collect();
            let mut assets: HashMap<Uuid, Asset> =
                load_assets(conn, &ids).await?.into_iter().map(|asset| (asset.id, asset)).collect();
            target
                .files
                .iter()
                .map(|file| (file.asset_id.and_then(|id| assets.remove(&id)), file))
                .collect()
        }
        InputRef::Master { master_id, .. } => {
            let Some((location_id, copy)) = master_copy(conn, master_id).await? else {
                return Ok((PinHealth::Missing, false));
            };
            locations.insert(location_id);
            let Some(file) = target.files.first() else { return Ok((PinHealth::Missing, false)) };
            match copy {
                Some(asset) => vec![(Some(asset), file)],
                None => Vec::new(),
            }
        }
    };
    locations
        .extend(observed.iter().filter_map(|(asset, _)| asset.as_ref()).map(|a| a.location_id));
    let (health, mut offline) = judge_pin(observed);
    for location_id in locations {
        if offline {
            break;
        }
        offline = load_location(conn, location_id).await?.availability == Availability::Offline;
    }
    Ok((health, offline))
}

/// A pin's health from each pinned file's observed copy, and whether any of
/// those copies is offline.
pub(super) fn judge_pin(observed: Vec<(Option<Asset>, &PinnedFile)>) -> (PinHealth, bool) {
    let mut health = PinHealth::Intact;
    let mut offline = false;
    for (asset, file) in observed {
        if let Some(asset) = &asset {
            offline |= asset.availability == Availability::Offline;
        }
        let file_health = match asset {
            None => PinHealth::Missing,
            Some(asset) => match asset.availability {
                Availability::Missing | Availability::Trashed | Availability::Retired => {
                    PinHealth::Missing
                }
                Availability::Offline
                | Availability::Unreadable
                | Availability::IdentityConflict => PinHealth::Intact,
                Availability::Available if pin_matches(file, &asset.fingerprint, || None) => {
                    PinHealth::Intact
                }
                Availability::Available => PinHealth::Changed,
            },
        };
        health = match (health, file_health) {
            (PinHealth::Missing, _) | (_, PinHealth::Missing) => PinHealth::Missing,
            (PinHealth::Changed, _) | (_, PinHealth::Changed) => PinHealth::Changed,
            (PinHealth::Intact, PinHealth::Intact) => PinHealth::Intact,
        };
    }
    (health, offline)
}

/// [`session_needs`] for each listed session, reading the calibration
/// records, the pinned raw-set copies and each pinned master once for all of
/// them.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn sessions_needs(
    conn: &mut SqliteConnection,
    session_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<CalibrationNeed>>> {
    let calibrations = crate::admission::read_calibrations(conn, session_ids).await?;
    let pins = || {
        calibrations.values().flat_map(|calibration| {
            KINDS.into_iter().filter_map(move |kind| match calibration.kind(kind) {
                PinState::Pinned { target, .. } => Some(target),
                _ => None,
            })
        })
    };
    let mut raw_ids = BTreeSet::new();
    let mut masters = BTreeSet::new();
    for target in pins() {
        match target.input {
            InputRef::RawSet { .. } => {
                raw_ids.extend(target.files.iter().filter_map(|file| file.asset_id));
            }
            InputRef::Master { master_id, .. } => {
                masters.insert(master_id);
            }
        }
    }
    let assets: HashMap<Uuid, Asset> =
        load_assets(conn, &raw_ids).await?.into_iter().map(|asset| (asset.id, asset)).collect();
    let mut copies = HashMap::with_capacity(masters.len());
    for master_id in masters {
        copies.insert(master_id, master_copy(conn, master_id).await?);
    }
    let health_of = |target: &PinTarget| match target.input {
        InputRef::RawSet { .. } => {
            judge_pin(
                target
                    .files
                    .iter()
                    .map(|file| (file.asset_id.and_then(|id| assets.get(&id).cloned()), file))
                    .collect(),
            )
            .0
        }
        InputRef::Master { master_id, .. } => {
            match (copies.get(&master_id), target.files.first()) {
                (None | Some(None), _) | (_, None) => PinHealth::Missing,
                (Some(Some((_, Some(asset)))), Some(file)) => {
                    judge_pin(vec![(Some(asset.clone()), file)]).0
                }
                (Some(Some((_, None))), Some(_)) => PinHealth::Intact,
            }
        }
    };
    let mut needs = HashMap::with_capacity(calibrations.len());
    for (id, calibration) in &calibrations {
        let mut health = CalibrationHealth::INTACT;
        for kind in KINDS {
            let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
            let observed = health_of(target);
            match kind {
                InputKind::Bias => health.bias = observed,
                InputKind::Dark => health.dark = observed,
                InputKind::Flat => health.flat = observed,
            }
        }
        needs.insert(*id, calibration.needs(|kind| health.kind(kind)));
    }
    Ok(needs)
}

/// A pinned master's location and its library copy as a scan last observed
/// it: `None` when the master left the library, a `None` copy while no scan
/// indexed it.
pub(super) async fn master_copy(
    conn: &mut SqliteConnection,
    master_id: Uuid,
) -> Result<Option<(Uuid, Option<Asset>)>> {
    let row = sqlx::query("SELECT location_id, path_key FROM adopted_masters WHERE id = ?1")
        .bind(master_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else { return Ok(None) };
    let location: String = row.try_get("location_id")?;
    let location_id = parse_uuid(&location)?;
    let asset: Option<String> = sqlx::query_scalar(
        "SELECT id FROM assets WHERE location_id = ?1 AND path_key = ?2 \
         ORDER BY availability = 'available' DESC, last_observed_at DESC LIMIT 1",
    )
    .bind(location)
    .bind(row.try_get::<Vec<u8>, _>("path_key")?)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(asset) = asset else { return Ok(Some((location_id, None))) };
    let ids = BTreeSet::from([parse_uuid(&asset)?]);
    Ok(Some((location_id, load_assets(conn, &ids).await?.into_iter().next())))
}

/// Each pinned kind's health and the pinned kinds with a file on an offline
/// drive, in kind order, both from one observation per pin, so a scan that
/// commits between two reads cannot pair one pin's health with another
/// state's offline flag.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn read_observations(
    conn: &mut SqliteConnection,
    calibration: &SessionCalibration,
) -> Result<(CalibrationHealth, Vec<InputKind>)> {
    let mut health = CalibrationHealth::INTACT;
    let mut offline = Vec::new();
    for kind in KINDS {
        let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
        let (observed, is_offline) = pin_observation(conn, target).await?;
        match kind {
            InputKind::Bias => health.bias = observed,
            InputKind::Dark => health.dark = observed,
            InputKind::Flat => health.flat = observed,
        }
        if is_offline {
            offline.push(kind);
        }
    }
    Ok((health, offline))
}

/// Each pinned kind's health.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn read_health(
    conn: &mut SqliteConnection,
    calibration: &SessionCalibration,
) -> Result<CalibrationHealth> {
    let mut health = CalibrationHealth::INTACT;
    for kind in KINDS {
        let PinState::Pinned { target, .. } = calibration.kind(kind) else { continue };
        let observed = pin_health(conn, target).await?;
        match kind {
            InputKind::Bias => health.bias = observed,
            InputKind::Dark => health.dark = observed,
            InputKind::Flat => health.flat = observed,
        }
    }
    Ok(health)
}

/// The Needs calibration queue over `listed`, in their order: each session
/// with a need. The one definition of "needs calibration" that the queue,
/// the Sessions filter's count and the issues read.
pub async fn calibration_queue(
    conn: &mut SqliteConnection,
    listed: &[Uuid],
) -> Result<Vec<SessionNeeds>> {
    let mut queue = Vec::new();
    for &session_id in listed {
        let needs = session_needs(conn, session_id).await?;
        if !needs.is_empty() {
            queue.push(SessionNeeds { session_id, needs });
        }
    }
    Ok(queue)
}

/// Why a listed session waits in Needs calibration: a session with no
/// record reads every kind unresolved.
pub async fn session_needs(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<CalibrationNeed>> {
    let calibration = crate::admission::shown_calibration(conn, session_id).await?;
    let health = read_health(conn, &calibration).await?;
    Ok(calibration.needs(|kind| health.kind(kind)))
}
