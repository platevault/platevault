// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The View layout (spec 069 PREP-FR-16/19, D-W99, D-W108, D-W114; decision
//! record §4, §8 and §9): pure paths from a Project basis, no filesystem
//! access.
//!
//! `View/` has a `GROUP_<name>/` or `PANEL_<name>/` folder per group only
//! when the Project has several groups. Lights and flats always sit in
//! `NIGHT_YYYY-MM-DD/` folders, in `Lights/<folder>/` and `Flats/<folder>/`.
//! A light folder is named by its FILTER value, then `GAIN_<g>` and
//! `OFFSET_<o>` when the Project mixes them, then the exposure, as in
//! `Ha_GAIN_120_OFFSET_50_300s` (token order provisional). A flat folder is
//! the same without the exposure, so the flats sit under the gain of the
//! lights they calibrate, in the night of those lights. A second flat set for
//! one night, filter and group takes its own `NIGHT_<date>-2/` with the
//! lights it calibrates (provisional). Darks and bias sit in `Darks/` and
//! `Bias/`, at the top with one camera and inside each group with several,
//! under the gain and offset folder when those are mixed, which for darks
//! then ends in the exposure, as in `Darks/GAIN_120_300s/` and
//! `Bias/GAIN_120/`; when lights with
//! the same settings use different versions, every one of those goes into
//! the night folders of the lights that use it. Every light reads exactly
//! its own dark pin: lights share a dark folder only when their pins agree,
//! naming the same files of each set they share, and otherwise each pin
//! takes a folder of its own, the shared name then `_` and eight hex digits
//! of its files. Which folder each light's darks take is decided once, over
//! every light and the installed View together ([`dark_folders`]): a dark
//! folder the installed View holds, in the gain and offset folder of the
//! layout before the exposure part or at the current name, stays for the
//! lights that read it when all their pins agree, and is rebuilt to hold
//! them; else it stays exactly as installed, for the lights whose pin it
//! holds exactly, so a stacking project that saved its path still finds it
//! (PREP-FR-19). Siril links each light's exact pin from its folder. In
//! Copies mode a file placed twice is two copies of its original, never a
//! hard link (D-W81).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use persistence_library::SourcePath;
use time::Date;
use uuid::Uuid;

use super::siril::input as input_of;
use crate::layout::{self, name_key, COMPONENT_LIMIT};
use crate::patched_copy::HeaderPatch;
use crate::{
    ApplyBlocker, BasisGroup, BasisSession, CaptureMetadata, EntryInput, EntryName, EntryPlacement,
    EntrySource, FolderClashKind, InputKind, InputRef, ManifestEntry, NativePath,
    ObservationFingerprint, PinTarget, PinnedFile, ProjectBasis, Revision, SettledPin,
    ViewManifest, ViewMode,
};

mod pins;
#[allow(clippy::wildcard_imports)]
use pins::*;

/// Room a filter token may take in a light folder name, leaving the rest
/// (`_GAIN_<g>_OFFSET_<o>_<exposure>s`) inside one path component.
const FILTER_ROOM: usize = COMPONENT_LIMIT - 64;

/// What the layout reads.
pub struct PlanInput<'a> {
    pub basis: &'a ProjectBasis,
    /// One included light's effective metadata per session.
    pub metadata: &'a BTreeMap<Uuid, CaptureMetadata>,
    pub sources: &'a BTreeMap<Uuid, SourcePath>,
    /// Names reserved for life.
    pub names: &'a BTreeMap<EntryInput, String>,
    /// The copy each included capture places, by capture key.
    pub chosen: &'a BTreeMap<Uuid, Uuid>,
    /// The View Apply replaces, whose darks keep their folders.
    pub installed: Option<&'a ViewManifest>,
}

/// One entry the build places.
#[derive(Clone, Debug)]
pub struct PlanEntry {
    pub seq: u32,
    /// Relative to `View/`.
    pub path: PathBuf,
    pub group_id: Option<Uuid>,
    pub night: Option<Date>,
    pub source: EntrySource,
    /// The asset or master id `sources` holds the original under.
    pub source_id: Uuid,
    pub placement: EntryPlacement,
    /// The recorded D19 basis the original must still match.
    pub basis: ObservationFingerprint,
    pub sha256: Option<String>,
    /// The reviewed header change of an isolated patched copy (PREP-FR-03):
    /// set by the preflight from the recorded corrections, never by the
    /// layout.
    pub patch: Option<HeaderPatch>,
}

