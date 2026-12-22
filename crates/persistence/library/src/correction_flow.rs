// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Corrections: request validation, application and the quality decision.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Compare observations; an expectation without a digest accepts the recorded
/// digest of otherwise identical evidence, but differing digests never match.
pub fn fingerprint_matches(
    current: &ObservationFingerprint,
    expected: &ObservationFingerprint,
) -> bool {
    if expected.content_sha256.is_none() && current.content_sha256.is_some() {
        let mut enriched = expected.clone();
        enriched.content_sha256.clone_from(&current.content_sha256);
        return current.equivalent(&enriched);
    }
    if current.content_sha256.is_none() && expected.content_sha256.is_some() {
        let mut enriched = current.clone();
        enriched.content_sha256.clone_from(&expected.content_sha256);
        return enriched.equivalent(expected);
    }
    current.equivalent(expected)
}

/// # Errors
/// `InvalidInput` naming the empty `expected` list, or the
/// `expected.<index>.assetId` listed again.
pub fn require_unique_assets(expected: &[ExpectedAsset]) -> Result<()> {
    const MESSAGE: &str = "expected assets must be unique and non-empty";
    if expected.is_empty() {
        return Err(LibraryError::invalid_field("expected", MESSAGE));
    }
    let mut seen = BTreeSet::new();
    if let Some(index) = expected.iter().position(|item| !seen.insert(item.asset_id)) {
        return Err(LibraryError::invalid_field(&format!("expected.{index}.assetId"), MESSAGE));
    }
    Ok(())
}

pub async fn check_expected_assets(
    conn: &mut SqliteConnection,
    expected: &[ExpectedAsset],
) -> Result<Vec<Asset>> {
    require_unique_assets(expected)?;
    let mut assets = Vec::with_capacity(expected.len());
    for item in expected {
        let asset = load_asset(conn, item.asset_id).await?;
        require_decidable(&asset)?;
        if asset.decision_revision != item.decision_revision
            || !fingerprint_matches(&asset.fingerprint, &item.fingerprint)
        {
            return Err(conflict(asset.id, asset.decision_revision));
        }
        assets.push(asset);
    }
    Ok(assets)
}

/// Refuse a new decision or correction on a copy of a retired location or a
/// Trashed frame (LIB-FR-18), naming the copy.
pub fn require_decidable(asset: &Asset) -> Result<()> {
    let refusal = match asset.availability {
        Availability::Retired => "is a copy of a retired location",
        Availability::Trashed => "is Trashed",
        _ => return Ok(()),
    };
    Err(scoped(
        LibraryError::InvalidInput(format!(
            "asset {} {refusal} and takes no new decision",
            asset.id
        )),
        asset.relative_path.clone(),
        Some(asset.id),
    ))
}

pub fn capture_fields() -> Result<BTreeSet<String>> {
    let value = serde_json::to_value(CaptureMetadata::default())?;
    Ok(value
        .as_object()
        .map(|object| object.keys().filter(|key| *key != "raw").cloned().collect())
        .unwrap_or_default())
}

pub fn validate_correction_request(
    expected: &[ExpectedAsset],
    corrections: &[CorrectionInput],
) -> Result<()> {
    require_unique_assets(expected)?;
    if corrections.is_empty() {
        return Err(LibraryError::invalid_field("corrections", "no corrections supplied"));
    }
    let fields = capture_fields()?;
    let ids: BTreeSet<Uuid> = expected.iter().map(|item| item.asset_id).collect();
    let mut targets = BTreeSet::new();
    for (index, correction) in corrections.iter().enumerate() {
        let refuse = |name: &str, message: String| {
            Err(LibraryError::invalid_field(&format!("corrections.{index}.{name}"), message))
        };
        if !fields.contains(&correction.field) {
            return refuse(
                "field",
                format!("{} is not a correctable capture field", correction.field),
            );
        }
        if !ids.contains(&correction.asset_id) {
            return refuse(
                "assetId",
                format!("correction for asset {} lacks an expected revision", correction.asset_id),
            );
        }
        if !targets.insert((correction.asset_id, correction.field.as_str())) {
            return refuse("field", "duplicate correction field".into());
        }
    }
    Ok(())
}

