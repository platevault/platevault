// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! STO-IMP-FR-06, reviews r5 to r7 of #2407: a reference model of source
//! availability and digest validity, written from the spec and the accepted
//! plan alone (no code), checked against the library on every event sequence
//! up to a depth, on a volume that keeps a change time and on one that keeps
//! none. Two previews of one folder (A through `share/card`, B through a
//! linked parent) and a started import I of it are open at once.
//!
//! The model's rules, with their spec lines (numbers are the model's; the
//! full model with its spec-silent list is the r7 report of #2407, R15' and
//! R19 the r8 report):
//!
//! - R1 One folder, one history: every spelling and every preview or import
//!   of the folder shares its generation. Spec silent; conservative.
//! - R2 A disconnect or reconnect nothing looks at changes nothing
//!   (071:118 STO-IMP-FR-01, 064:108 LIB-FR-19: `PlateVault` mounts nothing).
//! - R3' Every look records, whichever operation takes it: reading a preview,
//!   Check again, the saved-source list, a started import's view or run. A
//!   look that finds no folder is a loss: the generation moves (071:80
//!   STO-IMP-AC-09, 071:87 STO-IMP-AC-15, 071:123 STO-IMP-FR-06). A started
//!   import's look reaching other previews is spec silent (S13).
//! - R3'' A started import's own items keep what Start recorded (071:120
//!   STO-IMP-FR-03, 071:121 STO-IMP-FR-04).
//! - R6 The root going missing during a listing is a loss (071:123, 064:54).
//! - R8' Reading a preview computes no digest: it shows one only while the
//!   generation it was confirmed in is current and this look found the
//!   folder, else Not hashed (064:97 LIB-FR-08, 071:120; spec silent, S3).
//! - R13 Check again reuses a finished digest, without reading the file, when
//!   its stats and its change time are as they were read, across an observed
//!   unmount too (plan:285, 064:108 LIB-FR-19, 064:54 LIB-AC-20), and
//!   confirms it in the current generation for that preview only (R17).
//! - R14 A file whose change time moved is read again, loss or not; size and
//!   mtime alone never prove it unchanged (071:43 STO-AC-15, 064:48
//!   LIB-AC-14). The change time as the indicator is spec silent (S11).
//! - R15' (r8, correction 7) On a volume that keeps no change time, matching
//!   size, mtime and file ID keep a finished digest across an unmount and
//!   return: hashing "does not rehash completed ones" (064:54 LIB-AC-20,
//!   064:108 LIB-FR-19). A write that keeps them is seen at execution
//!   (071:43 STO-AC-15, 071:121 STO-IMP-FR-04), not by Check again.
//! - R19 (r8) A run that stops on an offline source records the look that
//!   stopped it, not a later one: a source back by the time the stop is
//!   recorded still leaves its loss (071:123 STO-IMP-FR-06). A stop on a
//!   destination alone records the source as present.
#![cfg(unix)]

mod support;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use platevault_core::custody::trash::{MoveRefused, OsTrash};
use platevault_core::import::ImportCheck;
use platevault_core::library::Library;
use platevault_core::*;
use uuid::Uuid;

const FILE: &str = "light_001.fits";

const CHECK: ImportCheck = ImportCheck {
    settle_interval: Duration::from_millis(5),
    between_checks: None,
    after_hash: Some(count_read),
    before_listing: None,
    change_time: None,
    after_offline: None,
    after_step: None,
    fail_write: None,
};

/// A volume that keeps no change time (FAT, exFAT, `WebDAV`, SMB without
/// server file IDs).
const UNSTAMPED: ImportCheck = ImportCheck { change_time: Some(no_change_time), ..CHECK };

fn no_change_time(_: &Path) -> Option<i64> {
    None
}

/// A run whose look finds the share away, with the share back before the
/// run records the stop.
const RETURNING: ImportCheck = ImportCheck { after_offline: Some(reconnect_root), ..CHECK };

fn reconnect_root(root: &Path) {
    fs::rename(unmounted_of(root), root).unwrap();
}

/// Check again with the share dropped (and the file rewritten, size and
/// mtime kept) between its first look and the listing of the root.
const fn losing_root(check: ImportCheck) -> ImportCheck {
    ImportCheck { before_listing: Some(drop_root), ..check }
}

/// Files read, per sequence folder (`seq-…`, the path component every root
/// of a sequence carries, whatever spelling or canonical form it is read
/// through).
static READS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Mutex::default);

fn sequence_of(root: &Path) -> String {
    root.components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .find(|part| part.starts_with("seq-"))
        .expect("a sequence root")
}

fn count_read(root: &Path) {
    *READS.lock().unwrap().entry(sequence_of(root)).or_default() += 1;
}

