// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Offline target catalog, shared alias normalization, the SIMBAD provider
//! adapter and target-association evidence.
//!
//! The bundled `assets/seed/seed.json` dataset is searched in memory: no
//! network, cache file or database participates in local search. Alias
//! normalization, stable target identities and text-rank buckets come from
//! `simbad-resolver`; cone membership and in-frame tests come from
//! `target-match`, which is built on skymath 0.6, while coordinate validation
//! and averaging use this crate's skymath 0.9.0. The two skymath versions never
//! share types: every crossing goes through `f64` degrees.
//!
//! Nothing here persists state. The catalog owns saved targets; callers pass
//! saved [`TargetCandidate`]s back in so one ranking applies to seed and saved
//! records alike.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use simbad_resolver::identity::{namespace, target_id_from_designation};
use simbad_resolver::{
    AliasKind, CacheBackend, CachedTarget, OfflineResolver, Resolution, ResolvedAlias, Resolver,
    ResolverConfig, SesameResolver, SimbadResolver, TapResolver, TargetSource, UnresolvedReason,
    RANK_EXACT, RANK_PREFIX, RANK_SUBSTRING,
};
pub use simbad_resolver::{ObjectType, SimbadConfig};
use target_match::skymath as match_sky;
use target_match::{
    is_framed, Constraint, Field, Matcher, Membership, Optics, RadiusPolicy, SkyObject,
};
use uuid::Uuid;

use crate::{
    AngularSize, AssociationState, CaptureMetadata, Catalogue, CatalogueMembership, EvidenceItem,
    LibraryError, Provenance, SkyCoordinates, TargetAlias, TargetCandidate, TargetCone,
};

/// Namespace seed for seed and provider target ids (`UUIDv5` of the designation).
pub const TARGET_ID_NAMESPACE: &str = "platevault.library.targets";
/// Namespace seed for explicit user targets, so they never share a catalog id.
pub const USER_TARGET_ID_NAMESPACE: &str = "platevault.library.user-targets";
/// Provider name recorded on SIMBAD-resolved candidates.
pub const SIMBAD_PROVIDER: &str = "simbad";
/// Provider name recorded on CDS Sesame-resolved candidates, whichever
/// catalogue answered through Sesame.
pub const SESAME_PROVIDER: &str = "sesame";
/// Frame label of every coordinate this module produces or accepts.
pub const ICRS_FRAME: &str = "icrs";
/// Rule name on a Target confirmed because name, centre and pointing all agree.
pub const AUTO_CONFIRM_RULE: &str = "name-centre-pointing-agree/v1";
/// Rule recorded as [`Provenance::Inferred`] on every [`TargetAssessment`].
pub const ASSOCIATION_RULE: &str = "pointing-inside-target-footprint/v2";

const SEED_JSON: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/seed/seed.json"));

/// Normalize free text into the shared alias key used by seed, provider, user
/// and saved targets. Delegates to `simbad_resolver::normalize::normalize`.
#[must_use]
pub fn normalize_alias(text: &str) -> String {
    simbad_resolver::normalize::normalize(text)
}

// ── Seed asset ───────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct SeedAsset {
    version: u32,
    generated_at: String,
    source: String,
    /// Caldwell cross-ID table: Caldwell is not a SIMBAD designation, so the
    /// seed builder resolves each C1–C109 object to its SIMBAD oid.
    #[serde(default)]
    caldwell: Vec<SeedCaldwell>,
    entries: Vec<SeedEntry>,
}

#[derive(Deserialize)]
struct SeedCaldwell {
    number: u32,
    simbad_oid: i64,
}

#[derive(Deserialize)]
struct SeedEntry {
    simbad_oid: Option<i64>,
    primary_designation: String,
    common_name: Option<String>,
    object_type: ObjectType,
    ra_deg: f64,
    dec_deg: f64,
    /// SIMBAD `galdim_*`; `null` when SIMBAD records no major axis.
    #[serde(default)]
    angular_size: Option<SeedAngularSize>,
    aliases: Vec<SeedAlias>,
}

#[derive(Deserialize)]
struct SeedAngularSize {
    major_arcmin: f64,
    minor_arcmin: Option<f64>,
    pa_deg: Option<f64>,
}

#[derive(Deserialize)]
struct SeedAlias {
    alias: String,
    kind: AliasKind,
}

/// Identity of the bundled seed dataset every seed candidate cites.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedProvenance {
    /// Label stored in [`Provenance::Seed`] on seed candidates and aliases.
    pub dataset: String,
    pub version: u32,
    pub generated_at: String,
    pub source: String,
    /// SHA-256 of the embedded asset bytes.
    pub sha256: String,
    pub target_count: usize,
    pub alias_count: usize,
}

