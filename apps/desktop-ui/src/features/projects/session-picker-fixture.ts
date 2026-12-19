/** Picker rows built from Library session reads, shared by the picker's unit tests. */
import type { Asset_Serialize, Availability, PickerRow as ReadRow, SessionDetail_Serialize } from "@/api/ipc"
import { type PickerRow, pickerRow } from "./session-picker-model"

export function asset(id: string, availability: Availability, over: Partial<Asset_Serialize["effective"]> = {}): Asset_Serialize {
  return {
    id,
    availability,
    effective: { object: "NGC 7000", width: 6248, height: 4176, binningX: 1, gain: 100, offset: 50, setTemperatureC: -10, dateObs: "2026-09-18T21:00:00Z", ...over },
  } as unknown as Asset_Serialize
}

export interface Opts {
  id: string
  night?: string
  filter?: string
  availability?: Availability
  assets?: Asset_Serialize[]
  qualities?: ("usable" | "unusable" | "unreviewed")[]
  framing?: { raDeg: number | null; decDeg: number | null; skyAngleDeg?: number | null; field?: { widthDeg: number | null; heightDeg: number | null } | null } | null
  blocked?: string | null
  /** Overrides of the Library read's row: separation, overlap, field of view, group, what the add brings. */
  read?: Partial<ReadRow>
  exposureS?: number
  dateBasis?: string
}

export function row(o: Opts): PickerRow {
  const qualities = o.qualities ?? ["usable", "usable"]
  const assets = o.assets ?? qualities.map((_, i) => asset(`${o.id}-a${i}`, o.availability ?? "available"))
  const detail = {
    summary: {
      session: { id: o.id, key: `capture-v1|type=light|night=${o.night ?? "2026-09-18"}@x|filter=${o.filter ?? "Ha"}|exposure_s=${o.exposureS ?? 300}`, framing: o.framing === undefined ? { raDeg: 314.8, decDeg: 44.6, skyAngleDeg: 10, field: null } : o.framing, dateBasis: o.dateBasis ?? null },
      locationIds: ["loc-1"],
      availability: o.availability ?? "available",
      lastObservedAt: "2026-10-01T00:00:00Z",
    },
    assets,
    members: qualities.map((q, i) => ({ copies: [assets[i]!.id], contentSha256: null, applicableQuality: q, copyQualities: { [assets[i]!.id]: q }, duplicateCandidate: false })),
  } as unknown as SessionDetail_Serialize
  const read: ReadRow = {
    sessionId: o.id,
    targetId: "t-ngc7000",
    targetDesignation: "NGC 7000",
    rigId: "rig-redcat",
    rigName: "RedCat",
    suggested: true,
    addsTarget: false,
    addsRig: false,
    basis: { groupingRevision: 1, calibrationGeneration: 1 },
    decisionRevision: 4,
    blockers: [],
    fov: null,
    separationDeg: null,
    overlapPercent: null,
    joins: { groupId: "g1", name: "RedCat · Framing 1", framingUnknown: false },
    ...o.read,
  }
  return pickerRow({ read, detail, label: o.id, blocked: o.blocked ?? null })
}

/** A read's field of view from the header. */
export const HEADER_FOV: ReadRow["fov"] = { field: { widthDeg: 5.38, heightDeg: 3.6 }, provenance: "header" }
