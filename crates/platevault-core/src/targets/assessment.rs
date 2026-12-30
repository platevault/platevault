//! Association evidence of a candidate against a session's frames.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Association evidence for one candidate against one session's frames.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetAssessment {
    pub candidate: TargetCandidate,
    pub state: AssociationState,
    pub evidence: Vec<EvidenceItem>,
    pub provenance: Provenance,
}

#[derive(Clone, Copy)]
struct Support {
    supports: bool,
    qualified: bool,
}

/// Assess whether `frames` (one session's light frames) show `candidate`.
///
/// Suggested requires every frame's plate-solved or header pointing inside
/// the candidate's footprint: the ellipse of its angular size around its
/// position (J28 S13, J19 S9, D-W124). An `OBJECT` alias never assigns, vetoes
/// or raises a review; it is recorded as a label (PRJ-FR-09, VSEL-FR-03), and
/// so is the candidate's centre inside a frame's field. `NeedsReview` is a
/// footprint holding only some frames, or a candidate with no extent, whose
/// containment is unknown, with its centre inside a frame's inscribed field
/// (within [`UNKNOWN_FIELD_RADIUS_DEG`] when the field is unknown). Anything
/// else is Unresolved. Never Confirmed: admission decides on the pointing
/// (`current_target_association`), not on this assessment.
#[must_use]
pub fn assess_target(candidate: &TargetCandidate, frames: &[CaptureMetadata]) -> TargetAssessment {
    let mut evidence = Vec::new();
    alias_evidence(candidate, frames, &mut evidence);
    coordinate_evidence(candidate, frames, &mut evidence);
    let footprint = footprint_evidence(candidate, frames, &mut evidence);
    if let Some(coverage) = coverage(candidate, frames) {
        evidence.push(EvidenceItem::Coverage {
            cover: coverage.cover,
            fill: coverage.fill,
            part: coverage.part(),
        });
    }
    let state = if footprint.qualified {
        AssociationState::Suggested
    } else if footprint.supports {
        AssociationState::NeedsReview
    } else {
        AssociationState::Unresolved
    };
    TargetAssessment {
        candidate: candidate.clone(),
        state,
        evidence,
        provenance: Provenance::Inferred { rule: ASSOCIATION_RULE.to_owned() },
    }
}

/// Records each frame's `OBJECT` as alias evidence, a label only: it never
/// assigns a Target and differing labels are no conflict (J28 S13).
fn alias_evidence(
    candidate: &TargetCandidate,
    frames: &[CaptureMetadata],
    evidence: &mut Vec<EvidenceItem>,
) {
    let mut observed: BTreeSet<String> = BTreeSet::new();
    let mut missing = frames.is_empty();
    for frame in frames {
        let key = normalize_alias(frame.object.as_deref().unwrap_or_default());
        if key.is_empty() {
            missing = true;
        } else {
            observed.insert(key);
        }
    }
    for key in observed {
        let agrees = candidate.aliases.iter().any(|a| a.normalized == key);
        evidence.push(EvidenceItem::Alias { normalized: key, agrees });
    }
    if missing {
        evidence.push(EvidenceItem::Unknown { field: "OBJECT".into() });
    }
}

/// Radius around a frame's pointing within which a candidate with no extent
/// may contain it when the frame's field is unknown.
/// shortcut: a fixed half degree, typical of an amateur field; derive it from
/// the rig when a frame's field can be inferred from its equipment.
pub const UNKNOWN_FIELD_RADIUS_DEG: f64 = 0.5;

/// Whether every frame's pointing lies inside the candidate's footprint:
/// `Footprint { overlap, qualified }` with `overlap` the share of frames inside.
/// With no extent the containment is unknown: it supports a review when the
/// candidate's centre is near some frame's pointing ([`centre_near`]).
fn footprint_evidence(
    candidate: &TargetCandidate,
    frames: &[CaptureMetadata],
    evidence: &mut Vec<EvidenceItem>,
) -> Support {
    // A major axis alone is no measured footprint: the minor axis may be far
    // smaller, so containment is unknown, as with no extent at all.
    if candidate.angular_size.as_ref().is_none_or(|size| size.minor_arcmin.is_none()) {
        evidence.push(EvidenceItem::Unknown { field: "target_extent".into() });
        let near = frames.iter().any(|frame| centre_near(candidate, frame));
        return Support { supports: near, qualified: false };
    }
    let inside =
        frames.iter().filter(|frame| footprint_holds(candidate, frame) == Some(true)).count();
    if candidate_position(candidate).is_none() || frames.is_empty() {
        return Support { supports: false, qualified: false };
    }
    #[allow(clippy::cast_precision_loss)]
    let overlap = inside as f64 / frames.len() as f64;
    let qualified = inside == frames.len();
    evidence.push(EvidenceItem::Footprint { overlap, qualified });
    Support { supports: inside > 0, qualified }
}

