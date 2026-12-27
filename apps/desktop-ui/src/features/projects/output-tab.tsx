/**
 * The Project's Output tab (070 RES-FR-01/02/06 to RES-FR-08/11): what its
 * `Output/` folder holds as last observed by the library, each file with its
 * kind, channel, mosaic panel, state and origin, and Copy to Output… for a
 * file a tool saved elsewhere. Rescan (More) explicitly refreshes the listing.
 * Each row's Kind and channel… sets both, with no acceptance (RES-AC-24).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Copy, RefreshCw, Tags } from "lucide-react"
import { useState } from "react"
import { BANDS, failureOf, library, type NativePathWire, type OutputKind, type OutputObservation_Serialize } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Blocker, Column } from "@/components/app/contracts"
import { ActionError, Notice, TableSkeleton, toast } from "@/components/app/feedback"
import { SelectField, TextField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage, readFailureMessage } from "@/components/app/run-result"
import { DetailPage, type DetailSection } from "@/components/templates/detail-page"
import { formatBytes } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { OutputMasters } from "./output-masters"
import type { ProjectTabProps } from "./project-page"
import { inputsQuery, isLocked, projectWrite } from "./queries"
import { kindText, pathText } from "./words"
import { nameText } from "@/lib/path-text"
import { pathKey, pathName, textWire } from "@/lib/native-path"

/** The band names the channel list offers; a stored channel outside them is listed too. */
const KNOWN_CHANNELS: readonly string[] = BANDS

function outputKindText(m: Messages, kind: OutputKind | null): string {
  if (!kind) return "–"
  switch (kind.kind) {
    case "final_image":
      return m.domain_result_final_image()
    case "linear_integration":
      return m.domain_result_linear_integration()
    case "channel_product":
      return m.domain_result_channel_product()
    case "mosaic_panel":
      return m.common_mosaic_panel()
    case "assembled_mosaic":
      return m.domain_result_assembled_mosaic()
    case "calibration_master":
      return m.output_kind_master({ kind: kindText(m, kind.input) })
    case "other":
      return kind.label
  }
}

type KindChoice = "none" | OutputKind["kind"]

/** A Channel dropdown value: none, a named Other, or `channel:<name>`. */
type ChannelChoice = "none" | "other" | `channel:${string}`

/** The Kind a choice in the dialog stands for; a master keeps the input it had. */
function kindOf(choice: KindChoice, label: string, was: OutputKind | null): OutputKind | null {
  switch (choice) {
    case "none":
      return null
    case "other":
      return { kind: "other", label: label.trim() }
    case "calibration_master":
      return was?.kind === "calibration_master" ? was : null
    default:
      return { kind: choice }
  }
}


function stateText(m: Messages, file: OutputObservation_Serialize): string {
  return file.state === "settling" ? m.import_phase_settling() : file.state === "unreadable" ? m.status_unreadable() : m.output_settled()
}

/**
 * A name relative to `Output/`, in the encoding the library's paths use on
 * this machine (the source's): UTF-8 bytes on Unix, UTF-16 code units on
 * Windows.
 */
export function outputName(name: string, like: NativePathWire): NativePathWire {
  return textWire(like.encoding, name)
}

/** A compact dropdown inside a table cell; the row's file names it for assistive tech. */
function CellSelect<V extends string>({ label, value, options, onChange, disabled }: { label: string; value: V; options: { value: V; label: string }[]; onChange: (next: V) => void; disabled?: boolean }) {
  return <SelectField label={label} hideLabel value={value} options={options} onChange={onChange} disabled={disabled} />
}

