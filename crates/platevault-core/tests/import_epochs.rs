// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! STO-IMP-FR-06: a digest shown in an Import preview stands only while the
//! source's availability epoch is the one it was read under. A pure reference
//! model says what the user must see after each operation; generated
//! sequences of up to six operations on two sources check the library
//! against it.
#![cfg(unix)]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use platevault_core::import::ImportCheck;
use platevault_core::library::Library;
use platevault_core::*;
use uuid::Uuid;

const CHECK: ImportCheck = ImportCheck {
    settle_interval: Duration::from_millis(20),
    between_checks: None,
    after_hash: Some(pause_seam),
    before_listing: None,
    change_time: None,
    after_offline: None,
    after_step: None,
    fail_write: None,
};

const SOURCES: usize = 2;
const FILE: &str = "light_001.fits";

// ── Reference model ──────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Preview {
    A,
    B,
}

/// One operation on one source. A pass is a Check again of preview A (or its
/// first preview when A has none yet) held right after it hashes the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// The share drops and the file is rewritten, size and mtime kept, while
    /// it is gone: only a read of the bytes can tell.
    Disconnect,
    Reconnect,
    /// Check again on a preview.
    Reread(Preview),
    /// Read a preview, making it first when there is none.
    View(Preview),
    PassStart,
    PassEnd,
}

type Step = (usize, Op);

/// What the user is shown for the file after an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// The digest of this version of the file's bytes.
    Digest(u32),
    /// Held: the preview reads the file again before it can be started.
    Held,
    Unavailable,
    Conflict,
    /// A pass is paused after its hash.
    Paused,
    Nothing,
}

#[derive(Clone, Copy, Debug)]
struct ModelPreview {
    /// The version hashed and the epoch it was read under.
    digest: (u32, u64),
    revision: u64,
}

#[derive(Clone, Copy, Debug)]
enum ModelPass {
    Paused { creating: bool, hashed: u32, start: u64, revision: u64 },
    Done(Seen),
}

#[derive(Clone, Debug, Default)]
struct ModelSource {
    unmounted: bool,
    version: u32,
    /// The last observation: `None` before the first one, else whether the
    /// folder was there.
    seen: Option<bool>,
    epoch: u64,
    previews: [Option<ModelPreview>; 2],
    pass: Option<ModelPass>,
}

impl ModelSource {
    /// A look at the folder: the epoch moves when it is gone or back since
    /// the last look. A loss nothing looks at moves nothing, so reading a
    /// preview keeps showing its digest; a Check again tells a rewrite by the
    /// change time (this volume keeps one), whatever the epoch (r7 R13, R14).
    fn observe(&mut self) {
        let there = !self.unmounted;
        match self.seen {
            Some(last) if last != there => self.epoch += 1,
            _ => {}
        }
        self.seen = Some(there);
    }

    fn admits(&self, read_epoch: u64) -> bool {
        self.seen == Some(true) && read_epoch == self.epoch
    }

    fn shown(&self, preview: ModelPreview) -> Seen {
        if self.admits(preview.digest.1) {
            Seen::Digest(preview.digest.0)
        } else {
            Seen::Held
        }
    }

    fn creating_a(&self) -> bool {
        matches!(self.pass, Some(ModelPass::Paused { creating: true, .. }))
    }

    fn enabled(&self) -> Vec<Op> {
        let mut ops = vec![if self.unmounted { Op::Reconnect } else { Op::Disconnect }];
        if !self.creating_a() {
            ops.push(Op::View(Preview::A));
        }
        ops.push(Op::View(Preview::B));
        for preview in [Preview::A, Preview::B] {
            if self.previews[preview as usize].is_some() {
                ops.push(Op::Reread(preview));
            }
        }
        ops.push(if self.pass.is_some() { Op::PassEnd } else { Op::PassStart });
        ops
    }

