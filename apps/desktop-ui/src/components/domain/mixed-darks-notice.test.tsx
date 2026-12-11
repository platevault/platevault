import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { act, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import type { ReactNode } from "react"
import { describe, expect, it } from "vitest"
import { DIAGRAM_MIXED } from "@/app/catalogue/fixtures/calibration"
import { m } from "@/lib/i18n"
import { CalibrationDiagram } from "./calibration-diagram"
import type { MixedDarkVersion } from "./calibration-from-library"
import { MixedDarksNotice } from "./mixed-darks-notice"

const name = (id: string) => `Session ${id}`
const master = (masterId: string, revision: number, sessionIds: string[]): MixedDarkVersion => ({ input: { form: "master", masterId, revision } as MixedDarkVersion["input"], sessionIds })
const raw = (sessionId: string, groupingRevision: number, sessionIds: string[]): MixedDarkVersion => ({ input: { form: "raw_set", sessionId, groupingRevision } as MixedDarkVersion["input"], sessionIds })

function inRouter(node: ReactNode) {
  const router = createRouter({ routeTree: createRootRoute({ component: () => node }), history: createMemoryHistory({ initialEntries: ["/"] }) })
  return render(<RouterProvider router={router} />)
}

async function openCard(trigger: HTMLElement) {
  act(() => trigger.focus())
  const card = await screen.findByLabelText(m.calibration_diagram_mixed_darks(), { selector: "[data-slot=hover-card-content]" })
  return within(card).getAllByRole("listitem").map((li) => li.textContent)
}

describe("mixed dark version card", () => {
  it("tells two masters at the same revision apart", async () => {
    inRouter(<MixedDarksNotice versions={[master("mst-a", 3, ["s1"]), master("mst-b", 3, ["s2"])]} sessionName={name} />)
    const rows = await openCard(await screen.findByRole("button", { name: m.calibration_diagram_mixed_darks() }))
    expect(rows[0]).toContain("mst-a")
    expect(rows[1]).toContain("mst-b")
    expect(rows[0]).toContain(m.calibrate_dark_revision({ revision: 3 }))
  })

  it("tells one raw set at two grouping revisions apart", async () => {
    inRouter(<MixedDarksNotice versions={[raw("r1", 3, ["s1"]), raw("r1", 4, ["s2"])]} sessionName={name} />)
    const rows = await openCard(await screen.findByRole("button", { name: m.calibration_diagram_mixed_darks() }))
    expect(rows[0]).toContain(m.calibrate_dark_revision({ revision: 3 }))
    expect(rows[1]).toContain(m.calibrate_dark_revision({ revision: 4 }))
    expect(rows[0]).toContain("Session r1")
  })

  it("opens the same card from the diagram's badge, on keyboard focus and hover", async () => {
    const user = userEvent.setup()
    const versions = [master("mst-a", 3, ["s1"]), master("mst-b", 4, ["s2"])]
    inRouter(<CalibrationDiagram groups={DIAGRAM_MIXED} mixedDarks={{ versions, sessionName: name }} />)
    const badge = (await screen.findAllByRole("button", { name: m.calibration_diagram_mixed_darks() }))[0]!
    await user.tab()
    await user.hover(badge)
    const rows = await openCard(badge)
    expect(rows).toHaveLength(2)
    expect(rows[1]).toContain("mst-b")
  })
})
