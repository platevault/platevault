/**
 * The hotkey registry (spec 063 FR-042a, ADR 0012): every hotkey is one entry
 * here, and every place that prints a key (the `?` table, the palette, a
 * tooltip, a menu item) reads its text through `hotkeyLabel` or `hotkeyCaps`.
 * No component, message or document types a chord by hand.
 *
 * An entry holds its `scope`, its chords, the `message` key and its
 * `owner`: `dispatch` for a key the one global dispatcher handles, `widget`
 * for a key a widget handles itself. A chord is a list of key-caps, written as
 * the caps print, except the tokens in `TOKENS` and `NAMED`, which this module
 * words for the platform and the locale. The first chord of an entry is the
 * one a tooltip prints; the others are alternatives.
 *
 * A single-key shortcut (FR-042) is a chord of one printable cap; that follows
 * from the chord, so no entry carries a flag for it.
 *
 * shortcut: no entry has a macOS-only chord yet, so there is no `mac` field.
 * Add one with the first key that differs (Ctrl+Shift+Arrows, FR-042a).
 */
import type { Messages } from "@/lib/i18n"

/** Where a hotkey is active. `app` is always on; the others add to it (see `SCOPE_CHAINS`). */
export type HotkeyScope = "app" | "table" | "review"

/** The scopes active together: no two entries of one chain share a chord. */
export const SCOPE_CHAINS: readonly (readonly HotkeyScope[])[] = [
  ["app", "table"],
  ["app", "review"],
]

export interface Hotkey {
  id: string
  scope: HotkeyScope
  /** Chords, the one a tooltip prints first. */
  keys: readonly (readonly string[])[]
  /** A message key with no inputs. */
  message: keyof Messages
  owner: "dispatch" | "widget"
}

export const HOTKEYS = [
  { id: "palette", scope: "app", keys: [["Mod", "K"]], message: "shortcuts_search", owner: "dispatch" },
  { id: "proceed", scope: "app", keys: [["Mod", "↩"]], message: "shortcuts_proceed", owner: "dispatch" },
  { id: "go-to-step", scope: "app", keys: [["Ctrl", "1-9"]], message: "shortcuts_go_to_step", owner: "dispatch" },
  { id: "go-to", scope: "app", keys: [["Mod", "G"]], message: "shortcuts_go_to", owner: "dispatch" },
  { id: "help", scope: "app", keys: [["?"]], message: "shortcuts_show", owner: "dispatch" },
  { id: "focus-search", scope: "app", keys: [["/"]], message: "shortcuts_focus_search", owner: "dispatch" },
  { id: "toggle-sidebar", scope: "app", keys: [["["]], message: "shortcuts_toggle_sidebar", owner: "dispatch" },
  { id: "context-menu", scope: "app", keys: [["Shift", "F10"]], message: "shortcuts_context_menu", owner: "widget" },
  { id: "close", scope: "app", keys: [["Esc"]], message: "shortcuts_close", owner: "widget" },
  { id: "table.move", scope: "table", keys: [["↑"], ["↓"]], message: "shortcuts_move_rows", owner: "widget" },
  { id: "table.first-last", scope: "table", keys: [["Home"], ["End"]], message: "shortcuts_first_last_row", owner: "widget" },
  { id: "table.page", scope: "table", keys: [["PageUp"], ["PageDown"]], message: "shortcuts_page_rows", owner: "widget" },
  { id: "table.open", scope: "table", keys: [["↩"]], message: "shortcuts_open_row", owner: "widget" },
  { id: "table.select", scope: "table", keys: [["Space"]], message: "shortcuts_select_row", owner: "widget" },
  { id: "table.dismiss", scope: "table", keys: [["X"]], message: "shortcuts_dismiss_row", owner: "widget" },
  { id: "table.restore", scope: "table", keys: [["U"]], message: "shortcuts_restore_row", owner: "widget" },
  { id: "table.undo", scope: "table", keys: [["Mod", "Z"]], message: "shortcuts_undo_batch", owner: "dispatch" },
  { id: "review.next", scope: "review", keys: [["J"], ["→"]], message: "review_cmd_next", owner: "widget" },
  { id: "review.previous", scope: "review", keys: [["K"], ["←"]], message: "review_cmd_previous", owner: "widget" },
  { id: "review.pick", scope: "review", keys: [["P"]], message: "review_cmd_usable", owner: "widget" },
  { id: "review.reject", scope: "review", keys: [["X"]], message: "review_cmd_unusable", owner: "widget" },
  { id: "review.unreviewed", scope: "review", keys: [["U"]], message: "review_cmd_unreviewed", owner: "widget" },
  { id: "review.mark-next", scope: "review", keys: [["Shift", "P"], ["Shift", "X"]], message: "review_key_mark_next", owner: "widget" },
  { id: "review.zoom", scope: "review", keys: [["Z"]], message: "review_cmd_zoom", owner: "widget" },
  { id: "review.fullscreen", scope: "review", keys: [["F"]], message: "review_cmd_fullscreen", owner: "widget" },
  { id: "review.compare", scope: "review", keys: [["C"]], message: "review_cmd_compare", owner: "widget" },
  { id: "review.view", scope: "review", keys: [["V"]], message: "review_cmd_view", owner: "widget" },
  { id: "review.height", scope: "review", keys: [["T"]], message: "review_cmd_height", owner: "widget" },
  { id: "review.inspector", scope: "review", keys: [["I"]], message: "review_show_inspector", owner: "widget" },
  { id: "review.corners", scope: "review", keys: [["Mod", "I"]], message: "review_corner_inspector", owner: "widget" },
  { id: "review.select-all", scope: "review", keys: [["Mod", "A"]], message: "review_cmd_select_all", owner: "widget" },
  { id: "review.filter", scope: "review", keys: [["Alt", "1-4"]], message: "review_key_filter", owner: "widget" },
  { id: "review.toggle-selected", scope: "review", keys: [["Space"]], message: "review_key_toggle_selection", owner: "widget" },
] as const satisfies readonly Hotkey[]