export function OutputTab({ header, chrome }: ProjectTabProps) {
  const m = useMessages()
  const client = useQueryClient()
  const locked = isLocked(header.lifecycle)
  const inputs = useQuery(inputsQuery(header.id))
  const hasLocation = inputs.data ? inputs.data.desired.settings.parent !== null : null
  // A Closed or Archived Project's recorded listing is read once and never rescanned (RES-FR-07, J27 S14a).
  const output = useQuery({ ...libraryQuery("projectOutputList", header.id), refetchInterval: locked ? false : 1000 })
  const [copying, setCopying] = useState(false)
  const groupName = (id: string | null) => (id ? (inputs.data?.desired.groups.find((g) => g.id === id)?.name ?? m.project_group_missing()) : "–")
  const copyLabel = m.project_copy_to_output()
  const copy: Action = {
    id: "copy-to-output",
    label: copyLabel,
    icon: Copy,
    opensDialog: true,
    unavailable: locked
      ? { action: m.actions_blocked({ action: copyLabel }), reason: m.project_closed(), blockers: [] }
      : hasLocation === false
        ? { action: m.actions_blocked({ action: copyLabel }), reason: m.output_no_folder(), blockers: [{ label: m.project_view_settings(), link: { to: "/projects/$projectId", params: { projectId: header.id }, search: { stage: "view" } } }] }
        : undefined,
    run: () => setCopying(true),
  }
  const rescan: Action = { id: "rescan-output", label: m.output_rescan(), icon: RefreshCw, run: async () => { const result = await library.projectOutputRescan(header.id); if (result.ok) { client.setQueryData(libraryKey("projectOutputList", header.id), result.data); await client.invalidateQueries({ queryKey: libraryKey("projectProcessingMastersList", header.id) }) } return result } }
  const columns: Column<OutputObservation_Serialize>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (f) => pathText(f.path), sortValue: (f) => pathText(f.path), rowHeader: true, truncate: true, truncateMin: "name" },
    { id: "kind", header: m.project_col_kind(), cell: (f) => (locked ? outputKindText(m, f.kind) : kindCell(f)), sortValue: (f) => outputKindText(m, f.kind), className: "max-w-32" },
    { id: "channel", header: m.target_channel(), cell: (f) => (locked ? (f.channel ?? "–") : channelCell(f)), sortValue: (f) => f.channel ?? "", className: "max-w-32" },
    { id: "panel", header: m.common_mosaic_panel(), cell: (f) => groupName(f.panelGroupId), sortValue: (f) => groupName(f.panelGroupId), hideable: true },
    { id: "state", header: m.dialog_col_status(), cell: (f) => stateText(m, f), sortValue: (f) => f.state },
    { id: "origin", header: m.output_origin(), cell: (f) => (f.origin === "copied" ? m.output_origin_copied() : m.output_origin_observed()), sortValue: (f) => f.origin },
    { id: "size", header: m.dialog_col_size(), cell: (f) => formatBytes(f.sizeBytes), sortValue: (f) => f.sizeBytes, align: "right" },
  ]
  const [editing, setEditing] = useState<{ file: OutputObservation_Serialize; start: "kind" | "channel" | null } | null>(null)
  // A row's two cells each write both values from the rendered row, so a second write before the
  // first one's refetch would send the old value of the other cell and undo it: lock the row meanwhile.
  // The value being saved is what the row shows meanwhile; a failed save drops it, which restores the saved one.
  const [saving, setSaving] = useState<ReadonlyMap<string, { kind: OutputKind | null; channel: string | null }>>(new Map())
  const save = async (f: OutputObservation_Serialize, kind: OutputKind | null, channel: string | null) => {
    const key = pathKey(f.path)
    setSaving((now) => new Map(now).set(key, { kind, channel }))
    try {
      const result = await projectWrite(client, () => library.projectOutputSetDetails(header.id, f.path, kind, channel))
      if (!result.ok) toast({ message: failureMessage(m, result.failure) })
    } finally {
      setSaving((now) => {
        const next = new Map(now)
        next.delete(key)
        return next
      })
    }
  }
  const kindCell = (file: OutputObservation_Serialize) => {
    const name = pathText(file.path)
    const pending = saving.get(pathKey(file.path))
    const shown = pending ? pending.kind : file.kind
    const options: { value: KindChoice; label: string }[] = [
      { value: "none", label: m.status_not_set() },
      { value: "final_image", label: m.domain_result_final_image() },
      { value: "linear_integration", label: m.domain_result_linear_integration() },
      { value: "channel_product", label: m.domain_result_channel_product() },
      { value: "mosaic_panel", label: m.common_mosaic_panel() },
      { value: "assembled_mosaic", label: m.domain_result_assembled_mosaic() },
      ...(file.kind?.kind === "calibration_master" ? [{ value: "calibration_master" as const, label: outputKindText(m, file.kind) }] : []),
      { value: "other", label: file.kind?.kind === "other" ? file.kind.label : m.domain_result_other() },
    ]
    return (
      <CellSelect
        label={m.output_label_kind({ name })}
        value={shown?.kind ?? "none"}
        options={options}
        disabled={saving.has(pathKey(file.path))}
        onChange={(next) => (next === "other" ? setEditing({ file, start: "kind" }) : void save(file, kindOf(next, "", file.kind), file.channel))}
      />
    )
  }
  const channelCell = (file: OutputObservation_Serialize) => {
    const name = pathText(file.path)
    const pending = saving.get(pathKey(file.path))
    const shown = pending ? pending.channel : file.channel
    const known = shown !== null && !KNOWN_CHANNELS.includes(shown) ? [shown] : []
    const options: { value: ChannelChoice; label: string }[] = [
      { value: "none", label: m.status_not_set() },
      ...[...BANDS, ...known].map((band) => ({ value: `channel:${band}` as const, label: band })),
      { value: "other", label: m.domain_result_other() },
    ]
    return (
      <CellSelect
        label={m.output_label_channel({ name })}
        value={shown === null ? "none" : (`channel:${shown}` as ChannelChoice)}
        options={options}
        disabled={saving.has(pathKey(file.path))}
        onChange={(next) => (next === "other" ? setEditing({ file, start: "channel" }) : void save(file, file.kind, next === "none" ? null : next.slice("channel:".length)))}
      />
    )
  }
  const editAction = (f: OutputObservation_Serialize): Action => ({ id: "kind-channel", label: m.output_kind_channel(), icon: Tags, opensDialog: true, run: () => setEditing({ file: f, start: null }) })
  let content
  if (!locked && hasLocation === false) content = <Notice tone="info" title={m.output_no_folder()} />
  else if (output.error) {
    const failure = failureOf(output.error)
    content = <ActionError message={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void output.refetch()} />
  } else if (!output.data) content = <TableSkeleton rows={4} columns={5} label={m.common_loading()} />
  else content = <BoxTable label={m.project_output_of({ name: header.name })} rows={output.data} columns={columns} getRowId={(f) => pathKey(f.path)} empty={m.project_output_empty()} rowLabel={(f) => pathText(f.path)} primaryRowAction={locked ? undefined : editAction} />
  if (locked)
    content = (
      <>
        <Notice tone="info" title={m.output_locked()} />
        {content}
      </>
    )
  const sections: DetailSection[] = [
    { id: "output", title: m.project_tab_output(), count: output.data?.length, actions: locked ? [] : [copy], more: locked ? [] : [rescan], flush: output.data !== undefined && !locked, content },
    { id: "masters", title: m.project_output_masters(), flush: true, content: <OutputMasters projectId={header.id} lifecycle={header.lifecycle} /> },
  ]
  return (
    <>
      <DetailPage {...chrome} title={header.name} sections={sections} />
      {copying ? (
        <CopyToOutputDialog
          projectId={header.id}
          onClose={() => setCopying(false)}
          run={async (source, name, label) => {
            // The write refetched the list; a reply patched over it could undo a later rescan.
            const result = await projectWrite(client, () => library.projectCopyToOutput(header.id, source, name))
            if (result.ok) toast({ message: m.output_copied({ name: label }) })
            return result
          }}
        />
      ) : null}
      {editing ? (
        <KindChannelDialog
          file={editing.file}
          // The row as listed now: a Kind or Channel the user did not change in the dialog is saved from it, not from the row the dialog opened on.
          current={output.data?.find((f) => pathKey(f.path) === pathKey(editing.file.path)) ?? editing.file}
          busy={saving.has(pathKey(editing.file.path))}
          start={editing.start}
          onClose={() => setEditing(null)}
          // projectWrite refetches the list, which holds the saved row; a reply patched over it could undo a later rescan.
          run={(kind, channel) => projectWrite(client, () => library.projectOutputSetDetails(header.id, editing.file.path, kind, channel))}
        />
      ) : null}
    </>
  )
}

