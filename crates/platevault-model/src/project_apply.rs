// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! What the Apply sheet reads and what one Apply reports (spec 066
//! VSEL-FR-14/20/21, 069 PREP-FR-03/06/08/09/15/18/19/20, 071 STO-FR-10;
//! D-W98 to D-W100, D-W110, D-W113, D-W114, D-W122, D-W123).
//!
//! The sheet is computed, never stored: the folder tree the next build
//! places, every reason Apply can't run now, the files `PlateVault` didn't
//! place with their tick boxes, the copies a tool changed and what
//! `View (previous)/` still holds. It records the Project revision and a
//! digest of the exact basis it showed; Apply refuses when either moved.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Capability;
use crate::{
    ApplyOutcome, ApplyPhase, EntryEvidence, EntryPlacement, EntrySource, ErrorResponse,
    ForeignItem, InputKind, ItemReason, NativePath, PinHealth, PreviousItem, ProfileKind,
    ProjectLifecycle, ProjectOperationKind, ReasonCode, Revision, SessionReadiness, ViewMode,
};

/// One reason Apply can't run now. The sheet lists every one; Apply refuses
/// while any holds and changes nothing. A `detail` is an English diagnostic
/// for the log that never carries an OS error's text; the sheet words each
/// blocker from its tag and its other fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "blocker", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ApplyBlocker {
    /// A Closing, Closed or Archived Project takes no Apply.
    ProjectLocked { lifecycle: ProjectLifecycle },
    /// One `PlateVault` operation per Project (PREP-FR-19).
    OperationRunning { operation_id: Uuid, kind: ProjectOperationKind },
    /// No processing location chosen yet; there is no assumed root.
    NoProcessingLocation,
    /// The chosen processing location is missing, not a real folder, not
    /// writable, or refused by the Project folder guard (it overlaps a
    /// registered location or is a system folder, PREP-FR-22); another must be
    /// chosen, never substituted (PREP-AC-09).
    ProcessingLocationUnavailable { path: NativePath, detail: String },
    /// Before the first Apply the Project folder already holds something
    /// `PlateVault` didn't make (PREP-AC-02).
    ProjectFolderOccupied { path: NativePath },
    /// Symlinks mode where Windows holds back the unprivileged symlink
    /// right: Developer Mode is off. The sheet offers Open Windows settings,
    /// Check again and Use copies for this Project (PREP-FR-15, PREP-AC-08).
    SymlinksUnavailable,
    /// Symlinks mode where the processing location's filesystem holds no
    /// links (FAT, exFAT, some network shares): only Copies is offered
    /// there (PREP-AC-03).
    LinksUnsupported { path: NativePath },
    /// An original the build needs is on a location that is offline now
    /// (VSEL-AC-31, STO-FR-08).
    OriginalOffline { path: NativePath, location_id: Uuid },
    /// A light original is missing, can't be read or no longer matches its
    /// recorded basis.
    OriginalChanged { path: NativePath, change: OriginalChange },
    /// A pinned calibration file changed or went missing; the pin stays and
    /// the session links to Reassign (D-W113). `path` names the first such
    /// file, unless the catalog no longer records where it was.
    PinDrift { session_id: Uuid, kind: InputKind, path: Option<NativePath>, health: PinHealth },
    /// A held session's calibration is no longer settled.
    CalibrationUnsettled { session_id: Uuid, kinds: Vec<InputKind> },
    /// Two groups would share one folder, or a group or filter name leaves
    /// no folder name. `name` is the group or filter; for a shared folder
    /// `other` is the second group and `folder` the folder both would use.
    FolderClash {
        clash: FolderClashKind,
        name: String,
        other: Option<String>,
        folder: Option<String>,
    },
    /// An original's file name is not an entry name on every platform, such
    /// as the Windows device name `CON.fits` (STO-IMP-AC-08). The original
    /// keeps its name and nothing is placed under it.
    EntryNameRefused { path: NativePath, name: String },
    /// `View (previous)/` holds leftovers the user hasn't reviewed (D-W110).
    LeftoversPending { count: u64 },
    /// `View (building)/` holds files this Project's Apply didn't place.
    BuildingOccupied { path: NativePath },
    /// A held frame's recorded correction can't reach the application: no
    /// isolated patched copy of `path`, the original, can carry `field`
    /// (PREP-FR-03). Apply refuses before it builds rather than let the
    /// source value reach the tool.
    CorrectionUndeliverable {
        session_id: Uuid,
        path: NativePath,
        field: String,
        refusal: PatchRefusal,
    },
    /// The Project's application is recorded as not supporting a capability
    /// the chosen mode or corrections route needs (PREP-AC-07). One the
    /// route doesn't need is only named in [`ApplyPreview::unsupported`].
    UnsupportedCapability { capability: Capability },
    /// An entry in `View/` or `View (previous)/`, or that folder itself,
    /// can't be read, or the folder is a link: the sheet can't account for
    /// it, so Apply refuses before it starts (VSEL-FR-20, STO-FR-05/16).
    ViewUnreadable { path: NativePath, reason: ReasonCode },
    /// A session an open Project holds isn't Ready in the Library: its
    /// review was reopened and a frame set back to Unreviewed, or a frame's
    /// bytes changed after review. Apply waits until it is Ready again
    /// (FR-034, VSEL-FR-12, LIB-FR-09; D-W100, D-W140).
    SessionNotReady { session_id: Uuid, readiness: SessionReadiness },
}

