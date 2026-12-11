/**
 * The orientation walk (LIB-FR-27): one stop per main navigation entry in
 * navigation order (Projects, Targets, Sessions, Calibration from the
 * source list, Import from the toolbar, then Activity and Settings), and
 * Home last. Each stop opens its page and cuts out its source-list row or
 * toolbar button; a stop whose page is not registered, or whose anchor is
 * not on screen (a collapsed source list), is passed over. The walk creates
 * and changes no record.
 *
 * The first exit from setup of a library that had not started it opens the
 * walk (setup-pages.tsx), so it opens once and never at launch. Once it has
 * ended it does not open by itself again; Settings › Help replays it from its
 * first stop.
 */
import { useRouter } from "@tanstack/react-router"
import { useSyncExternalStore } from "react"
import { ALL_NAV_ITEMS, useRoutable } from "@/app/navigation"
import { useMessages } from "@/app/preferences"
import { type CoachStep, CoachWalk } from "@/components/app/walk"
import type { Messages } from "@/lib/i18n"

let open = false
const listeners = new Set<() => void>()

// Kept once the walk has ended (Done, Skip, Close or Escape), so it never
// opens by itself again: not after a reload, not on another library's first
// setup exit (LIB-FR-27, owner ruling 2026-12-10). Help's replay ignores it.
const ENDED_KEY = "platevault.walk"

let endedInMemory = false

function walkEnded(): boolean {
  if (endedInMemory) return true
  try {
    return localStorage.getItem(ENDED_KEY) === "ended"
  } catch {
    return false
  }
}

function rememberEnded(): void {
  // Memory first, so the end holds whatever storage does.
  endedInMemory = true
  try {
    localStorage.setItem(ENDED_KEY, "ended")
  } catch {
    // shortcut: storage refused, so the end lasts only for this window.
  }
}

/** Test seam: forget the in-memory end, as a fresh window would. */
export function resetWalkEndedForTests(): void {
  endedInMemory = false
}

function setOpen(next: boolean): void {
  open = next
  for (const listener of listeners) listener()
}

/** Start the walk from its first stop (Settings › Help's replay). */
export function openWalk(): void {
  setOpen(true)
}

/** Start the walk by itself after the first setup exit, unless it ended once before. */
export function startWalk(): void {
  if (!walkEnded()) setOpen(true)
}

/** Whether the walk is open. */
export function walkIsOpen(): boolean {
  return open
}

/** End the walk: Done, Skip, Close or Escape, or no stop left on screen. */
export function endWalk(): void {
  setOpen(false)
}

/** The walk ended by the user: remember it, then close. */
export function finishWalk(): void {
  rememberEnded()
  endWalk()
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

/** Each stop's words, by its route. */
function stopBody(m: Messages): Record<string, string> {
  return {
    "/projects": m.walk_stop_projects(),
    "/targets": m.walk_stop_targets(),
    "/sessions": m.walk_stop_sessions(),
    "/calibration": m.walk_stop_calibration(),
    "/import": m.walk_stop_import(),
    "/activity": m.walk_stop_activity(),
    "/settings": m.walk_stop_settings(),
    "/": m.walk_stop_home(),
  }
}

/** The stops of the registered pages, in walk order. */
export function walkStops(m: Messages, routable: (to: string) => boolean, go: (to: string) => void): CoachStep[] {
  const body = stopBody(m)
  const rows = ALL_NAV_ITEMS.filter((item) => item.to !== "/")
  const home = ALL_NAV_ITEMS.find((item) => item.to === "/")
  const library = rows.filter((item) => item.to !== "/activity" && item.to !== "/settings")
  const utilities = rows.filter((item) => item.to === "/activity" || item.to === "/settings")
  const row = (to: string, title: string): CoachStep => ({ id: to, title, body: body[to] ?? "", anchors: [`[data-frame-nav] [data-nav-item="${to}"]`, `[data-frame-utilities] [data-nav-item="${to}"]`], onEnter: () => go(to) })
  const steps: CoachStep[] = [
    ...library.map((item) => row(item.to, item.label)),
    { id: "/import", title: m.shell_import(), body: body["/import"] ?? "", anchors: ['[data-frame="app"] [data-action="import"]'], onEnter: () => go("/import"), raised: true },
    ...utilities.map((item) => row(item.to, item.label)),
    ...(home ? [row(home.to, home.label)] : []),
  ]
  return steps.filter((step) => routable(step.id))
}

/** The walk while it is open; mounted once at the app root (settings shell contribution). */
export function OrientationWalk() {
  const m = useMessages()
  const router = useRouter()
  const routable = useRoutable()
  const isOpen = useSyncExternalStore(subscribe, () => open)
  if (!isOpen) return null
  return (
    <CoachWalk
      steps={walkStops(m, routable, (to) => router.history.push(to))}
      waitFrames={30}
      onEnd={finishWalk}
    />
  )
}
