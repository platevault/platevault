// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[cfg(feature = "test-pacing")]
use super::super::pacing;
#[allow(clippy::wildcard_imports)]
use super::*;

/// Whether a frame read now as `fingerprint` and `sha256` differs from
/// its `indexed` evidence.
pub(super) fn changed_since_indexed(
    indexed: &crate::ObservationFingerprint,
    fingerprint: &crate::ObservationFingerprint,
    sha256: &str,
) -> bool {
    indexed.content_sha256.as_ref().is_some_and(|digest| digest != sha256)
        || !fingerprint
            .equivalent(&crate::ObservationFingerprint { content_sha256: None, ..indexed.clone() })
}

/// The journaled install target once staging has started, while it lies
/// below the validated Calibration location by plain path components; any
/// other refuses and leaves the journal as it is (review 8, blocker 3).
pub(super) fn journaled_target(
    root: &CalibrationRoot,
    journaled: Option<&NativePath>,
) -> Result<PathBuf, StepError> {
    let target = journaled
        .ok_or_else(|| import_error("staging started with no journaled target"))?
        .to_path_buf()
        .map_err(step(ProcessReason::ImportFailed))?;
    let below = target.strip_prefix(&root.path).is_ok_and(|relative| {
        relative.components().count() > 0
            && relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
    });
    if !below {
        return Err(import_error(format!(
            "{} is not below the Calibration location; the journal stays",
            target.display()
        )));
    }
    Ok(target)
}

/// The active Calibration location of process `id`'s step, its folder
/// checked. Reading the locations is a catalog read: its failure is a store
/// error, returned up the call chain, never the step failing as `reason`
/// (review 12, blocker 1). No such location, or a folder that is not it, is
/// the step's failure.
pub(super) async fn calibration_root(
    library: &Library,
    id: Uuid,
    reason: ProcessReason,
) -> Result<CalibrationRoot, StepFailure> {
    let location = async {
        #[cfg(feature = "test-pacing")]
        pacing::refuse_read(
            id,
            if reason == ProcessReason::ImportFailed {
                "import locations"
            } else {
                "register locations"
            },
        )?;
        #[cfg(not(feature = "test-pacing"))]
        let _ = id;
        library.catalog().list_locations().await
    }
    .await
    .map_err(StepFailure::Store)?
    .into_iter()
    .find(|location| {
        location.role == LocationRole::Calibration
            && location.lifecycle == LocationLifecycle::Active
    })
    .ok_or_else(|| StepError::new(reason, "no active Calibration location"))?;
    blocking(move || CalibrationRoot::checked(location))
        .await
        .map_err(|error| step(reason)(error).into())
}

/// The active Calibration location and its folder, which every step that
/// creates, places or registers a file below it checks again: a missing
/// folder, or another folder at its path (an unplugged drive's mount point),
/// receives no file and no catalog entry (review 7, blocker 1).
#[derive(Clone)]
pub(super) struct CalibrationRoot {
    pub(super) path: PathBuf,
    pub(super) location: crate::Location,
}

impl CalibrationRoot {
    /// `location`, while its folder is the registered volume and folder.
    pub(super) fn checked(location: crate::Location) -> Result<Self, LibraryError> {
        crate::inventory::validate_location_root(&location)?;
        Ok(Self { path: location.path.to_path_buf()?, location })
    }

    /// Refuse unless the folder is still the registered one.
    pub(super) fn check(&self) -> Result<(), StepError> {
        crate::inventory::validate_location_root(&self.location).map(drop).map_err(|error| {
            import_error(format!("the Calibration location is not its registered folder: {error}"))
        })
    }
}

pub(super) fn io(what: &'static str) -> impl Fn(std::io::Error) -> LibraryError {
    move |error| LibraryError::SourceUnavailable(format!("{what}: {error}"))
}

