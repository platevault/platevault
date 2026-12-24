// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn watching_starts_when_a_location_is_added() {
    let fx = fixture().await;
    let watch = watch(&fx.library);
    after(&watch, sweeps, 1).await;
    assert_eq!(watch.counts(), Vec::<NewCaptureCount>::new());

    let root = fx.base.join("Captures");
    frame(&root.join("Ha_001.fits"));
    let location = captures(&fx.library, &root).await;

    count_is(&watch, location.id, 1).await;
    assert_eq!(watchers(&watch), 1);
    // Calibration locations are not Captures: a sweep after the
    // registration leaves them unwatched.
    let darks = fx.base.join("Darks");
    fs::create_dir_all(&darks).unwrap();
    fx.library
        .register_location(NativePath::from_path(&darks), "Darks".into(), LocationRole::Calibration)
        .await
        .unwrap();
    after(&watch, sweeps, 1).await;
    assert_eq!(watch.counts().len(), 1);
    assert_eq!(watchers(&watch), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn watching_stops_when_a_location_is_retired() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    let review = fx.library.review_retire_location(location.id).await.unwrap();
    fx.library.retire_location(review.id, location.id, review.expected_revision).await.unwrap();

    until(&watch, <[NewCaptureCount]>::is_empty).await;
    watchers_are(&watch, 0).await;
    // No sweep starts it again.
    frame(&root.join("Ha_001.fits"));
    after(&watch, sweeps, 2).await;
    assert_eq!(watch.counts(), Vec::<NewCaptureCount>::new());
    assert_eq!(watchers(&watch), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn watching_stops_when_a_location_leaves_the_catalog() {
    use sqlx::Connection as _;

    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    // No library command removes a location; any other removal is seen at
    // the next sweep.
    let url = format!("sqlite://{}", fx.base.join("catalog.sqlite").display());
    let mut connection = sqlx::SqliteConnection::connect(&url).await.unwrap();
    sqlx::query("DELETE FROM locations WHERE id = ?1")
        .bind(location.id.to_string())
        .execute(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();

    until(&watch, <[NewCaptureCount]>::is_empty).await;
    watchers_are(&watch, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn watching_follows_a_remapped_location_to_its_new_root() {
    let fx = fixture().await;
    let old = fx.base.join("Captures");
    let location = captures(&fx.library, &old).await;
    frame(&old.join("Ha_001.fits"));
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;
    // A frame only the old root holds.
    frame(&old.join("Ha_old.fits"));
    count_is(&watch, location.id, 1).await;

    let copy = copy_of(&old, &fx.base.join("Captures copy"));
    remap(&fx.library, location.id, &copy).await;

    // The walk of the new root starts it again from what the catalog holds.
    eventually("the new root walked", || walks(&watch) >= 2).await;
    count_is(&watch, location.id, 0).await;
    frame(&copy.join("Ha_002.fits"));
    frame(&copy.join("Ha_003.fits"));
    count_is(&watch, location.id, 2).await;
    watchers_are(&watch, 1).await;
}

/// A copy at `to` of the frame `Ha_001.fits` that `from` holds.
pub(super) fn copy_of(from: &Path, to: &Path) -> PathBuf {
    fs::create_dir_all(to).unwrap();
    fs::copy(from.join("Ha_001.fits"), to.join("Ha_001.fits")).unwrap();
    to.to_path_buf()
}

/// Remap `location` to `to`, which holds what the catalog holds there.
pub(super) async fn remap(library: &Arc<Library>, location: Uuid, to: &Path) {
    let current = library.catalog().location(location).await.unwrap();
    let review = library
        .review_remap(location, current.decision_revision, NativePath::from_path(to))
        .await
        .unwrap();
    assert!(review.blocked.is_empty(), "{:?}", review.blocked);
    library.apply_remap(review.id, current.decision_revision).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn watching_follows_a_reselected_location_to_its_new_path() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    // No sweep runs after the start: the reselection itself moves the watch.
    let slow = Settings { sweep: Duration::from_secs(3600), ..FAST };
    let watch = CaptureWatch::start_with(&fx.library, slow, Arc::new(OsProbe));
    count_is(&watch, location.id, 1).await;

    // The folder moved; reselecting it there follows it.
    let moved = fx.base.join("Archive/Captures");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&root, &moved).unwrap();
    let current = fx.library.catalog().location(location.id).await.unwrap();
    fx.library
        .reselect_location(location.id, current.decision_revision, NativePath::from_path(&moved))
        .await
        .unwrap();

    eventually("the new path walked", || walks(&watch) >= 2).await;
    live_count_is(&watch, location.id, 1).await;
    let walked = walks(&watch);
    frame(&moved.join("Ha_002.fits"));
    live_count_is(&watch, location.id, 2).await;
    assert_eq!(walks(&watch), walked, "counted live at the new path");
    watchers_are(&watch, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn an_offline_root_releases_its_watch_and_is_only_checked_each_sweep() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    let probe = Arc::new(Probe::default());
    let watch = probed(&fx.library, &probe);
    count_is(&watch, location.id, 1).await;
    assert_eq!(watchers(&watch), 1);

    // The drive goes away: its mount point is gone.
    let unplugged = fx.base.join("unplugged");
    fs::rename(&root, &unplugged).unwrap();
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    watchers_are(&watch, 0).await;

    let (stats, validations) =
        (probe.stats.load(Ordering::SeqCst), probe.validations.load(Ordering::SeqCst));
    after(&watch, sweeps, 10).await;
    // Ten sweeps, plus the one under way when counting started and the one
    // whose start ended the wait.
    let stats = probe.stats.load(Ordering::SeqCst) - stats;
    assert!(stats <= 12, "one stat per sweep at most, not a loop: {stats} in 10 sweeps");
    assert_eq!(
        probe.validations.load(Ordering::SeqCst),
        validations,
        "an absent root is not queried"
    );

    // Back online, with what arrived meanwhile.
    frame(&unplugged.join("Ha_002.fits"));
    fs::rename(&unplugged, &root).unwrap();
    count_is(&watch, location.id, 2).await;
    watchers_are(&watch, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_watcher_slow_to_stop_holds_up_no_discovery() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    // The drive goes away, and stopping its watcher hangs.
    let releases = &watch.observed().releases;
    let _opens = Opens(releases);
    releases.close();
    fs::rename(&root, fx.base.join("unplugged")).unwrap();
    // Discovery goes on meanwhile: the location leaves the counts at once.
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    holding(releases).await;
    assert_eq!(watchers(&watch), 1, "still stopping");
    releases.open();
    watchers_are(&watch, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_refused_root_is_not_queried_again_until_it_changes() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let watch = probed(&fx.library, &probe);
    count_is(&watch, location.id, 0).await;

    // Another folder now sits at the registered path.
    fs::rename(&root, fx.base.join("moved")).unwrap();
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    let before = probe.validations.load(Ordering::SeqCst);
    fs::create_dir_all(&root).unwrap();
    frame(&root.join("Ha_001.fits"));
    eventually("the new folder is checked", || probe.validations.load(Ordering::SeqCst) > before)
        .await;
    after(&watch, sweeps, 10).await;
    assert_eq!(probe.validations.load(Ordering::SeqCst), before + 1, "refused once, not again");
    assert_eq!(watch.counts(), Vec::<NewCaptureCount>::new());
    assert_eq!(watchers(&watch), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_that_could_not_be_checked_is_checked_again_at_the_next_sweep() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    let probe = Arc::new(Probe::default());
    // The volume query fails once, while the root itself is unchanged.
    probe.unobserved.store(1, Ordering::SeqCst);
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
    assert_eq!(probe.validations.load(Ordering::SeqCst), 2, "refused once, then checked again");
}

/// The root's canonical path cannot be resolved once, as when a linked
/// folder above it briefly does not answer: on macOS it is not watched
/// without it, since `FSEvents` would name its events by that path, but
/// checked again and counted at the next sweep.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_whose_canonical_path_fails_is_checked_again_at_the_next_sweep() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    let probe = Arc::new(Probe::default());
    probe.uncanonical.store(1, Ordering::SeqCst);
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
    assert_eq!(probe.canonicals.load(Ordering::SeqCst), 2, "failed once, then resolved again");
    assert_eq!((probe.watches.load(Ordering::SeqCst), walks(&watch)), (1, 1));
}

/// Elsewhere events name the watched path itself, and `canonicalize` fails
/// for good on some Windows volume drivers: a root whose canonical path
/// cannot be resolved is watched and counted at once, without it.
#[cfg(not(target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_whose_canonical_path_fails_is_watched_without_it() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    let probe = Arc::new(Probe::default());
    probe.uncanonical.store(usize::MAX, Ordering::SeqCst);
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
    assert_eq!(probe.canonicals.load(Ordering::SeqCst), 1, "not checked again");
    frame(&root.join("Ha_002.fits"));
    count_is(&watch, location.id, 2).await;
}

/// A folder the walk cannot list. When it becomes readable no event need
/// bring its files in (`FSEvents` may report the change of mode, inotify
/// reports none below a folder it could not watch), so the watchers here
/// deliver none, and a sweep lists it again.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_folder_the_walk_could_not_list_is_walked_once_it_can_be() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let locked = root.join("night");
    frame(&locked.join("Ha_001.fits"));
    let _unlock = Unlock(&locked);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(fs::read_dir(&locked).is_err(), "needs a user file permissions bind, not root");
    let probe = Arc::new(Probe::default());
    probe.deaf.store(true, Ordering::SeqCst);
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 0).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);
    after(&watch, sweeps, 2).await;
    let walked = walks(&watch);
    assert_eq!(walked, 1, "an unreadable folder is not walked again while it stays so");

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
}

/// A folder that lists its names but none of its entries' metadata (read
/// without search permission, as a network share that errors per entry): the
/// walk keeps it incomplete, a sweep lists it again rather than rewalking
/// while it stays so, and walks the location once it lists in full.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_folder_listed_only_in_part_is_walked_once_it_lists_in_full() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let night = root.join("night");
    frame(&night.join("Ha_001.fits"));
    let _unlock = Unlock(&night);
    fs::set_permissions(&night, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(fs::read_dir(&night).is_ok(), "its names list");
    assert!(fs::symlink_metadata(night.join("Ha_001.fits")).is_err(), "needs a user, not root");
    let probe = Arc::new(Probe::default());
    probe.deaf.store(true, Ordering::SeqCst);
    let watch = probed(&fx.library, &probe);

    let counts = count_is(&watch, location.id, 0).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);
    after(&watch, sweeps, 2).await;
    assert_eq!(walks(&watch), 1, "not walked again while it lists only in part");

    fs::set_permissions(&night, fs::Permissions::from_mode(0o755)).unwrap();
    let counts = count_is(&watch, location.id, 1).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: true }]);
}

