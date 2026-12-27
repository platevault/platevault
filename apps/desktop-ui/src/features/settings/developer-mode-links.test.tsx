/**
 * Settings › Developer mode, Project folder links (PREP-AC-48): the junction
 * and hard-link results of the probe, reported only. The probe runs on Check
 * now alone.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, nativePath, settingsHost } from "./__fixtures__/settings-host"

const SETTLE = { timeout: 5_000 }
const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})
afterEach(() => {
  vi.restoreAllMocks()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

function open(folder: boolean) {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
  const calls: string[] = []
  const host = settingsHost(catalog({ projectFolderDefault: folder ? { state: "available", parent: nativePath("/Work/Projects") } : { state: "not_set" } }))
  mockIPC((command, args) => {
    calls.push(command)
    return host.handler(command, args)
  })
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/settings/applications"] }))} client={createQueryClient()} />)
  return calls
}

describe("Settings › Developer mode › Project folder links", () => {
  it("probes only on Check now, then reports the junction and hard link", async () => {
    const calls = open(true)
    await screen.findByText("Project folder links", undefined, SETTLE)
    expect(calls).not.toContain("project_folder_link_report")
    await userEvent.setup().click((await screen.findAllByRole("button", { name: "Check now" }, SETTLE)).at(-1) as HTMLElement)
    await waitFor(() => expect(calls).toContain("project_folder_link_report"), SETTLE)
    await screen.findByText("Can be made", undefined, SETTLE)
    expect(screen.getByText("Can't be made")).toBeTruthy()
    expect(screen.getByText("Reported only. This list shows the junctions and hard links found in your folder.")).toBeTruthy()
  })

  it("asks for a Project folder first when none is saved", async () => {
    open(false)
    await screen.findByText("No Project folder is set yet. Create a Project, then check here.", undefined, SETTLE)
  })
})
