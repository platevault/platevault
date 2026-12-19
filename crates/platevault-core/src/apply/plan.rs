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

/// The group and night an entry belongs to; shared darks and bias belong to
/// neither.
#[derive(Clone, Copy)]
struct Placed {
    group_id: Option<Uuid>,
    night: Option<Date>,
}

/// The folder below `View/` an installed entry sits in.
fn entry_folder(entry: &ManifestEntry) -> Option<PathBuf> {
    entry.path.relative_path().ok().and_then(|path| path.parent().map(Path::to_path_buf))
}

/// The source id and input an installed calibration entry places.
fn installed_input(source: &EntrySource) -> Option<(Uuid, EntryInput)> {
    match *source {
        EntrySource::Light { .. } => None,
        EntrySource::CalibrationFrame { asset_id, .. } => {
            Some((asset_id, EntryInput::CalibrationFrame { asset_id }))
        }
        EntrySource::Master { master_id, .. } => {
            Some((master_id, EntryInput::Master { master_id }))
        }
    }
}

/// The dark sources `installed` places in each folder.
fn installed_folders(installed: Option<&ViewManifest>) -> HashMap<PathBuf, HashSet<EntrySource>> {
    let mut folders: HashMap<PathBuf, HashSet<EntrySource>> = HashMap::new();
    for entry in installed.into_iter().flat_map(|manifest| &manifest.entries) {
        if entry.source.calibration_kind() != Some(InputKind::Dark) {
            continue;
        }
        let Some(folder) = entry_folder(entry) else { continue };
        folders.entry(folder).or_default().insert(entry.source);
    }
    folders
}

/// The dark entry sources `pin` places; `None` when it places none.
fn pinned(pin: &SettledPin) -> Option<HashSet<EntrySource>> {
    let target = pin.target()?;
    let files: HashSet<EntrySource> = target
        .files
        .iter()
        .filter_map(|file| entry_of(target, file, InputKind::Dark))
        .map(|(source, _, _)| source)
        .collect();
    (!files.is_empty()).then_some(files)
}

/// The files of `set` that place `input`.
fn of_input(set: &HashSet<EntrySource>, input: Option<Uuid>) -> HashSet<EntrySource> {
    set.iter().filter(|source| input_of(source) == input).copied().collect()
}

/// Two pins agree when they name the same files of every input both use, so
/// one folder holding both gives each, filtered by its input, exactly its
/// pin.
fn agree(a: &HashSet<EntrySource>, b: &HashSet<EntrySource>) -> bool {
    let inputs: HashSet<Option<Uuid>> = a.iter().map(input_of).collect();
    inputs.into_iter().all(|input| {
        let theirs = of_input(b, input);
        theirs.is_empty() || of_input(a, input) == theirs
    })
}

/// A folder holds exactly `pin` when its files of the pin's inputs are the
/// pin's files.
fn holds_exactly(folder: &HashSet<EntrySource>, pin: &HashSet<EntrySource>) -> bool {
    let inputs: HashSet<Option<Uuid>> = pin.iter().map(input_of).collect();
    inputs.into_iter().all(|input| of_input(folder, input) == of_input(pin, input))
}

/// `folder` named for `pin`: its last part, `_`, and eight hex digits of a
/// digest of the pin's files.
fn pin_folder(folder: &Path, pin: &HashSet<EntrySource>) -> PathBuf {
    use sha2::{Digest, Sha256};
    let mut files: Vec<String> = pin.iter().map(|source| format!("{source:?}")).collect();
    files.sort();
    let digest = Sha256::digest(files.join("\n").as_bytes());
    let tag = hex::encode(&digest[..4]);
    let mut name = folder.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    name.push(format!("_{tag}"));
    folder.with_file_name(name)
}

/// One lit session's dark folder in the current layout, in the layout
/// before the exposure part, and the darks its pin places.
struct DarkSession {
    target: PathBuf,
    earlier: PathBuf,
    pin: Option<HashSet<EntrySource>>,
}

/// Whether every two of `readers` pin darks that agree.
fn all_agree(sessions: &[DarkSession], readers: &[usize]) -> bool {
    readers.iter().all(|&a| {
        readers.iter().all(|&b| match (&sessions[a].pin, &sessions[b].pin) {
            (Some(a), Some(b)) => agree(a, b),
            _ => true,
        })
    })
}

/// The dark layout: each reader's folder and the exact darks it links, in
/// reader order, and the installed folders kept exactly as installed.
struct DarkPlan {
    folders: Vec<PathBuf>,
    /// A reader's own pin; `None` links nothing.
    links: Vec<Option<HashSet<EntrySource>>>,
    preserved: BTreeSet<PathBuf>,
}

/// Where each reader's darks go, from every reader and the installed dark
/// folders at once. The one rule: every reader links exactly its own pin,
/// readers share a folder only when their pins agree, and no reader's
/// folder depends on which other reader happens to be decided first.
///
/// - A reader reads the installed folder, of those its pin's own
///   [`pin_folder`], its current name and its earlier name give, that holds
///   its pin exactly, else some file of its pin, else a dark of an input its
///   pin uses, the first in that order on a tie. That folder, else its
///   current name, is its first choice.
/// - An installed folder no reader reads first, that a reader left for one
///   holding its pin exactly and that readers who disagree still name,
///   stays exactly as installed (see
///   [`left_by_moved_readers`]), so a repeat Apply keeps its saved paths.
/// - The readers whose first choice is one installed folder all keep it,
///   rebuilt to hold their pins, when all their pins agree and it does not
///   already hold each pin exactly. Otherwise it stays exactly as
///   installed, kept by the readers whose pin it holds exactly, so a repeat
///   Apply keeps every path the last one saved.
/// - Every other reader with a pin shares its current folder with the
///   others there when all their pins agree and no installed folder was
///   decided there; otherwise it takes [`pin_folder`].
fn dark_folders(
    installed: &HashMap<PathBuf, HashSet<EntrySource>>,
    readers: &[DarkSession],
) -> DarkPlan {
    let mut folders: Vec<PathBuf> = readers.iter().map(|reader| reader.target.clone()).collect();
    let links = readers.iter().map(|reader| reader.pin.clone()).collect();
    let mut first: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for (index, reader) in readers.iter().enumerate() {
        if let Some(pin) = &reader.pin {
            first.entry(first_choice(installed, reader, pin)).or_default().push(index);
        }
    }
    let mut placed = vec![false; readers.len()];
    let mut decided = BTreeSet::new();
    let mut preserved = BTreeSet::new();
    for (folder, group) in &first {
        let Some(held) = installed.get(folder) else { continue };
        decided.insert(folder.clone());
        let agreed = all_agree(readers, group);
        let all_exact = group
            .iter()
            .all(|&index| readers[index].pin.as_ref().is_some_and(|pin| holds_exactly(held, pin)));
        if !agreed || all_exact {
            preserved.insert(folder.clone());
        }
        for &index in group {
            let exact = readers[index].pin.as_ref().is_some_and(|pin| holds_exactly(held, pin));
            if agreed || exact {
                folders[index].clone_from(folder);
                placed[index] = true;
            }
        }
    }
    for folder in left_by_moved_readers(installed, readers) {
        if decided.insert(folder.clone()) {
            preserved.insert(folder);
        }
    }
    let mut rest: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for (index, reader) in readers.iter().enumerate() {
        if reader.pin.is_some() && !placed[index] {
            rest.entry(reader.target.clone()).or_default().push(index);
        }
    }
    for (folder, group) in rest {
        if all_agree(readers, &group) && !decided.contains(&folder) {
            continue;
        }
        for index in group {
            if let Some(pin) = &readers[index].pin {
                folders[index] = pin_folder(&folder, pin);
            }
        }
    }
    DarkPlan { folders, links, preserved }
}

