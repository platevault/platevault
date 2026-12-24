// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * rc.4 walk F-6: every stop is anchored to a real sidebar element, never to
 * the whole page, so the tooltip sits beside its highlight with an arrow.
 */

import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, it, expect } from 'vitest';
import { ORIENTATION_STOPS } from './orientationSteps';

const sidebar = readFileSync(join(__dirname, '../../app/Sidebar.tsx'), 'utf8');

describe('orientation stops', () => {
  it('anchor every stop to the right of a sidebar element', () => {
    for (const stop of ORIENTATION_STOPS) {
      expect(stop.placement).toBe('right');
      expect(stop.target).not.toContain('frame-main');
    }
  });

  it('target a nav anchor that the sidebar renders for that id', () => {
    expect(sidebar).toContain('data-guide-anchor={`nav.${item.id}`}');
    const ids = ORIENTATION_STOPS.flatMap((s) => {
      const id = /nav\.([a-z]+)"/.exec(s.target)?.[1];
      return id ? [id] : [];
    });
    expect(ids).toEqual([
      'inbox',
      'sessions',
      'calibration',
      'targets',
      'projects',
    ]);
    for (const id of ids) expect(sidebar).toContain(`id: '${id}'`);
  });
});
