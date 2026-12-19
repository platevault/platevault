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
    /// Moves with every save, from any window (063 FR-029): an Undo applies
    /// only while it is still the revision its action left.
    revision: u64,
    /// Issued, unused Undo entries: every key the action rewrote as it was
    /// stored (`None`: absent), and the revision it left. Memory only, so a
    /// restart refuses every older token.
    undo: Vec<(Uuid, Vec<(String, Option<Value>)>, u64)>,
}

impl PreferenceStore {
    /// Read the store at `path`.
    #[must_use]
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let (view, file) = read(&path);
        for fallback in &view.fallbacks {
            tracing::warn!(
                path = %path.display(),
                field = ?fallback.field,
                stored = ?fallback.stored,
                reason = ?fallback.reason,
                "stored preference read as its default"
            );
        }
        Self { path, state: Mutex::new(State { view, file, revision: 0, undo: Vec::new() }) }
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
        let view = self.save_locked(&mut state, |next| {
            *next = AppearancePreferences::default();
            Ok(&FIELDS)
        })?;
        // Compared as stored, absence included: a value this build reads as a
        // default is still a change when Restore rewrites it. The format
        // version alone is no change the user made.
        let written = stored_fields(&state.file);
        if before.iter().zip(&written).all(|(old, new)| old.0 == VERSION_KEY || old == new) {
            return Ok(PreferencesReset { view, undo: None });
        }
        let id = Uuid::new_v4();
        let after = state.revision;
        state.undo.push((id, before, after));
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
    /// window has moved the revision since the action, write back every key
    /// the action rewrote exactly as it was stored (a value this build does
    /// not know, or no key at all, included) in one file write; returns the
    /// preferences in effect.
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
        let mut file = state.file.clone();
        for (key, value) in &before {
            match value {
                Some(value) => file.insert(key.clone(), value.clone()),
                None => file.remove(key),
            };
        }
        if let Err(error) = self.write(&file) {
            state.undo.push((kept, before, after));
            return Err(error);
        }
        let mut view = decode(&file);
        // The fallbacks are those of the session's start (module docs).
        view.fallbacks.clone_from(&state.view.fallbacks);
        state.file = file;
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
        self.write(&file)?;
        state.file = file;
        state.view.preferences = preferences;
        state.revision += 1;
        state.view.revision = state.revision;
        Ok(state.view.clone())
    }

    /// Replace the file in one rename, so a crash leaves the old or the new
    /// one, then make the rename durable on Unix by syncing the directory.
    fn write(&self, file: &Map<String, Value>) -> Result<(), LibraryError> {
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
        let text = serde_json::to_vec_pretty(file).map_err(io::Error::from).map_err(failed)?;
        temp.write_all(&text).map_err(failed)?;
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

fn read(path: &Path) -> (PreferencesView, Map<String, Value>) {
    let unreadable = || {
        let view = PreferencesView {
            preferences: AppearancePreferences::default(),
            fallbacks: vec![PreferenceFallback {
                field: None,
                stored: None,
                reason: FallbackReason::Unreadable,
            }],
            revision: 0,
        };
        (view, Map::new())
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (PreferencesView::default(), Map::new())
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "preferences file unreadable");
            return unreadable();
        }
    };
    let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&text) else {
        return unreadable();
    };
    (decode(&stored), stored)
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
