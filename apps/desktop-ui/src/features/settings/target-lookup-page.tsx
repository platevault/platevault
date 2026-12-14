/**
 * Settings › Target lookup (spec 064 LIB-FR-13, spec 072 PLAN-TGT-FR-03,
 * PLAN-TGT-FR-19): whether Target search looks names up online and which
 * provider it asks (CDS Sesame by default, or SIMBAD), read and saved whole
 * under one revision (`lookup_provider_get`, `lookup_provider_save`), and a
 * test lookup through the saved choice (`library_resolve_target`).
 *
 * Edit… saves the fields the user changed over the latest read's other
 * fields and revision; a refusal keeps the dialog open with the user's
 * edits, and a stale revision reads the rest again. Test names the provider
 * that answered and sends nothing while online lookup is off. A failed
 * Test names no provider: another writer may have switched it since the
 * page read the settings, and only a resolved Target says who answered.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Pencil, Search } from "lucide-react"
import { useState } from "react"
import { library, type LookupProvider, type LookupSettings, type LookupSettingsRecord, type TargetCandidate } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { Notice } from "@/components/app/feedback"
import { SegmentedField, SwitchField, TextField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { TipText } from "@/components/app/tips"
import { SettingsPage } from "@/components/templates/settings-page"
import { formatList, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { Read } from "./parts"
import { lookupQuery, settingsWrite } from "./queries"

export function providerText(m: Messages, provider: LookupProvider): string {
  return provider === "simbad" ? m.targets_source_simbad() : m.targets_source_sesame()
}

function LookupValues({ record }: { record: LookupSettingsRecord }) {
  const m = useMessages()
  const { online, provider } = record.settings
  return (
    <KeyValueList
      items={[
        { label: m.settings_lookup_online(), value: <TipText text={online ? m.status_on() : m.status_off()} label={m.settings_lookup_online()} tip={m.settings_lookup_online_tip()} /> },
        { label: m.settings_lookup_provider(), value: <TipText text={providerText(m, provider)} label={m.settings_lookup_provider()} tip={m.settings_lookup_provider_tip()} /> },
      ]}
    />
  )
}

/** What the last Test showed: nothing yet, the lookup was off, a resolved Target with the provider that answered it, or why it failed. */
type Outcome = { kind: "off" } | { kind: "resolved"; candidate: TargetCandidate; provider: string | null } | { kind: "not_found"; query: string } | { kind: "ambiguous"; query: string } | { kind: "invalid_name"; query: string } | { kind: "failed" }

/** The provider a candidate's provenance names: the service that answered, which another writer may have changed since the page read the settings. */
function answeredBy(candidate: TargetCandidate): string | null {
  return candidate.provenance.source === "provider" ? candidate.provenance.name : null
}

/** A provider's name as the user reads it; an unknown provider shows as recorded. */
function answeredText(m: Messages, provider: string): string {
  return provider === "simbad" || provider === "sesame" ? providerText(m, provider) : provider
}

function coordinatesText(m: Messages, candidate: TargetCandidate): string {
  const c = candidate.coordinates
  if (!c || c.raDeg === null || c.decDeg === null) return "–"
  return formatList([c.raDeg, c.decDeg].map((degrees) => m.site_degrees_value({ degrees: numberText(degrees) })))
}

function OutcomeView({ outcome }: { outcome: Outcome }) {
  const m = useMessages()
  if (outcome.kind === "off") return <Notice tone="info" title={m.settings_lookup_off_title()}>{m.settings_lookup_off()}</Notice>
  if (outcome.kind === "not_found") return <Notice tone="warning" title={m.settings_lookup_result()}>{m.settings_lookup_not_found({ query: outcome.query })}</Notice>
  if (outcome.kind === "invalid_name") return <Notice tone="warning" title={m.settings_lookup_result()}>{m.settings_lookup_invalid_name({ query: outcome.query })}</Notice>
  if (outcome.kind === "ambiguous") return <Notice tone="warning" title={m.settings_lookup_result()}>{m.settings_lookup_ambiguous({ query: outcome.query })}</Notice>
  if (outcome.kind === "failed") return <Notice tone="warning" title={m.settings_lookup_result()}>{m.settings_lookup_failed()}</Notice>
  const { candidate, provider } = outcome
  return (
    <Section title={provider ? m.settings_lookup_resolved({ provider: answeredText(m, provider) }) : m.settings_lookup_result()} level={3}>
      <KeyValueList
        items={[
          { label: m.settings_lookup_name(), value: formatList(candidate.commonName ? [candidate.designation, candidate.commonName] : [candidate.designation]) },
          { label: m.settings_lookup_coordinates(), value: coordinatesText(m, candidate) },
          { label: m.settings_lookup_object_type(), value: candidate.objectType },
          { label: m.settings_lookup_aliases(), value: formatList(candidate.aliases.map((a) => a.text)) || "–" },
        ]}
      />
    </Section>
  )
}

