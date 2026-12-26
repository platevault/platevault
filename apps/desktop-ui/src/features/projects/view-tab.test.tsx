/**
 * The Project's View step over a mocked library host (069 PREP-FR-01, 02,
 * 10; J23 S8/S9, J24 S10/S11): Open in names the chosen application and
 * hands the View to it, Reveal View shows the folder, and the settings read
 * whether the application writes into its inputs.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, ApplyReport_Serialize, NativePathWire, PreviousItem_Serialize, Profile, ProjectInputs_Serialize, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { resetApplyRuns } from "./apply-run"
import { applyPreviewQuery, inputsQuery } from "./queries"
import { footprintText, kindText, modeText } from "./words"

const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const G1 = "33333333-3333-3333-3333-333333333333"
const PROFILE = "55555555-5555-5555-5555-555555555555"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000

const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

function inputs(profileId: string | null): ProjectInputs_Serialize {
  return {
    desired: {
      projectId: P,
      revision: 4,
      lifecycle: "open",
      settings: { mode: "copies", keywords: null, profileId, parent: path("/p") },
      groups: [{ id: G1, rigId: "rig", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: ["t"] }],
      sessions: [{ sessionId: S1, groupId: G1, placement: "framing", targetId: "t", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } }],
      captures: [],
    },
    keywords: { group: "GROUP", panel: "PANEL" },
    folders: [],
    pending: [],
    suggestions: [],
    panels: [],
    panelOffers: [],
    heldFrames: [],
  }
}

function profile(inputBehavior: "read_only" | "write_prone" | "unknown"): Profile {
  return { id: PROFILE, name: "Siril", kind: "siril", executable: path("/usr/bin/siril"), args: [], correctionRoute: "patched_copies", capabilityEvidence: { inputBehavior }, revision: 1, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z" }
}

const preview: ApplyPreview_Serialize = { projectId: P, desiredRevision: 4, appliedGeneration: 1, basisDigest: "d", projectFolder: path("/p/Cygnus HOO"), mode: "copies", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [] }

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    const answer = answers[command]
    if (answer) return answer(fields)
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "library_list_locations":
      case "library_list_operations":
      case "project_previous_items":
      case "prepare_profiles":
        return []
      case "project_list":
        return [summary]
      case "project_inputs":
        return inputs(null)
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_apply_preview":
        return preview
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderView(search = "stage=view") {
  // The app's own route table: it hands the Project page Settings' Developer Mode row.
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}?${search}`] })
  const client = createQueryClient()
  render(<AppRoot router={createAppRouter(history)} client={client} />)
  return client
}

/** The View settings section's More menu. */
async function openMore(user: ReturnType<typeof userEvent.setup>) {
  const heading = await screen.findByRole("heading", { name: m.project_view_settings() })
  const section = heading.closest("section") ?? heading.parentElement!.parentElement!
  await user.click(within(section).getByRole("button", { name: m.common_more() }))
}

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

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
  act(() => setLocale("en-GB"))
})

