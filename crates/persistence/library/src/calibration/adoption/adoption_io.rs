// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) fn require_open(review: &AdoptionReview, expected: Revision) -> Result<()> {
    require_revision(review.id, review.revision, expected)?;
    if review.state == ReviewState::Adopted {
        return Err(conflict(review.id, review.revision));
    }
    Ok(())
}

pub(super) fn require_running(id: Uuid, updated: u64) -> Result<()> {
    if updated == 1 {
        Ok(())
    } else {
        Err(LibraryError::PersistenceFailure(format!("adoption operation {id} is not running")))
    }
}

/// What the caller read of an offered Processing master, once: the
/// `Processing/` folder and its identity, and the file below it with the
/// fingerprint and digest of that read and the header classified from the
/// same bytes (CAL-FR-06/07).
#[derive(Clone, Debug)]
pub struct OfferRead {
    pub offer_id: Uuid,
    /// The absolute `Processing/` folder of the offer's Project.
    pub folder: PathBuf,
    pub folder_identity: FileIdentity,
    /// The offered file, below `folder`.
    pub relative_path: NativePath,
    pub fingerprint: ObservationFingerprint,
    pub sha256: String,
    pub classification: Classification,
    pub observed: CaptureMetadata,
}

/// What the caller read of a picked master file, once (CAL-FR-13): the
/// folder and its identity, and the file below it with the fingerprint and
/// digest of that read and the header classified from the same bytes.
#[derive(Clone, Debug)]
pub struct ImportRead {
    /// The absolute folder of the picked file.
    pub folder: PathBuf,
    pub folder_identity: FileIdentity,
    /// The picked file, below `folder`.
    pub relative_path: NativePath,
    pub fingerprint: ObservationFingerprint,
    pub sha256: String,
    pub classification: Classification,
    pub observed: CaptureMetadata,
}

/// A Project's `Processing/` folder as a root to read below: never a
/// registered location, only its path and the identity recorded at review.
pub(super) fn processing_location(
    folder: &Path,
    project_id: Uuid,
    identity: FileIdentity,
) -> Location {
    Location {
        id: project_id,
        name: "Processing".into(),
        path: NativePath::from_path(folder),
        // Never stored or read: a placeholder, since the folder is no registered location.
        role: LocationRole::Calibration,
        identity,
        decision_revision: 0,
        availability: Availability::Available,
        free_bytes: None,
        used_bytes: None,
        low_space: None,
        last_observed_at: None,
        lifecycle: LocationLifecycle::Active,
        volume_kind: VolumeKind::Local,
    }
}

