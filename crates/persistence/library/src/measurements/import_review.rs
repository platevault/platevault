// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Each non-Retired scope asset in scope order with its absolute native
    /// path, path text, basename, fingerprint and its content identity: the
    /// SHA-256 last observed of its current bytes.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `InvalidInput` for a path of another
    /// operating system.
    pub async fn import_candidates(&self, scope: &[Uuid]) -> Result<Vec<ImportCandidate>> {
        let ids: BTreeSet<Uuid> = scope.iter().copied().collect();
        let mut conn = self.reader().await?;
        let assets: HashMap<Uuid, Asset> = load_assets(&mut conn, &ids)
            .await?
            .into_iter()
            .map(|asset| (asset.id, asset))
            .collect();
        let identities = identities(&mut conn, &ids).await?;
        let mut locations: HashMap<Uuid, Location> = HashMap::new();
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::with_capacity(ids.len());
        for id in scope {
            let asset = &assets[id];
            if !seen.insert(*id) || asset.availability == Availability::Retired {
                continue;
            }
            if let Entry::Vacant(slot) = locations.entry(asset.location_id) {
                slot.insert(load_location(&mut conn, asset.location_id).await?);
            }
            let root = locations[&asset.location_id].path.to_path_buf()?;
            let path = root.join(asset.relative_path.relative_path()?);
            // The asset's durable current digest; none while unknown or a
            // rehash is owed, and the row is held for review (PIX-FR-01).
            let identity = identities.get(id).cloned().unwrap_or_default();
            let sha256 = trusted_digest(asset, &identity).map(str::to_owned);
            candidates.push(ImportCandidate {
                asset_id: *id,
                path: NativePath::from_path(&path),
                path_text: path.to_str().map(str::to_owned),
                basename: path.file_name().and_then(|name| name.to_str()).map(str::to_owned),
                fingerprint: asset.fingerprint.clone(),
                sha256,
            });
        }
        Ok(candidates)
    }

    /// Store a parsed and matched import as a durable `reviewed` proposal at
    /// revision 1. Attaches no value.
    ///
    /// # Errors
    /// `InvalidInput` for an inconsistent review: an empty or repeated scope,
    /// a candidate outside the scope, a matched row without its asset and
    /// basis, an unmatched row with one, a resolved row, a repeated line or
    /// index, a cell outside the columns or a non-finite value; `NotFound` for
    /// an unknown scope asset.
    pub async fn create_import_review(&self, review: &ImportReviewInput) -> Result<ImportReview> {
        let scope = validate_review(review)?;
        let stored = write_txn!(self, |conn| {
            load_assets(conn, &scope).await?;
            let id = Uuid::new_v4();
            let sequence: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(sequence), 0) + 1 FROM measurement_imports",
            )
            .fetch_one(&mut *conn)
            .await?;
            sqlx::query(
                "INSERT INTO measurement_imports (id, sequence, format, state, revision, source, \
                 module_version, psf_type, preamble, layout, scope, reviewed_at) \
                 VALUES (?1, ?2, ?3, 'reviewed', 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .bind(id.to_string())
            .bind(sequence)
            .bind(to_text(&review.format)?)
            .bind(to_json(&review.source)?)
            .bind(&review.module_version)
            .bind(&review.psf_type)
            .bind(to_json(&review.preamble)?)
            .bind(to_text(&review.layout)?)
            .bind(to_json(&review.scope)?)
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            for column in &review.columns {
                sqlx::query(
                    "INSERT INTO measurement_import_columns (import_id, position, body) \
                     VALUES (?1, ?2, ?3)",
                )
                .bind(id.to_string())
                .bind(i64::from(column.position))
                .bind(to_json(column)?)
                .execute(&mut *conn)
                .await?;
            }
            for row in &review.rows {
                write_row(conn, id, row, true).await?;
            }
            for (asset, basis) in &review.bases {
                sqlx::query(
                    "INSERT INTO measurement_import_bases (import_id, asset_id, basis) \
                     VALUES (?1, ?2, ?3)",
                )
                .bind(id.to_string())
                .bind(asset.to_string())
                .bind(to_json(basis)?)
                .execute(&mut *conn)
                .await?;
            }
            load_review(conn, id).await?
        });
        Ok(stored)
    }

    /// # Errors
    /// `NotFound` for an unknown review.
    pub async fn import_review(&self, id: Uuid) -> Result<ImportReview> {
        let mut conn = self.reader().await?;
        load_review(&mut conn, id).await
    }

    /// Confirm a reviewed import once: resolve ambiguous rows to listed
    /// candidates, require every attached asset to still match its review
    /// basis, then commit the state, the resolutions and the values of mapped
    /// columns together. Nothing is written on refusal.
    ///
    /// `current` is the SHA-256 of each attaching asset's bytes, hashed by the
    /// caller just before confirming (`None` when unreadable). A matched row
    /// held at review (its basis has no digest, or its current bytes differed
    /// from the digest `PlateVault` recorded) attaches nothing and is returned
    /// unattached; the other rows still attach.
    ///
    /// # Errors
    /// `Conflict` naming the review when it is already confirmed, or naming
    /// an attached asset that changed or was retired since review, whose
    /// `current` digest differs from its basis, or a resolved candidate that
    /// was held at review;
    /// `InvalidInput` for a resolution of a row that is not ambiguous, an asset
    /// outside the row's candidates, a row resolved twice or one asset on two
    /// rows; `NotFound` for an unknown review.
    pub async fn confirm_import(
        &self,
        id: Uuid,
        resolutions: &[RowResolution],
        current: &BTreeMap<Uuid, Option<String>>,
    ) -> Result<ConfirmedImport> {
        let confirmed = write_txn!(self, |conn| {
            let review = load_review(conn, id).await?;
            if review.state == ImportReviewState::Confirmed {
                return Err(conflict(id, review.revision));
            }
            let reviewed_bases = load_bases(conn, id).await?;
            let rows = resolve_rows(&review.rows, &reviewed_bases, resolutions)?;
            let attached: BTreeSet<Uuid> = rows.iter().filter_map(|row| row.asset_id).collect();
            let assets: HashMap<Uuid, Asset> = load_assets(conn, &attached)
                .await?
                .into_iter()
                .map(|asset| (asset.id, asset))
                .collect();
            let mut held = BTreeSet::new();
            for row in &rows {
                let (Some(asset_id), Some(basis)) = (row.asset_id, row.basis.as_ref()) else {
                    continue;
                };
                let asset = &assets[&asset_id];
                if held_at_review(basis) && row.match_state != RowMatch::Resolved {
                    held.insert(row.line);
                    continue;
                }
                if held_at_review(basis)
                    || asset.availability == Availability::Retired
                    || !fingerprint_matches(&asset.fingerprint, &reviewed_fingerprint(basis))
                    || current.get(&asset_id).cloned().flatten() != basis.sha256
                {
                    return Err(conflict(asset.id, asset.observation_revision));
                }
            }
            let mapped: BTreeMap<u32, &ImportColumn> = review
                .columns
                .iter()
                .filter(|column| column.class == ColumnClass::Mapped)
                .map(|column| (column.position, column))
                .collect();
            for (row, reviewed) in rows.iter().zip(&review.rows) {
                if row.match_state != reviewed.match_state {
                    write_row(conn, id, row, false).await?;
                }
                let Some(asset_id) = row.asset_id.filter(|_| !held.contains(&row.line)) else {
                    continue;
                };
                for cell in &row.values {
                    let Some(column) = mapped.get(&cell.position) else { continue };
                    let stored = StoredValue {
                        column: column.header.clone(),
                        label: format!("{} ({IMPORTED_LABEL})", column.header),
                        value: cell.value,
                        raw: cell.raw.clone(),
                        reason: cell.reason.clone(),
                        units: column.units,
                        units_basis: column.units_basis.clone(),
                        warnings: column.warnings.clone(),
                        match_state: row.match_state,
                    };
                    sqlx::query(
                        "INSERT INTO measurement_import_values \
                         (import_id, line, position, asset_id, body) VALUES (?1, ?2, ?3, ?4, ?5)",
                    )
                    .bind(id.to_string())
                    .bind(db_count(row.line)?)
                    .bind(i64::from(cell.position))
                    .bind(asset_id.to_string())
                    .bind(to_json(&stored)?)
                    .execute(&mut *conn)
                    .await?;
                }
            }
            sqlx::query(
                "UPDATE measurement_imports SET state = 'confirmed', confirmed_at = ?2, \
                 revision = revision + 1 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            let review = load_review(conn, id).await?;
            let rows = sqlx::query(value_sql!("WHERE v.import_id = ?1"))
                .bind(id.to_string())
                .fetch_all(&mut *conn)
                .await?;
            let values = imported_rows(&rows, &assets, &identities(conn, &attached).await?)?;
            let (attached, unattached) = review
                .rows
                .iter()
                .cloned()
                .partition(|row| row.asset_id.is_some() && !held.contains(&row.line));
            ConfirmedImport { review, attached, unattached, values }
        });
        Ok(confirmed)
    }

    /// Confirmed imported values of `assets`, newest import first. Each reads
    /// `unverified`; its drift is derived from the asset's current evidence
    /// against the import basis without rehashing.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset.
    pub async fn imported_values(&self, assets: &[Uuid]) -> Result<Vec<ImportedValue>> {
        let ids: BTreeSet<Uuid> = assets.iter().copied().collect();
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let loaded: HashMap<Uuid, Asset> = load_assets(&mut snapshot, &ids)
            .await?
            .into_iter()
            .map(|asset| (asset.id, asset))
            .collect();
        let rows = sqlx::query(value_sql!("WHERE v.asset_id IN (SELECT value FROM json_each(?1))"))
            .bind(json_ids(&ids)?)
            .fetch_all(&mut *snapshot)
            .await?;
        let identities = identities(&mut snapshot, &ids).await?;
        snapshot.rollback().await?;
        imported_rows(&rows, &loaded, &identities)
    }
}

