//! The custody checks of library copies and kept copies.

#[allow(clippy::wildcard_imports)]
use super::*;

/// The custody checks of one library copy, reading no bytes (STO-FR-15/16):
/// another open Project's View must not place it, its location must be
/// online with an OS Trash that keeps what it receives (and a Captures
/// location for a rejected frame), and it needs a recorded digest. Returns
/// its snapshot: the catalog observation with that digest.
pub(super) fn library_copy(
    copy: &Asset,
    path: Option<PathBuf>,
    locations: &BTreeMap<Uuid, (usize, &Location)>,
    in_open_views: &BTreeMap<Uuid, Vec<String>>,
    trash: &dyn OsTrash,
    captures_only: bool,
) -> Result<EntryEvidence, (Option<NativePath>, ItemReason)> {
    let shown = path.as_deref().map(NativePath::from_path);
    let refuse =
        |code: ReasonCode, detail: String| Err((shown.clone(), ItemReason::new(code, detail)));
    let Some(path) = path else {
        return refuse(
            ReasonCode::SourceUnavailable,
            format!("copy {} has no registered location", copy.id),
        );
    };
    if let Some(projects) = in_open_views.get(&copy.id) {
        return refuse(
            ReasonCode::InProjectView,
            format!("{} is in the View of {}", path.display(), projects.join(", ")),
        );
    }
    let Some((_, location)) = locations.get(&copy.location_id) else {
        return refuse(
            ReasonCode::SourceUnavailable,
            format!("{} has no location", path.display()),
        );
    };
    if captures_only && location.role != LocationRole::Captures {
        return refuse(
            ReasonCode::Protected,
            format!("{} is not in a Captures location; only Captures copies move", path.display()),
        );
    }
    if copy.availability != Availability::Available
        || location.availability != Availability::Available
    {
        return refuse(ReasonCode::SourceUnavailable, format!("{} is not online", path.display()));
    }
    let Some(sha256) = copy.fingerprint.content_sha256.clone() else {
        return refuse(
            ReasonCode::SourceDrift,
            format!("{} has no recorded digest", path.display()),
        );
    };
    if let TrashSupport::Unsupported { reason, detail } =
        trash.support(&path, copy.fingerprint.size_bytes)
    {
        return refuse(ReasonCode::TrashUnsupported, format!("{detail} ({reason:?})"));
    }
    Ok(EntryEvidence {
        path: NativePath::from_path(&path),
        root: Some(location.path.clone()),
        kind: EntryKind::File,
        fingerprint: ObservationFingerprint { content_sha256: None, ..copy.fingerprint.clone() },
        sha256: Some(sha256),
    })
}

/// What the user's consent covers: every row with its files, kept copies
/// and refusals, but not the reclaim estimates. Those are read live from
/// the disk; a change to an estimate alone never stales the request, and a
/// catalogued copy gone since the review is the move's own check to refuse
/// by name.
pub(in super::super) fn consented(groups: &[TrashGroupOffer]) -> Vec<TrashGroupOffer> {
    groups
        .iter()
        .cloned()
        .map(|mut group| {
            group.size_bytes = 0;
            for item in &mut group.items {
                item.size_bytes = 0;
            }
            group
        })
        .collect()
}

/// What moving `files` to the OS Trash frees (STO-FR-14): a file's bytes
/// count once, however many of its names move, and only when every name it
/// has moves with it; a hard link left outside keeps them on disk. A path
/// listed twice is one name. A file whose names can't be counted frees
/// nothing that can be promised, so it counts 0.
pub(in super::super) fn reclaim<'e>(files: impl IntoIterator<Item = &'e EntryEvidence>) -> u64 {
    let mut seen = BTreeSet::new();
    let mut linked: BTreeMap<FileNode, (BTreeSet<PathBuf>, u64)> = BTreeMap::new();
    let mut total = 0;
    for file in files {
        let Ok(path) = file.path.to_path_buf() else { continue };
        if !seen.insert(path.clone()) {
            continue;
        }
        match file_node(&path) {
            Some((_, 1)) => total += file.fingerprint.size_bytes,
            Some((node, _)) => {
                let entry = linked.entry(node).or_insert((BTreeSet::new(), 0));
                entry.0.insert(path);
                entry.1 = file.fingerprint.size_bytes;
            }
            None => {}
        }
    }
    total
        + linked
            .iter()
            .filter(|(node, (moving, _))| moving.len() as u64 >= node.links)
            .map(|(_, (_, size))| size)
            .sum::<u64>()
}

/// One file on disk, whatever its names: its device, its file number on it
/// and how many names it has.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct FileNode {
    pub(super) device: u64,
    pub(super) file: u64,
    pub(super) links: u64,
}

/// The file `path` names and its link count, read from one stat of the
/// entry itself; `None` when either can't be read.
#[cfg(unix)]
pub(super) fn file_node(path: &Path) -> Option<(FileNode, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = fs::symlink_metadata(path).ok()?;
    let node = FileNode { device: meta.dev(), file: meta.ino(), links: meta.nlink() };
    Some((node, node.links))
}

