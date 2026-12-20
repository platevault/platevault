/**
 * The calibration diagram's groups from the library's records (068
 * CAL-FR-02/03/05, plan "Calibration diagram"): a Project's groups
 * (`project_inputs`), the night folders its next View places
 * (`project_apply_preview`), and each held session's pins as intake stored
 * them (`pix_session_intake`). It matches nothing: every state, source and
 * check is the library's, and a session whose pins are not read yet reads
 * as waiting, never as pinned.
 */
import type { ApplyPreview_Serialize, CriterionId, InputKind, InputRef, MatchCaution, PinHealth as StoredHealth, PinState_Serialize, ProjectCapture_Serialize, ProjectInputs_Serialize, SessionAdmission_Serialize, ViewPlanEntry } from "@/api/ipc"
import { formatDate, formatNight } from "@/lib/format"
import { type MessageRef, joinRefs, msg, verbatim } from "@/lib/i18n"
import { calibrationSourceLink } from "./calibration-choices"
import type { DiagramCalibration, DiagramGroup, DiagramNight } from "./calibration-diagram"
import { CRITERION_NAME, type CalibrationSource, type MatchCriterion, type MatchCriterionName, type MatchEvidence, type PinHealth, type PinKind } from "./calibration-model"
import { pathText } from "@/lib/path-text"
import { componentsKey, pathComponents } from "@/lib/native-path"

/** The kinds in the order a light set reads them. */
const ORDER: readonly PinKind[] = ["flat", "dark", "bias"]

const CRITERION: Record<CriterionId, MatchCriterionName> = {
  image_type: "image-type",
  camera: "camera",
  dimensions: "dimensions",
  binning: "binning",
  gain: "gain",
  offset: "offset",
  exposure: "exposure",
  set_temperature: "temperature",
  channel: "channel",
  optical_train: "optical-train",
  rig_version: "rig-version",
  rotation: "rotation",
  readout_mode: "readout-mode",
}

export interface DiagramWords {
  /** A raw calibration session's name, as a list names it. */
  session: (sessionId: string) => MessageRef
  /** A light session's observing night, `YYYY-MM-DD`, or null when its key names none. */
  night: (sessionId: string) => string | null
}

/**
 * Where an entry sits under `View/`: its night folder (`NIGHT_…`) and the
 * directory that holds that night, which is its group folder whatever the
 * Project's group and panel keywords are, or empty when the View has none.
 */
function folders(entry: ViewPlanEntry): { place: string | null; night: string | null; nightKey: string | null } {
  // Split and key on the native payload; `pathText` only words the night folder. The path is already relative to `View/`
  // (`ViewPlanEntry`), so every component is a real folder: a filter or group named `View` is one of them.
  const below = pathComponents(entry.path)
  const at = below.findIndex((p) => pathText(p).startsWith("NIGHT_"))
  if (at < 0) return { place: null, night: null, nightKey: null }
  return { place: below.slice(0, at + 1).map(componentsKey).join("/"), night: pathText(below[at]!), nightKey: componentsKey(below[at]!) }
}

/** The library's health of a pinned file, in the diagram's words: intact reads ok. */
export const HEALTH: Record<StoredHealth, PinHealth> = { intact: "ok", changed: "changed", missing: "missing" }

const dateOf = (stamp: string) => stamp.slice(0, 10)

function daysApart(a: string, b: string): number | null {
  const days = Math.round((Date.parse(`${dateOf(a)}T00:00:00Z`) - Date.parse(`${dateOf(b)}T00:00:00Z`)) / 86_400_000)
  return Number.isNaN(days) ? null : Math.abs(days)
}

/** The place a pin or suggestion names: a master version, or a raw calibration session. */
export function sourceOf(input: NonNullable<PinState_Serialize["target"]>["input"]): CalibrationSource {
  return input.form === "master" ? { type: "master", masterId: input.masterId, versionId: String(input.revision) } : { type: "raw", sessionId: input.sessionId }
}

