// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { bench, describe } from 'vitest';
import { groupByDimensions, type DimensionAccessor } from './grouping';

// CodSpeed benchmark for the list-page grouping tree. The frames are built
// once at module load, outside the measured callback. The size of the tree is
// kept in `sink`, so the runtime cannot drop the work.

interface Frame {
  target: string;
  filter: string | null;
  night: string;
}

const TARGETS = ['NGC 7000', 'M 31', 'IC 1396', 'Sh2-101', 'Barnard 33'];
const FILTERS = ['Ha', 'OIII', 'SII', 'L'];

const frames: Frame[] = Array.from({ length: 5000 }, (_, i) => ({
  target: TARGETS[i % TARGETS.length],
  // Every seventh frame has no filter, so the "(none)" group is built.
  filter: i % 7 === 0 ? null : FILTERS[i % FILTERS.length],
  night: `2026-09-${String((i % 28) + 1).padStart(2, '0')}`,
}));

const accessors: Record<string, DimensionAccessor<Frame>> = {
  target: (f) => f.target,
  filter: (f) => f.filter,
  night: (f) => f.night,
};

const sink = { groups: 0, items: 0 };

describe('grouping', () => {
  bench('group 5,000 frames by target, filter and night', () => {
    const tree = groupByDimensions(
      frames,
      ['target', 'filter', 'night'],
      accessors,
    );
    sink.groups += tree.length;
    sink.items += tree.reduce((total, group) => total + group.count, 0);
  });
});