/// Create `name` new in the folder `dir` (`O_EXCL`, no link followed) with
/// the source's permission bits `mode`: an entry already there is refused,
/// never replaced, and a private source stays private. Used by Import stages
/// (review 14).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn create_new_at(
    dir: &rustix::fd::OwnedFd,
    name: &std::ffi::OsStr,
    mode: u32,
) -> std::io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = Mode::from_raw_mode((mode & 0o777) as _);
    let file = fs::File::from(rustix::fs::openat(dir, name, flags, mode)?);
    // The umask only narrows the bits at creation; set them as the source has
    // them, the way `fs::copy` did.
    rustix::fs::fchmod(&file, mode)?;
    Ok(file)
}

/// Make the attempt `folder`, new and empty; `made` is set once it exists.
pub(super) fn prepare_attempt(folder: &Path, made: &mut bool) -> Result<(), LibraryError> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).map_err(io("output folder"))?;
    }
    // A new, empty folder per attempt: an existing one is refused.
    fs::create_dir(folder).map_err(io("output folder"))?;
    *made = true;
    Ok(())
}

/// Remove the folder a refused attempt made. No application ran, so it is
/// empty; a failed removal is reported and the folder kept.
pub(super) fn remove_attempt(folder: &Path, made: bool) -> std::io::Result<()> {
    if !made {
        return Ok(());
    }
    #[cfg(test)]
    tests::fail_attempt_removal()?;
    fs::remove_dir(folder)
}

/// The catalog criteria inventory groups a set of `kind` by (camera,
/// dimensions, binning, gain, offset; exposure and set temperature for
/// darks; filter and optical train for flats): every one is frozen at Stack,
/// and a master must record the same value, or the same absence (review 5,
/// blocker 1).
pub(super) fn identity_fields(kind: InputKind) -> &'static [EvidenceField] {
    use EvidenceField::{
        BinningX, BinningY, Camera, Exposure, Filter, FocalLength, Gain, Height, Offset,
        SetTemperature, Telescope, Width,
    };
    match kind {
        InputKind::Bias => &[Camera, Width, Height, BinningX, BinningY, Gain, Offset],
        InputKind::Dark => {
            &[Camera, Width, Height, BinningX, BinningY, Gain, Offset, Exposure, SetTemperature]
        }
        InputKind::Flat => &[
            Camera,
            Width,
            Height,
            BinningX,
            BinningY,
            Gain,
            Offset,
            Filter,
            Telescope,
            FocalLength,
        ],
    }
}

/// The evidence a set must carry before Stack.
pub(super) fn required_fields(kind: InputKind) -> &'static [EvidenceField] {
    match kind {
        InputKind::Bias => &[EvidenceField::Camera],
        InputKind::Dark => &[EvidenceField::Camera, EvidenceField::Exposure],
        InputKind::Flat => &[EvidenceField::Camera, EvidenceField::Filter],
    }
}

pub(super) fn key(field: EvidenceField) -> String {
    format!("{field:?}")
}

/// A criterion the set does not record: a master must not record it either.
pub(super) const ABSENT: &str = "";

/// The canonical identity values `metadata` records for `kind`, each
/// criterion present, an unrecorded one as [`ABSENT`].
pub(super) fn identity(kind: InputKind, metadata: &CaptureMetadata) -> BTreeMap<String, String> {
    let evidence = CaptureEvidence::from_metadata(metadata, &BTreeSet::new(), None, None);
    identity_fields(kind)
        .iter()
        .map(|field| {
            let value = evidence.get(*field).map_or_else(|| ABSENT.to_owned(), |v| v.value.clone());
            (key(*field), value)
        })
        .collect()
}

/// The calibration kind `metadata`'s IMAGETYP names, master token
/// stripped; never the file name (astro_plan-pq6ad, finding 2).
pub(super) fn header_kind(metadata: &CaptureMetadata) -> Option<InputKind> {
    let image_type = metadata.image_type.as_deref().map(str::trim).filter(|t| !t.is_empty())?;
    InputKind::from_frame_type(calibration_master_detect::parse_frame_type(image_type)?)
}

