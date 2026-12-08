import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import { DomainCatalogue } from "./domain"
import { WorkspaceCatalogue } from "./workspace"

// The specimens measure their room and keep rows in view; jsdom has neither ResizeObserver nor scrollIntoView.
const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})

async function renderPage(page: () => React.ReactNode) {
  const router = createRouter({ routeTree: createRootRoute({ component: () => <>{page()}</> }), history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(<RouterProvider router={router} />)
}

describe("catalogue workspace specimens (astro-plan-3s4fl)", () => {
  it("mounts with no inspector open and focus on the page, then opens and closes one by keyboard and tabs on", async () => {
    const user = userEvent.setup()
    await renderPage(() => <WorkspaceCatalogue />)
    const show = (await screen.findAllByRole("button", { name: m.review_show_inspector() }))[0]!
    expect(screen.queryAllByRole("complementary", { name: m.review_frame_inspector() })).toHaveLength(0)
    expect(screen.queryByRole("button", { name: m.review_close_inspector() })).toBeNull()
    expect(document.body).toHaveFocus()

    show.focus()
    await user.keyboard("{Enter}")
    // Only the specimen asked opens; its inspector takes focus, and that is the control Enter presses next.
    const closes = await screen.findAllByRole("button", { name: m.review_close_inspector() })
    expect(closes).toHaveLength(1)
    expect(screen.getAllByRole("complementary", { name: m.review_frame_inspector() })).toHaveLength(1)
    await user.keyboard("{Enter}")
    await vi.waitFor(() => expect(screen.queryByRole("button", { name: m.review_close_inspector() })).toBeNull())
    // Closing takes the focused control with it: focus goes to a control in the same workspace, never the body, and Tab moves on.
    expect(document.body).not.toHaveFocus()
    const before = document.activeElement
    await user.tab()
    expect(document.activeElement).not.toBe(before)
    expect(document.body).not.toHaveFocus()
  })
})

describe("catalogue FrameThumbnails specimens (astro-plan-v3s5k)", () => {
  it("names each tile with the quality words its badge shows (WCAG 2.5.3)", async () => {
    await renderPage(() => <DomainCatalogue />)
    const strip = await screen.findByRole("list", { name: m.review_view_filmstrip() })
    const names = [...strip.querySelectorAll("button[data-frame-id]")].map((b) => b.getAttribute("aria-label") ?? "")
    expect(names.length).toBeGreaterThan(0)
    for (const button of strip.querySelectorAll("button[data-frame-id]")) {
      const visible = button.textContent ?? ""
      const name = button.getAttribute("aria-label") ?? ""
      for (const word of [m.status_usable(), m.status_unusable(), m.status_unreviewed()]) if (visible.includes(word)) expect(name).toContain(word)
    }
    expect(names.some((n) => n.includes(m.status_usable()))).toBe(true)
  })
})