/** Why matching only suggested a source, one caution each, as the library recorded it (CAL-AC-26). Flats count nights, darks and bias days. */
export function cautionRefs(kind: PinKind, cautions: readonly MatchCaution[]): MessageRef[] {
  return cautions.map((c): MessageRef => {
    switch (c.caution) {
      case "criterion_unknown":
        return msg("calibration_caution_unknown", { checks: joinRefs(c.criteria.map((id) => CRITERION_NAME[CRITERION[id]]), ", ") })
      case "outside_window":
        return kind === "flat" ? msg("calibration_caution_outside_nights", { count: c.window }) : msg("calibration_caution_outside_days", { count: c.window })
      case "age_unknown":
        return msg("calibration_caution_age_unknown")
      case "rotation_warning":
        return msg("calibration_caution_rotation", { degrees: c.degrees })
      case "temperature_drift":
        return msg("calibration_caution_temperature_drift", { degrees: c.degrees })
      case "unavailable":
        return msg("calibration_caution_unavailable")
      case "ranking_tie":
        return msg("calibration_caution_tie")
    }
  })
}

/** A value as JSON with its object keys sorted, so equal values read the same. */
const canonical = (value: unknown): string =>
  JSON.stringify(value, (_, v: unknown) => (v && typeof v === "object" && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) : v))

/** The cautions in full as one key: the same key is the same cautions, in any order; one added, removed or changed in any field, a tie included, is another key. */
export function cautionKey(cautions: readonly MatchCaution[]): string {
  return JSON.stringify(cautions.map(canonical).sort())
}

/** Why this match, as the library recorded it with the pin or suggestion; `night` is the lights' observing night. */
export function evidenceOf(target: NonNullable<PinState_Serialize["target"]>, night: string | null): MatchEvidence {
  const criteria: MatchCriterion[] = target.evaluation.criteria.map((c) => ({
    name: CRITERION[c.criterion],
    result: c.verdict,
    lightValue: verbatim(c.lightValue ?? "–"),
    calibrationValue: verbatim(c.inputValue ?? "–"),
  }))
  // A date the library doesn't record stays unknown: no interval is made up from it (068 CAL-FR-05).
  const captured = target.captured ?? null
  return { capturedAt: captured, apart: captured && night ? daysApart(night, captured) : null, rotationDeltaDeg: null, criteria }
}

/** A pinned or suggested source as a list names it: a master by its dated version, a raw set by its calibration session. */
export function sourceName(target: NonNullable<PinState_Serialize["target"]>, rawSession: (sessionId: string) => MessageRef): MessageRef {
  const { input, captured } = target
  if (input.form !== "master") return rawSession(input.sessionId)
  // The library records a calendar date: worded as that day, never moved by the time zone.
  const date = captured && (/^\d{4}-\d{2}-\d{2}$/.test(captured) ? formatNight(captured, true) : formatDate(captured))
  return date ? msg("calibrate_master_dated", { date, revision: input.revision }) : msg("calibrate_master_revision", { revision: input.revision })
}

function cell(kind: PinKind, admission: SessionAdmission_Serialize | undefined, unreadable: boolean, night: string | null, mixed: boolean, words: DiagramWords): DiagramCalibration {
  const waiting: DiagramCalibration = { kind, choice: { state: "waiting" }, source: null, link: null, master: null, evidence: null, health: "ok", mixed }
  // A pin read that failed reads as a read failure, never waiting or offline: the library may hold a pin the diagram could not read.
  if (!admission) return unreadable ? { ...waiting, health: "read-failed" } : waiting
  const pin = admission.calibration[kind]
  // A file on an offline drive makes no claim on integrity (it reads intact), so offline is read beside health and beats a pin that reads ok.
  const stored = HEALTH[admission.health[kind]]
  const health = stored === "ok" && admission.offline.includes(kind) ? "unreadable" : stored
  if (pin.state === "unresolved") return { ...waiting, health }
  if (pin.state === "declined") return { ...waiting, choice: { state: "none", by: pin.origin === "camera_default" ? "camera-default" : "user" }, health }
  const source = sourceOf(pin.target.input)
  const choice: DiagramCalibration["choice"] = pin.state === "pinned" ? { state: "pinned", by: pin.origin === "automatic" ? "matching" : "user" } : { state: "suggested" }
  return { kind, choice, source: sourceName(pin.target, words.session), link: source.type === "master" ? null : calibrationSourceLink(source), master: null, evidence: evidenceOf(pin.target, night), health, mixed }
}

/** One dark version a mixed settings key pins, and the sessions that pin it. */
export interface MixedDarkVersion {
  input: InputRef
  sessionIds: string[]
}

