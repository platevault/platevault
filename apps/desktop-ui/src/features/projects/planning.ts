/**
 * The Project page's planning reads (065 PRJ-FR-07, J20 S7). The night's
 * basis comes from `planning_target_rows` scoped to the Project: the
 * planning site (the picked one, else the default), its tonight, Home's
 * stored criteria, the Moon and the darkness window, named the way the
 * Targets page names them. `planning_project_windows` then reads the
 * Project's own subjects over that same basis: each subject's windows from
 * tonight and its goal gaps, with the Planner context. The page computes
 * nothing itself.
 */
import { skipToken, useQuery } from "@tanstack/react-query"
import { data, library, type DarknessWindow_Serialize, type NightMoon_Serialize, type PlanningUnknownReason, type ProjectPlanningQuery_Deserialize, type ProjectPlanning_Serialize, type TargetsBasis_Serialize } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"

/** How many nights the box reads: tonight and the week after, as a Target's Plan area does. */
export const PROJECT_PLAN_NIGHTS = 7

export type ProjectPlanningState =
  | { state: "loading" }
  | { state: "failed"; error: unknown; retry: () => void }
  /** The library computes nothing without a planning site or Home's criteria; the reason says which. */
  | { state: "unavailable"; reason: PlanningUnknownReason }
  | { state: "ready"; basis: TargetsBasis_Serialize; moon: NightMoon_Serialize | null; darkness: DarknessWindow_Serialize | null; planning: ProjectPlanning_Serialize }

/** The Project's planning at `siteId`, or at the default site while none is picked. */
export function useProjectPlanning(projectId: string, siteId: string | null): ProjectPlanningState {
  const night = useQuery(libraryQuery("planningTargetRows", { show: "my_targets", projectId, siteId, night: null, limit: 1 }))
  const basis = night.data?.basis ?? null
  const query: ProjectPlanningQuery_Deserialize | null = basis ? { projectId, siteId: basis.site.id, firstNight: basis.night, nights: PROJECT_PLAN_NIGHTS, criteria: basis.criteria } : null
  // Keyed like a libraryQuery, so a write that invalidates `planningProjectWindows` reaches it; nothing is read before the basis.
  const planning = useQuery({
    queryKey: query ? libraryKey("planningProjectWindows", query) : libraryKey("planningProjectWindows"),
    queryFn: query ? () => data(library.planningProjectWindows(query)) : skipToken,
  })
  if (night.error) return { state: "failed", error: night.error, retry: () => void night.refetch() }
  if (!night.data) return { state: "loading" }
  if (!basis) return { state: "unavailable", reason: night.data.planningUnavailable ?? "no_site" }
  if (planning.error) return { state: "failed", error: planning.error, retry: () => void planning.refetch() }
  if (!planning.data) return { state: "loading" }
  return { state: "ready", basis, moon: night.data.moon, darkness: night.data.darkness, planning: planning.data }
}
