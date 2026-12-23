use super::*;
use crate::{BandGrade, Fit, FitUnknownReason};

#[test]
fn best_window_is_the_clear_span_of_the_band_with_most_clear_minutes() {
    use time::macros::datetime;
    let at = |h: u8| datetime!(2026-10-10 18:00 UTC) + time::Duration::hours(i64::from(h));
    // Two windows, 1 h at 20:00 and 3 h at 23:00: the span covers both and the gap.
    let spans = [(at(2), at(3)), (at(5), at(8))];
    let span = BestWindow { start_utc: at(2), end_utc: at(8) };
    assert_eq!(span_of(&spans), Some(span.clone()));
    assert_eq!(span_of(&[]), None);

    let state = |band, clear_minutes| BandState { band, grade: BandGrade::Good, clear_minutes };
    let window = |from: u8, to: u8| Some(BestWindow { start_utc: at(from), end_utc: at(to) });
    let bands = [
        (state(Band::L, 60), (0, 0), window(0, 1)),
        (state(Band::Ha, 240), (0, 0), Some(span.clone())),
        (state(Band::Oiii, 240), (0, 0), window(9, 10)),
        (state(Band::R, 0), (0, 0), window(11, 12)),
    ];
    // Ha has the most clear minutes and wins the tie with OIII; R has none.
    assert_eq!(best_window_of(&bands), Some(span));
    assert_eq!(best_window_of(&[(state(Band::L, 0), (0, 0), window(0, 1))]), None);
}

/// `clear_span` over real windows: several in one band, gaps between them,
/// listed out of order, so neither the shortest nor the longest single window
/// nor a min/max swap gives the span from the first start to the last end.
#[test]
fn clear_span_covers_every_window_of_the_band_with_gaps() {
    use crate::WindowKey;
    use time::macros::{date, datetime};
    use uuid::Uuid;
    let base = datetime!(2026-10-10 18:00 UTC);
    let at = |minutes: i64| base + time::Duration::minutes(minutes);
    let window = |from: i64, to: i64| ObservingWindow {
        key: WindowKey::new(Uuid::nil(), Uuid::nil(), at(from)).unwrap(),
        start_utc: at(from),
        end_utc: at(to),
        start_local: at(from),
        end_local: at(to),
        time_zone: "UTC".into(),
        duration_minutes: u32::try_from(to - from).unwrap(),
        night: date!(2026 - 10 - 10),
        site_name: "Backyard".into(),
        peak_altitude_deg: 60.0,
    };
    // 60 min at 120..180, 180 min at 300..480 (longest), 30 min at 540..570 (shortest),
    // 45 min at 600..645 (latest end), with a gap before each later window.
    let windows = [window(300, 480), window(120, 180), window(600, 645), window(540, 570)];
    let span = BestWindow { start_utc: at(120), end_utc: at(645) };
    assert_eq!(clear_span(&windows), Some(span.clone()));
    // A single window is its own span; no windows give none.
    assert_eq!(
        clear_span(&windows[..1]),
        Some(BestWindow { start_utc: at(300), end_utc: at(480) })
    );
    assert_eq!(clear_span(&[]), None);

    // Through the band choice: the band with the most clear minutes wins
    // with its whole span, and the earlier band wins an equal tie.
    let clear: u32 = windows.iter().map(|w| w.duration_minutes).sum();
    let state = |band, clear_minutes| BandState { band, grade: BandGrade::Good, clear_minutes };
    let bands = [
        (state(Band::L, 100), (0, 0), clear_span(&windows[..1])),
        (state(Band::Ha, clear), (0, 0), clear_span(&windows)),
        (state(Band::Oiii, clear), (0, 0), clear_span(&windows[..2])),
    ];
    assert_eq!(best_window_of(&bands), Some(span));
}

#[test]
fn fit_sorts_by_the_best_known_coverage() {
    let rig = |fit| RigFit { equipment_id: Uuid::nil(), rig_name: String::new(), fit };
    let unknown = Fit::Unknown { reason: FitUnknownReason::SizeUnknown };
    assert_eq!(best_coverage(&[rig(unknown), rig(Fit::Tiny { coverage: 0.1 })]), Some(0.1));
    assert_eq!(
        best_coverage(&[
            rig(Fit::Fits { coverage: 0.5 }),
            rig(Fit::Panels { coverage: 2.0, panels: 4 })
        ]),
        Some(2.0)
    );
    assert_eq!(best_coverage(&[rig(unknown)]), None);
    assert_eq!(best_coverage(&[]), None);
}

#[test]
fn natural_order_compares_digit_runs_by_value() {
    let mut names = vec!["M 10", "m 2", "M 1", "NGC 224", "IC 1396", "M 02x"];
    names.sort_by(|a, b| natural(a, b));
    assert_eq!(names, ["IC 1396", "M 1", "m 2", "M 02x", "M 10", "NGC 224"]);
}

/// A suited broadband band recommends broadband; otherwise a suited
/// narrowband band, even a marginal one, recommends narrowband only.
#[test]
fn recommendation_follows_the_suited_bands() {
    let state = |band, grade| BandState { band, grade, clear_minutes: 0 };
    let mut bands = vec![state(Band::L, BandGrade::Poor), state(Band::Ha, BandGrade::Marginal)];
    assert_eq!(recommendation(&bands), Recommendation::NarrowbandOnly);
    bands[0].grade = BandGrade::Marginal;
    assert_eq!(recommendation(&bands), Recommendation::BroadbandOk);
    for band in &mut bands {
        band.grade = BandGrade::Poor;
    }
    assert_eq!(recommendation(&bands), Recommendation::AvoidTonight);
}
