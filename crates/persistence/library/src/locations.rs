// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Location registration, renaming, reselection, availability and listing.

use platevault_model::{
    Availability, FileIdentity, Location, NativePath, Revision, ScanIssueKind, VolumeIdentity,
};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{
    add_issue, insert_location, issues, load_location, load_operation_row,
    location_failure_from_row, location_from_row, mark_scope_incomplete, path_key, plan_overlap,
    recheck_overlap, require_absolute, require_active, require_revision, require_root_identity,
    root_scope, roots_overlap, running_operation, same_root, scoped, search_again,
    set_location_unavailable, settings_audit, valid_name, valid_reason, Catalog, LibraryError,
    LocationFailure, LocationRegistration, Result, StaleRoots,
};

impl Catalog {
    /// Register a root for read-only indexing; nothing is scanned or modified.
    ///
    /// A registered root on the volume that no longer resolves is searched for in
    /// the folder before the writer lock is taken, so the search delays no write.
    ///
    /// # Errors
    /// `InvalidInput` for an empty name or relative path; `IdentityConflict` for an
    /// unqualified volume/root identity, a same/ancestor/descendant root already
    /// registered on the same volume, or a registered root there that no longer
    /// resolves and is not proven absent from the folder; `Conflict` on such a root
    /// when roots kept changing while the folder was searched.
    pub async fn register_location(&self, input: &LocationRegistration) -> Result<Location> {
        let name = valid_name(&input.name)?;
        require_absolute(&input.path)?;
        require_root_identity(&input.identity)?;
        let id = Uuid::new_v4();
        let mut attempt = 1;
        loop {
            let searched = self.search_stale_roots(None, &input.path, &input.identity).await?;
            let registered = audited_write!(
                self,
                &settings_audit::LOCATIONS,
                settings_audit::locations_snapshot,
                |conn| {
                    if let Some(stale) =
                        recheck_overlap(conn, None, &input.path, &input.identity, &searched).await?
                    {
                        Err(stale)
                    } else {
                        insert_location(conn, id, name, input).await?;
                        Ok(load_location(conn, id).await?)
                    }
                }
            );
            match registered {
                Ok(location) => return Ok(location),
                Err(stale) => search_again(&mut attempt, &stale)?,
            }
        }
    }

    /// Rename a location with a decision-revision check.
    ///
    /// # Errors
    /// `Conflict` with the current revision when `expected_revision` is stale.
    pub async fn update_location(
        &self,
        id: Uuid,
        expected_revision: Revision,
        name: &str,
    ) -> Result<Location> {
        let name = valid_name(name)?;
        let location = audited_write!(
            self,
            &settings_audit::LOCATIONS,
            settings_audit::locations_snapshot,
            |conn| {
                let current = load_location(conn, id).await?;
                require_revision(id, current.decision_revision, expected_revision)?;
                sqlx::query(
                    "UPDATE locations SET name = ?1, decision_revision = decision_revision + 1 \
                 WHERE id = ?2",
                )
                .bind(name)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
                load_location(conn, id).await?
            }
        );
        Ok(location)
    }

    /// Restore access through a re-chosen path that proves the same volume and root.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `IdentityConflict` when the folder is not the
    /// registered root (a remap review is required) or overlaps another location;
    /// `InvalidInput` for a retired location.
    pub async fn reselect_location(
        &self,
        id: Uuid,
        expected_revision: Revision,
        path: &NativePath,
        identity: &FileIdentity,
    ) -> Result<Location> {
        require_absolute(path)?;
        require_root_identity(identity)?;
        let location = audited_write!(
            self,
            &settings_audit::LOCATIONS,
            settings_audit::locations_snapshot,
            |conn| {
                let current = load_location(conn, id).await?;
                require_active(&current, "reselected")?;
                require_revision(id, current.decision_revision, expected_revision)?;
                if !same_root(&current.identity, identity) {
                    return Err(scoped(
                        LibraryError::IdentityConflict(
                            "chosen folder is not the registered volume and root; review a remap"
                                .into(),
                        ),
                        path.clone(),
                        Some(id),
                    ));
                }
                plan_overlap(conn, Some(id), path, identity, StaleRoots::Compare).await?;
                issues::end_availability_issue(conn, id, Availability::Available).await?;
                sqlx::query(
                    "UPDATE locations SET path_key = ?1, availability = 'available', \
                 unavailable_reason = NULL, unavailable_at = NULL, \
                 decision_revision = decision_revision + 1 WHERE id = ?2",
                )
                .bind(path_key(path))
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
                load_location(conn, id).await?
            }
        );
        Ok(location)
    }

    /// Record that a location is offline, unreadable or a different identity.
    ///
    /// Assets keep last-observed metadata and decisions. A Running scan of the
    /// location records the same reason as an issue at its root scope.
    ///
    /// # Errors
    /// `InvalidInput` for an Available/Missing state, an empty reason or a retired
    /// location, which keeps the last-observed state it was retired with.
    pub async fn mark_location_unavailable(
        &self,
        id: Uuid,
        availability: Availability,
        reason: &str,
    ) -> Result<Location> {
        if !matches!(
            availability,
            Availability::Offline | Availability::Unreadable | Availability::IdentityConflict
        ) {
            return Err(LibraryError::InvalidInput(
                "location unavailability must be Offline, Unreadable or IdentityConflict".into(),
            ));
        }
        let reason = valid_reason(reason)?;
        let location = write_txn!(self, |conn| {
            let current = load_location(conn, id).await?;
            require_active(&current, "marked unavailable")?;
            set_location_unavailable(conn, id, availability, reason).await?;
            if let Some(operation) = running_operation(conn, id).await? {
                let op = load_operation_row(conn, operation).await?;
                let root = root_scope(&current.path);
                add_issue(conn, op.id, &root, reason, availability, ScanIssueKind::Note).await?;
                mark_scope_incomplete(conn, op.id, &root).await?;
            }
            load_location(conn, id).await?
        });
        Ok(location)
    }

