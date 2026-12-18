// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Model-based check of a content-verify run's progress over two frames.
//!
//! `Model` is a small pure reference of what a run keeps, owes and reads. Its
//! rules are taken from the spec text, not from the catalog; each one cites
//! `specs/064-library-inventory/spec.md` by line (as of review round 9):
//!
//! - R1 (LIB-FR-19, spec.md:108; LIB-AC-20, spec.md:54): an interruption or an
//!   unmount keeps completed hashes, and hashing resumes with the remaining
//!   files. So a run, once begun, stays unfinished until a scan reaches its end;
//!   a cancel, an Offline location or a trashed remaining file never finishes
//!   it, and the resume never reads a completed hash again.
//! - R2 (LIB-FR-18, spec.md:107): a Trashed frame keeps its record, is excluded
//!   from every total, and a rescan keeps it Trashed; so it is never counted by
//!   a run. Put back at its path, a rescan returns it only on a matching SHA-256,
//!   so its return is always a read.
//! - R3 (LIB-FR-09, spec.md:98; D19, spec.md:168): a decision holds for the
//!   recorded identity and SHA-256, so a completed hash stands only while the
//!   frame's recorded stats are unchanged; changed stats make it a remaining
//!   file, read once. A Missing frame coming back is read for the same reason.
//! - R4 (LIB-FR-06, spec.md:95; LIB-FR-07, spec.md:96): only a scan that
//!   reaches its end marks an absent file Missing; an Offline location marks no
//!   frame Missing and keeps its last-observed state.
//! - R5 (LIB-FR-19, spec.md:108, "shows progress"): each frame counts once per
//!   scan: kept (a completed hash), or owed and then read or not.
//!
//! Assumption (no spec line): a frame that is Missing when a scan arms is not
//! counted owed, because no file is there to hash.
//!
//! Every sequence of up to five operations (begin, finish or interrupt a verify,
//! take the location Offline, change, trash, delete and put back a frame) runs
//! against the catalog, and after each scan the scan's `(rehash_total, rehashed,
//! rehash_kept)` and each frame's read, state, pending mark and digest must equal
//! the model's. Hand-picked matrices kept missing cases (review rounds 1 to 8);
//! the named probes of those rounds stay in `content_verify.rs`.
//!
//! The exhaustive depth-five generator takes about 15 minutes on a loaded host,
//! so it is `#[ignore]`d. The default `cargo test` runs the same check over
//! every sequence of at most `DEFAULT_LENGTH` operations. Run the full one with
//! `cargo test -p persistence_library --test content_verify_model -- --ignored`.
#![cfg(unix)]

mod support;

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use persistence_library::{Catalog, SourceProbe, TrashedFrame};
use platevault_model::{
    Asset, Availability, Location, Quality, ScanBatch, ScanObservation, ScanProgress, ScanState,
};
use sha2::{Digest, Sha256};
use support::*;

const NAMES: [&str; 2] = ["Ha_001.fits", "Ha_002.fits"];
/// The exhaustive generator's depth (`#[ignore]`d).
const LENGTH: usize = 5;
/// The default run's depth: every sequence of at most three operations.
const DEFAULT_LENGTH: usize = 3;

/// How a frame comes back to its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Put {
    Same,
    Longer,
    Shorter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Op {
    /// A verify whose one batch holds these frames at their path (bit 0 is A,
    /// bit 1 is B), then canceled.
    Interrupt(u8),
    /// Begin a verify; it arms at once when the location is Available.
    Arm,
    /// Finish the running verify: one batch of every frame at its path, Completed.
    Complete,
    /// The location is marked Offline, as on an unmount.
    Offline,
    /// Rewrite the frame in place with longer bytes and a new mtime.
    Change(usize),
    /// Move the frame to the Trash and record it Trashed.
    Trash(usize),
    /// Move the file out of the location, outside the Trash.
    Delete(usize),
    /// Put the file back at its path from the Trash or from outside.
    Restore(usize, Put),
}

impl Op {
    const fn scan(self) -> bool {
        matches!(self, Self::Interrupt(_) | Self::Complete)
    }

