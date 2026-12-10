/**
 * The planning site the user picked, shared by every planning surface (J20 S7,
 * PLAN-FR-10): the Targets page, a Target's Plan area and the Project page's
 * Planning box all start at it, and picking a site on any of them moves it.
 * Null is the default site. A module store for this window only: picking a
 * planning site never makes it the default and never touches a capture site.
 */
import { useSyncExternalStore } from "react"

let picked: string | null = null
const listeners = new Set<() => void>()

/** Pick the planning site; null returns to the default site. */
export function pickPlanningSite(siteId: string | null) {
  if (picked === siteId) return
  picked = siteId
  for (const listener of listeners) listener()
}

/** The picked planning site, or null while the default applies. */
export function usePlanningSite(): string | null {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    () => picked,
  )
}
