// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// An online Captures location being counted.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags: two kinds of pending work, the two halves of a known count, an unreadable catalog, and a released volume"
)]
pub(super) struct Watched {
    pub(super) location: Location,
    pub(super) root: PathBuf,
    /// `root` and, where the OS reports events under the canonical path
    /// (macOS), that path.
    pub(super) prefixes: Vec<PathBuf>,
    pub(super) stamp: RootStamp,
    pub(super) live: Option<Live>,
    /// The paths whose file the catalog holds in the location, by identity.
    /// Each path is kept so that it is looked up again once the catalog no
    /// longer holds it ([`Watched::know`]).
    pub(super) known: HashMap<PathIdentity, NativePath>,
    /// The paths of the location's Missing and Trashed records, and the
    /// paths an archive's record left while its original waits there to be
    /// retired, by identity, each with the size and modification time its
    /// file had when last observed: a frame there is that file, held, only
    /// while it still has them. Each path is kept so that it is looked up
    /// again once the catalog no longer records it ([`Watched::know`]).
    pub(super) vacated: HashMap<PathIdentity, (NativePath, SizeAndTime)>,
    /// The new files: identity to relative path.
    pub(super) new: HashMap<PathIdentity, PathBuf>,
    pub(super) walk: Option<Walk>,
    /// The folders the last walk could not list, relative to the root: a
    /// sweep walks again once one of them can be listed.
    pub(super) unlisted: Vec<PathBuf>,
    /// Restart the watcher and walk again once the walk in flight ends.
    pub(super) rescan: bool,
    /// Read the catalog's paths again once no walk is in flight: at the
    /// next debounce tick, or once the walk in flight ends, and at every
    /// debounce tick while the catalog cannot be read.
    pub(super) recount: bool,
    /// The last read of the catalog's paths failed, and was logged.
    pub(super) unreadable: bool,
    /// A walk finished.
    pub(super) listed: bool,
    /// The catalog's paths were read: with `listed`, the count is known.
    pub(super) cataloged: bool,
    /// Its volume is being removed ([`CaptureWatch::release`]): it holds no
    /// watcher or walk, and nothing touches its root.
    pub(super) released: bool,
    /// Where the location moved (reselected or remapped) while it was
    /// released ([`Run::moved_in_removal`]), or before
    /// ([`Run::moved_before_release`]).
    pub(super) moved: Option<Moved>,
    /// Set when a release of its root arrived while it was offline
    /// ([`Run::held_offline`]): it is followed only to hold that release,
    /// and goes offline again once the removal is decided, or waited for
    /// [`Settings::removal_wait`], unless it moved meanwhile.
    pub(super) held_offline: Option<HeldOffline>,
}

/// A release held for a location that was offline ([`Watched::held_offline`]).
pub(super) struct HeldOffline {
    pub(super) since: Instant,
    /// How it was offline, restored once the hold ends with no root change.
    pub(super) before: Offline,
}

/// The record of a released location at the root it moved to, and when it
/// moved.
pub(super) struct Moved {
    pub(super) to: Location,
    pub(super) since: Instant,
    /// The root named ([`CaptureWatch::subscribe_roots`]) in place of the
    /// location's own until the removal is decided: the root it moved to, as
    /// named when the release arrived, when the move was applied first and
    /// its own root was no longer named by then ([`Run::moved_before_release`]).
    /// The shell then still holds that root's registration, which brings
    /// the removal's outcome, and naming the old root again would have it
    /// register a fresh handle on the volume being removed.
    pub(super) in_place: Option<WatchedRoot>,
}

/// Where a location was followed before discovery let go of it there, while
/// it stays listed: it moved (reselected or remapped), went offline, or moved
/// on from a removal. The removal of that root's volume may still be
/// requested once the location follows another root
/// ([`Run::moved_before_release`]).
pub(super) struct Left {
    pub(super) location: Location,
    pub(super) root: PathBuf,
    pub(super) prefixes: Vec<PathBuf>,
    pub(super) stamp: RootStamp,
}

/// Every root each listed location was let go of at ([`Left`]), once per
/// root, so a release of any root the shell may still hold a registration
/// on finds the location, whichever root it follows now. A location returns
/// to few roots, so each list stays short.
#[derive(Default)]
pub(super) struct Departures(HashMap<Uuid, Vec<Left>>);

