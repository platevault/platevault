/**
 * Settings › About names the commit a build was made from, and marks a build
 * that is not a release.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { AboutPage } from "./about-page"

afterEach(() => {
  cleanup()
  clearMocks()
})

function showAbout(devBuild: boolean) {
  mockIPC((cmd) => {
    if (cmd === "library_build_identity") return { gitSha: "abc123def456", devBuild }
    if (cmd === "library_data_location") return { path: "/data" }
    return null
  })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AboutPage />
    </QueryClientProvider>,
  )
}

it("shows the commit and the dev marker for a build not made from a release tag", async () => {
  showAbout(true)
  expect(await screen.findByText("abc123def456")).toBeTruthy()
  expect(screen.getByText(m.about_dev_build())).toBeTruthy()
})

it("shows the commit without the dev marker for a release build", async () => {
  showAbout(false)
  expect(await screen.findByText("abc123def456")).toBeTruthy()
  expect(screen.queryByText(m.about_dev_build())).toBeNull()
})
