// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Frame-type suggestion in session intake (spec 053 FR-001, FR-006 to FR-009,
 * FR-012). An opt-in, read-only pass: `suggest_frame_type` measures a sampled
 * read of each frame and returns the proposed type with its confidence and
 * measured reason, the recorded IMAGETYP, and a flag when a strong
 * measurement contradicts it. Nothing here writes: no frame is re-typed. The
 * accept step, with `heuristic_suggestion` provenance, is a later change.
 */

import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import type { Asset, Confidence, FrameSuggestionRow, RecordedImageType, SuggestedFrameType } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column } from "@/components/app/contracts"
import { Section } from "@/components/app/page"
import { ScrollRegion } from "@/components/app/scroll-region"
import { StatusBadge } from "@/components/app/status"
import { fileName } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { readError } from "./parts"

function typeLabel(m: Messages, type: string): string {
  switch (type) {
    case "light":
      return m.import_type_light()
    case "dark":
      return m.import_type_dark()
    case "flat":
      return m.import_type_flat()
    case "bias":
      return m.import_type_bias()
    default:
      return type
  }
}

function confidenceLabel(m: Messages, confidence: Confidence): string {
  return confidence === "high" ? m.frame_suggest_confidence_high() : confidence === "medium" ? m.frame_suggest_confidence_medium() : m.frame_suggest_confidence_low()
}

/** The recorded IMAGETYP as the user reads it: a type, the unrecognised text, or a dash when the header holds none. */
export function recordedText(m: Messages, recorded: RecordedImageType): string {
  switch (recorded.kind) {
    case "known":
      return typeLabel(m, recorded.frameType)
    case "unrecognised":
      return recorded.text
    default:
      return "–"
  }
}

/** The proposed types as one value: "Light / Dark" when the measurement cannot tell them apart. */
export function suggestedText(m: Messages, candidates: SuggestedFrameType[], masterOrProcessed: boolean): string {
  if (candidates.length > 0) return candidates.map((c) => typeLabel(m, c)).join(" / ")
  return masterOrProcessed ? m.frame_suggest_master() : "–"
}

export function FrameTypeSuggestions({ sessionId, assets }: { sessionId: string; assets: Asset[] }) {
  const m = useMessages()
  const [requested, setRequested] = useState(false)
  const result = useQuery({ ...libraryQuery("suggestFrameType", sessionId), enabled: requested })
  const names = new Map(assets.map((a) => [a.id, fileName(a.relativePath.display)]))
  const rows = result.data?.frames ?? []
  const nameOf = (row: FrameSuggestionRow) => names.get(row.assetId) ?? row.assetId
  // A read: it runs the pass again when asked again, and writes nothing.
  const suggest: Action = {
    id: "suggest-frame-types",
    label: m.frame_suggest_action(),
    run: () => {
      if (requested) void result.refetch()
      else setRequested(true)
    },
  }
  const columns: Column<FrameSuggestionRow>[] = [
    { id: "file", header: m.session_column_file(), rowHeader: true, truncate: true, sortValue: nameOf, cell: nameOf },
    {
      id: "imagetyp",
      header: m.frame_suggest_imagetyp(),
      sortValue: (r) => recordedText(m, r.imagetyp),
      cell: (r) => (
        <>
          {recordedText(m, r.imagetyp)}{" "}
          {r.suggestion.kind === "suggested" && r.suggestion.disagreesWithImagetyp ? <StatusBadge kind="association" value="needs-review" label={m.frame_suggest_disagrees()} /> : null}
        </>
      ),
    },
    {
      id: "suggested",
      header: m.status_suggested(),
      sortValue: (r) => (r.suggestion.kind === "suggested" ? suggestedText(m, r.suggestion.candidates, r.suggestion.masterOrProcessed) : m.status_not_measured()),
      cell: (r) => (r.suggestion.kind === "suggested" ? suggestedText(m, r.suggestion.candidates, r.suggestion.masterOrProcessed) : m.status_not_measured()),
    },
    {
      id: "confidence",
      header: m.frame_suggest_confidence(),
      sortValue: (r) => (r.suggestion.kind === "suggested" ? ["low", "medium", "high"].indexOf(r.suggestion.confidence) : null),
      cell: (r) => (r.suggestion.kind === "suggested" ? confidenceLabel(m, r.suggestion.confidence) : "–"),
    },
    { id: "reason", header: m.frame_suggest_reason(), truncate: true, static: true, cell: (r) => r.suggestion.reason },
  ]
  return (
    <Section
      title={m.frame_suggest_title()}
      actions={<ActionBar actions={[suggest]} />}
    >
      {requested ? (
        // Bounded, so a long list scrolls here and leaves the review workspace below it reachable.
        <ScrollRegion label={m.frame_suggest_title()}>
        <BoxTable
          label={m.frame_suggest_title()}
          rows={rows}
          columns={columns}
          getRowId={(r) => r.assetId}
          loading={result.isPending}
          error={result.error ? { message: readError(m, result.error), onRetry: () => void result.refetch() } : undefined}
          empty={m.review_empty_none()}
        />
        </ScrollRegion>
      ) : null}
    </Section>
  )
}