describe("View step", { timeout: TEST_MS }, () => {
  it("opens the View in the chosen application by the Project's id", async () => {
    const user = userEvent.setup()
    const { sent } = host({ prepare_profiles: () => [profile("read_only")], project_inputs: () => inputs(PROFILE) })
    renderView()
    expect(await screen.findByText("Siril")).toBeInTheDocument()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.project_open_in({ name: "Siril" }) }))
    await waitFor(() => expect(sent("project_view_open")).toEqual([{ command: "project_view_open", args: { projectId: P } }]))
  })

  const refusal = (code: string, identity: string, drift: { entries: NativePathWire[]; more: number } | null = null) => ({ code, identity, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift })

  // J24 S10a, PREP-FR-10: a drift refusal names each changed entry, the first few listed and the rest counted.
  it.each([
    ["two changed entries", ["Lights/Ha/Light_001.fits", "Lights/Ha/Light_002.fits"], 0],
    ["more entries than it lists", ["Lights/Ha/Light_001.fits", "Lights/Ha/Light_002.fits", "Lights/Ha/Light_003.fits", "Lights/Ha/Light_004.fits", "Lights/Ha/Light_005.fits"], 3],
  ])("names the changed entries when Open in is refused for %s", async (_case, entries, more) => {
    const user = userEvent.setup()
    host({
      prepare_profiles: () => [profile("read_only")],
      project_inputs: () => inputs(PROFILE),
      project_view_open: () => {
        throw refusal("identity_conflict", P, { entries: entries.map(path), more })
      },
    })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.project_open_in({ name: "Siril" }) }))
    const total = entries.length + more
    const reason = await screen.findByRole("button", { name: m.view_open_entries_changed({ count: total, n: String(total) }) })
    expect(screen.queryByText(m.view_open_not_confirmed({ name: "Siril" }))).not.toBeInTheDocument()
    reason.focus()
    await user.keyboard("{Enter}")
    const list = await screen.findByRole("list", { name: m.view_open_changed_entries() })
    const rows = within(list).getAllByRole("listitem").map((item) => item.textContent)
    expect(rows).toEqual([...entries, ...(more > 0 ? [m.view_open_changed_more({ n: String(more) })] : [])])
  })

  it("labels the folder in the Edit View settings dialog as Folder, and offers Not chosen as a selected application", async () => {
    const user = userEvent.setup()
    host({ prepare_profiles: () => [profile("read_only")] })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    expect(within(dialog).getByText(m.project_view_folder())).toBeInTheDocument()
    expect(within(dialog).queryByText(m.project_view_location())).toBeNull()
    expect(within(dialog).getByRole("combobox", { name: m.apps_col_application() })).toHaveTextContent(m.project_view_no_application())
  })

  // PREP-AC-42: the refusal names the location on the field, and nothing is saved.
  it("names the guard's reason on the folder field and saves nothing for a refused folder", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      library_pick_folder: () => path("/data/captures/Proj"),
      project_folder_check: () => ({ reason: "overlaps_location", location: "Captures" }),
    })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: new RegExp(m.verb_choose()) }))
    expect(await within(dialog).findByText(m.project_folder_guard_overlaps_location({ name: "Captures" }))).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(sent("project_set_view_settings")).toHaveLength(0)
  })

  // PREP-AC-44: a picked folder on a removable drive preselects Copy with the Removable chip; an explicit Link is kept.
  it("preselects the probe's mode for a picked folder, shows its chip", async () => {
    const user = userEvent.setup()
    const recommendation = { preselected: "copies", chip: "removable", linkSelectable: true, copyOffered: true }
    const withSymlinks = inputs(null)
    withSymlinks.desired.settings.mode = "symlinks"
    const { sent } = host({
      project_inputs: () => withSymlinks,
      project_set_view_settings: () => inputs(null).desired,
      library_pick_folder: () => path("/Volumes/USB/Astro"),
      project_folder_link_recommendation: () => recommendation,
    })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: new RegExp(m.verb_choose()) }))
    expect(await within(dialog).findByText(m.link_chip_removable())).toBeInTheDocument()
    const save = within(dialog).getByRole("button", { name: m.settings_save() })
    await user.click(save)
    await waitFor(() => expect(sent("project_set_view_settings")).toHaveLength(1))
    expect(sent("project_set_view_settings")[0]!.args).toMatchObject({ settings: { mode: "copies", parent: { display: "/Volumes/USB/Astro" } } })
  })

  it("keeps an explicit Link on a Copy recommendation", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_set_view_settings: () => inputs(null).desired,
      library_pick_folder: () => path("/Volumes/USB/Astro"),
      project_folder_link_recommendation: () => ({ preselected: "copies", chip: "removable", linkSelectable: true, copyOffered: true }),
    })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: new RegExp(m.verb_choose()) }))
    await within(dialog).findByText(m.link_chip_removable())
    await user.click(within(dialog).getByRole("button", { name: modeText(m, "symlinks") }))
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_set_view_settings")).toHaveLength(1))
    expect(sent("project_set_view_settings")[0]!.args).toMatchObject({ settings: { mode: "symlinks" } })
  })

  // PREP-AC-41: with no folder yet, the library default pre-fills; one that is gone reads unavailable and is not used.
  it.each([
    ["pre-fills an available default", { state: "available", parent: path("/home/me/Astro") }, "/home/me/Astro", null],
    ["says an unavailable default is unavailable and pre-fills nothing", { state: "unavailable", parent: path("/mnt/gone"), cause: { cause: "missing" } }, "", m.project_folder_default_unavailable({ path: "/mnt/gone" })],
  ])("%s", async (_name, fallback, shown, note) => {
    const user = userEvent.setup()
    const none = inputs(null)
    none.desired.settings.parent = null
    host({ project_inputs: () => none, project_folder_default: () => fallback })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(within(dialog).getByRole("textbox", { name: m.project_view_folder() })).toHaveValue(shown))
    if (note) expect(await within(dialog).findByText(note)).toBeInTheDocument()
  })

  it("saves a changed GROUP keyword with the View settings at the reviewed revision", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_set_view_settings: () => inputs(null).desired })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    const group = await within(dialog).findByRole("textbox", { name: m.naming_keyword_group() })
    expect(group).toHaveValue("GROUP")
    await user.clear(group)
    await user.type(group, "SET")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_set_view_settings")).toHaveLength(1))
    expect(sent("project_set_view_settings")[0]!.args).toMatchObject({ expectedRevision: 4, settings: { keywords: { group: "SET", panel: "PANEL" } } })
  })

  it("refuses an invalid keyword with the naming rule's message and saves nothing", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    const panel = await within(dialog).findByRole("textbox", { name: m.targets_panel() })
    await user.clear(panel)
    await user.type(panel, "bad_name")
    expect(await within(dialog).findByText(m.settings_keyword_invalid({ name: "bad_name" }))).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(sent("project_set_view_settings")).toHaveLength(0)
  })

  // The library's refusals carry no typed reason: one code covers several causes, so the words claim none.
  it.each([
    ["an unlocated executable", "source_unavailable", PROFILE],
    ["an OS launch failure", "source_unavailable", PROFILE],
  ])("names the application without a cause when Open in is refused for %s", async (_case, code, identity) => {
    const user = userEvent.setup()
    host({
      prepare_profiles: () => [profile("read_only")],
      project_inputs: () => inputs(PROFILE),
      project_view_open: () => {
        throw refusal(code, identity)
      },
    })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.project_open_in({ name: "Siril" }) }))
    expect(await screen.findByText(m.view_open_launch_fails({ name: "Siril" }))).toBeInTheDocument()
    expect(screen.queryByText(m.view_open_not_located({ name: "Siril" }))).not.toBeInTheDocument()
    expect(screen.queryByText(m.action_failure_source_unavailable())).not.toBeInTheDocument()
  })

  it.each(["changed entries", "an Apply still running", "a change during the check"])("names the View without a cause when Open in is refused for %s", async () => {
    const user = userEvent.setup()
    host({
      prepare_profiles: () => [profile("read_only")],
      project_inputs: () => inputs(PROFILE),
      project_view_open: () => {
        throw refusal("identity_conflict", P)
      },
    })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.project_open_in({ name: "Siril" }) }))
    expect(await screen.findByText(m.view_open_not_confirmed({ name: "Siril" }))).toBeInTheDocument()
    expect(screen.queryByText(m.view_open_entries_changed_unnamed())).not.toBeInTheDocument()
    expect(screen.queryByText(m.action_failure_identity_conflict())).not.toBeInTheDocument()
  })

  it("reads Opened in the application after a successful launch", async () => {
    const user = userEvent.setup()
    host({ prepare_profiles: () => [profile("read_only")], project_inputs: () => inputs(PROFILE), project_view_open: () => null })
    renderView()
    expect(screen.queryByText(m.view_open_opened({ name: "Siril" }))).not.toBeInTheDocument()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.project_open_in({ name: "Siril" }) }))
    expect(await screen.findByText(m.view_open_opened({ name: "Siril" }))).toBeInTheDocument()
  })

  it("offers Locate in Settings › Applications when the launch is refused for the application", async () => {
    const user = userEvent.setup()
    host({
      prepare_profiles: () => [profile("read_only")],
      project_inputs: () => inputs(PROFILE),
      project_view_open: () => {
        throw refusal("source_unavailable", PROFILE)
      },
    })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.project_open_in({ name: "Siril" }) }))
    const reason = await screen.findByRole("button", { name: m.view_open_launch_fails({ name: "Siril" }) })
    reason.focus()
    await user.keyboard("{Enter}")
    // The shell's overlay opens the application's own Edit dialog over the View tab; it no longer leaves for Settings.
    const locate = await screen.findByRole("button", { name: `${m.settings_locate_named({ name: "Siril" })}…` })
    await waitFor(() => expect(locate).toBeEnabled())
    await user.click(locate)
    expect(await screen.findByRole("dialog", { name: m.settings_edit_title({ name: "Siril" }) })).toBeInTheDocument()
  })

  it("reveals the View folder by the Project's id", async () => {
    const user = userEvent.setup()
    const { sent } = host({ prepare_profiles: () => [profile("read_only")], project_inputs: () => inputs(PROFILE), project_view_reveal: () => "target" })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.view_reveal() }))
    await waitFor(() => expect(sent("project_view_reveal")).toEqual([{ command: "project_view_reveal", args: { projectId: P } }]))
  })

  it("keeps Open in unavailable and sends nothing while no application is chosen", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    renderView()
    await openMore(user)
    const item = await screen.findByRole("menuitem", { name: m.project_open_in({ name: m.view_your_tool() }) })
    expect(item).toHaveAttribute("aria-disabled", "true")
    await user.click(item)
    expect(sent("project_view_open")).toHaveLength(0)
  })

  it("names whether the chosen application writes into its inputs", async () => {
    host({ prepare_profiles: () => [profile("write_prone")], project_inputs: () => inputs(PROFILE) })
    renderView()
    expect(await screen.findByText(m.apps_badge_write_prone())).toBeInTheDocument()
  })

  it("lists each proof as one row: what it covers, Verified, then its source", async () => {
    const proven: Profile = { ...profile("read_only"), capabilityEvidence: { inputBehavior: "read_only", proofs: [{ capability: "input", evidence: "Siril 1.4 read 12 lights, mtimes unchanged" }, { capability: "layout", evidence: "lights/ flats/ sets loaded from View" }] } }
    host({ prepare_profiles: () => [proven], project_inputs: () => inputs(PROFILE) })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: "Siril" }) })
    const input = within(table).getByRole("rowheader", { name: m.view_evidence_input() }).closest("tr")!
    expect(within(input).getByText(m.view_evidence_verified())).toBeInTheDocument()
    expect(within(input).getByText("Siril 1.4 read 12 lights, mtimes unchanged")).toBeInTheDocument()
    const layout = within(table).getByRole("rowheader", { name: m.view_evidence_layout() }).closest("tr")!
    expect(within(layout).getByText(m.view_evidence_verified())).toBeInTheDocument()
    expect(within(layout).getByText("lights/ flats/ sets loaded from View")).toBeInTheDocument()
  })

  it("reads a capability with no proof as Not verified, never as supported", async () => {
    const proven: Profile = { ...profile("read_only"), capabilityEvidence: { inputBehavior: "read_only", proofs: [{ capability: "input", evidence: "Siril 1.4 read 12 lights, mtimes unchanged" }] } }
    host({ prepare_profiles: () => [proven], project_inputs: () => inputs(PROFILE) })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: "Siril" }) })
    for (const label of [m.view_evidence_layout(), m.view_evidence_configuration()]) {
      const row = within(table).getByRole("rowheader", { name: label }).closest("tr")!
      expect(within(row).getByText(m.run_profile_not_verified())).toBeInTheDocument()
      expect(within(row).getByText(m.view_evidence_no_proof())).toBeInTheDocument()
      expect(within(row).queryByText(m.view_evidence_verified())).toBeNull()
    }
  })

  it("gives two proofs of one capability a row each", async () => {
    const proven: Profile = { ...profile("read_only"), capabilityEvidence: { proofs: [{ capability: "layout", evidence: "WBPP loaded NIGHT_ folders" }, { capability: "layout", evidence: "WBPP grouped by GROUP" }] } }
    host({ prepare_profiles: () => [proven], project_inputs: () => inputs(PROFILE) })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: "Siril" }) })
    expect(within(table).getAllByRole("rowheader", { name: m.view_evidence_layout() })).toHaveLength(2)
    expect(within(table).getByText("WBPP loaded NIGHT_ folders")).toBeInTheDocument()
    expect(within(table).getByText("WBPP grouped by GROUP")).toBeInTheDocument()
  })

  it("reads configuration as not verified for a generic application, and claims nothing it has no proof for", async () => {
    host({ prepare_profiles: () => [{ ...profile("unknown"), name: "Tool", kind: "generic", capabilityEvidence: {} }], project_inputs: () => inputs(PROFILE) })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: "Tool" }) })
    const configuration = within(table).getByRole("rowheader", { name: m.view_evidence_configuration() }).closest("tr")!
    expect(within(configuration).getByText(m.run_profile_not_verified())).toBeInTheDocument()
    expect(within(table).getAllByText(m.run_profile_not_verified())).toHaveLength(3)
    expect(within(table).queryByText(m.view_evidence_verified())).toBeNull()
  })

  it("reads a generic application's configuration as Not verified, with its source, when a proof is recorded", async () => {
    const generic: Profile = { ...profile("unknown"), name: "Tool", kind: "generic", capabilityEvidence: { proofs: [{ capability: "configuration", evidence: "observed launch args" }] } }
    host({ prepare_profiles: () => [generic], project_inputs: () => inputs(PROFILE) })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: "Tool" }) })
    const configuration = within(table).getByRole("rowheader", { name: m.view_evidence_configuration() }).closest("tr")!
    expect(within(configuration).getByText(m.run_profile_not_verified())).toBeInTheDocument()
    expect(within(configuration).queryByText(m.view_evidence_verified())).toBeNull()
    expect(within(configuration).getByText("observed launch args")).toBeInTheDocument()
  })

  it("shows the saved application as loading, not Not chosen, while profiles load", async () => {
    host({ prepare_profiles: () => new Promise(() => {}), project_inputs: () => inputs(PROFILE) })
    renderView()
    expect(await screen.findByText(m.project_view_application_loading())).toBeInTheDocument()
    expect(screen.queryByText(m.project_view_no_application())).toBeNull()
  })

  it("shows the saved application as unavailable, not Not chosen, when profiles fail to load", async () => {
    host({ prepare_profiles: () => Promise.reject(new Error("boom")), project_inputs: () => inputs(PROFILE) })
    renderView()
    expect(await screen.findByText(m.project_view_application_unavailable(), undefined, { timeout: 10_000 })).toBeInTheDocument()
    expect(screen.queryByText(m.project_view_no_application())).toBeNull()
  }, TEST_MS)

  it("names the evidence table's columns, and its sort controls take the keyboard", async () => {
    const user = userEvent.setup()
    host({ prepare_profiles: () => [profile("read_only")], project_inputs: () => inputs(PROFILE) })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: "Siril" }) })
    for (const header of [m.view_evidence_covers(), m.view_evidence_status(), m.view_evidence_source()]) expect(within(table).getByRole("columnheader", { name: new RegExp(header) })).toBeInTheDocument()
    const sort = within(table).getAllByRole("button")[0]!
    sort.focus()
    expect(sort).toHaveFocus()
    const covers = within(table).getByRole("columnheader", { name: new RegExp(m.view_evidence_covers()) })
    expect(covers).toHaveAttribute("aria-sort", "none")
    await user.keyboard("{Enter}")
    expect(covers).toHaveAttribute("aria-sort", "ascending")
    const names = within(table).getAllByRole("rowheader").map((h) => h.textContent)
    expect(names).toEqual([...names].sort((a, b) => a!.localeCompare(b!)))
  })

  it("shows no evidence while no application is chosen", async () => {
    host({ prepare_profiles: () => [profile("read_only")], project_inputs: () => inputs(null) })
    renderView()
    expect(await screen.findByText(m.project_view_no_application())).toBeInTheDocument()
    expect(screen.queryByRole("table", { name: m.calibration_choices_evidence_of({ name: "Siril" }) })).toBeNull()
  })

  it("reads input writes as unknown when the application has no evidence", async () => {
    host({ prepare_profiles: () => [{ ...profile("unknown"), capabilityEvidence: {} }], project_inputs: () => inputs(PROFILE) })
    renderView()
    expect(await screen.findByText(m.apps_badge_writes_unknown())).toBeInTheDocument()
  })
})

