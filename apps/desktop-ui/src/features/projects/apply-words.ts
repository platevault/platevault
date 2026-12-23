/**
 * The Apply sheet's and the View tab's words for the library's Apply values:
 * each blocker with the place it is resolved (D-W109: a change from the
 * Library or calibration links to where it is fixed), each way a build
 * stops, and each pending change with its source.
 */
import type { ApplyBlocker, ApplyPreview_Serialize, ApplyStop, Capability, InputKind, NativePathWire, OriginalChange, PatchRefusal, PendingChange_Serialize, PinHealth, ProjectCapture_Serialize, ProjectGroup, ProjectLifecycle, ProjectOperationKind, SessionReadiness, ViewPlanEntry } from "@/api/ipc"
import type { Blocker, StepLink } from "@/components/app/contracts"
import { formatCount, formatList } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { kindText, modeText, pathText, reasonText } from "./words"
import { nameText } from "@/lib/path-text"
import { pathKey, pathName } from "@/lib/native-path"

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

/** Why an original no longer matches what the Project recorded; every case has its own words. */
function originalChangeText(m: Messages, change: OriginalChange, path: string): string {
  switch (change) {
    case "changed":
      return m.apply_blocker_original_changed({ path })
    case "unreadable":
      return m.apply_blocker_original_unreadable({ path })
    case "trashed":
      return m.apply_blocker_original_trashed({ path })
    case "retired":
      return m.apply_blocker_original_retired({ path })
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
      return { label: m.apply_blocker_no_view_folder(), link: viewLink }
    case "processing_location_unavailable":
      return { label: m.apply_blocker_location_unavailable({ path: pathText(blocker.path) }), link: viewLink }
    case "project_folder_occupied":
      return { label: m.apply_blocker_folder_occupied({ path: pathText(blocker.path) }), link: viewLink }
    case "symlinks_unavailable":
      return { label: m.apply_refused_developer_mode() }
    case "links_unsupported":
      return { label: m.apply_refused_no_symlinks({ name: pathText(blocker.path) }), link: viewLink }
    case "original_offline":
      return { label: m.apply_blocker_original_offline({ path: pathText(blocker.path) }), link: LOCATIONS }
    case "original_changed":
      return { label: originalChangeText(m, blocker.change, pathText(blocker.path)) }
    case "pin_drift": {
      const kind = kindText(m, blocker.kind)
      const label = blocker.health === "missing" ? m.project_pin_missing({ kind }) : m.project_pin_changed({ kind })
      return { label, where: sessionName(blocker.sessionId), link: sessionLink(blocker.sessionId) }
    }
    case "calibration_unsettled":
      return { label: m.view_blocker_unsettled({ name: sessionName(blocker.sessionId) }), link: sessionLink(blocker.sessionId) }
    case "folder_clash":
      return { label: folderClashText(m, blocker) }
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
    case "unsupported_capability":
      return { label: m.apply_blocker_unsupported_capability({ capability: CAPABILITY[blocker.capability](m) }) }
  }
}

/** A folder clash in words: the two groups sharing a folder, or the group or filter name that gives none. */
function folderClashText(m: Messages, blocker: Extract<ApplyBlocker, { blocker: "folder_clash" }>): string {
  switch (blocker.clash) {
    case "shared_folder":
      return m.apply_blocker_folder_clash({ name: blocker.name, other: blocker.other ?? "–" })
    case "group_name":
      return m.apply_blocker_group_folder_name({ name: blocker.name })
    case "filter_name":
      return m.apply_blocker_filter_folder_name({ name: blocker.name })
  }
}

/**
 * A blocker as the Apply sheet's own list shows it: a pin-drift row also names the pinned file (VSEL-AC-35).
 * `applyBlocker` stays file-free because the stale-plan text adds file names itself, only where labels collide.
 */
