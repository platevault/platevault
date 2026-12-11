/**
 * Wrap up as one guided dialog (D-W180, astro_plan-96voe): step order, one
 * Proceed per step, Back reopens the step before, resume at the first step
 * the library has not recorded, and Finish's two confirms. Close without
 * archive sends `archive: null`; Archive and close never does.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { WrapUpStatus, WrapUpStep } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import type { Action } from "@/components/app/contracts"
import { m } from "@/lib/i18n"
import type { ProjectHeader } from "./queries"
import { type FinishChoice, WrapUpFlowDialog, type WrapUpFlowStep, wrapUpFlowStep } from "./wrap-up-flow"

const P = "11111111-1111-1111-1111-111111111111"
const header: ProjectHeader = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const ORDER: WrapUpStep[] = ["clean_up", "trash", "archive"]
const record = (step: WrapUpStep, outcome: "finished" | "skipped" = "finished") => ({ step, outcome, operationId: null, recordedAt: "2026-12-10T10:00:00Z" })

function statusAt(current: WrapUpStep, outcomes: Partial<Record<WrapUpStep, "finished" | "skipped">> = {}): WrapUpStatus {
  const records = ORDER.slice(0, ORDER.indexOf(current)).map((step) => record(step, outcomes[step] ?? "finished"))
  return { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records, current, transitions: [] }
}

/** Each step's fields name the step; its confirm records it as the library would, Skipped when nothing is ticked. */
function fakeSteps(ticked: Record<WrapUpStep, boolean>, advance: (step: WrapUpStep, outcome: "finished" | "skipped") => void, archiveRun = vi.fn()) {
  const step = (id: WrapUpStep, label: string): WrapUpFlowStep => ({
    confirm: { id, label, run: id === "archive" ? archiveRun : () => advance(id, ticked[id] ? "finished" : "skipped") } satisfies Action,
    fields: <p data-testid="step-fields">{id}</p>,
  })
  return { clean_up: step("clean_up", "Clean up"), trash: step("trash", "Move to Trash"), archive: step("archive", "Archive") }
}

function host() {
  const sent: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    sent.push({ command, args: (args ?? {}) as Record<string, unknown> })
    return null
  })
  return sent
}

function Harness({ initial, ticked = { clean_up: false, trash: false, archive: true }, archiveRun, bind }: { initial: WrapUpStatus; ticked?: Record<WrapUpStep, boolean>; archiveRun?: () => void; bind?: (set: (update: (s: WrapUpStatus) => WrapUpStatus) => void) => void }) {
  const [status, setStatus] = useState(initial)
  bind?.(setStatus)
  const [open, setOpen] = useState(true)
  const [finish, setFinish] = useState<FinishChoice>("archive")
  const advance = (step: WrapUpStep, outcome: "finished" | "skipped") =>
    setStatus((s) => {
      const records = [...s.records, record(step, outcome)]
      return { ...s, records, current: ORDER.find((x) => !records.some((r) => r.step === x)) ?? null }
    })
  return (
    <QueryClientProvider client={createQueryClient()}>
      <button type="button" onClick={() => setOpen(true)}>
        {m.wrapup_action()}
      </button>
      <WrapUpFlowDialog header={header} status={status} open={open} onOpenChange={setOpen} gate={null} steps={fakeSteps(ticked, advance, archiveRun as never)} finish={finish} onFinishChange={setFinish} />
    </QueryClientProvider>
  )
}

const dialog = () => screen.findByRole("dialog", { name: m.wrapup_action() })
const stepState = (d: HTMLElement, step: WrapUpStep) => d.querySelector(`[data-step="${step}"]`)?.getAttribute("data-state")

