/**
 * New Project (065 PRJ-FR-01/02) against the library IPC as the webview
 * sees it: the saved rigs come from `library_list_equipment`, the subject
 * from `targets_search`, and the picked ones go out with `project_create`,
 * which refuses a Project without a subject or a rig.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Equipment, GoalTemplate, LookupSettingsRecord, TargetsSearchResult, TargetsSearchResults } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { type AddRigProps, AddRigProvider } from "@/app/add-rig"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { NewProjectDialog } from "./new-project-dialog"

const rig = (id: string, name: string): Equipment => ({
  id,
  name,
  camera: null,
  telescope: null,
  focalLengthMm: null,
  pixelSizeUm: null,
  sensorWidthPx: null,
  sensorHeightPx: null,
  colorKind: null,
  decisionRevision: 1,
  state: "confirmed",
  provenance: { source: "user" },
})
const RIGS = [rig("rig-esprit", "Esprit 100"), rig("rig-redcat", "RedCat 51")]

/** A stand-in for the shell's rig overlay control (app/add-rig.tsx): a button that "saves" a rig. */
const ADD_RIG_STUB = ({ onCreated }: AddRigProps) => <button type="button" onClick={() => onCreated("rig-redcat")}>Add a rig (stub)</button>

/** The dialog at `/`, with `/settings/equipment` registered only when `withEquipmentSettings`, and the shell's rig overlay control only when `withAddRig`. */
function renderDialog({ withEquipmentSettings = false, withAddRig = false, onOpenChange = () => undefined, onCreated }: { withEquipmentSettings?: boolean; withAddRig?: boolean; onOpenChange?: (open: boolean) => void; onCreated?: (id: string, revision: number, name: string) => void } = {}) {
  const root = createRootRoute()
  const routes = [
    createRoute({ getParentRoute: () => root, path: "/", component: () => <NewProjectDialog open onOpenChange={onOpenChange} onCreated={onCreated} /> }),
    createRoute({ getParentRoute: () => root, path: "/projects/$projectId", component: () => <h1>project page</h1> }),
    ...(withEquipmentSettings ? [createRoute({ getParentRoute: () => root, path: "/settings/equipment", component: () => <h1>equipment</h1> })] : []),
  ]
  const router = createRouter({ routeTree: root.addChildren(routes), history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      {withAddRig ? (
        <AddRigProvider control={ADD_RIG_STUB}>
          <RouterProvider router={router} />
        </AddRigProvider>
      ) : (
        <RouterProvider router={router} />
      )}
    </QueryClientProvider>,
  )
  return { router, user: userEvent.setup() }
}

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

const NGC7000 = { id: "t-ngc7000", designation: "NGC 7000", aliases: [], commonName: "North America Nebula", objectType: "HII", coordinates: null, provenance: { source: "user" as const }, providerId: null }
const SEARCH: TargetsSearchResults = { results: [{ target: NGC7000 as TargetsSearchResult["target"], source: "my_targets", favourite: false, inMyTargets: true, matchedAlias: null }], simbad: { state: "searched" } }
// The built-in shapes of crates/platevault-model/src/project.rs (`builtin_goal_templates`): HOO kept bare here, OSC broadband on the no-filter channel and OSC dual-band on Dual-band, both with the Usable bar.
const builtin = (id: string, name: string, goals: GoalTemplate["goals"]): GoalTemplate => ({ id, name, builtin: true, revision: 1, goals, deadline: null, balanceBandPercent: 10 })
const HOO = builtin("hoo", "HOO", [
  { kind: "integration", channel: "Ha", goalSeconds: 36_000 },
  { kind: "integration", channel: "OIII", goalSeconds: 36_000 },
])
const OSC_BROADBAND = builtin("osc-broadband", "OSC broadband", [{ kind: "integration", channel: null, goalSeconds: 36_000, qualityBars: [{ criterion: "usable_only" }] }])
const OSC_DUAL_BAND = builtin("osc-dual-band", "OSC dual-band", [{ kind: "integration", channel: "Dual-band", goalSeconds: 54_000, qualityBars: [{ criterion: "usable_only" }] }])
const TEMPLATES = [HOO, OSC_BROADBAND, OSC_DUAL_BAND]
const UNSAVED = { code: "persistence_failure", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null }

const ONLINE: LookupSettingsRecord = { settings: { online: true, provider: "sesame" }, revision: 0 }

/** The library's answers: `rigs` from `library_list_equipment`, `search` for any search (one My targets hit), the `lookup` setting, and `project_create` recorded. */
function host(rigs: () => Equipment[] = () => RIGS, templates: () => GoalTemplate[] = () => TEMPLATES, { search = SEARCH, lookup = ONLINE, createFails = false, extra = {} }: { search?: TargetsSearchResults; lookup?: LookupSettingsRecord; createFails?: boolean; extra?: Record<string, (args: unknown) => unknown> } = {}) {
  const created: unknown[] = []
  mockIPC((command, args) => {
    if (extra[command]) return extra[command](args)
    if (command === "library_list_equipment") return rigs()
    if (command === "goal_template_list") return templates()
    if (command === "targets_search") return search
    if (command === "lookup_provider_get") return lookup
    if (command === "project_create") {
      created.push(args)
      if (createFails) throw UNSAVED
      return { id: "p-new", name: "Cygnus HOO", revision: 4 }
    }
    return null
  })
  return created
}

type User = ReturnType<typeof userEvent.setup>

async function nameIt(user: User) {
  await user.type(await screen.findByRole("textbox", { name: new RegExp(m.newproject_field_name()) }), "Cygnus HOO")
}

async function pickSubject(user: User) {
  await user.type(screen.getByRole("combobox", { name: m.project_subjects() }), "NGC")
  await user.click(await screen.findByRole("option", { name: /NGC 7000/ }))
  expect(await screen.findByRole("rowheader", { name: "NGC 7000" })).toBeInTheDocument()
}

const createButton = () => screen.getByRole("button", { name: m.newproject_create() })

/** A named, subject-picked, rig-ticked sheet, ready for Create. */
async function readySheet(user: User) {
  await nameIt(user)
  await pickSubject(user)
  await user.click(await screen.findByRole("checkbox", { name: "RedCat 51" }))
}

async function applyTemplate(user: User, name: string) {
  await user.click(screen.getByRole("button", { name: m.goal_add() }))
  await user.click(await screen.findByRole("menuitem", { name: m.goal_from_template() }))
  // The submenu item is pressed while the submenu still animates open, so it is clicked directly.
  fireEvent.click(await screen.findByRole("menuitem", { name }))
}

const createdGoals = async (created: unknown[]) => {
  await waitFor(() => expect(created).toHaveLength(1))
  return (created[0] as { goals: unknown }).goals
}

describe("New Project", () => {
  it("hands the created Project's id, revision and name to onCreated and stays where it is", async () => {
    const created = host()
    const handed: unknown[] = []
    const { user, router } = renderDialog({ onCreated: (...args) => handed.push(args) })
    await readySheet(user)
    await user.click(createButton())
    await waitFor(() => expect(handed).toEqual([["p-new", 4, "Cygnus HOO"]]))
    expect(created).toHaveLength(1)
    expect(router.state.location.pathname).toBe("/")
  })

  // PREP-AC-41: the library default pre-fills the Project folder and is saved on the new Project with the probe's mode.
  it("pre-fills the Project folder default and saves it on the new Project after Create", async () => {
    const folder = { encoding: "unix-bytes" as const, payload: [], display: "/home/me/Astro" }
    const settings = { mode: "symlinks", keywords: null, profileId: null, parent: null }
    const saved: unknown[] = []
    const created = host(undefined, undefined, {
      extra: {
        project_folder_default: () => ({ state: "available", parent: folder }),
        project_folder_link_recommendation: () => ({ preselected: "copies", chip: "network", linkSelectable: true, copyOffered: true }),
        project_inputs: () => ({ desired: { revision: 5, settings } }),
        project_set_view_settings: (args) => void saved.push(args),
      },
    })
    const { user } = renderDialog()
    await readySheet(user)
    expect(await screen.findByDisplayValue("/home/me/Astro")).toBeInTheDocument()
    expect(await screen.findByText(m.link_chip_network())).toBeInTheDocument()
    await user.click(createButton())
    await waitFor(() => expect(saved).toHaveLength(1))
    expect(created).toHaveLength(1)
    expect(saved[0]).toMatchObject({ projectId: "p-new", expectedRevision: 5, settings: { mode: "copies", parent: { display: "/home/me/Astro" } } })
  })

  it("names the guard's reason on the Project folder field and blocks Create", async () => {
    const folder = { encoding: "unix-bytes" as const, payload: [], display: "/usr/local/astro" }
    const created = host(undefined, undefined, { extra: { project_folder_default: () => ({ state: "available", parent: folder }), project_folder_check: () => ({ reason: "system_folder" }) } })
    const { user } = renderDialog()
    await readySheet(user)
    expect((await screen.findAllByText(m.project_folder_guard_system_folder())).length).toBeGreaterThan(0)
    await user.click(createButton())
    expect(created).toHaveLength(0)
  })

  it("a failed create leaves the sheet open and hands nothing to onCreated", async () => {
    const created = host(undefined, undefined, { createFails: true })
    const handed: unknown[] = []
    const { user, router } = renderDialog({ onCreated: (...args) => handed.push(args) })
    await readySheet(user)
    await user.click(createButton())
    await waitFor(() => expect(created).toHaveLength(1))
    expect(await screen.findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
    expect(screen.getByRole("textbox", { name: new RegExp(m.newproject_field_name()) })).toBeInTheDocument()
    expect(handed).toEqual([])
    expect(router.state.location.pathname).toBe("/")
  })

  it("creates the Project with its picked subject and rigs", async () => {
    const created = host()
    const { user, router } = renderDialog()
    await nameIt(user)
    await pickSubject(user)
    await user.click(await screen.findByRole("checkbox", { name: "RedCat 51" }))
    expect(screen.getByRole("checkbox", { name: "Esprit 100" })).not.toBeChecked()
    await user.click(createButton())
    await waitFor(() => expect(created).toHaveLength(1))
    expect(created[0]).toEqual({ name: "Cygnus HOO", notes: null, subjects: [{ targetId: "t-ngc7000" }], rigIds: ["rig-redcat"], goals: [], goalTemplateId: null })
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects/p-new"))
  })

  it("clicking a rig's name, not only its box, ticks it (F-30)", async () => {
    host()
    const { user } = renderDialog()
    const box = await screen.findByRole("checkbox", { name: "RedCat 51" })
    expect(box).not.toBeChecked()
    // The label's own text node: the pointer lands on the text, never on the box.
    await user.click(screen.getByText("RedCat 51", { selector: "label *, label" }))
    expect(box).toBeChecked()
    await user.click(screen.getByText("RedCat 51", { selector: "label *, label" }))
    expect(box).not.toBeChecked()
  })

  it("asks before dropping a typed draft on Escape, and keeps it on Cancel", async () => {
    host()
    const closed: boolean[] = []
    const { user } = renderDialog({ onOpenChange: (o) => closed.push(o) })
    await nameIt(user)
    await user.keyboard("{Escape}")
    expect(await screen.findByText("Discard this New Project draft?")).toBeInTheDocument()
    expect(screen.getByText("What you typed will be lost")).toBeInTheDocument()
    expect(closed).toEqual([])
    await user.click(screen.getByRole("button", { name: "Cancel" }))
    await waitFor(() => expect(screen.queryByText("Discard this New Project draft?")).not.toBeInTheDocument())
    expect(screen.getByRole("textbox", { name: /Name/ })).toHaveValue("Cygnus HOO")
    await user.keyboard("{Escape}")
    await user.click(await screen.findByRole("button", { name: "Discard" }))
    await waitFor(() => expect(closed).toEqual([false]))
  })

  it("closes an untouched dialog on Escape without asking", async () => {
    host()
    const closed: boolean[] = []
    const { user } = renderDialog({ onOpenChange: (o) => closed.push(o) })
    await screen.findByRole("textbox", { name: /Name/ })
    await user.keyboard("{Escape}")
    await waitFor(() => expect(closed).toEqual([false]))
    expect(screen.queryByText("Discard this New Project draft?")).not.toBeInTheDocument()
  })

  // FR-046: Create stays enabled; choosing it marks each missing field, focuses the first and creates nothing.
  it("marks the Subjects field and focuses it when Create is chosen with no subject picked", async () => {
    const created = host()
    const { user } = renderDialog()
    await nameIt(user)
    await user.click(await screen.findByRole("checkbox", { name: "RedCat 51" }))
    expect(createButton()).not.toHaveAttribute("aria-disabled", "true")
    const subjects = screen.getByRole("combobox", { name: m.project_subjects() })
    expect(subjects).not.toHaveAttribute("aria-invalid")
    await user.click(createButton())
    expect(subjects).toHaveAttribute("aria-invalid", "true")
    expect(subjects).toHaveAccessibleDescription(expect.stringContaining(m.project_subject_required()))
    expect(subjects).toHaveFocus()
    expect(created).toEqual([])
  })

  it("marks the Rigs field when Create is chosen while no rig is ticked", async () => {
    const created = host()
    const { user } = renderDialog()
    await nameIt(user)
    await pickSubject(user)
    expect(await screen.findByRole("checkbox", { name: "RedCat 51" })).not.toBeChecked()
    await user.click(createButton())
    const group = screen.getByRole("group", { name: m.project_rigs() })
    expect(group).toHaveAttribute("aria-invalid", "true")
    expect(group).toHaveAccessibleDescription(expect.stringContaining(m.project_rig_required()))
    expect(created).toEqual([])
  })

  it("marks both fields, focuses the first in reading order and fixing it leaves the other marked", async () => {
    const created = host()
    const { user } = renderDialog()
    await nameIt(user)
    await user.click(createButton())
    const subjects = screen.getByRole("combobox", { name: m.project_subjects() })
    expect(subjects).toHaveFocus()
    expect(screen.getByRole("group", { name: m.project_rigs() })).toHaveAttribute("aria-invalid", "true")
    await pickSubject(user)
    expect(subjects).not.toHaveAttribute("aria-invalid")
    expect(screen.getByRole("group", { name: m.project_rigs() })).toHaveAttribute("aria-invalid", "true")
    expect(created).toEqual([])
  })

  it("says no rig is saved, and creates nothing", async () => {
    const created = host(() => [])
    const { user } = renderDialog()
    expect(await screen.findByText(m.rigs_none_saved())).toBeInTheDocument()
    expect(screen.queryByRole("checkbox")).toBeNull()
    await nameIt(user)
    await pickSubject(user)
    await user.click(createButton())
    expect(screen.getByText(m.project_rig_required())).toBeInTheDocument()
    expect(screen.queryByRole("link", { name: m.rigs_add_one() })).toBeNull()
    expect(created).toEqual([])
  })

  it("puts the rig form overlay trigger on the Rigs field when no rig exists", async () => {
    host(() => [])
    renderDialog({ withAddRig: true, withEquipmentSettings: true })
    expect(await screen.findByRole("button", { name: "Add a rig (stub)" })).toBeInTheDocument()
    expect(screen.queryByRole("link", { name: m.rigs_add_one() })).toBeNull()
  })

  it("falls back to a link to Settings › Equipment on the Rigs field when the shell supplies no overlay and the route is registered", async () => {
    host(() => [])
    renderDialog({ withEquipmentSettings: true })
    expect(await screen.findByRole("link", { name: m.rigs_add_one() })).toHaveAttribute("href", "/settings/equipment")
  })

  it("offers no add-a-rig control when a rig exists", async () => {
    host()
    renderDialog({ withAddRig: true, withEquipmentSettings: true })
    await screen.findByRole("checkbox", { name: "RedCat 51" })
    expect(screen.queryByRole("button", { name: "Add a rig (stub)" })).toBeNull()
    expect(screen.queryByRole("link", { name: m.rigs_add_one() })).toBeNull()
  })

  it("words a failed rig read with Retry, and offers the rigs once a retry reads them", async () => {
    let reads = 0
    host(() => {
      reads += 1
      if (reads === 1) throw UNSAVED
      return RIGS
    })
    const { user } = renderDialog()
    expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
    expect(screen.queryByRole("checkbox")).toBeNull()
    await user.click(screen.getByRole("button", { name: m.verb_retry() }))
    expect(await screen.findByRole("checkbox", { name: "Esprit 100" })).toBeInTheDocument()
    expect(screen.getByRole("checkbox", { name: "RedCat 51" })).toBeInTheDocument()
    expect(screen.queryByText("PlateVault couldn't read this from the library.")).toBeNull()
  })

  it("copies HOO's two goals into the sheet and creates the Project with those two only, adding no quality bar", async () => {
    const created = host()
    const { user } = renderDialog()
    await readySheet(user)
    await applyTemplate(user, "HOO")
    expect(await screen.findByRole("group", { name: m.goal_channel_goal({ channel: "Ha" }) })).toBeInTheDocument()
    expect(screen.getByRole("group", { name: m.goal_channel_goal({ channel: "OIII" }) })).toBeInTheDocument()
    await user.click(createButton())
    expect(await createdGoals(created)).toEqual([
      { targetId: "t-ngc7000", kind: "integration", channel: "Ha", goalSeconds: 36_000 },
      { targetId: "t-ngc7000", kind: "integration", channel: "OIII", goalSeconds: 36_000 },
    ])
  })

  // PRJ-AC-50: the Project remembers the template, so a subject added later with no goals gets them.
  it("records the template the goals were copied from on the new Project", async () => {
    const created = host()
    const { user } = renderDialog()
    await readySheet(user)
    await applyTemplate(user, "HOO")
    await screen.findByRole("group", { name: m.goal_channel_goal({ channel: "Ha" }) })
    await user.click(createButton())
    await waitFor(() => expect(created).toHaveLength(1))
    expect(created[0]).toMatchObject({ goalTemplateId: "hoo" })
  })

  it.each([
    ["OSC broadband", null, 10],
    ["OSC dual-band", "Dual-band", 15],
  ])("shows %s's goal as an editable row and creates it on its channel (%s) with the edited hours", async (name, channel, hours) => {
    const created = host()
    const { user } = renderDialog()
    await readySheet(user)
    await applyTemplate(user, name)
    const row = await screen.findByRole("group", { name: m.goal_channel_goal({ channel: channel ?? m.palette_session_no_filter() }) })
    const amount = within(row).getByRole("spinbutton", { name: m.goal_usable_hours() })
    expect(amount).toHaveValue(hours)
    await user.clear(amount)
    await user.type(amount, "12")
    await user.click(createButton())
    expect(await createdGoals(created)).toEqual([{ targetId: "t-ngc7000", kind: "integration", channel, goalSeconds: 43_200, qualityBars: [{ criterion: "usable_only" }] }])
  })

  it("takes a FWHM limit per goal, as each goal keeps its own quality bar, and creates it on that goal only", async () => {
    const created = host()
    const { user } = renderDialog()
    await readySheet(user)
    await applyTemplate(user, "HOO")
    await screen.findByRole("group", { name: m.goal_channel_goal({ channel: "Ha" }) })
    const limits = screen.getAllByRole("spinbutton", { name: m.goal_fwhm_max() })
    expect(limits).toHaveLength(2)
    expect(limits[0]).not.toHaveAccessibleDescription()
    await user.type(limits[0]!, "2.5")
    await user.click(createButton())
    expect(await createdGoals(created)).toEqual([
      { targetId: "t-ngc7000", kind: "integration", channel: "Ha", goalSeconds: 36_000, qualityBars: [{ criterion: "max_fwhm_median", maxArcsec: 2.5 }] },
      { targetId: "t-ngc7000", kind: "integration", channel: "OIII", goalSeconds: 36_000 },
    ])
  })

  it("words a failed template read with Retry, keeps the goals already set, and offers the templates once a retry reads them", async () => {
    let reads = 0
    host(undefined, () => {
      reads += 1
      if (reads === 1) throw UNSAVED
      return TEMPLATES
    })
    const { user } = renderDialog()
    expect(await screen.findByText(m.newproject_templates_failed({ reason: "PlateVault couldn't read this from the library." }))).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: "Ha" }))
    expect(await screen.findByRole("group", { name: m.goal_channel_goal({ channel: "Ha" }) })).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(screen.queryByText(m.newproject_templates_failed({ reason: "PlateVault couldn't read this from the library." }))).toBeNull())
    expect(screen.getByRole("group", { name: m.goal_channel_goal({ channel: "Ha" }) })).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.goal_add() }))
    expect(await screen.findByRole("menuitem", { name: m.goal_from_template() })).toBeInTheDocument()
  })

  it("groups a Sesame hit under CDS Sesame, not SIMBAD", async () => {
    const m31 = { ...NGC7000, id: "t-m31", designation: "M 31", commonName: null, provenance: { source: "provider" as const, name: "sesame", id: null } }
    host(undefined, undefined, { search: { results: [{ target: m31 as TargetsSearchResult["target"], source: "sesame", favourite: false, inMyTargets: false, matchedAlias: null }], simbad: { state: "searched" } } })
    const { user } = renderDialog()
    await user.type(await screen.findByRole("combobox", { name: m.project_subjects() }), "M 31")
    expect(await screen.findByRole("option", { name: /M 31/ })).toBeInTheDocument()
    expect(screen.getByText(m.targets_source_sesame())).toBeInTheDocument()
    expect(screen.queryByText(m.targets_source_simbad())).toBeNull()
  })

  it("lists an exact catalogue match first even when its class sorts after galaxies", async () => {
    const hit = (id: string, designation: string, objectType: string): TargetsSearchResult => ({
      target: { ...NGC7000, id, designation, commonName: null, objectType } as TargetsSearchResult["target"],
      source: "catalogue",
      favourite: false,
      inMyTargets: false,
      matchedAlias: null,
    })
    host(undefined, undefined, { search: { results: [hit("t-m100", "M 100", "galaxy"), hit("t-m1", "M 1", "emission_nebula")], simbad: { state: "searched" } } })
    const { user } = renderDialog()
    await user.type(await screen.findByRole("combobox", { name: m.project_subjects() }), "M 1")
    await screen.findByRole("option", { name: /M 1$/ })
    expect(screen.getAllByRole("option")[0]).toHaveTextContent(/^M 1$/)
  })

  describe("a failed subject search", () => {
    const tri = { ...NGC7000, id: "t-tri", designation: "Triangulum", commonName: null }
    const hit: TargetsSearchResults = { results: [{ target: tri as TargetsSearchResult["target"], source: "my_targets", favourite: false, inMyTargets: true, matchedAlias: null }], simbad: { state: "searched" } }
    const empty: TargetsSearchResults = { results: [], simbad: { state: "searched" } }
    /** `targets_search` answers by the script for its query: a result, an error, or a reply held until released. */
    function scripted(script: (query: string, call: number) => TargetsSearchResults | Error | Promise<TargetsSearchResults>) {
      const calls: string[] = []
      mockIPC((command, args) => {
        if (command === "library_list_equipment") return RIGS
        if (command === "goal_template_list") return TEMPLATES
        if (command === "lookup_provider_get") return ONLINE
        if (command === "targets_search") {
          const query = String((args as { text?: string }).text ?? "")
          calls.push(query)
          // `call` counts this query's requests, as typing sends each prefix too.
          const out = script(query, calls.filter((c) => c === query).length)
          if (out instanceof Error) throw out
          return out
        }
        return null
      })
      return calls
    }
    const typeQuery = async (user: User, text: string) => {
      const box = await screen.findByRole("combobox", { name: m.project_subjects() })
      await user.click(box)
      await user.clear(box)
      await user.type(box, text)
    }

    it("shows the loading line, not the failure, while Retry runs", async () => {
      let release: (r: TargetsSearchResults) => void = () => {}
      const calls = scripted((q, call) => (q !== "M31" ? empty : call === 1 ? new Error("down") : new Promise<TargetsSearchResults>((r) => (release = r))))
      const { user } = renderDialog()
      await typeQuery(user, "M31")
      await user.click(await screen.findByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(calls.filter((c) => c === "M31")).toHaveLength(2))
      expect(await screen.findByText(m.targets_lookup_searching())).toBeInTheDocument()
      expect(screen.queryByText(m.picker_search_failed())).toBeNull()
      expect(screen.queryByRole("button", { name: m.verb_retry() })).toBeNull()
      await act(async () => release(empty))
    })

    it("shows the failure and Retry over matches cached for an earlier answer", async () => {
      scripted((q, call) => (q !== "M33" ? empty : call === 1 ? hit : new Error("down")))
      const { user } = renderDialog()
      await typeQuery(user, "M33")
      expect(await screen.findByRole("option", { name: /Triangulum/ })).toBeInTheDocument()
      await typeQuery(user, "M32")
      await screen.findByText(m.fields_no_match())
      await typeQuery(user, "M33")
      expect(await screen.findByText(m.picker_search_failed())).toBeInTheDocument()
      expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
      expect(screen.queryByRole("option", { name: /Triangulum/ })).toBeNull()
    })
  })

  it("says no online results, not lookup off, when an enabled provider failed after it got the name", async () => {
    const failed: TargetsSearchResults = { results: [], simbad: { state: "not_searched", reason: "provider unavailable: CDS Sesame: timed out" } }
    host(undefined, undefined, { search: failed })
    const { user } = renderDialog()
    await user.type(await screen.findByRole("combobox", { name: m.project_subjects() }), "PVQ Unknown")
    expect(await screen.findByText(m.targets_lookup_no_results())).toBeInTheDocument()
    expect(screen.queryByText(m.settings_lookup_off_title())).toBeNull()
  })

  // Regression: the picker's own settings read said off, then another writer enabled Sesame and it timed out.
  it("trusts the search reply over a stale settings read that says off", async () => {
    const failed: TargetsSearchResults = { results: [], simbad: { state: "not_searched", reason: "provider unavailable: CDS Sesame: timed out" } }
    host(undefined, undefined, { search: failed, lookup: { settings: { online: false, provider: "sesame" }, revision: 0 } })
    const { user } = renderDialog()
    await user.type(await screen.findByRole("combobox", { name: m.project_subjects() }), "PVQ Unknown")
    expect(await screen.findByText(m.targets_lookup_no_results())).toBeInTheDocument()
    expect(screen.queryByText(m.settings_lookup_off_title())).toBeNull()
  })

  it("says lookup off when the search reply says off, whatever an earlier settings read said", async () => {
    host(undefined, undefined, { search: { results: [], simbad: { state: "off" } }, lookup: { settings: { online: true, provider: "sesame" }, revision: 1 } })
    const { user } = renderDialog()
    await user.type(await screen.findByRole("combobox", { name: m.project_subjects() }), "PVQ Unknown")
    expect(await screen.findByText(m.settings_lookup_off_title())).toBeInTheDocument()
    expect(screen.queryByText(m.targets_lookup_no_results())).toBeNull()
  })

  // The library refuses a name another Project holds with invalid_input on `name`; no English crosses IPC, so the sheet words it.
  it("says on the name field that another Project already has the name", async () => {
    const taken = { ...UNSAVED, code: "invalid_input", retry: "none", field: "name" }
    host(undefined, undefined, { extra: { project_create: () => { throw taken } } })
    const { user } = renderDialog()
    await readySheet(user)
    await user.click(createButton())
    const name = screen.getByRole("textbox", { name: new RegExp(m.newproject_field_name()) })
    await waitFor(() => expect(name).toHaveAccessibleDescription(m.project_error_name_taken({ name: "Cygnus HOO" })))
    // Changing the name clears it.
    await user.type(name, "2")
    await waitFor(() => expect(name).not.toHaveAccessibleDescription(m.project_error_name_taken({ name: "Cygnus HOO" })))
  })
})