fn reads(sequence: &str) -> usize {
    READS.lock().unwrap().get(sequence).copied().unwrap_or(0)
}

fn unmounted_of(card: &Path) -> PathBuf {
    card.with_file_name("card (unmounted)")
}

fn drop_root(root: &Path) {
    fs::rename(root, unmounted_of(root)).unwrap();
    rewrite_keeping_size_and_mtime(&unmounted_of(root).join(FILE));
}

/// Change the last byte and restore the modification time.
fn rewrite_keeping_size_and_mtime(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] = bytes[last].wrapping_add(1);
    fs::write(path, &bytes).unwrap();
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
}

/// Flip the owner's execute bit: the change time moves, bytes and mtime stay.
fn flip_execute_bit(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).unwrap().permissions().mode();
    fs::set_permissions(path, fs::Permissions::from_mode(mode ^ 0o100)).unwrap();
}

// ── Reference model (spec and plan only) ────────────────────────────────────

/// The source volume of a sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Volume {
    /// Keeps a change time (ext4, xfs, APFS, NFS, SMB with file IDs).
    Stamped,
    /// Keeps none (R15').
    Unstamped,
}

/// How a preview spells the one source folder `share/card`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelling {
    /// `share/card`: preview A, the saved source and import I.
    Real,
    /// `link-to-share/card`, through a link to the share's parent: preview B.
    Linked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// The share drops and the file is rewritten, size and mtime kept: only
    /// the bytes or the change time can tell.
    Disconnect,
    /// The share drops; the bytes stay as they are.
    Unmount,
    /// The file is rewritten in place, size and mtime kept; no loss.
    WriteInPlace,
    Reconnect,
    /// The link spelling stops resolving; the share stays.
    AliasLoss,
    AliasGain,
    /// Read the preview made through this spelling.
    Preview(Spelling),
    /// Check again on that preview: look, list, reuse or read each file.
    Probe(Spelling),
    /// Check again through `Real`; the root goes missing (the file rewritten)
    /// before the listing.
    RootLostInListing,
    /// List the saved sources (`share/card` is saved).
    SourceList,
    /// Read the started import I.
    ImportView,
    /// Run I while the share is away: it interrupts.
    Run,
    /// Run I while the share is away; the share is back before the run
    /// records the stop (R19).
    RunReturning,
    /// Flip the file's execute bit (replays only): the change time moves, the
    /// bytes and mtime stay.
    Chmod,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum File {
    /// The digest of this version of the file's bytes.
    Digest(u32),
    /// Not hashed: Check again reads it (or confirms it) before Start.
    NotHashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Nothing,
    Preview {
        available: bool,
        file: File,
    },
    /// Check again: the digest shown, and whether the file was read.
    Checked {
        file: File,
        read: bool,
    },
    /// Check again found no folder.
    Offline,
    /// Any other error: the model has none.
    Failed,
    Listed {
        available: bool,
    },
    /// I's view: availability, and its file as Start recorded it.
    ImportShown {
        available: bool,
        file: File,
    },
    Ran {
        available: bool,
    },
}

/// A preview's digest: the version read, the change time it was read or
/// confirmed at, and the generation it was read or last confirmed in.
#[derive(Clone, Copy, Debug)]
struct Digest {
    version: u32,
    stamp: u32,
    generation: u64,
}

#[derive(Clone, Debug)]
struct Model {
    volume: Volume,
    mounted: bool,
    linked: bool,
    /// The file's bytes.
    version: u32,
    /// The file's change time: every write or metadata change moves it.
    stamp: u32,
    /// The folder's generation: moves on every observed loss (R3', R6).
    generation: u64,
    /// The last look, through any spelling, found the folder (R8').
    last_present: bool,
    /// Per preview (A `Real`, B `Linked`), R17.
    digests: [Digest; 2],
}

impl Model {
    fn new(volume: Volume) -> Self {
        Self {
            volume,
            mounted: true,
            linked: true,
            version: 0,
            stamp: 0,
            generation: 0,
            last_present: true,
            digests: [Digest { version: 0, stamp: 0, generation: 0 }; 2],
        }
    }

    fn resolves(&self, spelling: Spelling) -> bool {
        self.mounted && (spelling == Spelling::Real || self.linked)
    }

    /// R3': a look through `spelling`, by any operation.
    fn look(&mut self, spelling: Spelling) -> bool {
        let present = self.resolves(spelling);
        if !present {
            self.generation += 1;
        }
        self.last_present = present;
        present
    }