/** Kind and channel of one Result: both dropdowns, each with a name for Other (RES-FR-01, J26 S5). */
function KindChannelDialog({ file, current, busy, start, onClose, run }: { file: OutputObservation_Serialize; current: OutputObservation_Serialize; busy: boolean; start: "kind" | "channel" | null; onClose: () => void; run: (kind: OutputKind | null, channel: string | null) => ReturnType<Action["run"]> }) {
  const m = useMessages()
  const name = pathText(file.path)
  const [choice, setChoice] = useState<KindChoice>(start === "kind" ? "other" : (file.kind?.kind ?? "none"))
  const [label, setLabel] = useState(file.kind?.kind === "other" ? file.kind.label : "")
  const [channelChoice, setChannelChoice] = useState<ChannelChoice>(start === "channel" ? "other" : file.channel === null ? "none" : `channel:${file.channel}`)
  const [channelName, setChannelName] = useState("")
  const [touched, setTouched] = useState({ kind: start === "kind", channel: start === "channel" })
  const options: { value: KindChoice; label: string }[] = [
    { value: "none", label: m.status_not_set() },
    { value: "final_image", label: m.domain_result_final_image() },
    { value: "linear_integration", label: m.domain_result_linear_integration() },
    { value: "channel_product", label: m.domain_result_channel_product() },
    { value: "mosaic_panel", label: m.common_mosaic_panel() },
    { value: "assembled_mosaic", label: m.domain_result_assembled_mosaic() },
    ...(file.kind?.kind === "calibration_master" ? [{ value: "calibration_master" as const, label: outputKindText(m, file.kind) }] : []),
    { value: "other", label: m.domain_result_other() },
  ]
  const known = file.channel !== null && !KNOWN_CHANNELS.includes(file.channel) ? [file.channel] : []
  const channelOptions: { value: ChannelChoice; label: string }[] = [
    { value: "none", label: m.status_not_set() },
    ...[...BANDS, ...known].map((band) => ({ value: `channel:${band}` as const, label: band })),
    { value: "other", label: m.domain_result_other() },
  ]
  const channel = channelChoice === "none" ? null : channelChoice === "other" ? channelName.trim() : channelChoice.slice("channel:".length)
  const kindToSave = touched.kind ? kindOf(choice, label, current.kind) : current.kind
  const channelToSave = touched.channel ? channel : current.channel
  const save = m.settings_save()
  // Saving is standing while it runs; the two empty names are on their fields (FR-046).
  const blockers: Blocker[] = [
    ...(touched.kind && choice === "other" && label.trim() === "" ? [{ field: "kindName", label: m.output_refused_kind_name() }] : []),
    ...(touched.channel && channel === "" ? [{ field: "channelName", label: m.output_refused_channel_name() }] : []),
  ]
  const confirm: Action = {
    id: "kind-channel-save",
    label: save,
    kind: "primary",
    unavailable: busy ? { action: m.actions_blocked({ action: save }), reason: m.status_saving(), blockers: [] } : undefined,
    run: () => run(kindToSave, channelToSave),
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.output_kind_channel_title({ name })} size="md" confirm={confirm} blockers={blockers}>
      <SelectField label={m.output_label_kind({ name })} value={choice} options={options} onChange={(next) => { setTouched((t) => ({ ...t, kind: true })); setChoice(next) }} />
      {choice === "other" ? <TextField label={m.output_kind_name()} field="kindName" value={label} onChange={setLabel} autoFocus /> : null}
      <SelectField label={m.output_label_channel({ name })} value={channelChoice} options={channelOptions} onChange={(next) => { setTouched((t) => ({ ...t, channel: true })); setChannelChoice(next) }} />
      {channelChoice === "other" ? <TextField label={m.output_channel_name()} field="channelName" value={channelName} onChange={setChannelName} autoFocus /> : null}
    </FormDialog>
  )
}

