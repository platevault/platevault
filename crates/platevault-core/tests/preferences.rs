// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The per-user appearance preference store (spec 064 LIB-FR-21, LIB-AC-45;
//! D-W166) over a real file: each change survives a restart, Restore
//! defaults resets every preference, an unknown stored value reads as its
//! default with a recorded reason, and the store writes nothing but its own
//! file.

use std::fs;
use std::path::Path;

use platevault_core::preferences::{PreferenceStore, PREFERENCES_FILE, VERSION, VERSION_KEY};
use platevault_core::*;
use serde_json::json;

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// LIB-AC-45: a first start reads the defaults and writes nothing; each
/// change applies at once, writes only the store's file and is in effect
/// after a restart.
#[test]
fn changes_survive_a_restart_and_touch_only_the_store() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("config");
    let path = dir.join(PREFERENCES_FILE);
    let store = PreferenceStore::open(&path);
    assert_eq!(store.view(), PreferencesView::default());
    assert!(!dir.exists(), "reading writes nothing");

    let themes = SystemThemes { dark: ThemeId::Nord, light: ThemeId::GruvboxLight };
    for change in [
        PreferenceChange::Theme { choice: ThemeChoice::System },
        PreferenceChange::SystemThemes { themes },
        PreferenceChange::Language { language: Language::PtBr },
        PreferenceChange::SingleKeyShortcuts { enabled: false },
        PreferenceChange::AutomaticUpdateChecks { enabled: false },
        PreferenceChange::ReleaseCandidates { enabled: true },
    ] {
        store.change(change).unwrap();
    }
    let expected = AppearancePreferences {
        theme: ThemeChoice::System,
        system_themes: themes,
        language: Language::PtBr,
        single_key_shortcuts: false,
        automatic_update_checks: false,
        release_candidates: true,
    };
    assert_eq!(store.view().preferences, expected);
    assert_eq!(entries(&dir), [PREFERENCES_FILE], "only the store's file, no leftovers");
    drop(store);

    let reopened = PreferenceStore::open(&path);
    assert_eq!(
        reopened.view(),
        PreferencesView { preferences: expected, fallbacks: vec![], revision: 0 }
    );
    let fixed = PreferenceChange::Theme { choice: ThemeChoice::Fixed { theme: ThemeId::RosePine } };
    let view = reopened.change(fixed).unwrap();
    assert_eq!(view.preferences.theme, ThemeChoice::Fixed { theme: ThemeId::RosePine });
    assert_eq!(view.preferences.system_themes, themes, "the pair is kept for Match system");
}

/// LIB-FR-21: Restore defaults returns `platevault-dark`, the default pair,
/// English (UK) and shortcuts on, and that too survives a restart.
#[test]
fn restore_defaults_resets_every_preference() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let store = PreferenceStore::open(&path);
    store.change(PreferenceChange::Theme { choice: ThemeChoice::System }).unwrap();
    let themes = SystemThemes { dark: ThemeId::Dracula, light: ThemeId::SolarizedLight };
    store.change(PreferenceChange::SystemThemes { themes }).unwrap();
    store.change(PreferenceChange::Language { language: Language::PtBr }).unwrap();
    store.change(PreferenceChange::SingleKeyShortcuts { enabled: false }).unwrap();
    store.change(PreferenceChange::AutomaticUpdateChecks { enabled: false }).unwrap();
    store.change(PreferenceChange::ReleaseCandidates { enabled: true }).unwrap();

    let view = store.restore_defaults().unwrap();
    assert_eq!(view.preferences, AppearancePreferences::default());
    assert_eq!(
        view.preferences,
        AppearancePreferences {
            theme: ThemeChoice::Fixed { theme: ThemeId::PlatevaultDark },
            system_themes: SystemThemes {
                dark: ThemeId::PlatevaultDark,
                light: ThemeId::PlatevaultLight
            },
            language: Language::EnGb,
            single_key_shortcuts: true,
            automatic_update_checks: true,
            release_candidates: false,
        }
    );
    drop(store);
    assert_eq!(PreferenceStore::open(&path).view().preferences, AppearancePreferences::default());
}

