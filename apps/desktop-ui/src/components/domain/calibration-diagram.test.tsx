import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import type { ReactNode } from "react"
import { describe, expect, it, vi } from "vitest"
import { DIAGRAM_GROUPS, DIAGRAM_MIXED, DIAGRAM_ONE_GROUP, DIAGRAM_PANELS } from "@/app/catalogue/fixtures/calibration"
import { formatNight } from "@/lib/format"
import { m, say } from "@/lib/i18n"
import { CalibrationDiagram } from "./calibration-diagram"
import { NO_KIND_NAME } from "./calibration-model"

function inRouter(node: ReactNode) {
  const router = createRouter({ routeTree: createRootRoute({ component: () => node }), history: createMemoryHistory({ initialEntries: ["/"] }) })
  return render(<RouterProvider router={router} />)
}

describe("CalibrationDiagram", () => {
  it("holds no control: names are links, No reads as a word, and each group and night is a heading", async () => {
    inRouter(<CalibrationDiagram groups={DIAGRAM_GROUPS} />)
    expect(await screen.findByRole("heading", { level: 3, name: "RedCat 51 / ASI2600MM" })).toBeInTheDocument()
    const night = screen.getAllByRole("heading", { level: 4 }).find((h) => h.closest("[data-diagram-night]")?.getAttribute("data-diagram-night") === "NIGHT_2026-09-18")!
    expect(night.textContent).toBe(formatNight("2026-09-18", true))
    expect(night.textContent).not.toMatch(/NIGHT_/)
    expect(screen.getByText("GROUP_RedCat-51-ASI2600MM")).toBeInTheDocument()
    expect(screen.getByText(say(m, NO_KIND_NAME.bias))).toBeInTheDocument()
    expect(screen.queryAllByRole("button")).toEqual([])
    expect(screen.queryAllByRole("checkbox")).toEqual([])
    expect(screen.getAllByRole("link").length).toBeGreaterThan(5)
  })

  it("a calibration source with no link keeps its name as plain text", async () => {
    const groups = DIAGRAM_ONE_GROUP.map((g) => ({ ...g, nights: g.nights.map((n) => ({ ...n, lights: n.lights.map((l) => ({ ...l, calibration: l.calibration.map((c) => ({ ...c, link: null })) })) })) }))
    const name = groups[0]!.nights[0]!.lights[0]!.calibration.find((c) => c.source)!.source!
    inRouter(<CalibrationDiagram groups={groups} />)
    const el = await screen.findAllByText(say(m, name))
    expect(el.length).toBeGreaterThan(0)
    for (const e of el) expect(e.closest("a")).toBeNull()
  })

  it("one group: no group folder", async () => {
    inRouter(<CalibrationDiagram groups={DIAGRAM_ONE_GROUP} />)
    expect(await screen.findByRole("heading", { level: 3, name: "FRA400 / ASI2600MM" })).toBeInTheDocument()
    expect(screen.queryByText(/^GROUP_/)).not.toBeInTheDocument()
  })

  it("marks mixed versions on the group and in each night that carries them", async () => {
    inRouter(<CalibrationDiagram groups={DIAGRAM_MIXED} />)
    expect(await screen.findByText(m.calibration_diagram_mixed_darks())).toBeInTheDocument()
    expect(screen.queryByText("In the night folder")).not.toBeInTheDocument()
    expect(screen.getByRole("heading", { level: 4, name: `${formatNight("2026-09-20", true)}#2` })).toBeInTheDocument()
  })

  it("a night folder without a date keeps its folder name, not a NaN date", async () => {
    const undated = DIAGRAM_ONE_GROUP.map((g) => ({ ...g, nights: g.nights.map((n, i) => (i === 0 ? { ...n, folder: "NIGHT_unknown", night: "unknown" } : n)) }))
    inRouter(<CalibrationDiagram groups={undated} />)
    const heading = await screen.findByRole("heading", { level: 4, name: "NIGHT_unknown" })
    expect(heading.textContent).not.toMatch(/NaN/)
  })

  it("marks a mosaic panel group", async () => {
    inRouter(<CalibrationDiagram groups={DIAGRAM_PANELS} />)
    expect(await screen.findByText("PANEL_Panel-1")).toBeInTheDocument()
    expect(screen.getAllByText(m.common_mosaic_panel())).toHaveLength(DIAGRAM_PANELS.length)
  })

  it("previews a master's own version on keyboard focus", async () => {
    const user = userEvent.setup()
    inRouter(<CalibrationDiagram groups={DIAGRAM_ONE_GROUP} />)
    const first = (await screen.findAllByRole("link"))[0]!
    for (let i = 0; i < 10 && !document.activeElement?.closest("[data-diagram-kind]"); i++) await user.tab()
    expect(document.activeElement).not.toBe(first)
    expect(await within(document.body).findByText(m.calibration_version())).toBeInTheDocument()
  })

  it("shows its loading, empty and error states", async () => {
    const onRetry = vi.fn()
    const { unmount } = inRouter(<CalibrationDiagram groups={[]} />)
    expect(await screen.findByText(m.calibration_diagram_empty())).toBeInTheDocument()
    unmount()
    const loading = inRouter(<CalibrationDiagram groups={[]} loading />)
    expect(await screen.findByRole("status")).toHaveTextContent(m.calibration_diagram_loading())
    loading.unmount()
    inRouter(<CalibrationDiagram groups={[]} error={{ message: "Can't read the plan", onRetry }} />)
    await userEvent.setup().click(await screen.findByRole("button", { name: m.verb_retry() }))
    expect(onRetry).toHaveBeenCalledOnce()
  })

  it("reads No flats in the flat cell of a night set to No flats (CAL-AC-28)", async () => {
    const noBias = DIAGRAM_GROUPS[0]!.nights[0]!.lights[0]!.calibration.find((cell) => cell.kind === "bias")!
    expect(noBias.choice.state).toBe("none")
    const target = DIAGRAM_ONE_GROUP[0]!.nights[0]!
    const groups = DIAGRAM_ONE_GROUP.map((group) => ({
      ...group,
      nights: group.nights.map((night) =>
        night.folder !== target.folder
          ? night
          : { ...night, lights: night.lights.map((set) => ({ ...set, calibration: set.calibration.map((cell) => (cell.kind === "flat" ? { ...noBias, kind: "flat" as const } : cell)) })) },
      ),
    }))
    const { container } = inRouter(<CalibrationDiagram groups={groups} />)
    await screen.findByRole("heading", { level: 3, name: "FRA400 / ASI2600MM" })
    const flat = container.querySelector<HTMLElement>(`[data-diagram-night="${target.folder}"] [data-diagram-kind="flat"]`)!
    expect(within(flat).getByText(m.calibration_no_flats())).toBeInTheDocument()
  })
})

