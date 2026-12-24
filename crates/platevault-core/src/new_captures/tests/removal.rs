// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// What discovery did through `probe`: root `stat`s, root validations and
/// watcher starts.
pub(super) fn touches(probe: &Probe) -> [usize; 3] {
    [&probe.stats, &probe.validations, &probe.watches].map(|count| count.load(Ordering::SeqCst))
}

/// A Captures location remapped while the removal of its old root's volume
/// is pending.
pub(super) struct RemappedInRemoval {
    pub(super) fx: Fixture,
    pub(super) watch: CaptureWatch,
    pub(super) probe: Arc<Probe>,
    pub(super) location: Location,
    pub(super) old: PathBuf,
    pub(super) copy: PathBuf,
}

impl RemappedInRemoval {
    /// A location with a frame the catalog holds, watched with `settings` and
    /// counted live at `old`.
    pub(super) async fn watched(
        settings: Settings,
    ) -> (Fixture, CaptureWatch, Arc<Probe>, Location, PathBuf) {
        let fx = fixture().await;
        let old = fx.base.join("Captures");
        let location = captures(&fx.library, &old).await;
        frame(&old.join("Ha_001.fits"));
        assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
        let probe = Arc::new(Probe::default());
        let watch = CaptureWatch::start_with(
            &fx.library,
            settings,
            Arc::clone(&probe) as Arc<dyn RootProbe>,
        );
        live_count_is(&watch, location.id, 0).await;
        (fx, watch, probe, location, old)
    }

    /// Watch a location with `settings`, release its root, remap it, and
    /// check that the new root, which may be on the volume being removed,
    /// is left alone: nothing touches it, and only the old root stays named,
    /// so the removal's outcome still arrives for it.
    pub(super) async fn start(settings: Settings) -> Self {
        let (fx, watch, probe, location, old) = Self::watched(settings).await;
        watch.release(location.id, &old).await;
        let (touched, walked) = (touches(&probe), walks(&watch));

        let copy = copy_of(&old, &fx.base.join("Captures copy"));
        remap(&fx.library, location.id, &copy).await;
        // Applied: the old root's count leaves.
        until(&watch, <[NewCaptureCount]>::is_empty).await;
        assert_eq!(
            (touches(&probe), walks(&watch), watchers(&watch)),
            (touched, walked, 0),
            "the new root was touched while the removal was pending"
        );
        assert_eq!(*watch.subscribe_roots().borrow(), [named_root(&location, &old)]);
        Self { fx, watch, probe, location, old, copy }
    }

    /// Watch a location with `settings`, remap it and let the remap apply
    /// in full, watched and walked at the new root, with the old root no
    /// longer named, and only then release the old root: the removal notice
    /// lost the race to the remap. The release lets go of the new root too,
    /// which may be on the volume being removed, and the removal stays
    /// pending as in [`Self::start`]. The old root is not named again, so
    /// the eject window registers no fresh handle on it: the named roots do
    /// not change, the new root staying named for the removal's outcome.
    pub(super) async fn released_after_the_remap(settings: Settings) -> Self {
        let (fx, watch, probe, location, old) = Self::watched(settings).await;
        let copy = copy_of(&old, &fx.base.join("Captures copy"));
        remap(&fx.library, location.id, &copy).await;
        let remapped = fx.library.catalog().location(location.id).await.unwrap();
        let new_root = [named_root(&remapped, &copy)];
        eventually("the new root named alone", || *watch.subscribe_roots().borrow() == new_root)
            .await;
        live_count_is(&watch, location.id, 0).await;
        watchers_are(&watch, 1).await;
        let mut roots = watch.subscribe_roots();
        roots.borrow_and_update();

        watch.release(location.id, &old).await;
        assert_eq!(watchers(&watch), 0, "a watcher holds the new root after the release");
        until(&watch, <[NewCaptureCount]>::is_empty).await;
        let (touched, walked) = (touches(&probe), walks(&watch));
        // Debounce ticks pass, and none touches the new root.
        tokio::time::sleep(FAST.debounce * 5).await;
        assert_eq!(
            (touches(&probe), walks(&watch), watchers(&watch)),
            (touched, walked, 0),
            "the new root was touched while the removal was pending"
        );
        assert!(
            !roots.has_changed().expect("discovery runs"),
            "the named roots changed while the removal was pending: {:?}",
            *roots.borrow()
        );
        assert_eq!(*roots.borrow(), new_root);
        Self { fx, watch, probe, location, old, copy }
    }