impl Departures {
    /// Remember where `watched`, which discovery let go of, was followed,
    /// in place of an earlier record at that root.
    pub(super) fn record(&mut self, watched: Watched) {
        let Watched { location, root, prefixes, stamp, .. } = watched;
        let left = self.0.entry(location.id).or_default();
        left.retain(|left| left.root != root);
        left.push(Left { location, root, prefixes, stamp });
    }

    /// Take where `id` was followed at `root`.
    pub(super) fn take(&mut self, id: Uuid, root: &Path) -> Option<Left> {
        let left = self.0.get_mut(&id)?;
        let at = left.iter().position(|left| left.root == root)?;
        Some(left.swap_remove(at))
    }

    /// Forget the locations no longer listed.
    pub(super) fn retain(&mut self, listed: impl Fn(&Uuid) -> bool) {
        self.0.retain(|id, _| listed(id));
    }
}

impl Watched {
    /// `location` at `root`, whose stamp is `stamp`, before its watcher and
    /// first walk start.
    pub(super) fn new(
        location: Location,
        root: PathBuf,
        prefixes: Vec<PathBuf>,
        stamp: RootStamp,
    ) -> Self {
        Self {
            location,
            root,
            prefixes,
            stamp,
            live: None,
            known: HashMap::new(),
            vacated: HashMap::new(),
            new: HashMap::new(),
            walk: None,
            unlisted: Vec::new(),
            rescan: false,
            recount: false,
            unreadable: false,
            listed: false,
            cataloged: false,
            released: false,
            moved: None,
            held_offline: None,
        }
    }

    pub(super) fn identity(&self, relative: &Path) -> PathIdentity {
        NativePath::from_path(relative).identity_on(&self.location.identity.volume)
    }