/// What [`ApplyBlocker::OriginalChanged`] found.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum OriginalChange {
    /// The bytes no longer match the basis recorded when it was added.
    Changed,
    /// The file is missing or can't be read.
    Unreadable,
    /// Every copy of the capture is in the Trash.
    Trashed,
    /// Every copy of the capture is retired.
    Retired,
}

/// Which folder name [`ApplyBlocker::FolderClash`] refuses.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FolderClashKind {
    /// Two groups' folders would read the same, compared without case.
    SharedFolder,
    /// A group's name leaves no folder name.
    GroupName,
    /// A filter value leaves no folder name.
    FilterName,
}

/// Why no isolated patched copy can carry a recorded correction
/// (PREP-FR-03, PREP-FR-20; D-W123). `PlateVault` patches FITS and XISF
/// headers, writing each value to one fixed-format card it can hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum PatchRefusal {
    /// The input is neither FITS nor XISF.
    UnsupportedFormat,
    /// The file holds no header `PlateVault` can read.
    NoHeader,
    /// `PlateVault` writes no header keyword for the corrected field.
    NoKeyword,
    /// The correction clears the field, and a header card holds no empty
    /// value.
    NoValue,
    /// The value holds a character outside printable ASCII, which FITS
    /// can't hold.
    NotPrintableAscii,
    /// The field's keyword holds a number and the value isn't one.
    NotANumber,
    /// The value doesn't fit one 80-character card on its own; it is never
    /// continued on CONTINUE cards.
    TooLong,
    /// The FITS primary header holds `NAXIS = 0`: the image lies in an
    /// extension, whose header `PlateVault` doesn't patch.
    ImageInExtension,
    /// The FITS header holds a `HIERARCH` card naming an alias of the field
    /// (`TELESCOPE`, `INSTRUMENT`) in a spelling the header crate can't
    /// address, so the copy would keep the old value there.
    HierarchAlias,
    /// The XISF layout isn't one the in-place edit splices: no single
    /// `<Image>` with an attachment, a self-closing `<Image>` that would
    /// take an added keyword, or attachment blocks it can't move safely.
    XisfLayout,
}

