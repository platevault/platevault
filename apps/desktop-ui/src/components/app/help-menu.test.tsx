/**
 * The sidebar Help menu: its three items open the right URL through the Tauri
 * opener, and the bug link carries the version and OS into the bug form.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { TooltipProvider } from "@/components/ui/tooltip"
import { bugReportUrl, osName, REPO_URL, WEBSITE_URL } from "./help-links"
import { HelpMenu } from "./help-menu"

afterEach(() => {
  cleanup()
  clearMocks()
  Reflect.deleteProperty(globalThis, "isTauri")
})

function opened(): string[] {
  const urls: string[] = []
  // `isTauri()` reads this flag; the real shell sets it, mockIPC does not.
  Object.assign(globalThis, { isTauri: true })
  mockIPC((cmd, args) => {
    if (cmd === "plugin:opener|open_url") urls.push((args as { url: string }).url)
    if (cmd === "plugin:app|version") return "1.2.3"
  })
  return urls
}

async function openMenu() {
  const user = userEvent.setup()
  render(
    <QueryClientProvider client={createQueryClient()}>
      <TooltipProvider>
        <HelpMenu collapsed={false} />
      </TooltipProvider>
    </QueryClientProvider>,
  )
  await user.click(screen.getByRole("button", { name: "Help" }))
  return user
}

describe("HelpMenu", () => {
  it("opens the website and the repository in the system browser", async () => {
    const urls = opened()
    const user = await openMenu()
    await user.click(await screen.findByRole("menuitem", { name: "Website" }))
    await user.click(screen.getByRole("button", { name: "Help" }))
    await user.click(await screen.findByRole("menuitem", { name: "GitHub" }))
    expect(urls).toEqual([WEBSITE_URL, REPO_URL])
  })

  it("opens the bug form with the app version", async () => {
    const urls = opened()
    const user = await openMenu()
    await user.click(await screen.findByRole("menuitem", { name: "Report a bug" }))
    expect(urls).toHaveLength(1)
    const url = new URL(urls[0] ?? "")
    expect(url.origin + url.pathname).toBe(`${REPO_URL}/issues/new`)
    expect(url.searchParams.get("template")).toBe("bug.yml")
    expect(url.searchParams.get("version")).toBe("1.2.3")
  })
})

describe("bugReportUrl", () => {
  it("prefills the OS family and omits unknown values", () => {
    expect(osName("Mozilla/5.0 (X11; Linux x86_64)")).toBe("Linux")
    expect(osName("Mozilla/5.0 (Windows NT 10.0; Win64)")).toBe("Windows")
    expect(osName("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)")).toBe("macOS")
    const url = new URL(bugReportUrl(null, "something else"))
    expect([...url.searchParams.keys()]).toEqual(["template"])
  })
})