/// The layout of one build and the names newcomers take.
#[derive(Clone, Debug)]
pub struct Plan {
    pub entries: Vec<PlanEntry>,
    pub names: Vec<EntryName>,
}

/// The settings a session's folders are named and matched by.
#[derive(Clone, Debug, Default)]
struct Settings {
    /// The FILTER comparison key.
    filter: Option<String>,
    exposure: Option<String>,
    gain: Option<String>,
    offset: Option<String>,
    camera: String,
    binning: Option<(u32, u32)>,
}

impl Settings {
    fn of(metadata: Option<&CaptureMetadata>) -> Self {
        let Some(meta) = metadata else { return Self::default() };
        Self {
            filter: filter_raw(meta).map(name_key),
            exposure: meta.exposure_seconds.map(number),
            gain: meta.gain.map(number),
            offset: meta.offset.map(|offset| offset.to_string()),
            camera: name_key(&format!(
                "{}|{}",
                meta.camera.as_deref().unwrap_or_default(),
                meta.camera_id.as_deref().unwrap_or_default()
            )),
            binning: meta.binning_x.zip(meta.binning_y),
        }
    }

    /// What a dark must match: camera, exposure, gain, offset and binning.
    fn dark_key(&self) -> String {
        format!(
            "{}|{:?}|{:?}|{:?}|{:?}",
            self.camera, self.exposure, self.gain, self.offset, self.binning
        )
    }

    /// What a bias must match: the dark's settings without the exposure.
    fn bias_key(&self) -> String {
        format!("{}|{:?}|{:?}|{:?}", self.camera, self.gain, self.offset, self.binning)
    }
}

/// Each lit session's dark settings key, the one the layout groups darks by.
pub fn dark_keys(metadata: &BTreeMap<Uuid, CaptureMetadata>) -> BTreeMap<Uuid, String> {
    metadata.iter().map(|(id, meta)| (*id, Settings::of(Some(meta)).dark_key())).collect()
}

fn filter_raw(meta: &CaptureMetadata) -> Option<&str> {
    meta.filter.as_deref().map(str::trim).filter(|filter| !filter.is_empty())
}

/// A decimal as the folder names write it: `300`, `0.5`.
fn number(value: f64) -> String {
    format!("{value}")
}

/// A pin target's identity: a raw set at its grouping revision or a master
/// version.
type TargetKey = (u8, Uuid, Revision);

fn target_key(target: &PinTarget) -> TargetKey {
    match target.input {
        InputRef::RawSet { session_id, grouping_revision } => (0, session_id, grouping_revision),
        InputRef::Master { master_id, revision } => (1, master_id, revision),
    }
}

/// Folder names the whole Project shares.
struct Names {
    group_folders: BTreeMap<Uuid, Option<String>>,
    /// Filter comparison key to its folder token.
    filters: BTreeMap<String, String>,
    mixed_gain: bool,
    mixed_offset: bool,
    /// Darks and bias sit in each group's folder.
    calibration_in_groups: bool,
}

impl Names {
    fn new(
        basis: &ProjectBasis,
        lit: &[(&BasisGroup, &BasisSession, Settings)],
        metadata: &BTreeMap<Uuid, CaptureMetadata>,
    ) -> Result<Self, ApplyBlocker> {
        let group_folders = group_folders(basis)?;
        let mut raws: BTreeMap<String, String> = BTreeMap::new();
        for (_, session, _) in lit {
            if let Some(raw) = metadata.get(&session.session_id).and_then(filter_raw) {
                raws.entry(name_key(raw))
                    .and_modify(|kept| {
                        if raw < kept.as_str() {
                            raw.clone_into(kept);
                        }
                    })
                    .or_insert_with(|| raw.to_owned());
            }
        }
        let mut filters = BTreeMap::new();
        let mut used = BTreeSet::new();
        for (key, raw) in &raws {
            let clash = |error: crate::LibraryError| {
                tracing::debug!(%error, "a filter value leaves no folder name");
                unusable(FolderClashKind::FilterName, raw)
            };
            let plain = layout::token("filter", raw, FILTER_ROOM).map_err(clash)?;
            let token = if used.contains(&name_key(&plain)) {
                layout::token_suffixed("filter", raw, FILTER_ROOM).map_err(clash)?
            } else {
                plain
            };
            used.insert(name_key(&token));
            filters.insert(key.clone(), token);
        }
        let distinct = |pick: fn(&Settings) -> Option<String>| {
            lit.iter().map(|(_, _, settings)| pick(settings)).collect::<BTreeSet<_>>().len() > 1
        };
        let cameras: BTreeSet<&str> =
            lit.iter().map(|(_, _, settings)| settings.camera.as_str()).collect();
        Ok(Self {
            group_folders,
            filters,
            mixed_gain: distinct(|settings| settings.gain.clone()),
            mixed_offset: distinct(|settings| settings.offset.clone()),
            calibration_in_groups: basis.has_group_folders() && cameras.len() > 1,
        })
    }