describe("Apply sheet: symlinks need Windows Developer Mode", { timeout: TEST_MS }, () => {
  const refused: ApplyPreview_Serialize = { ...preview, mode: "symlinks", blockers: [{ blocker: "symlinks_unavailable" }] }
  const generic: Profile = { ...profile("read_only"), name: "Tool", kind: "generic" }

  it("switches the Project to Copies at the reviewed revision, writing nothing else", async () => {
    const user = userEvent.setup()
    const linked = inputs(PROFILE)
    linked.desired.settings.mode = "symlinks"
    const { sent } = host({ project_apply_preview: () => refused, prepare_profiles: () => [generic], project_inputs: () => linked, project_set_view_settings: () => linked.desired })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_developer_mode_off())).toBeInTheDocument()
    await user.click(await within(dialog).findByRole("button", { name: m.project_use_copies() }))
    await waitFor(() => expect(sent("project_set_view_settings")).toHaveLength(1))
    expect(sent("project_set_view_settings")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, settings: { ...linked.desired.settings, mode: "copies" } })
    expect(sent("project_apply")).toHaveLength(0)
  })

  it("offers no Use copies for a Siril Project, whose sets are symlinks either way", async () => {
    const linked = inputs(PROFILE)
    linked.desired.settings.mode = "symlinks"
    host({ project_apply_preview: () => refused, prepare_profiles: () => [profile("read_only")], project_inputs: () => linked })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_developer_mode_off())).toBeInTheDocument()
    expect(within(dialog).getByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
    expect(within(dialog).queryByRole("button", { name: m.project_use_copies() })).not.toBeInTheDocument()
  })

  it("checks symlinks in the Project's processing location on a click, then reads the preview again and clears the refusal", async () => {
    const user = userEvent.setup()
    let reads = 0
    const { sent } = host({
      project_apply_preview: () => (++reads === 1 ? refused : { ...refused, blockers: [] }),
      prepare_profiles: () => [generic],
      project_inputs: () => inputs(PROFILE),
      library_check_symlinks: () => "available",
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_developer_mode_off())).toBeInTheDocument()
    // Opening the refusal runs no check: the check writes into the folder.
    expect(sent("library_check_symlinks")).toHaveLength(0)
    await user.click(await within(dialog).findByRole("button", { name: m.settings_developer_mode_check() }))
    await waitFor(() => expect(sent("library_check_symlinks")).toHaveLength(1))
    expect((sent("library_check_symlinks")[0]!.args.folder as NativePathWire).display).toBe("/p")
    await waitFor(() => expect(within(dialog).queryByText(m.view_developer_mode_off())).not.toBeInTheDocument())
    expect(reads).toBeGreaterThanOrEqual(2)
  })

  it("offers Open Windows settings on the refusal, for a Siril Project too", async () => {
    const user = userEvent.setup()
    const linked = inputs(PROFILE)
    linked.desired.settings.mode = "symlinks"
    const { sent } = host({ project_apply_preview: () => refused, prepare_profiles: () => [profile("read_only")], project_inputs: () => linked })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    await user.click(await within(dialog).findByRole("button", { name: m.settings_open_windows_settings() }))
    await waitFor(() => expect(sent("library_open_developer_settings")).toHaveLength(1))
    expect(within(dialog).queryByRole("button", { name: m.project_use_copies() })).not.toBeInTheDocument()
  })

  it("clears the refusal after Off, Open Windows settings, On, Check again, from the preview read again, with no folder probe (J24 S1a)", async () => {
    const user = userEvent.setup()
    let on = false
    let reads = 0
    const { sent } = host({
      // The host's own read decides: the refusal clears only when the preview says so.
      project_apply_preview: () => (++reads, on ? { ...refused, blockers: [] } : refused),
      prepare_profiles: () => [generic],
      project_inputs: () => inputs(PROFILE),
      library_developer_mode: () => on,
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_developer_mode_off())).toBeInTheDocument()
    expect(await within(dialog).findByText(m.status_off())).toBeInTheDocument()
    // One owner: the row offers Open Windows settings, the notice does not offer it again.
    expect(within(dialog).getAllByRole("button", { name: m.settings_open_windows_settings() })).toHaveLength(1)
    await user.click(within(dialog).getByRole("button", { name: m.settings_open_windows_settings() }))
    await waitFor(() => expect(sent("library_open_developer_settings")).toHaveLength(1))
    on = true
    const before = reads
    await user.click(within(dialog).getByRole("button", { name: m.apps_check_again() }))
    await waitFor(() => expect(within(dialog).queryByText(m.view_developer_mode_off())).not.toBeInTheDocument())
    expect(reads).toBeGreaterThan(before)
    expect(sent("library_developer_mode").length).toBeGreaterThanOrEqual(2)
    expect(sent("library_check_symlinks")).toHaveLength(0)
  })

  it("keeps the refusal after Check again reads On while the preview still refuses: the registry bit alone never clears it", async () => {
    const user = userEvent.setup()
    let on = false
    let reads = 0
    host({
      project_apply_preview: () => (++reads, refused),
      prepare_profiles: () => [generic],
      project_inputs: () => inputs(PROFILE),
      library_developer_mode: () => on,
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.status_off())).toBeInTheDocument()
    on = true
    const before = reads
    await user.click(within(dialog).getByRole("button", { name: m.apps_check_again() }))
    expect(await within(dialog).findByText(m.status_on())).toBeInTheDocument()
    await waitFor(() => expect(reads).toBeGreaterThan(before))
    expect(within(dialog).getByText(m.view_developer_mode_off())).toBeInTheDocument()
    // A current registry On: the settings page has nothing left to offer.
    expect(within(dialog).queryByRole("button", { name: m.settings_open_windows_settings() })).not.toBeInTheDocument()
  })

  it("keeps the reviewed refusal when Check again fails after a background refresh read no blocker", async () => {
    const user = userEvent.setup()
    let reads = 0
    host({
      // Open: refused. Background refresh: no blocker. Check again: the read fails.
      project_apply_preview: () => {
        reads += 1
        if (reads === 1) return refused
        if (reads === 2) return { ...refused, blockers: [] }
        throw { code: "persistence_failure", retry: "retry", successors: [] }
      },
      prepare_profiles: () => [generic],
      project_inputs: () => inputs(PROFILE),
      library_developer_mode: () => true,
    })
    const client = renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_developer_mode_off())).toBeInTheDocument()
    // A background refresh never replaces the reviewed plan.
    await act(() => client.invalidateQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    await waitFor(() => expect(reads).toBe(2))
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
    expect(within(dialog).getByText(m.view_developer_mode_off())).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.apps_check_again() }))
    await waitFor(() => expect(reads).toBe(3))
    // The failed read still carries the background data; it must not stand in for a fresh read.
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
    expect(within(dialog).getByText(m.view_developer_mode_off())).toBeInTheDocument()
    expect(within(dialog).getByRole("button", { name: m.project_apply() })).toHaveAttribute("aria-disabled", "true")
  })

  it("keeps an Off check on screen while a delayed preview reads the same refusal again", async () => {
    const user = userEvent.setup()
    let reads = 0
    host({
      project_apply_preview: () => (++reads === 1 ? refused : new Promise((resolve) => setTimeout(() => resolve(refused), 120))),
      prepare_profiles: () => [generic],
      project_inputs: () => inputs(PROFILE),
      library_check_symlinks: () => "developer_mode_off",
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    await user.click(await within(dialog).findByRole("button", { name: m.settings_developer_mode_check() }))
    expect(await within(dialog).findByRole("button", { name: m.apps_check_again() })).toBeInTheDocument()
    await waitFor(() => expect(reads).toBeGreaterThanOrEqual(2))
    await act(() => new Promise((resolve) => setTimeout(resolve, 250)))
    expect(within(dialog).getByText(m.view_developer_mode_off())).toBeInTheDocument()
    expect(within(dialog).getByRole("button", { name: m.apps_check_again() })).toBeInTheDocument()
    expect(within(dialog).queryByText(m.status_not_checked())).not.toBeInTheDocument()
  })

  it("keeps a check's result for the folder it checked: a new processing location reads Not checked", async () => {
    const user = userEvent.setup()
    let parent = "/p"
    const current = () => {
      const next = inputs(PROFILE)
      next.desired.settings = { ...next.desired.settings, mode: "symlinks", parent: path(parent) }
      return next
    }
    host({
      project_apply_preview: () => refused,
      prepare_profiles: () => [generic],
      project_inputs: () => current(),
      library_check_symlinks: () => "developer_mode_off",
      project_set_view_settings: () => {
        parent = "/q"
        return current().desired
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    await user.click(await within(dialog).findByRole("button", { name: m.settings_developer_mode_check() }))
    await waitFor(() => expect(within(dialog).queryByText(m.status_not_checked())).not.toBeInTheDocument())
    await user.click(await within(dialog).findByRole("button", { name: m.project_use_copies() }))
    expect(await within(dialog).findByText(m.status_not_checked())).toBeInTheDocument()
    expect(within(dialog).getByText(m.settings_symlinks_in({ name: "/q" }))).toBeInTheDocument()
  })
})

describe("Pending changes: Discard where the Project made the change (J25 S4)", { timeout: TEST_MS }, () => {
  const S2 = "44444444-4444-4444-4444-444444444444"
  const S3 = "66666666-6666-6666-6666-666666666666"
  const G2 = "77777777-7777-7777-7777-777777777777"
  function pendingInputs(lifecycle: "open" | "closed" = "open"): ProjectInputs_Serialize {
    const base = inputs(null)
    base.desired.lifecycle = lifecycle
    base.desired.groups.push({ ...base.desired.groups[0]!, id: G2, name: "Rig · 2", position: 1 })
    base.desired.sessions.push({ ...base.desired.sessions[0]!, sessionId: S2, groupId: G2, placement: "user" }, { ...base.desired.sessions[0]!, sessionId: S3 })
    base.pending = [
      { change: "session_added", sessionId: S1, groupId: G1 },
      { change: "session_moved", sessionId: S2, fromGroup: G1, toGroup: G2 },
      { change: "calibration_changed", sessionId: S3, kind: "flat", from: { state: "declined" }, to: { state: "declined" } },
      { change: "library_rejected", sessionId: S3, captureKeys: ["a", "b"] },
    ]
    return base
  }
  const added = () => m.pending_session_added({ session: "–", group: "Rig · Framing 1" })
  const moved = () => m.project_change_session_moved({ session: "–", from: "Rig · Framing 1", to: "Rig · 2" })
  const recalibrated = () => m.project_change_calibration({ kind: kindText(m, "flat"), session: "–" })
  const rejected = () => m.project_change_frames_rejected({ frames: m.project_frames_count({ count: 2, n: 2 }), session: "–" })
  const rowMenu = async (user: ReturnType<typeof userEvent.setup>, name: string) => user.click(await screen.findByRole("button", { name: m.actions_for({ name }) }))

  it("discards an added session by sending its change at the read revision", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_inputs: () => pendingInputs(), project_discard_change: () => pendingInputs().desired })
    renderView()
    await rowMenu(user, added())
    await user.click(await screen.findByRole("menuitem", { name: m.project_discard() }))
    await waitFor(() => expect(sent("project_discard_change")).toHaveLength(1))
    expect(sent("project_discard_change")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, change: { change: "session_added", sessionId: S1, groupId: G1 } })
    expect(sent("project_remove_sessions")).toHaveLength(0)
  })

  it("discards a group move with the library's own discard, never a move back", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_inputs: () => pendingInputs(), project_discard_change: () => pendingInputs().desired })
    renderView()
    await rowMenu(user, moved())
    await user.click(await screen.findByRole("menuitem", { name: m.project_discard() }))
    await waitFor(() => expect(sent("project_discard_change")).toHaveLength(1))
    expect(sent("project_discard_change")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, change: { change: "session_moved", sessionId: S2, fromGroup: G1, toGroup: G2 } })
    expect(sent("project_move_sessions")).toHaveLength(0)
  })

  it("offers Discard on every row the Project made", async () => {
    const user = userEvent.setup()
    const own = () => {
      const base = pendingInputs()
      base.pending = [
        { change: "group_renamed", groupId: G2, from: "Rig · Framing 2", to: "Rig · 2" },
        { change: "mode_switched", from: "symlinks", to: "copies" },
      ]
      return base
    }
    const { sent } = host({ project_inputs: own, project_discard_change: () => own().desired })
    renderView()
    await rowMenu(user, m.project_change_group_renamed({ from: "Rig · Framing 2", to: "Rig · 2" }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_discard() }))
    await rowMenu(user, m.project_change_mode({ mode: modeText(m, "copies") }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_discard() }))
    await waitFor(() => expect(sent("project_discard_change")).toHaveLength(2))
    expect(sent("project_discard_change").map((call) => (call.args as { change: { change: string } }).change.change)).toEqual(["group_renamed", "mode_switched"])
  })

  it("offers no Discard on a calibration reassignment: it links the session and offers Remove from Project", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_inputs: () => pendingInputs(), project_remove_sessions: () => pendingInputs().desired })
    renderView()
    await rowMenu(user, recalibrated())
    expect(await screen.findByRole("menuitem", { name: m.project_open_session() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.project_discard() })).not.toBeInTheDocument()
    await user.click(screen.getByRole("menuitem", { name: new RegExp(m.project_remove_session()) }))
    const confirm = await screen.findByRole("alertdialog")
    await user.click(within(confirm).getByRole("button", { name: m.project_remove() }))
    await waitFor(() => expect(sent("project_remove_sessions")).toHaveLength(1))
    expect(sent("project_remove_sessions")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, sessions: [S3] })
  })

  it("offers Remove from Project and no Discard on a Library rejection; cancel keeps it, confirm removes only the membership", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_inputs: () => pendingInputs(), project_remove_sessions: () => pendingInputs().desired })
    renderView()
    await rowMenu(user, rejected())
    expect(await screen.findByRole("menuitem", { name: m.project_open_session() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.project_discard() })).not.toBeInTheDocument()
    await user.click(screen.getByRole("menuitem", { name: new RegExp(m.project_remove_session()) }))
    const cancel = await screen.findByRole("alertdialog")
    await user.click(within(cancel).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument())
    expect(sent("project_remove_sessions")).toHaveLength(0)
    await rowMenu(user, rejected())
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(m.project_remove_session()) }))
    const confirm = await screen.findByRole("alertdialog")
    await user.click(within(confirm).getByRole("button", { name: m.project_remove() }))
    await waitFor(() => expect(sent("project_remove_sessions")).toHaveLength(1))
    expect(sent("project_remove_sessions")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, sessions: [S3] })
    // The Library's mark is the Library's: nothing restores or changes the frames.
    expect(sent("project_set_frames")).toHaveLength(0)
  })

  it("offers no Discard on a Closed Project", async () => {
    const user = userEvent.setup()
    host({ project_list: () => [{ ...summary, lifecycle: "closed" }], project_inputs: () => pendingInputs("closed") })
    renderView()
    await rowMenu(user, added())
    expect(await screen.findByRole("menuitem", { name: m.project_open_session() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.project_discard() })).not.toBeInTheDocument()
  })
})

