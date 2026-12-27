/**
 * Add sessions…, sessions one step from Ready (rc.4 F-26): one action sends
 * every listed session to `project_confirm_and_add_sessions`'s caller, and a
 * session that was confirmed but not added is named.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import type { ActionResult, ConfirmableSession, ConfirmAndAdded } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { ConfirmableSessions } from "./session-picker-confirmable"

afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

const item = (sessionId: string, over: Partial<ConfirmableSession> = {}): ConfirmableSession => ({ sessionId, targetId: "t-m1", confirmsTarget: false, rigId: "rig-1", rigName: "RedCat 51", dateBasis: "2026-09-18", ...over })
const added = (leftOut: string[]): ActionResult<ConfirmAndAdded> => ({ ok: true, data: { desired: {} as ConfirmAndAdded["desired"], added: [], leftOut: leftOut.map((sessionId) => ({ sessionId, blockers: [] })) } })

function mount(confirmAndAdd: (sessions: string[]) => Promise<ActionResult<ConfirmAndAdded>>, unavailable: string | null = null) {
  mockIPC(() => null)
  render(
    <QueryClientProvider client={createQueryClient()}>
      <ConfirmableSessions items={[item("s-1"), item("s-2")]} confirmAndAdd={confirmAndAdd} unavailable={unavailable} />
    </QueryClientProvider>,
  )
}

it("sends every listed session in one call and names the one left out", async () => {
  const send = vi.fn(async () => added(["s-2"]))
  mount(send)
  expect(screen.getByText(m.project_add_confirmable_title({ count: 2, n: "2" }))).toBeVisible()
  await userEvent.setup().click(screen.getByRole("button", { name: m.project_add_confirmable_action() }))
  await waitFor(() => expect(send).toHaveBeenCalledWith(["s-1", "s-2"]))
  expect(await screen.findByText(m.project_add_left_out({ sessions: "s-2" }))).toBeVisible()
})

it("says what each row confirms: the rig, the Target, or both", () => {
  mockIPC(() => null)
  render(
    <QueryClientProvider client={createQueryClient()}>
      <ConfirmableSessions
        items={[item("s-1"), item("s-2", { confirmsTarget: true, rigId: null, rigName: null }), item("s-3", { confirmsTarget: true })]}
        confirmAndAdd={async () => added([])}
        unavailable={null}
      />
    </QueryClientProvider>,
  )
  expect(screen.getByText(m.project_add_confirmable_row({ session: "s-1", rig: "RedCat 51" }))).toBeVisible()
  expect(screen.getByText(m.project_add_confirmable_row_target({ session: "s-2" }))).toBeVisible()
  expect(screen.getByText(m.project_add_confirmable_row_both({ session: "s-3", rig: "RedCat 51" }))).toBeVisible()
})

it("does not send while the Project cannot take sessions", async () => {
  const send = vi.fn(async () => added([]))
  mount(send, "Closed")
  await userEvent.setup().click(screen.getByRole("button", { name: m.project_add_confirmable_action() }))
  expect(send).not.toHaveBeenCalled()
})