/// A counted folder made unreadable leaves the count, as the next scan
/// cannot read it, and returns to it once readable: the watcher reports the
/// folder's permission change, while no event names the files below it. A
/// frame added to a readable folder is still counted live, without a walk.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_counted_folder_made_unreadable_leaves_the_count_until_it_is_readable() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let night = root.join("night");
    frame(&night.join("Ha_001.fits"));
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 1).await;
    frame(&night.join("Ha_002.fits"));
    count_is(&watch, location.id, 2).await;
    assert_eq!(walks(&watch), 1, "a new frame is counted live");

    let _unlock = Unlock(&night);
    fs::set_permissions(&night, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(fs::read_dir(&night).is_err(), "needs a user file permissions bind, not root");
    let counts = count_is(&watch, location.id, 0).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 0, live: true }]);

    fs::set_permissions(&night, fs::Permissions::from_mode(0o755)).unwrap();
    count_is(&watch, location.id, 2).await;
}

/// A root that is not UTF-8 cannot be watched (Linux only: macOS refuses
/// such names), so every sweep walks it again and its count follows.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_that_is_not_utf8_is_walked_again_at_every_sweep() {
    use std::os::unix::ffi::OsStrExt;
    let fx = fixture().await;
    let root = fx.base.join(std::ffi::OsStr::from_bytes(b"Captures \xff"));
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 1).await;
    assert_eq!(watchers(&watch), 0, "never watched");

    frame(&root.join("Ha_002.fits"));
    let counts = count_is(&watch, location.id, 2).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 2, live: false }]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_released_location_touches_its_volume_no_more_until_reattached() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    let probe = Arc::new(Probe::default());
    let watch = probed(&fx.library, &probe);
    count_is(&watch, location.id, 1).await;

    // Its drive is about to be ejected: released before this returns.
    watch.release(location.id, &root).await;
    assert_eq!(watchers(&watch), 0, "no watcher holds the volume");
    let counts = until(&watch, |counts| counts.iter().all(|count| !count.live)).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 1, live: false }]);
    // No sweep or event touches the root meanwhile.
    let touched =
        |probe: &Probe| (probe.stats.load(Ordering::SeqCst), probe.watches.load(Ordering::SeqCst));
    let (before, walked) = (touched(&probe), walks(&watch));
    frame(&root.join("Ha_002.fits"));
    after(&watch, sweeps, 2).await;
    assert_eq!((touched(&probe), walks(&watch)), (before, walked));
    assert_eq!(new_files(&watch.counts(), location.id), Some(1));

    // The eject was refused: watched again, with what arrived meanwhile.
    watch.reattach(location.id, &root);
    let counts = count_is(&watch, location.id, 2).await;
    assert_eq!(counts, [NewCaptureCount { location_id: location.id, new_files: 2, live: true }]);
    watchers_are(&watch, 1).await;
    frame(&root.join("Ha_003.fits"));
    count_is(&watch, location.id, 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_returns_once_the_walk_in_flight_ended() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let _opens = Opens(&probe.list_gate);
    probe.list_gate.close();
    let watch = probed(&fx.library, &probe);
    holding(&probe.list_gate).await;

    // The start-up walk still lists the volume: the release waits for it.
    let release = watch.release(location.id, &root);
    tokio::pin!(release);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while a walk still listed the volume");
    probe.list_gate.open();
    tokio::time::timeout(Duration::from_secs(5), release).await.expect("released after the walk");
    assert_eq!(watchers(&watch), 0);
    after(&watch, sweeps, 1).await;
    assert_eq!(watch.counts(), Vec::<NewCaptureCount>::new(), "its walk never counted");
}

