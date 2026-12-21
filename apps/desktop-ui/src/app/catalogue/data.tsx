/**
 * Catalogue entry (R9-COMPOSITION-PLAN §8.3): data display. KeyValueList
 * with source notes, a PathText, a DigestText, a DateText and an UnknownValue with its reason; Stat;
 * ChannelCoverage against a goal; EvidenceList of a session's Target; and
 * FilterChips, whose chips can be removed and cleared. Every visible string
 * comes from the message catalogue.
 */
import { useState } from "react"
import { useMessages } from "@/app/preferences"
import { ChannelCoverage, DateText, DigestText, FilterChips, KeyValueList, PathText, Stat } from "@/components/app/data"
import { EvidenceList } from "@/components/app/evidence-list"
import { UnknownValue } from "@/components/app/feedback"
import { Section } from "@/components/app/page"
import { formatDuration, formatExposure } from "@/lib/format"
import { HA_BREAKDOWN, TARGET_EVIDENCE } from "./fixtures/library"
import { d } from "./dev-copy"

type ChipId = "ha" | "object" | "unreviewed"

export function DataCatalogue() {
  const m = useMessages()
  // Chip ids live in state; their labels are worded at render, so a language switch re-words them.
  const [chipIds, setChipIds] = useState<ChipId[]>(["ha", "object", "unreviewed"])
  const chipLabel: Record<ChipId, string> = {
    ha: d.ds_chip_channel({ channel: "Ha" }),
    object: m.palette_session_missing_object(),
    unreviewed: d.ds_chip_quality({ quality: m.status_unreviewed() }),
  }
  const chips = chipIds.map((id) => ({ id, label: chipLabel[id] }))
  return (
    <Section title={d.ds_data_title()}>
      <div className="grid gap-6 xl:grid-cols-2">
        <div className="space-y-4">
          <KeyValueList
            items={[
              { label: m.location_path(), value: <PathText path="/Volumes/Astro-T7/Captures/NGC7000/2026-09-30/OIII" />, mono: false },
              { label: m.wrapup_cleanup_col_original(), value: <DigestText text={m.wrapup_cleanup_sha256({ digest: "ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12" })} />, mono: false },
              { label: m.location_last_indexed(), value: <DateText at="2026-10-04T10:00:00Z" /> },
              { label: m.run_col_channel(), value: "OIII", source: m.session_header_source({ keyword: "FILTER" }) },
              { label: m.session_column_exposure(), value: formatExposure(300), source: m.session_header_source({ keyword: "EXPTIME" }) },
              { label: d.ds_pixel_scale(), value: <UnknownValue label={m.ds_fov_unknown()} reason={d.ds_equipment_not_confirmed()} /> },
            ]}
          />
          <div className="flex gap-8">
            <Stat label={m.review_member_included()} value={d.ds_lights_count({ count: 208 })} hint={formatDuration(62_400)} />
            <Stat label={m.status_excluded_from_view()} value="6" hint={d.ds_files_stay()} />
            <Stat label={m.status_unresolved()} value="0" />
          </div>
          <ChannelCoverage channel="Ha" breakdown={HA_BREAKDOWN} goalS={10 * 3600} usableVerifiedAt="2026-10-04T10:00:00Z" />
        </div>
        <div className="space-y-3">
          <EvidenceList evidence={TARGET_EVIDENCE} caption={d.ds_evidence_caption()} />
          <FilterChips
            chips={chips}
            onRemove={(id) => setChipIds((ids) => ids.filter((chip) => chip !== id))}
            onClear={() => setChipIds([])}
            matchLabel={`${d.ds_matching_sessions({ count: 1 })} · ${m.table_selection_hidden({ count: 3, n: "3" })}`}
          />
        </div>
      </div>
    </Section>
  )
}
