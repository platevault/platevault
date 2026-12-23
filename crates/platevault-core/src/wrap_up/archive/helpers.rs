// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) fn no_folder(record: &KeptLinkRecord) -> ItemReason {
    ItemReason::new(
        ReasonCode::SourceUnavailable,
        format!("{}'s kept View has no folder on record", record.project_name),
    )
}

/// The identity `record`'s link at `link` was recorded with and the file it
/// reads: its latest repoint, else the source `from` Apply linked.
pub(super) fn recorded_target(
    record: &KeptLinkRecord,
    link: &Path,
    locations: &BTreeMap<Uuid, Location>,
    from: &Path,
) -> Result<(FileIdentity, PathBuf), ItemReason> {
    match &record.repointed {
        Some((location, path, identity)) => {
            let reads = absolute(locations, *location, path).ok_or_else(|| {
                ItemReason::new(
                    ReasonCode::SourceUnavailable,
                    format!("{} reads a location no longer on record", link.display()),
                )
            })?;
            Ok((identity.clone(), reads))
        }
        None => match &record.entry.written {
            Some(identity) => Ok((identity.clone(), from.to_path_buf())),
            None => Err(ItemReason::new(
                ReasonCode::DestinationChanged,
                format!("{} has no recorded identity to check", link.display()),
            )),
        },
    }
}

/// Whether every one of a file's kept-View links reads the archive copy `to`
/// with the identity its repoint recorded, by a no-follow check: the check
/// before a source retires. A link not repointed to `to`, still reading the
/// original, or changed since its repoint names why.
pub(super) fn links_read_archive(
    records: &[KeptLinkRecord],
    locations: &BTreeMap<Uuid, Location>,
    to: &Path,
) -> Result<(), Box<LinkRefusal>> {
    for record in records {
        let refused = |reason| Box::new(LinkRefusal { reason, link: record.link.clone() });
        let Some(link) = absolute_link(record).and_then(|link| link.to_path_buf().ok()) else {
            return Err(refused(no_folder(record)));
        };
        let reads_copy = record.repointed.as_ref().is_some_and(|(location, path, identity)| {
            absolute(locations, *location, path).is_some_and(|reads| reads == to)
                && observe_entry(&link).is_ok_and(|evidence| {
                    link_reads(&evidence, to)
                        && same_identity(&evidence.fingerprint.identity, identity)
                })
        });
        if !reads_copy {
            return Err(refused(ItemReason::new(
                ReasonCode::DestinationChanged,
                format!(
                    "{} does not read the archive copy; it and its original stay",
                    link.display()
                ),
            )));
        }
    }
    Ok(())
}

/// The kept-View link a final check refused, and why.
pub(super) struct LinkRefusal {
    pub(super) reason: ItemReason,
    pub(super) link: KeptViewLink,
}

/// Whether every one of a file's kept-View links is still as recorded
/// (STO-FR-07): each reads what its record names with the recorded
/// identity, by a no-follow check. A link not in `done` may also already
/// read the archive copy `to`, as a stop between its swap and its record
/// leaves it. The first link that is not names why.
pub(super) async fn links_hold(
    records: Vec<KeptLinkRecord>,
    done: BTreeSet<EntryKey>,
    locations: BTreeMap<Uuid, Location>,
    from: PathBuf,
    to: PathBuf,
) -> Result<Result<(), ItemReason>, LibraryError> {
    blocking(move || {
        for record in &records {
            let Some(link) = absolute_link(record).and_then(|link| link.to_path_buf().ok()) else {
                return Ok(Err(no_folder(record)));
            };
            let (identity, reads) = match recorded_target(record, &link, &locations, &from) {
                Ok(recorded) => recorded,
                Err(reason) => return Ok(Err(reason)),
            };
            let recorded = observe_entry(&link).is_ok_and(|evidence| {
                link_reads(&evidence, &reads)
                    && same_identity(&evidence.fingerprint.identity, &identity)
            });
            let swapped = !done.contains(&key(&record.link))
                && fs::read_link(&link).is_ok_and(|target| fs_pathsafe::link_reads(&target, &to));
            if !recorded && !swapped {
                return Ok(Err(ItemReason::new(
                    ReasonCode::DestinationChanged,
                    format!(
                        "{} changed outside PlateVault; it and its original stay",
                        link.display()
                    ),
                )));
            }
        }
        Ok(Ok(()))
    })
    .await
}

