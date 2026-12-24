// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Test hooks ───────────────────────────────────────────────────────────────

/// Test hook: hold one session's `confirm_calibration` after it read the
/// master checks and before it takes the writer, so a test can rehash the
/// masters inside that window.
#[cfg(feature = "test-counters")]
pub(super) mod pause {
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    type Pause = (Uuid, oneshot::Sender<()>, oneshot::Receiver<()>);
    static PAUSE: Mutex<Option<Pause>> = Mutex::new(None);

    pub(super) fn arm(session: Uuid) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, reached_rx) = oneshot::channel();
        let (resume, resume_rx) = oneshot::channel();
        *PAUSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((session, reached, resume_rx));
        (reached_rx, resume)
    }

    pub(in super::super) async fn before_confirm_write(session: Uuid) {
        let armed = {
            let mut slot = PAUSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match slot.take() {
                Some((id, reached, resume)) if id == session => Some((reached, resume)),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        if let Some((reached, resume)) = armed {
            let _ = reached.send(());
            let _ = resume.await;
        }
    }
}

#[cfg(feature = "test-counters")]
impl Catalog {
    /// Arm the pause for session `id`'s next Confirm. The first receiver
    /// fires once it read the master checks; Confirm resumes when the sender
    /// is used or dropped.
    #[must_use]
    pub fn pause_confirm_write_for_test(
        id: Uuid,
    ) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Sender<()>) {
        pause::arm(id)
    }
}

// ── Facts ────────────────────────────────────────────────────────────────────

/// The calendar date of a capture key's night.
pub(super) fn key_night(key: &CaptureKey) -> Option<Date> {
    Date::parse(night_of(key)?.split('@').next()?, DATE).ok()
}

/// The date part of a header date such as DATE-OBS.
pub(in super::super) fn header_date(text: Option<&str>) -> Option<Date> {
    Date::parse(text?.get(..10)?, DATE).ok()
}

/// A header date-time such as DATE-OBS as UTC seconds since the epoch; the
/// fraction and a zone suffix are dropped. `None` for a date alone.
// shortcut: a zone-less stamp is read as UTC; upgrade if local-time stamps matter.
pub(in super::super) fn header_instant(text: Option<&str>) -> Option<i64> {
    let stamp = time::PrimitiveDateTime::parse(text?.trim().get(..19)?, DATE_TIME).ok()?;
    Some(stamp.assume_utc().unix_timestamp())
}

/// The earliest recorded DATE-OBS instant among frames.
pub(super) fn earliest_instant<'a>(dates: impl Iterator<Item = Option<&'a str>>) -> Option<i64> {
    dates.filter_map(header_instant).min()
}

/// The camera one side names: a confirmed link, a model link while its model
/// still names one camera, else the one camera of the header model.
pub(super) fn match_camera(
    cameras: &[Camera],
    link: Option<CameraLink>,
    model: Option<&str>,
) -> MatchCamera {
    let by_model =
        |model: Option<&str>| match model.map(|model| Camera::resolve_model(cameras, model)) {
            Some(CameraResolution::Model { camera_id }) => MatchCamera::Known { camera_id },
            Some(CameraResolution::Choose { .. }) => MatchCamera::Ambiguous,
            Some(CameraResolution::Unknown) | None => MatchCamera::Unlinked,
        };
    match link {
        Some(CameraLink { camera_id, basis: CameraBasis::Confirmed }) => {
            MatchCamera::Known { camera_id }
        }
        Some(CameraLink { camera_id, basis: CameraBasis::Model }) => {
            let model = cameras.iter().find(|camera| camera.id == camera_id).map(|c| &c.model);
            match by_model(model.map(String::as_str)) {
                MatchCamera::Known { camera_id: only } if only == camera_id => {
                    MatchCamera::Known { camera_id }
                }
                _ => MatchCamera::Ambiguous,
            }
        }
        None => by_model(model),
    }
}

/// The camera a raw set's side of a match names: the camera its raw set
/// derives to, never a fresh match of its header model. A set that needs an
/// answer, or one whose header model names a camera it was never linked to,
/// waits for the camera to be named, so no pin is made on it; a model the
/// rigs hold no camera of compares by header.
pub(super) fn raw_set_camera(
    cameras: &[Camera],
    derived: DerivedCamera,
    model: Option<&str>,
) -> MatchCamera {
    match derived {
        DerivedCamera::Link(link) => match_camera(cameras, Some(link), None),
        DerivedCamera::NeedsAnswer => MatchCamera::Ambiguous,
        DerivedCamera::Unset => match match_camera(cameras, None, model) {
            MatchCamera::Unlinked => MatchCamera::Unlinked,
            MatchCamera::Known { .. } | MatchCamera::Ambiguous => MatchCamera::Ambiguous,
        },
    }
}