/// What stands between `process`'s raw frames and the OS Trash: a master
/// registered for them, a header kind, a stack count equal to the frames
/// handed over and every matching value known (astro_plan-pq6ad, findings
/// 1, 2 and 4). A count or unknown value the user may confirm. The other
/// blockers cannot be confirmed away. `NoHandedRaws` clears once Stack
/// freezes a raw frame. `NotRegistered` clears only with a registered
/// master and Raws Done: Raws runs only after Register is done (CAL-FR-27,
/// `specs/068-calibration-inputs/spec.md:106`), so a read between the two
/// saves still reports it. On an already registered process there is no
/// re-Stack, so its raws stay in place.
pub(super) fn retirement(process: &CalibrationProcess) -> RawsRetirement {
    let block = |block, field, confirmable| RetirementBlocker { block, field, confirmable };
    let handed = u32::try_from(process.raws_frozen.len()).unwrap_or(u32::MAX);
    let detected = process.detected.as_ref();
    let stack_count = detected.and_then(|master| master.stack_count);
    let mut blockers = Vec::new();
    if process.steps.raws.state != StepState::Done || process.master_id.is_none() {
        blockers.push(block(RetirementBlock::NotRegistered, None, false));
    }
    if handed == 0 {
        blockers.push(block(RetirementBlock::NoHandedRaws, None, false));
    }
    if detected.and_then(|master| master.header_kind) != Some(process.kind) {
        blockers.push(block(RetirementBlock::KindNotInHeader, None, false));
    }
    match stack_count {
        None => blockers.push(block(RetirementBlock::CountUnknown, None, true)),
        Some(count) if count != handed => {
            blockers.push(block(RetirementBlock::CountDiffers, None, true));
        }
        Some(_) => {}
    }
    // Detect takes only a master that records the set's values, so a value
    // the set leaves unrecorded is unrecorded on the master too.
    for field in identity_fields(process.kind) {
        if process.set_evidence.get(&key(*field)).is_none_or(|value| value == ABSENT) {
            blockers.push(block(RetirementBlock::ValueUnknown, Some(*field), true));
        }
    }
    RawsRetirement {
        process_id: process.id,
        revision: process.revision,
        handed,
        stack_count,
        blockers,
    }
}

/// Move each frame whose journal entry is not Moved to the OS Trash, each
/// re-verified against the bytes Stack froze immediately before its move,
/// and return the process with every outcome journaled: `Trashed` once all
/// frames are Moved, else `Partial`.
pub(super) fn trash_frames(
    current: &CalibrationProcess,
    trash: &dyn OsTrash,
) -> CalibrationProcess {
    let mut next = current.clone();
    for entry in &mut next.raws_journal {
        if entry.state == RawMoveState::Moved {
            continue;
        }
        let Some(raw) = current.raws_frozen.iter().find(|raw| raw.asset_id == entry.asset_id)
        else {
            continue;
        };
        let (state, reason) = match trash_frame(raw, trash) {
            Ok(()) => (RawMoveState::Moved, None),
            Err((state, reason)) => (state, Some(reason)),
        };
        entry.state = state;
        entry.reason = reason;
    }
    let all_moved = next.raws_journal.iter().all(|entry| entry.state == RawMoveState::Moved);
    next.raws = Some(if all_moved { RawsOutcome::Trashed } else { RawsOutcome::Partial });
    next
}

pub(super) fn trash_frame(
    raw: &FrozenRaw,
    trash: &dyn OsTrash,
) -> Result<(), (RawMoveState, ItemReason)> {
    let stayed = |reason| (RawMoveState::Stayed, reason);
    let unavailable = |error: LibraryError| {
        stayed(ItemReason::new(ReasonCode::SourceUnavailable, error.to_string()))
    };
    let root = raw.root.to_path_buf().map_err(unavailable)?;
    let path = root.join(raw.relative_path.relative_path().map_err(unavailable)?);
    let seen = observe_source(&root, &path).map_err(unavailable)?;
    let ours = seen.kind == EntryKind::File
        && same_identity(&seen.fingerprint.identity, &raw.fingerprint.identity)
        && seen.sha256.as_deref() == Some(raw.sha256.as_str());
    if !ours {
        return Err(stayed(ItemReason::new(
            ReasonCode::SourceDrift,
            format!("{} is no longer the frame Stack handed over", path.display()),
        )));
    }
    match retire(trash, &seen, &[], || Ok(())) {
        Retirement::Moved => Ok(()),
        Retirement::Unsupported(reason) | Retirement::Blocked(reason) => Err(stayed(reason)),
        Retirement::Uncertain(reason) => Err((RawMoveState::Uncertain, reason)),
    }
}

