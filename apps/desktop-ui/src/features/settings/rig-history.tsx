/**
 * A rig's dated versions (PLAN-EQ-FR-07; D-W102, D-W104). The library keeps
 * them (`library_list_rig_versions`, `library_add_rig_version`); nothing here
 * recomputes a session's version or rewrites an old one.
 *
 * - `VersionsCell`: the current version's start date, with every version and
 *   its components in a preview.
 * - `opticsOf` and `sameOptics`: what a rig save would record, and whether it
 *   differs from the current version, so a rename starts no version.
 * - `usedBy`: which rigs select each camera, telescope, reducer and filter
 *   record, from the versions and the filter lists the page read.
 */
import type { UseQueryResult } from "@tanstack/react-query"
import type { Camera, OpticsSignature, Reducer, Rig, RigVersion_Serialize, Telescope } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { StepLink } from "@/components/app/contracts"
import { ActionError } from "@/components/app/feedback"
import { UsedByPreview } from "@/components/app/previews"
import { formatNight, numberText } from "@/lib/format"
import { readFailureText } from "@/components/app/run-result"

/** Today as the user's calendar reads it: a new version's default start date. */
export function today(now = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0")
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`
}

/** A real calendar date written YYYY-MM-DD. */
export function isDate(text: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(text)) return false
  const [year, month, day] = text.split("-").map(Number) as [number, number, number]
  const date = new Date(Date.UTC(year, month - 1, day))
  return date.getUTCFullYear() === year && date.getUTCMonth() === month - 1 && date.getUTCDate() === day
}

/** The latest version: versions come oldest first. */
export function currentVersion(versions: readonly RigVersion_Serialize[] | undefined): RigVersion_Serialize | undefined {
  return versions?.[versions.length - 1]
}

/** The optics a rig save records; the focal length as the library writes a decimal. */
export function opticsOf(cameraId: string | null, telescopeId: string | null, focalLengthMm: number | null, reducerId: string | null): OpticsSignature {
  return { cameraId, telescopeId, focalLengthMm: focalLengthMm === null ? null : String(focalLengthMm), reducerId }
}

export function sameOptics(a: OpticsSignature, b: OpticsSignature): boolean {
  return a.cameraId === b.cameraId && a.telescopeId === b.telescopeId && a.focalLengthMm === b.focalLengthMm && a.reducerId === b.reducerId
}

/** Opens the rig's row on Settings › Equipment: `?rigId=` marks it current and focuses it (equipment-page.tsx), as Locations does `?locationId=`. */
export const rigLink = (rig: Rig): StepLink => ({ to: "/settings/equipment", search: { rigId: rig.equipment.id } })

/** Each record id with the rigs that select it: cameras, telescopes and reducers through any version, filters through the list. */
export function usedBy(rigs: readonly Rig[], versions: ReadonlyMap<string, readonly RigVersion_Serialize[]>): Map<string, Rig[]> {
  const users = new Map<string, Rig[]>()
  const add = (id: string | null, rig: Rig) => {
    if (id === null) return
    const list = users.get(id) ?? []
    if (!list.includes(rig)) list.push(rig)
    users.set(id, list)
  }
  for (const rig of rigs) {
    for (const version of versions.get(rig.equipment.id) ?? []) {
      add(version.optics.cameraId, rig)
      add(version.optics.telescopeId, rig)
      add(version.optics.reducerId, rig)
    }
    for (const filter of rig.filters.filters) add(filter.id, rig)
  }
  return users
}

export interface Components {
  cameras: readonly Camera[]
  telescopes: readonly Telescope[]
  reducers: readonly Reducer[]
}

function opticsText(optics: OpticsSignature, components: Components): string[] {
  const camera = components.cameras.find((c) => c.id === optics.cameraId)
  const telescope = components.telescopes.find((t) => t.id === optics.telescopeId)
  const reducer = components.reducers.find((r) => r.id === optics.reducerId)
  const focal = optics.focalLengthMm === null ? null : Number(optics.focalLengthMm)
  return [camera ? (camera.alias ?? camera.model) : null, telescope?.name ?? null, reducer?.name ?? null, focal === null ? null : `${numberText(focal)} mm`].filter((part): part is string => part !== null)
}

/** The current version's start date; the preview lists every version, oldest first, with its components. */
export function VersionsCell({ rig, versions, components }: { rig: Rig; versions: UseQueryResult<RigVersion_Serialize[]> | undefined; components: Components }) {
  const m = useMessages()
  if (versions?.isError) return <ActionError message={readFailureText(m, versions.error)} onRetry={() => void versions.refetch()} retryVariant="ghost" />
  const list = versions?.data
  const current = currentVersion(list)
  if (!list || !current) return "–"
  const line = (version: RigVersion_Serialize) => {
    const night = formatNight(version.validFrom, true)
    const parts = opticsText(version.optics, components).join(" · ") || "–"
    return `${version === current ? m.equipment_version_current({ night }) : night} · ${parts}`
  }
  return <UsedByPreview label={formatNight(current.validFrom, true)} link={rigLink(rig)} items={[...list].reverse().map((version) => ({ label: line(version) }))} />
}
