//! Online provider adapter behind the `simbad_resolver` cache-first facade.

#[allow(clippy::wildcard_imports)]
use super::*;

/// An online provider behind the `simbad_resolver` cache-first facade; its
/// name is recorded on every candidate it returns.
///
/// The facade cache is in-memory and holds provider rows only; local search
/// never depends on this type.
pub struct TargetResolver<R: Resolver> {
    facade: SimbadResolver<R>,
    namespace: Uuid,
    name: &'static str,
}

/// Online SIMBAD TAP provider.
pub type SimbadTargetResolver = TargetResolver<TapResolver>;
/// Online CDS Sesame provider.
pub type SesameTargetResolver = TargetResolver<SesameResolver>;
/// Provider for disabled online resolution.
pub type OfflineTargetResolver = TargetResolver<OfflineResolver>;

impl TargetResolver<TapResolver> {
    /// Online SIMBAD TAP provider for `config`.
    ///
    /// # Errors
    /// `ProviderUnavailable` when the endpoint or HTTP client is invalid.
    pub fn simbad(config: &SimbadConfig) -> Result<Self, LibraryError> {
        let resolver = TapResolver::new(config).map_err(|error| {
            LibraryError::ProviderUnavailable(format!("{SIMBAD_PROVIDER}: {error}"))
        })?;
        Self::new(resolver, true)
    }
}

impl TargetResolver<SesameResolver> {
    /// Online CDS Sesame provider at `config`'s endpoint, or the default one.
    ///
    /// # Errors
    /// `ProviderUnavailable` when the in-memory facade cache cannot open.
    pub fn sesame(config: Option<&SimbadConfig>) -> Result<Self, LibraryError> {
        let resolver = config
            .map_or_else(SesameResolver::new, |config| SesameResolver::with_config(config.clone()));
        Self::named(resolver, true, SESAME_PROVIDER)
    }
}

impl TargetResolver<OfflineResolver> {
    /// Provider used when online resolution is disabled; every resolve is
    /// `ProviderUnavailable`.
    ///
    /// # Errors
    /// `ProviderUnavailable` when the in-memory facade cache cannot open.
    pub fn offline() -> Result<Self, LibraryError> {
        Self::new(OfflineResolver, false)
    }
}

impl<R: Resolver> TargetResolver<R> {
    /// Wrap any `simbad_resolver` backend as SIMBAD; `online = false` never
    /// calls it.
    ///
    /// # Errors
    /// `ProviderUnavailable` when the in-memory facade cache cannot open.
    pub fn new(resolver: R, online: bool) -> Result<Self, LibraryError> {
        Self::named(resolver, online, SIMBAD_PROVIDER)
    }

    /// Wrap any `simbad_resolver` backend, recording `name` as the provider
    /// of every candidate; `online = false` never calls it.
    ///
    /// # Errors
    /// `ProviderUnavailable` when the in-memory facade cache cannot open.
    pub fn named(resolver: R, online: bool, name: &'static str) -> Result<Self, LibraryError> {
        let config = ResolverConfig::new(TARGET_ID_NAMESPACE).with_online(online);
        let namespace = config.namespace;
        let facade = SimbadResolver::new(resolver, CacheBackend::InMemory, config)
            .map_err(|error| LibraryError::ProviderUnavailable(format!("{name} cache: {error}")))?;
        Ok(Self { facade, namespace, name })
    }

    /// The provider name recorded on this resolver's candidates.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Resolve `query` to a provider candidate.
    ///
    /// The candidate id equals the seed id for the same designation, so a
    /// saved provider record shadows that seed record.
    ///
    /// # Errors
    /// - `InvalidInput`: no searchable characters, or several provider objects match.
    /// - `NotFound`: the provider knows no such object.
    /// - `ProviderUnavailable`: offline, transport/timeout failure, or a non-provider row.
    pub async fn resolve(&self, query: &str) -> Result<TargetCandidate, LibraryError> {
        let query = query.trim();
        if normalize_alias(query).is_empty() {
            return Err(LibraryError::InvalidInput(format!(
                "target query {query:?} has no searchable characters"
            )));
        }
        let name = self.name;
        match self.facade.resolve(query).await {
            Ok(Resolution::Resolved(target)) => provider_candidate(&self.namespace, name, &target),
            Ok(Resolution::Unresolved { reason, .. }) => Err(match reason {
                UnresolvedReason::Offline => LibraryError::ProviderUnavailable(format!(
                    "{name} is unavailable for {query:?}"
                )),
                UnresolvedReason::Unknown => {
                    LibraryError::NotFound(format!("{name} has no object for {query:?}"))
                }
                UnresolvedReason::Ambiguous => {
                    LibraryError::InvalidInput(format!("{query:?} matches several {name} objects"))
                }
            }),
            Err(error) => Err(LibraryError::ProviderUnavailable(format!("{name}: {error}"))),
        }
    }
}

fn provider_candidate(
    ns: &Uuid,
    name: &str,
    target: &CachedTarget,
) -> Result<TargetCandidate, LibraryError> {
    if target.source != TargetSource::Resolved {
        return Err(LibraryError::ProviderUnavailable(format!(
            "{name} returned a {} row instead of a provider identity",
            target.source.as_wire()
        )));
    }
    let provider_id = target.simbad_oid.map(|oid| oid.to_string());
    let provenance = Provenance::Provider { name: name.to_owned(), id: provider_id.clone() };
    let mut aliases: Vec<TargetAlias> = Vec::with_capacity(target.aliases.len() + 1);
    let designation =
        ResolvedAlias::new(target.primary_designation.clone(), AliasKind::Designation);
    for alias in std::iter::once(&designation).chain(&target.aliases) {
        if !alias.normalized.is_empty() && !aliases.iter().any(|a| a.text == alias.alias) {
            aliases.push(TargetAlias {
                text: alias.alias.clone(),
                normalized: alias.normalized.clone(),
                kind: alias.kind.as_wire().to_owned(),
                provenance: provenance.clone(),
            });
        }
    }
    Ok(TargetCandidate {
        id: target_id_from_designation(ns, &target.primary_designation),
        designation: target.primary_designation.clone(),
        aliases,
        common_name: target.common_name.clone(),
        object_type: target.object_type.as_wire().to_owned(),
        coordinates: validated_coordinates(target.ra_deg, target.dec_deg),
        provenance,
        provider_id,
        angular_size: None,
        catalogues: Vec::new(),
    })
}