pub(super) fn validate_review(review: &ImportReviewInput) -> Result<BTreeSet<Uuid>> {
    let invalid = |message: String| Err(LibraryError::InvalidInput(message));
    if review.scope.is_empty() {
        return Err(LibraryError::invalid_field("scope", "an import review needs a scope"));
    }
    super::super::project_inputs::require_distinct(review.scope.iter().copied(), "asset", "scope")?;
    let scope: BTreeSet<Uuid> = review.scope.iter().copied().collect();
    if review.source.sha256.trim().is_empty() {
        return Err(LibraryError::invalid_field(
            "source.sha256",
            "the import source needs its SHA-256",
        ));
    }
    let mut positions = BTreeSet::new();
    for (index, column) in review.columns.iter().enumerate() {
        if !positions.insert(column.position) {
            return Err(LibraryError::invalid_field(
                &format!("columns.{index}.position"),
                format!("column position {} is listed twice", column.position),
            ));
        }
    }
    for asset in review.bases.keys() {
        if !scope.contains(asset) {
            return invalid(format!("basis asset {asset} is outside the import scope"));
        }
    }
    let mut lines = BTreeSet::new();
    let mut indexes = BTreeSet::new();
    for row in &review.rows {
        if !lines.insert(row.line) {
            return invalid(format!("line {} is listed twice", row.line));
        }
        if let Some(index) = row.index {
            if !indexes.insert(index) {
                return invalid(format!("row index {index} is listed twice"));
            }
        }
        validate_row(row, &scope, &review.bases, &positions)?;
    }
    Ok(scope)
}

