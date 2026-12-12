/**
 * The Planned view's calendar: seven night columns, one colour per Target on
 * every night, empty nights without text, each window's bar placed inside its
 * night's dark period, no line marked by default, details on hover and focus,
 * and a sideways scroll instead of folded columns.
 */
import { cleanup, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { PlanCalendarReview_Serialize } from "@/api/ipc"
import { siteTimeRange } from "@/components/domain/sky-lines"
import { m } from "@/lib/i18n"
import { darkPlacement } from "@/components/domain/night-calendar"
import { PlannedCalendar, plannedNights } from "./planned-calendar"

const TZ = "Europe/Amsterdam"
const NIGHTS = ["2026-10-29", "2026-10-30", "2026-10-31", "2026-11-01", "2026-11-02", "2026-11-03", "2026-11-04"]

function window(targetId: string, night: string, startUtc: string, endUtc: string) {
  return { key: `${targetId}-${startUtc}`, startUtc, endUtc, startLocal: startUtc, endLocal: endUtc, timeZone: TZ, durationMinutes: (Date.parse(endUtc) - Date.parse(startUtc)) / 60_000, night, siteName: "Backyard", peakAltitudeDeg: 71.4 }
}
function dark(night: string) {
  const next = new Date(Date.parse(`${night}T00:00:00Z`) + 86_400_000).toISOString().slice(0, 10)
  return { startUtc: `${night}T18:00:00Z`, endUtc: `${next}T04:00:00Z`, startLocal: "", endLocal: "" }
}
function snap(targetId: string, designation: string, windows: ReturnType<typeof window>[], moonLimits: { night: string; band: string }[] = []) {
  return { targetId, designation, windows, moonLimits: moonLimits.map((l) => ({ ...l, moon: {} })) }
}

const M31 = [window("t-m31", "2026-10-29", "2026-10-29T20:00:00Z", "2026-10-29T23:00:00Z"), window("t-m31", "2026-10-31", "2026-10-31T23:00:00Z", "2026-11-01T01:30:00Z")]
const M33 = [window("t-m33", "2026-10-29", "2026-10-29T21:00:00Z", "2026-10-30T02:00:00Z")]
const REVIEW = {
  planned: [
    { targetId: "t-m31", designation: "M 31" },
    { targetId: "t-m33", designation: "M 33" },
  ],
  snapshots: [snap("t-m31", "M 31", M31, [{ night: "2026-10-29", band: "Ha" }]), snap("t-m33", "M 33", M33)],
  snapshotDigest: "d",
  suggestedFileName: "p.ics",
  nights: NIGHTS.map((night) => ({ night, darkness: dark(night) })),
  moonSeparations: [{ key: M31[0]!.key, moonSeparationDeg: 48.6 }],
  bands: [
    {
      targetId: "t-m31",
      nights: [
        { night: "2026-10-29", band: "OIII", moon: {}, grade: "good", windows: [window("t-m31", "2026-10-29", "2026-10-29T20:00:00Z", "2026-10-29T23:00:00Z")], clearMinutes: 180 },
        { night: "2026-10-29", band: "Ha", moon: {}, grade: "poor", windows: [], clearMinutes: 0 },
      ],
    },
  ],
} as unknown as PlanCalendarReview_Serialize

function renderCalendar() {
  render(<PlannedCalendar label="Planned windows" nights={plannedNights(REVIEW)} onOpenTarget={() => {}} />)
  return screen.getByRole("region", { name: "Planned windows" })
}
const column = (night: string) => document.querySelector<HTMLElement>(`[data-week-night="${night}"]`)!
const lines = (night: string) => [...column(night).querySelectorAll<HTMLElement>("[data-week-line]")]

describe("PlannedCalendar", () => {
  const original = globalThis.ResizeObserver
  beforeAll(() => {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  })
  afterAll(() => {
    globalThis.ResizeObserver = original
  })
  afterEach(cleanup)

  it("shows one column per night of the plan, and an empty night with no text", () => {
    renderCalendar()
    expect(document.querySelectorAll("[data-week-night]")).toHaveLength(7)
    const empty = column("2026-10-30").querySelector("[data-week-cell]")!
    expect(empty.textContent).toBe("")
    expect(empty.children).toHaveLength(0)
  })

  it("lists each window with the Target's name, its band and its time range, the Target keeping one colour on every night", () => {
    renderCalendar()
    const [m31, m33] = lines("2026-10-29")
    expect(m31).toHaveTextContent("M 31")
    expect(m31).toHaveTextContent("Ha")
    expect(m31).toHaveTextContent(siteTimeRange(M31[0]!.startUtc, M31[0]!.endUtc, TZ))
    expect(m33).toHaveTextContent("M 33")
    const colour = (line: HTMLElement) => line.querySelector("[data-week-colour]")!.getAttribute("data-week-colour")
    const later = lines("2026-10-31")[0]!
    expect(colour(later)).toBe(colour(m31!))
    expect(colour(m33!)).not.toBe(colour(m31!))
    // The name sits beside the colour: colour is never the only cue.
    expect(m31!.querySelector("[data-week-colour]")!.nextElementSibling).toHaveTextContent("M 31")
  })

  it("lists each filter's own windows and imaging time under the Target's line, and the night's imaging time", () => {
    renderCalendar()
    const [m31, m33] = lines("2026-10-29")
    const rows = [...m31!.querySelectorAll<HTMLElement>("[data-week-row]")].map((row) => row.textContent)
    expect(rows).toEqual(["OIII good · 21:00-00:00 CET · 3h", "Ha poor · No window"])
    expect(m33!.querySelectorAll("[data-week-row]")).toHaveLength(0)
    // 20:00-23:00 and 21:00-02:00 UTC cover six hours together; an empty night shows no total.
    expect(column("2026-10-29").querySelector("[data-week-total]")).toHaveTextContent("Imaging 6h")
    expect(column("2026-10-30").querySelector("[data-week-total]")).toBeNull()
    expect(lines("2026-10-31")[0]!.querySelectorAll("[data-week-row]")).toHaveLength(0)
  })

  it("counts minutes two Targets share once in the night's imaging time", () => {
    const ha = snap("t-ha", "Ha target", [window("t-ha", "2026-10-29", "2026-10-29T20:00:00Z", "2026-10-29T22:00:00Z")])
    const oiii = snap("t-oiii", "OIII target", [window("t-oiii", "2026-10-29", "2026-10-29T20:00:00Z", "2026-10-29T22:00:00Z")])
    const night = (snapshots: ReturnType<typeof snap>[]) =>
      plannedNights({ ...REVIEW, bands: [], snapshots } as unknown as PlanCalendarReview_Serialize).find((n) => n.night === "2026-10-29")!.minutes
    expect(night([ha])).toBe(120)
    expect(night([ha, oiii])).toBe(120)
  })

  it("places each window's bar inside its night's dark period", () => {
    renderCalendar()
    // Dark 18:00 to 04:00 (10 h); M 31 from 20:00 to 23:00: 20% in, 30% wide.
    const bar = lines("2026-10-29")[0]!.querySelector<HTMLElement>("[data-week-bar]")!
    expect(Number.parseFloat(bar.style.left)).toBeCloseTo(20, 5)
    expect(Number.parseFloat(bar.style.width)).toBeCloseTo(30, 5)
    expect(darkPlacement({ startUtc: "2026-10-29T17:00:00Z", endUtc: "2026-10-30T05:00:00Z" }, dark("2026-10-29"))).toEqual({ left: 0, width: 100 })
  })

  it("keeps a line's name, band and time on one line, the name truncating first", () => {
    renderCalendar()
    const line = lines("2026-10-29")[0]!
    const name = line.querySelector<HTMLElement>("[data-week-name]")!
    const row = name.parentElement!
    const time = siteTimeRange(M31[0]!.startUtc, M31[0]!.endUtc, TZ)
    expect([...row.children].map((c) => c.textContent)).toEqual(["", "M 31", "Ha", time])
    // Only the name may shrink: everything beside it keeps its width.
    expect(name).toHaveClass("min-w-0", "truncate")
    for (const other of [...row.children].filter((c) => c !== name)) expect(other).toHaveClass("shrink-0")
  })

  it("draws its nights in the calendar grid Home uses", () => {
    renderCalendar()
    const table = screen.getByRole("table", { name: "Planned windows" })
    expect(within(table).getAllByRole("columnheader")).toHaveLength(7)
    expect(within(table).getAllByRole("cell")).toHaveLength(7)
  })

  it("marks no line as selected or active until the user acts", () => {
    renderCalendar()
    for (const line of document.querySelectorAll<HTMLElement>("[data-week-line], [data-week-cell] > li")) {
      expect(line).not.toHaveAttribute("aria-selected")
      expect(line).not.toHaveAttribute("aria-current")
      expect(line).not.toHaveAttribute("data-active")
      // Only hover and focus colour a line; no resting background.
      expect(line.className.split(/\s+/).filter((c) => c.startsWith("bg-"))).toEqual([])
    }
  })

  it("shows a line's altitude and Moon separation on keyboard focus and on hover", async () => {
    const region = renderCalendar()
    const user = userEvent.setup()
    region.focus()
    await user.tab()
    expect(lines("2026-10-29")[0]).toHaveFocus()
    const card = await screen.findByText(m.plan_moon_away({ separation: 49 }), {}, { timeout: 2000 })
    expect(card).toBeInTheDocument()
    expect(screen.getByText(m.plan_event_max_alt({ altitude: 71 }))).toBeInTheDocument()
    await user.keyboard("{Escape}")
    await user.click(document.body)
    await user.hover(lines("2026-10-31")[0]!)
    // The later M 31 window has no Moon separation: its card says so with a dash.
    expect(await screen.findByText("–", {}, { timeout: 2000 })).toBeInTheDocument()
  })

  it("scrolls sideways at a narrow width rather than folding the nights together", () => {
    const region = renderCalendar()
    expect(region).toHaveClass("overflow-auto")
    expect(region).toHaveAttribute("tabindex", "0")
    const table = within(region).getByRole("table", { name: "Planned windows" })
    const row = within(table).getAllByRole("row")[0]!
    expect(row.className).toMatch(/grid-cols-\[repeat\(var\(--week-nights\),minmax\(0,1fr\)\)\]/)
    // Every night keeps at least 12rem: past that the week scrolls instead of folding.
    expect(table.parentElement!.style.getPropertyValue("--week-nights")).toBe("7")
    expect(table.parentElement!.className).toContain("min-w-[calc(var(--week-nights)*12rem")
  })
})
