// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Proptest invariant for `crates/patterns`: no panic on arbitrary `PatternPart`
//! input (resolve + validate).

use std::collections::HashMap;

use patterns::{resolve_v1, PatternPart, V1_REGISTRY};
use proptest::prelude::*;

/// Strategy producing an arbitrary `PatternPart` — may be valid or not.
fn arb_pattern_part() -> impl Strategy<Value = PatternPart> {
    (
        any::<String>(), // id
        prop_oneof![Just("token".to_owned()), Just("separator".to_owned()), any::<String>()],
        any::<String>(), // value
    )
        .prop_map(|(id, kind, value)| PatternPart { id, kind, value })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// `resolve_v1` and `validate` must never panic regardless of what
    /// `PatternPart` values are fed in.
    #[test]
    fn no_panic_on_arbitrary_pattern(parts in prop::collection::vec(arb_pattern_part(), 0..=8)) {
        let _ = resolve_v1(&parts, &HashMap::new());
        let _ = patterns::validate(&parts, &V1_REGISTRY);
    }
}