pub(super) fn validate_row(
    row: &ImportRow,
    scope: &BTreeSet<Uuid>,
    bases: &BTreeMap<Uuid, ImportBasis>,
    positions: &BTreeSet<u32>,
) -> Result<()> {
    let line = row.line;
    let invalid = |message: String| Err(LibraryError::InvalidInput(message));
    if let Some(outside) = row.candidates.iter().find(|candidate| !scope.contains(candidate)) {
        return invalid(format!("line {line} lists candidate {outside} outside the import scope"));
    }
    match row.match_state {
        RowMatch::MatchedPath | RowMatch::MatchedName => {
            let attached = row.asset_id.filter(|asset| row.candidates.contains(asset));
            if attached.is_none() || row.basis.is_none() {
                return invalid(format!("matched line {line} needs its candidate asset and basis"));
            }
        }
        RowMatch::Ambiguous | RowMatch::Unmatched | RowMatch::Unparsed => {
            if row.asset_id.is_some() || row.basis.is_some() {
                return invalid(format!("line {line} is not matched and attaches no asset"));
            }
            if let Some(missing) = row.candidates.iter().find(|candidate| {
                row.match_state == RowMatch::Ambiguous && !bases.contains_key(candidate)
            }) {
                return invalid(format!("candidate {missing} of line {line} has no review basis"));
            }
        }
        RowMatch::Resolved => {
            return invalid(format!("line {line} cannot be resolved before confirmation"));
        }
    }
    for cell in &row.values {
        if !positions.contains(&cell.position) {
            return invalid(format!("line {line} has a cell at unknown column {}", cell.position));
        }
        if cell.value.is_some_and(|value| !value.is_finite()) {
            return invalid(format!("line {line} column {} is not a finite number", cell.position));
        }
    }
    Ok(())
}

