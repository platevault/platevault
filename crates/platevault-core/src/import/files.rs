// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    fs_pathsafe::is_link_or_junction_metadata(metadata)
}

/// Whether a source or location folder is mounted and readable.
pub(super) fn folder_availability(root: &Path) -> Availability {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => Availability::Available,
        Ok(_) => Availability::Unreadable,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Availability::Unreadable
        }
        Err(_) => Availability::Offline,
    }
}

/// A location's folder, only while it is the registered volume and folder
/// (LIB-FR-19): the mount point an unmounted share leaves, or another folder
/// at the path, is refused.
pub fn mounted_root(location: &Location) -> Result<PathBuf, LibraryError> {
    inventory::validate_location_root(location)?;
    location.path.to_path_buf()
}

/// The mounted source folder of a preview, with the identity every later
/// check holds it to.
pub(super) async fn observe_source(
    path: &NativePath,
) -> Result<(PathBuf, FileIdentity), LibraryError> {
    let root = path.to_path_buf()?;
    if !root.is_absolute() {
        return Err(LibraryError::InvalidInput("an import source path is absolute".into()));
    }
    let probe = root.clone();
    let observed = blocking(move || match folder_availability(&probe) {
        Availability::Available => inventory::observe_folder_identity(&probe).map(Ok),
        availability => Ok(Err(availability)),
    })
    .await?;
    match observed {
        Ok(identity) => Ok((root, identity)),
        Err(availability) => Err(LibraryError::Context {
            error: Box::new(LibraryError::SourceUnavailable(format!(
                "the import source is {availability:?}; PlateVault mounts nothing"
            ))),
            scope: Some(path.clone()),
            identity: None,
        }),
    }
}

/// Whether a folder can take new files, checked without writing anything.
pub fn writability(root: &Path) -> Writability {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => platform_writability(root),
        Ok(_) => {
            Writability::NotWritable { detail: format!("{} is not a real folder", root.display()) }
        }
        Err(error) => Writability::NotWritable { detail: format!("{}: {error}", root.display()) },
    }
}

#[cfg(unix)]
pub(super) fn platform_writability(root: &Path) -> Writability {
    match rustix::fs::access(root, rustix::fs::Access::WRITE_OK) {
        Ok(()) => Writability::Writable,
        Err(error) => Writability::NotWritable { detail: format!("{}: {error}", root.display()) },
    }
}

/// Open the folder itself for the rights the import uses below it (new files
/// and new template folders). The open runs the folder's access check, and a
/// write-protected volume refuses it, without writing anything. `PlateVault`
/// enables no backup privilege, so the backup-semantics flag that lets a
/// folder be opened bypasses no check.
#[cfg(windows)]
pub(super) fn platform_writability(root: &Path) -> Writability {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_ADD_FILE: u32 = 0x0002;
    const FILE_ADD_SUBDIRECTORY: u32 = 0x0004;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let opened = fs::OpenOptions::new()
        .access_mode(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root)
        .map(drop);
    opened_writability(root, opened)
}

/// What opening a folder for new entries says about its writability: a
/// refused access check, a write-protected volume or a folder gone since it
/// was inspected is not writable; any other failure leaves it unknown.
#[cfg(any(windows, test))]
pub(super) fn opened_writability(root: &Path, opened: std::io::Result<()>) -> Writability {
    use std::io::ErrorKind;
    match opened {
        Ok(()) => Writability::Writable,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::NotFound
            ) =>
        {
            Writability::NotWritable { detail: format!("{}: {error}", root.display()) }
        }
        Err(error) => Writability::Unknown {
            detail: format!("{} could not be checked for writing: {error}", root.display()),
        },
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn platform_writability(root: &Path) -> Writability {
    Writability::Unknown {
        detail: format!(
            "{} cannot be proven writable without writing to it on this platform",
            root.display()
        ),
    }
}

/// Every FITS/XISF frame below `root`, relative and sorted. Links are not
/// followed and dot-files (such as macOS `._` companion files) are skipped.
/// A failure to list `root` itself is the source going away
/// (`SourceUnavailable`, STO-IMP-FR-06); one below it is that folder's own.
pub(super) fn list_frames(root: &Path) -> Result<Vec<(PathBuf, u64)>, LibraryError> {
    let failure = |folder: &Path, error: &std::io::Error| {
        if folder == root {
            LibraryError::Context {
                error: Box::new(LibraryError::SourceUnavailable(format!(
                    "the import source could not be listed: {error}"
                ))),
                scope: Some(NativePath::from_path(root)),
                identity: None,
            }
        } else {
            LibraryError::from_io(folder, error)
        }
    };
    let mut frames = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(relative) = folders.pop() {
        let folder = root.join(&relative);
        let entries = fs::read_dir(&folder).map_err(|error| failure(&folder, &error))?;
        for entry in entries {
            let entry = entry.map_err(|error| failure(&folder, &error))?;
            let name = entry.file_name();
            if name.as_encoded_bytes().first() == Some(&b'.') {
                continue;
            }
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| LibraryError::from_io(&path, &error))?;
            if is_link(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                folders.push(relative.join(&name));
            } else if metadata.is_file() && extractor_for(&path).is_some() {
                frames.push((relative.join(&name), metadata.len()));
            }
        }
    }
    frames.sort();
    Ok(frames)
}

pub(super) fn extractor_for(path: &Path) -> Option<&'static dyn MetadataExtractor> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if FitsExtractor.supports_extension(&extension) {
        Some(&FitsExtractor)
    } else if XisfExtractor.supports_extension(&extension) {
        Some(&XisfExtractor)
    } else {
        None
    }
}

pub fn read_header(path: &Path) -> Result<CaptureMetadata, String> {
    let extractor = extractor_for(path).ok_or_else(|| "not a FITS or XISF frame".to_owned())?;
    match extractor.extract(path) {
        Ok(Some(raw)) => Ok(CaptureMetadata::from(&raw)),
        Ok(None) => Err("metadata unreadable: the adapter declined the file".into()),
        Err(error) => Err(format!("header unreadable: {error}")),
    }
}

/// What a templated destination already holds, compared without following a
/// link: these exact bytes, different ones, or nothing.
pub(super) fn occupant(path: &Path, size_bytes: u64, sha256: &str) -> Occupant {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Occupant::Vacant,
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {
            if metadata.len() == size_bytes
                && sha256_of(path).is_some_and(|digest| digest == sha256)
            {
                Occupant::Same
            } else {
                Occupant::Different
            }
        }
        _ => Occupant::Different,
    }
}

pub fn sha256_of(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; HASH_BUFFER];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(hex::encode(hasher.finalize()))
}
