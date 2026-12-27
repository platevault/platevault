/**
 * Key-cap legends the catalogue prints on its shortcut specimens, worded by
 * the hotkey registry (src/app/hotkeys.ts). The modifiers print the same in
 * every locale, so the bare catalogue `m` is enough. Catalogue only.
 */
import { chordLabel, hotkeyLabel } from "@/app/hotkeys"
import { m } from "@/lib/i18n"

/** The command palette's chord, as printed on the keys. */
export const PALETTE_SHORTCUT = hotkeyLabel("palette", m)
/** Proceed on the step page on screen, as printed on the keys. */
export const PROCEED_SHORTCUT = hotkeyLabel("proceed", m)

/** A specimen chord that is no app hotkey, printed as the registry prints one. */
export function sampleChord(...tokens: string[]): string {
  return chordLabel(tokens, m)
}