    pub(super) fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        self.prefixes.iter().find_map(|prefix| path.strip_prefix(prefix).ok())
    }

    /// Its own root, as [`CaptureWatch::subscribe_roots`] names it.
    pub(super) fn named(&self) -> WatchedRoot {
        WatchedRoot {
            location_id: self.location.id,
            root: self.root.clone(),
            volume_kind: self.location.volume_kind,
            folder: self.stamp.folder(),
        }
    }

    /// The root it names ([`CaptureWatch::subscribe_roots`]): its own, or
    /// the one named in its place while a removal is pending
    /// ([`Moved::in_place`]).
    pub(super) fn names(&self) -> WatchedRoot {
        self.moved.as_ref().and_then(|moved| moved.in_place.clone()).unwrap_or_else(|| self.named())
    }

    /// Whether the outcome of a removal of `root`'s volume is about this
    /// location: `root` is its own, or the one named in its place.
    pub(super) fn awaits(&self, root: &Path) -> bool {
        self.root == root
            || self
                .moved
                .as_ref()
                .and_then(|moved| moved.in_place.as_ref())
                .is_some_and(|in_place| in_place.root == root)
    }

    /// Take the catalog's paths a walk read. When only the catalog failed, the
    /// location stays online, counted against the paths the catalog held when
    /// last read, and the catalog is read again.
    pub(super) fn known_from(&mut self, known: Result<Vec<RecordedPath>, LibraryError>) {
        match known {
            // The walk's listing judges every path again.
            Ok(known) => {
                self.know(known);
            }
            Err(error) => {
                if !self.unreadable {
                    tracing::warn!(location = %self.location.id, %error, "new captures: indexed paths unreadable; read again at the next tick");
                }
                self.unreadable = true;
                self.recount = true;
            }
        }
    }

    /// Take the paths the catalog records, and return those whose file it
    /// held when last read and no longer holds, and that may now hold a frame
    /// it took for its own: a path it held recorded Missing or Trashed since
    /// or no longer recorded there, as when an archive moved the record, and
    /// a vacated path it no longer records at all, as when an archive kept
    /// the original its record left. A frame counted at the path of a Missing
    /// or Trashed record keeps the judgement made when it was found: such a
    /// record keeps the size and time it last observed while its file is
    /// gone, and a change of the frame raises an event that judges it again.
    pub(super) fn know(&mut self, recorded: Vec<RecordedPath>) -> HashSet<PathBuf> {
        let volume = &self.location.identity.volume;
        let mut known = HashMap::with_capacity(recorded.len());
        let mut vacated = HashMap::new();
        for record in recorded {
            let key = record.path.identity_on(volume);
            match record.vacated {
                Some(file) => {
                    vacated.insert(key, (record.path, file));
                }
                None => {
                    known.insert(key, record.path);
                }
            }
        }
        let held = std::mem::replace(&mut self.known, known);
        let was_vacated = std::mem::replace(&mut self.vacated, vacated);
        let known = &self.known;
        self.new.retain(|key, _| !known.contains_key(key));
        self.cataloged = true;
        self.unreadable = false;
        let left_known = held.into_iter().filter(|(key, _)| !self.known.contains_key(key));
        let left_vacated = was_vacated
            .into_iter()
            .filter(|(key, _)| !self.known.contains_key(key) && !self.vacated.contains_key(key))
            .map(|(key, (path, _))| (key, path));
        left_known.chain(left_vacated).filter_map(|(_, path)| path.to_path_buf().ok()).collect()
    }

    /// Whether the frame at the path whose identity is `key`, whose size and
    /// time are `file`, is a file the catalog holds: the catalog holds a file
    /// at that path, or the path's record left it and `file` is that file.
    pub(super) fn holds(&self, key: &PathIdentity, file: Option<SizeAndTime>) -> bool {
        self.known.contains_key(key)
            || file.is_some_and(|file| self.vacated.get(key).map(|(_, held)| held) == Some(&file))
    }

    /// Whether the catalog, as last read, reports the path `relative`
    /// vacated: a Missing or Trashed record's, or one an archive's record left.
    pub(super) fn vacated_at(&self, relative: &Path) -> bool {
        self.vacated.contains_key(&self.identity(relative))
    }

    /// Replace the count with a finished walk's, against the catalog's paths
    /// as last read.
    ///
    /// A folder the walk entered that the watcher did not find as it
    /// started was created while it registered, and nothing watches it: the
    /// watcher is restarted. Every walk starts once its watcher is
    /// registered, so this misses no folder. One created before its parent's
    /// watch was registered is already there when the walk lists the parent,
    /// and the parent's watch reports one created after it. So is the
    /// watcher restarted for a folder the OS refused to watch and that did
    /// not open as it started, once the walk lists it in full: it may be
    /// watched now, and until then it holds files no event reports.
    pub(super) fn counted_from(&mut self, listing: Listing) {
        if let Some(live) = &self.live {
            self.rescan |= listing.folders.iter().any(|folder| {
                !live.folders.contains(folder)
                    || (live.unlisted.contains(folder) && !listing.unlisted.contains(folder))
            });
        }
        self.unlisted = listing.unlisted;
        let volume = &self.location.identity.volume;
        let new = listing
            .frames
            .into_iter()
            .filter_map(|frame| {
                let key = frame.path.identity_on(volume);
                if self.holds(&key, frame.file) {
                    return None;
                }
                frame.path.to_path_buf().ok().map(|path| (key, path))
            })
            .collect();
        self.new = new;
        self.listed = true;
    }

    /// Take the events the live watcher queued, marking a rescan for an OS
    /// watcher error, a lost-events notice, a new folder or a full channel.
    /// Returns whether an event named the root, and the paths below it that
    /// events named, once each; a walk in flight also keeps those to check
    /// again after it. Touches no file system.
    ///
    /// Each path is rebuilt from its components, as a walk builds the paths
    /// it counts: a name's identity is its native spelling
    /// ([`Watched::identity`]), and a path `Path` holds equal can be spelled
    /// apart (`/` for `\` on Windows, a `.` step), which would make a second
    /// name of one the count holds.
    pub(super) fn take_events(&mut self) -> (bool, HashSet<PathBuf>) {
        let mut root_touched = false;
        let mut touched = HashSet::new();
        let Some(live) = self.live.as_mut() else {
            return (root_touched, touched);
        };
        let mut rescan = live.guard.overflow_flag.swap(false, Ordering::AcqRel);
        let mut named = HashSet::new();
        while let Ok(event) = live.events.try_recv() {
            if event.kind == ArtifactEventKind::NeedsRescan {
                rescan = true;
            } else {
                named.insert(event.path.into_std_path_buf());
            }
        }
        self.rescan |= rescan;
        for path in named {
            let Some(relative) =
                self.relative(&path).map(|relative| relative.components().collect::<PathBuf>())
            else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                root_touched = true;
                continue;
            }
            if let Some(walk) = self.walk.as_mut() {
                walk.touched.insert(relative.clone());
            }
            touched.insert(relative);
        }
        (root_touched, touched)
    }

    /// Bring the count up to date for one path a live event named, from the
    /// entry found there now and, for a frame at the path of a Missing or
    /// Trashed record, its size and time (`file`). An entry that could not
    /// be observed keeps what was counted at and below it, and the location
    /// is walked again, which finds what is there.
    ///
    /// A folder the watcher watches that is no longer a folder at its path
    /// (removed, or renamed away, out of the location as well) restarts the
    /// watcher ([`TreeWatch::folders`]): `ReadDirectoryChangesW` watches a
    /// folder, not its path, so its handle would follow one moved out of the
    /// location, and the watched folders would name one that is gone. Only a
    /// watched folder's path does this; a file renamed or removed never
    /// restarts the watcher.
    pub(super) fn recheck(&mut self, relative: &Path, entry: Entry, file: Option<SizeAndTime>) {
        if matches!(entry, Entry::Frame | Entry::Other)
            && self.live.as_ref().is_some_and(|live| live.folders.contains(relative))
        {
            self.rescan = true;
        }
        let key = self.identity(relative);
        match entry {
            Entry::Frame => {
                // A folder may have stood here, moved out with its files
                // counted below it: such a move does not reliably report
                // their removal.
                if !self.new.contains_key(&key) {
                    self.forget_below(relative);
                }
                // A vacated record's file put back in place of another.
                if self.holds(&key, file) {
                    self.new.remove(&key);
                } else {
                    self.new.insert(key, relative.to_path_buf());
                }
            }
            // A folder's own change; folders that appear, or whose access
            // changes, arrive as rescans.
            Entry::Folder => {}
            Entry::Other => {
                if self.new.remove(&key).is_none() {
                    self.forget_below(relative);
                }
            }
            Entry::Unobserved => self.rescan = true,
        }
    }

    /// [`Self::recheck`] for each path one batch of live events named, every
    /// path that holds no frame first. On a volume that folds case or
    /// normalization, two spellings of one name share an identity, and a
    /// rename between them names both in one batch, in no set order: the
    /// frame found under one spelling must outlast the other spelling's
    /// removal. A frame below a path found gone is counted as well; when that
    /// path was a watched folder, the watcher restarts and walks it again.
    pub(super) fn recheck_all(&mut self, found: &[Found]) {
        let frame = |entry: &Entry| *entry == Entry::Frame;
        for (relative, entry, file) in found.iter().filter(|(_, entry, _)| !frame(entry)) {
            self.recheck(relative, *entry, *file);
        }
        for (relative, entry, file) in found.iter().filter(|(_, entry, _)| frame(entry)) {
            self.recheck(relative, *entry, *file);
        }
    }

    /// Drop the new files below a folder that went away or was replaced.
    pub(super) fn forget_below(&mut self, folder: &Path) {
        if self.new.is_empty() {
            return;
        }
        let depth = folder.components().count();
        let key = self.identity(folder);
        let volume = &self.location.identity.volume;
        self.new.retain(|_, path| {
            path.components().count() <= depth
                || NativePath::from_path(&path.components().take(depth).collect::<PathBuf>())
                    .identity_on(volume)
                    != key
        });
    }

    /// Whether the count is known: a walk finished and the catalog was read,
    /// at the root the location follows.
    pub(super) const fn counted(&self) -> bool {
        self.listed && self.cataloged && self.moved.is_none()
    }

    pub(super) fn count(&self) -> NewCaptureCount {
        NewCaptureCount {
            location_id: self.location.id,
            new_files: u64::try_from(self.new.len()).unwrap_or(u64::MAX),
            live: self.walk.is_none() && self.live.as_ref().is_some_and(|live| live.complete),
        }
    }
}
