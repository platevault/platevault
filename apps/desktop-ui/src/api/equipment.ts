/**
 * The saved rigs and sites, as every picker reads them: New Project's rigs
 * (065 PRJ-FR-01/02), the intake rig step (LIB-FR-05), the Targets rig
 * selector and every site picker offer the same lists, so they share one
 * query and one cache entry each.
 *
 * Both read again when the window comes back to the front (ge420.1): a rig or
 * site saved outside the app (the CLI, another window) then reaches a dialog
 * that stayed open. Every other read keeps the client's no-focus default.
 */
import { libraryQuery } from "./query"

const ON_FOCUS = { refetchOnWindowFocus: true } as const

/** Every saved rig by name (`library_list_equipment`), each with the revision a later save or delete expects. */
export const equipmentQuery = () => ({ ...libraryQuery("libraryListEquipment"), ...ON_FOCUS })
/** Every saved site and the default one (`planning_list_sites`). */
export const sitesQuery = () => ({ ...libraryQuery("planningListSites"), ...ON_FOCUS })
