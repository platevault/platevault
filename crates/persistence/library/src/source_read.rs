// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Source hashing (read-only): the root revalidated around every source read,
//! the contained, no-follow open, and the digests taken from it.

#[cfg(unix)]
use super::file_ids_match;
use super::{
    fingerprint_matches, load_asset, load_location, measurements, same_root, same_volume, scoped,
    Asset, Availability, BTreeSet, Catalog, Component, Digest, FileIdentity, LibraryError,
    LibraryErrorCode, Location, NativePath, ObservationFingerprint, Path, PathBuf, Read, Result,
    Sha256, SourceProbe, Uuid, HASH_BUFFER, UNIX_EPOCH,
};

pub async fn blocking<T, F>(work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| LibraryError::SourceUnavailable(format!("hashing task failed: {error}")))?
}

/// A location root revalidated around every source read.
#[derive(Clone)]
pub struct SourceRoot {
    pub location: Location,
    pub path: PathBuf,
}

impl SourceRoot {
    pub fn new(location: Location) -> Result<Self> {
        let path = location.path.to_path_buf()?;
        Ok(Self { location, path })
    }

    pub fn verify<P: SourceProbe>(&self, probe: &P) -> Result<()> {
        let observed = probe.root_identity(&self.location)?;
        if same_root(&self.location.identity, &observed) {
            Ok(())
        } else {
            Err(scoped(
                LibraryError::IdentityConflict(
                    "root volume or folder identity differs from the registered location".into(),
                ),
                self.location.path.clone(),
                Some(self.location.id),
            ))
        }
    }

    pub fn source(&self, relative: &Path) -> NativePath {
        NativePath::from_path(&self.path.join(relative))
    }
}

/// Revalidate each distinct location root once.
pub fn verify_roots<'a, P: SourceProbe>(
    roots: impl Iterator<Item = &'a SourceRoot>,
    probe: &P,
) -> Result<()> {
    let mut verified = BTreeSet::new();
    for root in roots {
        if verified.insert(root.location.id) {
            root.verify(probe)?;
        }
    }
    Ok(())
}

/// Probe, hash and re-probe a source that must still match its recorded observation.
pub fn current_digest<P: SourceProbe>(
    root: &SourceRoot,
    relative: &Path,
    recorded: &ObservationFingerprint,
    probe: &P,
) -> Result<String> {
    let path = root.path.join(relative);
    let changed = || {
        scoped(
            LibraryError::IdentityConflict("source differs from its recorded observation".into()),
            root.source(relative),
            None,
        )
    };
    if !fingerprint_matches(recorded, &probe.fingerprint(&path)?) {
        return Err(changed());
    }
    let sha256 = hash_contained(root, relative, recorded.size_bytes, recorded.modified_ns)?;
    if !fingerprint_matches(recorded, &probe.fingerprint(&path)?) {
        return Err(changed());
    }
    if recorded.content_sha256.as_ref().is_some_and(|prior| *prior != sha256) {
        return Err(changed());
    }
    Ok(sha256)
}