    /// The `GAIN_<g>` and `OFFSET_<o>` parts this Project names.
    fn gain_offset(&self, settings: &Settings) -> Vec<String> {
        let mut parts = Vec::new();
        if self.mixed_gain {
            parts.extend(settings.gain.as_ref().map(|gain| format!("GAIN_{gain}")));
        }
        if self.mixed_offset {
            parts.extend(settings.offset.as_ref().map(|offset| format!("OFFSET_{offset}")));
        }
        parts
    }

    fn filter(&self, settings: &Settings) -> Option<String> {
        settings.filter.as_ref().and_then(|key| self.filters.get(key)).cloned()
    }

    /// `<filter>[_GAIN_g][_OFFSET_o]_<exposure>s`.
    fn light_folder(&self, settings: &Settings) -> Option<String> {
        let mut parts: Vec<String> = self.filter(settings).into_iter().collect();
        parts.extend(self.gain_offset(settings));
        parts.extend(settings.exposure.as_ref().map(|exposure| format!("{exposure}s")));
        joined(&parts)
    }

    /// `<filter>[_GAIN_g][_OFFSET_o]`.
    fn flat_folder(&self, settings: &Settings) -> Option<String> {
        let mut parts: Vec<String> = self.filter(settings).into_iter().collect();
        parts.extend(self.gain_offset(settings));
        joined(&parts)
    }

    /// `[GAIN_g][_OFFSET_o]` below `Bias/`, and the same then `_<exposure>s`
    /// below `Darks/`; no folder when neither gain nor offset is mixed. The
    /// layout before the exposure part names darks as bias.
    fn calibration_folder(&self, settings: &Settings, kind: InputKind) -> Option<String> {
        let mut parts = self.gain_offset(settings);
        if kind == InputKind::Dark && !parts.is_empty() {
            parts.extend(settings.exposure.as_ref().map(|exposure| format!("{exposure}s")));
        }
        joined(&parts)
    }
}

fn joined(parts: &[String]) -> Option<String> {
    (!parts.is_empty()).then(|| parts.join("_"))
}

/// Each group's folder, `None` without the group level (D-W114). Two groups
/// whose folders would read the same are refused.
fn group_folders(basis: &ProjectBasis) -> Result<BTreeMap<Uuid, Option<String>>, ApplyBlocker> {
    if !basis.has_group_folders() {
        return Ok(basis.groups.iter().map(|group| (group.id, None)).collect());
    }
    let mut folders = BTreeMap::new();
    let mut taken: BTreeMap<String, &str> = BTreeMap::new();
    for group in &basis.groups {
        let folder =
            layout::group_folder(&basis.keywords, &group.name, group.panel).map_err(|error| {
                tracing::debug!(%error, "a group name leaves no folder name");
                unusable(FolderClashKind::GroupName, group.name.as_str())
            })?;
        if let Some(other) = taken.insert(name_key(&folder), group.name.as_str()) {
            return Err(ApplyBlocker::FolderClash {
                clash: FolderClashKind::SharedFolder,
                name: other.to_owned(),
                other: Some(group.name.as_str().to_owned()),
                folder: Some(folder),
            });
        }
        folders.insert(group.id, Some(folder));
    }
    Ok(folders)
}

