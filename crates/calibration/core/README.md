# calibration-match

Rust library that picks calibration masters for an astrophotography light
session. It ranks dark, flat and bias masters by how well their acquisition
metadata fits the session. It reads no images and touches no files: you pass
in metadata you already extracted.

- **Matching**: `suggest` and `batch_suggest` score each master per frame type.
  Hard dimensions (gain, offset, filter, binning, optic train) exclude a
  master. Soft dimensions (exposure, temperature, rotation, observing night,
  master age) lower its confidence instead.
- **Ranking**: every match carries a confidence in `[0.0, 1.0]`, the matched
  and mismatched dimensions, and a selection reason.
- **Assignment**: `assign::evaluate_assign` checks one session and master
  pair, with an optional override for incompatible dimensions.
- **Rotation**: `flat_light_rotation_match` compares mechanical rotator angles
  (`ROTATANG`) and warns on any deviation.
- **Families**: `families` holds tolerance, age, thermal and orientation rules
  for grouping calibration sessions.

All tolerances come from `MatchingRuleConfig`, whose `Default` holds the
built-in values.

## Example

```rust
use calibration_match::{suggest, CalibrationKind, MasterInfo, MatchingRuleConfig, SessionInfo};

let session = SessionInfo {
    id: "light-1".into(),
    session_type: "light".into(),
    gain: Some(100.0),
    offset: Some(50.0),
    exposure_s: Some(300.0),
    temp_c: Some(-10.0),
    ..Default::default()
};
let dark = MasterInfo {
    id: "dark-1".into(),
    kind: CalibrationKind::Dark,
    gain: Some(100.0),
    offset: Some(50.0),
    exposure_s: Some(300.0),
    temp_c: Some(-10.0),
    filter: None,
    rotation_deg: None,
    binning: None,
    optic_train: None,
    camera_body_id: None,
    source_session_id: None,
    observing_night_date: None,
};

let matches = suggest(&session, &[dark], &[], &MatchingRuleConfig::default()).unwrap();
assert_eq!(matches[0].master_id, "dark-1");
```

## Licence

[MPL-2.0](LICENSE).
