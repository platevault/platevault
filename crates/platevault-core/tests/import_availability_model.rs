// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! STO-IMP-FR-06, review r5 of #2407: a reference model of source
//! availability and digest validity, written from the spec text alone (no
//! code), checked against the library on every event sequence up to a depth.
//!
//! The model's rules, with their spec lines (R and I numbers are the model's):
//!
//! - R1 One folder, one history: every spelling of the folder shares its
//!   generation. Spec silent on spellings; conservative.
//! - R2 A disconnect or reconnect nothing looks at changes nothing
//!   (071:118 STO-IMP-FR-01, 064:108 LIB-FR-19: `PlateVault` mounts nothing).
//! - R3/R4 A look that finds no folder through any spelling is a loss: the
//!   generation moves (071:80 STO-IMP-AC-09, 071:123 STO-IMP-FR-06, 064:108
//!   LIB-FR-19). The generation itself and the alias case are spec silent.
//! - R6 The root going missing during a listing or a read is a loss
//!   (071:123, 064:54 LIB-AC-20).
//! - R8 A preview shows Offline exactly when its look found no folder, and a
//!   digest only while it is valid (064:97 LIB-FR-08, 071:120 STO-IMP-FR-03).
//! - R9/§3 A digest is valid while the generation it was read in is current
//!   and the last look found the folder (spec silent on the stamp; a digest
//!   read before an observed loss is stale, the conservative answer).
//! - §6 A loss and return that no look sees cannot be told apart from no
//!   loss: the spec asks for no detection (only execution re-verifies,
//!   071:121 STO-IMP-FR-04), and rereading on every Check again would break
//!   "keeps completed hashes" (064:108 LIB-FR-19, cited by 071:123).
//!
//! The full model with its spec-silent list is in the r6 report of #2407.
#![cfg(unix)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use platevault_core::import::ImportCheck;
use platevault_core::library::Library;
use platevault_core::*;
use uuid::Uuid;

const FILE: &str = "light_001.fits";

const CHECK: ImportCheck = ImportCheck {
    settle_interval: Duration::from_millis(5),
    between_checks: None,
    after_hash: None,
    before_listing: None,
};

/// Check again with the share dropped (and the file rewritten, size and
/// mtime kept) between its first look and the listing of the root.
const LOSING_ROOT: ImportCheck = ImportCheck { before_listing: Some(drop_root), ..CHECK };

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

// ── Reference model (spec only) ─────────────────────────────────────────────

/// How a preview spells the one source folder `share/card`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spelling {
    /// `share/card`.
    Real,
    /// `link-to-share/card`, through a link to the share's parent.
    Linked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// The share drops and the file is rewritten, size and mtime kept: only
    /// a read of the bytes can tell (R2).
    Disconnect,
    Reconnect,
    /// The link spelling stops resolving; the share stays.
    AliasLoss,
    AliasGain,
    /// Read the preview made through this spelling.
    Preview(Spelling),
    /// Check again on that preview: look, list, hash what is not valid.
    Probe(Spelling),
    /// Check again through `Real`; the root goes missing before the listing.
    RootLostInListing,
    /// List the saved sources (`share/card` is saved).
    SourceList,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum File {
    /// The digest of this version of the file's bytes.
    Digest(u32),
    /// Held: read again before Start.
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Nothing,
    Preview {
        available: bool,
        file: File,
    },
    Checked(File),
    Unavailable,
    /// Any other error: the model has none.
    Failed,
    Listed {
        available: bool,
    },
}

#[derive(Clone, Debug)]
struct Model {
    mounted: bool,
    linked: bool,
    version: u32,
    /// The folder's generation: moves on every observed loss (R3, R4, R6).
    generation: u64,
    /// The last look, through any spelling, found the folder (R8).
    last_present: bool,
    /// Per preview (`Real`, `Linked`): the version hashed and the generation
    /// it was read in.
    digests: [(u32, u64); 2],
}

impl Model {
    fn new() -> Self {
        Self {
            mounted: true,
            linked: true,
            version: 0,
            generation: 0,
            last_present: true,
            digests: [(0, 0); 2],
        }
    }

    fn resolves(&self, spelling: Spelling) -> bool {
        self.mounted && (spelling == Spelling::Real || self.linked)
    }

    /// R3/R4: a look through `spelling`.
    fn look(&mut self, spelling: Spelling) -> bool {
        let present = self.resolves(spelling);
        if !present {
            self.generation += 1;
        }
        self.last_present = present;
        present
    }

    /// §3.
    fn valid(&self, digest: (u32, u64)) -> bool {
        self.last_present && digest.1 == self.generation
    }

