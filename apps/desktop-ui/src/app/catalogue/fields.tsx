/**
 * Catalogue entry: the Field family and the Settings kit
 * (components/app/fields.tsx, settings.tsx, folder-picker.tsx modes). Field
 * content uses catalogue copy; the section titles and captions are reviewer
 * notes. Every variant and the applicable states: default, filled, help,
 * error, disabled, read-only, empty, selected and the in-row layout.
 */
import { X } from "lucide-react"
import { useState } from "react"
import { BANDS } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { IconButton } from "@/components/app/actions"
import type { Column } from "@/components/app/contracts"
import { DataTable } from "@/components/app/data-table"
import { ArgumentsField, ChoiceListField, ComboboxField, DateField, FieldGroup, FilesField, NumberField, PathField, SegmentedField, SelectField, SliderField, SwitchField, TextAreaField, TextField, TokenTable, TokenTemplateField } from "@/components/app/fields"
import { PassbandEditor } from "@/components/app/passband-editor"
import { Section } from "@/components/app/page"
import { SettingsRow, SettingsSection } from "@/components/app/settings"
import { Button } from "@/components/ui/button"
import { CUSTOM, newRow, type PassbandsDraft, pickStandard, resolvePassbands } from "@/lib/passbands"
import { FIXTURE_DISK, FRAME_FILES } from "./fixtures/disk"
import { namingTokens } from "./fixtures/naming"
import { ComponentSection } from "./specimen"
import { d } from "./dev-copy"

function Caption({ children }: { children: string }) {
  return <p className="text-xs text-muted-foreground">{children}</p>
}

function TextFields() {
  const m = useMessages()
  const [name, setName] = useState("Backyard")
  const [empty, setEmpty] = useState("")
  const [notes, setNotes] = useState<string>(() => d.catalogue_fields_notes_sample())
  return (
    <ComponentSection components={["TextField", "TextAreaField"]} level={3}>
      <Caption>{d.catalogue_fields_text_caption()}</Caption>
      <div className="grid max-w-3xl grid-cols-2 gap-4">
        <TextField label={m.site_name()} value={name} onChange={setName} description={m.settings_default_named({ name: "Backyard" })} />
        <TextField label={m.site_name()} value={empty} onChange={setEmpty} required error={empty ? undefined : m.settings_name_required()} />
        <TextField label={m.settings_lookup_query()} value="NGC 7000" onChange={() => {}} readOnly />
        <TextField label={m.settings_lookup_query()} value="" onChange={() => {}} placeholder={m.target_find_placeholder()} disabled />
        <TextField label={m.settings_lookup_query()} value={name} onChange={setName} action={<Button variant="outline">{m.verb_add()}</Button>} />
        <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} />
        <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} rows={2} error={d.catalogue_fields_notes_error()} />
        <TextAreaField label={m.newproject_notes()} value={notes} onChange={() => {}} readOnly />
        <TextAreaField label={m.newproject_notes()} value="" onChange={() => {}} disabled />
      </div>
    </ComponentSection>
  )
}

