/**
 * Box (foundation primitive): a hairline group panel with an optional small
 * heading and actions, used instead of separator text. Never nested: a Box
 * inside a Box loses its frame (index.css), as group boxes do.
 *
 * - `count`: a CountBadge beside the title ("Masters 3"), so no caller
 *   assembles a heading.
 * - `BoxTable`: a DataTable that fills a flush Box. The Box frame is the
 *   table's frame, so the table draws no second border and grows with its
 *   rows. A DetailPage section is a Box holding a BoxTable or a KeyValueList.
 * - A Box taller than its content (a grid row, Home's rows) grows as one
 *   surface: the body takes the spare height. A sole empty state, or a sole
 *   child marked `data-fill` (an empty BoxTable), fills it, so the empty
 *   state centres. A table with rows keeps its height and the Box paints the
 *   room under it.
 */
import type { CSSProperties, ReactNode } from "react"
import { cn } from "@/lib/utils"
import { DataTable, type DataTableProps } from "./data-table"
import { CountBadge } from "./pill"

export interface BoxProps {
  title?: ReactNode
  /** A count beside the title, such as the rows of the table the box holds. */
  count?: number
  /** Heading level of the title; 3 inside a page section. */
  level?: 2 | 3 | 4
  actions?: ReactNode
  /** Drop the body padding for a table or list that fills the box. A padded body spaces its children, so a list and the table after it never touch. */
  flush?: boolean
  id?: string
  className?: string
  /** Inline style, such as a grid cell's place (Home's rows). */
  style?: CSSProperties
  children: ReactNode
}

export function Box({ title, count, level = 3, actions, flush = false, id, className, style, children }: BoxProps) {
  const Heading = `h${level}` as const
  return (
    <section data-slot="box" aria-labelledby={title && id ? `${id}-title` : undefined} className={cn("flex min-w-0 flex-col overflow-hidden rounded-md border border-border bg-card", className)} style={style}>
      {title || actions ? (
        <div data-chrome data-box-header="" className="flex min-h-8 shrink-0 items-center gap-2 border-b border-border px-3 py-1">
          {title ? (
            <Heading id={id ? `${id}-title` : undefined} className="flex min-w-0 flex-1 items-center gap-1.5 text-xs font-semibold text-muted-foreground">
              <span className="truncate">{title}</span>
              {count !== undefined ? <CountBadge count={count} /> : null}
            </Heading>
          ) : (
            <div className="flex-1" />
          )}
          {actions ? <div className="flex shrink-0 items-center gap-1.5">{actions}</div> : null}
        </div>
      ) : null}
      {/* data-census-room: the room an empty state centres in, which the rendered census measures against. */}
      <div data-box-body="" data-census-room="" className={cn("flex-1 [&>[data-fill]:only-child]:h-full [&>[data-slot=empty]:only-child]:h-full", !flush && "space-y-3 p-3")}>
        {children}
      </div>
    </section>
  )
}

/**
 * A Box body's empty state under other content (Tonight's sky list): the stack fills the Box, and the empty
 * state centres in the room left under `above`, which it marks for the rendered census (data-census-room).
 */
export function BoxEmpty({ above, children }: { above: ReactNode; children: ReactNode }) {
  return (
    <div data-fill="" className="flex flex-col">
      {above}
      <div data-census-room="" className="flex flex-1 flex-col">
        {children}
      </div>
    </div>
  )
}

/** The frame of a DataTable inside a flush Box: none, since the Box frame is the table's. */
export const BOXED_TABLE_FRAME = "rounded-none border-0"

/**
 * The DataTable of a flush Box: it takes the Box frame as its own and grows
 * with its rows (the page scrolls). A table that needs a filter toolbar or a
 * batch bar is a ListPage table, not a box.
 */
export type BoxTableProps<T> = DataTableProps<T> & { className?: never; scroll?: never; toolbar?: never; batchActions?: never; stickyFirstColumn?: never }

export function BoxTable<T>(props: BoxTableProps<T>) {
  return <DataTable {...props} scroll="none" className={BOXED_TABLE_FRAME} />
}
