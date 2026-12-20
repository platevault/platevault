/**
 * The View folder keywords (GROUP, PANEL): the one naming rule and the words
 * Settings > Naming and a Project's View settings share.
 */
import type { Messages } from "@/lib/i18n"

export type Keyword = "group" | "panel"

/** A letter first, then letters, digits and hyphens; no underscore, which WBPP reads as a separator. */
export const KEYWORD = /^[A-Za-z][A-Za-z0-9-]*$/

export function keywordText(m: Messages, keyword: Keyword): string {
  return keyword === "group" ? m.naming_keyword_group() : m.targets_panel()
}