pub(super) fn trash_report(process: &CalibrationProcess) -> RawsTrashReport {
    let remaining: Vec<RawsTrashRemaining> = process
        .raws_journal
        .iter()
        .filter(|entry| entry.state != RawMoveState::Moved)
        .filter_map(|entry| {
            let raw = process.raws_frozen.iter().find(|raw| raw.asset_id == entry.asset_id)?;
            let path = raw.root.to_path_buf().ok()?.join(raw.relative_path.relative_path().ok()?);
            let reason = entry.reason.clone().unwrap_or_else(|| {
                ItemReason::new(ReasonCode::Interrupted, "the move did not finish")
            });
            Some(RawsTrashRemaining {
                asset_id: entry.asset_id,
                path: NativePath::from_path(&path),
                reason,
            })
        })
        .collect();
    RawsTrashReport {
        process_id: process.id,
        revision: process.revision,
        outcome: process.raws.unwrap_or(RawsOutcome::Partial),
        moved: u32::try_from(process.raws_journal.len() - remaining.len()).unwrap_or(u32::MAX),
        remaining,
    }
}

/// A journaled move that never recorded its outcome: the process ended
/// between asking the OS Trash and saving what it did, so where the frame is
/// is unproven. Returns whether anything changed.
pub(super) fn reconcile_raws(process: &mut CalibrationProcess) -> bool {
    let mut changed = false;
    for entry in &mut process.raws_journal {
        if entry.state == RawMoveState::Intent {
            entry.state = RawMoveState::Uncertain;
            entry.reason = Some(ItemReason::new(
                ReasonCode::Interrupted,
                "the library closed while the frame was being moved to the Trash; review it again",
            ));
            changed = true;
        }
    }
    changed
}

/// The one finished master of `kind` directly in `folder`: settled, its
/// image complete (every pixel byte its header declares is there), and
/// recording every value of the set's frozen `set` evidence (a value it
/// lacks is a mismatch; review 4, blocker 1). Each candidate is read once
/// into a private snapshot whose digest is the one Import installs, and its
/// header and pixels are read from that snapshot. None while no file
/// qualifies; two that qualify are ambiguous and refused. A folder, entry or
/// candidate that cannot be read is an error, so the process needs attention:
/// it is never read as no master, and never leaves one of two possible
/// masters looking like the only one (review 11, blocker 5). Only an entry
/// gone since the listing (`NotFound`), a known non-image, and a file still
/// being written are passed over.
pub(super) fn settled_master(
    folder: &Path,
    kind: InputKind,
    set: &BTreeMap<String, String>,
) -> Result<Option<DetectedMaster>, LibraryError> {
    let unreadable = |what: &Path, error: &dyn std::fmt::Display| {
        LibraryError::SourceUnavailable(format!(
            "{} cannot be read ({error}); Detect cannot check the output folder and the \
             process needs attention",
            what.display()
        ))
    };
    let entries = fs::read_dir(folder).map_err(|error| unreadable(folder, &error))?;
    let now = SystemTime::now();
    let mut found: Vec<DetectedMaster> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| unreadable(folder, &error))?;
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unreadable(&path, &error)),
        };
        let modified = metadata.modified().map_err(|error| unreadable(&path, &error))?;
        if !metadata.is_file() || now.duration_since(modified).unwrap_or_default() < SETTLED {
            continue;
        }
        let Some(container) = container_of(&path) else { continue };
        let before = InventoryProbe::default()
            .fingerprint(&path)
            .map_err(|error| unreadable(&path, &error))?;
        let (snapshot, sha256) = read_snapshot(&path).map_err(|error| unreadable(&path, &error))?;
        let after = InventoryProbe::default()
            .fingerprint(&path)
            .map_err(|error| unreadable(&path, &error))?;
        if !after.equivalent(&before) {
            continue;
        }
        // A header that cannot be read, like a snapshot, stops selection: it
        // may be the one master beside another (review 12, blocker 2).
        let header = read_header(snapshot.path()).map_err(|error| unreadable(&path, &error))?;
        let relative = NativePath::from_path(Path::new(entry.file_name().as_os_str()));
        let Some(class) = Rules.classify(&header, &relative) else { continue };
        // The name is never master evidence: only a stack count or a master
        // IMAGETYP in the file makes it the set's master (review 5,
        // blocker 2).
        let Some(master) = class.master.filter(|_| class.kind == kind) else { continue };
        if master.basis == MasterBasis::NameOnly {
            continue;
        }
        // A set frozen without every criterion takes no master.
        if identity_fields(kind).iter().any(|field| !set.contains_key(&key(*field))) {
            continue;
        }
        if !complete_image(snapshot.path(), container).map_err(|error| unreadable(&path, &error))? {
            continue;
        }
        let master_identity = identity(kind, &header);
        if set.iter().any(|(field, value)| master_identity.get(field) != Some(value)) {
            continue;
        }
        found.push(DetectedMaster {
            path: NativePath::from_path(&path),
            stack_count: master.stack_count,
            sha256: Some(sha256),
            fingerprint: Some(crate::ObservationFingerprint { content_sha256: None, ..after }),
            header_kind: header_kind(&header),
        });
    }
    if found.len() > 1 {
        return Err(LibraryError::InvalidInput(format!(
            "{} holds {} finished masters of the set's kind; remove all but one; the process \
             needs attention",
            folder.display(),
            found.len()
        )));
    }
    Ok(found.pop())
}

