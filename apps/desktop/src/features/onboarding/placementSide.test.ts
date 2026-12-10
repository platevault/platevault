// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { describe, it, expect } from 'vitest';
import { pickVerticalSide } from './placementSide';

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
