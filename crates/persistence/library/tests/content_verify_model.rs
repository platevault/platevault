// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Model-based check of a content-verify run's progress over two frames.
//!
//! `Model` is a small pure reference of what a run keeps, owes and reads. In
//! review round 10 it was rewritten by an author who saw only the spec lines
//! below, the op list and the output tuple, never the catalog or the earlier
//! model. Each rule cites `specs/064-library-inventory/spec.md` by line, or the
//! `ScanProgress` field docs (`platevault-model`) as the counter contract, or
//! says `spec silent` with the choice made:
//!
//! - S1 (spec.md:107, "Every query and total excludes Trashed frames"; counter
//!   contract): a scan's counters cover exactly the frames Available after the
//!   scan. A frame trashed mid-scan is neither owed nor kept. Spec silent: a
//!   frame the scan ends Missing is out as well, since no bytes are left to hash.
//! - S2 (spec.md:108, "keeps completed hashes, and hashing resumes with the
//!   remaining files"; spec.md:54, "does not rehash completed ones"): a hash an
//!   interrupted scan completed is kept by the next scan.
//! - S3, spec silent: an observed frame keeps its hash only while its bytes
//!   version is unchanged; an unobserved frame keeps it.
//! - S4, spec silent: Trash drops the frame's kept hash and pending mark, so a
//!   put-back is read (spec.md:107, "with a matching SHA-256 returns it").
//! - S5, spec silent: every read records the observed bytes as the digest.
//! - S6 (spec.md:95): an interrupted scan marks no frame Missing.
//! - S7 (spec.md:95, inferred; spec silent on the positive rule): a Completed
//!   scan of the whole location marks every unobserved non-Trashed frame Missing.
//! - S8 (spec.md:107, "A rescan keeps a Trashed frame's state Trashed").
//! - S9 (spec.md:107, spec.md:53): a put-back frame read at its path returns
//!   Available; with other bytes too (`ChangedContent` is applicability, S12).
//! - S10, spec silent: a Missing frame read at its path returns Available.
//! - S11 (spec.md:108, spec.md:54): Offline marks no frame Missing and keeps
//!   completed hashes. Spec silent: a scan that walks the location (Complete,
//!   or a batch that reads a file) proves the share is mounted again.
//! - S12 (spec.md:98, spec.md:48): different bytes leave the state Available.
//! - S13 (spec.md:108, "the remaining files"): after an unfinished scan, a
//!   counted frame neither read nor kept is pending.
//! - S14, spec silent: a Completed scan ends the run, so no hash is kept past it.
//! - S15 (counter contract): kept counts kept hashes; owed every other counted
//!   frame; read the counted frames the scan hashed.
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
enum State {
    Available,
    Missing,
    Trashed,
    /// Any other stored state; the model never leaves one.
    Other,
}

/// What a scan must leave, per the model: `(owed, read, kept)` and, per frame,
/// `(read, state, pending, digest version)`.
#[derive(Debug, PartialEq)]
struct Expected {
    counts: (u64, u64, u64),
    frames: [(bool, State, bool, u32); 2],
}

/// One frame. Versions number the bytes written; every write gets a new one.
#[derive(Clone, Debug)]
struct Frame {
    /// The file is at its recorded path.
    at_path: bool,
    /// Bytes version of the file, wherever it is.
    bytes: u32,
    /// Bytes version the recorded SHA-256 matches.
    digest: u32,
    state: State,
    /// Bytes version an unfinished verify run hashed (S2).
    kept_hash: Option<u32>,
    pending: bool,
}

#[derive(Clone, Debug)]
struct Model {
    frames: [Frame; 2],
    offline: bool,
    running: bool,
    next_version: u32,
}

impl Model {
    fn new() -> Self {
        let frame = |version| Frame {
            at_path: true,
            bytes: version,
            digest: version,
            state: State::Available,
            kept_hash: None,
            pending: false,
        };
        Self { frames: [frame(1), frame(2)], offline: false, running: false, next_version: 3 }
    }

    // V
    fn valid(&self, op: Op) -> bool {
        let at = |i: usize| i < 2 && self.frames[i].at_path;
        match op {
            Op::Interrupt(mask) => {
                !self.running && mask & !0b11 == 0 && (0..2).all(|i| mask & (1 << i) == 0 || at(i))
            }
            Op::Arm => !self.running,
            Op::Offline => !self.running && !self.offline,
            Op::Complete => self.running,
            Op::Change(i) | Op::Delete(i) => at(i),
            Op::Trash(i) => {
                at(i)
                    && self.frames[i].state != State::Trashed
                    && self.frames[i].bytes == self.frames[i].digest
            }
            Op::Restore(i, _) => i < 2 && !self.frames[i].at_path,
        }
    }