/// SHA-256 of a regular file below `root`, opened without following links at any
/// level, whose size and nanosecond mtime equal the observation before and after
/// reading. The file is opened read-only and never modified.
pub fn hash_contained(
    root: &SourceRoot,
    relative: &Path,
    size_bytes: u64,
    modified_ns: i128,
) -> Result<String> {
    let (mut file, chain) = open_contained(root, relative)?;
    let path = root.path.join(relative);
    let io = |error: std::io::Error| LibraryError::from_io(&path, &error);
    if !stat_matches(&file.metadata().map_err(io)?, size_bytes, modified_ns) {
        return Err(changed_source(root, relative));
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER];
    loop {
        let read = file.read(&mut buffer).map_err(io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    if !stat_matches(&file.metadata().map_err(io)?, size_bytes, modified_ns) {
        return Err(changed_source(root, relative));
    }
    chain.verify_unchanged()?;
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 of the file a scan observed, read from one handle opened without
/// following links: the handle must carry the observed volume, file id, size and
/// nanosecond mtime before and after the read, and the folders above it must be
/// unchanged. A file swapped in with the same stats between the walk and the open
/// is refused as changed, so its digest is never taken for the observed file.
pub fn hash_observed(
    root: &SourceRoot,
    relative: &Path,
    observed: &ObservationFingerprint,
) -> Result<String> {
    let (mut file, chain) = open_contained(root, relative)?;
    require_recorded_handle(root, relative, &file, observed)?;
    let mut hasher = Sha256::new();
    std::io::copy(
        &mut HashingReader { inner: &mut file, hasher: &mut hasher },
        &mut std::io::sink(),
    )
    .map_err(|error| LibraryError::from_io(&root.path.join(relative), &error))?;
    require_recorded_handle(root, relative, &file, observed)?;
    chain.verify_unchanged()?;
    Ok(hex::encode(hasher.finalize()))
}

/// SHA-256 of the `recorded` file below `root`, read from one handle opened
/// without following links: the live root must be the registered volume and
/// folder before and after the read, as `read_contained_source` checks it; the
/// handle's fstat must name the recorded volume, file id, size and nanosecond
/// mtime before and after the read, and the folders above it must be
/// unchanged. A file swapped in with equal size and mtime, or read from
/// another drive mounted at the root, is refused, so its digest is never taken
/// for the recorded file.
pub fn hash_recorded<P: SourceProbe>(
    root: &SourceRoot,
    relative: &Path,
    recorded: &ObservationFingerprint,
    probe: &P,
) -> Result<String> {
    root.verify(probe)?;
    let (mut file, chain) = open_contained(root, relative)?;
    require_recorded_handle(root, relative, &file, recorded)?;
    let mut hasher = Sha256::new();
    std::io::copy(
        &mut HashingReader { inner: &mut file, hasher: &mut hasher },
        &mut std::io::sink(),
    )
    .map_err(|error| LibraryError::from_io(&root.path.join(relative), &error))?;
    require_recorded_handle(root, relative, &file, recorded)?;
    chain.verify_unchanged()?;
    root.verify(probe)?;
    Ok(hex::encode(hasher.finalize()))
}

/// What a consumer read from a contained source: its value, the asset as
/// loaded, the SHA-256 of every byte of the file and the fingerprint observed
/// around the read with that digest.
#[derive(Clone, Debug)]
pub struct ContainedRead<T> {
    pub value: T,
    pub asset: Asset,
    pub sha256: String,
    pub fingerprint: ObservationFingerprint,
    /// The asset's identity epoch after this read: read before the read began,
    /// or the epoch its own bind moved it to. A digest from this read binds
    /// again only while it is current.
    pub epoch: i64,
}

impl Catalog {
    /// Stream one asset's source to `consume` through the no-follow contained
    /// open, hashing every byte it reads and any unread remainder. The read is
    /// of the recorded file (D19): the probe must still observe the asset's
    /// recorded observation, the opened handle must carry its recorded volume,
    /// file id, size and nanosecond mtime before and after the read, and
    /// `require_unchanged_contained` must hold once it ends. Bytes rewritten
    /// in place under equal stats are read and reported by their current
    /// digest; a file swapped in with equal stats is refused. Never calls
    /// `verify_digest`. Its only writes are to the asset's content identity
    /// (PIX-FR-01): a refused changed source invalidates it, and the digest
    /// of a completed read binds by a compare-and-set on the epoch read first.
    ///
    /// # Errors
    /// `NotFound` for an unknown asset; `SourceUnavailable` for a Retired or
    /// Trashed asset or an unreadable source; `IdentityConflict` when the root, a
    /// folder or the file differs from the recorded observation around the read;
    /// `InvalidInput` for a link; any error `consume` returns. No value is
    /// returned on error.
    pub async fn open_contained<P, T, F>(
        &self,
        asset_id: Uuid,
        probe: P,
        consume: F,
    ) -> Result<ContainedRead<T>>
    where
        P: SourceProbe,
        T: Send + 'static,
        F: FnOnce(&mut dyn Read) -> Result<T> + Send + 'static,
    {
        let (asset, location, identity) = {
            let mut conn = self.reader().await?;
            let asset = load_asset(&mut conn, asset_id).await?;
            let location = load_location(&mut conn, asset.location_id).await?;
            let identity = measurements::identity(&mut conn, asset_id).await?;
            (asset, location, identity)
        };
        let mut epoch = identity.epoch;
        let refused = match asset.availability {
            Availability::Retired => Some("the asset's location is retired"),
            Availability::Trashed => Some("the asset is in the Trash"),
            _ => None,
        };
        if let Some(reason) = refused {
            return Err(scoped(
                LibraryError::SourceUnavailable(reason.into()),
                location.path,
                Some(asset_id),
            ));
        }
        let relative = asset.relative_path.relative_path()?;
        let root = SourceRoot::new(location)?;
        let recorded = asset.fingerprint.clone();
        let read = blocking(move || {
            read_contained_source(&root, &relative, &recorded, &probe, consume)
                .map_err(|error| scoped(error, root.source(&relative), Some(asset_id)))
        })
        .await;
        let (value, sha256, fingerprint) = match read {
            // The bytes may have changed: a preview, measuring or diagnostic
            // read that sees it is an observation (PIX-FR-01).
            Err(error) if error.code() == LibraryErrorCode::IdentityConflict => {
                self.invalidate_content(asset_id).await?;
                return Err(error);
            }
            read => read?,
        };
        // A read hashed the current bytes: an observation of them, bound by a
        // compare-and-set so a later invalidation wins (PIX-FR-01).
        if identity.current_digest.as_deref() != Some(sha256.as_str()) {
            if let Some(bound) = self.bind_content(asset_id, epoch, &sha256).await? {
                epoch = bound;
            }
        }
        Ok(ContainedRead { value, asset, sha256, fingerprint, epoch })
    }
}

/// Verify the root and require the probe to observe the `recorded` file, open
/// it without following links, require the handle to be that file, pass a
/// hashing reader to `consume` and hash the remainder. Then require the handle
/// unchanged, the folder chain unchanged, the path still naming the recorded
/// file and the root unchanged.
pub fn read_contained_source<P, T, F>(
    root: &SourceRoot,
    relative: &Path,
    recorded: &ObservationFingerprint,
    probe: &P,
    consume: F,
) -> Result<(T, String, ObservationFingerprint)>
where
    P: SourceProbe,
    F: FnOnce(&mut dyn Read) -> Result<T>,
{
    root.verify(probe)?;
    let path = root.path.join(relative);
    let mut observed = probe.fingerprint(&path)?;
    if !fingerprint_matches(&observed, recorded) {
        return Err(changed_source(root, relative));
    }
    let (mut file, chain) = open_contained(root, relative)?;
    require_recorded_handle(root, relative, &file, recorded)?;
    let mut hasher = Sha256::new();
    let value = {
        let mut reader = HashingReader { inner: &mut file, hasher: &mut hasher };
        let value = consume(&mut reader)?;
        std::io::copy(&mut reader, &mut std::io::sink())
            .map_err(|error| LibraryError::from_io(&path, &error))?;
        value
    };
    require_recorded_handle(root, relative, &file, recorded)?;
    chain.verify_unchanged()?;
    require_unchanged_contained(root, relative, recorded)?;
    root.verify(probe)?;
    let sha256 = hex::encode(hasher.finalize());
    observed.content_sha256 = Some(sha256.clone());
    Ok((value, sha256, observed))
}

/// Hashes exactly the bytes read through it.
struct HashingReader<'a> {
    inner: &'a mut std::fs::File,
    hasher: &'a mut Sha256,
}

impl Read for HashingReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

/// In-transaction recheck that a contained source is still the verified file:
/// on the recorded volume, with the recorded file id on the opened handle and the
/// verified size and nanosecond mtime. A replacement with equal stats is refused.
pub fn require_unchanged_contained(
    root: &SourceRoot,
    relative: &Path,
    fingerprint: &ObservationFingerprint,
) -> Result<()> {
    let (file, chain) = open_contained(root, relative)?;
    chain.verify_unchanged()?;
    require_recorded_handle(root, relative, &file, fingerprint)
}

/// The opened handle is the recorded file: on the recorded volume, with the
/// recorded file id and the recorded size and nanosecond mtime.
fn require_recorded_handle(
    root: &SourceRoot,
    relative: &Path,
    file: &std::fs::File,
    fingerprint: &ObservationFingerprint,
) -> Result<()> {
    let metadata = file
        .metadata()
        .map_err(|error| LibraryError::from_io(&root.path.join(relative), &error))?;
    if same_volume(&fingerprint.identity.volume, &root.location.identity.volume)
        && handle_matches(file, &metadata, &fingerprint.identity)
        && stat_matches(&metadata, fingerprint.size_bytes, fingerprint.modified_ns)
    {
        Ok(())
    } else {
        Err(changed_source(root, relative))
    }
}

fn changed_source(root: &SourceRoot, relative: &Path) -> LibraryError {
    scoped(
        LibraryError::IdentityConflict("file changed relative to its observation".into()),
        root.source(relative),
        None,
    )
}

/// Folders from the root to the source with their identity stamps at open time.
pub struct OpenedChain {
    pub folders: Vec<(PathBuf, Stamp)>,
}

impl OpenedChain {
    pub fn verify_unchanged(&self) -> Result<()> {
        for (path, stamp) in &self.folders {
            let metadata = real_directory(path)?;
            if stamp_of(&metadata) != *stamp {
                return Err(scoped(
                    LibraryError::IdentityConflict(
                        "a folder above the source changed while it was read".into(),
                    ),
                    NativePath::from_path(path),
                    None,
                ));
            }
        }
        Ok(())
    }
}

/// Open `root/relative` read-only after proving every folder from the root down
/// is a real directory on the root's device and the leaf is a regular file, then
/// prove the opened handle is the inspected leaf and no folder was swapped.
pub fn open_contained(root: &SourceRoot, relative: &Path) -> Result<(std::fs::File, OpenedChain)> {
    let parts = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(LibraryError::InvalidInput("relative path escapes its location".into())),
        })
        .collect::<Result<Vec<_>>>()?;
    let Some((leaf, folders)) = parts.split_last() else {
        return Err(LibraryError::InvalidInput("source path names the location root".into()));
    };
    let mut current = root.path.clone();
    let root_metadata = real_directory(&current)?;
    if !file_id_matches(&root.location.identity, &current, &root_metadata) {
        return Err(scoped(
            LibraryError::IdentityConflict("root folder is not the registered folder".into()),
            root.location.path.clone(),
            Some(root.location.id),
        ));
    }
    let device = device_of(&root_metadata);
    let mut chain = OpenedChain { folders: vec![(current.clone(), stamp_of(&root_metadata))] };
    for folder in folders {
        current.push(folder);
        let metadata = real_directory(&current)?;
        if device_of(&metadata) != device {
            return Err(scoped(
                LibraryError::IdentityConflict("source lies below a nested volume boundary".into()),
                NativePath::from_path(&current),
                None,
            ));
        }
        chain.folders.push((current.clone(), stamp_of(&metadata)));
    }
    current.push(leaf);
    let leaf_metadata = lstat(&current)?;
    if fs_pathsafe::is_link_or_junction_metadata(&leaf_metadata) || !leaf_metadata.is_file() {
        return Err(scoped(
            LibraryError::SourceUnavailable("source is not a regular file".into()),
            NativePath::from_path(&current),
            None,
        ));
    }
    let file =
        std::fs::File::open(&current).map_err(|error| LibraryError::from_io(&current, &error))?;
    let handle = file.metadata().map_err(|error| LibraryError::from_io(&current, &error))?;
    if stamp_of(&handle) != stamp_of(&leaf_metadata) || device_of(&handle) != device {
        return Err(scoped(
            LibraryError::IdentityConflict("source was replaced while it was opened".into()),
            NativePath::from_path(&current),
            None,
        ));
    }
    chain.verify_unchanged()?;
    Ok((file, chain))
}