    /// Last recorded access failure, or `None` while the location is available.
    ///
    /// # Errors
    /// `NotFound` for an unknown location.
    pub async fn location_failure(&self, id: Uuid) -> Result<Option<LocationFailure>> {
        let mut conn = self.reader().await?;
        read_location_failure(&mut conn, id).await
    }

    /// # Errors
    /// `NotFound` for an unknown location.
    pub async fn location(&self, id: Uuid) -> Result<Location> {
        let mut conn = self.reader().await?;
        load_location(&mut conn, id).await
    }

    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_locations(&self) -> Result<Vec<Location>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query("SELECT * FROM locations ORDER BY created_at, id")
            .fetch_all(&mut *conn)
            .await?;
        rows.iter().map(location_from_row).collect()
    }

    /// The registered location `parent` is inside, is, or contains, whatever
    /// its role, or `None` (PREP-FR-22; the overlap rule of LIB-FR-01). A
    /// Retired location's root is free (LIB-FR-15).
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn overlapping_location(&self, parent: &NativePath) -> Result<Option<Location>> {
        let mut conn = self.reader().await?;
        overlapping_location_in(&mut conn, parent).await
    }

    /// Every location with its last access failure, each pair read from one
    /// location row, so availability and reason never come from different states.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_locations_with_failures(
        &self,
    ) -> Result<Vec<(Location, Option<LocationFailure>)>> {
        let mut conn = self.reader().await?;
        read_locations_with_failures(&mut conn, || async {}).await
    }
}

/// The active location `parent` overlaps, compared by that location's own
/// case and normalization rules.
pub async fn overlapping_location_in(
    conn: &mut SqliteConnection,
    parent: &NativePath,
) -> Result<Option<Location>> {
    // `..` and the Windows prefixes would hide an overlap from the component
    // compare; a path that cannot be normalised is compared as given.
    let parent = &platevault_model::normalise_parent(parent).unwrap_or_else(|_| parent.clone());
    let rows =
        sqlx::query("SELECT * FROM locations WHERE lifecycle = 'active' ORDER BY created_at, id")
            .fetch_all(&mut *conn)
            .await?;
    for row in &rows {
        let location = location_from_row(row)?;
        if parent_overlaps(&location.path, parent, &location.identity.volume) {
            return Ok(Some(location));
        }
    }
    Ok(None)
}

/// Whether the normalised `parent` overlaps the registered `location_path`.
/// A location is stored as the user gave it, so a `\\?\C:\..` root is
/// normalised the way the parent is; otherwise the two spellings of one
/// folder share no first component and the overlap is missed.
fn parent_overlaps(
    location_path: &NativePath,
    parent: &NativePath,
    volume: &VolumeIdentity,
) -> bool {
    let root =
        platevault_model::normalise_parent(location_path).unwrap_or_else(|_| location_path.clone());
    roots_overlap(&root, parent, volume)
}

// Locations with their failures, both read from the same row. `between` runs after
// the rows are read; production passes a no-op.
pub async fn read_locations_with_failures<F, Fut>(
    conn: &mut SqliteConnection,
    mut between: F,
) -> Result<Vec<(Location, Option<LocationFailure>)>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rows = sqlx::query("SELECT * FROM locations ORDER BY created_at, id")
        .fetch_all(&mut *conn)
        .await?;
    let mut states = Vec::with_capacity(rows.len());
    for row in &rows {
        between().await;
        states.push((location_from_row(row)?, location_failure_from_row(row)?));
    }
    Ok(states)
}

async fn read_location_failure(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Option<LocationFailure>> {
    let row = sqlx::query("SELECT * FROM locations WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("location {id}")))?;
    location_failure_from_row(&row)
}

#[cfg(test)]
mod parent_overlap_tests {
    use platevault_model::{NativePath, PathSensitivity, VolumeIdentity};

    use super::parent_overlaps;

    fn windows(text: &str) -> NativePath {
        NativePath::WindowsUtf16(text.encode_utf16().collect())
    }

    fn ntfs() -> VolumeIdentity {
        VolumeIdentity {
            filesystem: "NTFS".into(),
            stable_id: Some("vol".into()),
            file_ids_stable: true,
            case: PathSensitivity::Insensitive,
            normalization: PathSensitivity::Insensitive,
        }
    }

    /// A location registered as `\\?\C:\..` still refuses a parent spelled
    /// `C:\..`, and the reverse, inside, equal or above it; a sibling is free.
    #[test]
    fn a_verbatim_location_overlaps_a_plain_parent() {
        let verbatim = windows(r"\\?\C:\Astro\Captures");
        for parent in [r"C:\Astro\Captures\Deeper", r"C:\Astro\Captures", r"C:\Astro"] {
            let parent = platevault_model::normalise_parent(&windows(parent)).unwrap();
            assert!(parent_overlaps(&verbatim, &parent, &ntfs()), "{parent:?}");
        }
        let plain = windows(r"C:\Astro\Captures");
        let parent =
            platevault_model::normalise_parent(&windows(r"\\?\C:\Astro\Captures\x")).unwrap();
        assert!(parent_overlaps(&plain, &parent, &ntfs()));
        let sibling = platevault_model::normalise_parent(&windows(r"C:\Astro\Other")).unwrap();
        assert!(!parent_overlaps(&verbatim, &sibling, &ntfs()));
    }
}