    fn enabled(&self) -> Vec<Event> {
        let mut events = vec![
            if self.mounted { Event::Disconnect } else { Event::Reconnect },
            if self.linked { Event::AliasLoss } else { Event::AliasGain },
        ];
        for spelling in [Spelling::Real, Spelling::Linked] {
            events.push(Event::Preview(spelling));
            events.push(Event::Probe(spelling));
        }
        if self.mounted {
            events.push(Event::RootLostInListing);
        }
        events.push(Event::SourceList);
        events
    }

    fn apply(&mut self, event: Event) -> Outcome {
        match event {
            Event::Disconnect => {
                self.mounted = false;
                self.version += 1;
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
                let file = if self.valid(digest) { File::Digest(digest.0) } else { File::Held };
                Outcome::Preview { available, file }
            }
            Event::Probe(spelling) => {
                if !self.look(spelling) {
                    return Outcome::Unavailable;
                }
                let index = spelling as usize;
                if !self.valid(self.digests[index]) {
                    self.digests[index] = (self.version, self.generation);
                }
                Outcome::Checked(File::Digest(self.digests[index].0))
            }
            Event::RootLostInListing => {
                self.look(Spelling::Real);
                self.mounted = false;
                self.version += 1;
                // R6: the failed listing is a look that found no folder.
                self.look(Spelling::Real);
                Outcome::Unavailable
            }
            Event::SourceList => Outcome::Listed { available: self.look(Spelling::Real) },
        }
    }
}

fn model(events: &[Event]) -> Vec<Outcome> {
    let mut model = Model::new();
    events.iter().map(|&event| model.apply(event)).collect()
}

/// Every sequence of `depth` events the model enables, in order.
fn sequences(depth: usize) -> Vec<Vec<Event>> {
    let mut done = vec![(Vec::new(), Model::new())];
    for _ in 0..depth {
        let mut next = Vec::new();
        for (events, state) in done {
            for event in state.enabled() {
                let mut longer: Vec<Event> = events.clone();
                longer.push(event);
                let mut after = state.clone();
                after.apply(event);
                next.push((longer, after));
            }
        }
        done = next;
    }
    done.into_iter().map(|(events, _)| events).collect()
}

// ── The library under the same events ───────────────────────────────────────

/// One library with its locations, shared by the sequences a worker runs one
/// after another: each sequence gets its own share folder (a new folder
/// identity) and drops its saved source when it ends.
struct Bench {
    temp: tempfile::TempDir,
    library: Arc<Library>,
    raw: sqlx::SqliteConnection,
    next: usize,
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
        Self { temp, library, raw, next: 0 }
    }

    async fn run(&mut self, events: &[Event]) -> Vec<Outcome> {
        let mut world = World::new(self).await;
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
    card: PathBuf,
    share: PathBuf,
    link: PathBuf,
    digests: Vec<String>,
    previews: [Uuid; 2],
}

fn root_error(error: &LibraryError) -> &LibraryError {
    match error {
        LibraryError::Context { error, .. } => root_error(error),
        other => other,
    }
}

impl World {
    async fn new(bench: &mut Bench) -> Self {
        let library = Arc::clone(&bench.library);
        let base = bench.temp.path().join(format!("seq-{}", bench.next));
        bench.next += 1;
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
        let mut previews = [Uuid::nil(); 2];
        for spelling in [Spelling::Real, Spelling::Linked] {
            let path = match spelling {
                Spelling::Real => card.clone(),
                Spelling::Linked => link.join("card"),
            };
            let made = library
                .preview_import(
                    ImportSourceSpec::Folder { path: NativePath::from_path(&path) },
                    CHECK,
                )
                .await
                .unwrap();
            previews[spelling as usize] = made.id;
        }
        library.save_import_source("card".into(), NativePath::from_path(&card)).await.unwrap();
        let catalog = bench.temp.path().join("catalog.sqlite");
        Self { library, catalog, card, share, link, digests, previews }
    }

    fn file(&self, operation: &ImportOperation) -> File {
        let file = operation
            .items
            .iter()
            .find(|item| item.relative_path == NativePath::from_path(Path::new(FILE)))
            .expect("the file is in the preview");
        if file.block == Some(ImportBlock::SourceMissing) {
            return File::Held;
        }
        let digest = file.sha256.as_deref().expect("a shown file has a digest");
        let version =
            self.digests.iter().position(|known| known == digest).expect("a digest of a version");
        File::Digest(u32::try_from(version).unwrap())
    }

    fn checked(&self, result: Result<ImportOperation, LibraryError>) -> Outcome {
        match result {
            Ok(operation) => Outcome::Checked(self.file(&operation)),
            Err(error) if matches!(root_error(&error), LibraryError::SourceUnavailable(_)) => {
                Outcome::Unavailable
            }
            Err(_) => Outcome::Failed,
        }
    }