export type HotkeyId = (typeof HOTKEYS)[number]["id"]

/** The modifier key-caps: the same in every locale, worded for the OS. */
const TOKENS: Record<string, { mac: string; other: string }> = {
  Mod: { mac: "⌘", other: "Ctrl" },
  Ctrl: { mac: "⌃", other: "Ctrl" },
  Shift: { mac: "⇧", other: "Shift" },
  Alt: { mac: "⌥", other: "Alt" },
}

/** The named keys, worded by the catalogue. */
const NAMED: Record<string, (m: Messages) => string> = {
  Esc: (m) => m.key_escape(),
  Space: (m) => m.key_space(),
  Home: (m) => m.key_home(),
  End: (m) => m.key_end(),
  PageUp: (m) => m.key_page_up(),
  PageDown: (m) => m.key_page_down(),
}

/** The OS the webview reports, read when called so a test can stub it. */
function onMac(): boolean {
  return typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform)
}

function cap(token: string, m: Messages): string {
  const modifier = TOKENS[token]
  if (modifier) return onMac() ? modifier.mac : modifier.other
  return NAMED[token]?.(m) ?? token
}

/** One chord as printed: `⌘K` on a Mac, `Ctrl+K` elsewhere. The catalogue prints its sample chords through it too. */
export function chordLabel(chord: readonly string[], m: Messages): string {
  return chord.map((token) => cap(token, m)).join(onMac() ? "" : "+")
}

/** Every chord of an entry as key-caps, one list per chord: the `?` table prints a `Kbd` for each cap. */
export function hotkeyCaps(id: HotkeyId, m: Messages): string[][] {
  return entry(id).keys.map((chord) => chord.map((token) => cap(token, m)))
}

/** The legend a tooltip, menu item or palette row prints: the entry's first chord. */
export function hotkeyLabel(id: HotkeyId, m: Messages): string {
  return chordLabel(entry(id).keys[0]!, m)
}

function entry(id: HotkeyId): Hotkey {
  return HOTKEYS.find((hotkey) => hotkey.id === id)!
}