describe("CalibrationDiagram pin health", () => {
  const withHealth = (health: "read-failed" | "unreadable") =>
    DIAGRAM_ONE_GROUP.map((g) => ({ ...g, nights: g.nights.map((n) => ({ ...n, lights: n.lights.map((l, i) => (i === 0 ? { ...l, calibration: l.calibration.map((c) => ({ ...c, health })) } : l)) })) }))

  it("a failed pin read reads as could not be read, with Retry for that session", async () => {
    const onRetryRead = vi.fn()
    inRouter(<CalibrationDiagram groups={withHealth("read-failed")} onRetryRead={onRetryRead} />)
    expect(await screen.findAllByText(m.calibration_pin_read_failed())).toHaveLength(3)
    expect(screen.queryByText(m.status_offline())).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole("button", { name: m.verb_retry() }))
    expect(onRetryRead).toHaveBeenCalledWith(DIAGRAM_ONE_GROUP[0]!.nights[0]!.lights[0]!.sessionId)
  })

  it("a pinned file whose drive is offline still reads Offline, with no Retry", async () => {
    inRouter(<CalibrationDiagram groups={withHealth("unreadable")} onRetryRead={vi.fn()} />)
    expect(await screen.findAllByText(m.status_offline())).toHaveLength(3)
    expect(screen.queryByText(m.calibration_pin_read_failed())).not.toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
  })
})