    const fn mirrored(self) -> Self {
        match self {
            Self::Interrupt(mask) => Self::Interrupt(((mask & 1) << 1) | ((mask >> 1) & 1)),
            Self::Change(i) => Self::Change(1 - i),
            Self::Trash(i) => Self::Trash(1 - i),
            Self::Delete(i) => Self::Delete(1 - i),
            Self::Restore(i, put) => Self::Restore(1 - i, put),
            other => other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Path,
    Trash,
    Aside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Available,
    Missing,
    Trashed,
    /// Any other stored state; the model never leaves one.
    Other,
}

/// One frame on disk and in the catalog. Versions number the bytes and stats
/// written; every write gets a new one of each.
#[derive(Clone, Debug)]
struct Frame {
    place: Place,
    bytes: u32,
    stat: u32,
    state: State,
    /// The bytes version the catalog's digest is bound to.
    digest: u32,
    /// The stats version the catalog recorded.
    recorded: u32,
    pending: bool,
    /// The scan (by number) that last read it; 0 is the setup's review.
    verified: u32,
}

/// Each frame counts once per scan: kept, or owed and maybe read.
#[derive(Clone, Debug, Default)]
struct Counts {
    kept: BTreeSet<usize>,
    owed: BTreeSet<usize>,
    read: BTreeSet<usize>,
}

#[derive(Clone, Debug)]
struct Running {
    number: u32,
    armed: bool,
    counts: Counts,
}

/// What a scan must leave, per the model.
#[derive(Debug, PartialEq)]
struct Expected {
    counts: (u64, u64, u64),
    frames: [(bool, State, bool, u32); 2],
}

#[derive(Clone, Debug)]
struct Model {
    frames: [Frame; 2],
    online: bool,
    /// The scan that began the location's unfinished rehash run.
    run: Option<u32>,
    scans: u32,
    versions: u32,
    running: Option<Running>,
}

impl Model {
    fn new() -> Self {
        let frame = |version| Frame {
            place: Place::Path,
            bytes: version,
            stat: version,
            state: State::Available,
            digest: version,
            recorded: version,
            pending: false,
            verified: 0,
        };
        Self {
            frames: [frame(1), frame(2)],
            online: true,
            run: None,
            scans: 0,
            versions: 2,
            running: None,
        }
    }

    fn valid(&self, op: Op) -> bool {
        let idle = self.running.is_none();
        let at = |i: usize| self.frames[i].place == Place::Path;
        match op {
            Op::Interrupt(mask) => idle && (0..2).all(|i| mask & (1 << i) == 0 || at(i)),
            Op::Arm => idle,
            Op::Offline => idle && self.online,
            Op::Complete => !idle,
            Op::Change(i) | Op::Delete(i) => at(i),
            Op::Trash(i) => {
                let frame = &self.frames[i];
                at(i) && frame.state != State::Trashed && frame.bytes == frame.digest
            }
            Op::Restore(i, _) => !at(i),
        }
    }

    /// Apply a valid operation; a scan returns what it must leave.
    fn step(&mut self, op: Op) -> Option<Expected> {
        match op {
            Op::Interrupt(mask) => {
                self.begin();
                self.walk(|i| mask & (1 << i) != 0);
                return Some(self.end());
            }
            Op::Arm => self.begin(),
            Op::Complete => {
                self.walk(|_| true);
                // R4: only a scan that reaches its end marks an absent file Missing.
                for frame in &mut self.frames {
                    if frame.state == State::Available && frame.place != Place::Path {
                        frame.state = State::Missing;
                        frame.pending = false;
                    }
                }
                // R1: a scan that reaches its end finishes the run.
                self.run = None;
                return Some(self.end());
            }
            // R4: Offline marks no frame Missing.
            Op::Offline => self.online = false,
            Op::Change(i) => self.rewrite(i),
            // R2: a Trashed frame awaits no hash. Trashing it does not finish the run (R1).
            Op::Trash(i) => {
                let frame = &mut self.frames[i];
                frame.place = Place::Trash;
                frame.state = State::Trashed;
                frame.pending = false;
            }
            Op::Delete(i) => self.frames[i].place = Place::Aside,
            Op::Restore(i, put) => {
                self.frames[i].place = Place::Path;
                if put != Put::Same {
                    self.rewrite(i);
                }
            }
        }
        None
    }

    fn rewrite(&mut self, i: usize) {
        self.versions += 1;
        self.frames[i].bytes = self.versions;
        self.frames[i].stat = self.versions;
    }

    fn begin(&mut self) {
        self.scans += 1;
        self.running =
            Some(Running { number: self.scans, armed: false, counts: Counts::default() });
        if self.online {
            self.arm();
        }
    }

    /// R1: the run resumes whenever one is unfinished, whether or not any frame
    /// is still owed; otherwise this scan begins a new one, and every frame is
    /// owed. A resumed run keeps each frame it read (R1, R5). Missing and Trashed
    /// frames are not armed (R2 and the assumption above).
    fn arm(&mut self) {
        let mut running = self.running.take().expect("a running scan");
        running.armed = true;
        let resumed = self.run;
        if resumed.is_none() {
            self.run = Some(running.number);
        }
        for (i, frame) in self.frames.iter_mut().enumerate() {
            if frame.state != State::Available {
                continue;
            }
            if resumed.is_some_and(|run| !frame.pending && frame.verified >= run) {
                running.counts.kept.insert(i);
            } else {
                running.counts.owed.insert(i);
                frame.pending = true;
            }
        }
        self.running = Some(running);
    }

    /// One batch of the frames at their path that `holds` selects. A frame is
    /// read unless the run kept its hash and its stats are unchanged (R1, R3); a
    /// Missing or Trashed frame is always read (R2, R3). A read frame is owed,
    /// never kept (R5).
    fn walk(&mut self, holds: impl Fn(usize) -> bool) {
        if !self.running.as_ref().expect("a running scan").armed {
            self.arm();
        }
        self.online = true;
        let run = self.run.expect("an armed scan has a run");
        let running = self.running.as_mut().expect("a running scan");
        for (i, frame) in self.frames.iter_mut().enumerate() {
            if frame.place != Place::Path || !holds(i) {
                continue;
            }
            let kept = frame.state == State::Available
                && !frame.pending
                && frame.verified >= run
                && frame.stat == frame.recorded;
            if kept {
                continue;
            }
            running.counts.kept.remove(&i);
            running.counts.owed.insert(i);
            running.counts.read.insert(i);
            frame.state = State::Available;
            frame.digest = frame.bytes;
            frame.recorded = frame.stat;
            frame.pending = false;
            frame.verified = running.number;
        }
    }

    fn end(&mut self) -> Expected {
        let running = self.running.take().expect("a running scan");
        let counts = &running.counts;
        let len = |set: &BTreeSet<usize>| set.len() as u64;
        let frame = |i: usize| {
            let frame = &self.frames[i];
            (counts.read.contains(&i), frame.state, frame.pending, frame.digest)
        };
        Expected {
            counts: (len(&counts.owed), len(&counts.read), len(&counts.kept)),
            frames: [frame(0), frame(1)],
        }
    }
}

/// Every valid sequence of `length` operations ending in a scan, one of each
/// pair that only swaps A and B. Every shorter sequence that ends in a scan is
/// a prefix of one of them, and each scan is checked as it ends.
fn sequences(length: usize) -> Vec<Vec<Op>> {
    let mut all = Vec::new();
    let mut prefix = Vec::new();
    extend(&Model::new(), &mut prefix, length, &mut all);
    all.retain(|sequence: &Vec<Op>| {
        let mirror: Vec<Op> = sequence.iter().map(|op| op.mirrored()).collect();
        *sequence <= mirror
    });
    all
}

fn ops() -> Vec<Op> {
    let mut ops: Vec<Op> = (0..4).map(Op::Interrupt).collect();
    ops.extend([Op::Arm, Op::Complete, Op::Offline]);
    for i in 0..2 {
        ops.extend([Op::Change(i), Op::Trash(i), Op::Delete(i)]);
        ops.extend([Put::Same, Put::Longer, Put::Shorter].map(|put| Op::Restore(i, put)));
    }
    ops
}

fn extend(model: &Model, prefix: &mut Vec<Op>, left: usize, all: &mut Vec<Vec<Op>>) {
    if left == 0 {
        if prefix.last().is_some_and(|op| op.scan()) {
            all.push(prefix.clone());
        }
        return;
    }
    for op in ops() {
        if !model.valid(op) {
            continue;
        }
        let mut next = model.clone();
        next.step(op);
        prefix.push(op);
        extend(&next, prefix, left - 1, all);
        prefix.pop();
    }
}

/// Every valid sequence of at most `length` operations, for the report.
fn covered(model: &Model, left: usize) -> u64 {
    if left == 0 {
        return 1;
    }
    let mut total = 1;
    for op in ops().into_iter().filter(|op| model.valid(*op)) {
        let mut next = model.clone();
        next.step(op);
        total += covered(&next, left - 1);
    }
    total
}

// ---------------------------------------------------------------------------
// The catalog under the same sequence.
// ---------------------------------------------------------------------------

struct Real {
    fx: Fixture,
    catalog: Catalog,
    location: Location,
    ids: [uuid::Uuid; 2],
    /// The bytes of each version the model numbers, index 0 unused.
    versions: Vec<Vec<u8>>,
    running: Option<uuid::Uuid>,
}

fn trash_bin(fx: &Fixture) -> std::path::PathBuf {
    fx.temp.path().join("Trash")
}

fn aside(fx: &Fixture) -> std::path::PathBuf {
    fx.temp.path().join("aside")
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl Real {
    /// Two Unreviewed frames, each holding a digest bound to its first bytes.
    async fn new() -> Self {
        let fx = Fixture::new();
        let versions = vec![Vec::new(), b"original bytes A".to_vec(), b"original bytes B".to_vec()];
        for (name, bytes) in NAMES.iter().zip(&versions[1..]) {
            fx.write(name, bytes);
        }
        std::fs::create_dir_all(trash_bin(&fx)).unwrap();
        std::fs::create_dir_all(aside(&fx)).unwrap();
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let location = catalog.register_location(&fx.registration()).await.unwrap();
        let operation = catalog.begin_scan(location.id, None).await.unwrap();
        let files: Vec<_> = NAMES.iter().map(|name| fx.scan_file(name)).collect();
        finish(&catalog, &location, operation.id, files).await;
        let assets = catalog.location_assets(location.id).await.unwrap();
        let ids = NAMES.map(|name| by_name(&assets, name).id);
        for quality in [Quality::Usable, Quality::Unreviewed] {
            let mut expected_assets = Vec::new();
            for id in ids {
                expected_assets.push(expected(&catalog.asset(id).await.unwrap()));
            }
            catalog.set_quality(&expected_assets, quality, DiskProbe).await.unwrap();
        }
        Self { fx, catalog, location, ids, versions, running: None }
    }

    fn path(&self, i: usize) -> std::path::PathBuf {
        self.fx.root.join(NAMES[i])
    }

    /// Write the bytes of the next version, with an mtime no earlier write had.
    fn rewrite(&mut self, i: usize, put: Put) {
        let version = self.versions.len();
        let bytes = match put {
            Put::Shorter => format!("s{version:03}").into_bytes(),
            _ => format!("longer bytes, version {version:03}, of {}", NAMES[i]).into_bytes(),
        };
        std::fs::write(self.path(i), &bytes).unwrap();
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + version as u64);
        std::fs::File::options()
            .write(true)
            .open(self.path(i))
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        self.versions.push(bytes);
    }

    fn at_path(&self) -> Vec<usize> {
        (0..2).filter(|i| self.path(*i).exists()).collect()
    }

    async fn step(&mut self, op: Op) -> Option<(u64, u64, u64)> {
        match op {
            Op::Interrupt(mask) => {
                let id =
                    self.catalog.begin_content_verify_scan(self.location.id, None).await.unwrap();
                let held: Vec<usize> =
                    self.at_path().into_iter().filter(|i| mask & (1 << i) != 0).collect();
                self.batch(id.id, &held).await;
                let status =
                    self.catalog.abort_scan(id.id, ScanState::Canceled, "canceled").await.unwrap();
                return Some(triple(&status.progress));
            }
            Op::Arm => {
                let operation =
                    self.catalog.begin_content_verify_scan(self.location.id, None).await.unwrap();
                self.running = Some(operation.id);
            }
            Op::Complete => {
                let id = self.running.take().unwrap();
                let held = self.at_path();
                self.batch(id, &held).await;
                let files = held.iter().map(|i| self.fx.scan_file(NAMES[*i])).collect();
                let status = finish(&self.catalog, &self.location, id, files).await;
                return Some(triple(&status.progress));
            }
            Op::Offline => {
                let id = self.location.id;
                self.catalog
                    .mark_location_unavailable(id, Availability::Offline, "unmounted")
                    .await
                    .unwrap();
            }
            Op::Change(i) => self.rewrite(i, Put::Longer),
            Op::Trash(i) => {
                let sha256 = sha_of(&self.path(i));
                std::fs::rename(self.path(i), trash_bin(&self.fx).join(NAMES[i])).unwrap();
                let frame = TrashedFrame { asset_id: self.ids[i], sha256 };
                self.catalog.record_trashed(uuid::Uuid::new_v4(), &[frame]).await.unwrap();
            }
            Op::Delete(i) => std::fs::rename(self.path(i), aside(&self.fx).join(NAMES[i])).unwrap(),
            Op::Restore(i, put) => {
                let from = [trash_bin(&self.fx), aside(&self.fx)]
                    .map(|dir| dir.join(NAMES[i]))
                    .into_iter()
                    .find(|path| path.exists())
                    .unwrap();
                std::fs::rename(from, self.path(i)).unwrap();
                if put != Put::Same {
                    self.rewrite(i, put);
                }
            }
        }
        None
    }

    async fn batch(&self, operation: uuid::Uuid, held: &[usize]) {
        let files = held.iter().map(|i| self.fx.scan_file(NAMES[*i])).collect();
        let root = DiskProbe.root_identity(&self.location).unwrap();
        let batch = ScanBatch { files, ..ScanBatch::default() };
        self.catalog.apply_scan_batch(operation, &root, &batch, group).await.unwrap();
    }

    async fn frames(&self) -> [Asset; 2] {
        [
            self.catalog.asset(self.ids[0]).await.unwrap(),
            self.catalog.asset(self.ids[1]).await.unwrap(),
        ]
    }
}

async fn finish(
    catalog: &Catalog,
    location: &Location,
    operation: uuid::Uuid,
    files: Vec<platevault_model::ScanFile>,
) -> platevault_model::ScanOperation {
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: DiskProbe.root_identity(location).unwrap(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    let root_check = |location: &Location| DiskProbe.root_identity(location);
    catalog.finish_scan(operation, &observation, root_check, group).await.unwrap()
}

fn triple(progress: &ScanProgress) -> (u64, u64, u64) {
    (progress.rehash_total, progress.rehashed, progress.rehash_kept)
}

fn state_of(availability: Availability) -> State {
    match availability {
        Availability::Available => State::Available,
        Availability::Missing => State::Missing,
        Availability::Trashed => State::Trashed,
        _ => State::Other,
    }
}

/// The catalog's account of a scan, in the model's terms.
fn observed(
    real: &Real,
    counts: (u64, u64, u64),
    before: &[Asset; 2],
    after: &[Asset; 2],
) -> Expected {
    let frame = |i: usize| {
        let (before, after) = (&before[i], &after[i]);
        let verified = after.last_verified_at != before.last_verified_at;
        let digest = after.fingerprint.content_sha256.as_deref();
        let version = real.versions.iter().position(|bytes| Some(sha(bytes).as_str()) == digest);
        let state = state_of(after.availability);
        let version = version.map_or(0, |v| u32::try_from(v).unwrap());
        (verified, state, after.verification_pending, version)
    };
    Expected { counts, frames: [frame(0), frame(1)] }
}

/// Run one sequence; the first scan whose account differs from the model's.
async fn run(sequence: Vec<Op>) -> Option<String> {
    let mut model = Model::new();
    let mut real = Real::new().await;
    for (index, op) in sequence.iter().copied().enumerate() {
        let before = real.frames().await;
        let expected = model.step(op);
        let got = real.step(op).await;
        let (Some(expected), Some(counts)) = (expected, got) else {
            continue;
        };
        let after = real.frames().await;
        let got = observed(&real, counts, &before, &after);
        if got != expected {
            return Some(format!("{sequence:?} at op {index}: got {got:?}, model {expected:?}"));
        }
    }
    None
}

/// The shortest failing sequences first.
fn report(mut failures: Vec<String>) -> String {
    failures.sort_by_key(String::len);
    let shown: Vec<&String> = failures.iter().take(10).collect();
    format!("{} sequences disagree with the model; first:\n{shown:#?}", failures.len())
}

/// Run every sequence of exactly `length` operations ending in a scan (so every
/// shorter one as a prefix) and assert none disagrees with the model.
async fn check_every_sequence(length: usize) {
    // shortcut: 16 sequences at a time keeps the open catalogs and file handles
    // bounded while other test binaries run; raise it if hosts allow.
    const AT_ONCE: usize = 16;
    let started = std::time::Instant::now();
    let all = sequences(length);
    let executed = all.len();
    let mut running = tokio::task::JoinSet::new();
    let mut failures = Vec::new();
    for sequence in all {
        if running.len() == AT_ONCE {
            failures.extend(running.join_next().await.unwrap().unwrap());
        }
        running.spawn(run(sequence));
    }
    while let Some(done) = running.join_next().await {
        failures.extend(done.unwrap());
    }
    let total = covered(&Model::new(), length);
    eprintln!(
        "model check: {executed} sequences of {length} run, covering {total} of at most \
         {length} operations, in {:.1?}",
        started.elapsed()
    );
    assert!(failures.is_empty(), "{}", report(failures));
}

/// The default run: every sequence of at most `DEFAULT_LENGTH` operations.
#[tokio::test(flavor = "multi_thread")]
async fn every_short_sequence_matches_the_model() {
    check_every_sequence(DEFAULT_LENGTH).await;
}

/// Every sequence of up to five operations on two frames: the catalog's counts
/// and each frame's outcome equal the reference model's after every scan. About
/// 15 minutes; run it with `-- --ignored` (see the module docs).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "exhaustive depth-five generator, about 15 min; run with --ignored"]
async fn every_sequence_of_up_to_five_operations_matches_the_model() {
    check_every_sequence(LENGTH).await;
}

/// Review round 8, as the model states it (R1): a verify reads A, then is
/// canceled; B, the remaining file, is trashed; the location goes Offline; the
/// resumed verify finishes. Nothing remains, so A is kept and nothing is read:
/// `(0, 0, 1)`.
#[test]
fn the_model_keeps_a_completed_hash_when_the_last_remaining_frame_is_trashed() {
    let mut model = Model::new();
    let mut last = None;
    for op in ROUND_8 {
        assert!(model.valid(op), "{op:?}");
        last = model.step(op).or(last);
    }
    let last = last.unwrap();
    assert_eq!(last.counts, (0, 0, 1));
    assert!(!last.frames[0].0, "A is not read again");
}

const ROUND_8: [Op; 5] = [Op::Interrupt(0b01), Op::Trash(1), Op::Offline, Op::Arm, Op::Complete];

/// Review round 8 through the catalog: the same sequence, and the one without
/// the Offline step.
#[tokio::test]
async fn the_catalog_matches_the_model_on_the_round_8_sequence() {
    let mut failures = Vec::new();
    failures.extend(run(ROUND_8.to_vec()).await);
    failures.extend(run(vec![Op::Interrupt(0b01), Op::Trash(1), Op::Arm, Op::Complete]).await);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Review round 7, as the model states it: a verify reads A then is canceled; the
/// resumed verify arms (A kept, B owed); A is trashed and put back longer. A is
/// read once, as owed: `(2, 2, 0)`.
#[test]
fn the_model_counts_a_frame_trashed_after_the_arm_once() {
    let mut model = Model::new();
    let sequence =
        [Op::Interrupt(0b01), Op::Arm, Op::Trash(0), Op::Restore(0, Put::Longer), Op::Complete];
    let mut last = None;
    for op in sequence {
        assert!(model.valid(op), "{op:?}");
        last = model.step(op).or(last);
    }
    assert_eq!(last.unwrap().counts, (2, 2, 0));
    assert!(sequences(LENGTH).contains(&sequence.to_vec()), "the generator covers it");
}

/// Review round 7 on two frames, through the catalog: A trashed after the arm
/// counted it kept (put back longer or unchanged) or owed, then read once.
#[tokio::test]
async fn the_catalog_matches_the_model_on_the_round_7_sequences() {
    let tail = |put| [Op::Arm, Op::Trash(0), Op::Restore(0, put), Op::Complete];
    let mut failures = Vec::new();
    for (first, put) in [(0b01, Put::Longer), (0b01, Put::Same), (0b10, Put::Longer)] {
        let mut sequence = vec![Op::Interrupt(first)];
        sequence.extend(tail(put));
        failures.extend(run(sequence).await);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn the_generator_keeps_one_of_each_mirrored_pair() {
    let all = sequences(3);
    let unique: BTreeSet<Vec<Op>> = all.iter().cloned().collect();
    assert_eq!(unique.len(), all.len());
    for sequence in &all {
        let mirror: Vec<Op> = sequence.iter().map(|op| op.mirrored()).collect();
        assert!(mirror == *sequence || !unique.contains(&mirror), "{sequence:?}");
    }
}