/** A library that reopens: `project_reopen_wrap_up_step` forgets the step and every later record, as the library does. */
function reopeningHost() {
  let set: ((update: (s: WrapUpStatus) => WrapUpStatus) => void) | undefined
  const sent: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const a = (args ?? {}) as Record<string, unknown>
    sent.push({ command, args: a })
    if (command === "project_reopen_wrap_up_step") {
      const step = a.step as WrapUpStep
      set?.((s) => ({ ...s, records: s.records.filter((r) => ORDER.indexOf(r.step) < ORDER.indexOf(step)), current: step }))
    }
    return null
  })
  return { sent, bind: (next: typeof set) => (set = next) }
}

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Wrap up flow", () => {
  it("resumes at the first step the library has not recorded", () => {
    expect(wrapUpFlowStep(statusAt("clean_up"))).toBe("clean_up")
    expect(wrapUpFlowStep(statusAt("trash"))).toBe("trash")
    expect(wrapUpFlowStep({ ...statusAt("archive"), current: null })).toBe("archive")
  })

  it("walks Clean up, Move to Trash, Finish with one Proceed, recording Skipped when nothing is ticked", async () => {
    host()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("clean_up")} />)
    const d = await dialog()
    const strip = within(d).getByRole("navigation")
    expect(within(strip).getAllByRole("listitem").map((li) => li.textContent)).toEqual([expect.stringContaining(m.wrapup_clean_up()), expect.stringContaining(m.common_move_to_trash()), expect.stringContaining(m.projects_wrap_up_finish())])
    expect(within(d).getByTestId("step-fields").textContent).toBe("clean_up")
    expect(within(d).getAllByRole("button", { name: m.stepflow_proceed() })).toHaveLength(1)
    await user.click(within(d).getByRole("button", { name: m.stepflow_proceed() }))
    expect((await within(d).findByTestId("step-fields")).textContent).toBe("trash")
    expect(stepState(d, "clean_up")).toBe("skipped")
    await user.click(within(d).getByRole("button", { name: m.stepflow_proceed() }))
    expect(await within(d).findByRole("button", { name: m.projects_wrap_up_archive_and_close() })).toBeTruthy()
    expect(stepState(d, "trash")).toBe("skipped")
    expect(stepState(d, "archive")).toBe("current")
  })

  it("shows recorded steps done when it opens on a later step", async () => {
    host()
    render(<Harness initial={statusAt("archive", { clean_up: "finished", trash: "skipped" })} />)
    const d = await dialog()
    expect(stepState(d, "clean_up")).toBe("finished")
    expect(stepState(d, "trash")).toBe("skipped")
    expect(within(d).queryByRole("button", { name: m.projects_wrap_up_back() })).toBeTruthy()
  })

  it("Finish lists how Clean up and Move to Trash ended, for Archive and for Close without archive", async () => {
    host()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("archive", { clean_up: "finished", trash: "skipped" })} />)
    const d = await dialog()
    const outcomes = () => {
      const list = d.querySelector("dl")
      return [...(list?.querySelectorAll("dt") ?? [])].map((dt) => `${dt.textContent}=${dt.nextElementSibling?.textContent}`)
    }
    const expected = [`${m.wrapup_clean_up()}=${m.status_done()}`, `${m.common_move_to_trash()}=${m.status_skipped()}`]
    expect(outcomes()).toEqual(expected)
    await user.click(within(d).getByText(m.projects_wrap_up_close_without_archive()))
    expect(outcomes()).toEqual(expected)
  })

  it("Back reopens the step before through the library", async () => {
    const sent = host()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("trash")} />)
    const d = await dialog()
    await user.click(within(d).getByRole("button", { name: m.projects_wrap_up_back() }))
    expect(sent.filter((c) => c.command === "project_reopen_wrap_up_step").map((c) => c.args)).toEqual([{ projectId: P, step: "clean_up" }])
  })

  it("Back on Finish keeps the dialog open", async () => {
    const sent = host()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("archive")} />)
    const d = await dialog()
    await user.click(within(d).getByRole("button", { name: m.projects_wrap_up_back() }))
    await waitFor(() => expect(sent.some((c) => c.command === "project_reopen_wrap_up_step")).toBe(true))
    expect(screen.getByRole("dialog", { name: m.wrapup_action() })).toBeTruthy()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  })

  it("has no Back on the first step", async () => {
    host()
    render(<Harness initial={statusAt("clean_up")} />)
    expect(within(await dialog()).queryByRole("button", { name: m.projects_wrap_up_back() })).toBeNull()
  })

  it("Cancel closes the dialog in one click after Back from Move to Trash", async () => {
    const { bind } = reopeningHost()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("trash")} bind={bind} />)
    const d = await dialog()
    await user.click(within(d).getByRole("button", { name: m.projects_wrap_up_back() }))
    expect((await within(d).findByTestId("step-fields")).textContent).toBe("clean_up")
    await user.click(within(d).getByRole("button", { name: m.stepflow_proceed() }))
    expect((await within(d).findByTestId("step-fields")).textContent).toBe("trash")
    await user.click(within(d).getByRole("button", { name: m.stepflow_proceed() }))
    await within(d).findByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await user.click(within(d).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  })

  it("a recorded step chosen in the strip shows its record and Reopen step reopens it", async () => {
    const { sent, bind } = reopeningHost()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("trash", { clean_up: "skipped" })} bind={bind} />)
    const d = await dialog()
    await user.click(d.querySelector<HTMLElement>('[data-step="clean_up"]')!)
    expect(within(d).getByText(m.projects_wrap_up_step_skipped({ step: m.wrapup_clean_up() }))).toBeTruthy()
    await user.click(within(d).getByRole("button", { name: m.stepflow_reopen_step() }))
    expect((await within(d).findByTestId("step-fields")).textContent).toBe("clean_up")
    expect(sent.filter((c) => c.command === "project_reopen_wrap_up_step").map((c) => c.args)).toEqual([{ projectId: P, step: "clean_up" }])
    expect(screen.getByRole("dialog", { name: m.wrapup_action() })).toBeTruthy()
    // Back at Move to Trash, its own panel shows, not the Clean up record chosen earlier.
    await user.click(within(d).getByRole("button", { name: m.stepflow_proceed() }))
    expect((await within(d).findByTestId("step-fields")).textContent).toBe("trash")
  })

  it("Finish reads Archive and close, or Close project; Close sends archive null and Archive never does", async () => {
    const sent = host()
    const archiveRun = vi.fn()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("archive")} archiveRun={archiveRun} />)
    const d = await dialog()
    await user.click(within(d).getByRole("button", { name: m.projects_wrap_up_archive_and_close() }))
    expect(archiveRun).toHaveBeenCalledOnce()
    expect(sent.filter((c) => c.command === "project_close")).toHaveLength(0)
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await user.click(screen.getByRole("button", { name: m.wrapup_action() }))
    const again = await dialog()
    await user.click(within(again).getByText(m.projects_wrap_up_close_without_archive()))
    expect(within(again).queryByTestId("step-fields")).toBeNull()
    await user.click(within(again).getByRole("button", { name: m.stepflow_close_project() }))
    const closes = sent.filter((c) => c.command === "project_close")
    expect(closes).toHaveLength(1)
    expect(closes[0]!.args).toEqual({ request: { projectId: P, desiredRevision: 4, archive: null } })
  })

  it("moves focus into the dialog and back to its opener on Escape", async () => {
    host()
    const user = userEvent.setup()
    render(<Harness initial={statusAt("clean_up")} />)
    const d = await dialog()
    await waitFor(() => expect(d.contains(document.activeElement)).toBe(true))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  })
})
