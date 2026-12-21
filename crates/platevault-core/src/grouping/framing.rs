// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Intake framing split (D-W107, LIB-FR-04): the lights of one night and one
//! capture key form one session per framing.
//!
//! Frames are taken in capture order (`DATE-OBS`, frames without one last,
//! then file name, then id). A frame joins the framing whose anchor lies
//! nearest within that framing's split limits (the smallest centre
//! separation, then the smallest rotation difference, then the anchor first
//! in capture order; owner 2026-10-20), and otherwise anchors a new
//! framing under the limits of the intake bringing it in; an anchor is the
//! first frame of its framing that has pointing. A frame that returns to an
//! earlier framing rejoins that framing's session, however many frames of
//! other framings came between (D-W107, owner 2026-10-20). Frames are
//! compared with anchors only, never with each other, so a slow drift cannot
//! chain into one over-wide framing. Framings are numbered in the capture
//! order of their anchors.
//!
//! A session already in the catalog stands (D-W107, owner 2026-10-15/16/20):
//! the limits in force at its intake set its split, and no later change of
//! the Settings limits re-splits it. Its unchanged frames stay in it, its
//! anchor stays the frame it records while that frame stays in it, and a
//! frame indexed later is compared with that anchor by the session's own
//! recorded limits, not by the limits of the intake bringing the frame in.
//!
//! A frame is the anchor's framing when its centre lies within the centre
//! limit, an angle on the sky (5′ by default, whatever the field; CF2, owner
//! 2026-10-20), and its rotation within the rotation limit (5° by default):
//! ROTATANG when both record it (a meridian flip leaves it unchanged), else
//! the sky angle modulo 180°. A rotation whose evidence is missing never
//! splits. Intake without a rig never measures coverage: it is measured on
//! the rig's field of view (PRJ-FR-31, PLAN-EQ-FR-05), so Project placement
//! decides it ([`super::coverage_certified`]). Once a rig's field is known
//! for a session its membership is recomputed from scratch on that field
//! whenever its inputs change (a scan, the rig's confirmation, a correction):
//! frames share a session only when the coverage of every pair of them is
//! Certified (`certified_sessions`). Lights without
//! pointing stay in one session with no framing (record §9), and lights the
//! user labelled form one framing per label whatever their pointing.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use target_match::skymath as sky;
use target_match::{Field, Optics};
use uuid::Uuid;

use super::coverage::{coverage_certified, Coverage, CoverageSide};
use super::{capture_instant, Frame};
use crate::{FieldOfView, FramingEvidence, FramingMargins, SessionFraming, SplitLimits};

const NO_POINTING: &str =
    "framing: no pointing (RA/DEC or a plate solve) recorded; these lights stay in one session";
const ROTATION_UNKNOWN: &str = "framing: the anchor frame records no rotation (ROTATANG or a sky \
                                angle); its rotation limit was not applied";

/// The frames of one session, as indices into the frames split, with the
/// framing and notes the session records.
pub(super) struct Split {
    pub members: Vec<usize>,
    pub framing: Option<SessionFraming>,
    pub notes: BTreeSet<String>,
}

/// A session the catalog holds among the frames split: its unchanged
/// members, as indices into the frames split, and the framing it records.
pub(super) struct Standing<'a> {
    pub members: Vec<usize>,
    pub framing: Option<&'a SessionFraming>,
    /// The field of the rig confirmed for it; `None` when unknown.
    pub field: Option<FieldOfView>,
}

/// What one frame says about its framing.
struct Evidence<'a> {
    centre: Option<sky::Equatorial>,
    rotator_deg: Option<f64>,
    sky_angle_deg: Option<f64>,
    field: Option<Field>,
    label: Option<&'a str>,
}

impl<'a> Evidence<'a> {
    fn of(frame: &Frame<'a>) -> Self {
        let meta = frame.metadata;
        Self {
            centre: centre(meta.wcs_ra_deg, meta.wcs_dec_deg)
                .or_else(|| centre(meta.ra_deg, meta.dec_deg)),
            rotator_deg: angle(meta.mechanical_rotation_deg),
            sky_angle_deg: angle(meta.sky_rotation_deg),
            field: field(meta.focal_length_mm, meta.pixel_size_um, meta.width, meta.height),
            label: meta.framing_label.as_deref().map(str::trim).filter(|label| !label.is_empty()),
        }
    }

    /// How far `frame` lies from this anchor when it lies within the centre
    /// and rotation limits.
    fn offset(&self, frame: &Self, limits: &SplitLimits) -> Option<Offset> {
        let separation = sky::separation(self.centre?, frame.centre?).degrees();
        if separation * 60.0 > limits.max_centre_offset_arcmin {
            return None;
        }
        let rotation = match (self.rotator_deg, frame.rotator_deg) {
            (Some(anchor), Some(other)) => Some(circular_difference(anchor, other, 360.0)),
            _ => match (self.sky_angle_deg, frame.sky_angle_deg) {
                (Some(anchor), Some(other)) => Some(circular_difference(anchor, other, 180.0)),
                _ => None,
            },
        };
        if rotation.is_some_and(|difference| difference > limits.max_rotation_deg) {
            return None;
        }
        Some(Offset { separation, rotation })
    }
}