    fn apply(&mut self, op: Op) -> Seen {
        match op {
            Op::Disconnect => {
                self.unmounted = true;
                self.version += 1;
                Seen::Nothing
            }
            Op::Reconnect => {
                self.unmounted = false;
                Seen::Nothing
            }
            Op::View(preview) => {
                self.observe();
                match self.previews[preview as usize] {
                    Some(existing) => self.shown(existing),
                    None if self.unmounted => Seen::Unavailable,
                    None => {
                        let made = ModelPreview { digest: (self.version, self.epoch), revision: 1 };
                        self.previews[preview as usize] = Some(made);
                        Seen::Digest(self.version)
                    }
                }
            }
            Op::Reread(preview) => {
                self.observe();
                if self.unmounted {
                    return Seen::Unavailable;
                }
                let index = preview as usize;
                let mut existing = self.previews[index].expect("generated on a preview");
                // r7 R13/R14: the bytes unchanged (by the change time) are
                // confirmed in this epoch; changed ones are read again.
                existing.digest = (self.version, self.epoch);
                existing.revision += 1;
                self.previews[index] = Some(existing);
                self.shown(existing)
            }
            Op::PassStart => {
                self.observe();
                let existing = self.previews[0];
                let done = if self.unmounted {
                    Some(Seen::Unavailable)
                } else {
                    match existing {
                        Some(mut kept) if kept.digest.0 == self.version => {
                            kept.digest.1 = self.epoch;
                            kept.revision += 1;
                            self.previews[0] = Some(kept);
                            Some(Seen::Digest(kept.digest.0))
                        }
                        _ => None,
                    }
                };
                self.pass = Some(match done {
                    Some(seen) => ModelPass::Done(seen),
                    None => ModelPass::Paused {
                        creating: existing.is_none(),
                        hashed: self.version,
                        start: self.epoch,
                        revision: existing.map_or(0, |kept| kept.revision),
                    },
                });
                if done.is_some() {
                    Seen::Nothing
                } else {
                    Seen::Paused
                }
            }
            Op::PassEnd => match self.pass.take().expect("generated on a pass") {
                ModelPass::Done(seen) => seen,
                ModelPass::Paused { creating, mut hashed, mut start, revision } => {
                    self.observe();
                    if self.epoch != start && !self.unmounted {
                        // The epoch moved under the pass: it reads again.
                        hashed = self.version;
                        start = self.epoch;
                    }
                    let written = ModelPreview { digest: (hashed, start), revision: revision + 1 };
                    if !creating && self.previews[0].is_some_and(|now| now.revision != revision) {
                        return Seen::Conflict;
                    }
                    self.previews[0] = Some(written);
                    self.shown(written)
                }
            },
        }
    }
}

/// What the user must see after each step.
fn model(steps: &[Step]) -> Option<Vec<Seen>> {
    let mut sources: [ModelSource; SOURCES] = Default::default();
    let mut seen = Vec::with_capacity(steps.len());
    for &(source, op) in steps {
        if !sources[source].enabled().contains(&op) {
            return None;
        }
        seen.push(sources[source].apply(op));
    }
    Some(seen)
}

/// Seeded splitmix64, so every run generates the same sequences.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap()
    }
}

/// A random walk over the operations the model allows at each step. The
/// source mostly stays from one step to the next and long walks are favoured,
/// so a loss, its observation and a read of the same source line up.
fn generate(rng: &mut Rng) -> Vec<Step> {
    let mut sources: [ModelSource; SOURCES] = Default::default();
    let length = 1 + rng.below(6).max(rng.below(6));
    let mut source = rng.below(SOURCES);
    (0..length)
        .map(|_| {
            if rng.below(5) == 0 {
                source = rng.below(SOURCES);
            }
            let ops = sources[source].enabled();
            let op = ops[rng.below(ops.len())];
            sources[source].apply(op);
            (source, op)
        })
        .collect()
}

// ── The library under the same steps ─────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Armed,
    Paused,
    Released,
}

/// Per source root, whether its next hash pauses the pass that made it.
static GATES: Mutex<BTreeMap<PathBuf, Gate>> = Mutex::new(BTreeMap::new());
static TURN: Condvar = Condvar::new();

fn pause_seam(root: &Path) {
    // The seam runs on a runtime worker: hand the worker's queue to another
    // thread while the pass waits for its turn.
    tokio::task::block_in_place(|| wait_for_turn(root));
}

fn wait_for_turn(root: &Path) {
    let mut gates = GATES.lock();
    if gates.get(root) != Some(&Gate::Armed) {
        return;
    }
    gates.insert(root.to_path_buf(), Gate::Paused);
    TURN.notify_all();
    let started = Instant::now();
    while gates.get(root) == Some(&Gate::Paused) && started.elapsed() < Duration::from_secs(60) {
        TURN.wait_for(&mut gates, Duration::from_secs(1));
    }
    gates.remove(root);
}