    /// Watch a location with `settings`, remap it twice while each earlier
    /// root's watcher is still closing, and only then release its first
    /// root, the order Codex review thread `r4329486324` flagged: the
    /// release lets go of the root the location follows now, which may be on
    /// that volume, and waits for its watcher's close as well. No root is
    /// named that was not before, the first one staying named for the
    /// removal's outcome, and nothing touches the location's roots.
    pub(super) async fn released_after_two_remaps(settings: Settings) -> Self {
        let (fx, watch, probe, location, old) = Self::watched(settings).await;
        let releases = &watch.observed().releases;
        let opens = Opens(releases);
        releases.close();
        let roots = || watch.subscribe_roots().borrow().clone();
        let mut named = vec![named_root(&location, &old)];
        let copies = ["Captures B", "Captures C"].map(|name| fx.base.join(name));
        for (walked, copy) in (2..).zip(&copies) {
            copy_of(&old, copy);
            remap(&fx.library, location.id, copy).await;
            holding(releases).await;
            eventually("the new root walked", || walks(&watch) >= walked).await;
            live_count_is(&watch, location.id, 0).await;
            let remapped = fx.library.catalog().location(location.id).await.unwrap();
            named.push(named_root(&remapped, copy));
        }
        assert_eq!(roots(), named, "each earlier root is named while its watcher closes");
        let (touched, walked) = (touches(&probe), walks(&watch));

        {
            let release = watch.release(location.id, &old);
            tokio::pin!(release);
            let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
            assert!(early.is_err(), "released while a watcher still closed on the volume");
            until(&watch, <[NewCaptureCount]>::is_empty).await;
            assert_eq!(roots(), named, "the named roots changed as the release arrived");
            releases.open();
            tokio::time::timeout(Duration::from_secs(5), release)
                .await
                .expect("released once closed");
        }
        drop(opens);
        assert_eq!(watchers(&watch), 0, "a watcher holds the root followed now after the release");
        eventually("the first root named alone once every watcher closed", || {
            roots() == [named_root(&location, &old)]
        })
        .await;
        // Debounce ticks pass, and none touches a root of the location.
        tokio::time::sleep(FAST.debounce * 5).await;
        assert_eq!(
            (touches(&probe), walks(&watch), watchers(&watch)),
            (touched, walked, 0),
            "a root was touched while the removal was pending"
        );
        let [_, copy] = copies;
        Self { fx, watch, probe, location, old, copy }
    }

    /// Watch a location with `settings`, move its folder away so a sweep
    /// takes it offline while its watcher there still closes, release the
    /// old root, and only then reselect the location at the folder's new
    /// path, the order Codex review thread `PRRT_kwDOSdTu0s6ugh6G` flagged:
    /// the new root, which may be on the volume being removed, is left
    /// alone, and the old root stays named alone for the removal's outcome.
    pub(super) async fn released_while_offline(settings: Settings) -> Self {
        let (fx, watch, probe, location, old) = Self::watched(settings).await;
        let releases = &watch.observed().releases;
        let opens = Opens(releases);
        releases.close();
        let roots = || watch.subscribe_roots().borrow().clone();
        let named = roots();
        let copy = fx.base.join("Captures moved");
        fs::rename(&old, &copy).unwrap();
        until(&watch, <[NewCaptureCount]>::is_empty).await;
        holding(releases).await;
        assert_eq!(roots(), named, "the old root is named while its watcher closes");

        let (touched, walked) = {
            let release = watch.release(location.id, &old);
            tokio::pin!(release);
            let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
            assert!(early.is_err(), "released while the old root's watcher still closed");
            let (touched, walked) = (touches(&probe), walks(&watch));
            let current = fx.library.catalog().location(location.id).await.unwrap();
            fx.library
                .reselect_location(
                    location.id,
                    current.decision_revision,
                    NativePath::from_path(&copy),
                )
                .await
                .unwrap();
            // Sweeps and debounce ticks pass, and none touches the new root.
            tokio::time::sleep(settings.sweep * 3).await;
            assert_eq!(
                (touches(&probe), walks(&watch)),
                (touched, walked),
                "the new root was touched while the removal was pending"
            );
            releases.open();
            tokio::time::timeout(Duration::from_secs(5), release)
                .await
                .expect("released once closed");
            (touched, walked)
        };
        drop(opens);
        tokio::time::sleep(settings.sweep * 3).await;
        assert_eq!(
            (touches(&probe), walks(&watch), watchers(&watch)),
            (touched, walked, 0),
            "the new root was touched while the removal was pending"
        );
        assert_eq!(roots(), named, "the named roots changed while the removal was pending");
        Self { fx, watch, probe, location, old, copy }
    }