/// Apply the resolutions to a review's rows; one asset per row.
pub(super) fn resolve_rows(
    reviewed: &[ImportRow],
    review_bases: &BTreeMap<Uuid, ImportBasis>,
    resolutions: &[RowResolution],
) -> Result<Vec<ImportRow>> {
    let mut rows = reviewed.to_vec();
    let mut resolved = BTreeSet::new();
    for resolution in resolutions {
        let index = resolution.index;
        if !resolved.insert(index) {
            return Err(LibraryError::InvalidInput(format!("row index {index} is resolved twice")));
        }
        let row = rows
            .iter_mut()
            .find(|row| row.index == Some(index))
            .ok_or_else(|| LibraryError::InvalidInput(format!("no row has index {index}")))?;
        if row.match_state != RowMatch::Ambiguous {
            return Err(LibraryError::InvalidInput(format!(
                "row index {index} is {}; only an ambiguous row is resolved",
                to_text(&row.match_state)?
            )));
        }
        if !row.candidates.contains(&resolution.asset_id) {
            return Err(LibraryError::InvalidInput(format!(
                "asset {} is not a listed candidate of row index {index}",
                resolution.asset_id
            )));
        }
        let basis = review_bases.get(&resolution.asset_id).cloned().ok_or_else(|| {
            LibraryError::InvalidInput(format!("asset {} has no review basis", resolution.asset_id))
        })?;
        row.match_state = RowMatch::Resolved;
        row.asset_id = Some(resolution.asset_id);
        row.basis = Some(basis);
    }
    let mut attached = BTreeSet::new();
    for row in &rows {
        if let Some(asset) = row.asset_id {
            if !attached.insert(asset) {
                return Err(LibraryError::InvalidInput(format!(
                    "asset {asset} would be attached to more than one row"
                )));
            }
        }
    }
    Ok(rows)
}

/// A row whose frame bytes could not be hashed at review, or hashed to other
/// bytes than the digest `PlateVault` recorded for that frame, never attaches.
pub(super) fn held_at_review(basis: &ImportBasis) -> bool {
    match (&basis.sha256, &basis.fingerprint.content_sha256) {
        (None, _) => true,
        (Some(current), Some(recorded)) => current != recorded,
        (Some(_), None) => false,
    }
}

/// The reviewed fingerprint with the review's digest when it records none.
pub(super) fn reviewed_fingerprint(basis: &ImportBasis) -> ObservationFingerprint {
    let mut fingerprint = basis.fingerprint.clone();
    if fingerprint.content_sha256.is_none() {
        fingerprint.content_sha256.clone_from(&basis.sha256);
    }
    fingerprint
}

/// `matches` only when the import's reviewed digest and the asset's known
/// current digest (no rehash owed) are both present and equal; `differs` when
/// the recorded stats differ; every other case, an unavailable asset too, is
/// `unknown` (PIX-FR-01).
pub(super) fn drift(
    asset: &Asset,
    identity: &ContentIdentity,
    basis: Option<&ImportBasis>,
) -> Drift {
    let Some(basis) = basis else { return Drift::Unknown };
    if asset.availability != Availability::Available {
        return Drift::Unknown;
    }
    let reviewed = reviewed_fingerprint(basis);
    let mut stats = reviewed.clone();
    stats.content_sha256 = None;
    if !fingerprint_matches(&asset.fingerprint, &stats) {
        return Drift::Differs;
    }
    match (reviewed.content_sha256.as_deref(), trusted_digest(asset, identity)) {
        (Some(reviewed), Some(current)) if reviewed == current => Drift::Matches,
        _ => Drift::Unknown,
    }
}