/// How far a frame lies from an anchor within its limits: the centre
/// separation in degrees and the rotation difference, `None` when either
/// records no rotation.
#[derive(Clone, Copy)]
struct Offset {
    separation: f64,
    rotation: Option<f64>,
}

impl Offset {
    /// The nearer of two anchors (owner, 2026-10-20): the smaller centre
    /// separation, then the smaller rotation difference, a known one before
    /// an unknown one. Equal offsets are a tie.
    fn nearer_than(&self, other: &Self) -> bool {
        let rotation = |offset: &Self| offset.rotation.unwrap_or(f64::INFINITY);
        (self.separation, rotation(self)) < (other.separation, rotation(other))
    }
}

impl Evidence<'_> {
    /// A recorded framing as evidence: a session's anchor or a Project
    /// group's. Its recorded header field is never read: coverage uses the
    /// rig's.
    fn of_record(framing: &FramingEvidence) -> Self {
        Self {
            centre: centre(Some(framing.ra_deg), Some(framing.dec_deg)),
            rotator_deg: angle(framing.rotator_deg),
            sky_angle_deg: angle(framing.sky_angle_deg),
            field: None,
            label: None,
        }
    }
}

/// The angular distance of `other` from the `anchor` framing when it lies
/// within the centre and rotation limits intake splits sessions by and
/// [`coverage_certified`] certifies the Settings coverage on the rig's
/// `field` (PRJ-FR-31, PLAN-EQ-FR-05, LIB-FR-04). Both sessions are on one
/// rig's optics, so `field` is the field of both. An unknown or uncertified
/// coverage never joins.
pub fn framing_offset(
    anchor: &FramingEvidence,
    other: &FramingEvidence,
    field: Option<FieldOfView>,
    margins: &FramingMargins,
) -> Option<f64> {
    let offset = Evidence::of_record(anchor).offset(&Evidence::of_record(other), &margins.split)?;
    let verdict = coverage_certified(
        CoverageSide { framing: anchor, rig_field: field },
        CoverageSide { framing: other, rig_field: field },
        margins.min_overlap_percent,
    );
    matches!(verdict, Coverage::Certified { .. }).then_some(offset.separation)
}

/// Whether `frame` covers `anchor` by `threshold_percent` on the rig's
/// `field` ([`coverage_certified`]); Unknown without a centre.
fn verdict(
    anchor: Option<&FramingEvidence>,
    frame: Option<&FramingEvidence>,
    field: FieldOfView,
    threshold_percent: f64,
) -> Coverage {
    let (Some(anchor), Some(frame)) = (anchor, frame) else {
        return Coverage::Unknown;
    };
    // Frames that record no rotation at all (no sky angle, no rotator) share
    // the one orientation of their rig: a rotation without evidence never
    // splits (module docs), so they are measured at the same angle instead of
    // staying Unknown at any coverage above the angle-free bound.
    // shortcut: a rig turned between two frames that both record nothing is
    // not told apart; a solved or ROTATANG-bearing frame is never assumed.
    let unrotated = |framing: &FramingEvidence| {
        framing.sky_angle_deg.is_none() && framing.rotator_deg.is_none()
    };
    let (anchor, frame) = if unrotated(anchor) && unrotated(frame) {
        let assumed = |framing: &FramingEvidence| FramingEvidence {
            sky_angle_deg: Some(0.0),
            ..framing.clone()
        };
        (assumed(anchor), assumed(frame))
    } else {
        (anchor.clone(), frame.clone())
    };
    coverage_certified(
        CoverageSide { framing: &anchor, rig_field: Some(field) },
        CoverageSide { framing: &frame, rig_field: Some(field) },
        threshold_percent,
    )
}

/// The recorded framing of a frame's evidence, built once per frame.
fn framing_of(evidence: &Evidence<'_>) -> Option<FramingEvidence> {
    evidence.centre.map(|centre| FramingEvidence {
        ra_deg: centre.ra().degrees(),
        dec_deg: centre.dec().degrees(),
        rotator_deg: evidence.rotator_deg,
        sky_angle_deg: evidence.sky_angle_deg,
        field: None,
    })
}