    /// The generator's alphabet. Reading B, the saved-source list and Chmod
    /// stay out of it (they are replayed below; B's view and the list ran at
    /// depth 5 in r6), so depth 5 fits a run. A look event right after the
    /// same look event sees the same world and is left out.
    fn enabled(&self, last: Option<Event>) -> Vec<Event> {
        let mut events = Vec::new();
        if self.mounted {
            events.extend([Event::Disconnect, Event::Unmount, Event::WriteInPlace]);
        } else {
            events.extend([Event::Reconnect, Event::Run, Event::RunReturning]);
        }
        events.push(if self.linked { Event::AliasLoss } else { Event::AliasGain });
        events.extend([
            Event::Preview(Spelling::Real),
            Event::Probe(Spelling::Real),
            Event::Probe(Spelling::Linked),
        ]);
        if self.mounted {
            events.push(Event::RootLostInListing);
        }
        events.push(Event::ImportView);
        events.retain(|&event| {
            Some(event) != last
                || !matches!(
                    event,
                    Event::Preview(_) | Event::Probe(_) | Event::ImportView | Event::Run
                )
        });
        events
    }

    /// A write that keeps size and mtime.
    fn rewrite(&mut self) {
        self.version += 1;
        self.stamp += 1;
    }

    fn apply(&mut self, event: Event) -> Outcome {
        match event {
            Event::Disconnect => {
                self.mounted = false;
                self.rewrite();
                Outcome::Nothing
            }
            Event::Unmount => {
                self.mounted = false;
                Outcome::Nothing
            }
            Event::WriteInPlace => {
                self.rewrite();
                Outcome::Nothing
            }
            Event::Chmod => {
                self.stamp += 1;
                Outcome::Nothing
            }
            Event::Reconnect => {
                self.mounted = true;
                Outcome::Nothing
            }
            Event::AliasLoss => {
                self.linked = false;
                Outcome::Nothing
            }
            Event::AliasGain => {
                self.linked = true;
                Outcome::Nothing
            }
            Event::Preview(spelling) => {
                let available = self.look(spelling);
                let digest = self.digests[spelling as usize];
                let shown = self.last_present && digest.generation == self.generation;
                let file = if shown { File::Digest(digest.version) } else { File::NotHashed };
                Outcome::Preview { available, file }
            }
            Event::Probe(spelling) => {
                if !self.look(spelling) {
                    return Outcome::Offline;
                }
                let (version, stamp, generation) = (self.version, self.stamp, self.generation);
                let digest = &mut self.digests[spelling as usize];
                // R13/R14: a stamped volume reads a file whose change time
                // moved; R15': an unstamped one keeps it on its stats, which
                // every event here keeps.
                let read = self.volume == Volume::Stamped && digest.stamp != stamp;
                let kept = if read { version } else { digest.version };
                *digest = Digest { version: kept, stamp, generation };
                Outcome::Checked { file: File::Digest(kept), read }
            }
            Event::RootLostInListing => {
                self.look(Spelling::Real);
                self.mounted = false;
                self.rewrite();
                // R6: the failed listing is a look that found no folder.
                self.look(Spelling::Real);
                Outcome::Offline
            }
            Event::SourceList => Outcome::Listed { available: self.look(Spelling::Real) },
            // R3'': I keeps the digest Start recorded.
            Event::ImportView => {
                Outcome::ImportShown { available: self.look(Spelling::Real), file: File::Digest(0) }
            }
            Event::Run => Outcome::Ran { available: self.look(Spelling::Real) },
            // R19: the run's look is recorded, then its view looks again.
            Event::RunReturning => {
                self.look(Spelling::Real);
                self.mounted = true;
                Outcome::Ran { available: self.look(Spelling::Real) }
            }
        }
    }
}

fn model(volume: Volume, events: &[Event]) -> Vec<Outcome> {
    let mut model = Model::new(volume);
    events.iter().map(|&event| model.apply(event)).collect()
}

/// Every sequence of `depth` events the model enables, in order, on each
/// volume.
fn sequences(depth: usize) -> Vec<(Volume, Vec<Event>)> {
    let mut all = Vec::new();
    for volume in [Volume::Stamped, Volume::Unstamped] {
        let mut done = vec![(Vec::new(), Model::new(volume))];
        for _ in 0..depth {
            let mut next = Vec::new();
            for (events, state) in done {
                for event in state.enabled(events.last().copied()) {
                    let mut longer: Vec<Event> = events.clone();
                    longer.push(event);
                    let mut after = state.clone();
                    after.apply(event);
                    next.push((longer, after));
                }
            }
            done = next;
        }
        all.extend(done.into_iter().map(|(events, _)| (volume, events)));
    }
    all
}

// ── The library under the same events ───────────────────────────────────────

/// The Trash an interrupted Copy is given; it never uses it.
struct NoTrash;

