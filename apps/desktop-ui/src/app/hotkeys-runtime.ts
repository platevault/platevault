/**
 * The hotkey runtime (spec 063 FR-042, FR-042a, ADR 0012): the one keydown
 * listener for registry ids and the one gate for single-key shortcuts.
 *
 * - `useHotkey(id, run)`: a component says what an id does; it holds no key
 *   literal. The registry (`hotkeys.ts`) says which chord fires it.
 * - `useHotkeyDispatcher(goTo)`: mounts the one listener, in the root layout.
 *   It runs the handler of the first `dispatch` entry whose chord the event
 *   matches. A chord of one printable key (a single-key shortcut, WCAG 2.1.4)
 *   fires only when `singleKeysOn()` and the keyboard is free; a chord with a
 *   modifier fires unless a modal surface holds the keyboard (⌘K always does).
 * - Go-to is a chord leader, ⌘G or Ctrl+G, then a page's key. The leader's
 *   default is cancelled, as a stock WebView takes Ctrl+G for Find Next.
 * - `matches(id, event)`: whether an event is a chord of the entry, for a
 *   widget that handles its own keys (`owner: "widget"`).
 *
 * shortcut: `matches` reads the event's `key`, so a layout that prints a
 * chord's letter elsewhere is not matched by position; Alt+1-4 in Review
 * reads `code` itself. Move to `code` with the first layout bug report.
 */
import { useEffect, useRef } from "react"
import { HOTKEYS, type Hotkey, type HotkeyId } from "./hotkeys"
import { getPreferences } from "./preferences"

/** What a handler returns: `false` when it did nothing, so the key keeps its default; anything else cancels the default. */
export type HotkeyRun = (event: KeyboardEvent) => boolean | void

/** The part of a `KeyboardEvent` a chord reads, so a test or a widget can pass a plain object. */
export type KeyEventLike = Pick<KeyboardEvent, "key" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey">

/** The key-caps whose `KeyboardEvent.key` differs from the cap. */
const KEY_OF_CAP: Record<string, string> = {
  "↩": "Enter",
  Esc: "Escape",
  Space: " ",
  "↑": "ArrowUp",
  "↓": "ArrowDown",
  "←": "ArrowLeft",
  "→": "ArrowRight",
}

const MODIFIERS = ["Mod", "Ctrl", "Shift", "Alt"]

function isModifier(token: string): boolean {
  return MODIFIERS.includes(token)
}

/** Whether a chord is one printable key with no modifier: a single-key shortcut (FR-042). */
export function isSingleKey(chord: readonly string[]): boolean {
  return chord.length === 1 && chord[0]!.length === 1 && !(chord[0]! in KEY_OF_CAP)
}

/** Whether `event` is the chord. A `1-9` cap is any digit of the range. Shift counts only for a letter or a `Shift` cap, as `?` needs it on most layouts. */
export function matchesChord(event: KeyEventLike, chord: readonly string[]): boolean {
  const wants = (token: string) => chord.includes(token)
  const cap = chord.find((token) => !isModifier(token))
  if (cap === undefined) return false
  const mod = wants("Mod")
  const ctrl = wants("Ctrl")
  if (mod && !(event.metaKey || event.ctrlKey)) return false
  if (ctrl && (!event.ctrlKey || event.metaKey)) return false
  if (!mod && !ctrl && (event.metaKey || event.ctrlKey)) return false
  if (event.altKey !== wants("Alt")) return false
  const range = /^(\d)-(\d)$/.exec(cap)
  const key = KEY_OF_CAP[cap] ?? cap
  const keyMatches = range ? event.key >= range[1]! && event.key <= range[2]! && /^\d$/.test(event.key) : event.key.toLowerCase() === key.toLowerCase()
  if (!keyMatches) return false
  const letter = /^[a-z]$/i.test(event.key)
  return !(letter || wants("Shift")) || event.shiftKey === wants("Shift")
}

function entry(id: HotkeyId): Hotkey {
  return HOTKEYS.find((hotkey) => hotkey.id === id)!
}

/** Whether `event` is any chord of the entry `id`. */
export function matches(id: HotkeyId, event: KeyEventLike): boolean {
  return entry(id).keys.some((chord) => matchesChord(event, chord))
}

// ---- The gates ----------------------------------------------------------------------------------------------

/** The one WCAG 2.1.4 gate: whether single-key shortcuts are on. Every single key reads this and nothing else. */
export function singleKeysOn(): boolean {
  return getPreferences().singleKeyShortcuts
}

/** Whether a key on `target` is text entry: a field, an editable region, or a text-taking widget role. */
export function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return true
  return ["combobox", "textbox", "searchbox", "spinbutton"].includes(target.getAttribute("role") ?? "")
}

/** Widgets that own their letter keys (typeahead, item keys): a key inside one is theirs. */
const KEY_OWNING_WIDGETS = "[role=menu], [role=menubar], [role=listbox], [role=dialog], [role=alertdialog]"

/** The command palette while its exit animation runs: Base UI marks it `data-closed` and keeps it, and the focus inside it, mounted until it unmounts. */
const CLOSING_PALETTE = "[data-palette][data-closed]"

/** Whether `el` is inside the closing palette, which no longer holds the keyboard. */
function inClosingPalette(el: EventTarget | null): boolean {
  return el instanceof Element && el.closest(CLOSING_PALETTE) !== null
}

/** Whether a modal surface (a dialog, the palette) holds the keyboard: the page's shortcuts then wait. A closing palette does not. */
export function modalOpen(): boolean {
  return [...document.querySelectorAll('[aria-modal="true"]')].some((el) => !inClosingPalette(el))
}