    /// The new root is watched and counted live, and named alone.
    pub(super) async fn watched_at_the_new_root(&self) {
        let id = self.location.id;
        live_count_is(&self.watch, id, 0).await;
        watchers_are(&self.watch, 1).await;
        let remapped = self.fx.library.catalog().location(id).await.unwrap();
        assert_eq!(*self.watch.subscribe_roots().borrow(), [named_root(&remapped, &self.copy)]);
        frame(&self.copy.join("Ha_002.fits"));
        live_count_is(&self.watch, id, 1).await;
    }
}

/// No sweep runs after the start, and the wait for a notice does not run out
/// before the test ends: only the notice ends the wait.
pub(super) const UNTIL_NOTICED: Settings =
    Settings { sweep: Duration::from_secs(3600), removal_wait: Duration::from_secs(3600), ..FAST };

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_change_during_a_pending_removal_starts_once_the_removal_is_refused() {
    let remapped = RemappedInRemoval::start(UNTIL_NOTICED).await;
    remapped.watch.reattach(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_change_during_a_pending_removal_starts_once_the_volume_is_gone() {
    let remapped = RemappedInRemoval::start(UNTIL_NOTICED).await;
    remapped.watch.gone(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

/// The remap is applied before the release arrives, the order Codex review
/// thread `PRRT_kwDOSdTu0s6ueQXd` flagged: the release still holds the
/// location off its new root until the removal is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_after_a_root_change_lets_go_of_the_new_root_until_refused() {
    let remapped = RemappedInRemoval::released_after_the_remap(UNTIL_NOTICED).await;
    remapped.watch.reattach(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

/// The release came once the old root had left the named roots, so the
/// eject window may hold no registration on it any more: the refusal that
/// arrives through the new root's registration ends the wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_after_a_root_change_is_refused_through_the_new_root() {
    let remapped = RemappedInRemoval::released_after_the_remap(UNTIL_NOTICED).await;
    remapped.watch.reattach(remapped.location.id, &remapped.copy);
    remapped.watched_at_the_new_root().await;
}

/// As above, for a removal that went ahead: the notice that the volume is
/// gone arrives through the new root's registration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_after_a_root_change_ends_once_gone_through_the_new_root() {
    let remapped = RemappedInRemoval::released_after_the_remap(UNTIL_NOTICED).await;
    remapped.watch.gone(remapped.location.id, &remapped.copy);
    remapped.watched_at_the_new_root().await;
}

/// The release arrives after two remaps, while the first root's watcher
/// still closes: the root followed now stays let go of until the removal is
/// refused through the first root's registration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_after_two_root_changes_lets_go_of_the_root_followed_now_until_refused(
) {
    let remapped = RemappedInRemoval::released_after_two_remaps(UNTIL_NOTICED).await;
    remapped.watch.reattach(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

/// As above, for a removal that went ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_after_two_root_changes_lets_go_of_the_root_followed_now_until_gone() {
    let remapped = RemappedInRemoval::released_after_two_remaps(UNTIL_NOTICED).await;
    remapped.watch.gone(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

/// Sweeps run, so the location goes offline, and only the notice ends the
/// wait for the removal.
pub(super) const SWEEPING_UNTIL_NOTICED: Settings =
    Settings { removal_wait: Duration::from_secs(3600), ..FAST };

/// The release arrives while the location is offline, its old root's
/// watcher still closing, and a remap follows: the new root is started only
/// once the removal is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_while_offline_holds_a_later_root_change_until_refused() {
    let remapped = RemappedInRemoval::released_while_offline(SWEEPING_UNTIL_NOTICED).await;
    remapped.watch.reattach(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

/// As above, for a removal that went ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_while_offline_holds_a_later_root_change_until_gone() {
    let remapped = RemappedInRemoval::released_while_offline(SWEEPING_UNTIL_NOTICED).await;
    remapped.watch.gone(remapped.location.id, &remapped.old);
    remapped.watched_at_the_new_root().await;
}

/// As above, with no notice: the wait runs out on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_while_offline_holds_a_later_root_change_a_bounded_time() {
    // 3 s, not 1 s: `released_while_offline` asserts the new root stays
    // untouched for over a second after the remap.
    let settings = Settings { removal_wait: Duration::from_secs(3), ..FAST };
    let remapped = RemappedInRemoval::released_while_offline(settings).await;
    remapped.watched_at_the_new_root().await;
}

/// Reselect `id` at `at`.
pub(super) async fn reselect(library: &Arc<Library>, id: Uuid, at: &Path) {
    let current = library.catalog().location(id).await.unwrap();
    library
        .reselect_location(id, current.decision_revision, NativePath::from_path(at))
        .await
        .unwrap();
}

/// Reselect `id` at `root` while a release holds it: the root is not walked.
pub(super) async fn reselected_untouched(
    library: &Arc<Library>,
    watch: &CaptureWatch,
    id: Uuid,
    root: &Path,
) {
    let walked = walks(watch);
    reselect(library, id, root).await;
    tokio::time::sleep(FAST.debounce * 5).await;
    assert_eq!(walks(watch), walked, "the root was walked during the hold");
}

/// A location is ejected while its watcher still closes, so it goes offline
/// with its root still named, and a release of that root arrives again: it
/// is held, with no root change, until the wait runs out. A reselection at
/// the same root, during the hold (`during`) or after it, is then checked
/// at once, with no sweep, as for any reselected offline location.
pub(super) async fn reselected_once_a_hold_while_offline_ends(during: bool) {
    // No sweep runs after the start; 3 s leaves room for the steps below.
    let settings = Settings { removal_wait: Duration::from_secs(3), ..UNTIL_NOTICED };
    let (fx, watch, _probe, location, root) = RemappedInRemoval::watched(settings).await;
    let id = location.id;
    let releases = &watch.observed().releases;
    let opens = Opens(releases);
    releases.close();
    let early = Duration::from_millis(300);

    let first = watch.release(id, &root);
    tokio::pin!(first);
    assert!(tokio::time::timeout(early, &mut first).await.is_err(), "the close still runs");
    holding(releases).await;
    watch.gone(id, &root);
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    assert_eq!(*watch.subscribe_roots().borrow(), [named_root(&location, &root)]);

    let second = watch.release(id, &root);
    tokio::pin!(second);
    assert!(tokio::time::timeout(early, &mut second).await.is_err(), "the close still runs");
    if during {
        reselected_untouched(&fx.library, &watch, id, &root).await;
    }
    releases.open();
    tokio::time::timeout(Duration::from_secs(5), first).await.expect("released once closed");
    tokio::time::timeout(Duration::from_secs(5), second).await.expect("released once closed");
    drop(opens);
    let swept = sweeps(watch.observed()).load(Ordering::SeqCst);
    if !during {
        eventually("the hold ends", || watch.subscribe_roots().borrow().is_empty()).await;
        reselect(&fx.library, id, &root).await;
    }

    live_count_is(&watch, id, 0).await;
    watchers_are(&watch, 1).await;
    assert_eq!(sweeps(watch.observed()).load(Ordering::SeqCst), swept, "no sweep started it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_reselection_during_a_hold_while_offline_is_checked_once_the_hold_ends() {
    reselected_once_a_hold_while_offline_ends(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_reselection_after_a_hold_while_offline_is_checked_at_once() {
    reselected_once_a_hold_while_offline_ends(false).await;
}

/// The removal was refused and the location moved on to its new root, and
/// only then does a release of its old root arrive, sent before the eject
/// window ended that root's registration: the new root, which may be on that
/// volume, is let go of again. The old root is not named again, the new
/// root staying named in its place, and the refusal that arrives through
/// the new root's registration ends the wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_of_the_old_root_after_moving_on_lets_go_of_the_new_root() {
    let remapped = RemappedInRemoval::start(UNTIL_NOTICED).await;
    let (id, watch, probe) = (remapped.location.id, &remapped.watch, &remapped.probe);
    watch.reattach(id, &remapped.old);
    remapped.watched_at_the_new_root().await;
    let mut roots = watch.subscribe_roots();
    let new_root = roots.borrow_and_update().clone();

    watch.release(id, &remapped.old).await;
    assert_eq!(watchers(watch), 0, "a watcher holds the new root after the release");
    until(watch, <[NewCaptureCount]>::is_empty).await;
    let (touched, walked) = (touches(probe), walks(watch));
    tokio::time::sleep(FAST.debounce * 5).await;
    assert_eq!(
        (touches(probe), walks(watch), watchers(watch)),
        (touched, walked, 0),
        "the new root was touched while the removal was pending"
    );
    assert!(
        !roots.has_changed().expect("discovery runs"),
        "the named roots changed while the removal was pending: {:?}",
        *roots.borrow()
    );

    watch.reattach(id, &remapped.copy);
    live_count_is(watch, id, 1).await;
    watchers_are(watch, 1).await;
    assert_eq!(*watch.subscribe_roots().borrow(), new_root);
}

/// No notice may ever come (the eject window ends the registration of a
/// root its location no longer follows): the wait runs out on its own, with
/// no sweep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_change_during_a_pending_removal_waits_a_bounded_time() {
    // 3 s, not 1 s: `start` asserts the new root stays untouched after the
    // remap, and a stalled CI runner must not run the wait out before that.
    let settings = Settings { removal_wait: Duration::from_secs(3), ..UNTIL_NOTICED };
    let remapped = RemappedInRemoval::start(settings).await;
    let swept = sweeps(remapped.watch.observed()).load(Ordering::SeqCst);
    remapped.watched_at_the_new_root().await;
    assert_eq!(
        sweeps(remapped.watch.observed()).load(Ordering::SeqCst),
        swept,
        "no sweep started it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn no_watcher_outlives_shutdown_or_the_handle() {
    let fx = fixture().await;
    let first = captures(&fx.library, &fx.base.join("Captures A")).await;
    let second = captures(&fx.library, &fx.base.join("Captures B")).await;

    let watch = watch(&fx.library);
    until(&watch, |counts| {
        new_files(counts, first.id).is_some() && new_files(counts, second.id).is_some()
    })
    .await;
    assert_eq!(watchers(&watch), 2);
    let mut counts = watch.subscribe();
    counts.borrow_and_update();
    watch.shutdown().await;
    assert_eq!(watchers(&watch), 0);
    assert!(counts.changed().await.is_err(), "the counts end with discovery");

    let dropped = super::CaptureWatch::start_with(&fx.library, FAST, Arc::new(OsProbe));
    until(&dropped, |counts| counts.len() == 2).await;
    let observed = Arc::clone(&dropped.observed);
    drop(dropped);
    eventually("dropping the handle releases every watcher", || {
        observed.watchers.load(Ordering::SeqCst) == 0
    })
    .await;
}

// One worker: a root check that held a runtime worker would leave nothing to
// drive the runtime's timers, the shutdown grace's among them, so the test
// hangs on such a regression on every run, not only when the scheduler leaves
// no spare worker parked on the driver.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
pub(super) async fn shutdown_returns_while_a_root_check_hangs() {
    let fx = fixture().await;
    let location = captures(&fx.library, &fx.base.join("Captures")).await;
    let probe = Arc::new(Probe::default());
    let watch = probed(&fx.library, &probe);
    count_is(&watch, location.id, 0).await;

    // A sweep checks the root, and the check hangs.
    probe.stat_gate.close();
    holding(&probe.stat_gate).await;
    // App exit waits on this: a hung check must not hold it.
    let stopped = tokio::time::timeout(Duration::from_secs(5), watch.shutdown()).await;
    // Canceled, discovery releases every watcher while the check still hangs.
    let released = tokio::time::timeout(Duration::from_secs(5), async {
        while watchers(&watch) != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    probe.stat_gate.open();
    assert!(stopped.is_ok(), "shutdown waited out a hung root check");
    assert!(released.is_ok(), "a watcher outlived shutdown while a root check hung");
}

// One worker, for the same reason: a watcher closed on that worker as
// discovery stops would leave nothing to drive the shutdown grace.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
pub(super) async fn shutdown_returns_while_a_watcher_is_slow_to_close() {
    let fx = fixture().await;
    let location = captures(&fx.library, &fx.base.join("Captures")).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    // Closing the watcher hangs, as stopping `FSEvents` on a dead share does.
    // A regression holds the only worker until this thread opens the gate,
    // well after the grace, instead of hanging the test.
    let observed = Arc::clone(&watch.observed);
    observed.releases.close();
    let opener = Arc::clone(&observed);
    std::thread::spawn(move || {
        std::thread::sleep(SHUTDOWN_GRACE * 3);
        opener.releases.open();
    });
    let started = std::time::Instant::now();
    watch.shutdown().await;
    let took = started.elapsed();
    assert!(took < SHUTDOWN_GRACE * 2, "a watcher's close held shutdown for {took:?}");
    assert!(observed.releases.held(), "the close waits off the runtime");
    observed.releases.open();
    eventually("the watcher closes once it can", || observed.watchers.load(Ordering::SeqCst) == 0)
        .await;
}

/// A location as discovery holds it once counted, with nothing new yet.
pub(super) fn counted(location: Location, root: &Path) -> Watched {
    Watched {
        stamp: inventory::root_stamp(root).unwrap(),
        root: root.to_path_buf(),
        prefixes: vec![root.to_path_buf()],
        location,
        live: None,
        known: HashMap::new(),
        vacated: HashMap::new(),
        new: HashMap::new(),
        walk: None,
        unlisted: Vec::new(),
        rescan: false,
        recount: false,
        unreadable: false,
        listed: true,
        cataloged: true,
        released: false,
        moved: None,
        held_offline: None,
    }
}

/// A counted folder moved out of the location, and a link to it took its
/// name at once: the OS watcher reports the name when it already is the
/// link, which is never followed, and the frames below it leave the count.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_link_in_place_of_a_counted_folder_forgets_the_frames_below_it() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("night/Ha_001.fits"));
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 1).await;

    let elsewhere = fx.base.join("elsewhere");
    fs::rename(root.join("night"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("night")).unwrap();
    // The folder's path was watched, so the watcher restarts and walks: the
    // count is live again once that walk reconciled it.
    live_count_is(&watch, location.id, 0).await;
}

/// The root is replaced by a link to another tree while live events name it
/// and a path below it, as the root's own watch reports the move: the
/// location goes offline, and no path below the replaced root is read
/// through the link.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_replaced_by_a_link_is_never_read_through() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("night/Ha_001.fits"));
    let (events, fed) = tokio::sync::mpsc::channel(16);
    let probe = Arc::new(Probe::default());
    *probe.feed.lock().unwrap() = Some(fed);
    // No sweep after the start: only the events find the replaced root.
    let settings = Settings { sweep: Duration::from_secs(3600), ..FAST };
    let probe_dyn = Arc::clone(&probe) as Arc<dyn RootProbe>;
    let watch = CaptureWatch::start_with(&fx.library, settings, probe_dyn);
    count_is(&watch, location.id, 1).await;

    let elsewhere = fx.base.join("elsewhere");
    frame(&elsewhere.join("night/Ha_002.fits"));
    fs::rename(&root, fx.base.join("moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
    events.try_send(named(root.join("night/Ha_002.fits"), ArtifactEventKind::Created)).unwrap();
    events.try_send(named(root.clone(), ArtifactEventKind::Modified)).unwrap();

    until(&watch, <[NewCaptureCount]>::is_empty).await;
    assert_eq!(probe.entries.load(Ordering::SeqCst), 0, "a path was read through the root's link");
}

/// An event the OS watcher would send about `path`.
pub(super) fn named(path: PathBuf, kind: ArtifactEventKind) -> ArtifactFileEvent {
    ArtifactFileEvent { path: Utf8PathBuf::from_path_buf(path).unwrap(), kind }
}

/// Discovery of `library` through `probe`, with no sweep after the start:
/// only events and walks change the watcher.
pub(super) fn probed_without_sweeps(library: &Arc<Library>, probe: &Arc<Probe>) -> CaptureWatch {
    let settings = Settings { sweep: Duration::from_secs(3600), ..FAST };
    CaptureWatch::start_with(library, settings, Arc::clone(probe) as Arc<dyn RootProbe>)
}

/// A watched folder renamed out of the location reaches discovery only as
/// its old path, as inotify and Windows report it: the watcher starts again,
/// so no watch follows the folder outside the location. A frame renamed in
/// place, which reports its old path too, never restarts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_watched_folder_moved_out_of_the_location_restarts_the_watcher() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("night/Ha_001.fits"));
    let (events, fed) = tokio::sync::mpsc::channel(16);
    let probe = Arc::new(Probe::default());
    *probe.feed.lock().unwrap() = Some(fed);
    let watch = probed_without_sweeps(&fx.library, &probe);
    count_is(&watch, location.id, 1).await;

    let (old, new) = (root.join("night/Ha_001.fits"), root.join("night/Ha_002.fits"));
    fs::rename(&old, &new).unwrap();
    events.try_send(named(old, ArtifactEventKind::Modified)).unwrap();
    events.try_send(named(new, ArtifactEventKind::Modified)).unwrap();
    eventually("both paths looked up", || probe.entries.load(Ordering::SeqCst) == 2).await;
    after(&watch, drains, 1).await;
    let started = (probe.watches.load(Ordering::SeqCst), walks(&watch));
    assert_eq!(started, (1, 1), "a frame renamed in place restarted the watcher");
    assert_eq!(new_files(&watch.counts(), location.id), Some(1));

    fs::rename(root.join("night"), fx.base.join("archive")).unwrap();
    events.try_send(named(root.join("night"), ArtifactEventKind::Modified)).unwrap();
    eventually("the watcher restarted", || probe.watches.load(Ordering::SeqCst) == 2).await;
    live_count_is(&watch, location.id, 0).await;
    assert_eq!(walks(&watch), 2);
}

/// An event that spells a counted frame's path another way `Path` holds
/// equal (here a `.` step; on Windows `/` for `\` as well) names that frame:
/// once it is gone, it leaves the count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn an_event_spelling_a_counted_path_apart_names_the_same_frame() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("night").join("Ha_001.fits"));
    let (events, fed) = tokio::sync::mpsc::channel(16);
    let probe = Arc::new(Probe::default());
    *probe.feed.lock().unwrap() = Some(fed);
    let watch = probed_without_sweeps(&fx.library, &probe);
    count_is(&watch, location.id, 1).await;

    fs::remove_file(root.join("night").join("Ha_001.fits")).unwrap();
    let spelled = root.join("night").join(".").join("Ha_001.fits");
    events.try_send(named(spelled, ArtifactEventKind::Modified)).unwrap();
    count_is(&watch, location.id, 0).await;
}

/// The OS refused to watch a folder that did not open as the watcher
/// started, and it opens by the time the walk lists it: the watcher starts
/// again at once, not at the next sweep, so the count is not published as
/// live while a listable folder is unwatched. The watchers deliver no
/// event, so only the walk can tell.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_refused_folder_the_walk_lists_in_full_restarts_the_watcher() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let night = root.join("night");
    frame(&night.join("Ha_001.fits"));
    let _unlock = Unlock(&night);
    fs::set_permissions(&night, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(fs::read_dir(&night).is_err(), "needs a user file permissions bind, not root");
    let probe = Arc::new(Probe::default());
    *probe.refused.lock().unwrap() = Some(night.clone());
    probe.deaf.store(true, Ordering::SeqCst);
    let _opens = Opens(&probe.list_gate);
    probe.list_gate.close();
    let watch = probed_without_sweeps(&fx.library, &probe);

    // The watcher started with the folder refused and unopened; the walk
    // waits until it opens.
    holding(&probe.list_gate).await;
    fs::set_permissions(&night, fs::Permissions::from_mode(0o755)).unwrap();
    probe.list_gate.open();
    eventually("the watcher restarted", || probe.watches.load(Ordering::SeqCst) == 2).await;
    // Refused again but listable: counted, not live, retried at each sweep.
    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: false }]);
}

/// The metadata of a folder above a counted frame cannot be read once, as a
/// share answers an event's lookup with a brief I/O error: the frame stays
/// counted, and the location is walked again, which finds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_frame_whose_lookup_fails_stays_counted_and_is_walked_again() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("night/Ha_001.fits"));
    let (events, fed) = tokio::sync::mpsc::channel(16);
    let probe = Arc::new(Probe::default());
    *probe.feed.lock().unwrap() = Some(fed);
    let _opens = Opens(&probe.list_gate);
    let watch = probed(&fx.library, &probe);
    count_is(&watch, location.id, 1).await;

    let failure: Box<dyn FnOnce() -> std::io::Result<()> + Send> =
        Box::new(|| Err(std::io::Error::other("the share did not answer")));
    *probe.before_stat.lock().unwrap() = Some((root.join("night"), failure));
    // The walk that follows waits at the gate, so the count seen meanwhile
    // is the one the event left.
    probe.list_gate.close();
    events.try_send(named(root.join("night/Ha_001.fits"), ArtifactEventKind::Modified)).unwrap();
    holding(&probe.list_gate).await;
    assert_eq!(new_files(&watch.counts(), location.id), Some(1), "an unobserved frame left");
    probe.list_gate.open();
    count_is(&watch, location.id, 1).await;
    assert_eq!(walks(&watch), 2);
}

/// The watcher lost events while a frame arrived: it starts again at once,
/// but the count is not live while the new watcher starts, nor until the
/// walk that follows has reconciled it, finding the frame no event reported.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_count_is_not_live_until_the_walk_after_a_restart_reconciles_it() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("night/Ha_001.fits"));
    let (events, fed) = tokio::sync::mpsc::channel(16);
    let probe = Arc::new(Probe::default());
    *probe.feed.lock().unwrap() = Some(fed);
    let (_lists, _watches) = (Opens(&probe.list_gate), Opens(&probe.watch_gate));
    let watch = probed_without_sweeps(&fx.library, &probe);
    live_count_is(&watch, location.id, 1).await;

    frame(&root.join("night/Ha_002.fits"));
    probe.list_gate.close();
    probe.watch_gate.close();
    events.try_send(named(root.clone(), ArtifactEventKind::NeedsRescan)).unwrap();
    holding(&probe.watch_gate).await;
    let held = [NewCaptureCount { location_id: location.id, new_files: 1, live: false }];
    assert_eq!(watch.counts(), held, "live while the watcher restarts");
    probe.watch_gate.open();
    holding(&probe.list_gate).await;
    assert_eq!(walks(&watch), 2, "the walk after the restart waits");
    after(&watch, drains, 1).await;
    assert_eq!(watch.counts(), held, "live while the walk reconciles");
    probe.list_gate.open();
    live_count_is(&watch, location.id, 2).await;
    assert_eq!(probe.watches.load(Ordering::SeqCst), 2, "the watcher restarted");
}

/// A folder the OS refused to watch was swapped for a link to a readable
/// folder before discovery checked whether it opens: it is no folder of the
/// tree, and no walk lists it, so the watcher stays live and is not
/// restarted for it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_refused_folder_swapped_for_a_link_is_not_opened_through_it() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let elsewhere = fx.base.join("elsewhere");
    frame(&elsewhere.join("Ha_901.fits"));
    std::os::unix::fs::symlink(&elsewhere, root.join("night")).unwrap();
    let probe = Arc::new(Probe::default());
    *probe.refused.lock().unwrap() = Some(root.join("night"));
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 0).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);
    after(&watch, sweeps, 2).await;
    let started = (probe.watches.load(Ordering::SeqCst), walks(&watch));
    assert_eq!(started, (1, 1), "restarted for a folder only a link reaches");
}