/// The file `path` names and its link count, read from one handle on the
/// entry itself; `None` when either can't be read.
#[cfg(windows)]
pub(super) fn file_node(path: &Path) -> Option<(FileNode, u64)> {
    let (device, file, links) = crate::inventory::file_node(path).ok()?;
    let node = FileNode { device, file, links };
    Some((node, node.links))
}

/// No platform probe: the names can't be counted.
#[cfg(not(any(unix, windows)))]
pub(super) fn file_node(_path: &Path) -> Option<(FileNode, u64)> {
    None
}

/// A `Processing/` file's snapshot, hashed now so execution re-verifies it;
/// a link is recorded by its own identity, never followed.
pub(super) fn processing_file(path: &Path) -> Result<EntryEvidence, ItemReason> {
    let evidence = observe_entry(path)
        .map_err(|error| ItemReason::new(ReasonCode::SourceUnavailable, error.to_string()))?;
    if evidence.kind != EntryKind::File && fs::read_link(path).is_err() {
        return Err(ItemReason::new(
            ReasonCode::SourceUnavailable,
            format!("{} is unreadable", path.display()),
        ));
    }
    Ok(evidence)
}

/// The kept copy of byte-identical `copies` (D-W74, D-W116): Captures or
/// Calibration first, then the earliest-registered location, then the copy
/// catalogued first.
pub(super) fn keeper<'a>(
    copies: &[&'a Asset],
    locations: &BTreeMap<Uuid, (usize, &Location)>,
    first_observed: &BTreeMap<Uuid, i64>,
) -> Option<&'a Asset> {
    copies
        .iter()
        .copied()
        .filter_map(|copy| {
            let (order, location) = locations.get(&copy.location_id)?;
            let library =
                matches!(location.role, LocationRole::Captures | LocationRole::Calibration);
            Some((
                (
                    !library,
                    *order,
                    first_observed.get(&copy.id).copied().unwrap_or(i64::MAX),
                    copy.id,
                ),
                copy,
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, copy)| copy)
}

/// The kept copy a duplicate's move relies on; it must be online to be
/// re-verified before the move, reached from its location's registered root
/// without following a link.
pub(super) fn kept_copy(
    keeper: &Asset,
    path: Option<&Path>,
    locations: &BTreeMap<Uuid, (usize, &Location)>,
) -> Result<KeptCopy, ItemReason> {
    let (Some(path), Some(sha256)) = (path, keeper.fingerprint.content_sha256.clone()) else {
        return Err(ItemReason::new(
            ReasonCode::KeptCopyUnproven,
            "the kept copy has no recorded digest",
        ));
    };
    let root = locations.get(&keeper.location_id).map(|(_, location)| location.path.clone());
    if keeper.availability != Availability::Available || root.is_none() {
        return Err(ItemReason::new(
            ReasonCode::KeptCopyUnproven,
            format!("the kept copy {} is not online", path.display()),
        ));
    }
    Ok(KeptCopy {
        path: NativePath::from_path(path),
        root,
        fingerprint: ObservationFingerprint { content_sha256: None, ..keeper.fingerprint.clone() },
        sha256,
    })
}

/// The kept library copy of the adopted master generated from the
/// `Processing/` file at `path` (PRJ-AC-28): the master the catalog records
/// for that source, whose digest `digest` the file's bytes, hashed now, still
/// hold. Like a duplicate's kept copy it must be online, and it is
/// re-verified before the move.
pub(super) fn adopted_kept_copy(
    path: &Path,
    source: &EntryEvidence,
    digest: &str,
    custody: &[CustodyFact],
    locations: &BTreeMap<Uuid, (usize, &Location)>,
) -> Result<KeptCopy, ItemReason> {
    let absolute = |location_id: Uuid, relative: &NativePath| {
        let (_, location) = locations.get(&location_id)?;
        Some((*location, location.path.to_path_buf().ok()?.join(relative.relative_path().ok()?)))
    };
    let unproven = |detail: String| ItemReason::new(ReasonCode::KeptCopyUnproven, detail);
    let Some(kept) = custody
        .iter()
        .filter(|fact| fact.kind == CustodyKind::GeneratedSource)
        .filter(|fact| {
            absolute(fact.location_id, &fact.relative_path).is_some_and(|(_, at)| at == path)
        })
        .find_map(|fact| {
            let kept = fact.kept_copy.as_ref()?;
            (kept.fingerprint.content_sha256.as_deref() == Some(digest)).then_some(kept)
        })
    else {
        return Err(unproven(format!("{} has no adopted master on record", path.display())));
    };
    if source.sha256.as_deref() != Some(digest) {
        return Err(ItemReason::new(
            ReasonCode::SourceDrift,
            format!("{} changed after its master was adopted", path.display()),
        ));
    }
    let Some((location, kept_path)) = absolute(kept.location_id, &kept.relative_path) else {
        return Err(unproven("the adopted master has no registered location".into()));
    };
    if location.availability != Availability::Available {
        return Err(unproven(format!("the adopted master {} is not online", kept_path.display())));
    }
    Ok(KeptCopy {
        path: NativePath::from_path(&kept_path),
        root: Some(location.path.clone()),
        fingerprint: ObservationFingerprint { content_sha256: None, ..kept.fingerprint.clone() },
        sha256: digest.to_owned(),
    })
}