fn gate(root: &Path) -> Option<Gate> {
    GATES.lock().get(root).copied()
}

type Pass = tokio::task::JoinHandle<Result<ImportOperation, LibraryError>>;

struct Source {
    card: PathBuf,
    unmounted: PathBuf,
    /// Digest of each version of the file's bytes.
    digests: Vec<String>,
    previews: [Option<Uuid>; 2],
    pass: Option<(bool, Pass)>,
}

struct World {
    temp: tempfile::TempDir,
    library: Arc<Library>,
    sources: Vec<Source>,
}

/// Change the last byte and restore the modification time; each rewrite
/// gives bytes no earlier version had.
fn rewrite_keeping_size_and_mtime(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] = bytes[last].wrapping_add(1);
    fs::write(path, &bytes).unwrap();
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
}

fn root_error(error: &LibraryError) -> &LibraryError {
    match error {
        LibraryError::Context { error, .. } => root_error(error),
        other => other,
    }
}

impl World {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::open(&temp.path().join("catalog.sqlite"), None).await.unwrap();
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
        let sources = (0..SOURCES)
            .map(|index| {
                let card = temp.path().join(format!("share-{index}")).join("card");
                fs::create_dir_all(&card).unwrap();
                let start = format!("'2026-04-1{index}T22:00:00'");
                support::fits(
                    &card.join(FILE),
                    &[
                        ("IMAGETYP", "'LIGHT'"),
                        ("OBJECT", "'NGC7000'"),
                        ("FILTER", "'Ha'"),
                        ("EXPTIME", "300"),
                        ("DATE-OBS", start.as_str()),
                        ("INSTRUME", "'ZWO ASI2600MM Pro'"),
                    ],
                )
                .unwrap();
                let digests = vec![support::digest(&card.join(FILE))];
                let unmounted = card.with_file_name("card (unmounted)");
                Source { card, unmounted, digests, previews: [None, None], pass: None }
            })
            .collect();
        Self { temp, library, sources }
    }

    fn seen(&self, source: usize, result: Result<ImportOperation, LibraryError>) -> Seen {
        match result {
            Ok(operation) => {
                let file = operation
                    .items
                    .iter()
                    .find(|item| item.relative_path == NativePath::from_path(Path::new(FILE)))
                    .expect("the file is in the preview");
                if file.block == Some(ImportBlock::SourceMissing) {
                    return Seen::Held;
                }
                let digest = file.sha256.as_deref().expect("a shown file has a digest");
                let version = self.sources[source]
                    .digests
                    .iter()
                    .position(|known| known == digest)
                    .expect("a digest of some version");
                Seen::Digest(u32::try_from(version).unwrap())
            }
            Err(error) => match root_error(&error) {
                LibraryError::SourceUnavailable(_) => Seen::Unavailable,
                LibraryError::Conflict { .. } => Seen::Conflict,
                other => panic!("unexpected error {other:?}"),
            },
        }
    }

    async fn revision(&self, id: Uuid) -> u64 {
        self.library.catalog().import_record(id).await.unwrap().revision
    }

    async fn create(library: &Library, card: &Path) -> Result<ImportOperation, LibraryError> {
        library
            .preview_import(ImportSourceSpec::Folder { path: NativePath::from_path(card) }, CHECK)
            .await
    }

    async fn apply(&mut self, source: usize, op: Op) -> Seen {
        let library = Arc::clone(&self.library);
        match op {
            Op::Disconnect => {
                let at = &mut self.sources[source];
                fs::rename(&at.card, &at.unmounted).unwrap();
                rewrite_keeping_size_and_mtime(&at.unmounted.join(FILE));
                at.digests.push(support::digest(&at.unmounted.join(FILE)));
                Seen::Nothing
            }
            Op::Reconnect => {
                let at = &self.sources[source];
                fs::rename(&at.unmounted, &at.card).unwrap();
                Seen::Nothing
            }
            Op::View(preview) => {
                let result = match self.sources[source].previews[preview as usize] {
                    Some(id) => library.import_operation(id).await,
                    None => Self::create(&library, &self.sources[source].card).await,
                };
                if let Ok(made) = &result {
                    self.sources[source].previews[preview as usize] = Some(made.id);
                }
                self.seen(source, result)
            }
            Op::Reread(preview) => {
                let id = self.sources[source].previews[preview as usize].unwrap();
                let revision = self.revision(id).await;
                let result = library.recheck_import(id, revision, CHECK).await;
                self.seen(source, result)
            }
            Op::PassStart => self.pass_start(source).await,
            Op::PassEnd => {
                let card = self.sources[source].card.clone();
                let (creating, pass) = self.sources[source].pass.take().unwrap();
                if gate(&card) == Some(Gate::Paused) {
                    GATES.lock().insert(card.clone(), Gate::Released);
                    TURN.notify_all();
                }
                let result = pass.await.unwrap();
                GATES.lock().remove(&card);
                if creating {
                    if let Ok(made) = &result {
                        self.sources[source].previews[0] = Some(made.id);
                    }
                }
                self.seen(source, result)
            }
        }
    }

    async fn pass_start(&mut self, source: usize) -> Seen {
        let library = Arc::clone(&self.library);
        let card = self.sources[source].card.clone();
        let existing = self.sources[source].previews[0];
        let revision = match existing {
            Some(id) => Some(self.revision(id).await),
            None => None,
        };
        GATES.lock().insert(card.clone(), Gate::Armed);
        let root = card.clone();
        let pass: Pass = tokio::spawn(async move {
            match (existing, revision) {
                (Some(id), Some(revision)) => library.recheck_import(id, revision, CHECK).await,
                _ => Self::create(&library, &root).await,
            }
        });
        let started = Instant::now();
        while gate(&card) != Some(Gate::Paused) && !pass.is_finished() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the pass neither paused nor ended"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let paused = gate(&card) == Some(Gate::Paused);
        if !paused {
            GATES.lock().remove(&card);
        }
        self.sources[source].pass = Some((existing.is_none(), pass));
        if paused {
            Seen::Paused
        } else {
            Seen::Nothing
        }
    }

    /// Release a pass still paused, so no task outlives the world.
    async fn finish(mut self) {
        for source in 0..SOURCES {
            if self.sources[source].pass.is_some() {
                let _ = self.apply(source, Op::PassEnd).await;
            }
        }
    }
}