/// Whether the candidate's footprint holds any frame's pointing.
pub(super) fn covers_any(candidate: &TargetCandidate, frames: &[CaptureMetadata]) -> bool {
    frames.iter().any(|frame| footprint_holds(candidate, frame) == Some(true))
}

/// Whether `frame`'s pointing lies inside `candidate`'s footprint, the
/// ellipse of its angular size (major axis at its position angle east of
/// north). Without a position angle an elongated extent is read as the circle
/// of its minor axis, never larger than the object. `None` when the
/// candidate has no position or measured extent (both axes), or the frame no
/// pointing.
fn footprint_holds(candidate: &TargetCandidate, frame: &CaptureMetadata) -> Option<bool> {
    let size = candidate.angular_size.as_ref()?;
    let (_, _, pointing) = frame_pointing(frame)?;
    persistence_library::footprint::footprint_holds(candidate_position(candidate)?, size, pointing)
}

/// Records the frames' mean pointing as `Coordinates`, `qualified` when the
/// candidate's centre is inside every frame's inscribed field. A label for
/// the reader only: the field holding the centre never associates.
fn coordinate_evidence(
    candidate: &TargetCandidate,
    frames: &[CaptureMetadata],
    evidence: &mut Vec<EvidenceItem>,
) {
    let target = candidate_position(candidate);
    if target.is_none() {
        evidence.push(EvidenceItem::Unknown { field: "target_coordinates".into() });
    }
    let mut ra_mean = skymath::CircularMean::new();
    let (mut dec_sum, mut located) = (0.0, 0.0);
    let (mut missing_pointing, mut missing_field) = (frames.is_empty(), false);
    let mut all_framed = !frames.is_empty() && target.is_some();
    for frame in frames {
        let Some((ra_deg, dec_deg, pointing)) = frame_pointing(frame) else {
            missing_pointing = true;
            all_framed = false;
            continue;
        };
        ra_mean.push(skymath::Angle::from_degrees(ra_deg));
        dec_sum += dec_deg;
        located += 1.0;
        let radius = inscribed_radius(frame);
        missing_field |= radius.is_none();
        let inside = target.zip(radius).is_some_and(|(position, radius)| {
            is_framed(pointing, &Positioned { index: 0, position }, Membership::Circular { radius })
                .in_frame
        });
        all_framed &= inside;
    }
    if let Some(ra) = ra_mean.mean() {
        evidence.push(EvidenceItem::Coordinates {
            ra_deg: ra.degrees(),
            dec_deg: dec_sum / located,
            qualified: all_framed,
        });
    }
    if missing_pointing {
        evidence.push(EvidenceItem::Unknown { field: "pointing".into() });
    }
    if missing_field {
        evidence.push(EvidenceItem::Unknown { field: "field_of_view".into() });
    }
}

/// Plate-solved centre when valid, else the header pointing.
pub(super) fn frame_pointing(frame: &CaptureMetadata) -> Option<(f64, f64, match_sky::Equatorial)> {
    persistence_library::footprint::frame_pointing(frame)
}

/// Radius of the circle inscribed in the frame, which holds for any sky
/// rotation. Binning stays 1×1 because pixel counts are already binned: a
/// writer reporting the pixel size either before or after binning then never
/// overstates the field.
fn inscribed_radius(frame: &CaptureMetadata) -> Option<match_sky::Angle> {
    let pixel = frame.pixel_size_um?;
    Field::from_optics(Optics {
        focal_mm: frame.focal_length_mm?,
        pixel_um: (pixel, pixel),
        binning: (1, 1),
        pixels: (frame.width?, frame.height?),
    })
    .ok()
    .map(|field| field.radius(RadiusPolicy::Inscribed))
}

