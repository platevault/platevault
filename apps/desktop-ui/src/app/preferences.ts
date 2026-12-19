/**
 * Shell preferences: theme (a registry theme or "system"), the light and
 * dark themes "system" switches between, language, and whether single-key
 * shortcuts are on (WCAG 2.1.4). Each applies at once and persists in
 * PlateVault's per-user settings store, outside every library (LIB-FR-21,
 * D-W166), through the library IPC. The store is the only copy. A save that
 * fails says so in a toast, and the choice applies until PlateVault restarts.
 *
 * The shell hands each webview the stored preferences before its page loads
 * (`window.__PLATEVAULT_PREFERENCES__`, `commands/appearance.rs`), so this
 * module reads them synchronously and the first frame paints with them.
 * Outside the desktop shell there is no store: a change applies for the
 * session only.
 *
 * The resolved theme is applied to the document root: `data-theme` selects
 * the theme's tokens (themes.css) and the `dark` class marks a dark theme for
 * the `dark:` variant (index.css). The saved language is the active
 * Paraglide locale: the "custom-preferences" strategy below hands it to
 * `m.*()`, and `useMessages()` re-renders a component when it changes.
 */
import { useSyncExternalStore } from "react"
import { type ActionResult, type AppearancePreferences, inShell, type LibraryFailure, library, type PreferenceChange, type PreferencesReset, type PreferencesView, type UndoToken } from "../api/ipc"
import { failureMessage } from "../components/app/run-result"
import { DEFAULT_LOCALE, isLocale, type Locale, m } from "../lib/i18n"
import { defineCustomClientStrategy } from "../paraglide/runtime"
import { DEFAULT_SYSTEM_THEMES, DEFAULT_THEME, type ThemeId, type ThemeScheme, themeInfo } from "./themes"

declare global {
  interface Window {
    /** The stored preferences, set by the shell before the page loads. */
    __PLATEVAULT_PREFERENCES__?: PreferencesView
  }
}

export type ThemePreference = ThemeId | "system"

/** The theme "system" applies while the OS is in each scheme. */
export type SystemThemes = Record<ThemeScheme, ThemeId>

export interface Preferences {
  theme: ThemePreference
  /** The theme actually applied after resolving "system". */
  resolvedTheme: ThemeId
  systemThemes: SystemThemes
  /** Dark or light, from the resolved theme. */
  scheme: ThemeScheme
  locale: Locale
  /** ?, /, [, G-sequences and Space on a table row. Modifier shortcuts such as ⌘K stay on. */
  singleKeyShortcuts: boolean
}

type Chosen = Omit<Preferences, "resolvedTheme" | "scheme">

/** What Restore defaults sets: PlateVault Dark, the PlateVault pair, English (UK), shortcuts on. */
const DEFAULTS: Chosen = { theme: DEFAULT_THEME, systemThemes: DEFAULT_SYSTEM_THEMES, locale: DEFAULT_LOCALE, singleKeyShortcuts: true }

const listeners = new Set<() => void>()
const media = window.matchMedia("(prefers-color-scheme: dark)")

function chosen(stored: AppearancePreferences): Chosen {
  return {
    theme: stored.theme.mode === "system" ? "system" : stored.theme.theme,
    systemThemes: stored.systemThemes,
    // A stored language this build does not ship reads as English (UK); nothing is written back.
    locale: isLocale(stored.language) ? stored.language : DEFAULT_LOCALE,
    singleKeyShortcuts: stored.singleKeyShortcuts,
  }
}

function snapshot({ theme, ...rest }: Chosen): Preferences {
  const resolvedTheme = theme === "system" ? rest.systemThemes[media.matches ? "dark" : "light"] : theme
  return { ...rest, theme, resolvedTheme, scheme: themeInfo(resolvedTheme).scheme }
}

const handed = window.__PLATEVAULT_PREFERENCES__
let current: Preferences = snapshot(handed ? chosen(handed.preferences) : DEFAULTS)

