// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Crate-private row and plan types shared by the scan, correction and regroup
//! code (moved from `lib.rs`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use platevault_model::{
    Association, CaptureKey, FileIdentity, NativePath, Revision, ScanProgress, ScanState, Session,
    SessionCandidate, SessionFraming,
};
use uuid::Uuid;

use crate::Result;

#[derive(Default)]
pub struct ScanMarks {
    /// The scan also verifies unreviewed frames holding a bound digest.
    pub verify_content: bool,
    /// Set by the scan's supervisor to stop content hashing between files.
    pub canceled: Option<Arc<AtomicBool>>,
    /// The frames the operation's rehash progress counts (`RunCounts`).
    pub counts: RunCounts,
}

/// The frames one operation's rehash progress counts, by asset id. `kept` are
/// the frames the arm counted kept that no read of this scan has revoked;
/// `owed` every frame it counted owed, from the arm, a revoked keep or a read
/// of a return the arm left out; `read` the frames of `owed` it read. Each frame
/// counts once: `rehash_kept` is `kept`, `rehash_total` is `owed`, and
/// `rehashed` is `read`. A frame the scan ends Trashed or Missing leaves all
/// three (`uncount_departed`).
#[derive(Clone, Default)]
pub struct RunCounts {
    pub kept: HashSet<Uuid>,
    pub owed: HashSet<Uuid>,
    pub read: HashSet<Uuid>,
}

#[derive(Clone, Copy)]
pub enum Cause {
    Correction(Uuid),
    Scan(Uuid),
}

impl Cause {
    pub const fn id(self) -> Uuid {
        match self {
            Self::Correction(id) | Self::Scan(id) => id,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Correction(_) => "correction",
            Self::Scan(_) => "scan",
        }
    }
}

pub struct OperationRow {
    pub id: Uuid,
    pub location_id: Uuid,
    pub scope: NativePath,
    pub state: ScanState,
    pub root_identity: FileIdentity,
    pub location_revision: Revision,
    pub progress: ScanProgress,
    pub complete: Vec<NativePath>,
    pub incomplete: Vec<NativePath>,
    pub identity_verified: bool,
    /// The operation began or resumed its rehash run (see `arm_verification`).
    pub verification_armed: bool,
    pub revision: Revision,
    pub started_at: String,
    pub finished_at: Option<String>,
}

pub struct SessionRow {
    pub session: Session,
    pub superseded_by: Option<i64>,
}

pub struct PriorSession {
    pub name: Option<String>,
    pub notes: Option<String>,
    pub key: CaptureKey,
    pub members: BTreeSet<Uuid>,
    pub framing: Option<SessionFraming>,
    /// The session's first frame before this regroup's change, and its rank
    /// in capture order among the other sessions' first frames.
    pub first_frame: Option<(usize, Uuid)>,
}

#[derive(Default)]
pub struct GroupPlan {
    pub kept: Vec<(Uuid, SessionCandidate, BTreeSet<Uuid>)>,
    pub created: Vec<SessionCandidate>,
    pub superseded: BTreeSet<Uuid>,
}

pub type DigestMap = HashMap<Vec<u8>, Result<String>>;
pub type AssociationIndex = HashMap<(Uuid, &'static str), Association>;
