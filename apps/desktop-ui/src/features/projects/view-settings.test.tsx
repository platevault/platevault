/**
 * The View settings summary (J23 S8): plain labels over the saved settings.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { ViewSettingsSummary } from "./view-settings"

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("View settings summary", () => {
  it("labels the chosen parent folder Folder, not Processing location", () => {
    mockIPC(() => [])
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ViewSettingsSummary settings={{ mode: "symlinks", keywords: null, profileId: null, parent: path("/p") }} />
      </QueryClientProvider>,
    )
    expect(screen.getByText(m.project_view_folder())).toBeInTheDocument()
    expect(screen.queryByText(m.project_view_location())).not.toBeInTheDocument()
    expect(screen.getByText("/p")).toBeInTheDocument()
  })
})
