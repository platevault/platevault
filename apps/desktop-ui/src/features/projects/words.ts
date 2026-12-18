/**
 * Words the Project tabs share for library values: paths, calibration
 * kinds, View modes and the reason codes an operation names per item. No
 * English crosses IPC: each code is worded from the catalogue, and an
 * `ItemReason.detail` is a log diagnostic, never shown.
 */
import type { InputKind, NativePathWire, ReasonCode, ViewMode } from "@/api/ipc"
import type { Messages } from "@/lib/i18n"

const hex = (n: number, width: number) => n.toString(16).toUpperCase().padStart(width, "0")

/** UTF-8 bytes as text; a byte that starts no valid sequence reads `\xFE`. */
function unixText(bytes: readonly number[]): string {
  const strict = new TextDecoder("utf-8", { fatal: true })
  let out = ""
  for (let i = 0; i < bytes.length; ) {
    const lead = bytes[i]!
    const size = lead < 0x80 ? 1 : lead >= 0xc2 && lead <= 0xdf ? 2 : lead >= 0xe0 && lead <= 0xef ? 3 : lead >= 0xf0 && lead <= 0xf4 ? 4 : 0
    let char: string | null = null
    if (size > 0 && i + size <= bytes.length) {
      try {
        char = strict.decode(new Uint8Array(bytes.slice(i, i + size)))
      } catch {
        char = null
      }
    }
    if (char === null) {
      out += `\\x${hex(lead, 2)}`
      i += 1
    } else {
      out += char
      i += size
    }
  }
  return out
}

/** UTF-16 units as text; an unpaired surrogate reads `\u{D800}`. */
function windowsText(units: readonly number[]): string {
  let out = ""
  for (let i = 0; i < units.length; i++) {
    const unit = units[i]!
    const low = units[i + 1]
    if (unit >= 0xd800 && unit <= 0xdbff && low !== undefined && low >= 0xdc00 && low <= 0xdfff) {
      out += String.fromCharCode(unit, low)
      i++
    } else if (unit >= 0xd800 && unit <= 0xdfff) {
      out += `\\u{${hex(unit, 4)}}`
    } else {
      out += String.fromCharCode(unit)
    }
  }
  return out
}

/**
 * A native path as the OS shows it, from its payload: the library's `display` swaps every byte or unit that is no text for
 * U+FFFD, so `/\xFE` and `/\xFF` both read `/�`. Those are spelled as escapes instead, so two such paths never read the same.
 */
export function pathText(path: NativePathWire): string {
  if (!path.display.includes("\uFFFD")) return path.display
  return path.encoding === "unix-bytes" ? unixText(path.payload) : windowsText(path.payload)
}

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
