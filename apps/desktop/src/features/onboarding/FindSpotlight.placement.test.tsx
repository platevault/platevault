// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, render } from '@testing-library/react';
import type { OnboardingItemDto } from '@/bindings/index';
import { FindSpotlight, toggleFind, clearFind } from './FindSpotlight';
import type { OnboardingStep } from './joyrideAdapter';

let pathname = '/sessions';
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => vi.fn(),
  useRouterState: ({ select }: { select: (s: unknown) => unknown }) =>
    select({ location: { pathname } }),
}));
vi.mock('@tanstack/react-query', () => ({ useQueryClient: () => ({}) }));
vi.mock('@/features/sessions/store', () => ({
  fetchFirstSessionId: () => Promise.resolve('session-1'),
}));

const sides: (string | undefined)[] = [];
vi.mock('./joyrideAdapter', () => ({
  OnboardingJoyride: ({ steps }: { steps: OnboardingStep[] }) => {
    sides.push(steps[0]?.placement);
    return null;
  },
}));

const ITEM: OnboardingItemDto = {
  itemId: 'sessions.add_note',
  page: 'sessions',
  state: 'unchecked',
  at: '2026-01-01T00:00:00Z',
  source: 'seed',
  prerequisite: null,
  hasAutoTick: false,
};

beforeEach(() => {
  vi.useFakeTimers();
  sides.length = 0;
  pathname = '/sessions/session-1';
});
afterEach(() => {
  clearFind();
  document.body.innerHTML = '';
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe.each([
  ['1280x800', 800, 'top'],
  ['1024x720', 720, 'top'],
])('find spotlight placement at %s, anchor near the bottom', (_n, vh, side) => {
  it('renders only on the final side, on every render', async () => {
    Object.defineProperty(window, 'innerHeight', {
      value: vh,
      configurable: true,
    });
    const anchor = document.createElement('div');
    anchor.setAttribute('data-guide-anchor', 'sessions.note-field');
    anchor.getBoundingClientRect = () =>
      ({ top: vh - 80, bottom: vh - 40, left: 0, right: 0 }) as DOMRect;
    document.body.append(anchor);

    toggleFind(ITEM);
    const { rerender } = render(<FindSpotlight />);
    for (let i = 0; i < 5; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
        rerender(<FindSpotlight />);
      });
    }
    expect(sides.length).toBeGreaterThan(0);
    expect(new Set(sides)).toEqual(new Set([side]));
  });
});
