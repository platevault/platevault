//! The shared deep merge every Undo-able settings write goes through (063
//! FR-029): array elements meet by their stable key, never by position.

use persistence_library::keep_unknown;
use serde_json::json;

#[test]
fn array_elements_merge_by_key_and_unkeyed_ones_are_written_whole() {
    let stored = json!({
        "choices": [
            {"role": "captures", "locationId": "a", "future": 1},
            {"role": "calibration", "locationId": "b", "later": 2},
        ],
        "plain": [{"x": 1, "kept": true}],
    });
    // Reordered, one role added, and an unkeyed element rewritten.
    let mut next = json!({
        "choices": [
            {"role": "calibration", "locationId": "b"},
            {"role": "results", "locationId": "c"},
            {"role": "captures", "locationId": "a"},
        ],
        "plain": [{"x": 2}],
    });
    keep_unknown(&stored, &mut next);
    assert_eq!(
        next,
        json!({
            "choices": [
                {"role": "calibration", "locationId": "b", "later": 2},
                {"role": "results", "locationId": "c"},
                {"role": "captures", "locationId": "a", "future": 1},
            ],
            "plain": [{"x": 2}],
        })
    );
}

#[test]
fn a_key_held_twice_meets_its_stored_elements_in_order() {
    let stored = json!([{"role": "captures", "n": 1}, {"role": "captures", "n": 2}]);
    let mut next = json!([{"role": "captures"}, {"role": "captures"}]);
    keep_unknown(&stored, &mut next);
    assert_eq!(next, json!([{"role": "captures", "n": 1}, {"role": "captures", "n": 2}]));
}
