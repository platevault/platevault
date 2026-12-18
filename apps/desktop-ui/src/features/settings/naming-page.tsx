/**
 * Settings › Naming (STO-FR naming templates; PRJ-FR group keywords): each
 * frame type's folder template beside its built-in default
 * (`naming_get`), and the GROUP and PANEL keyword names a new Project's View
 * folders use (the workflow settings' `keywords`).
 *
 * - Each frame type is a text field with its live preview beside it
 *   (`naming_preview` against the built-in sample, which stores nothing);
 *   Save writes it (`naming_save`); Use default saves the default, which
 *   stores no override. Restore defaults deletes every override.
 * - Each keyword (Group, Panel) has its own Edit…, which saves the whole
 *   workflow settings document at the revision read, as Matching does.
 *
 * A refusal keeps the user's text.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { failureOf, library, type NamingFrameType, type NamingTemplate, type WorkflowSettingsRecord_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Column, MenuItem } from "@/components/app/contracts"
import { PathText } from "@/components/app/data"
import { type TemplateToken, TextField, TokenTable } from "@/components/app/fields"
import { blockedByErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { reversible } from "@/components/app/reversible"
import { SettingsSection } from "@/components/app/settings"
import { ListSection, SettingsPage } from "@/components/templates/settings-page"
import type { Messages } from "@/lib/i18n"
import { conflictOf } from "./held-save"
import { Read, readError } from "./parts"
import { invalidateSettingsReads, namingQuery, settingsWrite, workflowQuery } from "./queries"

export function frameTypeText(m: Messages, type: NamingFrameType): string {
  const words: Record<NamingFrameType, string> = {
    light: m.naming_type_lights(),
    flat: m.naming_type_flats(),
    dark: m.naming_type_darks(),
    bias: m.naming_type_bias(),
    master_flat: m.import_type_master_flat(),
    master_dark: m.import_type_master_dark(),
    master_bias: m.calibration_caption_bias(),
  }
  return words[type]
}

/** The nine tokens a template may hold (STO-IMP-FR-07), each with a typical
 * value. A token with no value is always left out, never written. */
function namingTokens(m: Messages): TemplateToken[] {
  const tokens: [string, string, string][] = [
    ["target", m.domain_token_target(), "M31"],
    ["filter", m.session_filter(), "Ha"],
    ["date", m.session_observing_night(), "2026-04-12"],
    ["frame_type", m.session_frame_type(), "light"],
    ["camera", m.session_camera(), "ASI2600MM"],
    ["exposure", m.domain_criterion_exposure(), "300"],
    ["gain", m.domain_criterion_gain(), "100"],
    ["binning", m.domain_criterion_binning(), "1x1"],
    ["set_temp", m.domain_token_set_temp(), "-10"],
  ]
  return tokens.map(([token, label, example]) => ({ token, label, example, fallback: "" }))
}

/** Why the library refused a template: the refusal's stable `template.<reason>` field code, worded from the catalogue; any other failure reads as usual. */
export function templateError(m: Messages, error: unknown): string {
  const failure = failureOf(error)
  const field = failure?.source === "library" ? failure.error.field : null
  const reasons: Record<string, string> = {
    empty: m.naming_template_error_empty(),
    too_long: m.naming_template_error_too_long(),
    unknown_token: m.naming_template_error_unknown_token(),
    path_traversal: m.naming_template_error_path_traversal(),
    reserved_name: m.naming_template_error_reserved_name(),
    path_too_long: m.naming_template_error_path_too_long(),
    unsafe_value: m.naming_template_error_unsafe_value(),
    names_no_folder: m.naming_template_error_names_no_folder(),
  }
  const reason = field?.startsWith("template.") ? reasons[field.slice("template.".length)] : undefined
  return reason ?? readError(m, error)
}

type Keyword = "group" | "panel"
interface KeywordRow {
  id: Keyword
  value: string
}

function keywordText(m: Messages, keyword: Keyword): string {
  return keyword === "group" ? m.naming_keyword_group() : m.targets_panel()
}

function keywordColumns(m: Messages): Column<KeywordRow>[] {
  return [
    { id: "keyword", header: m.apps_name(), rowHeader: true, sortValue: (k) => k.id, cell: (k) => keywordText(m, k.id) },
    { id: "value", header: m.settings_matching_col_value(), sortValue: (k) => k.value, cell: (k) => <PathText path={k.value} /> },
  ]
}

export function NamingPage() {
  const m = useMessages()
  const client = useQueryClient()
  const naming = useQuery(namingQuery())
  const workflow = useQuery(workflowQuery())
  const [keyword, setKeyword] = useState<Keyword | null>(null)
  const overridden = naming.data?.some((t) => t.overridden) ?? false
  const restore = m.settings_restore_defaults()
  const keywordActions = (k: KeywordRow): MenuItem[] => [{ id: `edit-${k.id}`, label: m.settings_edit(), opensDialog: true, run: () => setKeyword(k.id) }]
  return (
    <SettingsPage
      title={m.settings_naming()}
      actions={
        <ActionButton
          action={{
            id: "restore-naming",
            label: restore,
            unavailable: overridden ? undefined : { action: restore, reason: m.settings_at_defaults(), blockers: [] },
            confirm: { title: m.settings_restore_naming_title(), confirm: { label: restore } },
            run: () => settingsWrite(client, () => library.namingRestoreDefaults()),
          }}
        />
      }
    >
      <Read query={naming} label={m.naming_folder_templates()}>
        {(rows) => (
          <SettingsSection title={m.naming_folder_templates()}>
            {rows.map((t) => (
              <TemplateRow key={`${t.frameType}\u0000${t.template}`} template={t} />
            ))}
          </SettingsSection>
        )}
      </Read>
      <Section title={m.fields_tokens()} level={3}>
        <TokenTable tokens={namingTokens(m)} omitWhenMissing={namingTokens(m).map((t) => t.token)} />
      </Section>
      <Read query={workflow} label={m.settings_label_group_keywords()}>
        {(record) => (
          <>
            <ListSection
              title={m.settings_label_group_keywords()}
              table={{
                label: m.settings_label_group_keywords(),
                rows: [
                  { id: "group", value: record.settings.keywords.group },
                  { id: "panel", value: record.settings.keywords.panel },
                ] satisfies KeywordRow[],
                columns: keywordColumns(m),
                getRowId: (k) => k.id,
                rowLabel: (k) => keywordText(m, k.id),
                rowActions: keywordActions,
              }}
            />
            {keyword ? <KeywordDialog keyword={keyword} record={record} open onOpenChange={(open) => !open && setKeyword(null)} /> : null}
          </>
        )}
      </Read>
    </SettingsPage>
  )
}