/// The sessions of `pool` on one rig `field`, from scratch (PRJ-FR-31): the
/// frames linked by a coverage that is Certified or Unknown form components,
/// and a component is one session only when every pair in it is Certified;
/// otherwise each of its frames is a session of its own. Chaining through a
/// neighbour never joins two frames.
///
/// Monotone: hiding an input turns a verdict into Unknown (never Certified,
/// never Rejected from Certified), so components only grow and Certified
/// pairs only shrink. A session after hiding is a component that is still
/// all Certified; with full evidence it was then a component too (its links
/// were all there, and nothing linked it further), so it was a session
/// already. So hiding a sky angle or a rotator (an input that turns a
/// verdict into Unknown) splits sessions or leaves them; it never merges two.
///
/// A frame that leaves the pool (removed, moved to another key, or its
/// centre hidden) is not such an input: no rule that joins two frames which
/// certify each other can keep that monotone. With A–B and B–C certified
/// and A–C rejected, dropping C must leave {A, B} and dropping A must leave
/// {B, C}, so the full set would have to hold both pairs, and A and C cannot
/// share a session.
///
/// Cost: a pair is measured only when the declinations of the two centres
/// differ by less than the sum of the two fields' cap radii. Declination
/// difference never exceeds the centre separation, and a separation at least
/// that sum is Rejected before anything is measured
/// ([`coverage_certified`]), so the pruned pairs are exactly pairs that
/// would be Rejected and the result is the same as measuring all of them.
/// Sorting by declination holds at the poles and across the RA wrap, which
/// a sort by RA would not.
///
/// Within `coverage::certain_separation` two frames that both record a sky angle are
/// Certified by proof, not by measurement. Frames are clustered around
/// leaders within half of it, so every pair inside a cluster is Certified
/// without a visit, and only pairs of frames in clusters whose leaders are
/// near are looked at (and measured exactly unless the same proof applies).
/// A night of one pointing dithered by arcminutes is one cluster: linear.
/// shortcut: frames spread farther than that separation (about 7 arcmin on a
/// 2 x 1.5 degree field at 50%) fall into several clusters and their cross
/// pairs are still measured pairwise, memoized per scan; a threshold above
/// what the bound reaches (about 55% on a 4:3 field) measures every near
/// pair. Add a rotation-aware bound, proven on the sphere, when that
/// matters.
///
/// With a `memo` (one scan's), a pair already measured on the same two
/// frames' evidence, field and threshold is read back instead of measured
/// again: a scan regroups a key after every batch, and only the new frames'
/// pairs are new. A verdict is a function of that evidence alone, so the
/// result is unchanged.
fn certified_sessions(
    pool: &[usize],
    frames: &[Frame<'_>],
    evidence: &[Evidence<'_>],
    field: FieldOfView,
    threshold_percent: f64,
    memo: Option<&PairMemo>,
) -> Vec<Vec<usize>> {
    certified_sessions_by(pool, frames, evidence, field, threshold_percent, memo, true)
}

/// Verdicts of frame pairs measured earlier in one scan. Each frame gets a
/// dense index per id and stamp (a hash of its evidence, the field and the
/// threshold), so a frame whose evidence changed is a new frame here and its
/// old verdicts are never read. Row `i` holds a byte for every index below
/// `i`: 0 not measured yet, else the verdict. A batch therefore measures only
/// the pairs that touch its new frames and reads the rest back by two array
/// indices.
///
/// shortcut: the stamp is a 64-bit hash, not the evidence itself, and the
/// memo indexes at most [`PairMemo::LIMIT`] frames (rows of n²/2 bytes,
/// about 72 MB); frames past it are measured again each batch. Raise the
/// limit when a scan holds more frames on one key.
#[derive(Default)]
pub struct PairMemo(std::sync::Mutex<Verdicts>);

#[derive(Default)]
struct Verdicts {
    index: std::collections::HashMap<(Uuid, u64), usize>,
    rows: Vec<Vec<u8>>,
}

impl PairMemo {
    const LIMIT: usize = 12_000;
}

impl Verdicts {
    /// The dense index of `id` under `stamped`, registered when there is room.
    fn index_of(&mut self, id: Uuid, stamped: u64) -> Option<usize> {
        if let Some(&at) = self.index.get(&(id, stamped)) {
            return Some(at);
        }
        let at = self.rows.len();
        (at < PairMemo::LIMIT).then(|| {
            self.rows.push(vec![0; at]);
            self.index.insert((id, stamped), at);
            at
        })
    }
}

/// Calls `visit(left, right)`, `left < right`, for every pair of pointed
/// `framings` whose centres may lie less than `reach` radians apart: every
/// such pair, and some farther ones. Sorted by declination, whose difference
/// never exceeds the separation (poles and RA wrap included), then cut by
/// the dot product of the centres.
fn for_each_near_pair(
    nodes: &[usize],
    centres: &Centres,
    reach: f64,
    mut visit: impl FnMut(usize, usize),
) {
    // Centres at least `reach` apart have a dot product at most `cos(reach)`;
    // the slack keeps rounding from pruning a pair.
    let far = reach.cos() - 1e-9;
    let mut by_dec = nodes.to_vec();
    by_dec.sort_by(|&a, &b| centres.dec[a].total_cmp(&centres.dec[b]));
    for (at, &first) in by_dec.iter().enumerate() {
        for &second in &by_dec[at + 1..] {
            if centres.dec[second] - centres.dec[first] > reach {
                break;
            }
            if centres.dot(first, second) >= far {
                visit(first.min(second), first.max(second));
            }
        }
    }
}

/// The centres of a pool's frames as unit vectors and declinations in
/// radians; empty unless every frame is pointed.
#[derive(Default)]
struct Centres {
    unit: Vec<[f64; 3]>,
    dec: Vec<f64>,
}

impl Centres {
    fn of(framings: &[Option<FramingEvidence>]) -> Self {
        let mut centres = Self::default();
        for framing in framings.iter().flatten() {
            let (ra, dec) = (framing.ra_deg.to_radians(), framing.dec_deg.to_radians());
            centres.unit.push([dec.cos() * ra.cos(), dec.cos() * ra.sin(), dec.sin()]);
            centres.dec.push(dec);
        }
        centres
    }

    fn dot(&self, a: usize, b: usize) -> f64 {
        let (a, b) = (self.unit[a], self.unit[b]);
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
}

/// The verdict held at `slot`, else `measure()`, which is then stored there.
fn remembered_verdict(slot: &mut u8, measure: impl FnOnce() -> Coverage) -> Coverage {
    match *slot {
        1 => return Coverage::Rejected,
        2 => return Coverage::Unknown,
        3 => return Coverage::Certified { percent: 0.0 },
        _ => {}
    }
    let outcome = measure();
    *slot = match outcome {
        Coverage::Rejected => 1,
        Coverage::Unknown => 2,
        Coverage::Certified { .. } => 3,
    };
    outcome
}

/// A hash of what a pair's verdict reads from one frame.
fn stamp(framing: &FramingEvidence, field: FieldOfView, threshold_percent: f64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for value in [
        framing.ra_deg,
        framing.dec_deg,
        framing.sky_angle_deg.unwrap_or(f64::NAN),
        field.width_deg,
        field.height_deg,
        threshold_percent,
    ] {
        value.to_bits().hash(&mut hasher);
    }
    framing.sky_angle_deg.is_some().hash(&mut hasher);
    hasher.finish()
}

/// The frames in clusters around leaders: a frame joins the first leader
/// within half of `certain`, else leads a cluster of its own, so any two
/// frames of one cluster are within `certain` of each other (triangle
/// inequality). The proof holds at any sky angle, so unsolved frames join.
fn leader_clusters(count: usize, centres: &Centres, certain: f64) -> Vec<Vec<usize>> {
    let half = (certain / 2.0).cos();
    let mut members: Vec<Vec<usize>> = Vec::new();
    for node in 0..count {
        let home = members.iter().position(|cluster| centres.dot(cluster[0], node) >= half);
        match home {
            Some(at) => members[at].push(node),
            None => members.push(vec![node]),
        }
    }
    members
}

fn certified_sessions_by(
    pool: &[usize],
    frames: &[Frame<'_>],
    evidence: &[Evidence<'_>],
    field: FieldOfView,
    threshold_percent: f64,
    memo: Option<&PairMemo>,
    prune: bool,
) -> Vec<Vec<usize>> {
    let count = pool.len();
    let mut parent: Vec<usize> = (0..count).collect();
    let mut uncertified = Vec::new();
    // Certified pairs, counted at their left frame; a component is a clique
    // when its count is every pair of it.
    let mut certified = vec![0_usize; count];
    let framings: Vec<Option<FramingEvidence>> =
        pool.iter().map(|&frame| framing_of(&evidence[frame])).collect();
    let fast = prune && framings.iter().all(Option::is_some);
    let centres = if fast { Centres::of(&framings) } else { Centres::default() };
    let cap = super::coverage::field_cap(field).filter(|_| fast);
    // Within this separation two frames are Certified without measuring (`certain_separation`).
    let certain = cap.and_then(|_| super::coverage::certain_separation(field, threshold_percent));
    let near = certain.map(f64::cos);
    // Leaders: a frame joins the first leader within half that
    // separation, so any two frames of one cluster are within it of each
    // other (triangle inequality) and are Certified without a pair visit.
    // Every other frame leads a cluster of its own.
    let members = match certain {
        Some(certain) if fast => leader_clusters(count, &centres, certain),
        _ => (0..count).map(|node| vec![node]).collect(),
    };
    for cluster in &members {
        for &node in &cluster[1..] {
            let (a, b) = (root(&mut parent, cluster[0]), root(&mut parent, node));
            parent[a] = b;
        }
        certified[cluster[0]] += cluster.len() * (cluster.len() - 1) / 2;
    }
    let mut remembered =
        memo.map(|memo| memo.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    // Each pool frame's dense index in the memo, looked up once per regroup.
    let dense: Vec<Option<usize>> = match remembered.as_mut() {
        None => Vec::new(),
        Some(known) => framings
            .iter()
            .zip(pool)
            .map(|(framing, &frame)| {
                let stamped = framing.as_ref().map_or(0, |f| stamp(f, field, threshold_percent));
                known.index_of(frames[frame].id, stamped)
            })
            .collect(),
    };
    let mut link = |left: usize, right: usize, parent: &mut Vec<usize>| {
        if near.is_some_and(|near| centres.dot(left, right) >= near) {
            certified[left] += 1;
            let (a, b) = (root(parent, left), root(parent, right));
            parent[a] = b;
            return;
        }
        let measure =
            || verdict(framings[left].as_ref(), framings[right].as_ref(), field, threshold_percent);
        let slots = remembered
            .as_mut()
            .zip(dense.get(left).copied().flatten())
            .zip(dense.get(right).copied().flatten());
        let outcome = match slots {
            // The verdict is symmetric, so the pair is held once, in the
            // row of the later index.
            Some(((known, a), b)) if a != b => {
                let (high, low) = (a.max(b), a.min(b));
                remembered_verdict(&mut known.rows[high][low], measure)
            }
            _ => measure(),
        };
        match outcome {
            Coverage::Rejected => return,
            Coverage::Unknown => uncertified.push(left),
            Coverage::Certified { .. } => certified[left] += 1,
        }
        let (a, b) = (root(parent, left), root(parent, right));
        parent[a] = b;
    };
    // Twice the cap radius, widened past rounding, when every frame is
    // pointed and the field measures; otherwise every pair is measured.
    let reach = cap.map(|cap| 2.0 * cap + 1e-9);
    match reach {
        Some(reach) => {
            // Two clusters hold a pair closer than `reach` only when their
            // leaders are within `reach` plus the two clusters' radii (each
            // under the certain separation) of each other.
            let leaders: Vec<usize> = members.iter().map(|cluster| cluster[0]).collect();
            let mut cluster_of = vec![usize::MAX; count];
            for (at, &leader) in leaders.iter().enumerate() {
                cluster_of[leader] = at;
            }
            let far = reach.cos() - 1e-9;
            let slack = certain.unwrap_or(0.0);
            let wide = (reach + slack).min(std::f64::consts::PI);
            for_each_near_pair(&leaders, &centres, wide, |first, second| {
                for &left in &members[cluster_of[first]] {
                    for &right in &members[cluster_of[second]] {
                        if centres.dot(left, right) >= far {
                            link(left.min(right), left.max(right), &mut parent);
                        }
                    }
                }
            });
        }
        None => {
            for left in 0..count {
                for right in left + 1..count {
                    link(left, right, &mut parent);
                }
            }
        }
    }
    // Release the scan's memo before the sessions are built.
    drop(remembered);
    sessions_of(pool, &mut parent, &certified, &uncertified)
}

fn root(parent: &mut [usize], mut node: usize) -> usize {
    while parent[node] != node {
        parent[node] = parent[parent[node]];
        node = parent[node];
    }
    node
}

/// The sessions of the components `parent` links: a component is one session
/// when it is a clique of Certified pairs (`certified` counts them at their
/// left frame) with no Unknown link (`uncertified`), else each frame is a
/// session of its own.
fn sessions_of(
    pool: &[usize],
    parent: &mut [usize],
    certified: &[usize],
    uncertified: &[usize],
) -> Vec<Vec<usize>> {
    let mut components: Vec<Vec<usize>> = Vec::new();
    let mut index_of = vec![usize::MAX; pool.len()];
    for node in 0..pool.len() {
        let top = root(parent, node);
        if index_of[top] == usize::MAX {
            index_of[top] = components.len();
            components.push(Vec::new());
        }
        components[index_of[top]].push(node);
    }
    let mut broken = vec![false; components.len()];
    for &node in uncertified {
        broken[index_of[root(parent, node)]] = true;
    }
    let mut sessions = Vec::new();
    for (component, broken) in components.into_iter().zip(broken) {
        let pairs = component.len() * (component.len() - 1) / 2;
        let clique =
            !broken && component.iter().map(|&node| certified[node]).sum::<usize>() == pairs;
        if clique {
            sessions.push(component.into_iter().map(|node| pool[node]).collect());
        } else {
            sessions.extend(component.into_iter().map(|node| vec![pool[node]]));
        }
    }
    sessions
}

fn centre(ra_deg: Option<f64>, dec_deg: Option<f64>) -> Option<sky::Equatorial> {
    sky::Equatorial::j2000(sky::Angle::from_degrees(ra_deg?), sky::Angle::from_degrees(dec_deg?))
        .ok()
}

/// A finite angle normalized to [0, 360).
fn angle(value: Option<f64>) -> Option<f64> {
    let degrees = sky::Angle::from_degrees(value.filter(|angle| angle.is_finite())?)
        .normalized_0_360()
        .degrees();
    Some(if degrees >= 360.0 { 0.0 } else { degrees })
}

/// The header field. Header pixel sizes stay at 1×1 over the binned pixel
/// counts, as the geometry evidence reads them, so they never overstate it.
fn field(
    focal_mm: Option<f64>,
    pixel_um: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
) -> Option<Field> {
    let positive = |value: Option<f64>| value.filter(|value| value.is_finite() && *value > 0.0);
    let pixel = positive(pixel_um)?;
    Field::from_optics(Optics {
        focal_mm: positive(focal_mm)?,
        pixel_um: (pixel, pixel),
        binning: (1, 1),
        pixels: (width.filter(|width| *width > 0)?, height.filter(|height| *height > 0)?),
    })
    .ok()
}

/// The smaller difference of two angles on a circle of `period` degrees.
fn circular_difference(left: f64, right: f64, period: f64) -> f64 {
    let difference = (left - right).rem_euclid(period);
    difference.min(period - difference)
}

/// Capture order: `DATE-OBS` (else `DATE-LOC`), frames without one last, then
/// file name, then id.
pub(super) fn capture_order(frames: &[Frame<'_>]) -> Vec<usize> {
    let instants: Vec<_> = frames.iter().map(|frame| capture_instant(frame.metadata)).collect();
    let mut order: Vec<usize> = (0..frames.len()).collect();
    order.sort_by(|&left, &right| {
        let by_time = match (instants[left], instants[right]) {
            (Some(left), Some(right)) => left.cmp(&right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        by_time
            .then_with(|| frames[left].name.cmp(frames[right].name))
            .then_with(|| frames[left].id.cmp(&frames[right].id))
    });
    order
}

/// One framing while the frames are assigned.
struct Framing<'a> {
    label: Option<&'a str>,
    /// The anchor frame's index.
    anchor: Option<usize>,
    members: Vec<usize>,
    /// The limits a frame joins it within: a standing session's own, else
    /// those of this intake.
    limits: SplitLimits,
}

/// Split the lights of one night and capture key into sessions by framing.
/// `standing` are the catalog's sessions among them; `margins` are the
/// limits of this intake; `new_fields` holds, per frame, the rig field it is
/// grouped on when it is in no standing session, `None` at intake without a
/// rig.
///
/// On a known rig field the sessions are recomputed from scratch
/// ([`certified_sessions`]): the pointed, unlabelled members of the standing
/// sessions on that field, and the other frames whose `new_fields` entry is
/// that field, form one pool. Without a field a standing session keeps its
/// members and a new frame joins the nearest anchor within its limits
/// (D-W107).
pub(super) fn split<'a>(
    frames: &[Frame<'a>],
    standing: &[Standing<'a>],
    margins: &FramingMargins,
    new_fields: &[Option<FieldOfView>],
    memo: Option<&PairMemo>,
) -> Vec<Split> {
    let evidence: Vec<Evidence<'a>> = frames.iter().map(Evidence::of).collect();
    let order = capture_order(frames);
    let mut rank = vec![0; frames.len()];
    for (position, &index) in order.iter().enumerate() {
        rank[index] = position;
    }
    let mut framings: Vec<Framing<'a>> = Vec::new();
    let mut unframed = Vec::new();
    let mut placed = vec![false; frames.len()];
    // The rig pools, each with the limits recorded for its members.
    let mut pools: Vec<(FieldOfView, Vec<usize>)> = Vec::new();
    let mut limits = vec![margins.split; frames.len()];
    let mut pool = |field: FieldOfView, index: usize| match pools
        .iter_mut()
        .find(|(known, _)| *known == field)
    {
        Some((_, members)) => members.push(index),
        None => pools.push((field, vec![index])),
    };
    for session in standing {
        for &member in &session.members {
            placed[member] = true;
        }
        match (seeded(frames, &evidence, &rank, session, margins), session.field) {
            (Some(framing), Some(field)) if framing.label.is_none() => {
                for &member in &session.members {
                    if evidence[member].centre.is_some() {
                        limits[member] = framing.limits;
                        pool(field, member);
                    } else {
                        unframed.push(member);
                    }
                }
            }
            (Some(framing), _) => framings.push(framing),
            (None, _) => unframed.extend_from_slice(&session.members),
        }
    }
    for &index in order.iter().filter(|&&index| !placed[index]) {
        let frame = &evidence[index];
        let pointed = frame.centre.is_some();
        if let Some(label) = frame.label {
            match framings.iter_mut().find(|framing| framing.label == Some(label)) {
                Some(framing) => {
                    framing.members.push(index);
                    if framing.anchor.is_none() && pointed {
                        framing.anchor = Some(index);
                    }
                }
                None => framings.push(Framing {
                    label: Some(label),
                    anchor: pointed.then_some(index),
                    members: vec![index],
                    limits: margins.split,
                }),
            }
        } else if !pointed {
            unframed.push(index);
        } else if let Some(field) = new_fields[index] {
            pool(field, index);
        } else if let Some(framing) = nearest(&mut framings, &evidence, &rank, frame) {
            framing.members.push(index);
        } else {
            framings.push(Framing {
                label: None,
                anchor: Some(index),
                members: vec![index],
                limits: margins.split,
            });
        }
    }
    for (field, mut members) in pools {
        members.sort_by_key(|&member| rank[member]);
        let sessions = certified_sessions(
            &members,
            frames,
            &evidence,
            field,
            margins.min_overlap_percent,
            memo,
        );
        for session in sessions {
            let anchor = session[0];
            framings.push(Framing {
                label: None,
                anchor: Some(anchor),
                members: session,
                limits: limits[anchor],
            });
        }
    }
    let mut splits = finish(frames, &evidence, &rank, framings);
    if !unframed.is_empty() {
        splits.push(Split {
            members: unframed,
            framing: None,
            notes: BTreeSet::from([NO_POINTING.to_owned()]),
        });
    }
    splits
}

/// A standing session as a framing: anchored at the frame it records while
/// that frame is still a member with pointing, else at its first member with
/// pointing in capture order; labelled as recorded, else as its members are;
/// joined within its recorded limits. `None` for lights with neither
/// pointing nor a label, which stay with the unframed lights.
fn seeded<'a>(
    frames: &[Frame<'a>],
    evidence: &[Evidence<'a>],
    rank: &[usize],
    session: &Standing<'a>,
    margins: &FramingMargins,
) -> Option<Framing<'a>> {
    let recorded = session.framing;
    let pointed = |index: &usize| evidence[*index].centre.is_some();
    let anchor = recorded
        .and_then(|framing| {
            session
                .members
                .iter()
                .copied()
                .find(|&member| frames[member].id == framing.anchor_asset_id)
        })
        .filter(pointed)
        .or_else(|| {
            session.members.iter().copied().filter(pointed).min_by_key(|&member| rank[member])
        });
    let label = recorded
        .and_then(|framing| framing.label.as_deref())
        .or_else(|| session.members.iter().find_map(|&member| evidence[member].label));
    if anchor.is_none() && label.is_none() {
        return None;
    }
    Some(Framing {
        label,
        anchor,
        members: session.members.clone(),
        limits: recorded.map_or(margins.split, |framing| framing.split_limits),
    })
}

/// The framing whose anchor lies nearest within its own limits: by centre,
/// then by rotation ([`Offset::nearer_than`]), then the framing whose anchor
/// comes first in capture order (`rank`).
fn nearest<'f, 'a>(
    framings: &'f mut [Framing<'a>],
    evidence: &[Evidence<'_>],
    rank: &[usize],
    frame: &Evidence<'_>,
) -> Option<&'f mut Framing<'a>> {
    let mut best: Option<(Offset, usize, &'f mut Framing<'a>)> = None;
    for framing in framings {
        let Some((offset, anchor)) = framing.anchor.and_then(|anchor| {
            evidence[anchor].offset(frame, &framing.limits).map(|offset| (offset, rank[anchor]))
        }) else {
            continue;
        };
        let nearer = best.as_ref().is_none_or(|(nearest, earliest, _)| {
            offset.nearer_than(nearest) || (!nearest.nearer_than(&offset) && anchor < *earliest)
        });
        if nearer {
            best = Some((offset, anchor, framing));
        }
    }
    best.map(|(_, _, framing)| framing)
}

/// Number the framings in the capture order (`rank`) of their anchors and
/// record each.
fn finish(
    frames: &[Frame<'_>],
    evidence: &[Evidence<'_>],
    rank: &[usize],
    framings: Vec<Framing<'_>>,
) -> Vec<Split> {
    let mut anchors: Vec<usize> =
        framings.iter().filter_map(|framing| framing.anchor.map(|anchor| rank[anchor])).collect();
    anchors.sort_unstable();
    framings
        .into_iter()
        .map(|framing| {
            let mut notes = BTreeSet::new();
            let record = framing.anchor.and_then(|anchor| {
                let ordinal = anchors.binary_search(&rank[anchor]).ok()? + 1;
                let evidence = &evidence[anchor];
                if evidence.rotator_deg.is_none() && evidence.sky_angle_deg.is_none() {
                    notes.insert(ROTATION_UNKNOWN.to_owned());
                }
                session_framing(frames[anchor].id, evidence, ordinal, &framing)
            });
            if record.is_none() {
                notes.insert(NO_POINTING.to_owned());
            }
            Split { members: framing.members, framing: record, notes }
        })
        .collect()
}

fn session_framing(
    anchor_asset_id: Uuid,
    anchor: &Evidence<'_>,
    ordinal: usize,
    framing: &Framing<'_>,
) -> Option<SessionFraming> {
    let centre = anchor.centre?;
    Some(SessionFraming {
        ordinal: u32::try_from(ordinal).ok()?,
        anchor_asset_id,
        ra_deg: angle(Some(centre.ra().degrees()))?,
        dec_deg: centre.dec().degrees(),
        rotator_deg: anchor.rotator_deg,
        sky_angle_deg: anchor.sky_angle_deg,
        field: anchor.field.map(|field| FieldOfView {
            width_deg: field.width().degrees(),
            height_deg: field.height().degrees(),
        }),
        label: framing.label.map(str::to_owned),
        split_limits: framing.limits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic stream in [0, 1).
    fn stream(seed: u64) -> impl FnMut() -> f64 {
        let mut state = seed;
        move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            f64::from(u32::try_from(state >> 32).unwrap()) / 4_294_967_296.0
        }
    }

    fn pointed(ra: f64, dec: f64, sky: Option<f64>) -> Evidence<'static> {
        Evidence {
            centre: centre(Some(ra), Some(dec)),
            rotator_deg: None,
            sky_angle_deg: sky,
            field: None,
            label: None,
        }
    }

    /// Frames of one pointing that record no rotation at all (no sky angle, no
    /// rotator) stay one session on a rig field at the default 90 % coverage:
    /// a rotation without evidence never splits (astro_plan-wn8h1).
    #[test]
    fn identical_pointing_without_rotation_evidence_is_one_session() {
        let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
        let metadata = crate::CaptureMetadata::default();
        let evidence: Vec<Evidence<'static>> =
            (0..4).map(|_| pointed(314.75, 44.33, None)).collect();
        let frames: Vec<Frame<'_>> = (0..4)
            .map(|index| Frame {
                id: Uuid::from_u128(index as u128 + 1),
                name: "",
                metadata: &metadata,
            })
            .collect();
        let pool: Vec<usize> = (0..4).collect();
        assert_eq!(
            certified_sessions(&pool, &frames, &evidence, field, 90.0, None),
            vec![vec![0, 1, 2, 3]]
        );
    }

    /// Pruning by declination only drops pairs that would be Rejected, and
    /// the memo only returns verdicts it measured, so both return the
    /// sessions the exhaustive pairing returns, at the equator, across the RA
    /// wrap and at both poles, with and without sky angles.
    #[test]
    fn pruned_sessions_equal_unpruned_sessions() {
        let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
        // (dec centre, dec spread, ra centre, ra spread), in degrees.
        let regions = [
            (0.0, 3.0, 100.0, 3.0),
            (0.0, 3.0, 359.5, 3.0),
            (89.0, 3.0, 10.0, 180.0),
            (-89.0, 3.0, 200.0, 180.0),
            (30.0, 40.0, 180.0, 40.0),
            // One pointing dithered by arcminutes, then by up to a field,
            // at the equator, across the wrap and at the poles: every pair
            // is near, so the clusters and the cross-cluster pairs both run.
            (0.0, 0.05, 100.0, 0.05),
            (0.0, 0.6, 359.9, 0.6),
            (89.95, 0.1, 10.0, 360.0),
            (-89.95, 0.1, 200.0, 360.0),
            (45.0, 1.0, 45.0, 1.5),
        ];
        let mut merged = 0;
        for (seed, (dec0, dec_spread, ra0, ra_spread)) in regions.into_iter().enumerate() {
            let mut next = stream(seed as u64 + 1);
            for round in 0..40 {
                let count = 3 + round % 14 + if round % 5 == 0 { 40 } else { 0 };
                let evidence: Vec<Evidence<'static>> = (0..count)
                    .map(|_| {
                        let ra = (ra0 + (next() - 0.5) * ra_spread).rem_euclid(360.0);
                        let dec = (dec0 + (next() - 0.5) * dec_spread).clamp(-90.0, 90.0);
                        let sky = (round % 3 == 0 || next() < 0.9).then(|| next() * 180.0);
                        pointed(ra, dec, sky)
                    })
                    .collect();
                let metadata = crate::CaptureMetadata::default();
                let frames: Vec<Frame<'_>> = (0..count)
                    .map(|index| Frame {
                        id: Uuid::from_u128(index as u128 + 1),
                        name: "",
                        metadata: &metadata,
                    })
                    .collect();
                let pool: Vec<usize> = (0..count).collect();
                let memo = PairMemo::default();
                for threshold in [10.0, 50.0, 90.0] {
                    let by = |memo, prune| {
                        certified_sessions_by(
                            &pool, &frames, &evidence, field, threshold, memo, prune,
                        )
                    };
                    let full = by(None, false);
                    merged += usize::from(seed == 5 && full.iter().any(|s| s.len() > 1));
                    let label = format!("region {seed} round {round} threshold {threshold}");
                    assert_eq!(by(None, true), full, "pruned: {label}");
                    // Measured into the memo, then read back from it.
                    assert_eq!(by(Some(&memo), true), full, "memo: {label}");
                    assert_eq!(by(Some(&memo), true), full, "memo read back: {label}");
                }
            }
        }
        assert!(merged > 10, "the one-pointing region forms real sessions: {merged}");
    }

    /// A scan regroups a growing pool after every batch with one memo: each
    /// regroup returns the exhaustive sessions of that prefix, including when
    /// a frame's evidence changes between batches (it is a new frame to the
    /// memo) and when some frames record no sky angle.
    #[test]
    fn batched_sessions_with_one_memo_equal_unpruned_sessions() {
        let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
        let metadata = crate::CaptureMetadata::default();
        let mut merged = 0;
        // (spread in degrees, share of frames with a sky angle).
        for (seed, (spread, angled)) in
            [(0.06, 1.0), (0.12, 1.0), (0.3, 1.0), (0.06, 0.5), (0.6, 0.8), (2.0, 1.0)]
                .into_iter()
                .enumerate()
        {
            let mut next = stream(seed as u64 + 101);
            for threshold in [10.0, 50.0, 90.0] {
                let count = 90;
                let mut evidence: Vec<Evidence<'static>> = (0..count)
                    .map(|_| {
                        let ra = 100.0 + next() * spread;
                        let dec = 10.0 + next() * spread * 0.66;
                        pointed(ra, dec, (next() < angled).then(|| next() * 180.0))
                    })
                    .collect();
                let frames: Vec<Frame<'_>> = (0..count)
                    .map(|index| Frame {
                        id: Uuid::from_u128(index as u128 + 1),
                        name: "",
                        metadata: &metadata,
                    })
                    .collect();
                let memo = PairMemo::default();
                for end in (8..=count).step_by(8).chain([count]) {
                    // A frame already seen is re-solved now and then.
                    if end % 24 == 0 {
                        let moved = (end / 3 + seed) % end;
                        let ra = 100.0 + next() * spread;
                        evidence[moved] = pointed(ra, 10.0, Some(next() * 180.0));
                    }
                    let pool: Vec<usize> = (0..end).collect();
                    let by = |memo, prune| {
                        certified_sessions_by(
                            &pool, &frames, &evidence, field, threshold, memo, prune,
                        )
                    };
                    let full = by(None, false);
                    merged += usize::from(full.iter().any(|s| s.len() > 1));
                    let label = format!("case {seed} threshold {threshold} prefix {end}");
                    assert_eq!(by(Some(&memo), true), full, "batched: {label}");
                }
            }
        }
        assert!(merged > 20, "the batched cases form real sessions: {merged}");
    }
}
