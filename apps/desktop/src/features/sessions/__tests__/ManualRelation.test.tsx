// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />

/**
 * ManualRelationDialog component tests.
 *
 * Spec 062 contract guards exercised here:
 *  - reviewReason must be non-whitespace (submit gated on trim length > 0)
 *  - new_reviewed_cross_target scope requires ≥ 2 distinct target IDs
 *  - missing evidence codes disclosed via checkboxes
 *
 * Tests:
 * 1. Dialog renders when open=true.
 * 2. Dialog is absent when open=false.
 * 3. Submit button disabled when reason is blank.
 * 4. Submit button enabled when reason is non-empty (same_target scope).
 * 5. Cross-target scope: submit disabled with < 2 IDs.
 * 6. Cross-target scope: submit enabled with ≥ 2 distinct IDs.
 * 7. Missing-evidence checkbox toggles correctly.
 * 8. Calls create mutation on submit with correct reviewReason.
 */

import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { setInvokeOverride } from '@/api/ipc';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ManualRelationDialog } from '../ManualRelationDialog';

// ── Mock the mutation hook ────────────────────────────────────────────────────

const mockMutateAsync = vi
  .fn()
  .mockResolvedValue({ proposal: {}, auditId: 'a1' });
const mockMutation = {
  mutateAsync: mockMutateAsync,
  isPending: false,
};

vi.mock('../useGroupsStore', async (importOriginal) => {
  const original = await importOriginal<typeof import('../useGroupsStore')>();
  return {
    ...original,
    useRelationProposalManualCreate: () => mockMutation,
  };
});

vi.stubEnv('VITE_USE_MOCKS', 'true');

const SOURCE = {
  entityType: 'panel_group',
  entityId: '01900000-0000-7000-8000-000000000011',
  revisionId: '01900000-0000-7000-8000-000000000012',
  revisionNumber: 1,
};
const SUBJECT = '01900000-0000-7000-8000-000000000013';
const MISSING = [
  'footprint.unavailable',
  'orientation.unavailable',
  'parity.unknown',
  'geometry.unresolved',
];

/** Acknowledge every missing measurement the dialog cannot supply. */
function acknowledgeMissingEvidence() {
  for (const code of MISSING) {
    fireEvent.click(screen.getByTestId(`missing-evidence-${code}`));
  }
}

const TARGET_A = '01900000-0000-7000-8000-000000000021';
const TARGET_B = '01900000-0000-7000-8000-000000000022';

function type(testIdOrId: string, value: string) {
  const el =
    screen.queryByTestId(testIdOrId) ?? document.getElementById(testIdOrId);
  if (!el) throw new Error(`no field ${testIdOrId}`);
  fireEvent.change(el, { target: { value } });
}

function chooseScope(kind: string) {
  const radio = screen
    .getAllByRole('radio')
    .find((r) => (r as HTMLInputElement).value === kind);
  if (!radio) throw new Error(`no scope ${kind}`);
  fireEvent.click(radio);
}

/** A complete, valid form for the default same-target scope. */
function fillValid() {
  type('manual-relation-reason', 'These sessions cover the same panel.');
  type('target-id', TARGET_A);
  acknowledgeMissingEvidence();
}

async function stillDisabled() {
  await new Promise((r) => setTimeout(r, 50));
  expect(screen.getByTestId('manual-relation-submit')).toBeDisabled();
}

async function submitEnabled() {
  await vi.waitFor(() =>
    expect(screen.getByTestId('manual-relation-submit')).not.toBeDisabled(),
  );
}

function renderDialog(
  props: Partial<React.ComponentProps<typeof ManualRelationDialog>> = {},
) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <ManualRelationDialog
        open={true}
        onClose={vi.fn()}
        sourceRevisionRefs={[SOURCE]}
        defaultSubjectIds={[SUBJECT]}
        {...props}
      />
    </QueryClientProvider>,
  );
}

