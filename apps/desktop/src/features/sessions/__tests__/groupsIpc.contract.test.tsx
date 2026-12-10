// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Spec 062 US2: the group store sends the generated binding's full request,
 * with the `page` field Rust requires, and a page in Rust's wire shape (string `watermark`,
 * `ContainmentRef` containment refs) reads through the store unchanged.
 */
import { describe, it, expect, afterEach } from 'vitest';
import { renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';

import { setInvokeOverride } from '@/api/ipc';
import {
  useMosaicEdges,
  useMosaicObjectEvidence,
  usePanelGroupList,
} from '../useGroupsStore';

afterEach(() => setInvokeOverride(null));

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const MOSAIC = '01900000-0000-7000-8000-000000000001';
const REVISION = '01900000-0000-7000-8000-000000000002';
const PAGE = { cursor: null, limit: 100 };

/** `Page<MosaicObjectEvidenceItem>` as serde serializes it in Rust. */
const rustObjectPage = {
  items: [
    {
      canonicalObjectId: '01900000-0000-7000-8000-000000000003',
      panelContainmentRefs: [
        {
          entityType: 'panel_group_revision',
          entityId: '2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e04',
        },
      ],
      sessionContainmentRefs: [
        {
          entityType: 'session',
          entityId: '2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e05',
        },
      ],
      coverageState: 'full',
    },
  ],
  watermark: '42',
};

function record(): Array<{ cmd: string; args: unknown }> {
  const calls: Array<{ cmd: string; args: unknown }> = [];
  setInvokeOverride((cmd, args) => {
    calls.push({ cmd, args });
    return Promise.resolve(
      cmd === 'mosaic_object_evidence_list'
        ? rustObjectPage
        : { items: [], watermark: '42' },
    );
  });
  return calls;
}

describe('spec 062 group store requests', () => {
  it('panel list defaults activeOnly to true when omitted', async () => {
    const calls = record();
    const { result } = renderHook(() => usePanelGroupList(), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(calls[0]).toEqual({
      cmd: 'panel_group_list',
      args: {
        request: {
          targetId: null,
          sessionId: null,
          activeOnly: true,
          page: PAGE,
        },
      },
    });
    expect(result.current.data?.watermark).toBe('42');
  });

  it('panel list sends an explicit activeOnly false', async () => {
    const calls = record();
    const { result } = renderHook(
      () => usePanelGroupList({ activeOnly: false }),
      { wrapper },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(calls[0]).toEqual({
      cmd: 'panel_group_list',
      args: {
        request: {
          targetId: null,
          sessionId: null,
          activeOnly: false,
          page: PAGE,
        },
      },
    });
  });

  it('mosaic edge list sends a default page', async () => {
    const calls = record();
    const { result } = renderHook(() => useMosaicEdges(MOSAIC, REVISION), {
      wrapper,
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(calls[0]).toEqual({
      cmd: 'mosaic_edge_list',
      args: { request: { mosaicId: MOSAIC, revisionId: REVISION, page: PAGE } },
    });
  });

  it('object evidence reads Rust ContainmentRef refs and a string watermark', async () => {
    const calls = record();
    const { result } = renderHook(
      () => useMosaicObjectEvidence(MOSAIC, REVISION),
      { wrapper },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(calls[0]?.args).toEqual({
      request: { mosaicId: MOSAIC, revisionId: REVISION, page: PAGE },
    });
    const page = result.current.data;
    expect(page?.watermark).toBe('42');
    expect(page?.items[0]?.panelContainmentRefs[0]?.entityId).toBe(
      '2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e04',
    );
    expect(page?.items[0]?.sessionContainmentRefs[0]?.entityId).toBe(
      '2f1c3b5e-8a4d-4c6f-9b2e-1d3f5a7c9e05',
    );
  });
});
