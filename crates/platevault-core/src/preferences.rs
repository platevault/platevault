// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The app's per-user settings store for the appearance preferences
//! (spec 064 LIB-FR-21, LIB-AC-45; D-W166): one JSON file outside every
//! library, which the shell keeps in the platform's per-user config
//! directory. A change writes only this file; it never touches the catalog,
//! Activity, a library or any other user file.
//!
//! Reading never fails. A missing file, or a missing preference, reads as
//! the default. A value the app doesn't know reads as its default with a
//! recorded [`PreferenceFallback`], which is logged and listed in every
//! [`PreferencesView`] of the session.
//!
//! A save rewrites only the preferences it changes. Every other key of the
//! file stays as it was: a value this build read as a default, and the keys
//! a newer build added. The file carries its format [`VERSION`]; a build
//! reads the preferences it knows from a file of any version, and a save
//! never lowers the version a newer build wrote.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::de::DeserializeOwned;
use serde::Deserialize as _;
use serde_json::{Map, Value};

use crate::{
    AppearancePreferences, FallbackReason, LibraryError, PreferenceChange, PreferenceFallback,
    PreferenceField, PreferencesReset, PreferencesView, SystemThemes, ThemeId, ThemeScheme,
    UndoStore, UndoToken,
};
use uuid::Uuid;

/// Most Undo entries kept; an older one is dropped and its Undo refused.
const KEPT_UNDO: usize = 64;

/// The store's file name inside the directory the shell gives it.
pub const PREFERENCES_FILE: &str = "preferences.json";

/// The file format this build writes, under [`VERSION_KEY`].
pub const VERSION: u64 = 1;

/// The file's key for its format version.
pub const VERSION_KEY: &str = "version";

/// The appearance preferences in effect and the file that keeps them.
#[derive(Debug)]
pub struct PreferenceStore {
    path: PathBuf,
    /// Held across each write, so changes reach the file in the order they
    /// were made and memory only ever holds what the file holds.
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    view: PreferencesView,
    /// The file's object as last read or written.
    file: Map<String, Value>,
    /// The file as last read or written, which a save patches
    /// ([`persistence_library::patch_text`]) and an Undo restores.
    stored: Stored,
    /// Moves with every save, from any window (063 FR-029): an Undo applies
    /// only while it is still the revision its action left.
    revision: u64,
    /// Issued, unused Undo entries: the file before the action, as stored
    /// (never [`Stored::Unreadable`]), and the revision it left. Memory only,
    /// so a restart refuses every older token.
    undo: Vec<(Uuid, Stored, u64)>,
}

/// The preferences file as stored.
#[derive(Clone, Debug)]
enum Stored {
    /// No file: an Undo back to it removes the file.
    Absent,
    /// The file's bytes, exactly as read or written.
    Bytes(Vec<u8>),
    /// A file that could not be read: no before-image, so no Undo.
    Unreadable,
}

