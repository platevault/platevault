// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Project's `Output/` on the composed library (spec 070 RES-FR-01/02/06 to
//! RES-FR-08/11, CAL-FR-06; D-W93, D-W98).
//!
//! Every file in `<Project>/Output/` is a Result: tools never write there, so
//! nothing needs accepting and a tool rerun never changes one. [`OutputWatch`]
//! keeps each open Project's Output step current and finds the generated
//! masters in its `Processing/`; Copy to Output copies one file into
//! `Output/` with the storage journal's verified transfer. Nothing records
//! which inputs produced a Result or where a copy came from, and a Result is
//! never an input (D-W93).
//!
//! A walk never follows a link or junction and reads no file in `Output/`: a
//! file reads Settled once its no-follow fingerprint held across the
//! stable-size window ([`workflow_artifacts::watcher::check_stability`]), and
//! "Still being written" until then. What a walk cannot read keeps its record
//! as Unreadable; only a file a readable walk no longer finds leaves the
//! table. A file belongs to a panel only by lying in `Output/Panels/<folder>/`,
//! the folder token of the panel group (RES-FR-08); no header or name is read
//! for it.

mod watch;

pub use watch::{OutputWatch, OutputWatchSettings};

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use metadata_core::MetadataExtractor;
use metadata_fits::FitsExtractor;
use metadata_xisf::XisfExtractor;
use persistence_library::{OutputBasis, OutputCopy};
use uuid::Uuid;
use workflow_artifacts::watcher::{check_stability, FileSnapshot, StabilityStatus};

use crate::calibration::Rules;
use crate::custody::trash::{OsTrash, SystemTrash};
use crate::custody::{observe_entry, observe_source, observe_with_prefix};
use crate::inventory::{self, VolumeCache};
use crate::layout::{self, OUTPUT_FOLDER, PROCESSING_FOLDER};
use crate::library::{blocking, Library};
use crate::{
    CalibrationMasterAge, CalibrationRules, CaptureMetadata, Classification, EntryEvidence,
    EntryKind, InputKind, ItemOutcome, ItemReason, LibraryError, LibraryErrorCode,
    MasterOfferState, MasterRefusal, NativePath, ObservationFingerprint, OutputKind,
    OutputObservation, OutputOrigin, OutputState, ProcessingMasterListing, ProcessingMasterOffer,
    ReasonCode, TransferDestination, OUTPUT_PANELS,
};

fn invalid(message: impl Into<String>) -> LibraryError {
    LibraryError::InvalidInput(message.into())
}

// ── Place ────────────────────────────────────────────────────────────────────

/// Where one Project's folders are, as its record names them: the Project
/// folder in its processing location, and each panel group's folder token.
#[derive(Clone, Debug)]
struct Place {
    project: PathBuf,
    panels: Vec<(Uuid, String)>,
}

impl Place {
    /// `None` until the Project has a processing location (no assumed root).
    /// A panel group whose name leaves no folder token holds no file.
    fn of(basis: &OutputBasis) -> Result<Option<Self>, LibraryError> {
        let Some(parent) = &basis.parent else {
            return Ok(None);
        };
        let project = layout::project_folder(&parent.to_path_buf()?, &basis.name)?;
        let panels = basis
            .panels
            .iter()
            .filter_map(|panel| Some((panel.group_id, layout::folder_token(&panel.name).ok()?)))
            .collect();
        Ok(Some(Self { project, panels }))
    }

    fn output(&self) -> PathBuf {
        self.project.join(OUTPUT_FOLDER)
    }

    fn processing(&self) -> PathBuf {
        self.project.join(PROCESSING_FOLDER)
    }

    /// The panel group whose `Output/Panels/<folder>/` holds `relative`.
    fn panel_of(&self, relative: &Path) -> Option<Uuid> {
        let mut parts = relative.components();
        let (Some(Component::Normal(first)), Some(Component::Normal(folder)), Some(_)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        if first != OUTPUT_PANELS {
            return None;
        }
        self.panels.iter().find(|(_, token)| folder == token.as_str()).map(|(id, _)| *id)
    }
}

/// The place of an open Project, or why its Output is not writable. A
/// refusal for a master offer (`offer`) is the typed Hide and Restore refusal
/// Calibration gives for the master (RES-FR-07).
async fn open_place(
    library: &Library,
    project_id: Uuid,
    offer: Option<Uuid>,
) -> Result<(OutputBasis, Place), LibraryError> {
    let basis = library.catalog().output_basis(project_id).await?;
    if !basis.lifecycle.is_open() {
        return Err(match offer {
            Some(offer) => MasterRefusal::project_locked(offer, basis.lifecycle, &basis.name),
            None => invalid(format!("a {} Project's Output is read-only", basis.lifecycle)),
        });
    }
    let place = Place::of(&basis)?
        .ok_or_else(|| invalid("choose the Project's processing location first"))?;
    Ok((basis, place))
}

// ── Walking and settling ─────────────────────────────────────────────────────

/// One regular file a walk found.
struct Found {
    path: PathBuf,
    size_bytes: u64,
    /// `None` while the file cannot be fingerprinted (held by its writer).
    fingerprint: Option<ObservationFingerprint>,
}

/// What one no-follow walk below a folder found.
#[derive(Default)]
struct Walked {
    files: Vec<Found>,
    /// Every real folder entered, the root included.
    folders: BTreeSet<PathBuf>,
    /// Folders and entries that could not be read.
    unreadable: Vec<PathBuf>,
}

enum Tree {
    Walked(Walked),
    /// The folder does not exist.
    Absent,
    /// The folder, or what holds it, cannot be read, or it is a link.
    Unreadable,
}

/// Folder clutter the operating system writes, and the partial files of a
/// copy in flight: never a Result.
fn clutter(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with('.')
        || name.eq_ignore_ascii_case("thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
}

/// Every regular file below `root`, of any kind, never following a link or
/// junction. A folder or entry that cannot be read is listed unreadable.
fn walk(root: &Path, volumes: &VolumeCache) -> Tree {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Tree::Absent,
        Err(_) => return Tree::Unreadable,
        Ok(metadata)
            if fs_pathsafe::is_link_or_junction_metadata(&metadata) || !metadata.is_dir() =>
        {
            return Tree::Unreadable;
        }
        Ok(_) => {}
    }
    let mut walked = Walked::default();
    walked.folders.insert(root.to_path_buf());
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(_) if folder == root => return Tree::Unreadable,
            Err(_) => {
                walked.unreadable.push(folder);
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                walked.unreadable.push(folder.clone());
                continue;
            };
            if clutter(&entry.file_name()) {
                continue;
            }
            let path = entry.path();
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    walked.unreadable.push(path);
                    continue;
                }
            };
            if fs_pathsafe::is_link_or_junction_metadata(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                walked.folders.insert(path.clone());
                pending.push(path);
            } else if metadata.is_file() {
                let fingerprint = inventory::probe_fingerprint_in(&path, volumes).ok();
                walked.files.push(Found { path, size_bytes: metadata.len(), fingerprint });
            }
        }
    }
    walked.files.sort_by(|left, right| left.path.cmp(&right.path));
    Tree::Walked(walked)
}

