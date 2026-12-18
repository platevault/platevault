/**
 * Settings › Appearance (LIB-FR-21, D-W143, D-W166): the mode first, then
 * that mode's themes (Match system: one dark and one light theme, which
 * follow the OS live), and the language. Each choice applies at once and
 * persists in PlateVault's per-user settings store (`app/preferences.ts`);
 * a save the store refuses says so in a toast and the choice applies until
 * restart. Restore defaults runs at once, with Undo, and resets the theme, the pair,
 * the language and the single-key shortcut preference, whose switch sits
 * under Keyboard here as in Settings › Help (LIB-AC-45, J40 S9). The app has one
 * density, so there is no density control.
 */
import { getPreferences, restoreDefaultPreferences, setLocale, setSingleKeyShortcuts, setSystemThemes, setTheme, useMessages, usePreferences } from "@/app/preferences"
import { SingleKeyShortcutsField } from "@/app/shortcuts"
import { DEFAULT_SYSTEM_THEMES, DEFAULT_THEME } from "@/app/themes"
import { ActionButton } from "@/components/app/actions"
import { reversible } from "@/components/app/reversible"
import { SettingsRow, SettingsSection } from "@/components/app/settings"
import { ThemePicker } from "@/components/app/theme-picker"
import { SettingsPage } from "@/components/templates/settings-page"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { LanguageField } from "./language-field"

export function AppearancePage() {
  const m = useMessages()
  const { theme, systemThemes, locale, singleKeyShortcuts } = usePreferences()
  const atDefaults =
    theme === DEFAULT_THEME && systemThemes.dark === DEFAULT_SYSTEM_THEMES.dark && systemThemes.light === DEFAULT_SYSTEM_THEMES.light && locale === DEFAULT_LOCALE && singleKeyShortcuts
  const label = m.settings_restore_defaults()
  return (
    <SettingsPage title={m.settings_appearance()}>
      <SettingsSection
        title={m.settings_group_general()}
        actions={
          <ActionButton
            action={reversible(
              { id: "restore-appearance-defaults", label, unavailable: atDefaults ? { action: label, reason: m.settings_at_defaults(), blockers: [] } : undefined },
              async () => {
                const before = getPreferences()
                restoreDefaultPreferences()
                return { ok: true as const, data: before }
              },
              {
                message: m.appearance_restored_notice(),
                // The preferences are local and applied at once, so there is nothing to re-read.
                reread: async () => {},
                run: (before) => {
                  // Only what Restore changed and nothing has changed since: a choice made after Restore stays.
                  const now = getPreferences()
                  const samePair = (a: typeof before.systemThemes, b: typeof before.systemThemes) => a.dark === b.dark && a.light === b.light
                  if (before.theme !== DEFAULT_THEME && now.theme === DEFAULT_THEME) setTheme(before.theme)
                  if (!samePair(before.systemThemes, DEFAULT_SYSTEM_THEMES) && samePair(now.systemThemes, DEFAULT_SYSTEM_THEMES)) setSystemThemes(before.systemThemes)
                  if (before.locale !== DEFAULT_LOCALE && now.locale === DEFAULT_LOCALE) setLocale(before.locale)
                  if (!before.singleKeyShortcuts && now.singleKeyShortcuts) setSingleKeyShortcuts(false)
                },
              },
            )}
          />
        }
      >
        <SettingsRow label={m.shell_theme()} tip={m.settings_tip_theme()}>
          <ThemePicker />
        </SettingsRow>
        <LanguageField />
      </SettingsSection>
      <SettingsSection title={m.settings_group_keyboard()}>
        <SingleKeyShortcutsField tip={m.settings_tip_single_key()} />
      </SettingsSection>
    </SettingsPage>
  )
}
