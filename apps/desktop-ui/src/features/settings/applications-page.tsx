/**
 * Settings › Applications (PREP-FR-01/02/04, D04): the handoff profiles a
 * Project's View opens in (`prepare_profiles`), the applications installed
 * in the standard places (`prepare_profile_detect`) and the View mode a new
 * Project starts with.
 *
 * Add application… records a profile with its kind, the executable the user
 * locates through the native file picker (`library_pick_file`; Cancel
 * answers `null` and changes nothing) or takes from a detected application,
 * and its launch arguments, where `{view}` stands for the Project's View
 * folder (`prepare_profile_create`). The name follows the chosen application
 * until the user types one. A name another profile has, or the same
 * executable with the same arguments, is refused under its field. Edit…
 * replaces a profile at its revision (`prepare_profile_update`). A refusal
 * keeps the dialog open with the user's values. A detected application that
 * a profile already uses offers no Add, so detection makes no duplicate.
 *
 * The default View mode saves the whole workflow document at the revision
 * read (`workflow_settings_save`); it changes no existing Project.
 *
 * On Windows the page also shows the Developer Mode row setup shows
 * (developer-mode.tsx, J18 S7a, PREP-FR-15).
 *
 * The library has no command that removes a profile, so none is offered.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { FileSearch, Plus } from "lucide-react"
import type { UseQueryResult } from "@tanstack/react-query"
import { type ReactNode, useId, useState } from "react"
import { type DetectedApplication, library, type NativePathWire, type Profile, type ProfileInput, type ProfileKind, type ViewMode } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { undoable } from "@/components/app/reversible"
import { ActionButton, useAction } from "@/components/app/actions"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { PathText } from "@/components/app/data"
import { Section } from "@/components/app/page"
import { ArgumentsField, SegmentedField, SelectField, TextField } from "@/components/app/fields"
import { fieldBlockers, type FieldErrors, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { SettingsSection } from "@/components/app/settings"
import { ListSection, SettingsPage } from "@/components/templates/settings-page"
import type { Messages } from "@/lib/i18n"
import { DeveloperModeSection } from "./developer-mode"
import { Read } from "./parts"
import { invalidateSettingsReads, profilesQuery, scopeKey, settingsWrite, workflowQuery } from "./queries"
import { nameText, pathText } from "@/lib/path-text"

const KINDS: readonly ProfileKind[] = ["wbpp", "siril", "seti", "generic"]
const TOKENS = ["view"] as const

function kindText(m: Messages, kind: ProfileKind): string {
  const words: Record<ProfileKind, string> = { wbpp: m.settings_app_kind_wbpp(), siril: m.settings_app_kind_siril(), seti: m.settings_app_kind_seti(), generic: m.apps_other() }
  return words[kind]
}

/**
 * Launch arguments as one line. Only an argument with whitespace or a quote,
 * or an empty one, is quoted, with its quotes and backslashes escaped; any
 * other argument, a Windows path included, reads as typed.
 */
