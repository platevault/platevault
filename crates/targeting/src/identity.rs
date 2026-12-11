// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Deterministic UUIDv5 generation for `Target.id` (research.md R6, T011-eq).
//!
//! The derivation is:
//!
//! ```text
//! NAMESPACE = UUIDv5(namespace=dns, name="astro-plan.targets")
//! Target.id = UUIDv5(namespace=NAMESPACE, name="<catalog_id>:<designation>")
//! ```
//!
//! Where `<catalog_id>` is the precedence-highest catalog slug and
//! `<designation>` is the catalog-local designation for that entry.
//! This makes `Target.id` stable across machines and catalog updates
//! as long as the canonical designation does not change.

use uuid::Uuid;

/// The seed the astro-plan target namespace is derived from.
const NAMESPACE_SEED: &str = "astro-plan.targets";

/// The fixed namespace UUID for astro-plan target identities, cached so it is
/// derived once.
static NAMESPACE: std::sync::OnceLock<Uuid> = std::sync::OnceLock::new();

/// Return the astro-plan target namespace UUID:
/// `UUIDv5(namespace=dns, name="astro-plan.targets")`, via
/// [`simbad_resolver::identity::namespace`].
#[must_use]
pub fn target_namespace() -> Uuid {
    *NAMESPACE.get_or_init(|| simbad_resolver::identity::namespace(NAMESPACE_SEED))
}

/// Derive the deterministic UUIDv5 for a target given its canonical
/// `catalog_id` and `designation` (the precedence-highest catalog entry).
///
/// The canonical designation string is `"<catalog_id>:<designation>"`.
/// Both fields must be non-empty; callers are responsible for choosing the
/// precedence-winning entry (see `CatalogId::precedence`).
#[must_use]
pub fn target_id(catalog_id: &str, designation: &str) -> Uuid {
    target_id_from_designation(&format!("{catalog_id}:{designation}"))
}

/// Derive the deterministic UUIDv5 for a target from its canonical designation
/// alone (data-model.md §CanonicalTarget: "namespaced from the canonical
/// designation").
///
/// Used by the spec-035 resolution cache, where a SIMBAD-resolved identity is
/// keyed by its precedence-winning `primary_designation` rather than a single
/// catalog slug. The derivation is `UUIDv5(NAMESPACE, "<designation>")`, via
/// [`simbad_resolver::identity::target_id_from_designation`]; it is stable
/// across machines for the same designation.
///
/// The `designation` must be non-empty; callers choose the precedence-winning
/// designation (see `CatalogId::precedence`).
#[must_use]
pub fn target_id_from_designation(designation: &str) -> Uuid {
    simbad_resolver::identity::target_id_from_designation(&target_namespace(), designation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_is_stable() {
        let a = target_namespace();
        let b = target_namespace();
        assert_eq!(a, b);
    }

    #[test]
    fn namespace_is_uuid_v5_sha1() {
        // UUIDv5 uses SHA-1 internally; the uuid crate reports version Sha1.
        assert_eq!(target_namespace().get_version(), Some(uuid::Version::Sha1));
    }

    #[test]
    fn target_id_is_deterministic() {
        let id1 = target_id("messier", "M31");
        let id2 = target_id("messier", "M31");
        assert_eq!(id1, id2);
    }

    #[test]
    fn different_designations_produce_different_ids() {
        let m31 = target_id("messier", "M31");
        let m101 = target_id("messier", "M101");
        assert_ne!(m31, m101);
    }

    #[test]
    fn different_catalogs_produce_different_ids() {
        let messier = target_id("messier", "M31");
        let openngc = target_id("openngc", "NGC 224");
        assert_ne!(messier, openngc);
    }

    #[test]
    fn m31_messier_id_matches_expected_constant() {
        // Pin the literal value computed once via UUIDv5(NAMESPACE,
        // "messier:M31") — NOT recomputed via the same derivation path,
        // which would make this pass regardless of what the derivation
        // actually does. If the namespace, format string, or hash algorithm
        // ever changes, this hardcoded value must change too, which is the
        // point: it is a real regression pin, not a self-check.
        let id = target_id("messier", "M31");
        let expected = Uuid::parse_str("0f6abf97-e34f-59cd-998a-940c021a617b").unwrap();
        assert_eq!(id, expected);
    }

    #[test]
    fn namespace_uuid_matches_expected_constant() {
        // Same rationale as m31_messier_id_matches_expected_constant: pin
        // the literal NAMESPACE value rather than recomputing it.
        let expected = Uuid::parse_str("b83f6123-043f-569d-bf50-ab3a74c86897").unwrap();
        assert_eq!(target_namespace(), expected);
    }

    /// Golden ids recorded from the pre-delegation implementation (spec 050,
    /// astro_plan-d0syr). Literals, not recomputed: if delegating to
    /// simbad-resolver ever changed a single byte of a derived id, persisted
    /// `canonical_target.id` values would split, and these fail.
    #[test]
    fn target_id_matches_golden_values() {
        for (catalog, designation, expected) in [
            ("messier", "M31", "0f6abf97-e34f-59cd-998a-940c021a617b"),
            ("openngc", "NGC 224", "45a57399-b9cb-57fd-b27d-4bd6a20d9ee7"),
            ("caldwell", "C 14", "5e80a7e2-d446-5f9e-ac05-50120de10792"),
        ] {
            assert_eq!(
                target_id(catalog, designation),
                Uuid::parse_str(expected).unwrap(),
                "{catalog}:{designation}"
            );
        }
    }

    #[test]
    fn target_id_from_designation_matches_golden_values() {
        for (designation, expected) in [
            ("M 31", "28dad912-5e8f-52b3-ad71-a708fb4a19df"),
            ("NGC 7000", "206df094-8fdd-5715-8deb-7bed0c91911a"),
            ("Sh2-155", "24cc9c3a-95a4-5121-b751-d171528a40b6"),
            ("Andromeda Galaxy", "7b358319-2855-5648-9627-7adb42ccda8e"),
            ("M\u{00e9}", "8bd3c852-e732-5e4b-928f-f141ed15359f"),
        ] {
            assert_eq!(
                target_id_from_designation(designation),
                Uuid::parse_str(expected).unwrap(),
                "{designation:?}"
            );
        }
    }
}
