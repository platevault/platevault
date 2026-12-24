// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Static mock fixture data for Project and ProjectDetail
// Matches design V3 mock data.

import type { ProjectSummaryDto, ProjectDetailDto } from '@/bindings/index';

// ─── Helpers ────────────────────────────────────────────────────────────────

// ─── Design V3 flat fixture shape ───────────────────────────────────────────

// ─── Project List ───────────────────────────────────────────────────────────

// ─── Target names for list display ──────────────────────────────────────────

// ─── Project Detail — NGC 7000 HOO (processing) ────────────────────────────

// ── Spec 008 real-command fixtures (ProjectSummaryDto / ProjectDetailDto) ─────

export const mockProjectSummaries: ProjectSummaryDto[] = [
  {
    id: 'proj-001',
    name: 'NGC 7000 Narrowband',
    tool: 'PixInsight',
    lifecycle: 'processing',
    path: 'projects/NGC7000_NB',
    notes: 'SHO palette, Ha dominant',
    channelDrift: false,
    sourceCount: 3,
    createdAt: '2026-05-01T10:00:00Z',
    updatedAt: '2026-05-20T22:15:00Z',
  },
  {
    id: 'proj-002',
    name: 'M31 LRGB',
    tool: 'PixInsight',
    lifecycle: 'ready',
    path: 'projects/M31_LRGB',
    channelDrift: false,
    sourceCount: 1,
    createdAt: '2026-05-10T08:00:00Z',
    updatedAt: '2026-05-19T20:00:00Z',
  },
  {
    id: 'proj-003',
    name: 'IC 1396 SHO',
    tool: 'Siril',
    lifecycle: 'setup_incomplete',
    path: 'projects/IC1396_SHO',
    channelDrift: false,
    sourceCount: 0,
    createdAt: '2026-05-15T12:00:00Z',
    updatedAt: '2026-05-18T18:00:00Z',
  },
  // Lifecycle-diverse fixtures (Journey 5 full state machine): one project per
  // remaining lifecycle state so each state's footer transitions — including
  // the plan-gated edges (completed → archived, ready → prepared, etc.) — can
  // be exercised through the real UI. `projects.get` (mocks.ts →
  // mockProjectDetailFor) resolves each to a detail carrying its lifecycle.
  {
    id: 'proj-004',
    name: 'Rosette Nebula HOO',
    tool: 'PixInsight',
    lifecycle: 'completed',
    path: 'projects/Rosette_HOO',
    notes: 'Final accepted; delivered.',
    channelDrift: false,
    sourceCount: 3,
    createdAt: '2026-04-01T10:00:00Z',
    updatedAt: '2026-05-01T10:00:00Z',
  },
  {
    id: 'proj-005',
    name: 'Heart Nebula SHO',
    tool: 'PixInsight',
    lifecycle: 'prepared',
    path: 'projects/Heart_SHO',
    channelDrift: false,
    sourceCount: 2,
    createdAt: '2026-04-05T10:00:00Z',
    updatedAt: '2026-05-02T10:00:00Z',
  },
  {
    id: 'proj-006',
    name: 'Veil Nebula (legacy)',
    tool: 'PixInsight',
    lifecycle: 'archived',
    path: 'projects/Veil_2023',
    channelDrift: false,
    sourceCount: 2,
    createdAt: '2023-04-05T10:00:00Z',
    updatedAt: '2023-06-02T10:00:00Z',
  },
  {
    id: 'proj-007',
    name: 'Cave Nebula attempt',
    tool: 'Siril',
    lifecycle: 'blocked',
    path: 'projects/Cave_attempt',
    channelDrift: false,
    sourceCount: 1,
    createdAt: '2026-05-05T10:00:00Z',
    updatedAt: '2026-05-06T10:00:00Z',
  },
];

const mockProjectDetail008: ProjectDetailDto = {
  id: 'proj-001',
  name: 'NGC 7000 Narrowband',
  tool: 'PixInsight',
  lifecycle: 'processing',
  path: 'projects/NGC7000_NB',
  notes: 'SHO palette, Ha dominant',
  channelDrift: { hasNewSources: false, suggestedAction: 'dismiss' },
  sources: [
    {
      inventoryId: 'inv-001',
      name: 'NGC 7000 Ha 2024-11',
      frames: 54,
      filter: 'Ha',
      exposure: '120s',
      linkedAt: '2026-05-01T10:05:00Z',
    },
    {
      inventoryId: 'inv-002',
      name: 'NGC 7000 OIII 2024-11',
      frames: 38,
      filter: 'OIII',
      exposure: '120s',
      linkedAt: '2026-05-01T10:06:00Z',
    },
  ],
  channels: [
    // subFrames/totalIntegrationS mirror the sources above (54 * 120s, 38 * 120s) —
    // server-aggregated fields (P7), no longer derived client-side.
    {
      label: 'Ha',
      source: 'inferred',
      addedAt: '2026-05-01T10:05:00Z',
      subFrames: 54,
      totalIntegrationS: 6480,
    },
    {
      label: 'OIII',
      source: 'inferred',
      addedAt: '2026-05-01T10:06:00Z',
      subFrames: 38,
      totalIntegrationS: 4560,
    },
  ],
  createdAt: '2026-05-01T10:00:00Z',
  updatedAt: '2026-05-20T22:15:00Z',
};

/**
 * Resolve the `projects.get` detail for a given project id (mock mode).
 *
 * proj-001 keeps the canonical {@link mockProjectDetail008} body (existing
 * specs depend on its sources/channels/cleanup wiring). Every other summary
 * gets a detail with the SAME operational body but its own identity +
 * lifecycle, so the UI reflects the requested project's real state. Blocked
 * projects additionally carry a typed blocked reason (FR-020).
 */
export function mockProjectDetailFor(id: string): ProjectDetailDto {
  const summary = mockProjectSummaries.find((p) => p.id === id);
  if (!summary || id === 'proj-001') return mockProjectDetail008;
  const base: ProjectDetailDto = {
    ...mockProjectDetail008,
    id: summary.id,
    name: summary.name,
    tool: summary.tool,
    lifecycle: summary.lifecycle,
    path: summary.path,
    notes: summary.notes ?? null,
  };
  if (summary.lifecycle === 'blocked') {
    return {
      ...base,
      blockedReasonKind: 'calibration_unmatched',
      blockedReasonNote: 'Missing calibration masters for SII filter',
    };
  }
  return base;
}