pub fn same_expectations(reviewed: &[ExpectedAsset], supplied: &[ExpectedAsset]) -> bool {
    let index = |items: &[ExpectedAsset]| -> BTreeMap<Uuid, (Revision, ObservationFingerprint)> {
        items
            .iter()
            .map(|item| (item.asset_id, (item.decision_revision, item.fingerprint.clone())))
            .collect()
    };
    let (reviewed, supplied) = (index(reviewed), index(supplied));
    reviewed.len() == supplied.len()
        && reviewed.iter().all(|(id, (revision, fingerprint))| {
            supplied.get(id).is_some_and(|(other, expected)| {
                other == revision && fingerprint_matches(fingerprint, expected)
            })
        })
}

/// `error` from applying one asset's `corrections`, each with its position
/// in the request, naming the correction whose value alone is refused as
/// `corrections.<index>.value` (063 FR-045): the one refused for the same
/// reason, else the first refused at all.
pub fn refused_value(
    error: LibraryError,
    corrections: &[(usize, &CorrectionInput)],
) -> LibraryError {
    let LibraryError::InvalidInput(message) = &error else {
        return error;
    };
    let alone = |correction: &CorrectionInput| {
        let alone = [(correction.field.clone(), correction.value.clone())];
        apply_corrections(&CaptureMetadata::default(), &alone).err()
    };
    let same = |refusal: &LibraryError| matches!(refusal, LibraryError::InvalidInput(other) if other == message);
    let refused = corrections
        .iter()
        .find(|(_, correction)| alone(correction).is_some_and(|refusal| same(&refusal)))
        .or_else(|| corrections.iter().find(|(_, correction)| alone(correction).is_some()));
    match refused {
        Some((index, _)) => error.within_field(&format!("corrections.{index}.value")),
        None => error,
    }
}

pub fn apply_corrections(
    observed: &CaptureMetadata,
    corrections: &[(String, serde_json::Value)],
) -> Result<CaptureMetadata> {
    if corrections.is_empty() {
        return Ok(observed.clone());
    }
    let mut value = serde_json::to_value(observed)?;
    let object = value.as_object_mut().ok_or_else(|| {
        LibraryError::PersistenceFailure("capture metadata is not an object".into())
    })?;
    for (field, corrected) in corrections {
        if field == "raw" || !object.contains_key(field) {
            return Err(LibraryError::InvalidInput(format!("{field} is not a correctable field")));
        }
        object.insert(field.clone(), corrected.clone());
    }
    let effective: CaptureMetadata = serde_json::from_value(value)
        .map_err(|error| LibraryError::InvalidInput(format!("correction value type: {error}")))?;
    if effective.exposure_seconds.is_some_and(|seconds| seconds < 0.0) {
        return Err(LibraryError::InvalidInput("exposure cannot be negative".into()));
    }
    Ok(effective)
}

