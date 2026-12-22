// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Asset rows and the capture view over a session's copies.

#[allow(clippy::wildcard_imports)]
use super::*;

pub async fn load_asset(conn: &mut SqliteConnection, id: Uuid) -> Result<Asset> {
    let row = sqlx::query(asset_sql!("WHERE a.id = ?1"))
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("asset {id}")))?;
    asset_from_row(&row)
}

pub async fn load_assets(conn: &mut SqliteConnection, ids: &BTreeSet<Uuid>) -> Result<Vec<Asset>> {
    load_copies(conn, ids).await
}

/// Every recorded copy (Trashed ones included) with these ids, by id.
///
/// # Errors
/// `NotFound` when any id has no record.
pub async fn load_copies<T: CaptureCopy>(
    conn: &mut SqliteConnection,
    ids: &BTreeSet<Uuid>,
) -> Result<Vec<T>> {
    let rows = sqlx::query(T::RECORDED_BY_IDS).bind(json_ids(ids)?).fetch_all(&mut *conn).await?;
    if rows.len() != ids.len() {
        return Err(LibraryError::NotFound("one or more assets".into()));
    }
    rows.iter().map(T::from_row).collect()
}

pub async fn location_assets(conn: &mut SqliteConnection, location_id: Uuid) -> Result<Vec<Asset>> {
    let rows = sqlx::query(asset_sql!("WHERE a.location_id = ?1 ORDER BY a.path_key"))
        .bind(location_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(asset_from_row).collect()
}

/// A recorded copy as D16 grouping, scoping and session summaries read it: a
/// full [`Asset`], or a [`CopyBrief`] for reads that need no observation.
pub trait CaptureCopy: Clone + Send + Sync {
    /// Every recorded copy with the ids bound as a JSON array, by id.
    const RECORDED_BY_IDS: &'static str;
    /// See [`COPIES_BY_DIGEST`].
    const BY_DIGEST: &'static str;
    /// See [`ASSETS_BY_IDS`].
    const BY_IDS: &'static str;

    fn from_row(row: &SqliteRow) -> Result<Self>;
    fn id(&self) -> Uuid;
    fn location_id(&self) -> Uuid;
    fn availability(&self) -> Availability;
    fn content_sha256(&self) -> Option<&str>;
    fn last_observed_at(&self) -> &String;
}

impl CaptureCopy for Asset {
    const RECORDED_BY_IDS: &'static str =
        asset_sql!("WHERE a.id IN (SELECT value FROM json_each(?1)) ORDER BY a.id");
    const BY_DIGEST: &'static str = COPIES_BY_DIGEST;
    const BY_IDS: &'static str = ASSETS_BY_IDS;

    fn from_row(row: &SqliteRow) -> Result<Self> {
        asset_from_row(row)
    }
    fn id(&self) -> Uuid {
        self.id
    }
    fn location_id(&self) -> Uuid {
        self.location_id
    }
    fn availability(&self) -> Availability {
        self.availability
    }
    fn content_sha256(&self) -> Option<&str> {
        self.fingerprint.content_sha256.as_deref()
    }
    fn last_observed_at(&self) -> &String {
        &self.last_observed_at
    }
}

/// The columns of a copy a session summary reads, without the observation and
/// fingerprint JSON a full [`Asset`] decodes: a 20,000-frame Sessions page
/// would otherwise decode tens of megabytes it never shows.
#[derive(Clone, Debug)]
pub struct CopyBrief {
    pub id: Uuid,
    pub location_id: Uuid,
    pub availability: Availability,
    /// The recorded fingerprint's digest (the generated `content_sha256` column).
    content_sha256: Option<String>,
    pub last_observed_at: String,
}

impl CaptureCopy for CopyBrief {
    const RECORDED_BY_IDS: &'static str =
        asset_sql!(brief "WHERE a.id IN (SELECT value FROM json_each(?1)) ORDER BY a.id");
    const BY_DIGEST: &'static str = BRIEFS_BY_DIGEST;
    const BY_IDS: &'static str = BRIEFS_BY_IDS;

    fn from_row(row: &SqliteRow) -> Result<Self> {
        Ok(Self {
            id: parse_uuid(&row.try_get::<String, _>("id")?)?,
            location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
            availability: read_availability(row)?,
            content_sha256: row.try_get("content_sha256")?,
            last_observed_at: row.try_get("last_observed_at")?,
        })
    }
    fn id(&self) -> Uuid {
        self.id
    }
    fn location_id(&self) -> Uuid {
        self.location_id
    }
    fn availability(&self) -> Availability {
        self.availability
    }
    fn content_sha256(&self) -> Option<&str> {
        self.content_sha256.as_deref()
    }
    fn last_observed_at(&self) -> &String {
        &self.last_observed_at
    }
}

/// D16 state of one read request: logical captures of its copies, their
/// duplicate candidates and the provisional state of their locations, each read
/// with one indexed query (location state once per location). Session
/// summaries read it over [`CopyBrief`]s; reads that judge a capture's quality
/// over full [`Asset`]s.
pub struct CaptureView<T = Asset> {
    /// Asset id → capture key: the capture's smallest asset id.
    pub key_of: HashMap<Uuid, String>,
    /// Capture key → every recorded copy, including Missing ones.
    pub copies: HashMap<String, Vec<T>>,
    pub candidates: BTreeSet<Uuid>,
    pub provisional: HashMap<Uuid, bool>,
}

impl<T: CaptureCopy> CaptureView<T> {
    pub async fn read(
        conn: &mut SqliteConnection,
        sessions: &[Uuid],
        assets: &[T],
    ) -> Result<Self> {
        let candidates = candidates_in_sessions(conn, sessions).await?;
        let (key_of, copies) = logical_captures(conn, assets).await?;
        // A retired location is never scanned again and a Trashed copy is in no
        // total, so a location whose read copies are all either keeps no scope
        // provisional.
        let mut locations: BTreeMap<Uuid, bool> = BTreeMap::new();
        for asset in assets {
            let counted =
                !matches!(asset.availability(), Availability::Retired | Availability::Trashed);
            *locations.entry(asset.location_id()).or_default() |= counted;
        }
        let mut provisional = HashMap::with_capacity(locations.len());
        for (id, counted) in locations {
            provisional.insert(id, counted && location_provisional(conn, id).await?);
        }
        Ok(Self { key_of, copies, candidates, provisional })
    }

    pub fn key(&self, asset: &T) -> &str {
        self.key_of.get(&asset.id()).map_or("", String::as_str)
    }

    pub fn location_provisional(&self, id: Uuid) -> bool {
        self.provisional.get(&id).copied().unwrap_or(true)
    }

    /// The session's summary over `assets`, its recorded members within `members`.
    /// Retired copies count no capture; a live read counts no Trashed copy.
    pub fn summary(
        &self,
        row: SessionRow,
        assets: &[T],
        successors: Vec<Uuid>,
        members: Members,
    ) -> SessionSummary {
        let location_ids: BTreeSet<Uuid> = assets.iter().map(CaptureCopy::location_id).collect();
        let provisional = location_ids.iter().any(|id| self.location_provisional(*id))
            || assets.iter().any(|asset| self.candidates.contains(&asset.id()));
        let captures: BTreeSet<&str> = assets
            .iter()
            .filter(|asset| asset.availability() != Availability::Retired && members.holds(*asset))
            .map(|asset| self.key(asset))
            .collect();
        SessionSummary {
            asset_count: u64::try_from(assets.len()).unwrap_or(u64::MAX),
            capture_count: u64::try_from(captures.len()).unwrap_or(u64::MAX),
            availability: session_availability(assets),
            last_observed_at: latest(assets.iter().map(CaptureCopy::last_observed_at)),
            provisional,
            successors,
            location_ids: location_ids.into_iter().collect(),
            session: row.session,
            rig: None,
            duplicates: None,
            quality_counts: QualityCounts::default(),
            measurements: SessionMeasurements::default(),
        }
    }

    /// Every copy the view read, across its captures.
    pub fn copy_ids(&self) -> BTreeSet<Uuid> {
        self.copies.values().flatten().map(CaptureCopy::id).collect()
    }

    /// The copies of every capture whose quality or measurements need a full read:
    /// one with several copies (digest conflicts, unproven copies), a copy with a
    /// decision, or a copy with a measurement record. A capture of one unreviewed
    /// copy with no record is Unreviewed with no measurements whatever its
    /// fingerprint says, so `fill_quality` reads it as such without a full copy.
    pub async fn copy_ids_needing_quality(
        &self,
        conn: &mut SqliteConnection,
    ) -> Result<BTreeSet<Uuid>> {
        let decided: Vec<String> = sqlx::query_scalar(
            "SELECT a.id FROM assets a INDEXED BY assets_decided \
             WHERE a.quality <> 'unreviewed' AND a.id IN (SELECT value FROM json_each(?1)) \
             UNION SELECT r.asset_id FROM measurement_records r \
             WHERE r.asset_id IN (SELECT value FROM json_each(?1))",
        )
        .bind(json_ids(&self.copy_ids())?)
        .fetch_all(&mut *conn)
        .await?;
        let decided: HashSet<Uuid> =
            decided.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?;
        Ok(self
            .copies
            .values()
            .filter(|copies| copies.len() > 1 || copies.iter().any(|c| decided.contains(&c.id())))
            .flatten()
            .map(CaptureCopy::id)
            .collect())
    }

    /// A summary's quality counts and measurements over the copies it counts
    /// as captures, each capture judged over all of its copies in `full`. The
    /// browse rows and the session detail both read them here.
    pub async fn fill_quality(
        &self,
        conn: &mut SqliteConnection,
        summary: &mut SessionSummary,
        assets: &[T],
        members: Members,
        full: &HashMap<Uuid, Asset>,
    ) -> Result<()> {
        let counted: Vec<&T> = assets
            .iter()
            .filter(|asset| asset.availability() != Availability::Retired && members.holds(*asset))
            .collect();
        summary.quality_counts = session_quality::quality_counts(counted.iter().map(|asset| {
            let key = self.key(asset);
            let copies: Vec<&Asset> = self
                .copies
                .get(key)
                .into_iter()
                .flatten()
                .filter_map(|copy| full.get(&copy.id()))
                .collect();
            let quality = if copies.is_empty() {
                ApplicableQuality::Unreviewed
            } else {
                capture_quality(&copies)
            };
            (key, quality)
        }));
        let measured: Vec<&Asset> =
            counted.iter().filter_map(|asset| full.get(&asset.id())).collect();
        summary.measurements = session_quality::session_measurements(conn, &measured).await?;
        Ok(())
    }
}

impl CaptureView {
    /// Every copy the view read, by id.
    pub fn full_copies(&self) -> HashMap<Uuid, Asset> {
        self.copies.values().flatten().map(|copy| (copy.id, copy.clone())).collect()
    }

    /// These assets grouped by logical capture.
    pub fn group<'a>(&self, assets: &'a [Asset]) -> BTreeMap<String, Vec<&'a Asset>> {
        let mut groups: BTreeMap<String, Vec<&Asset>> = BTreeMap::new();
        for asset in assets {
            groups.entry(self.key(asset).to_owned()).or_default().push(asset);
        }
        groups
    }

    pub fn copies_of(&self, key: &str) -> Vec<&Asset> {
        self.copies.get(key).map(|copies| copies.iter().collect()).unwrap_or_default()
    }

    pub fn quality(&self, key: &str) -> ApplicableQuality {
        capture_quality(&self.copies_of(key))
    }

    /// Oldest last completed verification of the copies whose decision speaks
    /// for this capture as Usable.
    pub fn verified_at(&self, key: &str) -> Option<String> {
        oldest(
            self.copies_of(key)
                .into_iter()
                .filter(|copy| copy.applicable_quality() == ApplicableQuality::Usable)
                .filter_map(|copy| copy.last_verified_at.as_ref()),
        )
    }

    pub fn members(&self, assets: &[Asset]) -> Vec<SessionMember> {
        self.group(assets)
            .into_iter()
            .map(|(key, present)| {
                let copies = self.copies_of(&key);
                let digests = digests_of(&copies);
                SessionMember {
                    copies: copies.iter().map(|copy| copy.id).collect(),
                    content_sha256: (digests.len() == 1)
                        .then(|| digests.first().map(|digest| (*digest).to_owned()))
                        .flatten(),
                    applicable_quality: capture_quality(&copies),
                    copy_qualities: copies
                        .iter()
                        .map(|copy| (copy.id, copy.applicable_quality()))
                        .collect(),
                    duplicate_candidate: present
                        .iter()
                        .any(|asset| self.candidates.contains(&asset.id)),
                }
            })
            .collect()
    }
}

pub fn digests_of<'a>(copies: &[&'a Asset]) -> Vec<&'a str> {
    let digests: BTreeSet<&str> =
        copies.iter().filter_map(|copy| copy.fingerprint.content_sha256.as_deref()).collect();
    digests.into_iter().collect()
}

/// Applicable quality of one logical capture (D16). Copies whose SHA-256 differ
/// are conflicting copies: neither substitutes for the other. A decision speaks for
/// the capture only once every readable copy carries the proven digest.
pub fn capture_quality(copies: &[&Asset]) -> ApplicableQuality {
    if digests_of(copies).len() > 1 {
        return ApplicableQuality::ConflictingCopies;
    }
    let unproven = copies.len() > 1
        && copies.iter().any(|copy| {
            copy.fingerprint.content_sha256.is_none() && copy.availability != Availability::Missing
        });
    match logical_quality(copies) {
        ApplicableQuality::Usable if unproven => {
            ApplicableQuality::VerificationPending { previous: Quality::Usable }
        }
        ApplicableQuality::Unusable if unproven => {
            ApplicableQuality::VerificationPending { previous: Quality::Unusable }
        }
        quality => quality,
    }
}