function NumberAndChoiceFields() {
  const m = useMessages()
  const [exposure, setExposure] = useState<number | null>(300)
  const [gain, setGain] = useState<number | null>(null)
  const [filter, setFilter] = useState("ha")
  const [camera, setCamera] = useState<string | null>(null)
  const [kind, setKind] = useState<"mono" | "osc">("mono")
  const [mode, setMode] = useState<"symlink" | "copy">("symlink")
  const [centre, setCentre] = useState(5)
  const [from, setFrom] = useState("2026-12-01")
  // eslint-disable-next-line pv/no-user-string -- filter names are proper nouns
  const filters = [{ value: "ha", label: "Ha" }, { value: "oiii", label: "OIII" }, { value: "sii", label: "SII" }, { value: "l", label: "L", disabled: true }]
  return (
    <ComponentSection components={["NumberField", "DateField", "SliderField", "Slider", "SelectField", "ComboboxField", "SegmentedField"]} level={3}>
      <Caption>{d.catalogue_fields_choice_caption()}</Caption>
      <div className="grid max-w-3xl grid-cols-2 gap-4">
        <NumberField label={m.domain_criterion_exposure()} unit="s" min={0} step={1} value={exposure} onChange={setExposure} />
        <NumberField label={m.domain_criterion_gain()} value={gain} onChange={setGain} error={gain === null ? m.settings_name_required() : undefined} />
        <DateField label={m.activity_range_from()} value={from} onChange={setFrom} />
        <DateField label={m.activity_range_to()} value="" onChange={() => {}} disabled />
        <SliderField label={m.import_split_centre()} value={centre} min={0} max={60} step={0.5} format={(v) => `${v}′`} valueText={(v) => m.import_split_arcmin({ count: v, value: String(v) })} onChange={setCentre} />
        <SliderField label={m.import_split_rotation()} value={5} min={0} max={90} step={0.5} format={(v) => `${v}°`} valueText={(v) => m.import_split_degrees({ count: v, value: String(v) })} onChange={() => {}} disabled />
        <SelectField label={m.session_filter()} value={filter} options={filters} onChange={setFilter} />
        <SelectField label={m.session_filter()} value={filter} options={filters} onChange={setFilter} disabled />
        <ComboboxField
          label={m.session_camera()}
          value={camera}
          onChange={setCamera}
          placeholder={m.target_find_placeholder()}
          groups={[
            // eslint-disable-next-line pv/no-user-string -- camera model names
            { label: m.equipment_mono(), items: [{ value: "asi2600mm", label: "ASI2600MM Pro" }, { value: "asi1600mm", label: "ASI1600MM" }] },
            // eslint-disable-next-line pv/no-user-string -- camera model name
            { label: m.equipment_osc(), items: [{ value: "asi2600mc", label: "ASI2600MC Pro" }] },
          ]}
        />
        <SegmentedField
          label={m.equipment_camera()}
          value={kind}
          onChange={setKind}
          options={[
            { value: "mono", label: m.equipment_mono() },
            { value: "osc", label: m.equipment_osc_colour() },
          ]}
        />
        <SegmentedField
          label={m.project_view_mode()}
          value={mode}
          onChange={setMode}
          options={[
            { value: "symlink", label: m.domain_mode_symlink() },
            { value: "copy", label: m.domain_mode_copy(), disabled: true },
          ]}
        />
      </div>
      <Caption>{d.catalogue_fields_segmented_narrow()}</Caption>
      <div className="w-28 rounded-md border border-dashed p-2" data-specimen="segmented-narrow">
        <SegmentedField
          label={m.session_filter()}
          value={filter}
          onChange={setFilter}
          options={filters}
        />
      </div>
    </ComponentSection>
  )
}

function GroupFields() {
  const m = useMessages()
  const [goals, setGoals] = useState<Array<{ channel: string; hours: number | null; frames: number | null }>>([
    { channel: "Ha", hours: 10, frames: null },
    { channel: "OIII", hours: 8, frames: 120 },
  ])
  const edit = (channel: string, patch: Partial<{ hours: number | null; frames: number | null }>) => setGoals((list) => list.map((g) => (g.channel === channel ? { ...g, ...patch } : g)))
  return (
    <ComponentSection components={["FieldGroup"]} level={3}>
      <Caption>{d.catalogue_fields_group_caption()}</Caption>
      <div className="grid max-w-3xl gap-4">
        {goals.map((goal) => (
          <FieldGroup
            key={goal.channel}
            label={m.goal_channel_goal({ channel: goal.channel })}
            action={<IconButton label={m.goal_remove_goal({ channel: goal.channel })} icon={X} onClick={() => setGoals((list) => list.filter((g) => g.channel !== goal.channel))} />}
          >
            <NumberField label={m.goal_hours()} min={0} step={0.5} value={goal.hours} onChange={(hours) => edit(goal.channel, { hours })} />
            <NumberField label={m.goal_frames()} min={0} step={1} value={goal.frames} onChange={(frames) => edit(goal.channel, { frames })} error={goal.hours === null && goal.frames === null ? m.goal_hours_or_frames() : undefined} />
          </FieldGroup>
        ))}
        <FieldGroup label={m.goal_channel_goal({ channel: "SII" })}>
          <NumberField label={m.goal_hours()} value={6} onChange={() => {}} disabled />
          <NumberField label={m.goal_frames()} value={null} onChange={() => {}} disabled />
        </FieldGroup>
      </div>
    </ComponentSection>
  )
}

