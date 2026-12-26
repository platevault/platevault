// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Frame-type suggestion in session intake (spec 053 FR-001, FR-006 to FR-009,
 * FR-012). An opt-in, read-only pass: `suggest_frame_type` measures a sampled
 * read of each frame and returns the proposed type with its confidence and
 * measured reason, the recorded IMAGETYP, and a flag when a strong
 * measurement contradicts it. Asking writes nothing. A frame is re-typed only
 * by the user's Accept (FR-007): one frame, or the preselected ones in a batch
 * (FR-009), recorded by `apply_frame_type_suggestion` with
 * `heuristic_suggestion` provenance (FR-010). A frame that already records a
 * type is never in the batch; its own Accept replaces it on purpose. Decline
 * writes nothing.
 */

import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type Asset_Serialize, type Confidence, type FrameSuggestionRow, type FrameTypeChoice, library, type RecordedImageType, type SuggestedFrameType } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { Section } from "@/components/app/page"
import { ScrollRegion } from "@/components/app/scroll-region"
import { StatusBadge } from "@/components/app/status"
import { nameText } from "@/lib/path-text"
import type { Messages } from "@/lib/i18n"
import { expectedFrom } from "./correct-metadata"
import { readFailureText } from "@/components/app/run-result"
import { homeWrite } from "./queries"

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
function recordedText(m: Messages, recorded: RecordedImageType): string {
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
function suggestedText(m: Messages, candidates: SuggestedFrameType[], masterOrProcessed: boolean): string {
  if (candidates.length > 0) return candidates.map((c) => typeLabel(m, c)).join(" / ")
  return masterOrProcessed ? m.frame_suggest_master() : "–"
}

/** A type the catalog records now: a recognised one, or text it does not recognise. A blank or missing value records none. */
function hasRecordedType(row: FrameSuggestionRow): boolean {
  return row.recorded.kind === "known" || row.recorded.kind === "unrecognised"
}

/** The types the user can accept for a row: its candidates, less the normalised one the frame already records. */
function acceptable(row: FrameSuggestionRow): SuggestedFrameType[] {
  if (row.suggestion.kind !== "suggested") return []
  const recorded = row.recorded.kind === "known" ? row.recorded.frameType : null
  return row.suggestion.candidates.filter((c) => c !== recorded)
}

export function FrameTypeSuggestions({ sessionId, assets, readOnly = false, onApplied }: { sessionId: string; assets: Asset_Serialize[]; readOnly?: boolean; onApplied?: (successorId: string) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const [requested, setRequested] = useState(false)
  const [declined, setDeclined] = useState<ReadonlySet<string>>(new Set())
  const result = useQuery({ ...libraryQuery("suggestFrameType", sessionId), enabled: requested })
  const names = new Map(assets.map((a) => [a.id, nameText(a.relativePath)]))
  const rows = result.data?.frames ?? []
  const nameOf = (row: FrameSuggestionRow) => names.get(row.assetId) ?? row.assetId
  // The explicit write: the library measures the chosen frames again and records what it finds, with this confidence.
  const apply = (choices: FrameTypeChoice[]) =>
    homeWrite(client, async () => {
      const result = await library.applyFrameTypeSuggestion(sessionId, expectedFrom(assets), choices)
      if (result.ok) {
        const successor = result.data.sessions[0]
        if (successor && successor.id !== sessionId) onApplied?.(successor.id)
      }
      return result
    })
  const choiceFor = (row: FrameSuggestionRow, frameType: SuggestedFrameType): FrameTypeChoice => ({ assetId: row.assetId, frameType, replaceRecorded: hasRecordedType(row) })
  // A read-only Review step offers Suggest only: no row or batch Accept.
  const acceptTypes = (row: FrameSuggestionRow) => (readOnly ? [] : acceptable(row))
  // Batch (FR-009): only a high-confidence single type on a frame that records none, and not declined.
  const preselected = rows.flatMap((r) => {
    const [only, ...more] = acceptTypes(r)
    const eligible = r.suggestion.kind === "suggested" && r.suggestion.preselect && !declined.has(r.assetId) && !hasRecordedType(r)
    return only && more.length === 0 && eligible ? [choiceFor(r, only)] : []
  })
  const acceptPreselected: Action = { id: "accept-preselected-frame-types", label: m.frame_suggest_accept_preselected(), run: () => apply(preselected) }
  const decline = (row: FrameSuggestionRow): Action => ({ id: `decline-${row.assetId}`, label: m.frame_suggest_decline(), run: () => setDeclined((prev) => new Set(prev).add(row.assetId)) })
  const rowActions = (row: FrameSuggestionRow): MenuItem[] => {
    const types = acceptTypes(row)
    if (types.length === 0) return []
    const accepts: Action[] = types.map((t) => ({ id: `accept-${row.assetId}-${t}`, label: m.frame_suggest_accept_type({ type: typeLabel(m, t) }), run: () => apply([choiceFor(row, t)]) }))
    return declined.has(row.assetId) ? accepts : [...accepts, decline(row)]
  }
  const primaryRowAction = (row: FrameSuggestionRow): Action | null => {
    const [only, ...more] = acceptTypes(row)
    // A light-or-dark frame has no one-click Accept: the user names the type.
    if (!only || more.length > 0 || declined.has(row.assetId) || (row.suggestion.kind === "suggested" && row.suggestion.candidates.length > 1)) return null
    return { id: `accept-${row.assetId}`, label: m.frame_suggest_accept(), run: () => apply([choiceFor(row, only)]) }
  }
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
      id: "recorded",
      header: m.frame_suggest_recorded(),
      sortValue: (r) => recordedText(m, r.recorded),
      cell: (r) => recordedText(m, r.recorded),
    },
    {
      id: "suggested",
      header: m.status_suggested(),
      sortValue: (r) => (r.suggestion.kind === "suggested" ? suggestedText(m, r.suggestion.candidates, r.suggestion.masterOrProcessed) : m.status_not_measured()),
      cell: (r) => (
        <>
          {r.suggestion.kind === "suggested" ? suggestedText(m, r.suggestion.candidates, r.suggestion.masterOrProcessed) : m.status_not_measured()}
          {declined.has(r.assetId) ? ` · ${m.status_declined()}` : null}
        </>
      ),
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
      actions={<ActionBar actions={preselected.length > 0 ? [acceptPreselected, suggest] : [suggest]} />}
    >
      {requested ? (
        // Bounded, so a long list scrolls here and leaves the review workspace below it reachable.
        <ScrollRegion label={m.frame_suggest_title()}>
        <BoxTable
          label={m.frame_suggest_title()}
          rows={rows}
          columns={columns}
          getRowId={(r) => r.assetId}
          rowLabel={nameOf}
          rowActions={rowActions}
          primaryRowAction={primaryRowAction}
          loading={result.isPending}
          error={result.error ? { message: readFailureText(m, result.error), onRetry: () => void result.refetch() } : undefined}
          empty={m.review_empty_none()}
        />
        </ScrollRegion>
      ) : null}
    </Section>
  )
}
