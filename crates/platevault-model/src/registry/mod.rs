// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The constants TypeScript receives (ADR 0012, section 3). The desktop shell
//! folds [`exports`] into the specta builder with one `.constant(name, value)`
//! per entry, so the generated bindings carry each value and no TypeScript
//! file retypes it. A new registry constant adds one line here.

pub mod moon_avoidance;
pub mod moon_penalty;
pub mod sky_darkness;

use serde::Serialize;
use serde_json::{json, Value};

use crate::camera_response::{BAYER_RESPONSE, INTEGRATION_STEP_NM};
use crate::passband::{
    MAX_PASSBANDS, MODEL_TUNED_CENTRE_MAX_NM, MODEL_TUNED_CENTRE_MIN_NM, NAMED_PASSBANDS,
    PASSBAND_CENTRE_MAX_NM, PASSBAND_CENTRE_MIN_NM, PASSBAND_FWHM_MAX_NM, PASSBAND_FWHM_MIN_NM,
    STANDARD_FILTERS, STANDARD_LINES, STANDARD_WIDTHS_NM,
};
use crate::registry::moon_avoidance::{
    MOON_AVOIDANCE_DEFAULTS, MOON_AVOIDANCE_RANGES, SYNODIC_DAYS,
};
use crate::Band;
use crate::{
    BuiltinPreset, Catalogue, Darkness, PlanCriteriaLimits, PlanCriteriaValues, ProjectLifecycle,
};

fn value<T: Serialize + ?Sized>(constant: &T) -> Value {
    serde_json::to_value(constant).expect("a registry constant serialises")
}

/// Each darkness level's Sun angle below the horizon, keyed by its wire name.
fn darkness_sun_angles() -> Value {
    Value::Object(
        Darkness::ALL
            .iter()
            .map(|level| {
                let name =
                    value(level).as_str().expect("a level serialises as a string").to_owned();
                (name, json!(level.sun_angle_deg()))
            })
            .collect(),
    )
}

/// Every exported constant as (TypeScript name, JSON value), in a fixed order.
#[must_use]
pub fn exports() -> Vec<(&'static str, Value)> {
    vec![
        ("STANDARD_LINES", value(&STANDARD_LINES)),
        ("STANDARD_WIDTHS_NM", value(&STANDARD_WIDTHS_NM)),
        ("NAMED_PASSBANDS", value(&NAMED_PASSBANDS)),
        ("STANDARD_FILTERS", value(&STANDARD_FILTERS)),
        ("BORTLE_CLASSES", value(&sky_darkness::BORTLE_CLASSES)),
        ("ASSUMED_BORTLE_CLASS", value(&sky_darkness::ASSUMED_BORTLE_CLASS)),
        ("SQM_OVERRIDE_RANGE", value(&sky_darkness::SQM_OVERRIDE_RANGE)),
        (
            "PASSBAND_LIMITS",
            json!({
                "centreMinNm": PASSBAND_CENTRE_MIN_NM,
                "centreMaxNm": PASSBAND_CENTRE_MAX_NM,
                "fwhmMinNm": PASSBAND_FWHM_MIN_NM,
                "fwhmMaxNm": PASSBAND_FWHM_MAX_NM,
                "maxPassbands": MAX_PASSBANDS,
                "modelTunedCentreMinNm": MODEL_TUNED_CENTRE_MIN_NM,
                "modelTunedCentreMaxNm": MODEL_TUNED_CENTRE_MAX_NM,
            }),
        ),
        ("MOON_PENALTY_THRESHOLDS", value(&moon_penalty::MOON_PENALTY_THRESHOLDS)),
        ("MOON_PENALTY_RANGES", value(&moon_penalty::MOON_PENALTY_RANGES)),
        ("MOON_MODEL_DEFAULT", value(&moon_penalty::MOON_MODEL_DEFAULT)),
        ("MOON_SAMPLE_INTERVAL_MIN", value(&moon_penalty::MOON_SAMPLE_INTERVAL_MIN)),
        ("BAYER_RESPONSE", value(&BAYER_RESPONSE)),
        ("INTEGRATION_STEP_NM", value(&INTEGRATION_STEP_NM)),
        ("BANDS", value(&Band::ALL)),
        ("PROJECT_LIFECYCLES", value(&ProjectLifecycle::ALL)),
        ("DARKNESS_LEVELS", value(&Darkness::ALL)),
        ("DARKNESS_SUN_ANGLES", darkness_sun_angles()),
        ("PLAN_CRITERIA_LIMITS", value(&PlanCriteriaLimits::LIMITS)),
        ("PLAN_CRITERIA_SEED", value(&PlanCriteriaValues::SEED)),
        ("BUILTIN_PRESETS", value(&BuiltinPreset::ALL)),
        ("PLANNER_CATALOGUES", value(&Catalogue::ALL)),
        ("MOON_AVOIDANCE_DEFAULTS", value(&MOON_AVOIDANCE_DEFAULTS)),
        ("MOON_AVOIDANCE_RANGES", value(&MOON_AVOIDANCE_RANGES)),
        ("SYNODIC_DAYS", value(&SYNODIC_DAYS)),
    ]
}

