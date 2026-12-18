/**
 * A session's facts (J04 S4, 063 FR-027): the label and value list its
 * docked detail and its page show. Night, filter and exposure come from the
 * capture key; camera, gain, binning and sensor temperature from its frames'
 * effective values. A value read from the frames carries its source: FITS
 * when every frame holds what its header says, User once a correction
 * changed one. An applicable fact with no value reads Unresolved (never a
 * bare dash); a fact that does not apply reads "–": total integration
 * without a known exposure, Confirmed by without a confirmed Target.
 */
import type { Asset_Serialize, CaptureMetadata, LibrarySession_Serialize } from "@/api/ipc"
import type { KeyValueItem } from "@/components/app/data"
import { UnknownValue } from "@/components/app/feedback"
import { keyParts } from "@/components/domain/session-label"
import { formatCount, formatDecimal, formatDuration, formatExposure, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { confirmedTarget } from "./session-intake"

const DASH = "–"

/** The distinct effective values `pick` reads from the frames, and whether a correction changed any. */
function framesValue<T extends string | number>(assets: Asset_Serialize[], pick: (meta: CaptureMetadata) => T | null | undefined): { values: T[]; corrected: boolean } | null {
  const values = new Set<T>()
  let corrected = false
  for (const asset of assets) {
    const value = pick(asset.effective)
    if (value === null || value === undefined) continue
    values.add(value)
    if (pick(asset.observed) !== value) corrected = true
  }
  return values.size > 0 ? { values: [...values], corrected } : null
}

export function sessionFacts(m: Messages, session: LibrarySession_Serialize): KeyValueItem[] {
  const { summary, assets, associations } = session.detail
  const { night, filter, exposure } = keyParts(summary.session.key)
  const unresolved = <UnknownValue label={m.status_unresolved()} />
  const fromFrames = <T extends string | number>(label: string, pick: (meta: CaptureMetadata) => T | null | undefined, show: (value: T) => string): KeyValueItem => {
    const read = framesValue(assets, pick)
    if (!read) return { label, value: unresolved }
    return { label, value: read.values.map(show).join(", "), source: read.corrected ? m.evidence_source_user() : m.session_source_fits() }
  }
  const target = confirmedTarget(session)
  const confirmation = associations.find((a) => a.kind === "target" && a.state === "confirmed" && a.subjectId === target?.id)
  return [
    { label: m.sessions_column_target(), value: target ? target.designation : unresolved },
    { label: m.session_filter(), value: filter ?? unresolved },
    { label: m.sessions_column_frames(), value: formatCount(summary.captureCount) },
    { label: m.session_column_exposure(), value: exposure !== null ? formatExposure(exposure) : unresolved },
    { label: m.run_col_integration(), value: exposure !== null ? formatDuration(exposure * summary.captureCount) : DASH },
    { label: m.session_observing_night(), value: night ? formatNight(night, true) : unresolved },
    fromFrames(m.session_camera(), (meta) => meta.camera, (camera) => camera),
    fromFrames(m.session_field_gain(), (meta) => meta.gain, (gain) => String(gain)),
    fromFrames(m.domain_criterion_binning(), (meta) => (meta.binningX !== null && meta.binningY !== null ? `${meta.binningX}×${meta.binningY}` : null), (binning) => binning),
    fromFrames(m.fields_label_unit({ label: m.session_sensor_temperature(), unit: "°C" }), (meta) => meta.measuredTemperatureC, (celsius) => formatDecimal(celsius, 1)),
    { label: m.session_confirmed_by(), value: confirmation ? provenanceWord(m, confirmation.provenance) : DASH },
  ]
}

function provenanceWord(m: Messages, provenance: LibrarySession_Serialize["detail"]["associations"][number]["provenance"]): string {
  switch (provenance.source) {
    case "user":
      return m.evidence_source_user()
    case "observed":
      return m.session_source_fits()
    case "provider":
      return m.evidence_source_resolver()
    case "seed":
      return m.evidence_source_catalog()
    case "inferred":
      return m.session_source_inferred()
  }
}
