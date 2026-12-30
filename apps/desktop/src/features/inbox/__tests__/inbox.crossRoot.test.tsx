// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/**
 * spec 039 — cross-root Inbox list tests.
 *
 * 1. InboxList renders items from ≥2 roots (SC-001 / FR-002).
 * 2. Empty list (server filtered all confirmed out) renders nothing (FR-003).
 * 3. useInboxList fetches and returns data; refresh triggers re-fetch (FR-001).
 * 4. useInboxRescan calls inboxScanFolder once per unique root (FR-005).
 */

import { render, screen, waitFor, act } from '@testing-library/react';
import { renderHook } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';

function makeWrapper() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  return { queryClient, wrapper };
}
import { InboxList } from '../InboxList';
import type { InboxListItem, InboxListResponse } from '@/bindings/index';

// ── sync mock registered at module level (required by vitest hoisting) ────────

vi.mock('@/bindings/index', () => ({
  commands: {
    inboxList: vi.fn(),
    inboxScanFolder: vi.fn(),
    inboxClassify: vi.fn(),
    inboxConfirm: vi.fn(),
    inboxReclassify: vi.fn(),
  },
}));

// ── fixtures ──────────────────────────────────────────────────────────────────

const itemRoot1a: InboxListItem = {
  inboxItemId: 'item-r1-a',
  groupId: 'item-r1-a',
  groupKey: '',
  needsReview: false,
  rootId: 'root-001',
  rootAbsolutePath: '/astro/raw',
  relativePath: '2025-10-10/NGC7000',
  fileCount: 18,
  lane: 'fits',
  format: 'fits',
  state: 'classified',
  contentSignature: 'sig-a',
  organizationState: 'organized',
  isMaster: false,
  masterFrameType: null,
  masterFilter: null,
  masterExposureS: null,
};

const itemRoot1b: InboxListItem = {
  inboxItemId: 'item-r1-b',
  groupId: 'item-r1-b',
  groupKey: '',
  needsReview: false,
  rootId: 'root-001',
  rootAbsolutePath: '/astro/raw',
  relativePath: '2025-10-10/darks',
  fileCount: 50,
  lane: 'fits',
  format: 'fits',
  state: 'pending_classification',
  contentSignature: 'sig-b',
  organizationState: 'organized',
  isMaster: false,
  masterFrameType: null,
  masterFilter: null,
  masterExposureS: null,
};

const itemRoot2a: InboxListItem = {
  inboxItemId: 'item-r2-a',
  groupId: 'item-r2-a',
  groupKey: '',
  needsReview: false,
  rootId: 'root-002',
  rootAbsolutePath: '/astro/inbox',
  relativePath: '2025-11-01/Jupiter',
  fileCount: 3,
  lane: 'video',
  format: 'video',
  state: 'pending_classification',
  contentSignature: 'sig-c',
  organizationState: 'unorganized',
  isMaster: false,
  masterFrameType: null,
  masterFilter: null,
  masterExposureS: null,
};

const multiRootResponse: InboxListResponse = {
  items: [itemRoot1a, itemRoot1b, itemRoot2a],
  sourceGroups: [],
  capped: false,
  limit: 500,
};

// ── T039-1: InboxList renders items from ≥2 roots ────────────────────────────

describe('T039-1: InboxList cross-root rendering (SC-001)', () => {
  it('shows items from both roots', () => {
    render(
      <InboxList
        items={multiRootResponse.items}
        selectedId={null}
        onSelect={vi.fn()}
        filterType="all"
        onFilterTypeChange={vi.fn()}
      />,
    );
    expect(screen.getByText('2025-10-10/NGC7000')).toBeInTheDocument();
    expect(screen.getByText('2025-10-10/darks')).toBeInTheDocument();
    expect(screen.getByText('2025-11-01/Jupiter')).toBeInTheDocument();
  });

  // The former "items span two distinct root ids" test only checked
  // `Set(multiRootResponse.items.map(i => i.rootId)).size === 2` — a
  // property of the fixture literal above, not of InboxList. It couldn't
  // fail unless the fixture itself changed, and the test above already
  // renders InboxList with this exact fixture. No production logic in
  // InboxList currently branches on `rootId` distinctness for rows that
  // carry a `relativePath` (see `detectionLabel` in InboxList.tsx, which
  // only falls back to the root's basename when `relativePath` is empty),
  // so there's no additional real behavior here to assert against.
});

// ── T039-2: empty list ────────────────────────────────────────────────────────

describe('T039-2: confirmed items absent — empty list (FR-003)', () => {
  it('renders no inbox-item elements when the server returns an empty list', () => {
    render(
      <InboxList
        items={[]}
        selectedId={null}
        onSelect={vi.fn()}
        filterType="all"
        onFilterTypeChange={vi.fn()}
      />,
    );
    expect(screen.queryByTestId(/^inbox-item-/)).not.toBeInTheDocument();
  });
});

// ── T039-3: useInboxList hook ─────────────────────────────────────────────────

