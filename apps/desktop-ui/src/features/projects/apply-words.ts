/**
 * The Apply sheet's and the View tab's words for the library's Apply values:
 * each blocker with the place it is resolved (D-W109: a change from the
 * Library or calibration links to where it is fixed), each way a build
 * stops, and each pending change with its source.
 */
import type { ApplyBlocker, ApplyStop, PendingChange_Serialize, ProjectGroup, ProjectOperationKind } from "@/api/ipc"
import type { Blocker, StepLink } from "@/components/app/contracts"
import type { Messages } from "@/lib/i18n"
import { kindText, modeText, pathText } from "./words"

const sessionLink = (sessionId: string): StepLink => ({ to: "/sessions/$sessionId", params: { sessionId } })
const LOCATIONS: StepLink = { to: "/settings/locations" }

export function operationText(m: Messages, kind: ProjectOperationKind): string {
  switch (kind) {
    case "apply":
      return m.project_apply()
    case "copy_to_output":
      return m.project_copy_to_output()
    case "clean_up":
      return m.wrapup_clean_up()
    case "trash":
      return m.wrapup_step_trash()
    case "archive":
      return m.wrapup_archive_title()
  }
}

/** One blocker as the sheet lists it, linked to where it is resolved; `sessionName` words a session id. */
export function applyBlocker(m: Messages, blocker: ApplyBlocker, sessionName: (id: string) => string, viewLink: StepLink): Blocker {
  switch (blocker.blocker) {
    case "project_locked":
      return { label: m.apply_refused_locked() }
    case "operation_running":
      return { label: m.apply_blocker_operation_running({ operation: operationText(m, blocker.kind) }) }
    case "no_processing_location":
      return { label: m.apply_refused_no_folder(), link: viewLink }
    case "processing_location_unavailable":
      return { label: m.apply_blocker_location_unavailable({ path: pathText(blocker.path) }), link: viewLink }
    case "project_folder_occupied":
      return { label: m.apply_blocker_folder_occupied({ path: pathText(blocker.path) }), link: viewLink }
    case "symlinks_unavailable":
      return { label: m.apply_refused_developer_mode() }
    case "links_unsupported":
      return { label: m.apply_refused_no_symlinks({ name: pathText(blocker.path) }), link: viewLink }
    case "input_write_risk":
      return { label: m.apply_blocker_input_write_risk(), link: viewLink }
    case "original_offline":
      return { label: m.apply_blocker_original_offline({ path: pathText(blocker.path) }), link: LOCATIONS }
    case "original_changed":
      return { label: m.apply_blocker_original_changed({ path: pathText(blocker.path) }) }
    case "pin_drift": {
      const kind = kindText(m, blocker.kind)
      const label = blocker.health === "missing" ? m.project_pin_missing({ kind }) : m.project_pin_changed({ kind })
      return { label, where: sessionName(blocker.sessionId), link: sessionLink(blocker.sessionId) }
    }
    case "calibration_unsettled":
      return { label: m.view_blocker_unsettled({ name: sessionName(blocker.sessionId) }), link: sessionLink(blocker.sessionId) }
    case "folder_clash":
      return { label: m.apply_blocker_folder_clash() }
    case "entry_name_refused":
      return { label: m.apply_blocker_entry_name({ name: blocker.name }) }
    case "leftovers_pending":
      return { label: m.view_review_previous_first(), where: m.project_previous_title() }
    case "building_occupied":
      return { label: m.apply_blocker_building_occupied({ path: pathText(blocker.path) }) }
    case "correction_undeliverable":
      return { label: m.apply_blocker_correction({ field: blocker.field, path: pathText(blocker.path) }), link: sessionLink(blocker.sessionId) }
    case "view_unreadable":
      return { label: m.apply_blocker_view_unreadable({ path: pathText(blocker.path) }) }
    case "session_not_ready":
      return { label: m.view_blocker_not_ready({ name: sessionName(blocker.sessionId) }), link: sessionLink(blocker.sessionId) }
  }
}

/** Why a build ended without installing the new View. */
export function stopText(m: Messages, stop: ApplyStop): string {
  switch (stop.code) {
    case "canceled":
      return m.apply_stop_canceled()
    case "interrupted":
      return m.apply_stop_interrupted()
    case "catalog_moved":
      return m.apply_stop_catalog_moved()
    case "originals_unverified":
      return m.apply_stop_originals_unverified({ count: stop.count })
    case "building_not_cleared":
      return m.apply_stop_building_not_cleared({ count: stop.count })
    case "entry_not_placed":
      return m.apply_stop_entry_not_placed()
    case "build_unverified":
      return m.apply_stop_build_unverified({ count: stop.count })
    case "view_unreadable":
      return m.apply_stop_view_unreadable({ count: stop.count })
    case "previous_unreadable":
      return m.apply_stop_previous_unreadable({ count: stop.count })
    case "kept_not_moved":
      return m.apply_stop_kept_not_moved({ count: stop.count })
    case "project_folder_replaced":
      return m.apply_stop_project_folder_replaced()
    case "view_replaced":
      return m.apply_stop_view_replaced()
    case "previous_appeared":
      return m.apply_stop_previous_appeared()
    case "aside_failed":
      return m.apply_stop_aside_failed()
    case "not_installed":
      return m.apply_stop_not_installed()
  }
}

/** Where a pending change came from: this Project's own edit, the Library, or calibration. */
export type ChangeSource = "project" | "library" | "calibration"

export function changeSource(change: PendingChange_Serialize): ChangeSource {
  switch (change.change) {
    case "library_rejected":
    case "library_restored":
    case "session_not_ready":
    case "session_regrouped":
    case "value_corrected":
      return "library"
    case "calibration_changed":
      return "calibration"
    default:
      return "project"
  }
}