/// The library's outcome of each step.
async fn run(steps: &[Step]) -> Vec<Seen> {
    let mut world = World::new().await;
    let mut seen = Vec::with_capacity(steps.len());
    for &(source, op) in steps {
        seen.push(world.apply(source, op).await);
    }
    world.finish().await;
    seen
}

/// Whether the library and the model disagree on `steps`.
async fn differs(steps: &[Step]) -> Option<(Vec<Seen>, Vec<Seen>)> {
    let expected = model(steps)?;
    let actual = run(steps).await;
    (actual != expected).then_some((expected, actual))
}

/// Drop steps one at a time while the disagreement stays.
async fn shrink(mut steps: Vec<Step>) -> Vec<Step> {
    let mut index = 0;
    while index < steps.len() {
        let mut shorter = steps.clone();
        shorter.remove(index);
        if differs(&shorter).await.is_some() {
            steps = shorter;
        } else {
            index += 1;
        }
    }
    steps
}

fn cases() -> usize {
    // 400 sequences when PV_EXHAUSTIVE is set (nightly, release candidate), 32 otherwise.
    let default = if support::exhaustive() { 400 } else { 32 };
    std::env::var("PV_EPOCH_CASES").ok().and_then(|cases| cases.parse().ok()).unwrap_or(default)
}