pub fn lstat(path: &Path) -> Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path).map_err(|error| LibraryError::from_io(path, &error))
}

pub fn real_directory(path: &Path) -> Result<std::fs::Metadata> {
    let metadata = lstat(path)?;
    if fs_pathsafe::is_link_or_junction_metadata(&metadata) || !metadata.is_dir() {
        return Err(scoped(
            LibraryError::IdentityConflict(
                "a folder on the source path is a link or not a directory".into(),
            ),
            NativePath::from_path(path),
            None,
        ));
    }
    Ok(metadata)
}

#[cfg(unix)]
pub type Stamp = (u64, u64);

#[cfg(unix)]
pub fn stamp_of(metadata: &std::fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(unix)]
pub fn device_of(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.dev()
}

/// Whether `identity` names the entry at `path`, whose no-follow metadata is
/// `metadata`. Unix file ids are the decimal `st_ino` and, on Linux, the
/// kernel file handle, read by path ([`FileIdentity::unix_file_id`]).
#[cfg(unix)]
pub fn file_id_matches(identity: &FileIdentity, path: &Path, metadata: &std::fs::Metadata) -> bool {
    !identity.volume.file_ids_stable
        || unix_id_matches(identity, metadata, fs_file_handle_linux::of_path(path))
}

/// Whether an opened source handle is the recorded file. Unix compares the
/// handle's `st_ino` and, on Linux, its kernel file handle; `open_contained`
/// already holds it to the root's device.
#[cfg(unix)]
fn handle_matches(
    file: &std::fs::File,
    handle: &std::fs::Metadata,
    identity: &FileIdentity,
) -> bool {
    !identity.volume.file_ids_stable
        || unix_id_matches(identity, handle, fs_file_handle_linux::of_file(file))
}

