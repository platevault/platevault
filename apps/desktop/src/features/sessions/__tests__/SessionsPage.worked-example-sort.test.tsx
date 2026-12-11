// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/**
 * Spec 063 SC-004, the sort leg: the five worked sessions (208 lights,
 * 17h20m = 62 400 s) keep their totals when the user sorts the Sessions list.
 *
 * Sorting is client-side, so the Rust worked-example test cannot reach it. This
 * test clicks the real column header on the real SessionsPage, which runs
 * `handleSort` and `compareSessions`. Disable `handleSort` and the five ids do
 * not move, so the order assertion fails. The rows come from the same fixture
 * as `crates/platevault-core/tests/worked_example.rs`; each row carries the
 * frames the Project counts (`included`), so the rendered totals are the
 * worked 208 lights and 62 400 s.
 */

import { fireEvent, render, screen } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import type { InventorySource, InventorySession } from '@/bindings/index';
import fixture from '../../../../../../crates/platevault-core/tests/fixtures/worked_example/sessions.json';

const sourcesState: {
  data: { sources: InventorySource[] } | undefined;
  loading: boolean;
  error: Error | undefined;
} = { data: { sources: [] }, loading: false, error: undefined };

vi.mock('../store', () => ({
  useInventorySources: () => sourcesState,
}));

vi.mock('../SessionDetail', () => ({
  SessionDetail: () => <div data-testid="session-detail-stub" />,
}));

vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => vi.fn(),
  useSearch: () => ({ selected: undefined }),
}));

import { SessionsPage } from '../SessionsPage';

const sessions = fixture.sessions.map(
  (row) =>
    ({
      id: `ses-${row.label}`,
      name: `Session ${row.label}`,
      sourceId: 'src-1',
      frames: row.included,
      type: 'light',
      target: 'NGC 7000',
      filter: row.channel,
      exposure: `${fixture.exposureSeconds}s`,
      camera: 'ASI2600MM',
      gain: '100',
      binning: '1x1',
      setTemp: '-10',
      capturedOn: row.date,
      provenance: null,
      linked: null,
      relativePath: `lights/${row.date}`,
      notes: null,
    }) as unknown as InventorySession,
);

sourcesState.data = {
  sources: [
    {
      id: 'src-1',
      path: 'D:/Astro',
      kind: 'library',
      state: 'connected',
      sessions,
    } as unknown as InventorySource,
  ],
};

/** Row ids in display order, plus the totals the rendered rows add up to. */
function rendered() {
  const rows = screen.getAllByTestId(/^sessions-row-ses-/);
  const ids = rows.map((r) => r.getAttribute('data-testid'));
  const frames = rows.map((r) =>
    Number(r.querySelectorAll('td')[2]?.textContent),
  );
  const lights = frames.reduce((a, b) => a + b, 0);
  return { ids, lights, seconds: lights * fixture.exposureSeconds };
}

describe('SessionsPage worked example: sort keeps the totals (SC-004)', () => {
  it('moves the five rows on a column sort and keeps 208 lights / 62 400 s', () => {
    render(<SessionsPage />);
    const before = rendered();
    expect(before.ids).toHaveLength(5);
    expect(before.lights).toBe(fixture.expected.lights);
    expect(before.seconds).toBe(fixture.expected.integrationSeconds);

    // The Integration header sorts by total integration time, ascending.
    fireEvent.click(screen.getByRole('button', { name: /integration/i }));
    const after = rendered();

    expect(after.ids).toHaveLength(5);
    expect([...after.ids].sort()).toEqual([...before.ids].sort());
    expect(after.ids).not.toEqual(before.ids);
    expect(after.lights).toBe(208);
    expect(after.seconds).toBe(62_400);
  });
});