struct SeedRecord {
    id: Uuid,
    simbad_oid: Option<i64>,
    designation: String,
    common_name: Option<String>,
    object_type: ObjectType,
    coordinates: Option<SkyCoordinates>,
    aliases: Vec<ResolvedAlias>,
    angular_size: Option<AngularSize>,
    catalogues: Vec<CatalogueMembership>,
}

/// Alias prefixes that list an object in a bundled catalogue, in the
/// collapsed single-space form the seed stores.
const CATALOGUE_PREFIXES: [(&str, Catalogue); 7] = [
    ("M ", Catalogue::Messier),
    ("NGC ", Catalogue::Ngc),
    ("IC ", Catalogue::Ic),
    ("SH 2-", Catalogue::Sharpless),
    ("LBN ", Catalogue::Lbn),
    ("LDN ", Catalogue::Ldn),
    ("Barnard ", Catalogue::Barnard),
];

/// The catalogue entry an alias names, if any.
///
/// Only whole-object designations count: `NGC 1750 2316` (a star in a
/// cluster) and `M 81*` (a nucleus) list nothing. A single component letter
/// is kept (`NGC 2237A`, `LDN 1204A`, `SH 2-127 A`), as is the LBN
/// Galactic-coordinate form (`LBN 169.02-15.54`), which has no number.
fn alias_membership(alias: &str) -> Option<CatalogueMembership> {
    let (catalogue, rest) = CATALOGUE_PREFIXES
        .iter()
        .find_map(|&(prefix, c)| Some((c, alias.strip_prefix(prefix)?)))?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (digits, suffix) = rest.split_at(digits);
    let letter = |s: &str| s.len() == 1 && s.bytes().all(|b| b.is_ascii_alphabetic());
    let numbered = match catalogue {
        Catalogue::Ngc | Catalogue::Ic | Catalogue::Ldn | Catalogue::Barnard => {
            suffix.is_empty() || letter(suffix)
        }
        Catalogue::Sharpless => suffix.is_empty() || suffix.strip_prefix(' ').is_some_and(letter),
        Catalogue::Messier | Catalogue::Lbn | Catalogue::Caldwell => suffix.is_empty(),
    };
    let number = if numbered {
        Some(digits.parse().ok()?)
    } else if catalogue == Catalogue::Lbn && galactic_name(rest) {
        None
    } else {
        return None;
    };
    Some(CatalogueMembership { catalogue, designation: alias.to_owned(), number })
}

/// `169.02-15.54`: Galactic longitude, then signed latitude, both decimal.
fn galactic_name(text: &str) -> bool {
    let Some(split) = text.find(['+', '-']) else { return false };
    let (l, b) = text.split_at(split);
    let decimal = |s: &str| s.contains('.') && s.parse::<f64>().is_ok_and(f64::is_finite);
    decimal(l) && decimal(&b[1..])
}

fn membership_order(m: &CatalogueMembership) -> (Catalogue, u32, &str) {
    (m.catalogue, m.number.unwrap_or(u32::MAX), &m.designation)
}

/// A position handed to `target-match`; `index` points back into the caller's slice.
#[derive(Clone, Copy)]
struct Positioned {
    index: usize,
    position: match_sky::Equatorial,
}

impl SkyObject for Positioned {
    fn position(&self) -> match_sky::Equatorial {
        self.position
    }
}

/// Validate ICRS degrees with skymath 0.9.0.
fn validated_coordinates(ra_deg: f64, dec_deg: f64) -> Option<SkyCoordinates> {
    skymath::Equatorial::j2000(
        skymath::Angle::from_degrees(ra_deg),
        skymath::Angle::from_degrees(dec_deg),
    )
    .ok()
    .map(|_| SkyCoordinates { ra_deg, dec_deg, frame: ICRS_FRAME.to_owned() })
}

/// Bridge degrees into target-match's skymath 0.6 coordinate type.
fn match_position(ra_deg: f64, dec_deg: f64) -> Option<match_sky::Equatorial> {
    persistence_library::footprint::position(ra_deg, dec_deg)
}

fn candidate_position(candidate: &TargetCandidate) -> Option<match_sky::Equatorial> {
    let coordinates = candidate.coordinates.as_ref().filter(|c| c.frame == ICRS_FRAME)?;
    match_position(coordinates.ra_deg, coordinates.dec_deg)
}

/// How far, in degrees, the candidate lies from a field centre, by the same
/// sky math target matching ranks frame candidates with; `None` without an
/// ICRS position.
pub(crate) fn separation_from_deg(
    candidate: &TargetCandidate,
    ra_deg: f64,
    dec_deg: f64,
) -> Option<f64> {
    Some(
        match_sky::separation(candidate_position(candidate)?, match_position(ra_deg, dec_deg)?)
            .degrees(),
    )
}

// ── Search ───────────────────────────────────────────────────────────────────

