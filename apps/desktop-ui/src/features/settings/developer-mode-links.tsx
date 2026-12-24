/**
 * Settings › Developer mode: the junction and hard-link results of the Project
 * folder probe, reported only (PREP-AC-48, PREP-FR-23). The probe writes a
 * temporary folder inside the Project folder, so it runs only when the user
 * chooses Check now, on the folder the next Project would start from (the
 * library's saved default). No View is built with either link kind.
 */
import { useMutation, useQuery } from "@tanstack/react-query"
import { data, library, type LinkProbe, type NativePathWire } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { KeyValueList, PathText } from "@/components/app/data"
import { Section } from "@/components/app/page"
import type { Messages } from "@/lib/i18n"
import { pathText } from "@/lib/path-text"
import { readError } from "./parts"

/** "Can be made", "Can't be made", or "Not applicable here" for a junction off Windows. */
function result(m: Messages, found: boolean | null): string {
  return found === null ? m.developer_mode_links_not_applicable() : found ? m.developer_mode_links_can() : m.developer_mode_links_cannot()
}

export function ProjectFolderLinkReport() {
  const m = useMessages()
  const saved = useQuery(libraryQuery("projectFolderDefault"))
  const folder: NativePathWire | null = saved.data?.state === "available" ? saved.data.parent : null
  // A mutation, not a query: the probe writes, so a refetch of the library reads must never run it.
  const probe = useMutation({ mutationFn: (parent: NativePathWire) => data(library.projectFolderLinkReport(parent)) })
  const report: LinkProbe | undefined = !probe.isIdle && probe.variables === folder ? probe.data : undefined
  const check: Action = { id: "check-project-folder-links", label: m.settings_developer_mode_check(), run: () => void (folder !== null && probe.mutate(folder)) }
  const outcome = (found: (r: LinkProbe) => boolean | null) =>
    report ? result(m, found(report)) : probe.isError && probe.variables === folder ? readError(m, probe.error) : m.status_not_checked()
  return (
    <Section id="developer-mode-links" title={m.developer_mode_links_title()} actions={folder === null ? undefined : <ActionBar actions={[check]} />}>
      {folder === null ? (
        <p className="text-sm text-muted-foreground">{m.developer_mode_links_no_folder()}</p>
      ) : (
        <>
          <KeyValueList
            items={[
              { label: m.view_project_folder(), value: <PathText path={pathText(folder)} /> },
              { label: m.developer_mode_links_junction(), value: outcome((r) => r.junction) },
              { label: m.developer_mode_links_hard_link(), value: outcome((r) => r.hardLink) },
            ]}
          />
          <p className="pt-2 text-xs text-muted-foreground">{m.developer_mode_links_note()}</p>
        </>
      )}
    </Section>
  )
}