/// The installed folders a reader's current or earlier name gives, other
/// than the one it reads, when that one holds its pin exactly, and that
/// readers whose pins disagree still name: an earlier Apply moved them out
/// and kept the folder as installed.
///
/// shortcut: such a folder stays while those readers name it, even when no
/// saved path uses it any more; drop it once Apply records which folders it
/// keeps for saved paths.
fn left_by_moved_readers(
    installed: &HashMap<PathBuf, HashSet<EntrySource>>,
    readers: &[DarkSession],
) -> BTreeSet<PathBuf> {
    let mut kept = BTreeSet::new();
    for reader in readers {
        let Some(pin) = &reader.pin else { continue };
        let own = first_choice(installed, reader, pin);
        if !installed.get(&own).is_some_and(|held| holds_exactly(held, pin)) {
            continue;
        }
        for folder in [&reader.target, &reader.earlier] {
            if *folder != own && installed.contains_key(folder) {
                kept.insert(folder.clone());
            }
        }
    }
    kept.retain(|folder| {
        let naming: Vec<usize> = (0..readers.len())
            .filter(|&index| {
                let reader = &readers[index];
                reader.pin.is_some() && (reader.target == *folder || reader.earlier == *folder)
            })
            .collect();
        !all_agree(readers, &naming)
    });
    kept
}

/// The folder `reader`, pinning `pin`, reads first: as [`dark_folders`]
/// says.
fn first_choice(
    installed: &HashMap<PathBuf, HashSet<EntrySource>>,
    reader: &DarkSession,
    pin: &HashSet<EntrySource>,
) -> PathBuf {
    let inputs: HashSet<Option<Uuid>> = pin.iter().map(input_of).collect();
    let reads = |folder: &Path| -> u8 {
        let Some(held) = installed.get(folder) else { return 0 };
        if holds_exactly(held, pin) {
            3
        } else if held.iter().any(|source| pin.contains(source)) {
            2
        } else {
            u8::from(held.iter().any(|source| inputs.contains(&input_of(source))))
        }
    };
    let candidates =
        [pin_folder(&reader.target, pin), reader.target.clone(), reader.earlier.clone()];
    let best = candidates.iter().map(|folder| reads(folder)).max().unwrap_or(0);
    candidates
        .into_iter()
        .find(|folder| best > 0 && reads(folder) == best)
        .unwrap_or_else(|| reader.target.clone())
}

/// What one file of a pin places: its entry source, source id and input.
fn entry_of(
    target: &PinTarget,
    file: &PinnedFile,
    kind: InputKind,
) -> Option<(EntrySource, Uuid, EntryInput)> {
    match (target.input, file.asset_id) {
        (InputRef::Master { master_id, revision }, _) => Some((
            EntrySource::Master { kind, master_id, revision },
            master_id,
            EntryInput::Master { master_id },
        )),
        (InputRef::RawSet { session_id, .. }, Some(asset_id)) => Some((
            EntrySource::CalibrationFrame { kind, session_id, asset_id },
            asset_id,
            EntryInput::CalibrationFrame { asset_id },
        )),
        (InputRef::RawSet { .. }, None) => None,
    }
}

