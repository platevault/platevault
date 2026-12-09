/**
 * Windows Developer Mode (J18 S1 and S7a, PREP-FR-15, PREP-AC-08): whether
 * PlateVault can make the symlinks a Symlinks View needs, checked on the
 * registered processing location (`library_check_symlinks`): the Results
 * location, else the Captures one. Setup's Locations step and Settings ›
 * Applications show the same row, on Windows only. It reads On or Off by
 * itself; Check again reads it again. Copies always work, so nothing waits
 * for it. When Off, Open Windows settings starts the OS settings page.
 */
import { useQuery } from "@tanstack/react-query"
import { library, type NativePathWire } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { onWindows } from "@/app/shortcuts"
import { ActionBar } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Section } from "@/components/app/page"
import { StatusBadge } from "@/components/app/status"
import { type LocationRow, useLocationRows } from "./locations"
import { readError } from "./parts"

/** The row for the active locations `rows`. */
export function DeveloperModeCheck({ rows }: { rows: LocationRow[] }) {
  const m = useMessages()
  const target = rows.find((r) => r.state.location.role === "results") ?? rows.find((r) => r.state.location.role === "captures")
  const path = target?.state.location.path ?? null
  const checked = useQuery({ ...libraryQuery("libraryCheckSymlinks", path as NativePathWire), enabled: path !== null })
  const again: Action = { id: "check-symlinks", label: m.apps_check_again(), run: () => void checked.refetch() }
  const openSettings: Action = {
    id: "open-windows-settings",
    label: m.settings_open_windows_settings(),
    run: () => library.libraryOpenDeveloperSettings(),
  }
  const result = checked.data
  const value =
    path === null
      ? m.setup_no_locations()
      : result === "available"
        ? <StatusBadge kind="developerMode" value="on" />
        : result === "developer_mode_off"
          ? <StatusBadge kind="developerMode" value="off" />
          : result === "unsupported"
            ? m.location_links_none()
            : checked.isError
              ? readError(m, checked.error)
              : m.common_loading()
  const actions = path === null ? [] : result === "developer_mode_off" ? [again, openSettings] : [again]
  return (
    <Section id="setup-developer-mode" title={m.settings_developer_mode()} description={m.settings_symlinks_note()} actions={actions.length > 0 ? <ActionBar actions={actions} /> : undefined}>
      <KeyValueList items={[{ label: target ? m.settings_symlinks_in({ name: target.state.location.name }) : m.location_link_symlinks(), value }]} />
    </Section>
  )
}

/** The row over the library's registered locations, on Windows only (Settings › Applications). */
export function DeveloperModeSection() {
  const { rows } = useLocationRows()
  if (!onWindows() || rows === null) return null
  return <DeveloperModeCheck rows={rows.filter((r) => r.state.location.lifecycle === "active")} />
}