impl PreferenceStore {
    /// Read the store at `path`.
    #[must_use]
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let (view, file, stored) = read(&path);
        for fallback in &view.fallbacks {
            tracing::warn!(
                path = %path.display(),
                field = ?fallback.field,
                stored = ?fallback.stored,
                reason = ?fallback.reason,
                "stored preference read as its default"
            );
        }
        Self {
            path,
            state: Mutex::new(State { view, file, stored, revision: 0, undo: Vec::new() }),
        }
    }

    /// The preferences in effect.
    #[must_use]
    pub fn view(&self) -> PreferencesView {
        self.lock().view.clone()
    }

    /// Save one changed preference and return the preferences in effect.
    ///
    /// # Errors
    /// `InvalidInput` for a Match system pair whose dark theme is light or
    /// whose light theme is dark; `PersistenceFailure` when the file can't
    /// be written, which leaves the preferences as they were.
    pub fn change(&self, change: PreferenceChange) -> Result<PreferencesView, LibraryError> {
        self.save(|next| apply(change, next))
    }

    /// Restore defaults: `platevault-dark`, the `platevault-dark` and
    /// `platevault-light` pair for Match system, English (UK) and single-key
    /// shortcuts on.
    ///
    /// # Errors
    /// `PersistenceFailure` when the file can't be written, which leaves the
    /// preferences as they were.
    pub fn restore_defaults(&self) -> Result<PreferencesView, LibraryError> {
        self.save(|next| {
            *next = AppearancePreferences::default();
            Ok(&FIELDS)
        })
    }

    /// [`Self::restore_defaults`] that answers its Undo (063 FR-029): the
    /// preferences it replaced stay in the store under the token, with the
    /// revision this save left; `None` when they already were the defaults.
    ///
    /// # Errors
    /// As [`Self::restore_defaults`].
    pub fn restore_defaults_undoable(&self) -> Result<PreferencesReset, LibraryError> {
        let mut state = self.lock();
        let before = stored_fields(&state.file);
        let before_stored = state.stored.clone();
        let view = self.save_locked(&mut state, |next| {
            *next = AppearancePreferences::default();
            Ok(&FIELDS)
        })?;
        // Compared as stored, absence included: a value this build reads as a
        // default is still a change when Restore rewrites it. The format
        // version alone is no change the user made.
        let written = stored_fields(&state.file);
        if matches!(before_stored, Stored::Unreadable)
            || before.iter().zip(&written).all(|(old, new)| old.0 == VERSION_KEY || old == new)
        {
            return Ok(PreferencesReset { view, undo: None });
        }
        let id = Uuid::new_v4();
        let after = state.revision;
        state.undo.push((id, before_stored, after));
        if state.undo.len() > KEPT_UNDO {
            state.undo.remove(0);
        }
        let undo = Some(UndoToken {
            id,
            store: UndoStore::Preferences,
            entity: "preferences".to_owned(),
            after_version: after,
        });
        drop(state);
        Ok(PreferencesReset { view, undo })
    }

    /// Undo (063 FR-029): under the store's one lock, while no save from any
    /// window has moved the revision since the action, write back the file's
    /// text exactly as it was stored before the action (no file: removed);
    /// returns the preferences in effect.
    ///
    /// # Errors
    /// `Conflict` for a token that is unknown, used or stale, with nothing
    /// written; `PersistenceFailure` when the file can't be written, which
    /// leaves the file and memory as they were and keeps the token.
    pub fn undo(&self, token: &UndoToken) -> Result<PreferencesView, LibraryError> {
        let refused =
            || LibraryError::Conflict { id: token.id, current: 0, successors: Vec::new() };
        let mut state = self.lock();
        let at = state.undo.iter().position(|(id, _, _)| *id == token.id).ok_or_else(refused)?;
        let (kept, before, after) = state.undo.remove(at);
        if token.store != UndoStore::Preferences
            || after != token.after_version
            || state.revision != after
        {
            return Err(refused());
        }
        let (file, written) = match &before {
            Stored::Bytes(bytes) => (parse_object(bytes), self.write(bytes)),
            Stored::Absent => (Map::new(), self.remove()),
            Stored::Unreadable => return Err(refused()),
        };
        if let Err(error) = written {
            state.undo.push((kept, before, after));
            return Err(error);
        }
        let mut view = decode(&file);
        // The fallbacks are those of the session's start (module docs).
        view.fallbacks.clone_from(&state.view.fallbacks);
        state.file = file;
        state.stored = before;
        state.revision += 1;
        view.revision = state.revision;
        state.view = view.clone();
        drop(state);
        Ok(view)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic mid-change leaves the last value both memory and file agree on.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Under one lock, `edit` the preferences in effect, write the fields it
    /// names into the file, keeping its other keys, and make the edited
    /// preferences the ones in effect. Overlapping saves therefore apply one
    /// after the other, each to the result of the last.
    fn save(
        &self,
        edit: impl FnOnce(
            &mut AppearancePreferences,
        ) -> Result<&'static [PreferenceField], LibraryError>,
    ) -> Result<PreferencesView, LibraryError> {
        let mut state = self.lock();
        self.save_locked(&mut state, edit)
    }

    /// [`Self::save`] under a lock the caller holds; moves the revision.
    fn save_locked(
        &self,
        state: &mut State,
        edit: impl FnOnce(
            &mut AppearancePreferences,
        ) -> Result<&'static [PreferenceField], LibraryError>,
    ) -> Result<PreferencesView, LibraryError> {
        let mut preferences = state.view.preferences;
        let fields = edit(&mut preferences)?;
        let mut file = state.file.clone();
        for &field in fields {
            // Deep merge onto the stored value (063 FR-029): a newer build's
            // members of a structured preference stay.
            let mut value = stored_value(preferences, field);
            if let Some(old) = file.get(field.key()) {
                persistence_library::keep_unknown(old, &mut value);
            }
            file.insert(field.key().to_owned(), value);
        }
        let version = file.get(VERSION_KEY).and_then(Value::as_u64).unwrap_or(0).max(VERSION);
        file.insert(VERSION_KEY.to_owned(), version.into());
        // The one pass-through rule (063 FR-029): the save patches the file's
        // text, so every key and value it leaves alone keeps its bytes.
        let object = Value::Object(file.clone());
        let text = match &state.stored {
            Stored::Bytes(bytes) => match std::str::from_utf8(bytes) {
                Ok(stored) => persistence_library::patch_text(stored, &object),
                Err(_) => object.to_string(),
            },
            Stored::Absent | Stored::Unreadable => serde_json::to_string_pretty(&object)
                .expect("appearance preferences serialize to JSON"),
        };
        self.write(text.as_bytes())?;
        state.file = file;
        state.stored = Stored::Bytes(text.into_bytes());
        state.view.preferences = preferences;
        state.revision += 1;
        state.view.revision = state.revision;
        Ok(state.view.clone())
    }

    /// Replace the file in one rename, so a crash leaves the old or the new
    /// one, then make the rename durable on Unix by syncing the directory.
    /// Remove the file: an Undo back to "no file", which reads as the defaults.
    fn remove(&self) -> Result<(), LibraryError> {
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(LibraryError::PersistenceFailure(format!(
                    "cannot save preferences {}: {error}",
                    self.path.display()
                )))
            }
            _ => Ok(()),
        }
    }

    fn write(&self, text: &[u8]) -> Result<(), LibraryError> {
        let failed = |error: io::Error| {
            LibraryError::PersistenceFailure(format!(
                "cannot save preferences {}: {error}",
                self.path.display()
            ))
        };
        let dir = self.path.parent().filter(|dir| !dir.as_os_str().is_empty());
        let dir = dir.unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir).map_err(failed)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
        temp.write_all(text).map_err(failed)?;
        temp.as_file().sync_all().map_err(failed)?;
        temp.persist(&self.path).map_err(|error| failed(error.error))?;
        // The new file is already the one every read sees, so a failed sync
        // is no failed save: it only leaves the rename's durability to the OS.
        #[cfg(unix)]
        if let Err(error) = fs::File::open(dir).and_then(|dir| dir.sync_all()) {
            tracing::warn!(dir = %dir.display(), %error, "preferences directory not synced");
        }
        Ok(())
    }
}