/// [`ApplyBlocker::FolderClash`] for a group or filter `name` that leaves no
/// folder name.
fn unusable(clash: FolderClashKind, name: &str) -> ApplyBlocker {
    ApplyBlocker::FolderClash { clash, name: name.to_owned(), other: None, folder: None }
}

fn night_folder(night: Option<Date>, index: usize) -> String {
    let base = night.map_or_else(
        || "NIGHT_unknown".to_owned(),
        |date| format!("NIGHT_{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day()),
    );
    if index == 0 {
        base
    } else {
        format!("{base}-{}", index + 1)
    }
}

/// One placement before names are known.
struct Draft {
    folder: PathBuf,
    group_id: Option<Uuid>,
    night: Option<Date>,
    source: EntrySource,
    source_id: Uuid,
    input: EntryInput,
    basis: ObservationFingerprint,
    sha256: Option<String>,
}

/// Lay out the build.
///
/// # Errors
/// [`ApplyBlocker::FolderClash`] for two groups or filter values that would
/// share a folder, or a name that leaves no folder name;
/// [`ApplyBlocker::EntryNameRefused`] for an original whose file name is no
/// entry name on every platform.
pub fn plan(input: &PlanInput<'_>) -> Result<Plan, ApplyBlocker> {
    let lit = lit(input.basis, input.metadata);
    let (folders, preserved) = session_folders(input.basis, input.metadata, &lit, input.installed)?;

    let mut drafts: Vec<Draft> = Vec::new();
    for entry in input.installed.into_iter().flat_map(|manifest| &manifest.entries) {
        if entry.source.calibration_kind() != Some(InputKind::Dark) {
            continue;
        }
        let Some(folder) = entry_folder(entry) else { continue };
        let Some((source_id, entry_input)) = installed_input(&entry.source) else { continue };
        if !preserved.contains(&folder) || !input.sources.contains_key(&source_id) {
            continue;
        }
        drafts.push(Draft {
            folder,
            group_id: entry.group_id,
            night: entry.night,
            source: entry.source,
            source_id,
            input: entry_input,
            basis: entry.source_fingerprint.clone(),
            sha256: Some(entry.source_sha256.clone()),
        });
    }
    let kept = drafts.len();
    for ((group, session, _), folders) in lit.iter().zip(&folders) {
        for capture in session.captures.iter().filter(|capture| capture.included) {
            let Some(asset_id) = input.chosen.get(&capture.capture_key).copied() else {
                continue;
            };
            let Some(copy) = capture.copies.iter().find(|copy| copy.asset_id == asset_id) else {
                continue;
            };
            drafts.push(Draft {
                folder: folders.lights.clone(),
                group_id: Some(group.id),
                night: session.night,
                source: EntrySource::Light { capture_key: capture.capture_key, asset_id },
                source_id: asset_id,
                input: EntryInput::Capture { capture_key: capture.capture_key },
                basis: copy.fingerprint.clone(),
                sha256: copy.fingerprint.content_sha256.clone(),
            });
        }
        let in_night = Placed { group_id: Some(group.id), night: session.night };
        let flat = &session.calibration.flat;
        place_pin(&mut drafts, flat, InputKind::Flat, &folders.flats, in_night);
        for (kind, (target, placed)) in
            [(InputKind::Dark, &folders.darks), (InputKind::Bias, &folders.bias)]
        {
            place_pin(&mut drafts, session.calibration.kind(kind), kind, target, *placed);
        }
    }
    // A kept dark that a reader still pins is checked against that pin, not
    // against what the Apply that saved it recorded: a rescan may have read
    // new bytes under the same asset (review of PR 2358 round 7).
    let pinned: HashMap<EntrySource, (ObservationFingerprint, Option<String>)> = drafts[kept..]
        .iter()
        .map(|draft| (draft.source, (draft.basis.clone(), draft.sha256.clone())))
        .collect();
    for draft in &mut drafts[..kept] {
        if let Some((basis, sha256)) = pinned.get(&draft.source) {
            draft.basis.clone_from(basis);
            draft.sha256.clone_from(sha256);
        }
    }
    finish(input, drafts)
}

/// The sessions with an included light, with the settings their folders
/// are named by.
fn lit<'a>(
    basis: &'a ProjectBasis,
    metadata: &BTreeMap<Uuid, CaptureMetadata>,
) -> Vec<(&'a BasisGroup, &'a BasisSession, Settings)> {
    basis
        .groups
        .iter()
        .flat_map(|group| group.sessions.iter().map(move |session| (group, session)))
        .filter(|(_, session)| session.captures.iter().any(|capture| capture.included))
        .map(|(group, session)| (group, session, Settings::of(metadata.get(&session.session_id))))
        .collect()
}