/// App exit (the desktop shell stops discovery, then the window thread a
/// release blocks) never waits on a release whose walk hangs: it returns
/// once discovery is asked to stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_held_by_a_hung_walk_returns_once_discovery_stops() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let _opens = Opens(&probe.list_gate);
    probe.list_gate.close();
    let watch = probed(&fx.library, &probe);
    holding(&probe.list_gate).await;
    let release = watch.release(location.id, &root);
    tokio::pin!(release);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while a walk still listed the volume");

    // The walk still hangs as the app exits; its gate opens only once the
    // test ends.
    let exit = async {
        tokio::join!(watch.shutdown(), release);
    };
    let bounded = tokio::time::timeout(SHUTDOWN_GRACE * 2, exit).await;
    assert!(bounded.is_ok(), "a release held by a hung walk held up exit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_waits_for_a_watcher_still_closing() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let watch = probed(&fx.library, &probe);
    count_is(&watch, location.id, 0).await;

    // A new folder restarts the watcher: the old one is slow to close, and
    // no new one starts.
    let releases = &watch.observed().releases;
    let _opens = Opens(releases);
    releases.close();
    probe.failing.store(1000, Ordering::SeqCst);
    fs::create_dir(root.join("2026-10-16")).unwrap();
    holding(releases).await;

    // Only the closing watcher holds the volume, and the release waits for it.
    let release = watch.release(location.id, &root);
    tokio::pin!(release);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while a closing watcher still held the volume");
    releases.open();
    tokio::time::timeout(Duration::from_secs(5), release).await.expect("released once it closed");
    assert_eq!(watchers(&watch), 0);
}