describe("Apply sheet: the changes it applies (J21 S9, J25 S5)", { timeout: TEST_MS }, () => {
  const G2 = "77777777-7777-7777-7777-777777777777"
  const S2 = "44444444-4444-4444-4444-444444444444"
  const S3 = "66666666-6666-6666-6666-666666666666"
  const S4 = "88888888-8888-8888-8888-888888888888"
  const group2 = (base: ProjectInputs_Serialize) => ({ ...base.desired.groups[0]!, id: G2, name: "Rig · 2", position: 1 })
  const member = (base: ProjectInputs_Serialize, sessionId: string, groupId: string, placement: "framing" | "user" = "framing") => ({ ...base.desired.sessions[0]!, sessionId, groupId, placement })
  const capture = (sessionId: string, n: number, inclusion: ProjectInputs_Serialize["desired"]["captures"][number]["inclusion"]) => ({ captureKey: `${sessionId}-${n}`, sessionId, copies: [], inclusion, qualityWhenAdded: "usable" as const })
  const lightEntry = (captureKey: string): ApplyPreview_Serialize["entries"][number] => ({ path: path(`/p/Cygnus HOO/View/${captureKey}.fits`), source: { source: "light", captureKey, assetId: `asset-${captureKey}` }, placement: { kind: "copy" }, sizeBytes: 1 })
  const dialogApply = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: m.project_apply() })

  it("lists each pending change with its source", async () => {
    host({
      project_inputs: () => {
        const base = inputs(null)
        base.desired.groups.push(group2(base))
        base.desired.sessions.push(member(base, S2, G2, "user"), member(base, S3, G1))
        base.pending = [
          { change: "session_added", sessionId: S1, groupId: G1 },
          { change: "session_moved", sessionId: S2, fromGroup: G1, toGroup: G2 },
          { change: "calibration_changed", sessionId: S3, kind: "flat", from: { state: "declined" }, to: { state: "declined" } },
        ]
        return base
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.pending_session_added({ session: "–", group: "Rig · Framing 1" }))).toBeInTheDocument()
    expect(within(dialog).getByText(m.project_change_session_moved({ session: "–", from: "Rig · Framing 1", to: "Rig · 2" }))).toBeInTheDocument()
    expect(within(dialog).getByText(m.project_change_calibration({ kind: kindText(m, "flat"), session: "–" }))).toBeInTheDocument()
    expect(within(dialog).getByText(m.project_change_source_calibration())).toBeInTheDocument()
    await waitFor(() => expect(dialogApply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("lists each session and its included lights on a first Apply, which has no pending changes yet", async () => {
    const lights = [42, 48, 40, 36]
    const sessions = [S1, S2, S3, S4]
    // The reviewed plan places each included light but one in S1 that was marked Unusable after it was added: its stored flag still says included.
    const stale = capture(S1, 999, { state: "included", basis: "usable" })
    const planned = sessions.flatMap((id, i) => Array.from({ length: lights[i]! }, (_, n) => lightEntry(`${id}-${n}`)))
    host({
      project_apply_preview: () => ({ ...preview, appliedGeneration: null, entries: planned }),
      project_inputs: () => {
        const base = inputs(null)
        base.desired.sessions = sessions.map((id) => member(base, id, G1))
        base.desired.captures = sessions.flatMap((id, i) => Array.from({ length: lights[i]! }, (_, n) => capture(id, n, { state: "included", basis: "usable" })))
        // Six Unusable lights are excluded and are not in the View.
        base.desired.captures.push(...Array.from({ length: 6 }, (_, n) => capture(S2, 100 + n, { state: "excluded", basis: "unusable" })), stale)
        base.pending = []
        return base
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    for (const count of lights)
      expect(await within(dialog).findByText(m.project_apply_first_session({ session: "–", frames: m.project_frames_count({ count, n: count }), group: "Rig · Framing 1" }))).toBeInTheDocument()
    expect(within(dialog).getAllByText(m.project_change_source_project())).toHaveLength(4)
    expect(lights.reduce((a, b) => a + b)).toBe(166)
  })

  it("shows the change list as unread, not as no changes, and keeps Apply unavailable when it cannot be read", async () => {
    host({
      project_inputs: () => {
        throw { code: "persistence_failure", retry: "retry", successors: [] }
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_changes_unread())).toBeInTheDocument()
    expect(dialogApply(dialog)).toHaveAttribute("aria-disabled", "true")
  })

  it("keeps Apply unavailable when the change list is of another revision than the reviewed plan", async () => {
    host({ project_inputs: () => ({ ...inputs(null), desired: { ...inputs(null).desired, revision: 5 }, pending: [{ change: "session_added", sessionId: S1, groupId: G1 }] }) })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_changes_mismatch())).toBeInTheDocument()
    expect(within(dialog).queryByText(m.pending_session_added({ session: "–", group: "Rig · Framing 1" }))).not.toBeInTheDocument()
    expect(dialogApply(dialog)).toHaveAttribute("aria-disabled", "true")
  })

  it("says to re-add the View in the tool when a split gives the Project its first group folders", async () => {
    host({
      project_inputs: () => {
        const base = inputs(null)
        base.desired.groups.push(group2(base))
        base.desired.sessions = [member(base, S1, G2, "user"), member(base, S2, G1)]
        base.pending = [
          { change: "group_added", groupId: G2, name: "Rig · 2" },
          { change: "session_moved", sessionId: S1, fromGroup: G1, toGroup: G2 },
        ]
        return base
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.project_apply_readd_view())).toBeInTheDocument()
  })

  it("says nothing about re-adding the View when the only group is renamed: a one-group View has no group folder", async () => {
    host({ project_inputs: () => ({ ...inputs(null), pending: [{ change: "group_renamed", groupId: G1, from: "Rig · Framing 0", to: "Rig · Framing 1" }] }) })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.project_change_group_renamed({ from: "Rig · Framing 0", to: "Rig · Framing 1" }))).toBeInTheDocument()
    expect(within(dialog).queryByText(m.project_apply_readd_view())).not.toBeInTheDocument()
  })

  it("says nothing about re-adding the View when only the panel keyword changes and no group is a panel", async () => {
    host({
      project_inputs: () => {
        const base = inputs(null)
        base.desired.groups.push(group2(base))
        base.pending = [{ change: "keywords_changed", from: { group: "GROUP", panel: "PANEL" }, to: { group: "GROUP", panel: "MOSAIC" } }]
        return base
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.project_change_keywords())).toBeInTheDocument()
    expect(within(dialog).queryByText(m.project_apply_readd_view())).not.toBeInTheDocument()
  })

  it("says to re-add the View when the group keyword changes", async () => {
    host({
      project_inputs: () => {
        const base = inputs(null)
        base.desired.groups.push(group2(base))
        base.pending = [{ change: "keywords_changed", from: { group: "GROUP", panel: "PANEL" }, to: { group: "SET", panel: "PANEL" } }]
        return base
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.project_apply_readd_view())).toBeInTheDocument()
  })

  it("never lets a change list read before the sheet opened stand in for the plan, even at the same Project revision", async () => {
    let reads = 0
    let release: (value: ProjectInputs_Serialize) => void = () => {}
    const fresh = new Promise<ProjectInputs_Serialize>((resolve) => (release = resolve))
    host({
      // The first read is the View tab's (before the mark); the sheet's own read is held back.
      project_inputs: () => (++reads === 1 ? inputs(null) : fresh),
    })
    const history = createMemoryHistory({ initialEntries: [`/projects/${P}?stage=view`] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    await waitFor(() => expect(reads).toBe(1))
    await act(async () => history.push(`/projects/${P}?stage=view&apply=open`))
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(reads).toBeGreaterThan(1))
    expect(dialogApply(dialog)).toHaveAttribute("aria-disabled", "true")
    const rejected = { ...inputs(null), pending: [{ change: "library_rejected" as const, sessionId: S1, captureKeys: [`${S1}-0`] }] }
    await act(async () => release(rejected))
    expect(await within(dialog).findByText(m.project_change_frames_rejected({ frames: m.project_frames_count({ count: 1, n: 1 }), session: "–" }))).toBeInTheDocument()
    await waitFor(() => expect(dialogApply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("keeps Apply disabled when a change list read started before the sheet opened finishes after it", async () => {
    let reads = 0
    const held: Array<(value: ProjectInputs_Serialize) => void> = []
    host({
      // Read 1 fills the cache; read 2 is a View refresh still in flight when the sheet opens; read 3 is the sheet's own.
      project_inputs: () => {
        reads++
        return reads === 1 ? inputs(null) : new Promise<ProjectInputs_Serialize>((resolve) => held.push(resolve))
      },
    })
    const client = createQueryClient()
    const history = createMemoryHistory({ initialEntries: [`/projects/${P}?stage=view`] })
    render(<AppRoot router={createAppRouter(history)} client={client} />)
    await waitFor(() => expect(reads).toBe(1))
    await act(async () => void client.refetchQueries({ queryKey: inputsQuery(P).queryKey }))
    await waitFor(() => expect(reads).toBe(2))
    await act(async () => history.push(`/projects/${P}?stage=view&apply=open`))
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(reads).toBe(3))
    await act(async () => held[0]?.(inputs(null)))
    expect(dialogApply(dialog)).toHaveAttribute("aria-disabled", "true")
    await act(async () => held[1]?.(inputs(null)))
    await waitFor(() => expect(dialogApply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("keeps Apply disabled when the View's first change list read, in flight on a cold open, finishes after the sheet opened", async () => {
    let reads = 0
    const held: Array<(value: ProjectInputs_Serialize) => void> = []
    host({
      // Read 1 is the View's first, still in flight with nothing cached when the sheet opens; read 2 is the sheet's own.
      project_inputs: () => {
        reads++
        return new Promise<ProjectInputs_Serialize>((resolve) => held.push(resolve))
      },
    })
    const history = createMemoryHistory({ initialEntries: [`/projects/${P}?stage=view`] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    await waitFor(() => expect(reads).toBe(1))
    await act(async () => history.push(`/projects/${P}?stage=view&apply=open`))
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(reads).toBe(2))
    await act(async () => held[0]?.(inputs(null)))
    await act(async () => new Promise((r) => setTimeout(r, 20)))
    expect(dialogApply(dialog)).toHaveAttribute("aria-disabled", "true")
    await act(async () => held[1]?.(inputs(null)))
    await waitFor(() => expect(dialogApply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("enables Apply and hides Retry when a refresh started after a failed read succeeds", async () => {
    let reads = 0
    host({
      // Read 1 is the View's; read 2, the sheet's own, fails; read 3 is the app's refresh.
      project_inputs: () => {
        reads++
        if (reads === 2) throw { code: "persistence_failure", retry: "retry", successors: [] }
        return inputs(null)
      },
    })
    const client = createQueryClient()
    const history = createMemoryHistory({ initialEntries: [`/projects/${P}?stage=view`] })
    render(<AppRoot router={createAppRouter(history)} client={client} />)
    await waitFor(() => expect(reads).toBe(1))
    await act(async () => history.push(`/projects/${P}?stage=view&apply=open`))
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.view_changes_unread())).toBeInTheDocument()
    expect(within(dialog).getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(dialogApply(dialog)).toHaveAttribute("aria-disabled", "true")
    await act(async () => void client.refetchQueries({ queryKey: inputsQuery(P).queryKey }))
    await waitFor(() => expect(reads).toBe(3))
    await waitFor(() => expect(dialogApply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
    expect(within(dialog).queryByText(m.view_changes_unread())).not.toBeInTheDocument()
  })

  it("says nothing about re-adding the View when only a session is added", async () => {
    host({ project_inputs: () => ({ ...inputs(null), pending: [{ change: "session_added", sessionId: S1, groupId: G1 }] }) })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.pending_session_added({ session: "–", group: "Rig · Framing 1" }))).toBeInTheDocument()
    expect(within(dialog).queryByText(m.project_apply_readd_view())).not.toBeInTheDocument()
  })

  it("names the group a moved session left even when the move removed that group", async () => {
    host({
      project_inputs: () => {
        const base = inputs(null)
        base.desired.groups = [group2(base)]
        base.desired.sessions = [member(base, S1, G2, "user")]
        base.pending = [
          { change: "group_removed", groupId: G1, name: "Rig · Framing 1" },
          { change: "session_moved", sessionId: S1, fromGroup: G1, toGroup: G2 },
        ]
        return base
      },
    })
    renderView("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.project_change_session_moved({ session: "–", from: "Rig · Framing 1", to: "Rig · 2" }))).toBeInTheDocument()
    expect(within(dialog).queryByText(new RegExp(m.project_group_missing()))).not.toBeInTheDocument()
  })
})

// 071 STO-FR-10, STO-AC-26: the View (previous) table names why each leftover is there, and a kept one is not asked again.
describe("View (previous) review", { timeout: TEST_MS }, () => {
  const evidence = { path: path("/p/Cygnus HOO/View (previous)/notes.txt"), root: null, kind: { kind: "file" as const }, fingerprint: { identity: { volume: { filesystem: "apfs", stableId: null, fileIdsStable: true, case: "sensitive" as const, normalization: "sensitive" as const }, fileId: null }, sizeBytes: 1, modifiedNs: "0", contentSha256: null }, sha256: "ab" }
  const item = (name: string, reason: PreviousItem_Serialize["reason"], review: PreviousItem_Serialize["review"]): PreviousItem_Serialize => ({ path: path(`View (previous)/${name}`), reason, evidence, review })

  it("names each reason a leftover is held, including an unverified link", async () => {
    host({
      project_previous_items: () => [
        item("a.fits", "changed_copy", "pending"),
        item("b.fits", "unverified_copy", "pending"),
        item("c.txt", "unticked_file", "pending"),
        item("d.fits", "unverified_link", "pending"),
      ],
    })
    renderView()
    const reasonOf = async (name: string) => (await screen.findByRole("row", { name: new RegExp(name) })).textContent
    expect(await reasonOf("a.fits")).toContain(m.project_previous_changed())
    expect(await reasonOf("b.fits")).toContain(m.project_previous_unverified())
    expect(await reasonOf("c.txt")).toContain(m.project_previous_unplaced())
    expect(await reasonOf("d.fits")).toContain(m.view_previous_unverified_link())
  })

  it("shows a kept leftover as kept and does not offer Keep again", async () => {
    const user = userEvent.setup()
    host({ project_previous_items: () => [item("a.fits", "changed_copy", "kept")] })
    renderView()
    const row = await screen.findByRole("row", { name: /a\.fits/ })
    expect(row.textContent).toContain(m.project_previous_kept())
    expect(row.textContent).not.toContain(m.project_previous_changed())
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "View (previous)/a.fits" }) }))
    expect(await screen.findByRole("menuitem", { name: m.project_previous_move() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.status_keep() })).toBeNull()
  })
})

const REPORT: ApplyReport_Serialize = { projectId: P, operationId: "op", generation: 1, outcome: "applied", failures: [], foreign: [], leftovers: [], keptMissing: [], correctedValues: 0, patchedCopies: 0, footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, stop: null }
const settled = (over: Partial<ApplyReport_Serialize> = {}) => ({ state: "settled" as const, report: { ...REPORT, ...over } })

describe("View tab: unverified View and the last Apply (069 T12)", { timeout: TEST_MS }, () => {
  it("shows an unverified View with its changed entries and the ones beyond them", async () => {
    host({ project_inputs: () => inputs(null), project_view_status: () => ({ state: "unverified", drift: { entries: [path("Lights/a.fits"), path("Lights/b.fits")], more: 3 } }) })
    renderView()
    expect(await screen.findByText(m.view_unverified())).toBeInTheDocument()
    expect(screen.getByText(m.view_open_entries_changed({ count: 5, n: "5" }))).toBeInTheDocument()
    await userEvent.setup().click(screen.getByRole("button", { name: m.view_open_entries_changed({ count: 5, n: "5" }) }))
    expect(await screen.findByText("Lights/a.fits")).toBeInTheDocument()
    expect(screen.getByText(m.view_open_changed_more({ n: "3" }))).toBeInTheDocument()
  })

  it("shows nothing unverified while the View is verified", async () => {
    host({ project_view_status: () => ({ state: "verified" }) })
    renderView()
    await screen.findByText(m.project_view_settings())
    expect(screen.queryByText(m.view_unverified())).toBeNull()
  })

  it("opens Apply details from the latest report, and again after Close", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_apply_latest: () => settled({ outcome: "failed", stop: { code: "originals_unverified", count: 2 } }) })
    renderView()
    for (let round = 1; round <= 2; round++) {
      await openMore(user)
      await user.click(await screen.findByRole("menuitem", { name: m.view_apply_details() }))
      expect(await screen.findByText(m.op_apply_failed())).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.verb_close() }))
      await waitFor(() => expect(screen.queryByText(m.op_apply_failed())).toBeNull())
      expect(sent("project_apply_latest")).toHaveLength(round)
    }
  })

  it("says nothing has been applied when the Project has no Apply", async () => {
    const user = userEvent.setup()
    host({ project_apply_latest: () => null })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.view_apply_details() }))
    expect(await screen.findByText(m.view_apply_details_none())).toBeInTheDocument()
  })

  it("reports the linked count beside the copies", async () => {
    const user = userEvent.setup()
    const footprint = { frames: 18, bytes: 3_400_000_000, cloned: 18, linked: 3 }
    host({ project_apply_latest: () => settled({ footprint }) })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.view_apply_details() }))
    const text = footprintText(m, footprint)
    expect(text.startsWith(m.view_footprint_linked({ count: 3, n: "3" }))).toBe(true)
    expect(await screen.findByText(text)).toBeInTheDocument()
  })

  it("lists every blocked input of a Failed report with Retry", async () => {
    const user = userEvent.setup()
    const failure = (name: string) => ({ path: path(name), reason: { code: "source_drift" as const, detail: "", nowAt: null } })
    host({ project_apply_latest: () => settled({ outcome: "failed", failures: [failure("/raw/a.fits"), failure("/raw/b.fits"), failure("/raw/c.fits")] }) })
    renderView()
    await openMore(user)
    await user.click(await screen.findByRole("menuitem", { name: m.view_apply_details() }))
    for (const name of ["/raw/a.fits", "/raw/b.fits", "/raw/c.fits"]) expect(await screen.findByText(name)).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
  })

  it("lists exactly the configured applications in the application dropdown", async () => {
    const user = userEvent.setup()
    const other = { ...profile("read_only"), id: "66666666-6666-6666-6666-666666666666", name: "PixInsight", kind: "pixinsight" as const }
    host({ prepare_profiles: () => [profile("read_only"), other] })
    renderView()
    await user.click(await screen.findByRole("button", { name: new RegExp(m.view_edit_settings()) }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("combobox", { name: m.apps_col_application() }))
    const options = (await screen.findAllByRole("option")).map((o) => o.textContent)
    expect(options).toEqual([m.project_view_no_application(), "Siril", "PixInsight"])
  })

  it("names the running operation when Apply is refused because another one runs, and keeps Apply unavailable", async () => {
    host({ project_apply_preview: () => ({ ...preview, blockers: [{ blocker: "operation_running", operationId: "op-9", kind: "clean_up" }] }) })
    renderView("stage=view&apply=open")
    expect(await screen.findByText(m.apply_blocker_operation_running({ operation: m.wrapup_clean_up() }))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.project_apply() })).toHaveAttribute("aria-disabled", "true")
  })
})
