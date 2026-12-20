/**
 * The Project's calibration diagram from the library's records (068
 * CAL-FR-02/03/05, J23 S1–S3): one group per Project group, its night
 * folders from the View plan, and each held session's flat, dark and bias
 * pin as the library stores it.
 */
import { describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, PinState_Serialize, ProjectInputs_Serialize, SessionAdmission_Serialize, ViewPlanEntry } from "@/api/ipc"
import { formatDate } from "@/lib/format"
import { m, say, verbatim } from "@/lib/i18n"
import { diagramGroups, mixedDarkVersions } from "./calibration-from-library"

const P = "p"
const G1 = "g1"
const S1 = "s1"
const S2 = "s2"
const RAW = "raw-flats"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

function inputs(): ProjectInputs_Serialize {
  const member = (sessionId: string) => ({ sessionId, groupId: G1, placement: "framing" as const, targetId: "t", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } })
  return {
    desired: {
      projectId: P,
      revision: 1,
      lifecycle: "open",
      settings: { mode: "symlinks", keywords: null, profileId: null, parent: null },
      groups: [{ id: G1, rigId: "r", name: "RedCat 51 / ASI2600MM", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: ["t"] }],
      sessions: [member(S1), member(S2)],
      captures: [
        { captureKey: "c1", sessionId: S1, copies: [], inclusion: { state: "included", basis: "default" }, qualityWhenAdded: "unknown" },
        { captureKey: "c2", sessionId: S1, copies: [], inclusion: { state: "included", basis: "default" }, qualityWhenAdded: "unknown" },
        { captureKey: "c3", sessionId: S2, copies: [], inclusion: { state: "included", basis: "default" }, qualityWhenAdded: "unknown" },
      ],
    },
    keywords: { group: "GROUP", panel: "PANEL" },
    folders: [{ groupId: G1, folder: null }],
    pending: [],
    suggestions: [],
    panels: [],
    panelOffers: [],
    heldFrames: [],
  } as unknown as ProjectInputs_Serialize
}

const light = (captureKey: string, display: string): ViewPlanEntry => ({ path: path(display), source: { source: "light", captureKey, assetId: captureKey }, placement: { kind: "symlink" }, sizeBytes: 10 }) as unknown as ViewPlanEntry
const dark = (display: string): ViewPlanEntry => ({ path: path(display), source: { source: "master", kind: "dark", masterId: "mst", revision: 2 }, placement: { kind: "symlink" }, sizeBytes: 10 }) as unknown as ViewPlanEntry

function preview(entries: ViewPlanEntry[]): ApplyPreview_Serialize {
  return { projectId: P, desiredRevision: 1, appliedGeneration: null, basisDigest: "d", projectFolder: path("/p/NGC 7000 HOO"), mode: "symlinks", entries, footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [] }
}

const target = { captured: "2026-09-16T21:00:00Z", files: [], evaluation: { verdict: "unknown", criteria: [{ criterion: "optical_train", verdict: "unknown", lightValue: "RedCat", inputValue: null, lightSource: null, inputSource: null }], evidence: [] } }
const flatPin: PinState_Serialize = { state: "suggested", target: { ...target, input: { form: "raw_set", sessionId: RAW, groupingRevision: 1 } }, cautions: [] } as unknown as PinState_Serialize
const darkPin: PinState_Serialize = { state: "pinned", origin: "automatic", target: { ...target, input: { form: "master", masterId: "mst", revision: 2 }, evaluation: { verdict: "compatible", criteria: [], evidence: [] } } } as unknown as PinState_Serialize

function admission(sessionId: string, over: Partial<Record<"dark" | "flat" | "bias", PinState_Serialize>> = {}): SessionAdmission_Serialize {
  return {
    intake: {} as SessionAdmission_Serialize["intake"],
    calibration: { sessionId, generation: 1, matchingPending: false, dark: darkPin, flat: flatPin, bias: { state: "declined", origin: "camera_default" }, ...over } as SessionAdmission_Serialize["calibration"],
    health: { dark: "intact", flat: "intact", bias: "intact" },
    offline: [],
    blockers: [],
  }
}