/// A release waits for every call still in flight on its root's volume,
/// whichever location it served: here the watcher a retired location let go
/// of, beside the released root on the same volume. The released location
/// holds no watcher, so it has nothing of its own to wait for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_release_waits_for_a_watcher_another_location_closes_on_its_volume() {
    let fx = fixture().await;
    let (root_a, root_b) = (fx.base.join("A"), fx.base.join("B"));
    let a = captures(&fx.library, &root_a).await;
    let probe = Arc::new(Probe::default());
    let watch = probed(&fx.library, &probe);
    count_is(&watch, a.id, 0).await;
    watchers_are(&watch, 1).await;
    probe.failing.store(1000, Ordering::SeqCst);
    let b = captures(&fx.library, &root_b).await;
    count_is(&watch, b.id, 0).await;
    assert_eq!(watchers(&watch), 1, "only A holds a watcher");

    // A retires, and its watcher is slow to close.
    let releases = &watch.observed().releases;
    let _opens = Opens(releases);
    releases.close();
    let review = fx.library.review_retire_location(a.id).await.unwrap();
    fx.library.retire_location(review.id, a.id, review.expected_revision).await.unwrap();
    holding(releases).await;

    let release = watch.release(b.id, &root_b);
    tokio::pin!(release);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while another location's watcher closed on its volume");
    releases.open();
    tokio::time::timeout(Duration::from_secs(5), release).await.expect("released once it closed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_root_is_named_from_the_start_of_its_watch_until_it_leaves() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let _opens = Opens(&probe.list_gate);
    probe.list_gate.close();
    let watch = probed(&fx.library, &probe);
    let roots = || watch.subscribe_roots().borrow().clone();
    let named = [named_root(&location, &root)];

    // The first walk still lists the volume, so nothing is counted, but the
    // root is named: a removal of its volume can be followed.
    holding(&probe.list_gate).await;
    assert_eq!(watch.counts(), Vec::<NewCaptureCount>::new());
    assert_eq!(roots(), named);
    probe.list_gate.open();
    count_is(&watch, location.id, 0).await;

    // Named while its volume is being removed, and no longer once it is.
    watch.release(location.id, &root).await;
    assert_eq!(roots(), named);
    watch.gone(location.id, &root);
    eventually("the root leaves with its location", || roots().is_empty()).await;
}

