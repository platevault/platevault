/**
 * Import as a sheet (J42 S6): the Import dialog (import-dialog.tsx, a
 * FormDialog `steps`) opens over the page the user was on, so that page
 * keeps its scroll, filters and selection. It lives in the page's own
 * search params: `sheet=import` opens it; `importId` and `importLocation`
 * carry the import it shows and the Captures location it starts from.
 *
 * Every entry point still follows `/import` (the toolbar, Home, the palette,
 * Ingestions, a deep link): that route only redirects to the page behind
 * with the sheet open (`importSheetRedirect`). With no page behind (a deep
 * link on launch) it opens over Home. Esc or Cancel closes it and focus
 * returns to the control that opened it.
 */
import { redirect, useLocation, useNavigate, useSearch } from "@tanstack/react-router"
import { useRef, useState } from "react"
import { ImportDialog } from "./import-dialog"

type Search = Record<string, string | undefined>

/** What the sheet carries: the import it shows and the location it starts from. */
export type ImportSheetFlow = { import?: string; location?: string }

const OPEN = { sheet: "import" } as const
const KEYS = { import: "importId", location: "importLocation" } as const
const SHEET_KEYS: readonly string[] = ["sheet", ...Object.values(KEYS)]

/** `search` without the sheet's keys. */
export function withoutImportSheet(search: Search): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [key, value] of Object.entries(search)) if (value !== undefined && !SHEET_KEYS.includes(key)) out[key] = value
  return out
}

/** `search` with the Import sheet open at `flow`. */
export function importSheetSearch(search: Search, flow: ImportSheetFlow): Record<string, string> {
  const out: Record<string, string> = { ...withoutImportSheet(search), ...OPEN }
  if (flow.import !== undefined) out[KEYS.import] = flow.import
  if (flow.location !== undefined) out[KEYS.location] = flow.location
  return out
}

/** The page the sheet opens over: the one the user was on, else Home. */
type Behind = { pathname: string; search: Search }

/** `/import`'s redirect: the page behind, with the sheet open at `/import`'s own `import` and `location`. */
export function importSheetRedirect(target: Search, behind: Behind | undefined) {
  const page = behind && behind.pathname !== "/import" ? behind : { pathname: "/", search: {} }
  return redirect({ to: page.pathname, search: importSheetSearch(page.search, { import: target.import, location: target.location }), resetScroll: false })
}

/** The Import sheet; the app window draws it over every page. */
export function ImportSheet() {
  const search = useSearch({ strict: false }) as Search
  const { pathname } = useLocation()
  const navigate = useNavigate()
  const open = search.sheet === OPEN.sheet
  // The dialog stays as it was while it animates out.
  const shown = useRef<ImportSheetFlow>({})
  if (open) shown.current = { import: search[KEYS.import], location: search[KEYS.location] }
  // Each opening is a new dialog: nothing picked in an earlier one carries over.
  const [opening, setOpening] = useState({ open, count: 0 })
  if (opening.open !== open) setOpening({ open, count: open ? opening.count + 1 : opening.count })
  const go = (next: Record<string, string>) => void navigate({ to: pathname, search: next, replace: true, resetScroll: false })
  return (
    <ImportDialog
      key={opening.count}
      open={open}
      importId={shown.current.import ?? null}
      location={shown.current.location}
      onClose={() => go(withoutImportSheet(search))}
      onImport={(importId) => go(importSheetSearch(search, { import: importId }))}
    />
  )
}
