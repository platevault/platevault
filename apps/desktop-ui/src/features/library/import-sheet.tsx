/**
 * Import as a sheet (J42 S6): the Import dialog (import-dialog.tsx, a
 * FormDialog `steps`) opens over the page the user was on, so that page
 * keeps its scroll, filters and selection. It lives in the page's own
 * search params: `sheet=import` opens it; `importId`, `importStep` and
 * `importLocation` carry the import it shows, the step asked for and the
 * Captures location it starts from.
 *
 * Every entry point still follows `/import` (the toolbar, Home, the palette,
 * Ingestions, a deep link): that route only redirects to the page behind
 * with the sheet open (`importSheetRedirect`). With no page behind (a deep
 * link on launch) it opens over Home. The root draws it, so it opens over
 * Setup too. Esc or Cancel closes it and focus returns to the control that
 * opened it. Closing a sheet the redirect pushed goes Back to the page's
 * entry under it, so it leaves no second entry for that page.
 */
import { redirect, useLocation, useNavigate, useRouter, useSearch } from "@tanstack/react-router"
import { useRef, useState } from "react"
import { ImportDialog } from "./import-dialog"

type Search = Record<string, string | undefined>

/** What the sheet carries: the import it shows, the step asked for and the location it starts from. */
export type ImportSheetFlow = { import?: string; step?: string; location?: string }

const OPEN = { sheet: "import" } as const
const KEYS = { import: "importId", step: "importStep", location: "importLocation" } as const

/** History state on an entry the redirect pushed over the page behind: closing it goes Back. */
const OVER = "importSheetOver"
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
  if (flow.step !== undefined) out[KEYS.step] = flow.step
  if (flow.location !== undefined) out[KEYS.location] = flow.location
  return out
}

/** The page the sheet opens over: the one the user was on, else Home. */
type Behind = { pathname: string; search: Search }

/** `/import`'s redirect: the page behind, with the sheet open at `/import`'s own `import`, `step` and `location`. */
export function importSheetRedirect(target: Search, behind: Behind | undefined) {
  const over = behind !== undefined && behind.pathname !== "/import"
  const page = over ? behind : { pathname: "/", search: {} }
  const search = importSheetSearch(page.search, { import: target.import, step: target.step, location: target.location })
  // Only a sheet pushed over a page the user was on has that page's entry under it to go Back to.
  return redirect({ to: page.pathname, search, resetScroll: false, ...(over ? { state: { [OVER]: true } as never } : {}) })
}

/** The Import sheet; the app window draws it over every page. */
export function ImportSheet() {
  const search = useSearch({ strict: false }) as Search
  const { pathname } = useLocation()
  const navigate = useNavigate()
  const router = useRouter()
  const open = search.sheet === OPEN.sheet
  // The dialog stays as it was while it animates out.
  const shown = useRef<ImportSheetFlow>({})
  if (open) shown.current = { import: search[KEYS.import], step: search[KEYS.step], location: search[KEYS.location] }
  // Each opening is a new dialog: nothing picked in an earlier one carries over.
  const [opening, setOpening] = useState({ open, count: 0 })
  if (opening.open !== open) setOpening({ open, count: open ? opening.count + 1 : opening.count })
  const over = (router.history.location.state as Record<string, unknown> | undefined)?.[OVER] === true
  const go = (next: Record<string, string>) => void navigate({ to: pathname, search: next, replace: true, resetScroll: false, ...(over ? { state: { [OVER]: true } as never } : {}) })
  const close = () => (over ? router.history.back() : go(withoutImportSheet(search)))
  return (
    <ImportDialog
      key={opening.count}
      open={open}
      importId={shown.current.import ?? null}
      location={shown.current.location}
      step={shown.current.step}
      onClose={close}
      onImport={(importId) => go(importSheetSearch(search, { import: importId }))}
    />
  )
}