// PR-justified: the epoch rules must match their model on generated sequences; nightly is too late for a wrong epoch ending.
/// STO-IMP-FR-06: generated sequences of up to six operations on two sources
/// show what the model says, step for step. Four sequences run at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn generated_sequences_match_the_epoch_model() {
    let mut rng = Rng(0x2407_0004);
    let generated: Vec<Vec<Step>> = (0..cases()).map(|_| generate(&mut rng)).collect();
    let started = Instant::now();
    let mut failures = Vec::new();
    for (index, chunk) in generated.chunks(4).enumerate() {
        if index % 10 == 0 {
            eprintln!("epoch model: {} sequences after {:?}", index * 4, started.elapsed());
        }
        let mut runs = Vec::with_capacity(chunk.len());
        for steps in chunk {
            let run = steps.clone();
            runs.push((steps, tokio::spawn(async move { differs(&run).await })));
        }
        for (steps, handle) in runs {
            match handle.await {
                Ok(Some(_)) => failures.push(steps.clone()),
                Ok(None) => {}
                Err(error) => panic!("the library panicked on {steps:?}: {error}"),
            }
        }
    }
    let ran = generated.len();
    eprintln!("epoch model: {ran} sequences in {:?}, {} differ", started.elapsed(), failures.len());
    for steps in &failures {
        eprintln!("epoch model: differs on {steps:?}");
    }
    if let Some(first) = failures.into_iter().min_by_key(Vec::len) {
        let shrunk = shrink(first).await;
        let (expected, actual) = differs(&shrunk).await.expect("still differs");
        panic!(
            "the library differs from the model on {shrunk:?}\n model:   {expected:?}\n library: {actual:?}"
        );
    }
}

/// Review r3 of #2407, finding 1: a second loss seen while a reread is in
/// flight; the pass ends after the remount and reads again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r3_probe_second_loss_during_a_reread_rereads() {
    use Op::*;
    let steps = [
        (0, View(Preview::A)),
        (0, Disconnect),
        (0, View(Preview::A)),
        (0, Reconnect),
        (0, PassStart),
        (0, Disconnect),
        (0, Reread(Preview::A)),
        (0, Reconnect),
        (0, PassEnd),
    ];
    let expected = model(&steps).unwrap();
    assert_eq!(expected[8], Seen::Digest(2), "the model reads the bytes now");
    assert_eq!(run(&steps).await, expected);
}

/// Review r3 of #2407, finding 2: a loss seen through one preview holds its
/// sibling of the same source too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r3_probe_sibling_preview_rereads_after_a_loss_seen_by_another() {
    use Op::*;
    let steps = [
        (0, View(Preview::A)),
        (0, View(Preview::B)),
        (0, Disconnect),
        (0, Reread(Preview::A)),
        (0, Reconnect),
        (0, Reread(Preview::B)),
    ];
    let expected = model(&steps).unwrap();
    assert_eq!(expected[5], Seen::Digest(1), "the model reads the bytes now");
    assert_eq!(run(&steps).await, expected);
}

/// The model's control: a loss nothing looked at moves no epoch, so reading
/// the preview keeps showing the digest (it reads no file), on the library as
/// in the model. Check again would read the rewrite (r7 R14).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unseen_loss_keeps_the_digest_as_the_model_says() {
    use Op::*;
    let steps = [(0, View(Preview::A)), (0, Disconnect), (0, Reconnect), (0, View(Preview::A))];
    let expected = model(&steps).unwrap();
    assert_eq!(expected[3], Seen::Digest(0));
    assert_eq!(run(&steps).await, expected);
}

// ── Review r4: the probe window and every spelling of a source ──────────────

/// Another writer holding the catalog, as a second process would: every
/// catalog write waits until [`Busy::release`].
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

/// When, relative to the observations of Check again in preview A, the
/// share drops (the file rewritten, size and mtime kept, while it is gone).
#[derive(Clone, Copy, Debug)]
enum Timing {
    /// Check again in A runs while the share is gone.
    Idle,
    /// A has looked and found the share, then waits on a busy catalog to
    /// record that; the share drops before the record is in (r4 finding 1).
    Busy,
    /// A's pass is paused right after it hashed the file; the share drops
    /// and the pass ends while it is gone.
    MidPass,
    /// Lost, seen, back, lost again and seen through B this time.
    Twice,
}

/// How preview B spells the source folder of preview A (`share-0/card`).
#[derive(Clone, Copy, Debug)]
enum Form {
    Same,
    /// r4 finding 2.
    TrailingSeparator,
    DoubledSeparator,
    DotComponent,
    /// Through a link to the share's parent folder.
    LinkedParent,
    /// The folder itself is a link: refused, links are not followed.
    LinkedFolder,
    /// Another letter case: one folder on a case-folding filesystem.
    Case,
    /// `share-0/cardx`: another folder whose path starts with A's.
    SiblingPrefix,
}

