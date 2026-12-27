// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session listing: asset and session reads, the listed-session scope and its quality states.

#[allow(clippy::wildcard_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Assets and sessions
// ---------------------------------------------------------------------------

impl Catalog {
    /// # Errors
    /// `NotFound` for an unknown asset.
    pub async fn asset(&self, id: Uuid) -> Result<Asset> {
        let mut conn = self.reader().await?;
        load_asset(&mut conn, id).await
    }

    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn location_assets(&self, location_id: Uuid) -> Result<Vec<Asset>> {
        let mut conn = self.reader().await?;
        location_assets(&mut conn, location_id).await
    }

    /// The relative path of every asset the catalog records in `location_id`,
    /// without reading their records. A Missing or Trashed record's path
    /// carries the size and modification time its file had when last
    /// observed ([`RecordedPath::vacated`]); every other record's file,
    /// Retired ones included, the catalog holds at its path. The path an
    /// archive move's record left carries them too, from the observation the
    /// move started from, until the move settles: the original stays there
    /// meanwhile, waiting to be retired.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn location_recorded_paths(&self, location_id: Uuid) -> Result<Vec<RecordedPath>> {
        let mut conn = self.reader().await?;
        let rows =
            sqlx::query(RECORDED_PATHS).bind(location_id.to_string()).fetch_all(&mut *conn).await?;
        rows.iter()
            .map(|row| {
                let path = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
                let vacated = if row.try_get::<i64, _>("vacated")? == 1 {
                    let size: i64 = row.try_get("size_bytes")?;
                    let modified: String = row.try_get("modified_ns")?;
                    let corrupt = |what: &str| {
                        LibraryError::PersistenceFailure(format!("corrupt asset {what}"))
                    };
                    Some(SizeAndTime {
                        size_bytes: u64::try_from(size).map_err(|_| corrupt("size"))?,
                        modified_ns: modified.parse().map_err(|_| corrupt("modification time"))?,
                    })
                } else {
                    None
                };
                Ok(RecordedPath { path, vacated })
            })
            .collect()
    }

    /// Sessions in list order (see [`SessionQuery`]): without a filter each
    /// summary covers the session's live frames, under [`SessionFilter::Trashed`]
    /// its Trashed frames alone.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_sessions(&self, query: &SessionQuery) -> Result<Vec<SessionSummary>> {
        let mut conn = self.reader().await?;
        read_session_page(&mut conn, query, || async {}).await
    }

    /// [`Self::list_sessions`] for the Sessions page. Under
    /// [`SessionFilter::NeedsCalibration`] the drifted pins of the sessions
    /// that filter would list in `query`'s scope are hashed first, as for the
    /// queue and its count, so the rows and the count agree whichever loads
    /// first (LIB-AC-33). Other filters read no calibration and hash nothing.
    /// `probe` revalidates the live root around each read.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_sessions_hashed<P: SourceProbe>(
        &self,
        query: &SessionQuery,
        probe: P,
    ) -> Result<Vec<SessionSummary>> {
        if query.filter == Some(SessionFilter::NeedsCalibration) {
            self.hash_listed_drift(query.include_superseded, query.location_id, probe).await?;
        }
        self.list_sessions(query).await
    }

    /// The ids of the sessions [`Self::list_sessions`] returns for `query`, in
    /// the same order, without reading their frames.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_session_ids(&self, query: &SessionQuery) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        read_session_ids(&mut conn, query, || async {}).await
    }

    /// One session over its live frames: a Trashed frame is in none of its
    /// assets, members or counts (LIB-FR-18).
    ///
    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn session(&self, id: Uuid) -> Result<SessionDetail> {
        let mut conn = self.reader().await?;
        read_session_detail(&mut conn, id, || async {}).await
    }

    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn associations(&self, session_id: Uuid) -> Result<Vec<Association>> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        load_session_row(&mut tx, session_id).await?;
        let associations = load_associations(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(associations)
    }
}

/// Which of a session's recorded members a Sessions read covers: the live ones,
/// or under the "Trashed" filter the Trashed ones alone (LIB-FR-18).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Members {
    Live,
    Trashed,
}

impl Members {
    pub fn of(filter: Option<SessionFilter>) -> Self {
        match filter {
            None
            | Some(
                SessionFilter::NeedsTarget
                | SessionFilter::NeedsReview
                | SessionFilter::NotInAnyProject
                | SessionFilter::NeedsCalibration
                | SessionFilter::Duplicates,
            ) => Self::Live,
            Some(SessionFilter::Trashed) => Self::Trashed,
        }
    }

    pub fn holds(self, copy: &impl CaptureCopy) -> bool {
        (copy.availability() == Availability::Trashed) == (self == Self::Trashed)
    }
}

/// Sessions with a member of the read's scope in a Captures location, one row
/// per distinct effective IMAGETYP of those members, newest night first.
macro_rules! sessions_in_captures {
    ($scope:literal, $members:literal) => {
        concat!(
            "SELECT DISTINCT s.id, s.date_basis, s.capture_key, \
             a.image_type AS image_type FROM sessions s \
             CROSS JOIN session_members m ON m.session_id = s.id \
             CROSS JOIN assets a INDEXED BY assets_listing ON a.id = m.asset_id AND ",
            $scope,
            " JOIN locations l ON l.id = a.location_id \
             WHERE l.role = 'captures' AND (?1 = 1 OR s.superseded_by IS NULL) \
             AND (?2 IS NULL OR EXISTS (SELECT 1 FROM session_members n JOIN ",
            $members,
            " b ON b.id = n.asset_id WHERE n.session_id = s.id AND b.location_id = ?2)) \
             ORDER BY s.date_basis IS NULL, s.date_basis DESC, s.capture_key, s.id"
        )
    };
}

