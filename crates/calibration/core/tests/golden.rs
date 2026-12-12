// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: MPL-2.0

//! Golden tests: pin the engine's observable output on a fixed fixture set.
//!
//! The golden file was recorded before the crate was prepared for
//! publishing; any behaviour change fails here. Regenerate on purpose with
//! `UPDATE_GOLDEN=1 cargo test -p calibration-match --test golden`.

use std::fmt::Write as _;

use calibration_match::assign::evaluate_assign;
use calibration_match::families::{
    dark_bias_age_state, dark_exposure_tolerance_us, flat_age_state,
};
use calibration_match::ranking::{multi_kind_suggest_status, night_distance, suggest_status};
use calibration_match::{
    batch_suggest, flat_light_rotation_match, CalibrationKind, MasterInfo, MatchingRuleConfig,
    SessionInfo,
};

fn light(id: &str, exposure_s: f64, temp_c: f64, rotation_deg: Option<f64>) -> SessionInfo {
    SessionInfo {
        id: id.to_owned(),
        session_type: "light".to_owned(),
        gain: Some(100.0),
        offset: Some(50.0),
        exposure_s: Some(exposure_s),
        temp_c: Some(temp_c),
        filter: Some("Ha".to_owned()),
        rotation_deg,
        binning: Some("1x1".to_owned()),
        optic_train: Some("ot-1".to_owned()),
        camera_body_id: None,
        observing_night_date: Some("2026-03-10".to_owned()),
        has_observer_location: true,
        has_exposure_start_utc: true,
    }
}

#[allow(clippy::too_many_arguments)]
fn master(
    id: &str,
    kind: CalibrationKind,
    gain: f64,
    exposure_s: Option<f64>,
    temp_c: Option<f64>,
    filter: Option<&str>,
    rotation_deg: Option<f64>,
    night: Option<&str>,
) -> MasterInfo {
    MasterInfo {
        id: id.to_owned(),
        kind,
        gain: Some(gain),
        offset: Some(50.0),
        exposure_s,
        temp_c,
        filter: filter.map(str::to_owned),
        rotation_deg,
        binning: Some("1x1".to_owned()),
        optic_train: Some("ot-1".to_owned()),
        camera_body_id: None,
        source_session_id: None,
        observing_night_date: night.map(str::to_owned),
    }
}

fn sessions() -> Vec<SessionInfo> {
    let mut mixed = light("s-mixed", 300.0, -10.0, None);
    "mixed".clone_into(&mut mixed.session_type);
    let mut sparse = light("s-sparse", 300.0, -10.0, None);
    sparse.temp_c = None;
    sparse.filter = None;
    sparse.observing_night_date = None;
    sparse.has_observer_location = false;
    vec![
        light("s-1", 300.0, -10.0, Some(90.0)),
        light("s-2", 120.0, -5.0, Some(359.9)),
        mixed,
        sparse,
    ]
}

fn masters() -> Vec<MasterInfo> {
    use CalibrationKind::{Bias, Dark, DarkFlat, Flat};
    vec![
        master("d-exact", Dark, 100.0, Some(300.0), Some(-10.0), None, None, Some("2026-03-01")),
        master("d-warm", Dark, 100.0, Some(300.0), Some(-6.0), None, None, Some("2026-02-01")),
        master("d-short", Dark, 100.0, Some(120.0), Some(-5.0), None, None, Some("2026-03-09")),
        master("d-gain", Dark, 200.0, Some(300.0), Some(-10.0), None, None, None),
        master("f-ha", Flat, 100.0, Some(2.0), None, Some("Ha"), Some(90.0), Some("2026-03-10")),
        master(
            "f-ha-seam",
            Flat,
            100.0,
            Some(2.0),
            None,
            Some("Ha"),
            Some(0.1),
            Some("2026-03-08"),
        ),
        master(
            "f-oiii",
            Flat,
            100.0,
            Some(2.0),
            None,
            Some("OIII"),
            Some(90.0),
            Some("2026-03-10"),
        ),
        master("b-1", Bias, 100.0, Some(0.0), None, None, None, Some("2026-01-15")),
        master("b-gain", Bias, 0.0, Some(0.0), None, None, None, Some("2026-03-10")),
        master("df-1", DarkFlat, 100.0, Some(2.0), None, None, None, None),
    ]
}

fn render() -> String {
    let config = MatchingRuleConfig::default();
    let sessions = sessions();
    let masters = masters();
    let mut out = String::new();

    for item in batch_suggest(&sessions, &masters, &[], &config) {
        writeln!(out, "## suggest {}", item.session_id).unwrap();
        match item.result {
            Ok(matches) => {
                writeln!(out, "status {}", suggest_status(&matches)).unwrap();
                writeln!(out, "multi_status {}", multi_kind_suggest_status(&matches)).unwrap();
                writeln!(out, "{}", serde_json::to_string_pretty(&matches).unwrap()).unwrap();
            }
            Err(code) => writeln!(out, "error {code}").unwrap(),
        }
    }

    for session in &sessions {
        for m in &masters {
            for override_flag in [false, true] {
                let decision = evaluate_assign(session, m, override_flag, &config);
                writeln!(out, "assign {} {} {override_flag} {decision:?}", session.id, m.id)
                    .unwrap();
            }
        }
    }

    for (flat, light, required) in [
        (Some(90.0), Some(90.0), false),
        (Some(90.0), Some(91.5), false),
        (None, Some(90.0), false),
        (None, Some(90.0), true),
    ] {
        writeln!(
            out,
            "rotation {flat:?} {light:?} {required} {:?}",
            flat_light_rotation_match(flat, light, required)
        )
        .unwrap();
    }

    for us in [0_u64, 1_000_000, 300_000_000, 600_000_000] {
        writeln!(out, "dark_tolerance {us} {}", dark_exposure_tolerance_us(us)).unwrap();
    }
    for days in [0_u32, 30, 90, 200] {
        writeln!(out, "dark_bias_age {days} {:?}", dark_bias_age_state(days, 30, 180)).unwrap();
    }
    for nights in [0_u32, 1, 3, 8] {
        writeln!(out, "flat_age {nights} {:?}", flat_age_state(nights, 7)).unwrap();
    }
    for (a, b) in
        [("2026-03-10", "2026-03-01"), ("2026-03-10", "bad"), ("2025-12-31", "2026-01-01")]
    {
        writeln!(out, "night_distance {a} {b} {:?}", night_distance(a, b)).unwrap();
    }
    out
}

#[test]
fn output_matches_golden() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/engine.txt");
    let actual = render();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(path).expect("golden file missing");
    // A checkout may convert line endings; the fixture is LF.
    let expected = expected.replace("\r\n", "\n");
    assert_eq!(actual, expected, "engine output drifted from tests/golden/engine.txt");
}
