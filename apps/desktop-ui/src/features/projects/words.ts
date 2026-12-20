/**
 * Words the Project tabs share for library values: paths, calibration
 * kinds, View modes and the reason codes an operation names per item. No
 * English crosses IPC: each code is worded from the catalogue, and an
 * `ItemReason.detail` is a log diagnostic, never shown.
 */
import type { ApplyPhase, InputKind, ReasonCode, ViewMode } from "@/api/ipc"
import { formatBytes, formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

export { pathText } from "@/lib/path-text"

export function kindText(m: Messages, kind: InputKind): string {
  return kind === "dark" ? m.calibration_kind_dark() : kind === "flat" ? m.calibration_kind_flat() : m.calibration_kind_bias()
}

export function modeText(m: Messages, mode: ViewMode): string {
  return mode === "symlinks" ? m.domain_mode_symlink() : m.session_column_copies()
}

const REASON: Record<ReasonCode, (m: Messages) => string> = {
  trash_unsupported: (m) => m.reason_trash_unsupported(),
  trash_failed: (m) => m.reason_trash_failed(),
  source_drift: (m) => m.reason_source_drift(),
  source_unavailable: (m) => m.reason_source_unavailable(),
  kept_copy_unproven: (m) => m.reason_kept_copy_unproven(),
  destination_occupied: (m) => m.reason_destination_occupied(),
  destination_mismatch: (m) => m.reason_destination_mismatch(),
  destination_changed: (m) => m.reason_destination_changed(),
  write_failed: (m) => m.project_reason_write_failed(),
  interrupted: (m) => m.reason_interrupted(),
  protected: (m) => m.reason_protected(),
  pinned_by_calibration: (m) => m.reason_pinned_by_calibration(),
  in_project_view: (m) => m.reason_in_project_view(),
  put_back_failed: (m) => m.reason_put_back_failed(),
  stopped: (m) => m.reason_stopped(),
  camera_mismatch: (m) => m.reason_camera_mismatch(),
}

/** Why one item stayed where it is, from its reason code. */
export function reasonText(m: Messages, code: ReasonCode): string {
  return REASON[code](m)
}

/** What a settled or previewed Apply holds: frames copied, their bytes and how many were cloned. */
export function footprintText(m: Messages, footprint: { frames: number; bytes: number; cloned: number; linked?: number }): string {
  // PREP-FR-03: a View holding links beside its copies reads "N linked · N frames copied · X GB".
  const linked = footprint.linked ? `${m.view_footprint_linked({ count: footprint.linked, n: formatCount(footprint.linked) })} · ` : ""
  if (footprint.frames === 0) return footprint.linked ? `${linked}${formatBytes(0)}` : m.view_footprint_links_only()
  const cloned = footprint.cloned === 0 ? "" : footprint.cloned === footprint.frames ? ` ${m.view_footprint_cloned()}` : ` ${m.view_footprint_some_cloned({ count: footprint.cloned, n: formatCount(footprint.cloned) })}`
  return `${linked}${m.view_footprint_copied({ count: footprint.frames, n: formatCount(footprint.frames) })} · ${formatBytes(footprint.bytes)}${cloned}`
}

/** Where a running Apply stands, from its durable phase. The wait for a tool names itself, so it has no phase line. */
export function phaseText(m: Messages, phase: ApplyPhase): string | null {
  switch (phase) {
    case "reserved":
      return m.view_apply_phase_reserved()
    case "sources_verified":
      return m.view_apply_phase_sources_verified()
    case "building":
      return m.view_apply_phase_building()
    case "build_verified":
      return m.view_apply_phase_build_verified()
    case "old_moved":
      return m.view_apply_phase_old_moved()
    case "new_installed":
      return m.view_apply_phase_new_installed()
    case "manifest_committed":
      return m.view_apply_phase_manifest_committed()
    case "foreign_transferred":
      return m.view_apply_phase_foreign_transferred()
    case "retiring_previous":
      return m.view_apply_phase_retiring_previous()
    case "waiting_for_release":
    case "settled":
      return null
  }
}
