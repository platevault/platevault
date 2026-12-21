import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { BOOT_READY_EVENT } from "@/api/ipc"
import { announceBootReady } from "@/api/startup"
import { m } from "@/lib/i18n"
import { SplashPage } from "./splash"

/** The library host's event plugin: records every event the page emits. */
function host() {
  const emitted: string[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|emit") emitted.push(fields.event as string)
    return null
  })
  return { emitted }
}

const shell = globalThis as { isTauri?: boolean }

beforeEach(() => {
  shell.isTauri = true
})

afterEach(() => {
  cleanup()
  delete shell.isTauri
  clearMocks()
  vi.restoreAllMocks()
})

describe("launch splash", () => {
  it("shows the product name and no status line", () => {
    render(<SplashPage />)
    expect(screen.getByRole("heading", { name: m.app_name() })).toBeInTheDocument()
    expect(screen.queryByRole("status")).toBeNull()
  })
})

describe("boot-ready", () => {
  it("is announced in a task, which a hidden window still runs", async () => {
    const library = host()
    vi.useFakeTimers()
    announceBootReady()
    expect(library.emitted).toEqual([])
    vi.runAllTimers()
    vi.useRealTimers()
    await waitFor(() => expect(library.emitted).toEqual([BOOT_READY_EVENT]))
  })

  it("is not announced outside the desktop shell", () => {
    delete shell.isTauri
    const task = vi.spyOn(window, "setTimeout")
    announceBootReady()
    expect(task).not.toHaveBeenCalled()
  })
})
