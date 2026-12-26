/**
 * Review hotkeys (PIX-FR-13; D-W14, D-W22, D-W40, D-W53): one key map for the
 * table, the filmstrip and the grid. `reviewKey` reads a keydown and names the
 * command, or null when the key is not Review's here; the workspace runs the
 * command the same way in every view.
 *
 * - ← → and J K step; in the grid ↑ ↓ step a row. A control that owns the
 *   arrows (a slider, a menu, the list's resize handle) and a zoomed plate
 *   (which pans) keep them.
 * - P X U mark; Shift+P and Shift+X mark and advance even with auto-advance
 *   off. Z zoom, F fullscreen, C compare, V cycles the view, T table height, I the frame inspector, Space
 *   toggles the current frame in the selection.
 * - ⌘A selects every frame shown, ⌘I toggles the corner inspector, ⌘↩
 *   finishes the review, ⌥1 to ⌥4 filter (by key position, so a layout's
 *   Option characters do not matter). Escape leaves fullscreen, then clears
 *   the selection.
 * - Single keys follow the app's single-key setting (WCAG 2.1.4); chords,
 *   arrows and Escape stay on.
 */
import type { ReviewFilter } from "@/api/ipc"
import type { HotkeyId } from "@/app/hotkeys"
import { type KeyEventLike, matches } from "@/app/hotkeys-runtime"
import { FILTER_ORDER } from "./model"

export type ReviewKey =
  | { id: "step"; delta: 1 | -1 }
  | { id: "row"; delta: 1 | -1 }
  | { id: "mark"; quality: "usable" | "unusable" | "unreviewed"; always: boolean }
  | { id: "zoom" | "fullscreen" | "compare" | "view" | "height" | "select-all" | "corners" | "inspector" | "finish" | "toggle-selected" | "escape" }
  | { id: "filter"; filter: ReviewFilter }

/** Controls that own the arrow keys while they have focus. */
const ARROW_OWNERS = "[role=tablist],[role=separator],[role=slider],[role=radiogroup],[role=menu],[role=listbox],[data-workspace-handle]"
/** Where Space toggles the current frame instead of acting on the focused control. */
const SPACE_TARGETS = "[data-frame-item],[data-workspace-list] tbody tr,[data-plate]"

export interface KeyContext {
  /** The app's single-key setting. */
  singleKeys: boolean
  /** The focused element, or null. */
  target: Element | null
  /** Whether the focused plate is zoomed, so the arrows pan it. */
  zoomedPlate: boolean
}

/** The single keys that name a command with no variation; `matches` reads each chord from the registry. */
const SINGLE: readonly (readonly [HotkeyId, ReviewKey])[] = [
  ["review.next", { id: "step", delta: 1 }],
  ["review.previous", { id: "step", delta: -1 }],
  ["review.zoom", { id: "zoom" }],
  ["review.fullscreen", { id: "fullscreen" }],
  ["review.compare", { id: "compare" }],
  ["review.view", { id: "view" }],
  ["review.height", { id: "height" }],
  ["review.inspector", { id: "inspector" }],
]

export function reviewKey(event: KeyEventLike & Pick<KeyboardEvent, "code">, { singleKeys, target, zoomedPlate }: KeyContext): ReviewKey | null {
  const { key } = event
  if ((event.metaKey || event.ctrlKey) && !event.altKey) {
    if (matches("review.select-all", event)) return { id: "select-all" }
    if (matches("review.corners", event)) return { id: "corners" }
    if (matches("proceed", event)) return { id: "finish" }
    return null
  }
  if (event.altKey) {
    if (event.metaKey || event.ctrlKey || event.shiftKey) return null
    // The chord is Alt 1-4 by key position (the registry's `1-4` cap), as Option types other characters on a Mac.
    const n = ["Digit1", "Digit2", "Digit3", "Digit4"].indexOf(event.code)
    return n >= 0 ? { id: "filter", filter: FILTER_ORDER[n]! } : null
  }
  if (matches("close", event)) return { id: "escape" }
  if (key.startsWith("Arrow")) {
    if (event.shiftKey || target?.closest(ARROW_OWNERS) || (zoomedPlate && target?.closest("[data-plate]"))) return null
    if (matches("review.next", event)) return { id: "step", delta: 1 }
    if (matches("review.previous", event)) return { id: "step", delta: -1 }
    return matches("table.move", event) ? { id: "row", delta: key === "ArrowDown" ? 1 : -1 } : null
  }
  if (!singleKeys) return null
  if (matches("review.toggle-selected", event)) {
    // Shift+Space is not a Review key (not in the spec); the registry chord ignores Shift on a non-letter cap.
    if (event.shiftKey) return null
    // A row's checkbox keeps Space for itself (FR-037): it ticks that row, not the current frame.
    if (target?.closest("[role=checkbox]")) return null
    return target === null || target === target.ownerDocument.body || target.closest(SPACE_TARGETS) ? { id: "toggle-selected" } : null
  }
  if (matches("review.mark-next", event)) return { id: "mark", quality: key.toLowerCase() === "p" ? "usable" : "unusable", always: true }
  if (matches("review.pick", event)) return { id: "mark", quality: "usable", always: false }
  if (matches("review.reject", event)) return { id: "mark", quality: "unusable", always: false }
  if (matches("review.unreviewed", event)) return { id: "mark", quality: "unreviewed", always: false }
  for (const [id, command] of SINGLE) if (matches(id, event)) return command
  return null
}
