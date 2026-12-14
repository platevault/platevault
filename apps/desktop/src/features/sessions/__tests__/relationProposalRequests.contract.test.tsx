// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
/**
 * Spec 062 US2: the desktop's proposal list, manual create and accept calls
 * send the requests the Rust commands decode. Each request the client sends is
 * compared with `__fixtures__/relationProposalRequests.json`, which the Rust
 * test `desktop_request_shapes` decodes into the contract types, so a client
 * that drops `page`, sends an evidence ID as a digest, or sends no source
 * revisions fails here and in Rust.
 */
import { describe, it, expect, afterEach, vi } from 'vitest';
import {
  render,
  renderHook,
  screen,
  fireEvent,
  waitFor,
} from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { setInvokeOverride } from '@/api/ipc';
import fixtures from '../__fixtures__/relationProposalRequests.json';
import { ManualRelationDialog } from '../ManualRelationDialog';
import { RelationProposalDetail } from '../RelationProposalDetail';
import { useRelationProposals } from '../useGroupsStore';

vi.mock('@/lib/uuidV7', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/lib/uuidV7')>();
  const ids = [
    '01900000-0000-7000-8000-000000000031',
    '01900000-0000-7000-8000-000000000032',
  ];
  let next = 0;
  return { ...original, uuidV7: () => ids[next++ % ids.length] };
});

afterEach(() => {
  setInvokeOverride(null);
  vi.restoreAllMocks();
});

function client() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function wrapper({ children }: { children: ReactNode }) {
  return (
    <QueryClientProvider client={client()}>{children}</QueryClientProvider>
  );
}

type Call = { cmd: string; args: Record<string, unknown> | undefined };

function record(respond: (cmd: string) => unknown): Call[] {
  const calls: Call[] = [];
  setInvokeOverride((cmd, args) => {
    calls.push({ cmd, args });
    return Promise.resolve(respond(cmd));
  });
  return calls;
}

const PROPOSAL = {
  proposalId: fixtures.accept.proposalId,
  proposalRevision: fixtures.accept.expectedProposalRevision,
  kind: 'manual_relation',
  state: 'pending',
  sourceRevisionCount: 1,
  subjectCount: 1,
  proposedMembershipCount: 1,
  proposedEdgeCount: 0,
  proposedLineageCount: 0,
  evidence: {
    ...fixtures.manualCreate.evidence,
    evidenceId: '01900000-0000-7000-8000-0000000000aa',
  },
  matchingSettingsRevision: 1,
  basisFingerprint:
    'sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210',
  sourceRevisionSetDigest: fixtures.accept.expectedSourceRevisionSetDigest,
  createdAt: '2026-12-14T00:00:00Z',
  createdBy: '01900000-0000-7000-8000-000000000001',
};

describe('relation proposal requests match the Rust contract', () => {
  it('list sends the page Rust requires, with and without filters', async () => {
    const calls = record(() => ({ items: [], watermark: '1' }));
    const first = renderHook(() => useRelationProposals(), { wrapper });
    await waitFor(() => expect(first.result.current.isSuccess).toBe(true));
    expect(calls[0]).toEqual({
      cmd: 'relation_proposal_list',
      args: { request: fixtures.list.default },
    });
    const second = renderHook(
      () =>
        useRelationProposals({
          state: 'pending',
          kind: 'manual_relation',
          targetId: fixtures.list.filtered.targetId,
        }),
      { wrapper },
    );
    await waitFor(() => expect(second.result.current.isSuccess).toBe(true));
    expect(calls[1]).toEqual({
      cmd: 'relation_proposal_list',
      args: { request: fixtures.list.filtered },
    });
  });

  it('the manual dialog sends source revisions, acknowledged evidence codes and UUIDv7 IDs', async () => {
    const calls = record((cmd) =>
      cmd === 'matching_settings_get'
        ? { revision: fixtures.manualCreate.expectedMatchingSettingsRevision }
        : {
            proposal: PROPOSAL,
            auditId: '01900000-0000-7000-8000-0000000000bb',
          },
    );
    render(
      <QueryClientProvider client={client()}>
        <ManualRelationDialog
          open
          onClose={vi.fn()}
          sourceRevisionRefs={fixtures.manualCreate.sourceRevisionRefs}
          defaultSubjectIds={fixtures.manualCreate.subjectRefs.map(
            (s) => s.entityId,
          )}
        />
      </QueryClientProvider>,
    );
    fireEvent.change(screen.getByTestId('manual-relation-reason'), {
      target: { value: fixtures.manualCreate.reviewReason },
    });
    const target = document.getElementById('target-id');
    if (!target) throw new Error('target input missing');
    fireEvent.change(target, {
      target: { value: fixtures.manualCreate.targetScope.canonicalTargetId },
    });
    for (const code of fixtures.manualCreate.evidence.missingEvidenceCodes) {
      fireEvent.click(screen.getByTestId(`missing-evidence-${code}`));
    }
    await waitFor(() =>
      expect(screen.getByTestId('manual-relation-submit')).not.toBeDisabled(),
    );
    fireEvent.click(screen.getByTestId('manual-relation-submit'));
    await waitFor(() =>
      expect(
        calls.some((c) => c.cmd === 'relation_proposal_manual_create'),
      ).toBe(true),
    );
    const create = calls.find(
      (c) => c.cmd === 'relation_proposal_manual_create',
    );
    expect(create?.args).toEqual({ request: fixtures.manualCreate });
  });

  it('accept sends the proposal digest, not the evidence ID', async () => {
    vi.spyOn(crypto, 'randomUUID').mockReturnValue(
      fixtures.accept.mutationContext
        .commandId as `${string}-${string}-${string}-${string}-${string}`,
    );
    const calls = record((cmd) =>
      cmd === 'relation_proposal_query'
        ? PROPOSAL
        : { proposal: PROPOSAL, decisionSnapshotId: PROPOSAL.proposalId },
    );
    render(
      <QueryClientProvider client={client()}>
        <RelationProposalDetail proposalId={PROPOSAL.proposalId} />
      </QueryClientProvider>,
    );
    fireEvent.click(await screen.findByTestId('proposal-accept-btn'));
    fireEvent.click(await screen.findByTestId('proposal-accept-confirm-btn'));
    await waitFor(() =>
      expect(calls.some((c) => c.cmd === 'relation_proposal_accept')).toBe(
        true,
      ),
    );
    const accept = calls.find((c) => c.cmd === 'relation_proposal_accept');
    expect(accept?.args).toEqual({ request: fixtures.accept });
  });
});