impl OsTrash for NoTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }
    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused> {
        Err(format!("{} isn't trashed by a Copy", entry.display()).into())
    }
}

/// One library with its locations, shared by the sequences a worker runs one
/// after another: each sequence gets its own share folder (a new folder
/// identity) and drops its saved source when it ends.
struct Bench {
    temp: tempfile::TempDir,
    library: Arc<Library>,
    raw: sqlx::SqliteConnection,
}

impl Bench {
    async fn new() -> Self {
        use sqlx::Connection;
        let temp = tempfile::tempdir().unwrap();
        let catalog = temp.path().join("catalog.sqlite");
        let library = Library::open(&catalog, None).await.unwrap();
        for (name, role) in
            [("Captures", LocationRole::Captures), ("Calibration", LocationRole::Calibration)]
        {
            let folder = temp.path().join("Astro-T7").join(name);
            fs::create_dir_all(&folder).unwrap();
            library
                .register_location(NativePath::from_path(&folder), format!("Astro-T7/{name}"), role)
                .await
                .unwrap();
        }
        let url = format!("sqlite://{}", catalog.display());
        let raw = sqlx::SqliteConnection::connect(&url).await.unwrap();
        Self { temp, library, raw }
    }

    async fn run(&mut self, volume: Volume, events: &[Event]) -> Vec<Outcome> {
        let mut world = World::new(self, volume).await;
        let mut outcomes = Vec::with_capacity(events.len());
        for &event in events {
            outcomes.push(world.apply(event).await);
        }
        sqlx::query("DELETE FROM import_sources").execute(&mut self.raw).await.unwrap();
        outcomes
    }
}

struct World {
    library: Arc<Library>,
    catalog: PathBuf,
    sequence: String,
    card: PathBuf,
    share: PathBuf,
    link: PathBuf,
    digests: Vec<String>,
    /// How every preview and Check again of this sequence reads the volume.
    check: ImportCheck,
    /// Previews A (`Real`) and B (`Linked`).
    previews: [Uuid; 2],
    /// The started import I, through `Real`.
    import: Uuid,
}

fn root_error(error: &LibraryError) -> &LibraryError {
    match error {
        LibraryError::Context { error, .. } => root_error(error),
        other => other,
    }
}

impl World {
    async fn new(bench: &mut Bench, volume: Volume) -> Self {
        let check = match volume {
            Volume::Stamped => CHECK,
            Volume::Unstamped => UNSTAMPED,
        };
        let library = Arc::clone(&bench.library);
        let sequence = format!("seq-{}", Uuid::new_v4());
        let base = bench.temp.path().join(&sequence);
        let share = base.join("share");
        let card = share.join("card");
        fs::create_dir_all(&card).unwrap();
        support::fits(
            &card.join(FILE),
            &[
                ("IMAGETYP", "'LIGHT'"),
                ("OBJECT", "'NGC7000'"),
                ("FILTER", "'Ha'"),
                ("EXPTIME", "300"),
                ("DATE-OBS", "'2026-04-12T22:00:00'"),
                ("INSTRUME", "'ZWO ASI2600MM Pro'"),
            ],
        )
        .unwrap();
        let link = base.join("link-to-share");
        std::os::unix::fs::symlink(&share, &link).unwrap();
        let digests = vec![support::digest(&card.join(FILE))];
        let preview = |path: PathBuf| {
            let library = Arc::clone(&library);
            async move {
                library
                    .preview_import(
                        ImportSourceSpec::Folder { path: NativePath::from_path(&path) },
                        check,
                    )
                    .await
                    .unwrap()
            }
        };
        let previews = [preview(card.clone()).await.id, preview(link.join("card")).await.id];
        let made = preview(card.clone()).await;
        let import =
            library.start_import(made.id, made.revision, ImportMode::Copy).await.unwrap().id;
        library.save_import_source("card".into(), NativePath::from_path(&card)).await.unwrap();
        let catalog = bench.temp.path().join("catalog.sqlite");
        Self { library, catalog, sequence, card, share, link, digests, check, previews, import }
    }

    fn file(&self, operation: &ImportOperation) -> File {
        let file = operation
            .items
            .iter()
            .find(|item| item.relative_path == NativePath::from_path(Path::new(FILE)))
            .expect("the file is in the preview");
        if file.block == Some(ImportBlock::SourceMissing) {
            return File::NotHashed;
        }
        let digest = file.sha256.as_deref().expect("a shown file has a digest");
        let version =
            self.digests.iter().position(|known| known == digest).expect("a digest of a version");
        File::Digest(u32::try_from(version).unwrap())
    }

