/**
 * A Project's subjects as New Project… and Subjects and rigs… edit them
 * (065 PRJ-FR-01/02): a search over My targets, the catalogues and the
 * online provider, and the picked subjects, each with its ×. The search reply
 * alone says whether the name left the machine: "off" only when core read the
 * setting as off for this search, neutral when an enabled provider did not
 * answer. Picking a result that is not
 * saved yet acts on it first (`targets_search_result_action`, which adds and
 * favourites it), so a subject always names a Target the library holds.
 */
import { useQuery } from "@tanstack/react-query"
import { X } from "lucide-react"
import { useState } from "react"
import { library, type TargetsSearchResult } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { BoxTable } from "@/components/app/box"
import { TargetPicker, type TargetResultGroup, type TargetSource } from "@/components/app/pickers"
import { failureMessage } from "@/components/app/run-result"

/** One picked subject: its saved Target, the name shown, and the label it already carries on the Project, if any. */
export interface Subject {
  targetId: string
  name: string
  label?: string | null
}

function pickerSource(result: TargetsSearchResult): TargetSource {
  return result.source === "simbad" || result.source === "sesame" || result.source === "catalogue" ? result.source : "mine"
}

const CLASS_ORDER = ["galaxy", "nebula", "cluster", "other"] as const
type ObjectClass = (typeof CLASS_ORDER)[number]

/** The coarse class a target's wire object type lists under in the picker. */
function objectClass(objectType: string): ObjectClass {
  if (objectType === "galaxy" || objectType === "galaxy_cluster") return "galaxy"
  if (objectType.endsWith("_nebula") || objectType === "supernova_remnant") return "nebula"
  if (objectType === "open_cluster" || objectType === "globular_cluster") return "cluster"
  return "other"
}

const squash = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "")

/** The query names the result's designation, common name or matched alias, ignoring case, spaces and punctuation. */
function isExact(query: string, result: TargetsSearchResult): boolean {
  const q = squash(query)
  return q !== "" && [result.target.designation, result.target.commonName, result.matchedAlias].some((name) => name != null && squash(name) === q)
}

function classLabel(m: ReturnType<typeof useMessages>, cls: ObjectClass): string {
  return cls === "galaxy" ? m.targets_class_galaxies() : cls === "nebula" ? m.targets_class_nebulae() : cls === "cluster" ? m.targets_class_clusters() : m.targets_class_other()
}

/**
 * Orders one source's results for the typed text: an exact name or matched alias first, then the shorter
 * designation ("M 10" before "M 100"), then the order core gave. The picker's class grouping is a later stable sort.
 * shortcut: the UI only reorders; dropping noisy catalogue matches and localising names is the resolver's job (backend lane).
 */
export function rankResults(results: readonly TargetsSearchResult[], query: string): TargetsSearchResult[] {
  return results
    .map((r, i) => ({ r, i, exact: isExact(query, r) }))
    .sort((a, b) => Number(b.exact) - Number(a.exact) || a.r.target.designation.length - b.r.target.designation.length || a.i - b.i)
    .map(({ r }) => r)
}

export function SubjectsField({ subjects, onChange, field }: { subjects: Subject[]; onChange: (update: (was: Subject[]) => Subject[]) => void; field?: string }) {
  const m = useMessages()
  const [query, setQuery] = useState("")
  const [pickError, setPickError] = useState<string | null>(null)
  const text = query.trim()
  const search = useQuery({ ...libraryQuery("targetsSearch", text), enabled: text.length > 0 })
  // A failed search shows the failure, never older matches as current results.
  const results = search.isError ? [] : (search.data?.results ?? [])
  // From the search reply alone: a separate settings read can be stale by the time the name is sent.
  const state = search.data?.simbad.state
  const skipped = state === "off" ? "off" : state === "not_searched" ? "unavailable" : undefined
  // Online results group under the provider that answered; the lookup's state shows once, on the first online group.
  const groups: TargetResultGroup[] = (["mine", "catalogue", "sesame", "simbad"] as const).map((source) => ({
    source,
    // Ranked first (exact, then shorter designation); a stable sort by class keeps that rank inside each class.
    items: rankResults(
      results.filter((r) => pickerSource(r) === source),
      text,
    )
      .map((r) => ({ r, cls: objectClass(r.target.objectType), exact: isExact(text, r) }))
      // An exact name or alias match leads the list whatever its class; the rest keep rank inside each class.
      .sort((a, b) => Number(b.exact) - Number(a.exact) || CLASS_ORDER.indexOf(a.cls) - CLASS_ORDER.indexOf(b.cls))
      .map(({ r, cls }) => ({
        id: `${r.source}:${r.target.id}`,
        name: r.target.designation,
        detail: r.target.commonName ?? undefined,
        added: subjects.some((s) => s.targetId === r.target.id),
        group: source === "catalogue" ? classLabel(m, cls) : undefined,
      })),
    status: source === "sesame" ? (search.isFetching ? "loading" : skipped) : undefined,
  }))
  const add = (targetId: string, name: string) => onChange((was) => (was.some((s) => s.targetId === targetId) ? was : [...was, { targetId, name }]))
  const pick = async (optionId: string) => {
    const result = results.find((r) => `${r.source}:${r.target.id}` === optionId)
    if (!result) return
    setPickError(null)
    // A Project's subject is a saved Target: save a catalogue or online result first.
    if (result.source === "my_targets" || result.source === "library") {
      add(result.target.id, result.target.designation)
      return
    }
    const acted = await library.targetsSearchResultAction(result)
    if (!acted.ok) {
      setPickError(failureMessage(m, acted.failure))
      return
    }
    const target = acted.data.target.candidate
    add(target.id, target.designation)
  }
  return (
    <>
      <TargetPicker
        label={m.project_subjects()}
        field={field}
        query={query}
        onQueryChange={setQuery}
        groups={groups}
        onPick={(option) => void pick(option.id)}
        searchFailed={search.isError}
        onRetry={() => void search.refetch()}
        error={pickError ?? undefined}
      />
      {subjects.length > 0 ? (
        <BoxTable
          label={m.project_subjects()}
          rows={subjects}
          columns={[{ id: "subject", header: m.project_col_subject(), cell: (s) => s.name, sortValue: (s) => s.name, rowHeader: true, truncate: true }]}
          getRowId={(s) => s.targetId}
          rowLabel={(s) => s.name}
          rowActions={(s) => [{ id: "remove", label: m.project_remove_named({ name: s.name }), icon: X, run: () => onChange((was) => was.filter((x) => x.targetId !== s.targetId)) }]}
        />
      ) : null}
    </>
  )
}
