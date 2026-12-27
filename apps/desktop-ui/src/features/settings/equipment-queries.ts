/**
 * Settings › Equipment's own reads (PLAN-EQ-FR-01, PLAN-EQ-FR-07): the
 * telescope, reducer and filter records, and each rig's dated versions.
 * Every write refreshes them through `settingsWrite` (queries.ts), as it does
 * the rigs and cameras.
 */
import { libraryQuery } from "@/api/query"

export const telescopesQuery = () => libraryQuery("libraryListTelescopes")
export const reducersQuery = () => libraryQuery("libraryListReducers")
export const filterRecordsQuery = () => libraryQuery("libraryListFilters")
export const rigVersionsQuery = (rigId: string) => libraryQuery("libraryListRigVersions", rigId)
export const builtInFiltersQuery = () => libraryQuery("libraryListBuiltInFilters")
export const unmappedFilterValuesQuery = () => libraryQuery("libraryUnmappedFilterValues")
