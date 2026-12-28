import { focusManager, MutationObserver, onlineManager, QueryObserver } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { afterEach, describe, expect, it, vi } from "vitest"
import { data, library } from "./ipc"
import { equipmentQuery, sitesQuery } from "./equipment"
import { createQueryClient, libraryKey, libraryQuery } from "./query"

afterEach(() => {
  clearMocks()
  onlineManager.setOnline(true)
})

describe("createQueryClient", () => {
  it("reads and writes the library while the machine is offline", async () => {
    onlineManager.setOnline(false)
    const writes: string[] = []
    mockIPC((command) => {
      if (command === "library_cancel_scan") writes.push(command)
      return []
    })
    const client = createQueryClient()

    await expect(client.fetchQuery(libraryQuery("libraryListLocations"))).resolves.toEqual([])
    const cancel = new MutationObserver(client, {
      mutationFn: (operationId: string) => data(library.libraryCancelScan(operationId)),
    })
    await expect(cancel.mutate("op-1")).resolves.toEqual([])
    expect(writes).toEqual(["library_cancel_scan"])
  })

  it("does not retry a refused read", async () => {
    let reads = 0
    mockIPC(() => {
      reads += 1
      return Promise.reject({
        code: "not_found",
        identity: "op-1",
        scope: null,
        retry: "none",
        currentRevision: null,
        successors: [],
        window: null,
        correction: null,
      })
    })
    const client = createQueryClient()
    // An observed query takes the client's retry default (TanStack's own is
    // three retries); `fetchQuery` would turn retries off by itself.
    const observer = new QueryObserver(client, libraryQuery("libraryScanStatus", "op-1"))
    const unsubscribe = observer.subscribe(() => undefined)

    // A retried read stays pending for the retry delay instead of failing.
    await vi.waitFor(() => expect(observer.getCurrentResult().status).toBe("error"))
    expect(observer.getCurrentResult().failureCount).toBe(1)
    expect(reads).toBe(1)
    unsubscribe()
  })
})

describe("libraryKey", () => {
  it("lets one command key invalidate every read of that command", async () => {
    mockIPC(() => ({ id: "op" }))
    const client = createQueryClient()
    await client.fetchQuery(libraryQuery("libraryScanStatus", "op-1"))
    await client.fetchQuery(libraryQuery("libraryScanStatus", "op-2"))
    await client.fetchQuery(libraryQuery("libraryListLocations"))

    await client.invalidateQueries({ queryKey: libraryKey("libraryScanStatus") })

    const invalidated = (key: readonly unknown[]) => client.getQueryState(key)?.isInvalidated
    expect(invalidated(libraryKey("libraryScanStatus", "op-1"))).toBe(true)
    expect(invalidated(libraryKey("libraryScanStatus", "op-2"))).toBe(true)
    expect(invalidated(libraryKey("libraryListLocations"))).toBe(false)
  })
})

describe("rig and site reads", () => {
  it("read again when the window comes back to the front, so an open dialog sees what was saved outside the app", async () => {
    const reads: string[] = []
    mockIPC((command) => {
      reads.push(command)
      return []
    })
    const client = createQueryClient()
    client.mount()
    const observers = [new QueryObserver(client, equipmentQuery()), new QueryObserver(client, sitesQuery())]
    const unsubscribe = observers.map((observer) => observer.subscribe(() => {}))
    try {
      // Settled, so the focus read is a new read and not the first one still in flight.
      await vi.waitFor(() => expect(observers.map((o) => o.getCurrentResult().isFetching)).toEqual([false, false]))
      expect(reads).toHaveLength(2)

      focusManager.setFocused(false)
      focusManager.setFocused(true)
      await vi.waitFor(() => expect(reads).toHaveLength(4))
      expect(reads.slice(2).sort()).toEqual(["library_list_equipment", "planning_list_sites"])
    } finally {
      unsubscribe.forEach((stop) => stop())
      client.unmount()
    }
  })

  it("leaves every other read alone on focus", async () => {
    let reads = 0
    mockIPC(() => {
      reads += 1
      return []
    })
    const client = createQueryClient()
    client.mount()
    const observer = new QueryObserver(client, libraryQuery("libraryListLocations"))
    const stop = observer.subscribe(() => {})
    try {
      await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
      focusManager.setFocused(false)
      focusManager.setFocused(true)
      await new Promise((resolve) => setTimeout(resolve, 50))
      expect(reads).toBe(1)
    } finally {
      stop()
      client.unmount()
    }
  })
})
