/**
 * Windows Developer Mode (J18 S1 and S7a, PREP-FR-15, PREP-AC-08): whether
 * PlateVault can make the symlinks a Symlinks View needs, checked on the
 * registered processing location (`library_check_symlinks`): the Results
 * location, else the Captures one. Setup's Locations step and Settings ›
 * Applications show the same row, on Windows only. Copies always work, so
 * nothing waits for it. When Off, Open Windows settings starts the OS settings page.
 *
 * J18 S7a: "the check creates, links or moves no file". The only check the
 * host offers writes a test file and a link into the folder, so the row never
 * runs it by itself: it reads Not checked until the user chooses Check now,
 * and the row names the folder the check writes to.
 * shortcut: probe on request only; switch to a read-only status read once the host has one.
 */
import { useMutation, useQuery } from "@tanstack/react-query"
import { data, type LocationState, library, type NativePathWire } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { onWindows } from "@/app/shortcuts"
import { ActionBar } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Section } from "@/components/app/page"
import { StatusBadge } from "@/components/app/status"
import { readError } from "./parts"
import { locationsQuery } from "./queries"

/** The row for the active locations `rows`. */
export function DeveloperModeCheck({ rows }: { rows: { state: LocationState }[] }) {
  const m = useMessages()
  const target = rows.find((r) => r.state.location.role === "results") ?? rows.find((r) => r.state.location.role === "captures")
  const path = target?.state.location.path ?? null
  const name = target?.state.location.name ?? ""
  // A mutation, not a query: the probe writes, so a library refetch (a saved profile invalidates every library query) must never run it.
  const checked = useMutation({ mutationFn: (folder: NativePathWire) => data(library.libraryCheckSymlinks(folder)) })
  // The result belongs to the folder that was probed: a different target reads Not checked until asked again.
  const asked = !checked.isIdle && checked.variables === path
  const probe = () => {
    if (path !== null) checked.mutate(path)
  }
  const check: Action = asked
    ? { id: "check-symlinks", label: m.apps_check_again(), run: probe }
    : { id: "check-symlinks", label: m.settings_developer_mode_check(), run: probe }
  const openSettings: Action = {
    id: "open-windows-settings",
    label: m.settings_open_windows_settings(),
    run: () => library.libraryOpenDeveloperSettings(),
  }
  const result = asked ? checked.data : undefined
  const value =
    path === null
      ? m.setup_no_locations()
      : !asked
        ? m.status_not_checked()
        : result === "available"
          ? <StatusBadge kind="developerMode" value="on" />
          : result === "developer_mode_off"
            ? <StatusBadge kind="developerMode" value="off" />
            : result === "unsupported"
              ? m.location_links_none()
              : checked.isError
                ? readError(m, checked.error)
                : m.common_loading()
  const actions = path === null ? [] : result === "developer_mode_off" ? [check, openSettings] : [check]
  const description = path === null ? m.settings_symlinks_note() : <>{m.settings_symlinks_note()} {m.settings_developer_mode_check_note({ name })}</>
  return (
    <Section id="setup-developer-mode" title={m.settings_developer_mode()} description={description} actions={actions.length > 0 ? <ActionBar actions={actions} /> : undefined}>
      <KeyValueList items={[{ label: target ? m.settings_symlinks_in({ name }) : m.location_link_symlinks(), value }]} />
    </Section>
  )
}

/**
 * The row over the library's registered locations, on Windows only (Settings › Applications).
 * It reads the locations list alone, so a failed scan-history read cannot hide it.
 */
export function DeveloperModeSection() {
  const m = useMessages()
  const windows = onWindows()
  const locations = useQuery({ ...locationsQuery(), enabled: windows })
  if (!windows) return null
  if (locations.data && !locations.isError) return <DeveloperModeCheck rows={locations.data.filter((state) => state.location.lifecycle === "active").map((state) => ({ state }))} />
  const again: Action = { id: "check-locations", label: m.apps_check_again(), run: () => void locations.refetch() }
  return (
    <Section
      id="setup-developer-mode"
      title={m.settings_developer_mode()}
      description={m.settings_symlinks_note()}
      actions={locations.isError ? <ActionBar actions={[again]} /> : undefined}
    >
      <KeyValueList items={[{ label: m.location_link_symlinks(), value: locations.isError ? readError(m, locations.error) : m.common_loading() }]} />
    </Section>
  )
}
