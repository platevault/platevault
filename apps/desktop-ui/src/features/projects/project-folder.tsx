/**
 * The Project folder picker's parts for Edit View settings and New Project
 * (PREP-FR-22, PREP-FR-23; PREP-AC-41..47). The field pre-fills the library's
 * Project folder default, names a refused folder's reason on the field, and
 * shows the Link or Copy chip. All of it is advice: the guard in Rust runs
 * again when the folder is saved and at Apply, and stays the authority.
 */
import { useQuery } from "@tanstack/react-query"
import { type LinkChip, type LinkRecommendation, type NativePathWire, type ProjectFolderRefusal, type ViewMode } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Messages } from "@/lib/i18n"
import { pathText } from "@/lib/path-text"
import { Pill } from "@/components/app/pill"
import { TipText } from "@/components/app/tips"

/** The refusal in words, from its tag. */
export function refusalText(m: Messages, refusal: ProjectFolderRefusal): string {
  switch (refusal.reason) {
    case "overlaps_location":
      return m.project_folder_guard_overlaps_location({ name: refusal.location })
    case "volume_root":
      return m.project_folder_guard_system_root()
    case "home_folder":
      return m.project_folder_guard_system_home()
    case "system_folder":
      return m.project_folder_guard_system_folder()
    case "not_writable":
      return m.project_folder_guard_read_only()
    case "unresolvable_path":
      return refusal.cause === "device_path" ? m.project_folder_guard_device_path() : m.project_folder_guard_short_name()
  }
}

function chipWords(m: Messages, chip: LinkChip): { label: string; tip: string } {
  switch (chip) {
    case "ready":
      return { label: m.link_chip_ready(), tip: m.link_chip_ready_tooltip() }
    case "other_volume":
      return { label: m.link_chip_other_volume(), tip: m.link_chip_other_volume_tooltip() }
    case "removable":
      return { label: m.link_chip_removable(), tip: m.link_chip_removable_tooltip() }
    case "network":
      return { label: m.link_chip_network(), tip: m.link_chip_network_tooltip() }
    case "privilege":
      return { label: m.link_chip_privilege(), tip: m.link_chip_privilege_tooltip() }
    case "filesystem":
      return { label: m.link_chip_filesystem(), tip: m.link_chip_filesystem_tooltip() }
  }
}

/** The one-word reason beside the mode; its tooltip is the explanation. A Siril Project with no usable symlink is refused Apply, which the tooltip says. */
export function LinkChipView({ recommendation }: { recommendation: LinkRecommendation }) {
  const m = useMessages()
  const { label, tip } = chipWords(m, recommendation.chip)
  const text = !recommendation.copyOffered ? `${tip} ${m.link_chip_siril_refused_tooltip()}` : tip
  return (
    <span data-testid="link-chip">
      <Pill tone={recommendation.chip === "ready" || recommendation.chip === "other_volume" ? "success" : "warning"}>
        <TipText text={label} tip={text} />
      </Pill>
    </span>
  )
}

export interface ProjectFolderState {
  /** The folder shown: the user's pick, else the saved one, else an available default. */
  parent: NativePathWire | null
  /** The folder was changed in this form, so the mode follows the probe unless the user chose one. */
  changed: boolean
  pick: (path: NativePathWire) => void
  /** Why the guard refuses the folder, in words; undefined while it passes or is being read. */
  error: string | undefined
  /** Said under the field when the last Project folder cannot be used. */
  defaultNote: string | undefined
  recommendation: LinkRecommendation | undefined
  /** The guard has not passed yet: refused, or its answer is still on the way. */
  blocked: boolean
}

/**
 * `saved` is the Project's own folder (`null` at New Project or before one was
 * chosen). With none, the library default pre-fills once: a default that is gone
 * or no longer passes is named and nothing takes its place (PREP-AC-41).
 */
export function useProjectFolder({ projectId, profileId, saved, picked, onPick }: { projectId: string | null; profileId: string | null; saved: NativePathWire | null; picked: NativePathWire | undefined; onPick: (path: NativePathWire) => void }): ProjectFolderState {
  const m = useMessages()
  const fallback = useQuery({ ...libraryQuery("projectFolderDefault"), enabled: saved === null })
  const available = saved === null && fallback.data?.state === "available" ? fallback.data.parent : null
  const parent = picked ?? saved ?? available
  const check = useQuery({ ...libraryQuery("projectFolderCheck", parent as NativePathWire), enabled: parent !== null })
  const refusal = check.data ?? null
  const passes = parent !== null && check.isSuccess && refusal === null
  const probe = useQuery({ ...libraryQuery("projectFolderLinkRecommendation", projectId, parent as NativePathWire, profileId), enabled: passes })
  const unavailable = saved === null && picked === undefined && fallback.data?.state === "unavailable" ? fallback.data.parent : null
  return {
    parent,
    changed: picked !== undefined || available !== null,
    pick: onPick,
    error: refusal ? refusalText(m, refusal) : undefined,
    defaultNote: unavailable ? m.project_folder_default_unavailable({ path: pathText(unavailable) }) : undefined,
    recommendation: passes ? probe.data : undefined,
    blocked: parent !== null && !passes,
  }
}

/** The mode in force: the user's explicit choice where the probe allows it (an explicit Link on a Copy recommendation is kept), else the probe's preselection, else what the Project had. */
export function modeFor(had: ViewMode, chosen: ViewMode | null, folder: Pick<ProjectFolderState, "changed" | "recommendation">): ViewMode {
  const rec = folder.recommendation
  if (!rec) return chosen ?? had
  if (chosen === "symlinks" && rec.linkSelectable) return "symlinks"
  if (chosen === "copies" && rec.copyOffered) return "copies"
  return folder.changed ? rec.preselected : (chosen ?? had)
}
