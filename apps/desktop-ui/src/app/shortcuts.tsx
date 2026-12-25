/**
 * The global keyboard map (shell-owned; spec 063 FR-037, FR-042). No
 * shortcut fires while the user types in a field, single-key shortcuts can
 * be turned off (WCAG 2.1.4), and every action stays reachable without them.
 *
 * - `useGlobalShortcuts`: what each dispatch entry of the registry does
 *   (hotkeys.ts); `hotkeys-runtime.ts` owns the listener and the gates. ⌘K /
 *   Ctrl+K opens the palette in every state. ⌘G / Ctrl+G then a page's key opens
 *   it. With single-key shortcuts on, `[` toggles the sidebar, `?` opens the
 *   keyboard help and `/` focuses the page's search.
 *   ⌘↩ runs the Proceed of the step page on screen, and ⌃1–⌃9 open its steps.
 *   None but ⌘K acts while a modal surface (a dialog, the palette) is open.
 *   A go-to key works once its page's route is registered (navigation.ts).
 * - `ShortcutsTable`: every shortcut in one DataTable, for the `?` dialog and
 *   Settings › Help.
 * - `SingleKeyShortcutsField`: the WCAG 2.1.4 switch.
 */
import { useRouter } from "@tanstack/react-router"
import type { Column } from "@/components/app/contracts"
import { DataTable } from "@/components/app/data-table"
import { SwitchField } from "@/components/app/fields"
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Kbd, KbdGroup } from "@/components/ui/kbd"
import type { Messages } from "@/lib/i18n"
import { hotkeyCaps, HOTKEYS } from "./hotkeys"
import { useHotkey, useHotkeyDispatcher } from "./hotkeys-runtime"
import { ALL_NAV_ITEMS, isRoutable, type NavItem, useRoutable } from "./navigation"
import { setSingleKeyShortcuts, useMessages, usePreferences } from "./preferences"
import { closePanel, openPanel, toggleSidebar, useShellUi } from "./ui-state"

/** The OS the webview reports: the one place the app reads it. */
function platform(): string {
  return typeof navigator !== "undefined" ? navigator.platform : ""
}

/** True on Windows, where symlinks need Developer Mode (setup's Locations step). Read when called, so a test can stub the platform. */
export function onWindows(): boolean {
  return /^Win/.test(platform())
}

/**
 * The Proceed of the step page on screen: the last action of a StepFooter on
 * its current step (Skip comes before it). Null on any other page.
 */
function proceedOnScreen(): HTMLElement | null {
  const footer = document.querySelector<HTMLElement>('#main [data-template="step"] [data-step-footer="current"]')
  return [...(footer?.querySelectorAll<HTMLElement>("[data-action]") ?? [])].at(-1) ?? null
}

/** ⌘↩ runs Proceed as a click would; a Proceed whose gate is unmet takes focus instead, so its blockers preview says what is missing. */
function runProceed(): boolean {
  const proceed = proceedOnScreen()
  if (!proceed) return false
  proceed.focus()
  if (!proceed.matches(":disabled, [aria-disabled='true'], [data-disabled]")) proceed.click()
  return true
}

/** ⌃n: the n-th step of the step page on screen. */
function openStep(n: number): boolean {
  const step = document.querySelectorAll<HTMLElement>('#main [data-template="step"] [data-step-strip] [data-step]')[n - 1]
  if (!step || (step.tagName !== "A" && step.tagName !== "BUTTON")) return false
  step.click()
  return true
}

/** The source-list row a go-to sequence's page key opens, if its page is registered. */
function goToTarget(key: string, routesByPath: Record<string, unknown>): NavItem | undefined {
  return ALL_NAV_ITEMS.find((item) => item.goKey === key.toLowerCase() && isRoutable(routesByPath, item.to))
}

/** Installs the global shortcuts: what each dispatch id does, and the one listener. Mount once, in the root layout. */
export function useGlobalShortcuts() {
  const router = useRouter()
  useHotkey("palette", () => openPanel("palette"))
  useHotkey("proceed", () => runProceed())
  useHotkey("go-to-step", (event) => openStep(Number(event.key)))
  useHotkey("help", () => openPanel("shortcuts"))
  useHotkey("toggle-sidebar", () => toggleSidebar())
  useHotkey("focus-search", () => {
    const search = document.querySelector<HTMLElement>("[data-page-search]")
    if (!search) return false
    search.focus()
  })
  useHotkeyDispatcher({
    has: (key) => goToTarget(key, router.routesByPath) !== undefined,
    open(key) {
      const item = goToTarget(key, router.routesByPath)
      if (item) router.history.push(item.to)
    },
  })
}

/** One row of the table: what a registry entry does, and its chords as printed on the caps; a row with two chords takes either. */
interface ShortcutRow {
  id: string
  keys: string[][]
  label: string
}

/** The registry's entries in the chosen language. The go-to entry is one row per page, once its page is registered. */
function registryRows(m: Messages, routable: (to: string) => boolean): ShortcutRow[] {
  return HOTKEYS.flatMap((hotkey): ShortcutRow[] => {
    const keys = hotkeyCaps(hotkey.id, m)
    // Every other label is a message with no inputs (hotkeys.test.ts reads each from both catalogues).
    if (hotkey.id !== "go-to") return [{ id: hotkey.id, keys, label: (m[hotkey.message] as () => string)() }]
    return ALL_NAV_ITEMS.filter((item) => routable(item.to)).map((item) => ({
      id: `${hotkey.id}:${item.goKey}`,
      keys: keys.map((chord) => [...chord, item.goKey.toUpperCase()]),
      label: m.shortcuts_go_to({ name: item.label }),
    }))
  })
}

/** Every hotkey in the registry in one table. */
export function ShortcutsTable() {
  const m = useMessages()
  const routable = useRoutable()
  const rows = registryRows(m, routable)
  const columns: Column<ShortcutRow>[] = [
    { id: "action", header: m.shortcuts_col_action(), rowHeader: true, sortValue: (row) => row.label, cell: (row) => row.label },
    {
      id: "keys",
      header: m.shortcuts_col_keys(),
      static: true,
      cell: (row) => (
        <KbdGroup>
          {row.keys.flatMap((chord, index) => [index > 0 ? "/" : null, ...chord.map((key) => <Kbd key={`${index}:${key}`}>{key}</Kbd>)])}
        </KbdGroup>
      ),
    },
  ]
  return <DataTable label={m.shortcuts_title()} rows={rows} columns={columns} getRowId={(row) => row.id} scroll="none" />
}

/** Single-key shortcuts on or off (WCAG 2.1.4); ⌘K and Escape stay on. */
export function SingleKeyShortcutsField({ tip }: { tip?: string } = {}) {
  const m = useMessages()
  const { singleKeyShortcuts } = usePreferences()
  return (
    <SwitchField
      label={m.shortcuts_single_key()}
      tip={tip}
      checked={singleKeyShortcuts}
      onChange={(value) => setSingleKeyShortcuts(value)}
    />
  )
}

/** The `?` dialog: the switch and the table Settings › Help shows. */
export function ShortcutsDialog() {
  const m = useMessages()
  const { panel } = useShellUi()
  return (
    <Dialog open={panel === "shortcuts"} onOpenChange={(open) => !open && closePanel()}>
      <DialogContent size="md">
        <DialogHeader>
          <DialogTitle>{m.shortcuts_title()}</DialogTitle>
        </DialogHeader>
        <SingleKeyShortcutsField />
        <ShortcutsTable />
      </DialogContent>
    </Dialog>
  )
}
