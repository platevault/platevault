/**
 * View settings: the chosen application, its recorded capability evidence,
 * its tool layout note, the View mode and the processing location (J23 S8,
 * PREP-FR-01, PREP-FR-02, PREP-FR-17).
 */
import { useQuery } from "@tanstack/react-query"
import type { Capability, InputBehavior, Profile, ProfileKind, ProjectViewSettings_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { BoxTable } from "@/components/app/box"
import type { Column } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { StatusBadge } from "@/components/app/status"
import type { DetailSection } from "@/components/templates/detail-page"
import type { Messages } from "@/lib/i18n"
import { modeText, pathText } from "./words"

/** The capabilities J23 S8 lists, each with the words of its row. */
const EVIDENCE: readonly { capability: Capability; label: (m: Messages) => string }[] = [
  { capability: "input", label: (m) => m.view_evidence_input() },
  { capability: "layout", label: (m) => m.view_evidence_layout() },
  { capability: "configuration", label: (m) => m.view_evidence_configuration() },
]

interface EvidenceRow {
  id: string
  covers: string
  status: string
  source: string
}

/**
 * One row per recorded proof: what it covers, Verified, then its source.
 * A capability with no proof reads Not verified, never supported; a generic
 * application's configuration always reads Not supported, proof or not, as it
 * has no profile to configure (PREP-FR-02). Nothing is claimed without a proof (D04).
 */
export function evidenceRows(m: Messages, profile: Profile): EvidenceRow[] {
  const proofs = profile.capabilityEvidence.proofs ?? []
  return EVIDENCE.flatMap(({ capability, label }) => {
    const covers = label(m)
    const own = proofs.filter((p) => p.capability === capability)
    // A generic application has no profile to configure, so no proof can cover its configuration.
    if (capability === "configuration" && profile.kind === "generic") return [{ id: capability, covers, status: m.location_links_none(), source: m.view_evidence_generic_configuration() }]
    if (own.length > 0) return own.map((p, i) => ({ id: `${capability}-${i}`, covers, status: m.view_evidence_verified(), source: p.evidence }))
    return [{ id: capability, covers, status: m.run_profile_not_verified(), source: m.view_evidence_no_proof() }]
  })
}

function EvidenceTable({ profile }: { profile: Profile }) {
  const m = useMessages()
  const columns: Column<EvidenceRow>[] = [
    { id: "covers", header: m.view_evidence_covers(), cell: (r) => r.covers, sortValue: (r) => r.covers, rowHeader: true },
    { id: "status", header: m.view_evidence_status(), cell: (r) => r.status, sortValue: (r) => r.status },
    { id: "source", header: m.view_evidence_source(), cell: (r) => r.source, sortValue: (r) => r.source },
  ]
  return <BoxTable label={m.calibration_choices_evidence_of({ name: profile.name })} rows={evidenceRows(m, profile)} columns={columns} getRowId={(r) => r.id} rowLabel={(r) => `${r.covers}: ${r.status}`} />
}

/**
 * PREP-FR-17's provisional tool layout, per profile kind.
 * shortcut: static per kind; the Project-dependent parts (GAIN/OFFSET Pre
 * keywords, SASpro's two passes for mixed dark versions) need Project data
 * the View settings IPC does not carry yet (astro_plan-0k68e).
 */
function layoutLines(m: Messages, kind: ProfileKind): string[] {
  switch (kind) {
    case "siril":
      return [m.view_layout_note_siril(), m.view_layout_note_siril_unsupported()]
    case "wbpp":
      return [m.view_layout_note_wbpp()]
    case "seti":
      return [m.view_layout_note_seti()]
    case "generic":
      return [m.view_layout_note_generic()]
  }
}

function LayoutNote({ profile }: { profile: Profile }) {
  const m = useMessages()
  return (
    <>
      {profile.kind === "generic" ? null : <p>{m.view_layout_note_provisional()}</p>}
      {layoutLines(m, profile.kind).map((line) => (
        <p key={line}>{line}</p>
      ))}
    </>
  )
}

/**
 * The chosen application's evidence and tool layout, as View step sections
 * right after View settings: the layout note sits here, not in the Apply sheet.
 */
export function applicationSections(m: Messages, profile: Profile | undefined): DetailSection[] {
  if (!profile) return []
  return [
    { id: "view-evidence", title: m.calibration_choices_evidence_of({ name: profile.name }), flush: true, content: <EvidenceTable profile={profile} /> },
    { id: "view-layout", title: m.view_layout_note_of({ name: profile.name }), content: <LayoutNote profile={profile} /> },
  ]
}

const WRITE_STATUS: Record<InputBehavior, "read-only" | "write-prone" | "unknown"> = { read_only: "read-only", write_prone: "write-prone", unknown: "unknown" }

/** A saved application is never "Not chosen": while profiles load or fail it reads loading or unavailable. */
function applicationText(m: Messages, profileId: string | null, name: string | undefined, loading: boolean): string {
  if (name) return name
  if (!profileId) return m.project_view_no_application()
  return loading ? m.project_view_application_loading() : m.project_view_application_unavailable()
}

export function ViewSettingsSummary({ settings }: { settings: ProjectViewSettings_Serialize }) {
  const m = useMessages()
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const profile = settings.profileId ? profiles.data?.find((p) => p.id === settings.profileId) : undefined
  return (
    <KeyValueList
        items={[
          { label: m.apps_col_application(), value: applicationText(m, settings.profileId, profile?.name, profiles.isPending) },
          // An application with no evidence reads as unknown, never as read-only (PREP-FR-02, PREP-AC-11).
          ...(profile ? [{ label: m.view_input_writes(), value: <StatusBadge kind="write" value={WRITE_STATUS[profile.capabilityEvidence.inputBehavior ?? "unknown"]} /> }] : []),
          { label: m.project_view_mode(), value: modeText(m, settings.mode) },
          { label: m.project_view_location(), value: settings.parent ? pathText(settings.parent) : m.apply_refused_no_folder(), mono: settings.parent !== null },
        ]}
    />
  )
}