/// Copy `path` once into a private temporary file, hashing the bytes read.
pub(super) fn read_snapshot(path: &Path) -> std::io::Result<(tempfile::NamedTempFile, String)> {
    let source = fs::File::open(path)?;
    snapshot_of(&source, path).ok_or_else(|| std::io::Error::other("the snapshot read failed"))
}

/// Copy the bytes `source` holds, from its start, into a private temporary
/// file named with `path`'s extension, hashing them as they are read.
pub(super) fn snapshot_of(
    mut source: &fs::File,
    path: &Path,
) -> Option<(tempfile::NamedTempFile, String)> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, Write};
    let extension = path.extension()?.to_str()?;
    let mut copy = tempfile::Builder::new().suffix(&format!(".{extension}")).tempfile().ok()?;
    source.seek(std::io::SeekFrom::Start(0)).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = source.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        copy.write_all(&buffer[..read]).ok()?;
    }
    copy.flush().ok()?;
    Some((copy, hex::encode(hasher.finalize())))
}

pub(super) fn container_of(path: &Path) -> Option<platevault_pixels::Container> {
    let extension = path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("fits" | "fit" | "fts") => Some(platevault_pixels::Container::Fits),
        Some("xisf") => Some(platevault_pixels::Container::Xisf),
        _ => None,
    }
}

/// Whether the file decodes as one whole FITS or XISF image. Truncated or
/// malformed data is an incomplete image (`false`); a failed open or read is
/// an error, never an incomplete image (review 12, blocker 2).
pub(super) fn complete_image(
    path: &Path,
    container: platevault_pixels::Container,
) -> std::io::Result<bool> {
    let file = fs::File::open(path)?;
    decodes_whole(container, &mut std::io::BufReader::new(file))
}

/// Whether `reader` decodes as one whole image: a read failure is an error;
/// truncated or malformed data reads `false`.
pub(super) fn decodes_whole(
    container: platevault_pixels::Container,
    reader: &mut dyn std::io::Read,
) -> std::io::Result<bool> {
    use platevault_pixels::PixelError;
    match platevault_pixels::decode::decode(container, reader, &AtomicBool::new(false)) {
        Ok(_) => Ok(true),
        Err(PixelError::Io(error)) if error.kind() != std::io::ErrorKind::UnexpectedEof => {
            Err(error)
        }
        Err(_) => Ok(false),
    }
}