const TIMINGS: [Timing; 4] = [Timing::Idle, Timing::Busy, Timing::MidPass, Timing::Twice];
const FORMS: [Form; 8] = [
    Form::Same,
    Form::TrailingSeparator,
    Form::DoubledSeparator,
    Form::DotComponent,
    Form::LinkedParent,
    Form::LinkedFolder,
    Form::Case,
    Form::SiblingPrefix,
];

/// What one cell of the matrix showed.
#[derive(Debug, PartialEq, Eq)]
enum Cell {
    /// After the remount both previews show the digest of the bytes now.
    Current,
    /// Preview B could not be made: the spelling names no folder the library
    /// reads (a link, or another case on a case-sensitive filesystem).
    NotAFolder,
}

async fn reread(library: &Library, id: Uuid) -> Result<ImportOperation, LibraryError> {
    let revision = library.catalog().import_record(id).await.unwrap().revision;
    library.recheck_import(id, revision, CHECK).await
}

fn digest_of(operation: &ImportOperation) -> Option<String> {
    let file = operation
        .items
        .iter()
        .find(|item| item.relative_path == NativePath::from_path(Path::new(FILE)))?;
    if file.block == Some(ImportBlock::SourceMissing) {
        return None;
    }
    file.sha256.clone()
}

/// Check again in A while the share is gone, as `timing` says.
async fn lose(world: &World, timing: Timing, a: Uuid) -> Result<(), String> {
    let library = Arc::clone(&world.library);
    let card = world.sources[0].card.clone();
    let unmounted = world.sources[0].unmounted.clone();
    let drop_share = || {
        fs::rename(&card, &unmounted).unwrap();
        rewrite_keeping_size_and_mtime(&unmounted.join(FILE));
    };
    let outcome = match timing {
        Timing::Idle | Timing::Twice => {
            drop_share();
            reread(&library, a).await
        }
        Timing::Busy => {
            let busy = Busy::hold(&world.temp.path().join("catalog.sqlite")).await;
            let pass = tokio::spawn(async move { reread(&library, a).await });
            // The look takes microseconds; the record then waits on `busy`.
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop_share();
            busy.release().await;
            pass.await.unwrap()
        }
        Timing::MidPass => {
            // New stats, so the pass hashes the file and pauses there.
            let file = fs::OpenOptions::new().write(true).open(card.join(FILE)).unwrap();
            let modified = file.metadata().unwrap().modified().unwrap();
            file.set_times(fs::FileTimes::new().set_modified(modified + Duration::from_secs(1)))
                .unwrap();
            drop(file);
            GATES.lock().insert(card.clone(), Gate::Armed);
            let pass = tokio::spawn(async move { reread(&library, a).await });
            let started = Instant::now();
            while gate(&card) != Some(Gate::Paused) {
                if started.elapsed() > Duration::from_secs(30) || pass.is_finished() {
                    GATES.lock().remove(&card);
                    return Err("the pass did not pause".into());
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            drop_share();
            GATES.lock().insert(card.clone(), Gate::Released);
            TURN.notify_all();
            let outcome = pass.await.unwrap();
            GATES.lock().remove(&card);
            outcome
        }
    };
    match outcome {
        Err(error) if matches!(root_error(&error), LibraryError::SourceUnavailable(_)) => Ok(()),
        Ok(shown) if digest_of(&shown).is_none() => Ok(()),
        Ok(shown) => Err(format!("A showed {:?} while the share was gone", digest_of(&shown))),
        Err(error) => Err(format!("A failed: {error:?}")),
    }
}

async fn cell(timing: Timing, form: Form) -> Result<Cell, String> {
    let world = World::new().await;
    let library = Arc::clone(&world.library);
    let card = world.sources[0].card.clone();
    let share = card.parent().unwrap().to_path_buf();
    let spelled = match form {
        Form::Same => card.clone(),
        Form::TrailingSeparator => PathBuf::from(format!("{}/", card.display())),
        Form::DoubledSeparator => PathBuf::from(format!("{}//card", share.display())),
        Form::DotComponent => PathBuf::from(format!("{}/./card", share.display())),
        Form::LinkedParent => {
            let link = world.temp.path().join("link-to-share");
            std::os::unix::fs::symlink(&share, &link).unwrap();
            link.join("card")
        }
        Form::LinkedFolder => {
            let link = share.join("link-to-card");
            std::os::unix::fs::symlink(&card, &link).unwrap();
            link
        }
        Form::Case => share.join("CARD"),
        Form::SiblingPrefix => {
            let sibling = share.join("cardx");
            fs::create_dir_all(&sibling).unwrap();
            fs::copy(card.join(FILE), sibling.join(FILE)).unwrap();
            sibling
        }
    };
    let a = World::create(&library, &card).await.map_err(|error| format!("A: {error:?}"))?.id;
    let b = match World::create(&library, &spelled).await {
        Ok(made) => made.id,
        Err(_) if matches!(form, Form::LinkedFolder | Form::Case) => {
            world.finish().await;
            return Ok(Cell::NotAFolder);
        }
        Err(error) => return Err(format!("B: {error:?}")),
    };
    lose(&world, timing, a).await?;
    let card_now = card.clone();
    let unmounted = world.sources[0].unmounted.clone();
    fs::rename(&unmounted, &card_now).unwrap();
    if let Timing::Twice = timing {
        fs::rename(&card_now, &unmounted).unwrap();
        rewrite_keeping_size_and_mtime(&unmounted.join(FILE));
        if let Ok(shown) = reread(&library, b).await {
            if !matches!(form, Form::SiblingPrefix) && digest_of(&shown).is_some() {
                return Err("B showed a digest while the share was gone".into());
            }
        }
        fs::rename(&unmounted, &card_now).unwrap();
    }
    let truth_a = support::digest(&card.join(FILE));
    let truth_b = support::digest(&spelled.join(FILE));
    let shown_b = reread(&library, b).await.map_err(|error| format!("B after: {error:?}"))?;
    let shown_a = reread(&library, a).await.map_err(|error| format!("A after: {error:?}"))?;
    world.finish().await;
    if digest_of(&shown_b).as_deref() != Some(truth_b.as_str()) {
        return Err(format!("B shows {:?}, the bytes hash to {truth_b}", digest_of(&shown_b)));
    }
    if digest_of(&shown_a).as_deref() != Some(truth_a.as_str()) {
        return Err(format!("A shows {:?}, the bytes hash to {truth_a}", digest_of(&shown_a)));
    }
    Ok(Cell::Current)
}

// PR-justified: a loss at any point of the probe window, through any spelling of the folder, must leave no preview showing a digest of bytes that are gone; nightly is too late for a stale digest accepted.
/// STO-IMP-FR-06, review r4 of #2407: a loss seen at any point of A's probe
/// window, through any spelling of the folder, leaves no preview showing a
/// digest of bytes that are no longer there. The oracle hashes the files
/// itself after the remount.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_timing_and_spelling_of_a_loss_rereads() {
    let mut failures = Vec::new();
    for (timing_at, timing) in TIMINGS.into_iter().enumerate() {
        for (form_at, form) in FORMS.into_iter().enumerate() {
            // Sampled lane: a diagonal of 8 of the 32 cells, each timing under two
            // spellings; the r4 probes below pin the busy and mid-pass cells by
            // name. PV_EXHAUSTIVE runs all 32.
            if !support::exhaustive() && (timing_at + form_at) % 4 != 0 {
                continue;
            }
            let outcome = cell(timing, form).await;
            eprintln!("availability matrix: {timing:?} x {form:?}: {outcome:?}");
            if let Err(why) = outcome {
                failures.push(format!("{timing:?} x {form:?}: {why}"));
            }
        }
    }
    assert!(failures.is_empty(), "stale digests:\n{}", failures.join("\n"));
}

/// Review r4 of #2407, finding 1: Check again finds the share, waits on a
/// busy catalog, and the share drops before the look is recorded. The call
/// that answers `SourceUnavailable` records the loss.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r4_probe_loss_while_the_catalog_is_busy_is_recorded() {
    assert_eq!(cell(Timing::Busy, Form::Same).await, Ok(Cell::Current));
}

/// Review r4 of #2407, finding 2: `card` and `card/` are one source with one
/// epoch history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r4_probe_trailing_separator_shares_the_epoch() {
    assert_eq!(cell(Timing::Idle, Form::TrailingSeparator).await, Ok(Cell::Current));
}
