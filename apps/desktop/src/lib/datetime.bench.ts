// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { bench, describe } from 'vitest';
import { compareDateDesc } from './datetime';

// CodSpeed benchmark for the date comparator behind newest-first lists. The
// timestamps and the pairs compared are built once at module load, outside the
// measured callback, so the callback times only the comparator. The sum of the
// results is kept in `sink`, so the runtime cannot drop the work.

const timestamps: string[] = Array.from({ length: 5000 }, (_, i) => {
  const day = String(((i * 7) % 28) + 1).padStart(2, '0');
  const hour = String((i * 13) % 24).padStart(2, '0');
  const minute = String((i * 29) % 60).padStart(2, '0');
  return `2026-${String((i % 12) + 1).padStart(2, '0')}-${day}T${hour}:${minute}:00Z`;
});

// About as many comparisons as sorting 5,000 entries takes (n log2 n).
const pairs: [string, string][] = Array.from({ length: 60_000 }, (_, i) => [
  timestamps[i % timestamps.length],
  timestamps[(i * 31 + 7) % timestamps.length],
]);

const sink = { sum: 0 };

describe('datetime', () => {
  bench('compare 60,000 timestamp pairs newest first', () => {
    let sum = 0;
    for (const [a, b] of pairs) {
      sum += compareDateDesc(a, b);
    }
    sink.sum += sum;
  });
});
