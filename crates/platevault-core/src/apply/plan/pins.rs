// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// The group and night an entry belongs to; shared darks and bias belong to
/// neither.
#[derive(Clone, Copy)]
pub(super) struct Placed {
    pub(super) group_id: Option<Uuid>,
    pub(super) night: Option<Date>,
}

/// The folder below `View/` an installed entry sits in.
pub(super) fn entry_folder(entry: &ManifestEntry) -> Option<PathBuf> {
    entry.path.relative_path().ok().and_then(|path| path.parent().map(Path::to_path_buf))
}

/// The source id and input an installed calibration entry places.
pub(super) fn installed_input(source: &EntrySource) -> Option<(Uuid, EntryInput)> {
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
pub(super) fn installed_folders(
    installed: Option<&ViewManifest>,
) -> HashMap<PathBuf, HashSet<EntrySource>> {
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
pub(super) fn pinned(pin: &SettledPin) -> Option<HashSet<EntrySource>> {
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
pub(super) fn of_input(set: &HashSet<EntrySource>, input: Option<Uuid>) -> HashSet<EntrySource> {
    set.iter().filter(|source| input_of(source) == input).copied().collect()
}

/// Two pins agree when they name the same files of every input both use, so
/// one folder holding both gives each, filtered by its input, exactly its
/// pin.
pub(super) fn agree(a: &HashSet<EntrySource>, b: &HashSet<EntrySource>) -> bool {
    let inputs: HashSet<Option<Uuid>> = a.iter().map(input_of).collect();
    inputs.into_iter().all(|input| {
        let theirs = of_input(b, input);
        theirs.is_empty() || of_input(a, input) == theirs
    })
}

/// A folder holds exactly `pin` when its files of the pin's inputs are the
/// pin's files.
pub(super) fn holds_exactly(folder: &HashSet<EntrySource>, pin: &HashSet<EntrySource>) -> bool {
    let inputs: HashSet<Option<Uuid>> = pin.iter().map(input_of).collect();
    inputs.into_iter().all(|input| of_input(folder, input) == of_input(pin, input))
}

/// `folder` named for `pin`: its last part, `_`, and eight hex digits of a
/// digest of the pin's files.
pub(super) fn pin_folder(folder: &Path, pin: &HashSet<EntrySource>) -> PathBuf {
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
pub(super) struct DarkSession {
    pub(super) target: PathBuf,
    pub(super) earlier: PathBuf,
    pub(super) pin: Option<HashSet<EntrySource>>,
}

/// Whether every two of `readers` pin darks that agree.
pub(super) fn all_agree(sessions: &[DarkSession], readers: &[usize]) -> bool {
    readers.iter().all(|&a| {
        readers.iter().all(|&b| match (&sessions[a].pin, &sessions[b].pin) {
            (Some(a), Some(b)) => agree(a, b),
            _ => true,
        })
    })
}

/// The dark layout: each reader's folder and the exact darks it links, in
/// reader order, and the installed folders kept exactly as installed.
pub(super) struct DarkPlan {
    pub(super) folders: Vec<PathBuf>,
    /// A reader's own pin; `None` links nothing.
    pub(super) links: Vec<Option<HashSet<EntrySource>>>,
    pub(super) preserved: BTreeSet<PathBuf>,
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
pub(super) fn dark_folders(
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
pub(super) fn left_by_moved_readers(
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
pub(super) fn first_choice(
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
pub(super) fn entry_of(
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
pub(super) fn place_pin(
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