/// What refused a file the journal settled itself, by the check its
/// reason came from: a step before any byte was written checks the archive
/// folder below the registered root; a copy written but never verified is
/// the unverified copy; the original, the archive name and any later step
/// are the file.
pub(super) fn journal_refusal(item: &StorageItem) -> ArchiveRefused {
    let code = item.reason.as_ref().map(|reason| reason.code);
    let unverified = matches!(item.outcome, Some(ItemOutcome::Blocked | ItemOutcome::Uncertain));
    match code {
        Some(ReasonCode::DestinationChanged | ReasonCode::WriteFailed)
            if item.written.is_none() =>
        {
            Folder
        }
        Some(
            ReasonCode::DestinationChanged
            | ReasonCode::DestinationMismatch
            | ReasonCode::WriteFailed,
        ) if unverified => UnverifiedCopy,
        _ => File,
    }
}

/// Why a review with no selectable session is empty, in
/// [`ArchiveEmptyReason`]'s order.
pub(super) fn empty_reason(
    offers: &[ArchiveSessionOffer],
    destination_refused: bool,
) -> ArchiveEmptyReason {
    let with_files: Vec<&ArchiveSessionOffer> =
        offers.iter().filter(|offer| !offer.files.is_empty()).collect();
    if offers.is_empty() {
        ArchiveEmptyReason::NoSessions
    } else if with_files.is_empty() {
        ArchiveEmptyReason::NoFiles
    } else if destination_refused {
        ArchiveEmptyReason::DestinationRefused
    } else {
        let kept = with_files.iter().filter(|offer| !offer.kept_by.is_empty()).count();
        let held = with_files.len() - kept;
        ArchiveEmptyReason::NoneMovable {
            kept: u32::try_from(kept).unwrap_or(u32::MAX),
            held: u32::try_from(held).unwrap_or(u32::MAX),
        }
    }
}

/// `path` below `location`'s root.
pub(super) fn absolute(
    locations: &BTreeMap<Uuid, Location>,
    location: Uuid,
    path: &NativePath,
) -> Option<PathBuf> {
    Some(locations.get(&location)?.path.to_path_buf().ok()?.join(path.relative_path().ok()?))
}

/// A kept-View link's absolute path: `<Project>/View/<entry>`.
pub(super) fn absolute_link(record: &KeptLinkRecord) -> Option<NativePath> {
    let project = project_folder(record.parent.as_ref(), &record.project_name).ok()??;
    Some(NativePath::from_path(
        &project.join(VIEW_FOLDER).join(record.entry.path.relative_path().ok()?),
    ))
}

/// The destination as an archive review reads it, without writing.
pub(super) struct DestinationProbe {
    pub(super) identity_matches: Option<bool>,
    pub(super) free_bytes: Option<u64>,
    pub(super) writability: Writability,
}

/// Probe `location` (STO-FR-06/07) and name its own refusal: offline, not
/// the registered folder on the registered volume, or not writable.
pub(super) fn probe_destination(location: &Location) -> (DestinationProbe, Option<ItemReason>) {
    let offline = || {
        ItemReason::new(
            ReasonCode::WriteFailed,
            format!("location '{}' is not online and writable", location.name),
        )
    };
    let unprobed = |identity_matches, detail: &str| DestinationProbe {
        identity_matches,
        free_bytes: None,
        writability: Writability::Unknown { detail: detail.to_owned() },
    };
    if location.availability != Availability::Available {
        return (unprobed(None, "not online"), Some(offline()));
    }
    if let Err(refusal) = inventory::check_location_root(location) {
        let identity = matches!(refusal, RootRefusal::Mismatch(_)).then_some(false);
        return (unprobed(identity, "not checked"), Some(root_reason(location, refusal)));
    }
    let Ok(root) = location.path.to_path_buf() else {
        return (unprobed(Some(true), "not checked"), Some(offline()));
    };
    let writability = writability(&root);
    let refusal = match &writability {
        Writability::Writable => None,
        Writability::NotWritable { detail } | Writability::Unknown { detail } => {
            Some(ItemReason::new(
                ReasonCode::WriteFailed,
                format!("location '{}' is not writable: {detail}", location.name),
            ))
        }
    };
    let probe = DestinationProbe {
        identity_matches: Some(true),
        free_bytes: fs4::available_space(&root).ok(),
        writability,
    };
    (probe, refusal)
}

/// Refuse `location` unless its root is still the registered folder on the
/// registered volume (STO-FR-06/07): a folder replaced or remounted at the
/// same path receives nothing.
pub(super) fn root_refusal(location: &Location) -> Result<(), ItemReason> {
    inventory::check_location_root(location).map_err(|refusal| root_reason(location, refusal))
}

pub(super) fn root_reason(location: &Location, refusal: RootRefusal) -> ItemReason {
    match refusal {
        RootRefusal::Mismatch(error) => {
            tracing::info!(location = %location.id, %error, "archive: destination root is not the registered folder");
            ItemReason::new(
                ReasonCode::DestinationChanged,
                format!(
                    "location '{}' is no longer the folder it was registered as; nothing is \
                     written to it",
                    location.name
                ),
            )
        }
        RootRefusal::Unobserved(error) => {
            tracing::warn!(location = %location.id, %error, "archive: destination root could not be checked");
            ItemReason::new(
                ReasonCode::WriteFailed,
                format!("location '{}' is not online", location.name),
            )
        }
    }
}