describe('T039-3: useInboxList hook (FR-001)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('returns items after loading', async () => {
    const { commands } = await import('@/bindings/index');
    (commands.inboxList as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: 'ok',
      data: multiRootResponse,
    });

    const { useInboxList } = await import('../store');
    const { wrapper } = makeWrapper();
    const { result } = renderHook(() => useInboxList(), { wrapper });

    await waitFor(() => expect(result.current.loading).toBe(false));

    expect(result.current.data?.items).toHaveLength(3);
    expect(result.current.error).toBeNull();
  });

  it('refresh triggers a re-fetch', async () => {
    const { commands } = await import('@/bindings/index');
    const mockFn = commands.inboxList as ReturnType<typeof vi.fn>;
    mockFn.mockResolvedValue({ status: 'ok', data: multiRootResponse });

    const { useInboxList } = await import('../store');
    const { wrapper } = makeWrapper();
    const { result } = renderHook(() => useInboxList(), { wrapper });

    await waitFor(() => expect(result.current.loading).toBe(false));

    const callsBefore = mockFn.mock.calls.length;
    act(() => result.current.refresh());
    await waitFor(() => expect(result.current.loading).toBe(false));

    expect(mockFn.mock.calls.length).toBeGreaterThan(callsBefore);
  });
});

// ── T039-4: useInboxRescan ────────────────────────────────────────────────────

describe('T039-4: useInboxRescan (FR-005)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('calls inboxScanFolder once per unique root', async () => {
    const { commands } = await import('@/bindings/index');
    (commands.inboxScanFolder as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: 'ok',
      data: { rootId: 'root-001', items: [] },
    });

    const { useInboxRescan } = await import('../store');
    const roots = [
      { rootId: 'root-001', rootAbsolutePath: '/astro/raw' },
      { rootId: 'root-002', rootAbsolutePath: '/astro/inbox' },
    ];
    const onComplete = vi.fn();
    const { result } = renderHook(() => useInboxRescan(roots, onComplete));

    await act(async () => {
      await result.current.rescan();
    });

    expect(
      (commands.inboxScanFolder as ReturnType<typeof vi.fn>).mock.calls.length,
    ).toBe(2);
    expect(onComplete).toHaveBeenCalledOnce();
  });

  it('calls onComplete even when a root errors (offline root graceful failure)', async () => {
    const { commands } = await import('@/bindings/index');
    (commands.inboxScanFolder as ReturnType<typeof vi.fn>).mockRejectedValue(
      new Error('root offline'),
    );

    const { useInboxRescan } = await import('../store');
    const roots = [{ rootId: 'root-001', rootAbsolutePath: '/astro/raw' }];
    const onComplete = vi.fn();
    const { result } = renderHook(() => useInboxRescan(roots, onComplete));

    await act(async () => {
      await result.current.rescan();
    });

    expect(onComplete).toHaveBeenCalledOnce();
  });
});

describe('activeRescanRoots (bd astro_plan-kzjbe)', () => {
  it('targets active roots of every category, skips inactive', async () => {
    const { activeRescanRoots } = await import('../store');
    expect(
      activeRescanRoots([
        { id: 'a', path: '/inbox', active: true },
        { id: 'b', path: '/raw', active: true },
        { id: 'c', path: '/gone', active: false },
      ]),
    ).toEqual([
      { rootId: 'a', rootAbsolutePath: '/inbox' },
      { rootId: 'b', rootAbsolutePath: '/raw' },
    ]);
  });
});

// ── mergeRescanRoots (bugfix: registered root with zero items) ─────────────────

describe('mergeRescanRoots (FR-005 — registered root with no items)', () => {
  it('includes a registered root that has no items yet', async () => {
    const { mergeRescanRoots } = await import('../store');

    const registeredRoots = [
      { rootId: 'root-empty', rootAbsolutePath: '/astro/new-root' },
    ];
    const itemRoots: Array<{ rootId: string; rootAbsolutePath: string }> = [];

    expect(mergeRescanRoots(registeredRoots, itemRoots)).toEqual([
      { rootId: 'root-empty', rootAbsolutePath: '/astro/new-root' },
    ]);
  });

  it('dedupes by rootId, preferring the registered-root entry', async () => {
    const { mergeRescanRoots } = await import('../store');

    const registeredRoots = [
      { rootId: 'root-001', rootAbsolutePath: '/astro/raw' },
    ];
    const itemRoots = [
      { rootId: 'root-001', rootAbsolutePath: '/astro/raw' },
      { rootId: 'root-002', rootAbsolutePath: '/astro/legacy' },
    ];

    expect(mergeRescanRoots(registeredRoots, itemRoots)).toEqual([
      { rootId: 'root-001', rootAbsolutePath: '/astro/raw' },
      { rootId: 'root-002', rootAbsolutePath: '/astro/legacy' },
    ]);
  });

  it('returns an empty list when nothing is registered and no items exist', async () => {
    const { mergeRescanRoots } = await import('../store');

    expect(mergeRescanRoots([], [])).toEqual([]);
  });
});
