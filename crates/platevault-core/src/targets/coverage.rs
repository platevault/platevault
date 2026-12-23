//! How well a candidate's extent and the frames' field(s) fit each other.
//!
//! Two fractions grade a candidate, measured on the union of the fields of
//! every frame given (one session, or all panels of a mosaic):
//! `cover`, the share of the object's area inside the field(s), and `fill`,
//! the share of the field(s) the object occupies. A whole object has a high
//! cover; a part of a large object has a low cover and, when it dominates the
//! field, a high fill. The thresholds below are one balance, tuned against the
//! fixture table in `tests/targets.rs`.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Cover from which a candidate is a whole object in the field.
/// A frame never shows an object's faint outskirts, so 0.8 counts as whole.
pub const WHOLE_COVER: f64 = 0.8;
/// Smallest fill of a whole object that is offered when no frame points at it:
/// a small satellite that takes under a tenth of the field is not what the
/// session is about. A whole object at a pointing is offered whatever its fill
/// (M 57 in a wide field); fill then only ranks it. A small
/// object beside a larger host (M 32 in an M 31 frame) is offered but ranks
/// below it until it fills `CONTAINED_MIN_FILL`.
pub const WHOLE_MIN_FILL: f64 = 0.10;
/// Smallest fill of a partial object covering the pointing that is offered as
/// "part of X": the object dominates the field.
pub const PART_MIN_FILL: f64 = 0.5;
/// Smallest cover of a partial object offered without dominating the field,
/// which is how an object centred just outside the field still shows.
pub const EDGE_MIN_COVER: f64 = 0.25;
/// Fill from which a whole object dominates the field and may lead a larger
/// host object: a typical field is not filled by a small satellite.
pub const CONTAINED_MIN_FILL: f64 = 0.30;

/// Samples per axis of the grids that estimate the areas.
/// shortcut: a 48 × 48 grid per shape (about 2 % per fraction); raise it, or
/// intersect analytically, if a fraction ever has to be exact.
const GRID: usize = 48;

/// Cover and fill of one candidate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Coverage {
    pub cover: f64,
    pub fill: f64,
}

impl Coverage {
    /// Whether the frames show only a part of the object.
    pub(super) fn part(self) -> bool {
        self.cover < WHOLE_COVER
    }

    /// Whether the object dominates the field: it may lead a larger host.
    pub(super) fn dominates(self) -> bool {
        if self.part() {
            self.fill >= PART_MIN_FILL
        } else {
            self.fill >= CONTAINED_MIN_FILL
        }
    }

    /// Ranking score: a whole object by fill, a part by fill × √cover.
    pub(super) fn score(self) -> f64 {
        if self.part() {
            self.fill * self.cover.sqrt()
        } else {
            self.fill
        }
    }

    /// Whether a seed object with this coverage is offered; `on_pointing` is
    /// whether its footprint holds a frame's pointing.
    pub(super) fn offered(self, on_pointing: bool) -> bool {
        if self.part() {
            (on_pointing && self.fill >= PART_MIN_FILL) || self.cover >= EDGE_MIN_COVER
        } else {
            on_pointing || self.fill >= WHOLE_MIN_FILL
        }
    }
}

/// A field in the object's frame: centre east/north (arcmin) and radius.
struct Disc {
    x: f64,
    y: f64,
    r: f64,
}

