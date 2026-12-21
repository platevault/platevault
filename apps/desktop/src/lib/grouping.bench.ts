// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * CodSpeed benchmarks for the multi-level list grouping (`grouping.ts`).
 * The items are synthetic and built before any benchmark runs.
 */

import { bench, describe } from 'vitest';
import {
  type DimensionAccessor,
  flattenLeafItems,
  flattenVisibleGroups,
  groupByDimensions,
} from './grouping';

interface Frame {
  target: string | null;
  filter: string;
  night: string;
  exposureSeconds: number;
}

const TARGETS = ['NGC 7000', 'M 31', 'IC 1396', 'M 42', 'NGC 6960', null];
const FILTERS = ['Ha', 'OIII', 'SII', 'L', 'R', 'G', 'B'];

function frames(count: number): Frame[] {
  return Array.from({ length: count }, (_, index) => ({
    target: TARGETS[index % TARGETS.length],
    filter: FILTERS[index % FILTERS.length],
    night: `2026-10-${String(1 + (index % 28)).padStart(2, '0')}`,
    exposureSeconds: 60 * (1 + (index % 10)),
  }));
}

const accessors: Record<string, DimensionAccessor<Frame>> = {
  target: (frame) => frame.target,
  filter: (frame) => frame.filter,
  night: (frame) => frame.night,
  exposure: (frame) => frame.exposureSeconds,
};

const oneDimension = ['target'];
const threeDimensions = ['target', 'filter', 'night'];
const fourDimensions = ['target', 'filter', 'night', 'exposure'];
const small = frames(200);
const large = frames(5000);
const tree = groupByDimensions(large, threeDimensions, accessors);
const someCollapsed = new Set(
  tree.map((node) => `root/${node.dimension}:${node.key}`),
);
const noneCollapsed = new Set<string>();

describe('groupByDimensions', () => {
  bench('one dimension, 200 items', () => {
    groupByDimensions(small, oneDimension, accessors);
  });

  bench('three dimensions, 5000 items', () => {
    groupByDimensions(large, threeDimensions, accessors);
  });

  bench('four dimensions, 5000 items', () => {
    groupByDimensions(large, fourDimensions, accessors);
  });
});

describe('group tree flattening', () => {
  bench('flattenLeafItems, 5000 items', () => {
    flattenLeafItems(tree);
  });

  bench('flattenVisibleGroups, all expanded', () => {
    flattenVisibleGroups(tree, noneCollapsed);
  });

  bench('flattenVisibleGroups, top level collapsed', () => {
    flattenVisibleGroups(tree, someCollapsed);
  });
});
