import type { HomeProject } from "@/api/ipc"

/**
 * Open work's order (PRJ-FR-23): Projects with an open subject deadline first, fewest nights left
 * first, then the rest by name. The library sends this order; the sort keeps it for any rows
 * that arrive in another one.
 */
export function byDeadline(projects: HomeProject[]): HomeProject[] {
  const left = (p: HomeProject) => p.nightsLeft ?? Number.POSITIVE_INFINITY
  return [...projects].sort((a, b) => (left(a) === left(b) ? a.project.name.localeCompare(b.project.name) : left(a) < left(b) ? -1 : 1))
}