/// One light session's side of a match; `None` when it is not a light
/// session of known type.
pub(super) async fn session_light(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    cameras: &[Camera],
) -> Result<Option<SessionLight>> {
    let members = current_member_assets(conn, session_id).await?;
    let ids: BTreeSet<Uuid> = members.iter().map(|asset| asset.id).collect();
    let Some(capture) = light_capture(conn, session_id, &ids).await? else { return Ok(None) };
    let row = load_session_row(conn, session_id).await?;
    let rig = match super::super::confirmed_equipment(conn, session_id).await? {
        Some(rig_id) => Some(LightRig {
            rig_id,
            version: load_session_rig_version(conn, session_id).await?,
            versions: load_rig_versions(conn, rig_id).await?,
        }),
        None => None,
    };
    let recorded = rig
        .as_ref()
        .and_then(|rig| rig.version.as_ref())
        .and_then(|version| version.optics.camera_id);
    let model = members.iter().find_map(|asset| asset.effective.camera.clone());
    let camera = match recorded {
        Some(camera_id) => MatchCamera::Known { camera_id },
        None => match_camera(cameras, None, model.as_deref()),
    };
    let rotator_deg = row
        .session
        .framing
        .as_ref()
        .and_then(|framing| framing.rotator_deg)
        .or_else(|| members.iter().find_map(|asset| asset.effective.mechanical_rotation_deg));
    Ok(Some(SessionLight {
        session_id,
        capture,
        night: key_night(&row.session.key),
        captured_at: earliest_instant(members.iter().map(|a| a.effective.date_obs.as_deref())),
        camera,
        rig,
        rotator_deg,
    }))
}

/// Every raw set and adopted master a light session may use. Superseded raw
/// sets, drifted or missing masters, masters whose bytes' records chose
/// different cameras ([`camera_conflict`]) and detected candidates are never
/// inputs. A frame
/// with no recorded digest takes the one matching hashed, if its
/// observation is unchanged, and otherwise an empty digest that keeps a
/// target from being written.
pub(super) async fn session_inputs<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    cameras: &[Camera],
    digests: &Digests,
    checked: &MasterChecks,
) -> Result<Vec<SessionInput>> {
    let mut inputs = Vec::new();
    for listed in Box::pin(inventory::list_inputs(conn, rules, checked)).await? {
        let summary = &listed.summary;
        let missing_master = summary.form == InputForm::Master
            && summary.state.availability == Availability::Missing;
        if summary.state.superseded
            || summary.state.drifted
            || summary.state.hidden
            || missing_master
        {
            continue;
        }
        let Some(input) = summary.input.input() else { continue };
        if let InputRef::Master { master_id, .. } = input {
            if !master_verified(checked, master_id) || camera_conflict(conn, master_id).await? {
                continue;
            }
        }
        let side = match input {
            InputRef::RawSet { session_id, .. } => {
                raw_set_side(conn, session_id, &listed, cameras, digests).await?
            }
            InputRef::Master { master_id, .. } => master_side(conn, master_id, cameras).await?,
        };
        inputs.push(SessionInput {
            input,
            kind: summary.kind,
            capture: summary.evidence.clone(),
            captured: side.captured,
            captured_at: side.captured_at,
            camera: side.camera,
            rig_version_id: side.rig_version_id,
            rotator_deg: side.rotator_deg,
            files: side.files,
            available: summary.state.available(),
        });
    }
    Ok(inputs)
}

/// Whether the records of a master's bytes chose different cameras
/// (`camera_for` is Conflict, astro_plan-00yon). The one check for every
/// path that offers or pins a master: [`session_inputs`] leaves such a
/// master out of the candidate set, so no match, suggestion, auto-assign or
/// better match names it, and [`require_usable_master`] refuses to pin it
/// (`MasterRefused` with `CameraConflict`), and
/// [`crate::admission::shown_calibration`] shows a suggestion of it as
/// unresolved.
pub async fn camera_conflict(conn: &mut SqliteConnection, master_id: Uuid) -> Result<bool> {
    use super::super::adoption::camera::{camera_for, CameraFor};

    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(camera_for(conn, &sha256).await? == CameraFor::Conflict)
}

/// The pinned side of a pin, ranked as recorded, never as the set is now. A
/// raw set's grouping revision can stay while its listing changes (a quality
/// mark), or move on as it grows; either way only the recorded files count as
/// pinned. Kind and rig version are the set's own. Any listing of the pinned
/// set is not a candidate, so a frame it gained is neither pinned nor better.
/// `None` when the pinned input is no longer an input.
pub(super) async fn pinned_side(
    conn: &mut SqliteConnection,
    facts: &Facts,
    target: &PinTarget,
) -> Result<Option<SessionInput>> {
    match target.input {
        InputRef::RawSet { session_id: set_id, .. } => {
            let Some(current) = facts.inputs.iter().find(|input| {
                matches!(input.input, InputRef::RawSet { session_id, .. } if session_id == set_id)
            }) else {
                return Ok(None);
            };
            Ok(Some(recorded_raw_set(conn, set_id, target, current, &facts.cameras).await?))
        }
        InputRef::Master { .. } => {
            Ok(facts.inputs.iter().find(|input| input.input == target.input).cloned())
        }
    }
}

