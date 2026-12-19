/**
 * Create Project from a session (PRJ-FR-01, PRJ-FR-08, LIB-FR-17): opens the
 * New Project sheet with the session's confirmed Target as the subject and its
 * confirmed rig chosen. Nothing is created until the user confirms the sheet,
 * and the session is not added to the Project.
 */
export function createProjectLink(target: { id: string; designation: string } | null, rigId: string | null | undefined) {
  return {
    to: "/projects" as const,
    search: { new: "open" as const, ...(target ? { target: target.id, targetName: target.designation } : {}), ...(rigId ? { rig: rigId } : {}) },
  }
}