/// A folder holding counted frames moved out, and a frame took its name
/// before the next debounce tick: the move reported no removal below it.
#[tokio::test]
pub(super) async fn a_frame_in_place_of_a_counted_folder_forgets_the_frames_below_it() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let mut watched = counted(location, &root);
    let folder = Path::new("M31.fits");
    watched.recheck(&folder.join("Ha_001.fits"), Entry::Frame, None);
    watched.recheck(&folder.join("Ha_002.fits"), Entry::Frame, None);
    assert_eq!(watched.count().new_files, 2);

    watched.recheck(folder, Entry::Frame, None);
    assert_eq!(watched.new.into_values().collect::<Vec<_>>(), [folder.to_path_buf()]);
}

/// A case-only rename on a volume that folds case names one frame under two
/// spellings in one batch, in no set order: the frame found under the new
/// spelling stays counted once, though the old spelling's entry is gone.
#[tokio::test]
pub(super) async fn a_case_only_rename_keeps_its_frame_counted_once() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let mut watched = counted(location, &root);
    let volume = &mut watched.location.identity.volume;
    (volume.case, volume.normalization) =
        (PathSensitivity::Insensitive, PathSensitivity::Insensitive);
    let (old, new) = (PathBuf::from("ha_001.fits"), PathBuf::from("Ha_001.fits"));
    watched.recheck(&old, Entry::Frame, None);

    watched.recheck_all(&[(new.clone(), Entry::Frame, None), (old, Entry::Other, None)]);
    assert_eq!(watched.new.into_values().collect::<Vec<_>>(), [new]);
}