/// `Output/` as one pass reads it: unreadable while its Project folder is
/// (an offline volume), so nothing recorded is taken for removed.
fn walk_output(place: &Place, volumes: &VolumeCache) -> Tree {
    match fs::symlink_metadata(&place.project) {
        Ok(metadata)
            if metadata.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&metadata) =>
        {
            walk(&place.output(), volumes)
        }
        _ => Tree::Unreadable,
    }
}

/// One file's fingerprint and since when it held.
struct Seen {
    fingerprint: ObservationFingerprint,
    since: FileSnapshot,
    settled: bool,
}

/// The stable-size memory of one folder's files across passes.
#[derive(Default)]
struct Settler {
    seen: HashMap<PathBuf, Seen>,
}

impl Settler {
    /// Settled once `found` kept one fingerprint across `window`; a file
    /// recorded Settled with this fingerprint (before a restart) stays so.
    fn state(
        &mut self,
        found: &Found,
        recorded_settled: bool,
        now: Instant,
        window: Duration,
    ) -> OutputState {
        let Some(fingerprint) = &found.fingerprint else {
            self.seen.remove(&found.path);
            return OutputState::Settling;
        };
        if let Some(seen) = self.seen.get_mut(&found.path) {
            if seen.fingerprint == *fingerprint {
                if !seen.settled {
                    let size = fingerprint.size_bytes;
                    seen.settled = matches!(
                        check_stability(&found.path, &seen.since, now, window, |_| Some(size)),
                        StabilityStatus::Stable { .. }
                    );
                }
                return if seen.settled { OutputState::Settled } else { OutputState::Settling };
            }
        }
        let since = FileSnapshot { size_bytes: fingerprint.size_bytes, arrived_at: now };
        self.seen.insert(
            found.path.clone(),
            Seen { fingerprint: fingerprint.clone(), since, settled: recorded_settled },
        );
        if recorded_settled {
            OutputState::Settled
        } else {
            OutputState::Settling
        }
    }

    /// Forget every file a pass no longer found.
    fn keep(&mut self, found: &[Found]) {
        let present: BTreeSet<&Path> = found.iter().map(|found| found.path.as_path()).collect();
        self.seen.retain(|path, _| present.contains(path.as_path()));
    }
}

// ── Masters in Processing/ ───────────────────────────────────────────────────

/// Whether a header adapter reads the file: the only files a master can be.
fn header_readable(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        let extension = extension.to_string_lossy().to_ascii_lowercase();
        FitsExtractor.supports_extension(&extension) || XisfExtractor.supports_extension(&extension)
    })
}

/// The capture metadata the header adapters read.
pub(crate) fn header_metadata(path: &Path) -> Option<CaptureMetadata> {
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let raw = if FitsExtractor.supports_extension(&extension) {
        FitsExtractor.extract(path)
    } else if XisfExtractor.supports_extension(&extension) {
        XisfExtractor.extract(path)
    } else {
        return None;
    };
    raw.ok().flatten().map(|raw| CaptureMetadata::from(&raw))
}

/// How many leading bytes of `path` a header adapter reads: none for a file
/// no adapter reads.
fn header_prefix_limit(path: &Path) -> usize {
    let Some(extension) = path.extension() else {
        return 0;
    };
    let extension = extension.to_string_lossy().to_ascii_lowercase();
    if FitsExtractor.supports_extension(&extension) {
        metadata_fits::HEADER_PREFIX_MAX
    } else if XisfExtractor.supports_extension(&extension) {
        metadata_xisf::HEADER_PREFIX_MAX
    } else {
        0
    }
}

/// [`header_metadata`] of `prefix`, the leading bytes of the file at `path`
/// already read, so the header is of exactly those bytes.
pub(crate) fn header_from_prefix(path: &Path, prefix: &[u8]) -> Option<CaptureMetadata> {
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let raw = if FitsExtractor.supports_extension(&extension) {
        FitsExtractor.extract_from_prefix(path, prefix)
    } else if XisfExtractor.supports_extension(&extension) {
        XisfExtractor.extract_from_prefix(path, prefix)
    } else {
        return None;
    };
    raw.ok().flatten().map(|raw| CaptureMetadata::from(&raw))
}

