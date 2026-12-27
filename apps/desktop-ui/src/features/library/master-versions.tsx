/**
 * A library master's dated versions (068 CAL-FR-14, CAL-AC-16): one row per
 * version file with its capture date, its SHA-256 and where it came from. The
 * library lists them in capture order and the list keeps that order. No row is
 * marked Latest: matching pins the version taken closest to the lights, and a
 * pinned version changes only when the user reassigns it.
 *
 * The capture date is a calendar date and reads as that day in every time zone
 * (`dateLocal`, else the day part of `dateObs`); a version without one shows a
 * dash and is named by its number alone.
 */
import { useQuery } from "@tanstack/react-query"
import { type AdoptedMaster_Serialize, type MasterOrigin } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { BoxTable } from "@/components/app/box"
import type { Column } from "@/components/app/contracts"
import { Section } from "@/components/app/page"
import { formatDate } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { nameText, pathText } from "@/lib/path-text"
import { readFailureText } from "@/components/app/run-result"

/** The capture day of a version as `YYYY-MM-DD`, or null when it records none. */
function captureDay(version: AdoptedMaster_Serialize): string | null {
  const day = (version.observed.dateLocal ?? version.observed.dateObs)?.slice(0, 10)
  return day && /^\d{4}-\d{2}-\d{2}$/.test(day) ? day : null
}

/** Where a version came from, in words: how it reached the library and from what. */
function originText(m: Messages, origin: MasterOrigin): string {
  switch (origin.kind) {
    case "location":
      return `${m.calibration_origin_indexed()} · ${origin.locationName}`
    case "processing":
      return `${m.calibration_origin_generated()} · ${origin.projectName}`
    case "import":
      return `${m.calibration_origin_imported()} · ${pathText(origin.folder)}`
  }
}

export function MasterVersions({ masterId }: { masterId: string }) {
  const m = useMessages()
  const versions = useQuery(libraryQuery("calibrationMasterVersions", masterId))
  const columns: Column<AdoptedMaster_Serialize>[] = [
    { id: "version", header: m.calibration_version(), rowHeader: true, static: true, cell: (v) => String((versions.data ?? []).indexOf(v) + 1) },
    { id: "captured", header: m.coverage_captured(), static: true, cell: (v) => { const day = captureDay(v); return day ? formatDate(day) : "–" } },
    { id: "sha", header: m.session_column_sha(), static: true, truncate: true, cell: (v) => v.provenance.source.sha256 },
    { id: "origin", header: m.calibration_origin(), static: true, truncate: true, cell: (v) => originText(m, v.provenance.origin) },
  ]
  return (
    <Section title={m.calibration_versions()}>
      <BoxTable
        label={m.calibration_versions()}
        rows={versions.data ?? []}
        columns={columns}
        getRowId={(v) => v.id}
        rowLabel={(v) => nameText(v.relativePath)}
        loading={versions.isPending}
        error={versions.error ? { message: readFailureText(m, versions.error), onRetry: () => void versions.refetch() } : undefined}
        empty={m.calibration_versions_empty()}
      />
    </Section>
  )
}
