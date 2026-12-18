/**
 * The folders that hold a session's frames (J04 S6): each frame's location
 * root plus the folder part of its relative path, one entry per distinct
 * folder. Paths are joined on their native units, never through display text.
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

/** The distinct folders holding `assets`' frames, in first-seen order; frames of an unknown or retired location add none. */
export function sessionFolders(assets: readonly Asset_Serialize[], locations: readonly Location[]): NativePathWire[] {
  const roots = new Map(locations.map((l) => [l.id, l.path]))
  const seen = new Map<string, NativePathWire>()
  for (const asset of assets) {
    const root = roots.get(asset.locationId)
    if (!root || asset.availability === "retired") continue
    const folder = folderOf(root, asset.relativePath)
    const key = `${folder.encoding}:${folder.payload.join(",")}`
    if (!seen.has(key)) seen.set(key, folder)
  }
  return [...seen.values()]
}