// The strategy chain is declared in vite.config.ts and the i18n:compile script:
// this preference first, then the base locale. Paraglide calls `setLocale`
// once on its first resolution, with the locale it just read here.
defineCustomClientStrategy("custom-preferences", {
  getLocale: () => current.locale,
  setLocale: (locale) => {
    if (isLocale(locale) && locale !== current.locale) setLocale(locale)
  },
})

function apply(): void {
  const root = document.documentElement
  root.dataset.theme = current.resolvedTheme
  root.classList.toggle("dark", current.scheme === "dark")
  root.lang = current.locale
  const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]')
  if (meta) meta.content = current.scheme
}

function update(next: Partial<Chosen>): void {
  const { theme, systemThemes, locale, singleKeyShortcuts } = { ...current, ...next }
  current = snapshot({ theme, systemThemes, locale, singleKeyShortcuts })
  apply()
  for (const listener of listeners) listener()
}

/** Store calls, one at a time in the order the changes were made. It never rejects, so one failed step never skips the next. */
let saving: Promise<void> = Promise.resolve()
/** Counts this window's changes; a store answer is shown only when no change was made after its request. */
let edits = 0
/** The highest store revision this window has had an answer at (063 FR-029). */
let seen = handed?.revision ?? 0
/** A store answer that was not shown because a later change was made; the next answer is then shown, whatever wrote it. */
let behind = false
/** A re-read of the store is queued. */
let refetching = false

/** Choices whose save failed: they still apply in this window, over the store's answers, until PlateVault restarts. */
const unsaved: Partial<Chosen> = {}

/**
 * Render from the store (063 FR-029): `view` is shown only when its revision is at least the one this window has seen
 * and no change was made in this window after the request `mine` names, so a reply never repaints over a later edit.
 * An answer not shown (skipped, or older than one already seen) is never kept silently: the store is read again behind
 * the queued saves. A choice whose save failed ([`unsaved`]) is laid over every answer.
 */
function adopt(view: PreferencesView, mine: number): void {
  const revision = view.revision ?? 0
  const fresh = revision >= seen
  seen = Math.max(seen, revision)
  if (fresh && mine === edits) {
    behind = false
    update({ ...chosen(view.preferences), ...unsaved })
  } else {
    behind = true
    refetch()
  }
}

/** Read the store again behind the queued saves, and show it if nothing has been shown since. */
function refetch(): void {
  if (refetching || !inShell()) return
  refetching = true
  enqueue(async () => {
    refetching = false
    if (!behind) return
    const mine = edits
    const read = await library.libraryPreferences()
    if (read.ok) adopt(read.data, mine)
  }, "reading the stored preferences again")
}

/** Queue `step` behind the store calls before it; a step that throws is logged and the chain goes on. */
function enqueue(step: () => Promise<void>, what: string): void {
  saving = saving.then(step).catch((error: unknown) => {
    console.error(`PlateVault preferences: ${what} failed`, error)
  })
}

function save(write: () => Promise<ActionResult<PreferencesView>>, what: string, next: Partial<Chosen>): void {
  edits += 1
  const mine = edits
  if (!inShell()) return
  enqueue(async () => {
    const result = await write()
    if (result.ok) {
      // This window's choice reached the store: it no longer rides over it.
      for (const key of Object.keys(next) as (keyof Chosen)[]) delete unsaved[key]
      // The fast path: no later change in this window, no answer skipped, and the store moved by this save alone, so
      // the window already shows what the store holds. Anything else reads the store again once the save settles.
      const revision = result.data.revision ?? 0
      const fast = mine === edits && !behind && revision === seen + 1
      seen = Math.max(seen, revision)
      if (fast) return
      behind = true
      return refetch()
    }
    console.error(`PlateVault could not save the ${what} preference`, result.failure)
    // The unsaved choice still applies in this window, over every later answer of the store.
    Object.assign(unsaved, next)
    behind = true
    refetch()
    await reportUnsaved(result.failure)
  }, `saving the ${what} preference`)
}

/** A save that failed says why in a toast; the choice still applies until PlateVault restarts. */
async function reportUnsaved(failure: LibraryFailure): Promise<void> {
  // Loaded on demand: the toast's components read this module's hooks, so a static import would be a cycle.
  const { toast } = await import("../components/app/feedback")
  toast({ message: m.settings_preference_unsaved({ reason: failureMessage(m, failure) }) })
}

