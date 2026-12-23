// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Target resolution module (spec 035: SIMBAD Target Resolution).
//!
//! Resolves astronomical target identities on demand against SIMBAD, backed by
//! a bundled seed index and a local SQLite cache. This module owns the
//! resolver seam (a testable [`Resolver`] trait — implemented later by
//! `SimbadResolver` and a `FakeResolver`), the cache read/write layer, and
//! the bundled-seed loader.
//!
//! This is metadata/identity resolution only — no image processing
//! (PixInsight boundary, constitution §III).
//!
//! # Module layout
//!
//! - [`simbad`]: SIMBAD TAP/Sesame HTTP client (`reqwest`) → canonical identity.
//! - [`cache`]: cache read/write, dedupe by SIMBAD oid, source precedence.
//! - [`caldwell`]: static C1–C109 → NGC/IC designation map (Caldwell is not in SIMBAD).
//! - [`seed`]: bundled-seed load at first run.
//!
//! # The resolver seam (T004)
//!
//! [`Resolver`] is the no-network-in-unit-tests seam, mirroring the retired
//! `download::CatalogFetcher`/`FakeFetcher` pattern: production code uses the
//! `reqwest`-backed `SimbadResolver` (see [`simbad`], T019); the search /
//! resolve / ingest-queue logic is unit-tested offline with `FakeResolver`.

#![allow(clippy::doc_markdown)] // spec/domain terminology is not suited for backticks

pub mod cache;
pub mod caldwell;
pub mod cone_search;
pub mod seed;
pub mod simbad;

// The resolver domain types are the published crate's own, re-exported under
// the names this workspace already uses. Local copies used to drop the
// crate's `otype_raw` and `galdim_*` fields at the boundary.
pub use simbad_resolver::{
    map_otype, AliasKind, ObjectType, ResolveError, ResolvedAlias, ResolvedIdentity, Resolver,
    TargetSource,
};

// ── ExplicitResolver seam (spec 052 P2, FR-008/FR-009) ──────────────────────────

/// The deliberate resolve/confirm entrypoint (Enter, confirm, "search harder")
/// — distinct from [`Resolver::resolve`], which the debounced typeahead path
/// uses and MUST stay TAP+cache only.
///
/// Kept as a separate trait (rather than a second parameter on
/// [`Resolver::resolve`]) so a call site generic over `Resolver` alone (e.g.
/// the ingest queue, typeahead) has no way to reach the Sesame fallback even
/// by mistake — only code that explicitly asks for `ExplicitResolver` can.
/// Implemented by the production `targeting_resolver::simbad::SimbadResolver`
/// (TAP-first, Sesame-fallback-on-miss) and, for tests, `FakeResolver`.
// async-trait's generated bare `#[must_use]` trips clippy 1.99 `double_must_use`; macro output.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait ExplicitResolver: Resolver {
    /// Same contract as [`Resolver::resolve`], but permitted to consult a
    /// broader/slower fallback (production: SIMBAD Sesame) on a primary-path
    /// miss.
    async fn resolve_explicit(&self, query: &str) -> Result<ResolvedIdentity, ResolveError>;
}

// ── FakeResolver (test double) ──────────────────────────────────────────────────

/// In-memory test double for [`Resolver`] (spec 035 R7).
///
/// Returns canned results without any network access, mirroring the retired
/// `download::FakeFetcher`. Gated behind `cfg(test)` and the `test-fixture`
/// feature so it is available to other crates' integration tests but never
/// compiled into production builds.
///
/// Lookups are keyed by the *normalized* query (spec 013 normalize) so callers
/// can register a canned identity under any of its aliases.
///
/// The `call_count` atomic counter increments on every call to
/// [`Resolver::resolve`]; read it with [`FakeResolver::call_count`] to assert
/// the resolver was invoked an exact number of times (useful for verifying
/// cache-first behaviour in T023).
#[cfg(any(test, feature = "test-fixture"))]
#[derive(Debug, Default)]
pub struct FakeResolver {
    /// Normalized query → canned successful identity.
    responses: std::collections::HashMap<String, ResolvedIdentity>,
    /// Normalized query → canned error (takes precedence over `responses`).
    errors: std::collections::HashMap<String, ResolveError>,
    /// Error returned for any query with no registered response/error.
    default_error: Option<ResolveError>,
    /// Number of times [`Resolver::resolve`] has been called.
    call_count: std::sync::atomic::AtomicUsize,
    /// [`ExplicitResolver::resolve_explicit`]-only canned identity (spec 052
    /// P2): models a Sesame hit the plain `resolve()` path (TAP-only) misses.
    /// Falls back to [`Resolver::resolve`]'s own canned data when a query has
    /// no explicit-only override registered.
    explicit_responses: std::collections::HashMap<String, ResolvedIdentity>,
    /// Number of times [`ExplicitResolver::resolve_explicit`] has been called.
    explicit_call_count: std::sync::atomic::AtomicUsize,
}