    async fn recheck(&self, spelling: Spelling, check: ImportCheck) -> Outcome {
        let id = self.previews[spelling as usize];
        let revision = self.library.catalog().import_record(id).await.unwrap().revision;
        let before = reads(&self.sequence);
        match self.library.recheck_import(id, revision, check).await {
            Ok(operation) => Outcome::Checked {
                file: self.file(&operation),
                read: reads(&self.sequence) > before,
            },
            Err(error) if matches!(root_error(&error), LibraryError::SourceUnavailable(_)) => {
                Outcome::Offline
            }
            Err(_) => Outcome::Failed,
        }
    }

    async fn apply(&mut self, event: Event) -> Outcome {
        match event {
            Event::Disconnect => {
                fs::rename(&self.card, unmounted_of(&self.card)).unwrap();
                rewrite_keeping_size_and_mtime(&unmounted_of(&self.card).join(FILE));
                self.digests.push(support::digest(&unmounted_of(&self.card).join(FILE)));
                Outcome::Nothing
            }
            Event::Unmount => {
                fs::rename(&self.card, unmounted_of(&self.card)).unwrap();
                Outcome::Nothing
            }
            Event::WriteInPlace => {
                rewrite_keeping_size_and_mtime(&self.card.join(FILE));
                self.digests.push(support::digest(&self.card.join(FILE)));
                Outcome::Nothing
            }
            Event::Reconnect => {
                fs::rename(unmounted_of(&self.card), &self.card).unwrap();
                Outcome::Nothing
            }
            Event::AliasLoss => {
                fs::remove_file(&self.link).unwrap();
                Outcome::Nothing
            }
            Event::AliasGain => {
                std::os::unix::fs::symlink(&self.share, &self.link).unwrap();
                Outcome::Nothing
            }
            Event::Chmod => {
                let at =
                    if self.card.exists() { self.card.clone() } else { unmounted_of(&self.card) };
                flip_execute_bit(&at.join(FILE));
                Outcome::Nothing
            }
            Event::Preview(spelling) => {
                let shown =
                    self.library.import_operation(self.previews[spelling as usize]).await.unwrap();
                Outcome::Preview {
                    available: shown.source_availability == Availability::Available,
                    file: self.file(&shown),
                }
            }
            Event::Probe(spelling) => self.recheck(spelling, self.check).await,
            Event::RootLostInListing => {
                let outcome = self.recheck(Spelling::Real, losing_root(self.check)).await;
                self.digests.push(support::digest(&unmounted_of(&self.card).join(FILE)));
                outcome
            }
            Event::SourceList => {
                let sources = self.library.import_sources().await.unwrap();
                Outcome::Listed { available: sources[0].availability == Availability::Available }
            }
            Event::ImportView => {
                let shown = self.library.import_operation(self.import).await.unwrap();
                Outcome::ImportShown {
                    available: shown.source_availability == Availability::Available,
                    file: self.file(&shown),
                }
            }
            Event::Run => self.run(CHECK).await,
            Event::RunReturning => self.run(RETURNING).await,
        }
    }

    async fn run(&self, check: ImportCheck) -> Outcome {
        let ran =
            self.library.run_import_checked(self.import, Arc::new(NoTrash), check).await.unwrap();
        assert_eq!(ran.state, ImportState::Interrupted, "the share was away");
        Outcome::Ran { available: ran.source_availability == Availability::Available }
    }
}

/// Run every sequence of `depth` events on the library and the model, on 16
/// benches at once, and fail on the shortest one where they differ.
async fn check_depth(depth: usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Sampled lane: every 5th sequence of depth 3; the rest run when
    // PV_EXHAUSTIVE is set (nightly, release candidate). The ignored depth-5
    // run is not sampled.
    let stride = if support::exhaustive() || depth != 3 { 1 } else { 5 };
    let all = Arc::new(sequences(depth).into_iter().step_by(stride).collect::<Vec<_>>());
    let taken = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let workers: Vec<_> = (0..16)
        .map(|_| {
            let (all, taken) = (Arc::clone(&all), Arc::clone(&taken));
            tokio::spawn(async move {
                let mut bench = Bench::new().await;
                let mut differ = Vec::new();
                loop {
                    let index = taken.fetch_add(1, Ordering::Relaxed);
                    let Some((volume, events)) = all.get(index) else { break };
                    if index % 2000 == 0 {
                        eprintln!("availability model: {index} after {:?}", started.elapsed());
                    }
                    let actual = bench.run(*volume, events).await;
                    let expected = model(*volume, events);
                    if actual != expected {
                        differ.push(((*volume, events.clone()), expected, actual));
                    }
                }
                differ
            })
        })
        .collect();
    let mut differ: Vec<((Volume, Vec<Event>), Vec<Outcome>, Vec<Outcome>)> = Vec::new();
    for worker in workers {
        differ.extend(worker.await.expect("the library panicked"));
    }
    eprintln!(
        "availability model: depth {depth}, {} sequences in {:?}, {} differ",
        all.len(),
        started.elapsed(),
        differ.len()
    );
    differ.sort_by_key(|((_, events), ..)| events.len());
    for (events, expected, actual) in differ.iter().take(5) {
        eprintln!("  {events:?}\n   model:   {expected:?}\n   library: {actual:?}");
    }
    assert!(differ.is_empty(), "{} sequences differ from the spec model", differ.len());
}

