import type { RunningWork } from "@/api/ipc"
import type { Messages } from "@/lib/i18n"

/** A running job's id, whichever kind it is. */
export const jobId = (w: RunningWork) => (w.kind === "project" ? w.operation.id : w.kind === "import" ? w.importId : w.operationId)

/** A running job's name on Home's Status and on Activity's running list. */
export function workTitle(m: Messages, w: RunningWork): string {
  switch (w.kind) {
    case "scan":
      return m.home_job_scan()
    case "measurement":
      return m.home_job_measurement()
    case "import":
      return m.import_open()
    case "project":
      return m.home_job_project({ name: w.projectName })
    case "storage":
      return w.action === "trash" ? m.common_move_to_trash() : w.action === "move" ? m.import_move() : m.import_copy()
  }
}
