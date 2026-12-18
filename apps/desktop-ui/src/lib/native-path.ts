/**
 * A native path's identity and parts, read from its payload: the bytes on Unix, the UTF-16 units on Windows. Display text
 * is for the screen only (`pathText`); it never keys, compares, dedupes or splits a path, because two paths can read alike.
 */
import type { NativePathWire } from "@/api/ipc"

type Encoding = NativePathWire["encoding"]

/** A lossless key: the encoding and every byte or unit. Two paths share it exactly when they are the same native path. */
export const pathKey = (path: NativePathWire): string => `${path.encoding}:${path.payload.join(",")}`

export const samePath = (a: NativePathWire, b: NativePathWire): boolean => pathKey(a) === pathKey(b)

/** A wire for a payload, its `display` decoded as the library decodes it (invalid bytes and lone surrogates become U+FFFD). */
export function nativeWire(encoding: Encoding, payload: readonly number[]): NativePathWire {
  const display =
    encoding === "unix-bytes"
      ? new TextDecoder("utf-8", { ignoreBOM: true }).decode(new Uint8Array(payload))
      : String.fromCharCode(...payload).replace(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g, "\uFFFD")
  return { encoding, payload: [...payload], display } as NativePathWire
}

/** The native path that spells `text`: its UTF-8 bytes on Unix, its UTF-16 units on Windows. */
export function textWire(encoding: Encoding, text: string): NativePathWire {
  return nativeWire(encoding, encoding === "unix-bytes" ? [...new TextEncoder().encode(text)] : Array.from({ length: text.length }, (_, i) => text.charCodeAt(i)))
}

const SEPARATORS: Record<Encoding, readonly number[]> = { "unix-bytes": [0x2f], "windows-utf16": [0x2f, 0x5c] }

/** The path's components as the library splits them: `/` on Unix, `/` and `\` on Windows; empty and `.` parts dropped. */
export function pathComponents(path: NativePathWire): NativePathWire[] {
  const separators = SEPARATORS[path.encoding]
  const parts: NativePathWire[] = []
  let part: number[] = []
  for (const unit of [...path.payload, separators[0]!]) {
    if (separators.includes(unit)) {
      if (part.length > 0 && !(part.length === 1 && part[0] === 0x2e)) parts.push(nativeWire(path.encoding, part))
      part = []
    } else part.push(unit)
  }
  return parts
}

/** The last component, or null for a path with none (a root). */
export const pathName = (path: NativePathWire): NativePathWire | null => pathComponents(path).at(-1) ?? null

/** A key of the path's components: equal for two spellings of one path (`a//b`, `a/./b`), different for any other path. */
export const componentsKey = (path: NativePathWire): string => `${path.encoding}:${pathComponents(path).map((part) => part.payload.join(",")).join("/")}`