export function sheetBlocker(m: Messages, blocker: ApplyBlocker, sessionName: (id: string) => string, viewLink: StepLink): Blocker {
  const row = applyBlocker(m, blocker, sessionName, viewLink)
  if (blocker.blocker !== "pin_drift" || !blocker.path) return row
  const [kind, path] = [kindText(m, blocker.kind), pathText(blocker.path)]
  return { ...row, label: blocker.health === "missing" ? m.project_pin_missing_file({ kind, path }) : m.project_pin_changed_file({ kind, path }) }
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

/** The lights a session adds, by its id: null when the Project holds no capture of it, so the row says no count rather than zero. */
export type SessionFrames = (sessionId: string) => number | null

/** The frames each session holds as included captures (VSEL-FR-12): what the Project's own record counts. */
export function includedFrames(captures: readonly ProjectCapture_Serialize[]): SessionFrames {
  return (sessionId) => {
    const own = captures.filter((c) => c.sessionId === sessionId)
    return own.length === 0 ? null : own.filter((c) => c.inclusion.state === "included").length
  }
}

/**
 * The frames each session places in the reviewed plan (VSEL-FR-14): the light entries count, not the stored inclusion flags,
 * since a light marked Unusable after it was added keeps its flag but is not in the plan.
 */
export function plannedFrames(captures: readonly ProjectCapture_Serialize[], entries: readonly ViewPlanEntry[]): SessionFrames {
  const sessionOf = new Map(captures.map((c) => [c.captureKey, c.sessionId]))
  return (sessionId) => {
    if (!captures.some((c) => c.sessionId === sessionId)) return null
    return entries.filter((e) => e.source.source === "light" && sessionOf.get(e.source.captureKey) === sessionId).length
  }
}

/** The first few members' words, then how many more there are. */
function named(words: readonly string[], total: number): string {
  return total > words.length ? `${words.join(", ")} +${total - words.length}` : words.join(", ")
}

/** Every field a blocker can carry besides its tag: the identity `staleDiff` compares. */
type BlockerField = ApplyBlocker extends infer B ? (B extends unknown ? Exclude<keyof B, "blocker"> : never) : never
type FieldValue<K extends BlockerField> = ApplyBlocker extends infer B ? (B extends Record<K, infer V> ? NonNullable<V> : never) : never
/** One field worded tersely; `null` adds nothing. Method syntax, so a fact of one field fits the list of all. */
type Fact<K extends BlockerField = BlockerField> = { field: K; word(m: Messages, value: FieldValue<K>, blocker: ApplyBlocker, sessionDate: (id: string) => string | null): string | null }
const fact = <K extends BlockerField>(field: K, word: Fact<K>["word"]): Fact<K> => ({ field, word })
/** The list unchanged; a blocker field the list leaves out fails typecheck here. */
const everyField = <const T extends readonly Fact[]>(facts: T & ([Exclude<BlockerField, T[number]["field"]>] extends [never] ? unknown : never)): T => facts

export const CAPABILITY: Record<Capability, (m: Messages) => string> = {
  input: (m) => m.apply_capability_input(),
  layout: (m) => m.apply_capability_layout(),
  configuration: (m) => m.apply_capability_configuration(),
  recognized_output: (m) => m.apply_capability_recognized_output(),
}

const READINESS: Record<SessionReadiness, (m: Messages) => string> = {
  needs_target: (m) => m.sessions_filter_needs_target(),
  needs_rig: (m) => m.sessions_rig_needs_review(),
  needs_review: (m) => m.status_needs_review(),
  ready: (m) => m.status_ready(),
}
const LIFECYCLE: Record<ProjectLifecycle, (m: Messages) => string> = {
  open: (m) => m.status_open(),
  closing: (m) => m.status_closing(),
  closed: (m) => m.status_closed(),
  archived: (m) => m.status_archived(),
}
const HEALTH: Record<PinHealth, (m: Messages) => string> = {
  intact: (m) => m.status_unchanged(),
  changed: (m) => m.status_drifted(),
  missing: (m) => m.status_not_found(),
}
const REFUSAL: Record<PatchRefusal, (m: Messages) => string> = {
  unsupported_format: (m) => m.import_skip_other_detail(),
  no_header: (m) => m.patch_refusal_no_header(),
  no_keyword: (m) => m.patch_refusal_no_keyword(),
  no_value: (m) => m.patch_refusal_no_value(),
  not_printable_ascii: (m) => m.patch_refusal_not_printable_ascii(),
  not_a_number: (m) => m.patch_refusal_not_a_number(),
  too_long: (m) => m.patch_refusal_too_long(),
  image_in_extension: (m) => m.patch_refusal_image_in_extension(),
  hierarch_alias: (m) => m.patch_refusal_hierarch_alias(),
  xisf_layout: (m) => m.patch_refusal_xisf_layout(),
}

/**
 * A blocker's identity, field by field, in the order a label adds them: the session's date, each coded field in words, the
 * count, the names, the file name, the full path, the folder, then the ids and last the path's raw payload. Two blockers
 * `staleDiff` tells apart differ in at least one of these. A `detail` is the library's English log line (the wire contract), so
 * it is never shown and is no part of the identity; a folder clash's kind and an original's change already pick the label.
 */
const BLOCKER_FACTS = everyField([
  fact("sessionId", (_, id, __, sessionDate) => sessionDate(id)),
  fact("readiness", (m, readiness) => READINESS[readiness](m)),
  fact("lifecycle", (m, lifecycle) => LIFECYCLE[lifecycle](m)),
  fact("health", (m, health) => HEALTH[health](m)),
  fact("kind", (m, kind, blocker) => (blocker.blocker === "operation_running" ? operationText(m, kind as ProjectOperationKind) : kindText(m, kind as InputKind))),
  fact("kinds", (m, kinds) => formatList(kinds.map((k) => kindText(m, k)))),
  fact("field", (m, field) => fieldText(m, field)),
  fact("refusal", (m, refusal) => REFUSAL[refusal](m)),
  fact("capability", (m, capability) => CAPABILITY[capability](m)),
  fact("reason", (m, reason) => reasonText(m, reason)),
  fact("count", (_, count) => formatCount(count)),
  fact("name", (_, name) => name),
  fact("other", (_, other) => other),
  fact("path", (_, path) => (pathName(path) ? nameText(path) : null)),
  fact("path", (_, path) => pathText(path)),
  fact("folder", (_, folder) => folder),
  fact("clash", () => null),
  fact("change", () => null),
  fact("detail", () => null),
  fact("sessionId", (_, id) => id),
  fact("operationId", (_, id) => id),
  fact("locationId", (_, id) => id),
  fact("path", (_, path) => rawPath(path)),
])

/** A path's payload as its encoding and hex units: what tells apart two paths that read the same. */
const rawPath = (path: NativePathWire): string => `${path.encoding} ${path.payload.map((unit) => unit.toString(16)).join(" ")}`

/** The blocker's facts in `BLOCKER_FACTS` order; `null` is a field this blocker doesn't have. */
function blockerFacts(m: Messages, blocker: ApplyBlocker, sessionDate: (id: string) => string | null): (string | null)[] {
  const fields = blocker as Partial<Record<BlockerField, unknown>>
  return BLOCKER_FACTS.map(({ field, word }) => {
    const value = fields[field]
    return value === undefined || value === null ? null : word(m, value as never, blocker, sessionDate)
  })
}

/**
 * The one rule that keeps a notice's labels apart: labels that would read the same gain, together, the first fact that differs
 * among them (`facts[i][level]`), then split by that fact and go on until each reads alone or the facts run out. A label only
 * gains a fact some other label it matched lacks or has otherwise, so it stays as short as telling them apart allows.
 */
export function distinctLabels(labels: readonly string[], facts: readonly (readonly (string | null)[])[], join: (label: string, fact: string) => string): string[] {
  const out = [...labels]
  const split = (members: number[], level: number): void => {
    if (members.length < 2) return
    const depth = Math.max(...members.map((i) => facts[i]!.length))
    let at = level
    while (at < depth && new Set(members.map((i) => facts[i]![at] ?? null)).size < 2) at++
    if (at >= depth) return
    const byFact = new Map<string | null, number[]>()
    for (const i of members) {
      const fact = facts[i]![at] ?? null
      if (fact !== null) out[i] = join(out[i]!, fact)
      byFact.set(fact, [...(byFact.get(fact) ?? []), i])
    }
    for (const group of byFact.values()) split(group, at + 1)
  }
  const byLabel = new Map<string, number[]>()
  labels.forEach((label, i) => byLabel.set(label, [...(byLabel.get(label) ?? []), i]))
  for (const group of byLabel.values()) split(group, 0)
  return out
}

/** The parts of a plan a stale notice compares, in the order its lines list them. */
export type StalePart = "entries" | "blockers" | "previous" | "unplaced" | "changed_copies" | "kept_missing"

/** One member of a compared part: a path, or a blocker by its whole value (session, kind, health, path). */
export type StaleItem = { item: "path"; path: NativePathWire } | { item: "blocker"; blocker: ApplyBlocker }

/**
 * One reason a sheet's reviewed plan is stale (VSEL-FR-21). A part whose members differ carries both counts and the members
 * that left and came in, each with its identity, so two different changes never word as one line.
 */
export type StaleReason =
  | { reason: "revision"; from: number; to: number }
  | { reason: "members"; part: StalePart; from: number; to: number; left: StaleItem[]; came: StaleItem[] }
  | { reason: "mode"; from: ApplyPreview_Serialize["mode"]; to: ApplyPreview_Serialize["mode"] }
  | { reason: "plan" }

/** A path by its lossless key; a blocker by every field but its log-only `detail`. */
const itemKey = (item: StaleItem): string =>
  item.item === "path"
    ? `p:${pathKey(item.path)}`
    : `b:${JSON.stringify(item.blocker, (key, value: unknown) => (key === "detail" || key === "display" ? undefined : value))}`

/** A part's reason when its members differ; one Set per side keeps this linear in the list sizes (10k entries). A reorder alone gives none. */
function members(part: StalePart, before: readonly StaleItem[], after: readonly StaleItem[]): StaleReason[] {
  const beforeKeys = before.map(itemKey)
  const afterKeys = after.map(itemKey)
  const inBefore = new Set(beforeKeys)
  const inAfter = new Set(afterKeys)
  const left = before.filter((_, i) => !inAfter.has(beforeKeys[i]!))
  const came = after.filter((_, i) => !inBefore.has(afterKeys[i]!))
  if (left.length === 0 && came.length === 0 && before.length === after.length) return []
  return [{ reason: "members", part, from: before.length, to: after.length, left, came }]
}

/**
 * What differs between the plan a sheet reviewed and the latest read (VSEL-FR-21), as data: pure, linear in the plan size,
 * and run once per pair of reads outside render (the sheet words the result with `staleText`). A plan that moved with no
 * compared part differing gives `plan`.
 */
export function staleDiff(previous: ApplyPreview_Serialize, current: ApplyPreview_Serialize): StaleReason[] {
  const paths = (list: readonly NativePathWire[]): StaleItem[] => list.map((path) => ({ item: "path", path }))
  const blockers = (p: ApplyPreview_Serialize): StaleItem[] => p.blockers.map((blocker) => ({ item: "blocker", blocker }))
  const pendingLeftovers = (p: ApplyPreview_Serialize) => paths(p.leftovers.filter((l) => l.review === "pending").map((l) => l.path))
  const reasons: StaleReason[] = []
  if (previous.desiredRevision !== current.desiredRevision) reasons.push({ reason: "revision", from: previous.desiredRevision, to: current.desiredRevision })
  reasons.push(
    ...members("entries", paths(previous.entries.map((e) => e.path)), paths(current.entries.map((e) => e.path))),
    ...members("blockers", blockers(previous), blockers(current)),
    ...members("previous", pendingLeftovers(previous), pendingLeftovers(current)),
    ...members("unplaced", paths(previous.foreign.map((f) => f.path)), paths(current.foreign.map((f) => f.path))),
    ...members("changed_copies", paths(previous.changedCopies), paths(current.changedCopies)),
    ...members("kept_missing", paths(previous.keptMissing ?? []), paths(current.keptMissing ?? [])),
  )
  if (previous.mode !== current.mode) reasons.push({ reason: "mode", from: previous.mode, to: current.mode })
  return reasons.length > 0 ? reasons : [{ reason: "plan" }]
}

function partLabel(m: Messages, part: StalePart): string {
  switch (part) {
    case "entries":
      return m.view_entries()
    case "blockers":
      return m.view_stale_blockers()
    case "previous":
      return m.project_previous_title()
    case "unplaced":
      return m.project_apply_unplaced()
    case "changed_copies":
      return m.view_changed_copies()
    case "kept_missing":
      return m.apply_sheet_kept_missing()
  }
}

/**
 * One stale reason as the notice lists it; `sessionName` words a session id and `sessionDate` gives its date when read. A
 * blocker of a session whose label does not name the session (a pin that drifted) adds it. An equal count with other members
 * names what left and what came in, and members that would read the same are told apart by `distinctLabels`; an unequal count
 * gives the counts.
 */
export function staleText(m: Messages, reason: StaleReason, sessionName: (id: string) => string, sessionDate: (id: string) => string | null = () => null): string {
  switch (reason.reason) {
    case "revision":
      return m.view_stale_revision({ from: formatCount(reason.from), to: formatCount(reason.to) })
    case "mode":
      return m.view_stale_count({ label: m.project_view_mode(), from: modeText(m, reason.from), to: modeText(m, reason.to) })
    case "plan":
      return m.view_stale_plan()
    case "members": {
      const label = partLabel(m, reason.part)
      if (reason.from !== reason.to) return m.view_stale_count({ label, from: formatCount(reason.from), to: formatCount(reason.to) })
      const shown = [...reason.left.slice(0, 3), ...reason.came.slice(0, 3)]
      const word = (item: StaleItem): string => {
        if (item.item === "path") return pathText(item.path)
        const blocker = applyBlocker(m, item.blocker, sessionName, LOCATIONS)
        return "sessionId" in item.blocker && blocker.where ? m.view_stale_blocker({ label: blocker.label, where: blocker.where }) : blocker.label
      }
      const words = distinctLabels(
        shown.map(word),
        shown.map((item) => (item.item === "blocker" ? blockerFacts(m, item.blocker, sessionDate) : [rawPath(item.path)])),
        (label, where) => m.view_stale_blocker({ label, where }),
      )
      const leftShown = Math.min(reason.left.length, 3)
      return m.view_stale_count({ label, from: named(words.slice(0, leftShown), reason.left.length), to: named(words.slice(leftShown), reason.came.length) })
    }
  }
}

/** The sessions a list of stale reasons names, so the sheet can read their labels. */
export function staleSessions(reasons: readonly StaleReason[]): string[] {
  return reasons.flatMap((r) => (r.reason === "members" ? [...r.left, ...r.came].flatMap((i) => (i.item === "blocker" && "sessionId" in i.blocker ? [i.blocker.sessionId] : [])) : []))
}

/** One pending change in words; `groupName` words a group id; `frames` adds the lights an added session brings. */
export function changeText(m: Messages, change: PendingChange_Serialize, sessionName: (id: string) => string, groupName: (id: string) => string, frames?: SessionFrames): string {
  switch (change.change) {
    case "session_added": {
      const count = frames?.(change.sessionId) ?? null
      const session = sessionName(change.sessionId)
      const group = groupName(change.groupId)
      return count === null ? m.pending_session_added({ session, group }) : m.pending_session_added_frames({ session, group, frames: framesText(m, count) })
    }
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