/// Every file of a pinned kind, in `folder`.
fn place_pin(
    drafts: &mut Vec<Draft>,
    pin: &SettledPin,
    kind: InputKind,
    folder: &std::path::Path,
    placed: Placed,
) {
    let Some(target) = pin.target() else { return };
    for file in &target.files {
        let Some((source, source_id, input)) = entry_of(target, file, kind) else { continue };
        drafts.push(Draft {
            folder: folder.to_path_buf(),
            group_id: placed.group_id,
            night: placed.night,
            source,
            source_id,
            input,
            basis: file.fingerprint.clone(),
            sha256: Some(file.sha256.clone()),
        });
    }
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
mod tests {
    use std::path::Path;

    use time::macros::date;

    use super::*;
    use crate::{
        ApplicableQuality, BasisCapture, CaptureInclusion, CopyBasis, Evaluation, FileIdentity,
        GroupKeywords, GroupName, GroupOrigin, InclusionBasis, NativePath, OpticsSignature,
        PathSensitivity, PinnedFile, SessionPlacement, SettledCalibration, Verdict, VolumeIdentity,
    };

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn fingerprint(n: u128) -> ObservationFingerprint {
        ObservationFingerprint {
            identity: FileIdentity {
                volume: VolumeIdentity {
                    filesystem: "apfs".into(),
                    stable_id: Some("vol".into()),
                    file_ids_stable: true,
                    case: PathSensitivity::Insensitive,
                    normalization: PathSensitivity::Insensitive,
                },
                file_id: Some(n.to_string()),
            },
            size_bytes: 2880,
            modified_ns: 1,
            content_sha256: None,
        }
    }

    /// A raw set pin of `session` on `files`, captured on `captured`.
    fn raw(session: u128, files: &[u128], captured: Date) -> SettledPin {
        SettledPin::Pinned {
            target: PinTarget {
                input: InputRef::RawSet { session_id: id(session), grouping_revision: 1 },
                captured: Some(captured),
                files: files
                    .iter()
                    .map(|file| PinnedFile {
                        asset_id: Some(id(*file)),
                        sha256: "a".repeat(64),
                        fingerprint: fingerprint(*file),
                    })
                    .collect(),
                evaluation: Evaluation {
                    verdict: Verdict::Compatible,
                    criteria: Vec::new(),
                    evidence: Vec::new(),
                },
            },
        }
    }

    struct Session {
        id: u128,
        night: Date,
        lights: Vec<u128>,
        flat: SettledPin,
        dark: SettledPin,
        bias: SettledPin,
        meta: CaptureMetadata,
    }

    fn meta(filter: &str, exposure: f64, camera: &str) -> CaptureMetadata {
        CaptureMetadata {
            filter: Some(filter.into()),
            exposure_seconds: Some(exposure),
            gain: Some(100.0),
            offset: Some(50),
            camera: Some(camera.into()),
            binning_x: Some(1),
            binning_y: Some(1),
            ..CaptureMetadata::default()
        }
    }

    fn session(
        id: u128,
        night: Date,
        lights: &[u128],
        flat: SettledPin,
        dark: SettledPin,
    ) -> Session {
        Session {
            id,
            night,
            lights: lights.to_vec(),
            flat,
            dark,
            bias: SettledPin::Declined,
            meta: meta("Ha", 300.0, "ASI2600MM"),
        }
    }

    struct Layout {
        basis: ProjectBasis,
        metadata: BTreeMap<Uuid, CaptureMetadata>,
        sources: BTreeMap<Uuid, SourcePath>,
        chosen: BTreeMap<Uuid, Uuid>,
    }

    fn layout(groups: Vec<(&str, Vec<Session>)>) -> Layout {
        let mut metadata = BTreeMap::new();
        let mut sources = BTreeMap::new();
        let mut chosen = BTreeMap::new();
        let mut basis_groups = Vec::new();
        for (index, (name, sessions)) in groups.into_iter().enumerate() {
            let mut basis_sessions = Vec::new();
            for session in sessions {
                metadata.insert(id(session.id), session.meta);
                let captures = session
                    .lights
                    .iter()
                    .map(|light| {
                        chosen.insert(id(*light), id(*light));
                        BasisCapture {
                            capture_key: id(*light),
                            included: true,
                            inclusion: CaptureInclusion::Included { basis: InclusionBasis::Usable },
                            copies: vec![CopyBasis {
                                asset_id: id(*light),
                                decision_revision: 1,
                                fingerprint: fingerprint(*light),
                            }],
                            quality_when_added: ApplicableQuality::Usable,
                        }
                    })
                    .collect();
                for pin in [&session.flat, &session.dark, &session.bias] {
                    for file in pin.target().into_iter().flat_map(|target| &target.files) {
                        let asset = file.asset_id.unwrap();
                        sources.insert(asset, source(&format!("cal-{}.fits", asset.as_u128())));
                    }
                }
                for light in &session.lights {
                    sources.insert(id(*light), source(&format!("light-{light}.fits")));
                }
                basis_sessions.push(BasisSession {
                    session_id: id(session.id),
                    night: Some(session.night),
                    placement: SessionPlacement::Framing,
                    target_id: id(3000),
                    captures,
                    calibration: SettledCalibration {
                        dark: session.dark,
                        flat: session.flat,
                        bias: session.bias,
                    },
                });
            }
            basis_groups.push(BasisGroup {
                id: id(1000 + index as u128),
                name: GroupName::new(name).unwrap(),
                panel: false,
                rig_id: id(2000 + index as u128),
                origin: GroupOrigin::Framing,
                optics: OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
                framing: None,
                position: u32::try_from(index).unwrap(),
                sessions: basis_sessions,
            });
        }
        Layout {
            basis: ProjectBasis {
                mode: ViewMode::Symlinks,
                keywords: GroupKeywords::default(),
                groups: basis_groups,
            },
            metadata,
            sources,
            chosen,
        }
    }

    fn source(name: &str) -> SourcePath {
        SourcePath {
            location_id: id(9),
            path: NativePath::from_path(&Path::new("/library").join(name)),
        }
    }
    fn plan_paths(layout: &Layout) -> Result<Vec<PathBuf>, ApplyBlocker> {
        let names = BTreeMap::new();
        let plan = plan(&PlanInput {
            basis: &layout.basis,
            metadata: &layout.metadata,
            sources: &layout.sources,
            names: &names,
            chosen: &layout.chosen,
            installed: None,
        })?;
        Ok(plan.entries.iter().map(|entry| entry.path.clone()).collect())
    }
    fn has_path(paths: &[PathBuf], expected: &Path) -> bool {
        paths.iter().any(|path| path == expected)
    }

    #[test]
    fn two_groups_that_would_share_a_folder_are_refused() {
        let night = date!(2026 - 10 - 12);
        let layout = layout(vec![
            ("Red Cat", vec![session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined)]),
            ("Red_Cat", vec![session(2, night, &[11], raw(5, &[50], night), SettledPin::Declined)]),
        ]);
        let Err(ApplyBlocker::FolderClash { clash, name, other, folder }) = plan_paths(&layout)
        else {
            panic!("no folder clash");
        };
        assert_eq!(clash, FolderClashKind::SharedFolder);
        assert_eq!((name.as_str(), other.as_deref()), ("Red Cat", Some("Red_Cat")));
        assert_eq!(folder.as_deref(), Some("GROUP_Red-Cat"));
    }

    /// STO-IMP-AC-08: an original named after a Windows device is refused
    /// with its path and name rather than placed under that name.
    #[test]
    fn an_original_named_after_a_windows_device_is_refused_not_placed() {
        let night = date!(2026 - 10 - 12);
        let mut layout = layout(vec![(
            "RedCat",
            vec![session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined)],
        )]);
        layout.sources.insert(id(10), source("CON.fits"));
        assert_eq!(
            plan_paths(&layout),
            Err(ApplyBlocker::EntryNameRefused {
                path: layout.sources[&id(10)].path.clone(),
                name: "CON.fits".into(),
            })
        );
    }

    #[test]
    fn several_cameras_put_darks_inside_each_group() {
        let night = date!(2026 - 10 - 12);
        let mut esprit = session(2, night, &[11], raw(6, &[60], night), raw(8, &[80], night));
        esprit.meta = meta("OIII", 300.0, "ASI294MM");
        let layout = layout(vec![
            ("RedCat", vec![session(1, night, &[10], raw(5, &[50], night), raw(7, &[70], night))]),
            ("Esprit", vec![esprit]),
        ]);
        let paths = plan_paths(&layout).unwrap();
        assert!(
            has_path(
                &paths,
                Path::new("GROUP_RedCat/NIGHT_2026-10-12/Lights/Ha_300s/light-10.fits")
            ),
            "{paths:#?}"
        );
        assert!(has_path(&paths, Path::new("GROUP_RedCat/NIGHT_2026-10-12/Flats/Ha/cal-50.fits")));
        assert!(has_path(&paths, Path::new("GROUP_RedCat/Darks/cal-70.fits")));
        assert!(has_path(&paths, Path::new("GROUP_Esprit/Darks/cal-80.fits")));
        assert!(!paths.iter().any(|path| path.starts_with(Path::new("Darks"))));
    }

    /// PREP-FR-16, PREP-AC-38: a Project that mixes gain puts its darks in
    /// a gain folder that ends in the exposure, and its bias in the gain
    /// folder alone; offset, uniform here, names no folder.
    #[test]
    fn mixed_gain_puts_the_exposure_in_dark_folders_but_not_bias() {
        let (first, second) = (date!(2026 - 10 - 12), date!(2026 - 10 - 13));
        let mut high = session(1, first, &[10], raw(5, &[50], first), raw(7, &[70], first));
        high.bias = raw(8, &[80], first);
        let mut low = session(2, second, &[11], raw(6, &[60], second), raw(9, &[90], second));
        low.bias = raw(4, &[40], second);
        low.meta = CaptureMetadata { gain: Some(0.0), ..meta("Ha", 300.0, "ASI2600MM") };
        let layout = layout(vec![("RedCat", vec![high, low])]);
        let paths = plan_paths(&layout).unwrap();
        for expected in [
            "NIGHT_2026-10-12/Lights/Ha_GAIN_100_300s/light-10.fits",
            "NIGHT_2026-10-13/Lights/Ha_GAIN_0_300s/light-11.fits",
            "Darks/GAIN_100_300s/cal-70.fits",
            "Darks/GAIN_0_300s/cal-90.fits",
            "Bias/GAIN_100/cal-80.fits",
            "Bias/GAIN_0/cal-40.fits",
        ] {
            assert!(has_path(&paths, Path::new(expected)), "{expected}: {paths:#?}");
        }
        assert!(!paths.iter().any(|path| path.to_string_lossy().contains("OFFSET_")));
    }

    #[test]
    fn a_second_flat_set_for_one_night_takes_its_own_night_folder() {
        let night = date!(2026 - 10 - 14);
        let mut later = session(2, night, &[11], raw(6, &[60], night), SettledPin::Declined);
        later.meta = meta("Ha", 600.0, "ASI2600MM");
        let layout = layout(vec![(
            "RedCat",
            vec![
                session(
                    1,
                    night,
                    &[10],
                    raw(5, &[50], date!(2026 - 10 - 13)),
                    SettledPin::Declined,
                ),
                later,
            ],
        )]);
        let paths = plan_paths(&layout).unwrap();
        assert!(
            has_path(&paths, Path::new("NIGHT_2026-10-14/Lights/Ha_300s/light-10.fits")),
            "{paths:#?}"
        );
        assert!(has_path(&paths, Path::new("NIGHT_2026-10-14/Flats/Ha/cal-50.fits")));
        assert!(has_path(&paths, Path::new("NIGHT_2026-10-14-2/Lights/Ha_600s/light-11.fits")));
        assert!(has_path(&paths, Path::new("NIGHT_2026-10-14-2/Flats/Ha/cal-60.fits")));
    }

    #[test]
    fn two_dark_versions_with_the_same_settings_go_to_their_nights() {
        let (first, second) = (date!(2024 - 10 - 12), date!(2026 - 10 - 13));
        let mut short = session(3, second, &[12], raw(5, &[50], second), raw(9, &[90], second));
        short.meta = meta("Ha", 120.0, "ASI2600MM");
        let layout = layout(vec![(
            "RedCat",
            vec![
                session(1, first, &[10], raw(5, &[50], first), raw(7, &[70], first)),
                session(2, second, &[11], raw(5, &[50], second), raw(8, &[80], second)),
                short,
            ],
        )]);
        let paths = plan_paths(&layout).unwrap();
        assert!(has_path(&paths, Path::new("NIGHT_2024-10-12/Darks/cal-70.fits")), "{paths:#?}");
        assert!(has_path(&paths, Path::new("NIGHT_2026-10-13/Darks/cal-80.fits")));
        assert!(has_path(&paths, Path::new("Darks/cal-90.fits")), "another setting stays shared");
        assert!(!paths.iter().any(|path| {
            path == Path::new("Darks/cal-70.fits") || path == Path::new("Darks/cal-80.fits")
        }));
    }

    #[test]
    fn a_long_filter_name_fits_one_path_component() {
        let night = date!(2026 - 10 - 12);
        let mut long = session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined);
        long.meta = meta(&"Hydrogen alpha narrowband ".repeat(16), 300.0, "ASI2600MM");
        let paths = plan_paths(&layout(vec![("RedCat", vec![long])])).unwrap();
        for path in &paths {
            for part in path.components() {
                let part = part.as_os_str().to_string_lossy();
                assert!(layout::component_len(&part) <= COMPONENT_LIMIT, "{part}");
            }
        }
        assert!(
            paths.iter().any(|path| {
                path.starts_with(Path::new("NIGHT_2026-10-12/Lights"))
                    && path.components().any(|part| {
                        let part = part.as_os_str().to_string_lossy();
                        part.starts_with("Hydrogen-alpha-narrowband-") && part.ends_with("_300s")
                    })
            }),
            "{paths:#?}"
        );
    }

    #[test]
    fn filter_values_that_share_a_token_stay_apart() {
        let night = date!(2026 - 10 - 12);
        let mut greek = session(2, night, &[11], raw(6, &[60], night), SettledPin::Declined);
        greek.meta = meta("Hα", 300.0, "ASI2600MM");
        let mut plain = session(1, night, &[10], raw(5, &[50], night), SettledPin::Declined);
        plain.meta = meta("H", 300.0, "ASI2600MM");
        let paths = plan_paths(&layout(vec![("RedCat", vec![plain, greek])])).unwrap();
        let lights: BTreeSet<&str> = paths
            .iter()
            .filter_map(|path| path.strip_prefix(Path::new("NIGHT_2026-10-12/Lights")).ok())
            .filter_map(|rest| rest.components().next())
            .map(|part| part.as_os_str().to_str().unwrap())
            .collect();
        assert_eq!(lights.len(), 2, "{paths:#?}");
        assert!(lights.contains("H_300s"));
    }

    /// A View folder with `/` between its parts, so the expectations read
    /// the same where the path separator is `\`.
    fn slash(folder: &Path) -> String {
        let parts: Vec<_> =
            folder.components().map(|part| part.as_os_str().to_string_lossy()).collect();
        parts.join("/")
    }

    fn sets(layout: &Layout) -> Vec<(String, Vec<(&'static str, String)>)> {
        siril_sets(&layout.basis, &layout.metadata, None)
            .unwrap()
            .into_iter()
            .map(|set| {
                let links =
                    set.links.into_iter().map(|link| (link.kind, slash(&link.folder))).collect();
                (set.name, links)
            })
            .collect()
    }

    /// PREP-AC-37: two groups with Ha and OIII lights give one Siril set
    /// per group and filter, each linking the View folders its lights and
    /// their calibration sit in.
    #[test]
    fn siril_takes_one_set_per_group_and_filter() {
        let night = date!(2026 - 10 - 14);
        let in_group = |first: u128| {
            let dark = || raw(70, &[700], night);
            let ha = session(
                first,
                night,
                &[first * 10],
                raw(first + 50, &[first * 100], night),
                dark(),
            );
            let mut oiii = session(
                first + 1,
                night,
                &[first * 10 + 1],
                raw(first + 60, &[first * 100 + 2], night),
                dark(),
            );
            oiii.meta = meta("OIII", 300.0, "ASI2600MM");
            vec![ha, oiii]
        };
        let layout = layout(vec![("RedCat", in_group(1)), ("Esprit", in_group(3))]);
        let found = sets(&layout);
        let night = "NIGHT_2026-10-14";
        let expected: Vec<(String, Vec<(&str, String)>)> = ["Esprit", "RedCat"]
            .iter()
            .flat_map(|group| {
                ["Ha", "OIII"].map(|filter| {
                    let root = format!("GROUP_{group}/{night}");
                    (
                        format!("GROUP_{group}_{filter}"),
                        vec![
                            ("lights", format!("{root}/Lights/{filter}_300s")),
                            ("flats", format!("{root}/Flats/{filter}")),
                            ("darks", "Darks".to_owned()),
                        ],
                    )
                })
            })
            .collect();
        assert_eq!(found, expected);
    }

    /// A folder link reaches one night folder, so a group and filter over
    /// two nights takes a set per night.
    #[test]
    fn siril_takes_a_set_per_night_when_a_filter_spans_nights() {
        let (first, second) = (date!(2026 - 10 - 12), date!(2026 - 10 - 13));
        let layout = layout(vec![(
            "RedCat",
            vec![
                session(1, first, &[10], raw(5, &[50], first), SettledPin::Declined),
                session(2, second, &[11], raw(6, &[60], second), SettledPin::Declined),
            ],
        )]);
        let names: Vec<String> = sets(&layout).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["NIGHT_2026-10-12_Ha", "NIGHT_2026-10-13_Ha"]);
    }

    /// Review of PR 2242, finding 2 (PREP-FR-17): one set per group and
    /// filter takes every exposure of its lights, and the darks of one
    /// exposure.
    #[test]
    fn siril_takes_every_exposure_of_a_filter_in_one_set() {
        let night = date!(2026 - 10 - 14);
        let long = session(1, night, &[10], raw(5, &[50], night), raw(70, &[700], night));
        let mut short = session(2, night, &[11], raw(5, &[50], night), raw(71, &[710], night));
        short.meta = meta("Ha", 60.0, "ASI2600MM");
        let layout = layout(vec![("RedCat", vec![long, short])]);
        let found = sets(&layout);
        let lights: Vec<&str> = found
            .iter()
            .flat_map(|(_, links)| links.iter())
            .filter(|(kind, _)| *kind == "lights")
            .map(|(_, folder)| folder.as_str())
            .collect();
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Ha"], "{found:#?}");
        assert_eq!(
            lights,
            ["NIGHT_2026-10-14/Lights/Ha_300s", "NIGHT_2026-10-14/Lights/Ha_60s"],
            "{found:#?}"
        );
        let darks = found[0].1.iter().filter(|(kind, _)| *kind == "darks").count();
        assert_eq!(darks, 1, "the darks of one exposure: {found:#?}");
    }

    /// Review of PR 2242b, finding 2: gain and offset name View folders,
    /// not Siril sets, so Ha lights at two gains in one group still give one
    /// set with both lights and the darks of one of them.
    #[test]
    fn siril_takes_every_gain_of_a_filter_in_one_set() {
        let night = date!(2026 - 10 - 14);
        let long = session(1, night, &[10], raw(5, &[50], night), raw(70, &[700], night));
        let mut short = session(2, night, &[11], raw(6, &[60], night), raw(71, &[710], night));
        short.meta = CaptureMetadata { gain: Some(200.0), ..meta("Ha", 60.0, "ASI2600MM") };
        let layout = layout(vec![("RedCat", vec![long, short])]);
        let found = sets(&layout);
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Ha"], "{found:#?}");
        let lights: Vec<&str> = found[0]
            .1
            .iter()
            .filter(|(kind, _)| *kind == "lights")
            .map(|(_, folder)| folder.as_str())
            .collect();
        assert_eq!(
            lights,
            ["NIGHT_2026-10-14/Lights/Ha_GAIN_100_300s", "NIGHT_2026-10-14/Lights/Ha_GAIN_200_60s"],
            "{found:#?}"
        );
        let darks = found[0].1.iter().filter(|(kind, _)| *kind == "darks").count();
        assert_eq!(darks, 1, "the darks of one setting: {found:#?}");
    }

    /// The Ha and OIII lights of one night, at gain 100, each pinning `ha`
    /// and `oiii` of dark raw set 7; SII at gain 0 mixes gain. An empty pin
    /// is No darks.
    fn readers(ha: &[u128], oiii: &[u128]) -> Layout {
        let night = date!(2026 - 10 - 12);
        let dark = |files: &[u128]| {
            if files.is_empty() {
                SettledPin::Declined
            } else {
                raw(7, files, night)
            }
        };
        let ha = session(1, night, &[10], raw(5, &[50], night), dark(ha));
        let mut oiii = session(2, night, &[11], raw(6, &[60], night), dark(oiii));
        oiii.meta = meta("OIII", 300.0, "ASI2600MM");
        let mut sii = session(3, night, &[12], raw(4, &[40], night), raw(8, &[80], night));
        sii.meta = CaptureMetadata { gain: Some(0.0), ..meta("SII", 300.0, "ASI2600MM") };
        layout(vec![("RedCat", vec![ha, oiii, sii])])
    }

    /// The installed View `layout` builds, with its darks in the layout
    /// before the exposure part, `Darks/GAIN_<g>/`, when `before`.
    fn installed_view(layout: &Layout, before: bool) -> ViewManifest {
        manifest_of(layout, build(layout, None), before)
    }

    /// `layout`'s build over `installed`.
    fn build(layout: &Layout, installed: Option<&ViewManifest>) -> Plan {
        let names = BTreeMap::new();
        plan(&PlanInput {
            basis: &layout.basis,
            metadata: &layout.metadata,
            sources: &layout.sources,
            names: &names,
            chosen: &layout.chosen,
            installed,
        })
        .unwrap()
    }

    /// A dark folder name without its `_<exposure>s` part.
    fn before_exposure(folder: &str) -> &str {
        match folder.rsplit_once('_') {
            Some((head, tail))
                if tail.len() > 1
                    && tail.ends_with('s')
                    && tail[..tail.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '.') =>
            {
                head
            }
            _ => folder,
        }
    }

    /// The View `built` installs, its darks in the layout before the
    /// exposure part when `before`.
    fn manifest_of(layout: &Layout, built: Plan, before: bool) -> ViewManifest {
        let mut entries: BTreeMap<PathBuf, ManifestEntry> = BTreeMap::new();
        for entry in built.entries {
            let mut path = entry.path.clone();
            if before && entry.source.calibration_kind() == Some(InputKind::Dark) {
                let folder = path.parent().unwrap();
                let name = folder.file_name().unwrap().to_string_lossy().into_owned();
                path =
                    folder.with_file_name(before_exposure(&name)).join(path.file_name().unwrap());
            }
            entries.entry(path.clone()).or_insert_with(|| ManifestEntry {
                seq: entry.seq,
                path: NativePath::from_path(&path),
                group_id: entry.group_id,
                night: entry.night,
                source: entry.source,
                placement: entry.placement,
                source_sha256: entry.sha256.unwrap_or_default(),
                source_fingerprint: entry.basis,
                written: None,
                header_patch: Vec::new(),
                patched_sha256: None,
            });
        }
        ViewManifest {
            project_id: id(4000),
            generation: 1,
            state: crate::ManifestState::Installed,
            operation_id: id(4001),
            desired_revision: 1,
            basis: layout.basis.clone(),
            entries: entries.into_values().collect(),
        }
    }

    /// Each Siril set's linked darks by asset, as the installer picks them
    /// from `built`.
    fn links_in(
        layout: &Layout,
        installed: Option<&ViewManifest>,
        built: &Plan,
    ) -> BTreeMap<String, (Vec<PathBuf>, Vec<u128>)> {
        let mut linked = BTreeMap::new();
        for set in siril_sets(&layout.basis, &layout.metadata, installed).unwrap() {
            let mut folders = Vec::new();
            let mut darks: Vec<u128> = Vec::new();
            for link in set.links.iter().filter(|link| link.kind == "darks") {
                folders.push(link.folder.clone());
                for entry in &built.entries {
                    if super::super::siril::takes(link, &entry.path, &entry.source) {
                        darks.push(entry.source_id.as_u128());
                    }
                }
            }
            darks.sort_unstable();
            linked.insert(set.name, (folders, darks));
        }
        linked
    }

    /// Each Siril set's linked darks by asset, as the installer picks them.
    fn linked_darks(
        layout: &Layout,
        installed: Option<&ViewManifest>,
    ) -> BTreeMap<String, Vec<u128>> {
        let built = build(layout, installed);
        links_in(layout, installed, &built)
            .into_iter()
            .map(|(name, (_, darks))| (name, darks))
            .collect()
    }

    /// The darks of raw set 7 `layout`'s build holds in `folder`.
    fn held_in(layout: &Layout, installed: Option<&ViewManifest>, folder: &str) -> Vec<u128> {
        let names = BTreeMap::new();
        let built = plan(&PlanInput {
            basis: &layout.basis,
            metadata: &layout.metadata,
            sources: &layout.sources,
            names: &names,
            chosen: &layout.chosen,
            installed,
        })
        .unwrap();
        let mut held: Vec<u128> = built
            .entries
            .iter()
            .filter(|entry| entry.path.parent() == Some(Path::new(folder)))
            .map(|entry| entry.source_id.as_u128())
            .collect();
        held.sort_unstable();
        held
    }

    /// Review of PR 2358 rounds 3 and 4, PREP-FR-19: for every way two lights
    /// that read one installed dark folder change their pins, Siril links each
    /// light exactly its current pin, and the installed folder is rebuilt only
    /// when both pins are the same, else it stays as installed.
    #[test]
    fn each_light_links_exactly_its_own_dark_pin() {
        type Pins<'a> = (&'a [u128], &'a [u128]);
        const BEFORE: &str = "Darks/GAIN_100";
        const CURRENT: &str = "Darks/GAIN_100_300s";
        let (a, b) = (70, 71);
        let cases: [(&str, Option<Pins>, Pins, &str, &[u128]); 8] = [
            ("one reader shrinks", Some((&[a, b], &[])), (&[a], &[]), BEFORE, &[a]),
            ("both shrink together", Some((&[a, b], &[a, b])), (&[a], &[a]), BEFORE, &[a]),
            ("both shrink differently", Some((&[a, b], &[a, b])), (&[a], &[b]), BEFORE, &[a, b]),
            ("one changes, one keeps", Some((&[a, b], &[a, b])), (&[a, b], &[b]), BEFORE, &[a, b]),
            ("one grows, one moves", Some((&[a], &[a])), (&[a, b], &[b]), BEFORE, &[a]),
            ("a fresh View, two pins of one set", None, (&[a], &[b]), CURRENT, &[]),
            (
                "current layout, both shrink together",
                Some((&[a, b], &[a, b])),
                (&[b], &[b]),
                CURRENT,
                &[b],
            ),
            (
                "current layout, both shrink differently",
                Some((&[a, b], &[a, b])),
                (&[a], &[b]),
                CURRENT,
                &[a, b],
            ),
        ];
        for (case, before, (ha, oiii), folder, held) in cases {
            let installed = before.map(|(ha, oiii)| {
                installed_view(&readers(ha, oiii), !case.starts_with("current layout"))
            });
            let after = readers(ha, oiii);
            let linked = linked_darks(&after, installed.as_ref());
            let expected = BTreeMap::from([
                ("Ha".to_owned(), ha.to_vec()),
                ("OIII".to_owned(), oiii.to_vec()),
                ("SII".to_owned(), vec![80]),
            ]);
            assert_eq!(linked, expected, "{case}");
            assert_eq!(held_in(&after, installed.as_ref(), folder), held, "{case}");
        }
    }

    /// One reader the property draws: its gain, exposure and dark pins
    /// before and after Apply. A pin is a raw set and a mask of its three
    /// files; `None` is No darks.
    #[derive(Clone, Debug)]
    struct Drawn {
        low_gain: bool,
        exposure: Option<f64>,
        before: Option<(u128, u8)>,
        after: Option<(u128, u8)>,
    }

    const FILTERS: [&str; 4] = ["Ha", "OIII", "SII", "Hb"];

    /// The assets a drawn pin names: raw set `s` holds `s0`..`s2`.
    fn pin_files(pin: Option<(u128, u8)>) -> Vec<u128> {
        pin.map(|(set, mask)| {
            (0..3).filter(|bit| mask & (1 << bit) != 0).map(|bit| set * 10 + bit).collect()
        })
        .unwrap_or_default()
    }

    /// One group and night, a filter per reader, each pinning its `before`
    /// or `after` darks.
    fn drawn(readers: &[Drawn], after: bool) -> Layout {
        let night = date!(2026 - 10 - 12);
        let sessions = readers
            .iter()
            .zip(0_u128..)
            .map(|(reader, n)| {
                let pin = if after { reader.after } else { reader.before };
                let dark =
                    pin.map_or(SettledPin::Declined, |(set, _)| raw(set, &pin_files(pin), night));
                let mut drawn =
                    session(1 + n, night, &[10 + n], raw(20 + n, &[200 + n], night), dark);
                drawn.meta = CaptureMetadata {
                    gain: Some(if reader.low_gain { 0.0 } else { 100.0 }),
                    exposure_seconds: reader.exposure,
                    ..meta(FILTERS[usize::try_from(n).unwrap()], 300.0, "ASI2600MM")
                };
                drawn
            })
            .collect();
        layout(vec![("RedCat", sessions)])
    }

    fn reader() -> impl proptest::strategy::Strategy<Value = Drawn> {
        use proptest::prelude::*;
        let pin = proptest::option::of((prop_oneof![Just(7_u128), Just(8_u128)], 1_u8..8));
        (
            any::<bool>(),
            proptest::option::of(prop_oneof![Just(300.0), Just(600.0)]),
            pin.clone(),
            pin,
        )
            .prop_map(|(low_gain, exposure, before, after)| Drawn {
                low_gain,
                exposure,
                before,
                after,
            })
    }

    /// Whether two pins, as assets, agree: the same files of each raw set
    /// both use.
    fn pins_agree(a: &[u128], b: &[u128]) -> bool {
        let of = |pin: &[u128], set: u128| -> Vec<u128> {
            pin.iter().copied().filter(|file| file / 10 == set).collect()
        };
        [7, 8].iter().all(|&set| {
            let (ours, theirs) = (of(a, set), of(b, set));
            ours.is_empty() || theirs.is_empty() || ours == theirs
        })
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(512))]

        /// Review of PR 2358 rounds 5 and 6, PREP-FR-17/19: for 1-4 readers
        /// with any pins, gains and exposures, fresh or over an installed View
        /// in either layout, every reader links exactly its own pin, all of
        /// which the View holds, and readers share a folder only when their
        /// pins agree. Applying again, twice, and again after the first
        /// reader changes its pin, moves no saved or linked dark. After that
        /// change, in either mode and with one dark of each set rescanned to
        /// new bytes, every pinned dark is checked against its current pin
        /// (round 7).
        #[test]
        fn every_reader_links_exactly_its_own_dark_pin(
            readers in proptest::collection::vec(reader(), 1..=4),
            installed in proptest::option::of(proptest::prelude::any::<bool>()),
            copies in proptest::prelude::any::<bool>(),
            rescan in 0_u128..3,
            change in proptest::option::of((
                proptest::prelude::prop_oneof![
                    proptest::prelude::Just(7_u128),
                    proptest::prelude::Just(8_u128)
                ],
                1_u8..8,
            )),
        ) {
            let installed = installed.map(|before| installed_view(&drawn(&readers, false), before));
            let after = drawn(&readers, true);
            let built = build(&after, installed.as_ref());
            let linked = links_in(&after, installed.as_ref(), &built);
            assert_exact_links(&readers, &linked)?;
            let built = assert_repeat_is_stable(&after, built, &linked)?;
            let built = assert_repeat_is_stable(&after, built, &linked)?;
            let mut changed = readers;
            changed[0].after = change;
            let mut later = drawn(&changed, true);
            if copies {
                later.basis.mode = ViewMode::Copies;
            }
            for set in [7, 8] {
                rescanned(&mut later, set * 10 + rescan);
            }
            let applied = manifest_of(&after, built, false);
            let built = build(&later, Some(&applied));
            assert_current_pins(&later, &built)?;
            let linked = links_in(&later, Some(&applied), &built);
            assert_exact_links(&changed, &linked)?;
            assert_repeat_is_stable(&later, built, &linked)?;
        }
    }

    type Linked = BTreeMap<String, (Vec<PathBuf>, Vec<u128>)>;

    /// Every reader links exactly its pin, and readers sharing a folder
    /// agree.
    fn assert_exact_links(
        readers: &[Drawn],
        linked: &Linked,
    ) -> Result<(), proptest::test_runner::TestCaseError> {
        let mut sharing: BTreeMap<PathBuf, Vec<Vec<u128>>> = BTreeMap::new();
        for (reader, filter) in readers.iter().zip(FILTERS) {
            let expected = pin_files(reader.after);
            let (folders, darks) = linked[filter].clone();
            proptest::prop_assert_eq!(&darks, &expected, "{} links", filter);
            for folder in folders {
                sharing.entry(folder).or_default().push(expected.clone());
            }
        }
        for (folder, pins) in &sharing {
            for a in pins {
                for b in pins {
                    proptest::prop_assert!(pins_agree(a, b), "{:?} shared by {:?}", folder, pins);
                }
            }
        }
        Ok(())
    }

    /// Installs `built`, applies `layout` again, and checks that every
    /// saved dark keeps its path and every set keeps its links; returns the
    /// repeat's build.
    fn assert_repeat_is_stable(
        layout: &Layout,
        built: Plan,
        linked: &Linked,
    ) -> Result<Plan, proptest::test_runner::TestCaseError> {
        let saved = dark_entries(&built);
        let view = manifest_of(layout, built, false);
        let rebuilt = build(layout, Some(&view));
        proptest::prop_assert_eq!(
            dark_entries(&rebuilt),
            saved,
            "a repeat Apply moves a saved dark"
        );
        proptest::prop_assert_eq!(
            &links_in(layout, Some(&view), &rebuilt),
            linked,
            "a repeat Apply moves a linked dark"
        );
        Ok(rebuilt)
    }

    /// Each dark `built` places, by path and asset.
    fn dark_entries(built: &Plan) -> BTreeSet<(PathBuf, u128)> {
        built
            .entries
            .iter()
            .filter(|entry| entry.source.calibration_kind() == Some(InputKind::Dark))
            .map(|entry| (entry.path.clone(), entry.source_id.as_u128()))
            .collect()
    }

    /// Review of PR 2358 round 7, PREP-FR-19: Ha keeps both darks of its
    /// installed folder after a rescan read new bytes of one, under the same
    /// asset. The folder stays, and a Copies Apply checks that dark against
    /// its current pin, not the digest the last Apply recorded.
    #[test]
    fn a_kept_dark_is_checked_against_its_current_pin_after_a_rescan() {
        let (a, b) = (70, 71);
        let mut before = readers(&[a, b], &[]);
        before.basis.mode = ViewMode::Copies;
        let installed = installed_view(&before, false);
        let mut after = readers(&[a, b], &[]);
        after.basis.mode = ViewMode::Copies;
        rescanned(&mut after, b);
        let built = build(&after, Some(&installed));
        assert_eq!(held_in(&after, Some(&installed), "Darks/GAIN_100_300s"), [a, b]);
        assert!(built.entries.iter().any(|entry| entry.source_id == id(b)));
        assert_current_pins(&after, &built).unwrap();
    }

    /// Rescan `asset` with new bytes: every pin of it takes a new basis and
    /// digest, and its id stays.
    fn rescanned(layout: &mut Layout, asset: u128) {
        for session in layout.basis.groups.iter_mut().flat_map(|group| &mut group.sessions) {
            let calibration = &mut session.calibration;
            for pin in [&mut calibration.dark, &mut calibration.flat, &mut calibration.bias] {
                let SettledPin::Pinned { target } = pin else { continue };
                let ours = target.files.iter_mut().filter(|file| file.asset_id == Some(id(asset)));
                for file in ours {
                    file.fingerprint.modified_ns = 2;
                    file.sha256 = "b".repeat(64);
                }
            }
        }
    }

    /// Every dark `built` places that a reader pins carries that pin's basis
    /// and digest.
    fn assert_current_pins(
        layout: &Layout,
        built: &Plan,
    ) -> Result<(), proptest::test_runner::TestCaseError> {
        let mut pinned = BTreeMap::new();
        for session in layout.basis.groups.iter().flat_map(|group| &group.sessions) {
            for file in session.calibration.dark.target().into_iter().flat_map(|pin| &pin.files) {
                pinned.insert(file.asset_id, (&file.fingerprint, &file.sha256));
            }
        }
        for entry in &built.entries {
            if entry.source.calibration_kind() != Some(InputKind::Dark) {
                continue;
            }
            if let Some((basis, sha256)) = pinned.get(&Some(entry.source_id)) {
                proptest::prop_assert_eq!(&entry.basis, *basis, "{:?}", entry.path);
                proptest::prop_assert_eq!(entry.sha256.as_ref(), Some(*sha256), "{:?}", entry.path);
            }
        }
        Ok(())
    }

    /// Review of PR 2358 round 6, PREP-FR-19: Ha and OIII share both darks
    /// of `Darks/GAIN_100/`, then pin one each. The Apply that splits them
    /// keeps the folder as installed; applying again unchanged keeps it
    /// too, so both saved paths still resolve to their files.
    #[test]
    fn a_repeat_apply_keeps_the_folder_two_split_pins_left() {
        const BEFORE: &str = "Darks/GAIN_100";
        let (a, b) = (70, 71);
        let installed = installed_view(&readers(&[a, b], &[a, b]), true);
        let after = readers(&[a], &[b]);
        let split = build(&after, Some(&installed));
        assert_eq!(held_in(&after, Some(&installed), BEFORE), [a, b]);
        let applied = manifest_of(&after, split.clone(), false);
        assert_eq!(held_in(&after, Some(&applied), BEFORE), [a, b], "second Apply");
        assert_eq!(dark_entries(&build(&after, Some(&applied))), dark_entries(&split));
        let expected = BTreeMap::from([
            ("Ha".to_owned(), vec![a]),
            ("OIII".to_owned(), vec![b]),
            ("SII".to_owned(), vec![80]),
        ]);
        assert_eq!(linked_darks(&after, Some(&applied)), expected);
    }

    /// Review of PR 2358 round 5, one gain and offset: every light keeps
    /// `Darks/`'s name, so the first pass must count every reader.
    #[test]
    fn one_gain_links_each_filter_exactly_its_pin() {
        let all = |pin: u8| Drawn {
            low_gain: false,
            exposure: Some(300.0),
            before: Some((7, 3)),
            after: Some((7, pin)),
        };
        let readers = [all(3), all(2), all(2)];
        let installed = installed_view(&drawn(&readers, false), false);
        let linked = linked_darks(&drawn(&readers, true), Some(&installed));
        let expected = BTreeMap::from([
            ("Ha".to_owned(), vec![70, 71]),
            ("OIII".to_owned(), vec![71]),
            ("SII".to_owned(), vec![71]),
        ]);
        assert_eq!(linked, expected);
    }

    /// Review of PR 2358 round 5: on a fresh View, a filter with no exposure
    /// takes `Darks/GAIN_100/`, the folder before the exposure part of the
    /// 300 s filter; reading the installed View back keeps each pin.
    #[test]
    fn a_filter_without_exposure_leaves_the_others_their_darks() {
        let reader = |low_gain, exposure, set| Drawn {
            low_gain,
            exposure,
            before: None,
            after: Some((set, 1)),
        };
        let readers =
            [reader(false, Some(300.0), 7), reader(false, None, 8), reader(true, Some(300.0), 9)];
        let after = drawn(&readers, true);
        let built = build(&after, None);
        let expected = BTreeMap::from([
            ("Ha".to_owned(), vec![70]),
            ("OIII".to_owned(), vec![80]),
            ("SII".to_owned(), vec![90]),
        ]);
        let darks = |installed| {
            links_in(&after, installed, &built)
                .into_iter()
                .map(|(name, (_, darks))| (name, darks))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(darks(None), expected);
        let applied = manifest_of(&after, built.clone(), false);
        assert_eq!(darks(Some(&applied)), expected);
    }
}
