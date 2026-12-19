/**
 * The path Reveal selects for a session (J04 S6): its first frame's file, built
 * from its location root plus the frame's relative path. Paths are joined on their native
 * units, never through display text.
 */
import type { Asset_Serialize, Location, NativePathWire } from "@/api/ipc"

const SLASH = 47
const BACKSLASH = 92

function units(path: NativePathWire, text: string): number[] {
  return path.encoding === "windows-utf16" ? Array.from(text, (c) => c.charCodeAt(0)) : [...new TextEncoder().encode(text)]
}

/** `root` with `relative` appended, on native units; the display is cut on the same separators as the payload. */
export function joinPath(root: NativePathWire, relative: NativePathWire): NativePathWire {
  const sep = root.encoding === "windows-utf16" ? "\\" : "/"
  const separators = root.encoding === "windows-utf16" ? [SLASH, BACKSLASH] : [SLASH]
  const trailing = separators.includes(root.payload[root.payload.length - 1]!)
  const rootUnits = trailing ? root.payload.slice(0, -1) : root.payload
  const rootText = trailing ? root.display.slice(0, -1) : root.display
  return { ...root, payload: [...rootUnits, ...units(root, sep), ...relative.payload], display: `${rootText}${sep}${relative.display}` }
}

/** A root that is known not to hold the session's frames: offline, or another volume at the same path. */
const UNUSABLE = new Set(["offline", "identity_conflict", "retired"])

/**
 * The path Reveal selects in the file manager (J04 S6): the session's first
 * frame file, or its owning root folder when that frame is missing. It is never
 * opened, only selected. Null when the first frame's root is unknown or known
 * offline or in identity conflict. A retired frame is history and is skipped.
 */
export function sessionRevealTarget(assets: readonly Asset_Serialize[], locations: readonly Location[]): NativePathWire | null {
  const first = assets.find((asset) => asset.availability !== "retired")
  const root = first && locations.find((l) => l.id === first.locationId)
  if (!first || !root || root.lifecycle === "retired" || UNUSABLE.has(root.availability)) return null
  return first.availability === "missing" ? root.path : joinPath(root.path, first.relativePath)
}
