/**
 * Test helper: open Wrap up ▾ in the Project header. The Sessions tab swaps
 * its loading page for its body once the Project's inputs arrive, which
 * remounts the header and closes a menu opened before then; this clicks
 * again, after a full wait, until the menu stays open.
 */
import { screen } from "@testing-library/react"
import type userEvent from "@testing-library/user-event"
import { m } from "@/lib/i18n"

export async function openWrapUp(user: ReturnType<typeof userEvent.setup>): Promise<HTMLElement> {
  for (let attempt = 0; ; attempt++) {
    await user.click(await screen.findByRole("button", { name: m.wrapup_action() }))
    try {
      const menu = await screen.findByRole("menu", {}, { timeout: 2_000 })
      // Still open once the page has had a moment to settle.
      await new Promise((resolve) => setTimeout(resolve, 50))
      if (menu.isConnected) return menu
    } catch (error) {
      if (attempt >= 3) throw error
    }
  }
}