/// Offline target search request: text, a typed cone, or both.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetQuery {
    /// Free text matched against normalized aliases. Blank text counts as absent.
    #[serde(default)]
    pub text: Option<String>,
    /// Sky cone; only targets with known coordinates inside it match.
    #[serde(default)]
    pub cone: Option<TargetCone>,
    pub limit: usize,
}

impl TargetQuery {
    /// Normalized alias key for `Catalog::find_targets`, when text is present.
    #[must_use]
    pub fn alias_key(&self) -> Option<String> {
        self.text.as_deref().map(normalize_alias).filter(|key| !key.is_empty())
    }

    fn prepare(&self) -> Result<PreparedQuery, LibraryError> {
        if self.limit == 0 {
            return Err(LibraryError::InvalidInput(
                "target search limit must be at least 1".into(),
            ));
        }
        let key = match self.text.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => {
                let key = normalize_alias(text);
                if key.is_empty() {
                    return Err(LibraryError::InvalidInput(format!(
                        "target query {text:?} has no searchable characters"
                    )));
                }
                Some(key)
            }
            None => None,
        };
        let cone = match self.cone {
            Some(cone) => {
                cone.validate().map_err(|error| error.within_field("cone"))?;
                let center = match_position(cone.ra_deg, cone.dec_deg).ok_or_else(|| {
                    LibraryError::invalid_field("cone", "invalid sky cone in degrees")
                })?;
                Some((center, match_sky::Angle::from_degrees(cone.radius_deg)))
            }
            None => None,
        };
        if key.is_none() && cone.is_none() {
            return Err(LibraryError::InvalidInput(
                "target search needs text or a sky cone".into(),
            ));
        }
        Ok(PreparedQuery { key, cone })
    }
}

struct PreparedQuery {
    key: Option<String>,
    /// Cone centre and radius in target-match's skymath types.
    cone: Option<(match_sky::Equatorial, match_sky::Angle)>,
}

/// Text-filter outcome for a record whose aliases passed the filter.
#[derive(Clone, Copy)]
enum TextFilter<'a> {
    /// The query has no text.
    Unfiltered,
    Matched(TextMatch<'a>),
}

impl<'a> TextFilter<'a> {
    const fn matched(self) -> Option<TextMatch<'a>> {
        match self {
            Self::Unfiltered => None,
            Self::Matched(found) => Some(found),
        }
    }
}

impl PreparedQuery {
    /// `None` when the query has text and no alias of the record matches it.
    fn text_filter<'a>(
        &self,
        aliases: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Option<TextFilter<'a>> {
        match &self.key {
            Some(key) => best_alias(key, aliases).map(TextFilter::Matched),
            None => Some(TextFilter::Unfiltered),
        }
    }
}

/// One search result with the evidence that matched it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetSearchHit {
    pub candidate: TargetCandidate,
    /// Display alias that matched the text query.
    pub matched_alias: Option<String>,
    /// `simbad_resolver` rank bucket: exact, prefix or substring.
    pub rank: Option<u8>,
    /// Great-circle separation from the cone centre, in degrees.
    pub separation_deg: Option<f64>,
}

#[derive(Clone, Copy)]
struct TextMatch<'a> {
    rank: u8,
    normalized_len: usize,
    alias: &'a str,
}

/// Best alias of one target, ranked like `simbad_resolver`'s cache search:
/// exact before prefix before substring, then the shorter normalized alias.
fn best_alias<'a>(
    key: &str,
    aliases: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<TextMatch<'a>> {
    let mut best: Option<TextMatch<'a>> = None;
    for (alias, normalized) in aliases {
        let rank = if normalized == key {
            RANK_EXACT
        } else if normalized.starts_with(key) {
            RANK_PREFIX
        } else if normalized.contains(key) {
            RANK_SUBSTRING
        } else {
            continue;
        };
        let found = TextMatch { rank, normalized_len: normalized.len(), alias };
        if best.is_none_or(|b| (found.rank, found.normalized_len) < (b.rank, b.normalized_len)) {
            best = Some(found);
        }
    }
    best
}

#[derive(Clone, Copy)]
enum HitSource {
    Seed(usize),
    Saved(usize),
}

struct RankedHit<'a> {
    source: HitSource,
    id: Uuid,
    designation: &'a str,
    text: Option<TextMatch<'a>>,
    /// Set for text queries only; a cone-only search orders by separation.
    prominence: Option<Prominence>,
    separation_deg: Option<f64>,
}

/// How much an amateur imager expects to see an object near the top of a
/// text search: the Messier list, Caldwell list and named objects first, then
/// NGC, IC and the nebula catalogues, then larger objects before smaller.
#[derive(Clone, Copy)]
struct Prominence {
    tier: u8,
    major_arcmin: Option<f64>,
}