// PR-justified: availability must match the spec model for every sequence of three events; nightly is too late for a wrong availability.
/// Every sequence of three events matches the spec model.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn every_sequence_of_three_events_matches_the_spec_model() {
    check_depth(3).await;
}

/// Every sequence of five events (long on a loaded host).
/// `cargo test -p platevault_core --test it -- --ignored import_availability_model::`
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "long: the exhaustive depth-5 run"]
async fn every_sequence_of_five_events_matches_the_spec_model() {
    check_depth(5).await;
}

// ── Reviews r5 and r6 of #2407, replayed ────────────────────────────────────

async fn replay(events: &[Event]) -> Vec<Outcome> {
    replay_on(Volume::Stamped, events).await
}

async fn replay_on(volume: Volume, events: &[Event]) -> Vec<Outcome> {
    let expected = model(volume, events);
    assert_eq!(Bench::new().await.run(volume, events).await, expected, "{volume:?} {events:?}");
    expected
}

const fn read(version: u32) -> Outcome {
    Outcome::Checked { file: File::Digest(version), read: true }
}

const fn reused(version: u32) -> Outcome {
    Outcome::Checked { file: File::Digest(version), read: false }
}

/// r5 finding 1: a second disconnect seen only through the linked spelling,
/// with only the real spelling rechecked after each reconnect.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r5_probe_second_disconnect_through_the_same_alias_rereads() {
    use Event::*;
    use Spelling::*;
    let shown = replay(&[
        Disconnect,
        Probe(Linked),
        Reconnect,
        Probe(Real),
        Disconnect,
        Probe(Linked),
        Reconnect,
        Probe(Real),
    ])
    .await;
    assert_eq!(shown[3], read(1));
    assert_eq!(shown[7], read(2), "the second rewrite is read");
}

/// r6 report limit: finding 1's shortest sequence, 7 events, past depth 5.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r5_probe_alias_loss_then_two_spellings_reread() {
    use Event::*;
    use Spelling::*;
    let shown = replay(&[
        AliasLoss,
        Preview(Linked),
        Probe(Real),
        Disconnect,
        Probe(Linked),
        Reconnect,
        Probe(Real),
    ])
    .await;
    assert_eq!(shown[6], read(1));
}

/// r5 finding 3: the root goes missing between the look and the listing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r5_probe_root_lost_during_listing_is_a_loss() {
    use Event::*;
    let shown = replay(&[RootLostInListing, Reconnect, Probe(Spelling::Real)]).await;
    assert_eq!(shown[0], Outcome::Offline);
    assert_eq!(shown[2], read(1));
}

/// r6 finding 1: a started import's view that finds the folder gone records
/// the loss for preview B, without touching its own items. B then holds its
/// digest, and its Check again reads the rewritten bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r6_probe_import_view_offline_invalidates_another_preview() {
    use Event::*;
    use Spelling::*;
    let shown =
        replay(&[Disconnect, ImportView, Reconnect, Preview(Linked), Probe(Linked), ImportView])
            .await;
    assert_eq!(shown[1], Outcome::ImportShown { available: false, file: File::Digest(0) });
    assert_eq!(shown[3], Outcome::Preview { available: true, file: File::NotHashed });
    assert_eq!(shown[4], read(1));
    assert_eq!(shown[5], Outcome::ImportShown { available: true, file: File::Digest(0) });
}

/// R3': a run that finds the share away interrupts and records the loss.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r6_probe_interrupted_run_records_the_loss() {
    use Event::*;
    use Spelling::*;
    let shown = replay(&[Unmount, Run, Reconnect, Preview(Linked), Probe(Linked)]).await;
    assert_eq!(shown[1], Outcome::Ran { available: false });
    assert_eq!(shown[3], Outcome::Preview { available: true, file: File::NotHashed });
    assert_eq!(shown[4], reused(0), "unchanged: confirmed without a read");
}

