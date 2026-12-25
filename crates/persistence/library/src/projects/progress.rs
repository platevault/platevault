// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// A Project's goal progress, read from one catalog snapshot at the
/// Project's revision, with the suggestions its "captured" counts.
#[derive(Clone, Debug)]
pub struct ProgressBasis {
    pub project_id: Uuid,
    pub revision: Revision,
    /// One row per integration or frame-count goal, in goal order.
    pub goals: Vec<GoalProgress>,
    /// What [`Catalog::project_suggestions`] reads, from the same snapshot.
    pub suggestions: Vec<ProjectSuggestion>,
    /// The Project's subjects at `revision`, with their deadlines (PRJ-FR-23).
    pub subjects: Vec<ProjectSubject>,
}

impl Catalog {
    /// Goal progress of Project `id` (PRJ-FR-04) from one catalog snapshot.
    /// "in project" counts the frames of the Project's own sessions that its
    /// next View places, each content-identical frame once; "captured" adds
    /// its excluded frames and the frames of its suggestions. Each Project
    /// counts its own sessions, so a session two Projects hold counts in
    /// each. A median-FWHM bar reads the latest `method` record valid for the
    /// frame's current bytes (PIX R12). Hashes, measures and writes nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` when the
    /// catalog cannot be read.
    pub async fn project_progress_basis(
        &self,
        id: Uuid,
        method: &MeasurementMethod,
    ) -> Result<ProgressBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = progress_basis(&mut snapshot, id, method).await?;
        snapshot.rollback().await?;
        Ok(basis)
    }
}

/// Where the Project holds a frame: the subject of its session's confirmed
/// Target and its group.
pub(super) struct Holding {
    pub(super) subject_id: Option<Uuid>,
    pub(super) group_id: Uuid,
    /// The next build places it: its inclusion admits its live quality
    /// (VSEL-FR-15), so it counts in project.
    pub(super) counts: bool,
}

/// One content-identical frame: its logical captures (D16) joined by equal
/// SHA-256, with the facts its goals read from its counted copies.
pub(super) struct Frame {
    pub(super) light: Option<bool>,
    pub(super) channel: Option<String>,
    /// The colour kind of the rig confirmed on each session that holds or
    /// suggests the frame; `None` for no confirmed rig, a rig without a kind,
    /// or confirmed rigs that disagree.
    pub(super) session_kinds: Vec<Option<ColorKind>>,
    pub(super) exposure: Option<Microseconds>,
    pub(super) quality: ApplicableQuality,
    /// The median FWHM in arcseconds; `None` without a valid measured value
    /// or the frame's pixel scale.
    pub(super) fwhm_arcsec: Option<f64>,
    /// The subjects whose suggestions hold it.
    pub(super) candidate_of: BTreeSet<Uuid>,
    pub(super) holdings: Vec<Holding>,
}

impl Frame {
    /// Every session that holds or suggests the frame is confirmed on a mono
    /// rig. An unresolved or mixed kind is not mono: the frame keeps counting
    /// as it did before camera-aware matching.
    pub(super) fn is_mono(&self) -> bool {
        !self.session_kinds.is_empty()
            && self.session_kinds.iter().all(|kind| *kind == Some(ColorKind::Mono))
    }
}

/// Trashed copies and copies of retired locations count toward no total.
pub(super) const fn counted(asset: &Asset) -> bool {
    !matches!(asset.availability, Availability::Trashed | Availability::Retired)
}

