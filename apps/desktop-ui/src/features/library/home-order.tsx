/**
 * Home's section order (PRJ-FR-17a): one order of the six sections, kept on
 * this device per library under the library's data location. From 1280 px
 * the first three sections form the left column and the last three the
 * right, so DetailPage's grid of shared rows pairs the i-th of each and the
 * page reads down in the chosen order at every width. Open work keeps its
 * full-width row only while it is third. Each section's More menu moves it
 * one place and, while the order is not the default, resets it.
 */
import { useQuery } from "@tanstack/react-query"
import { useMemo, useState } from "react"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { MenuItem } from "@/components/app/contracts"
import { announce } from "@/components/app/feedback"
import type { DetailSection } from "@/components/templates/detail-page"
import { formatCount } from "@/lib/format"

/** Home's sections in their default order (PRJ-FR-17). */
export const HOME_SECTIONS = ["home-ingestions", "home-pending", "home-open", "home-status", "home-tonight", "home-calendar"] as const
export type HomeSectionId = (typeof HOME_SECTIONS)[number]

const DEFAULT_ORDER: readonly HomeSectionId[] = HOME_SECTIONS
const KEY_PREFIX = "platevault.home-order:"
/** The section that spans both columns, while it ends the left column. */
const WIDE: HomeSectionId = "home-open"
const LEFT = 3

export const homeOrderKey = (library: string) => KEY_PREFIX + library

/** A stored order, or the default when it does not name each section exactly once. */
export function parseOrder(raw: unknown): readonly HomeSectionId[] {
  if (!Array.isArray(raw) || raw.length !== HOME_SECTIONS.length) return DEFAULT_ORDER
  const ids = new Set(raw)
  return ids.size === HOME_SECTIONS.length && HOME_SECTIONS.every((id) => ids.has(id)) ? (raw as HomeSectionId[]) : DEFAULT_ORDER
}

function readOrder(library: string): readonly HomeSectionId[] {
  try {
    return parseOrder(JSON.parse(localStorage.getItem(homeOrderKey(library)) ?? "null"))
  } catch {
    return DEFAULT_ORDER
  }
}

function writeOrder(library: string, order: readonly HomeSectionId[]) {
  try {
    if (isDefaultOrder(order)) localStorage.removeItem(homeOrderKey(library))
    else localStorage.setItem(homeOrderKey(library), JSON.stringify(order))
  } catch {
    // Storage refused: the order applies until the window reloads.
  }
}

export const isDefaultOrder = (order: readonly HomeSectionId[]) => order.every((id, i) => id === DEFAULT_ORDER[i])

/** `order` with `id` moved `by` places. */
export function movedOrder(order: readonly HomeSectionId[], id: HomeSectionId, by: -1 | 1): readonly HomeSectionId[] {
  const from = order.indexOf(id)
  const to = from + by
  if (from < 0 || to < 0 || to >= order.length) return order
  const next = [...order]
  next.splice(from, 1)
  next.splice(to, 0, id)
  return next
}

/** The order in effect: this library's stored one, and a move the user just made. */
function useHomeOrder(): [readonly HomeSectionId[], (next: readonly HomeSectionId[]) => void] {
  const location = useQuery(libraryQuery("libraryDataLocation"))
  const library = location.data?.display ?? null
  const stored = useMemo(() => (library ? readOrder(library) : DEFAULT_ORDER), [library])
  const [moved, setMoved] = useState<{ library: string | null; order: readonly HomeSectionId[] } | null>(null)
  const order = moved && moved.library === library ? moved.order : stored
  const set = (next: readonly HomeSectionId[]) => {
    if (library) writeOrder(library, next)
    setMoved({ library, order: next })
  }
  return [order, set]
}

/** After a move re-renders the page, keep focus on the moved section's More button. */
function focusMore(id: string) {
  requestAnimationFrame(() => {
    const box = document.getElementById(`${id}-title`)?.closest("[data-slot=box]")
    box?.querySelector<HTMLElement>("[data-box-header] [aria-haspopup]")?.focus()
  })
}

/**
 * Home's sections as DetailPage takes them, in the user's order, each with
 * Move up, Move down and Reset order under its More menu.
 */
export function useHomeArrangement(all: DetailSection[]): { sections: DetailSection[]; aside: DetailSection[] } {
  const m = useMessages()
  const [order, setOrder] = useHomeOrder()
  const byId = new Map(all.map((section) => [section.id, section]))
  const change = (next: readonly HomeSectionId[], id: HomeSectionId) => {
    setOrder(next)
    announce(m.home_section_moved({ section: byId.get(id)?.title ?? id, position: formatCount(next.indexOf(id) + 1), count: formatCount(next.length) }))
    focusMore(id)
  }
  const placed = order.flatMap((id, i): DetailSection[] => {
    const section = byId.get(id)
    if (!section) return []
    const more: MenuItem[] = [
      ...(i > 0 ? [{ id: `${id}-move-up`, label: m.plan_move_up(), run: () => change(movedOrder(order, id, -1), id) }] : []),
      ...(i < order.length - 1 ? [{ id: `${id}-move-down`, label: m.plan_move_down(), run: () => change(movedOrder(order, id, 1), id) }] : []),
      ...(isDefaultOrder(order) ? [] : [{ separator: true as const }, { id: `${id}-reset-order`, label: m.home_reset_order(), run: () => change(DEFAULT_ORDER, id) }]),
    ]
    return [{ ...section, wide: id === WIDE && i === LEFT - 1, more: [...(section.more ?? []), ...more] }]
  })
  return { sections: placed.slice(0, LEFT), aside: placed.slice(LEFT) }
}
