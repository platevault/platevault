/**
 * Test helper: open Wrap up… from the Project menu in the header and return
 * its dialog. The header stays mounted while the Sessions tab loads.
 */
import { screen } from "@testing-library/react"
import type userEvent from "@testing-library/user-event"
import { m } from "@/lib/i18n"

export async function openWrapUp(user: ReturnType<typeof userEvent.setup>): Promise<HTMLElement> {
  await user.click(await screen.findByRole("button", { name: m.project_noun() }))
  await user.click(await screen.findByRole("menuitem", { name: `${m.wrapup_action()}…` }))
  return screen.findByRole("dialog", { name: m.wrapup_action() })
}
