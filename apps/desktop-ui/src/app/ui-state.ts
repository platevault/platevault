/**
 * Shell UI state: which global panel is open (the command palette, the
 * keyboard help) and whether the sidebar is the icon rail. A module store,
 * so the toolbar, the shortcuts and the palette open panels without prop
 * drilling. The rail choice is this webview's own, kept in local storage;
 * appearance and language live in the settings store (preferences.ts).
 */
import { createStore } from "@/lib/store"
import { createPersisted, STORAGE_KEYS } from "@/lib/stored"

export type GlobalPanel = "palette" | "shortcuts" | null

interface ShellUiState {
  panel: GlobalPanel
  sidebarCollapsed: boolean
}

const panel = createStore<GlobalPanel>(null)
const sidebar = createPersisted({
  key: STORAGE_KEYS.sidebar,
  parse: (raw) => raw === "collapsed",
  serialise: (collapsed) => (collapsed ? "collapsed" : "expanded"),
  fallback: false,
})

export function openPanel(next: Exclude<GlobalPanel, null>) {
  panel.set(next)
}

export function closePanel() {
  panel.set(null)
}

export function toggleSidebar() {
  sidebar.set((collapsed) => !collapsed)
}

export function useShellUi(): ShellUiState {
  return { panel: panel.use(), sidebarCollapsed: sidebar.use() }
}