/** One frame type: its template field with the live preview beside it. The
 * row remounts when the saved template changes, so a save or Use default
 * resets the field to what is stored. */
function TemplateRow({ template }: { template: NamingTemplate }) {
  const m = useMessages()
  const client = useQueryClient()
  const [value, setValue] = useState(template.template)
  const text = value.trim()
  const preview = useQuery({ ...libraryQuery("namingPreview", template.frameType, text, null), enabled: text !== "" })
  const name = frameTypeText(m, template.frameType)
  const label = m.settings_save()
  const errors = { template: text ? (preview.isError ? templateError(m, preview.error) : undefined) : m.settings_template_required() }
  const defaultLabel = m.settings_use_default()
  return (
    <TextField
        label={name}
        tip={m.settings_template_tip()}
        mono
        value={value}
        onChange={setValue}
        description={
          <>
            {template.overridden ? m.settings_default_named({ name: template.defaultTemplate }) : m.settings_default()}
            {" · "}
            {/* An empty path is a valid template that names no folder for this
                sample: it can be saved; only an invalid template is an error. */}
            {m.fields_template_preview()}: {preview.data ? preview.data.relativePath ? <PathText path={preview.data.relativePath} /> : m.naming_sample_no_folder() : "–"}
            {" · "}
            {m.import_phase_excluded()}: {preview.data?.omitted.length ? preview.data.omitted.join(", ") : "–"}
          </>
        }
        error={errors.template}
        action={
          <>
            <ActionButton
              action={{
                id: `save-template-${template.frameType}`,
                label,
                kind: "primary",
                unavailable: blockedByErrors(m, label, errors),
                run: () => settingsWrite(client, () => library.namingSave(template.frameType, text)),
              }}
            />
            <ActionButton
              action={reversible(
                { id: `use-default-${template.frameType}`, label: defaultLabel, unavailable: template.overridden ? undefined : { action: defaultLabel, reason: m.settings_at_defaults(), blockers: [] } },
                async () => {
                  // The before-image is read now, not taken from this render: another window may have saved a template since the page read.
                  // shortcut: naming_save takes no revision, so a save between this read and the write is still overwritten; upgrade when the library offers a compare-and-set.
                  const fresh = await library.namingGet()
                  if (!fresh.ok) return fresh
                  const before = fresh.data.find((t) => t.frameType === template.frameType)?.template ?? null
                  const saved = await settingsWrite(client, () => library.namingSave(template.frameType, template.defaultTemplate))
                  return saved.ok ? { ok: true as const, data: before === template.defaultTemplate ? null : before } : saved
                },
                {
                  message: m.store_saved_naming_default({ type: name }),
                  changed: (before) => before !== null,
                  run: async (before) => {
                    // Only while the stored template is still the default this action wrote: a template saved since is not overwritten.
                    if (before === null) return
                    const current = await library.namingGet()
                    if (!current.ok) return current
                    if (current.data.find((t) => t.frameType === template.frameType)?.template !== template.defaultTemplate) return conflictOf("namingSave", template.frameType, null)
                    return settingsWrite(client, () => library.namingSave(template.frameType, before))
                  },
                  reread: () => invalidateSettingsReads(client),
                },
              )}
            />
          </>
        }
    />
  )
}

const KEYWORD = /^[A-Za-z][A-Za-z0-9-]*$/

function KeywordDialog({ keyword, record, open, onOpenChange }: { keyword: Keyword; record: WorkflowSettingsRecord_Serialize; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const other: Keyword = keyword === "group" ? "panel" : "group"
  const { values, set, shown } = useDialogForm(open, () => ({ name: record.settings.keywords[keyword] }))
  const label = m.settings_save()
  const kind = keywordText(m, keyword)
  const name = values.name.trim()
  const errors = {
    name: KEYWORD.test(name)
      ? name.toLowerCase() === record.settings.keywords[other].toLowerCase()
        ? m.settings_keyword_same({ kind: keywordText(m, other), name })
        : undefined
      : m.settings_keyword_invalid({ name: name || "–" }),
  }
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.settings_edit_title({ name: kind })}
      confirm={{
        id: "save-keywords",
        label,
        kind: "primary",
        unavailable: blockedByErrors(m, label, errors),
        run: () => settingsWrite(client, () => library.workflowSettingsSave({ ...record.settings, keywords: { ...record.settings.keywords, [keyword]: name } }, record.revision)),
      }}
    >
      <TextField label={kind} mono value={values.name} onChange={(next) => set({ name: next })} error={shown(errors, "name")} autoFocus />
    </FormDialog>
  )
}