/// One no-follow read of the file at `path`, reached from `root` one folder
/// at a time: its evidence, with its digest, and the leading bytes a header
/// adapter reads, taken from that same read. The seam tests replace.
type ReadHashed<'a> = &'a dyn Fn(&Path, &Path) -> Result<(EntryEvidence, Vec<u8>), LibraryError>;

pub(crate) fn read_hashed(
    root: &Path,
    path: &Path,
) -> Result<(EntryEvidence, Vec<u8>), LibraryError> {
    observe_with_prefix(Some(root), path, header_prefix_limit(path))
}

const DATE: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

/// The capture date a master's header names (CAL-FR-15): its DATE-OBS, else
/// DATE-LOC, else `None`. A value that is not a whole date or timestamp is
/// skipped for the next.
pub(crate) fn captured_on(observed: &CaptureMetadata) -> Option<time::Date> {
    [observed.date_obs.as_deref(), observed.date_local.as_deref()]
        .into_iter()
        .find_map(|text| capture_date(text?))
}

/// The UTC calendar date of a FITS or XISF date value: `YYYY-MM-DD`, or that
/// with `Thh:mm:ss` and optional fractional seconds. A timestamp with `Z` or
/// a `+hh:mm`/`-hh:mm` offset is moved to UTC first; one without is read as
/// written (FITS DATE-OBS is UTC). Anything else, including another
/// separator than `T`, trailing text, an impossible time or a UTC date out
/// of range, is `None`.
fn capture_date(text: &str) -> Option<time::Date> {
    const LOCAL: &[time::format_description::BorrowedFormatItem<'static>] = time::macros::format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]"
    );
    const ZONED: &[time::format_description::BorrowedFormatItem<'static>] = time::macros::format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]][offset_hour sign:mandatory]:[offset_minute]"
    );
    let text = text.trim();
    if let Ok(date) = time::Date::parse(text, DATE) {
        return Some(date);
    }
    if let Ok(at) = time::PrimitiveDateTime::parse(text, LOCAL) {
        return Some(at.date());
    }
    // `Rfc3339` skips the date-time separator without checking it, so the
    // zoned form is spelled out here, `T` included.
    if let Some(utc) = text.strip_suffix('Z') {
        return time::PrimitiveDateTime::parse(utc, LOCAL).ok().map(time::PrimitiveDateTime::date);
    }
    let at = time::OffsetDateTime::parse(text, ZONED).ok()?;
    let offset = at.offset();
    if offset.whole_hours().abs() > 23 {
        return None;
    }
    // Checked arithmetic, not `to_offset`: a UTC day outside the supported
    // years is no date, never a panic (`checked_to_offset` still trips a
    // debug assertion at the lower bound in `time` 0.3.54).
    time::PrimitiveDateTime::new(at.date(), at.time())
        .checked_sub(time::Duration::seconds(offset.whole_seconds().into()))
        .map(time::PrimitiveDateTime::date)
}

/// A generated calibration master by CAL's classification of its header and
/// name (CAL-FR-06), with the header it read: only a master, never a raw
/// calibration frame.
pub(crate) fn master_classification(
    path: &Path,
    relative: &Path,
) -> Option<(Classification, CaptureMetadata)> {
    let observed = header_metadata(path).unwrap_or_default();
    let classification = Rules.classify(&observed, &NativePath::from_path(relative))?;
    classification.master.is_some().then_some((classification, observed))
}

/// A settled file of `Processing/` a pass reads as a possible master.
struct MasterCandidate {
    path: PathBuf,
    relative: PathBuf,
    fingerprint: ObservationFingerprint,
}

/// What reading one candidate found: a master hashed at the fingerprint it
/// settled with, with the capture date its header named, or no master.
struct Classified {
    candidate: MasterCandidate,
    master: Option<(Classification, String, Option<String>)>,
}

/// Classify each candidate of `processing` and hash each master (blocking).
/// A file that changed while it was read is left for the next pass.
fn classify(processing: &Path, candidates: Vec<MasterCandidate>) -> Vec<Classified> {
    classify_with(&read_hashed, processing, candidates)
}

/// [`classify`] through `read`. A master's classification and capture date
/// come from the header bytes of the read that hashed it, never from another
/// read of the path.
fn classify_with(
    read: ReadHashed<'_>,
    processing: &Path,
    candidates: Vec<MasterCandidate>,
) -> Vec<Classified> {
    candidates
        .into_iter()
        .filter_map(|candidate| {
            // A cheap first look skips files that are not masters unhashed.
            if master_classification(&candidate.path, &candidate.relative).is_none() {
                return Some(Classified { candidate, master: None });
            }
            let (evidence, prefix) = read(processing, &candidate.path).ok()?;
            let sha256 =
                evidence.sha256.filter(|_| evidence.fingerprint == candidate.fingerprint)?;
            let observed = header_from_prefix(&candidate.path, &prefix).unwrap_or_default();
            let Some(classification) = Rules
                .classify(&observed, &NativePath::from_path(&candidate.relative))
                .filter(|classification| classification.master.is_some())
            else {
                return Some(Classified { candidate, master: None });
            };
            let captured = captured_on(&observed).and_then(|date| date.format(DATE).ok());
            Some(Classified { candidate, master: Some((classification, sha256, captured)) })
        })
        .collect()
}

// ── Hide and Restore on a Processing master offer ────────────────────────────

