/**
 * The one way a native path becomes text on screen. The library's `display` swaps every byte or unit that is no text for U+FFFD,
 * so `/\xFE` and `/\xFF` both read `/�`. This reads the payload instead and spells what has no text as an escape, and spells
 * the escape character itself as an escape, so two different native paths of one encoding never read the same.
 *
 * Unix: `\` reads `\\`, a byte that starts no UTF-8 sequence reads `\xHH`.
 * Both encodings: an unpaired UTF-16 unit, a control or an invisible format character (a byte-order mark among them) reads `\u{HHHH}`.
 * Windows: `\` is the separator and stays `\`, except where the next text would start like an escape; then it reads `\\`.
 */
import type { NativePathWire } from "@/api/ipc"
import { pathName } from "./native-path"

type Tok = { text: string; esc: boolean; slash: boolean }

const hex = (n: number, width: number) => n.toString(16).toUpperCase().padStart(width, "0")
const escape = (text: string): Tok => ({ text, esc: true, slash: false })
const unicode = (code: number) => escape(`\\u{${hex(code, 4)}}`)

const HIDDEN = /[\p{Cc}\p{Cf}]/u
const UNIX_PLAIN = /^[^\\\p{Cc}\p{Cf}\uFFFD]*$/u
const WINDOWS_PLAIN = /^(?:[^\\\p{Cc}\p{Cf}\uFFFD]|\\(?![\\u]))*$/u

function char(ch: string, windows: boolean): Tok {
  if (ch === "\\") return windows ? { text: "\\", esc: false, slash: true } : escape("\\\\")
  if (HIDDEN.test(ch)) return unicode(ch.codePointAt(0)!)
  return { text: ch, esc: false, slash: false }
}

/** UTF-8 bytes as tokens; a byte that starts no valid sequence is an escape. */
function unixToks(bytes: readonly number[]): Tok[] {
  const strict = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
  const out: Tok[] = []
  for (let i = 0; i < bytes.length; ) {
    const lead = bytes[i]!
    const size = lead < 0x80 ? 1 : lead >= 0xc2 && lead <= 0xdf ? 2 : lead >= 0xe0 && lead <= 0xef ? 3 : lead >= 0xf0 && lead <= 0xf4 ? 4 : 0
    let text: string | null = null
    if (size > 0 && i + size <= bytes.length) {
      try {
        text = strict.decode(new Uint8Array(bytes.slice(i, i + size)))
      } catch {
        text = null
      }
    }
    if (text === null) {
      out.push(escape(`\\x${hex(lead, 2)}`))
      i += 1
    } else {
      out.push(char(text, false))
      i += size
    }
  }
  return out
}

/** UTF-16 units as tokens; an unpaired surrogate is an escape. */
function windowsToks(units: readonly number[]): Tok[] {
  const out: Tok[] = []
  for (let i = 0; i < units.length; i++) {
    const unit = units[i]!
    const low = units[i + 1]
    if (unit >= 0xd800 && unit <= 0xdbff && low !== undefined && low >= 0xdc00 && low <= 0xdfff) {
      out.push(char(String.fromCharCode(unit, low), true))
      i++
    } else if (unit >= 0xd800 && unit <= 0xdfff) {
      out.push(unicode(unit))
    } else {
      out.push(char(String.fromCharCode(unit), true))
    }
  }
  return out
}

export function pathText(path: NativePathWire): string {
  const windows = path.encoding === "windows-utf16"
  if ((windows ? WINDOWS_PLAIN : UNIX_PLAIN).test(path.display)) return path.display
  const toks = path.display.includes("\uFFFD") ? (windows ? windowsToks(path.payload) : unixToks(path.payload)) : Array.from(path.display, (ch) => char(ch, windows))
  return toks.map((tok, i) => (tok.slash && (toks[i + 1]?.esc || toks[i + 1]?.slash || toks[i + 1]?.text === "u") ? "\\\\" : tok.text)).join("")
}

/** The text of a path's last component, split on the native payload; a path with none reads whole. */
export function nameText(path: NativePathWire): string {
  const name = pathName(path)
  return pathText(name ?? path)
}
