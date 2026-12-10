/**
 * DetailPage (L3 template; plan §3.4). One object: a header bar with its
 * path, optional view tabs, a column of sections, and an item's
 * DetailPanel docked beside them (spec 054).
 *
 * - Header: the path (breadcrumb), the title, its StatusBadge, at most one
 *   primary and three standard actions, and the object menu ("Project ▾":
 *   Edit…, Reopen…, Move to Trash…). One verb edits: "Edit…" (Q2).
 * - Sections: each a Box holding a BoxTable or a KeyValueList, with a count
 *   and standard actions in its header. The section column scrolls; the
 *   header stays.
 * - Aside: a second column of sections. From 1280 px wide the sections form
 *   the left column and the aside the right; narrower, everything stacks in
 *   one column, the sections first, then the aside. Without an aside the
 *   page is one column.
 * - Detail: an item of a section table opens `detail` beside the sections,
 *   as on a ListPage.
 *
 * Home is a DetailPage with sections and an aside (C8).
 */
import type { CSSProperties, ReactNode } from "react"
import { useMessages } from "@/app/preferences"
import { Box } from "@/components/app/box"
import type { Action, MenuItem } from "@/components/app/contracts"
import type { PageNotice } from "@/components/app/feedback"
import { PageHeader, type PathItem } from "@/components/app/page"
import { DetailDock, type PageDetail } from "./detail-panel"
import { asStandard, headerActions, headerBar, type ObjectMenu, type PageViews, ViewTabs } from "./parts"

/** One section of a DetailPage: a Box. */
export interface DetailSection {
  /** Unique on the page: it names the Box and its heading. */
  id: string
  title: string
  /** A count beside the title, such as the rows of its table. */
  count?: number
  /** Standard actions in the Box header ("Add session…"); a primary one renders as standard. */
  actions?: Action[]
  /** Less frequent actions under the Box header's More menu ("Rescan"). */
  more?: MenuItem[]
  /** A BoxTable or a KeyValueList. */
  content: ReactNode
  /** The content meets the Box edge (a BoxTable); default false (padded). */
  flush?: boolean
  /** With an aside, from 1280 px the Box spans both columns under them; narrower it keeps its place after the sections. */
  wide?: boolean
}

export interface DetailPageProps {
  path?: PathItem[]
  title: string
  /** 1 for a route's page; 2 for a child area of a layout route or a catalogue specimen. */
  level?: 1 | 2
  /** A StatusBadge, or a header control such as a Favourite toggle, beside the title. */
  status?: ReactNode
  /** The refusal or failure of a `status` control, on its own row under the header row (the host's runner feedback). */
  statusFeedback?: ReactNode
  actions?: Action[]
  menu?: ObjectMenu
  /** Named pull-downs before the object menu ("Wrap up ▾"). */
  menus?: ObjectMenu[]
  views?: PageViews
  notice?: PageNotice | null
  sections: DetailSection[]
  /** The right column from 1280 px; below, it stacks under `sections`. */
  aside?: DetailSection[]
  /**
   * With an aside, from 1280 px the Boxes themselves form one two-column grid of shared rows (Home): the
   * i-th section beside the i-th aside Box, each row as tall as its taller Box; Boxes left unpaired, then
   * wide sections, span both columns below. Every Box header is one height, so a row's titles share a line.
   * Narrower, the order is the stacked one: sections, wide sections, then the aside.
   */
  alignColumns?: boolean
  detail?: PageDetail | null
}

export function DetailPage({ path, title, level = 1, status, statusFeedback, actions, menu, menus, views, notice, sections, aside = [], alignColumns = false, detail }: DetailPageProps) {
  const m = useMessages()
  const sectionLevel = level === 1 ? 2 : 3
  const wide = sections.filter((s) => s.wide)
  const left = sections.filter((s) => !s.wide)
  const box = (section: DetailSection, cell?: CSSProperties) => (
    <Box
      key={section.id}
      id={section.id}
      level={sectionLevel}
      title={section.title}
      count={section.count}
      flush={section.flush}
      className={cell ? "xl:[grid-column:var(--detail-col)] xl:[grid-row:var(--detail-row)]" : undefined}
      style={cell}
      actions={headerActions(asStandard(section.actions), section.more?.length ? { label: m.common_more(), items: section.more } : undefined)}
    >
      {section.content}
    </Box>
  )
  return (
    <div data-template="detail" className="flex min-h-0 flex-1 flex-col">
      <PageHeader level={level} path={path} title={title} meta={status} actions={headerActions(actions, menu, menus)} feedback={statusFeedback} notice={notice} className={headerBar(level)} />
      <ViewTabs views={views}>
        <DetailDock detail={detail} level={level}>
          <div className="min-h-0 flex-1 overflow-y-auto">
            {aside.length === 0 ? (
              <div className="space-y-4 px-5 py-4">{sections.map((section) => box(section))}</div>
            ) : alignColumns ? (
              <div className="grid gap-4 px-5 py-4 xl:grid-cols-2 [&_[data-box-header]]:py-0" data-detail-columns="">
                {[...left, ...wide, ...aside].map((section) => box(section, rowCell(section, left, aside, wide)))}
              </div>
            ) : (
              <div className="grid gap-4 px-5 py-4 xl:grid-cols-2 xl:items-start" data-detail-columns="" data-columns-free="">
                <div className="min-w-0 space-y-4 xl:col-start-1 xl:row-start-1">{left.map((section) => box(section))}</div>
                {wide.length > 0 ? <div className="min-w-0 space-y-4 xl:col-span-2 xl:row-start-2">{wide.map((section) => box(section))}</div> : null}
                <div className="min-w-0 space-y-4 xl:col-start-2 xl:row-start-1">{aside.map((section) => box(section))}</div>
              </div>
            )}
          </div>
        </DetailDock>
      </ViewTabs>
    </div>
  )
}

/** A Box's place in the shared-rows grid from 1280 px: pairs first, then the unpaired Boxes, then the wide ones, each across both columns. */
function rowCell(section: DetailSection, left: DetailSection[], aside: DetailSection[], wide: DetailSection[]): CSSProperties {
  const pairs = Math.min(left.length, aside.length)
  const unpaired = [...left.slice(pairs), ...aside.slice(pairs)]
  const l = left.indexOf(section)
  const a = aside.indexOf(section)
  const u = unpaired.indexOf(section)
  const place =
    l >= 0 && l < pairs
      ? { row: l + 1, col: "1" }
      : a >= 0 && a < pairs
        ? { row: a + 1, col: "2" }
        : { row: pairs + 1 + (u >= 0 ? u : unpaired.length + wide.indexOf(section)), col: "1 / -1" }
  return { "--detail-row": String(place.row), "--detail-col": place.col } as CSSProperties
}