export function argsText(args: readonly string[]): string {
  return args.map((arg) => (arg === "" || /[\s"]/.test(arg) ? `"${arg.replace(/["\\]/g, "\\$&")}"` : arg)).join(" ")
}

/**
 * One line of arguments split at spaces outside double quotes. Inside
 * quotes a backslash before a quote or a backslash keeps that character;
 * every other backslash is kept as typed. `parseArgs(argsText(args))` is
 * `args`.
 */
export function parseArgs(line: string): string[] {
  const args: string[] = []
  let current = ""
  let quoted = false
  let started = false
  for (let i = 0; i < line.length; i++) {
    const char = line[i] as string
    const next = line[i + 1]
    if (quoted && char === "\\" && (next === '"' || next === "\\")) {
      current += next
      i++
    } else if (char === '"') {
      quoted = !quoted
      started = true
    } else if (/\s/.test(char) && !quoted) {
      if (started) args.push(current)
      current = ""
      started = false
    } else {
      current += char
      started = true
    }
  }
  if (started) args.push(current)
  return args
}

/** How the profile receives corrected values: the route Apply reports for it (PREP-FR-03). */
export function correctionsText(m: Messages, profile: Profile): string {
  switch (profile.correctionRoute) {
    case "patched_copies":
    // Apply plans patched copies on either route, so both read as copies.
    case "configuration":
      return m.apps_corrections_copies()
  }
}

/** The application name a picked executable names: its last native path part without `.app` or `.exe`. */
export function executableName(path: NativePathWire): string {
  return nameText(path).replace(/\.(app|exe)$/i, "")
}

/** Two executables are the same by their native components, never by display text. */
const sameExecutable = (a: NativePathWire | null, b: NativePathWire | null) => a !== null && b !== null && scopeKey(a) === scopeKey(b)
const sameArgs = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((arg, i) => arg === b[i])

function columns(m: Messages): Column<Profile>[] {
  return [
    { id: "name", header: m.apps_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (p) => p.name, cell: (p) => p.name },
    { id: "kind", header: m.apps_col_application(), sortValue: (p) => p.kind, cell: (p) => kindText(m, p.kind) },
    { id: "path", header: m.apps_col_path(), truncate: true, sortValue: (p) => p.executable ? pathText(p.executable) : null, cell: (p) => (p.executable ? <PathText path={pathText(p.executable)} truncate /> : m.apps_not_located()) },
    { id: "args", header: m.apps_col_arguments(), truncate: true, sortValue: (p) => argsText(p.args), cell: (p) => (p.args.length > 0 ? <PathText path={argsText(p.args)} truncate /> : "–") },
    { id: "corrections", header: m.apps_corrected_values(), sortValue: (p) => correctionsText(m, p), cell: (p) => correctionsText(m, p) },
  ]
}

interface Detection {
  app: DetectedApplication
  /** The profile that already uses this executable, if one does. */
  profile: Profile | undefined
}

function detectedColumns(m: Messages): Column<Detection>[] {
  return [
    { id: "name", header: m.apps_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (d) => d.app.name, cell: (d) => d.app.name },
    { id: "kind", header: m.apps_col_application(), sortValue: (d) => d.app.kind, cell: (d) => kindText(m, d.app.kind) },
    { id: "path", header: m.apps_col_path(), truncate: true, sortValue: (d) => pathText(d.app.executable), cell: (d) => <PathText path={pathText(d.app.executable)} truncate /> },
    { id: "profile", header: m.apps_col_profile(), sortValue: (d) => d.profile?.name ?? null, cell: (d) => d.profile?.name ?? "–" },
  ]
}

/**
 * `Read` for a list that has its own heading: until the list reads, its
 * heading stays and the skeleton or the failure with Retry sits under it, so
 * an error names the list it belongs to.
 */
function ListRead<T>({ query, title, children }: { query: UseQueryResult<T>; title: string; children: (data: T) => ReactNode }) {
  const id = useId()
  if (query.data !== undefined) return <>{children(query.data)}</>
  return (
    <Section level={3} id={id} title={title}>
      <Read query={query} label={title}>
        {children}
      </Read>
    </Section>
  )
}

type Editing = { kind: "new"; seed: DetectedApplication | null } | { kind: "edit"; id: string }

export function ApplicationsPage() {
  const m = useMessages()
  const profiles = useQuery(profilesQuery())
  const detected = useQuery(libraryQuery("prepareProfileDetect"))
  // Only the id: the dialog reads the profile from the current read, so a Save after `conflict` names the revision read again.
  const [editing, setEditing] = useState<Editing | null>(null)
  const edited = editing?.kind === "edit" ? profiles.data?.find((p) => p.id === editing.id) : undefined
  const rowActions = (p: Profile): MenuItem[] => [{ id: "edit-profile", label: m.settings_edit(), opensDialog: true, run: () => setEditing({ kind: "edit", id: p.id }) }]
  // No Add until a list read has confirmed the application is not already a profile.
  // A detected application a profile already uses offers that profile's own Edit (its launch arguments), never a second Add.
  const detectedActions = (d: Detection): MenuItem[] => {
    const profile = d.profile
    if (profile) return [{ id: "edit-detected", label: m.settings_edit(), opensDialog: true, run: () => setEditing({ kind: "edit", id: profile.id }) }]
    return profiles.data === undefined ? [] : [{ id: "add-detected", label: m.apps_add(), opensDialog: true, run: () => setEditing({ kind: "new", seed: d.app }) }]
  }
  return (
    <SettingsPage title={m.settings_applications()}>
      <ListRead query={profiles} title={m.apps_list_title()}>
        {(rows) => (
          <ListSection
            title={m.apps_list_title()}
            add={{ id: "add-profile", label: m.apps_add(), icon: Plus, opensDialog: true, run: () => setEditing({ kind: "new", seed: null }) }}
            table={{ label: m.apps_list_title(), rows, columns: columns(m), getRowId: (p) => p.id, rowLabel: (p) => p.name, rowActions, stickyFirstColumn: true, empty: m.apps_none() }}
          />
        )}
      </ListRead>
      <ListRead query={detected} title={m.apps_detected()}>
        {(apps) => {
          const rows = apps.map((app): Detection => ({ app, profile: profiles.data?.find((p) => sameExecutable(p.executable, app.executable)) }))
          return (
            <ListSection
              title={m.apps_detected()}
              table={{ label: m.apps_detected(), rows, columns: detectedColumns(m), getRowId: (d) => scopeKey(d.app.executable), rowLabel: (d) => d.app.name, rowActions: detectedActions, empty: m.apps_none_detected() }}
            />
          )
        }}
      </ListRead>
      <ProjectDefaultsSection />
      <DeveloperModeSection />
      {editing?.kind === "new" || edited ? (
        <ProfileDialog profile={edited ?? null} seed={editing?.kind === "new" ? editing.seed : null} others={(profiles.data ?? []).filter((p) => p.id !== edited?.id)} open onOpenChange={(open) => !open && setEditing(null)} />
      ) : null}
    </SettingsPage>
  )
}

/** The View mode a new Project starts with (PREP-FR-04); a choice saves at once and changes no existing Project. */
function ProjectDefaultsSection() {
  const m = useMessages()
  const client = useQueryClient()
  const workflow = useQuery(workflowQuery())
  const runner = useAction()
  const label = m.settings_default_input_mode()
  return (
    <SettingsSection title={m.apps_project_defaults()}>
      <Read query={workflow} label={label}>
        {(record) => (
          <>
            <SegmentedField<ViewMode>
              label={label}
              value={record.settings.viewMode}
              disabled={runner.pending !== null}
              options={[
                { value: "symlinks", label: m.domain_mode_symlink() },
                { value: "copies", label: m.domain_mode_copy() },
              ]}
              onChange={(viewMode) =>
                runner.run(
                  // Reversible (063 FR-029): saved over the revision this page shows; the library keeps what it replaced for the Undo.
                  undoable({ id: "default-view-mode", label }, () => settingsWrite(client, () => library.workflowSettingsSaveUndoable({ ...record.settings, viewMode }, record.revision)), {
                    message: m.settings_view_mode_notice({ mode: viewMode === "symlinks" ? m.domain_mode_symlink() : m.domain_mode_copy() }),
                    reread: () => invalidateSettingsReads(client),
                  }),
                )
              }
            />
            {runner.feedback}
          </>
        )}
      </Read>
    </SettingsSection>
  )
}

interface ProfileDraft {
  name: string
  /** The user typed the name; until then it follows the chosen application (PREP-FR-02). */
  named: boolean
  kind: ProfileKind
  executable: NativePathWire | null
  args: string
}
type ProfileField = "name" | "executable" | "args"
const PROFILE_PATHS: FieldPaths<ProfileField> = { name: "name", executable: "executable", args: "args" }

/** The refusals the form can see in the profiles it read; the library still checks them on save. */
function profileErrors(m: Messages, values: ProfileDraft, others: readonly Profile[]): FieldErrors<ProfileField> {
  const name = values.name.trim()
  const taken = others.find((p) => p.name.trim().toLowerCase() === name.toLowerCase())
  const args = parseArgs(values.args)
  const launch = others.find((p) => sameExecutable(p.executable, values.executable) && sameArgs(p.args, args))
  return {
    name: !name ? m.settings_name_required() : taken ? m.apps_refused_name_taken({ name }) : undefined,
    executable: launch ? m.apps_refused_launch_taken({ name: launch.name }) : undefined,
  }
}

export function ProfileDialog({ profile, seed, others, open, onOpenChange, onSaved }: { profile: Profile | null; seed: DetectedApplication | null; others: readonly Profile[]; open: boolean; onOpenChange: (open: boolean) => void; onSaved?: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<ProfileDraft, ProfileField>(open, () => ({
    name: profile?.name ?? seed?.name ?? "",
    named: profile !== null,
    kind: profile?.kind ?? seed?.kind ?? "wbpp",
    executable: profile?.executable ?? seed?.executable ?? null,
    args: argsText(profile?.args ?? []),
  }))
  const label = m.settings_save()
  const errors = profileErrors(m, values, others)
  const locate: Action = {
    id: "locate-executable",
    label: values.executable ? m.apps_change_action() : m.apps_locate_action(),
    icon: FileSearch,
    run: async () => {
      const picked = await library.libraryPickFile()
      if (picked.ok && picked.data) set({ executable: picked.data, ...(values.named ? {} : { name: executableName(picked.data) }) }, ["executable"])
      return picked
    },
  }
  const input = (): ProfileInput => ({
    name: values.name.trim(),
    kind: values.kind,
    executable: values.executable,
    args: parseArgs(values.args),
    // Editing the launch keeps the evidence the library recorded; a new profile starts with none.
    ...(profile ? { capabilityEvidence: profile.capabilityEvidence } : {}),
  })
  const pathError = shown(errors, "executable")
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={profile ? m.settings_edit_title({ name: profile.name }) : m.apps_add()}
      confirm={{
        id: "save-profile",
        label,
        kind: "primary",
        run: () => refusing(settingsWrite(client, () => (profile ? library.prepareProfileUpdate(profile.id, profile.revision, input()) : library.prepareProfileCreate(input()))).then((r) => (r.ok && onSaved?.(), r)), PROFILE_PATHS),
      }}
    >
      <TextField label={m.apps_name()} value={values.name} onChange={(name) => set({ name, named: name.trim() !== "" }, ["name"])} field="name" error={shown(errors, "name")} autoFocus />
      <SelectField<ProfileKind> label={m.apps_col_application()} value={values.kind} options={KINDS.map((value) => ({ value, label: kindText(m, value) }))} onChange={(kind) => set({ kind }, [])} />
      <TextField
        label={m.apps_col_path()}
        value={values.executable ? pathText(values.executable) : ""}
        onChange={() => {}}
        placeholder={m.apps_not_located()}
        readOnly
        mono
        field="executable"
        error={pathError}
        action={<ActionButton action={locate} />}
      />
      <ArgumentsField label={m.apps_launch_arguments()} tip={m.apps_launch_arguments_tip()} value={values.args} onChange={(args) => set({ args }, ["args", "executable"])} tokens={TOKENS} placeholder={m.apps_launch_placeholder({ token: "{view}" })} error={shown({}, "args")} />
    </FormDialog>
  )
}