/// [`root_refusal`] off the async runtime, immediately before an archive
/// writes below the destination or moves a record or link to it.
pub(super) async fn destination_root(
    location: &Location,
) -> Result<Result<(), ItemReason>, LibraryError> {
    let location = location.clone();
    blocking(move || Ok(root_refusal(&location))).await
}

/// The archive copy's observation with its digest, hashed again once its path
/// is checked to hold the copy the journal wrote (STO-FR-07): a copy that is
/// no longer that file, or was rewritten since its verification, even in
/// place, is refused.
pub(super) async fn verified_copy(
    item: &StorageItem,
    destination: &Path,
) -> Result<Result<ObservationFingerprint, ItemReason>, LibraryError> {
    let changed = ItemReason::new(
        ReasonCode::DestinationChanged,
        format!("{} changed after it was verified; the original stays", destination.display()),
    );
    let (Some(written), Some(sha256), Some(target)) =
        (item.written.clone(), item.source.sha256.clone(), item.destination.clone())
    else {
        return Ok(Err(changed));
    };
    let (source, path) = (item.source.clone(), destination.to_path_buf());
    blocking(move || {
        let observe = || {
            inventory::probe_fingerprint(&path)
                .ok()
                .filter(|observed| same_identity(&observed.identity, &written.identity))
        };
        let Some(before) = observe() else { return Ok(Err(changed)) };
        if let Err(reason) = transfer::verify(&source, &target, &written) {
            return Ok(Err(reason));
        }
        // Unchanged across the re-read: the digest is of these bytes.
        Ok(match observe() {
            Some(after) if after == before => {
                Ok(ObservationFingerprint { content_sha256: Some(sha256), ..after })
            }
            _ => Err(changed),
        })
    })
    .await
}

/// Rebuild the link at `link`, recorded with `identity` and reading
/// `from`, to read `to` (STO-FR-06, D-W111). A new link is made at `staged`
/// beside it and takes its place: by an atomic exchange on macOS and Linux,
/// and on Windows by moving the old link aside and installing the new one
/// under its name, neither rename ever replacing an entry. The old entry,
/// proven by a no-follow check to be the recorded link, is then deleted,
/// since a link holds no data; anything else found at the path is put back
/// untouched. A link already reading `to` is this archive's own after a
/// stop. Junctions are never made.
pub(super) fn repoint_link(
    link: &Path,
    identity: &FileIdentity,
    from: &Path,
    to: &Path,
    staged: &Path,
) -> Result<FileIdentity, ItemReason> {
    let repoint = Repoint::new(link, identity, from, to, staged);
    #[cfg(unix)]
    let swap = Repoint::exchange;
    #[cfg(not(unix))]
    let swap = Repoint::move_aside;
    repoint.run(swap)
}

/// One kept-View link [`repoint_link`] rebuilds.
pub(super) struct Repoint<'a> {
    pub(super) link: &'a Path,
    pub(super) identity: &'a FileIdentity,
    pub(super) from: &'a Path,
    pub(super) to: &'a Path,
    pub(super) staged: &'a Path,
    /// Where the old link waits while the new one takes its name.
    pub(super) aside: PathBuf,
}

impl<'a> Repoint<'a> {
    pub(super) fn new(
        link: &'a Path,
        identity: &'a FileIdentity,
        from: &'a Path,
        to: &'a Path,
        staged: &'a Path,
    ) -> Self {
        let mut aside = staged.as_os_str().to_owned();
        aside.push(".old");
        Self { link, identity, from, to, staged, aside: PathBuf::from(aside) }
    }

    /// Check the link, stage its replacement and `swap` it in place.
    pub(super) fn run(
        &self,
        swap: impl Fn(&Self) -> Result<(), ItemReason>,
    ) -> Result<FileIdentity, ItemReason> {
        self.settle_leftovers()?;
        if self.reads_to(self.link) {
            return link_identity(self.link);
        }
        let current = observe_entry(self.link).map_err(|error| write_failed(self.link, &error))?;
        if !self.recorded(&current) {
            return Err(self.changed());
        }
        fs_pathsafe::create_symlink(self.to, self.staged)
            .map_err(|error| write_failed(self.staged, &error))?;
        swap(self)?;
        link_identity(self.link)
    }