/// Where one lit session's inputs go, relative to `View/`.
struct SessionFolders {
    group: Option<String>,
    night: String,
    /// The light folder's filter part, which keys a Siril set.
    filter: Option<String>,
    lights: PathBuf,
    flats: PathBuf,
    darks: (PathBuf, Placed),
    /// The exact darks Siril links for this session, as [`dark_folders`]
    /// decides.
    dark_links: Option<HashSet<EntrySource>>,
    bias: (PathBuf, Placed),
}

/// Each lit session's folders, in `lit` order, and the installed dark
/// folders kept exactly as installed, as [`dark_folders`] decides
/// (PREP-FR-19).
fn session_folders(
    basis: &ProjectBasis,
    metadata: &BTreeMap<Uuid, CaptureMetadata>,
    lit: &[(&BasisGroup, &BasisSession, Settings)],
    installed: Option<&ViewManifest>,
) -> Result<(Vec<SessionFolders>, BTreeSet<PathBuf>), ApplyBlocker> {
    let names = Names::new(basis, lit, metadata)?;
    let installed = installed_folders(installed);
    let flat_index = flat_nights(&names, lit);
    let per_night = |kind: InputKind| per_night_calibration(&names, lit, kind);
    let (dark_per_night, bias_per_night) = (per_night(InputKind::Dark), per_night(InputKind::Bias));
    let mut all = Vec::with_capacity(lit.len());
    let mut earlier_darks = Vec::with_capacity(lit.len());
    for (index, (group, session, settings)) in lit.iter().enumerate() {
        let group_folder = names.group_folders.get(&group.id).cloned().flatten();
        let group_root: PathBuf = group_folder.clone().map(PathBuf::from).unwrap_or_default();
        let night = night_folder(session.night, flat_index[index]);
        let night_dir = group_root.join(&night);
        let mut lights = night_dir.join("Lights");
        lights.extend(names.light_folder(settings));
        let in_night = Placed { group_id: Some(group.id), night: session.night };
        let mut flats = night_dir.join("Flats");
        flats.extend(names.flat_folder(settings));
        let calibration = |per_night: &BTreeSet<usize>, folder: &str, kind: InputKind| {
            let (mut target, placed) = if per_night.contains(&index) {
                (night_dir.join(folder), in_night)
            } else if names.calibration_in_groups {
                (group_root.join(folder), Placed { group_id: Some(group.id), night: None })
            } else {
                (PathBuf::from(folder), Placed { group_id: None, night: None })
            };
            let mut earlier = target.clone();
            target.extend(names.calibration_folder(settings, kind));
            earlier.extend(names.calibration_folder(settings, InputKind::Bias));
            (target, earlier, placed)
        };
        let (darks, earlier, placed) = calibration(&dark_per_night, "Darks", InputKind::Dark);
        let (bias, _, bias_placed) = calibration(&bias_per_night, "Bias", InputKind::Bias);
        earlier_darks.push(DarkSession {
            target: darks.clone(),
            earlier,
            pin: pinned(session.calibration.kind(InputKind::Dark)),
        });
        all.push(SessionFolders {
            group: group_folder,
            night,
            filter: names.filter(settings),
            lights,
            flats,
            darks: (darks, placed),
            dark_links: None,
            bias: (bias, bias_placed),
        });
    }
    let plan = dark_folders(&installed, &earlier_darks);
    for ((folders, chosen), links) in all.iter_mut().zip(plan.folders).zip(plan.links) {
        folders.darks.0 = chosen;
        folders.dark_links = links;
    }
    Ok((all, plan.preserved))
}

/// One Siril working set (PREP-FR-17): a folder of
/// `Processing/Siril/` whose `lights/`, `flats/`, `darks/` and `biases/`
/// hold a link per View file of its lights and their calibration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SirilSet {
    /// One path component.
    pub name: String,
    /// What each Siril folder links; a kind the lights take nothing of is
    /// absent, and `lights` may name several View folders.
    pub links: Vec<SirilLink>,
}

