/** A failed add that finishes after the search changed must not show for the new search. */
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { QueryClientProvider } from "@tanstack/react-query"
import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import type { ReactNode } from "react"
import { afterEach, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import type { TargetsSearchResult } from "@/api/ipc"
import { candidate, host, refuse } from "./__fixtures__/targets-host"
import { useResultAction } from "./search"

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("useResultAction", () => {
  it("ignores an old add's failure after the query changed", async () => {
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    const lib = host({
      targets_search_result_action: async () => {
        await gate
        refuse("provider_unavailable")
      },
    })
    mockIPC(lib.handler)
    const client = createQueryClient()
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>
    const { result, rerender } = renderHook(({ q }) => useResultAction(() => {}, q), { wrapper, initialProps: { q: "m 31" } })
    const old = { target: candidate("t-m31", "M 31"), source: "catalogue", inMyTargets: false, matchedAlias: null } as TargetsSearchResult
    let acting: Promise<void> = Promise.resolve()
    act(() => {
      acting = result.current.act(old)
    })
    rerender({ q: "m 33" })
    release()
    await act(() => acting)
    await waitFor(() => expect(result.current.pending).toBeNull())
    expect(result.current.failed).toBeNull()
  })
})