/// What an input side adds to its inventory listing.
pub(super) struct InputSide {
    pub(super) captured: Option<Date>,
    pub(super) captured_at: Option<i64>,
    pub(super) camera: MatchCamera,
    pub(super) rig_version_id: Option<Uuid>,
    pub(super) rotator_deg: Vec<Option<f64>>,
    pub(super) files: Vec<PinnedFile>,
}

/// A raw-set pin as its recorded files make it: their angles, availability,
/// capture evidence and camera, the pin's date and files. Only the kind and
/// rig version, which are the set's own, come from `current`.
pub(super) async fn recorded_raw_set(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    target: &PinTarget,
    current: &SessionInput,
    cameras: &[Camera],
) -> Result<SessionInput> {
    let files = &target.files;
    let ids: BTreeSet<Uuid> = files.iter().filter_map(|file| file.asset_id).collect();
    let assets = load_assets(conn, &ids).await?;
    let available = !files.is_empty()
        && ids.len() == files.len()
        && assets.iter().all(|asset| asset.availability == Availability::Available);
    let model = assets.iter().find_map(|asset| asset.effective.camera.clone());
    let derived = load_derived_camera(conn, session_id).await?;
    let first = files
        .iter()
        .find_map(|file| file.asset_id)
        .and_then(|id| assets.iter().find(|asset| asset.id == id));
    let capture = match first {
        Some(asset) => {
            let row = load_session_row(conn, session_id).await?;
            CaptureEvidence::from_metadata(
                &asset.effective,
                &super::super::corrected_fields(conn, asset.id).await?,
                night_of(&row.session.key).as_deref(),
                super::super::confirmed_equipment(conn, session_id).await?,
            )
        }
        // shortcut: a pin with no recorded asset has no file to read; it ranks
        // as unavailable on the set's evidence. Upgrade if such pins appear.
        None => current.capture.clone(),
    };
    Ok(SessionInput {
        input: target.input,
        kind: current.kind,
        capture,
        captured: target.captured,
        captured_at: earliest_instant(assets.iter().map(|a| a.effective.date_obs.as_deref())),
        camera: raw_set_camera(cameras, derived, model.as_deref()),
        rig_version_id: current.rig_version_id,
        rotator_deg: assets.iter().map(|asset| asset.effective.mechanical_rotation_deg).collect(),
        files: files.clone(),
        available,
    })
}

pub(super) async fn raw_set_side(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    listed: &Listed,
    cameras: &[Camera],
    digests: &Digests,
) -> Result<InputSide> {
    let row = load_session_row(conn, session_id).await?;
    let chosen: BTreeSet<Uuid> = listed
        .members
        .iter()
        .filter_map(|member| {
            member
                .copies
                .iter()
                .find(|copy| copy.availability == Availability::Available)
                .or_else(|| member.copies.first())
                .map(|copy| copy.asset_id)
        })
        .collect();
    let assets = load_assets(conn, &chosen).await?;
    let model = assets.iter().find_map(|asset| asset.effective.camera.clone());
    let derived = load_derived_camera(conn, session_id).await?;
    let files = assets
        .iter()
        .map(|asset| {
            let mut fingerprint = asset.fingerprint.clone();
            if fingerprint.content_sha256.is_none() {
                fingerprint.content_sha256 = digests
                    .get(&asset.id)
                    .filter(|(_, hashed)| fingerprint_matches(&asset.fingerprint, hashed))
                    .map(|(sha256, _)| sha256.clone());
            }
            PinnedFile {
                asset_id: Some(asset.id),
                sha256: fingerprint.content_sha256.clone().unwrap_or_default(),
                fingerprint,
            }
        })
        .collect();
    Ok(InputSide {
        captured: key_night(&row.session.key),
        captured_at: earliest_instant(assets.iter().map(|a| a.effective.date_obs.as_deref())),
        camera: raw_set_camera(cameras, derived, model.as_deref()),
        rig_version_id: load_session_rig_version(conn, session_id).await?.map(|version| version.id),
        rotator_deg: assets.iter().map(|asset| asset.effective.mechanical_rotation_deg).collect(),
        files,
    })
}

pub(super) async fn master_side(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    cameras: &[Camera],
) -> Result<InputSide> {
    let master = load_master(conn, master_id).await?;
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let observed = &master.observed;
    let mut fingerprint = master.fingerprint.clone();
    fingerprint.content_sha256 = Some(sha256.clone());
    Ok(InputSide {
        captured: header_date(observed.date_obs.as_deref())
            .or_else(|| header_date(observed.date_local.as_deref())),
        captured_at: header_instant(observed.date_obs.as_deref()),
        camera: master_camera(conn, master_id, cameras).await?,
        rig_version_id: None,
        rotator_deg: vec![observed.mechanical_rotation_deg],
        files: vec![PinnedFile { asset_id: None, sha256, fingerprint }],
    })
}