/// r6 finding 2 (plan:285): an unchanged finished file is not read again
/// after an observed unmount and an identical return; a file rewritten while
/// away (size and mtime kept) is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r6_probe_unchanged_file_is_reused_and_changed_file_reread_after_remount() {
    use Event::*;
    use Spelling::*;
    let same =
        replay(&[Unmount, Probe(Real), Reconnect, Preview(Real), Probe(Real), Preview(Real)]).await;
    assert_eq!(same[1], Outcome::Offline);
    assert_eq!(same[3], Outcome::Preview { available: true, file: File::NotHashed });
    assert_eq!(same[4], reused(0));
    assert_eq!(same[5], Outcome::Preview { available: true, file: File::Digest(0) });
    let changed = replay(&[Disconnect, Probe(Real), Reconnect, Probe(Real)]).await;
    assert_eq!(changed[3], read(1));
}

/// R14: a write in place with size and mtime kept and no loss is read on
/// the next Check again; reading the preview before it still shows the
/// digest of the last check (S10: reading a preview reads no file).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r6_probe_write_in_place_is_read_on_check_again() {
    use Event::*;
    use Spelling::*;
    let shown = replay(&[WriteInPlace, Preview(Real), Probe(Real), Probe(Linked)]).await;
    assert_eq!(shown[1], Outcome::Preview { available: true, file: File::Digest(0) });
    assert_eq!(shown[2], read(1));
    assert_eq!(shown[3], read(1), "B reads its own digest (R17)");
}

/// The saved-source list and B's view, outside the generator, still look.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r6_probe_saved_source_list_and_linked_view_record_a_loss() {
    use Event::*;
    use Spelling::*;
    let shown = replay(&[
        Unmount,
        SourceList,
        Reconnect,
        Preview(Real),
        AliasLoss,
        Preview(Linked),
        AliasGain,
        Preview(Real),
        Probe(Real),
    ])
    .await;
    assert_eq!(shown[1], Outcome::Listed { available: false });
    assert_eq!(shown[3], Outcome::Preview { available: true, file: File::NotHashed });
    assert_eq!(shown[8], reused(0));
}

/// Another writer holding the catalog: every catalog write waits.
struct Busy(sqlx::SqliteConnection);

impl Busy {
    async fn hold(catalog: &Path) -> Self {
        use sqlx::Connection;
        let url = format!("sqlite://{}", catalog.display());
        let mut conn = sqlx::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query("BEGIN IMMEDIATE").execute(&mut conn).await.unwrap();
        Self(conn)
    }

    async fn release(mut self) {
        sqlx::query("ROLLBACK").execute(&mut self.0).await.unwrap();
    }
}

/// r5 finding 2: reading the preview looks at the share while it is gone, and
/// the rewritten share returns before that look is recorded. Whatever the
/// view then says, the loss it saw is recorded: the next Check again reads
/// the bytes there now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r5_probe_preview_that_saw_the_share_gone_records_the_loss() {
    let mut bench = Bench::new().await;
    let mut world = World::new(&mut bench, Volume::Stamped).await;
    world.apply(Event::Disconnect).await;
    let busy = Busy::hold(&world.catalog).await;
    let library = Arc::clone(&world.library);
    let a = world.previews[0];
    let view = tokio::spawn(async move { library.import_operation(a).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    world.apply(Event::Reconnect).await;
    busy.release().await;
    let shown = view.await.unwrap().unwrap();
    let file = world.file(&shown);
    if shown.source_availability != Availability::Available {
        assert_eq!(file, File::NotHashed, "an Offline view holds the digest");
    }
    assert_eq!(
        world.recheck(Spelling::Real, CHECK).await,
        read(1),
        "the loss the view saw is recorded"
    );
}

// ── Review r7 of #2407 ────────────────────────────────────────────────────────

/// r7 finding 1 (correction 7, 064:54 LIB-AC-20): on a volume without a
/// change time, an unmount and return leave a finished digest standing on
/// its stats: Check again confirms it without reading the file. A rewrite
/// that keeps size and mtime is not seen here (R15'); execution verifies the
/// bytes (071:121).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r7_probe_unstamped_volume_keeps_completed_hashes_after_remount() {
    use Event::*;
    use Spelling::*;
    let same = replay_on(
        Volume::Unstamped,
        &[Unmount, Probe(Real), Reconnect, Preview(Real), Probe(Real), Preview(Real)],
    )
    .await;
    assert_eq!(same[1], Outcome::Offline);
    assert_eq!(same[3], Outcome::Preview { available: true, file: File::NotHashed });
    assert_eq!(same[4], reused(0), "completed hash kept, not rehashed");
    assert_eq!(same[5], Outcome::Preview { available: true, file: File::Digest(0) });
    let linked =
        replay_on(Volume::Unstamped, &[Unmount, Probe(Linked), Reconnect, Probe(Linked)]).await;
    assert_eq!(linked[3], reused(0));
}