impl Prominence {
    fn of(
        common_name: Option<&str>,
        catalogues: &[CatalogueMembership],
        angular_size: Option<AngularSize>,
    ) -> Self {
        let has = |wanted: Catalogue| catalogues.iter().any(|m| m.catalogue == wanted);
        let tier = if common_name.is_some() || has(Catalogue::Messier) {
            0
        } else if has(Catalogue::Caldwell) {
            1
        } else if has(Catalogue::Ngc) {
            2
        } else if has(Catalogue::Ic) {
            3
        } else if catalogues.is_empty() {
            5
        } else {
            4
        };
        Self { tier, major_arcmin: angular_size.map(|size| size.major_arcmin) }
    }

    /// Lower tier first, then the larger major axis; unsized objects last.
    fn order(self, other: Self) -> Ordering {
        let size = |p: Self| -p.major_arcmin.filter(|m| m.is_finite()).unwrap_or(f64::NEG_INFINITY);
        self.tier.cmp(&other.tier).then_with(|| size(self).total_cmp(&size(other)))
    }
}

/// Seed object types that are not imaging targets (double stars; `other` holds
/// real targets such as IC 405 and Cen A): they only appear for an
/// exact name or designation (F-22).
const fn hidden_by_default(record: &SeedRecord) -> bool {
    matches!(record.object_type, ObjectType::DoubleStar)
}

impl RankedHit<'_> {
    fn order(&self, other: &Self) -> Ordering {
        let text = |hit: &Self| hit.text.map(|t| (t.rank, t.normalized_len, t.alias));
        let match_rank = |hit: &Self| hit.text.map(|t| t.rank);
        match_rank(self)
            .cmp(&match_rank(other))
            .then_with(|| match (self.prominence, other.prominence) {
                (Some(a), Some(b)) => a.order(b),
                (None, None) => Ordering::Equal,
                // Saved targets, which carry no seed facts, sort first.
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
            })
            .then_with(|| text(self).cmp(&text(other)))
            .then_with(|| {
                self.separation_deg.unwrap_or(0.0).total_cmp(&other.separation_deg.unwrap_or(0.0))
            })
            .then_with(|| self.designation.cmp(other.designation))
            .then_with(|| self.id.cmp(&other.id))
    }
}

fn record_aliases(record: &SeedRecord) -> impl Iterator<Item = (&str, &str)> {
    record.aliases.iter().map(|a| (a.alias.as_str(), a.normalized.as_str()))
}

fn candidate_aliases(candidate: &TargetCandidate) -> impl Iterator<Item = (&str, &str)> {
    candidate.aliases.iter().map(|a| (a.text.as_str(), a.normalized.as_str()))
}

// ── Target index ─────────────────────────────────────────────────────────────

/// In-memory offline catalog over the bundled seed dataset.
pub struct TargetIndex {
    provenance: SeedProvenance,
    seed_provenance: Provenance,
    records: Vec<SeedRecord>,
    by_id: HashMap<Uuid, usize>,
    positions: Matcher<Positioned>,
}

impl TargetIndex {
    /// Load the seed dataset embedded from `assets/seed/seed.json`.
    ///
    /// # Errors
    /// `InvalidInput` when the asset is not a seed document, an entry has no
    /// searchable designation, two entries share a designation, or a Caldwell
    /// cross-ID names no seed object or repeats a number.
    pub fn bundled() -> Result<Self, LibraryError> {
        Self::from_seed_json(SEED_JSON)
    }

    /// [`Self::bundled`], parsed once per process and shared: the index is
    /// never changed after it is built, and each [`crate::library::Library`]
    /// open in a process reads the same embedded seed. Concurrent first calls
    /// wait for one parse; a failed parse is not kept, so the next call tries
    /// again.
    ///
    /// # Errors
    /// As [`Self::bundled`].
    pub fn bundled_shared() -> Result<Arc<Self>, LibraryError> {
        static BUNDLED: Mutex<Option<Arc<TargetIndex>>> = Mutex::new(None);
        let mut slot = BUNDLED.lock().unwrap_or_else(PoisonError::into_inner);
        let index = if let Some(index) = slot.as_ref() {
            Arc::clone(index)
        } else {
            let index = Arc::new(Self::bundled()?);
            *slot = Some(Arc::clone(&index));
            index
        };
        drop(slot);
        Ok(index)
    }

