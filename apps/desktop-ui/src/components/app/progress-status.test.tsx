/** ProgressStatus: the standard indicator every long-lived process mounts. */
import { act, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import { elapsedText, ProgressStatus } from "./progress-status"

afterEach(() => vi.useRealTimers())

describe("ProgressStatus", () => {
  it("announces its label once and shows a determinate bar with the counts", () => {
    render(<ProgressStatus label="Checking the originals" done={3} total={242} unit="sources" />)
    expect(screen.getByRole("status")).toHaveTextContent("Checking the originals")
    const bar = screen.getByRole("progressbar", { name: "Checking the originals" })
    expect(Number(bar.getAttribute("aria-valuenow"))).toBeCloseTo(1.24, 2)
    expect(bar).toHaveAttribute("aria-valuetext", "3 of 242 sources")
  })

  it("is indeterminate with no count while the total is unknown", () => {
    render(<ProgressStatus label="Starting" done={0} />)
    const bar = screen.getByRole("progressbar")
    expect(bar).not.toHaveAttribute("aria-valuenow")
    expect(screen.queryByText(/ of /)).not.toBeInTheDocument()
  })

  it("never counts past the total", () => {
    render(<ProgressStatus label="Placing" done={9} total={5} unit="files" />)
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuetext", "5 of 5 files")
  })

  it("shows the current item and ticks the elapsed time", () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date("2026-12-30T10:05:00Z"))
    render(<ProgressStatus label="Placing" done={1} total={2} unit="files" current="Light_001.fits" startedAt="2026-12-30T10:04:00Z" />)
    expect(screen.getByText("Now: Light_001.fits")).toBeInTheDocument()
    expect(screen.getByText("1:00 elapsed")).toBeInTheDocument()
    act(() => {
      vi.advanceTimersByTime(5000)
    })
    expect(screen.getByText("1:05 elapsed")).toBeInTheDocument()
  })

  it("shows Cancel only when given, and calls it", async () => {
    const onCancel = vi.fn()
    const { rerender } = render(<ProgressStatus label="Placing" />)
    expect(screen.queryByRole("button", { name: "Cancel" })).not.toBeInTheDocument()
    rerender(<ProgressStatus label="Placing" onCancel={onCancel} />)
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }))
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it("words elapsed time as m:ss, then h:mm:ss", () => {
    expect([elapsedText(0), elapsedText(65_000), elapsedText(3_725_000)]).toEqual(["0:00", "1:05", "1:02:05"])
  })
})