/// How [`CaptureWatch::subscribe_roots`] names `root`, a root of `location`.
pub(super) fn named_root(location: &Location, root: &Path) -> WatchedRoot {
    WatchedRoot {
        location_id: location.id,
        root: root.to_path_buf(),
        volume_kind: location.volume_kind,
        folder: inventory::root_stamp(root).and_then(RootStamp::folder),
    }
}

/// A location retired while its walk still lists and its watcher still
/// closes, as on a slow volume: its root stays named until both returned, so
/// a removal of its volume is still followed, and a release waits for both.
/// The root leaves once they returned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_retired_root_stays_named_until_its_walk_and_watcher_close_returned() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let _lists = Opens(&probe.list_gate);
    probe.list_gate.close();
    let watch = probed(&fx.library, &probe);
    let releases = &watch.observed().releases;
    let _closes = Opens(releases);
    releases.close();
    let roots = || watch.subscribe_roots().borrow().clone();
    let named = [named_root(&location, &root)];
    holding(&probe.list_gate).await;
    watchers_are(&watch, 1).await;

    let review = fx.library.review_retire_location(location.id).await.unwrap();
    fx.library.retire_location(review.id, location.id, review.expected_revision).await.unwrap();
    holding(releases).await;
    let release = watch.release(location.id, &root);
    tokio::pin!(release);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while its walk listed and its watcher closed");
    assert_eq!(roots(), named, "unnamed while its walk listed and its watcher closed");

    releases.open();
    watchers_are(&watch, 0).await;
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while its walk still listed");
    assert_eq!(roots(), named, "unnamed while its walk still listed");

    probe.list_gate.open();
    tokio::time::timeout(Duration::from_secs(5), release)
        .await
        .expect("released once both returned");
    eventually("the root leaves once both returned", || roots().is_empty()).await;
}

/// A walk and a watcher close still in flight a sweep after their location
/// retired, as on a share whose server went away, are each logged once, not
/// before, while their root stays named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_call_still_in_flight_a_sweep_after_it_was_let_go_is_logged_once() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let probe = Arc::new(Probe::default());
    let _lists = Opens(&probe.list_gate);
    probe.list_gate.close();
    let watch = probed(&fx.library, &probe);
    let releases = &watch.observed().releases;
    let _closes = Opens(releases);
    releases.close();
    holding(&probe.list_gate).await;
    watchers_are(&watch, 1).await;
    let stuck = || watch.observed().stuck.load(Ordering::SeqCst);

    let retired = Instant::now();
    let review = fx.library.review_retire_location(location.id).await.unwrap();
    fx.library.retire_location(review.id, location.id, review.expected_revision).await.unwrap();
    holding(releases).await;
    eventually("the walk and the watcher close logged", || stuck() == 2).await;
    assert!(retired.elapsed() >= FAST.sweep, "logged before a sweep passed");
    after(&watch, sweeps, 2).await;
    assert_eq!(stuck(), 2, "each logged once");
    assert_eq!(watch.subscribe_roots().borrow().clone(), [named_root(&location, &root)]);

    releases.open();
    probe.list_gate.open();
    eventually("the root leaves once both returned", || {
        watch.subscribe_roots().borrow().is_empty()
    })
    .await;
    assert_eq!(stuck(), 2);
}