#[cfg(test)]
mod tests {
    use super::exports;
    use serde_json::json;

    #[test]
    fn export_names_are_unique_and_shapes_are_camel_case() {
        let all = exports();
        let mut names: Vec<_> = all.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all.len());
        let filters = &all.iter().find(|(n, _)| *n == "STANDARD_FILTERS").unwrap().1;
        assert_eq!(filters[0]["passbands"][0]["centreNm"], 656.3);
        assert_eq!(filters[0]["id"], "L_EXTREME");
        let bayer = &all.iter().find(|(n, _)| *n == "BAYER_RESPONSE").unwrap().1;
        assert_eq!(bayer[1]["pixelShare"], 2.0);
        assert_eq!(bayer[2]["sigmaNm"], 35.0);
        let limits = &all.iter().find(|(n, _)| *n == "MOON_PENALTY_THRESHOLDS").unwrap().1;
        assert_eq!(limits["notPossibleSeparationDeg"], 5.0);
        assert_eq!(limits["failing"], 3.0);
        let find = |name: &str| all.iter().find(|(n, _)| *n == name).unwrap().1.clone();
        assert_eq!(find("BANDS"), json!(["L", "R", "G", "B", "Ha", "SII", "OIII"]));
        assert_eq!(find("PROJECT_LIFECYCLES"), json!(["open", "closing", "closed", "archived"]));
        assert_eq!(find("DARKNESS_LEVELS"), json!(["civil", "nautical", "astronomical"]));
        assert_eq!(find("PLANNER_CATALOGUES")[0], "messier");
        assert_eq!(find("BUILTIN_PRESETS")[6], "fits_nicely");
        assert_eq!(
            find("DARKNESS_SUN_ANGLES"),
            json!({"civil": 6.0, "nautical": 12.0, "astronomical": 18.0})
        );
        assert_eq!(find("PLAN_CRITERIA_LIMITS")["altitudeMaxDeg"], 89.9);
        let seed = find("PLAN_CRITERIA_SEED");
        assert_eq!(seed["minAltitudeDeg"], 30.0);
        assert_eq!(seed["minDurationMinutes"], 60);
        assert_eq!(seed["moon"]["Ha"]["distanceDeg"], 50.0);
        let moon = &all.iter().find(|(n, _)| *n == "MOON_AVOIDANCE_DEFAULTS").unwrap().1;
        assert_eq!(
            moon[3],
            serde_json::json!({"band": "B", "distanceDeg": 160.0, "widthDays": 16.0})
        );
        assert_eq!(moon[5]["band"], "SII");
    }
}
