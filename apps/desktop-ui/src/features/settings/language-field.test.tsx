import { render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it } from "vitest"
import { SettingsSection } from "@/components/app/settings"
import { m } from "@/lib/i18n"
import { LanguageField } from "./language-field"

describe("LanguageField (061 FR-007)", () => {
  it("names each language in its own words beside a flag", async () => {
    const user = userEvent.setup()
    render(<LanguageField />)
    const trigger = screen.getByRole("combobox")
    expect(within(trigger).getByText("English (UK)")).toBeInTheDocument()
    expect(trigger.querySelector("svg[data-flag='en-GB']")).not.toBeNull()

    await user.click(trigger)
    const portuguese = await screen.findByRole("option", { name: "Português (Brasil)" })
    expect(portuguese.querySelector("svg[data-flag='pt-BR']")).not.toBeNull()
    expect(screen.getByRole("option", { name: "English (UK)" }).querySelector("svg[data-flag='en-GB']")).not.toBeNull()
  })

  it("puts the machine-translation note under the select, not in the label column", () => {
    render(
      <SettingsSection title="Language">
        <LanguageField />
      </SettingsSection>,
    )
    const note = screen.getByText("Português (Brasil): machine-translated, not yet reviewed by a native speaker")
    expect(note.closest("[id$='-help']")).toBeNull()
    expect(screen.getByRole("combobox").getAttribute("aria-describedby")).toBeNull()
  })
})

describe("restart-setup confirm copy", () => {
  it("does not mention a step: setup is one page (D-W172)", () => {
    expect(m.about_restart_change()).toBe("Open first-run setup")
  })
})