/// r5 finding 3: Restore defaults is a deep merge onto the stored file: a
/// newer build's member of a structured preference is still there right
/// after Restore, and after its Undo.
#[test]
fn restore_defaults_keeps_unknown_nested_members() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let seeded = json!({
        "systemThemes": {"dark": "nord", "light": "solarized-light", "futureSlot": "x"},
    });
    fs::write(&path, seeded.to_string()).unwrap();
    let store = PreferenceStore::open(&path);
    let reset = store.restore_defaults_undoable().unwrap();
    let read = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
    };
    let restored = read();
    assert_eq!(restored["systemThemes"]["futureSlot"], "x", "{restored}");
    assert_eq!(restored["systemThemes"]["dark"], "platevault-dark");
    store.undo(&reset.undo.unwrap()).unwrap();
    assert_eq!(read()["systemThemes"], seeded["systemThemes"]);
}

/// r4 finding 1: Restore defaults keeps every key it rewrote as stored, a
/// value this build doesn't know and an absent key included, and its Undo
/// writes them back exactly; a value read as its default is still a change.
#[test]
fn restore_defaults_undo_keeps_unknown_and_absent_stored_values() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let seeded = json!({
        VERSION_KEY: 2,
        "theme": {"mode": "fixed", "theme": "newer-theme"},
        "singleKeyShortcuts": false,
        "newerKey": [1, 2],
    });
    fs::write(&path, seeded.to_string()).unwrap();
    let store = PreferenceStore::open(&path);
    let reset = store.restore_defaults_undoable().unwrap();
    store.undo(&reset.undo.unwrap()).unwrap();
    let stored: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(stored, seeded, "every key as it was, the absent ones still absent");

    // Only the unknown theme differs from the defaults: still a change, with an Undo.
    let only = json!({"theme": {"mode": "fixed", "theme": "newer-theme"}});
    fs::write(&path, only.to_string()).unwrap();
    let store = PreferenceStore::open(&path);
    let reset = store.restore_defaults_undoable().unwrap();
    store.undo(&reset.undo.expect("an unknown value is a change")).unwrap();
    let stored: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(stored, only);
}

/// Restore defaults' Undo (063 FR-029, r3 finding 1): every preference it
/// replaced comes back in one write, but only while no save from any window
/// has moved the store since; a failed write changes nothing and keeps the
/// token; a used token, or one from before a restart, is refused.
#[test]
fn restore_defaults_undo_is_all_or_nothing_and_refused_once_stale() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("store");
    let path = dir.join(PREFERENCES_FILE);
    let store = PreferenceStore::open(&path);
    store
        .change(PreferenceChange::Theme {
            choice: ThemeChoice::Fixed { theme: ThemeId::PlatevaultLight },
        })
        .unwrap();
    store.change(PreferenceChange::SingleKeyShortcuts { enabled: false }).unwrap();
    let chosen = store.view().preferences;
    let conflict = |result: Result<PreferencesView, LibraryError>| {
        assert_eq!(result.unwrap_err().code(), LibraryErrorCode::Conflict);
    };

    // Clean Undo, then double Undo.
    let reset = store.restore_defaults_undoable().unwrap();
    assert_eq!(reset.view.preferences, AppearancePreferences::default());
    let token = reset.undo.unwrap();
    assert_eq!(store.undo(&token).unwrap().preferences, chosen);
    assert_eq!(PreferenceStore::open(&path).view().preferences, chosen);
    conflict(store.undo(&token));

    // Stale: window B saved System after A restored defaults; A's Undo keeps System.
    let token = store.restore_defaults_undoable().unwrap().undo.unwrap();
    store.change(PreferenceChange::Theme { choice: ThemeChoice::System }).unwrap();
    conflict(store.undo(&token));
    assert_eq!(store.view().preferences.theme, ThemeChoice::System);
    assert_eq!(PreferenceStore::open(&path).view().preferences.theme, ThemeChoice::System);

    // Failure mid-restore: the file can't be written; nothing changes and the token stays good.
    store
        .change(PreferenceChange::Theme { choice: ThemeChoice::Fixed { theme: ThemeId::Nord } })
        .unwrap();
    let before = store.view().preferences;
    let token = store.restore_defaults_undoable().unwrap().undo.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let failed = store.undo(&token).unwrap_err();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(failed.code(), LibraryErrorCode::PersistenceFailure);
        assert_eq!(store.view().preferences, AppearancePreferences::default());
        assert_eq!(
            PreferenceStore::open(&path).view().preferences,
            AppearancePreferences::default()
        );
    }
    assert_eq!(store.undo(&token).unwrap().preferences, before);

    // After a restart no older token is known.
    let token = store.restore_defaults_undoable().unwrap().undo.unwrap();
    drop(store);
    conflict(PreferenceStore::open(&path).undo(&token));
    assert_eq!(PreferenceStore::open(&path).view().preferences, AppearancePreferences::default());
}

