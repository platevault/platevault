use super::{capture_date, captured_on, CaptureMetadata};

fn day(text: &str) -> time::Date {
    time::Date::parse(text, super::DATE).unwrap()
}

#[test]
fn whole_dates_and_timestamps_are_read() {
    assert_eq!(capture_date("2026-09-01"), Some(day("2026-09-01")));
    assert_eq!(capture_date(" 2026-09-01T22:00:00 "), Some(day("2026-09-01")));
    assert_eq!(capture_date("2026-09-01T22:00:00.123456"), Some(day("2026-09-01")));
    assert_eq!(capture_date("2026-09-01T22:00:00Z"), Some(day("2026-09-01")));
}

#[test]
fn an_offset_moves_the_timestamp_to_its_utc_day() {
    assert_eq!(capture_date("2026-09-01T00:30:00+02:00"), Some(day("2026-08-31")));
    assert_eq!(capture_date("2026-08-31T23:30:00-02:00"), Some(day("2026-09-01")));
}

#[test]
fn malformed_values_have_no_date() {
    for text in [
        "2026-09-01T99:99:99",
        "2026-09-01garbage",
        "2026-09-01T22:00",
        "2026-09-01T22:00:00+25:00",
        "2026-13-01",
        "",
        "yesterday",
    ] {
        assert_eq!(capture_date(text), None, "{text:?}");
    }
}

#[test]
fn a_malformed_date_obs_falls_back_to_date_loc_then_none() {
    let both = CaptureMetadata {
        date_obs: Some("2026-09-01T99:99:99".into()),
        date_local: Some("2026-08-15T21:00:00".into()),
        ..CaptureMetadata::default()
    };
    assert_eq!(captured_on(&both), Some(day("2026-08-15")));
    let neither =
        CaptureMetadata { date_obs: Some("2026-09-01x".into()), ..CaptureMetadata::default() };
    assert_eq!(captured_on(&neither), None);
    assert_eq!(captured_on(&CaptureMetadata::default()), None, "no date at all");
}

/// `Rfc3339` in `time` 0.3.54 skips the separator byte unchecked; a
/// zoned DATE-OBS with another separator is not a date.
#[test]
fn a_zoned_timestamp_needs_its_t_separator() {
    for text in ["2026-09-01X22:00:00Z", "2026-09-01 22:00:00Z", "2026-09-01t22:00:00+02:00"] {
        assert_eq!(capture_date(text), None, "{text:?}");
    }
    let header = CaptureMetadata {
        date_obs: Some("2026-09-01X22:00:00Z".into()),
        date_local: Some("2026-08-15T21:00:00".into()),
        ..CaptureMetadata::default()
    };
    assert_eq!(captured_on(&header), Some(day("2026-08-15")));
}

/// A timestamp whose UTC day leaves the supported year range is no date,
/// never a panic.
#[test]
fn a_utc_day_out_of_range_falls_back_to_date_loc() {
    assert_eq!(capture_date("9999-12-31T23:30:00-02:00"), None);
    assert_eq!(capture_date("-9999-01-01T00:30:00+02:00"), None);
    assert_eq!(capture_date("9999-12-31T21:30:00-02:00"), Some(day("9999-12-31")));
    let header = CaptureMetadata {
        date_obs: Some("9999-12-31T23:30:00-02:00".into()),
        date_local: Some("2026-08-15".into()),
        ..CaptureMetadata::default()
    };
    assert_eq!(captured_on(&header), Some(day("2026-08-15")));
}
