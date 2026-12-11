/**
 * Search the library by sky coordinates (LIB-FR-13). The cone read is the
 * library's local `library_search_targets`: the offline seed and saved
 * Targets within the radius of the point, nearest first. Nothing is sent to
 * an online resolver. A hit is acted on like any search result: a Target in
 * My targets opens, any other is added as a favourite (search.ts).
 */
import { useState } from "react"
import type { Column } from "@/components/app/contracts"
import { FieldGroup, TextField } from "@/components/app/fields"
import { ActionButton } from "@/components/app/actions"
import type { TargetSearchHit, TargetsSearchResult } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { formatDegrees } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { parseDec, parseRa } from "./coordinate-parse"

/** The most hits one cone read returns. */
export const CONE_LIMIT = 20

/** A validated cone: degrees. */
export interface Cone {
  raDeg: number
  decDeg: number
  radiusDeg: number
}

const DEFAULT_RADIUS = "1"

type ConeField = "ra" | "dec" | "radius"

/** The number a field holds, or null for text that is not a plain decimal. */
function parse(text: string): number | null {
  const trimmed = text.trim()
  return /^[+-]?(\d+\.?\d*|\.\d+)$/.test(trimmed) ? Number(trimmed) : null
}

/** The cone the fields name, or the first field that does not hold one. */
export function readCone(m: Messages, input: Record<ConeField, string>): { cone: Cone } | { errors: Partial<Record<ConeField, string>> } {
  const ra = parseRa(input.ra)
  const dec = parseDec(input.dec)
  const radius = parse(input.radius)
  const errors: Partial<Record<ConeField, string>> = {}
  if (ra === null || ra < 0 || ra >= 360) errors.ra = m.targets_coordinates_ra_range()
  if (dec === null || dec < -90 || dec > 90) errors.dec = m.targets_coordinates_dec_range()
  if (radius === null || radius <= 0 || radius > 180) errors.radius = m.targets_coordinates_radius_range()
  if (ra === null || dec === null || radius === null || Object.keys(errors).length > 0) return { errors }
  return { cone: { raDeg: ra, decDeg: dec, radiusDeg: radius } }
}

/** The bar over the coordinate results: RA, Dec and radius, Search and Close. */
export function CoordinateSearchBar({ onSearch, onClose }: { onSearch: (cone: Cone) => void; onClose: () => void }) {
  const m = useMessages()
  const [input, setInput] = useState<Record<ConeField, string>>({ ra: "", dec: "", radius: DEFAULT_RADIUS })
  const [shown, setShown] = useState<Partial<Record<ConeField, string>>>({})
  const set = (field: ConeField) => (value: string) => setInput((previous) => ({ ...previous, [field]: value }))
  const search = () => {
    const read = readCone(m, input)
    if ("cone" in read) {
      setShown({})
      onSearch(read.cone)
    } else setShown(read.errors)
  }
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault()
        search()
      }}
    >
      <FieldGroup
        label={m.targets_coordinates()}
        action={
          <>
            <ActionButton action={{ id: "coordinates-search", label: m.targets_coordinates_search(), kind: "primary", run: () => search() }} />
            <ActionButton action={{ id: "coordinates-close", label: m.verb_close(), run: () => onClose() }} />
          </>
        }
      >
        <TextField label={m.targets_coordinates_ra()} value={input.ra} onChange={set("ra")} autoFocus error={shown.ra} />
        <TextField label={m.targets_coordinates_dec()} value={input.dec} onChange={set("dec")} error={shown.dec} />
        <TextField label={m.targets_coordinates_radius()} value={input.radius} onChange={set("radius")} inputMode="decimal" error={shown.radius} />
      </FieldGroup>
    </form>
  )
}

/** A cone hit as the result the search action takes. The seed is a bundled catalogue; anything else is a saved library Target. */
export function hitResult(hit: TargetSearchHit): TargetsSearchResult {
  return {
    target: hit.candidate,
    favourite: false,
    source: hit.candidate.provenance.source === "seed" ? "catalogue" : "library",
    inMyTargets: false,
    matchedAlias: hit.matchedAlias,
  }
}

/** The coordinate results' columns: the Target and its separation from the point. */
export function coordinateColumns(m: Messages, pending: string | null): Column<TargetSearchHit>[] {
  return [
    {
      id: "designation",
      header: m.targets_designation(),
      rowHeader: true,
      truncate: true,
      truncateMin: "name",
      sortValue: (h) => h.candidate.designation,
      cell: (h) => (pending === h.candidate.id ? `${h.candidate.designation} · ${m.common_loading()}` : h.candidate.designation),
    },
    { id: "name", header: m.home_column_name(), truncate: true, sortValue: (h) => h.candidate.commonName, cell: (h) => h.candidate.commonName ?? "–" },
    { id: "type", header: m.targets_type(), truncate: true, sortValue: (h) => h.candidate.objectType, cell: (h) => h.candidate.objectType },
    {
      id: "separation",
      header: m.targets_coordinates_separation(),
      sortValue: (h) => h.separationDeg,
      cell: (h) => (h.separationDeg === null ? "–" : formatDegrees(h.separationDeg, 2)),
    },
  ]
}