/// Cover and fill of `candidate` over the fields of `frames`; `None` without a
/// position, a measured extent (both axes) or any frame with pointing and field.
#[allow(clippy::cast_precision_loss)]
pub(super) fn coverage(
    candidate: &TargetCandidate,
    frames: &[CaptureMetadata],
) -> Option<Coverage> {
    let size = candidate.angular_size.as_ref()?;
    let centre = candidate_position(candidate)?;
    let major = size.major_arcmin / 2.0;
    let minor = (size.minor_arcmin? / 2.0).min(major);
    if !(major.is_finite() && minor.is_finite() && minor > 0.0) {
        return None;
    }
    // Without a position angle an elongated extent is the circle of its minor axis.
    let (a, b, pa) = match size.pa_deg.filter(|_| minor < major) {
        Some(pa) => (major, minor, pa.to_radians()),
        None => (minor, minor, 0.0),
    };
    let (sin, cos) = pa.sin_cos();
    let mut discs: Vec<Disc> = Vec::new();
    for frame in frames {
        let Some((pointing, radius)) = frame_field(frame) else { continue };
        let Some(plane) = match_sky::gnomonic_project(centre, pointing) else { continue };
        let scale = 60.0 * 1.0_f64.to_degrees();
        let (east, north) = (plane.east * scale, plane.north * scale);
        // Into the ellipse's own axes: x along the major axis, y across it.
        let disc = Disc {
            x: east * sin + north * cos,
            y: east * cos - north * sin,
            r: radius.degrees() * 60.0,
        };
        if !discs
            .iter()
            .any(|d| (d.x - disc.x).hypot(d.y - disc.y) < 0.05 && (d.r - disc.r).abs() < 0.05)
        {
            discs.push(disc);
        }
    }
    if discs.is_empty() {
        return None;
    }
    let inside_fields = |x: f64, y: f64| discs.iter().any(|d| (x - d.x).hypot(y - d.y) <= d.r);
    let steps = grid_steps();
    // Cover: the object's own grid, so a small object is sampled finely.
    let (mut in_object, mut in_both) = (0.0_f64, 0.0_f64);
    for &u in &steps {
        for &v in &steps {
            if u.mul_add(u, v * v) <= 1.0 {
                in_object += 1.0;
                in_both += f64::from(u8::from(inside_fields(u * a, v * b)));
            }
        }
    }
    let cover = in_both / in_object;
    // Field area: the fields' own grid. Fill is the covered object area over it.
    let (min_x, max_x) = discs
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), d| (lo.min(d.x - d.r), hi.max(d.x + d.r)));
    let (min_y, max_y) = discs
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), d| (lo.min(d.y - d.r), hi.max(d.y + d.r)));
    let mut field_points = 0.0_f64;
    for &u in &steps {
        for &v in &steps {
            let x = min_x + u.mul_add(0.5, 0.5) * (max_x - min_x);
            let y = min_y + v.mul_add(0.5, 0.5) * (max_y - min_y);
            field_points += f64::from(u8::from(inside_fields(x, y)));
        }
    }
    let field_area = field_points / (GRID * GRID) as f64 * (max_x - min_x) * (max_y - min_y);
    let object_area = std::f64::consts::PI * a * b;
    let fill = if field_area > 0.0 { (cover * object_area / field_area).min(1.0) } else { 0.0 };
    Some(Coverage { cover, fill })
}

/// Cell centres of a `GRID` × `GRID` grid over [-1, 1].
#[allow(clippy::cast_precision_loss)]
fn grid_steps() -> Vec<f64> {
    (0..GRID).map(|i| (i as f64 + 0.5) / GRID as f64 * 2.0 - 1.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn cov(cover: f64, fill: f64) -> Coverage {
        Coverage { cover, fill }
    }

    /// Each threshold flips the outcome just across it.
    #[test]
    fn outcomes_flip_at_the_thresholds() {
        let eps = 0.001;
        // Whole object off the pointing: offered from WHOLE_MIN_FILL.
        assert!(!cov(1.0, WHOLE_MIN_FILL - eps).offered(false));
        assert!(cov(1.0, WHOLE_MIN_FILL + eps).offered(false));
        // At the pointing it is offered however small it fills.
        assert!(cov(1.0, 0.0).offered(true));
        // Whole from WHOLE_COVER; below it a part, scored differently.
        assert!(!cov(WHOLE_COVER + eps, 0.5).part());
        assert!(cov(WHOLE_COVER - eps, 0.5).part());
        // A part covering the pointing: offered from PART_MIN_FILL.
        assert!(!cov(0.1, PART_MIN_FILL - eps).offered(true));
        assert!(cov(0.1, PART_MIN_FILL + eps).offered(true));
        // Without the pointing it needs EDGE_MIN_COVER.
        assert!(!cov(EDGE_MIN_COVER - eps, 0.9).offered(false));
        assert!(cov(EDGE_MIN_COVER + eps, 0.01).offered(false));
        // A contained whole object dominates the field from CONTAINED_MIN_FILL.
        assert!(!cov(1.0, CONTAINED_MIN_FILL - eps).dominates());
        assert!(cov(1.0, CONTAINED_MIN_FILL + eps).dominates());
    }

    /// A field half covering a large object and filled by it suggests it over a
    /// small satellite that is mostly outside; the reverse when the satellite
    /// fills the field and the host only grazes it.
    #[test]
    fn partial_coverage_of_the_host_weighs_against_the_contained_object() {
        let host = cov(0.5, 0.8);
        let satellite = cov(0.1, 0.02);
        assert!(host.dominates() && host.score() > satellite.score());
        assert!(!satellite.offered(false));
        let host = cov(0.02, 0.6);
        let satellite = cov(1.0, 0.5);
        assert!(satellite.dominates() && satellite.score() > host.score());
        // A satellite filling less than CONTAINED_MIN_FILL stays below the host.
        let shy = cov(1.0, CONTAINED_MIN_FILL - 0.05);
        assert!(!shy.dominates() && host.dominates());
    }
}