function change(next: Partial<Chosen>, stored: PreferenceChange): void {
  update(next)
  save(() => library.libraryChangePreference(stored), stored.field, next)
}

// The values handed at load are those of the webview's first page: after a
// reload they can trail the store, so the store's own read follows them up.
if (inShell()) {
  const mine = edits
  enqueue(async () => {
    const result = await library.libraryPreferences()
    // Shown unless a change was made since; then it counts as skipped and the next answer is shown.
    if (result.ok) adopt(result.data, mine)
  }, "reading the stored preferences")
}

// The OS theme can change at any time; "system" follows it live.
media.addEventListener("change", () => {
  if (current.theme === "system") update({})
})

export function setTheme(theme: ThemePreference): void {
  change({ theme }, { field: "theme", choice: theme === "system" ? { mode: "system" } : { mode: "fixed", theme } })
}

/** The pair "system" follows; it applies at once while the theme is "system". */
export function setSystemThemes(systemThemes: SystemThemes): void {
  change({ systemThemes }, { field: "systemThemes", themes: systemThemes })
}

export function setLocale(locale: Locale): void {
  change({ locale }, { field: "language", language: locale })
}

export function setSingleKeyShortcuts(enabled: boolean): void {
  change({ singleKeyShortcuts: enabled }, { field: "singleKeyShortcuts", enabled })
}

/**
 * Restore defaults (LIB-FR-21, 063 FR-029): the theme, the "system" pair, the language and the shortcut preference, in
 * one store write; this window then shows the preferences the store answered. Resolves with the write's Undo token,
 * `null` when nothing changed or outside the shell; a refused write applies nothing.
 */
export async function restoreDefaultPreferences(): Promise<ActionResult<UndoToken | null>> {
  edits += 1
  const mine = edits
  if (!inShell()) {
    update(DEFAULTS)
    return { ok: true, data: null }
  }
  // Behind the saves queued before it, so it answers for the store as they left it; shown only if nothing changed since.
  const result = await new Promise<ActionResult<PreferencesReset>>((resolve) => {
    enqueue(async () => {
      const reset = await library.libraryRestoreDefaultPreferences()
      if (reset.ok) {
        for (const key of Object.keys(unsaved) as (keyof Chosen)[]) delete unsaved[key]
        adopt(reset.data.view, mine)
      }
      resolve(reset)
    }, "restoring the default preferences")
  })
  if (!result.ok) return result
  return { ok: true, data: result.data.undo }
}

/**
 * Restore defaults' Undo: queued behind this window's saves, so one made after Restore reaches the store first and the
 * store refuses the Undo as stale. This window then shows what the store holds, restored or not, unless it changed since.
 */
export async function undoPreferences(token: UndoToken): Promise<ActionResult<PreferencesView | null>> {
  edits += 1
  const mine = edits
  return new Promise((resolve) => {
    enqueue(async () => {
      const result = await library.libraryUndo(token)
      resolve(result)
      const shown = result.ok ? result : await library.libraryPreferences()
      if (shown.ok && shown.data) adopt(shown.data, mine)
    }, "undoing Restore defaults")
  })
}

/** Current preferences, for event handlers outside React. */
export function getPreferences(): Preferences {
  return current
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function usePreferences(): Preferences {
  return useSyncExternalStore(subscribe, () => current)
}

/** One catalogue object per locale: `m` changes identity with the language, as a hook's value should. */
const catalogues = new Map<Locale, typeof m>()

/**
 * The message catalogue for a component: `const m = useMessages()`, then
 * `m.nav_home()`. The caller re-renders when the language changes, which a
 * bare `m` import does not do, and gets that language's own object, so a
 * memo or effect that lists `m` as a dependency re-runs and re-words its copy.
 */
export function useMessages(): typeof m {
  const locale = useSyncExternalStore(subscribe, () => current.locale)
  let catalogue = catalogues.get(locale)
  if (!catalogue) {
    catalogue = { ...m }
    catalogues.set(locale, catalogue)
  }
  return catalogue
}

apply()
