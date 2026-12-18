import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { BOOT_READY_EVENT, STARTUP_STATUS_EVENT, STARTUP_STATUS_REQUEST_EVENT } from "@/api/ipc"
import { announceBootReady } from "@/api/startup"
import { m } from "@/lib/i18n"
import { SplashPage } from "./splash"

interface TauriInternals {
  __TAURI_INTERNALS__: { runCallback: (id: number, message: unknown) => void }
}

/** The library host's event plugin: listeners, and every event the page emits. */
function host() {
  const listeners = new Map<number, string>()
  const emitted: string[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") {
      listeners.set(fields.handler as number, fields.event as string)
      return fields.handler
    }
    if (command === "plugin:event|unlisten") {
      listeners.delete(fields.eventId as number)
      return null
    }
    if (command === "plugin:event|emit") {
      emitted.push(fields.event as string)
      return null
    }
    return null
  })
  const internals = (window as unknown as TauriInternals).__TAURI_INTERNALS__
  return {
    listeners,
    emitted,
    send(event: string, payload: unknown) {
      for (const [id, name] of [...listeners]) if (name === event) internals.runCallback(id, { event, id, payload })
    },
  }
}

const shell = globalThis as { isTauri?: boolean }

beforeEach(() => {
  shell.isTauri = true
})

afterEach(() => {
  // Unmount while the mocked event plugin can still detach the splash's listener.
  cleanup()
  delete shell.isTauri
  clearMocks()
  vi.restoreAllMocks()
})

describe("launch splash", () => {
  it("reads Starting, asks for the current stage once listening, then follows each stage", async () => {
    const library = host()
    render(<SplashPage />)
    expect(screen.getByRole("status")).toHaveTextContent(m.splash_starting())
    // The request follows the listen, so a stage reported before the splash loaded reaches it.
    await waitFor(() => expect(library.emitted).toEqual([STARTUP_STATUS_REQUEST_EVENT]))
    expect([...library.listeners.values()]).toEqual([STARTUP_STATUS_EVENT])

    for (const [stage, words] of [
      ["opening_window", m.splash_opening_window()],
      ["loading_interface", m.splash_loading_interface()],
      ["starting_interface", m.splash_starting_interface()],
    ] as const) {
      act(() => library.send(STARTUP_STATUS_EVENT, stage))
      expect(screen.getByRole("status")).toHaveTextContent(words)
    }
    expect(screen.getByRole("heading", { name: m.app_name() })).toBeInTheDocument()
  })

  it("stops listening when it unmounts", async () => {
    const library = host()
    const { unmount } = render(<SplashPage />)
    await waitFor(() => expect(library.listeners.size).toBe(1))
    unmount()
    await waitFor(() => expect(library.listeners.size).toBe(0))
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

describe("startup stages", () => {
  it("never replace a later stage with a replayed earlier one", async () => {
    const library = host()
    render(<SplashPage />)
    await waitFor(() => expect(library.listeners.size).toBe(1))
    act(() => library.send(STARTUP_STATUS_EVENT, "loading_interface"))
    act(() => library.send(STARTUP_STATUS_EVENT, "opening_window"))
    expect(screen.getByRole("status")).toHaveTextContent(m.splash_loading_interface())
  })
})