export function sourceText(m: Messages, source: ChangeSource): string {
  return source === "project" ? m.project_change_source_project() : source === "calibration" ? m.project_change_source_calibration() : m.project_change_source_library()
}

/** The session a change concerns, when it names one. */
export function changeSession(change: PendingChange_Serialize): string | null {
  return "sessionId" in change && typeof change.sessionId === "string" ? change.sessionId : null
}

/**
 * A group id in words for a change row: the Project's group, else the name
 * its pending removal carries (a move can empty a framing group, which then
 * goes), else "a group missing from the Project".
 */
export function pendingGroupName(m: Messages, groups: readonly ProjectGroup[], pending: readonly PendingChange_Serialize[]): (id: string) => string {
  return (id) => groups.find((g) => g.id === id)?.name ?? pending.find((c) => c.change === "group_removed" && c.groupId === id)?.name ?? m.project_group_missing()
}

/** Changes to the set or the names of the View's group folders. */
const FOLDER_CHANGES: ReadonlySet<PendingChange_Serialize["change"]> = new Set(["group_added", "group_removed", "group_renamed", "group_panel_changed"])

/**
 * Whether this Apply changes the View's group folders, so the tool's View
 * must be added again (J25 S5). The installed layout is the Project's groups
 * without the pending additions and with the pending removals. A one-group
 * View has no group folder level (`group_folders` in platevault-core), so a
 * change there alters no folder; a move between groups that stay alters none.
 * A keyword change alters the folders only for the keyword a folder uses: the
 * group keyword names every group folder, the panel keyword only a panel's.
 * shortcut: a rename whose folder token stays the same still counts; exact once the preview carries the installed folders.
 */
export function changesFolderLayout(groups: readonly ProjectGroup[], pending: readonly PendingChange_Serialize[]): boolean {
  const groupCount = groups.length
  const added = pending.filter((c) => c.change === "group_added").length
  const removed = pending.filter((c) => c.change === "group_removed").length
  const installed = groupCount - added + removed
  if (installed <= 1 && groupCount <= 1) return false
  if (installed > 1 !== groupCount > 1) return true
  return pending.some((c) => FOLDER_CHANGES.has(c.change) || (c.change === "keywords_changed" && (c.from.group !== c.to.group || (c.from.panel !== c.to.panel && groups.some((g) => g.panel)))))
}

/** One pending change in words; `groupName` words a group id. */
export function changeText(m: Messages, change: PendingChange_Serialize, sessionName: (id: string) => string, groupName: (id: string) => string): string {
  switch (change.change) {
    case "session_added":
      return m.pending_session_added({ session: sessionName(change.sessionId), group: groupName(change.groupId) })
    case "session_removed":
      return m.project_change_session_removed({ session: sessionName(change.sessionId) })
    case "session_moved":
      return m.project_change_session_moved({ session: sessionName(change.sessionId), from: groupName(change.fromGroup), to: groupName(change.toGroup) })
    case "frames_included":
      return m.project_change_frames_included({ frames: framesText(m, change.captureKeys.length), session: sessionName(change.sessionId) })
    case "frames_excluded":
      return m.project_change_frames_excluded({ frames: framesText(m, change.captureKeys.length), session: sessionName(change.sessionId) })
    case "group_added":
      return m.pending_group_added({ name: change.name })
    case "group_removed":
      return m.pending_group_removed({ name: change.name })
    case "group_renamed":
      return m.project_change_group_renamed({ from: change.from, to: change.to })
    case "group_panel_changed":
      return change.panel ? m.pending_group_panel({ name: groupName(change.groupId) }) : m.pending_group_not_panel({ name: groupName(change.groupId) })
    case "mode_switched":
      return m.project_change_mode({ mode: modeText(m, change.to) })
    case "keywords_changed":
      return m.project_change_keywords()
    case "library_rejected":
      return m.project_change_frames_rejected({ frames: framesText(m, change.captureKeys.length), session: sessionName(change.sessionId) })
    case "library_restored":
      return m.project_change_frames_restored({ frames: framesText(m, change.captureKeys.length), session: sessionName(change.sessionId) })
    case "calibration_changed":
      return change.to ? m.project_change_calibration({ kind: kindText(m, change.kind), session: sessionName(change.sessionId) }) : m.pending_calibration_unsettled({ kind: kindText(m, change.kind), session: sessionName(change.sessionId) })
    case "session_not_ready":
      return m.view_blocker_not_ready({ name: sessionName(change.sessionId) })
    case "session_regrouped":
      return m.pending_session_regrouped({ session: sessionName(change.sessionId), count: change.successors.length })
    case "value_corrected":
      return m.pending_value_corrected({ session: sessionName(change.sessionId), field: fieldText(m, change.field), value: change.value ?? "–" })
  }
}

/** A corrected capture field by its library name; an unknown one shows as the library names it. */
export function fieldText(m: Messages, field: string): string {
  const label: Record<string, () => string> = {
    object: m.run_field_target,
    telescope: m.session_telescope,
    camera: m.session_camera,
    focalLengthMm: m.run_field_focal_length,
    filter: m.run_field_filter,
    exposureSeconds: m.run_field_exposure,
    gain: m.session_field_gain,
    offset: m.session_field_offset,
    setTemperatureC: m.domain_token_set_temp,
    equipment: m.run_field_equipment,
    imageType: m.session_frame_type,
    binningX: m.apply_field_binning_x,
    binningY: m.apply_field_binning_y,
  }
  return label[field]?.() ?? field
}

function framesText(m: Messages, count: number): string {
  return m.project_frames_count({ count, n: count })
}