    fn from_seed_json(bytes: &[u8]) -> Result<Self, LibraryError> {
        let asset: SeedAsset = serde_json::from_slice(bytes)?;
        let sha256 = hex::encode(Sha256::digest(bytes));
        let dataset = format!("bundled-seed/v{}/sha256:{}", asset.version, &sha256[..16]);
        let ns = namespace(TARGET_ID_NAMESPACE);
        let mut by_id = HashMap::with_capacity(asset.entries.len());
        let mut record_of_oid = HashMap::with_capacity(asset.entries.len());
        let mut records = Vec::with_capacity(asset.entries.len());
        let mut positions = Vec::with_capacity(asset.entries.len());
        let mut alias_count = 0;
        for entry in asset.entries {
            let record = seed_record(&ns, entry)?;
            if by_id.insert(record.id, records.len()).is_some() {
                return Err(LibraryError::InvalidInput(format!(
                    "duplicate seed designation {:?}",
                    record.designation
                )));
            }
            if let Some(oid) = record.simbad_oid {
                record_of_oid.insert(oid, records.len());
            }
            if let Some(position) =
                record.coordinates.as_ref().and_then(|c| match_position(c.ra_deg, c.dec_deg))
            {
                positions.push(Positioned { index: records.len(), position });
            }
            alias_count += record.aliases.len();
            records.push(record);
        }
        let mut caldwell_numbers = HashSet::with_capacity(asset.caldwell.len());
        for row in asset.caldwell {
            let index = record_of_oid
                .get(&row.simbad_oid)
                .copied()
                .filter(|_| caldwell_numbers.insert(row.number));
            let Some(index) = index else {
                return Err(LibraryError::InvalidInput(format!(
                    "Caldwell {} repeats or names no seed object (oid {})",
                    row.number, row.simbad_oid
                )));
            };
            let catalogues = &mut records[index].catalogues;
            catalogues.push(CatalogueMembership {
                catalogue: Catalogue::Caldwell,
                designation: format!("Caldwell {}", row.number),
                number: Some(row.number),
            });
            catalogues.sort_by(|a, b| membership_order(a).cmp(&membership_order(b)));
        }
        Ok(Self {
            provenance: SeedProvenance {
                dataset: dataset.clone(),
                version: asset.version,
                generated_at: asset.generated_at,
                source: asset.source,
                sha256,
                target_count: records.len(),
                alias_count,
            },
            seed_provenance: Provenance::Seed { dataset },
            records,
            by_id,
            positions: Matcher::from_objects(positions),
        })
    }

    /// Provenance and counts of the loaded seed dataset.
    #[must_use]
    pub fn provenance(&self) -> &SeedProvenance {
        &self.provenance
    }

    /// Seed target by stable id.
    #[must_use]
    pub fn candidate(&self, id: Uuid) -> Option<TargetCandidate> {
        self.by_id.get(&id).map(|&index| self.materialize(&self.records[index]))
    }