pub const LIVE_SESSIONS: &str = sessions_in_captures!("a.availability <> 'trashed'", "live_assets");
pub const TRASHED_SESSIONS: &str = sessions_in_captures!(
    "a.availability = 'trashed'",
    "(SELECT * FROM assets WHERE availability = 'trashed')"
);

/// Every session Sessions lists for this scope, in list order: light sessions of
/// Captures locations (LIB-FR-16). A session of known calibration frames (dark,
/// flat, bias) is never listed, wherever it is; one with an absent, blank or
/// unrecognised IMAGETYP is unknown evidence and stays listed. A session with no
/// member in the scope, such as one whose frames are all Trashed, is not listed.
pub async fn listed_sessions(
    conn: &mut SqliteConnection,
    include_superseded: bool,
    location_id: Option<Uuid>,
    members: Members,
) -> Result<Vec<Uuid>> {
    let sql = match members {
        Members::Live => LIVE_SESSIONS,
        Members::Trashed => TRASHED_SESSIONS,
    };
    let rows = sqlx::query(sql)
        .bind(i64::from(include_superseded))
        .bind(location_id.map(|id| id.to_string()))
        .fetch_all(&mut *conn)
        .await?;
    let mut listed: Vec<Uuid> = Vec::new();
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        if listed.last() == Some(&id) {
            continue;
        }
        let image_type: Option<String> = row.try_get("image_type")?;
        let evidence = CaptureMetadata { image_type, ..CaptureMetadata::default() };
        if evidence.is_light() != Some(false) {
            listed.push(id);
        }
    }
    Ok(listed)
}

/// The page of listed session ids `query` selects, in list order. The caller
/// holds one read transaction across the listing and the filter reads.
/// `between` runs after the listing; production passes a no-op.
pub async fn session_page<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionQuery,
    between: F,
) -> Result<Vec<Uuid>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let members = Members::of(query.filter);
    let listed =
        listed_sessions(conn, query.include_superseded, query.location_id, members).await?;
    between().await;
    let listed = session_filters::retain(conn, query.filter, listed).await?;
    let limit = if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) };
    Ok(listed
        .into_iter()
        .skip(usize::try_from(query.offset).unwrap_or(usize::MAX))
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect())
}

/// Each session's capture states over its live copies and over its Trashed
/// ones, each capture judged as the session's members judge it (D16).
pub async fn session_quality_states(
    conn: &mut SqliteConnection,
) -> Result<(HashMap<Uuid, HashSet<Quality>>, HashMap<Uuid, HashSet<Quality>>)> {
    // The briefs `load_copies` would read, in one pass with their session. Only
    // a capture with several copies, a decision or a measurement record needs a
    // full read; any other is Unreviewed (see `copy_ids_needing_quality`).
    let rows = sqlx::query(
        "SELECT a.id, a.location_id, a.availability, a.content_sha256, a.last_observed_at, \
         a.session_id, l.availability AS location_availability, \
         l.lifecycle AS location_lifecycle \
         FROM assets a JOIN locations l ON l.id = a.location_id \
         WHERE a.session_id IS NOT NULL AND a.availability <> 'retired' ORDER BY a.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut session_of = HashMap::with_capacity(rows.len());
    let mut briefs: Vec<CopyBrief> = Vec::with_capacity(rows.len());
    for row in &rows {
        let brief = CopyBrief::from_row(row)?;
        session_of.insert(brief.id, parse_uuid(&row.try_get::<String, _>("session_id")?)?);
        briefs.push(brief);
    }
    let (key_of, copies) = logical_captures(conn, &briefs).await?;
    let view =
        CaptureView { key_of, copies, candidates: BTreeSet::new(), provisional: HashMap::new() };
    let needed = view.copy_ids_needing_quality(conn).await?;
    let full: HashMap<Uuid, Asset> = load_copies::<Asset>(conn, &needed)
        .await?
        .into_iter()
        .map(|asset| (asset.id, asset))
        .collect();
    let mut quality_of: HashMap<&str, ApplicableQuality> = HashMap::new();
    let (mut live, mut trashed): (HashMap<Uuid, HashSet<Quality>>, HashMap<_, _>) =
        (HashMap::new(), HashMap::new());
    for brief in &briefs {
        let key = view.key(brief);
        let quality = *quality_of.entry(key).or_insert_with(|| {
            let found: Vec<&Asset> = view
                .copies
                .get(key)
                .into_iter()
                .flatten()
                .filter_map(|c| full.get(&c.id))
                .collect();
            if found.is_empty() {
                ApplicableQuality::Unreviewed
            } else {
                capture_quality(&found)
            }
        });
        let (Some(state), Some(session)) =
            (session_quality::counted_state(quality), session_of.get(&brief.id))
        else {
            continue;
        };
        let held =
            if brief.availability == Availability::Trashed { &mut trashed } else { &mut live };
        held.entry(*session).or_default().insert(state);
    }
    Ok((live, trashed))
}