pub async fn progress_basis(
    conn: &mut SqliteConnection,
    id: Uuid,
    method: &MeasurementMethod,
) -> Result<ProgressBasis> {
    let project = load_project(conn, id).await?;
    let suggested = project_inputs::suggested(conn, id).await?;
    let held = project_inputs::held_captures(conn, id).await?;
    let mut ids: BTreeSet<Uuid> =
        suggested.iter().flat_map(|(candidate, _)| candidate.asset_ids.iter().copied()).collect();
    ids.extend(held.iter().flat_map(|held| held.capture.copies.iter().map(|c| c.asset_id)));
    let assets: Vec<Asset> = load_assets(conn, &ids).await?.into_iter().filter(counted).collect();
    let live: HashMap<Uuid, &Asset> = assets.iter().map(|asset| (asset.id, asset)).collect();
    let captures = CaptureView::read(conn, &[], &assets).await?;
    let (of_asset, copies) = content_frames(&captures, &assets);
    let copy_ids: BTreeSet<Uuid> = copies.iter().flatten().map(|copy| copy.id).collect();
    let identities = measurements::identities(conn, &copy_ids).await?;
    let mut records =
        measurements::current_records(conn, &copy_ids, &identities, &method.name).await?;
    let mut kinds: HashMap<Uuid, Option<ColorKind>> = HashMap::new();
    let mut frames: Vec<Frame> =
        copies.iter().map(|copies| frame_of(copies, &mut records, &identities, method)).collect();
    for held in held {
        let capture = &held.capture;
        let live_copies: Vec<&Asset> =
            capture.copies.iter().filter_map(|copy| live.get(&copy.asset_id).copied()).collect();
        // A capture with no counted copy left leaves both numbers.
        let Some(index) = std::iter::once(capture.capture_key)
            .chain(capture.copies.iter().map(|copy| copy.asset_id))
            .find_map(|asset| of_asset.get(&asset).copied())
        else {
            continue;
        };
        let counts = capture.inclusion.admits(project_inputs::live_quality(&live_copies));
        let kind = session_kind(conn, &mut kinds, capture.session_id).await?;
        frames[index].session_kinds.push(kind);
        frames[index].holdings.push(Holding {
            subject_id: held.subject_id,
            group_id: held.group_id,
            counts,
        });
    }
    for (candidate, _) in &suggested {
        let kind = session_kind(conn, &mut kinds, candidate.session_id).await?;
        for asset in &candidate.asset_ids {
            let Some(&index) = of_asset.get(asset) else { continue };
            frames[index].candidate_of.insert(candidate.subject_id);
            frames[index].session_kinds.push(kind);
        }
    }
    let aliases = crate::rigs::aliases::read_aliases(conn).await?;
    let goals = project.goals.iter().map(|goal| goal_progress(goal, &frames, &aliases)).collect();
    let suggestions = suggested.iter().map(project_inputs::suggestion_of).collect();
    Ok(ProgressBasis {
        project_id: project.id,
        revision: project.revision,
        goals,
        suggestions,
        subjects: project.subjects,
    })
}

/// Group counted copies into content-identical frames: logical captures (D16)
/// joined when any of their copies record the same SHA-256, so a byte-identical
/// duplicate in one location is one frame too. Returns each asset's frame and
/// each frame's counted copies in id order.
pub(super) fn content_frames(
    captures: &CaptureView,
    assets: &[Asset],
) -> (HashMap<Uuid, usize>, Vec<Vec<Asset>>) {
    let mut copies_of: BTreeMap<String, BTreeMap<Uuid, Asset>> = BTreeMap::new();
    for asset in assets {
        let copies = copies_of.entry(captures.key(asset).to_owned()).or_default();
        copies.insert(asset.id, asset.clone());
        for copy in captures.copies_of(captures.key(asset)) {
            if counted(copy) {
                copies.insert(copy.id, copy.clone());
            }
        }
    }
    let mut parent: HashMap<String, String> = HashMap::new();
    let mut by_digest: HashMap<String, String> = HashMap::new();
    for (key, copies) in &copies_of {
        for copy in copies.values() {
            let Some(digest) = copy.fingerprint.content_sha256.as_deref() else { continue };
            match by_digest.get(digest) {
                Some(first) => {
                    let (left, right) = (root(&parent, key), root(&parent, first));
                    if left != right {
                        let (low, high) = if left < right { (left, right) } else { (right, left) };
                        parent.insert(high, low);
                    }
                }
                None => {
                    by_digest.insert(digest.to_owned(), key.clone());
                }
            }
        }
    }
    let mut joined: BTreeMap<String, BTreeMap<Uuid, Asset>> = BTreeMap::new();
    for (key, copies) in copies_of {
        joined.entry(root(&parent, &key)).or_default().extend(copies);
    }
    let mut of_asset = HashMap::new();
    let frames = joined
        .into_values()
        .enumerate()
        .map(|(index, copies)| {
            of_asset.extend(copies.keys().map(|id| (*id, index)));
            copies.into_values().collect()
        })
        .collect();
    (of_asset, frames)
}

/// The root of `key`'s set; a key without a parent is its own root.
pub(super) fn root(parent: &HashMap<String, String>, key: &str) -> String {
    let mut key = key;
    while let Some(next) = parent.get(key) {
        key = next;
    }
    key.to_owned()
}