pub(super) fn frame_field(
    frame: &CaptureMetadata,
) -> Option<(match_sky::Equatorial, match_sky::Angle)> {
    Some((frame_pointing(frame)?.2, inscribed_radius(frame)?))
}

/// Whether `candidate`'s centre lies inside `frame`'s inscribed field around
/// its pointing, or within [`UNKNOWN_FIELD_RADIUS_DEG`] of it when the field
/// is unknown.
fn centre_near(candidate: &TargetCandidate, frame: &CaptureMetadata) -> bool {
    let (Some(position), Some((_, _, pointing))) =
        (candidate_position(candidate), frame_pointing(frame))
    else {
        return false;
    };
    let radius = inscribed_radius(frame)
        .unwrap_or_else(|| match_sky::Angle::from_degrees(UNKNOWN_FIELD_RADIUS_DEG));
    is_framed(pointing, &Positioned { index: 0, position }, Membership::Circular { radius })
        .in_frame
}

pub(super) const fn state_order(state: &AssociationState) -> u8 {
    match state {
        AssociationState::Confirmed => 0,
        AssociationState::Suggested => 1,
        AssociationState::NeedsReview => 2,
        AssociationState::Unresolved => 3,
    }
}

/// Lowercased alphanumeric runs of `text`, split where letters meet digits, so
/// `M33`, `M 33` and `m-33` all read `["m", "33"]` and `M13` never reads as `M1`.
fn name_tokens(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut last: Option<char> = None;
    for c in text.to_lowercase().chars() {
        if !c.is_alphanumeric() {
            last = None;
            continue;
        }
        let same_run = last.is_some_and(|l| l.is_ascii_digit() == c.is_ascii_digit());
        match tokens.last_mut() {
            Some(token) if same_run => token.push(c),
            _ => tokens.push(c.to_string()),
        }
        last = Some(c);
    }
    tokens
}

/// Shortest single-token alias, in characters, that may match inside free text:
/// a bare `M` or `IC` is a catalogue prefix, not a name.
const MIN_NAME_CHARS: usize = 3;

/// Whether `object`, the free-text `OBJECT` of a frame, names `candidate`: one
/// of its designations or aliases appears in it as whole tokens, case and
/// punctuation aside (`M 33` in `M33 panel 2`, never `M1` in `M13`).
#[must_use]
pub fn object_names_candidate(candidate: &TargetCandidate, object: &str) -> bool {
    let haystack = name_tokens(object);
    let names = candidate
        .aliases
        .iter()
        .map(|alias| alias.normalized.as_str())
        .chain(std::iter::once(candidate.designation.as_str()));
    names.map(name_tokens).any(|needle| {
        (needle.len() > 1 || needle.iter().map(String::len).sum::<usize>() >= MIN_NAME_CHARS)
            && haystack.windows(needle.len()).any(|window| window == needle.as_slice())
    })
}

/// Whether the owner's three-way rule settles `assessment` without a person
/// (Q1, 2026-12-30): every light frame's `OBJECT` names the candidate, the
/// candidate's centre is inside every frame's field, and every frame's pointing
/// is inside its footprint. Read from the evidence, so it holds for a seed hit
/// whose state the seed cap holds at `NeedsReview`. Anything less stays for the
/// user to confirm.
#[must_use]
pub fn settles_without_review(assessment: &TargetAssessment, frames: &[CaptureMetadata]) -> bool {
    let lights: Vec<&CaptureMetadata> =
        frames.iter().filter(|frame| frame.is_light() == Some(true)).collect();
    let named = !lights.is_empty()
        && lights.iter().all(|frame| {
            frame
                .object
                .as_deref()
                .is_some_and(|object| object_names_candidate(&assessment.candidate, object))
        });
    let held = |want: fn(&EvidenceItem) -> bool| assessment.evidence.iter().any(want);
    named
        && held(|e| matches!(e, EvidenceItem::Coordinates { qualified: true, .. }))
        && held(|e| matches!(e, EvidenceItem::Footprint { qualified: true, .. }))
}