/** Per dark settings key (the Apply preview's `darkKeys`), the dark versions its included lights pin, across every filter and raw-set revision; mixed when one key has more than one. */
export function mixedDarkVersions(lights: readonly Pick<ProjectCapture_Serialize, "sessionId" | "inclusion">[], pins: ReadonlyMap<string, PinState_Serialize>, darkKeys: Readonly<Record<string, string>>): { mixed: boolean; versions: MixedDarkVersion[] } {
  const groups = new Map<string, Map<string, MixedDarkVersion>>()
  for (const sessionId of new Set(lights.filter((l) => l.inclusion.state === "included").map((l) => l.sessionId))) {
    const pin = pins.get(sessionId)
    const key = darkKeys[sessionId]
    if (pin?.state !== "pinned" || key === undefined) continue
    const input = pin.target.input
    const versions = groups.get(key) ?? new Map<string, MixedDarkVersion>()
    const id = input.form === "master" ? `master:${input.masterId}:${input.revision}` : `raw_set:${input.sessionId}:${input.groupingRevision}`
    const seen = versions.get(id)
    if (seen) seen.sessionIds.push(sessionId)
    else versions.set(id, { input, sessionIds: [sessionId] })
    groups.set(key, versions)
  }
  const mixed = [...groups.values()].filter((versions) => versions.size > 1)
  return { mixed: mixed.length > 0, versions: mixed.flatMap((versions) => [...versions.values()]) }
}

/**
 * One diagram group per Project group, in order. A session's night folder is
 * where the View places its lights; one the View doesn't place is left out.
 * Darks or bias placed inside a night folder mark that night, and the group,
 * as mixed (PREP-FR-16).
 */
export function diagramGroups(
  inputs: ProjectInputs_Serialize,
  preview: ApplyPreview_Serialize,
  admissions: ReadonlyMap<string, SessionAdmission_Serialize>,
  words: DiagramWords,
  unreadable: ReadonlySet<string> = new Set(),
): DiagramGroup[] {
  const sessionOf = new Map(inputs.desired.captures.map((c) => [c.captureKey, c.sessionId]))
  const placed = new Map<string, { night: string; nightKey: string; place: string; frames: number }>()
  // Keyed by the group folder and the night folder: a same-named night of another group holds its own darks.
  const mixedNights = new Map<string, Set<InputKind>>()
  for (const entry of preview.entries) {
    const { place, night, nightKey } = folders(entry)
    if (!night || !nightKey || place === null) continue
    if (entry.source.source === "light") {
      const sessionId = sessionOf.get(entry.source.captureKey)
      if (!sessionId) continue
      const seen = placed.get(sessionId) ?? { night, nightKey, place, frames: 0 }
      placed.set(sessionId, { ...seen, frames: seen.frames + 1 })
    } else if (entry.source.kind !== "flat") {
      const kinds = mixedNights.get(place) ?? new Set<InputKind>()
      kinds.add(entry.source.kind)
      mixedNights.set(place, kinds)
    }
  }
  const groups = [...inputs.desired.groups].sort((a, b) => a.position - b.position)
  return groups.map((group) => {
    const nights = new Map<string, DiagramNight>()
    const groupMixed = new Set<"dark" | "bias">()
    for (const member of inputs.desired.sessions.filter((s) => s.groupId === group.id)) {
      const at = placed.get(member.sessionId)
      if (!at) continue
      const night = words.night(member.sessionId)
      const mixedHere = mixedNights.get(at.place) ?? new Set<InputKind>()
      for (const kind of mixedHere) if (kind === "dark" || kind === "bias") groupMixed.add(kind)
      const block = nights.get(at.nightKey) ?? { folder: at.night, night: night ?? at.night.replace(/^NIGHT_/, "").slice(0, 10), lights: [] }
      block.lights.push({
        sessionId: member.sessionId,
        session: words.session(member.sessionId),
        link: { to: "/sessions/$sessionId", params: { sessionId: member.sessionId } },
        frames: at.frames,
        offline: 0,
        calibration: ORDER.map((kind) => cell(kind, admissions.get(member.sessionId), unreadable.has(member.sessionId), night, mixedHere.has(kind), words)),
      })
      nights.set(at.nightKey, block)
    }
    const folder = inputs.folders.find((f) => f.groupId === group.id)?.folder ?? null
    return {
      id: group.id,
      name: group.name,
      panel: group.panel,
      folder,
      nights: [...nights.values()].sort((a, b) => a.folder.localeCompare(b.folder)),
      mixed: (["dark", "bias"] as const).filter((k) => groupMixed.has(k)),
    }
  })
}