    /// Apply a valid operation; a scan returns what it must leave.
    fn step(&mut self, op: Op) -> Option<Expected> {
        match op {
            Op::Interrupt(mask) => return Some(self.scan(mask, false)),
            Op::Arm => self.running = true,
            Op::Complete => {
                self.running = false;
                return Some(self.scan(0b11, true));
            }
            // S11
            Op::Offline => self.offline = true,
            // S3: new bytes void a kept hash.
            Op::Change(i) => self.frames[i].bytes = self.bump(),
            Op::Trash(i) => {
                let frame = &mut self.frames[i];
                frame.at_path = false;
                frame.state = State::Trashed;
                // S4
                frame.kept_hash = None;
                frame.pending = false;
            }
            // Not told: the catalog is unchanged.
            Op::Delete(i) => self.frames[i].at_path = false,
            Op::Restore(i, put) => {
                if put != Put::Same {
                    // S3
                    self.frames[i].bytes = self.bump();
                }
                self.frames[i].at_path = true;
            }
        }
        None
    }

    fn bump(&mut self) -> u32 {
        let version = self.next_version;
        self.next_version += 1;
        version
    }

    fn scan(&mut self, mask: u8, complete: bool) -> Expected {
        let observed = [0, 1].map(|i| self.frames[i].at_path && mask & (1 << i) != 0);
        // S11: a scan that walks the location proves the share is mounted.
        if complete || observed.iter().any(|&seen| seen) {
            self.offline = false;
        }
        let finished = complete;
        let (mut owed, mut read, mut kept) = (0, 0, 0);
        let mut out = [(false, State::Other, false, 0); 2];
        for (i, frame) in self.frames.iter_mut().enumerate() {
            let mut hashed = false;
            let reused = if observed[i] {
                // S2, S3
                let reused = frame.kept_hash == Some(frame.bytes);
                if !reused {
                    hashed = true;
                    // S5
                    frame.digest = frame.bytes;
                    // S9, S10, S12
                    frame.state = State::Available;
                    // S2
                    frame.kept_hash = Some(frame.bytes);
                }
                reused
            } else {
                if finished && frame.state != State::Trashed {
                    // S7
                    frame.state = State::Missing;
                }
                // S3 (unobserved keeps its hash); S6, S8, S11 keep the state.
                frame.kept_hash.is_some()
            };
            // S1
            let counted = frame.state == State::Available;
            if counted {
                // S15
                if reused {
                    kept += 1;
                } else {
                    owed += 1;
                }
                if hashed {
                    read += 1;
                }
            }
            if finished {
                // S14
                frame.kept_hash = None;
                frame.pending = false;
            } else {
                // S13
                frame.pending = counted && !hashed && !reused;
            }
            out[i] = (hashed, frame.state, frame.pending, frame.digest);
        }
        Expected { counts: (owed, read, kept), frames: out }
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

/// Review round 8, as the model states it (S1, S2): a verify reads A, then is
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

/// Review round 9: a verify arms with A and B owed, B is trashed before the
/// walk, and the verify finishes with A. B is not owed (S1): `(1, 1, 0)`. The
/// kept and Missing forms drop out the same way.
const ROUND_9: [&[Op]; 3] = [
    &[Op::Arm, Op::Trash(1), Op::Complete],
    &[Op::Interrupt(0b01), Op::Arm, Op::Trash(0), Op::Complete],
    &[Op::Arm, Op::Delete(1), Op::Complete],
];

#[test]
fn the_model_does_not_count_a_frame_that_leaves_mid_scan() {
    for sequence in ROUND_9 {
        let mut model = Model::new();
        let mut last = None;
        for op in sequence {
            assert!(model.valid(*op), "{op:?}");
            last = model.step(*op).or(last);
        }
        assert_eq!(last.unwrap().counts, (1, 1, 0), "{sequence:?}");
    }
}

/// Review round 9 through the catalog: the frame trashed (owed or kept) or
/// deleted after the arm is in none of the scan's counts.
#[tokio::test]
async fn the_catalog_does_not_count_a_frame_trashed_mid_scan() {
    let mut failures = Vec::new();
    for sequence in ROUND_9 {
        failures.extend(run(sequence.to_vec()).await);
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