describe('ManualRelationDialog', () => {
  // The dialog reads the accepted settings revision before it can submit.
  beforeEach(() => {
    setInvokeOverride(() => Promise.resolve({ revision: 1 }));
  });
  afterEach(() => setInvokeOverride(null));

  it('1. renders when open=true', () => {
    renderDialog();
    expect(screen.getByTestId('manual-relation-dialog')).toBeInTheDocument();
  });

  it('2. not rendered when open=false', () => {
    renderDialog({ open: false });
    expect(
      screen.queryByTestId('manual-relation-dialog'),
    ).not.toBeInTheDocument();
  });

  it('3. submit button disabled when reason is blank', () => {
    renderDialog();
    const btn = screen.getByTestId('manual-relation-submit');
    expect(btn).toBeDisabled();
  });

  it('4. submit button enabled when reason has non-whitespace text', async () => {
    renderDialog();
    fillValid();
    await submitEnabled();
  });
  it('4a. submit stays disabled while the scope ID is blank or not a UUIDv7', async () => {
    renderDialog();
    type('manual-relation-reason', 'A reason.');
    acknowledgeMissingEvidence();
    await stillDisabled();
    type('target-id', 'target-1');
    await stillDisabled();
    chooseScope('existing_cross_target');
    type('target-id', '');
    await stillDisabled();
    type('target-id', TARGET_A);
    await submitEnabled();
  });
  it('4b. submit stays disabled without source revisions, subjects or every missing-evidence code', async () => {
    const { unmount } = renderDialog({ sourceRevisionRefs: [] });
    fireEvent.change(screen.getByTestId('manual-relation-reason'), {
      target: { value: 'A reason.' },
    });
    acknowledgeMissingEvidence();
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.getByTestId('manual-relation-submit')).toBeDisabled();
    unmount();
    renderDialog({ defaultSubjectIds: [] });
    fireEvent.change(screen.getByTestId('manual-relation-reason'), {
      target: { value: 'A reason.' },
    });
    acknowledgeMissingEvidence();
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.getByTestId('manual-relation-submit')).toBeDisabled();
    cleanup();
    renderDialog();
    fireEvent.change(screen.getByTestId('manual-relation-reason'), {
      target: { value: 'A reason.' },
    });
    fireEvent.click(screen.getByTestId('missing-evidence-parity.unknown'));
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.getByTestId('manual-relation-submit')).toBeDisabled();
  });

  it('5. submit disabled with fewer than 2 distinct cross-target IDs', () => {
    renderDialog();
    // Switch to new_reviewed_cross_target scope
    const radios = screen.getAllByRole('radio');
    const newCrossRadio = radios.find(
      (r) => (r as HTMLInputElement).value === 'new_reviewed_cross_target',
    ) as HTMLInputElement;
    fireEvent.click(newCrossRadio);

    // Enter reason
    const textarea = screen.getByTestId('manual-relation-reason');
    fireEvent.change(textarea, { target: { value: 'Valid reason.' } });

    // Enter only one target ID
    const idsInput = screen.getByTestId('cross-target-ids-input');
    fireEvent.change(idsInput, { target: { value: 'target-1' } });

    const btn = screen.getByTestId('manual-relation-submit');
    expect(btn).toBeDisabled();
  });

  it('6. a new cross-target scope needs two UUIDv7 target IDs and a purpose', async () => {
    renderDialog();
    chooseScope('new_reviewed_cross_target');
    type('manual-relation-reason', 'Valid reason.');
    acknowledgeMissingEvidence();
    type('cross-target-ids-input', `${TARGET_A}\n${TARGET_B}`);
    await stillDisabled();
    type('cross-target-purpose', '   ');
    await stillDisabled();
    type('cross-target-ids-input', `${TARGET_A}\ntarget-2`);
    type('cross-target-purpose', 'Pair');
    await stillDisabled();
    type('cross-target-ids-input', `${TARGET_A}\n${TARGET_B}`);
    await submitEnabled();
  });

  it('7. missing-evidence checkbox toggles correctly', () => {
    renderDialog();
    const checkbox = screen.getByTestId(
      'missing-evidence-footprint.unavailable',
    );
    expect(checkbox).not.toBeChecked();
    fireEvent.click(checkbox);
    expect(checkbox).toBeChecked();
    fireEvent.click(checkbox);
    expect(checkbox).not.toBeChecked();
  });

  it('8. calls mutateAsync with the typed review reason on submit', async () => {
    const onClose = vi.fn();
    renderDialog({ onClose });

    fillValid();
    type('manual-relation-reason', 'Intentional cross-panel observation.');
    await submitEnabled();
    const submitBtn = screen.getByTestId('manual-relation-submit');
    fireEvent.click(submitBtn);

    // Give the async handler a tick
    await vi.waitFor(() => {
      expect(mockMutateAsync).toHaveBeenCalledWith(
        expect.objectContaining({
          reviewReason: 'Intentional cross-panel observation.',
        }),
      );
    });
  });

  it('9. shows labels and values only: no helper text or placeholders', () => {
    const { container } = renderDialog();
    chooseScope('new_reviewed_cross_target');
    const hints = [
      ...container.ownerDocument.querySelectorAll('.pv-field-hint'),
    ];
    // The target count is a value, not guidance.
    expect(hints.map((h) => h.textContent)).toEqual(['0 target IDs']);
    for (const el of container.ownerDocument.querySelectorAll(
      'input, textarea',
    )) {
      expect(el.getAttribute('placeholder')).toBeNull();
    }
  });
});