/// Astra n2ikv fix3 repro 2b (PIX-FR-01): a live event for a known frame is an
/// observation that its bytes may have changed, even when its size and mtime
/// are kept: the frame's content identity is invalidated, so its record can
/// no longer read valid.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_live_event_for_a_known_frame_invalidates_its_content_identity() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let known = root.join("Ha_001.fits");
    frame(&known);
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let catalog = fx.library.catalog();
    let asset = catalog.location_assets(location.id).await.unwrap()[0].id;
    catalog.verify_digest(asset, crate::library::InventoryProbe::default()).await.unwrap();
    assert!(catalog.content_identity(asset).await.unwrap().current_digest.is_some());
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    // Rewrite the known frame in place, keeping size and mtime, then add a
    // sentinel the count shows once the events were drained.
    let modified = fs::metadata(&known).unwrap().modified().unwrap();
    let mut bytes = fs::read(&known).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    fs::write(&known, &bytes).unwrap();
    fs::File::options().write(true).open(&known).unwrap().set_modified(modified).unwrap();
    frame(&root.join("sentinel.fits"));
    count_is(&watch, location.id, 1).await;
    let identity = catalog.content_identity(asset).await.unwrap();
    assert_eq!(identity.current_digest, None, "the known frame's identity was invalidated");
}
