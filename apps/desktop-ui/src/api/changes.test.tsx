import { QueryClientProvider, useQuery } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, renderHook, waitFor } from "@testing-library/react"
import type { ReactNode } from "react"
import { afterEach, describe, expect, it } from "vitest"
import { useRefreshOnLibraryChange } from "./changes"
import { ACTIVITY_CHANGED_EVENT, library } from "./ipc"
import { createQueryClient, libraryQuery } from "./query"

interface TauriInternals {
  __TAURI_INTERNALS__: { runCallback: (id: number, message: unknown) => void }
}

/** The host: counts reads of the location list, refuses `library_retire_location`, answers every other write. */
function host() {
  const listeners = new Map<number, string>()
  const calls: string[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") {
      listeners.set(fields.handler as number, fields.event as string)
      return fields.handler
    }
    if (command === "plugin:event|unlisten") return null
    calls.push(command)
    if (command === "library_list_locations") return []
    if (command === "library_retire_location") return Promise.reject({ code: "conflict", retry: "none", successors: [] })
    return null
  })
  const internals = (window as unknown as TauriInternals).__TAURI_INTERNALS__
  return {
    reads: () => calls.filter((call) => call === "library_list_locations").length,
    emit(event: string, payload: unknown) {
      for (const [id, name] of listeners) if (name === event) internals.runCallback(id, { event, id, payload })
    },
  }
}

function mount() {
  const client = createQueryClient()
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  )
  const view = renderHook(
    () => {
      useRefreshOnLibraryChange()
      return useQuery(libraryQuery("libraryListLocations"))
    },
    { wrapper },
  )
  return view
}

afterEach(() => clearMocks())

describe("useRefreshOnLibraryChange", () => {
  it("refreshes every mounted read when any library write succeeds, wherever it was made", async () => {
    const h = host()
    const view = mount()
    await waitFor(() => expect(view.result.current.isSuccess).toBe(true))
    const before = h.reads()

    await act(async () => {
      await library.libraryRegisterLocation({ path: "/x" } as never, "X", "source" as never)
    })

    await waitFor(() => expect(h.reads()).toBeGreaterThan(before))
    view.unmount()
  })

  it("does not refresh on a refused write, nor loop on its own reads", async () => {
    const h = host()
    const view = mount()
    await waitFor(() => expect(view.result.current.isSuccess).toBe(true))
    await new Promise((resolve) => setTimeout(resolve, 50))
    const before = h.reads()

    await act(async () => {
      await library.libraryRetireLocation("rv-1", "loc-1", 1)
    })
    await new Promise((resolve) => setTimeout(resolve, 100))

    expect(h.reads()).toBe(before)
    view.unmount()
  })

  it("refreshes on a change the backend announces", async () => {
    const h = host()
    const view = mount()
    await waitFor(() => expect(view.result.current.isSuccess).toBe(true))
    await new Promise((resolve) => setTimeout(resolve, 50))
    const before = h.reads()

    act(() => h.emit(ACTIVITY_CHANGED_EVENT, "dup-1"))

    await waitFor(() => expect(h.reads()).toBeGreaterThan(before))
    view.unmount()
  })
})
