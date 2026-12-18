/**
 * The folder that holds a session's first frame (J04 S6): its location root
 * plus the folder part of its relative path. Paths are joined on their native
 * units, never through display text.
 */
import type { Asset_Serialize, Location, NativePathWire } from "@/api/ipc"

const SLASH = 47
const BACKSLASH = 92

function units(path: NativePathWire, text: string): number[] {
  return path.encoding === "windows-utf16" ? Array.from(text, (c) => c.charCodeAt(0)) : [...new TextEncoder().encode(text)]
}

/** `root` with the folder part of `relative` appended; the root itself for a top-level frame. */
export function folderOf(root: NativePathWire, relative: NativePathWire): NativePathWire {
  const separators = root.encoding === "windows-utf16" ? [SLASH, BACKSLASH] : [SLASH]
  const cut = relative.payload.findLastIndex((unit) => separators.includes(unit))
  if (cut <= 0) return root
  const sep = root.encoding === "windows-utf16" ? "\\" : "/"
  const trailing = separators.includes(root.payload[root.payload.length - 1]!)
  const rootUnits = trailing ? root.payload.slice(0, -1) : root.payload
  const rootText = trailing ? root.display.slice(0, -1) : root.display
  const folderUnits = relative.payload.slice(0, cut)
  // Cut the display on the same separators as the payload, so the label names the path that is sent.
  const displayCut = Math.max(...separators.map((s) => relative.display.lastIndexOf(String.fromCharCode(s))), 0)
  const folderText = relative.display.slice(0, displayCut)
  return { ...root, payload: [...rootUnits, ...units(root, sep), ...folderUnits], display: `${rootText}${sep}${folderText}` }
}

/** A root that is known not to hold the session's frames: offline, or another volume at the same path. */
const UNUSABLE = new Set(["offline", "identity_conflict", "retired"])

/**
 * The folder Reveal opens (J04 S6): the parent folder of the session's first
 * frame, or the owning root for a top-level frame. Null when the first frame's
 * root is unknown or known offline or in identity conflict. A retired frame is
 * history and is skipped; a missing frame still names its folder, which may be
 * there.
 */
export function sessionFolder(assets: readonly Asset_Serialize[], locations: readonly Location[]): NativePathWire | null {
  const first = assets.find((asset) => asset.availability !== "retired")
  const root = first && locations.find((l) => l.id === first.locationId)
  if (!first || !root || root.lifecycle === "retired" || UNUSABLE.has(root.availability)) return null
  return folderOf(root.path, first.relativePath)
}