/// An unknown stored value reads as its default with the reason recorded;
/// the others keep their stored values, and the file is left as it was
/// until a preference is next changed.
#[test]
fn unknown_stored_values_fall_back_with_a_reason() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let stored = json!({
        "theme": { "mode": "fixed", "theme": "neon" },
        "systemThemes": { "dark": "catppuccin-latte", "light": "tokyo-night-day" },
        "language": "fr-FR",
        "singleKeyShortcuts": false,
    })
    .to_string();
    fs::write(&path, &stored).unwrap();

    let store = PreferenceStore::open(&path);
    let view = store.view();
    assert_eq!(
        view.preferences,
        AppearancePreferences { single_key_shortcuts: false, ..AppearancePreferences::default() },
        "a known value is kept"
    );
    let reasons: Vec<_> = view
        .fallbacks
        .iter()
        .map(|fallback| (fallback.field, fallback.stored.as_deref(), fallback.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            (
                Some(PreferenceField::Theme),
                Some(r#"{"mode":"fixed","theme":"neon"}"#),
                FallbackReason::Unknown
            ),
            (
                Some(PreferenceField::SystemThemes),
                Some(r#""catppuccin-latte""#),
                FallbackReason::WrongScheme
            ),
            (
                Some(PreferenceField::SystemThemes),
                Some(r#""tokyo-night-day""#),
                FallbackReason::Unknown
            ),
            (Some(PreferenceField::Language), Some(r#""fr-FR""#), FallbackReason::Unknown),
        ]
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), stored, "reading repairs nothing");

    // Saving the language rewrites only the language: the values read as
    // defaults stay in the file, so a later start falls back again.
    store.change(PreferenceChange::Language { language: Language::PtBr }).unwrap();
    assert_eq!(store.view().fallbacks, view.fallbacks, "the start's record stays listed");
    drop(store);
    let reopened = PreferenceStore::open(&path).view();
    let fields: Vec<_> = reopened.fallbacks.iter().map(|fallback| fallback.field).collect();
    assert_eq!(
        fields,
        [
            Some(PreferenceField::Theme),
            Some(PreferenceField::SystemThemes),
            Some(PreferenceField::SystemThemes)
        ]
    );
    assert_eq!(
        reopened.preferences,
        AppearancePreferences {
            language: Language::PtBr,
            single_key_shortcuts: false,
            ..AppearancePreferences::default()
        }
    );

    // Changing the fallen-back preference replaces its stored value.
    let store = PreferenceStore::open(&path);
    store.change(PreferenceChange::Theme { choice: ThemeChoice::System }).unwrap();
    store.change(PreferenceChange::SystemThemes { themes: SystemThemes::default() }).unwrap();
    drop(store);
    let view = PreferenceStore::open(&path).view();
    assert!(view.fallbacks.is_empty(), "{view:?}");
}

/// A save writes the format version, and a fresh file starts at this
/// build's [`VERSION`].
#[test]
fn a_save_writes_the_format_version() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let store = PreferenceStore::open(&path);
    store.change(PreferenceChange::Language { language: Language::PtBr }).unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(file, json!({ VERSION_KEY: VERSION, "language": "pt-BR" }));

    store.restore_defaults().unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        file,
        json!({
            VERSION_KEY: VERSION,
            "theme": { "mode": "fixed", "theme": "platevault-dark" },
            "systemThemes": { "dark": "platevault-dark", "light": "platevault-light" },
            "language": "en-GB",
            "singleKeyShortcuts": true,
            "automaticUpdateChecks": true,
            "releaseCandidates": false,
        })
    );
}

/// A newer build's file keeps its version and its keys when this build
/// saves, Restore defaults included, and this build reads what it knows.
#[test]
fn a_newer_builds_keys_and_version_survive_a_save() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let newer = json!({
        VERSION_KEY: VERSION + 1,
        "theme": { "mode": "fixed", "theme": "aurora" },
        "language": "pt-BR",
        "density": "compact",
        "sidebar": { "collapsed": true },
    });
    fs::write(&path, newer.to_string()).unwrap();

    let store = PreferenceStore::open(&path);
    assert_eq!(store.view().preferences.language, Language::PtBr, "a known value of any version");
    store.change(PreferenceChange::SingleKeyShortcuts { enabled: false }).unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let mut expected = newer;
    expected["singleKeyShortcuts"] = json!(false);
    assert_eq!(file, expected, "only the changed preference is rewritten");

    store.restore_defaults().unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(file[VERSION_KEY], VERSION + 1, "a save never lowers the version");
    assert_eq!(file["density"], "compact");
    assert_eq!(file["sidebar"], json!({ "collapsed": true }));
    assert_eq!(file["theme"], json!({ "mode": "fixed", "theme": "platevault-dark" }));
}