    async fn recheck(&self, spelling: Spelling, check: ImportCheck) -> Outcome {
        let id = self.previews[spelling as usize];
        let revision = self.library.catalog().import_record(id).await.unwrap().revision;
        self.checked(self.library.recheck_import(id, revision, check).await)
    }

    async fn apply(&mut self, event: Event) -> Outcome {
        match event {
            Event::Disconnect => {
                fs::rename(&self.card, unmounted_of(&self.card)).unwrap();
                rewrite_keeping_size_and_mtime(&unmounted_of(&self.card).join(FILE));
                self.digests.push(support::digest(&unmounted_of(&self.card).join(FILE)));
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
            Event::Preview(spelling) => {
                let shown =
                    self.library.import_operation(self.previews[spelling as usize]).await.unwrap();
                Outcome::Preview {
                    available: shown.source_availability == Availability::Available,
                    file: self.file(&shown),
                }
            }
            Event::Probe(spelling) => self.recheck(spelling, CHECK).await,
            Event::RootLostInListing => {
                let outcome = self.recheck(Spelling::Real, LOSING_ROOT).await;
                self.digests.push(support::digest(&unmounted_of(&self.card).join(FILE)));
                outcome
            }
            Event::SourceList => {
                let sources = self.library.import_sources().await.unwrap();
                Outcome::Listed { available: sources[0].availability == Availability::Available }
            }
        }
    }
}

/// Run every sequence of `depth` events on the library and the model, on 16
/// benches at once, and fail on the shortest one where they differ.
async fn check_depth(depth: usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let all = Arc::new(sequences(depth));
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
                    let Some(events) = all.get(index) else { break };
                    if index % 2000 == 0 {
                        eprintln!("availability model: {index} after {:?}", started.elapsed());
                    }
                    let actual = bench.run(events).await;
                    let expected = model(events);
                    if actual != expected {
                        differ.push((events.clone(), expected, actual));
                    }
                }
                differ
            })
        })
        .collect();
    let mut differ: Vec<(Vec<Event>, Vec<Outcome>, Vec<Outcome>)> = Vec::new();
    for worker in workers {
        differ.extend(worker.await.expect("the library panicked"));
    }
    eprintln!(
        "availability model: depth {depth}, {} sequences in {:?}, {} differ",
        all.len(),
        started.elapsed(),
        differ.len()
    );
    differ.sort_by_key(|(events, ..)| events.len());
    for (events, expected, actual) in differ.iter().take(5) {
        eprintln!("  {events:?}\n   model:   {expected:?}\n   library: {actual:?}");
    }
    assert!(differ.is_empty(), "{} sequences differ from the spec model", differ.len());
}

/// Every sequence of three events (472) matches the spec model.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn every_sequence_of_three_events_matches_the_spec_model() {
    check_depth(3).await;
}

/// Every sequence of five events (26,624; about 36 minutes on a loaded host).
/// `cargo test -p platevault_core --test import_availability_model -- --ignored`
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "long: the exhaustive depth-5 run"]
async fn every_sequence_of_five_events_matches_the_spec_model() {
    check_depth(5).await;
}

// ── Review r5 of #2407, replayed ─────────────────────────────────────────────

async fn replay(events: &[Event]) -> Vec<Outcome> {
    let expected = model(events);
    assert_eq!(Bench::new().await.run(events).await, expected, "{events:?}");
    expected
}

/// Finding 1: a second disconnect seen only through the linked spelling,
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
    assert_eq!(shown[3], Outcome::Checked(File::Digest(1)));
    assert_eq!(shown[7], Outcome::Checked(File::Digest(2)), "the second rewrite is read");
}

/// Finding 3: the root goes missing between the look and the listing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r5_probe_root_lost_during_listing_is_a_loss() {
    use Event::*;
    let shown = replay(&[RootLostInListing, Reconnect, Probe(Spelling::Real)]).await;
    assert_eq!(shown[0], Outcome::Unavailable);
    assert_eq!(shown[2], Outcome::Checked(File::Digest(1)));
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

/// Finding 2: reading the preview looks at the share while it is gone, and
/// the rewritten share returns before that look is recorded. Whatever the
/// view then says, the loss it saw is recorded: the next Check again reads
/// the bytes there now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r5_probe_preview_that_saw_the_share_gone_records_the_loss() {
    let mut bench = Bench::new().await;
    let mut world = World::new(&mut bench).await;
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
        assert_eq!(file, File::Held, "an Offline view holds the digest");
    }
    assert_eq!(
        world.recheck(Spelling::Real, CHECK).await,
        Outcome::Checked(File::Digest(1)),
        "the loss the view saw is recorded"
    );
}