/// Whether the recorded file id matches the entry with `metadata` and the
/// kernel file handle `kernel` read for it; a handle that can't be read
/// proves nothing.
#[cfg(unix)]
fn unix_id_matches(
    identity: &FileIdentity,
    metadata: &std::fs::Metadata,
    kernel: std::io::Result<Option<String>>,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    kernel.is_ok_and(|kernel| {
        let observed = FileIdentity::unix_file_id(metadata.ino(), kernel.as_deref());
        file_ids_match(identity.file_id.as_deref(), Some(&observed))
    })
}

// Without stable std handle identity, non-unix hosts rely on the probe for the
// root folder's identity; this stamp still detects replaced folders by creation
// time.
#[cfg(not(unix))]
pub type Stamp = (bool, Option<std::time::SystemTime>);

#[cfg(not(unix))]
pub fn stamp_of(metadata: &std::fs::Metadata) -> Stamp {
    (metadata.is_dir(), metadata.created().ok())
}

#[cfg(not(unix))]
pub const fn device_of(_metadata: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(not(unix))]
pub const fn file_id_matches(
    _identity: &FileIdentity,
    _path: &Path,
    _metadata: &std::fs::Metadata,
) -> bool {
    true
}

/// Windows records the handle's volume serial as the stable volume id and its
/// 64-bit file index, as 16 hex digits, as the file id.
#[cfg(windows)]
fn handle_matches(
    file: &std::fs::File,
    _handle: &std::fs::Metadata,
    identity: &FileIdentity,
) -> bool {
    winapi_util::file::information(file).is_ok_and(|info| {
        identity.volume.stable_id.as_deref()
            == Some(format!("{:08X}", info.volume_serial_number()).as_str())
            && (!identity.volume.file_ids_stable
                || identity.file_id.as_deref()
                    == Some(format!("{:016X}", info.file_index()).as_str()))
    })
}

/// No handle identity query exists here, so no source is proven unchanged.
#[cfg(not(any(unix, windows)))]
const fn handle_matches(
    _file: &std::fs::File,
    _handle: &std::fs::Metadata,
    _identity: &FileIdentity,
) -> bool {
    false
}

pub fn stat_matches(metadata: &std::fs::Metadata, size_bytes: u64, modified_ns: i128) -> bool {
    metadata.len() == size_bytes && modified_nanos(metadata) == Some(modified_ns)
}

fn modified_nanos(metadata: &std::fs::Metadata) -> Option<i128> {
    let modified = metadata.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).ok(),
        Err(before) => i128::try_from(before.duration().as_nanos()).ok().map(|nanos| -nanos),
    }
}
