/**
 * House rule (docs/design/copy.md): a UI needs no description. These owner-named
 * strings were removed; none may render and none may return to a message file.
 */
import { readdirSync, readFileSync } from "node:fs"
import path from "node:path"
import { describe, expect, it } from "vitest"

const REMOVED = [
  "One limit for every goal: a subject keeps one quality bar.",
  "What each light set gets",
  "Each night folder uses the version its lights pin",
  "Search your Targets, the catalogues or online",
  "Your library and its files are unchanged.",
  "link points to its original.",
  "links point to their originals.",
  "Nothing was written.",
  "Nothing changed.",
  "Frame inclusion and quality are unchanged",
  "No file was deleted, moved or modified",
  "so Activity lists operations only",
  "The preset sorts by",
  "In the night folder",
  "Na pasta da noite",
  "mixes versions with the same settings",
  "PlateVault retains last-observed metadata and decisions",
  "Cancellation prevented scanning from starting",
  "Light, dark or follow the system.",
  "Keep the window open and try again",
  "The operation was cancelled.",
  "metadata and quality decisions are kept as last observed",
  "Rejection decisions stay yours",
  "Shown next to built-in FWHM",
  "No units or PlateVault equivalent",
  "the export fitted a circular PSF",
  "The profile may extend beyond the frame",
  "Reopening this Project is off for now.",
  "Reabrir este projeto está desativado por enquanto.",
]

const MESSAGES = path.resolve(__dirname, "../../messages")
const SRC = path.resolve(__dirname, "..")

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) return entry.name === "paraglide" ? [] : sourceFiles(full)
    return /\.(ts|tsx)$/.test(entry.name) && !/\.test\./.test(entry.name) ? [full] : []
  })
}

describe("the no-description copy rule", () => {
  it("the base message file holds none of the removed strings", () => {
    const text = readFileSync(path.join(MESSAGES, "en-GB.json"), "utf8").toLowerCase()
    for (const phrase of REMOVED) expect(text, phrase).not.toContain(phrase.toLowerCase())
  })

  it("no source file hard-codes a removed string", () => {
    for (const file of sourceFiles(SRC)) {
      const text = readFileSync(file, "utf8").toLowerCase()
      for (const phrase of REMOVED) expect(text, `${file}: ${phrase}`).not.toContain(phrase.toLowerCase())
    }
  })
})