const words = { session: (id: string) => verbatim(`session ${id}`), night: (id: string) => (id === S1 ? "2026-09-18" : "2026-09-20") }

describe("diagramGroups", () => {
  it("puts each held session in its night folder with the frames the View places for it", () => {
    const groups = diagramGroups(
      inputs(),
      preview([light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits"), light("c2", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/b.fits"), light("c3", "/p/NGC 7000 HOO/View/NIGHT_2026-09-20/Lights/OIII/c.fits")]),
      new Map([[S1, admission(S1)], [S2, admission(S2)]]),
      words,
    )
    expect(groups).toHaveLength(1)
    expect(groups[0]!.folder).toBeNull()
    expect(groups[0]!.nights.map((n) => [n.folder, n.night, n.lights.map((l) => [l.sessionId, l.frames])])).toEqual([
      ["NIGHT_2026-09-18", "2026-09-18", [[S1, 2]]],
      ["NIGHT_2026-09-20", "2026-09-20", [[S2, 1]]],
    ])
  })

  it("reads each kind's pin as stored: a suggested raw flat with its open check, a pinned master dark, No bias by camera default", () => {
    const groups = diagramGroups(inputs(), preview([light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits")]), new Map([[S1, admission(S1)]]), words)
    const cells = groups[0]!.nights[0]!.lights[0]!.calibration
    expect(cells.map((c) => c.kind)).toEqual(["flat", "dark", "bias"])
    const [flat, dark, bias] = cells
    expect(flat!.choice).toEqual({ state: "suggested" })
    expect(flat!.link).toEqual({ to: "/sessions/$sessionId", params: { sessionId: RAW } })
    expect(say(m, flat!.source!)).toBe(`session ${RAW}`)
    expect(flat!.evidence!.criteria).toEqual([{ name: "optical-train", result: "unknown", lightValue: verbatim("RedCat"), calibrationValue: verbatim("–") }])
    expect(flat!.evidence!.apart).toBe(2)
    expect(dark!.choice).toEqual({ state: "pinned", by: "matching" })
    expect(dark!.link).toBeNull()
    expect(say(m, dark!.source!)).toBe(m.calibrate_master_dated({ date: formatDate("2026-09-16T21:00:00Z"), revision: 2 }))
    expect(bias!.choice).toEqual({ state: "none", by: "camera-default" })
    expect(bias!.source).toBeNull()
  })

  it("keeps every folder of a relative entry: a filter folder named View is not the View root", () => {
    const groups = diagramGroups(inputs(), preview([light("c1", "NIGHT_2026-09-18/Lights/View/a.fits")]), new Map([[S1, admission(S1)]]), words)
    expect(groups[0]!.nights.map((n) => [n.folder, n.lights.map((l) => [l.sessionId, l.frames])])).toEqual([["NIGHT_2026-09-18", [[S1, 1]]]])
  })

  it("reads a session whose pins are not read yet as waiting, never as pinned", () => {
    const groups = diagramGroups(inputs(), preview([light("c3", "/p/NGC 7000 HOO/View/NIGHT_2026-09-20/Lights/OIII/c.fits")]), new Map(), words)
    expect(groups[0]!.nights[0]!.lights[0]!.calibration.map((c) => c.choice.state)).toEqual(["waiting", "waiting", "waiting"])
  })

  it("marks darks that sit in a night folder as mixed for that night and the group", () => {
    const groups = diagramGroups(
      inputs(),
      preview([light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits"), dark("/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Darks/master.xisf")]),
      new Map([[S1, admission(S1)]]),
      words,
    )
    expect(groups[0]!.mixed).toEqual(["dark"])
    expect(groups[0]!.nights[0]!.lights[0]!.calibration.find((c) => c.kind === "dark")!.mixed).toBe(true)
  })

  it("reads a changed pinned dark as changed, over its pin", () => {
    const changed = { ...admission(S1), health: { dark: "changed" as const, flat: "intact" as const, bias: "intact" as const } }
    const groups = diagramGroups(inputs(), preview([light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits")]), new Map([[S1, changed]]), words)
    expect(groups[0]!.nights[0]!.lights[0]!.calibration.map((c) => c.health)).toEqual(["ok", "changed", "ok"])
  })

  it("keeps a group with no session in the next View as an empty group", () => {
    const empty = inputs()
    empty.desired.sessions = []
    expect(diagramGroups(empty, preview([]), new Map(), words)[0]!.nights).toEqual([])
  })

  it.each(["GROUP", "SET"])("marks a mixed dark only in the group whose night folder holds it, not a same-named night of another group (%s_ folders)", (keyword) => {
    const two = inputs()
    two.keywords = { ...two.keywords, group: keyword }
    const G2 = "g2"
    two.desired.groups = [...two.desired.groups, { ...two.desired.groups[0]!, id: G2, name: "Second rig", position: 1 }]
    two.desired.sessions = two.desired.sessions.map((s) => (s.sessionId === S2 ? { ...s, groupId: G2 } : s))
    const sameNight = { ...words, night: () => "2026-09-18" }
    const groups = diagramGroups(
      two,
      preview([
        light("c1", `/p/NGC 7000 HOO/View/${keyword}_A/NIGHT_2026-09-18/Lights/Ha/a.fits`),
        light("c3", `/p/NGC 7000 HOO/View/${keyword}_B/NIGHT_2026-09-18/Lights/Ha/c.fits`),
        dark(`/p/NGC 7000 HOO/View/${keyword}_A/NIGHT_2026-09-18/Darks/master.xisf`),
      ]),
      new Map([[S1, admission(S1)], [S2, admission(S2)]]),
      sameNight,
    )
    expect(groups.map((g) => g.mixed)).toEqual([["dark"], []])
    expect(groups[1]!.nights[0]!.lights[0]!.calibration.find((c) => c.kind === "dark")!.mixed).toBe(false)
  })

  it("reads a missing capture date or night as unknown, never as 0 days apart", () => {
    const undated = { ...darkPin, target: { ...(darkPin as { target: object }).target, captured: null } } as unknown as PinState_Serialize
    const noNight = { ...words, night: () => null }
    const entry = light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits")
    const [, dark1] = diagramGroups(inputs(), preview([entry]), new Map([[S1, admission(S1, { dark: undated })]]), words)[0]!.nights[0]!.lights[0]!.calibration
    expect(dark1!.evidence).toMatchObject({ capturedAt: null, apart: null })
    expect(say(m, dark1!.source!)).toBe(m.calibrate_master_revision({ revision: 2 }))
    const [flat2] = diagramGroups(inputs(), preview([entry]), new Map([[S1, admission(S1)]]), noNight)[0]!.nights[0]!.lights[0]!.calibration
    expect(flat2!.evidence).toMatchObject({ capturedAt: "2026-09-16T21:00:00Z", apart: null })
  })

  it("names a master by its dated version when the library records its capture date", () => {
    const [, dark1] = diagramGroups(inputs(), preview([light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits")]), new Map([[S1, admission(S1)]]), words)[0]!.nights[0]!.lights[0]!.calibration
    expect(say(m, dark1!.source!)).toBe(m.calibrate_master_dated({ date: formatDate("2026-09-16T21:00:00Z"), revision: 2 }))
  })

  it("reads a session whose pins could not be read as a read failure, never as waiting", () => {
    const groups = diagramGroups(inputs(), preview([light("c3", "/p/NGC 7000 HOO/View/NIGHT_2026-09-20/Lights/OIII/c.fits")]), new Map(), words, new Set([S2]))
    expect(groups[0]!.nights[0]!.lights[0]!.calibration.map((c) => c.health)).toEqual(["read-failed", "read-failed", "read-failed"])
  })
})

describe("diagramGroups offline", () => {
  it("reads a pinned file on an offline drive as offline, not pinned", () => {
    const entry = light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits")
    const offline = { ...admission(S1), offline: ["dark" as const] }
    const [flat, dark] = diagramGroups(inputs(), preview([entry]), new Map([[S1, offline]]), words)[0]!.nights[0]!.lights[0]!.calibration
    expect(dark).toMatchObject({ choice: { state: "pinned" }, health: "unreadable" })
    expect(flat!.health).toBe("ok")
  })

  it("keeps a changed or missing pin over offline", () => {
    const entry = light("c1", "/p/NGC 7000 HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits")
    const both = { ...admission(S1), offline: ["dark" as const], health: { dark: "missing" as const, flat: "intact" as const, bias: "intact" as const } }
    const [, dark] = diagramGroups(inputs(), preview([entry]), new Map([[S1, both]]), words)[0]!.nights[0]!.lights[0]!.calibration
    expect(dark!.health).toBe("missing")
  })
})

describe("mixedDarkVersions", () => {
  const capture = (sessionId: string, included = true) => ({ sessionId, inclusion: included ? { state: "included", basis: "default" } : { state: "excluded", basis: "user" } }) as Parameters<typeof mixedDarkVersions>[0][number]
  const master = (revision: number) => ({ state: "pinned", origin: "automatic", target: { input: { form: "master", masterId: "mst", revision } } }) as unknown as PinState_Serialize
  const rawSet = (groupingRevision: number) => ({ state: "pinned", origin: "automatic", target: { input: { form: "raw_set", sessionId: "darks", groupingRevision } } }) as unknown as PinState_Serialize
  const HA = "ha-night-1"
  const HA2 = "ha-night-2"
  const OIII = "oiii-night-1"
  const SAME = 'cam|Some("300")|None|None|None'
  it.each([
    { name: "same version on all lights", lights: [capture(HA), capture(HA2), capture(OIII)], pins: [[HA, master(3)], [HA2, master(3)], [OIII, master(3)]], mixed: false, versions: 0 },
    { name: "two versions on the same filter", lights: [capture(HA), capture(HA2)], pins: [[HA, master(3)], [HA2, master(4)]], mixed: true, versions: 2 },
    { name: "two versions across filters", lights: [capture(HA), capture(OIII)], pins: [[HA, master(3)], [OIII, master(4)]], mixed: true, versions: 2 },
    { name: "two versions across raw-set revisions", lights: [capture(HA), capture(HA2)], pins: [[HA, rawSet(3)], [HA2, rawSet(4)]], mixed: true, versions: 2 },
    { name: "the second light excluded", lights: [capture(HA), capture(HA2, false)], pins: [[HA, master(3)], [HA2, master(4)]], mixed: false, versions: 0 },
    { name: "different cameras with different versions", lights: [capture(HA), capture(HA2)], pins: [[HA, master(3)], [HA2, master(4)]], keys: { [HA2]: 'cam2|Some("300")|None|None|None' }, mixed: false, versions: 0 },
    { name: "a refused layout", lights: [capture(HA), capture(OIII)], pins: [[HA, master(3)], [OIII, master(4)]], mixed: true, versions: 2 },
    { name: "different settings with different versions", lights: [capture(HA), capture(HA2)], pins: [[HA, master(3)], [HA2, master(4)]], keys: { [HA2]: "cam|Some(\"600\")|None|None|None" }, mixed: false, versions: 0 },
    { name: "same settings with two versions on different filters", lights: [capture(HA), capture(HA2), capture(OIII)], pins: [[HA, master(3)], [HA2, master(5)], [OIII, master(4)]], keys: { [HA2]: "cam|Some(\"600\")|None|None|None" }, mixed: true, versions: 2 },
    { name: "a light whose flat is unresolved still counts its dark pin", lights: [capture(HA), capture(HA2)], pins: [[HA, master(3)], [HA2, master(4)]], keys: { [HA2]: SAME }, mixed: true, versions: 2 },
  ] as const)("$name", ({ lights, pins, mixed, versions, ...row }) => {
    const keys: Record<string, string> = { [HA]: SAME, [HA2]: SAME, [OIII]: SAME, ...("keys" in row ? row.keys : {}) }
    const result = mixedDarkVersions(lights, new Map(pins as unknown as [string, PinState_Serialize][]), keys)
    expect(result.mixed).toBe(mixed)
    expect(result.versions).toHaveLength(versions)
  })
})