/// The View files one Siril folder of a set links.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SirilLink {
    /// `lights`, `flats`, `darks` or `biases`.
    pub kind: &'static str,
    /// Relative to `View/`.
    pub folder: PathBuf,
    /// Only the folder's files of this master or raw set; `None` for all.
    pub input: Option<Uuid>,
    /// Only these files of the folder, a dark pin exactly; `None` for every
    /// file of `input`.
    pub files: Option<HashSet<EntrySource>>,
}

/// Siril's working sets (PREP-FR-17, PREP-AC-37): one per group and
/// filter, with every exposure, gain and offset of its lights, and per night
/// when the group and filter span several night folders, since each night
/// has its own flats. A set is named by its group folder, then its night
/// folder when needed, then its filter. Each calibration kind takes the pin
/// of the set's first session that pins one, so a set mixing exposures or
/// gains takes the darks and flats of one of them. Kinds no session of the set pins are
/// left out; the installer links only files the applied View holds.
///
/// # Errors
/// As [`plan`] for folder names.
pub fn siril_sets(
    basis: &ProjectBasis,
    metadata: &BTreeMap<Uuid, CaptureMetadata>,
    installed: Option<&ViewManifest>,
) -> Result<Vec<SirilSet>, ApplyBlocker> {
    let lit = lit(basis, metadata);
    let (folders, _) = session_folders(basis, metadata, &lit, installed)?;
    let mut nights: BTreeMap<(Option<&str>, Option<&str>), BTreeSet<&str>> = BTreeMap::new();
    for folders in &folders {
        nights
            .entry((folders.group.as_deref(), folders.filter.as_deref()))
            .or_default()
            .insert(folders.night.as_str());
    }
    let mut sets: BTreeMap<String, SirilSet> = BTreeMap::new();
    for ((_, session, _), folders) in lit.iter().zip(&folders) {
        let several = nights[&(folders.group.as_deref(), folders.filter.as_deref())].len() > 1;
        let mut parts: Vec<&str> = folders.group.iter().map(String::as_str).collect();
        if several {
            parts.push(&folders.night);
        }
        parts.push(folders.filter.as_deref().unwrap_or("Lights"));
        let key = parts.join("_");
        let set = sets
            .entry(key.clone())
            .or_insert_with(|| SirilSet { name: layout::fitted(&key), links: Vec::new() });
        if !set.links.iter().any(|link| link.kind == "lights" && link.folder == folders.lights) {
            set.links.push(SirilLink {
                kind: "lights",
                folder: folders.lights.clone(),
                input: None,
                files: None,
            });
        }
        for (kind, siril, folder) in [
            (InputKind::Flat, "flats", &folders.flats),
            (InputKind::Dark, "darks", &folders.darks.0),
            (InputKind::Bias, "biases", &folders.bias.0),
        ] {
            let Some(target) = session.calibration.kind(kind).target() else { continue };
            if !set.links.iter().any(|link| link.kind == siril) {
                let input = Some(target.input.id());
                let files = (kind == InputKind::Dark)
                    .then(|| folders.dark_links.clone().unwrap_or_default());
                set.links.push(SirilLink { kind: siril, folder: folder.clone(), input, files });
            }
        }
    }
    for set in sets.values_mut() {
        set.links.sort_by_key(|link| {
            (
                ["lights", "flats", "darks", "biases"].iter().position(|kind| *kind == link.kind),
                link.folder.clone(),
            )
        });
    }
    Ok(sets.into_values().collect())
}

/// Each lit session's night index: 0 for the first flat set of its group,
/// night and flat folder, 1 for the second (`NIGHT_<date>-2`), and so on,
/// ordered by capture date and then identity. Sessions with No flats stay
/// in the first.
fn flat_nights(names: &Names, lit: &[(&BasisGroup, &BasisSession, Settings)]) -> Vec<usize> {
    type Bucket = (Uuid, Option<Date>, Option<String>);
    let bucket = |(group, session, settings): &(&BasisGroup, &BasisSession, Settings)| -> Bucket {
        (group.id, session.night, names.flat_folder(settings))
    };
    let mut sets: BTreeMap<Bucket, BTreeSet<(Option<Date>, TargetKey)>> = BTreeMap::new();
    for item in lit {
        if let Some(target) = item.1.calibration.flat.target() {
            sets.entry(bucket(item)).or_default().insert((target.captured, target_key(target)));
        }
    }
    lit.iter()
        .map(|item| {
            item.1.calibration.flat.target().map_or(0, |target| {
                let key = (target.captured, target_key(target));
                sets[&bucket(item)].iter().position(|set| *set == key).unwrap_or(0)
            })
        })
        .collect()
}