function ChoiceListFields() {
  const m = useMessages()
  const bands = BANDS.map((band) => ({ value: band, label: band }))
  const [picked, setPicked] = useState<string[]>(["Ha", "OIII"])
  const [none, setNone] = useState<string[]>([])
  return (
    <ComponentSection components={["ChoiceListField"]} level={3}>
      <Caption>{d.catalogue_fields_choice_list_caption()}</Caption>
      <div className="grid max-w-3xl gap-4">
        <ChoiceListField label={m.equipment_bands()} value={picked} options={bands} onChange={setPicked} description={d.catalogue_fields_choice_list_help()} />
        <ChoiceListField label={m.equipment_bands()} value={none} options={bands} onChange={setNone} error={none.length > 0 ? undefined : m.equipment_pick_band()} />
        <ChoiceListField label={m.equipment_bands()} value={["L"]} options={bands.map((b) => ({ ...b, disabled: b.value !== "L" }))} onChange={() => {}} />
        <ChoiceListField label={m.equipment_bands()} value={picked} options={bands} onChange={() => {}} disabled />
        <ChoiceListField label={m.equipment_filters()} value={[]} options={[]} onChange={() => {}} empty={m.tonight_no_filters()} />
      </div>
    </ComponentSection>
  )
}

function PassbandFields() {
  const m = useMessages()
  const [duo, setDuo] = useState<PassbandsDraft>(() => ({ ...pickStandard("DUO_BAND", { standard: CUSTOM, edges: false, rows: [] }), rows: [...pickStandard("DUO_BAND", { standard: CUSTOM, edges: false, rows: [] }).rows, newRow()] }))
  const [far, setFar] = useState<PassbandsDraft>({ standard: CUSTOM, edges: false, rows: [{ ...newRow(), line: CUSTOM, centre: 1200 }] })
  const [none, setNone] = useState<PassbandsDraft>({ standard: CUSTOM, edges: false, rows: [] })
  const resolve = (draft: PassbandsDraft) => resolvePassbands(draft, m)
  return (
    <ComponentSection components={["PassbandEditor"]} level={3}>
      <Caption>{d.catalogue_fields_passbands_caption()}</Caption>
      <div className="grid max-w-3xl gap-6">
        <PassbandEditor draft={duo} resolved={resolve(duo)} onChange={setDuo} />
        <PassbandEditor draft={far} resolved={resolve(far)} onChange={setFar} error={resolve(far).errors} />
        <PassbandEditor draft={none} resolved={resolve(none)} onChange={setNone} />
      </div>
    </ComponentSection>
  )
}

function CellFields() {
  const m = useMessages()
  const [rows, setRows] = useState([{ id: "1", file: "masterLight_Ha.xisf", kind: "light" }, { id: "2", file: "masterFlat_Ha.xisf", kind: "flat" }])
  const kinds = [
    { value: "light", label: m.naming_type_lights() },
    { value: "flat", label: m.naming_type_flats() },
  ]
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => r.file, sortValue: (r) => r.file, rowHeader: true },
    {
      id: "kind",
      header: d.catalogue_fields_cell_kind(),
      static: true,
      cell: (r) => (
        <SelectField label={d.catalogue_fields_cell_kind_of({ name: r.file })} hideLabel value={r.kind} options={kinds} onChange={(kind) => setRows((list) => list.map((x) => (x.id === r.id ? { ...x, kind } : x)))} />
      ),
    },
  ]
  return (
    <ComponentSection components={["Field hideLabel"]} level={3}>
      <Caption>{d.catalogue_fields_cell_caption()}</Caption>
      <div className="max-w-xl">
        <DataTable label={d.catalogue_fields_cell_kind()} rows={rows} columns={columns} getRowId={(r) => r.id} scroll="none" />
      </div>
    </ComponentSection>
  )
}

function SwitchAndPathFields() {
  const m = useMessages()
  const [on, setOn] = useState(true)
  const [folder, setFolder] = useState<string | null>("/Volumes/Astro/Captures")
  const [file, setFile] = useState<string | null>(null)
  const [app, setApp] = useState<string | null>("/Applications/Siril.app")
  const [files, setFiles] = useState<string[]>([])
  return (
    <ComponentSection components={["SwitchField", "PathField", "FilesField"]} level={3}>
      <Caption>{d.catalogue_fields_switch_caption()}</Caption>
      <div className="grid max-w-3xl grid-cols-2 gap-4">
        <SwitchField label={m.shortcuts_single_key()} checked={on} onChange={setOn} />
        <SwitchField label={m.shortcuts_single_key()} checked={false} onChange={() => {}} disabled />
        <PathField label={m.status_role_captures()} mode="folder" source={FIXTURE_DISK} value={folder} onChange={setFolder} />
        <PathField label={m.run_profile_application()} mode="executable" source={FIXTURE_DISK} value={app} onChange={setApp} />
        <PathField label={m.import_type_light()} mode="file" source={FIXTURE_DISK} filters={FRAME_FILES} initialPath="/Volumes/Astro/Captures" value={file} onChange={setFile} error={file ? undefined : m.settings_name_required()} />
        <PathField label={m.run_layout_output_folder()} mode="folder" source={FIXTURE_DISK} value={folder} onChange={setFolder} disabled />
        <FilesField label={m.calibration_import_files_label()} source={FIXTURE_DISK} filters={FRAME_FILES} initialPath="/Volumes/Astro/Captures" value={files} onChange={setFiles} />
      </div>
    </ComponentSection>
  )
}

