/**
 * The Apply wait line (069 PREP-FR-18): names the holding application when
 * the library knows it, and reads as before when it does not.
 */
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { NativePathWire } from "@/api/ipc"
import { formatDateTime } from "@/lib/format"
import { m } from "@/lib/i18n"
import { ViewWait } from "./view-wait"

const view: NativePathWire = { encoding: "unix-bytes", payload: [...new TextEncoder().encode("/p/Cygnus HOO/View")], display: "/p/Cygnus HOO/View" }
const since = "2026-10-31T09:01:00Z"
const time = formatDateTime(since)

afterEach(cleanup)

describe("Apply wait line", () => {
  it("names the application holding the file", () => {
    render(<ViewWait waiting={{ held: view, holder: "PixInsight", since }} />)
    expect(screen.getByText(m.project_apply_waiting_holder({ time, path: "/p/Cygnus HOO/View", holder: "PixInsight" }))).toBeInTheDocument()
    expect(screen.getByText(/PixInsight/)).toBeInTheDocument()
  })

  it("reads as the plain wait without a holder", () => {
    render(<ViewWait waiting={{ held: view, holder: null, since }} />)
    expect(screen.getByText(m.project_apply_waiting({ time, path: "/p/Cygnus HOO/View" }))).toBeInTheDocument()
  })
})
