/**
 * Test helper: open Wrap up ▾ in the Project header with one click. The
 * header stays mounted while the Sessions tab loads, so a menu opened before
 * then stays open.
 */
import { screen } from "@testing-library/react"
import type userEvent from "@testing-library/user-event"
import { m } from "@/lib/i18n"

export async function openWrapUp(user: ReturnType<typeof userEvent.setup>): Promise<HTMLElement> {
  await user.click(await screen.findByRole("button", { name: m.wrapup_action() }))
  return screen.findByRole("menu")
}