/// A file that isn't a JSON object reads as the defaults, recorded as
/// unreadable; a missing preference is no fallback.
#[test]
fn an_unreadable_file_reads_as_the_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    fs::write(&path, "theme = nord").unwrap();
    assert_eq!(
        PreferenceStore::open(&path).view(),
        PreferencesView {
            preferences: AppearancePreferences::default(),
            fallbacks: vec![PreferenceFallback {
                field: None,
                stored: None,
                reason: FallbackReason::Unreadable
            }],
            revision: 0,
        }
    );

    fs::write(&path, r#"{"language":"pt-BR"}"#).unwrap();
    let view = PreferenceStore::open(&path).view();
    assert!(view.fallbacks.is_empty(), "{view:?}");
    assert_eq!(view.preferences.language, Language::PtBr);
}

/// Changes to different preferences from two threads at once both apply:
/// neither is lost in memory or in the file. Each round starts both
/// changes together on a fresh store, so many interleavings are tried.
#[test]
fn overlapping_changes_to_different_preferences_all_apply() {
    let expected = AppearancePreferences {
        language: Language::PtBr,
        single_key_shortcuts: false,
        ..AppearancePreferences::default()
    };
    for round in 0..200 {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(PREFERENCES_FILE);
        let store = PreferenceStore::open(&path);
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                store.change(PreferenceChange::Language { language: Language::PtBr }).unwrap();
            });
            scope.spawn(|| {
                start.wait();
                store.change(PreferenceChange::SingleKeyShortcuts { enabled: false }).unwrap();
            });
        });
        assert_eq!(store.view().preferences, expected, "in memory, round {round}");
        drop(store);
        let reopened = PreferenceStore::open(&path).view().preferences;
        assert_eq!(reopened, expected, "in the file, round {round}");
    }
}