/** Whether an open menu or listbox (a menu, select or combobox popup) is on screen; it owns the keyboard while open. */
function popupOpen(): boolean {
  return [...document.querySelectorAll("[role=menu], [role=listbox]")].some((el) => !inClosingPalette(el) && (el.checkVisibility?.() ?? true))
}

/**
 * Whether the shell may act on an unmodified key: nothing handled it, no
 * modifier is held, it is not text entry, it does not come from inside a menu,
 * listbox or dialog, and no modal surface or menu or listbox popup is open.
 */
function keyboardFree(event: KeyboardEvent): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey) return false
  // A focusable-when-disabled button (Forward at the end of history) has its keys prevented by Base UI, which handled nothing.
  if (event.defaultPrevented && !(event.target instanceof Element && event.target.closest("button[aria-disabled='true']"))) return false
  // A key that is part of an IME composition is text being composed, never a shortcut.
  if (event.isComposing || event.keyCode === 229) return false
  // Focus left in the closing palette is the page's again: a key pressed then is not text entry in the vanishing palette.
  const closing = inClosingPalette(event.target)
  if (!closing && isTyping(event.target)) return false
  if (!closing && event.target instanceof Element && event.target.closest(KEY_OWNING_WIDGETS)) return false
  return !modalOpen() && !popupOpen()
}

// ---- Handlers and the dispatcher ----------------------------------------------------------------------------

const handlers = new Map<HotkeyId, HotkeyRun>()

/** Says what the entry `id` does while the calling component is mounted. One handler per id: the latest mount wins. */
export function useHotkey(id: HotkeyId, run: HotkeyRun): void {
  const latest = useRef(run)
  latest.current = run
  useEffect(() => {
    handlers.set(id, (event) => latest.current(event))
    return () => void handlers.delete(id)
  }, [id])
}

/** How long the leader of a go-to sequence waits for its page key. */
const GO_TO_WAIT_MS = 1200

/** The page keys the go-to sequence takes: `open` returns whether the key names a registered page and opened it. */
export interface GoTo {
  has(key: string): boolean
  open(key: string): void
}

let goPending = false
let goTimer: number | undefined
/** The element that had focus when the leader started the sequence; focus moving elsewhere drops it. */
let goOrigin: Element | null = null
let goTarget: GoTo | null = null

/** Drops a pending go-to sequence. A screen that handles a key itself calls this, as the shell never sees that key. */
export function cancelGoSequence() {
  goPending = false
  goOrigin = null
  window.clearTimeout(goTimer)
}

/** Whether the shell would take this key as the page key of the pending go-to sequence. Screens yield their own keys only then. */
export function goSequenceWouldClaim(event: KeyboardEvent): boolean {
  return goPending && keyboardFree(event) && goTarget?.has(event.key) === true
}

/** The go-to leader's handler: arms the sequence and cancels the WebView's own Ctrl+G (Find Next). */
function startGoSequence(): boolean {
  goPending = true
  goOrigin = document.activeElement
  window.clearTimeout(goTimer)
  goTimer = window.setTimeout(cancelGoSequence, GO_TO_WAIT_MS)
  return true
}

/** Whether `event` may fire the entry: a single key needs the setting and a free keyboard, any other chord only an open keyboard (⌘K excepted). The single-key setting also gates the go-to leader (FR-042a). */
function mayFire(hotkey: Hotkey, chord: readonly string[], event: KeyboardEvent): boolean {
  if (isSingleKey(chord)) return singleKeysOn() && keyboardFree(event)
  if (hotkey.id === "go-to" && !singleKeysOn()) return false
  return hotkey.id === "palette" || !modalOpen()
}

function onKeyDown(event: KeyboardEvent) {
  if (goPending) {
    const wasPending = goTarget
    const claimed = goSequenceWouldClaim(event)
    cancelGoSequence()
    if (claimed && wasPending) {
      event.preventDefault()
      wasPending.open(event.key)
      return
    }
  }
  for (const hotkey of HOTKEYS) {
    if (hotkey.owner !== "dispatch") continue
    const chord = hotkey.keys.find((candidate) => matchesChord(event, candidate))
    if (!chord || !mayFire(hotkey, chord, event)) continue
    const run = hotkey.id === "go-to" ? startGoSequence : handlers.get(hotkey.id)
    if (run && run(event) !== false) event.preventDefault()
    return
  }
}

/** A click, or focus moving to another element (a popup opening or closing), drops a pending sequence, so a later key is never read as its page key. */
function onPointerDown() {
  if (goPending) cancelGoSequence()
}

function onFocusIn(event: FocusEvent) {
  if (goPending && event.target !== goOrigin) cancelGoSequence()
}

/** Mounts the one listener for registry ids. Mount once, in the root layout. */
export function useHotkeyDispatcher(goTo: GoTo): void {
  const latest = useRef(goTo)
  latest.current = goTo
  useEffect(() => {
    goTarget = { has: (key) => latest.current.has(key), open: (key) => latest.current.open(key) }
    window.addEventListener("keydown", onKeyDown)
    window.addEventListener("pointerdown", onPointerDown, true)
    window.addEventListener("focusin", onFocusIn, true)
    return () => {
      window.removeEventListener("keydown", onKeyDown)
      window.removeEventListener("pointerdown", onPointerDown, true)
      window.removeEventListener("focusin", onFocusIn, true)
      cancelGoSequence()
      goTarget = null
    }
  }, [])
}