/// Read a Processing offer's file for an adoption review (CAL-FR-06/07):
/// the Project's `Processing/` folder and its identity, then the offered file
/// reached from it without following a link, hashed in one read whose header
/// bytes are classified. Only the bytes the offer names, and only a master.
///
/// # Errors
/// `NotFound` for an unknown offer; `InvalidInput` for another digest than
/// `expected_sha256`, an adopted offer, a Project without a processing
/// location, or a file that no longer holds the offered master's bytes or is
/// not a master; the folder's identity errors.
pub(crate) async fn read_offer(
    library: &Library,
    offer_id: Uuid,
    expected_sha256: &str,
) -> Result<persistence_library::OfferRead, LibraryError> {
    let offer = library.catalog().processing_master_offer(offer_id).await?;
    if offer.sha256 != expected_sha256 {
        return Err(invalid(format!("offer {} changed; refresh the offer", offer.id)));
    }
    if offer.state == MasterOfferState::Adopted {
        return Err(invalid(format!("offer {} was already adopted", offer.id)));
    }
    let basis = library.catalog().output_basis(offer.project_id).await?;
    let place = Place::of(&basis)?
        .ok_or_else(|| invalid("the offer's Project has no processing location"))?;
    let processing = place.processing();
    let relative = offer.path.relative_path()?;
    blocking(move || {
        let folder_identity = inventory::observe_root_identity(&processing)?;
        let source = processing.join(&relative);
        let gone =
            || invalid(format!("{} no longer holds the offered master's bytes", source.display()));
        let (evidence, prefix) = read_hashed(&processing, &source)?;
        if evidence.kind != EntryKind::File || evidence.sha256.as_deref() != Some(&offer.sha256) {
            return Err(gone());
        }
        let observed = header_from_prefix(&source, &prefix).unwrap_or_default();
        let classification = Rules
            .classify(&observed, &offer.path)
            .filter(|classification| classification.master.is_some())
            .ok_or_else(|| invalid(format!("{} is not a master", source.display())))?;
        Ok(persistence_library::OfferRead {
            offer_id: offer.id,
            folder: processing,
            folder_identity,
            relative_path: offer.path,
            fingerprint: evidence.fingerprint,
            sha256: offer.sha256,
            classification,
            observed,
        })
    })
    .await
}

impl Library {
    /// Hide on a generated master offer in a Project's Output step
    /// (RES-FR-11, CAL-FR-06): the decline for the bytes with
    /// `expected_sha256`, the digest the step showed. The master stays a
    /// candidate in Calibration; no file is touched.
    ///
    /// # Errors
    /// `NotFound` for an unknown offer; `InvalidInput` for a digest the offer
    /// does not have, an adopted master, a read-only Project Output, or no
    /// processing location.
    pub async fn dismiss_processing_master(
        &self,
        offer_id: Uuid,
        expected_sha256: &str,
    ) -> Result<ProcessingMasterOffer, LibraryError> {
        let offer = self.catalog().processing_master_offer(offer_id).await?;
        if offer.sha256 != expected_sha256 {
            return Err(invalid(format!("offer {} changed; refresh the Output step", offer.id)));
        }
        open_place(self, offer.project_id, Some(offer.id)).await?;
        self.catalog().dismiss_processing_master(offer_id, expected_sha256).await
    }

    /// Restore on a hidden generated master offer: offer it again, provided
    /// its source in the Project's `Processing/` still holds the bytes the
    /// offer names (`expected_sha256`). Only the catalog changes; changed
    /// bytes are offered afresh by the next pass.
    ///
    /// # Errors
    /// `NotFound` for an unknown offer; `InvalidInput` for a digest the offer
    /// does not have, an offer that is not hidden, an adopted master, a
    /// read-only Project Output, no processing location, or a changed or gone
    /// source; access errors reading the source.
    pub async fn restore_processing_master(
        &self,
        offer_id: Uuid,
        expected_sha256: &str,
    ) -> Result<ProcessingMasterOffer, LibraryError> {
        let offer = self.catalog().processing_master_offer(offer_id).await?;
        restorable(&offer, expected_sha256)?;
        let (_, place) = open_place(self, offer.project_id, Some(offer.id)).await?;
        let processing = place.processing();
        let source = processing.join(offer.path.relative_path()?);
        let hashed_path = offer.path.clone();
        let shown = source.display().to_string();
        let unchanged =
            blocking(move || Ok(holding(&processing, &source, &offer.sha256)?.is_some())).await?;
        if !unchanged {
            return Err(invalid(format!(
                "{shown} no longer holds the hidden master's bytes, so it can't be restored"
            )));
        }
        // The transaction checks the digest, the path and the state again.
        self.catalog().restore_processing_master(offer_id, expected_sha256, &hashed_path).await
    }
}

