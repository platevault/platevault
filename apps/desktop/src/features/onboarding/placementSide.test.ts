// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { describe, it, expect, vi } from 'vitest';
import { pickVerticalSide, settleIntoView } from './placementSide';

describe('pickVerticalSide', () => {
  const cases: [string, { top: number; bottom: number }, number, string][] = [
    ['room below', { top: 100, bottom: 140 }, 800, 'bottom'],
    ['anchor at the bottom edge', { top: 740, bottom: 780 }, 800, 'top'],
    ['no side fits, more room below', { top: 200, bottom: 300 }, 500, 'bottom'],
    ['no side fits, more room above', { top: 300, bottom: 400 }, 500, 'top'],
    ['exactly fits below', { top: 0, bottom: 520 }, 800, 'bottom'],
    ['short 1024 viewport, mid anchor', { top: 600, bottom: 640 }, 720, 'top'],
  ];
  it.each(cases)('%s', (_n, rect, vh, side) => {
    expect(pickVerticalSide(rect, vh)).toBe(side);
  });
});

describe('settleIntoView', () => {
  it('waits for two equal frames after scrolling the target into view', () => {
    const queue: FrameRequestCallback[] = [];
    vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
      queue.push(cb);
      return queue.length;
    });
    vi.stubGlobal('cancelAnimationFrame', vi.fn());
    // A late-mounting, scrolling target: below the fold, then moving up.
    const tops = [900, 600, 300, 120, 120];
    let frame = 0;
    const el = document.createElement('div');
    const scroll = vi.fn();
    el.scrollIntoView = scroll;
    el.getBoundingClientRect = () =>
      ({ top: tops[frame], left: 40, width: 100, height: 30 }) as DOMRect;
    const seen: number[] = [];
    settleIntoView(el, (r) => seen.push(r.top));
    expect(scroll).toHaveBeenCalledOnce();
    while (queue.length) {
      const cb = queue.shift() as FrameRequestCallback;
      cb(frame * 16);
      frame++;
    }
    expect(seen).toEqual([120]);
    expect(frame).toBe(tops.length);
    vi.unstubAllGlobals();
  });
});