    /// Seed targets listed in any of `catalogues` (PLAN-TGT-FR-02).
    ///
    /// Rows order by their first listing among the chosen catalogues, in
    /// [`Catalogue`] order and then by catalogue number; unnumbered entries
    /// (LBN Galactic-coordinate names) follow the numbered ones. With no
    /// catalogue chosen the list is empty.
    #[must_use]
    pub fn browse(&self, catalogues: &[Catalogue]) -> Vec<TargetCandidate> {
        let mut rows: Vec<(_, &SeedRecord)> = self
            .records
            .iter()
            .filter_map(|record| {
                let key = record
                    .catalogues
                    .iter()
                    .filter(|m| catalogues.contains(&m.catalogue))
                    .map(membership_order)
                    .min()?;
                Some((key, record))
            })
            .collect();
        rows.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.designation.cmp(&y.designation)));
        rows.into_iter().map(|(_, record)| self.materialize(record)).collect()
    }

    /// Fill a saved candidate's catalogue facts from the seed record it
    /// shares an id with. The catalog stores user and provider decisions, not
    /// bundled reference data, so a saved seed target reads back without its
    /// angular size and catalogue listings until it passes through here.
    /// Facts the candidate already carries are kept.
    pub fn attach_catalogue_facts(&self, candidate: &mut TargetCandidate) {
        let Some(&index) = self.by_id.get(&candidate.id) else { return };
        let record = &self.records[index];
        if candidate.angular_size.is_none() {
            candidate.angular_size = record.angular_size;
        }
        if candidate.catalogues.is_empty() {
            candidate.catalogues.clone_from(&record.catalogues);
        }
    }

    /// Every seed record's catalogued extent, by id: what
    /// [`Self::attach_catalogue_facts`] gives a saved Target that stores none.
    pub fn seed_extents(&self) -> impl Iterator<Item = (Uuid, AngularSize)> + '_ {
        self.records.iter().filter_map(|record| Some((record.id, record.angular_size?)))
    }

    fn with_catalogue_facts(&self, candidate: &TargetCandidate) -> TargetCandidate {
        let mut candidate = candidate.clone();
        self.attach_catalogue_facts(&mut candidate);
        candidate
    }

    fn materialize(&self, record: &SeedRecord) -> TargetCandidate {
        TargetCandidate {
            id: record.id,
            designation: record.designation.clone(),
            aliases: record
                .aliases
                .iter()
                .map(|a| TargetAlias {
                    text: a.alias.clone(),
                    normalized: a.normalized.clone(),
                    kind: a.kind.as_wire().to_owned(),
                    provenance: self.seed_provenance.clone(),
                })
                .collect(),
            common_name: record.common_name.clone(),
            object_type: record.object_type.as_wire().to_owned(),
            coordinates: record.coordinates.clone(),
            provenance: self.seed_provenance.clone(),
            provider_id: record.simbad_oid.map(|oid| oid.to_string()),
            angular_size: record.angular_size,
            catalogues: record.catalogues.clone(),
        }
    }

    /// Search seed and saved targets together without network access.
    ///
    /// `saved` are durable catalog records (for example from
    /// `Catalog::find_targets`); a saved record shadows the seed record with
    /// the same id. Results rank by text match, then prominence and size, then cone
    /// separation. Non-exact text matches hide double stars. Results keep
    /// each record's own provenance.
    ///
    /// # Errors
    /// `InvalidInput` for a zero limit, text without searchable characters,
    /// an invalid cone, or a query with neither text nor cone.
    pub fn search(
        &self,
        query: &TargetQuery,
        saved: &[TargetCandidate],
    ) -> Result<Vec<TargetSearchHit>, LibraryError> {
        let prepared = query.prepare()?;
        let mut shadowed = HashSet::with_capacity(saved.len());
        let mut hits = Vec::new();
        for (index, candidate) in saved.iter().enumerate() {
            if shadowed.insert(candidate.id) {
                if let Some(hit) = saved_hit(&prepared, index, candidate) {
                    hits.push(hit);
                }
            }
        }
        self.seed_hits(&prepared, &shadowed, &mut hits);
        hits.sort_by(RankedHit::order);
        hits.truncate(query.limit);
        Ok(hits
            .into_iter()
            .map(|hit| TargetSearchHit {
                candidate: match hit.source {
                    HitSource::Seed(index) => self.materialize(&self.records[index]),
                    HitSource::Saved(index) => self.with_catalogue_facts(&saved[index]),
                },
                matched_alias: hit.text.map(|t| t.alias.to_owned()),
                rank: hit.text.map(|t| t.rank),
                separation_deg: hit.separation_deg,
            })
            .collect())
    }

    fn seed_hits<'a>(
        &'a self,
        prepared: &PreparedQuery,
        shadowed: &HashSet<Uuid>,
        hits: &mut Vec<RankedHit<'a>>,
    ) {
        let mut push = |index: usize, separation_deg: Option<f64>| {
            let record = &self.records[index];
            if shadowed.contains(&record.id) {
                return;
            }
            if let Some(filter) = prepared.text_filter(record_aliases(record)) {
                let text = filter.matched();
                if text.is_some_and(|t| t.rank != RANK_EXACT) && hidden_by_default(record) {
                    return;
                }
                hits.push(RankedHit {
                    source: HitSource::Seed(index),
                    id: record.id,
                    designation: &record.designation,
                    text,
                    prominence: text.map(|_| {
                        Prominence::of(
                            record.common_name.as_deref(),
                            &record.catalogues,
                            record.angular_size,
                        )
                    }),
                    separation_deg,
                });
            }
        };
        match prepared.cone {
            Some((center, radius)) => {
                for found in self.positions.query(center, Constraint::circular(radius)) {
                    if found.in_frame {
                        push(found.object.index, Some(found.separation.degrees()));
                    }
                }
            }
            None => (0..self.records.len()).for_each(|index| push(index, None)),
        }
    }

    /// Known targets with association evidence for one session's light frames.
    ///
    /// Every saved (library) Target is assessed by [`assess_target`] and kept
    /// when an exact normalized `OBJECT` alias names it, it is the session's
    /// confirmed Target, or its assessment is not Unresolved: an Unresolved
    /// Target that only sits in the field is hidden as noise (krhh8). Seed
    /// records named or framed the same way are offered too, never above
    /// `NeedsReview`; only library Targets associate (the session writer
    /// ignores seed rows). Saved records shadow seed records with the same id.
    /// Results order Suggested, then `NeedsReview`, then by designation.
    #[must_use]
    pub fn candidates_for_frames(
        &self,
        frames: &[CaptureMetadata],
        saved: &[TargetCandidate],
    ) -> Vec<TargetAssessment> {
        self.candidates_for_session(frames, saved, None)
    }

    /// [`Self::candidates_for_frames`], plus the session's `confirmed` saved
    /// Target even when no frame names or frames it, so a confirmed Target
    /// outside the footprint still carries its mismatch evidence (D-W153).
    #[must_use]
    pub fn candidates_for_session(
        &self,
        frames: &[CaptureMetadata],
        saved: &[TargetCandidate],
        confirmed: Option<Uuid>,
    ) -> Vec<TargetAssessment> {
        // Only lights point a session at a Target: a calibration frame or one
        // of unknown type takes no part (D-W124).
        let lights: Vec<CaptureMetadata> =
            frames.iter().filter(|frame| frame.is_light() == Some(true)).cloned().collect();
        let frames = lights.as_slice();
        let keys: BTreeSet<String> = frames
            .iter()
            .filter_map(|frame| frame.object.as_deref())
            .map(normalize_alias)
            .filter(|key| !key.is_empty())
            .collect();
        let fields: Vec<(match_sky::Equatorial, match_sky::Angle)> =
            frames.iter().filter_map(frame_field).collect();

        // Every library Target is assessed, so one whose containment is
        // unknown (no extent, no field) is never dropped before it can ask for
        // a review; the named or confirmed ones show even when Unresolved.
        let mut seen = HashSet::new();
        let mut assessments: Vec<TargetAssessment> = Vec::new();
        for candidate in saved {
            if !seen.insert(candidate.id) {
                continue;
            }
            let candidate = self.with_catalogue_facts(candidate);
            let confirmed = confirmed == Some(candidate.id);
            let named = candidate.aliases.iter().any(|a| keys.contains(&a.normalized));
            let assessment = assess_target(&candidate, frames);
            if confirmed || named || assessment.state != AssociationState::Unresolved {
                assessments.push(assessment);
            }
        }
        let mut seed_indices: BTreeSet<usize> = BTreeSet::new();
        if !keys.is_empty() {
            for (index, record) in self.records.iter().enumerate() {
                if record.aliases.iter().any(|a| keys.contains(&a.normalized)) {
                    seed_indices.insert(index);
                }
            }
        }
        // Seed objects with a measured extent are offered by their coverage of
        // the union of the frames' fields; the rest by their centre in a field.
        let widest = self
            .records
            .iter()
            .filter_map(|record| record.angular_size.as_ref())
            .map(|size| size.major_arcmin / 2.0 / 60.0)
            .fold(0.0, f64::max);
        let mut graded: HashSet<usize> = HashSet::new();
        // Seed hits offered only by an unmeasured centre in the field.
        let mut centre_only: HashSet<usize> = HashSet::new();
        for &(pointing, radius) in &fields {
            let reach = match_sky::Angle::from_degrees(widest + radius.degrees());
            for found in self.positions.query(pointing, Constraint::circular(reach)) {
                let index = found.object.index;
                let record = &self.records[index];
                let measured =
                    record.angular_size.as_ref().is_some_and(|size| size.minor_arcmin.is_some());
                if !measured {
                    if found.separation.degrees() <= radius.degrees() {
                        seed_indices.insert(index);
                        centre_only.insert(index);
                    }
                } else if graded.insert(index) {
                    let candidate = self.materialize(record);
                    let on_pointing = covers_any(&candidate, frames);
                    if coverage(&candidate, frames).is_some_and(|c| c.offered(on_pointing)) {
                        seed_indices.insert(index);
                    }
                }
            }
        }
        // The bundled seed only offers Targets to choose from: it never
        // associates, so a seed hit is at most NeedsReview (J28 S13).
        for index in seed_indices {
            let record = &self.records[index];
            if seen.insert(record.id) {
                let mut assessment = assess_target(&self.materialize(record), frames);
                if assessment.state == AssociationState::Suggested {
                    assessment.state = AssociationState::NeedsReview;
                }
                // An Unresolved seed hit that no frame's OBJECT names is noise
                // (krhh8: "Gulf of Mexico"), hidden like an unresolved saved one.
                let named = record.aliases.iter().any(|a| keys.contains(&a.normalized));
                if assessment.state == AssociationState::Unresolved
                    && centre_only.contains(&index)
                    && !named
                {
                    continue;
                }
                assessments.push(assessment);
            }
        }

        assessments.sort_by(|a, b| {
            // A footprint-qualified Target leads; then objects dominating the
            // field, then the rest, each by coverage score (unmeasured last),
            // then by size, so the largest of equals leads.
            let suggested = |x: &TargetAssessment| {
                state_order(&x.state) > state_order(&AssociationState::Suggested)
            };
            let not_dominant = |x: &TargetAssessment| !grade(x).is_some_and(Coverage::dominates);
            // Hundredths: scores within a hundredth tie.
            #[allow(clippy::cast_possible_truncation)]
            let rounded = |x: &TargetAssessment| {
                (grade(x).map_or(-1.0, Coverage::score) * 100.0).round() as i64
            };
            suggested(a)
                .cmp(&suggested(b))
                .then_with(|| not_dominant(a).cmp(&not_dominant(b)))
                .then_with(|| rounded(b).cmp(&rounded(a)))
                .then_with(|| major_axis(&b.candidate).total_cmp(&major_axis(&a.candidate)))
                .then_with(|| state_order(&a.state).cmp(&state_order(&b.state)))
                .then_with(|| a.candidate.designation.cmp(&b.candidate.designation))
                .then_with(|| a.candidate.id.cmp(&b.candidate.id))
        });
        assessments
    }
}