/// The lit sessions whose `kind` goes into their night folder: lights with
/// the same settings in one place use more than one version.
fn per_night_calibration(
    names: &Names,
    lit: &[(&BasisGroup, &BasisSession, Settings)],
    kind: InputKind,
) -> BTreeSet<usize> {
    let key = |(group, _, settings): &(&BasisGroup, &BasisSession, Settings)| {
        let scope = names.calibration_in_groups.then_some(group.id);
        let settings =
            if kind == InputKind::Dark { settings.dark_key() } else { settings.bias_key() };
        (scope, settings)
    };
    let mut versions: BTreeMap<(Option<Uuid>, String), BTreeSet<TargetKey>> = BTreeMap::new();
    for item in lit {
        if let Some(target) = item.1.calibration.kind(kind).target() {
            versions.entry(key(item)).or_default().insert(target_key(target));
        }
    }
    lit.iter()
        .enumerate()
        .filter(|(_, item)| {
            item.1.calibration.kind(kind).target().is_some() && versions[&key(item)].len() > 1
        })
        .map(|(index, _)| index)
        .collect()
}

/// Name every input, drop repeats of one input in one folder, order by path
/// and place: links in Symlinks mode, a copy of the original for every entry
/// in Copies mode.
///
/// # Errors
/// [`ApplyBlocker::EntryNameRefused`] for an original whose file name is no
/// entry name on every platform; nothing is placed under it.
fn finish(input: &PlanInput<'_>, drafts: Vec<Draft>) -> Result<Plan, ApplyBlocker> {
    let mut taken: BTreeSet<String> = input.names.values().map(|name| name_key(name)).collect();
    let mut assigned: BTreeMap<EntryInput, String> = BTreeMap::new();
    let mut newcomers: BTreeMap<EntryInput, Uuid> = BTreeMap::new();
    for draft in &drafts {
        if !input.names.contains_key(&draft.input) {
            newcomers.entry(draft.input).or_insert(draft.source_id);
        }
    }
    let mut names = Vec::new();
    for (entry_input, source_id) in newcomers {
        let original = input.sources.get(&source_id).map(|source| &source.path);
        let source = original
            .and_then(|path| path.to_path_buf().ok())
            .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let name = layout::entry_name(entry_input, &source, |candidate| {
            taken.contains(&name_key(candidate))
        })
        .map_err(|_| ApplyBlocker::EntryNameRefused {
            path: original
                .cloned()
                .unwrap_or_else(|| NativePath::from_path(std::path::Path::new(&source))),
            name: source.clone(),
        })?;
        taken.insert(name_key(&name.basename));
        assigned.insert(entry_input, name.basename.clone());
        names.push(name);
    }
    let mut placed: BTreeMap<PathBuf, Draft> = BTreeMap::new();
    for draft in drafts {
        let Some(name) = input.names.get(&draft.input).or_else(|| assigned.get(&draft.input))
        else {
            continue;
        };
        placed.entry(draft.folder.join(name)).or_insert(draft);
    }
    // Copies mode: every entry is its own copy of the original, also where
    // one source sits in several night folders (D-W81, 063 FR-005).
    let placement = match input.basis.mode {
        ViewMode::Symlinks => EntryPlacement::Symlink,
        ViewMode::Copies => EntryPlacement::Copy,
    };
    let mut entries = Vec::with_capacity(placed.len());
    for (seq, (path, draft)) in (0_u32..).zip(placed) {
        entries.push(PlanEntry {
            seq,
            path,
            group_id: draft.group_id,
            night: draft.night,
            source: draft.source,
            source_id: draft.source_id,
            placement,
            basis: draft.basis,
            sha256: draft.sha256,
            patch: None,
        });
    }
    Ok(Plan { entries, names })
}

#[cfg(test)]
mod tests;
