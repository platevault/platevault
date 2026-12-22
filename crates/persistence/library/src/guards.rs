// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Input guards and error scoping shared by catalog writers.

#[allow(clippy::wildcard_imports)]
use super::*;

pub fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LibraryError::invalid_field("displayName", "display name is empty"));
    }
    Ok(name)
}

pub fn valid_reason(reason: &str) -> Result<&str> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(LibraryError::InvalidInput("failure reason is empty".into()));
    }
    Ok(reason)
}

/// An absolute folder path of a mounted volume. `PlateVault` mounts no share, so an
/// SMB, NFS or URL address is refused (LIB-FR-19).
pub fn require_absolute(path: &NativePath) -> Result<PathBuf> {
    if path.is_network_address() {
        return Err(scoped(
            LibraryError::InvalidInput(NETWORK_ADDRESS_REFUSED.into()),
            path.clone(),
            None,
        ));
    }
    let native = path.to_path_buf().map_err(|error| scoped(error, path.clone(), None))?;
    if !native.is_absolute() {
        return Err(scoped(
            LibraryError::InvalidInput("location root must be absolute".into()),
            path.clone(),
            None,
        ));
    }
    Ok(native)
}

pub fn require_root_identity(identity: &FileIdentity) -> Result<()> {
    identity.volume.validate()?;
    if identity.volume.file_ids_stable && identity.file_id.as_deref().is_none_or(str::is_empty) {
        return Err(LibraryError::IdentityConflict(
            "root folder identity is missing on a volume with stable file ids".into(),
        ));
    }
    Ok(())
}

pub fn same_volume(left: &VolumeIdentity, right: &VolumeIdentity) -> bool {
    left.filesystem == right.filesystem
        && left.stable_id.is_some()
        && left.stable_id == right.stable_id
}

/// Remount-stable identity of the same root folder.
pub fn same_root(registered: &FileIdentity, observed: &FileIdentity) -> bool {
    same_volume(&registered.volume, &observed.volume)
        && match (&registered.file_id, &observed.file_id) {
            (Some(registered), Some(observed)) => file_ids_match(Some(registered), Some(observed)),
            (Some(_), None) => false,
            (None, _) => !registered.volume.file_ids_stable,
        }
}

/// Byte-free folder proof needed before absence: a remount-stable root file id.
pub fn root_proven(registered: &FileIdentity, observed: &FileIdentity) -> bool {
    same_volume(&registered.volume, &observed.volume)
        && registered.volume.file_ids_stable
        && registered.file_id.is_some()
        && file_ids_match(registered.file_id.as_deref(), observed.file_id.as_deref())
}

pub fn require_revision(id: Uuid, current: Revision, expected: Revision) -> Result<()> {
    if current == expected {
        Ok(())
    } else {
        Err(conflict(id, current))
    }
}

pub const fn conflict(id: Uuid, current: Revision) -> LibraryError {
    LibraryError::Conflict { id, current, successors: Vec::new() }
}

pub fn scoped(
    error: LibraryError,
    scope: NativePath,
    identity: Option<Uuid>,
) -> LibraryError {
    if matches!(error, LibraryError::Context { .. } | LibraryError::Conflict { .. }) {
        return error;
    }
    LibraryError::Context { error: Box::new(error), scope: Some(scope), identity }
}

/// Refuse what a retired location never takes again, naming the location.
pub fn require_active(location: &Location, refused: &str) -> Result<()> {
    if location.lifecycle == LocationLifecycle::Active {
        return Ok(());
    }
    Err(scoped(
        LibraryError::InvalidInput(format!(
            "location {name:?} is retired and cannot be {refused}; register its folder again \
             as a new location",
            name = location.name
        )),
        location.path.clone(),
        Some(location.id),
    ))
}