function TemplateFields() {
  const m = useMessages()
  const tokens = namingTokens(m)
  const [template, setTemplate] = useState("{target}/{filter}/{date}/light/")
  const [omit, setOmit] = useState<string[]>(["filter"])
  const [broken, setBroken] = useState("{target}/{night}/{filter")
  const [args, setArgs] = useState('-script="{file}" --dir {folder}')
  const [badArgs, setBadArgs] = useState("--open {project}")
  return (
    <ComponentSection components={["TokenTemplateField", "TokenTable", "ArgumentsField"]} level={3}>
      <Caption>{d.catalogue_fields_template_caption()}</Caption>
      <div className="grid max-w-3xl gap-6">
        <TokenTemplateField label={m.naming_as_text()} value={template} onChange={setTemplate} tokens={tokens} omitWhenMissing={omit} onOmitWhenMissingChange={setOmit} prefix="/Volumes/Astro/Captures" description={m.settings_default_named({ name: "{target}/{filter}/{date}/light/" })} />
        <TokenTemplateField label={m.naming_as_text()} value={broken} onChange={setBroken} tokens={tokens} />
        <div className="grid grid-cols-2 gap-4">
          <ArgumentsField label={m.apps_launch_arguments()} value={args} onChange={setArgs} tokens={["folder", "file"]} />
          <ArgumentsField label={m.apps_launch_arguments()} value={badArgs} onChange={setBadArgs} tokens={["folder", "file"]} />
        </div>
      </div>
      <Caption>{d.catalogue_fields_token_table_caption()}</Caption>
      <div className="grid max-w-3xl gap-6">
        <TokenTemplateField label={m.naming_type_lights()} value={template} onChange={setTemplate} tokens={tokens} omitWhenMissing={omit} showTokens={false} />
        <TokenTable tokens={tokens} omitWhenMissing={omit} onOmitWhenMissingChange={setOmit} />
      </div>
    </ComponentSection>
  )
}

function SettingsKit() {
  const m = useMessages()
  const [on, setOn] = useState(true)
  const [filter, setFilter] = useState("ha")
  const [folder, setFolder] = useState<string | null>("/Volumes/Astro/Captures")
  return (
    <div className="max-w-3xl">
      <SettingsSection title={m.settings_keyboard()} actions={<Button variant="outline">{m.settings_restore_defaults()}</Button>}>
        <SwitchField label={m.shortcuts_single_key()} checked={on} onChange={setOn} />
        <SelectField
          label={m.session_filter()}
          value={filter}
          onChange={setFilter}
          // eslint-disable-next-line pv/no-user-string -- filter names are proper nouns
          options={[{ value: "ha", label: "Ha" }, { value: "oiii", label: "OIII" }]}
        />
        <PathField label={m.status_role_captures()} mode="folder" source={FIXTURE_DISK} value={folder} onChange={setFolder} />
        <SettingsRow label={m.about_first_run_setup()}>
          <Button variant="outline">{m.about_restart_setup()}</Button>
        </SettingsRow>
        <SettingsRow label={m.onboarding_walk_name()} help={m.settings_default_named({ name: m.shortcuts_single_key() })}>
          <Button variant="outline">{m.onboarding_restart_walk()}</Button>
        </SettingsRow>
      </SettingsSection>
    </div>
  )
}

export function FieldsCatalogue() {
  return (
    // eslint-disable-next-line pv/no-user-string -- the description names the source files
    <Section title={d.catalogue_fields_title()} description="components/app/fields.tsx · settings.tsx · folder-picker.tsx">
      <TextFields />
      <NumberAndChoiceFields />
      <GroupFields />
      <CellFields />
      <ChoiceListFields />
      <PassbandFields />
      <SwitchAndPathFields />
      <TemplateFields />
      <ComponentSection components={["SettingsSection", "SettingsRow"]} level={3}>
        <Caption>{d.catalogue_fields_settings_caption()}</Caption>
        <SettingsKit />
      </ComponentSection>
    </Section>
  )
}