/// Apply `change` to `preferences`; the preference it changed is the one to save.
fn apply(
    change: PreferenceChange,
    preferences: &mut AppearancePreferences,
) -> Result<&'static [PreferenceField], LibraryError> {
    Ok(match change {
        PreferenceChange::Theme { choice } => {
            preferences.theme = choice;
            &[PreferenceField::Theme]
        }
        PreferenceChange::SystemThemes { themes } => {
            require_schemes(themes)?;
            preferences.system_themes = themes;
            &[PreferenceField::SystemThemes]
        }
        PreferenceChange::Language { language } => {
            preferences.language = language;
            &[PreferenceField::Language]
        }
        PreferenceChange::SingleKeyShortcuts { enabled } => {
            preferences.single_key_shortcuts = enabled;
            &[PreferenceField::SingleKeyShortcuts]
        }
        PreferenceChange::AutomaticUpdateChecks { enabled } => {
            preferences.automatic_update_checks = enabled;
            &[PreferenceField::AutomaticUpdateChecks]
        }
        PreferenceChange::ReleaseCandidates { enabled } => {
            preferences.release_candidates = enabled;
            &[PreferenceField::ReleaseCandidates]
        }
    })
}

/// Every preference, in the file's order.
const FIELDS: [PreferenceField; 6] = [
    PreferenceField::Theme,
    PreferenceField::SystemThemes,
    PreferenceField::Language,
    PreferenceField::SingleKeyShortcuts,
    PreferenceField::AutomaticUpdateChecks,
    PreferenceField::ReleaseCandidates,
];

/// `field` of `preferences` as the file stores it.
fn stored_value(preferences: AppearancePreferences, field: PreferenceField) -> Value {
    let value = match field {
        PreferenceField::Theme => serde_json::to_value(preferences.theme),
        PreferenceField::SystemThemes => serde_json::to_value(preferences.system_themes),
        PreferenceField::Language => serde_json::to_value(preferences.language),
        PreferenceField::SingleKeyShortcuts => Ok(preferences.single_key_shortcuts.into()),
        PreferenceField::AutomaticUpdateChecks => Ok(preferences.automatic_update_checks.into()),
        PreferenceField::ReleaseCandidates => Ok(preferences.release_candidates.into()),
    };
    value.expect("appearance preferences serialize to JSON")
}

fn require_schemes(themes: SystemThemes) -> Result<(), LibraryError> {
    for scheme in [ThemeScheme::Dark, ThemeScheme::Light] {
        let theme = themes.get(scheme);
        if theme.scheme() != scheme {
            return Err(LibraryError::InvalidInput(format!(
                "Match system's {scheme:?} theme can't be {}, a {:?} theme",
                theme.as_str(),
                theme.scheme()
            )));
        }
    }
    Ok(())
}