/// A remapped location's old root stays named beside its new one while its
/// watcher still closes. A removal of the old root's volume waits for that
/// close, and lets go of the new root's watch as well, which may be on that
/// volume: only the old root stays named until the removal is decided.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_remapped_location_names_its_old_root_until_its_watcher_closed() {
    let fx = fixture().await;
    let old = fx.base.join("Captures");
    let location = captures(&fx.library, &old).await;
    frame(&old.join("Ha_001.fits"));
    assert_eq!(scan_to_end(&fx.library, location.id).await.state, ScanState::Completed);
    // Only the notice ends the wait for the removal.
    let settings = Settings { removal_wait: Duration::from_secs(3600), ..FAST };
    let watch = CaptureWatch::start_with(&fx.library, settings, Arc::new(OsProbe));
    live_count_is(&watch, location.id, 0).await;
    let releases = &watch.observed().releases;
    let _opens = Opens(releases);
    releases.close();
    let roots = || watch.subscribe_roots().borrow().clone();

    let copy = copy_of(&old, &fx.base.join("Captures copy"));
    remap(&fx.library, location.id, &copy).await;
    holding(releases).await;
    eventually("the new root walked", || walks(&watch) >= 2).await;
    live_count_is(&watch, location.id, 0).await;
    let remapped = fx.library.catalog().location(location.id).await.unwrap();
    assert_eq!(roots(), [named_root(&location, &old), named_root(&remapped, &copy)]);

    // The old root's volume is to be removed: the release waits for its
    // watcher's close, and lets go of the new root's watch too.
    let release = watch.release(location.id, &old);
    tokio::pin!(release);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut release).await;
    assert!(early.is_err(), "released while the old root's watcher still closed");
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    releases.open();
    tokio::time::timeout(Duration::from_secs(5), release).await.expect("released once it closed");
    assert_eq!(watchers(&watch), 0, "a watcher holds the new root after the release");
    eventually("the old root named alone once both watchers closed", || {
        roots() == [named_root(&location, &old)]
    })
    .await;

    // The old root's volume is gone: the new root is watched and counted
    // live.
    watch.gone(location.id, &old);
    frame(&copy.join("Ha_002.fits"));
    live_count_is(&watch, location.id, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn a_removed_volume_goes_offline_at_once_and_returns_at_a_sweep() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    let watch = watch(&fx.library);
    count_is(&watch, location.id, 0).await;

    // Ejected: gone without waiting for a sweep to find the root missing,
    // even though the root is still there.
    watch.release(location.id, &root).await;
    watch.gone(location.id, &root);
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    assert_eq!(watchers(&watch), 0);
    // Plugged back in: the next sweep starts it again.
    frame(&root.join("Ha_001.fits"));
    count_is(&watch, location.id, 1).await;
    watchers_are(&watch, 1).await;
}

/// Reselecting an offline location at the path it is back at checks its
/// root at once: it is counted live without waiting for a sweep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
pub(super) async fn reselecting_an_offline_root_at_its_path_watches_it_without_a_sweep() {
    let fx = fixture().await;
    let root = fx.base.join("Captures");
    let location = captures(&fx.library, &root).await;
    frame(&root.join("Ha_001.fits"));
    // No sweep runs after the start.
    let slow = Settings { sweep: Duration::from_secs(3600), ..FAST };
    let probe = Arc::new(Probe::default());
    let watch =
        CaptureWatch::start_with(&fx.library, slow, Arc::clone(&probe) as Arc<dyn RootProbe>);
    count_is(&watch, location.id, 1).await;
    // Ejected: offline at once.
    watch.release(location.id, &root).await;
    watch.gone(location.id, &root);
    until(&watch, <[NewCaptureCount]>::is_empty).await;
    let swept = sweeps(watch.observed()).load(Ordering::SeqCst);

    // Plugged back in at the same path, and reselected there.
    let current = fx.library.catalog().location(location.id).await.unwrap();
    fx.library
        .reselect_location(location.id, current.decision_revision, NativePath::from_path(&root))
        .await
        .unwrap();

    live_count_is(&watch, location.id, 1).await;
    watchers_are(&watch, 1).await;
    assert_eq!(sweeps(watch.observed()).load(Ordering::SeqCst), swept, "no sweep started it");
}