    /// What a stop left beside the link. The old link, after the new one
    /// took its name, is deleted; while the name is still free it is put
    /// back. A new link not yet in place is removed.
    pub(super) fn settle_leftovers(&self) -> Result<(), ItemReason> {
        for old in [self.staged, self.aside.as_path()] {
            if !self.recorded_at(old) {
                continue;
            }
            if vacant(self.link) {
                transfer::rename_noreplace(old, self.link)
                    .map_err(|error| write_failed(self.link, &error))?;
            } else if self.reads_to(self.link) {
                let _ = fs::remove_file(old);
            }
        }
        self.discard();
        Ok(())
    }

    /// Exchange the staged link with the link atomically, then delete the
    /// old one once it proves to be the recorded link.
    #[cfg(unix)]
    pub(super) fn exchange(&self) -> Result<(), ItemReason> {
        use rustix::fs::{renameat_with, RenameFlags, CWD};

        let exchange = || renameat_with(CWD, self.staged, CWD, self.link, RenameFlags::EXCHANGE);
        if let Err(error) = exchange() {
            self.discard();
            return Err(ItemReason::new(
                ReasonCode::WriteFailed,
                format!("{} cannot be exchanged: {error}", self.link.display()),
            ));
        }
        if !self.recorded_at(self.staged) {
            if exchange().is_ok() {
                self.discard();
                return Err(self.changed());
            }
            return Err(self.stranded(self.staged));
        }
        fs::remove_file(self.staged).map_err(|error| write_failed(self.staged, &error))
    }

    /// Move the link aside, install the staged link under its name, then
    /// delete the old one, which proved to be the recorded link once aside.
    /// Windows has no exchange, so this swap is not atomic: between its two
    /// renames the link's name is free. Neither rename replaces an entry
    /// ([`transfer::rename_noreplace`]), so a name taken in between fails
    /// the install, the old link goes back and nothing is lost; a stop in
    /// between leaves the old link aside, which the next run puts back
    /// before it checks the link again ([`Self::settle_leftovers`]).
    #[cfg(any(not(unix), test))]
    pub(super) fn move_aside(&self) -> Result<(), ItemReason> {
        if let Err(error) = transfer::rename_noreplace(self.link, &self.aside) {
            self.discard();
            return Err(write_failed(self.link, &error));
        }
        let put_back = || transfer::rename_noreplace(&self.aside, self.link).is_ok();
        if !self.recorded_at(&self.aside) {
            if put_back() {
                self.discard();
                return Err(self.changed());
            }
            return Err(self.stranded(&self.aside));
        }
        if let Err(error) = transfer::rename_noreplace(self.staged, self.link) {
            if put_back() {
                self.discard();
                return Err(write_failed(self.link, &error));
            }
            return Err(self.stranded(&self.aside));
        }
        fs::remove_file(&self.aside).map_err(|error| write_failed(&self.aside, &error))
    }

    /// Whether `evidence` is the recorded link: a link reading `from` with
    /// the recorded identity.
    pub(super) fn recorded(&self, evidence: &EntryEvidence) -> bool {
        link_reads(evidence, self.from)
            && same_identity(&evidence.fingerprint.identity, self.identity)
    }

    /// Whether `path` holds the recorded link, by a no-follow check.
    pub(super) fn recorded_at(&self, path: &Path) -> bool {
        observe_entry(path).is_ok_and(|evidence| self.recorded(&evidence))
    }

    /// Whether `path` is a link reading the archive copy.
    pub(super) fn reads_to(&self, path: &Path) -> bool {
        fs::read_link(path).is_ok_and(|target| fs_pathsafe::link_reads(&target, self.to))
    }

    /// Remove the staged link while it is still a link reading `to`.
    pub(super) fn discard(&self) {
        if self.reads_to(self.staged) {
            let _ = fs::remove_file(self.staged);
        }
    }

    pub(super) fn changed(&self) -> ItemReason {
        ItemReason::new(
            ReasonCode::DestinationChanged,
            format!("{} changed outside PlateVault; it and its original stay", self.link.display()),
        )
    }

    pub(super) fn stranded(&self, at: &Path) -> ItemReason {
        ItemReason::new(
            ReasonCode::Interrupted,
            format!(
                "{} could not be put back; the entry that was there is at {}",
                self.link.display(),
                at.display()
            ),
        )
    }
}

pub(super) fn write_failed(path: &Path, error: &impl std::fmt::Display) -> ItemReason {
    ItemReason::new(ReasonCode::WriteFailed, format!("{}: {error}", path.display()))
}

/// The no-follow identity of the link at `path`.
pub(super) fn link_identity(path: &Path) -> Result<FileIdentity, ItemReason> {
    observe_entry(path)
        .map(|now| now.fingerprint.identity)
        .map_err(|error| write_failed(path, &error))
}

/// Whether nothing is at `path`.
pub(super) fn vacant(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}
