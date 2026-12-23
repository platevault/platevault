import { QueryClientProvider, useQuery } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, renderHook, waitFor } from "@testing-library/react"
import type { ReactNode } from "react"
import { readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { afterEach, describe, expect, it } from "vitest"
import { useRefreshOnLibraryChange } from "./changes"
import { ACTIVITY_CHANGED_EVENT, data, library, libraryReads, onLibraryWrite } from "./ipc"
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

  it("does not loop when a mounted query reads through the plain library client", async () => {
    const h = host()
    const client = createQueryClient()
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    )
    const view = renderHook(
      () => {
        useRefreshOnLibraryChange()
        return useQuery({ queryKey: ["library", "probe"], queryFn: () => data(library.libraryListLocations()) })
      },
      { wrapper },
    )
    await waitFor(() => expect(view.result.current.isSuccess).toBe(true))
    // The refresh is throttled to one run per 250 ms, so a loop adds about one read per
    // window: sample past three windows, or a looping client looks settled.
    await new Promise((resolve) => setTimeout(resolve, 400))
    const settled = h.reads()
    await new Promise((resolve) => setTimeout(resolve, 1000))
    expect(h.reads()).toBe(settled)
    expect(settled).toBeLessThanOrEqual(2)
    view.unmount()
  }, 5000)

  it("a preview or pick call is not a change, a write is", async () => {
    host()
    let told = 0
    const off = onLibraryWrite(() => void told++)
    await library.libraryPickFolder()
    expect(told).toBe(0)
    await libraryReads.libraryRegisterLocation({ path: "/x" } as never, "X", "source" as never)
    expect(told).toBe(0)
    await library.libraryRegisterLocation({ path: "/x" } as never, "X", "source" as never)
    expect(told).toBe(1)
    off()
  })
})

/** A `queryFn`'s body: its line, then each line indented deeper than it. */
function queryFnBodies(text: string): string[] {
  const lines = text.split("\n")
  const bodies: string[] = []
  lines.forEach((line, i) => {
    if (!/\bqueryFn\b/.test(line)) return
    const indent = line.search(/\S/)
    let end = i + 1
    while (end < lines.length && ((lines[end] ?? "").trim() === "" || (lines[end] ?? "").search(/\S/) > indent)) end++
    bodies.push(lines.slice(i, end).join("\n"))
  })
  return bodies
}

describe("library reads", () => {
  // `pixOpenSessionReview` records the visit, so it is a write; its key is outside `library`, so its refresh cannot re-run it.
  const writes = /\blibrary\.pixOpenSessionReview\b/g

  it("read through `libraryReads`, so a refresh never announces a change of its own", () => {
    const root = join(__dirname, "..")
    const offenders = (readdirSync(root, { recursive: true }) as string[])
      .filter((file) => /\.tsx?$/.test(file) && !/\.test\.tsx?$/.test(file))
      .flatMap((file) =>
        queryFnBodies(readFileSync(join(root, file), "utf8"))
          .filter((body) => /\blibrary[.[]/.test(body.replace(writes, "")))
          .map((body) => `${file}: ${body.split("\n")[0]?.trim()}`),
      )
    expect(offenders).toEqual([])
  })
})
