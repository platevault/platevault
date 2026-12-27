/**
 * Settings › Matching › File-name keywords (bead astro_plan-19e13, F-12): the
 * keywords the library looks for in a file name to fill a capture value the
 * header leaves empty, the way PixInsight WBPP reads `GAIN-100` or
 * `EXPOSURE-300.00s`. The rules are the workflow settings' `keywordMatching`.
 *
 * Edit… saves the whole workflow settings document at the revision read, as
 * the other Matching dialogs do. Restore defaults saves the seeded rules. A
 * change applies to files read after it; files already scanned keep their
 * stored values until they are scanned again.
 */
import { useQueryClient } from "@tanstack/react-query"
import { Pencil } from "lucide-react"
import { useState } from "react"
import { type KeywordMatching, library, type MatchField, type WorkflowSettingsRecord_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { SwitchField, TextField } from "@/components/app/fields"
import { blockedByErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import type { Messages } from "@/lib/i18n"
import defaults from "./keyword-matching-defaults.json"
import { settingsWrite } from "./queries"

/** The seeded rules, the same as the library's (`ui_defaults.rs` pins it). */
export const DEFAULT_KEYWORD_MATCHING = defaults as KeywordMatching

/** The fields a keyword can fill, in the order the table shows them. */
export const MATCH_FIELDS: readonly MatchField[] = ["image_type", "exposure", "gain", "offset", "set_temp", "ccd_temp", "binning", "filter"]

/** The most keywords one field takes, and the longest keyword (the library's bounds). */
const MAX_KEYS = 32
const MAX_KEY_CHARS = 32

export function matchFieldText(m: Messages, field: MatchField): string {
  const words: Record<MatchField, string> = {
    image_type: m.session_frame_type(),
    exposure: m.domain_criterion_exposure(),
    gain: m.session_field_gain(),
    offset: m.session_field_offset(),
    set_temp: m.domain_token_set_temp(),
    ccd_temp: m.session_sensor_temperature(),
    binning: m.domain_criterion_binning(),
    filter: m.session_filter(),
  }
  return words[field]
}

/** The keywords typed in one field: separated by commas or spaces, each once (case ignored). */
export function parseKeys(text: string): string[] {
  const seen = new Set<string>()
  return text
    .split(/[\s,]+/)
    .filter((key) => key !== "")
    .filter((key) => !seen.has(key.toLowerCase()) && seen.add(key.toLowerCase()))
}

/** The keys of `field` in `config`; a field with no rule has none. */
export const keysOf = (config: KeywordMatching, field: MatchField): string[] => config.rules.find((rule) => rule.field === field)?.keys ?? []

/** `config` with `field`'s keys replaced. */
export function withKeys(config: KeywordMatching, field: MatchField, keys: string[]): KeywordMatching {
  const rules = MATCH_FIELDS.map((f) => ({ field: f, keys: f === field ? keys : keysOf(config, f) }))
  return { ...config, rules }
}

/** What is wrong with the keywords typed for one field; the library checks the same bounds. */
export function keyError(m: Messages, keys: string[]): string | undefined {
  if (keys.length > MAX_KEYS) return m.settings_file_name_too_many({ max: MAX_KEYS })
  const bad = keys.find((key) => key.includes("_") || [...key].length > MAX_KEY_CHARS)
  return bad === undefined ? undefined : m.settings_file_name_key_invalid({ name: bad, max: MAX_KEY_CHARS })
}

export function FileNameKeywords({ record }: { record: WorkflowSettingsRecord_Serialize }) {
  const m = useMessages()
  const client = useQueryClient()
  const config = record.settings.keywordMatching
  const atDefaults = JSON.stringify(config) === JSON.stringify(DEFAULT_KEYWORD_MATCHING)
  const restore = m.settings_restore_defaults()
  return (
    <Section
      title={m.settings_file_name_keywords()}
      level={3}
      description={config.pathOverridesHeader ? m.settings_file_name_override_on() : m.settings_file_name_override_off()}
      actions={
        <>
          <EditDialog record={record} />
          <ActionButton
            action={{
              id: "restore-file-name-keywords",
              label: restore,
              unavailable: atDefaults ? { action: restore, reason: m.settings_at_defaults(), blockers: [] } : undefined,
              confirm: { title: m.settings_restore_file_name_title(), confirm: { label: restore } },
              run: () => settingsWrite(client, () => library.workflowSettingsSave({ ...record.settings, keywordMatching: DEFAULT_KEYWORD_MATCHING }, record.revision)),
            }}
          />
        </>
      }
    >
      <KeyValueList items={MATCH_FIELDS.map((field) => ({ label: matchFieldText(m, field), value: keysOf(config, field).join(", ") || "–", mono: true }))} />
    </Section>
  )
}

function EditDialog({ record }: { record: WorkflowSettingsRecord_Serialize }) {
  const m = useMessages()
  const client = useQueryClient()
  const [open, setOpen] = useState(false)
  const { values, set } = useDialogForm<{ config: KeywordMatching; text: Record<MatchField, string> }, "text">(open, () => ({
    config: record.settings.keywordMatching,
    text: Object.fromEntries(MATCH_FIELDS.map((f) => [f, keysOf(record.settings.keywordMatching, f).join(", ")])) as Record<MatchField, string>,
  }))
  const parsed = Object.fromEntries(MATCH_FIELDS.map((f) => [f, parseKeys(values.text[f])])) as Record<MatchField, string[]>
  const errors = { text: MATCH_FIELDS.map((f) => keyError(m, parsed[f])).find((e) => e !== undefined) }
  const label = m.settings_save()
  const next = (): KeywordMatching => MATCH_FIELDS.reduce((config, f) => withKeys(config, f, parsed[f]), values.config)
  return (
    <>
      <ActionButton action={{ id: "edit-file-name-keywords", label: m.settings_file_name_edit(), icon: Pencil, opensDialog: true, run: () => setOpen(true) }} />
      <FormDialog
        open={open}
        onOpenChange={setOpen}
        title={m.settings_file_name_keywords()}
        size="lg"
        confirm={{
          id: "save-file-name-keywords",
          label,
          kind: "primary",
          unavailable: blockedByErrors(m, label, errors),
          run: () => settingsWrite(client, () => library.workflowSettingsSave({ ...record.settings, keywordMatching: next() }, record.revision)),
        }}
      >
        {MATCH_FIELDS.map((field) => (
          <TextField
            key={field}
            label={matchFieldText(m, field)}
            description={m.settings_file_name_keys_hint()}
            mono
            value={values.text[field]}
            onChange={(text) => set({ text: { ...values.text, [field]: text } })}
            error={keyError(m, parsed[field])}
          />
        ))}
        <SwitchField
          label={m.settings_file_name_override()}
          tip={m.settings_file_name_override_tip()}
          checked={values.config.pathOverridesHeader}
          onChange={(pathOverridesHeader) => set({ config: { ...values.config, pathOverridesHeader } })}
        />
        <SwitchField label={m.settings_file_name_celsius()} checked={values.config.bareCelsiusToken} onChange={(bareCelsiusToken) => set({ config: { ...values.config, bareCelsiusToken } })} />
      </FormDialog>
    </>
  )
}