/** Copy to Output…: the file to copy, and its name inside `Output/` (a sub-folder may come first). */
function CopyToOutputDialog({ projectId, onClose, run }: { projectId: string; onClose: () => void; run: (source: NativePathWire, name: NativePathWire, label: string) => ReturnType<Action["run"]> }) {
  const m = useMessages()
  const [source, setSource] = useState<NativePathWire | null>(null)
  const [name, setName] = useState("")
  const [pickFailed, setPickFailed] = useState<string | null>(null)
  const choose = async () => {
    const picked = await library.libraryPickFileIn(projectId)
    if (!picked.ok) setPickFailed(failureMessage(m, picked.failure))
    else if (picked.data) {
      setPickFailed(null)
      setSource(picked.data)
      if (name.trim() === "") setName(nameText(picked.data))
    }
  }
  // The suggested name left as it is copies under the source's own native name, which its text may only spell, even when
  // that name starts or ends with a space: only an edited name is trimmed and spelled from its text.
  const nameWire = (picked: NativePathWire, text: string) => {
    const own = pathName(picked)
    return own && text === nameText(picked) ? own : outputName(text.trim(), picked) // path-key-ok: typed text against the suggested text
  }
  const label = m.project_copy_to_output()
  const confirm: Action = {
    id: "copy-confirm",
    label,
    kind: "primary",
    run: () => (source ? run(source, nameWire(source, name), name.trim()) : undefined),
  }
  // FR-046: the missing file and the empty name sit on their fields; the Choose button beside the file is the fix.
  const blockers: Blocker[] = [...(source ? [] : [{ field: "source", label: m.output_choose_file() }]), ...(name.trim() === "" ? [{ field: "name", label: m.output_refused_name() }] : [])]
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={label} size="md" confirm={confirm} blockers={blockers}>
      <TextField
        label={m.output_source()}
        field="source"
        value={source ? pathText(source) : ""}
        onChange={() => undefined}
        readOnly
        mono
        error={pickFailed ?? undefined}
        action={<ActionButton action={{ id: "choose", label: m.verb_choose(), opensDialog: true, run: choose }} />}
      />
      <TextField label={m.output_name_in_output()} field="name" value={name} onChange={setName} mono description={name.trim() === "" ? undefined : m.output_name_preview({ name: name.trim() })} />
    </FormDialog>
  )
}
