// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

impl Run {
    /// Discover until stopped, then close every watcher, and wait for that,
    /// off the runtime.
    pub(super) async fn until_stopped(
        mut self,
        mut stop: watch::Receiver<bool>,
        mut walks: mpsc::UnboundedReceiver<Walked>,
        mut indexing: Indexing,
        mut changes: broadcast::Receiver<Uuid>,
        mut notices: mpsc::UnboundedReceiver<Notice>,
    ) {
        self.reconcile(true).await;
        self.publish();
        let mut debounce = interval(self.settings.debounce);
        debounce.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut sweep = interval_at(Instant::now() + self.settings.sweep, self.settings.sweep);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = stopped(&mut stop) => break,
                Some(walked) = walks.recv() => self.walked(walked).await,
                Some(notice) = notices.recv() => self.noticed(notice).await,
                change = changes.recv() => match change {
                    Ok(_) | Err(RecvError::Lagged(_)) => self.reconcile(false).await,
                    Err(RecvError::Closed) => break,
                },
                reread = indexing.next() => if !self.reread(reread) {
                    break;
                },
                _ = debounce.tick() => self.tick().await,
                _ = sweep.tick() => self.reconcile(true).await,
            }
            self.publish();
        }
        self.close_all().await;
    }

    /// Close every watcher off the runtime and wait for each still closing.
    /// A close that hangs holds no runtime worker, so the shutdown grace
    /// still runs out. A canceled walk still listing is not waited for.
    pub(super) async fn close_all(&mut self) {
        for watched in self.locations.values_mut() {
            self.draining.let_go(watched);
        }
        for close in self.draining.closes() {
            close.wait().await;
        }
    }

    /// At every debounce tick, check the paths live events named, and start
    /// each location that waited long enough for the removal of its old
    /// root's volume at the root it moved to.
    pub(super) async fn tick(&mut self) {
        self.drain().await;
        self.waited_out().await;
    }

    /// Read the catalog's paths again as `reread` asks; `false` once the
    /// catalog's changes can no longer be followed.
    pub(super) fn reread(&mut self, reread: Option<Reread>) -> bool {
        match reread {
            Some(Reread::Location(id)) => self.indexed(id),
            Some(Reread::Every) => self.recount_all(),
            None => return false,
        }
        true
    }

    /// Follow the catalog's Active Captures locations: stop what is no longer
    /// listed, retired or moved, and start what is online. A sweep also
    /// checks every root's reachability.
    pub(super) async fn reconcile(&mut self, sweep: bool) {
        #[cfg(test)]
        if sweep {
            self.observed.sweeps.fetch_add(1, Ordering::SeqCst);
        }
        let wanted: HashMap<Uuid, Location> = match self.library.catalog().list_locations().await {
            Ok(listed) => listed
                .into_iter()
                .filter(|location| {
                    location.role == LocationRole::Captures
                        && location.lifecycle == LocationLifecycle::Active
                })
                .map(|location| (location.id, location))
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "new captures: locations unreadable; watches unchanged");
                return;
            }
        };
        // Removed, retired and re-roled locations stop; reselected and
        // remapped ones start again at their new root, once the removal of
        // their old root's volume is no longer pending (`follow`).
        for (id, mut watched) in self.locations.extract_if(|id, watched| {
            !wanted
                .get(id)
                .is_some_and(|location| watched.released || same_root(location, &watched.location))
        }) {
            self.draining.let_go(&mut watched);
            if wanted.contains_key(&id) {
                self.left.record(watched);
            }
        }
        self.left.retain(|id| wanted.contains_key(id));
        self.offline.retain(|id, offline| {
            wanted.get(id).is_some_and(|location| same_root(location, &offline.location))
        });
        for location in wanted.into_values() {
            self.follow(location, sweep).await;
        }
    }

    /// Keep, release or start one Active Captures location. Outside a sweep
    /// only locations not seen before, and offline ones reselected, are
    /// checked; a sweep also restarts a watcher that did not fully start. A
    /// released location's root is not touched, nor is the root it moved to.
    pub(super) async fn follow(&mut self, location: Location, sweep: bool) {
        let id = location.id;
        // One that names another root in place of its own stays moved even
        // when it is back at its old root: naming that root again would
        // register a fresh handle on the volume being removed.
        if self.locations.get(&id).is_some_and(|watched| {
            watched.released
                && (!same_root(&location, &watched.location)
                    || watched.moved.as_ref().is_some_and(|moved| moved.in_place.is_some()))
        }) {
            self.moved_in_removal(location);
            return;
        }
        let refused = if let Some(released) = self.locations.get(&id).map(|w| w.released) {
            if !sweep || released || self.unchanged(id).await {
                if let Some(watched) = self.locations.get_mut(&id) {
                    watched.location = location;
                    // Back at its old root, if it moved away.
                    watched.moved = None;
                }
                if sweep && !released {
                    self.retry_watcher(id).await;
                }
                return;
            }
            self.go_offline(id);
            None
        } else if let Some(offline) = self.offline.get(&id) {
            // A decision committed on the location since it went offline (a
            // reselection at the same root) has it checked at once, even
            // when its folder was refused before; otherwise only a sweep
            // checks it.
            let reselected = offline.location.decision_revision != location.decision_revision;
            if !sweep && !reselected {
                return;
            }
            offline.refused.filter(|_| !reselected)
        } else {
            None
        };
        self.try_start(location, refused).await;
    }

    /// `location` moved (reselected or remapped) while the removal of its
    /// old root's volume is pending. Its new root may be on that volume, so
    /// nothing touches it, and the root it names stays named, so the eject
    /// window keeps that root's registration and the removal's outcome still
    /// arrives: [`Run::reattach`] or [`Run::gone`] then start the location at
    /// its new root ([`Run::move_on`]). A notice may never come, so it starts
    /// there as well once it waited [`Settings::removal_wait`], at the next
    /// debounce tick ([`Run::waited_out`]).
    pub(super) fn moved_in_removal(&mut self, location: Location) {
        if let Some(watched) = self.locations.get_mut(&location.id) {
            match &mut watched.moved {
                Some(moved) => moved.to = location,
                None => {
                    watched.moved =
                        Some(Moved { to: location, since: Instant::now(), in_place: None });
                }
            }
        }
    }

    /// Start every location that waited long enough for the removal of its
    /// old root's volume at the root it moved to, and take one that only
    /// held a release while offline ([`Watched::held_offline`]) offline
    /// again.
    pub(super) async fn waited_out(&mut self) {
        let wait = self.settings.removal_wait;
        let waited: Vec<Uuid> = self
            .locations
            .iter()
            .filter(|(_, watched)| {
                let moved = watched.moved.as_ref().map(|moved| moved.since);
                let held = watched.held_offline.as_ref().map(|held| held.since);
                moved.or(held).is_some_and(|since| since.elapsed() >= wait)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in waited {
            tracing::warn!(location = %id, "new captures: the removal of the old root's volume was not decided in time; the location is followed again");
            self.decided(id).await;
        }
    }

    /// Stop following the old root of `id`, a location that moved while its
    /// volume was being removed, and start it at the root it moved to. The
    /// old root is remembered ([`Departures`]): a release of its volume may
    /// still arrive, which then lets go of the new root as well.
    pub(super) async fn move_on(&mut self, id: Uuid) {
        let Some(mut watched) = self.locations.remove(&id) else {
            return;
        };
        self.draining.let_go(&mut watched);
        let moved = watched.moved.take();
        self.left.record(watched);
        if let Some(moved) = moved {
            self.try_start(moved.to, None).await;
        }
    }

    /// At a sweep, restart a watcher that did not start or misses a folder a
    /// walk can list, through a rescan, once no walk runs. A root that is not
    /// UTF-8 is never watched, so every sweep walks it again instead. A
    /// folder that no walk could list in full, refused by the watcher or left
    /// incomplete by the last walk, is listed again first: the location is
    /// rescanned once one of them lists in full.
    pub(super) async fn retry_watcher(&mut self, id: Uuid) {
        let Some(watched) = self.locations.get(&id) else {
            return;
        };
        if watched.walk.is_some() {
            return;
        }
        let retry = match &watched.live {
            Some(live) if !live.complete => true,
            None => true,
            Some(live) => {
                let unlisted: Vec<PathBuf> =
                    watched.unlisted.iter().chain(&live.unlisted).cloned().collect();
                let (root, stamp) = (watched.root.clone(), watched.stamp);
                !unlisted.is_empty()
                    && tokio::task::spawn_blocking(move || {
                        unlisted.iter().any(|folder| inventory::lists_fully(&root, stamp, folder))
                    })
                    .await
                    .unwrap_or(false)
            }
        };
        if let Some(watched) = self.locations.get_mut(&id).filter(|_| retry) {
            watched.rescan = true;
        }
    }

    /// Start a location whose root is online, else record it offline.
    pub(super) async fn try_start(&mut self, location: Location, refused: Option<RootStamp>) {
        let id = location.id;
        let Ok(root) = location.path.to_path_buf() else {
            self.offline.insert(id, Offline { location, refused: None });
            return;
        };
        let Some(stamp) = self.stamp(root.clone()).await else {
            self.offline.insert(id, Offline { location, refused: None });
            return;
        };
        if refused == Some(stamp) {
            self.offline.insert(id, Offline { location, refused });
            return;
        }
        let canonical = match self.check_root(&location, &root).await {
            Ok(canonical) => canonical,
            // Not checked again until the folder at the path changes.
            Err(RootRefusal::Mismatch(error)) => {
                tracing::info!(location = %id, %error, "new captures: root is not the registered folder");
                self.offline.insert(id, Offline { location, refused: Some(stamp) });
                return;
            }
            // Checked again at the next sweep.
            Err(RootRefusal::Unobserved(error)) => {
                tracing::warn!(location = %id, %error, "new captures: root could not be checked; checked again at the next sweep");
                self.offline.insert(id, Offline { location, refused: None });
                return;
            }
        };
        self.offline.remove(&id);
        let mut prefixes = vec![root.clone()];
        prefixes.extend(canonical);
        self.locations.insert(id, Watched::new(location, root.clone(), prefixes, stamp));
        // Named before its watcher holds anything on the volume.
        self.publish_roots();
        let live = self.attach(&root, stamp).await;
        if let Some(watched) = self.locations.get_mut(&id) {
            watched.live = live;
        }
        self.walk(id);
    }

    /// Check on a blocking thread that `root` is `location`'s registered
    /// folder, and resolve its canonical path when that differs.
    ///
    /// On macOS a root whose canonical path cannot be resolved is not
    /// observed: `FSEvents` names its events by that path, so its watcher
    /// could not tell them, and the root is checked again at the next sweep
    /// rather than watched without them. Elsewhere events name the watched
    /// path itself and the canonical path is only a second prefix, while
    /// `canonicalize` fails for good on some Windows volume drivers (`ImDisk`,
    /// `OSFMount`; rust-lang/rust#79449): such a root is watched without it.
    /// A root that is not UTF-8, which is counted but not watched, is logged
    /// here once.
    pub(super) async fn check_root(
        &self,
        location: &Location,
        root: &Path,
    ) -> Result<Option<PathBuf>, RootRefusal> {
        if root.to_str().is_none() {
            tracing::warn!(location = %location.id, root = %root.display(), "new captures: a non-UTF-8 root is counted, not watched; every sweep walks it again");
        }
        let probe = Arc::clone(&self.probe);
        let checked = location.clone();
        let resolved = root.to_path_buf();
        tokio::task::spawn_blocking(move || {
            probe.validate(&checked)?;
            let canonical = match probe.canonical(&resolved) {
                Ok(canonical) => canonical,
                Err(error) if cfg!(target_os = "macos") => {
                    return Err(RootRefusal::Unobserved(LibraryError::from_io(&resolved, &error)));
                }
                Err(_) => return Ok(None),
            };
            Ok((canonical != resolved).then_some(canonical))
        })
        .await
        .unwrap_or_else(|interrupted| {
            Err(RootRefusal::Unobserved(LibraryError::SourceUnavailable(interrupted.to_string())))
        })
    }

    /// Stop counting a location whose root went away, releasing its watch.
    /// The root is remembered ([`Departures`]) for a release of its volume
    /// that arrives once the location follows another root.
    pub(super) fn go_offline(&mut self, id: Uuid) {
        if let Some(mut watched) = self.locations.remove(&id) {
            self.draining.let_go(&mut watched);
            tracing::info!(location = %id, "new captures: root went away; watch released");
            let location = watched.location.clone();
            self.left.record(watched);
            self.offline.insert(id, Offline { location, refused: None });
        }
    }

    /// Apply what the desktop shell reported about a location's volume.
    pub(super) async fn noticed(&mut self, notice: Notice) {
        match notice {
            Notice::Release { location, root, released } => {
                self.release(location, &root, released);
            }
            Notice::Reattach { location, root } => self.reattach(location, &root).await,
            Notice::Gone { location, root } => self.gone(location, &root).await,
        }
    }

    /// Release every handle discovery holds on the volume of `root`, a root
    /// of `id`: close the location's watcher and cancel its walk when it
    /// follows `root`, or follows another root since discovery let go of it
    /// at `root` ([`Run::moved_before_release`]), then send
    /// `released` once every watcher discovery closed and walk it canceled
    /// on that volume returned, whichever location it served. The volume is
    /// the one in the root's folder ID; a root with none waits only for what
    /// ran on it, and on the root the location moved to. Discovery's other
    /// file-system calls are awaited where they are made, so none is in
    /// flight here.
    pub(super) fn release(&mut self, id: Uuid, root: &Path, released: oneshot::Sender<()>) {
        self.held_offline(id, root);
        let moved_to = self.moved_before_release(id, root);
        let mut folder = None;
        if let Some(watched) = self.locations.get_mut(&id).filter(|watched| watched.root == root) {
            tracing::info!(location = %id, "new captures: volume to be removed; watch released");
            watched.released = true;
            watched.rescan = false;
            folder = watched.stamp.folder();
            self.draining.let_go(watched);
        }
        let at_root = |named: &WatchedRoot| named.location_id == id && named.root == root;
        let at_new_root = |named: &WatchedRoot| {
            named.location_id == id && moved_to.as_deref() == Some(named.root.as_path())
        };
        let volume = folder
            .or_else(|| self.draining.roots().find(|&named| at_root(named))?.folder)
            .map(|folder| folder.volume);
        let in_flight = self.draining.on(|named| match volume {
            Some(volume) => named.folder.is_some_and(|folder| folder.volume == volume),
            None => at_root(named) || at_new_root(named),
        });
        tokio::spawn(async move {
            for call in in_flight {
                call.wait().await;
            }
            let _ = released.send(());
        });
    }

    /// `id` follows another root since discovery let go of it at `root`
    /// ([`Departures`]), before the removal of `root`'s volume was requested:
    /// it moved (reselected or remapped, once or more), went offline and
    /// started elsewhere, or moved on from an earlier removal, and the
    /// notice arrived after that, or won the race with it. The root it
    /// follows now may be on that volume, so let go of its watcher and walk
    /// there, and follow the location at `root` again, released and moved,
    /// as when the removal was requested first ([`Run::moved_in_removal`]).
    /// Returns the root it followed.
    ///
    /// `root` stays named only if it still is, its calls there not all
    /// returned yet. Once it left the named roots, the shell may have ended
    /// its registration, and naming it again would have the shell register
    /// a fresh handle on the volume being removed: the root it followed,
    /// whose registration the shell still holds, is named in its place
    /// ([`Moved::in_place`]), and the outcome arrives for that root.
    pub(super) fn moved_before_release(&mut self, id: Uuid, root: &Path) -> Option<PathBuf> {
        let moved_away = self
            .locations
            .get(&id)
            .is_some_and(|watched| !watched.released && watched.root != root);
        if !moved_away {
            return None;
        }
        let left = self.left.take(id, root)?;
        let mut moved = self.locations.remove(&id)?;
        self.draining.let_go(&mut moved);
        let in_place = (!self.names(id, root)).then(|| moved.named());
        let (to, followed) = (moved.location.clone(), moved.root.clone());
        self.left.record(moved);
        let mut back = Watched::new(left.location, left.root, left.prefixes, left.stamp);
        back.moved = Some(Moved { to, since: Instant::now(), in_place });
        self.locations.insert(id, back);
        Some(followed)
    }

    /// `id` went offline since discovery let go of it at `root`
    /// ([`Departures`]), and the removal of `root`'s volume is requested
    /// while a watcher close or walk discovery let go of there still runs,
    /// `root` named for it. A reselection or remap would start the location
    /// at once at its new root, which may be on that volume, so follow it at
    /// `root` again, to be released there, until the removal is decided or
    /// waited out ([`Watched::held_offline`]); one that already names
    /// another root moved. Once `root` left the named roots, the shell may
    /// have ended its registration, and naming it again would have the shell
    /// register a fresh handle on the volume: the location stays offline.
    pub(super) fn held_offline(&mut self, id: Uuid, root: &Path) {
        if self.locations.contains_key(&id)
            || !self.offline.contains_key(&id)
            || !self.names(id, root)
        {
            return;
        }
        // The offline record goes only once the hold can start, so a location
        // with no record at `root` stays offline as it was.
        let Some(left) = self.left.take(id, root) else {
            return;
        };
        let Some(before) = self.offline.remove(&id) else {
            return;
        };
        let mut held = Watched::new(left.location, left.root, left.prefixes, left.stamp);
        if same_root(&before.location, &held.location) {
            held.location = before.location.clone();
        } else {
            let to = before.location.clone();
            held.moved = Some(Moved { to, since: Instant::now(), in_place: None });
        }
        held.held_offline = Some(HeldOffline { since: Instant::now(), before });
        self.locations.insert(id, held);
    }

    /// Whether `root` of `id` is named ([`CaptureWatch::subscribe_roots`]).
    pub(super) fn names(&self, id: Uuid, root: &Path) -> bool {
        self.publish_roots
            .borrow()
            .iter()
            .any(|named| named.location_id == id && named.root == root)
    }

    /// The removal a release made way for did not happen: watch the location
    /// again and walk it, at the root it moved to meanwhile if it did.
    /// `root` is the location's own or the one named in its place.
    pub(super) async fn reattach(&mut self, id: Uuid, root: &Path) {
        let Some(watched) =
            self.locations.get_mut(&id).filter(|watched| watched.released && watched.awaits(root))
        else {
            return;
        };
        watched.released = false;
        if watched.moved.is_some() {
            tracing::info!(location = %id, "new captures: volume stays; the location's new root is watched");
            self.move_on(id).await;
            return;
        }
        if watched.held_offline.is_some() {
            self.check_again(id).await;
            return;
        }
        tracing::info!(location = %id, "new captures: volume stays; watched again");
        self.rescan(id).await;
    }

    /// End the hold of `id`, which held a release while offline
    /// ([`Watched::held_offline`]), by checking its root again at once: the
    /// removal did not happen, or the location was reselected there during
    /// the hold. It stays remembered ([`Departures`]) for a later release
    /// while it is still named.
    pub(super) async fn check_again(&mut self, id: Uuid) {
        tracing::info!(location = %id, "new captures: the offline root is checked again");
        if let Some(held) = self.locations.remove(&id) {
            let location = held.location.clone();
            self.left.record(held);
            self.try_start(location, None).await;
        }
    }

    /// The volume holding `root`, a root of `id` or the one named in its
    /// place, was removed: the location goes offline, or starts at the root
    /// it moved to meanwhile.
    pub(super) async fn gone(&mut self, id: Uuid, root: &Path) {
        if self.locations.get(&id).is_some_and(|watched| watched.awaits(root)) {
            self.decided(id).await;
        }
    }

    /// The removal of the volume of the root `id` was released at is no
    /// longer waited for: the location starts at the root it moved to
    /// meanwhile, else goes offline. One that held a release while offline
    /// ([`Watched::held_offline`]) goes back to how it was offline, or, when
    /// it was reselected at that root during the hold, is checked at once,
    /// as a reselected offline location is.
    pub(super) async fn decided(&mut self, id: Uuid) {
        let Some(watched) = self.locations.get_mut(&id) else {
            return;
        };
        if watched.moved.is_some() {
            self.move_on(id).await;
            return;
        }
        let held = watched.held_offline.take();
        let reselected = held.as_ref().is_some_and(|held| {
            held.before.location.decision_revision != watched.location.decision_revision
        });
        if reselected {
            self.check_again(id).await;
            return;
        }
        self.go_offline(id);
        if let Some(held) = held {
            self.offline.insert(id, held.before);
        }
    }

    /// The root's continuity stamp, from a `stat` on a blocking thread; `None`
    /// as well when that check was interrupted.
    pub(super) async fn stamp(&self, root: PathBuf) -> Option<RootStamp> {
        let probe = Arc::clone(&self.probe);
        tokio::task::spawn_blocking(move || probe.stamp(&root)).await.ok().flatten()
    }

    /// Whether a watched location's root is still the folder its watch
    /// started on.
    pub(super) async fn unchanged(&self, id: Uuid) -> bool {
        let Some(watched) = self.locations.get(&id) else {
            return false;
        };
        let stamp = watched.stamp;
        self.stamp(watched.root.clone()).await == Some(stamp)
    }

    /// Watch every real folder below `root`, whose stamp is `stamp`, on its
    /// volume.
    pub(super) async fn attach(&self, root: &Path, stamp: RootStamp) -> Option<Live> {
        // Logged once as the location starts; every sweep walks it instead.
        let Ok(watched) = Utf8PathBuf::from_path_buf(root.to_path_buf()) else {
            return None;
        };
        let capacity = self.settings.capacity;
        let probe = Arc::clone(&self.probe);
        let started = tokio::task::spawn_blocking(move || {
            let TreeWatch { events, guard, folders, refused } = probe.watch(&watched, capacity)?;
            let relative =
                |folder: &PathBuf| folder.strip_prefix(&watched).ok().map(Path::to_path_buf);
            let folders = folders.iter().filter_map(relative).collect();
            // The walk skips a folder it cannot list, as a scan does, so the
            // watcher misses nothing the count holds there. Whether it opens
            // is checked without following links: a refused folder swapped
            // for one is no folder of the tree, and no walk lists it.
            let unlisted: Vec<PathBuf> = refused
                .iter()
                .filter_map(relative)
                .filter(|folder| !inventory::opens(watched.as_std_path(), stamp, folder))
                .collect();
            let complete = unlisted.len() == refused.len();
            Ok((events, guard, folders, complete, unlisted))
        })
        .await
        .unwrap_or_else(|interrupted| Err(interrupted.to_string()));
        let (events, guard, folders, complete, unlisted) = started
            .inspect_err(|error| {
                tracing::warn!(root = %root.display(), %error, "new captures: watcher did not start");
            })
            .ok()?;
        #[cfg(test)]
        self.observed.watchers.fetch_add(1, Ordering::SeqCst);
        Some(Live {
            events,
            guard,
            folders,
            complete,
            unlisted,
            #[cfg(test)]
            _held: Held(Arc::clone(&self.observed)),
        })
    }

    /// Read which paths the catalog holds in a location, then walk it for its
    /// frames; the outcome arrives as [`Walked`]. The catalog is read first,
    /// so a scan that ends while the listing runs is caught by
    /// [`Watched::recount`].
    pub(super) fn walk(&mut self, id: Uuid) {
        let Some(watched) = self.locations.get_mut(&id) else {
            return;
        };
        self.next_walk += 1;
        let walk = self.next_walk;
        let canceled = Arc::new(AtomicBool::new(false));
        let (returns, call) = Call::start();
        watched.walk = Some(Walk {
            id: walk,
            canceled: Arc::clone(&canceled),
            touched: HashSet::new(),
            listing: call,
        });
        watched.rescan = false;
        watched.recount = false;
        #[cfg(test)]
        self.observed.walks.fetch_add(1, Ordering::SeqCst);
        let (root, stamp) = (watched.root.clone(), watched.stamp);
        let library = Arc::clone(&self.library);
        let probe = Arc::clone(&self.probe);
        let sender = self.walked.clone();
        tokio::spawn(async move {
            let known = library.catalog().location_recorded_paths(id).await;
            let listing = blocking(move || {
                // Dropped once the listing returned, which `Walk::listing`
                // sees.
                let _returns = returns;
                probe.list(&root, stamp, &canceled)
            })
            .await;
            let _ = sender.send(Walked { location: id, walk, known, listing });
        });
    }

    pub(super) async fn walked(&mut self, walked: Walked) {
        let id = walked.location;
        let Some(watched) = self.locations.get_mut(&id) else {
            return;
        };
        if watched.walk.as_ref().is_none_or(|walk| walk.id != walked.walk) {
            return;
        }
        let Some(mut walk) = watched.walk.take() else {
            return;
        };
        let listing = match walked.listing {
            Ok(listing) => listing,
            Err(error) => {
                // The root went away or cannot be read: offline until a sweep
                // finds it again, never retried in a loop.
                tracing::warn!(location = %id, %error, "new captures: walk failed");
                self.go_offline(id);
                return;
            }
        };
        watched.known_from(walked.known);
        watched.counted_from(listing);
        // The walk may have listed the paths live events named while it ran
        // before they changed.
        self.recheck(id, std::mem::take(&mut walk.touched)).await;
        let Some(watched) = self.locations.get(&id) else {
            return;
        };
        if watched.rescan {
            self.rescan(id).await;
        } else if watched.recount {
            self.recount(id).await;
        }
    }

    /// A live event for a known frame is an observation that its bytes may
    /// have changed (PIX-FR-01): invalidate the identity of each known frame
    /// an event named below `location`.
    pub(super) async fn invalidate_touched(&self, location: Uuid, touched: &HashSet<PathBuf>) {
        if touched.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = touched.iter().cloned().collect();
        if let Err(error) = self.library.catalog().invalidate_content_at(location, &paths).await {
            tracing::warn!(%error, %location, "watcher could not invalidate known frames");
        }
    }

    /// Apply the events every live watcher queued since the last tick, then
    /// restart the watchers or read again the catalog paths that wait for no
    /// walk.
    pub(super) async fn drain(&mut self) {
        #[cfg(test)]
        self.observed.drains.fetch_add(1, Ordering::SeqCst);
        let mut queued = Vec::new();
        for (id, watched) in &mut self.locations {
            let (root_touched, touched) = watched.take_events();
            let pending = watched.walk.is_none() && (watched.rescan || watched.recount);
            if root_touched || !touched.is_empty() || pending {
                queued.push((*id, root_touched, touched));
            }
        }
        for (id, root_touched, touched) in queued {
            self.invalidate_touched(id, &touched).await;
            // `recheck` checks the root before any path below it; one that
            // only an event about the root named is checked here.
            if !touched.is_empty() {
                self.recheck(id, touched).await;
            } else if root_touched && !self.unchanged(id).await {
                self.go_offline(id);
                continue;
            }
            let Some(watched) = self.locations.get(&id) else {
                continue;
            };
            if watched.walk.is_some() {
                continue;
            }
            if watched.rescan {
                self.rescan(id).await;
            } else if watched.recount {
                self.recount(id).await;
            }
        }
    }

    /// Bring a location's count up to date for paths live events named, each
    /// read on a blocking thread once the root was checked there: a root that
    /// is no longer the folder its watch started on (replaced by a link, say)
    /// takes the location offline, and no path below it is read. Checks that
    /// were interrupted, and paths that could not be observed
    /// ([`Entry::Unobserved`]), are redone by a walk, as events the OS lost
    /// are.
    ///
    /// A frame at the path of a Missing or Trashed record is read for its
    /// size and time as well ([`Watched::holds`]); one at a path whose file
    /// the catalog holds is held as it is.
    pub(super) async fn recheck(&mut self, id: Uuid, touched: HashSet<PathBuf>) {
        if touched.is_empty() {
            return;
        }
        let Some(watched) = self.locations.get(&id) else {
            return;
        };
        let vacated: HashSet<PathBuf> =
            touched.iter().filter(|relative| watched.vacated_at(relative)).cloned().collect();
        let (root, stamp) = (watched.root.clone(), watched.stamp);
        let probe = Arc::clone(&self.probe);
        let found = tokio::task::spawn_blocking(move || {
            (probe.stamp(&root) == Some(stamp)).then(|| {
                touched
                    .into_iter()
                    .map(|relative| {
                        let entry = probe.entry(&root, stamp, &relative);
                        let file = if entry == Entry::Frame && vacated.contains(&relative) {
                            inventory::frame_file(&root, stamp, &relative)
                        } else {
                            None
                        };
                        (relative, entry, file)
                    })
                    .collect::<Vec<Found>>()
            })
        })
        .await;
        let found = match found {
            Ok(Some(found)) => found,
            Ok(None) => {
                self.go_offline(id);
                return;
            }
            Err(_) => {
                if let Some(watched) = self.locations.get_mut(&id) {
                    watched.rescan = true;
                }
                return;
            }
        };
        if let Some(watched) = self.locations.get_mut(&id) {
            watched.recheck_all(&found);
        }
    }

    /// Restart a location's watcher over its current folders and walk it; a
    /// released location waits for its reattachment.
    pub(super) async fn rescan(&mut self, id: Uuid) {
        if self.locations.get(&id).is_none_or(|watched| watched.released) {
            return;
        }
        if !self.unchanged(id).await {
            self.go_offline(id);
            return;
        }
        let Some(watched) = self.locations.get_mut(&id) else {
            return;
        };
        // The old OS watch closes, off the runtime, as the new folder set
        // registers. The count is not live from here on, and says so before
        // the new watcher starts, which can take long on a slow tree.
        self.draining.let_go(watched);
        self.publish();
        let Some((root, stamp)) =
            self.locations.get(&id).map(|watched| (watched.root.clone(), watched.stamp))
        else {
            return;
        };
        let live = self.attach(&root, stamp).await;
        if let Some(watched) = self.locations.get_mut(&id) {
            watched.live = live;
        }
        self.walk(id);
    }

    /// The catalog changed in `id` outside discovery (a scan ended, frames
    /// were recorded Trashed there, or an archive moved a record out or in):
    /// its paths are read again once no walk is in flight, at the next
    /// debounce tick at the latest, so what a scan indexed and the copies an
    /// archive wrote leave the count. Changes that arrive between two ticks,
    /// such as a trash run or an archive of many frames, are read once.
    pub(super) fn indexed(&mut self, id: Uuid) {
        if let Some(watched) = self.locations.get_mut(&id) {
            watched.recount = true;
        }
    }

    /// Read the catalog's paths in `id` again; while the catalog cannot be
    /// read, every debounce tick tries again. Each path whose file the
    /// catalog held when last read and that it no longer holds (its record
    /// recorded Missing by a scan, Trashed, or moved away by an archive), and
    /// each vacated path it no longer records (an archive kept the original
    /// its record left), is looked up again, unless its volume is being
    /// removed: a frame there was judged held, as the frame written in place
    /// of a trashed or archived one before its record changed, or the kept
    /// original, was.
    pub(super) async fn recount(&mut self, id: Uuid) {
        #[cfg(test)]
        self.observed.recounts.fetch_add(1, Ordering::SeqCst);
        let read = self.library.catalog().location_recorded_paths(id).await;
        let Some(watched) = self.locations.get_mut(&id) else {
            return;
        };
        let left = match read {
            Ok(recorded) => {
                let left = watched.know(recorded);
                watched.recount = false;
                left
            }
            Err(error) => {
                if !watched.unreadable {
                    tracing::warn!(location = %id, %error, "new captures: indexed paths unreadable; read again at the next tick");
                }
                watched.unreadable = true;
                watched.recount = true;
                return;
            }
        };
        if !watched.released {
            self.recheck(id, left).await;
        }
    }

    /// Catalog changes were missed (scan snapshots or recorded-path
    /// announcements lagged): read every location's paths again.
    pub(super) fn recount_all(&mut self) {
        for watched in self.locations.values_mut() {
            watched.recount = true;
        }
    }

    /// Publish the counts and the named roots, each only when it changed.
    pub(super) fn publish(&mut self) {
        let mut counts: Vec<NewCaptureCount> = self
            .locations
            .values()
            .filter(|watched| watched.counted())
            .map(Watched::count)
            .collect();
        counts.sort_by_key(|count| count.location_id);
        self.publish.send_if_modified(|current| replace_changed(current, counts));
        self.publish_roots();
    }

    /// Publish, when they changed, the root every followed location names
    /// ([`Watched::names`]) and every root a watcher discovery closed, or a
    /// walk it canceled, still runs on, once per location and path: a root a
    /// location follows again stands for its earlier calls there, and
    /// carries the folder ID of the folder at its path now. A call still in
    /// flight a sweep after discovery let go of it is logged once: one that
    /// never returns keeps its root named, and a release of its volume
    /// waiting, until discovery stops.
    pub(super) fn publish_roots(&mut self) {
        self.draining.prune(self.settings.sweep, |call, stuck| {
            tracing::warn!(
                location = %stuck.root.location_id,
                root = %stuck.root.root.display(),
                call,
                waited = ?stuck.since.elapsed(),
                "new captures: still running after discovery let go of it; its root stays named, and a release of its volume waits for it"
            );
            #[cfg(test)]
            self.observed.stuck.fetch_add(1, Ordering::SeqCst);
        });
        // Followed roots come first, and the stable sort keeps them ahead of
        // the earlier calls' at their path, which `dedup_by` then drops.
        let mut roots: Vec<WatchedRoot> = self
            .locations
            .values()
            .map(Watched::names)
            .chain(self.draining.roots().cloned())
            .collect();
        roots.sort_by(|a, b| (a.location_id, &a.root).cmp(&(b.location_id, &b.root)));
        roots.dedup_by(|later, earlier| {
            later.location_id == earlier.location_id && later.root == earlier.root
        });
        self.publish_roots.send_if_modified(|current| replace_changed(current, roots));
    }
}