impl PatchRefusal {
    /// An English diagnostic for logs and `LibraryError` messages, whose
    /// `Display` never crosses IPC. It is never user-facing text: the
    /// client words a refusal from its wire code.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::UnsupportedFormat => "PlateVault patches FITS and XISF headers only",
            Self::NoHeader => "it holds no header PlateVault can read",
            Self::NoKeyword => "PlateVault writes no header keyword for it",
            Self::NoValue => "the correction clears it, and a header card holds no empty value",
            Self::NotPrintableAscii => "the value is not printable ASCII, which a FITS card needs",
            Self::NotANumber => "the value is not the number its keyword holds",
            Self::TooLong => "the value does not fit one FITS header card",
            Self::ImageInExtension => {
                "its image lies in an extension, whose header PlateVault does not patch"
            }
            Self::HierarchAlias => {
                "its header holds a HIERARCH alias of the field in a spelling PlateVault can't \
                 patch"
            }
            Self::XisfLayout => "its XISF layout is not one PlateVault can patch",
        }
    }
}

impl ApplyBlocker {
    /// An English diagnostic for logs and the Apply refusal's `LibraryError`
    /// message, whose `Display` never crosses IPC. It is never user-facing
    /// text: the sheet words each blocker from its `blocker` tag and fields
    /// through the catalogues.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::ProjectLocked { lifecycle } => format!("a {lifecycle} Project takes no Apply"),
            Self::OperationRunning { operation_id, kind } => {
                format!("another operation ({kind:?}, {operation_id}) is running on this Project")
            }
            Self::NoProcessingLocation => "choose a processing location first".into(),
            Self::ProcessingLocationUnavailable { path, detail } => {
                format!("the processing location {} is unavailable: {detail}", path.display())
            }
            Self::ProjectFolderOccupied { path } => format!(
                "{} is a folder this Project's Apply didn't make; choose another name or location",
                path.display()
            ),
            Self::SymlinksUnavailable => {
                "Can't apply · symlinks need Windows Developer Mode".into()
            }
            Self::LinksUnsupported { path } => {
                format!("{} can't hold symlinks; only copies can be made there", path.display())
            }
            Self::OriginalOffline { path, .. } => format!("{} is offline", path.display()),
            Self::OriginalChanged { path, change: OriginalChange::Changed } => {
                format!("{} changed since it was added to the Project", path.display())
            }
            Self::OriginalChanged { path, change: OriginalChange::Unreadable } => {
                format!("{} can't be read", path.display())
            }
            Self::OriginalChanged { path, change: OriginalChange::Trashed } => {
                format!("{} is in the Trash", path.display())
            }
            Self::OriginalChanged { path, change: OriginalChange::Retired } => {
                format!("{} is retired", path.display())
            }
            Self::PinDrift { session_id, kind, path: Some(path), health } => format!(
                "session {session_id}: pinned {kind:?} file {} is {health:?}; reassign it",
                path.display()
            ),
            Self::PinDrift { session_id, kind, path: None, health } => {
                format!("session {session_id}: the pinned {kind:?} is {health:?}; reassign it")
            }
            Self::CalibrationUnsettled { session_id, kinds } => {
                format!("session {session_id}: choose its {kinds:?} first")
            }
            Self::FolderClash { clash: FolderClashKind::SharedFolder, name, other, folder } => {
                format!(
                    "the groups '{name}' and '{}' would share the folder {}; rename one",
                    other.as_deref().unwrap_or_default(),
                    folder.as_deref().unwrap_or_default()
                )
            }
            Self::FolderClash { clash: FolderClashKind::GroupName, name, .. } => {
                format!("the group name '{name}' leaves no folder name")
            }
            Self::FolderClash { clash: FolderClashKind::FilterName, name, .. } => {
                format!("the filter name '{name}' leaves no folder name")
            }
            Self::EntryNameRefused { path, name } => {
                format!("{}: '{name}' can't be an entry name on every platform", path.display())
            }
            Self::LeftoversPending { count } => {
                format!("review the {count} file(s) left in View (previous)/ first")
            }
            Self::BuildingOccupied { path } => {
                format!("{} holds files PlateVault didn't place", path.display())
            }
            Self::CorrectionUndeliverable { session_id, path, field, refusal } => format!(
                "session {session_id}: the corrected {field} of {} can't be delivered: {}",
                path.display(),
                refusal.describe()
            ),
            Self::UnsupportedCapability { capability } => {
                format!("the application does not support {capability}, which this Apply needs")
            }
            Self::ViewUnreadable { path, .. } => {
                format!("{} can't be read, so Apply can't account for it", path.display())
            }
            Self::SessionNotReady { session_id, readiness } => {
                format!("session {session_id} {readiness}; Apply waits until it is Ready")
            }
        }
    }
}