/// The preferences in `path` and the file's object; an unreadable file is
/// an empty object, which the next save replaces.
/// Every key Restore defaults rewrites, as stored (`None`: absent).
fn stored_fields(file: &Map<String, Value>) -> Vec<(String, Option<Value>)> {
    FIELDS
        .iter()
        .map(|field| field.key())
        .chain([VERSION_KEY])
        .map(|key| (key.to_owned(), file.get(key).cloned()))
        .collect()
}

fn read(path: &Path) -> (PreferencesView, Map<String, Value>, Stored) {
    let unreadable = || PreferencesView {
        preferences: AppearancePreferences::default(),
        fallbacks: vec![PreferenceFallback {
            field: None,
            stored: None,
            reason: FallbackReason::Unreadable,
        }],
        revision: 0,
    };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (PreferencesView::default(), Map::new(), Stored::Absent)
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "preferences file unreadable");
            return (unreadable(), Map::new(), Stored::Unreadable);
        }
    };
    // Bytes that aren't a JSON object are kept as read, so the Undo of the
    // save that replaces them restores them.
    let parsed = std::str::from_utf8(&bytes).ok().and_then(|text| serde_json::from_str(text).ok());
    let Some(Value::Object(object)) = parsed else {
        return (unreadable(), Map::new(), Stored::Bytes(bytes));
    };
    (decode(&object), object, Stored::Bytes(bytes))
}

/// The object stored bytes hold; any other bytes are an empty object.
fn parse_object(bytes: &[u8]) -> Map<String, Value> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(object)) => object,
        _ => Map::new(),
    }
}

/// The preferences `stored` holds, with a fallback for each value this build doesn't know.
fn decode(stored: &Map<String, Value>) -> PreferencesView {
    let mut fallbacks = Vec::new();
    let mut preferences = AppearancePreferences::default();
    if let Some(theme) = known(stored, PreferenceField::Theme, &mut fallbacks) {
        preferences.theme = theme;
    }
    match stored.get(PreferenceField::SystemThemes.key()) {
        None => {}
        Some(Value::Object(pair)) => {
            preferences.system_themes = SystemThemes {
                dark: slot(pair, ThemeScheme::Dark, &mut fallbacks),
                light: slot(pair, ThemeScheme::Light, &mut fallbacks),
            };
        }
        Some(other) => {
            fallbacks.push(fallback(PreferenceField::SystemThemes, other, FallbackReason::Unknown));
        }
    }
    if let Some(language) = known(stored, PreferenceField::Language, &mut fallbacks) {
        preferences.language = language;
    }
    if let Some(enabled) = known(stored, PreferenceField::SingleKeyShortcuts, &mut fallbacks) {
        preferences.single_key_shortcuts = enabled;
    }
    if let Some(enabled) = known(stored, PreferenceField::AutomaticUpdateChecks, &mut fallbacks) {
        preferences.automatic_update_checks = enabled;
    }
    if let Some(enabled) = known(stored, PreferenceField::ReleaseCandidates, &mut fallbacks) {
        preferences.release_candidates = enabled;
    }
    PreferencesView { preferences, fallbacks, revision: 0 }
}

/// The stored `field`, when present and known.
fn known<T: DeserializeOwned>(
    stored: &Map<String, Value>,
    field: PreferenceField,
    fallbacks: &mut Vec<PreferenceFallback>,
) -> Option<T> {
    let value = stored.get(field.key())?;
    T::deserialize(value)
        .inspect_err(|_| fallbacks.push(fallback(field, value, FallbackReason::Unknown)))
        .ok()
}

/// The stored Match system theme for `scheme`, or the default one.
fn slot(
    pair: &Map<String, Value>,
    scheme: ThemeScheme,
    fallbacks: &mut Vec<PreferenceFallback>,
) -> ThemeId {
    let default = SystemThemes::default().get(scheme);
    let key = match scheme {
        ThemeScheme::Dark => "dark",
        ThemeScheme::Light => "light",
    };
    let Some(value) = pair.get(key) else { return default };
    let reason = match ThemeId::deserialize(value) {
        Ok(theme) if theme.scheme() == scheme => return theme,
        Ok(_) => FallbackReason::WrongScheme,
        Err(_) => FallbackReason::Unknown,
    };
    fallbacks.push(fallback(PreferenceField::SystemThemes, value, reason));
    default
}

fn fallback(field: PreferenceField, stored: &Value, reason: FallbackReason) -> PreferenceFallback {
    PreferenceFallback { field: Some(field), stored: Some(stored.to_string()), reason }
}