pub(super) async fn write_row(
    conn: &mut SqliteConnection,
    import: Uuid,
    row: &ImportRow,
    insert: bool,
) -> Result<()> {
    let sql = if insert {
        "INSERT INTO measurement_import_rows (import_id, line, match_state, asset_id, body) \
         VALUES (?1, ?2, ?3, ?4, ?5)"
    } else {
        "UPDATE measurement_import_rows SET match_state = ?3, asset_id = ?4, body = ?5 \
         WHERE import_id = ?1 AND line = ?2"
    };
    sqlx::query(sql)
        .bind(import.to_string())
        .bind(db_count(row.line)?)
        .bind(to_text(&row.match_state)?)
        .bind(row.asset_id.map(|id| id.to_string()))
        .bind(to_json(row)?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub(super) async fn load_review(conn: &mut SqliteConnection, id: Uuid) -> Result<ImportReview> {
    let row = sqlx::query(
        "SELECT state, revision, format, source, module_version, psf_type, preamble, layout, \
         scope, reviewed_at, confirmed_at FROM measurement_imports WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("import review {id}")))?;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM measurement_import_columns WHERE import_id = ?1 ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM measurement_import_rows WHERE import_id = ?1 ORDER BY line",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    Ok(ImportReview {
        review_id: id,
        revision: revision(row.try_get("revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        format: from_text(&row.try_get::<String, _>("format")?)?,
        source: from_json(&row.try_get::<String, _>("source")?)?,
        module_version: row.try_get("module_version")?,
        psf_type: row.try_get("psf_type")?,
        preamble: from_json(&row.try_get::<String, _>("preamble")?)?,
        layout: from_text(&row.try_get::<String, _>("layout")?)?,
        scope: from_json(&row.try_get::<String, _>("scope")?)?,
        columns: columns.iter().map(|body| from_json(body)).collect::<Result<_>>()?,
        rows: rows.iter().map(|body| from_json(body)).collect::<Result<_>>()?,
        reviewed_at: row.try_get("reviewed_at")?,
        confirmed_at: row.try_get("confirmed_at")?,
    })
}

pub(super) async fn load_bases(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<BTreeMap<Uuid, ImportBasis>> {
    sqlx::query("SELECT asset_id, basis FROM measurement_import_bases WHERE import_id = ?1")
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| {
            Ok((
                parse_uuid(&row.try_get::<String, _>("asset_id")?)?,
                from_json(&row.try_get::<String, _>("basis")?)?,
            ))
        })
        .collect()
}

pub(super) fn imported_rows(
    rows: &[SqliteRow],
    assets: &HashMap<Uuid, Asset>,
    identities: &HashMap<Uuid, ContentIdentity>,
) -> Result<Vec<ImportedValue>> {
    rows.iter()
        .map(|row| {
            let asset_id = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
            let stored: StoredValue = from_json(&row.try_get::<String, _>("body")?)?;
            let basis: Option<ImportBasis> =
                row.try_get::<Option<String>, _>("basis")?.as_deref().map(from_json).transpose()?;
            let asset = assets.get(&asset_id).ok_or_else(|| {
                LibraryError::PersistenceFailure(format!(
                    "imported value of unloaded asset {asset_id}"
                ))
            })?;
            let position: i64 = row.try_get("position")?;
            Ok(ImportedValue {
                import_id: parse_uuid(&row.try_get::<String, _>("import_id")?)?,
                asset_id,
                column: stored.column,
                position: u32::try_from(position).map_err(|_| {
                    LibraryError::PersistenceFailure(format!("corrupt column position {position}"))
                })?,
                label: stored.label,
                value: stored.value,
                raw: stored.raw,
                reason: stored.reason,
                units: stored.units,
                units_basis: stored.units_basis,
                warnings: stored.warnings,
                source: ValueSource::Imported {
                    format: from_text(&row.try_get::<String, _>("format")?)?,
                    module_version: row.try_get("module_version")?,
                    psf_type: row.try_get("psf_type")?,
                },
                match_state: stored.match_state,
                verification: ImportVerification::Unverified,
                drift: drift(
                    asset,
                    &identities.get(&asset_id).cloned().unwrap_or_default(),
                    basis.as_ref(),
                ),
                imported_at: row.try_get::<Option<String>, _>("confirmed_at")?.ok_or_else(
                    || {
                        LibraryError::PersistenceFailure(format!(
                            "imported value of asset {asset_id} has an unconfirmed import"
                        ))
                    },
                )?,
            })
        })
        .collect()
}
