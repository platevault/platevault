/**
 * The language select (LIB-FR-21): Settings › Appearance and first-run
 * setup offer it. Each shipped locale is named in its own language
 * with a flag, as a proper noun is: the name does
 * not change with the chosen language. In Appearance, a machine-generated
 * catalogue says so under the select, in the control column; setup shows no such line (D-W172). The choice applies at once and persists through
 * `app/preferences.ts`.
 */
import type { ReactNode } from "react"
import { setLocale, useMessages, usePreferences } from "@/app/preferences"
import { SelectField } from "@/components/app/fields"
import { formatList } from "@/lib/format"
import { type Locale, LOCALES } from "@/lib/i18n"

/** The locales whose catalogue is machine-generated (project.inlang: pt-BR is translated by machine, en-GB is the source). */
const MACHINE_GENERATED: readonly Locale[] = ["pt-BR"]

/** The locale's name in its own language (FR-007): "English (UK)", "Português (Brasil)". */
const NAMES: Record<Locale, string> = { "en-GB": "English (UK)", "pt-BR": "Português (Brasil)" }

export function localeName(locale: Locale): string {
  return NAMES[locale]
}

/** A small flag beside the name (FR-007). The name carries the meaning; the flag is decoration. */
const FLAGS: Record<Locale, ReactNode> = {
  "en-GB": (
    <svg data-flag="en-GB" viewBox="0 0 60 30" className="h-3.5 w-7 shrink-0 rounded-[2px]" aria-hidden="true">
      <rect width="60" height="30" fill="#012169" />
      <path d="M0 0L60 30M60 0L0 30" stroke="#fff" strokeWidth="6" />
      <path d="M0 0L60 30M60 0L0 30" stroke="#C8102E" strokeWidth="2" />
      <path d="M30 0V30M0 15H60" stroke="#fff" strokeWidth="10" />
      <path d="M30 0V30M0 15H60" stroke="#C8102E" strokeWidth="6" />
    </svg>
  ),
  "pt-BR": (
    <svg data-flag="pt-BR" viewBox="0 0 60 42" className="h-3.5 w-5 shrink-0 rounded-[2px]" aria-hidden="true">
      <rect width="60" height="42" fill="#009B3A" />
      <path d="M30 5L55 21L30 37L5 21Z" fill="#FEDF00" />
      <circle cx="30" cy="21" r="9" fill="#002776" />
    </svg>
  ),
}

/** `status`: name the machine-generated catalogues under the select (Appearance). Setup passes false. */
export function LanguageField({ status = true }: { status?: boolean }) {
  const m = useMessages()
  const { locale } = usePreferences()
  return (
    <SelectField<Locale>
      label={m.shell_language()}
      tip={m.settings_tip_language()}
      value={locale}
      options={LOCALES.map((id) => ({ value: id, label: localeName(id), icon: FLAGS[id] }))}
      onChange={setLocale}
      note={status ? formatList(MACHINE_GENERATED.map((id) => m.settings_locale_status({ name: localeName(id), status: m.locale_machine_generated() }))) : undefined}
    />
  )
}