/// The offer is still offered or hidden, with the digest the caller saw; an
/// adopted offer is never reviewed again.
pub(super) async fn require_offer_open(
    conn: &mut SqliteConnection,
    offer_id: Uuid,
    sha256: &str,
) -> Result<ProcessingMasterOffer> {
    let offer: Option<String> =
        sqlx::query_scalar("SELECT offer FROM processing_master_offers WHERE id = ?1")
            .bind(offer_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let offer: ProcessingMasterOffer = from_json(
        &offer.ok_or_else(|| LibraryError::NotFound(format!("master offer {offer_id}")))?,
    )?;
    if offer.sha256 != sha256 {
        return Err(LibraryError::InvalidInput(format!(
            "offer {offer_id} names other bytes; refresh the offer"
        )));
    }
    if offer.state == MasterOfferState::Adopted {
        return Err(LibraryError::InvalidInput(format!("offer {offer_id} was already adopted")));
    }
    Ok(offer)
}

/// A source adopted once is a retained generated source, never a new candidate.
pub(super) async fn require_unadopted(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    path: &NativePath,
) -> Result<()> {
    let adopted: Option<String> =
        sqlx::query_scalar("SELECT id FROM adopted_masters WHERE source_asset_id = ?1")
            .bind(asset_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    match adopted {
        None => Ok(()),
        Some(master) => Err(scoped(
            LibraryError::InvalidInput(format!(
                "asset {asset_id} was already adopted as master {master}"
            )),
            path.clone(),
            Some(asset_id),
        )),
    }
}

/// A registered master already owns this destination path.
pub(super) async fn require_unregistered(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<()> {
    let master: Option<String> = sqlx::query_scalar(
        "SELECT id FROM adopted_masters WHERE location_id = ?1 AND path_key = ?2",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_optional(&mut *conn)
    .await?;
    match master {
        None => Ok(()),
        Some(master) => Err(scoped(
            LibraryError::IdentityConflict(format!(
                "master {master} is registered at the destination; nothing is replaced"
            )),
            destination.relative_path.clone(),
            Some(destination.location_id),
        )),
    }
}

pub(super) async fn insert_review(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO adoption_reviews (id, revision, state, source_asset_id, source, \
         classification, observed, origin, destination_location_id, destination_path_key, \
         created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .bind(review.id.to_string())
    .bind(db_revision(review.revision)?)
    .bind(to_text(&review.state)?)
    .bind(review.source.asset_id.map(|id| id.to_string()))
    .bind(to_json(&review.source)?)
    .bind(to_json(&review.classification)?)
    .bind(to_json(&review.observed)?)
    .bind(to_json(&review.origin)?)
    .bind(review.destination.location_id.to_string())
    .bind(path_key(&review.destination.relative_path))
    .bind(&review.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Start the operation in the writer: the review is still open at
/// `expected`, not spent, has no operation running and no Move to Trash is
/// moving a copy at its destination. Each is decided here, so a confirmation
/// admitted on an earlier read cannot start after another one spent the
/// review, or while its destination's copy is being trashed.
pub(super) async fn start_operation(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    expected: Revision,
    id: Uuid,
    start: &Start,
    scope: &NativePath,
) -> Result<()> {
    let current = load_review(conn, review.id).await?;
    require_open(&current, expected)?;
    camera::prove(conn, &review.source).await?;
    if review_spent(conn, review.id).await? {
        return Err(spent_refusal(&current, scope));
    }
    if trash_moving(conn, &review.destination).await? {
        return Err(LibraryError::Context {
            error: Box::new(conflict(review.id, current.revision)),
            scope: Some(scope.clone()),
            identity: None,
        });
    }
    let running: Option<String> = sqlx::query_scalar(
        "SELECT id FROM adoption_operations WHERE review_id = ?1 AND state = 'running'",
    )
    .bind(review.id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    if running.is_some() {
        return Err(conflict(review.id, review.revision));
    }
    let (phase, installed) = match start {
        Start::Fresh { .. } => (AdoptionPhase::Intent, None),
        Start::Resume { installed, .. } => (AdoptionPhase::Installed, Some(installed)),
    };
    sqlx::query(
        "INSERT INTO adoption_operations (id, review_id, state, phase, installed, started_at) \
         VALUES (?1, ?2, 'running', ?3, ?4, ?5)",
    )
    .bind(id.to_string())
    .bind(review.id.to_string())
    .bind(to_text(&phase)?)
    .bind(installed.map(to_json).transpose()?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Register the master, mark the review adopted and complete the operation in
/// one transaction.
pub(super) async fn register(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    expected: Revision,
    id: Uuid,
    master: &AdoptedMaster,
) -> Result<AdoptionOperation> {
    require_open(&load_review(conn, review.id).await?, expected)?;
    // Another review of the same offer may have registered since this one was
    // confirmed: the offer is rechecked inside the writer, before the insert.
    if let Some(offered) = &review.source.offer {
        require_offer_open(conn, offered.offer_id, &review.source.sha256).await?;
    }
    // The camera is proven in this writer, so no operation can start
    // relocating the file between the proof and the write (astro_plan-00yon).
    let camera = camera::prove(conn, &review.source).await?;
    insert_master(conn, review, master, review.source.asset_id, camera).await?;
    sqlx::query(
        "UPDATE adoption_reviews SET state = 'adopted', revision = revision + 1 \
         WHERE id = ?1 AND state = 'open'",
    )
    .bind(review.id.to_string())
    .execute(&mut *conn)
    .await?;
    // Processing offers of these bytes read adopted, and sessions still
    // waiting are matched again (CAL-FR-06, LIB-FR-25).
    super::super::master_adopted(conn, &review.source.sha256).await?;
    let updated = sqlx::query(
        "UPDATE adoption_operations SET state = 'completed', phase = 'registered', \
         finished_at = ?1, master_id = ?2 WHERE id = ?3 AND state = 'running'",
    )
    .bind(&master.provenance.adopted_at)
    .bind(master.id.to_string())
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    require_running(id, updated)?;
    load_operation(conn, id).await
}

/// Register the master a calibration process stored (J36 Register; D-W93):
/// one adopted review and one adopted master in one transaction, its
/// provenance naming the stored file and no raw inputs. Processing offers of
/// these bytes read adopted and sessions still waiting match again.
///
/// # Errors
/// `InvalidInput` for a destination that is not a Calibration location or
/// already holds a registered master; a persistence failure.
pub async fn register_stored(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    master: &AdoptedMaster,
) -> Result<()> {
    require_destination(&load_location(conn, review.destination.location_id).await?)?;
    require_unregistered(conn, &review.destination).await?;
    insert_review(conn, review).await?;
    let camera = camera::prove(conn, &review.source).await?;
    insert_master(conn, review, master, None, camera).await?;
    super::super::master_adopted(conn, &review.source.sha256).await?;
    Ok(())
}

/// The one store write of an adopted master. Its camera is a
/// [`camera::MasterCamera`], never an optional camera: a master without a
/// camera needs the proof only [`camera::prove`] builds. The stored camera is
/// re-read in the same writer, so a write that stored another one (a trigger,
/// a defect) fails and rolls back.
pub(super) async fn insert_master(
    conn: &mut SqliteConnection,
    review: &AdoptionReview,
    master: &AdoptedMaster,
    source_asset_id: Option<Uuid>,
    camera: camera::MasterCamera,
) -> Result<()> {
    let (camera_id, basis) = camera.columns(&review.source)?;
    sqlx::query(
        "INSERT INTO adopted_masters (id, revision, kind, location_id, path_key, fingerprint, \
         content_sha256, classification, observed, review_id, source_asset_id, provenance, \
         adopted_at, camera_id, camera_basis) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )
    .bind(master.id.to_string())
    .bind(db_revision(master.revision)?)
    .bind(master.kind.as_str())
    .bind(master.location_id.to_string())
    .bind(path_key(&master.relative_path))
    .bind(to_json(&master.fingerprint)?)
    .bind(&review.source.sha256)
    .bind(to_json(&master.classification)?)
    .bind(to_json(&master.observed)?)
    .bind(review.id.to_string())
    .bind(source_asset_id.map(|id| id.to_string()))
    .bind(to_json(&master.provenance)?)
    .bind(&master.provenance.adopted_at)
    .bind(&camera_id)
    .bind(basis)
    .execute(&mut *conn)
    .await?;
    let stored: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT camera_id, camera_basis FROM adopted_masters WHERE id = ?1")
            .bind(master.id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    if stored != (camera_id.clone(), basis.map(str::to_owned)) {
        return Err(LibraryError::PersistenceFailure(format!(
            "adoption stored camera {stored:?} where it proved {camera_id:?}"
        )));
    }
    Ok(())
}

/// Opening the catalog turns every Running adoption Interrupted, and settles
/// every Move to Trash still moving failed: the process ended between asking
/// the OS Trash and recording what it did, so where the copy is is unproven.
pub async fn recover_adoptions(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query(
        "UPDATE adoption_operations SET state = 'interrupted', finished_at = ?1 \
         WHERE state = 'running'",
    )
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    let interrupted = OwnCopyTrashOutcome::Failed {
        reason: ItemReason::new(
            ReasonCode::Interrupted,
            "the library closed while the copy was being moved to the Trash; review it again",
        ),
    };
    sqlx::query(
        "UPDATE own_copy_trash_attempts SET state = 'failed', outcome = ?1, finished_at = ?2 \
         WHERE state = 'moving'",
    )
    .bind(to_json(&interrupted)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Whether the review is spent (CAL-AC-09).
pub(super) async fn review_spent(conn: &mut SqliteConnection, id: Uuid) -> Result<bool> {
    let spent: Option<Option<String>> =
        sqlx::query_scalar("SELECT spent_at FROM adoption_reviews WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(spent.flatten().is_some())
}

/// A spent review's refusal: `conflict`, scoped to the destination entry.
pub(super) fn spent_refusal(review: &AdoptionReview, scope: &NativePath) -> LibraryError {
    LibraryError::Context {
        error: Box::new(conflict(review.id, review.revision)),
        scope: Some(scope.clone()),
        identity: Some(review.id),
    }
}

/// Whether a Move to Trash is moving a copy at `destination` right now.
pub(super) async fn trash_moving(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<bool> {
    let moving: Option<String> = sqlx::query_scalar(
        "SELECT id FROM own_copy_trash_attempts \
         WHERE location_id = ?1 AND path_key = ?2 AND state = 'moving'",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(moving.is_some())
}

/// Whether any adoption is running into `destination` right now.
pub(super) async fn adoption_running(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<bool> {
    let running: Option<String> = sqlx::query_scalar(
        "SELECT o.id FROM adoption_operations o \
         JOIN adoption_reviews r ON r.id = o.review_id \
         WHERE r.destination_location_id = ?1 AND r.destination_path_key = ?2 \
         AND o.state = 'running'",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(running.is_some())
}

pub(super) async fn load_review(conn: &mut SqliteConnection, id: Uuid) -> Result<AdoptionReview> {
    let row = sqlx::query("SELECT * FROM adoption_reviews WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("adoption review {id}")))?;
    Ok(AdoptionReview {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        revision: revision(row.try_get("revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        source: from_json(&row.try_get::<String, _>("source")?)?,
        classification: from_json(&row.try_get::<String, _>("classification")?)?,
        observed: from_json(&row.try_get::<String, _>("observed")?)?,
        origin: from_json(&row.try_get::<String, _>("origin")?)?,
        destination: AdoptionDestination {
            location_id: parse_uuid(&row.try_get::<String, _>("destination_location_id")?)?,
            relative_path: path_from_key(&row.try_get::<Vec<u8>, _>("destination_path_key")?)?,
        },
        created_at: row.try_get("created_at")?,
    })
}

pub(super) async fn review_operations(
    conn: &mut SqliteConnection,
    review_id: Uuid,
) -> Result<Vec<AdoptionOperation>> {
    let rows = sqlx::query("SELECT * FROM adoption_operations WHERE review_id = ?1 ORDER BY rowid")
        .bind(review_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(operation_from_row).collect()
}

pub(super) async fn load_operation(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<AdoptionOperation> {
    let row = sqlx::query("SELECT * FROM adoption_operations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("adoption operation {id}")))?;
    with_master(conn, operation_from_row(&row)?).await
}

pub(super) async fn with_master(
    conn: &mut SqliteConnection,
    mut operation: AdoptionOperation,
) -> Result<AdoptionOperation> {
    if let Some(master) = operation.master_id {
        operation.master = Some(load_master(conn, master).await?);
    }
    Ok(operation)
}

pub(super) fn operation_from_row(row: &SqliteRow) -> Result<AdoptionOperation> {
    fn json<T: serde::de::DeserializeOwned>(row: &SqliteRow, column: &str) -> Result<Option<T>> {
        row.try_get::<Option<String>, _>(column)?.as_deref().map(from_json).transpose()
    }
    Ok(AdoptionOperation {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        review_id: parse_uuid(&row.try_get::<String, _>("review_id")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        phase: from_text(&row.try_get::<String, _>("phase")?)?,
        temporary: json(row, "temporary")?,
        installed: json(row, "installed")?,
        error: json(row, "error")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
        master_id: row
            .try_get::<Option<String>, _>("master_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        master: None,
    })
}

// ---------------------------------------------------------------------------
// Test hooks
// ---------------------------------------------------------------------------