/// One entry the next build places, relative to `View/`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ViewPlanEntry {
    pub path: NativePath,
    pub source: EntrySource,
    /// A Copies entry the sheet expects to be a copy-on-write clone is
    /// `Clone`: its original and the Project folder are on one volume that
    /// clones (PREP-FR-04). The build still copies one the volume refuses.
    pub placement: EntryPlacement,
    pub size_bytes: u64,
}

/// A file in the current View that `PlateVault` didn't place (VSEL-FR-20),
/// offered with a tick box.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ForeignFile {
    /// Relative to `View/`.
    pub path: NativePath,
    pub evidence: EntryEvidence,
}

/// What the folder at the Project's path is to the Project (PREP-FR-06,
/// PREP-AC-02). Only a folder an Apply of this Project made is its own: an
/// empty folder, or one holding only Project folder names, is never adopted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProjectRoot {
    /// Nothing is there; Apply makes it.
    New,
    /// An Apply of this Project made it.
    Owned,
    /// Something else is there; Apply asks for another name or location.
    Unrelated,
}

/// Whether a Project folder of the layout exists yet (PREP-AC-01).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum LayoutState {
    /// Apply makes it.
    New,
    /// It is there already.
    Present,
}

/// One folder of the Project layout, below the Project folder (PREP-FR-06).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LayoutFolder {
    /// Relative to the Project folder: `View`, `Processing/Siril`, `Output`.
    pub path: NativePath,
    pub state: LayoutState,
}

/// The application the View opens in, as the sheet names it (PREP-FR-08).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyApplication {
    pub name: String,
    pub kind: ProfileKind,
}

/// The calibration one group and night takes in the new View (PREP-FR-08):
/// how many entries of one kind, and whether they are masters.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalibrationPlaced {
    pub group_id: Option<Uuid>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "crate::iso_date::option")]
    pub night: Option<time::Date>,
    pub kind: InputKind,
    pub entries: u64,
    pub master: bool,
}

/// An entry the chosen mode can't place as a link, with its size
/// (PREP-FR-08): in Symlinks mode, the patched copies.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ModeIncompatible {
    pub path: NativePath,
    pub size_bytes: u64,
}

