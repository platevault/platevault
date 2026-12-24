//! A Target's Fit in a rig's field.

use crate::{AngularSize, FieldOfView, Fit, FitUnknownReason, FIT_MIN_COVERAGE};

/// A Target's Fit in a rig's field (PLAN-TGT-FR-11). Coverage is the major
/// axis as a share of the field's shorter side: at most 1 the Target fits one
/// field and reads "fits" from 25% coverage, "tiny" below it. Larger, it
/// needs a grid of fields covering its major axis along both sides of the
/// field, since nothing fixes its orientation in the frame. A rig without a
/// field of view, then a Target without a catalogued size, reads "-" with
/// the reason.
#[must_use]
pub fn fit(size: Option<AngularSize>, field: Option<FieldOfView>) -> Fit {
    let positive = |value: f64| value.is_finite() && value > 0.0;
    let Some(field) = field.filter(|field| positive(field.width_deg) && positive(field.height_deg))
    else {
        return Fit::Unknown { reason: FitUnknownReason::FieldOfViewUnknown };
    };
    let Some(major) = size.map(|size| size.major_arcmin).filter(|major| positive(*major)) else {
        return Fit::Unknown { reason: FitUnknownReason::SizeUnknown };
    };
    let (width, height) = (field.width_deg * 60.0, field.height_deg * 60.0);
    let coverage = major / width.min(height);
    if coverage > 1.0 {
        let panels = fields_across(major, width).saturating_mul(fields_across(major, height));
        Fit::Panels { coverage, panels }
    } else if coverage >= FIT_MIN_COVERAGE {
        Fit::Fits { coverage }
    } else {
        Fit::Tiny { coverage }
    }
}

/// Fields side by side, without overlap, that span `extent` (both positive
/// and finite, in the same unit).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn fields_across(extent: f64, side: f64) -> u32 {
    // A positive finite ratio rounded up; `as` saturates beyond `u32::MAX`.
    (extent / side).ceil() as u32
}