/// A frame's facts from its counted copies: image type, channel and exposure
/// from its primary copy (Available first), applicable quality over every
/// copy, and the median FWHM in arcseconds of the first copy with a valid
/// measured record and a known pixel scale.
pub(super) fn frame_of(
    copies: &[Asset],
    records: &mut HashMap<Uuid, MeasurementRecord>,
    identities: &HashMap<Uuid, measurements::ContentIdentity>,
    method: &MeasurementMethod,
) -> Frame {
    let primary = copies
        .iter()
        .min_by_key(|copy| {
            (copy.availability != Availability::Available, copy.location_id, copy.id)
        })
        .expect("a frame holds at least one copy");
    let effective = &primary.effective;
    let fwhm_arcsec = copies.iter().find_map(|copy| {
        let record = records.remove(&copy.id)?;
        let identity = identities.get(&copy.id).cloned().unwrap_or_default();
        if measurements::validity(copy, &identity, Some(&record), method) != RecordValidity::Valid {
            return None;
        }
        let MeasurementOutcome::Measured { metrics, .. } = record.outcome else { return None };
        metrics
            .into_iter()
            .find(|value| {
                value.metric == MetricId::FwhmMedian && value.state == MetricState::Measured
            })
            .and_then(|value| fwhm_in_arcsec(&value, &copy.effective))
    });
    Frame {
        light: effective.is_light(),
        session_kinds: Vec::new(),
        channel: effective
            .filter
            .as_deref()
            .map(str::trim)
            .filter(|filter| !filter.is_empty())
            .map(str::to_owned),
        exposure: effective.exposure_seconds.and_then(Microseconds::from_seconds),
        quality: capture_quality(&copies.iter().collect::<Vec<_>>()),
        fwhm_arcsec,
        candidate_of: BTreeSet::new(),
        holdings: Vec::new(),
    }
}

/// The colour kind of the camera `session` was captured with, never of a
/// rig's current camera: the camera its raw set reads, else the camera of the
/// rig version the session recorded ([`load_session_camera`]), so a later
/// camera swap on the rig leaves its history alone. Only a session with no
/// resolvable camera falls back to the rig's own stored kind, as before
/// camera-aware matching: `None` for no confirmed rig, a rig without a kind,
/// or confirmed rigs that disagree. A camera of no kind also reads the rig's
/// own kind, as a rig does.
pub(super) async fn session_kind(
    conn: &mut SqliteConnection,
    kinds: &mut HashMap<Uuid, Option<ColorKind>>,
    session: Uuid,
) -> Result<Option<ColorKind>> {
    if let Some(kind) = kinds.get(&session) {
        return Ok(*kind);
    }
    let camera_kind =
        load_session_camera(conn, session).await?.and_then(|camera| camera.color_kind);
    let kind = match camera_kind {
        Some(kind) => Some(kind),
        None => rig_own_kind(conn, session).await?,
    };
    kinds.insert(session, kind);
    Ok(kind)
}

/// The kind stored on the rigs confirmed on `session`, not read through any
/// camera: the one kind they all agree on, else `None`.
pub(super) async fn rig_own_kind(
    conn: &mut SqliteConnection,
    session: Uuid,
) -> Result<Option<ColorKind>> {
    let kinds: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT e.color_kind FROM associations a JOIN equipment e ON e.id = a.equipment_id \
         WHERE a.session_id = ?1 AND a.kind = 'equipment' AND a.state = 'confirmed'",
    )
    .bind(session.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let kinds: Vec<Option<ColorKind>> = kinds
        .iter()
        .map(|kind| kind.as_deref().map(from_text).transpose())
        .collect::<Result<_>>()?;
    Ok(kinds.first().copied().flatten().filter(|first| kinds.iter().all(|k| *k == Some(*first))))
}

/// A median FWHM in arcseconds: an arcsecond value as recorded, a pixel value
/// through the frame's pixel scale, and `None` for another unit, no value or
/// an unknown scale (PRJ-FR-03).
pub(super) fn fwhm_in_arcsec(value: &MetricValue, frame: &CaptureMetadata) -> Option<f64> {
    let fwhm = value.value?;
    match value.units {
        Units::Arcsec => Some(fwhm),
        Units::Px => Some(fwhm * pixel_scale_arcsec(frame)?),
        _ => None,
    }
}

/// Arcseconds per pixel from the frame's FOCALLEN and XPIXSZ; `None` when
/// either, or the frame size `target_match` completes the field with, is
/// unknown. XPIXSZ already includes binning ("physical X dimension of the
/// sensor's pixels in microns … Includes binning", the `MaxIm DL` FITS File
/// Header Definitions,
/// <https://cdn.diffractionlimited.com/help/maximdl/FITS_File_Header_Definitions.htm>),
/// as N.I.N.A. writes it too, so binning stays 1×1 here.
#[must_use]
pub fn pixel_scale_arcsec(frame: &CaptureMetadata) -> Option<f64> {
    let pixel = frame.pixel_size_um?;
    let field = Field::from_optics(Optics {
        focal_mm: frame.focal_length_mm?,
        pixel_um: (pixel, pixel),
        binning: (1, 1),
        pixels: (frame.width?, frame.height?),
    })
    .ok()?;
    field.pixel_scale().map(|(x, _)| x)
}

