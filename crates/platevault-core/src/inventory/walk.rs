// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) enum Halt {
    Canceled,
    RootLost(ScanIssue),
    Callback(LibraryError),
    Failed(LibraryError),
}

pub(super) struct Walk<'a, F> {
    pub(super) location: &'a Location,
    pub(super) root: &'a Path,
    pub(super) root_stamp: Stamp,
    pub(super) volume: &'a VolumeIdentity,
    pub(super) batch_size: usize,
    pub(super) canceled: &'a AtomicBool,
    pub(super) progress: &'a mut F,
    pub(super) pending: ScanBatch,
    pub(super) totals: ScanProgress,
    pub(super) files: Vec<ScanFile>,
    pub(super) issues: Vec<ScanIssue>,
    pub(super) incomplete: Vec<NativePath>,
}

impl<F: FnMut(ScanBatch) -> Result<(), LibraryError>> Walk<'_, F> {
    pub(super) fn run(&mut self, scope: &Rc<Folder>) -> Result<(), Halt> {
        let mut stack = vec![Rc::clone(scope)];
        while let Some(directory) = stack.pop() {
            self.check_canceled()?;
            let is_scope = Rc::ptr_eq(&directory, scope);
            let Some(names) = self.list(&directory, is_scope)? else {
                continue;
            };
            let mut children = Vec::new();
            for name in names {
                self.check_canceled()?;
                self.visit(&directory, &name, &mut children)?;
            }
            // The queued folders were reached by path through `directory`: they
            // belong to it only while it is still the folder that was listed.
            if !children.is_empty() && self.parent_changed(&directory) {
                children.clear();
            }
            stack.extend(children.into_iter().rev());
        }
        // Full remount-stable revalidation plus same-session continuity guard
        // the final batch and the completeness claim.
        if let Err(error) = identity::observe(self.root, &OsVolumes)
            .and_then(|observed| identity::compare(self.location, &observed, self.root))
        {
            return Err(Halt::RootLost(root_issue(&error)));
        }
        if self.pending.files.is_empty() && self.pending.issues.is_empty() {
            return self.check_root();
        }
        self.flush()
    }

    pub(super) fn check_canceled(&self) -> Result<(), Halt> {
        if self.canceled.load(Ordering::Acquire) {
            return Err(Halt::Canceled);
        }
        Ok(())
    }

    /// Sorted entry names of a directory, or `None` when it was excluded.
    ///
    /// A failure at the scan scope itself ends the scan with an error; below
    /// it, the directory becomes an issue and an incomplete scope.
    pub(super) fn list(
        &mut self,
        folder: &Folder,
        is_scope: bool,
    ) -> Result<Option<Vec<OsString>>, Halt> {
        let mut names = Vec::new();
        let failure = if still_folder(&folder.path, &folder.stamp) {
            match fs::read_dir(&folder.path) {
                Ok(entries) => {
                    let mut interrupted = None;
                    for entry in entries {
                        match entry {
                            Ok(entry) => names.push(entry.file_name()),
                            Err(error) => {
                                interrupted = Some(error);
                                break;
                            }
                        }
                    }
                    // A listing taken from a folder replaced mid-read is not
                    // evidence of its contents.
                    if still_folder(&folder.path, &folder.stamp) {
                        interrupted.map(|error| {
                            (folder, ListingFailure::io("listing interrupted", &error, true))
                        })
                    } else {
                        Some((folder, ListingFailure::changed()))
                    }
                }
                Err(error) => Some((folder, ListingFailure::io("unreadable", &error, false))),
            }
        } else {
            Some((folder, ListingFailure::changed()))
        };
        let Some((at, failure)) = failure else {
            self.totals.complete_directories += 1;
            names.sort();
            return Ok(Some(names));
        };
        if is_scope {
            return Err(Halt::Failed(locate(
                identity::scoped(failure.error, &at.path),
                self.location,
            )));
        }
        self.totals.unreadable += 1;
        self.exclude_folder(at, failure.reason, failure.availability);
        // Entries read before an interruption are still observations; their
        // subtree is already excluded from absence reconciliation.
        if failure.keep_names {
            names.sort();
            return Ok(Some(names));
        }
        Ok(None)
    }

    pub(super) fn visit(
        &mut self,
        parent: &Folder,
        name: &OsStr,
        children: &mut Vec<Rc<Folder>>,
    ) -> Result<(), Halt> {
        let relative = parent.relative.join(name);
        let path = parent.path.join(name);
        match fs::symlink_metadata(&path) {
            Err(error) => {
                self.totals.unreadable += 1;
                self.exclude(
                    &relative,
                    format!("entry unreadable: {error}"),
                    io_availability(&error),
                );
            }
            Ok(meta) => match kind(&meta, &relative, &self.root_stamp) {
                Kind::Link => self.exclude(
                    &relative,
                    "link or junction not followed".into(),
                    Availability::Unreadable,
                ),
                Kind::Folder(stamp) => children.push(Rc::new(Folder {
                    relative,
                    path,
                    stamp,
                    excluded: Cell::new(false),
                })),
                Kind::ForeignVolume => self.exclude(
                    &relative,
                    "a different volume is mounted here; not traversed".into(),
                    Availability::IdentityConflict,
                ),
                Kind::File(format) => {
                    self.totals.discovered += 1;
                    match format {
                        ImageFormat::Fits => {
                            self.read(parent, &relative, &path, &meta, format, &FitsExtractor);
                        }
                        ImageFormat::Xisf => {
                            self.read(parent, &relative, &path, &meta, format, &XisfExtractor);
                        }
                        ImageFormat::Unsupported => self.totals.unsupported += 1,
                    }
                }
            },
        }
        if self.pending.files.len() + self.pending.issues.len() >= self.batch_size {
            self.flush()?;
        }
        Ok(())
    }

    pub(super) fn read(
        &mut self,
        parent: &Folder,
        relative: &Path,
        path: &Path,
        before: &Metadata,
        format: ImageFormat,
        extractor: &dyn MetadataExtractor,
    ) {
        // The adapters open by path: never open one through a folder that is
        // no longer the one its name was listed from.
        if self.parent_changed(parent) {
            return;
        }
        // Every header the adapters cannot turn into metadata is one per-file
        // issue with Unreadable availability: the catalog records it, keeps the
        // file out of absence reconciliation and commits its readable siblings.
        let raw = match extractor.extract(path) {
            Ok(Some(raw)) => raw,
            Ok(None) => {
                self.totals.unreadable += 1;
                self.exclude(
                    relative,
                    "metadata unreadable: the adapter declined the file".into(),
                    Availability::Unreadable,
                );
                return;
            }
            Err(MetadataExtractError::Io { msg, .. }) => {
                self.totals.unreadable += 1;
                self.exclude(
                    relative,
                    format!("header unreadable: {msg}"),
                    Availability::Unreadable,
                );
                return;
            }
            Err(MetadataExtractError::Parse { msg, .. }) => {
                self.totals.unreadable += 1;
                self.exclude(
                    relative,
                    format!("metadata unreadable: {msg}"),
                    Availability::Unreadable,
                );
                return;
            }
        };
        // The adapters open by path; the header only counts if the entry is
        // still the regular file observed before the read.
        let after = fs::symlink_metadata(path);
        let unchanged = after.as_ref().is_ok_and(|after| {
            !fs_pathsafe::is_link_or_junction_metadata(after)
                && after.is_file()
                && identity::stamp(after) == identity::stamp(before)
                && after.len() == before.len()
                && after.modified().ok() == before.modified().ok()
        });
        let modified_ns = before.modified().ok().and_then(nanos_since_epoch);
        let Some(modified_ns) = modified_ns.filter(|_| unchanged) else {
            self.totals.unreadable += 1;
            let reason = if unchanged {
                "modification time unavailable"
            } else {
                "file changed while its header was read"
            };
            self.exclude(relative, reason.into(), Availability::Unreadable);
            return;
        };
        let file_id = match identity::file_id(path, before, self.volume) {
            Ok(file_id) => file_id,
            Err(error) => {
                self.totals.unreadable += 1;
                self.exclude(
                    relative,
                    format!("file ID unreadable: {error}"),
                    Availability::Unreadable,
                );
                return;
            }
        };
        // The header and file ID were read by path: they describe an entry of
        // the listed folder only if it is still the folder recorded.
        if self.parent_changed(parent) {
            return;
        }
        self.totals.metadata_read += 1;
        self.pending.files.push(ScanFile {
            relative_path: NativePath::from_path(relative),
            fingerprint: fingerprint(file_id, before, self.volume, modified_ns),
            format,
            metadata: CaptureMetadata::from(&raw),
        });
    }

    /// Record an issue and exclude its subtree from absence reconciliation.
    pub(super) fn exclude(&mut self, relative: &Path, reason: String, availability: Availability) {
        let relative_path = NativePath::from_path(relative);
        self.incomplete.push(relative_path.clone());
        self.pending.issues.push(ScanIssue { relative_path, reason, availability });
    }

    /// Exclude a folder once; later failures below it are already uncertain.
    pub(super) fn exclude_folder(
        &mut self,
        folder: &Folder,
        reason: String,
        availability: Availability,
    ) {
        if !folder.excluded.replace(true) {
            self.exclude(&folder.relative, reason, availability);
        }
    }

    /// Refuse an entry when `parent` is no longer the folder the walk
    /// recorded: the entry counts as unreadable and the folder becomes an
    /// incomplete scope.
    pub(super) fn parent_changed(&mut self, parent: &Folder) -> bool {
        if still_folder(&parent.path, &parent.stamp) {
            return false;
        }
        self.totals.unreadable += 1;
        let failure = ListingFailure::changed();
        self.exclude_folder(parent, failure.reason, failure.availability);
        true
    }

    /// Deliver the pending batch once cancellation and root continuity pass.
    pub(super) fn flush(&mut self) -> Result<(), Halt> {
        self.check_canceled()?;
        self.check_root()?;
        let batch = ScanBatch {
            files: std::mem::take(&mut self.pending.files),
            issues: std::mem::take(&mut self.pending.issues),
            progress: self.totals.clone(),
        };
        self.files.extend(batch.files.iter().cloned());
        self.issues.extend(batch.issues.iter().cloned());
        (self.progress)(batch).map_err(Halt::Callback)
    }

    /// Same-session continuity of the root validated at the start.
    pub(super) fn check_root(&self) -> Result<(), Halt> {
        let root = NativePath::from_path(Path::new(""));
        match fs::symlink_metadata(self.root) {
            Err(error) => Err(Halt::RootLost(ScanIssue {
                relative_path: root,
                reason: format!("location root became unavailable during the scan: {error}"),
                availability: Availability::Offline,
            })),
            Ok(meta)
                if fs_pathsafe::is_link_or_junction_metadata(&meta)
                    || !meta.is_dir()
                    || identity::stamp(&meta) != self.root_stamp =>
            {
                // An unmounted share leaves its mount point folder behind on a
                // local volume: the share is offline, not replaced (LIB-FR-19).
                let unmounted = meta.is_dir()
                    && !fs_pathsafe::is_link_or_junction_metadata(&meta)
                    && self.location.volume_kind == VolumeKind::Network
                    && identity::observe(self.root, &OsVolumes).is_ok_and(|observed| {
                        identity::share_unmounted(self.location.volume_kind, observed.kind)
                    });
                Err(Halt::RootLost(if unmounted {
                    ScanIssue {
                        relative_path: root,
                        reason: format!("{} during the scan", identity::SHARE_UNMOUNTED),
                        availability: Availability::Offline,
                    }
                } else {
                    ScanIssue {
                        relative_path: root,
                        reason: "location root was replaced during the scan".into(),
                        availability: Availability::IdentityConflict,
                    }
                }))
            }
            Ok(_) => Ok(()),
        }
    }
}