#[cfg(any(test, feature = "test-fixture"))]
impl FakeResolver {
    /// Construct an empty fake; unknown queries return [`ResolveError::NotFound`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a canned successful identity, keyed by the normalized `query`.
    #[must_use]
    pub fn with_response(mut self, query: &str, identity: ResolvedIdentity) -> Self {
        self.responses.insert(targeting::normalize::normalize(query), identity);
        self
    }

    /// Register a canned error for `query`, keyed by its normalized form.
    #[must_use]
    pub fn with_error(mut self, query: &str, error: ResolveError) -> Self {
        self.errors.insert(targeting::normalize::normalize(query), error);
        self
    }

    /// Set the error returned for any unregistered query (default:
    /// [`ResolveError::NotFound`]). Use [`ResolveError::Network`] to simulate an
    /// offline resolver for degrade-to-cache tests.
    #[must_use]
    pub fn with_default_error(mut self, error: ResolveError) -> Self {
        self.default_error = Some(error);
        self
    }

    /// Return the number of times [`Resolver::resolve`] has been called.
    ///
    /// Uses `Relaxed` ordering; suitable for single-threaded test assertions
    /// after all async work has completed.
    #[must_use]
    pub fn call_count(&self) -> usize {
        self.call_count.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Register a canned identity returned ONLY by
    /// [`ExplicitResolver::resolve_explicit`] — models a Sesame-fallback hit
    /// the plain (TAP-only) `resolve()` path misses (spec 052 P2, FR-008).
    #[must_use]
    pub fn with_explicit_response(mut self, query: &str, identity: ResolvedIdentity) -> Self {
        self.explicit_responses.insert(targeting::normalize::normalize(query), identity);
        self
    }

    /// Return the number of times [`ExplicitResolver::resolve_explicit`] has
    /// been called.
    #[must_use]
    pub fn explicit_call_count(&self) -> usize {
        self.explicit_call_count.load(std::sync::atomic::Ordering::Relaxed)
    }
}

// `FakeResolver` cannot derive `Clone` because `AtomicUsize` does not implement
// `Clone`. Provide a manual impl that resets the counter in the clone so each
// clone starts from zero (mirroring the prior derived behaviour).
#[cfg(any(test, feature = "test-fixture"))]
impl Clone for FakeResolver {
    fn clone(&self) -> Self {
        Self {
            responses: self.responses.clone(),
            errors: self.errors.clone(),
            default_error: self.default_error.clone(),
            call_count: std::sync::atomic::AtomicUsize::new(0),
            explicit_responses: self.explicit_responses.clone(),
            explicit_call_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

#[cfg(any(test, feature = "test-fixture"))]
#[async_trait::async_trait]
impl Resolver for FakeResolver {
    async fn resolve(&self, query: &str) -> Result<ResolvedIdentity, ResolveError> {
        self.call_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = targeting::normalize::normalize(query);
        if let Some(err) = self.errors.get(&key) {
            return Err(err.clone());
        }
        if let Some(identity) = self.responses.get(&key) {
            return Ok(identity.clone());
        }
        Err(self.default_error.clone().unwrap_or_else(|| ResolveError::NotFound(query.to_owned())))
    }
}

#[cfg(any(test, feature = "test-fixture"))]
#[async_trait::async_trait]
impl ExplicitResolver for FakeResolver {
    async fn resolve_explicit(&self, query: &str) -> Result<ResolvedIdentity, ResolveError> {
        self.explicit_call_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = targeting::normalize::normalize(query);
        if let Some(identity) = self.explicit_responses.get(&key) {
            return Ok(identity.clone());
        }
        // No explicit-only override registered: same canned data as resolve()
        // (does not double-count against `call_count`, which tracks `resolve`
        // specifically).
        if let Some(err) = self.errors.get(&key) {
            Err(err.clone())
        } else if let Some(identity) = self.responses.get(&key) {
            Ok(identity.clone())
        } else {
            Err(self
                .default_error
                .clone()
                .unwrap_or_else(|| ResolveError::NotFound(query.to_owned())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolve_object_defaults_to_resolve() {
        let identity = ResolvedIdentity {
            simbad_oid: Some(1_575_544),
            primary_designation: "M 31".to_owned(),
            common_name: None,
            object_type: ObjectType::Galaxy,
            otype_raw: "G".to_owned(),
            galdim_majaxis_arcmin: None,
            galdim_minaxis_arcmin: None,
            galdim_angle_deg: None,
            ra_deg: 10.684_708,
            dec_deg: 41.268_75,
            v_mag: None,
            aliases: vec![ResolvedAlias::new("M 31", AliasKind::Designation)],
            source: TargetSource::Resolved,
        };
        let resolver = FakeResolver::new().with_response("M31", identity);
        let got = resolver.resolve_object("M 31").await.unwrap();
        assert_eq!(got.primary_designation, "M 31");
    }
}