/// The Apply sheet's backend part, read-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyPreview {
    pub project_id: Uuid,
    /// The Project revision the sheet shows (VSEL-FR-21).
    pub desired_revision: Revision,
    /// The installed View's manifest generation; `None` before the first Apply.
    pub applied_generation: Option<Revision>,
    /// SHA-256 of the exact basis shown; Apply refuses once it differs.
    pub basis_digest: String,
    /// `<Processing location>/<Project>/`, once a location is chosen.
    pub project_folder: Option<NativePath>,
    /// Whether that folder is new, the Project's own or unrelated
    /// (PREP-FR-06); absent with no folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<ProjectRoot>,
    /// `View/`, `Processing/<Tool>/` and `Output/`, each new or present
    /// (PREP-AC-01); absent with no folder or no application.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout: Vec<LayoutFolder>,
    pub mode: ViewMode,
    /// The application the View opens in; `None` until one is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<ApplyApplication>,
    /// Captures the Project holds but leaves out of the View (PREP-FR-08).
    pub excluded_count: u64,
    /// The calibration each group and night takes, in path order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calibration: Vec<CalibrationPlaced>,
    /// What Apply places: one operation per entry.
    pub operation_count: u64,
    /// The entries the chosen mode can't place as links, with their paths;
    /// their sum is [`Self::footprint`] in Symlinks mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mode_incompatible: Vec<ModeIncompatible>,
    /// What the View would take in the other mode, for the sheet to offer
    /// it with its footprint. Read-only: nothing here switches the mode.
    /// `free_bytes` is the room in both modes, one volume.
    pub other_mode_footprint: ViewFootprint,
    /// Capabilities the application is recorded as not supporting. Each the
    /// chosen mode or route needs is also a blocker; the rest are warnings
    /// (PREP-AC-07).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported: Vec<Capability>,
    /// The new View as a folder tree, in path order.
    pub entries: Vec<ViewPlanEntry>,
    /// The new View's footprint (PREP-FR-04): what the entries above take.
    /// The old View stays until the swap, so Copies needs room for both.
    pub footprint: ViewFootprint,
    /// The installed View's footprint, zero before the first Apply. It stays
    /// until the swap, so a Copies Apply needs room for both Views (J25 S5).
    pub installed_footprint: ViewFootprint,
    /// Free bytes on the processing location's volume; `None` when no
    /// location is chosen or its volume can't be read.
    pub free_bytes: Option<u64>,
    /// A processing location is chosen but its free space could not be read;
    /// the shortfall check is unknown, not passing.
    pub free_unreadable: bool,
    pub foreign: Vec<ForeignFile>,
    /// Copies in the current View that differ from what `PlateVault`
    /// placed; they stay in `View (previous)/` (VSEL-AC-28).
    pub changed_copies: Vec<NativePath>,
    /// What `View (previous)/` still holds, with its review.
    pub leftovers: Vec<PreviousItem>,
    /// The files the user kept in `View (previous)/`, relative to the
    /// Project folder, that are gone from disk now (D-W137, STO-AC-30): the
    /// sheet names them before Apply, which names them again in
    /// [`ApplyReport::kept_missing`]. Reading the sheet moves no file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_missing: Vec<NativePath>,
    /// Each light session's dark settings key: darks match within one key.
    pub dark_keys: BTreeMap<Uuid, String>,
    pub blockers: Vec<ApplyBlocker>,
    /// "N corrected values" (J23 S10; PREP-FR-03): each corrected value the
    /// new View's patched copies will carry, one per held session and
    /// field, worked out as Apply reports them. Absent when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corrected: Vec<CorrectedValue>,
    /// Each held, included capture the build can't place, so Apply refuses
    /// and nothing is dropped silently (VSEL-FR-09, VSEL-FR-15). Absent when
    /// there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<UnresolvedInput>,
}

/// Why a held, included capture can't be placed (VSEL-FR-09, VSEL-FR-15).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum UnresolvedReason {
    /// Its copy is on a location that is offline now.
    Offline,
    /// Its copy is gone from its location.
    Missing,
    /// Its copy is there but can't be read.
    Unreadable,
    /// Every copy of it is retired.
    Retired,
    /// Every copy of it is in the Trash.
    Trashed,
}

/// A held, included capture the build can't place, with the last path of its
/// copy (VSEL-FR-09, VSEL-FR-15).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UnresolvedInput {
    pub session_id: Uuid,
    pub capture_key: Uuid,
    pub path: NativePath,
    pub reason: UnresolvedReason,
}

/// One corrected value a View's patched copies carry (PREP-FR-03): a held
/// session's field, as its frames' header holds it and as the catalog
/// corrected it. One per session and field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CorrectedValue {
    /// The held session; `None` when the frame is no session's light.
    pub session_id: Option<Uuid>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "crate::iso_date::option")]
    pub night: Option<time::Date>,
    /// The capture field as the catalog names it, such as `object`.
    pub field: String,
    /// The value the source header holds; `None` when it holds none.
    pub header: Option<String>,
    /// The corrected catalog value; `None` when the correction clears it.
    pub corrected: Option<String>,
}