/// A Match system pair needs a dark theme for dark and a light one for
/// light; a refused pair changes nothing.
#[test]
fn a_pair_of_the_wrong_schemes_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let store = PreferenceStore::open(&path);
    let swapped = SystemThemes { dark: ThemeId::CatppuccinLatte, light: ThemeId::Nord };
    let refused = store.change(PreferenceChange::SystemThemes { themes: swapped }).unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused:?}");
    assert_eq!(store.view(), PreferencesView::default());
    assert!(!path.exists(), "nothing was written");
}

/// The store's themes and languages are the frontend's: the theme registry
/// with each theme's scheme, and the message catalogues' locales.
#[test]
fn themes_and_languages_match_the_frontend() {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop-ui");
    let registry = fs::read_to_string(ui.join("src/app/themes.ts")).unwrap();
    let quoted = |line: &str, key: &str| -> String {
        let start = line.find(&format!("{key}: \"")).unwrap() + key.len() + 3;
        line[start..].split('"').next().unwrap().to_owned()
    };
    let frontend: Vec<(String, String)> = registry
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("{ id: \""))
        .map(|line| (quoted(line, "id"), quoted(line, "scheme")))
        .collect();
    let store: Vec<(String, String)> = ThemeId::ALL
        .iter()
        .map(|theme| {
            let scheme = match theme.scheme() {
                ThemeScheme::Dark => "dark",
                ThemeScheme::Light => "light",
            };
            (theme.as_str().to_owned(), scheme.to_owned())
        })
        .collect();
    assert_eq!(store, frontend);

    let inlang = fs::read_to_string(ui.join("project.inlang/settings.json")).unwrap();
    let inlang: serde_json::Value = serde_json::from_str(&inlang).unwrap();
    let languages: Vec<&str> = Language::ALL.iter().map(|language| language.as_str()).collect();
    assert_eq!(inlang["locales"], json!(languages));
    assert_eq!(inlang["baseLocale"], Language::default().as_str());
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    /// r7 F4 (PR #2428 r8): the file's text is patched, never reformatted. A
    /// change keeps every untouched key's bytes, a newer build's number
    /// spelling included, and Restore defaults' Undo writes the file back
    /// byte for byte.
    #[test]
    fn saves_and_undo_pass_the_file_bytes_through(
        number in proptest::sample::select(&["1.2300e2", "123.0", "1E2", "-0.0", "0.10"][..]),
        key in "zz[a-z]{1,5}",
        pretty in proptest::prelude::any::<bool>(),
    ) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(PREFERENCES_FILE);
        let sep = if pretty { ",\n  " } else { "," };
        let future = format!("\"{key}\":   {{\"v\": {number}, \"w\" : [ 1 ,2 ]}}");
        let slot = format!("\"futureSlot\" :  {number}");
        let text = format!(
            "{{\n  \"theme\": {{\"mode\": \"system\"}}{sep}\"systemThemes\": {{\"dark\": \"nord\", \"light\": \"solarized-light\", {slot}}}{sep}{future}\n}}\n"
        );
        fs::write(&path, &text).unwrap();
        let store = PreferenceStore::open(&path);
        store
            .change(PreferenceChange::SingleKeyShortcuts { enabled: false })
            .unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        proptest::prop_assert!(saved.contains(&future), "{saved}");
        proptest::prop_assert!(saved.contains(&slot), "{saved}");
        let reset = store.restore_defaults_undoable().unwrap();
        store.undo(&reset.undo.unwrap()).unwrap();
        proptest::prop_assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    }
}

/// r8 break-it: a file that isn't UTF-8 is kept as read, and the Undo of the
/// Restore that replaced it writes its bytes back.
#[test]
fn restore_defaults_undo_restores_bytes_that_are_not_utf8() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(PREFERENCES_FILE);
    let bytes = b"{\"theme\":\"dark\",\"x\":\"\xE9\"}".to_vec();
    fs::write(&path, &bytes).unwrap();
    let store = PreferenceStore::open(&path);
    let reset = store.restore_defaults_undoable().unwrap();
    assert_ne!(fs::read(&path).unwrap(), bytes);
    store.undo(&reset.undo.unwrap()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
}