/// The coverage an assessment recorded.
fn grade(assessment: &TargetAssessment) -> Option<Coverage> {
    assessment.evidence.iter().find_map(|e| match *e {
        EvidenceItem::Coverage { cover, fill, .. } => Some(Coverage { cover, fill }),
        _ => None,
    })
}

/// The candidate's major axis in arcminutes, `-1` when unmeasured so it sorts
/// after every measured object: the largest object in the field leads.
fn major_axis(candidate: &TargetCandidate) -> f64 {
    candidate.angular_size.as_ref().map_or(-1.0, |size| size.major_arcmin)
}

fn seed_record(ns: &Uuid, entry: SeedEntry) -> Result<SeedRecord, LibraryError> {
    let designation = entry.primary_designation;
    if normalize_alias(&designation).is_empty() {
        return Err(LibraryError::InvalidInput(format!(
            "seed entry {:?} has no searchable designation",
            entry.simbad_oid
        )));
    }
    let mut aliases: Vec<ResolvedAlias> = Vec::with_capacity(entry.aliases.len() + 1);
    if !entry.aliases.iter().any(|a| a.alias == designation) {
        aliases.push(ResolvedAlias::new(designation.clone(), AliasKind::Designation));
    }
    for seed_alias in entry.aliases {
        if !aliases.iter().any(|a| a.alias == seed_alias.alias) {
            let alias = ResolvedAlias::new(seed_alias.alias, seed_alias.kind);
            if !alias.normalized.is_empty() {
                aliases.push(alias);
            }
        }
    }
    let located = validated_coordinates(entry.ra_deg, entry.dec_deg)
        .filter(|_| match_position(entry.ra_deg, entry.dec_deg).is_some());
    let angular_size =
        entry.angular_size.map(|size| seed_angular_size(&designation, &size)).transpose()?;
    let mut catalogues: Vec<CatalogueMembership> =
        aliases.iter().filter_map(|a| alias_membership(&a.alias)).collect();
    catalogues.sort_by(|a, b| membership_order(a).cmp(&membership_order(b)));
    catalogues.dedup();
    Ok(SeedRecord {
        id: target_id_from_designation(ns, &designation),
        simbad_oid: entry.simbad_oid,
        designation,
        common_name: entry.common_name,
        object_type: entry.object_type,
        coordinates: located,
        aliases,
        angular_size,
        catalogues,
    })
}