/// One goal's two numbers over `frames`, each counted once. A frame is
/// captured when the Project holds it in a session on the goal's subject (in
/// the goal's panel group, for a panel goal), whether it is placed or not,
/// or when a suggestion on the subject holds it; it is in project when the
/// Project holds it there, its next View places it and every one of the goal's
/// own bars admits it (PRJ-FR-03, D-W90). Panel goals take held frames only:
/// a suggestion is in no group.
pub(super) fn goal_progress(
    goal: &ProjectGoal,
    frames: &[Frame],
    aliases: &platevault_model::FilterAliases,
) -> GoalProgress {
    let scoped = |scope: Option<Uuid>, of: Option<Uuid>| scope.is_none() || scope == of;
    let quality_bars = goal.goal.quality_bars().to_vec();
    let mut progress = GoalProgress {
        goal: goal.clone(),
        in_project: GoalTally::default(),
        captured: GoalTally::default(),
        met: false,
        quality_bars,
        unknown_for_bar: 0,
        below_bar: GoalTally::default(),
    };
    let channel = goal.goal.channel();
    for frame in frames {
        if frame.light == Some(false)
            || !same_channel(aliases, frame.channel.as_deref(), channel)
            || (channel.is_none() && frame.is_mono())
        {
            continue;
        }
        let mut held = frame.holdings.iter().filter(|holding| {
            holding.subject_id == Some(goal.subject_id)
                && scoped(goal.group_id, Some(holding.group_id))
        });
        let member = held.clone().next().is_some();
        let counts = held.any(|holding| holding.counts);
        let candidate = goal.group_id.is_none() && frame.candidate_of.contains(&goal.subject_id);
        if !member && !candidate {
            continue;
        }
        progress.captured.count(frame.light, frame.exposure);
        if !counts {
            continue;
        }
        match admits(&progress.quality_bars, frame) {
            Some(true) => progress.in_project.count(frame.light, frame.exposure),
            Some(false) => {
                if over_fwhm_bar(&progress.quality_bars, frame) {
                    progress.below_bar.count(frame.light, frame.exposure);
                }
            }
            None => progress.unknown_for_bar += 1,
        }
    }
    progress.met = goal.goal.met_by(&progress.in_project);
    progress
}

/// Whether a frame's FILTER is a goal's channel: both absent, or one filter
/// under any built-in alias, seeded or the user's own, so LUM counts toward L (F-33).
fn same_channel(
    aliases: &platevault_model::FilterAliases,
    frame: Option<&str>,
    goal: Option<&str>,
) -> bool {
    match (frame, goal) {
        (None, None) => true,
        (Some(frame), Some(goal)) => aliases.same(frame, goal),
        _ => false,
    }
}

/// Whether a FWHM bar refuses `frame` on a measured value while every Usable
/// bar admits it, so a frame that is Unusable anyway is not "below bar".
pub(super) fn over_fwhm_bar(bars: &[QualityCriterion], frame: &Frame) -> bool {
    let usable = bars.iter().all(|bar| {
        *bar != QualityCriterion::UsableOnly || frame.quality == ApplicableQuality::Usable
    });
    usable
        && bars.iter().any(|bar| {
            matches!(bar, QualityCriterion::MaxFwhmMedian { max_arcsec }
                if frame.fwhm_arcsec.is_some_and(|value| value > *max_arcsec))
        })
}

/// Whether every bar admits `frame`; `None` when none refuses it and one cannot
/// judge it because the measurement it needs is missing (PRJ-FR-03).
pub(super) fn admits(bars: &[QualityCriterion], frame: &Frame) -> Option<bool> {
    let mut unknown = false;
    for bar in bars {
        match bar {
            QualityCriterion::UsableOnly => {
                if frame.quality != ApplicableQuality::Usable {
                    return Some(false);
                }
            }
            QualityCriterion::MaxFwhmMedian { max_arcsec } => match frame.fwhm_arcsec {
                Some(value) if value <= *max_arcsec => {}
                Some(_) => return Some(false),
                None => unknown = true,
            },
        }
    }
    (!unknown).then_some(true)
}

// ---------------------------------------------------------------------------
// Duplicate (PRJ-FR-30; D-W96, D-W112). Closing is Wrap up's
// (`project_wrap_up`); there is no Reopen (PRJ-FR-32).
// ---------------------------------------------------------------------------