/// `path` is a regular file whose real path lies below `root`'s.
pub(super) fn require_contained(root: &Path, path: &Path) -> Result<(), LibraryError> {
    let metadata = fs::symlink_metadata(path).map_err(io("stored master"))?;
    let (real_root, real) = (
        fs::canonicalize(root).map_err(io("Calibration location"))?,
        fs::canonicalize(path).map_err(io("stored master"))?,
    );
    if !metadata.is_file() || !real.starts_with(&real_root) {
        return Err(LibraryError::IdentityConflict(format!(
            "{} is not a file below the Calibration location",
            path.display()
        )));
    }
    Ok(())
}

/// Journal a new stage at `staging`: the attempt's earlier per-attempt
/// receipts (staged copy, installed master, stored bytes) are cleared with
/// it, so recovery never takes an obsolete install for this one (review 10,
/// blocker 7). The fixed target stays. Returns whether anything changed.
pub(super) fn restage(process: &mut CalibrationProcess, staging: &Path) -> bool {
    let before = process.clone();
    process.import_staging = Some(NativePath::from_path(staging));
    process.import_staged = None;
    process.import_installed = None;
    process.import_linking = false;
    process.import_copy = None;
    process.stored = None;
    process.stored_sha256 = None;
    process.stored_fingerprint = None;
    *process != before
}

/// `path` names the object `handle` holds, and that object is the journaled
/// `identity`; returns the path's fingerprint.
pub(super) fn stored_identity(
    path: &Path,
    handle: &fs::File,
    identity: &crate::ObservationFingerprint,
) -> Result<crate::ObservationFingerprint, LibraryError> {
    let now = InventoryProbe::default().fingerprint(path)?;
    let bare = crate::ObservationFingerprint { content_sha256: None, ..now.clone() };
    if !handle_names(handle, path) || !bare.equivalent(identity) {
        return Err(LibraryError::IdentityConflict(format!(
            "{} is not the file Import installed",
            path.display()
        )));
    }
    Ok(now)
}

/// The last check before Register's catalog write: the Calibration folder is
/// the registered one and `path` still names the object `handle` holds, the
/// journaled `identity`.
pub(super) fn recheck_stored(
    root: &CalibrationRoot,
    path: &Path,
    handle: &fs::File,
    identity: &crate::ObservationFingerprint,
) -> Result<(), LibraryError> {
    crate::inventory::validate_location_root(&root.location)?;
    require_contained(&root.path, path)?;
    stored_identity(path, handle, identity).map(drop)
}

/// The stored master's fingerprint, header and digest, all from one opened
/// object (review 8, blocker 1): the path names that object, the journaled
/// `identity`, before and after its bytes are read, and the header is read
/// from a private copy of those same bytes. `between` runs after the first
/// check (a test replaces the file there). Returns the handle too, so the
/// caller checks the path against it again before it writes.
pub(super) fn read_stored(
    root: &CalibrationRoot,
    path: &Path,
    identity: &crate::ObservationFingerprint,
    between: &mut dyn FnMut(),
) -> Result<(crate::ObservationFingerprint, CaptureMetadata, String, fs::File), LibraryError> {
    crate::inventory::validate_location_root(&root.location)?;
    require_contained(&root.path, path)?;
    let handle = fs::File::open(path).map_err(io("stored master"))?;
    let before = stored_identity(path, &handle, identity)?;
    between();
    let (copy, sha256) = snapshot_of(&handle, path)
        .ok_or_else(|| LibraryError::SourceUnavailable("the master is unreadable".into()))?;
    let after = stored_identity(path, &handle, identity)?;
    if after != before {
        return Err(LibraryError::IdentityConflict(format!(
            "{} changed while Register read it",
            path.display()
        )));
    }
    let header = read_header(copy.path()).map_err(LibraryError::MetadataUnreadable)?;
    Ok((after, header, sha256, handle))
}
