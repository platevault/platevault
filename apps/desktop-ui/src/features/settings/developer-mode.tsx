/**
 * Windows Developer Mode (J18 S1 and S7a, PREP-FR-15, PREP-AC-08): whether
 * PlateVault can make the symlinks a Symlinks View needs, checked on the
 * registered processing location (`library_check_symlinks`): the Results
 * location, else the Captures one. Setup's Locations step and Settings ›
 * Applications show the same row, on Windows only. Copies always work, so
 * nothing waits for it. When Off, Open Windows settings starts the OS settings page.
 *
 * J18 S7a: "the check creates, links or moves no file". On open the row reads
 * the setting through `library_developer_mode`, which touches no folder, and
 * Check again reads it once more, folder or not. The folder probe writes a
 * test file and a link, so it never runs by itself: it runs only when the user
 * chooses Check now, and the row names the folder.
 */
import { useMutation, useQuery } from "@tanstack/react-query"
import { data, type LocationState, library, libraryReads, type NativePathWire } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { onWindows } from "@/app/shortcuts"
import { ActionBar } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Section } from "@/components/app/page"
import { StatusBadge } from "@/components/app/status"
import { ProjectFolderLinkReport } from "./developer-mode-links"
import { readError } from "./parts"
import { locationsQuery } from "./queries"

/**
 * The row inside a refusal (the Project Apply sheet, J24 S1a): the row is the one owner of Open
 * Windows settings there and offers it unless the registry reads On, and after Check again rereads
 * the setting it calls `recheck`, so the refusal follows the caller's authoritative read, never the
 * registry bit alone.
 */
export type DeveloperModeRefusal = { recheck: () => Promise<unknown> }

/** The row for the active locations `rows`. */
export function DeveloperModeCheck({ rows, refusal }: { rows: { state: LocationState }[]; refusal?: DeveloperModeRefusal }) {
  const m = useMessages()
  const target = rows.find((r) => r.state.location.role === "captures")
  const path = target?.state.location.path ?? null
  const name = target?.state.location.name ?? ""
  // The read-only status: no folder involved, so it runs on open and may refetch freely.
  const status = useQuery({ queryKey: ["library", "developer-mode"], queryFn: () => data(libraryReads.libraryDeveloperMode()) })
  // A mutation, not a query: the probe writes, so a library refetch (a saved profile invalidates every library query) must never run it.
  const checked = useMutation({ mutationFn: (folder: NativePathWire) => data(library.libraryCheckSymlinks(folder)) })
  // The result belongs to the folder that was probed: a different target reads Not checked until asked again.
  const asked = !checked.isIdle && checked.variables === path
  const probe = () => {
    if (path !== null) checked.mutate(path)
  }
  // Check again rereads the setting only (J18 S7a: after turning the switch on, it reads On); it never probes a folder.
  // Inside a refusal the caller then reads its own basis again (J24 S1a).
  const recheck: Action = {
    id: "check-developer-mode",
    label: m.apps_check_again(),
    run: async () => {
      await status.refetch()
      await refusal?.recheck()
    },
  }
  const check: Action = { id: "check-symlinks", label: m.settings_developer_mode_check(), run: probe }
  const openSettings: Action = {
    id: "open-windows-settings",
    label: m.settings_open_windows_settings(),
    run: () => library.libraryOpenDeveloperSettings(),
  }
  const result = asked ? checked.data : undefined
  // A failed reread keeps the last good value; it must not stand in for the current setting.
  const read = status.isSuccess ? status.data : undefined
  // A current registry On wins over an earlier folder denial: the switch is already on, so the settings page has nothing to offer.
  const off = read === false || (read !== true && (result === "developer_mode_off" || refusal !== undefined))
  // The registry says whether the switch is on; the folder probe says only whether a link can be made
  // there (a process with symlink privileges can link with the switch off), so neither replaces the other.
  const setting = status.isError
    ? readError(m, status.error)
    : status.isPending
      ? m.common_loading()
      : read === true
        ? <StatusBadge kind="developerMode" value="on" />
        : read === false
          ? <StatusBadge kind="developerMode" value="off" />
          : m.status_unknown()
  const links = !asked
    ? path === null
      ? m.setup_no_locations()
      : m.status_not_checked()
    : result === "available"
      ? m.location_symlinks_supported()
      : result === "developer_mode_off"
        ? m.targets_permission_denied()
        : result === "unsupported"
          ? m.location_links_none()
          : checked.isError
            ? readError(m, checked.error)
            : m.common_loading()
  const actions = [...(off ? [openSettings] : []), recheck, ...(path === null ? [] : [check])]
  return (
    <Section id="setup-developer-mode" title={m.settings_developer_mode()} actions={actions.length > 0 ? <ActionBar actions={actions} /> : undefined}>
      <KeyValueList
        items={[
          { label: m.settings_developer_mode_setting(), value: setting },
          { label: target ? m.settings_symlinks_in({ name }) : m.location_link_symlinks(), value: links },
        ]}
      />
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
  if (locations.data && !locations.isError) {
    return (
      <>
        <DeveloperModeCheck rows={locations.data.filter((state) => state.location.lifecycle === "active").map((state) => ({ state }))} />
        <ProjectFolderLinkReport />
      </>
    )
  }
  const again: Action = { id: "check-locations", label: m.apps_check_again(), run: () => void locations.refetch() }
  return (
    <Section
      id="setup-developer-mode"
      title={m.settings_developer_mode()}
      actions={locations.isError ? <ActionBar actions={[again]} /> : undefined}
    >
      <KeyValueList items={[{ label: m.location_link_symlinks(), value: locations.isError ? readError(m, locations.error) : m.common_loading() }]} />
    </Section>
  )
}