/// What the user confirmed in the sheet.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyRequest {
    pub project_id: Uuid,
    pub desired_revision: Revision,
    pub basis_digest: String,
    /// The foreign files, relative to `View/`, that move into the new View.
    #[serde(default)]
    pub ticked: Vec<NativePath>,
}

/// One input the build could not place.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyFailure {
    /// The original, or the entry relative to `View/`.
    pub path: NativePath,
    pub reason: ItemReason,
}

/// Why an Apply ended Failed or Canceled, with the old View in place. The
/// catalogues word each code as `apply_stop_<code>`; a `count` is what the
/// copy names. What the code doesn't say (paths, an OS error's text) goes
/// to the log only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ApplyStop {
    /// The user chose Cancel.
    Canceled,
    /// `PlateVault` closed before the new View was installed; the next start
    /// put the old View back.
    Interrupted,
    /// A Project edit or a Library change (a review, a calibration pin, a
    /// correction) committed during the build (plan §3).
    CatalogMoved,
    /// Originals that are missing, can't be read or no longer match the
    /// basis they were chosen or pinned with (D19), each in `failures`.
    OriginalsUnverified { count: u64 },
    /// `View (building)/` still holds files this Project's Apply didn't
    /// place, each in `failures`.
    BuildingNotCleared { count: u64 },
    /// An entry couldn't be placed in `View (building)/`; `failures` names it.
    EntryNotPlaced,
    /// Originals or built entries that changed between the build and the
    /// swap, each in `failures`.
    BuildUnverified { count: u64 },
    /// Entries in `View/` that can't be read, each in `failures`.
    ViewUnreadable { count: u64 },
    /// Entries in `View (previous)/` that can't be read, each in `failures`.
    PreviousUnreadable { count: u64 },
    /// Files the user kept that couldn't be moved to `View (kept)/`, each in
    /// `failures` (D-W110).
    KeptNotMoved { count: u64 },
    /// The Project folder is no longer the one this Apply reviewed.
    ProjectFolderReplaced,
    /// `View/` is no longer the folder this Apply reviewed.
    ViewReplaced,
    /// `View (previous)/` appeared during the build.
    PreviousAppeared,
    /// The OS refused to move the old View aside (PREP-FR-18).
    AsideFailed,
    /// The OS refused to install the new View; the old one was put back.
    NotInstalled,
}

impl ApplyStop {
    /// How an Apply that stopped this way ended: Canceled when the user
    /// chose Cancel, else Failed.
    #[must_use]
    pub const fn outcome(self) -> ApplyOutcome {
        match self {
            Self::Canceled => ApplyOutcome::Canceled,
            _ => ApplyOutcome::Failed,
        }
    }
}

/// How one Apply ended, or where it stopped when `PlateVault` closed during
/// it (`outcome` `None`; the next start finishes or rolls it back).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyReport {
    pub project_id: Uuid,
    pub operation_id: Uuid,
    pub generation: Revision,
    pub outcome: Option<ApplyOutcome>,
    pub failures: Vec<ApplyFailure>,
    pub foreign: Vec<ForeignItem>,
    /// What `View (previous)/` still holds for review.
    pub leftovers: Vec<PreviousItem>,
    /// The files the user kept in `View (previous)/`, relative to the
    /// Project folder, that were gone from disk when this Apply came to
    /// move them to `View (kept)/`: named, never skipped (D-W110, D-W137),
    /// each worded by the catalogues' `apply_report_kept_missing`.
    pub kept_missing: Vec<NativePath>,
    /// "N corrected values written to patched copies" (PREP-FR-03, D-W122):
    /// the corrected fields of the held sessions, one per session and
    /// field, that the installed View's patched copies carry; 0 unless
    /// Applied. It claims nothing about what an application reads from
    /// them: per-tool delivery evidence is open (D-W123, J23 G10).
    pub corrected_values: u64,
    /// Those corrected values, each with its session, field, header value
    /// and corrected value; absent unless Applied with corrections.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corrected: Vec<CorrectedValue>,
    /// The isolated patched copies the installed View holds, one per held
    /// frame with a recorded correction; 0 unless Applied. Each was re-read
    /// to differ from its original only by its corrected header.
    pub patched_copies: u64,
    /// The installed View's footprint, as the build placed it; zero unless
    /// Applied.
    pub footprint: ViewFootprint,
    /// Why the Apply failed or was canceled; `None` when it was applied or
    /// `PlateVault` closed during it.
    pub stop: Option<ApplyStop>,
}

