/** Picker rows built from Library session reads, shared by the picker's unit tests. */
import type { Asset_Serialize, Availability, Equipment, ProjectSuggestion, SessionDetail_Serialize } from "@/api/ipc"
import { type Footprint, type PickerRow, pickerRow } from "./session-picker-model"

export const TARGET = { raDeg: 314.75, decDeg: 44.5, frame: "icrs" }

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
  equipment?: Equipment
  framings?: Footprint[]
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
    members: qualities.map((q, i) => ({ copies: [assets[i]!.id], contentSha256: null, applicableQuality: q, duplicateCandidate: false })),
  } as unknown as SessionDetail_Serialize
  const suggestion: ProjectSuggestion = { sessionId: o.id, subjectId: "sub", targetId: "tgt_ngc7000", rigId: "rig-redcat", basis: { groupingRevision: 1, calibrationGeneration: 1 }, blockers: [] }
  return pickerRow({ suggestion, detail, label: o.id, rigName: "RedCat", subjectName: "NGC 7000", equipment: o.equipment, target: TARGET, framings: o.framings, blocked: o.blocked ?? null })
}

export const REDCAT: Equipment = { id: "rig-redcat", name: "RedCat", camera: "ASI2600MM", telescope: "RedCat 51", focalLengthMm: 250, pixelSizeUm: 3.76, sensorWidthPx: 6248, sensorHeightPx: 4176, colorKind: "mono", decisionRevision: 1, state: "confirmed", provenance: "user" } as unknown as Equipment