pub async fn effective_metadata(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    observed: &CaptureMetadata,
) -> Result<CaptureMetadata> {
    let rows = sqlx::query(
        "SELECT field, value FROM corrections c WHERE c.asset_id = ?1 AND c.id = \
         (SELECT MAX(id) FROM corrections WHERE asset_id = c.asset_id AND field = c.field) \
         ORDER BY field",
    )
    .bind(asset_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let corrections = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String, _>("field")?,
                from_json(&row.try_get::<String, _>("value")?)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    apply_corrections(observed, &corrections)
}

/// A correction is the user's write: the sessions its frames are in keep
/// their decisions while an import job holds them ([`SessionWrite::User`]).
pub async fn guard_corrected_sessions(
    conn: &mut SqliteConnection,
    corrections: &[CorrectionInput],
) -> Result<()> {
    for correction in corrections {
        let session: Option<String> =
            sqlx::query_scalar("SELECT session_id FROM assets WHERE id = ?1")
                .bind(correction.asset_id.to_string())
                .fetch_optional(&mut *conn)
                .await?
                .flatten();
        if let Some(session) = session {
            import::guard_session_write(conn, parse_uuid(&session)?, SessionWrite::User).await?;
        }
    }
    Ok(())
}

pub async fn correct_in_txn<G>(
    conn: &mut SqliteConnection,
    expected: &[ExpectedAsset],
    corrections: &[CorrectionInput],
    suggested: &BTreeMap<Uuid, f64>,
    grouping: &mut G,
    correction_id: Uuid,
) -> Result<CorrectionOutcome>
where
    G: Grouping,
{
    check_expected_assets(conn, expected).await?;
    guard_corrected_sessions(conn, corrections).await?;
    let created_at = now()?;
    let mut by_asset: BTreeMap<Uuid, Vec<(usize, &CorrectionInput)>> = BTreeMap::new();
    for (index, correction) in corrections.iter().enumerate() {
        by_asset.entry(correction.asset_id).or_default().push((index, correction));
    }
    let mut changed = BTreeSet::new();
    let mut before = BTreeMap::new();
    for (asset_id, items) in &by_asset {
        let asset = load_asset(conn, *asset_id).await?;
        let decision_revision = asset.decision_revision + 1;
        for (_, item) in items {
            // `suggested` names the frames whose value is an accepted
            // suggestion, with the confidence it carried; any other
            // correction is the user's own edit.
            let confidence = suggested.get(asset_id).copied();
            sqlx::query(
                "INSERT INTO corrections (correction_id, asset_id, field, value, \
                 decision_revision, observation_basis, created_at, source, confidence) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(correction_id.to_string())
            .bind(asset_id.to_string())
            .bind(item.field.as_str())
            .bind(to_json(&item.value)?)
            .bind(db_revision(decision_revision)?)
            .bind(to_json(&asset.fingerprint)?)
            .bind(created_at.as_str())
            .bind(if confidence.is_some() { "heuristic_suggestion" } else { "manual_override" })
            .bind(confidence)
            .execute(&mut *conn)
            .await?;
        }
        let effective = effective_metadata(conn, *asset_id, &asset.observed)
            .await
            .map_err(|error| refused_value(error, items))?;
        sqlx::query("UPDATE assets SET effective = ?1, decision_revision = ?2 WHERE id = ?3")
            .bind(to_json(&effective)?)
            .bind(db_revision(decision_revision)?)
            .bind(asset_id.to_string())
            .execute(&mut *conn)
            .await?;
        if effective != asset.effective {
            changed.insert(*asset_id);
            before.insert(*asset_id, asset);
        }
    }
    let regrouped =
        regroup(conn, &changed, &before, grouping, Cause::Correction(correction_id)).await?;
    let (lineage, project_consequences) = match regrouped {
        Some(Regrouped { lineage, consequences }) => (Some(lineage), consequences),
        None => (None, Vec::new()),
    };
    invalidate_inferences(conn, &changed).await?;
    let ids: BTreeSet<Uuid> = by_asset.keys().copied().collect();
    let assets = load_assets(conn, &ids).await?;
    let current: BTreeSet<Uuid> = current_session_of(conn, &ids).await?.into_values().collect();
    let current: Vec<Uuid> = current.into_iter().collect();
    let sessions = load_sessions(conn, &current).await?;
    let predecessors = match &lineage {
        Some(lineage) => load_sessions(conn, &lineage.predecessors).await?,
        None => Vec::new(),
    };
    Ok(CorrectionOutcome {
        correction_id,
        assets,
        sessions,
        predecessors,
        lineage,
        project_consequences,
    })
}

/// The committed revision of every Project, read before a correction's carry
/// advances the ones it writes.
pub async fn project_revisions(conn: &mut SqliteConnection) -> Result<BTreeMap<Uuid, Revision>> {
    let rows = sqlx::query("SELECT id, revision FROM projects").fetch_all(&mut *conn).await?;
    rows.iter()
        .map(|row| {
            Ok((parse_uuid(&row.try_get::<String, _>("id")?)?, revision(row.try_get("revision")?)?))
        })
        .collect()
}

/// The first Project whose reviewed consequence no longer holds, if any. Rows
/// are matched by Project and replaced session, so an added or removed hold
/// names the Project that gained or lost it. Session ids are new on every run,
/// so a successor is compared by `successor_keys` (its frames and the place it
/// takes); every other field is compared as reviewed.
pub fn changed_project(
    reviewed: &[ProjectConsequence],
    current: &[ProjectConsequence],
) -> Option<Uuid> {
    let stable = |items: &[ProjectConsequence]| -> BTreeMap<(Uuid, Uuid), ProjectConsequence> {
        items
            .iter()
            .cloned()
            .map(|mut item| {
                item.successor_session_ids.clear();
                ((item.project_id, item.predecessor_session_id), item)
            })
            .collect()
    };
    let (reviewed, current) = (stable(reviewed), stable(current));
    reviewed
        .keys()
        .chain(current.keys())
        .filter(|key| reviewed.get(key) != current.get(key))
        .min()
        .map(|(project, _)| *project)
}

/// Inferred (non-Confirmed) associations of the current sessions holding changed
/// assets were assessed on other evidence; they are marked `NeedsReview` in the
/// same transaction so coverage never counts them. Their recorded basis stays
/// the historical one they were assessed against until a fresh assessment is
/// recorded. Confirmed and already invalidated associations are left untouched.
pub async fn invalidate_inferences(
    conn: &mut SqliteConnection,
    changed: &BTreeSet<Uuid>,
) -> Result<()> {
    // Every regroup ends here: hold the sessions it made visible for the
    // started imports their landed lights belong to, in its transaction.
    import::publish_holds(conn).await?;
    if changed.is_empty() {
        return Ok(());
    }
    let sessions: BTreeSet<Uuid> = current_session_of(conn, changed).await?.into_values().collect();
    let updated_at = now()?;
    for session in sessions {
        // shortcut: a session another import holds keeps its suggestions;
        // the refresh after that import settles reassesses its Target.
        if import::held_by_another(conn, session).await? {
            continue;
        }
        for mut association in load_associations(conn, session).await? {
            if matches!(
                association.state,
                AssociationState::Confirmed | AssociationState::NeedsReview
            ) {
                continue;
            }
            association.state = AssociationState::NeedsReview;
            upsert_association(conn, &association, &updated_at).await?;
        }
    }
    Ok(())
}

pub async fn load_preview(conn: &mut SqliteConnection, id: Uuid) -> Result<CorrectionPreview> {
    let row = sqlx::query("SELECT * FROM correction_previews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("correction preview {id}")))?;
    let confirmed: Option<String> = row.try_get("correction_id")?;
    Ok(CorrectionPreview {
        id,
        expected: from_json(&row.try_get::<String, _>("expected")?)?,
        corrections: from_json(&row.try_get::<String, _>("corrections")?)?,
        proposal: from_json(&row.try_get::<String, _>("proposal")?)?,
        confirmed_correction: confirmed.as_deref().map(parse_uuid).transpose()?,
        created_at: row.try_get("created_at")?,
    })
}

pub async fn decide_quality(
    conn: &mut SqliteConnection,
    asset: &Asset,
    quality: Quality,
    digest: Option<&(String, ObservationFingerprint)>,
    decided_at: &str,
) -> Result<()> {
    let decision_revision = asset.decision_revision + 1;
    let (fingerprint, basis) = if quality == Quality::Unreviewed {
        (asset.fingerprint.clone(), None)
    } else {
        let (sha256, hashed) = digest.ok_or_else(|| {
            LibraryError::NoByteProof("a reviewed decision needs a current content digest".into())
        })?;
        if !fingerprint_matches(&asset.fingerprint, hashed) {
            return Err(conflict(asset.id, asset.decision_revision));
        }
        let root = SourceRoot::new(load_location(conn, asset.location_id).await?)?;
        require_unchanged_contained(
            &root,
            &asset.relative_path.relative_path()?,
            &asset.fingerprint,
        )?;
        let mut bound = asset.fingerprint.clone();
        bound.content_sha256 = Some(sha256.clone());
        (bound.clone(), Some(bound))
    };
    let basis = basis.as_ref().map(to_json).transpose()?;
    // Review hashed the bytes: its time is their last completed verification.
    let verified_at = (quality != Quality::Unreviewed).then_some(decided_at);
    sqlx::query(
        "UPDATE assets SET fingerprint = ?1, quality = ?2, quality_basis = ?3, \
         decision_revision = ?4, verification_pending = 0, \
         last_verified_at = coalesce(?5, last_verified_at) WHERE id = ?6",
    )
    .bind(to_json(&fingerprint)?)
    .bind(to_text(&quality)?)
    .bind(basis.as_deref())
    .bind(db_revision(decision_revision)?)
    .bind(verified_at)
    .bind(asset.id.to_string())
    .execute(&mut *conn)
    .await?;
    if let Some(sha256) = fingerprint.content_sha256.as_deref().filter(|_| verified_at.is_some()) {
        // The decision hashed the bytes with no epoch: it reconciles, never binds.
        measurements::reconcile_hashed(conn, asset.id, sha256).await?;
    }
    sqlx::query(
        "INSERT INTO quality_decisions (asset_id, quality, basis, decision_revision, decided_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(asset.id.to_string())
    .bind(to_text(&quality)?)
    .bind(basis.as_deref())
    .bind(db_revision(decision_revision)?)
    .bind(decided_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
