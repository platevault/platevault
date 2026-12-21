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
  "Preview unavailable: the frame is Retired.",
  "How long before the event a reminder is raised.",
  "The Project's rigs don't capture this channel",
  "No {name} subject has a planned window this week",
  "Opening the library window",
  "Loading the interface",
  "Drawing the first page",
  "Activity lists the scans, measurements and adoptions PlateVault ran.",
  "Calibration keeps your darks, flats, bias and masters.",
  "Home shows what needs you, tonight's plan and what came in.",
  "Sessions lists every night's frames by filter, exposure and rig.",
  "Settings holds locations, equipment, sites, naming and appearance.",
  "Targets lists what you shoot and what is good tonight from your site.",
  "The executable this profile launches",
  "Half width in days from full Moon",
  "Masters older than this are flagged as old",
  "The service that answers an explicit lookup",
  "Applies at once to the whole app",
  "Applies at once and is remembered on this device",
  "Lowest altitude at which a Target counts as observable",
  "Sessions for this camera start settled as",
  "Off: no Target name is sent to a lookup service",
  "PlateVault closes, installs the update and opens the new version",
  "Click a plot to set the threshold",
  "Shown in the installed app",
  "A location counts as low on space",
  "Template for the names of this frame type",
  "Largest distance between the frame centres",
  "Design system reference",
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