/// Apply's wait for a tool (PREP-FR-18): "Waiting for a tool to release a
/// file in View", with the folder a tool holds a file in, the application
/// holding it when Windows Restart Manager names one (`None` elsewhere or
/// when it names none), and when the wait began (RFC 3339, UTC). Recorded by
/// the journal while it is `BuildVerified`, and cleared in the write that
/// moves it on.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyWait {
    pub held: NativePath,
    pub holder: Option<String>,
    pub since: String,
}

/// Where an unsettled Apply stands, as its journal records it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ApplyProgress {
    pub operation_id: Uuid,
    pub project_id: Uuid,
    pub phase: ApplyPhase,
    /// When the Apply reserved the Project (RFC 3339, UTC).
    pub started_at: String,
    pub waiting: Option<ApplyWait>,
    /// Entries placed in `View (building)/` so far, of `total` (PREP-FR-09).
    /// Read from the process that runs the Apply: 0 of 0 when none does.
    pub placed: u64,
    pub total: u64,
}

/// The durable state of one Apply (PREP-FR-09): what `project_apply`
/// returns as it starts, its status read and what Cancel returns. Cancel
/// never reads as an outcome of its own: a canceled Apply reads `Settled`
/// with its report's `canceled` outcome once it stopped.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ApplyStatus {
    /// This process runs it; `cancel_requested` once Cancel asked it to stop.
    Running { progress: ApplyProgress, cancel_requested: bool },
    /// Unsettled with nothing running it, so the Project stays reserved
    /// until the next start restores the old View or finishes it. `error`
    /// is why its run broke off in this process; `None` when no run in this
    /// process reported one, as when `PlateVault` closed during it.
    Stopped { progress: ApplyProgress, error: Option<ErrorResponse> },
    /// It ended, with the report it settled with.
    Settled { report: ApplyReport },
}

/// What a View takes (PREP-FR-04): "Linked · 0 B" while it holds only
/// symlinks, else "N frames copied · X GB", followed by "(cloned)" when the
/// copies are copy-on-write clones of their originals.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ViewFootprint {
    /// The entries that are files of their own: copies, clones and
    /// isolated patched copies.
    pub frames: u64,
    /// Their bytes.
    pub bytes: u64,
    /// How many of `frames` are copy-on-write clones.
    pub cloned: u64,
    /// The entries that are symlinks, which take no room (PREP-FR-03).
    pub linked: u64,
}

impl ViewFootprint {
    /// The footprint of entries placed as `placement`, each of its size.
    #[must_use]
    pub fn of(entries: impl IntoIterator<Item = (EntryPlacement, u64)>) -> Self {
        let mut footprint = Self::default();
        for (placement, size_bytes) in entries {
            if placement == EntryPlacement::Symlink {
                footprint.linked += 1;
                continue;
            }
            footprint.frames += 1;
            footprint.bytes = footprint.bytes.saturating_add(size_bytes);
            if placement == EntryPlacement::Clone {
                footprint.cloned += 1;
            }
        }
        footprint
    }
}

/// Whether a folder can hold the symlinks of a Symlinks View (PREP-FR-15),
/// which setup, Settings and the Apply sheet check.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SymlinkCapability {
    /// Symlinks can be made there.
    Available,
    /// Windows holds back the unprivileged symlink right: Developer Mode is
    /// off (PREP-AC-08).
    DeveloperModeOff,
    /// The folder's filesystem holds no links (FAT, exFAT, some network
    /// shares): only Copies can be made there (PREP-AC-03).
    Unsupported,
}