/// Whether `source`, reached from `processing` one folder at a time without
/// following a link, is a file holding the bytes with `sha256` (blocking):
/// its fingerprint when it does, `None` when it is known not to (gone,
/// different bytes, not a file, or not reached that way: a link on the way).
/// Restore and the watcher both decide by it, so the watcher keeps an offer
/// only where Restore accepts it.
///
/// # Errors
/// Any other failure, such as a file that cannot be opened or changed while
/// it was read: whether the file holds the bytes is unknown.
pub(crate) fn holding(
    processing: &Path,
    source: &Path,
    sha256: &str,
) -> Result<Option<ObservationFingerprint>, LibraryError> {
    match observe_source(processing, source) {
        Ok(evidence) => Ok((evidence.kind == EntryKind::File
            && evidence.sha256.as_deref() == Some(sha256))
        .then_some(evidence.fingerprint)),
        Err(error) if error.code() == LibraryErrorCode::NotFound => Ok(None),
        Err(error)
            if matches!(
                error.code(),
                LibraryErrorCode::IdentityConflict | LibraryErrorCode::InvalidInput
            ) =>
        {
            // A conflict is also how an unreadable file reports, and a
            // non-file reports as invalid input; only a path whose entries
            // explain it (gone, a link, not a file) is known.
            if unreached(processing, source) {
                Ok(None)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

/// The capture date in the header of `source` while it holds the bytes with
/// `sha256` (blocking): one rooted, no-follow read hashes the file and keeps
/// its header bytes, and the date is read from those bytes only once their
/// digest is `sha256`, so it is never another file's. `None` for a file that
/// is gone, linked, rewritten or unreadable.
fn verified_capture_date(processing: &Path, source: &Path, sha256: &str) -> Option<time::Date> {
    verified_capture_date_with(&read_hashed, processing, source, sha256)
}

fn verified_capture_date_with(
    read: ReadHashed<'_>,
    processing: &Path,
    source: &Path,
    sha256: &str,
) -> Option<time::Date> {
    let (evidence, prefix) = read(processing, source).ok()?;
    if evidence.kind != EntryKind::File || evidence.sha256.as_deref() != Some(sha256) {
        return None;
    }
    captured_on(&header_from_prefix(source, &prefix)?)
}

/// Whether `source` is known not to be a regular file reached from
/// `processing` through folders alone: an entry on the way is gone, a link,
/// or not a folder, or the entry itself is not a regular file.
fn unreached(processing: &Path, source: &Path) -> bool {
    let Ok(relative) = source.strip_prefix(processing) else {
        return true;
    };
    let mut at = processing.to_path_buf();
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let metadata = match fs::symlink_metadata(&at) {
            Ok(metadata) => metadata,
            Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
        };
        let last = parts.peek().is_none();
        if fs_pathsafe::is_link_or_junction_metadata(&metadata)
            || (last && !metadata.is_file())
            || (!last && !metadata.is_dir())
        {
            return true;
        }
    }
    false
}

/// Whether Restore may answer `offer`, read before its source is hashed: the
/// digest the caller saw, and a hidden offer.
fn restorable(offer: &ProcessingMasterOffer, expected_sha256: &str) -> Result<(), LibraryError> {
    if offer.sha256 != expected_sha256 {
        return Err(invalid(format!("offer {} changed; refresh the Output step", offer.id)));
    }
    match offer.state {
        MasterOfferState::Dismissed => Ok(()),
        MasterOfferState::Offered => Err(invalid(format!("offer {} is not hidden", offer.id))),
        MasterOfferState::Adopted => {
            Err(invalid(format!("offer {} was adopted into the calibration library", offer.id)))
        }
    }
}

// ── Output listing ──────────────────────────────────────────────────────────
impl Library {
    /// The Project's Output listing as recorded by the last folder observation.
    /// This reads the catalog only; use [`OutputWatch::rescan`] for an explicit
    /// filesystem walk that refreshes the listing.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; persistence errors for a corrupt record.
    pub async fn project_output_list(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<OutputObservation>, LibraryError> {
        self.catalog().project_outputs(project_id).await
    }

    /// The Project's `Processing/` folder as its record names it, where the
    /// file picker for Copy to Output starts; `None` until the Project has a
    /// processing location. The folder need not exist yet.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; catalog errors.
    pub async fn project_processing_folder(
        &self,
        project_id: Uuid,
    ) -> Result<Option<PathBuf>, LibraryError> {
        let basis = self.catalog().output_basis(project_id).await?;
        Ok(Place::of(&basis)?.map(|place| place.processing()))
    }

    /// Every generated master the Project's `Processing/` offered, hidden ones
    /// included and listed as hidden (J26 S8-S9c, RES-FR-11, CAL-FR-06). A dark
    /// or bias carries its age and Old flag from the capture date recorded
    /// with its digest (CAL-FR-15); a flat is exempt. An offer recorded before
    /// dates were kept is dated from its file only while that file, reached
    /// from `Processing/` without a link, still holds the offered bytes. The
    /// catalog inputs come from one snapshot, and today is read once.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; catalog errors.
    pub async fn project_processing_master_offers(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<ProcessingMasterListing>, LibraryError> {
        let (basis, offers, settings) = self.catalog().processing_master_basis(project_id).await?;
        let processing = Place::of(&basis)?.map(|place| place.processing());
        let old_after_days = settings.calibration.old_master_after_days;
        let today = time::OffsetDateTime::now_utc().date();
        let mut listed = Vec::with_capacity(offers.len());
        for offer in offers {
            let captured = match (&offer.captured_on, &processing, offer.classification.kind) {
                (_, _, InputKind::Flat) | (None, None, _) => None,
                (Some(date), _, _) => time::Date::parse(date, DATE).ok(),
                (None, Some(processing), _) => {
                    let root = processing.clone();
                    let file = processing.join(offer.path.relative_path()?);
                    let sha256 = offer.sha256.clone();
                    blocking(move || Ok(verified_capture_date(&root, &file, &sha256))).await?
                }
            };
            let age = captured
                .map(|date| CalibrationMasterAge::from_capture_date(date, today, old_after_days));
            listed.push(ProcessingMasterListing {
                hidden: offer.state == MasterOfferState::Dismissed,
                age_days: age.map(|age| age.days),
                old: age.is_some_and(|age| age.old),
                offer,
            });
        }
        Ok(listed)
    }

    /// Set the Kind and Channel of the Result at `path`, relative to the
    /// Project's `Output/` (RES-AC-24, J26 S5). Nothing else of the row
    /// changes, nothing asks for acceptance and no lineage is recorded; a
    /// later pass keeps both.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project or a path the Output step does not
    /// list; `InvalidInput` for a Project that is not open, a blank Channel or
    /// a blank Other kind. Catalog errors.
    pub async fn set_output_details(
        &self,
        project_id: Uuid,
        path: &NativePath,
        kind: Option<OutputKind>,
        channel: Option<String>,
    ) -> Result<OutputObservation, LibraryError> {
        self.catalog().set_output_details(project_id, path, kind, channel).await
    }
}

// ── Copy to Output ──────────────────────────────────────────────────────────
impl Library {
    /// Copy to Output… (RES-FR-02, RES-AC-02/25): copy the regular file at
    /// `source` into the Project's `Output/` as `name`, a path relative to it,
    /// under the Project's Copy to Output operation. The copy goes through the
    /// storage journal's verified transfer: the source is hashed now, re-read
    /// against that digest as it is copied, and the copy is re-read and
    /// compared before it is listed as Copied with the digest. The source stays
    /// where it is, unchanged, and nothing at the destination is ever
    /// replaced. A copy of a master the Project offered is prefilled as that
    /// calibration master.
    ///
    /// # Errors
    /// `InvalidInput` for a Project that is not open, has no processing
    /// location or runs another operation; for a name that is absolute,
    /// empty or leaves `Output/`; for a source in `Output/` or one that is
    /// not a regular file; for a name `Output/` already holds (choose another
    /// name); and naming why a copy that started did not verify, which lists
    /// nothing. Access, identity and catalog errors.
    pub async fn copy_to_output(
        &self,
        project_id: Uuid,
        source: &NativePath,
        name: &NativePath,
    ) -> Result<OutputObservation, LibraryError> {
        let (_, place) = open_place(self, project_id, None).await?;
        let relative = name.relative_path()?;
        if relative.as_os_str().is_empty() {
            return Err(invalid("name the copy in Output/"));
        }
        let source_path = source.to_path_buf()?;
        let output = place.output();
        if layout::inside(&source_path, &output) {
            return Err(invalid(format!("{} is already in Output/", source_path.display())));
        }
        let destination_file = output.join(&relative);
        let shown = relative.display().to_string();
        let evidence = blocking(move || {
            match fs::symlink_metadata(&destination_file) {
                Ok(_) => {
                    return Err(invalid(format!(
                        "Output/{shown} already exists; choose another name"
                    )))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(LibraryError::from_io(&destination_file, &error)),
            }
            let evidence = observe_entry(&source_path)?;
            if evidence.kind != EntryKind::File {
                return Err(invalid(format!(
                    "{} is not a regular file; links are not followed",
                    source_path.display()
                )));
            }
            Ok(evidence)
        })
        .await?;
        let planned = OutputObservation {
            path: name.clone(),
            kind: None,
            channel: None,
            panel_group_id: place.panel_of(&relative),
            state: OutputState::Settled,
            size_bytes: evidence.fingerprint.size_bytes,
            fingerprint: None,
            sha256: evidence.sha256.clone(),
            origin: OutputOrigin::Copied,
        };
        let destination = TransferDestination {
            root: NativePath::from_path(&place.project),
            relative: NativePath::from_path(&Path::new(OUTPUT_FOLDER).join(&relative)),
        };
        let copy =
            self.catalog().begin_output_copy(project_id, &evidence, &destination, &planned).await?;
        self.settle_output_copy(&copy).await?.map_err(|reason| invalid(reason.detail))
    }

    /// Finish every Copy to Output an earlier process left unsettled: each
    /// resumes from its recorded phase, and a verified one is listed. Returns
    /// what was listed; a blocked one lists nothing and releases its Project.
    ///
    /// # Errors
    /// Catalog errors.
    pub async fn resume_output_copies(&self) -> Result<Vec<OutputObservation>, LibraryError> {
        let mut listed = Vec::new();
        for copy in self.catalog().unfinished_output_copies().await? {
            if let Ok(observation) = self.settle_output_copy(&copy).await? {
                listed.push(observation);
            }
        }
        Ok(listed)
    }

    /// Run the copy's storage operation to its outcome and settle the copy:
    /// listed when it verified, else why not.
    async fn settle_output_copy(
        &self,
        copy: &OutputCopy,
    ) -> Result<Result<OutputObservation, ItemReason>, LibraryError> {
        let trash: Arc<dyn OsTrash> = Arc::new(SystemTrash::default());
        let operation = self.run_storage_operation(copy.storage_operation_id, trash).await?;
        let item = operation.items.first().ok_or_else(|| {
            LibraryError::PersistenceFailure(format!(
                "Copy to Output {} names no storage item",
                copy.operation_id
            ))
        })?;
        if item.outcome != Some(ItemOutcome::Copied) {
            self.catalog().finish_output_copy(copy.operation_id, None).await?;
            return Ok(Err(item.reason.clone().unwrap_or_else(|| {
                ItemReason::new(ReasonCode::Interrupted, "the copy did not verify")
            })));
        }
        let destination = item.destination.clone().ok_or_else(|| {
            LibraryError::PersistenceFailure(format!(
                "Copy to Output {} has no destination",
                copy.operation_id
            ))
        })?;
        let file = destination.root.to_path_buf()?.join(destination.relative.relative_path()?);
        let installed = blocking(move || inventory::probe_fingerprint(&file)).await?;
        let listed = self.catalog().finish_output_copy(copy.operation_id, Some(&installed)).await?;
        listed.map(Ok).ok_or_else(|| {
            LibraryError::PersistenceFailure(format!(
                "verified Copy to Output {} was not listed",
                copy.operation_id
            ))
        })
    }

    /// What Wrap up's Clean up and Trash, and Close, never take from the
    /// Project's folder (RES-FR-06, CAL-FR-06).
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; catalog errors.
    pub async fn output_protection(
        &self,
        project_id: Uuid,
    ) -> Result<OutputProtection, LibraryError> {
        let (basis, offers, _) = self.catalog().processing_master_basis(project_id).await?;
        let Some(place) = Place::of(&basis)? else {
            return Ok(OutputProtection {
                output: None,
                masters: Vec::new(),
                master_digests: Vec::new(),
                adopted_sources: Vec::new(),
            });
        };
        let processing = place.processing();
        let masters = offers
            .iter()
            .filter(|offer| offer.state != MasterOfferState::Adopted)
            .map(|offer| Ok(processing.join(offer.path.relative_path()?)))
            .collect::<Result<Vec<_>, LibraryError>>()?;
        let master_digests = offers
            .iter()
            .filter(|offer| offer.state != MasterOfferState::Adopted)
            .map(|offer| offer.sha256.clone())
            .collect();
        let adopted_sources = offers
            .into_iter()
            .filter(|offer| offer.state == MasterOfferState::Adopted)
            .map(|offer| Ok((processing.join(offer.path.relative_path()?), offer.sha256)))
            .collect::<Result<Vec<_>, LibraryError>>()?;
        Ok(OutputProtection {
            output: Some(place.output()),
            masters,
            master_digests,
            adopted_sources,
        })
    }
}

/// The Project's protected files: everything in its `Output/`, and each
/// master its `Processing/` offered that wasn't adopted (a dismissed one
/// stays a candidate in Calibration). An adopted master's generated source
/// is not kept: it is a duplicate of the library's copy (PRJ-AC-28).
#[derive(Clone, Debug)]
pub struct OutputProtection {
    output: Option<PathBuf>,
    masters: Vec<PathBuf>,
    /// The digests of those offers: a byte-identical copy elsewhere in
    /// `Processing/` is as much a candidate as the file the offer names.
    master_digests: Vec<String>,
    adopted_sources: Vec<(PathBuf, String)>,
}

impl OutputProtection {
    /// Whether `path`, an absolute path below the Project folder, must stay.
    #[must_use]
    pub fn protects(&self, path: &Path) -> bool {
        self.output.as_deref().is_some_and(|output| layout::inside(path, output))
            || self.masters.iter().any(|master| master == path)
    }

    /// Whether a `Processing/` file holding `sha256` is a copy of an offered
    /// master that must stay (the offer names one path per digest).
    pub(crate) fn protects_bytes(&self, sha256: Option<&str>) -> bool {
        sha256.is_some_and(|sha256| self.master_digests.iter().any(|kept| kept == sha256))
    }

    /// The digest the offer recorded for the adopted master generated at
    /// `path`, an absolute path below the Project's `Processing/`.
    pub(crate) fn adopted_source_digest(&self, path: &Path) -> Option<&str> {
        self.adopted_sources
            .iter()
            .find(|(source, _)| source == path)
            .map(|(_, digest)| digest.as_str())
    }
}

#[cfg(test)]
mod capture_date_tests {
    use super::{capture_date, captured_on, CaptureMetadata};

    fn day(text: &str) -> time::Date {
        time::Date::parse(text, super::DATE).unwrap()
    }

    #[test]
    fn whole_dates_and_timestamps_are_read() {
        assert_eq!(capture_date("2026-09-01"), Some(day("2026-09-01")));
        assert_eq!(capture_date(" 2026-09-01T22:00:00 "), Some(day("2026-09-01")));
        assert_eq!(capture_date("2026-09-01T22:00:00.123456"), Some(day("2026-09-01")));
        assert_eq!(capture_date("2026-09-01T22:00:00Z"), Some(day("2026-09-01")));
    }

    #[test]
    fn an_offset_moves_the_timestamp_to_its_utc_day() {
        assert_eq!(capture_date("2026-09-01T00:30:00+02:00"), Some(day("2026-08-31")));
        assert_eq!(capture_date("2026-08-31T23:30:00-02:00"), Some(day("2026-09-01")));
    }

    #[test]
    fn malformed_values_have_no_date() {
        for text in [
            "2026-09-01T99:99:99",
            "2026-09-01garbage",
            "2026-09-01T22:00",
            "2026-09-01T22:00:00+25:00",
            "2026-13-01",
            "",
            "yesterday",
        ] {
            assert_eq!(capture_date(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_malformed_date_obs_falls_back_to_date_loc_then_none() {
        let both = CaptureMetadata {
            date_obs: Some("2026-09-01T99:99:99".into()),
            date_local: Some("2026-08-15T21:00:00".into()),
            ..CaptureMetadata::default()
        };
        assert_eq!(captured_on(&both), Some(day("2026-08-15")));
        let neither =
            CaptureMetadata { date_obs: Some("2026-09-01x".into()), ..CaptureMetadata::default() };
        assert_eq!(captured_on(&neither), None);
        assert_eq!(captured_on(&CaptureMetadata::default()), None, "no date at all");
    }

    /// `Rfc3339` in `time` 0.3.54 skips the separator byte unchecked; a
    /// zoned DATE-OBS with another separator is not a date.
    #[test]
    fn a_zoned_timestamp_needs_its_t_separator() {
        for text in ["2026-09-01X22:00:00Z", "2026-09-01 22:00:00Z", "2026-09-01t22:00:00+02:00"] {
            assert_eq!(capture_date(text), None, "{text:?}");
        }
        let header = CaptureMetadata {
            date_obs: Some("2026-09-01X22:00:00Z".into()),
            date_local: Some("2026-08-15T21:00:00".into()),
            ..CaptureMetadata::default()
        };
        assert_eq!(captured_on(&header), Some(day("2026-08-15")));
    }

    /// A timestamp whose UTC day leaves the supported year range is no date,
    /// never a panic.
    #[test]
    fn a_utc_day_out_of_range_falls_back_to_date_loc() {
        assert_eq!(capture_date("9999-12-31T23:30:00-02:00"), None);
        assert_eq!(capture_date("-9999-01-01T00:30:00+02:00"), None);
        assert_eq!(capture_date("9999-12-31T21:30:00-02:00"), Some(day("9999-12-31")));
        let header = CaptureMetadata {
            date_obs: Some("9999-12-31T23:30:00-02:00".into()),
            date_local: Some("2026-08-15".into()),
            ..CaptureMetadata::default()
        };
        assert_eq!(captured_on(&header), Some(day("2026-08-15")));
    }
}

/// The date and the digest of a master come from one read: a file replaced
/// right after that read never lends its date to the digest.
#[cfg(test)]
mod single_read_tests {
    use std::fs;
    use std::path::Path;

    use sha2::{Digest, Sha256};

    use super::{
        classify, classify_with, read_hashed, verified_capture_date, verified_capture_date_with,
        MasterCandidate, DATE,
    };
    use crate::inventory;

    /// A FITS master dark whose DATE-OBS is `date` (same length for every date).
    fn dark(date: &str) -> Vec<u8> {
        let mut header = Vec::new();
        for text in [
            "SIMPLE  =                    T".to_owned(),
            "BITPIX  =                   16".to_owned(),
            "NAXIS   =                    0".to_owned(),
            "IMAGETYP= 'Dark'".to_owned(),
            "STACKCNT= 20".to_owned(),
            format!("DATE-OBS= '{date}T22:00:00'"),
            "END".to_owned(),
        ] {
            let mut card = [b' '; 80];
            card[..text.len()].copy_from_slice(text.as_bytes());
            header.extend_from_slice(&card);
        }
        header.resize(2880, b' ');
        header
    }

    /// A reader that, right after the real read, rewrites the file in place
    /// with `other` (same size) and puts its modification time back, so no
    /// later metadata probe can tell.
    fn swapping_after_read(
        other: &[u8],
    ) -> impl Fn(&Path, &Path) -> Result<(crate::EntryEvidence, Vec<u8>), crate::LibraryError> + '_
    {
        move |root, path| {
            let read = read_hashed(root, path)?;
            let modified = fs::metadata(path).unwrap().modified().unwrap();
            fs::write(path, other).unwrap();
            fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
            Ok(read)
        }
    }

    /// A reader that, right before the real read, rewrites the file in place
    /// with `other` (same size) and puts its modification time back, so the
    /// fingerprint still matches and only a read after the first look differs.
    fn swapping_before_read(
        other: &[u8],
    ) -> impl Fn(&Path, &Path) -> Result<(crate::EntryEvidence, Vec<u8>), crate::LibraryError> + '_
    {
        move |root, path| {
            let modified = fs::metadata(path).unwrap().modified().unwrap();
            fs::write(path, other).unwrap();
            fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
            read_hashed(root, path)
        }
    }

    fn day(text: &str) -> time::Date {
        time::Date::parse(text, DATE).unwrap()
    }

    #[test]
    fn a_legacy_offer_is_dated_from_the_bytes_its_digest_matched() {
        let place = tempfile::tempdir().unwrap();
        let processing = place.path();
        let file = processing.join("master_dark.fits");
        let first = dark("2026-09-01");
        let second = dark("2025-01-01");
        assert_eq!(first.len(), second.len());
        fs::write(&file, &first).unwrap();
        let sha256 = hex::encode(Sha256::digest(&first));

        let read = swapping_after_read(&second);
        assert_eq!(
            verified_capture_date_with(&read, processing, &file, &sha256),
            Some(day("2026-09-01")),
            "the date is of the hashed bytes, not of the file that replaced them"
        );
        assert_eq!(verified_capture_date(processing, &file, &sha256), None, "digest now differs");
    }

    #[test]
    fn a_new_offer_is_dated_from_the_bytes_it_hashed() {
        let place = tempfile::tempdir().unwrap();
        let processing = place.path();
        let file = processing.join("master_dark.fits");
        let first = dark("2026-09-01");
        fs::write(&file, &first).unwrap();
        let fingerprint = inventory::probe_fingerprint(&file).unwrap();
        let candidate =
            MasterCandidate { path: file, relative: "master_dark.fits".into(), fingerprint };

        let second = dark("2025-01-01");
        let read = swapping_before_read(&second);
        let classified = classify_with(&read, processing, vec![candidate]);
        let (_, sha256, captured) =
            classified[0].master.as_ref().expect("the hashed bytes are a master dark");
        // Dating from a read before the hash would pair B's digest with A's date.
        assert_eq!(*sha256, hex::encode(Sha256::digest(&second)));
        assert_eq!(captured.as_deref(), Some("2025-01-01"));
    }

    #[test]
    fn a_master_edited_after_it_was_listed_is_left_for_the_next_pass() {
        let place = tempfile::tempdir().unwrap();
        let processing = place.path();
        let file = processing.join("master_dark.fits");
        fs::write(&file, dark("2026-09-01")).unwrap();
        let fingerprint = inventory::probe_fingerprint(&file).unwrap();
        let candidate = MasterCandidate {
            path: file.clone(),
            relative: "master_dark.fits".into(),
            fingerprint,
        };
        let mut edited = dark("2025-01-01");
        edited.extend_from_slice(&[0; 2880]);
        fs::write(&file, edited).unwrap();

        assert!(classify(processing, vec![candidate]).is_empty());
    }
}