/// A seed size is either absent or a positive finite major axis with an
/// optional positive minor axis and a position angle in `[0, 360]`.
fn seed_angular_size(
    designation: &str,
    size: &SeedAngularSize,
) -> Result<AngularSize, LibraryError> {
    let positive = |v: f64| v.is_finite() && v > 0.0;
    if !positive(size.major_arcmin)
        || size.minor_arcmin.is_some_and(|v| !positive(v))
        || size.pa_deg.is_some_and(|v| !(0.0..=360.0).contains(&v))
    {
        return Err(LibraryError::InvalidInput(format!(
            "seed entry {designation:?} has an invalid angular size"
        )));
    }
    Ok(AngularSize {
        major_arcmin: size.major_arcmin,
        minor_arcmin: size.minor_arcmin,
        pa_deg: size.pa_deg,
    })
}

fn saved_hit<'a>(
    prepared: &PreparedQuery,
    index: usize,
    candidate: &'a TargetCandidate,
) -> Option<RankedHit<'a>> {
    let separation_deg = match prepared.cone {
        Some((center, radius)) => {
            let object = Positioned { index, position: candidate_position(candidate)? };
            let found = is_framed(center, &object, Membership::Circular { radius });
            if !found.in_frame {
                return None;
            }
            Some(found.separation.degrees())
        }
        None => None,
    };
    Some(RankedHit {
        source: HitSource::Saved(index),
        id: candidate.id,
        designation: &candidate.designation,
        text: prepared.text_filter(candidate_aliases(candidate))?.matched(),
        prominence: None,
        separation_deg,
    })
}

// `#[path]` keeps these resolvable when `tests/targets.rs` includes this file whole.
#[path = "targets/assessment.rs"]
mod assessment;
#[path = "targets/coverage.rs"]
mod coverage;
use coverage::{coverage, Coverage};
pub use coverage::{
    CONTAINED_MIN_FILL, EDGE_MIN_COVER, PART_MIN_FILL, WHOLE_COVER, WHOLE_MIN_FILL,
};
#[path = "targets/provider.rs"]
mod provider;
#[path = "targets/user.rs"]
mod user;
pub use assessment::*;
use assessment::{covers_any, frame_field, state_order};
pub use provider::*;
pub use user::*;