/// r7 finding 2 (R19): the run's look finds the share away, and the share is
/// back before the run records the stop. The loss the run saw still reaches
/// preview B, whose view then holds its digest.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r7_probe_run_records_the_look_that_stopped_it() {
    use Event::*;
    use Spelling::*;
    for volume in [Volume::Stamped, Volume::Unstamped] {
        let shown =
            replay_on(volume, &[Unmount, RunReturning, Preview(Linked), Probe(Linked)]).await;
        assert_eq!(shown[1], Outcome::Ran { available: true });
        assert_eq!(shown[2], Outcome::Preview { available: true, file: File::NotHashed });
        assert_eq!(shown[3], reused(0));
    }
    let rewritten = replay(&[Disconnect, RunReturning, Preview(Real), Probe(Real)]).await;
    assert_eq!(rewritten[2], Outcome::Preview { available: true, file: File::NotHashed });
    assert_eq!(rewritten[3], read(1));
}

/// r7 finding 2: a run stopped by its destination alone records the source
/// as present, so the previews keep their digests.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r7_probe_destination_loss_leaves_the_source_epoch() {
    let mut bench = Bench::new().await;
    let mut world = World::new(&mut bench, Volume::Stamped).await;
    let drive = bench.temp.path().join("Astro-T7");
    let away = bench.temp.path().join("Astro-T7 (away)");
    fs::rename(&drive, &away).unwrap();
    let ran = world.run(CHECK).await;
    fs::rename(&away, &drive).unwrap();
    assert_eq!(ran, Outcome::Ran { available: true });
    for spelling in [Spelling::Real, Spelling::Linked] {
        assert_eq!(
            world.apply(Event::Preview(spelling)).await,
            Outcome::Preview { available: true, file: File::Digest(0) },
            "{spelling:?}"
        );
    }
    assert_eq!(world.apply(Event::Probe(Spelling::Linked)).await, reused(0));
}

/// r7, outside the alphabet: after the started import saw the share away,
/// only the execute bit changes. Bytes and mtime stay; the change time moves.
/// B reads the file once, gets the original digest, then reuses it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r7_probe_metadata_change_reads_once_and_keeps_the_digest() {
    use Event::*;
    use Spelling::*;
    let shown =
        replay(&[Unmount, ImportView, Reconnect, Chmod, Probe(Linked), Probe(Linked)]).await;
    assert_eq!(shown[1], Outcome::ImportShown { available: false, file: File::Digest(0) });
    assert_eq!(shown[4], read(0));
    assert_eq!(shown[5], reused(0));
}

/// R15' relies on execution: a source rewritten after Start with its size
/// and mtime kept is not copied (071:43 STO-AC-15, 071:121 STO-IMP-FR-04).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r7_probe_execution_refuses_a_rewrite_that_kept_size_and_mtime() {
    for rewritten in [false, true] {
        let mut bench = Bench::new().await;
        let mut world = World::new(&mut bench, Volume::Unstamped).await;
        if rewritten {
            world.apply(Event::WriteInPlace).await;
        }
        let ran =
            world.library.run_import_checked(world.import, Arc::new(NoTrash), CHECK).await.unwrap();
        let item = ran
            .items
            .iter()
            .find(|item| item.relative_path == NativePath::from_path(Path::new(FILE)))
            .unwrap();
        assert_eq!(
            item.phase == ImportItemPhase::Copied,
            !rewritten,
            "rewritten {rewritten}: {:?} {:?}",
            item.phase,
            item.reason
        );
    }
}

/// r7, outside the alphabet: a finished item stored without a change time
/// (read before r7 kept one) on a volume that keeps one proves nothing about
/// a rewrite that kept size and mtime, even in the current epoch: Check again
/// reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r7_probe_digest_stored_without_a_change_time_is_read_again() {
    let mut bench = Bench::new().await;
    let mut world = World::new(&mut bench, Volume::Stamped).await;
    sqlx::query(
        "UPDATE import_items SET detail = json_remove(detail, '$.changeNs') WHERE op_id = ?1",
    )
    .bind(world.previews[0].to_string())
    .execute(&mut bench.raw)
    .await
    .unwrap();
    let stripped: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM import_items WHERE op_id = ?1 \
         AND json_extract(detail, '$.changeNs') IS NULL",
    )
    .bind(world.previews[0].to_string())
    .fetch_one(&mut bench.raw)
    .await
    .unwrap();
    assert_eq!(stripped, 1, "the stored change time is gone");
    world.apply(Event::WriteInPlace).await;
    assert_eq!(world.apply(Event::Probe(Spelling::Real)).await, read(1));
    assert_eq!(world.apply(Event::Probe(Spelling::Real)).await, reused(1));
}