function LookupTest({ record }: { record: LookupSettingsRecord }) {
  const m = useMessages()
  const [query, setQuery] = useState("")
  const [outcome, setOutcome] = useState<Outcome | null>(null)
  const label = m.settings_lookup_test()
  const text = query.trim()
  const { online } = record.settings
  return (
    <Section title={m.settings_lookup_test_heading()} level={3}>
      <TextField label={m.settings_lookup_query()} value={query} onChange={setQuery} />
      <ActionButton
        action={{
          id: "test-lookup",
          label,
          icon: Search,
          unavailable: text ? undefined : { action: label, reason: m.settings_lookup_query_empty(), blockers: [] },
          run: async () => {
            if (!online) {
              setOutcome({ kind: "off" })
              return
            }
            // Core refuses a name with no letters or digits as invalid_input before asking a provider; say so here.
            // shortcut: mirrors simbad_resolver's normalize (NFKC, alphanumerics); switch to a distinct core code if it diverges.
            if (!/[\p{Alphabetic}\p{N}]/u.test(text.normalize("NFKC"))) {
              setOutcome({ kind: "invalid_name", query: text })
              return
            }
            const result = await library.libraryResolveTarget(text)
            if (result.ok) setOutcome({ kind: "resolved", candidate: result.data, provider: answeredBy(result.data) })
            else if (result.failure.source === "library" && result.failure.error.code === "not_found") setOutcome({ kind: "not_found", query: text })
            // Several provider objects match the name: the provider answered, so this is not a timeout.
            else if (result.failure.source === "library" && result.failure.error.code === "invalid_input") setOutcome({ kind: "ambiguous", query: text })
            else setOutcome({ kind: "failed" })
          },
        }}
      />
      {outcome ? <OutcomeView outcome={outcome} /> : null}
    </Section>
  )
}

function LookupDialog({ record, open, onOpenChange }: { record: LookupSettingsRecord; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // Only the fields the user changed: the rest, and the revision, come from the latest read, so a
  // save after a conflict (which reads again) cannot undo another writer's change to a field left alone.
  const { values: edits, set, refusing } = useDialogForm<Partial<LookupSettings>>(open, () => ({}))
  const values: LookupSettings = { ...record.settings, ...edits }
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.settings_lookup_online_title()}
      confirm={{
        id: "save-lookup",
        label: m.settings_save(),
        kind: "primary",
        run: () => refusing(settingsWrite(client, () => library.lookupProviderSave(values, record.revision)), {}),
      }}
    >
      <SwitchField label={m.settings_lookup_online()} tip={m.settings_lookup_online_tip()} checked={values.online} onChange={(online) => set({ online })} />
      <SegmentedField<LookupProvider>
        label={m.settings_lookup_provider()}
        tip={m.settings_lookup_provider_tip()}
        value={values.provider}
        options={[
          { value: "sesame", label: m.targets_source_sesame() },
          { value: "simbad", label: m.targets_source_simbad() },
        ]}
        onChange={(provider) => set({ provider })}
      />
    </FormDialog>
  )
}

export function TargetLookupPage() {
  const m = useMessages()
  const lookup = useQuery(lookupQuery())
  const [editing, setEditing] = useState(false)
  const record = lookup.data
  const actions = record ? <ActionButton action={{ id: "edit-lookup", label: m.settings_edit(), icon: Pencil, opensDialog: true, run: () => setEditing(true) }} /> : undefined
  return (
    <SettingsPage title={m.settings_target_lookup()} actions={actions}>
      <Read query={lookup} label={m.settings_lookup_online_title()}>
        {(data) => (
          <>
            <Section title={m.settings_lookup_online_title()} level={3}>
              <LookupValues record={data} />
            </Section>
            <LookupTest record={data} />
          </>
        )}
      </Read>
      {record ? <LookupDialog record={record} open={editing} onOpenChange={setEditing} /> : null}
    </SettingsPage>
  )
}
