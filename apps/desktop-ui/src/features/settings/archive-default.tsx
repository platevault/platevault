/**
 * The Default archive (STO-FR-06, J28 S1a): which Captures location the
 * Archive steps (Wrap up, Sessions › Archive…) offer first. The library
 * lists the destinations with the Default marked (`archive_destinations`)
 * and saves the choice over the workflow settings revision
 * (`archive_default_set`). Changing it moves no file.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ActionResult, library } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import type { MenuItem } from "@/components/app/contracts"
import { Section } from "@/components/app/page"
import { reversible } from "@/components/app/reversible"
import { invalidateSettingsReads, settingsWrite, workflowQuery } from "./queries"

/** What Make default changes: the Default and the revision it is saved at. */
interface ArchiveState {
  revision: number
  defaultArchive: string | null
}

async function archiveState(): Promise<ActionResult<ArchiveState>> {
  const record = await library.workflowSettingsGet()
  return record.ok ? { ok: true, data: { revision: record.data.revision, defaultArchive: record.data.settings.storage.defaultArchive } } : record
}

/** The Make default row action for a location that can be the Default and is not; `null` otherwise. */
export function useMakeDefault(): (locationId: string) => MenuItem | null {
  const m = useMessages()
  const client = useQueryClient()
  const destinations = useQuery(libraryQuery("archiveDestinations"))
  const workflow = useQuery(workflowQuery())
  const record = workflow.data
  return (locationId) => {
    const offered = destinations.data?.find((d) => d.location.id === locationId)
    if (!offered || offered.isDefault || !record) return null
    // Reversible (063 FR-029): runs at once, over the revision this page shows, so a stale page is refused; Undo saves the earlier Default (or none) only while the Default and revision are still the ones this write left.
    return reversible(
      { id: "make-default", label: m.settings_make_default() },
      (_before: ArchiveState) => settingsWrite(client, () => library.archiveDefaultSet(locationId, record.revision)),
      {
        message: m.store_saved_default_archive({ name: offered.location.name }),
        command: "archiveDefaultSet",
        read: archiveState,
        after: (saved) => ({ revision: saved.revision, defaultArchive: saved.settings.storage.defaultArchive }),
        restore: (before, after) => settingsWrite(client, () => library.archiveDefaultSet(before.defaultArchive, after.revision)),
        reread: () => invalidateSettingsReads(client),
      },
    )
  }
}

/** Settings › Locations: the saved Default archive, by name. */
export function DefaultArchiveSection() {
  const m = useMessages()
  const destinations = useQuery(libraryQuery("archiveDestinations"))
  const current = destinations.data?.find((d) => d.isDefault)
  // Loading, a failed read and a read with no Default each say so; only a successful read says "No default set".
  const value = destinations.isError ? m.home_read_failed() : !destinations.data ? m.common_loading() : current ? current.location.name : m.location_default_archive_none()
  return (
    <Section title={m.location_default_archive()}>
      <KeyValueList items={[{ label: m.location_default_archive(), value }]} />
    </Section>
  )
}
